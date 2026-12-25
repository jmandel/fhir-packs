//! The terminology work of a `$closure` add (`crate::closure`): the concepts located as
//! FHIRsmith's closure worker locates them (tx/workers/closure.js workOutAdd), and how each
//! relates to the concepts before it.
use super::*;

/// A concept of the request, located: its system, the code as the code system writes it,
/// and its display.
pub(crate) struct Located {
    pub system: String,
    pub code: String,
    pub display: Option<String>,
}

/// The concepts (`concept` parameters, in order) that `known` (`system`, `code`) does not
/// hold yet, located, and the version of each system they use. A system is resolved at its
/// first concept, with that concept's version, and that version holds for the rest of the
/// call (FHIRsmith keeps one provider per system). The first concept that is not a Coding
/// with a system and a code, names a system or version the server does not have, or a code
/// its code system does not have, fails the call, with nothing located.
pub(crate) fn locate(
    view: &View,
    concepts: &[Value],
    known: &HashSet<(String, String)>,
) -> Tx<(Vec<Located>, HashMap<String, String>)> {
    let mut versions: HashMap<String, String> = HashMap::new();
    // the concepts up to the first that fails before its code is read, by system
    let mut failed = None;
    let mut asked: Vec<(&str, &str)> = Vec::new();
    for p in concepts {
        let coding = &p["valueCoding"];
        let (Some(system), Some(code)) = (
            coding["system"].as_str().filter(|s| !s.is_empty()),
            coding["code"].as_str().filter(|s| !s.is_empty()),
        ) else {
            failed = Some(
                invalid("Each concept added to a closure table must be a Coding with a system and a code")
                    .with_terminology("invalid-data", "CLOSURE_CONCEPT_INVALID"),
            );
            break;
        };
        if !versions.contains_key(system) {
            let stated = field(coding, "version").filter(|v| !v.is_empty());
            // (version rules that conflict are refused, as findCodeSystem decides the version:
            // worker.js determineVersionBase)
            if let Err(e) = view.version_rule_conflict(system, stated) {
                failed = Some(e);
                break;
            }
            // (a check-system-version rule the version does not meet is FHIRsmith's
            // VALUESET_VERSION_CHECK, as for an expansion: worker.js findCodeSystem)
            match view.version_unchecked(system, stated) {
                Ok(version) => {
                    if let Some(required) = view.system_check(system)
                        && !view.version_matches(system, required, &version)
                    {
                        failed = Some(TxError::new(400, "exception", format!(
                            "The version '{version}' is not allowed for system '{system}': required to be '{required}' by a version-check parameter"
                        )).with_terminology("version-error", "VALUESET_VERSION_CHECK"));
                        break;
                    }
                    versions.insert(system.to_owned(), version);
                }
                Err(e) => {
                    failed = Some(if e.status == 404 {
                        unknown_expansion_system(view, system, stated)
                    } else {
                        e
                    });
                    break;
                }
            }
        }
        asked.push((system, code));
    }
    let mut by_system: HashMap<&str, Vec<String>> = HashMap::new();
    for (system, code) in &asked {
        by_system
            .entry(system)
            .or_default()
            .push((*code).to_owned());
    }
    let mut found: HashMap<&str, HashMap<String, String>> = HashMap::new();
    for (system, codes) in by_system {
        let v = ver(&versions[system]);
        found.insert(system, view.probe_codes(system, v, &codes)?);
    }
    let mut fresh: Vec<Located> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for (system, code) in asked {
        let version = &versions[system];
        let Some(canonical) = found[system].get(code) else {
            let (message, id) = unknown_code_message(code, system, version);
            let e = TxError::new(404, "code-invalid", message)
                .with_terminology("invalid-code", id)
                .with_expression("concept".into());
            return Err(match view.invalid_code_reason(system, ver(version), code) {
                Some(reason) => e.with_diagnostics_text(reason),
                None => e,
            });
        };
        let key = (system.to_owned(), canonical.clone());
        if known.contains(&key) || !seen.insert(key) {
            continue;
        }
        fresh.push(Located {
            system: system.to_owned(),
            code: canonical.clone(),
            display: None,
        });
    }
    if let Some(e) = failed {
        return Err(e);
    }
    let mut codes_of: HashMap<&str, Vec<String>> = HashMap::new();
    for c in &fresh {
        codes_of
            .entry(c.system.as_str())
            .or_default()
            .push(c.code.clone());
    }
    let displays: HashMap<String, HashMap<String, String>> = codes_of
        .into_iter()
        .map(|(system, codes)| {
            Ok((
                system.to_owned(),
                view.closure_displays(system, &versions[system], &codes)?,
            ))
        })
        .collect::<Tx<_>>()?;
    for c in &mut fresh {
        c.display = displays[&c.system]
            .get(&c.code)
            .filter(|d| !d.is_empty())
            .cloned();
    }
    Ok((fresh, versions))
}

/// How each concept of `table[new_from..]` relates to every concept of the same system
/// before it, as `$subsumes` answers (`View::closure_relations`): (new, old, outcome) for
/// the pairs that are related, `versions` the version each system is read at.
pub(crate) fn relate(
    view: &View,
    table: &[(&str, &str)],
    new_from: usize,
    versions: &HashMap<String, String>,
) -> Tx<Vec<(usize, usize, &'static str)>> {
    let mut systems: Vec<&str> = table[new_from..].iter().map(|(s, _)| *s).collect();
    systems.sort_unstable();
    systems.dedup();
    let mut relations = Vec::new();
    for system in systems {
        let positions: Vec<usize> = (0..table.len()).filter(|&n| table[n].0 == system).collect();
        let first_new = positions.partition_point(|&n| n < new_from);
        let codes: Vec<String> = positions.iter().map(|&n| table[n].1.to_owned()).collect();
        let version = versions.get(system).map(String::as_str).and_then(ver);
        // a hierarchy that is not is-a says nothing subsumes anything (FHIRsmith main
        // cs-cs.js ancestorsOf, 66b25c2e)
        if view
            .hierarchy_meaning(system, version)
            .is_some_and(|meaning| meaning != "is-a")
        {
            continue;
        }
        for (n, m, outcome) in view.closure_relations(system, version, &codes, first_new)? {
            relations.push((positions[n], positions[m], outcome));
        }
    }
    Ok(relations)
}
