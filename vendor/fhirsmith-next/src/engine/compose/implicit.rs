//! Implicit ValueSet URL resolution (`?fhir_vs=...`, edition URL templates, implicit VCL).
use super::super::*;
use super::Definition;

/// The value set a grammar's `?fhir_vs` URL names (4.6 `{"grammar":"fhir_vs"}`, the snomed
/// grammar's forms on `system` or an edition URI of it: `isa/`, `refset`, `refset/`, `ecl/`,
/// `list/`, the bare form), before `resolve_grammar_implicit` finds its edition.
pub(in crate::engine) fn implicit_fhir_vs(url: &str, system: &str) -> Option<Value> {
    let (base, query) = url.split_once('?')?;
    if base != system && !base.starts_with(&format!("{system}/")) {
        return None;
    }
    let mut clause = json!({"system":system});
    if base != system {
        clause["version"] = base.into()
    }
    let raw_query = query;
    let query: HashMap<_, _> = url::form_urlencoded::parse(query.as_bytes()).collect();
    let vs = query.get("fhir_vs")?;
    let ecl: String;
    if vs == "refset" {
        // the edition's reference sets, listed when the edition is known
        // (`resolve_grammar_implicit`; sqlite-v2/snomed.js _knownValueSet)
        clause[REFSET_LIST] = true.into();
    } else if !vs.is_empty() {
        let (property, op, value) = if let Some(code) = vs.strip_prefix("isa/") {
            ("concept", "is-a", code)
        } else if let Some(code) = vs.strip_prefix("refset/") {
            ("concept", "in", code)
        } else if let Some(raw_ecl) = raw_query_value(raw_query, "fhir_vs")
            .and_then(|v| v.strip_prefix("ecl/").map(str::to_owned))
        {
            // (the expression as written: literal `ecl/` prefix before decoding, `%xx` decoded
            // without turning `+` into space, empty/whitespace rejected as not found — matching
            // cs-snomed.js:5237-5247 and sqlite-v2/snomed.js:794-802)
            ecl = percent_decode(&raw_ecl);
            if ecl.trim().is_empty() {
                return None;
            }
            ("constraint", "=", ecl.as_str())
        } else {
            let code = vs.strip_prefix("list/")?;
            ("refset", "=", code)
        };
        clause["filter"] = json!([{"property":property,"op":op,"value":value}]);
    }
    Some(
        json!({"resourceType":"ValueSet","url":url,"status":"active","compose":{"include":[clause]}}),
    )
}

/// Whether `url` names a grammar value set of an installed edition that may need a costly
/// set evaluation (`costly_compose`).
pub(in crate::engine) fn costly_implicit(catalog: &crate::Catalog, url: &str) -> bool {
    catalog.grammar_value_set_systems().iter().any(|system| {
        implicit_fhir_vs(url, system).is_some_and(|vs| crate::catalog::costly_compose(&vs))
    })
}

/// The value of a query parameter as written (not decoded).
fn raw_query_value(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == name).then(|| v.to_owned())
    })
}

/// `%xx` decoded (a `+` stays a `+`); an invalid escape stays as written.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// An implicit value set (4.6, 5.11): the first template of an installed edition's
/// `implicitValueSets` that answers `url`, built from the edition the request's version rules
/// choose (FHIRsmith builds these with the version of the edition they are read from, and has
/// none for another version).
pub(super) fn resolved_implicit(view: &View, url: &str, version: Option<&str>) -> Option<Value> {
    let mut vs = implicit_value_set(view, url, version)?;
    // dated when it is made, as FHIRsmith's are (sqlite-v2/provider.js _templateValueSet,
    // sqlite-v2/snomed.js buildKnownValueSet: `date` the current time)
    if vs.get("date").is_none() {
        vs["date"] = crate::clock::utc_now()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            .into();
    }
    Some(vs)
}

pub(super) fn implicit_value_set(view: &View, url: &str, version: Option<&str>) -> Option<Value> {
    let sct = "http://snomed.info/sct";
    if view.point(sct, version).is_some() && let Some(mut vs) = implicit_fhir_vs(url, sct) {
        let clause = &mut vs["compose"]["include"][0];
        if clause.get(REFSET_LIST).is_some() { return None; }
        let pin = clause["version"].as_str().or(version);
        clause["version"] = view.version(sct, pin).ok()?.into();
        return Some(vs);
    }
    use crate::edition::reading::ValueSetTemplate;
    for system in view.value_set_template_systems() {
        let Some(any) = view.any_edition_config(&system) else {
            continue;
        };
        // (the grammar's forms are drawn from the edition the URL and the request's rules
        // name: `resolve_grammar_implicit`)
        if any
            .reading
            .implicit_value_sets
            .contains(&ValueSetTemplate::Grammar)
            && let Some(vs) = resolve_grammar_implicit(view, url, &system)
        {
            return Some(vs);
        }
        // A version named by the value set version or by `system-version` selects that
        // edition (including a `named_only` `?` edition: tx/provider.js findKnownValueSet).
        // When only `system-version` names an unavailable edition (no explicit ValueSet
        // `version`), fall back to the default edition so implicit URL ValueSets such as
        // `http://loinc.org/vs` still resolve and code validation reports the unknown
        // system version rather than a missing ValueSet.
        let asked = version.or_else(|| view.requested_system_version(&system));
        let edition = match view.unhinted_version(&system, asked) {
            Ok(ed) => ed,
            Err(_) if version.is_none() => match view.unhinted_version(&system, None) {
                Ok(ed) => ed,
                Err(_) => continue,
            },
            Err(_) => continue,
        };
        let Some(config) = view
            .edition_config(&system, &edition)
            .filter(|_| view.uses_native_edition(&system, &edition))
        else {
            continue;
        };
        for template in &config.reading.implicit_value_sets {
            if let ValueSetTemplate::Url(t) = template
                && let Some(v) = t.matches(url)
            {
                return url_template_value_set(view, url, &system, &edition, t, v);
            }
        }
    }
    None
}

/// The value set of a URL template (4.6) for the rest of the URL `v`: its include (or the
/// concepts its `enumerate` filter selects, in the filter's order), its texts with `{v}`,
/// `{v_}` (`{v}` with each `-` as `_`), `{display}` and `{version}` substituted. None when
/// `mustBeCode` and `v` is no code of the edition.
fn url_template_value_set(
    view: &View,
    url: &str,
    system: &str,
    edition: &str,
    t: &crate::edition::reading::UrlTemplate,
    v: &str,
) -> Option<Value> {
    let display = if t.must_be_code
        || [&t.name, &t.title, &t.description]
            .iter()
            .any(|x| x.as_deref().is_some_and(|x| x.contains("{display}")))
    {
        // (a version rule of the request that the edition breaks is for the expansion to
        // report, not a reason the value set is missing)
        match view.fact(system, Some(edition), v) {
            Ok(None) if t.must_be_code => return None,
            Ok(fact) => fact
                .and_then(|f| f.display().map(str::to_owned))
                .unwrap_or_default(),
            Err(_) => String::new(),
        }
    } else {
        String::new()
    };
    let text = |s: &str| -> String {
        s.replace("{v_}", &v.replace('-', "_"))
            .replace("{v}", v)
            .replace("{display}", &display)
            .replace("{version}", edition)
    };
    fn substitute(value: &mut Value, text: &dyn Fn(&str) -> String) {
        match value {
            Value::String(s) => *s = text(s),
            Value::Array(a) => a.iter_mut().for_each(|x| substitute(x, text)),
            Value::Object(o) => o.values_mut().for_each(|x| substitute(x, text)),
            _ => {}
        }
    }
    let mut clause = json!({"system": system});
    if let Some(include) = &t.include {
        let mut include = include.clone();
        substitute(&mut include, &text);
        if let (Some(c), Some(i)) = (clause.as_object_mut(), include.as_object()) {
            c.extend(i.clone());
        }
        clause["system"] = system.into();
    }
    if let Some(e) = &t.enumerate {
        let filter = json!({"property": e.property, "op": e.op, "value": text(&e.value),
            crate::edition::LIST_ORDER: true});
        let sel = view
            .page(system, Some(edition), &[filter], false, None, 0, usize::MAX)
            .ok()?;
        clause["concept"] = sel.codes.into_iter().map(|c| json!({"code": c})).collect();
    }
    let mut vs = json!({"resourceType":"ValueSet","url":url,"status":"active",
        "compose":{"include":[clause]}});
    if let Some(name) = &t.name {
        vs["name"] = text(name).into();
    }
    if let Some(title) = &t.title {
        vs["title"] = text(title).into();
    }
    if let Some(description) = &t.description {
        vs["description"] = text(description).into();
    }
    vs["experimental"] = false.into();
    // (its include names no version: the expansion takes the version the request and the
    // server choose, whichever release's value set it is)
    vs["version"] = edition.into();
    Some(vs)
}

/// The member of an implicit SNOMED CT value set that stands for its description, made
/// when an expansion lists the definition (`implicit_description`).
pub(in crate::engine) const IMPLICIT_DESCRIPTION: &str = "__implicitDescription";
/// Marks the `constraint = *` filter of the implicit all-SNOMED CT value set, listed in the
/// edition's walk order (see `Edition::page_in_language`).
pub(crate) const WALK_ORDER: &str = crate::edition::WALK_ORDER;

/// The description of an implicit SNOMED CT value set that `resolve_implicit` left to
/// be made: FHIRsmith's, with the concept's display as `$lookup` gives it.
pub(in crate::engine) fn implicit_description(view: &View, deferred: &Value) -> Value {
    let code = deferred["code"].as_str().unwrap_or_default();
    let display = view
        .fact(
            deferred["system"].as_str().unwrap_or_default(),
            deferred["version"].as_str(),
            code,
        )
        .ok()
        .flatten()
        .and_then(|fact| fact.display.map(|d| d.to_string()))
        .unwrap_or_default();
    if deferred["refset"] == true {
        display.into()
    } else {
        format!("All Snomed CT concepts for {display}").into()
    }
}

/// Marks the include of `?fhir_vs=refset` until `resolve_implicit` lists the reference sets.
pub(super) const REFSET_LIST: &str = "_refsetList";

/// A `?fhir_vs` value set of the snomed grammar on `system` (5.11), with the edition and
/// version it is drawn from and the texts FHIRsmith gives it.
fn resolve_grammar_implicit(view: &View, url: &str, system: &str) -> Option<Value> {
    // (a check-system-version rule checks the release where the value set is used, not
    // here: findValueSet draws it from the rules that choose a version)
    let view = &view.without_version_checks();
    let mut vs = implicit_fhir_vs(url, system)?;
    let clause = &mut vs["compose"]["include"][0];
    if let Some(version) = clause["version"].as_str()
        && view.version(system, Some(version)).is_err()
    {
        let alt = version.replacen("snomed.info/sct/", "snomed.info/xsct/", 1);
        if view.version(system, Some(&alt)).is_ok() {
            clause["version"] = alt.into()
        }
    }
    // a partial version (`version.partial`: an edition without a release) is the latest
    // release of that edition loaded (sqlite-v2/snomed.js buildKnownValueSet:
    // `laterVersionLoaded` declines; tx/library/implicit-valuesets.js prefers non-namedOnly),
    // against which the value set is drawn
    let partial = view
        .any_edition_config(system)
        .and_then(|c| c.reading.version.partial.clone());
    if let Some(edition) = clause["version"].as_str()
        && let Some(separator) = partial.as_deref()
        && !edition.contains(separator)
    {
        let prefix = format!("{edition}{separator}");
        if let Some(latest) = view.latest_edition_version_with_prefix(system, &prefix) {
            clause["version"] = latest.into();
        }
    }
    // the generic form is drawn from the version the request's version rules ask for, not a
    // check (worker.js findValueSet: params.requestedSystemVersion); the version is checked
    // where the value set is used
    let asked = clause["version"]
        .as_str()
        .or_else(|| view.requested_system_version(system));
    let v = view.version(system, asked).ok()?;
    if clause.get(REFSET_LIST).is_some() {
        if let Some(c) = clause.as_object_mut() {
            c.remove(REFSET_LIST);
        }
        let codes = view.snomed_reference_sets(Some(&v)).ok()?;
        clause["concept"] = codes
            .into_iter()
            .map(|code| json!({"code": code}))
            .collect();
        vs["name"] = "SNOMEDCTReferenceSetList".into();
        vs["title"] = "SNOMED CT Reference Set List".into();
        vs["description"] = "Reference Sets defined in this SNOMED-CT version".into();
        return Some(vs);
    }
    if let Some(filter) = clause["filter"].as_array().and_then(|f| f.first()) {
        let code = filter["value"].as_str()?;
        let is_refset = (filter["property"] == "concept" && filter["op"] == "in")
            || filter["property"] == "refset";
        let is_isa = filter["property"] == "concept" && filter["op"] == "is-a";
        if is_isa {
            if !view
                .probe_codes(system, Some(&v), &[code.into()])
                .ok()?
                .contains_key(code)
            {
                return None;
            }
        } else if is_refset && !view.snomed_reference_set(Some(&v), code).ok()? {
            return None;
        }
        // the names FHIRsmith gives these value sets (cs-snomed.js #buildImplicitValueSet)
        // and their descriptions (sqlite-v2/snomed.js), listed with includeDefinition: one
        // that names the concept's display is made only then (`implicit_description`), as
        // finding the display is a lookup
        let (name, title, description) = if is_isa {
            (
                format!("SNOMEDCTConcept{code}"),
                format!("SNOMED CT Concept {code} and descendants"),
                Value::Null,
            )
        } else if is_refset {
            (
                format!("SNOMEDCTRefSet{code}"),
                format!("SNOMED CT Reference Set {code}"),
                Value::Null,
            )
        } else {
            (
                "SNOMEDCTECL".to_owned(),
                format!("SNOMED CT ECL {code}"),
                format!("SNOMED CT concepts matching {code}").into(),
            )
        };
        let deferred = description
            .is_null()
            .then(|| json!({"system": system, "version": v, "code": code, "refset": is_refset}));
        vs["name"] = name.into();
        vs["title"] = title.into();
        vs["description"] = description;
        if let Some(deferred) = deferred {
            vs[IMPLICIT_DESCRIPTION] = deferred;
        }
    } else {
        // The implicit all-system ValueSet includes inactive concepts too, in the order of
        // the edition's walk (sqlite-v2/snomed.js _knownValueSet), not in the concept id order
        // of an ECL `*` (`WALK_ORDER`).
        clause["filter"] = json!([{"property":"constraint","op":"=","value":"*",WALK_ORDER:true}]);
        vs["name"] = "ALLSNOMEDCT".into();
        vs["title"] = "SNOMED CT Reference Set (All of SNOMED CT)".into();
        vs["description"] = "SNOMED CT Reference Set (All of SNOMED CT)".into();
    }
    Some(vs)
}
/// The value set of an implicit VCL value set url, `http://fhir.org/VCL?v1={expression}` or
/// `http://fhir.org/VCL/{expression}`:
/// the expression compiled (`crate::vcl::parse`), with the url it was asked for, then
/// expanded or validated against as any value set supplied with the request is. The url
/// names one value set whatever version is asked for (a `valueSetVersion` is ignored); a pipe in it is part of the
/// expression (a code system version).
pub(super) fn vcl_invalid(url: &str, err: impl std::fmt::Display) -> TxError {
    TxError::new(
        400,
        "invalid",
        format!("The implicit VCL value set '{url}' is not valid VCL: {err}"),
    )
    .with_terminology("vs-invalid", "VALUESET_VCL_INVALID")
}

pub(super) fn vcl_definition(url: &str, expression: &str) -> Tx<Definition> {
    let compiled = crate::vcl::parse(expression).map_err(|e| vcl_invalid(url, e))?;
    let mut vs = compiled.to_json();
    vs["url"] = url.into();
    vs["status"] = "active".into();
    vs["name"] = "VCL".into();
    Ok(Definition::owned(vs))
}
