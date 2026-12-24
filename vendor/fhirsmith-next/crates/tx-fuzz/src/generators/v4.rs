//! Fuzz Suite v4 high-yield differential parity generators (3 families):
//! - `editions_rich_deep`: Deep coverage of rich clinical editions (ICD-11 post-coordination,
//!   `post-coordination-metadata`, `source.details`, `postcoordinationScale` implicit ValueSets;
//!   CPT multi-modifier expressions & `modified` filters; OMOP domain/vocabulary/class/relationship
//!   filters & pagination; NDC 10- vs 11-digit & multi-filter combos; RxNorm TTY/SAB/STY/CUI:/
//!   relationship filters & `$subsumes`). Gracefully skips editions absent from the corpus.
//! - `multilingual_supplements_deep`: Non-English SNOMED editions (`nl`, `es`, `uk`, plus `intl`
//!   & `us`) across `$expand`/`$lookup`/`$validate-code`/`$subsumes`/ECL (`D language`, `D dialect`,
//!   `+ HISTORY-MIN/MOD/MAX`) + 2–3 stacked inline supplements on both inline CodeSystems and
//!   built-in editions (UCUM, LOINC, SNOMED, RxNorm, ICD-11).
//! - `xversion_protocol_deep`: R4↔R5 cross-version `ConceptMap` extensions (`$translate` forwards
//!   & reverse, `unmapped.url` vs `unmapped.otherMap` chaining), `ValueSet` extensions
//!   (`valueset-supplement`, `valueset-conceptOrder`, `itemWeight`, `valueset-label`,
//!   `valueset-deprecated`, `valueset-concept-comments`, `valueset-expand-group`), HTTP protocol
//!   corners (`Accept` with `fhirVersion`, GET vs POST consistency, `Prefer`, weighted
//!   `Accept-Language`, `application/x-www-form-urlencoded`), and deep `$compare`.

use serde_json::{Value, json};

use crate::types::{EditionSample, FuzzCase, FuzzCorpus, Rng};

use super::{
    ADMIN_GENDER, ADMIN_GENDER_VS, CPT, EXT_VS_SUPP, ICD11_FND, ICD11_ICF, ICD11_MMS, LOINC, NDC,
    OMOP, RXNORM, SCT, UCUM, case_raw, first_edition, form_encode, p_bool, p_canon, p_code,
    p_coding, p_int, p_res, p_str, p_uri, params, pick, qs, rich_cs, simple_cs,
};

// Cross-version ConceptMap & ValueSet extension URLs
const EXT_CM_UNMAPPED_REL: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ConceptMap.group.unmapped.relationship";
const EXT_CM_UNMAPPED_VS: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ConceptMap.group.unmapped.valueSet";
const EXT_CM_UNMAPPED_COMMENT: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ConceptMap.group.unmapped.comment";
const EXT_CM_ELEM_COMMENT: &str =
    "http://hl7.org/fhir/6.0/StructureDefinition/extension-ConceptMap.group.element.comment";
const EXT_CM_TARGET_EQUIV: &str =
    "http://hl7.org/fhir/1.0/StructureDefinition/extension-ConceptMap.element.target.equivalence";
const EXT_CM_TARGET_PRODUCT: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ConceptMap.group.element.target.product";

const EXT_VS_CONCEPT_ORDER: &str = "http://hl7.org/fhir/StructureDefinition/valueset-conceptOrder";
const EXT_ITEM_WEIGHT: &str = "http://hl7.org/fhir/StructureDefinition/itemWeight";
const EXT_VS_LABEL: &str = "http://hl7.org/fhir/StructureDefinition/valueset-label";
const EXT_VS_DEPRECATED: &str = "http://hl7.org/fhir/StructureDefinition/valueset-deprecated";
const EXT_VS_CONCEPT_COMMENTS: &str =
    "http://hl7.org/fhir/StructureDefinition/valueset-concept-comments";
const EXT_VS_EXPAND_GROUP: &str = "http://hl7.org/fhir/StructureDefinition/valueset-expand-group";

fn sample_active_or<'a>(
    ed: &'a EditionSample,
    rng: &mut Rng,
    fallback: &'a str,
) -> (&'a str, &'a str) {
    if !ed.active_codes.is_empty() {
        let (c, d) = pick(rng, &ed.active_codes);
        (c.as_str(), d.as_str())
    } else {
        (fallback, "")
    }
}

fn sample_inactive_or<'a>(ed: &'a EditionSample, rng: &mut Rng) -> Option<(&'a str, &'a str)> {
    if ed.inactive_codes.is_empty() {
        None
    } else {
        let (c, d) = pick(rng, &ed.inactive_codes);
        Some((c.as_str(), d.as_str()))
    }
}

// ---------------------------------------------------------------------------
// 1. editions_rich_deep (~120–180 cases at scale 3 across R4 & R5)
// ---------------------------------------------------------------------------

pub fn gen_editions_rich_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("v4ed-{rel}-{seq:05}")
    };
    const FAM: &str = "editions_rich_deep";

    // -----------------------------------------------------------------------
    // 1A. ICD-11 (MMS, ICF, Foundation) — post-coordination, metadata, scale VS
    // -----------------------------------------------------------------------
    if let Some(icd_mms) = first_edition(corpus, ICD11_MMS) {
        let (sampled_code, sampled_disp) = sample_active_or(icd_mms, rng, "1A00");
        let (sampled_code2, _) = sample_active_or(icd_mms, rng, "5A11");

        // $lookup: property=*, property=source.details, post-coordination-metadata=true
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "icd11-lookup-star-sampled",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", ICD11_MMS),
                p_code("code", sampled_code),
                p_code("property", "*"),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "icd11-lookup-source-details",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", ICD11_MMS),
                p_code("code", "1A00"),
                p_code("property", "source.details"),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "icd11-lookup-postcoord-metadata",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", ICD11_MMS),
                p_code("code", "1A03"),
                p_bool("post-coordination-metadata", true),
                p_code("property", "*"),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "icd11-lookup-postcoord-stem-ext",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", ICD11_MMS),
                p_code("code", "1A00&XN8P1"),
                p_code("property", "*"),
                p_bool("post-coordination-metadata", true),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "icd11-lookup-postcoord-multi-cluster",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", ICD11_MMS),
                p_code("code", "NA00.2&XK8G&XJ9NV/PG50&XE3HC&XE266"),
                p_code("property", "*"),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "icd11-lookup-postcoord-stem-slash",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", ICD11_MMS),
                p_code("code", "NA00.2/PG50"),
                p_code("property", "source.details"),
            ]),
        ));

        // $validate-code: valid post-coordinated, multi-ext, reordered, invalid stem/ext/axis, wrong display
        let vc_cases: &[(&str, &str, Option<&str>)] = &[
            ("icd11-vc-postcoord-stem-ext", "1A00&XN8P1", None),
            (
                "icd11-vc-postcoord-multi-ext",
                "NA00.2&XK8G&XJ9NV/PG50&XE3HC&XE266",
                None,
            ),
            (
                "icd11-vc-postcoord-residual",
                "344162786/unspecified&916407020",
                None,
            ),
            ("icd11-vc-postcoord-bad-ext", "1A00&UNKNOWN_EXT", None),
            ("icd11-vc-postcoord-bad-stem", "ZZZ99&XN8P1", None),
            ("icd11-vc-postcoord-wrong-axis", "1A00&XK8G", None),
            (
                "icd11-vc-wrong-display",
                "1A00",
                Some("Wrong Cholera Display"),
            ),
        ];
        for (subkind, code, disp) in vc_cases {
            let mut ps = vec![p_uri("url", ICD11_MMS), p_code("code", code)];
            if let Some(d) = disp {
                ps.push(p_str("display", d));
            }
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                *subkind,
                rel,
                "/CodeSystem/$validate-code",
                params(ps),
            ));
        }

        // $subsumes: parent/child, equivalent, not-subsumed, post-coordinated
        let (pc_child, pc_parent) = if !icd_mms.parent_child.is_empty() {
            let (c, p) = pick(rng, &icd_mms.parent_child);
            (c.as_str(), p.as_str())
        } else {
            ("2099226249", "344162786")
        };
        for (subkind, a, b) in [
            ("icd11-subsumes-parent-child", pc_parent, pc_child),
            ("icd11-subsumes-equiv-alias", "1A00", "257068234"),
            ("icd11-subsumes-not-subsumed", sampled_code, sampled_code2),
            ("icd11-subsumes-postcoord-spec", "1A00", "1A00&XN8P1"),
            (
                "icd11-subsumes-postcoord-reorder",
                "NA00.2&XK8G&XJ9NV",
                "NA00.2&XJ9NV&XK8G",
            ),
        ] {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                subkind,
                rel,
                "/CodeSystem/$subsumes",
                params(vec![
                    p_uri("system", ICD11_MMS),
                    p_code("codeA", a),
                    p_code("codeB", b),
                ]),
            ));
        }

        // $expand with concept is-a, descendent-of, parent, child filters
        for (subkind, prop, op, val) in [
            ("icd11-expand-is-a", "concept", "is-a", pc_parent),
            (
                "icd11-expand-desc-of",
                "concept",
                "descendent-of",
                pc_parent,
            ),
            ("icd11-expand-parent-eq", "parent", "=", pc_parent),
            ("icd11-expand-child-eq", "child", "=", pc_child),
        ] {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                subkind,
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res(
                        "valueSet",
                        json!({
                            "resourceType": "ValueSet",
                            "url": format!("urn:v4:ed:{subkind}:{rel}"),
                            "status": "active",
                            "compose": {
                                "include": [{
                                    "system": ICD11_MMS,
                                    "filter": [{"property": prop, "op": op, "value": val}],
                                }]
                            }
                        }),
                    ),
                    p_int("count", 5),
                ]),
            ));
        }

        // postcoordinationScale implicit ValueSets ($expand + $validate-code)
        let scale_inf_agent =
            "http://id.who.int/icd/release/11/mms/344162786/postcoordinationScale/infectiousAgent";
        let scale_bad =
            "http://id.who.int/icd/release/11/mms/344162786/postcoordinationScale/nonexistentAxis";
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "icd11-scale-vs-expand-agent",
            rel,
            "/ValueSet/$expand",
            params(vec![p_uri("url", scale_inf_agent), p_int("count", 10)]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "icd11-scale-vs-vc-valid",
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_uri("url", scale_inf_agent),
                p_uri("system", ICD11_MMS),
                p_code("code", "XN6P4"),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "icd11-scale-vs-bad-axis",
            rel,
            "/ValueSet/$expand",
            params(vec![p_uri("url", scale_bad), p_int("count", 5)]),
        ));

        // ICF dot-qualifier & scale VS when ICF edition is loaded
        if first_edition(corpus, ICD11_ICF).is_some() {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "icd11-icf-postcoord-dot-vc",
                rel,
                "/CodeSystem/$validate-code",
                params(vec![p_uri("url", ICD11_ICF), p_code("code", "d5409.qp3")]),
            ));
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "icd11-icf-scale-vs-expand",
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_uri(
                        "url",
                        "http://id.who.int/icd/release/11/icf/1005813390/postcoordinationScale/barrierOrFacilitator",
                    ),
                    p_int("count", 8),
                ]),
            ));
        }

        // Foundation lookup with source.details + post-coordination-metadata when present
        if let Some(icd_fnd) = first_edition(corpus, ICD11_FND) {
            let (fc, _) = sample_active_or(icd_fnd, rng, "257068234");
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "icd11-fnd-lookup-star-meta",
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", ICD11_FND),
                    p_code("code", fc),
                    p_code("property", "*"),
                    p_bool("post-coordination-metadata", true),
                ]),
            ));
        }

        // Scale-driven randomized ICD-11 probes
        for idx in 0..scale.min(2) {
            let (rc, rd) = sample_active_or(icd_mms, rng, "1A00");
            if idx % 2 == 0 {
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("icd11-rand-lookup-{idx}"),
                    rel,
                    "/CodeSystem/$lookup",
                    params(vec![
                        p_uri("system", ICD11_MMS),
                        p_code("code", rc),
                        p_code("property", *pick(rng, &["*", "source.details", "parent"])),
                        p_bool("post-coordination-metadata", rng.gen_bool(1, 2)),
                    ]),
                ));
            } else {
                let mut ps = vec![
                    p_uri("url", ICD11_MMS),
                    p_code("code", rc),
                    p_bool("lenient-display-validation", rng.gen_bool(1, 2)),
                ];
                if !rd.is_empty() && rng.gen_bool(1, 2) {
                    ps.push(p_str("display", rd));
                } else if !sampled_disp.is_empty() {
                    ps.push(p_str("display", sampled_disp));
                }
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("icd11-rand-vc-{idx}"),
                    rel,
                    "/CodeSystem/$validate-code",
                    params(ps),
                ));
            }
        }
    }

    // -----------------------------------------------------------------------
    // 1B. CPT — multi-modifier expressions, modified=true/false filters, lookup, subsumes
    // -----------------------------------------------------------------------
    if let Some(cpt_ed) = first_edition(corpus, CPT) {
        let (base_c, _) = sample_active_or(cpt_ed, rng, "99213");
        let mod1 = cpt_ed
            .cpt_modifiers
            .first()
            .map(String::as_str)
            .unwrap_or("25");
        let mod2 = cpt_ed
            .cpt_modifiers
            .get(1)
            .map(String::as_str)
            .unwrap_or("59");
        let sampled_mod_expr = format!("{base_c}:{mod1}");

        // $lookup on single-mod, multi-mod, kind, modified
        for (subkind, code, props) in [
            ("cpt-lookup-star-multi-mod", "99213:25:59", vec!["*"]),
            (
                "cpt-lookup-kind-modified-expr",
                "99213:25",
                vec!["kind", "modified"],
            ),
            ("cpt-lookup-bad-modifier", "99213:ZZ", vec!["*"]),
        ] {
            let mut ps = vec![p_uri("system", CPT), p_code("code", code)];
            for pr in props {
                ps.push(p_code("property", pr));
            }
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                subkind,
                rel,
                "/CodeSystem/$lookup",
                params(ps),
            ));
        }

        // $validate-code on CodeSystem (valid multi-mod, invalid modifier, unknown base)
        for (subkind, code) in [
            ("cpt-cs-vc-single-mod", "99213:25"),
            ("cpt-cs-vc-multi-mod", "99213:25:59"),
            ("cpt-cs-vc-invalid-mod", "99213:ZZ"),
            ("cpt-cs-vc-unknown-base", "00000:25"),
        ] {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                subkind,
                rel,
                "/CodeSystem/$validate-code",
                params(vec![p_uri("url", CPT), p_code("code", code)]),
            ));
        }

        // $expand & $validate-code with modified=true and modified=false filters
        let vs_mod_true = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:v4:ed:cpt-mod-true:{rel}"),
            "status": "active",
            "compose": {
                "include": [{
                    "system": CPT,
                    "filter": [{"property": "modified", "op": "=", "value": "true"}],
                }]
            }
        });
        let vs_mod_false = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:v4:ed:cpt-mod-false:{rel}"),
            "status": "active",
            "compose": {
                "include": [{
                    "system": CPT,
                    "filter": [{"property": "modified", "op": "=", "value": "false"}],
                }]
            }
        });
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "cpt-expand-modified-true",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_mod_true.clone()),
                p_int("count", 5),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "cpt-expand-modified-false",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_mod_false.clone()),
                p_int("count", 5),
            ]),
        ));
        for (subkind, vs, code) in [
            ("cpt-vs-mod-true-vc-multi", &vs_mod_true, "99213:25:59"),
            ("cpt-vs-mod-true-vc-base", &vs_mod_true, "99213"),
            ("cpt-vs-mod-false-vc-base", &vs_mod_false, "99213"),
            ("cpt-vs-mod-false-vc-mod", &vs_mod_false, "99213:25"),
        ] {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                subkind,
                rel,
                "/ValueSet/$validate-code",
                params(vec![
                    p_res("valueSet", vs.clone()),
                    p_uri("system", CPT),
                    p_code("code", code),
                ]),
            ));
        }

        // $subsumes on CPT expressions
        for (subkind, a, b) in [
            ("cpt-subsumes-base-mod", "99213", "99213:25"),
            ("cpt-subsumes-mod-multimod", "99213:25", "99213:25:59"),
            ("cpt-subsumes-unrelated", "99213", "99214"),
        ] {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                subkind,
                rel,
                "/CodeSystem/$subsumes",
                params(vec![
                    p_uri("system", CPT),
                    p_code("codeA", a),
                    p_code("codeB", b),
                ]),
            ));
        }

        // Scale-driven sampled CPT modifier probes
        for idx in 0..scale.min(2) {
            let expr = if idx == 0 {
                sampled_mod_expr.clone()
            } else {
                let (rc, _) = sample_active_or(cpt_ed, rng, "99214");
                format!("{rc}:{mod1}:{mod2}")
            };
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("cpt-rand-mod-vc-{idx}"),
                rel,
                "/CodeSystem/$validate-code",
                params(vec![p_uri("url", CPT), p_code("code", &expr)]),
            ));
        }
    }

    // -----------------------------------------------------------------------
    // 1C. OMOP — lookup, validate-code, domain/vocab/class/standard/relationship filters
    // -----------------------------------------------------------------------
    if let Some(omop_ed) = first_edition(corpus, OMOP) {
        let (oc_act, _) = sample_active_or(omop_ed, rng, "201826");

        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "omop-lookup-star",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", OMOP),
                p_code("code", oc_act),
                p_code("property", "*"),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "omop-lookup-dates-domain",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", OMOP),
                p_code("code", oc_act),
                p_code("property", "valid-start-date"),
                p_code("property", "valid-end-date"),
                p_code("property", "domain-id"),
                p_code("property", "vocabulary-id"),
                p_code("property", "concept-class-id"),
                p_code("property", "standard-concept"),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "omop-vc-active-wrong-display",
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", OMOP),
                p_code("code", oc_act),
                p_str("display", "Wrong OMOP Concept Display"),
            ]),
        ));
        if let Some((oc_inact, _)) = sample_inactive_or(omop_ed, rng) {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "omop-vc-inactive-activeOnly",
                rel,
                "/CodeSystem/$validate-code",
                params(vec![
                    p_uri("url", OMOP),
                    p_code("code", oc_inact),
                    p_bool("activeOnly", true),
                ]),
            ));
        }

        // OMOP $expand filters: domain, vocabulary, concept-class, standard-concept, relationships, intersections, pagination
        let omop_filters: &[(&str, Value, bool, i64, i64)] = &[
            (
                "omop-exp-domain-eq-page",
                json!([{"property": "domain", "op": "=", "value": "Condition"}]),
                true,
                5,
                2,
            ),
            (
                "omop-exp-vocab-in",
                json!([{"property": "vocabulary", "op": "in", "value": "SNOMED,LOINC"}]),
                true,
                5,
                0,
            ),
            (
                "omop-exp-class-exists",
                json!([{"property": "concept-class", "op": "exists", "value": "true"}]),
                false,
                5,
                0,
            ),
            (
                "omop-exp-standard-s",
                json!([{"property": "standard-concept", "op": "=", "value": "S"}]),
                true,
                5,
                1,
            ),
            (
                "omop-exp-rel-maps-to-exists",
                json!([{"property": "Maps to", "op": "exists", "value": "true"}]),
                false,
                5,
                0,
            ),
            (
                "omop-exp-rel-isa-in",
                json!([{"property": "Is a", "op": "in", "value": format!("{oc_act},201826")}]),
                false,
                5,
                0,
            ),
            (
                "omop-exp-multi-intersection",
                json!([
                    {"property": "domain", "op": "=", "value": "Condition"},
                    {"property": "standard-concept", "op": "=", "value": "S"},
                    {"property": "vocabulary-id", "op": "=", "value": "SNOMED"},
                ]),
                true,
                5,
                0,
            ),
        ];
        for (subkind, flts, active_only, count, offset) in omop_filters {
            let mut ps = vec![
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:v4:ed:{subkind}:{rel}"),
                        "status": "active",
                        "compose": {
                            "include": [{
                                "system": OMOP,
                                "filter": flts,
                            }]
                        }
                    }),
                ),
                p_int("count", *count),
            ];
            if *offset > 0 {
                ps.push(p_int("offset", *offset));
            }
            if *active_only {
                ps.push(p_bool("activeOnly", true));
            }
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                *subkind,
                rel,
                "/ValueSet/$expand",
                params(ps),
            ));
        }

        // Scale-driven OMOP domain/pagination probes
        const OMOP_DOMAINS: &[&str] = &["Condition", "Drug", "Measurement", "Procedure", "Device"];
        for idx in 0..scale.min(2) {
            let dom = *pick(rng, OMOP_DOMAINS);
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("omop-rand-domain-{idx}"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res(
                        "valueSet",
                        json!({
                            "resourceType": "ValueSet",
                            "url": format!("urn:v4:ed:omop-rand-{idx}:{rel}"),
                            "status": "active",
                            "compose": {
                                "include": [{
                                    "system": OMOP,
                                    "filter": [{"property": "domain", "op": "=", "value": dom}],
                                }]
                            }
                        }),
                    ),
                    p_bool("activeOnly", idx % 2 == 0),
                    p_int("count", 4),
                    p_int("offset", (idx as i64) * 2),
                ]),
            ));
        }
    }

    // -----------------------------------------------------------------------
    // 1D. NDC — 10-digit vs 11-digit, lookup, validate-code, multi-filter expand
    // -----------------------------------------------------------------------
    if let Some(ndc_ed) = first_edition(corpus, NDC) {
        let (ndc_c, _) = sample_active_or(ndc_ed, rng, "0002-0013-03");
        // 10-digit & 11-digit $lookup + $validate-code
        for (subkind, code) in [
            ("ndc-lookup-10digit", "0002-0013-03"),
            ("ndc-lookup-11digit", "00002001303"),
        ] {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                subkind,
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", NDC),
                    p_code("code", code),
                    p_code("property", "*"),
                ]),
            ));
        }
        for (subkind, code, disp) in [
            ("ndc-vc-10digit", ndc_c, None),
            ("ndc-vc-11digit", "00002001303", None),
            (
                "ndc-vc-11digit-wrong-disp",
                "00002001303",
                Some("Wrong NDC"),
            ),
        ] {
            let mut ps = vec![p_uri("url", NDC), p_code("code", code)];
            if let Some(d) = disp {
                ps.push(p_str("display", d));
            }
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                subkind,
                rel,
                "/CodeSystem/$validate-code",
                params(ps),
            ));
        }

        // NDC $expand filters: code-type, org, class, ingredient (= and in), multi-filter combos
        let ndc_filters: &[(&str, Value)] = &[
            (
                "ndc-exp-codetype-product",
                json!([{"property": "code-type", "op": "=", "value": "product"}]),
            ),
            (
                "ndc-exp-codetype-package",
                json!([{"property": "code-type", "op": "=", "value": "package"}]),
            ),
            (
                "ndc-exp-org-eq",
                json!([{"property": "org", "op": "=", "value": "Eli Lilly and Company"}]),
            ),
            (
                "ndc-exp-class-in",
                json!([{"property": "class", "op": "in", "value": "Insulin [EPC],Insulin [CS]"}]),
            ),
            (
                "ndc-exp-ingredient-eq",
                json!([{"property": "ingredient", "op": "=", "value": "INSULIN HUMAN 100 [iU]/mL"}]),
            ),
            (
                "ndc-exp-multi-combo",
                json!([
                    {"property": "code-type", "op": "=", "value": "10-digit"},
                    {"property": "kind", "op": "=", "value": "package"},
                    {"property": "category", "op": "in", "value": "NDA,BLA"},
                ]),
            ),
        ];
        for (subkind, flts) in ndc_filters {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                *subkind,
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res(
                        "valueSet",
                        json!({
                            "resourceType": "ValueSet",
                            "url": format!("urn:v4:ed:{subkind}:{rel}"),
                            "status": "active",
                            "compose": {
                                "include": [{
                                    "system": NDC,
                                    "filter": flts,
                                }]
                            }
                        }),
                    ),
                    p_int("count", 5),
                ]),
            ));
        }
    }

    // -----------------------------------------------------------------------
    // 1E. RxNorm — lookup, validate-code, TTY/SAB/STY/CUI:/relationships, subsumes
    // -----------------------------------------------------------------------
    if let Some(rx_ed) = first_edition(corpus, RXNORM) {
        let (rx_c, _) = sample_active_or(rx_ed, rng, "44");

        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "rxnorm-lookup-star",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", RXNORM),
                p_code("code", rx_c),
                p_code("property", "*"),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "rxnorm-vc-wrong-display",
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", RXNORM),
                p_code("code", rx_c),
                p_str("display", "Wrong RxNorm Drug Display"),
            ]),
        ));

        let rx_filters: &[(&str, Value)] = &[
            (
                "rxnorm-exp-tty-in",
                json!([{"property": "TTY", "op": "in", "value": "IN,BN,PIN"}]),
            ),
            (
                "rxnorm-exp-sab-in",
                json!([{"property": "SAB", "op": "in", "value": "RXNORM,ATC"}]),
            ),
            (
                "rxnorm-exp-sty-in",
                json!([{"property": "STY", "op": "in", "value": "T109,T121"}]),
            ),
            (
                "rxnorm-exp-cui-prefix",
                json!([{"property": "has_ingredient", "op": "=", "value": "CUI:C0025462"}]),
            ),
            (
                "rxnorm-exp-rel-has-ingredient",
                json!([{"property": "has_ingredient", "op": "=", "value": "44"}]),
            ),
            (
                "rxnorm-exp-rel-tradename-of",
                json!([{"property": "tradename_of", "op": "=", "value": "44"}]),
            ),
            (
                "rxnorm-exp-multi-intersect",
                json!([
                    {"property": "SAB", "op": "=", "value": "RXNORM"},
                    {"property": "TTY", "op": "in", "value": "IN,SCD,SBD"},
                    {"property": "has_ingredient", "op": "in", "value": "44,73"},
                ]),
            ),
        ];
        for (subkind, flts) in rx_filters {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                *subkind,
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res(
                        "valueSet",
                        json!({
                            "resourceType": "ValueSet",
                            "url": format!("urn:v4:ed:{subkind}:{rel}"),
                            "status": "active",
                            "compose": {
                                "include": [{
                                    "system": RXNORM,
                                    "filter": flts,
                                }]
                            }
                        }),
                    ),
                    p_int("count", 5),
                ]),
            ));
        }

        // $subsumes on RxNorm
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "rxnorm-subsumes-pair",
            rel,
            "/CodeSystem/$subsumes",
            params(vec![
                p_uri("system", RXNORM),
                p_code("codeA", "44"),
                p_code("codeB", "316249"),
            ]),
        ));

        for idx in 0..scale.min(2) {
            let tty = *pick(rng, &["IN", "BN", "SCD", "SBD", "DF", "PIN"]);
            let sty = *pick(rng, &["T109", "T121", "T116", "T127"]);
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("rxnorm-rand-tty-sty-{idx}"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res(
                        "valueSet",
                        json!({
                            "resourceType": "ValueSet",
                            "url": format!("urn:v4:ed:rx-rand-{idx}:{rel}"),
                            "status": "active",
                            "compose": {
                                "include": [{
                                    "system": RXNORM,
                                    "filter": [
                                        {"property": "TTY", "op": "=", "value": tty},
                                        {"property": "STY", "op": "=", "value": sty},
                                    ],
                                }]
                            }
                        }),
                    ),
                    p_int("count", 4),
                ]),
            ));
        }
    }

    cases
}

// ---------------------------------------------------------------------------
// 2. multilingual_supplements_deep (~100–150 cases at scale 3 across R4 & R5)
// ---------------------------------------------------------------------------

struct SnomedEditionMeta<'a> {
    tag: &'static str,
    primary_lang: &'static str,
    alt_lang: &'static str,
    accept_lang: &'static str,
    ecl_lang: &'static str,
    ecl_dialect: &'static str,
    edition: &'a EditionSample,
}

fn collect_snomed_editions(corpus: &FuzzCorpus) -> Vec<SnomedEditionMeta<'_>> {
    let mut out = Vec::new();
    let Some(eds) = corpus.by_system.get(SCT) else {
        return out;
    };
    let mut seen_tags = std::collections::HashSet::new();
    for ed in eds {
        let name_lo = ed.name.to_ascii_lowercase();
        let ver = ed.version.as_deref().unwrap_or("");
        let meta = if ver.contains("11000146104") || name_lo.contains("-nl-") {
            Some((
                "nl",
                "nl",
                "nl-NL",
                "nl-NL, nl;q=0.8, en;q=0.5",
                "nl",
                "nl-nl",
            ))
        } else if ver.contains("449081005") || name_lo.contains("-es-") {
            Some(("es", "es", "es-AR", "es;q=0.9, en;q=0.1", "es", "es-es"))
        } else if ver.contains("83821000000107") || name_lo.contains("-uk-") {
            Some((
                "uk",
                "en-GB",
                "en-US",
                "en-GB;q=0.9, en;q=0.6",
                "en",
                "en-gb",
            ))
        } else if ver.contains("731000124108") || name_lo.contains("-us-") {
            Some((
                "us",
                "en-US",
                "en-GB",
                "en-US;q=0.9, en;q=0.5",
                "en",
                "en-us",
            ))
        } else if ver.contains("900000000000207008") || name_lo.contains("intl") {
            Some((
                "intl",
                "en",
                "de-DE",
                "de-DE;q=0.8, en;q=0.5",
                "en",
                "en-us",
            ))
        } else {
            None
        };
        if let Some((tag, primary_lang, alt_lang, accept_lang, ecl_lang, ecl_dialect)) = meta
            && seen_tags.insert(tag)
        {
            out.push(SnomedEditionMeta {
                tag,
                primary_lang,
                alt_lang,
                accept_lang,
                ecl_lang,
                ecl_dialect,
                edition: ed,
            });
        }
    }
    out
}

fn build_stacked_inline_cs_and_supps(rel: &str) -> (Value, Value, Value, Value) {
    let base_url = format!("urn:v4:ms:base-cs:{rel}");
    let cs = json!({
        "resourceType": "CodeSystem",
        "id": format!("v4-ms-base-{rel}"),
        "url": base_url,
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "hierarchyMeaning": "is-a",
        "property": [
            {"code": "tier", "uri": "urn:v4:ms:prop:tier", "type": "code"},
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
        ],
        "concept": [
            {
                "code": "ROOT",
                "display": "Clinical Root",
                "property": [{"code": "tier", "valueCode": "core"}],
                "concept": [
                    {
                        "code": "MID",
                        "display": "Intermediate Group",
                        "property": [{"code": "tier", "valueCode": "core"}],
                        "concept": [
                            {
                                "code": "LEAF1",
                                "display": "Primary Leaf",
                                "property": [{"code": "tier", "valueCode": "core"}],
                            },
                            {
                                "code": "LEAF2",
                                "display": "Secondary Leaf",
                                "property": [{"code": "tier", "valueCode": "aux"}],
                            },
                        ],
                    },
                    {
                        "code": "RETIRED1",
                        "display": "Retired Branch",
                        "property": [
                            {"code": "tier", "valueCode": "aux"},
                            {"code": "inactive", "valueBoolean": true},
                        ],
                    },
                ],
            }
        ],
    });

    // Supplement 1 (versioned target): de + fr designations + score + suppTag
    let supp1 = json!({
        "resourceType": "CodeSystem",
        "id": format!("v4-ms-supp1-{rel}"),
        "url": format!("urn:v4:ms:supp1:{rel}"),
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": format!("{base_url}|1.0"),
        "property": [
            {"code": "score", "uri": "urn:v4:ms:prop:score", "type": "integer"},
            {"code": "suppTag", "uri": "urn:v4:ms:prop:suppTag", "type": "code"},
        ],
        "concept": [
            {
                "code": "ROOT",
                "designation": [
                    {"language": "de", "value": "Klinische Wurzel S1"},
                    {"language": "fr", "value": "Racine Clinique S1"},
                ],
                "property": [
                    {"code": "score", "valueInteger": 10},
                    {"code": "suppTag", "valueCode": "s1"},
                ],
            },
            {
                "code": "MID",
                "designation": [
                    {"language": "de", "value": "Zwischengruppe S1"},
                    {"language": "fr", "value": "Groupe Intermediaire S1"},
                ],
                "property": [
                    {"code": "score", "valueInteger": 20},
                    {"code": "suppTag", "valueCode": "s1"},
                ],
            },
            {
                "code": "LEAF1",
                "designation": [
                    {"language": "de", "value": "Primaeres Blatt S1"},
                    {"language": "fr", "value": "Feuille Primaire S1"},
                ],
                "property": [
                    {"code": "score", "valueInteger": 30},
                    {"code": "suppTag", "valueCode": "s1"},
                ],
            },
        ],
    });

    // Supplement 2 (unversioned target): es + overlapping de & en + overlapping score + priority
    let supp2 = json!({
        "resourceType": "CodeSystem",
        "id": format!("v4-ms-supp2-{rel}"),
        "url": format!("urn:v4:ms:supp2:{rel}"),
        "version": "2.0",
        "status": "active",
        "content": "supplement",
        "supplements": base_url,
        "property": [
            {"code": "score", "uri": "urn:v4:ms:prop:score", "type": "integer"},
            {"code": "priority", "uri": "urn:v4:ms:prop:priority", "type": "code"},
        ],
        "concept": [
            {
                "code": "ROOT",
                "designation": [
                    {"language": "es", "value": "Raiz Clinica S2"},
                    {"language": "de", "value": "Klinische Wurzel S2"},
                ],
                "property": [
                    {"code": "score", "valueInteger": 15},
                    {"code": "priority", "valueCode": "high"},
                ],
            },
            {
                "code": "MID",
                "designation": [
                    {"language": "es", "value": "Grupo Intermedio S2"},
                    {
                        "language": "en",
                        "use": {"system": SCT, "code": "900000000000013009"},
                        "value": "Mid Synonym S2",
                    },
                ],
                "property": [{"code": "priority", "valueCode": "high"}],
            },
            {
                "code": "LEAF1",
                "designation": [
                    {"language": "es", "value": "Hoja Primaria S2"},
                    {"language": "de", "value": "Primaeres Blatt S2"},
                ],
                "property": [
                    {"code": "score", "valueInteger": 35},
                    {"code": "priority", "valueCode": "high"},
                ],
            },
            {
                "code": "LEAF2",
                "designation": [
                    {"language": "es", "value": "Hoja Secundaria S2"},
                ],
                "property": [{"code": "priority", "valueCode": "low"}],
            },
        ],
    });

    // Supplement 3 (versioned target): nl + en synonym + region property
    let supp3 = json!({
        "resourceType": "CodeSystem",
        "id": format!("v4-ms-supp3-{rel}"),
        "url": format!("urn:v4:ms:supp3:{rel}"),
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": format!("{base_url}|1.0"),
        "property": [
            {"code": "region", "uri": "urn:v4:ms:prop:region", "type": "code"},
        ],
        "concept": [
            {
                "code": "MID",
                "designation": [
                    {"language": "nl", "value": "Tussengroep S3"},
                ],
                "property": [{"code": "region", "valueCode": "EU"}],
            },
            {
                "code": "LEAF1",
                "designation": [
                    {"language": "nl", "value": "Primair Blad S3"},
                    {"language": "en", "value": "Primary Leaf Alt S3"},
                ],
                "property": [{"code": "region", "valueCode": "EU"}],
            },
        ],
    });

    (cs, supp1, supp2, supp3)
}

pub fn gen_multilingual_supplements_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("v4ms-{rel}-{seq:05}")
    };
    const FAM: &str = "multilingual_supplements_deep";

    // -----------------------------------------------------------------------
    // 2A. Non-English & multilingual SNOMED editions (nl, es, uk, intl, us)
    // -----------------------------------------------------------------------
    let sct_eds = collect_snomed_editions(corpus);
    for meta in &sct_eds {
        let Some(ref ver) = meta.edition.version else {
            continue;
        };
        let (code, disp) = sample_active_or(meta.edition, rng, "73211009");
        let (sub_child, sub_parent) = if !meta.edition.parent_child.is_empty() {
            let (c, p) = pick(rng, &meta.edition.parent_child);
            (c.as_str(), p.as_str())
        } else {
            ("44054006", "73211009")
        };

        // $expand with displayLanguage, includeDesignations=true, activeOnly=true
        let vs_concepts = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:v4:ms:sct-{}-exp:{rel}", meta.tag),
            "status": "active",
            "compose": {
                "include": [{
                    "system": SCT,
                    "version": ver,
                    "concept": [
                        {"code": "73211009"},
                        {"code": code},
                    ],
                }]
            }
        });
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("sct-{}-expand-lang-desig", meta.tag),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_concepts.clone()),
                p_code("displayLanguage", meta.primary_lang),
                p_bool("includeDesignations", true),
                p_bool("activeOnly", true),
            ]),
        ));

        // $expand with weighted Accept-Language header (for non-English + US)
        if matches!(meta.tag, "nl" | "es" | "uk") {
            cases.push(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("sct-{}-expand-accept-lang", meta.tag),
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res("valueSet", vs_concepts),
                        p_bool("includeDesignations", true),
                        p_bool("activeOnly", true),
                    ]),
                )
                .with_header("Accept-Language", meta.accept_lang),
            );
        }

        // $lookup with displayLanguage + property=* + parent/child/designation
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("sct-{}-lookup-lang-props", meta.tag),
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", SCT),
                p_str("version", ver),
                p_code("code", "73211009"),
                p_code("displayLanguage", meta.primary_lang),
                p_code("property", "*"),
                p_code("property", "parent"),
                p_code("property", "child"),
                p_code("property", "designation"),
            ]),
        ));

        // $validate-code: English display against nl/es edition (or local display) + lenient wrong display
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("sct-{}-vc-en-against-ed", meta.tag),
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", SCT),
                p_str("version", ver),
                p_code("code", if disp.is_empty() { "73211009" } else { code }),
                p_str(
                    "display",
                    if matches!(meta.tag, "nl" | "es") {
                        "Diabetes mellitus"
                    } else if !disp.is_empty() {
                        disp
                    } else {
                        "Diabetes mellitus"
                    },
                ),
                p_code("displayLanguage", meta.alt_lang),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("sct-{}-vc-wrong-lenient", meta.tag),
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", SCT),
                p_str("version", ver),
                p_code("code", "73211009"),
                p_str("display", "Wrong Multilingual Display"),
                p_code("displayLanguage", meta.primary_lang),
                p_bool("lenient-display-validation", true),
            ]),
        ));

        // $subsumes pinned to this SNOMED edition
        if matches!(meta.tag, "nl" | "es" | "uk" | "intl") {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("sct-{}-subsumes", meta.tag),
                rel,
                "/CodeSystem/$subsumes",
                params(vec![
                    p_uri("system", SCT),
                    p_str("version", ver),
                    p_code("codeA", sub_parent),
                    p_code("codeB", sub_child),
                ]),
            ));
        }

        // ECL with {{ D language = ... }}, {{ D dialect = ... }}, {{ + HISTORY-MIN/MOD/MAX }}
        let hist = match meta.tag {
            "nl" => "HISTORY-MIN",
            "es" => "HISTORY-MOD",
            _ => "HISTORY-MAX",
        };
        let mut ecl_probes = vec![(
            format!("sct-{}-ecl-history", meta.tag),
            format!("<< 73211009 {{{{ + {hist} }}}}"),
        )];
        if matches!(meta.tag, "nl" | "es" | "intl") {
            ecl_probes.push((
                format!("sct-{}-ecl-d-lang", meta.tag),
                format!("<< 73211009 {{{{ D language = {} }}}}", meta.ecl_lang),
            ));
        }
        if matches!(meta.tag, "es" | "uk" | "us" | "nl") {
            ecl_probes.push((
                format!("sct-{}-ecl-d-dialect", meta.tag),
                format!("<< 73211009 {{{{ D dialect = {} }}}}", meta.ecl_dialect),
            ));
        }
        for (ecl_sub, ecl) in ecl_probes {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                ecl_sub,
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res(
                        "valueSet",
                        json!({
                            "resourceType": "ValueSet",
                            "url": format!("urn:v4:ms:ecl:{}:{rel}", meta.tag),
                            "status": "active",
                            "compose": {
                                "include": [{
                                    "system": SCT,
                                    "version": ver,
                                    "filter": [{"property": "constraint", "op": "=", "value": ecl}],
                                }]
                            }
                        }),
                    ),
                    p_code("displayLanguage", meta.primary_lang),
                    p_int("count", 5),
                ]),
            ));
        }
    }

    // -----------------------------------------------------------------------
    // 2B. Multi-supplement stacking (3 supplements on SAME inline CodeSystem)
    // -----------------------------------------------------------------------
    let (base_cs, supp1, supp2, supp3) = build_stacked_inline_cs_and_supps(rel);
    let base_url = format!("urn:v4:ms:base-cs:{rel}");
    let supp1_url = format!("urn:v4:ms:supp1:{rel}");
    let supp2_url = format!("urn:v4:ms:supp2:{rel}");
    let supp3_url = format!("urn:v4:ms:supp3:{rel}");

    // 1. $expand stacking 3 supplements via useSupplement (versioned + unversioned) + valueset-supplement
    let vs_stacked_ext = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v4:ms:vs-stacked:{rel}"),
        "status": "active",
        "extension": [
            {"url": EXT_VS_SUPP, "valueCanonical": format!("{supp1_url}|1.0")},
            {"url": EXT_VS_SUPP, "valueCanonical": supp2_url},
        ],
        "compose": {
            "include": [{"system": base_url, "version": "1.0"}]
        }
    });
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "stack3-expand-all-props-desig-de",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_stacked_ext.clone()),
            p_res("tx-resource", base_cs.clone()),
            p_res("tx-resource", supp1.clone()),
            p_res("tx-resource", supp2.clone()),
            p_res("tx-resource", supp3.clone()),
            p_canon("useSupplement", format!("{supp3_url}|1.0")),
            p_code("displayLanguage", "de"),
            p_code("property", "*"),
            p_bool("includeDesignations", true),
        ]),
    ));
    cases.push(
        FuzzCase::post(
            next_id(),
            FAM,
            "stack3-expand-weighted-accept-lang",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_stacked_ext.clone()),
                p_res("tx-resource", base_cs.clone()),
                p_res("tx-resource", supp1.clone()),
                p_res("tx-resource", supp2.clone()),
                p_res("tx-resource", supp3.clone()),
                p_canon("useSupplement", supp3_url.clone()),
                p_code("property", "*"),
                p_bool("includeDesignations", true),
            ]),
        )
        .with_header("Accept-Language", "es;q=0.9, de;q=0.7, nl;q=0.5, en;q=0.2"),
    );

    // 2. Supplement filters combined with base filters + hierarchy
    let vs_supp_base_flt = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v4:ms:vs-supp-base-flt:{rel}"),
        "status": "active",
        "extension": [
            {"url": EXT_VS_SUPP, "valueCanonical": format!("{supp1_url}|1.0")},
            {"url": EXT_VS_SUPP, "valueCanonical": format!("{supp2_url}|2.0")},
        ],
        "compose": {
            "include": [{
                "system": base_url,
                "version": "1.0",
                "filter": [
                    {"property": "tier", "op": "=", "value": "core"},
                    {"property": "priority", "op": "=", "value": "high"},
                    {"property": "suppTag", "op": "=", "value": "s1"},
                ],
            }]
        }
    });
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "stack3-expand-supp-plus-base-filter",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_supp_base_flt.clone()),
            p_res("tx-resource", base_cs.clone()),
            p_res("tx-resource", supp1.clone()),
            p_res("tx-resource", supp2.clone()),
            p_code("displayLanguage", "es"),
            p_code("property", "*"),
            p_bool("includeDesignations", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "stack3-expand-supp-plus-isa-filter",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res(
                "valueSet",
                json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:v4:ms:vs-supp-isa:{rel}"),
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": base_url,
                            "version": "1.0",
                            "filter": [
                                {"property": "concept", "op": "is-a", "value": "MID"},
                                {"property": "region", "op": "=", "value": "EU"},
                            ],
                        }]
                    }
                }),
            ),
            p_res("tx-resource", base_cs.clone()),
            p_res("tx-resource", supp3.clone()),
            p_canon("useSupplement", format!("{supp3_url}|1.0")),
            p_code("displayLanguage", "nl"),
            p_code("property", "*"),
        ]),
    ));

    // 3. $lookup parent/child displays from stacked supplements (MID has parent ROOT and children LEAF1/LEAF2)
    for (subkind, lang) in [
        ("stack3-lookup-parent-child-de", "de"),
        ("stack3-lookup-parent-child-es", "es"),
        ("stack3-lookup-parent-child-nl", "nl"),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            subkind,
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", &base_url),
                p_str("version", "1.0"),
                p_code("code", "MID"),
                p_code("displayLanguage", lang),
                p_code("property", "*"),
                p_code("property", "parent"),
                p_code("property", "child"),
                p_code("property", "designation"),
                p_res("tx-resource", base_cs.clone()),
                p_res("tx-resource", supp1.clone()),
                p_res("tx-resource", supp2.clone()),
                p_res("tx-resource", supp3.clone()),
                p_canon("useSupplement", format!("{supp1_url}|1.0")),
                p_canon("useSupplement", supp2_url.clone()),
                p_canon("useSupplement", format!("{supp3_url}|1.0")),
            ]),
        ));
    }

    // 4. $validate-code with stacked supplement designations & properties
    for (subkind, code, disp, lang, lenient) in [
        (
            "stack3-vc-cs-supp1-de",
            "LEAF1",
            "Primaeres Blatt S1",
            "de",
            false,
        ),
        (
            "stack3-vc-cs-supp2-overlap-de",
            "LEAF1",
            "Primaeres Blatt S2",
            "de",
            false,
        ),
        (
            "stack3-vc-cs-supp2-es",
            "LEAF1",
            "Hoja Primaria S2",
            "es",
            false,
        ),
        (
            "stack3-vc-cs-supp3-nl",
            "LEAF1",
            "Primair Blad S3",
            "nl",
            false,
        ),
        (
            "stack3-vc-cs-wrong-lenient",
            "LEAF1",
            "Nonexistent Display",
            "fr",
            true,
        ),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            subkind,
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", &base_url),
                p_str("version", "1.0"),
                p_code("code", code),
                p_str("display", disp),
                p_code("displayLanguage", lang),
                p_bool("lenient-display-validation", lenient),
                p_res("tx-resource", base_cs.clone()),
                p_res("tx-resource", supp1.clone()),
                p_res("tx-resource", supp2.clone()),
                p_res("tx-resource", supp3.clone()),
                p_canon("useSupplement", format!("{supp1_url}|1.0")),
                p_canon("useSupplement", supp2_url.clone()),
                p_canon("useSupplement", format!("{supp3_url}|1.0")),
            ]),
        ));
    }
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "stack3-vc-vs-supp-filter-member",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_supp_base_flt),
            p_uri("system", &base_url),
            p_code("code", "LEAF1"),
            p_str("display", "Hoja Primaria S2"),
            p_code("displayLanguage", "es"),
            p_res("tx-resource", base_cs.clone()),
            p_res("tx-resource", supp1.clone()),
            p_res("tx-resource", supp2.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "stack3-vc-vs-supp-filter-excluded",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_stacked_ext),
            p_uri("system", &base_url),
            p_code("code", "RETIRED1"),
            p_bool("activeOnly", true),
            p_res("tx-resource", base_cs),
            p_res("tx-resource", supp1),
            p_res("tx-resource", supp2),
        ]),
    ));

    // -----------------------------------------------------------------------
    // 2C. Multi-supplement stacking on built-in editions (UCUM + LOINC/SNOMED/RxNorm/ICD-11)
    // -----------------------------------------------------------------------
    let mut builtin_targets: Vec<(&str, &str, &str)> = vec![("ucum", UCUM, "mg")];
    if let Some(ed) = first_edition(corpus, LOINC) {
        let (c, _) = sample_active_or(ed, rng, "8310-5");
        builtin_targets.push(("loinc", LOINC, c));
    }
    if first_edition(corpus, SCT).is_some() {
        builtin_targets.push(("sct", SCT, "73211009"));
    }
    if let Some(ed) = first_edition(corpus, RXNORM) {
        let (c, _) = sample_active_or(ed, rng, "44");
        builtin_targets.push(("rxnorm", RXNORM, c));
    }
    if first_edition(corpus, ICD11_MMS).is_some() {
        builtin_targets.push(("icd11", ICD11_MMS, "1A00"));
    }

    for (tag, sys, code) in builtin_targets {
        let s1_url = format!("urn:v4:ms:builtin-{tag}-s1:{rel}");
        let s2_url = format!("urn:v4:ms:builtin-{tag}-s2:{rel}");
        let s1 = json!({
            "resourceType": "CodeSystem",
            "id": format!("v4-ms-bi-{tag}-s1-{rel}"),
            "url": s1_url,
            "version": "1.0",
            "status": "active",
            "content": "supplement",
            "supplements": sys,
            "property": [{"code": "biGroup", "uri": "urn:v4:ms:prop:biGroup", "type": "code"}],
            "concept": [{
                "code": code,
                "designation": [
                    {"language": "de", "value": format!("Deutsch-{tag}-{code}")},
                    {"language": "fr", "value": format!("Francais-{tag}-{code}")},
                ],
                "property": [{"code": "biGroup", "valueCode": "grp1"}],
            }],
        });
        let s2 = json!({
            "resourceType": "CodeSystem",
            "id": format!("v4-ms-bi-{tag}-s2-{rel}"),
            "url": s2_url,
            "version": "2.0",
            "status": "active",
            "content": "supplement",
            "supplements": sys,
            "property": [{"code": "biNote", "uri": "urn:v4:ms:prop:biNote", "type": "string"}],
            "concept": [{
                "code": code,
                "designation": [
                    {"language": "es", "value": format!("Espanol-{tag}-{code}")},
                    {"language": "de", "value": format!("Deutsch-Alt-{tag}-{code}")},
                ],
                "property": [{"code": "biNote", "valueString": format!("note-{tag}")}],
            }],
        });

        let vs_bi = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:v4:ms:vs-bi-{tag}:{rel}"),
            "status": "active",
            "extension": [
                {"url": EXT_VS_SUPP, "valueCanonical": format!("{s1_url}|1.0")},
            ],
            "compose": {
                "include": [{
                    "system": sys,
                    "concept": [{"code": code}],
                }]
            }
        });

        // $expand with 2 stacked supplements (one via valueset-supplement, one via useSupplement)
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("builtin-{tag}-stack2-expand"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_bi),
                p_res("tx-resource", s1.clone()),
                p_res("tx-resource", s2.clone()),
                p_canon("useSupplement", s2_url.clone()),
                p_code("displayLanguage", "es"),
                p_code("property", "*"),
                p_bool("includeDesignations", true),
            ]),
        ));

        // $lookup with both supplements
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("builtin-{tag}-stack2-lookup"),
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", sys),
                p_code("code", code),
                p_code("displayLanguage", "fr"),
                p_code("property", "*"),
                p_res("tx-resource", s1.clone()),
                p_res("tx-resource", s2.clone()),
                p_canon("useSupplement", format!("{s1_url}|1.0")),
                p_canon("useSupplement", format!("{s2_url}|2.0")),
            ]),
        ));

        // $validate-code with supplement designation
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("builtin-{tag}-stack2-vc"),
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", sys),
                p_code("code", code),
                p_str("display", format!("Espanol-{tag}-{code}")),
                p_code("displayLanguage", "es"),
                p_res("tx-resource", s1),
                p_res("tx-resource", s2),
                p_canon("useSupplement", format!("{s1_url}|1.0")),
                p_canon("useSupplement", s2_url),
            ]),
        ));
    }

    // Scale-driven randomized multilingual Accept-Language / displayLanguage probes
    const MULTI_LANGS: &[&str] = &[
        "nl-NL, nl;q=0.8, en;q=0.5",
        "es-AR;q=0.9, es;q=0.7, en;q=0.2",
        "en-GB;q=0.9, en-US;q=0.6, *;q=0.1",
        "de-DE;q=0.8, fr;q=0.6, en;q=0.3",
    ];
    for idx in 0..scale {
        let hdr = *pick(rng, MULTI_LANGS);
        let dl = *pick(rng, &["nl", "es", "es-AR", "en-GB", "en-US", "de-DE"]);
        cases.push(
            FuzzCase::post(
                next_id(),
                FAM,
                format!("rand-lang-neg-{idx}"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_uri("url", ADMIN_GENDER_VS),
                    p_code("displayLanguage", dl),
                    p_bool("includeDesignations", idx % 2 == 0),
                ]),
            )
            .with_header("Accept-Language", hdr),
        );
    }

    cases
}

// ---------------------------------------------------------------------------
// 3. xversion_protocol_deep (~100–140 cases at scale 3 across R4 & R5)
// ---------------------------------------------------------------------------

fn make_cm_with_unmapped_ext(
    url: &str,
    mode: &str,
    unmapped_exts: Vec<Value>,
    fixed_code: Option<&str>,
    other_map_field: Option<(&str, &str)>,
    rel: &str,
) -> Value {
    let mut unmapped = serde_json::Map::new();
    unmapped.insert("mode".into(), json!(mode));
    if let Some(fc) = fixed_code {
        unmapped.insert("code".into(), json!(fc));
        unmapped.insert("display".into(), json!("Unmapped Fallback"));
    }
    if let Some((k, v)) = other_map_field {
        unmapped.insert(k.into(), json!(v));
    }
    if !unmapped_exts.is_empty() {
        unmapped.insert("extension".into(), Value::Array(unmapped_exts));
    }
    let rel_key = if rel == "r5" {
        "relationship"
    } else {
        "equivalence"
    };
    json!({
        "resourceType": "ConceptMap",
        "url": url,
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "urn:v4:xv:src",
            "target": "urn:v4:xv:tgt",
            "element": [{
                "code": "S1",
                "display": "Source One",
                "target": [{
                    "code": "T1",
                    "display": "Target One",
                    rel_key: "equivalent",
                }]
            }],
            "unmapped": Value::Object(unmapped),
        }]
    })
}

pub fn gen_xversion_protocol_deep(
    _corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("v4xv-{rel}-{seq:05}")
    };
    const FAM: &str = "xversion_protocol_deep";

    // -----------------------------------------------------------------------
    // 3A. R4↔R5 cross-version ConceptMap extensions ($translate forwards & reverse)
    // -----------------------------------------------------------------------

    // All 5 unmapped.relationship extension values (forwards + reverse on provided/use-source-code)
    for (rtag, rval) in [
        ("rel-related", "related-to"),
        ("rel-equiv", "equivalent"),
        ("rel-broader", "source-is-broader-than-target"),
        ("rel-narrower", "source-is-narrower-than-target"),
        ("rel-not-related", "not-related-to"),
    ] {
        let cm_url = format!("urn:v4:xv:cm-unm-{rtag}:{rel}");
        let cm = make_cm_with_unmapped_ext(
            &cm_url,
            "fixed",
            vec![json!({"url": EXT_CM_UNMAPPED_REL, "valueCode": rval})],
            Some("FALLBACK"),
            None,
            rel,
        );
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("cm-unmapped-{rtag}-fwd"),
            rel,
            "/ConceptMap/$translate",
            params(vec![
                p_uri("url", &cm_url),
                p_uri("system", "urn:v4:xv:src"),
                p_code("code", "UNMAPPED_CODE"),
                p_res("tx-resource", cm),
            ]),
        ));
    }

    // Reverse translation with unmapped mode=provided / use-source-code + unmapped.relationship ext
    let rev_mode = if rel == "r5" {
        "use-source-code"
    } else {
        "provided"
    };
    let cm_rev_url = format!("urn:v4:xv:cm-unm-rev:{rel}");
    let cm_rev = make_cm_with_unmapped_ext(
        &cm_rev_url,
        rev_mode,
        vec![
            json!({"url": EXT_CM_UNMAPPED_REL, "valueCode": "related-to"}),
            json!({"url": EXT_CM_UNMAPPED_COMMENT, "valueString": "Unmapped fallback comment"}),
        ],
        None,
        None,
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "cm-unmapped-provided-fwd",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_rev_url),
            p_uri("system", "urn:v4:xv:src"),
            p_code("code", "PASSTHROUGH"),
            p_res("tx-resource", cm_rev.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "cm-unmapped-provided-rev",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_rev_url),
            p_uri("system", "urn:v4:xv:tgt"),
            p_code("code", "PASSTHROUGH"),
            p_bool("reverse", true),
            p_res("tx-resource", cm_rev),
        ]),
    ));

    // extension-ConceptMap.group.unmapped.valueSet + unmapped.comment
    let unm_vs_url = format!("urn:v4:xv:unmapped-vs:{rel}");
    let unm_vs = json!({
        "resourceType": "ValueSet",
        "url": unm_vs_url,
        "status": "active",
        "compose": {
            "include": [{
                "system": ADMIN_GENDER,
                "concept": [{"code": "other", "display": "Other"}],
            }]
        }
    });
    let cm_vs_url = format!("urn:v4:xv:cm-unm-vs:{rel}");
    let cm_unm_vs = make_cm_with_unmapped_ext(
        &cm_vs_url,
        "fixed",
        vec![
            json!({"url": EXT_CM_UNMAPPED_VS, "valueCanonical": unm_vs_url}),
            json!({"url": EXT_CM_UNMAPPED_COMMENT, "valueString": "Routed to ValueSet"}),
            json!({"url": EXT_CM_UNMAPPED_REL, "valueCode": "related-to"}),
        ],
        Some("FALLBACK_VS"),
        None,
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "cm-unmapped-vs-and-comment",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_vs_url),
            p_uri("system", "urn:v4:xv:src"),
            p_code("code", "UNMAPPED_VS"),
            p_res("tx-resource", cm_unm_vs),
            p_res("tx-resource", unm_vs),
        ]),
    ));

    // extension-ConceptMap.group.element.comment + modifierExtension equivalence (forwards & reverse)
    for (etag, eq_val) in [
        ("mod-equiv-wider", "wider"),
        ("mod-equiv-narrower", "narrower"),
        ("mod-equiv-inexact", "inexact"),
        ("mod-equiv-disjoint", "disjoint"),
    ] {
        let cm_url = format!("urn:v4:xv:cm-{etag}:{rel}");
        let target_obj = if rel == "r5" {
            json!({
                "code": "T1",
                "display": "Target One",
                "relationship": "related-to",
                "modifierExtension": [{
                    "url": EXT_CM_TARGET_EQUIV,
                    "valueCode": eq_val,
                }],
            })
        } else {
            json!({
                "code": "T1",
                "display": "Target One",
                "equivalence": "relatedto",
                "modifierExtension": [{
                    "url": EXT_CM_TARGET_EQUIV,
                    "valueCode": eq_val,
                }],
            })
        };
        let cm = json!({
            "resourceType": "ConceptMap",
            "url": cm_url,
            "version": "1.0",
            "status": "active",
            "group": [{
                "source": "urn:v4:xv:src",
                "target": "urn:v4:xv:tgt",
                "element": [{
                    "code": "S1",
                    "display": "Source One",
                    "extension": [{
                        "url": EXT_CM_ELEM_COMMENT,
                        "valueString": format!("Element comment for {eq_val}"),
                    }],
                    "target": [target_obj],
                }]
            }]
        });
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("cm-{etag}-fwd"),
            rel,
            "/ConceptMap/$translate",
            params(vec![
                p_uri("url", &cm_url),
                p_uri("system", "urn:v4:xv:src"),
                p_code("code", "S1"),
                p_res("tx-resource", cm.clone()),
            ]),
        ));
        if eq_val == "wider" || eq_val == "disjoint" {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("cm-{etag}-rev"),
                rel,
                "/ConceptMap/$translate",
                params(vec![
                    p_uri("url", &cm_url),
                    p_uri("system", "urn:v4:xv:tgt"),
                    p_code("code", "T1"),
                    p_bool("reverse", true),
                    p_res("tx-resource", cm),
                ]),
            ));
        }
    }

    // dependsOn + product (and product extension) on unmatched / noMap targets
    let cm_nomap_url = format!("urn:v4:xv:cm-nomap-dep:{rel}");
    let nomap_elem = if rel == "r5" {
        json!({
            "code": "S_NOMAP",
            "noMap": true,
            "extension": [{
                "url": EXT_CM_ELEM_COMMENT,
                "valueString": "Explicit R5 noMap element",
            }],
        })
    } else {
        json!({
            "code": "S_NOMAP",
            "target": [{
                "equivalence": "unmatched",
                "comment": "R4 unmatched with dependsOn and product",
                "dependsOn": [{
                    "property": "http://example.org/prop/ctx",
                    "system": "urn:v4:xv:ctx",
                    "value": "CTX1",
                }],
                "product": [{
                    "property": "http://example.org/prop/out",
                    "system": "urn:v4:xv:out",
                    "value": "OUT1",
                }],
            }]
        })
    };
    let prod_ext_target = if rel == "r5" {
        json!({
            "code": "T_DEP",
            "relationship": "equivalent",
            "dependsOn": [{
                "attribute": "http://example.org/prop/ctx",
                "valueCoding": {"system": "urn:v4:xv:ctx", "code": "CTX1"},
            }],
            "product": [{
                "attribute": "http://example.org/prop/out",
                "valueCoding": {"system": "urn:v4:xv:out", "code": "OUT1"},
            }],
        })
    } else {
        json!({
            "code": "T_DEP",
            "equivalence": "equivalent",
            "extension": [{
                "url": EXT_CM_TARGET_PRODUCT,
                "extension": [
                    {"url": "attribute", "valueCode": "outAttr"},
                    {"url": "value", "valueCoding": {"system": "urn:v4:xv:out", "code": "OUT1"}},
                ]
            }],
            "dependsOn": [{
                "property": "http://example.org/prop/ctx",
                "system": "urn:v4:xv:ctx",
                "value": "CTX1",
            }],
        })
    };
    let cm_nomap = json!({
        "resourceType": "ConceptMap",
        "url": cm_nomap_url,
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "urn:v4:xv:src",
            "target": "urn:v4:xv:tgt",
            "element": [
                nomap_elem,
                {
                    "code": "S_DEP",
                    "target": [prod_ext_target],
                }
            ]
        }]
    });
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "cm-unmatched-nomap-fwd",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_nomap_url),
            p_uri("system", "urn:v4:xv:src"),
            p_code("code", "S_NOMAP"),
            p_res("tx-resource", cm_nomap.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "cm-product-ext-dependson-fwd",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_nomap_url),
            p_uri("system", "urn:v4:xv:src"),
            p_code("code", "S_DEP"),
            p_res("tx-resource", cm_nomap.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "cm-product-ext-dependson-rev",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_nomap_url),
            p_uri("system", "urn:v4:xv:tgt"),
            p_code("code", "T_DEP"),
            p_bool("reverse", true),
            p_res("tx-resource", cm_nomap),
        ]),
    ));

    // R4 unmapped.url vs R5 unmapped.otherMap chaining (2-hop A -> B -> C)
    let cm_c_url = format!("urn:v4:xv:chain-c:{rel}");
    let cm_b_url = format!("urn:v4:xv:chain-b:{rel}");
    let cm_a_r4_url = format!("urn:v4:xv:chain-a-r4url:{rel}");
    let cm_a_r5_url = format!("urn:v4:xv:chain-a-r5other:{rel}");
    let rel_key = if rel == "r5" {
        "relationship"
    } else {
        "equivalence"
    };
    let cm_c = json!({
        "resourceType": "ConceptMap",
        "url": cm_c_url,
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "urn:v4:xv:src",
            "target": "urn:v4:xv:tgt",
            "element": [{
                "code": "CHAIN_HIT",
                "target": [{"code": "T_CHAINED", "display": "Chained Target", rel_key: "equivalent"}]
            }]
        }]
    });
    let cm_b = make_cm_with_unmapped_ext(
        &cm_b_url,
        "other-map",
        vec![],
        None,
        Some((if rel == "r5" { "otherMap" } else { "url" }, &cm_c_url)),
        rel,
    );
    let cm_a_r4 = make_cm_with_unmapped_ext(
        &cm_a_r4_url,
        "other-map",
        vec![],
        None,
        Some(("url", &cm_b_url)),
        rel,
    );
    let cm_a_r5 = make_cm_with_unmapped_ext(
        &cm_a_r5_url,
        "other-map",
        vec![],
        None,
        Some(("otherMap", &cm_b_url)),
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "cm-chain-r4-unmapped-url",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_a_r4_url),
            p_uri("system", "urn:v4:xv:src"),
            p_code("code", "CHAIN_HIT"),
            p_res("tx-resource", cm_a_r4),
            p_res("tx-resource", cm_b.clone()),
            p_res("tx-resource", cm_c.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "cm-chain-r5-unmapped-othermap",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_a_r5_url),
            p_uri("system", "urn:v4:xv:src"),
            p_code("code", "CHAIN_HIT"),
            p_res("tx-resource", cm_a_r5),
            p_res("tx-resource", cm_b),
            p_res("tx-resource", cm_c),
        ]),
    ));

    // -----------------------------------------------------------------------
    // 3B. ValueSet extensions in $expand & $validate-code
    // -----------------------------------------------------------------------
    let ext_cs_url = format!("urn:v4:xv:ext-cs:{rel}");
    let ext_cs = simple_cs(&ext_cs_url, "1.0");
    let ext_supp_url = format!("urn:v4:xv:ext-supp:{rel}");
    let ext_supp = json!({
        "resourceType": "CodeSystem",
        "url": ext_supp_url,
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": format!("{ext_cs_url}|1.0"),
        "concept": [{
            "code": "C1",
            "designation": [{"language": "de", "value": "Kind Eins Supp"}],
        }]
    });

    // Multi-extension ValueSet covering all 7 extensions
    let vs_all_exts = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v4:xv:vs-all-exts:{rel}"),
        "version": "1.0",
        "status": "active",
        "extension": [
            {"url": EXT_VS_SUPP, "valueCanonical": format!("{ext_supp_url}|1.0")},
        ],
        "compose": {
            "include": [{
                "system": ext_cs_url,
                "version": "1.0",
                "extension": [{
                    "url": EXT_VS_EXPAND_GROUP,
                    "extension": [
                        {"url": "code", "valueCode": "GRP_MAIN"},
                        {"url": "display", "valueString": "Main Group"},
                    ]
                }],
                "concept": [
                    {
                        "code": "C2",
                        "display": "Child Two",
                        "extension": [
                            {"url": EXT_VS_CONCEPT_ORDER, "valueDecimal": 1.0},
                            {"url": EXT_ITEM_WEIGHT, "valueDecimal": 2.5},
                            {"url": EXT_VS_LABEL, "valueString": "Step A"},
                            {"url": EXT_VS_CONCEPT_COMMENTS, "valueString": "Preferred clinical choice"},
                        ]
                    },
                    {
                        "code": "C1",
                        "display": "Child One",
                        "extension": [
                            {"url": EXT_VS_CONCEPT_ORDER, "valueDecimal": 2.0},
                            {"url": EXT_ITEM_WEIGHT, "valueDecimal": 0.5},
                            {"url": EXT_VS_LABEL, "valueString": "Step B"},
                            {"url": EXT_VS_DEPRECATED, "valueBoolean": true},
                            {"url": EXT_VS_CONCEPT_COMMENTS, "valueString": "Deprecated in this ValueSet"},
                        ]
                    },
                    {
                        "code": "G1",
                        "display": "Grandchild One",
                        "extension": [
                            {"url": EXT_VS_CONCEPT_ORDER, "valueDecimal": 3.0},
                            {"url": EXT_ITEM_WEIGHT, "valueDecimal": 10.0},
                            {"url": EXT_VS_LABEL, "valueString": "Step C"},
                        ]
                    }
                ]
            }]
        }
    });
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vs-ext-all-expand-star",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_all_exts.clone()),
            p_res("tx-resource", ext_cs.clone()),
            p_res("tx-resource", ext_supp.clone()),
            p_code("property", "*"),
            p_bool("includeDesignations", true),
            p_code("displayLanguage", "de"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vs-ext-all-expand-activeonly",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_all_exts.clone()),
            p_res("tx-resource", ext_cs.clone()),
            p_res("tx-resource", ext_supp.clone()),
            p_bool("activeOnly", true),
            p_code("property", "order"),
            p_code("property", "weight"),
            p_code("property", "label"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vs-ext-all-expand-exclude-nested",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_all_exts.clone()),
            p_res("tx-resource", ext_cs.clone()),
            p_res("tx-resource", ext_supp.clone()),
            p_bool("excludeNested", true),
            p_code("property", "*"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vs-ext-deprecated-vc",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_all_exts.clone()),
            p_uri("system", &ext_cs_url),
            p_code("code", "C1"),
            p_res("tx-resource", ext_cs.clone()),
            p_res("tx-resource", ext_supp.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vs-ext-deprecated-vc-activeonly",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_all_exts.clone()),
            p_uri("system", &ext_cs_url),
            p_code("code", "C1"),
            p_bool("activeOnly", true),
            p_res("tx-resource", ext_cs.clone()),
            p_res("tx-resource", ext_supp.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vs-ext-supp-vc-de",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_all_exts),
            p_uri("system", &ext_cs_url),
            p_code("code", "C1"),
            p_str("display", "Kind Eins Supp"),
            p_code("displayLanguage", "de"),
            p_res("tx-resource", ext_cs),
            p_res("tx-resource", ext_supp),
        ]),
    ));

    // Individual focused ValueSet extension cases: conceptOrder + itemWeight + label on ADMIN_GENDER
    let vs_order_weight = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v4:xv:vs-order-weight:{rel}"),
        "status": "active",
        "compose": {
            "include": [{
                "system": ADMIN_GENDER,
                "concept": [
                    {
                        "code": "unknown",
                        "extension": [
                            {"url": EXT_VS_CONCEPT_ORDER, "valueDecimal": 1.0},
                            {"url": EXT_ITEM_WEIGHT, "valueDecimal": 0.0},
                            {"url": EXT_VS_LABEL, "valueString": "Unk"},
                        ]
                    },
                    {
                        "code": "female",
                        "extension": [
                            {"url": EXT_VS_CONCEPT_ORDER, "valueDecimal": 2.0},
                            {"url": EXT_ITEM_WEIGHT, "valueDecimal": 1.0},
                            {"url": EXT_VS_LABEL, "valueString": "F"},
                            {"url": EXT_VS_CONCEPT_COMMENTS, "valueString": "Female comment"},
                        ]
                    },
                    {
                        "code": "male",
                        "extension": [
                            {"url": EXT_VS_CONCEPT_ORDER, "valueDecimal": 3.0},
                            {"url": EXT_ITEM_WEIGHT, "valueDecimal": 2.0},
                            {"url": EXT_VS_DEPRECATED, "valueBoolean": true},
                        ]
                    },
                ]
            }]
        }
    });
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vs-ext-gender-order-weight-expand",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_order_weight.clone()),
            p_code("property", "*"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vs-ext-gender-deprecated-vc",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_order_weight),
            p_uri("system", ADMIN_GENDER),
            p_code("code", "male"),
        ]),
    ));

    // -----------------------------------------------------------------------
    // 3C. HTTP protocol corners (Accept fhirVersion, GET vs POST, Prefer, Accept-Language, form-urlencoded)
    // -----------------------------------------------------------------------

    // Accept: application/fhir+json; fhirVersion=4.0 / 5.0 (same-release and cross-release!)
    for (alabel, ahdr, path) in [
        (
            "http-accept-fv4-expand",
            "application/fhir+json; fhirVersion=4.0",
            qs(
                "/ValueSet/$expand",
                [("url", ADMIN_GENDER_VS), ("count", "4")],
            ),
        ),
        (
            "http-accept-fv5-expand",
            "application/fhir+json; fhirVersion=5.0",
            qs(
                "/ValueSet/$expand",
                [("url", ADMIN_GENDER_VS), ("count", "4")],
            ),
        ),
        (
            "http-accept-fv4-lookup",
            "application/fhir+json; fhirVersion=4.0",
            qs(
                "/CodeSystem/$lookup",
                [("system", ADMIN_GENDER), ("code", "male")],
            ),
        ),
        (
            "http-accept-fv5-metadata",
            "application/fhir+json; fhirVersion=5.0",
            "/metadata".to_string(),
        ),
    ] {
        cases.push(FuzzCase::get(next_id(), FAM, alabel, rel, path).with_header("Accept", ahdr));
    }

    // GET vs POST consistency pairs
    cases.push(FuzzCase::get(
        next_id(),
        FAM,
        "http-getpost-expand-get",
        rel,
        qs(
            "/ValueSet/$expand",
            [
                ("url", ADMIN_GENDER_VS),
                ("activeOnly", "true"),
                ("count", "3"),
                ("offset", "1"),
            ],
        ),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "http-getpost-expand-post",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_bool("activeOnly", true),
            p_int("count", 3),
            p_int("offset", 1),
        ]),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        FAM,
        "http-getpost-vc-get",
        rel,
        qs(
            "/CodeSystem/$validate-code",
            [
                ("url", ADMIN_GENDER),
                ("code", "female"),
                ("display", "Female"),
            ],
        ),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "http-getpost-vc-post",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![
            p_uri("url", ADMIN_GENDER),
            p_code("code", "female"),
            p_str("display", "Female"),
        ]),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        FAM,
        "http-getpost-lookup-get",
        rel,
        qs(
            "/CodeSystem/$lookup",
            [
                ("system", ADMIN_GENDER),
                ("code", "male"),
                ("property", "display"),
                ("property", "definition"),
            ],
        ),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "http-getpost-lookup-post",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_uri("system", ADMIN_GENDER),
            p_code("code", "male"),
            p_code("property", "display"),
            p_code("property", "definition"),
        ]),
    ));

    // Prefer: return=representation & Prefer: return=minimal
    cases.push(
        FuzzCase::post(
            next_id(),
            FAM,
            "http-prefer-representation",
            rel,
            "/ValueSet/$expand",
            params(vec![p_uri("url", ADMIN_GENDER_VS), p_int("count", 4)]),
        )
        .with_header("Prefer", "return=representation"),
    );
    cases.push(
        FuzzCase::post(
            next_id(),
            FAM,
            "http-prefer-minimal",
            rel,
            "/CodeSystem/$validate-code",
            params(vec![p_uri("url", ADMIN_GENDER), p_code("code", "male")]),
        )
        .with_header("Prefer", "return=minimal"),
    );

    // Accept-Language with multiple q-values and *
    let rich_lang_cs_url = format!("urn:v4:xv:lang-cs:{rel}");
    let rich_lang_cs = rich_cs(
        &rich_lang_cs_url,
        "1.0",
        "active",
        false,
        None,
        Some("is-a"),
        false,
        false,
    );
    let rich_lang_vs = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v4:xv:lang-vs:{rel}"),
        "status": "active",
        "compose": {"include": [{"system": rich_lang_cs_url, "version": "1.0"}]}
    });
    for (llabel, al_hdr) in [
        (
            "http-accept-lang-multi-star",
            "fr-CA;q=0.9, de;q=0.7, en;q=0.5, *;q=0.1",
        ),
        (
            "http-accept-lang-star-q0",
            "ja;q=1.0, de-DE;q=0.8, fr;q=0.4, *;q=0.0",
        ),
        ("http-accept-lang-star-first", "*;q=0.5, de;q=0.9"),
    ] {
        cases.push(
            FuzzCase::post(
                next_id(),
                FAM,
                llabel,
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", rich_lang_vs.clone()),
                    p_res("tx-resource", rich_lang_cs.clone()),
                    p_bool("includeDesignations", true),
                ]),
            )
            .with_header("Accept-Language", al_hdr),
        );
    }

    // POST with application/x-www-form-urlencoded edge cases
    for (flabel, path, pairs) in [
        (
            "http-form-expand-basic",
            "/ValueSet/$expand",
            vec![
                ("url", ADMIN_GENDER_VS),
                ("count", "3"),
                ("activeOnly", "true"),
            ],
        ),
        (
            "http-form-lookup-repeated-prop",
            "/CodeSystem/$lookup",
            vec![
                ("system", ADMIN_GENDER),
                ("code", "male"),
                ("property", "display"),
                ("property", "definition"),
            ],
        ),
        (
            "http-form-vc-spaces-bool",
            "/CodeSystem/$validate-code",
            vec![
                ("url", ADMIN_GENDER),
                ("code", "female"),
                ("display", "Female"),
                ("lenient-display-validation", "false"),
            ],
        ),
        (
            "http-form-expand-empty-filter",
            "/ValueSet/$expand",
            vec![("url", ADMIN_GENDER_VS), ("filter", ""), ("count", "2")],
        ),
        (
            "http-form-vc-unknown-param",
            "/CodeSystem/$validate-code",
            vec![
                ("url", ADMIN_GENDER),
                ("code", "male"),
                ("unknownFormParam", "123"),
            ],
        ),
    ] {
        cases.push(
            case_raw(
                next_id(),
                FAM,
                flabel,
                rel,
                "POST",
                path,
                form_encode(pairs),
            )
            .with_header("Content-Type", "application/x-www-form-urlencoded"),
        );
    }

    // -----------------------------------------------------------------------
    // 3D. $compare deep (exclude, nested imports, filters, system-version, force-system-version, empty/disjoint/identical)
    // -----------------------------------------------------------------------
    let cmp_cs_url = format!("urn:v4:xv:cmp-cs:{rel}");
    let cmp_cs_v1 = rich_cs(
        &cmp_cs_url,
        "1.0",
        "active",
        false,
        None,
        Some("is-a"),
        false,
        false,
    );
    let cmp_cs_v2 = rich_cs(
        &cmp_cs_url,
        "2.0",
        "active",
        false,
        None,
        Some("is-a"),
        false,
        true,
    );

    let vs_empty = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v4:xv:cmp-empty:{rel}"),
        "status": "active",
        "compose": {
            "include": [{"system": cmp_cs_url, "filter": [{"property": "group", "op": "=", "value": "NO_SUCH_GROUP"}]}]
        }
    });
    let vs_g1 = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v4:xv:cmp-g1:{rel}"),
        "status": "active",
        "compose": {
            "include": [{"system": cmp_cs_url, "filter": [{"property": "group", "op": "=", "value": "g1"}]}]
        }
    });
    let vs_g2 = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v4:xv:cmp-g2:{rel}"),
        "status": "active",
        "compose": {
            "include": [{"system": cmp_cs_url, "filter": [{"property": "group", "op": "=", "value": "g2"}]}]
        }
    });
    let vs_all_minus_g2 = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v4:xv:cmp-all-minus-g2:{rel}"),
        "status": "active",
        "compose": {
            "include": [{"system": cmp_cs_url}],
            "exclude": [{"system": cmp_cs_url, "filter": [{"property": "group", "op": "=", "value": "g2"}]}],
        }
    });
    let vs_import_base_url = format!("urn:v4:xv:cmp-import-base:{rel}");
    let vs_import_base = json!({
        "resourceType": "ValueSet",
        "url": vs_import_base_url,
        "status": "active",
        "compose": {
            "include": [{"system": cmp_cs_url, "concept": [{"code": "A1"}, {"code": "B1"}]}]
        }
    });
    let vs_nested_import = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v4:xv:cmp-nested-imp:{rel}"),
        "status": "active",
        "compose": {
            "include": [{"valueSet": [vs_import_base_url]}],
            "exclude": [{"system": cmp_cs_url, "concept": [{"code": "B1"}]}],
        }
    });
    let vs_only_a1 = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v4:xv:cmp-only-a1:{rel}"),
        "status": "active",
        "compose": {
            "include": [{"system": cmp_cs_url, "concept": [{"code": "A1"}]}]
        }
    });
    let vs_v1_pinned = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v4:xv:cmp-v1:{rel}"),
        "status": "active",
        "compose": {
            "include": [{"system": cmp_cs_url, "version": "1.0", "concept": [{"code": "A1"}, {"code": "B2"}]}]
        }
    });
    let vs_v2_unpinned = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v4:xv:cmp-v2:{rel}"),
        "status": "active",
        "compose": {
            "include": [{"system": cmp_cs_url, "concept": [{"code": "A1"}, {"code": "B2"}]}]
        }
    });

    // 1. Identical ValueSets
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "compare-identical",
        rel,
        "/ValueSet/$compare",
        params(vec![
            p_res("thisValueSet", vs_g1.clone()),
            p_res("otherValueSet", vs_g1.clone()),
            p_res("tx-resource", cmp_cs_v1.clone()),
        ]),
    ));
    // 2. Disjoint filter ValueSets (g1 vs g2)
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "compare-disjoint-filters",
        rel,
        "/ValueSet/$compare",
        params(vec![
            p_res("thisValueSet", vs_g1.clone()),
            p_res("otherValueSet", vs_g2),
            p_res("tx-resource", cmp_cs_v1.clone()),
        ]),
    ));
    // 3. Empty vs empty
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "compare-empty-vs-empty",
        rel,
        "/ValueSet/$compare",
        params(vec![
            p_res("thisValueSet", vs_empty.clone()),
            p_res("otherValueSet", vs_empty.clone()),
            p_res("tx-resource", cmp_cs_v1.clone()),
        ]),
    ));
    // 4. Empty vs non-empty
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "compare-empty-vs-nonempty",
        rel,
        "/ValueSet/$compare",
        params(vec![
            p_res("thisValueSet", vs_empty),
            p_res("otherValueSet", vs_g1.clone()),
            p_res("tx-resource", cmp_cs_v1.clone()),
        ]),
    ));
    // 5. Exclude equivalence (all minus g2 vs g1)
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "compare-exclude-vs-filter",
        rel,
        "/ValueSet/$compare",
        params(vec![
            p_res("thisValueSet", vs_all_minus_g2),
            p_res("otherValueSet", vs_g1),
            p_res("tx-resource", cmp_cs_v1.clone()),
        ]),
    ));
    // 6. Nested import with exclude vs single-code ValueSet
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "compare-nested-import-exclude",
        rel,
        "/ValueSet/$compare",
        params(vec![
            p_res("thisValueSet", vs_nested_import),
            p_res("otherValueSet", vs_only_a1),
            p_res("tx-resource", cmp_cs_v1.clone()),
            p_res("tx-resource", vs_import_base),
        ]),
    ));
    // 7. system-version on $compare
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "compare-system-version",
        rel,
        "/ValueSet/$compare",
        params(vec![
            p_res("thisValueSet", vs_v1_pinned.clone()),
            p_res("otherValueSet", vs_v2_unpinned.clone()),
            p_canon("system-version", format!("{cmp_cs_url}|1.0")),
            p_res("tx-resource", cmp_cs_v1.clone()),
            p_res("tx-resource", cmp_cs_v2.clone()),
        ]),
    ));
    // 8. force-system-version on $compare (forces v2 over pinned v1!)
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "compare-force-system-version",
        rel,
        "/ValueSet/$compare",
        params(vec![
            p_res("thisValueSet", vs_v1_pinned),
            p_res("otherValueSet", vs_v2_unpinned),
            p_canon("force-system-version", format!("{cmp_cs_url}|2.0")),
            p_res("tx-resource", cmp_cs_v1),
            p_res("tx-resource", cmp_cs_v2),
        ]),
    ));

    // Scale-driven randomized protocol / $compare / Coding validation probes
    for idx in 0..scale {
        let g = *pick(rng, &["male", "female", "other", "unknown"]);
        let fv = *pick(rng, &["4.0", "5.0"]);
        let al = *pick(rng, &["en-US;q=0.9, *;q=0.1", "de;q=0.8, en;q=0.4"]);
        cases.push(
            FuzzCase::post(
                next_id(),
                FAM,
                format!("rand-proto-coding-{idx}"),
                rel,
                "/CodeSystem/$validate-code",
                params(vec![p_coding(
                    "coding",
                    json!({"system": ADMIN_GENDER, "code": g}),
                )]),
            )
            .with_header("Accept", format!("application/fhir+json; fhirVersion={fv}"))
            .with_header("Accept-Language", al)
            .with_header("Prefer", "return=representation"),
        );
    }

    cases
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generators::{all_stateless_families, generate_all};

    fn rich_test_corpus() -> FuzzCorpus {
        let mut corpus = FuzzCorpus::default();
        let mut add = |name: &str, system: &str, version: Option<&str>, ed: EditionSample| {
            let mut s = ed;
            s.name = name.to_string();
            s.system = system.to_string();
            s.version = version.map(str::to_string);
            corpus
                .by_system
                .entry(system.to_string())
                .or_default()
                .push(s.clone());
            corpus.editions.insert(name.to_string(), s);
        };

        add(
            "icd11-mms-2026-01",
            ICD11_MMS,
            Some("2026-01"),
            EditionSample {
                active_codes: vec![
                    ("257068234".into(), "Cholera".into()),
                    (
                        "344162786".into(),
                        "Intestinal infections due to E. coli".into(),
                    ),
                    ("119724091".into(), "Type 2 diabetes mellitus".into()),
                ],
                parent_child: vec![("2099226249".into(), "344162786".into())],
                ..Default::default()
            },
        );
        add(
            "icd11-icf-2026-01",
            ICD11_ICF,
            Some("2026-01"),
            EditionSample {
                active_codes: vec![("1005813390".into(), "ICF Entity".into())],
                ..Default::default()
            },
        );
        add(
            "icd11-foundation-2026-01",
            ICD11_FND,
            Some("2026-01"),
            EditionSample {
                active_codes: vec![("257068234".into(), "Cholera".into())],
                ..Default::default()
            },
        );
        add(
            "cpt-2023",
            CPT,
            Some("2023"),
            EditionSample {
                active_codes: vec![
                    ("99213".into(), "Office visit".into()),
                    ("99214".into(), "Office visit moderate".into()),
                ],
                cpt_modifiers: vec!["25".into(), "59".into()],
                ..Default::default()
            },
        );
        add(
            "omop-20240716",
            OMOP,
            Some("20240716"),
            EditionSample {
                active_codes: vec![("201826".into(), "Type 2 diabetes mellitus".into())],
                inactive_codes: vec![("999001".into(), "Retired OMOP".into())],
                ..Default::default()
            },
        );
        add(
            "ndc-20261117",
            NDC,
            Some("20261117"),
            EditionSample {
                active_codes: vec![("0002-0013-03".into(), "Insulin human".into())],
                ..Default::default()
            },
        );
        add(
            "rxnorm-03022026",
            RXNORM,
            Some("03022026"),
            EditionSample {
                active_codes: vec![("44".into(), "mesna".into())],
                ..Default::default()
            },
        );
        add(
            "loinc-2.83",
            LOINC,
            Some("2.83"),
            EditionSample {
                active_codes: vec![("8310-5".into(), "Body temperature".into())],
                ..Default::default()
            },
        );
        for (name, ver) in [
            (
                "sct-intl-20260701",
                "http://snomed.info/sct/900000000000207008/version/20260701",
            ),
            (
                "sct-us-20260301",
                "http://snomed.info/sct/731000124108/version/20260301",
            ),
            (
                "sct-nl-20260930",
                "http://snomed.info/sct/11000146104/version/20260930",
            ),
            (
                "sct-es-20250510",
                "http://snomed.info/sct/449081005/version/20250510",
            ),
            (
                "sct-uk-20261021",
                "http://snomed.info/sct/83821000000107/version/20261021",
            ),
        ] {
            add(
                name,
                SCT,
                Some(ver),
                EditionSample {
                    active_codes: vec![("73211009".into(), "Diabetes mellitus".into())],
                    parent_child: vec![("44054006".into(), "73211009".into())],
                    ..Default::default()
                },
            );
        }
        corpus
    }

    #[test]
    fn test_v4_families_registered_deterministic_and_within_target_counts() {
        let fams: Vec<&str> = all_stateless_families().iter().map(|s| s.family).collect();
        for expected in [
            "editions_rich_deep",
            "multilingual_supplements_deep",
            "xversion_protocol_deep",
        ] {
            assert!(
                fams.contains(&expected),
                "missing v4 family `{expected}` in all_stateless_families()"
            );
        }

        let corpus = rich_test_corpus();
        let rels = vec!["r4".to_string(), "r5".to_string()];

        for (fam, lo, hi) in [
            ("editions_rich_deep", 120usize, 180usize),
            ("multilingual_supplements_deep", 100usize, 150usize),
            ("xversion_protocol_deep", 100usize, 140usize),
        ] {
            let only = vec![fam.to_string()];
            let a = generate_all(&corpus, 20261202, 3, &rels, Some(&only));
            let b = generate_all(&corpus, 20261202, 3, &rels, Some(&only));
            assert_eq!(a.len(), b.len(), "determinism len mismatch for {fam}");
            assert_eq!(
                serde_json::to_string(&a).unwrap(),
                serde_json::to_string(&b).unwrap(),
                "determinism content mismatch for {fam}"
            );
            assert!(
                (lo..=hi).contains(&a.len()),
                "family `{fam}` at scale 3 across R4+R5 produced {} cases, expected {lo}..={hi}",
                a.len()
            );

            // Unique case_ids
            let unique_ids: std::collections::HashSet<&str> =
                a.iter().map(|c| c.case_id.as_str()).collect();
            assert_eq!(
                unique_ids.len(),
                a.len(),
                "duplicate case_ids in family `{fam}`"
            );

            // Scale responsiveness: scale 3 >= scale 1
            let s1 = generate_all(&corpus, 20261202, 1, &rels, Some(&only));
            assert!(
                a.len() > s1.len(),
                "family `{fam}` should grow with scale (scale1={}, scale3={})",
                s1.len(),
                a.len()
            );
        }
    }

    #[test]
    fn test_v4_graceful_skip_on_empty_minimal_corpus() {
        let empty = FuzzCorpus::default();
        let rels = vec!["r4".to_string(), "r5".to_string()];

        // editions_rich_deep skips all absent editions cleanly (0 cases)
        let ed_cases = generate_all(
            &empty,
            42,
            3,
            &rels,
            Some(&["editions_rich_deep".to_string()]),
        );
        assert!(ed_cases.is_empty());

        // multilingual_supplements_deep still generates inline multi-supplement + UCUM + Accept-Language cases
        let ms_cases = generate_all(
            &empty,
            42,
            3,
            &rels,
            Some(&["multilingual_supplements_deep".to_string()]),
        );
        assert!(!ms_cases.is_empty());
        assert!(
            ms_cases
                .iter()
                .any(|c| c.subkind == "stack3-expand-all-props-desig-de")
        );
        assert!(
            ms_cases
                .iter()
                .any(|c| c.subkind == "builtin-ucum-stack2-expand")
        );

        // xversion_protocol_deep is completely self-contained and runs in any profile
        let xv_cases = generate_all(
            &empty,
            42,
            3,
            &rels,
            Some(&["xversion_protocol_deep".to_string()]),
        );
        assert!((100..=140).contains(&xv_cases.len()));
    }

    #[test]
    fn test_v4_coverage_assertions() {
        let corpus = rich_test_corpus();
        let rels = vec!["r4".to_string(), "r5".to_string()];

        // 1. editions_rich_deep covers all 5 clinical editions + key features
        let ed_cases = generate_all(
            &corpus,
            1,
            3,
            &rels,
            Some(&["editions_rich_deep".to_string()]),
        );
        let ed_json = serde_json::to_string(&ed_cases).unwrap();
        assert!(ed_json.contains("post-coordination-metadata"));
        assert!(ed_json.contains("source.details"));
        assert!(ed_json.contains("postcoordinationScale/infectiousAgent"));
        assert!(ed_json.contains("NA00.2&XK8G&XJ9NV/PG50&XE3HC&XE266"));
        assert!(ed_json.contains("99213:25:59"));
        assert!(ed_json.contains("\"modified\""));
        assert!(ed_json.contains("standard-concept"));
        assert!(ed_json.contains("00002001303"));
        assert!(ed_json.contains("CUI:C0025462"));
        assert!(ed_cases.iter().any(|c| c.path == "/CodeSystem/$subsumes"));

        // 2. multilingual_supplements_deep covers nl/es/uk/intl/us + ECL + 3-supplement stacking
        let ms_cases = generate_all(
            &corpus,
            1,
            3,
            &rels,
            Some(&["multilingual_supplements_deep".to_string()]),
        );
        let ms_json = serde_json::to_string(&ms_cases).unwrap();
        for sub in [
            "sct-nl-expand-lang-desig",
            "sct-es-ecl-d-dialect",
            "sct-uk-lookup-lang-props",
            "sct-intl-ecl-history",
            "stack3-lookup-parent-child-de",
            "builtin-loinc-stack2-expand",
            "builtin-sct-stack2-lookup",
            "builtin-rxnorm-stack2-vc",
            "builtin-icd11-stack2-expand",
        ] {
            assert!(
                ms_cases.iter().any(|c| c.subkind == sub),
                "missing subkind `{sub}` in multilingual_supplements_deep"
            );
        }
        assert!(ms_json.contains("HISTORY-MIN"));
        assert!(ms_json.contains("HISTORY-MOD"));
        assert!(ms_json.contains("HISTORY-MAX"));

        // 3. xversion_protocol_deep covers ConceptMap xversion exts, VS exts, HTTP corners, $compare
        let xv_cases = generate_all(
            &corpus,
            1,
            3,
            &rels,
            Some(&["xversion_protocol_deep".to_string()]),
        );
        let xv_json = serde_json::to_string(&xv_cases).unwrap();
        for ext in [
            EXT_CM_UNMAPPED_REL,
            EXT_CM_UNMAPPED_VS,
            EXT_CM_UNMAPPED_COMMENT,
            EXT_CM_ELEM_COMMENT,
            EXT_CM_TARGET_EQUIV,
            EXT_CM_TARGET_PRODUCT,
            EXT_VS_SUPP,
            EXT_VS_CONCEPT_ORDER,
            EXT_ITEM_WEIGHT,
            EXT_VS_LABEL,
            EXT_VS_DEPRECATED,
            EXT_VS_CONCEPT_COMMENTS,
            EXT_VS_EXPAND_GROUP,
        ] {
            assert!(
                xv_json.contains(ext),
                "missing extension `{ext}` in xversion_protocol_deep"
            );
        }
        assert!(xv_cases.iter().any(|c| c.path == "/ValueSet/$compare"));
        assert!(
            xv_cases
                .iter()
                .any(|c| c.headers.get("Content-Type").map(String::as_str)
                    == Some("application/x-www-form-urlencoded"))
        );
        assert!(
            xv_cases
                .iter()
                .any(|c| c.headers.get("Prefer").map(String::as_str)
                    == Some("return=representation"))
        );
        assert!(
            xv_cases
                .iter()
                .any(|c| c.subkind == "cm-chain-r4-unmapped-url")
        );
        assert!(
            xv_cases
                .iter()
                .any(|c| c.subkind == "cm-chain-r5-unmapped-othermap")
        );
    }
}
