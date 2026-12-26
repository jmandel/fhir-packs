use crate::Result;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
};

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub format: u32,
    pub release: String,
    pub roots: Vec<String>,
    #[serde(default = "english")]
    pub language: String,
    pub clock: Option<u64>,
    #[serde(default)]
    pub sources: Sources,
    #[serde(default)]
    pub packages: BTreeMap<String, Package>,
    #[serde(default)]
    pub editions: BTreeMap<String, Edition>,
    #[serde(default)]
    pub serve: Serve,
}
fn english() -> String {
    "en".into()
}
#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Sources {
    pub packs: String,
    pub npm: String,
    pub default: String,
}
impl Default for Sources {
    fn default() -> Self {
        Self {
            packs: crate::trust::DEFAULT_BASE_URL.into(),
            npm: "https://packages.fhir.org".into(),
            default: "packs".into(),
        }
    }
}
#[derive(Default, Clone, Serialize, Deserialize, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Package {
    pub source: Option<String>,
    pub archive: Option<PathBuf>,
    pub path: Option<PathBuf>,
    pub sha256: Option<String>,
}
#[derive(Default, Clone, Serialize, Deserialize, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Edition {
    pub source: Option<String>,
    pub version: Option<String>,
    pub path: Option<PathBuf>,
    pub sha256: Option<String>,
}
#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Serve {
    pub listen: SocketAddr,
    pub workers: usize,
    pub queue: usize,
    pub network: String,
}
impl Default for Serve {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:8080".parse().unwrap(),
            workers: 1,
            queue: 64,
            network: "deny".into(),
        }
    }
}
pub fn exact(coord: &str) -> Result<(&str, &str)> {
    let (id, v) = coord.split_once('#').ok_or("expected id#version")?;
    for part in [id, v] {
        if part.is_empty()
            || part.starts_with('.')
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_+".contains(&b))
        {
            return Err(format!("invalid coordinate {coord}").into());
        }
    }
    if matches!(v, "latest" | "current") || v.split('.').any(|s| s.eq_ignore_ascii_case("x")) {
        return Err(format!("expected exact version: {coord}").into());
    }
    Ok((id, v))
}
impl Intent {
    pub fn read(path: &Path) -> Result<Self> {
        let s: Self = toml::from_str(&fs::read_to_string(path)?)?;
        if s.format != 1
            || s.roots.is_empty()
            || !matches!(s.release.as_str(), "R3" | "R4" | "R4B" | "R5" | "R6")
            || s.clock == Some(0)
            || s.language.len() > 64
            || s.language
                .split('-')
                .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_alphanumeric()))
            || s.roots
                .iter()
                .any(|r| !r.contains('#') || r.contains(char::is_whitespace))
            || s.serve.workers == 0
            || s.serve.queue == 0
            || !matches!(s.serve.network.as_str(), "deny" | "allow")
            || !matches!(s.sources.default.as_str(), "packs" | "npm" | "local")
        {
            return Err("invalid fhir.toml format, release, roots, language, clock, sources or serve settings".into());
        }
        for (k, p) in &s.packages {
            exact(k)?;
            if p.path.is_some()
                && (p.archive.is_some() || p.source.as_deref().is_some_and(|v| v != "local"))
                || p.archive.is_some() && p.source.as_deref().is_some_and(|v| v != "npm")
                || !matches!(p.source.as_deref(), None | Some("local" | "npm" | "packs"))
                || p.source.as_deref() == Some("local") && p.path.is_none()
            {
                return Err(format!("ambiguous package source {k}").into());
            }
        }
        for (k, e) in &s.editions {
            if k.is_empty()
                || k.contains('#')
                || e.path.is_some() && e.source.is_some()
                || e.source.as_deref().is_some_and(|v| {
                    v != "packs" && (!v.starts_with("https://") || e.sha256.is_none())
                })
            {
                return Err(format!("invalid edition origin {k}").into());
            }
        }
        for hash in s
            .packages
            .values()
            .filter_map(|p| p.sha256.as_ref())
            .chain(s.editions.values().filter_map(|e| e.sha256.as_ref()))
        {
            crate::check_sha(hash)?
        }
        Ok(s)
    }
    pub fn digest(&self) -> Result<String> {
        let mut value = serde_json::to_value(self)?;
        value.as_object_mut().unwrap().remove("serve");
        Ok(pack_trust::sha256_hex(&serde_json::to_vec(&value)?))
    }
}
/// Only losslessly representable deployment inputs are imported.
pub fn import(path: &Path, release: &str) -> Result<String> {
    #[derive(Deserialize, Default)]
    #[serde(default, deny_unknown_fields)]
    struct Legacy {
        listen: Option<SocketAddr>,
        workers: Option<usize>,
        queue: Option<usize>,
        resources: Vec<serde_json::Value>,
        editions: Vec<serde_json::Value>,
    }
    let m: Legacy =
        serde_json::from_slice(&fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?)?;
    let mut s = Intent {
        format: 1,
        release: release.into(),
        roots: vec![],
        language: english(),
        clock: None,
        sources: Default::default(),
        packages: Default::default(),
        editions: Default::default(),
        serve: Default::default(),
    };
    if let Some(w) = m.workers {
        s.serve.workers = w
    }
    if let Some(q) = m.queue {
        s.serve.queue = q
    }
    if let Some(l) = m.listen {
        s.serve.listen = l
    }
    let input = |v: serde_json::Value| -> Result<(PathBuf, Option<String>)> {
        if let Some(o) = v.as_object()
            && o.keys().any(|k| k != "path" && k != "sha256")
        {
            return Err("unsupported legacy override or receipt".into());
        }
        Ok((
            path.parent()
                .unwrap()
                .join(
                    v.as_str()
                        .or_else(|| v["path"].as_str())
                        .ok_or("missing path")?,
                )
                .canonicalize()?,
            v["sha256"].as_str().map(String::from),
        ))
    };
    for v in m.resources {
        let (p, sha256) = input(v)?;
        let file = if p.join("package.json").exists() {
            p.join("package.json")
        } else {
            p.join("package/package.json")
        };
        let j: serde_json::Value = serde_json::from_slice(&fs::read(file)?)?;
        let key = format!(
            "{}#{}",
            j["name"].as_str().ok_or("missing name")?,
            j["version"].as_str().ok_or("missing version")?
        );
        s.roots.push(key.clone());
        s.packages.insert(
            key,
            Package {
                path: Some(p),
                sha256,
                ..Default::default()
            },
        );
    }
    for (i, v) in m.editions.into_iter().enumerate() {
        let (p, sha256) = input(v)?;
        s.editions.insert(
            format!("edition-{i}"),
            Edition {
                path: Some(p),
                sha256,
                ..Default::default()
            },
        );
    }
    if s.roots.is_empty() {
        return Err("conversion requires package directories".into());
    }
    Ok(toml::to_string_pretty(&s)?)
}
