//! FHIRsmith `library.yml` and `config.json` parsers.

use super::{BinaryKind, Result, validate_safe_segment};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

/// Structured representation of a parsed `library.yml` source line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibrarySource {
    pub raw: String,
    pub source_type: String,
    pub details: String,
    pub is_default: bool,
    #[serde(default)]
    pub named_only: bool,
    pub prefix: Option<String>,
    pub kind: LibrarySourceKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LibrarySourceKind {
    Binary {
        kind: BinaryKind,
        /// Primary filename plus any `|`-separated fallback filenames (e.g. `cpt:full.db|fragment.db`).
        candidates: Vec<String>,
    },
    Npm {
        package_id: String,
        version: Option<String>,
        cs_only: bool,
    },
    UrlPackage {
        url: String,
        cs_only: bool,
    },
    Internal {
        name: String,
    },
    Ucum {
        path: String,
    },
    File {
        path: String,
    },
    Folder {
        path: String,
    },
    Ocl {
        details: String,
    },
    Other {
        source_type: String,
        details: String,
    },
}

/// Parsed FHIRsmith `library.yml` file.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LibraryConfig {
    pub base_url: Option<String>,
    pub sources: Vec<LibrarySource>,
    pub ignored: Vec<String>,
    pub ocl: BTreeMap<String, String>,
}

/// Endpoint entry from FHIRsmith `config.json` (`modules.tx.endpoints`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FhirsmithEndpoint {
    pub path: String,
    pub fhir_version: String,
    pub context: Option<String>,
}

/// Parsed FHIRsmith `config.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FhirsmithConfig {
    pub config_path: PathBuf,
    pub library_source: PathBuf,
    pub terminology_cache: Option<PathBuf>,
    pub endpoints: Vec<FhirsmithEndpoint>,
    pub port: Option<u16>,
    pub closure_enabled: Option<bool>,
    pub errors_for_invalid_codes: Option<bool>,
}

/// Validates a FHIRsmith id prefix (`tx/library/resource-ids.js` / `src/manifest.rs`).
pub fn is_valid_id_space(space: &str) -> bool {
    !space.is_empty()
        && space.len() <= 32
        && space
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'.')
        && !matches!(space, "core" | "x")
}

/// Strips a YAML `#` comment while preserving `#` inside quotes or embedded in tokens
/// (such as `urn:iso:std:iso:3166#20210120` or `npm:hl7.terminology#7.5.0=tho`).
fn strip_yaml_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
        } else if in_double {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
        } else {
            match b {
                b'\'' => in_single = true,
                b'"' => in_double = true,
                b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => {
                    return &line[..i];
                }
                _ => {}
            }
        }
        i += 1;
    }
    line
}

fn unquote_yaml_scalar(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        return trimmed[1..trimmed.len() - 1].replace("''", "'");
    }
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        return out;
    }
    trimmed.to_string()
}

/// Parses a single FHIRsmith `library.yml` source line of the form `type[!]:details[=prefix]`.
pub fn parse_library_source(raw: &str) -> Result<LibrarySource> {
    let trimmed = raw.trim();
    let Some(colon) = trimmed.find(':') else {
        return Err(format!("Invalid library source (missing ':'): '{trimmed}'"));
    };

    let mut source_type = trimmed[..colon].trim().to_string();
    let mut details = trimmed[colon + 1..].trim().to_string();

    let mut is_default = false;
    let mut named_only = false;
    while let Some(last) = source_type.chars().last() {
        match last {
            '!' => {
                source_type.pop();
                is_default = true;
            }
            '?' => {
                source_type.pop();
                named_only = true;
            }
            _ => break,
        }
    }
    if is_default && named_only {
        return Err(format!(
            "Invalid library source '{trimmed}': a source is either the default (!) or used only when named (?), not both"
        ));
    }
    if named_only && source_type == "internal" {
        return Err(format!(
            "Invalid library source '{trimmed}': '?' doesn't apply to the internal code systems"
        ));
    }

    if source_type.is_empty() {
        return Err(format!("Invalid library source (empty type): '{trimmed}'"));
    }

    // Parse optional `=prefix` after the last '=' (following tx/library.js #parseSource),
    // while avoiding splitting OCL `key=value` pipe-delimited options.
    let mut prefix = None;
    let is_ocl_with_opts = source_type == "ocl" && details.contains('|');
    if !is_ocl_with_opts && let Some(eq_idx) = details.rfind('=') {
        let candidate_prefix = details[eq_idx + 1..].trim();
        let allow_split = if source_type == "url" || source_type == "url/cs" {
            is_valid_id_space(candidate_prefix)
        } else {
            true
        };
        if allow_split {
            if !is_valid_id_space(candidate_prefix) {
                return Err(format!(
                    "Invalid id prefix '{candidate_prefix}' in library source '{trimmed}'"
                ));
            }
            prefix = Some(candidate_prefix.to_string());
            details = details[..eq_idx].trim().to_string();
        }
    }

    let kind = if let Some(bin_kind) = BinaryKind::from_source_type(&source_type) {
        let candidates: Vec<String> = details
            .split('|')
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect();
        if candidates.is_empty() {
            return Err(format!(
                "Binary source '{trimmed}' must specify at least one file"
            ));
        }
        LibrarySourceKind::Binary {
            kind: bin_kind,
            candidates,
        }
    } else {
        match source_type.as_str() {
            "npm" | "npm/cs" => {
                let cs_only = source_type == "npm/cs";
                let (package_id, version) = match details.split_once('#') {
                    Some((id, ver)) => (
                        id.trim().to_string(),
                        Some(ver.trim().to_string()).filter(|v| !v.is_empty()),
                    ),
                    None => (details.clone(), None),
                };
                validate_safe_segment("npm package id", &package_id)?;
                if let Some(ref v) = version {
                    validate_safe_segment("npm package version", v)?;
                }
                LibrarySourceKind::Npm {
                    package_id,
                    version,
                    cs_only,
                }
            }
            "url" | "url/cs" => LibrarySourceKind::UrlPackage {
                url: details.clone(),
                cs_only: source_type == "url/cs",
            },
            "internal" => LibrarySourceKind::Internal {
                name: details.clone(),
            },
            "ucum" => LibrarySourceKind::Ucum {
                path: details.clone(),
            },
            "file" => LibrarySourceKind::File {
                path: details.clone(),
            },
            "folder" => LibrarySourceKind::Folder {
                path: details.clone(),
            },
            "ocl" => LibrarySourceKind::Ocl {
                details: details.clone(),
            },
            _ => LibrarySourceKind::Other {
                source_type: source_type.clone(),
                details: details.clone(),
            },
        }
    };

    Ok(LibrarySource {
        raw: trimmed.to_string(),
        source_type,
        details,
        is_default,
        named_only,
        prefix,
        kind,
    })
}

/// Parses a FHIRsmith `library.yml` document from a string in pure Rust.
pub fn parse_library_yml_str(content: &str) -> Result<LibraryConfig> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        None,
        Base,
        Sources,
        Ignored,
        Ocl,
        Other,
    }

    let mut cfg = LibraryConfig::default();
    let mut section = Section::None;
    let mut seen_prefixes: HashMap<String, String> = HashMap::new();

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let cleaned = strip_yaml_comment(raw_line).trim_end();
        if cleaned.trim().is_empty() {
            continue;
        }

        let indent = cleaned
            .bytes()
            .take_while(|b| *b == b' ' || *b == b'\t')
            .count();
        let trimmed = cleaned.trim();

        if indent == 0 && !trimmed.starts_with('-') {
            if let Some((key, rest)) = trimmed.split_once(':') {
                let key = key.trim();
                let val = rest.trim();
                section = match key {
                    "base" => {
                        if !val.is_empty() && !val.starts_with('{') {
                            cfg.base_url = Some(unquote_yaml_scalar(val));
                        }
                        Section::Base
                    }
                    "sources" => Section::Sources,
                    "ignored" => Section::Ignored,
                    "ocl" => Section::Ocl,
                    _ => Section::Other,
                };
                continue;
            }
            return Err(format!(
                "library.yml line {line_no}: unexpected line '{trimmed}'"
            ));
        }

        match section {
            Section::Base => {
                if let Some((key, rest)) = trimmed.split_once(':')
                    && key.trim() == "url"
                {
                    let val = unquote_yaml_scalar(rest);
                    if !val.is_empty() {
                        cfg.base_url = Some(val);
                    }
                }
            }
            Section::Sources => {
                if let Some(item) = trimmed.strip_prefix('-') {
                    let val = unquote_yaml_scalar(item);
                    if !val.is_empty() {
                        let parsed = parse_library_source(&val)
                            .map_err(|e| format!("library.yml line {line_no}: {e}"))?;
                        if let Some(ref pfx) = parsed.prefix {
                            if let Some(prev) = seen_prefixes.get(pfx) {
                                return Err(format!(
                                    "library.yml line {line_no}: duplicate id prefix '{pfx}' (used by '{prev}' and '{}')",
                                    parsed.raw
                                ));
                            }
                            seen_prefixes.insert(pfx.clone(), parsed.raw.clone());
                        }
                        cfg.sources.push(parsed);
                    }
                }
            }
            Section::Ignored => {
                if let Some(item) = trimmed.strip_prefix('-') {
                    let val = unquote_yaml_scalar(item);
                    if !val.is_empty() {
                        cfg.ignored.push(val);
                    }
                }
            }
            Section::Ocl => {
                if let Some((key, rest)) = trimmed.split_once(':') {
                    let k = unquote_yaml_scalar(key);
                    let v = unquote_yaml_scalar(rest);
                    if !k.is_empty() {
                        cfg.ocl.insert(k, v);
                    }
                }
            }
            Section::None | Section::Other => {}
        }
    }

    Ok(cfg)
}

/// Reads and parses a FHIRsmith `library.yml` file from disk.
pub fn parse_library_yml(path: &Path) -> Result<LibraryConfig> {
    let content = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read library.yml {}: {e}", path.display()))?;
    parse_library_yml_str(&content)
}

fn resolve_relative(base: &Path, raw: &str) -> PathBuf {
    let p = PathBuf::from(raw);
    if p.is_absolute() { p } else { base.join(p) }
}

/// Parses a FHIRsmith `config.json` from a JSON string, resolving relative paths against `base_dir`.
pub fn parse_fhirsmith_config_str(
    content: &str,
    config_path: &Path,
    base_dir: &Path,
) -> Result<FhirsmithConfig> {
    let root: Value = serde_json::from_str(content).map_err(|e| {
        format!(
            "Failed to parse FHIRsmith config {}: {e}",
            config_path.display()
        )
    })?;

    let tx = root
        .get("modules")
        .and_then(|m| m.get("tx"))
        .unwrap_or(&root);

    let library_raw = tx
        .get("librarySource")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            format!(
                "FHIRsmith config {} is missing modules.tx.librarySource",
                config_path.display()
            )
        })?;
    let library_source = resolve_relative(base_dir, library_raw);

    let terminology_cache = tx
        .get("terminologyCache")
        .or_else(|| tx.get("cacheFolder"))
        .and_then(Value::as_str)
        .map(|s| resolve_relative(base_dir, s))
        .or_else(|| {
            root.get("dataDir")
                .or_else(|| root.get("server").and_then(|s| s.get("dataDir")))
                .and_then(Value::as_str)
                .map(|s| resolve_relative(base_dir, s).join("terminology-cache"))
        })
        .or_else(|| {
            let candidate = base_dir.join("terminology-cache");
            candidate.is_dir().then_some(candidate)
        });

    let mut endpoints = Vec::new();
    if let Some(arr) = tx.get("endpoints").and_then(Value::as_array) {
        for ep in arr {
            let Some(ep_path) = ep.get("path").and_then(Value::as_str) else {
                continue;
            };
            let fhir_version = ep
                .get("fhirVersion")
                .and_then(Value::as_str)
                .unwrap_or("4.0")
                .to_string();
            let context = ep
                .get("context")
                .and_then(Value::as_str)
                .map(str::to_string);
            endpoints.push(FhirsmithEndpoint {
                path: ep_path.to_string(),
                fhir_version,
                context,
            });
        }
    }

    let port = root
        .get("server")
        .and_then(|s| s.get("port"))
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok());

    let closure_enabled = tx
        .get("closure")
        .and_then(|c| c.get("enabled"))
        .and_then(Value::as_bool);

    let errors_for_invalid_codes = tx.get("errorsForInvalidCodes").and_then(Value::as_bool);

    Ok(FhirsmithConfig {
        config_path: config_path.to_path_buf(),
        library_source,
        terminology_cache,
        endpoints,
        port,
        closure_enabled,
        errors_for_invalid_codes,
    })
}

/// Reads and parses a FHIRsmith `config.json` file from disk.
pub fn parse_fhirsmith_config(path: &Path) -> Result<FhirsmithConfig> {
    let content = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read FHIRsmith config {}: {e}", path.display()))?;
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    parse_fhirsmith_config_str(&content, path, base_dir)
}
