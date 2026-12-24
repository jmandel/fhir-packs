//! Deterministic tag and dependency version resolution against a frozen `RegistrySnapshot`.

use crate::types::ComposeError;
use pack_trust::{RegistrySnapshot, RegistryVersionRow};

/// Parse a strict stable SemVer triple `MAJOR.MINOR.PATCH` (no prerelease/build suffix).
pub fn parse_semver_triple(v: &str) -> Option<(u64, u64, u64)> {
    if v.contains('-') || v.contains('+') {
        return None;
    }
    let mut parts = v.split('.');
    let maj = parts.next()?.parse::<u64>().ok()?;
    let min = parts.next()?.parse::<u64>().ok()?;
    let pat = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((maj, min, pat))
}

pub fn is_valid_semver_stable(v: &str) -> bool {
    parse_semver_triple(v).is_some()
}

fn parse_patch_wildcard(spec: &str) -> Option<(u64, u64)> {
    let prefix = spec.strip_suffix(".x")?;
    let mut parts = prefix.split('.');
    let maj = parts.next()?.parse::<u64>().ok()?;
    let min = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((maj, min))
}

fn contains_unsupported_range_syntax(spec: &str) -> bool {
    spec.is_empty()
        || spec.contains('*')
        || spec.contains('^')
        || spec.contains('~')
        || spec.contains('>')
        || spec.contains('<')
        || spec.contains('=')
        || spec.contains(',')
        || spec.chars().any(char::is_whitespace)
}

fn find_pkg_id_idx(snap: &RegistrySnapshot, pkg_id: &str) -> Option<u32> {
    snap.pkg_ids
        .binary_search_by(|s| s.as_str().cmp(pkg_id))
        .ok()
        .or_else(|| snap.pkg_ids.iter().position(|s| s == pkg_id))
        .map(|i| i as u32)
}

/// Resolve a package coordinate (`pkg_id`, `spec`) against a frozen `RegistrySnapshot`.
///
/// Supports:
/// - Exact `pkg#ver`
/// - `pkg#latest` -> stable `latestIdx`
/// - `pkg#current` -> `currentIdx` ONLY when `allow_ci == true`
/// - `pkg#X.Y.x` -> highest stable matching SemVer patch `(X, Y, Z)`
/// - Caret and tilde with stable triple bounds (including zero-major caret rules).
///
/// Rejects unknown ranges, ambiguous coordinates, missing packages/versions, non-ok status,
/// and incompatible release families.
pub fn resolve_tag_in_snapshot<'a>(
    snap: &'a RegistrySnapshot,
    pkg_id: &str,
    spec: &str,
    release: &str,
    allow_ci: bool,
) -> Result<(usize, &'a RegistryVersionRow), ComposeError> {
    if pkg_id.is_empty() || spec.is_empty() {
        return Err(ComposeError::new(
            "INVALID_COORD",
            format!("Empty package id or version spec in '{pkg_id}#{spec}'"),
        ));
    }

    let id_idx = find_pkg_id_idx(snap, pkg_id).ok_or_else(|| {
        ComposeError::new(
            "UNKNOWN_PACKAGE",
            format!("Package '{pkg_id}' not found in registry snapshot"),
        )
    })?;
    let pkg_row = snap.packages.iter().find(|p| p.id_idx == id_idx);

    if spec == "latest" {
        let Some(pkg) = pkg_row else {
            return Err(ComposeError::new(
                "UNKNOWN_PACKAGE",
                format!("Package metadata row missing for '{pkg_id}'"),
            ));
        };
        let Some(li) = pkg.latest_idx else {
            return Err(ComposeError::new(
                "NO_LATEST_VERSION",
                format!("Package '{pkg_id}' has no stable latest version in snapshot"),
            ));
        };
        let v = snap.versions.get(li as usize).ok_or_else(|| {
            ComposeError::new(
                "CORRUPT_REGISTRY",
                format!("latestIdx {li} out of range for '{pkg_id}'"),
            )
        })?;
        validate_resolved_version(pkg_id, spec, v, release, false)?;
        return Ok((li as usize, v));
    }

    if spec == "current" {
        if !allow_ci {
            return Err(ComposeError::new(
                "CI_NOT_ALLOWED",
                format!(
                    "Package '{pkg_id}#current' requires explicit allowCI=true opt-in"
                ),
            ));
        }
        let Some(pkg) = pkg_row else {
            return Err(ComposeError::new(
                "UNKNOWN_PACKAGE",
                format!("Package metadata row missing for '{pkg_id}'"),
            ));
        };
        let Some(ci) = pkg.current_idx else {
            return Err(ComposeError::new(
                "NO_CURRENT_VERSION",
                format!("Package '{pkg_id}' has no CI current build in snapshot"),
            ));
        };
        let v = snap.versions.get(ci as usize).ok_or_else(|| {
            ComposeError::new(
                "CORRUPT_REGISTRY",
                format!("currentIdx {ci} out of range for '{pkg_id}'"),
            )
        })?;
        validate_resolved_version(pkg_id, spec, v, release, true)?;
        return Ok((ci as usize, v));
    }

    let wildcard = parse_patch_wildcard(spec);
    let bound = spec.strip_prefix(['^', '~']).and_then(parse_semver_triple);
    if wildcard.is_some() || bound.is_some() {
        let mut best: Option<((u64, u64, u64), usize, &RegistryVersionRow)> = None;
        let mut saw_wrong_release = false;
        for (idx, v) in snap.versions.iter().enumerate() {
            if v.id_idx != id_idx || !matches!(v.channel.as_str(), "stable" | "published") || v.status != "ok" {
                continue;
            }
            let Some((vmaj, vmin, vpat)) = parse_semver_triple(&v.version) else {
                continue;
            };
            if let Some((a, b, c)) = bound {
                // Compare components directly so u64::MAX never needs incrementing.
                if (vmaj, vmin, vpat) < (a, b, c)
                    || vmaj != a
                    || ((spec.starts_with('~') || a == 0) && vmin != b)
                    || (spec.starts_with('^') && a == 0 && b == 0 && vpat != c)
                {
                    continue;
                }
            } else if wildcard != Some((vmaj, vmin)) {
                continue;
            }
            if v.release != release {
                saw_wrong_release = true;
                continue;
            }
            let triple = (vmaj, vmin, vpat);
            match best {
                Some((best_t, _, best_v)) if triple == best_t => {
                    if best_v.desc_sha != v.desc_sha {
                        return Err(ComposeError::new(
                            "AMBIGUOUS_VERSION",
                            format!(
                                "Ambiguous matching builds for '{pkg_id}#{spec}' at version {}",
                                v.version
                            ),
                        ));
                    }
                }
                Some((best_t, _, _)) if triple < best_t => {}
                _ => {
                    best = Some((triple, idx, v));
                }
            }
        }
        if let Some((_, idx, v)) = best {
            validate_resolved_version(pkg_id, spec, v, release, false)?;
            return Ok((idx, v));
        }
        if saw_wrong_release {
            return Err(ComposeError::new(
                "RELEASE_MISMATCH",
                format!(
                    "No '{pkg_id}#{spec}' build matches requested FHIR release '{release}'"
                ),
            ));
        }
        return Err(ComposeError::new(
            "MISSING_VERSION",
            format!("No stable version matching '{pkg_id}#{spec}' for release '{release}'"),
        ));
    }

    if spec.ends_with(".x") || spec.contains(".x.") || contains_unsupported_range_syntax(spec) {
        return Err(ComposeError::new(
            "UNSUPPORTED_VERSION_RANGE",
            format!("Unsupported version range syntax in '{pkg_id}#{spec}'"),
        ));
    }

    // Exact coordinate match
    let mut matches: Vec<(usize, &RegistryVersionRow)> = snap
        .versions
        .iter()
        .enumerate()
        .filter(|(_, v)| v.id_idx == id_idx && v.version == spec)
        .collect();

    if matches.is_empty() {
        return Err(ComposeError::new(
            "MISSING_VERSION",
            format!("Version '{pkg_id}#{spec}' not found in registry snapshot"),
        ));
    }

    // Narrow to requested release if multiple release families exist for the same version string
    let release_matches: Vec<(usize, &RegistryVersionRow)> = matches
        .iter()
        .copied()
        .filter(|(_, v)| v.release == release)
        .collect();
    if release_matches.is_empty() {
        let found_releases: Vec<&str> = matches.iter().map(|(_, v)| v.release.as_str()).collect();
        return Err(ComposeError::new(
            "RELEASE_MISMATCH",
            format!(
                "Package '{pkg_id}#{spec}' has release(s) {:?}, incompatible with requested release '{release}'",
                found_releases
            ),
        ));
    }
    matches = release_matches;

    if matches.len() > 1 {
        return Err(ComposeError::new(
            "AMBIGUOUS_VERSION",
            format!(
                "Ambiguous builds ({}) for exact coordinate '{pkg_id}#{spec}' in release '{release}'",
                matches.len()
            ),
        ));
    }

    let (idx, v) = matches[0];
    validate_resolved_version(pkg_id, spec, v, release, allow_ci)?;
    Ok((idx, v))
}

fn validate_resolved_version(
    pkg_id: &str,
    spec: &str,
    v: &RegistryVersionRow,
    release: &str,
    allow_ci: bool,
) -> Result<(), ComposeError> {
    if v.release != release {
        return Err(ComposeError::new(
            "RELEASE_MISMATCH",
            format!(
                "Resolved '{pkg_id}#{spec}' -> release '{}' != requested '{release}'",
                v.release
            ),
        ));
    }
    if v.channel == "ci" && !allow_ci {
        return Err(ComposeError::new(
            "CI_NOT_ALLOWED",
            format!("Package '{pkg_id}#{}' is a CI build and requires allowCI=true", v.version),
        ));
    }
    if v.status != "ok" {
        let reason = v
            .failure_reason
            .as_deref()
            .unwrap_or("unavailable");
        return Err(ComposeError::new(
            "PACKAGE_UNAVAILABLE",
            format!(
                "Package '{pkg_id}#{}' has status '{}' ({reason})",
                v.version, v.status
            ),
        ));
    }
    if v.desc_sha.is_none() || v.file_sha.is_none() {
        return Err(ComposeError::new(
            "PACKAGE_UNAVAILABLE",
            format!(
                "Package '{pkg_id}#{}' is missing descSha or fileSha in registry",
                v.version
            ),
        ));
    }
    Ok(())
}

/// Resolve a dependency `(raw_dep_id, raw_dep_ver)` against the snapshot, preserving HL7's official
/// R4 release-specific package aliases (`hl7.fhir.uv.extensions` -> `.r4`, `hl7.terminology` -> `.r4`)
/// ONLY when the `.r4` package exists at that compatible version.
pub fn resolve_dep_version_in_snapshot<'a>(
    snap: &'a RegistrySnapshot,
    raw_dep_id: &str,
    raw_dep_ver: &str,
    release: &str,
    allow_ci: bool,
) -> Result<(String, usize, &'a RegistryVersionRow), ComposeError> {
    if release == "R4"
        && matches!(raw_dep_id, "hl7.fhir.uv.extensions" | "hl7.terminology")
    {
        let r4_id = format!("{raw_dep_id}.r4");
        if let Ok((idx, v)) = resolve_tag_in_snapshot(snap, &r4_id, raw_dep_ver, release, allow_ci) {
            return Ok((r4_id, idx, v));
        }
    }
    let (idx, v) = resolve_tag_in_snapshot(snap, raw_dep_id, raw_dep_ver, release, allow_ci)?;
    Ok((raw_dep_id.to_string(), idx, v))
}
