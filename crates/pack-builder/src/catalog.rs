//! Bounded-memory FHIR NPM package closure resolver and metadata catalog.
//!
//! Uses `package/.index.json` when available (O(index size) RAM, avoiding parsing
//! gigabytes of VSAC/PHIN VADS ValueSet files during package discovery), with a
//! streaming per-file fallback for packages without `.index.json`.

use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

pub const CORE_PKG_PREFIXES: &[&str] = &[
    "hl7.fhir.r4.core",
    "hl7.fhir.r5.core",
    "hl7.fhir.r4b.core",
];

#[derive(Debug, Clone)]
pub struct PackageMeta {
    pub pkg_idx: usize,
    pub id: String,
    pub version: String,
    pub requested: String,
    pub resolved: String,
    #[allow(dead_code)]
    pub note: String,
    pub depth: usize,
    pub is_core: bool,
    pub is_root: bool,
    pub fhir_version: String,
    pub canonical: Option<String>,
    pub title: Option<String>,
    pub dir: PathBuf,
    pub manifest_minified: String,
}

#[derive(Debug, Clone)]
pub struct ResourceRef {
    pub pkg_idx: usize,
    pub is_root: bool,
    pub filename: String,
    pub path: PathBuf,
    pub content: Option<String>,
}

pub struct PackageCatalog {
    pub root_spec: String,
    pub packages: Vec<PackageMeta>,
    pub missing_deps: Vec<String>,
    /// Canonical URL -> winning StructureDefinition ref (root/higher-precedence wins).
    pub sds: HashMap<String, ResourceRef>,
    /// Canonical URL -> winning ValueSet ref (root/higher-precedence wins).
    pub vss: HashMap<String, ResourceRef>,
    /// Canonical URL -> winning CodeSystem ref (prefers `content == "complete"`).
    pub css: HashMap<String, ResourceRef>,
}

#[derive(Debug, Deserialize)]
struct PackageManifest {
    name: Option<String>,
    version: Option<String>,
    title: Option<String>,
    canonical: Option<String>,
    #[serde(rename = "fhirVersions")]
    fhir_versions: Option<Vec<String>>,
    dependencies: Option<BTreeMap<String, Value>>,
}

#[derive(Debug, Deserialize)]
struct IndexJson {
    files: Option<Vec<IndexFileEntry>>,
}

#[derive(Debug, Deserialize)]
struct IndexFileEntry {
    filename: Option<String>,
    #[serde(rename = "resourceType")]
    resource_type: Option<String>,
    url: Option<String>,
    version: Option<String>,
    content: Option<String>,
}

pub fn is_core_pkg(pkg_id: &str) -> bool {
    CORE_PKG_PREFIXES.iter().any(|p| pkg_id.starts_with(p))
}

fn resolve_pkg_dir(pkg_id: &str, version: &str, packages_dir: &Path) -> (Option<PathBuf>, String) {
    let exact = packages_dir.join(format!("{pkg_id}#{version}"));
    if exact.join("package").join("package.json").is_file() {
        return (Some(exact), format!("{pkg_id}#{version}"));
    }

    let prefix = format!("{pkg_id}#");
    let mut candidates: Vec<(PathBuf, String)> = Vec::new();
    if let Ok(entries) = fs::read_dir(packages_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if name_str.starts_with(&prefix)
                && entry.path().join("package").join("package.json").is_file()
            {
                let ver = name_str[prefix.len()..].to_string();
                candidates.push((entry.path(), ver));
            }
        }
    }

    if candidates.is_empty() {
        if pkg_id == "hl7.fhir.uv.extensions" {
            return resolve_pkg_dir("hl7.fhir.uv.extensions.r4", version, packages_dir);
        }
        if pkg_id == "hl7.terminology" {
            return resolve_pkg_dir("hl7.terminology.r4", version, packages_dir);
        }
        return (None, format!("{pkg_id}#{version} (MISSING)"));
    }

    candidates.sort_by(|a, b| {
        let rank = |v: &str| -> u8 {
            if v == version {
                3
            } else if v != "current" && v != "dev" {
                2
            } else {
                1
            }
        };
        rank(&b.1).cmp(&rank(&a.1)).then_with(|| b.1.cmp(&a.1))
    });

    let (best_path, _) = candidates.remove(0);
    let best_name = best_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    (
        Some(best_path),
        format!("{best_name} (fallback for {pkg_id}#{version})"),
    )
}

/// Read only top-level string fields (`resourceType`, `url`, `version`, `content`) from a JSON file
/// without building a full DOM. Reads at most 64 KiB prefix (FHIR metadata fields are always near
/// the start, or falls back to streaming scan if needed).
fn scan_json_header(path: &Path) -> Option<(String, String, Option<String>, Option<String>)> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    let mut buf = vec![0u8; 64 * 1024];
    let n = reader.read(&mut buf).ok()?;
    buf.truncate(n);

    let (rt, url, ver, content) = extract_top_level_strings(&buf);
    if let (Some(rt), Some(url)) = (rt, url) {
        return Some((rt, url, ver, content));
    }

    // Rare fallback: resourceType/url appeared after 64 KiB (e.g. huge narrative `text` first)
    let full = fs::read(path).ok()?;
    let (rt, url, ver, content) = extract_top_level_strings(&full);
    Some((rt?, url?, ver, content))
}

/// Fast byte-level scanner for top-level string properties of a JSON object.
/// Skips nested `{...}` and `[...]` completely so a 23 MB `contains` array is skipped in O(1) memory.
fn extract_top_level_strings(
    data: &[u8],
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let mut i = 0usize;
    if data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        i = 3;
    }
    let skip_ws = |idx: &mut usize| {
        while *idx < data.len() && matches!(data[*idx], b' ' | b'\t' | b'\r' | b'\n') {
            *idx += 1;
        }
    };
    let read_json_string = |idx: &mut usize| -> Option<String> {
        if *idx >= data.len() || data[*idx] != b'"' {
            return None;
        }
        let start = *idx;
        *idx += 1;
        let mut has_escape = false;
        while *idx < data.len() {
            match data[*idx] {
                b'\\' => {
                    has_escape = true;
                    *idx += 2;
                }
                b'"' => {
                    let end = *idx;
                    *idx += 1;
                    if !has_escape {
                        return std::str::from_utf8(&data[start + 1..end])
                            .ok()
                            .map(str::to_owned);
                    }
                    return serde_json::from_slice::<String>(&data[start..=end]).ok();
                }
                _ => *idx += 1,
            }
        }
        None
    };

    skip_ws(&mut i);
    if i >= data.len() || data[i] != b'{' {
        return (None, None, None, None);
    }
    i += 1;

    let mut resource_type: Option<String> = None;
    let mut url: Option<String> = None;
    let mut version: Option<String> = None;
    let mut content: Option<String> = None;

    while i < data.len() {
        skip_ws(&mut i);
        if i >= data.len() {
            break;
        }
        if data[i] == b'}' {
            break;
        }
        if data[i] == b',' {
            i += 1;
            continue;
        }
        let Some(key) = read_json_string(&mut i) else {
            break;
        };
        skip_ws(&mut i);
        if i >= data.len() || data[i] != b':' {
            break;
        }
        i += 1;
        skip_ws(&mut i);
        if i >= data.len() {
            break;
        }

        let want = matches!(
            key.as_str(),
            "resourceType" | "url" | "version" | "content"
        );
        match data[i] {
            b'"' => {
                let Some(val) = read_json_string(&mut i) else {
                    break;
                };
                if want {
                    match key.as_str() {
                        "resourceType" if resource_type.is_none() => resource_type = Some(val),
                        "url" if url.is_none() => url = Some(val),
                        "version" if version.is_none() => version = Some(val),
                        "content" if content.is_none() => content = Some(val),
                        _ => {}
                    }
                    // If we found resourceType and it's not one of SD/VS/CS, stop immediately!
                    if let Some(rt) = resource_type.as_deref() {
                        if !matches!(rt, "StructureDefinition" | "ValueSet" | "CodeSystem") {
                            break;
                        }
                        if rt != "CodeSystem" && url.is_some() && version.is_some() {
                            break;
                        }
                        if rt == "CodeSystem"
                            && url.is_some()
                            && version.is_some()
                            && content.is_some()
                        {
                            break;
                        }
                    }
                }
            }
            b'{' | b'[' => {
                // Skip nested value
                let mut depth = 0usize;
                let mut in_str = false;
                while i < data.len() {
                    let b = data[i];
                    i += 1;
                    if in_str {
                        if b == b'\\' {
                            i += 1;
                        } else if b == b'"' {
                            in_str = false;
                        }
                    } else {
                        match b {
                            b'"' => in_str = true,
                            b'{' | b'[' => depth += 1,
                            b'}' | b']' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                if depth != 0 {
                    break;
                }
            }
            _ => {
                while i < data.len() && !matches!(data[i], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n') {
                    i += 1;
                }
            }
        }
    }

    (resource_type, url, version, content)
}

/// Peek `content` field of a CodeSystem file if `.index.json` omitted it.
fn peek_cs_content(path: &Path) -> Option<String> {
    scan_json_header(path).and_then(|(_, _, _, c)| c)
}

pub fn load_catalog(root_spec: &str, packages_dir: &Path) -> Result<PackageCatalog, String> {
    let (root_id, root_ver) = root_spec
        .split_once('#')
        .ok_or_else(|| format!("Expected pkg#version, got {root_spec}"))?;

    let mut visited_ids: HashMap<String, String> = HashMap::new();
    let mut packages: Vec<PackageMeta> = Vec::new();
    let mut missing_deps: Vec<String> = Vec::new();
    let mut queue: VecDeque<(String, String, usize)> = VecDeque::new();
    queue.push_back((root_id.to_string(), root_ver.to_string(), 0));

    while let Some((pkg_id, ver, depth)) = queue.pop_front() {
        if visited_ids.contains_key(&pkg_id) {
            continue;
        }
        let (pdir_opt, resolved_label) = resolve_pkg_dir(&pkg_id, &ver, packages_dir);
        let Some(pdir) = pdir_opt else {
            missing_deps.push(resolved_label.clone());
            visited_ids.insert(pkg_id, resolved_label);
            continue;
        };

        let resolved_spec = pdir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&pkg_id)
            .to_string();
        visited_ids.insert(pkg_id.clone(), resolved_spec.clone());

        let manifest_path = pdir.join("package").join("package.json");
        let manifest_bytes = fs::read(&manifest_path)
            .map_err(|e| format!("Failed reading {}: {e}", manifest_path.display()))?;
        let manifest_val: Value = serde_json::from_slice(&manifest_bytes)
            .map_err(|e| format!("Failed parsing {}: {e}", manifest_path.display()))?;
        let manifest_minified = serde_json::to_string(&manifest_val)
            .map_err(|e| format!("Failed minifying manifest: {e}"))?;
        let manifest: PackageManifest = serde_json::from_value(manifest_val)
            .map_err(|e| format!("Invalid manifest {}: {e}", manifest_path.display()))?;

        let fhir_version = manifest
            .fhir_versions
            .as_ref()
            .and_then(|v| v.first())
            .cloned()
            .unwrap_or_else(|| "4.0.1".to_string());

        let pkg_idx = packages.len();
        let resolved_ver = manifest.version.clone().unwrap_or_else(|| {
            resolved_spec
                .split_once('#')
                .map(|(_, v)| v.to_string())
                .unwrap_or_else(|| ver.clone())
        });
        let actual_id = manifest.name.clone().unwrap_or_else(|| pkg_id.clone());

        packages.push(PackageMeta {
            pkg_idx,
            id: actual_id,
            version: resolved_ver,
            requested: format!("{pkg_id}#{ver}"),
            resolved: resolved_spec,
            note: resolved_label,
            depth,
            is_core: is_core_pkg(&pkg_id),
            is_root: depth == 0,
            fhir_version,
            canonical: manifest.canonical,
            title: manifest.title,
            dir: pdir,
            manifest_minified,
        });

        if let Some(deps) = manifest.dependencies {
            for (dep_id, dep_ver_val) in deps {
                if !visited_ids.contains_key(&dep_id) {
                    let dep_ver = match dep_ver_val {
                        Value::String(s) => s,
                        other => other.to_string(),
                    };
                    queue.push_back((dep_id, dep_ver, depth + 1));
                }
            }
        }
    }

    let mut sds: HashMap<String, ResourceRef> = HashMap::new();
    let mut vss: HashMap<String, ResourceRef> = HashMap::new();
    let mut css: HashMap<String, ResourceRef> = HashMap::new();

    for pkg in &packages {
        let pkg_dir = pkg.dir.join("package");
        let index_path = pkg_dir.join(".index.json");
        let mut indexed_via_index_json = false;

        if index_path.is_file() {
            if let Ok(file) = File::open(&index_path) {
                let reader = BufReader::new(file);
                if let Ok(idx) = serde_json::from_reader::<_, IndexJson>(reader) {
                    if let Some(mut files) = idx.files {
                        if !files.is_empty() {
                            indexed_via_index_json = true;
                            // Deterministic order by filename (matching sorted directory iteration)
                            files.sort_by(|a, b| a.filename.cmp(&b.filename));
                            for entry in files {
                                let (Some(filename), Some(rt), Some(url)) =
                                    (entry.filename, entry.resource_type, entry.url)
                                else {
                                    continue;
                                };
                                if !matches!(
                                    rt.as_str(),
                                    "StructureDefinition" | "ValueSet" | "CodeSystem"
                                ) {
                                    continue;
                                }
                                let path = pkg_dir.join(&filename);
                                if !path.is_file() {
                                    continue;
                                }
                                register_resource(
                                    &mut sds,
                                    &mut vss,
                                    &mut css,
                                    pkg,
                                    filename,
                                    path,
                                    &rt,
                                    url,
                                    entry.version,
                                    entry.content,
                                );
                            }
                        }
                    }
                }
            }
        }

        if !indexed_via_index_json {
            let mut entries: Vec<PathBuf> = fs::read_dir(&pkg_dir)
                .map_err(|e| format!("Failed reading {}: {e}", pkg_dir.display()))?
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension().and_then(|e| e.to_str()) == Some("json")
                        && !matches!(
                            p.file_name().and_then(|s| s.to_str()),
                            Some("package.json" | ".index.json")
                        )
                })
                .collect();
            entries.sort();

            for path in entries {
                let Some(filename) = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(str::to_owned)
                else {
                    continue;
                };
                if let Some((rt, url, version, content)) = scan_json_header(&path) {
                    if matches!(
                        rt.as_str(),
                        "StructureDefinition" | "ValueSet" | "CodeSystem"
                    ) {
                        register_resource(
                            &mut sds,
                            &mut vss,
                            &mut css,
                            pkg,
                            filename,
                            path,
                            &rt,
                            url,
                            version,
                            content,
                        );
                    }
                }
            }
        }
    }

    Ok(PackageCatalog {
        root_spec: root_spec.to_string(),
        packages,
        missing_deps,
        sds,
        vss,
        css,
    })
}

#[allow(clippy::too_many_arguments)]
fn register_resource(
    sds: &mut HashMap<String, ResourceRef>,
    vss: &mut HashMap<String, ResourceRef>,
    css: &mut HashMap<String, ResourceRef>,
    pkg: &PackageMeta,
    filename: String,
    path: PathBuf,
    rt: &str,
    url: String,
    _version: Option<String>,
    mut content: Option<String>,
) {
    match rt {
        "StructureDefinition" => {
            sds.entry(url).or_insert_with(|| ResourceRef {
                pkg_idx: pkg.pkg_idx,
                is_root: pkg.is_root,
                filename,
                path,
                content: None,
            });
        }
        "ValueSet" => {
            vss.entry(url).or_insert_with(|| ResourceRef {
                pkg_idx: pkg.pkg_idx,
                is_root: pkg.is_root,
                filename,
                path,
                content: None,
            });
        }
        "CodeSystem" => {
            if let Some(existing) = css.get_mut(&url) {
                if existing.content.is_none() {
                    existing.content = peek_cs_content(&existing.path);
                }
                if existing.content.as_deref() != Some("complete") {
                    if content.is_none() {
                        content = peek_cs_content(&path);
                    }
                    if content.as_deref() == Some("complete") {
                        *existing = ResourceRef {
                            pkg_idx: pkg.pkg_idx,
                            is_root: pkg.is_root,
                            filename,
                            path,
                            content,
                        };
                    }
                }
            } else {
                css.insert(
                    url,
                    ResourceRef {
                        pkg_idx: pkg.pkg_idx,
                        is_root: pkg.is_root,
                        filename,
                        path,
                        content,
                    },
                );
            }
        }
        _ => {}
    }
}
