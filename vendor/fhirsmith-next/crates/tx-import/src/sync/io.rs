//! Imperative shell for HTTP downloads, Atom feed crawling, archive unpacking, and filesystem I/O.

use super::atom::{FeedEntry, deduplicate_entries, normalize_feed_url, parse_atom_page};
use super::plan::{
    BinaryAsset, PackageAsset, ResourceAsset, TerminologyCapabilitiesSummary,
    compare_version_strings, parse_terminology_capabilities, terminology_capabilities_url,
};
use super::{Result, sha256_file, validate_safe_segment};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use url::Url;

pub const DEFAULT_PACKAGE_REGISTRY: &str = "https://packages2.fhir.org/packages";
pub const DEFAULT_PACKAGE_WEB_BASE: &str = "https://npm.fhir.org/web";
const MAX_FEED_PAGES: usize = 500;
const HTTP_USER_AGENT: &str = "fhirsmith-next-tx-import/0.1";

pub(super) fn build_http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(HTTP_USER_AGENT)
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| format!("Failed to construct HTTP client: {e}"))
}

fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Validates that a remote URL uses `https://` (or loopback `http://` for local testing),
/// refusing non-loopback plain `http://` unless `allow_http` is explicitly enabled.
pub fn validate_remote_url(url: &Url, allow_http: bool) -> Result<()> {
    match url.scheme() {
        "https" => Ok(()),
        "http" => {
            if allow_http || is_loopback_host(url) {
                Ok(())
            } else {
                Err(format!(
                    "Refusing plain http:// URL '{url}'; use https:// or pass --allow-http to allow insecure HTTP"
                ))
            }
        }
        other => Err(format!(
            "Unsupported URL scheme '{other}' in '{url}' (expected https://)"
        )),
    }
}

/// Validates a single local filename (no directory separators, no leading `.`, no `..`) and ensures
/// the joined path stays strictly inside `parent_dir`.
pub(super) fn ensure_strict_child(
    parent_dir: &Path,
    child_name: &str,
    strict_ident: bool,
) -> Result<PathBuf> {
    if strict_ident {
        validate_safe_segment("path component", child_name)?;
    } else if child_name.is_empty()
        || child_name.starts_with('.')
        || child_name.contains("..")
        || child_name.contains('/')
        || child_name.contains('\\')
        || child_name.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(format!(
            "Unsafe filename '{child_name}': contains forbidden characters or path traversal"
        ));
    }
    let mut comps = Path::new(child_name).components();
    match (comps.next(), comps.next()) {
        (Some(std::path::Component::Normal(_)), None) => {}
        _ => {
            return Err(format!(
                "Unsafe path component '{child_name}' escapes {}",
                parent_dir.display()
            ));
        }
    }
    let joined = parent_dir.join(child_name);
    if parent_dir.exists() {
        let canon_parent = fs::canonicalize(parent_dir)
            .map_err(|e| format!("Failed to canonicalize {}: {e}", parent_dir.display()))?;
        let candidate = canon_parent.join(child_name);
        if candidate.parent() != Some(canon_parent.as_path())
            || !candidate.starts_with(&canon_parent)
            || candidate == canon_parent
        {
            return Err(format!(
                "Resolved path {} escapes {}",
                candidate.display(),
                canon_parent.display()
            ));
        }
    }
    Ok(joined)
}

/// Crawls a FHIRsmith Atom syndication feed from `endpoint`, walking `prev-archive` links
/// backwards through all archive pages with cycle and max-page protection, and returns
/// deduplicated entries keeping the newest `updated` entry for each item.
pub async fn fetch_feed(endpoint: &str) -> Result<Vec<FeedEntry>> {
    let client = build_http_client()?;
    fetch_feed_with_options(&client, endpoint, false).await
}

/// Same as [`fetch_feed`], using a caller-supplied [`reqwest::Client`].
pub async fn fetch_feed_with_client(
    client: &reqwest::Client,
    endpoint: &str,
) -> Result<Vec<FeedEntry>> {
    fetch_feed_with_options(client, endpoint, false).await
}

pub(super) async fn fetch_feed_with_options(
    client: &reqwest::Client,
    endpoint: &str,
    allow_http: bool,
) -> Result<Vec<FeedEntry>> {
    let start_url = normalize_feed_url(endpoint)?;
    validate_remote_url(&start_url, allow_http)?;
    let mut visited: HashSet<String> = HashSet::new();
    let mut all_entries: Vec<FeedEntry> = Vec::new();
    let mut current_url = Some(start_url);
    let mut pages = 0usize;

    while let Some(url) = current_url.take() {
        validate_remote_url(&url, allow_http)?;
        let url_str = url.to_string();
        if !visited.insert(url_str.clone()) {
            break;
        }
        pages += 1;
        if pages > MAX_FEED_PAGES {
            return Err(format!(
                "Syndication feed exceeded maximum page limit ({MAX_FEED_PAGES}) at {url_str}"
            ));
        }

        let resp = client
            .get(url.clone())
            // Send only `application/atom+xml`: tx.fhir.org gates requests whose Accept
            // header mentions `application/xml` behind Bearer login (anti-crawler XML gate).
            .header(reqwest::header::ACCEPT, "application/atom+xml")
            .send()
            .await
            .map_err(|e| format!("Failed to fetch syndication feed {url_str}: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!(
                "HTTP {} fetching syndication feed {url_str}",
                resp.status()
            ));
        }

        let body = resp
            .text()
            .await
            .map_err(|e| format!("Failed to read syndication feed body from {url_str}: {e}"))?;

        let page = parse_atom_page(&body, &url)?;
        all_entries.extend(page.entries);

        if let Some(prev) = page.prev_archive
            && !visited.contains(&prev)
        {
            current_url = Some(
                Url::parse(&prev).map_err(|e| format!("Invalid prev-archive URL '{prev}': {e}"))?,
            );
        }
    }

    Ok(deduplicate_entries(all_entries))
}

/// Fetches `{base}/metadata?mode=terminology` (`Accept: application/fhir+json`).
pub(super) async fn fetch_terminology_capabilities(
    client: &reqwest::Client,
    endpoint: &str,
    allow_http: bool,
) -> Result<TerminologyCapabilitiesSummary> {
    let url = terminology_capabilities_url(endpoint)?;
    validate_remote_url(&url, allow_http)?;
    let resp = client
        .get(url.clone())
        .header(reqwest::header::ACCEPT, "application/fhir+json")
        .send()
        .await
        .map_err(|e| format!("Failed to fetch TerminologyCapabilities from {url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "HTTP {} fetching TerminologyCapabilities from {url}",
            resp.status()
        ));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| format!("Failed to read TerminologyCapabilities body from {url}: {e}"))?;
    let val: Value = serde_json::from_str(&body)
        .map_err(|e| format!("Invalid JSON in TerminologyCapabilities from {url}: {e}"))?;
    let summary = parse_terminology_capabilities(&val);
    if summary.active_versions.is_empty() {
        return Err(format!(
            "TerminologyCapabilities from {url} contained no codeSystem versions"
        ));
    }
    Ok(summary)
}

/// Checks if a local file satisfies the expected SHA-256 (if known) or byte length (if known),
/// returning its verified SHA-256 hex digest when reusable.
fn match_existing_file(
    path: &Path,
    expected_sha256: Option<&str>,
    expected_length: Option<u64>,
) -> Result<Option<String>> {
    if !path.is_file() {
        return Ok(None);
    }
    let meta = fs::metadata(path).map_err(|e| format!("Failed to stat {}: {e}", path.display()))?;
    if meta.len() == 0 {
        return Ok(None);
    }
    if let Some(exp_len) = expected_length
        && meta.len() != exp_len
    {
        return Ok(None);
    }
    let actual_sha = sha256_file(path)?;
    if let Some(exp_sha) = expected_sha256
        && !actual_sha.eq_ignore_ascii_case(exp_sha)
    {
        return Ok(None);
    }
    Ok(Some(actual_sha))
}

/// Streams a remote URL to `<dest>.tmp` while computing SHA-256, verifies hash/length when
/// provided, and atomically renames into `dest`.
async fn download_streaming_verified(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    expected_sha256: Option<&str>,
    expected_length: Option<u64>,
    allow_http: bool,
) -> Result<String> {
    let parsed_url = Url::parse(url).map_err(|e| format!("Invalid download URL '{url}': {e}"))?;
    validate_remote_url(&parsed_url, allow_http)?;
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;
    }

    let tmp_path = PathBuf::from(format!("{}.tmp", dest.display()));
    let _ = fs::remove_file(&tmp_path);

    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Failed to download {url}: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("HTTP {} downloading {url}", resp.status()));
    }

    let file = File::create(&tmp_path)
        .map_err(|e| format!("Failed to create {}: {e}", tmp_path.display()))?;
    let mut writer = BufWriter::with_capacity(256 * 1024, file);
    let mut hasher = Sha256::new();
    let mut written = 0u64;

    let stream_res: Result<()> = async {
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("Error reading stream from {url}: {e}"))?
        {
            writer
                .write_all(&chunk)
                .map_err(|e| format!("Failed writing {}: {e}", tmp_path.display()))?;
            hasher.update(&chunk);
            written += chunk.len() as u64;
        }
        writer
            .flush()
            .map_err(|e| format!("Failed flushing {}: {e}", tmp_path.display()))?;
        Ok(())
    }
    .await;

    drop(writer);
    if let Err(err) = stream_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    let actual_sha = format!("{:x}", hasher.finalize());

    if let Some(exp_sha) = expected_sha256
        && !actual_sha.eq_ignore_ascii_case(exp_sha)
    {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "SHA-256 mismatch downloading {url}: expected {exp_sha}, got {actual_sha}"
        ));
    }

    if expected_sha256.is_none()
        && let Some(exp_len) = expected_length
        && written != exp_len
    {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Size mismatch downloading {url}: expected {exp_len} bytes, got {written}"
        ));
    }

    fs::rename(&tmp_path, dest).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!(
            "Failed to rename {} to {}: {e}",
            tmp_path.display(),
            dest.display()
        )
    })?;

    Ok(actual_sha)
}

pub(super) async fn resolve_or_download_binary(
    client: &reqwest::Client,
    asset: &mut BinaryAsset,
    sources_dir: &Path,
    cache_dir: Option<&Path>,
    allow_http: bool,
    downloaded: &mut Vec<PathBuf>,
    reused: &mut Vec<PathBuf>,
) -> Result<()> {
    // 1. Check primary in <out_dir>/sources and cache_dir
    let primary_dest = ensure_strict_child(sources_dir, &asset.filename, false)?;
    if let Some(sha) = match_existing_file(
        &primary_dest,
        asset.expected_sha256.as_deref(),
        asset.expected_length,
    )? {
        asset.local_path = Some(primary_dest.clone());
        asset.sha256 = Some(sha);
        reused.push(primary_dest);
        return Ok(());
    }
    if let Some(cache) = cache_dir {
        let cached = ensure_strict_child(cache, &asset.filename, false)?;
        if let Some(sha) = match_existing_file(
            &cached,
            asset.expected_sha256.as_deref(),
            asset.expected_length,
        )? {
            asset.local_path = Some(cached.clone());
            asset.sha256 = Some(sha);
            reused.push(cached);
            return Ok(());
        }
    }

    // 2. Check fallback locally if configured
    if let Some(ref fb_name) = asset.fallback_filename {
        let fb_dest = ensure_strict_child(sources_dir, fb_name, false)?;
        if let Some(sha) = match_existing_file(&fb_dest, None, None)? {
            asset.filename = fb_name.clone();
            asset.local_path = Some(fb_dest.clone());
            asset.sha256 = Some(sha);
            reused.push(fb_dest);
            return Ok(());
        }
        if let Some(cache) = cache_dir {
            let cached = ensure_strict_child(cache, fb_name, false)?;
            if let Some(sha) = match_existing_file(&cached, None, None)? {
                asset.filename = fb_name.clone();
                asset.local_path = Some(cached.clone());
                asset.sha256 = Some(sha);
                reused.push(cached);
                return Ok(());
            }
        }
    }

    // 3. Download primary URL (falling back to fallback_url if present)
    let primary_err = if let Some(ref url) = asset.url {
        match download_streaming_verified(
            client,
            url,
            &primary_dest,
            asset.expected_sha256.as_deref(),
            asset.expected_length,
            allow_http,
        )
        .await
        {
            Ok(sha) => {
                asset.local_path = Some(primary_dest.clone());
                asset.sha256 = Some(sha);
                downloaded.push(primary_dest);
                return Ok(());
            }
            Err(e) => Some(e),
        }
    } else {
        Some(format!(
            "No download URL and no local cached file for {}",
            asset.filename
        ))
    };

    if let (Some(fb_name), Some(fb_url)) = (&asset.fallback_filename, &asset.fallback_url) {
        let fb_dest = ensure_strict_child(sources_dir, fb_name, false)?;
        let sha =
            download_streaming_verified(client, fb_url, &fb_dest, None, None, allow_http).await?;
        asset.filename = fb_name.clone();
        asset.local_path = Some(fb_dest.clone());
        asset.sha256 = Some(sha);
        downloaded.push(fb_dest);
        return Ok(());
    }

    Err(primary_err.unwrap_or_else(|| format!("Unable to resolve binary {}", asset.filename)))
}

fn find_unpacked_package_in_dir(
    dir: &Path,
    pkg_id: &str,
    version: Option<&str>,
) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    if let Some(ver) = version {
        for sep in ['#', '-'] {
            let candidate = dir.join(format!("{pkg_id}{sep}{ver}"));
            if is_unpacked_package_dir(&candidate) {
                return Some(candidate);
            }
        }
        return None;
    }

    // No pinned version: scan for `<pkg_id>#<ver>` or `<pkg_id>-<ver>` and choose highest version string.
    let mut matches: Vec<(String, PathBuf)> = Vec::new();
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let rest = name_str
            .strip_prefix(pkg_id)
            .and_then(|r| r.strip_prefix('#').or_else(|| r.strip_prefix('-')));
        if let Some(ver) = rest
            && !ver.is_empty()
            && !ver.ends_with(".tgz")
            && is_unpacked_package_dir(&entry.path())
        {
            matches.push((ver.to_string(), entry.path()));
        }
    }
    matches.sort_by(|a, b| compare_version_strings(&a.0, &b.0));
    matches.pop().map(|(_, p)| p)
}

fn is_unpacked_package_dir(path: &Path) -> bool {
    path.is_dir()
        && (path.join("package").join("package.json").is_file()
            || path.join("package.json").is_file())
}

async fn resolve_npm_package_metadata(
    client: &reqwest::Client,
    pkg_id: &str,
    requested_version: Option<&str>,
) -> Result<(String, String)> {
    let meta_url = format!("{DEFAULT_PACKAGE_REGISTRY}/{pkg_id}");
    let resp = client
        .get(&meta_url)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| format!("Failed to query package registry {meta_url}: {e}"))?;

    if !resp.status().is_success() {
        if let Some(ver) = requested_version {
            return Ok((
                ver.to_string(),
                format!("{DEFAULT_PACKAGE_WEB_BASE}/{pkg_id}-{ver}.tgz"),
            ));
        }
        return Err(format!(
            "HTTP {} querying package registry {meta_url}",
            resp.status()
        ));
    }

    let text = resp
        .text()
        .await
        .map_err(|e| format!("Failed reading package metadata from {meta_url}: {e}"))?;
    let doc: Value = serde_json::from_str(&text)
        .map_err(|e| format!("Invalid JSON from package registry {meta_url}: {e}"))?;

    let ver = if let Some(v) = requested_version {
        v.to_string()
    } else if let Some(latest) = doc
        .get("dist-tags")
        .and_then(|d| d.get("latest"))
        .and_then(Value::as_str)
    {
        latest.to_string()
    } else if let Some(versions) = doc.get("versions").and_then(Value::as_object) {
        let mut keys: Vec<&String> = versions.keys().collect();
        keys.sort_by(|a, b| compare_version_strings(a, b));
        keys.last()
            .map(|s| (*s).clone())
            .ok_or_else(|| format!("Package {pkg_id} has no versions in registry"))?
    } else {
        return Err(format!("Package {pkg_id} metadata missing versions"));
    };

    let tarball = doc
        .get("versions")
        .and_then(|vs| vs.get(&ver))
        .and_then(|entry| entry.get("dist"))
        .and_then(|dist| dist.get("tarball"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("{DEFAULT_PACKAGE_REGISTRY}/{pkg_id}/{ver}"));

    Ok((ver, tarball))
}

fn validate_unpacked_tree(root: &Path) -> Result<()> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir)
            .map_err(|e| format!("Failed reading unpacked dir {}: {e}", dir.display()))?;
        for entry in entries {
            let entry = entry
                .map_err(|e| format!("Failed iterating unpacked dir {}: {e}", dir.display()))?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| format!("Failed stating unpacked entry {}: {e}", path.display()))?;
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "Refusing symlink inside package archive: {}",
                    path.display()
                ));
            }
            if meta.is_dir() {
                stack.push(path);
            }
        }
    }
    Ok(())
}

fn unpack_tgz(tgz_path: &Path, target_dir: &Path) -> Result<()> {
    // Pre-scan archive member paths to reject absolute paths or `..` traversal before extraction.
    let list_out = Command::new("tar")
        .arg("-tzf")
        .arg(tgz_path)
        .output()
        .map_err(|e| format!("Failed to inspect tar -tzf {}: {e}", tgz_path.display()))?;
    if !list_out.status.success() {
        let stderr = String::from_utf8_lossy(&list_out.stderr);
        return Err(format!(
            "tar -tzf {} failed ({}): {}",
            tgz_path.display(),
            list_out.status,
            stderr.trim()
        ));
    }
    for raw_entry in String::from_utf8_lossy(&list_out.stdout).lines() {
        if raw_entry.is_empty() {
            continue;
        }
        let p = Path::new(raw_entry);
        if p.is_absolute()
            || raw_entry.starts_with('/')
            || raw_entry.starts_with('\\')
            || p.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            })
        {
            return Err(format!(
                "Refusing unsafe archive member path '{raw_entry}' in {}",
                tgz_path.display()
            ));
        }
    }

    if let Some(parent) = target_dir.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }
    let tmp_name = format!(
        ".{}.tmp.{}",
        target_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("pkg"),
        std::process::id()
    );
    let tmp_dir = target_dir
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(tmp_name);
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir)
        .map_err(|e| format!("Failed to create {}: {e}", tmp_dir.display()))?;

    let output = Command::new("tar")
        .arg("-xzf")
        .arg(tgz_path)
        .arg("-C")
        .arg(&tmp_dir)
        .output()
        .map_err(|e| {
            let _ = fs::remove_dir_all(&tmp_dir);
            format!("Failed to run tar -xzf {}: {e}", tgz_path.display())
        })?;

    if !output.status.success() {
        let _ = fs::remove_dir_all(&tmp_dir);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "tar -xzf {} failed ({}): {}",
            tgz_path.display(),
            output.status,
            stderr.trim()
        ));
    }

    if let Err(err) = validate_unpacked_tree(&tmp_dir) {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(err);
    }

    if target_dir.exists() {
        fs::remove_dir_all(target_dir).map_err(|e| {
            let _ = fs::remove_dir_all(&tmp_dir);
            format!("Failed to replace {}: {e}", target_dir.display())
        })?;
    }

    fs::rename(&tmp_dir, target_dir).map_err(|e| {
        let _ = fs::remove_dir_all(&tmp_dir);
        format!(
            "Failed to move {} to {}: {e}",
            tmp_dir.display(),
            target_dir.display()
        )
    })?;

    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn resolve_or_download_package(
    client: &reqwest::Client,
    pkg: &mut PackageAsset,
    packages_dir: &Path,
    cache_dir: Option<&Path>,
    allow_http: bool,
    downloaded: &mut Vec<PathBuf>,
    reused: &mut Vec<PathBuf>,
    unpacked: &mut Vec<PathBuf>,
) -> Result<()> {
    validate_safe_segment("package id", &pkg.id)?;
    if let Some(ref v) = pkg.version {
        validate_safe_segment("package version", v)?;
    }

    // 1. Check already unpacked inside <out_dir>/packages
    if let Some(dir) = find_unpacked_package_in_dir(packages_dir, &pkg.id, pkg.version.as_deref()) {
        pkg.local_dir = Some(dir.clone());
        reused.push(dir);
        return Ok(());
    }

    // 2. Check already unpacked inside cache_dir (e.g. FHIRsmith terminology-cache/hl7.terminology#7.5.0)
    if let Some(cache) = cache_dir
        && let Some(dir) = find_unpacked_package_in_dir(cache, &pkg.id, pkg.version.as_deref())
    {
        pkg.local_dir = Some(dir.clone());
        reused.push(dir);
        return Ok(());
    }

    // 3. Resolve version + download URL if not already known
    let (ver, url) = match (&pkg.version, &pkg.url) {
        (Some(v), Some(u)) => (v.clone(), u.clone()),
        (None, Some(u)) => ("latest".to_string(), u.clone()),
        (opt_v, None) => {
            let (resolved_v, resolved_u) =
                resolve_npm_package_metadata(client, &pkg.id, opt_v.as_deref()).await?;
            validate_safe_segment("package version", &resolved_v)?;
            pkg.version = Some(resolved_v.clone());
            pkg.url = Some(resolved_u.clone());
            (resolved_v, resolved_u)
        }
    };
    validate_safe_segment("package version", &ver)?;

    let dir_name = format!("{}-{ver}", pkg.id);
    let unpack_dir = ensure_strict_child(packages_dir, &dir_name, true)?;
    if is_unpacked_package_dir(&unpack_dir) {
        pkg.local_dir = Some(unpack_dir.clone());
        reused.push(unpack_dir);
        return Ok(());
    }

    let tgz_name = format!("{dir_name}.tgz");
    let tgz_dest = ensure_strict_child(packages_dir, &tgz_name, true)?;

    // Check existing .tgz in <out_dir>/packages or cache_dir
    let tgz_path = if match_existing_file(
        &tgz_dest,
        pkg.expected_sha256.as_deref(),
        pkg.expected_length,
    )?
    .is_some()
    {
        reused.push(tgz_dest.clone());
        tgz_dest
    } else if let Some(cache) = cache_dir
        && match_existing_file(
            &cache.join(&tgz_name),
            pkg.expected_sha256.as_deref(),
            pkg.expected_length,
        )?
        .is_some()
    {
        let cached_tgz = cache.join(&tgz_name);
        reused.push(cached_tgz.clone());
        cached_tgz
    } else {
        download_streaming_verified(
            client,
            &url,
            &tgz_dest,
            pkg.expected_sha256.as_deref(),
            pkg.expected_length,
            allow_http,
        )
        .await?;
        downloaded.push(tgz_dest.clone());
        tgz_dest
    };

    unpack_tgz(&tgz_path, &unpack_dir)?;
    pkg.local_tgz = Some(tgz_path);
    pkg.local_dir = Some(unpack_dir.clone());
    unpacked.push(unpack_dir);
    Ok(())
}

pub(super) async fn resolve_or_download_resource(
    client: &reqwest::Client,
    res: &mut ResourceAsset,
    resources_dir: &Path,
    cache_dir: Option<&Path>,
    allow_http: bool,
    downloaded: &mut Vec<PathBuf>,
    reused: &mut Vec<PathBuf>,
) -> Result<()> {
    if let Some(ref existing) = res.local_path
        && existing.exists()
    {
        reused.push(existing.clone());
        return Ok(());
    }

    let dest = ensure_strict_child(resources_dir, &res.filename, false)?;
    if match_existing_file(&dest, res.expected_sha256.as_deref(), res.expected_length)?.is_some() {
        res.local_path = Some(dest.clone());
        reused.push(dest);
        return Ok(());
    }

    if let Some(cache) = cache_dir {
        let cached = ensure_strict_child(cache, &res.filename, false)?;
        if match_existing_file(&cached, res.expected_sha256.as_deref(), res.expected_length)?
            .is_some()
        {
            res.local_path = Some(cached.clone());
            reused.push(cached);
            return Ok(());
        }
    }

    if let Some(ref url) = res.url {
        download_streaming_verified(
            client,
            url,
            &dest,
            res.expected_sha256.as_deref(),
            res.expected_length,
            allow_http,
        )
        .await?;
        res.local_path = Some(dest.clone());
        downloaded.push(dest);
    }
    Ok(())
}
