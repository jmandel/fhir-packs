//! Target/preset and edition selection mirroring `cli/src/index.mjs::resolveComposeSpec`.

use fhir_wasm_sqlite_runner::native::{
    ClockPolicy, ComposeRequest, EditionSelection, RegistrySnapshot,
};

#[derive(Debug, Clone)]
pub struct ResolvedTarget {
    pub preset_id: Option<String>,
    pub label: String,
    pub request: ComposeRequest,
}

/// Parse `--editions` flag value into an `EditionSelection`.
/// - `None`: use preset defaults if present, else `none`
/// - `Some("none")` or `Some("")`: `none`
/// - `Some("default")`: `default`
/// - `Some("sct-us,loinc,rxnorm")`: `explicit`
pub fn normalize_editions(
    opt: Option<&str>,
    preset_defaults: Option<&[String]>,
) -> EditionSelection {
    match opt {
        None => match preset_defaults {
            Some(d) if !d.is_empty() => EditionSelection {
                mode: "explicit".into(),
                r#use: d.to_vec(),
            },
            _ => EditionSelection::default(),
        },
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
                return EditionSelection {
                    mode: "none".into(),
                    r#use: vec![],
                };
            }
            if trimmed.eq_ignore_ascii_case("default") {
                return EditionSelection {
                    mode: "default".into(),
                    r#use: vec![],
                };
            }
            let list: Vec<String> = trimmed
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if list.is_empty() || (list.len() == 1 && list[0].eq_ignore_ascii_case("none")) {
                EditionSelection {
                    mode: "none".into(),
                    r#use: vec![],
                }
            } else if list.len() == 1 && list[0].eq_ignore_ascii_case("default") {
                EditionSelection {
                    mode: "default".into(),
                    r#use: vec![],
                }
            } else {
                EditionSelection {
                    mode: "explicit".into(),
                    r#use: list,
                }
            }
        }
    }
}

pub fn resolve_compose_spec(
    snapshot: &RegistrySnapshot,
    target: &str,
    release_override: Option<&str>,
    editions_opt: Option<&str>,
    language: &str,
    clock_epoch: u64,
    allow_ci: bool,
) -> Result<ResolvedTarget, String> {
    let key = target.trim();
    if key.is_empty() {
        return Err("EMPTY_ROOTS: At least one root package or preset is required".into());
    }

    let mut preset = snapshot.presets.iter().find(|p| p.id == key);
    if preset.is_none() && key.contains('+') {
        let dashed = key.replace('+', "-");
        preset = snapshot.presets.iter().find(|p| p.id == dashed);
    }
    if preset.is_none() {
        preset = snapshot.presets.iter().find(|p| {
            if p.roots.len() != 1 {
                return false;
            }
            p.roots[0]
                .split_once('#')
                .is_some_and(|(_, ver)| format!("{}-{ver}", p.id) == key)
        });
    }

    let roots: Vec<String> = if let Some(p) = preset {
        p.roots.clone()
    } else if key.contains('#') || key.contains('@') || key.contains(',') {
        key.split(',')
            .map(|s| s.trim().replace('@', "#"))
            .filter(|s| !s.is_empty())
            .collect()
    } else if snapshot.pkg_ids.iter().any(|id| id == key) {
        vec![format!("{key}#latest")]
    } else {
        return Err(format!(
            "UNKNOWN_PRESET_OR_ROOT: '{key}' not found in registry snapshot presets or packages"
        ));
    };

    if roots.is_empty() {
        return Err("EMPTY_ROOTS: At least one root package or preset is required".into());
    }

    let release = release_override
        .map(str::to_owned)
        .or_else(|| preset.map(|p| p.release.clone()))
        .unwrap_or_else(|| "R4".into());
    let editions = normalize_editions(
        editions_opt,
        preset.map(|p| p.default_editions.as_slice()),
    );
    let label = preset
        .map(|p| p.label.clone())
        .unwrap_or_else(|| roots.join(" + "));

    Ok(ResolvedTarget {
        preset_id: preset.map(|p| p.id.clone()),
        label,
        request: ComposeRequest {
            roots,
            release,
            editions,
            language: language.to_owned(),
            clock: ClockPolicy::Fixed { epoch: clock_epoch },
            allow_ci,
        },
    })
}
