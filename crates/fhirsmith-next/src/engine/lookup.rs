//! `CodeSystem/$lookup`: the parts that describe one code of a code system.
use super::answer::{Answer, Param, Params, Val};
use super::validate::check_display_language;
use super::*;
use crate::fact::{Coding, Designation, Fact, PropValue, Property};
use std::borrow::Cow;

struct LookupTarget<'a> {
    view: View,
    requested: Vec<&'a str>,
    all: bool,
    system: &'a str,
    code: &'a str,
    version: String,
    fact: Fact,
}

impl LookupTarget<'_> {
    fn has_req(&self, name: &str) -> bool {
        self.requested.iter().any(|r| r.eq_ignore_ascii_case(name))
    }
}

struct PreparedDesignations<'a> {
    native_loinc: bool,
    with_designations: bool,
    in_code_system_language: bool,
    original_display: Option<&'a crate::fact::Text>,
    designations: Cow<'a, [Designation]>,
}

struct PreparedProperties<'a> {
    with_metadata: bool,
    details: Vec<&'a str>,
    related: HashMap<String, String>,
    hierarchy_parent: Vec<Property>,
}

pub(super) fn lookup(view: &View, p: &Value) -> Tx<Answer> {
    let target = resolve_target(view, p)?;
    let metadata = target
        .view
        .resolve_metadata("CodeSystem", target.system, ver(&target.version));
    let metadata = metadata.as_deref().unwrap_or(&Value::Null);
    let desigs = prepare_designations(&target, metadata)?;
    let props = prepare_properties(&target, p)?;
    let mut parts = Vec::new();
    let chosen_display = collect_designations(&target, metadata, p, &desigs, &mut parts)?;
    collect_properties(
        &target,
        metadata,
        p,
        &props,
        chosen_display.as_deref(),
        desigs.original_display,
        &mut parts,
    )?;
    Ok(Answer::Text(Params::new(parts).text()))
}

fn resolve_target<'a>(view: &View, p: &'a Value) -> Tx<LookupTarget<'a>> {
    check_display_language(view, p)?;
    // No `property` parameter, or `*`, asks for every property. A repeat is read once, as
    // FHIRsmith reads the parameters (tx/params.js: `if (!this.properties.includes(prop))`).
    let mut seen = HashSet::new();
    let requested: Vec<&str> = values(p, "property")
        .filter_map(Value::as_str)
        .filter(|prop| seen.insert(*prop))
        .collect();
    drop(seen);
    let all = requested.is_empty() || requested.contains(&"*");
    let has_req = |name: &str| requested.iter().any(|r| r.eq_ignore_ascii_case(name));
    let mut projection = Vec::new();
    if all {
        projection.push(part("property", "valueCode", "*"))
    }
    if all || has_req("designation") {
        projection.push(part("includeDesignations", "valueBoolean", true))
    }
    // (FHIRsmith does not check the version a lookup decides: lookup.js asks findCodeSystem
    // for no `checkVer`)
    let projected = view
        .with_params(&parameters(projection))
        .without_version_checks();
    let view = &projected;
    // tx/workers/lookup.js handleTypeLevelLookup: a coding (its own version), else a system
    // and a code (and the version parameter)
    let by_coding = arg(p, "coding");
    let (s, code, stated) = match by_coding {
        Some(c) => (
            field(c, "system").ok_or_else(|| invalid("Coding parameter must include a system"))?,
            field(c, "code").ok_or_else(|| invalid("Coding parameter must include a code"))?,
            field(c, "version"),
        ),
        None => match (
            // (a `codeSystem` resource names no system: lookup.js reads system and code)
            string(p, "system"),
            string(p, "code"),
        ) {
            (Some(s), Some(code)) => (s, code, string(p, "version")),
            _ => {
                return Err(invalid(
                    "Must provide either coding parameter, or system and code parameters",
                ));
            }
        },
    };
    // FHIRsmith reads `system|version` as a system and a version, and refuses a different
    // stated version (tx/provider.js getCodeSystemProvider).
    let (s, stated) = match s.split_once('|') {
        Some((url, inner)) => {
            if let Some(other) = stated.filter(|v| *v != inner) {
                return Err(TxError::new(
                    422,
                    "processing",
                    format!("Version inconsistent in {s}: {inner} vs {other}"),
                )
                .with_terminology("invalid-data", "")
                .with_diagnostics());
            }
            (url, Some(inner))
        }
        None => (s, stated),
    };
    view.version_rule_conflict(s, stated)?;
    // A check-valueset-version rule with no version asked or set by another rule is the
    // version looked up, as written (worker.js determineVersionBase): one no code system has
    // is not found. (check-system-version chooses no version: `version_rules`.)
    if stated.is_none()
        && by_coding.is_none()
        && view.hint("force-system-version", s).is_none()
        && view.hint("system-version", s).is_none()
        && let Some(check) = view.choosing_check(s)
    {
        match view.unhinted_version(s, Some(check)) {
            Ok(_) => {}
            Err(e) if e.status == 404 => {
                return Err(TxError::new(
                    422,
                    "not-found",
                    format!("CodeSystem not found: {s}"),
                ));
            }
            Err(e) => return Err(e),
        }
    }
    // FHIRsmith answers an unknown system or version with 422 (tx/workers/lookup.js:111-138:
    // both `coding` and `system`+`code` pass nullOk=true and format `CodeSystem not found: ...`).
    let version = view.version(s, stated).map_err(|e| {
        if e.status != 404 {
            return e;
        }
        let message = match stated {
            Some(v) => format!("CodeSystem not found: {s} version {v}"),
            None => format!("CodeSystem not found: {s}"),
        };
        TxError::new(422, "not-found", message)
    })?;
    if let Some(err) = view.virtual_not_supported(s, ver(&version), "extendLookup") {
        return Err(err);
    }
    // (a 400 for $lookup: lookup.js handleAsOO(400); 422 elsewhere)
    view.check_required_for(&[(s.to_owned(), version.clone())])
        .map_err(|mut error| {
            if error.status == 422 {
                error.status = 400;
            }
            error
        })?;
    let is_non_cs_provider = view.has_native_edition(s, &version)
        || matches!(
            s,
            crate::procedural::UCUM
                | crate::procedural::LANG
                | crate::procedural::MIME
                | crate::procedural::URI
                | "urn:iso:std:iso:3166"
                | "urn:iso:std:iso:4217"
                | "https://www.usps.com/"
                | "http://unstats.un.org/unsd/methods/m49/m49.htm"
        );
    let with_designations = all || has_req("designation");
    let no_langs = !projected.names_languages() && string(p, "displayLanguage").is_none();
    let no_supplements = projected.lookup_supplements(s, &version).is_empty();
    let has_status_desigs = projected.has_status_designations_for(s, ver(&version), code)?;
    let skip_designations = no_langs && no_supplements && (!with_designations || has_status_desigs);
    // Narrow the single target-code fact read while keeping `projected` (`FactProjection::Full`)
    // as `target.view` so subsequent `coding_details` / relative lookups still see full facts:
    // - Named properties (`!all`): push `PropertyMask::Named`, `definition`, and `DesignationMask`
    //   into SQLite so unrequested links, literals, children, and designations are skipped.
    // - Unnamed lookup: omit named-only links (`bulk_without_named_links`) and, on editions with
    //   `inactive_items`, omit native designations that `status_lookup_designations` loads once.
    // - `property=*`: omit native designations when `status_lookup_designations` loads them once.
    let fact_view = if !all && projected.uses_native_edition(s, &version) {
        let prop_names: Vec<String> = requested
            .iter()
            .map(|&name| name.strip_suffix(".details").unwrap_or(name).to_owned())
            .collect();
        projected.for_named_lookup(prop_names, has_req("definition"), skip_designations)
    } else if is_non_cs_provider && requested.is_empty() {
        projected.for_unnamed_lookup(skip_designations)
    } else if skip_designations && projected.uses_native_edition(s, &version) {
        projected.for_full_lookup_without_designations()
    } else {
        projected.clone()
    };
    // tx/workers/lookup.js doLookup: the code system's reason for not having the code follows
    let reading = crate::trace::span(crate::trace::Kind::Rows, Some(s), || {
        format!("read the facts of {code}")
    });
    let mut found = fact_view.fact_once(s, ver(&version), code);
    // If designations were omitted and the concept had no stored display, re-read with
    // designations so `fallback_designation` can pick a display from its designations.
    if skip_designations
        && let Ok(Some(ref f)) = found
        && f.lookup_display.is_none()
        && f.display().is_none()
    {
        found = projected.fact_once(s, ver(&version), code);
    }
    drop(reading);
    let view = &projected;
    let f = found?.ok_or_else(|| {
        // (an empty code is read as none: FHIRsmith names it 'null', every provider's
        // locate gives "Empty code")
        let shown = if code.is_empty() { "null" } else { code };
        let (mut message, id) = unknown_code_message(shown, s, &version);
        let reason = if code.is_empty() {
            Some(view.empty_code_reason(s, &version).to_owned())
        } else {
            view.invalid_code_reason(s, ver(&version), code)
        };
        if let Some(reason) = reason {
            message.push_str(&format!(" ({reason})"));
        }
        missing(message).with_terminology("invalid-code", id)
    })?;
    // the parent the concept is nested in is listed as its first parent, which a property
    // declared with the standard parent uri comes before (cs-cs.js parent: getParents()[0])
    let mut f: Fact = f;
    if !view.has_native_edition(s, &version)
        && let Some(first) = view.resource_parent(s, ver(&version), f.code().unwrap_or(code))
        && let Some(props) = &mut f.properties
        && let Some(nested) = props
            .iter_mut()
            .find(|p| p.code() == Some("parent") && p.hierarchy())
    {
        nested.set_value(PropValue::Code(first.into()));
    }
    let f = f;
    Ok(LookupTarget {
        view: projected,
        requested,
        all,
        system: s,
        code,
        version,
        fact: f,
    })
}

fn prepare_designations<'a>(
    target: &'a LookupTarget<'a>,
    metadata: &Value,
) -> Tx<PreparedDesignations<'a>> {
    let view = &target.view;
    let s = target.system;
    let code = target.code;
    let version = target.version.as_str();
    let f = &target.fact;
    let all = target.all;
    let has_req = |name: &str| target.has_req(name);
    // (remaining per-system rule, 14: LOINC drops a supplement's English designation that
    // repeats its own en-US one)
    let native_loinc = s == crate::edition::LOINC && view.uses_native_edition(s, version);
    let with_designations = all || has_req("designation");
    // Except for an edition and the UCUM, BCP 47 and MIME registries, the display is
    // listed as a designation in the code system's language, and a designation with no
    // language is given that language.
    let in_code_system_language = !view.has_native_edition(s, version)
        && !matches!(
            s,
            crate::procedural::UCUM | crate::procedural::LANG | crate::procedural::MIME
        );
    // The concept's own base display (cs-cs.js designations()): absent when the concept had
    // no `display` and only localized from a designation, or when an extension-codes
    // supplement already supplies the reserved code's display designation with `source`.
    let original_display = if matches!(
        f.extension_display.as_deref(),
        Some("referenced" | "global")
    ) {
        None
    } else if f.localized_designation.is_some() {
        f.base_display.as_ref()
    } else {
        f.base_display.as_ref().or(f.display.as_ref())
    };
    let mut designations = Cow::Borrowed(f.designations());
    if with_designations {
        // an edition with inactive items (SNOMED CT, 5.2.1): the edition's own designations,
        // retired ones and text definitions among them in rank and release order (FHIRsmith
        // cs-snomed.js designations()), then what supplements add
        if let Some(mut native) =
            view.status_lookup_designations(s, ver(version), f.code().unwrap_or(code))?
        {
            let own = f
                .native_designation_count
                .unwrap_or(designations.len())
                .min(designations.len());
            native.extend(designations[own..].iter().cloned());
            designations = Cow::Owned(native);
        }
        if in_code_system_language
            && s != crate::procedural::URI
            && let Some(display) = original_display
        {
            // (a code system with no language gives it none: cs-cs.js designations())
            let language = metadata.get("language").filter(|l| !l.is_null());
            let in_language = |d: &Designation| match language {
                Some(language) => d.member("language").as_deref() == Some(language),
                None => d.no_language(),
            };
            // A code system resource lists its display even when a designation of its own
            // repeats it (cs-cs.js designations() adds both); a display designation the
            // provider already gives is not listed twice.
            let resource = f.base_language.is_some();
            if !designations.iter().any(|d| {
                in_language(d)
                    && d.value() == Some(display.as_str())
                    && (!resource || d.use_code() == Some("preferredForLanguage"))
            }) {
                let mut d = Designation::new(display.clone())
                    .with_use(crate::fact::preferred_for_language());
                if let Some(language) = language.and_then(Value::as_str) {
                    d.set_language(crate::fact::Text::copy(language));
                }
                // the display first, then the concept's designations (cs-cs.js designations())
                designations.to_mut().insert(0, d);
            }
        }
    }
    Ok(PreparedDesignations {
        native_loinc,
        with_designations,
        in_code_system_language,
        original_display,
        designations,
    })
}

fn prepare_properties<'a>(target: &'a LookupTarget<'a>, p: &Value) -> Tx<PreparedProperties<'a>> {
    let view = &target.view;
    let s = target.system;
    let code = target.code;
    let version = target.version.as_str();
    let f = &target.fact;
    let all = target.all;
    let requested = &target.requested;
    let has_req = |name: &str| target.has_req(name);
    let with_metadata = flag(p, "post-coordination-metadata");
    // `<prop>.details` (e.g. ICD-11 `source.details`) is an edition mapping feature
    // (tx/cs/cs-icd11.js:663-665, tx/sqlite-v2/properties.js:50), not supported on CodeSystem
    // resources (tx/cs/cs-cs.js).
    let details: Vec<&str> = if view.uses_native_edition(s, version) {
        requested
            .iter()
            .filter_map(|k| k.strip_suffix(".details"))
            .collect()
    } else {
        vec![]
    };
    let has_detail = |name: &str| details.iter().any(|d| d.eq_ignore_ascii_case(name));
    // a link whose presentation has the part `description` (LOINC's relationships,
    // cs-loinc.js #addRelationshipProperties) gives the target's display as its description,
    // where the read did not
    let described = |k: &str| {
        view.edition_config(s, version).is_some_and(|c| {
            c.property_names.row(k).is_some_and(|r| {
                r.presentation.as_ref().is_some_and(|x| {
                    x.parts
                        .contains(&crate::edition::PresentedPart::Description)
                        && x.value.is_none()
                })
            })
        })
    };
    let related = if view.uses_native_edition(s, version) {
        let targets: Vec<String> = f
            .properties()
            .iter()
            .filter(|prop| prop.parts().is_empty())
            .filter(|prop| {
                prop.code().is_some_and(|k| {
                    described(k) && (all || has_req(k) || requested.contains(&"*"))
                })
            })
            .filter_map(Property::value_code)
            .map(str::to_owned)
            .collect();
        view.stored_displays(s, ver(version), &targets)?
    } else {
        HashMap::new()
    };
    // a code system resource's concept gets the hierarchy's first parent after its own
    // properties, a `parent` property of its own among them (v3-ActCode's `subsumedBy`, ICF's
    // `parent`; tx/cs/cs-cs.js extendLookup), then the hierarchy's children
    let hierarchy_parent: Vec<Property> = if view.has_native_edition(s, version)
        || f.properties()
            .iter()
            .any(|p| p.code() == Some("parent") && p.hierarchy())
    {
        vec![]
    } else {
        view.resource_parent(s, ver(version), f.code().unwrap_or(code))
            .map(|p| Property::new("parent", PropValue::Code(p.into())).in_hierarchy())
            .into_iter()
            .collect()
    };
    let _ = &has_detail;
    Ok(PreparedProperties {
        with_metadata,
        details,
        related,
        hierarchy_parent,
    })
}

fn collect_designations<'a>(
    target: &'a LookupTarget<'a>,
    metadata: &'a Value,
    p: &Value,
    desigs: &'a PreparedDesignations<'a>,
    parts: &mut Vec<Param<'a>>,
) -> Tx<Option<String>> {
    let view = &target.view;
    let s = target.system;
    let code = target.code;
    let version = target.version.as_str();
    let f = &target.fact;
    let all = target.all;
    let requested = &target.requested;
    let has_req = |name: &str| target.has_req(name);
    let native_loinc = desigs.native_loinc;
    let with_designations = desigs.with_designations;
    let in_code_system_language = desigs.in_code_system_language;
    let designations = &desigs.designations;
    parts.push(Param::value(
        "name",
        "valueString",
        f.lookup_name
            .as_deref()
            .or_else(|| view.factory_lookup_name(s, version))
            .or_else(|| resource_lookup_name(metadata, string(p, "displayLanguage")))
            // (a code system resource with neither title nor name has an empty one: cs-cs.js
            // name())
            .unwrap_or(if metadata.is_object() { "" } else { s }),
    ));
    parts.push(Param::value("code", "valueCode", code));
    parts.push(Param::value("system", "valueUri", s));
    if !version.is_empty() {
        parts.push(Param::value("version", "valueString", version))
    }
    // When a concept has no base display (and no requested language matched), FHIRsmith
    // still picks preferredDesignation(workingLanguages / null) before falling back to code
    // (tx/workers/lookup.js:305-309, tx/library/designations.js preferredDesignation).
    let fallback_designation: Option<&Designation> =
        if f.lookup_display.is_none() && f.display().is_none() && !f.designations().is_empty() {
            let base_lang = field(metadata, "language");
            let candidates: Vec<_> = f
                .designations()
                .iter()
                .map(|d| crate::indexed::Candidate::of(d, base_lang))
                .collect();
            crate::indexed::preferred_designation(&candidates, &["*"])
                .or_else(|| candidates.iter().position(|c| c.preferred && c.active))
                .or_else(|| candidates.iter().position(|c| c.preferred))
                .or(Some(0))
                .and_then(|i| f.designations().get(i))
        } else {
            None
        };
    // When a SNOMED CT concept has no preferred language refset record, `concept.display`
    // can fall back to the FSN (`... (semantic tag)`), while `tx/workers/lookup.js:308`
    // calls `designations.preferredDesignation(workingLanguages)` which prefers an active
    // Synonym (`900000000000013009`) over FSN (`900000000000003001`).
    let sct_synonym_display: Option<String> = if s == crate::edition::SCT
        && view.uses_native_edition(s, version)
        && f.lookup_display.is_none()
        && f.localized_designation.is_none()
        && let Some(cur) = f.display().filter(|d| d.ends_with(')'))
    {
        let owned_desigs;
        let pool: &[Designation] = if with_designations {
            designations
        } else if !f.is_inactive() && f.native_designation_count.is_some() {
            let own = f
                .native_designation_count
                .unwrap_or(f.designations().len())
                .min(f.designations().len());
            &f.designations()[..own]
        } else if let Some(native) =
            view.status_lookup_designations(s, ver(version), f.code().unwrap_or(code))?
        {
            owned_desigs = native;
            &owned_desigs
        } else {
            f.designations()
        };
        let is_active_syn = |d: &Designation| {
            d.use_code() == Some("900000000000013009") && d.status() != Some("inactive")
        };
        let cur_is_fsn_only = pool
            .iter()
            .any(|d| d.use_code() == Some("900000000000003001") && d.value() == Some(cur))
            && !pool
                .iter()
                .any(|d| is_active_syn(d) && d.value() == Some(cur));
        if cur_is_fsn_only {
            let syns: Vec<&Designation> = pool.iter().filter(|d| is_active_syn(d)).collect();
            if syns.is_empty() {
                None
            } else {
                let req_langs: Vec<&str> =
                    view.requested_langs().iter().map(String::as_str).collect();
                let candidates: Vec<_> = syns
                    .iter()
                    .map(|&d| crate::indexed::Candidate::of(d, None))
                    .collect();
                let picked = if !req_langs.is_empty() {
                    crate::indexed::preferred_designation(&candidates, &req_langs)
                } else {
                    None
                }
                .unwrap_or(0);
                syns.get(picked)
                    .and_then(|d| d.value())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            }
        } else {
            None
        }
    } else {
        None
    };
    let chosen_display = f
        .lookup_display
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(sct_synonym_display.as_deref())
        .or_else(|| f.display().filter(|s| !s.is_empty()))
        .or_else(|| {
            fallback_designation
                .and_then(Designation::value)
                .filter(|s| !s.is_empty())
        });
    parts.push(Param::value(
        "display",
        "valueString",
        chosen_display.unwrap_or(code).to_owned(),
    ));
    if (all || has_req("definition"))
        && let Some(d) = f.definition()
    {
        parts.push(Param::value("definition", "valueString", d));
    }
    let nonselectable = f.is_abstract();
    if nonselectable || requested.contains(&"*") || has_req("abstract") {
        parts.push(Param::value("abstract", "valueBoolean", nonselectable))
    }
    if all || has_req("inactive") {
        parts.push(Param::parts(
            "property",
            vec![
                Param::value("code", "valueCode", "inactive"),
                Param::value("value", "valueBoolean", f.is_inactive()),
            ],
        ));
    }
    if with_designations {
        for d in designations.iter() {
            let source = f.designation_sources.iter().find(|(e, _)| e == d);
            if native_loinc
                && source.is_some()
                && d.language() == Some("en")
                && d.no_use()
                && designations.iter().any(|native| {
                    native.language() == Some("en-US")
                        && native.member("value") == d.member("value")
                })
            {
                continue;
            }
            // tx/workers/lookup.js doLookup: source, language, use, status, value
            let mut attrs = vec![];
            if let Some((_, source)) = source {
                attrs.push(Param::value("source", "valueCanonical", source));
            }
            if d.no_language()
                && in_code_system_language
                && let Some(language) = field(metadata, "language")
            {
                attrs.push(Param::value("language", "valueCode", language));
            }
            // A code system resource's designation states its status in an extension
            // (tx/cs/cs-cs.js designations(), listed by lookup.js when not active)
            let status = super::wire::standards_status(d).filter(|s| *s != "active");
            view.release.lookup_designation_parts(d, status, &mut attrs);
            if !attrs.is_empty() {
                parts.push(Param::parts("designation", attrs))
            }
        }
    }
    // The edition's copyright notice as a `copyright` property where the file says so
    // (compatibility.lookupListsCopyright; FHIRsmith's CPT provider, cs-cpt.js extendLookup), once
    // more for a CPT-grammar expression (once for its base code)
    let config = view.edition_config(s, version);
    if let Some(notice) = config.and_then(|c| c.lookup_copyright.as_deref()) {
        let copyright = || {
            Param::parts(
                "property",
                vec![
                    Param::value("code", "valueCode", "copyright"),
                    Param::value("value", "valueString", notice),
                ],
            )
        };
        parts.push(copyright());
    }
    // Each item that has a use listed again as a designation with the use's code, where the
    // file says so (compatibility.typedDesignationsInLookup; FHIRsmith's CPT provider lists
    // each designation's CPT type, cs-cpt.js extendLookup)
    if config.is_some_and(|c| c.reading.compatibility.typed_designations_in_lookup)
        && (all || has_req("designation"))
    {
        // (an expression of the CPT grammar: its focus code's designations)
        let typed: Vec<(String, String, Option<String>)> =
            if config.is_some_and(|c| c.cpt_grammar) && code.contains(':') {
                f.cpt_focus_designations
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|d| {
                        Some((
                            d.cpt_kind()?.to_owned(),
                            d.value()?.to_owned(),
                            Some("en".to_owned()),
                        ))
                    })
                    .collect()
            } else {
                view.typed_designations(s, version, code)
                    .unwrap_or_default()
            };
        for (kind, label, language) in &typed {
            parts.push(Param::parts(
                "designation",
                vec![
                    Param::value("code", "valueCode", kind.clone()),
                    Param::value("value", "valueString", label.clone()),
                    Param::value(
                        "language",
                        "valueCode",
                        language.clone().unwrap_or_else(|| "en".into()),
                    ),
                ],
            ));
        }
    }
    Ok(chosen_display.map(str::to_owned))
}

fn collect_properties<'a>(
    target: &'a LookupTarget<'a>,
    metadata: &'a Value,
    p: &Value,
    prop_ctx: &'a PreparedProperties<'a>,
    chosen_display: Option<&str>,
    original_display: Option<&crate::fact::Text>,
    parts: &mut Vec<Param<'a>>,
) -> Tx<()> {
    let view = &target.view;
    let s = target.system;
    let code = target.code;
    let version = target.version.as_str();
    let f = &target.fact;
    let all = target.all;
    let requested = &target.requested;
    let has_req = |name: &str| target.has_req(name);
    let nonselectable = f.is_abstract();
    let with_metadata = prop_ctx.with_metadata;
    let has_detail = |name: &str| {
        prop_ctx
            .details
            .iter()
            .any(|d| d.eq_ignore_ascii_case(name))
    };
    let related = &prop_ctx.related;
    let hierarchy_parent = &prop_ctx.hierarchy_parent;
    let described = |k: &str| {
        view.edition_config(s, version).is_some_and(|c| {
            c.property_names.row(k).is_some_and(|r| {
                r.presentation.as_ref().is_some_and(|x| {
                    x.parts
                        .contains(&crate::edition::PresentedPart::Description)
                        && x.value.is_none()
                })
            })
        })
    };
    // a code system resource lists notSelectable where its concept has it (tx/cs/cs-cs.js
    // extendLookup, the concept's properties in order)
    let resource_system = !view.has_native_edition(s, version);
    // (an edition lists the properties supplements give the code for `property` too:
    // lookup.js supplementProperties; for code system resources, supplement properties
    // follow extendLookup's own -> parent -> derived child properties: lookup.js:444-452)
    let has_supplements = !view.lookup_supplements(s, version).is_empty();
    let supplement_properties = if has_supplements && (has_req("property") || resource_system) {
        view.supplement_property_codes(s, version, f.code().unwrap_or(code))?
    } else {
        vec![]
    };
    let last_derived = f
        .properties()
        .iter()
        .rposition(|p| p.code() == Some("child") && p.derived());
    let supp_split = if let Some(idx) = last_derived {
        idx + 1
    } else if resource_system && !hierarchy_parent.is_empty() && !supplement_properties.is_empty() {
        let mut at = f.properties().len();
        for want in supplement_properties.iter().rev() {
            if at > 0 && f.properties()[at - 1].code() == Some(want.as_str()) {
                at -= 1;
            }
        }
        at
    } else {
        f.properties().len()
    };
    let (base_props, supplement_tail) = f.properties().split_at(supp_split);
    let (own, derived): (Vec<&Property>, Vec<&Property>) = base_props
        .iter()
        .partition(|p| !(p.code() == Some("child") && p.derived()));
    let mut listed_not_selectable = false;
    // tx/cs/cs-snomed.js:3844-3855 emits normalForm/normalFormTerse before SCG refinement
    // properties; hold SCG refinements until after the property loop so they follow them
    // (the focus concept's own attributes are its lookup's, before the normal forms:
    // sqlite-v2 snomed.js _nativeLookup)
    let mut deferred_scg_refinements: Vec<Param> = Vec::new();
    // (SNOMED CT `module` for `moduleId`: an edition's names, not a code system resource's)
    let aliases = view
        .edition_config(s, version)
        .map_or(&[][..], |c| &c.property_names.lookup_aliases[..]);
    let cpt_grammar = view
        .edition_config(s, version)
        .is_some_and(|c| c.cpt_grammar);
    let reading_row = |name: &str| {
        view.edition_config(s, version).is_some_and(|c| {
            c.property_names
                .row(name)
                .is_some_and(|r| r.shape == crate::edition::Shape::Reading)
        })
    };
    for prop in own
        .into_iter()
        .chain(hierarchy_parent)
        .chain(derived)
        .chain(supplement_tail)
    {
        let Some(k) = prop.code() else {
            continue;
        };
        let value = prop.value();
        // (a code system resource's property with an empty text is listed by its code alone:
        // cs-cs.js extendLookup tests the value's truth)
        let empty = resource_system && value.is_some_and(|v| v.as_str() == Some(""));
        let value = value.filter(|_| !empty);
        if (value.is_none() && !empty && prop.parts().is_empty())
            || (prop.metadata() && !with_metadata)
        {
            continue;
        }
        // (a property only filters read: the BCP 47 and media type registries have none of
        // their own, tx/cs/cs-lang.js and cs-mimetypes.js have no extendLookup)
        if k == "notSelectable"
            && (resource_system || prop.from_supplement())
            && !prop.filter_only()
            && let Some(val) = prop.value()
            && (all || has_req("notSelectable") || has_req("property"))
            && (nonselectable || requested.contains(&"*") || has_req("notSelectable"))
        {
            parts.push(Param::parts(
                "property",
                vec![
                    Param::value("code", "valueCode", "notSelectable"),
                    Param::value("value", val.key(), Val::from(val)),
                ],
            ));
            listed_not_selectable = true;
            continue;
        }
        // (a code system resource's concept that has an `inactive` property of its own lists
        // it among its properties too, after the `inactive` lookup.js always reports:
        // cs-cs.js extendLookup; and supplement properties are always listed after the
        // provider's own: lookup.js:444 supplementProperties)
        let own_inactive = k == "inactive"
            && ((resource_system && !prop.derived())
                || prop.from_supplement()
                || (cpt_grammar && code.contains(':')));
        // (a `reading` row places notSelectable among the properties: 5.1)
        if k == "notSelectable"
            && !resource_system
            && (all || requested.contains(&"*") || has_req("notSelectable"))
            && reading_row(k)
        {
            parts.push(Param::parts(
                "property",
                vec![
                    Param::value("code", "valueCode", "notSelectable"),
                    Param::value("value", "valueBoolean", true),
                ],
            ));
            listed_not_selectable = true;
            continue;
        }
        if (matches!(k, "inactive" | "notSelectable") && !own_inactive) || prop.filter_only() {
            continue;
        }
        let asked = has_req(k)
            || has_detail(k)
            || aliases.iter().any(|(name, to)| to == k && has_req(name))
            || (has_req("property")
                && (resource_system && !prop.hierarchy() && !prop.derived()
                    || supplement_properties.iter().any(|c| c == k)));
        // (an expression of the CPT grammar lists its kind and parts whatever was asked for)
        let cpt_modifier = cpt_grammar
            && code.contains(':')
            && matches!(
                k,
                "kind" | "code" | "code-display" | "modifier" | "modifier-display"
            );
        // an expression's refinements: the attributes asked for, all of them when no property
        // is asked for (tx/cs/cs-snomed.js:3859-3871 `_hasProp(props, name, true)`)
        let sct_scg_refinement = view.snomed_grammar(s)
            && (code.contains(':') || code.contains('+'))
            && !k.is_empty()
            && k.bytes().all(|b| b.is_ascii_digit())
            && (requested.is_empty() || has_req(k));
        if asked
            || requested.contains(&"*")
            || (all && !prop.named_only())
            || cpt_modifier
            || sct_scg_refinement
        {
            let mut attrs = match value {
                Some(val) => view.release.lookup_property_parts(prop, k, val),
                None => vec![Param::value("code", "valueCode", k)],
            };
            attrs.extend(
                prop.parts()
                    .iter()
                    .filter(|q| with_metadata || !q.metadata())
                    .map(|q| Param::of_part(q, with_metadata)),
            );
            if has_detail(k)
                && let Some(coding) = prop.value_coding()
            {
                attrs.extend(coding_details(view, coding)?);
            }
            // (a `parent` property of the concept's own is listed as it is; derived child /
            // hierarchy parent carries `description` only when the relative has a non-empty
            // display, matching tx/cs/cs-cs.js PR #492 `91019b30` / ISS-11)
            if let Some(val) = value
                && ((k == "child" && prop.derived()) || (k == "parent" && prop.hierarchy()))
                && prop.parts().is_empty()
                && !view.has_native_edition(s, version)
                && let Some(target) = val.as_str()
                && let Some(relative) = view.fact(s, ver(version), target)?
            {
                let label = resource_relative_display(view, metadata, p, &relative);
                if !label.is_empty() {
                    attrs.push(Param::value("description", "valueString", label));
                }
            }
            if described(k)
                && prop.parts().is_empty()
                && let Some(label) = prop
                    .value_code()
                    .and_then(|target| related.get(target).map(String::as_str))
            {
                attrs.push(Param::value("description", "valueString", label));
            }
            let param = Param::parts("property", attrs);
            if sct_scg_refinement && prop.refinement() {
                deferred_scg_refinements.push(param);
            } else {
                parts.push(param);
            }
        }
    }
    parts.extend(deferred_scg_refinements);
    if !listed_not_selectable
        && (nonselectable || requested.contains(&"*") || has_req("notSelectable"))
    {
        parts.push(Param::parts(
            "property",
            vec![
                Param::value("code", "valueCode", "notSelectable"),
                Param::value("value", "valueBoolean", nonselectable),
            ],
        ));
    }
    for supplement in view.lookup_supplements(s, version) {
        parts.push(Param::value(
            "used-supplement",
            "valueCanonical",
            supplement,
        ));
    }
    if let Some(language) = string(p, "displayLanguage") {
        let default = field(metadata, "language").unwrap_or("en");
        // Each language of a list counts (tx/workers/lookup.js: a display in any of them).
        // A language asked for with quality 0 is asked for, and nothing is in it.
        let lang_prefs = crate::LanguagePreferences::parse_raw(language);
        let named = lang_prefs.has_named_tag();
        let covered = |tag: &str| lang_prefs.matches_any(tag);
        // A code system resource with no language gives its display no language, and such a
        // display is in every language asked for (tx/cs/cs-cs.js designations(),
        // designations.js _langsMatch)
        let unstated = !view.has_native_edition(s, version)
            && !matches!(
                s,
                crate::procedural::UCUM
                    | crate::procedural::LANG
                    | crate::procedural::MIME
                    | crate::procedural::URI
            )
            && metadata["language"].is_null()
            && original_display.is_some();
        if named
            && !unstated
            // every designation has a use and the display is not listed (SNOMED CT): no designation is a display
            // (every one has a use: FSN, synonym, definition; cs-snomed.js designations(),
            // sqlite-v2 snomed.js _designations), so FHIRsmith warns for every language, the
            // edition's own included
            && (s == crate::procedural::URI && f.display().is_none()
                || (s == crate::procedural::LANG && f.display().is_none())
                || (view
                    .edition_config(s, version)
                    .is_some_and(|c| c.every_designation_has_use_config())
                    && !view.concept_has_item_without_use(s, ver(version), f.code().unwrap_or(code))?)
                || (resource_system && original_display.is_none())
                || !covered(default))
            && !f.designations().iter().any(|d| {
                // A designation with another use (a LOINC LONG_COMMON_NAME or
                // LinguisticVariantDisplayName, a code system's synonym) is not a display there:
                // lookup.js asks a Designations list with no code system (designations.js
                // isDisplay), which counts only designations without a use, the
                // preferredForLanguage display and a SNOMED CT preferred term.
                d.value().is_some_and(|v| !v.is_empty())
                    && d.member("use").is_none_or(|u| {
                        matches!(
                            (field(&u, "system"), field(&u, "code")),
                            (
                                Some("http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra"),
                                Some("preferredForLanguage")
                            ) | (Some("http://snomed.info/sct"), Some("900000000000548007"))
                                | (
                                    Some("http://terminology.hl7.org/CodeSystem/designation-usage"),
                                    Some("display")
                                )
                        )
                    })
                    && covered(d.language().unwrap_or(default))
            })
        {
            let bound = if version.is_empty() {
                s.to_owned()
            } else {
                format!("{s}|{version}")
            };
            // the language of the designation shown as the display (lookup.js: pd.language)
            let shown = chosen_display;
            // (one in a language asked for, where the same text is in several)
            let same = |d: &&Designation| shown.is_some() && d.value() == shown;
            let used = f
                .designations()
                .iter()
                .filter(same)
                .find(|d| d.language().is_some_and(covered))
                .or_else(|| f.designations().iter().find(same))
                .and_then(|d| d.language())
                .unwrap_or(default);
            // the languages as FHIRsmith restates them (library/languages.js fromAcceptLanguage,
            // asString): by quality, highest first, `tag; q=Q` where the quality is not 1
            let asked = lang_prefs.format_summary(true);
            // after the display, as FHIRsmith lists it (tx/workers/lookup.js doLookup)
            let at = parts
                .iter()
                .position(|p| p.name == "display")
                .map_or(parts.len(), |i| i + 1);
            parts.insert(at, Param::value("warning","valueString",format!("There is no display in the language '{asked}' for the code '{code}' in {bound}, so the display is in the default language '{used}'")));
        }
    }
    Ok(())
}

/// A CodeSystem resource concept's `display()` for related codes (`parent`/`child`
/// `description` in `$lookup`, matching `tx/cs/cs-cs.js` `display()` + `tx/cs/cs-api.js`
/// `_displayFromSupplements()`).
fn resource_relative_display(view: &View, metadata: &Value, p: &Value, relative: &Fact) -> String {
    let raw_langs = string(p, "displayLanguage")
        .or_else(|| string(p, "__Accept-Language"))
        .or_else(|| string(p, "__Content-Language"));
    let langs: Vec<&str> = match raw_langs {
        Some(raw) => crate::LanguagePreferences::parse(raw).active_named_tags(),
        None => vec!["en"],
    };
    let matches_langs = |lang: &str| {
        langs
            .iter()
            .any(|wanted| crate::indexed::language_matches(lang, wanted))
    };
    // 1. Supplement concept.display whose supplement.language matches langs.
    for (d, _) in &relative.designation_sources {
        if d.use_code() == Some("preferredForLanguage")
            && d.language().is_some_and(matches_langs)
            && let Some(val) = d.value()
        {
            return val.to_owned();
        }
    }
    // 2. Supplement concept.designation whose language (or supplement.language) matches langs.
    for (d, src) in &relative.designation_sources {
        let supp_lang = if d.no_language() {
            let (u, v) = match src.as_str().split_once('|') {
                Some((u, v)) => (u, Some(v)),
                None => (src.as_str(), None),
            };
            view.resolve_metadata("CodeSystem", u, v)
                .and_then(|m| field(&m, "language").map(str::to_owned))
        } else {
            None
        };
        let lang = d.language().or(supp_lang.as_deref());
        if lang.is_some_and(matches_langs)
            && let Some(val) = d.value()
        {
            return val.to_owned();
        }
    }
    // 3. Supplement concept.display where the supplement has no language.
    if let Some(neutral) = &relative.neutral_designations {
        for d in neutral {
            if d.no_language()
                && d.no_use()
                && !relative.designation_sources.iter().any(|(s, _)| s == d)
                && let Some(val) = d.value()
            {
                return val.to_owned();
            }
        }
    }
    // 4. Reserved code space display (extension-codes supplement or defaultDisplay).
    if relative.extension_display.is_some() {
        return relative.display().unwrap_or("").to_owned();
    }
    // 5. Base concept display and non-supplement designations.
    let base_display = if relative.localized_designation.is_some() {
        relative.base_display.as_deref()
    } else {
        relative.base_display.as_deref().or(relative.display())
    };
    let is_english_or_nothing = langs
        .iter()
        .all(|l| l.is_empty() || *l == "en" || *l == "en-US");
    if !langs.is_empty() && !is_english_or_nothing {
        for lang in &langs {
            for d in relative.designations() {
                if relative.designation_sources.iter().any(|(s, _)| s == d) {
                    continue;
                }
                if let Some(d_lang) = d.language()
                    && crate::indexed::language_matches(d_lang, lang)
                    && let Some(val) = d.value()
                {
                    return val.trim().to_owned();
                }
            }
        }
        if let Some(cs_lang) = field(metadata, "language")
            && langs
                .iter()
                .any(|lang| crate::indexed::language_matches(cs_lang, lang))
        {
            return base_display.unwrap_or("").trim().to_owned();
        }
    }
    base_display.unwrap_or("").trim().to_owned()
}

/// A code system resource's name for `$lookup` (tx/cs/cs-cs.js `lookupName`): its title, in
/// the first language asked for that the resource's language or a title translation has (by
/// primary language), else as written; its name when it has no title.
fn resource_lookup_name<'a>(metadata: &'a Value, languages: Option<&str>) -> Option<&'a str> {
    let Some(title) = field(metadata, "title") else {
        return field(metadata, "name");
    };
    let base = |tag: &str| tag.split('-').next().unwrap_or(tag).to_ascii_lowercase();
    let asked_prefs = crate::LanguagePreferences::parse(languages.unwrap_or(""));
    let asked = asked_prefs.ranges();
    let translations = list(&metadata["_title"], "extension")
        .iter()
        .filter(|e| e["url"] == "http://hl7.org/fhir/StructureDefinition/translation")
        .filter_map(|e| {
            let part = |name: &str, kind: &str| {
                list(e, "extension")
                    .iter()
                    .find(|x| x["url"] == name)
                    .and_then(|x| field(x, kind))
            };
            Some((part("lang", "valueCode")?, part("content", "valueString")?))
        })
        .collect::<Vec<_>>();
    for (tag, _) in asked {
        let want = base(tag);
        if field(metadata, "language").is_some_and(|l| base(l) == want) {
            return Some(title);
        }
        if let Some((_, content)) = translations.iter().find(|(l, _)| base(l) == want) {
            return Some(content);
        }
    }
    Some(title)
}

/// What a lookup of a Coding says, as parts of the property that holds it: its definition
/// and parents as subproperties, and its designations.
fn coding_details(view: &View, coding: &Coding) -> Tx<Vec<Param<'static>>> {
    let (Some(system), Some(code)) = (coding.system(), coding.code()) else {
        return Ok(vec![]);
    };
    let Ok(version) = view.version(system, coding.version()) else {
        return Ok(vec![]);
    };
    let Some(f) = view.fact(system, ver(&version), code)? else {
        return Ok(vec![]);
    };
    let sub = |code: &'static str, kind: &'static str, value: Value| {
        Param::parts(
            "subproperty",
            vec![
                Param::value("code", "valueCode", code),
                Param::value("value", kind, value),
            ],
        )
    };
    let mut out = vec![];
    if let Some(d) = &f.definition {
        out.push(sub("definition", "valueString", d.into()));
    }
    for p in f.properties() {
        if p.code() == Some("parent")
            && let Some(v) = p.value().filter(|v| v.key() == "valueCode")
        {
            out.push(sub("parent", "valueCode", v.to_value()));
        }
    }
    for d in f.designations() {
        let mut attrs = vec![];
        view.release.lookup_designation_parts(d, None, &mut attrs);
        out.push(Param::parts("designation", attrs).into_owned());
    }
    Ok(out)
}

#[cfg(test)]
mod report_tests {
    use crate::Catalog;
    use serde_json::{Value, json};
    use std::sync::Arc;

    /// The property codes `$lookup` lists for `code` with these `property` parameters.
    fn listed(catalog: &Arc<Catalog>, names: &[&str]) -> Vec<String> {
        let mut parameter = vec![
            json!({"name":"system","valueUri":"urn:test:report"}),
            json!({"name":"code","valueCode":"A"}),
        ];
        parameter.extend(
            names
                .iter()
                .map(|n| json!({"name":"property","valueCode":n})),
        );
        let p = json!({"resourceType":"Parameters","parameter":parameter});
        let out: Value =
            crate::engine::execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p).unwrap();
        let params = out["parameter"].as_array().cloned().unwrap_or_default();
        let mut codes: Vec<String> = (params.iter().filter(|p| p["name"] == "property"))
            .filter_map(|p| p["part"][0]["valueCode"].as_str().map(str::to_owned))
            // (`inactive`, `notSelectable`: lookup.js reports them of its own)
            .filter(|c| c != "inactive" && c != "notSelectable")
            .collect();
        codes.sort();
        codes
    }

    /// item_use.reported_as: the items of that use are listed as a property, for any system,
    /// and are not designations.
    #[test]
    fn an_item_use_reported_as_a_property() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("uses.db");
        let db = crate::edition::test_file::create(
            &path,
            "urn:test:report",
            1,
            1,
            |_| "A".into(),
            |_| Some("A".into()),
            &[],
        );
        db.execute_batch(
            "INSERT INTO item_use(use_id,system,code,display,as_property) VALUES(1,'urn:test:report','ALSO',NULL,'alsoKnownAs');
             INSERT INTO property(id,cs_id,code,shape,fhir_type) VALUES(1,1,'alsoKnownAs','item-use','string');
             INSERT INTO item VALUES(2,1,0,NULL,1,'en',1,'another name',1,0,NULL);",
        )
        .unwrap();
        drop(db);
        let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());
        assert_eq!(listed(&catalog, &["alsoKnownAs"]), ["alsoKnownAs"]);
        // (listed by default too, as any property with report NULL)
        assert_eq!(listed(&catalog, &[]), ["alsoKnownAs"]);
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"system","valueUri":"urn:test:report"},{"name":"code","valueCode":"A"}]});
        let out: Value =
            crate::engine::execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p).unwrap();
        let designations: Vec<&Value> = out["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["name"] == "designation")
            .collect();
        assert!(
            !designations
                .iter()
                .any(|d| d.to_string().contains("another name")),
            "{out}"
        );
    }

    /// Catalog `report`: NULL listed by default; `named` only when asked for by name or `*`;
    /// `never` not even then.
    #[test]
    fn report_named_is_listed_when_asked_by_name_or_star_never_by_default() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("report.db");
        let db = crate::edition::test_file::create(
            &path,
            "urn:test:report",
            1,
            1,
            |_| "A".into(),
            |_| Some("A".into()),
            &[],
        );
        db.execute_batch(
            "INSERT INTO property(id,cs_id,code,shape,fhir_type,lookup,expansion) VALUES
               (1,1,'plain','literal','string','default','asked'),(2,1,'asked','literal','string','named','asked'),
               (3,1,'hidden','literal','string','never','never');
             INSERT INTO literal(subject_id,property_id,group_id,value,active) VALUES(1,1,0,'p',1),(1,2,0,'a',1),(1,3,0,'h',1);",
        )
        .unwrap();
        drop(db);
        let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());
        assert_eq!(listed(&catalog, &[]), ["plain"]);
        assert_eq!(listed(&catalog, &["asked"]), ["asked"]);
        assert_eq!(listed(&catalog, &["*"]), ["asked", "plain"]);
        assert!(listed(&catalog, &["hidden"]).is_empty());
    }

    /// Named-property `$lookup` pushes `PropertyMask::Named` + `DesignationMask::None` down
    /// into SQLite (skipping unrequested links, literals, children, definitions, and
    /// designations), preserves case-insensitive property/alias matching, and eliminates
    /// redundant `item`/`record` queries on editions with `inactive_items`.
    #[test]
    fn named_property_lookup_narrows_edition_reads_with_full_parity() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("named_lookup.db");
        let db = crate::edition::test_file::create(
            &path,
            "urn:test:named",
            3,
            3,
            |i| match i {
                1 => "ROOT".into(),
                2 => "MID".into(),
                3 => "LEAF".into(),
                _ => unreachable!(),
            },
            |i| match i {
                1 => Some("Root Concept".into()),
                2 => Some("Middle Concept".into()),
                3 => Some("Leaf Concept".into()),
                _ => unreachable!(),
            },
            &[],
        );
        db.execute_batch(
            "INSERT INTO meta VALUES('grammar','\"snomed\"');
             INSERT INTO property(id,cs_id,code,fhir_code,also_asked_as,shape,fhir_type,subsumption,lookup,expansion) VALUES
               (1,1,'116680003','parent',NULL,'link','code',1,'default','asked'),
               (2,1,'child',NULL,NULL,'link','code',0,'default','asked'),
               (3,1,'moduleId',NULL,'[\"module\"]','literal','code',0,'default','asked'),
               (4,1,'effectiveTime',NULL,NULL,'literal','string',0,'default','asked'),
               (5,1,'otherLit',NULL,NULL,'literal','string',0,'default','asked'),
               (6,1,'definitionStatusId','sufficientlyDefined',NULL,'link','code',0,'named','asked');
             UPDATE property SET inverse_of=1 WHERE id=2;
             UPDATE property SET true_value='ROOT' WHERE id=6;
             INSERT INTO link(subject_id,property_id,group_id,target_id,active,seq) VALUES
               (2,1,0,1,1,1),
               (3,1,0,2,1,1),
               (2,6,0,1,1,1);
             INSERT INTO ix_in(target_id,property_id,active,group_id,seq,subject_id) VALUES
               (1,1,1,0,1,2),
               (2,1,1,0,1,3);
             INSERT INTO literal(subject_id,property_id,group_id,value,active,seq) VALUES
               (2,3,0,'MOD-1',1,1),
               (2,4,0,'20260101',1,1),
               (2,5,0,'UNWANTED',1,1);
             INSERT INTO item_use(use_id,system,code,display,role,as_property) VALUES
               (1,'urn:test:named','900000000000013009','Synonym','synonym',NULL),
               (2,'urn:test:named','AKA','Also Known As',NULL,'alsoKnownAs');
             INSERT INTO property(id,cs_id,code,shape,fhir_type) VALUES
               (7,1,'alsoKnownAs','item-use','string');
             INSERT INTO item(id,concept_id,kind,external_id,cs_id,language,use_id,text,active,preferred,rank) VALUES
               (10,2,0,NULL,1,'en',1,'Active Middle Syn',1,1,1),
               (11,2,0,NULL,1,'en',1,'Retired Middle Syn',0,0,2),
               (12,2,0,NULL,1,'en',2,'Related Name Value',1,0,NULL),
               (13,2,1,NULL,1,'en',NULL,'Middle definition text',1,1,NULL);",
        )
        .unwrap();
        drop(db);

        let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());
        let run = |props: &[&str]| -> Value {
            let mut parameter = vec![
                json!({"name":"system","valueUri":"urn:test:named"}),
                json!({"name":"code","valueCode":"MID"}),
            ];
            parameter.extend(
                props
                    .iter()
                    .map(|n| json!({"name":"property","valueCode":n})),
            );
            let p = json!({"resourceType":"Parameters","parameter":parameter});
            crate::engine::execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p).unwrap()
        };
        let prop_codes = |out: &Value| -> Vec<String> {
            let mut codes: Vec<String> = out["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|p| p["name"] == "property")
                .filter_map(|p| p["part"][0]["valueCode"].as_str().map(str::to_owned))
                .collect();
            codes.sort();
            codes
        };
        let desig_values = |out: &Value| -> Vec<String> {
            out["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|p| p["name"] == "designation")
                .filter_map(|p| {
                    p["part"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|part| part["name"] == "value")
                        .and_then(|part| part["valueString"].as_str())
                        .map(str::to_owned)
                })
                .collect()
        };

        // 1. Direct projection verification: `for_named_lookup` skips unrequested links/literals/children/designations/definition.
        let base_view = catalog.view(vec![], &json!({}));
        let narrow = base_view
            .for_named_lookup(vec!["PARENT".into()], false, true)
            .fact_once("urn:test:named", None, "MID")
            .unwrap()
            .unwrap();
        let narrow_codes: Vec<&str> = narrow
            .properties()
            .iter()
            .filter_map(|p| p.code())
            .collect();
        assert_eq!(narrow_codes, vec!["parent"]);
        assert!(narrow.designations().is_empty());
        assert!(narrow.definition().is_none());

        // 2. Named-property `$lookup` (including case-insensitive + alias + computed + item-use).
        assert_eq!(prop_codes(&run(&["PARENT"])), vec!["parent"]);
        assert_eq!(prop_codes(&run(&["child"])), vec!["child"]);
        assert_eq!(prop_codes(&run(&["MODULE"])), vec!["moduleId"]);
        assert_eq!(prop_codes(&run(&["EffectiveTime"])), vec!["effectiveTime"]);
        assert_eq!(
            prop_codes(&run(&["SufficientlyDefined"])),
            vec!["sufficientlyDefined"]
        );
        assert_eq!(prop_codes(&run(&["ALSOknownAs"])), vec!["alsoKnownAs"]);
        assert_eq!(prop_codes(&run(&["inactive"])), vec!["inactive"]);
        assert!(prop_codes(&run(&["display"])).is_empty());

        // `definition` is emitted only when requested (or all).
        let with_def = run(&["definition"]);
        assert!(
            with_def["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["name"] == "definition" && p["valueString"] == "Middle definition text")
        );
        let without_def = run(&["parent"]);
        assert!(
            !without_def["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["name"] == "definition")
        );

        // 3. Inactive-items edition: unnamed, `*`, and `property=designation` all omit native
        // designations in the initial fact read and still emit both active and retired
        // designations once via `status_lookup_designations`.
        let unnamed_fact = base_view
            .for_unnamed_lookup(true)
            .fact_once("urn:test:named", None, "MID")
            .unwrap()
            .unwrap();
        assert!(unnamed_fact.designations().is_empty());

        for req in [&[][..], &["*"][..], &["designation"][..]] {
            let out = run(req);
            let desigs = desig_values(&out);
            assert!(
                desigs.contains(&"Active Middle Syn".to_owned())
                    && desigs.contains(&"Retired Middle Syn".to_owned()),
                "req={req:?} desigs={desigs:?}"
            );
        }
    }

    /// A concept with NULL `concept.display` still falls back to its designation display
    /// when named properties omit designations on the initial masked read.
    #[test]
    fn named_property_lookup_preserves_fallback_display_when_concept_display_is_null() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("null_display.db");
        let db = crate::edition::test_file::create(
            &path,
            "urn:test:nulldisp",
            1,
            1,
            |_| "X".into(),
            |_| None,
            &[],
        );
        db.execute_batch(
            "INSERT INTO item(id,concept_id,kind,external_id,cs_id,language,use_id,text,active,preferred,rank) VALUES
               (2,1,0,NULL,1,'en',NULL,'Fallback Designation Display',1,1,1);",
        )
        .unwrap();
        drop(db);

        let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"system","valueUri":"urn:test:nulldisp"},
            {"name":"code","valueCode":"X"},
            {"name":"property","valueCode":"inactive"}
        ]});
        let out: Value =
            crate::engine::execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p).unwrap();
        let display = out["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "display")
            .and_then(|p| p["valueString"].as_str());
        assert_eq!(display, Some("Fallback Designation Display"));
    }
}
