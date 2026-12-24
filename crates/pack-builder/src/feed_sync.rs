use crate::{metrics,leaf::build_package_leaf};
use pack_trust::{sha256_bytes,RegistrySnapshot};
use flate2::read::GzDecoder;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Instant;
use tar::Archive;

const MAX_ARCHIVE_BYTES: u64 = 1024 * 1024 * 1024; // 1 GiB compressed safety cap
const MAX_EXTRACTED_FILES: usize = 250_000;
const MAX_EXTRACTED_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB expanded safety cap

#[derive(Debug, Clone)]
pub struct FeedSyncConfig {
    pub feed_url: String,
    pub cas_dir: PathBuf,
    pub allowlist: Vec<String>,
    pub shard: Option<(usize, usize)>,
    pub release: Option<String>,
    pub max_builds: Option<usize>,
    pub rights: String,
    pub dry_run: bool,
    pub base_snapshot: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedItemStatus {
    pub pkg_id: String,
    pub version: String,
    pub link: String,
    pub status: String,
    pub descriptor_sha: Option<String>,
    pub file_sha: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedSyncReport {
    pub feed_url: String,
    pub discovered: usize,
    pub matched_filter: usize,
    pub built: usize,
    pub skipped: usize,
    pub skipped_already_published: usize,
    pub failed: usize,
    pub items: Vec<FeedItemStatus>,
    pub resources: metrics::ResourceUsage,
}

#[derive(Debug, Clone)]
struct FeedEntry {
    pkg_id: String,
    version: String,
    link: String,
}

/// Deterministic 5-bit shard bucket (`0..32`) from the first 5 bits of `SHA-256(pkg_id)`.
pub fn shard_bucket_5bit(pkg_id: &str) -> usize {
    let h = sha256_bytes(pkg_id.as_bytes());
    (h[0] >> 3) as usize
}

pub fn parse_shard_spec(spec: &str) -> Result<(usize, usize), String> {
    let (k_s, n_s) = spec
        .split_once('/')
        .ok_or_else(|| format!("Invalid --shard '{spec}', expected k/N (e.g. 0/32)"))?;
    let k: usize = k_s
        .parse()
        .map_err(|_| format!("Invalid shard index '{k_s}'"))?;
    let n: usize = n_s
        .parse()
        .map_err(|_| format!("Invalid shard count '{n_s}'"))?;
    if n == 0 || n > 32 || k >= n {
        return Err(format!(
            "Invalid shard '{spec}': require 1 <= N <= 32 and 0 <= k < N"
        ));
    }
    Ok((k, n))
}

fn matches_allowlist(allowlist: &[String], pkg_id: &str) -> bool {
    if allowlist.is_empty() {
        return true;
    }
    allowlist.iter().any(|pat| {
        if pat == "*" {
            true
        } else if let Some(prefix) = pat.strip_suffix('*') {
            pkg_id.starts_with(prefix)
        } else {
            pat == pkg_id
        }
    })
}

fn extract_tag<'a>(block: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let start_pos = block.find(&open)?;
    let after_open = &block[start_pos + open.len()..];
    let gt = after_open.find('>')?;
    let inner = &after_open[gt + 1..];
    let end = inner.find(&close)?;
    let val = inner[..end].trim();
    if let Some(cdata) = val
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
    {
        Some(cdata.trim())
    } else {
        Some(val)
    }
}

/// Parse either the official `packages2.fhir.org/packages/catalog` JSON array OR an RSS `package-feed.xml`.
fn parse_package_feed(body: &str) -> Vec<FeedEntry> {
    if body.trim_start().starts_with('[') {
        return parse_packages2_catalog_json(body);
    }
    parse_package_feed_xml(body)
}

fn parse_packages2_catalog_json(body: &str) -> Vec<FeedEntry> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for item in items {
        let Some(pkg_id) = item.get("name").and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        let Some(version) = item.get("version").and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        if pkg_id.is_empty() || version.is_empty() {
            continue;
        }
        let link = item
            .get("url")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("https://packages.fhir.org/{pkg_id}/{version}"));
        if seen.insert((pkg_id.to_string(), version.to_string())) {
            out.push(FeedEntry {
                pkg_id: pkg_id.to_string(),
                version: version.to_string(),
                link,
            });
        }
    }
    out
}

/// Parse RSS `package-feed.xml` `<item>` blocks into `(pkg_id, version, download_url)`.
fn parse_package_feed_xml(xml: &str) -> Vec<FeedEntry> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut rest = xml;
    while let Some(pos) = rest.find("<item>") {
        let after = &rest[pos + 6..];
        let Some(end) = after.find("</item>") else {
            break;
        };
        let block = &after[..end];
        rest = &after[end + 7..];

        let title = extract_tag(block, "title").unwrap_or("");
        let link = extract_tag(block, "link")
            .or_else(|| extract_tag(block, "guid"))
            .unwrap_or("");

        // Standard FHIR package-feed.xml title format: "pkg.id#version" or "pkg.id version"
        let parsed = title
            .split_once('#')
            .or_else(|| title.split_once(' '))
            .map(|(a, b)| (a.trim(), b.trim()));
        if let Some((pkg_id, version)) = parsed {
            if !pkg_id.is_empty() && !version.is_empty() {
                let download_url = if link.starts_with("http://") || link.starts_with("https://") {
                    if link.ends_with(".tgz") || link.contains("/packages/") {
                        link.to_string()
                    } else {
                        format!("https://packages.fhir.org/{pkg_id}/{version}")
                    }
                } else {
                    format!("https://packages.fhir.org/{pkg_id}/{version}")
                };
                if seen.insert((pkg_id.to_string(), version.to_string())) {
                    out.push(FeedEntry {
                        pkg_id: pkg_id.to_string(),
                        version: version.to_string(),
                        link: download_url,
                    });
                }
            }
        }
    }
    out
}

fn fetch_text(url_or_path: &str) -> Result<String, String> {
    if let Some(p) = url_or_path.strip_prefix("file://") {
        return fs::read_to_string(p).map_err(|e| format!("read {p}: {e}"));
    }
    if !url_or_path.starts_with("http://") && !url_or_path.starts_with("https://") {
        return fs::read_to_string(url_or_path)
            .map_err(|e| format!("read {url_or_path}: {e}"));
    }
    let mut last_err = String::new();
    for attempt in 0..3 {
        match ureq::get(url_or_path).call() {
            Ok(resp) => {
                return resp
                    .into_body()
                    .read_to_string()
                    .map_err(|e| format!("read response {url_or_path}: {e}"));
            }
            Err(e) => {
                last_err = format!("GET {url_or_path}: {e}");
                if attempt < 2 {
                    std::thread::sleep(std::time::Duration::from_millis(800 * (attempt as u64 + 1)));
                }
            }
        }
    }
    Err(last_err)
}

fn download_tgz_once(url: &str, dest: &Path) -> Result<u64, String> {
    if let Some(p) = url.strip_prefix("file://") {
        let n = fs::copy(p, dest).map_err(|e| format!("copy {p}: {e}"))?;
        return Ok(n);
    }
    let resp = ureq::get(url)
        .call()
        .map_err(|e| format!("GET {url}: {e}"))?;
    let mut reader = resp.into_body().into_reader().take(MAX_ARCHIVE_BYTES + 1);
    let mut out = File::create(dest).map_err(|e| format!("create {}: {e}", dest.display()))?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("read {url}: {e}"))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_ARCHIVE_BYTES {
            return Err(format!("Archive exceeds max size {MAX_ARCHIVE_BYTES} bytes"));
        }
        out.write_all(&buf[..n])
            .map_err(|e| format!("write {}: {e}", dest.display()))?;
    }
    Ok(total)
}

fn download_tgz(url: &str, pkg_id: &str, version: &str, dest: &Path) -> Result<u64, String> {
    let mut candidates = vec![url.to_string()];
    let p2 = format!("https://packages2.fhir.org/packages/{pkg_id}/{version}");
    let p1 = format!("https://packages.fhir.org/{pkg_id}/{version}");
    if !candidates.contains(&p2) {
        candidates.push(p2);
    }
    if !candidates.contains(&p1) {
        candidates.push(p1);
    }
    let mut last_err = String::new();
    for cand in &candidates {
        for attempt in 0..2 {
            match download_tgz_once(cand, dest) {
                Ok(n) => return Ok(n),
                Err(e) => {
                    last_err = e;
                    if attempt == 0 {
                        std::thread::sleep(std::time::Duration::from_millis(500));
                    }
                }
            }
        }
    }
    Err(last_err)
}

fn safe_extract_tgz(tgz_path: &Path, dst_dir: &Path) -> Result<(), String> {
    let f = File::open(tgz_path).map_err(|e| format!("open {}: {e}", tgz_path.display()))?;
    let gz = GzDecoder::new(f);
    let mut archive = Archive::new(gz);
    let mut file_count = 0usize;
    let mut total_bytes = 0u64;

    for entry_res in archive
        .entries()
        .map_err(|e| format!("read tar entries: {e}"))?
    {
        let mut entry = entry_res.map_err(|e| format!("tar entry: {e}"))?;
        let etype = entry.header().entry_type();
        if etype.is_symlink() || etype.is_hard_link() {
            return Err("Symlink/hardlink forbidden in FHIR package archive".into());
        }
        if !etype.is_file() && !etype.is_dir() {
            continue;
        }
        let rel = entry
            .path()
            .map_err(|e| format!("tar entry path: {e}"))?
            .into_owned();
        let mut clean = PathBuf::new();
        for comp in rel.components() {
            match comp {
                Component::Normal(s) => clean.push(s),
                Component::CurDir => {}
                _ => {
                    return Err(format!(
                        "Path traversal component forbidden in archive: {}",
                        rel.display()
                    ));
                }
            }
        }
        if clean.as_os_str().is_empty() {
            continue;
        }
        let target = dst_dir.join(&clean);
        if etype.is_dir() {
            fs::create_dir_all(&target)
                .map_err(|e| format!("mkdir {}: {e}", target.display()))?;
        } else {
            file_count += 1;
            if file_count > MAX_EXTRACTED_FILES {
                return Err(format!("Archive exceeds max file count {MAX_EXTRACTED_FILES}"));
            }
            let sz = entry.size();
            total_bytes = total_bytes.saturating_add(sz);
            if total_bytes > MAX_EXTRACTED_BYTES {
                return Err(format!("Archive exceeds max expanded bytes {MAX_EXTRACTED_BYTES}"));
            }
            if let Some(p) = target.parent() {
                fs::create_dir_all(p).map_err(|e| format!("mkdir {}: {e}", p.display()))?;
            }
            let mut out =
                File::create(&target).map_err(|e| format!("create {}: {e}", target.display()))?;
            std::io::copy(&mut entry, &mut out)
                .map_err(|e| format!("extract {}: {e}", target.display()))?;
        }
    }
    Ok(())
}

pub fn run_feed_sync(cfg: &FeedSyncConfig) -> Result<FeedSyncReport, String> {
    let t_start = Instant::now();
    let cpu_start = metrics::cpu_snapshot();


    let body = fetch_text(&cfg.feed_url)?;
    let mut discovered_items = parse_package_feed(&body);

    let mut published_ok: BTreeSet<(String, String)> = BTreeSet::new();
    let mut seen_discovered: BTreeSet<(String, String)> = discovered_items
        .iter()
        .map(|i| (i.pkg_id.clone(), i.version.clone()))
        .collect();

    if let Some(ref snap_path) = cfg.base_snapshot {
        if snap_path.is_file() {
            let raw = fs::read(snap_path)
                .map_err(|e| format!("read base snapshot {}: {e}", snap_path.display()))?;
            let snap: RegistrySnapshot = serde_json::from_slice(&raw)
                .map_err(|e| format!("parse base snapshot {}: {e}", snap_path.display()))?;
            for v in &snap.versions {
                if v.status == "ok" {
                    if let Some(pid) = snap.pkg_ids.get(v.id_idx as usize) {
                        published_ok.insert((pid.clone(), v.version.clone()));
                    }
                }
            }
            // Automatically enqueue missing exact transitive dependency versions referenced by
            // published guides in the base snapshot (so older pinned deps like us.core#7.0.0 get built!).
            for v in &snap.versions {
                if v.status != "ok" {
                    continue;
                }
                if let Some(ref req_rel) = cfg.release {
                    if &v.release != req_rel {
                        continue;
                    }
                }
                for [dep_id, dep_ver] in &v.deps {
                    if dep_id.is_empty()
                        || dep_ver.is_empty()
                        || dep_ver == "current"
                        || dep_ver == "latest"
                        || dep_ver.ends_with(".x")
                        || dep_id.contains("examples")
                    {
                        continue;
                    }
                    let key = (dep_id.clone(), dep_ver.clone());
                    if !published_ok.contains(&key) && seen_discovered.insert(key) {
                        discovered_items.push(FeedEntry {
                            pkg_id: dep_id.clone(),
                            version: dep_ver.clone(),
                            link: format!("https://packages2.fhir.org/packages/{dep_id}/{dep_ver}"),
                        });
                    }
                }
            }
        }
    }

    let discovered = discovered_items.len();

    let mut matched = Vec::new();
    for item in discovered_items {
        if !matches_allowlist(&cfg.allowlist, &item.pkg_id) {
            continue;
        }
        if let Some((k, n)) = cfg.shard {
            if (shard_bucket_5bit(&item.pkg_id) % n) != k {
                continue;
            }
        }
        matched.push(item);
    }
    let matched_filter = matched.len();

    let mut built = 0usize;
    let mut skipped = 0usize;
    let mut skipped_already_published = 0usize;
    let mut failed = 0usize;
    let mut statuses = Vec::new();

    let work_root = cfg.cas_dir.join(".tmp").join(format!("feed-sync-{}", std::process::id()));
    fs::create_dir_all(&work_root).map_err(|e| format!("mkdir {}: {e}", work_root.display()))?;

    for item in matched {
        if published_ok.contains(&(item.pkg_id.clone(), item.version.clone())) {
            skipped_already_published += 1;
            skipped += 1;
            continue;
        }
        if let Some(limit) = cfg.max_builds {
            if built >= limit {
                break;
            }
        }
        if cfg.dry_run {
            skipped += 1;
            statuses.push(FeedItemStatus {
                pkg_id: item.pkg_id,
                version: item.version,
                link: item.link,
                status: "dry-run".into(),
                descriptor_sha: None,
                file_sha: None,
                reason: None,
            });
            continue;
        }

        let slug = format!("{}-{}", item.pkg_id, item.version).replace(['/', '#', ':'], "_");
        let tgz_path = work_root.join(format!("{slug}.tgz"));
        let unpack_dir = work_root.join(&slug);
        let _ = fs::remove_dir_all(&unpack_dir);
        fs::create_dir_all(&unpack_dir).map_err(|e| format!("mkdir {}: {e}", unpack_dir.display()))?;

        let build_res = (|| -> Result<FeedItemStatus, String> {
            download_tgz(&item.link, &item.pkg_id, &item.version, &tgz_path)?;
            safe_extract_tgz(&tgz_path, &unpack_dir)?;
            let pkg_json_path = unpack_dir.join("package").join("package.json");
            if !pkg_json_path.is_file() {
                return Err("Extracted archive missing package/package.json".into());
            }
            if let Some(ref req_rel) = cfg.release {
                let raw = fs::read(&pkg_json_path).map_err(|e| format!("read package.json: {e}"))?;
                let val: Value =
                    serde_json::from_slice(&raw).map_err(|e| format!("parse package.json: {e}"))?;
                let fv = val
                    .get("fhirVersions")
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(Value::as_str)
                    .unwrap_or("4.0.1");
                let detected_rel = if fv.starts_with("4.0") {
                    "R4"
                } else if fv.starts_with("4.3") {
                    "R4B"
                } else if fv.starts_with("5.") {
                    "R5"
                } else if fv.starts_with("3.") {
                    "R3"
                } else {
                    fv
                };
                if detected_rel != req_rel {
                    return Ok(FeedItemStatus {
                        pkg_id: item.pkg_id.clone(),
                        version: item.version.clone(),
                        link: item.link.clone(),
                        status: "skipped-release".into(),
                        descriptor_sha: None,
                        file_sha: None,
                        reason: Some(format!(
                            "package release '{detected_rel}' != requested '{req_rel}'"
                        )),
                    });
                }
            }

            let rep = build_package_leaf(
                &unpack_dir,
                &cfg.cas_dir,
                cfg.release.as_deref(),
                &cfg.rights,
            )?;

            Ok(FeedItemStatus {
                pkg_id: item.pkg_id.clone(),
                version: item.version.clone(),
                link: item.link.clone(),
                status: "built".into(),
                descriptor_sha: Some(rep.descriptor_sha),
                file_sha: Some(rep.file_sha),
                reason: None,
            })
        })();

        let _ = fs::remove_file(&tgz_path);
        let _ = fs::remove_dir_all(&unpack_dir);

        match build_res {
            Ok(st) => {
                if st.status.starts_with("built") {
                    built += 1;
                } else {
                    skipped += 1;
                }
                statuses.push(st);
            }
            Err(err) => {
                failed += 1;
                statuses.push(FeedItemStatus {
                    pkg_id: item.pkg_id,
                    version: item.version,
                    link: item.link,
                    status: "failed".into(),
                    descriptor_sha: None,
                    file_sha: None,
                    reason: Some(err),
                });
            }
        }
    }

    let _ = fs::remove_dir_all(&work_root);
    let usage = metrics::summarize_usage(t_start.elapsed().as_secs_f64() * 1000.0, cpu_start);

    Ok(FeedSyncReport {
        feed_url: cfg.feed_url.clone(),
        discovered,
        matched_filter,
        built,
        skipped,
        skipped_already_published,
        failed,
        items: statuses,
        resources: usage,
    })
}