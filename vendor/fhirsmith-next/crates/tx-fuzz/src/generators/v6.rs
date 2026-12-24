//! Fuzz Suite v6 (Pass 3) deep differential bug-hunting generator family:
//! - `xml_translate_and_deep_edge_cases` (stateless, ~140–170 cases at `scale=3` across R4 & R5):
//!   1. **FHIR XML Content Negotiation & Parsing/Serialization**:
//!      - `POST` with `Content-Type: application/fhir+xml` + `Accept: application/fhir+json` across
//!        `/ValueSet/$expand`, `/ValueSet/$validate-code`, `/CodeSystem/$validate-code`,
//!        `/CodeSystem/$lookup`, `/CodeSystem/$subsumes`, and `/ConceptMap/$translate` (with
//!        version-accurate R4 `equivalence`/`property` vs R5 `relationship`/`attribute` XML).
//!      - `GET` & `POST` with `Accept: application/fhir+xml`, `Accept: application/xml`,
//!        `_format=xml`, and `_format=application/fhir+xml` on deterministic endpoints.
//!      - Malformed XML POSTs (unclosed tag, wrong root `<NotFhir/>`, unknown element).
//!   2. **Deep `$translate` ConceptMap Torture (R4 & R5)**:
//!      - `dependsOn` matching, non-matching, multi-`dependsOn` (all-match & partial) with
//!        `dependency` input parameters (R4 `property`+`system`+`value` vs R5 `attribute`+typed
//!        `valueCode`/`valueCoding`/`valueString` + `additionalAttribute`).
//!      - Single and multi-`product` outputs.
//!      - `reverse=true` with 1-to-many targets, `unmapped` (`provided`/`use-source-code`,
//!        `fixed`, `other-map`), and full R4 `equivalence` / R5 `relationship` spectrum.
//!      - `targetScope` (R5) / `targetsystem` (R4) across multi-group ConceptMaps, R5
//!        `noMap: true` + `additionalAttribute` + target `property`, `sourceScope`/`source`
//!        mismatch, and `Coding` / `CodeableConcept` inputs (1st miss + 2nd hit, both hit).
//!   3. **Deep SNOMED ECL `{{ M ... }}` Member Filters + LOINC Multi-Axis Combined Filters**
//!      (gracefully guarded on corpus presence):
//!      - Verified SNOMED Intl refsets (`446608001` ICD-O, `900000000000497000` CTV3,
//!        `447562003` ICD-10 complex map, `900000000000489007` inactivation indicator,
//!        `900000000000527005` SAME AS association), compound `AND` with hierarchy & refinements,
//!        and invalid member field name (400 parity). Always keeps `ecl/` literal in
//!        `?fhir_vs=ecl/...`.
//!      - LOINC multi-axis combined filters (`COMPONENT`+`SYSTEM`+`SCALE_TYP`, `CLASS=CHEM`+
//!        `STATUS=ACTIVE`+`property=*`+`includeDesignations`, `answers-for`+`STATUS=ACTIVE`+
//!        `displayLanguage=de/es/fr`, `LIST=LL...`+text `filter`+`count=5`+`offset=1`,
//!        `ancestor=LP...`+`CLASS`+`exclude` `METHOD_TYP`/`STATUS=DEPRECATED`).
//!   4. **Deep `$validate-code` Multi-Coding `CodeableConcept` & Modes Torture**:
//!      - 3–4 codings in one `CodeableConcept` mixing valid, wrong display, inactive, abstract,
//!        unknown system, supplement, and `text`.
//!      - `inferSystem=true` with single-system and multi-system (ambiguous vs unambiguous) VS.
//!      - `lenient-display-validation=true` vs `mode=lenient-display-validation` (case/whitespace
//!        vs completely wrong display).
//!      - `valueSetMode=NO_MEMBERSHIP_CHECK` with out-of-VS valid, invalid, and wrong-display codes.
//!      - Weighted `Accept-Language` / `displayLanguage` chains (`fr-CA, de;q=0.8, en;q=0.5`) over
//!        multi-language inline CS + stacked supplements.
//!      - `abstract=false` + `activeOnly=true` + `default-to-latest-version=true` +
//!        `check-system-version` / `force-system-version`.
//!   5. **Deep `$expand` DisplayLanguage + Designation + Nesting + Property + Non-English Edition Combos**:
//!      - `designation` parameter filtering (language `urn:ietf:bcp:47|de`, use
//!        `http://snomed.info/sct|900000000000003001`, combined with `includeDesignations=true`
//!        and `displayLanguage`).
//!      - `excludeNested=false` vs `excludeNested=true` on a 4-level hierarchical inline CS with
//!        `notSelectable` intermediate nodes, `inactive` nodes, `excludeNotForUI=true`,
//!        `activeOnly=true`, and text `filter`.
//!      - `includeDefinition=true` + `property=*` + `designation` on inline CS with supplement,
//!        plus RxNorm, ICD-11 MMS/Foundation, NDC, OMOP, and non-English SNOMED (`nl`/`es`/`uk`)
//!        when present in `FuzzCorpus`.
//!      - Multi-include ValueSet combining `valueSet` import + `filter` + `exclude` + boundary
//!        `offset=0`, `offset=total`, and `count=0`.

use serde_json::{Value, json};

use crate::types::{EditionSample, FuzzCase, FuzzCorpus, Rng};

use super::{
    ADMIN_GENDER, EXT_VS_SUPP, ICD11_FND, ICD11_MMS, LOINC, NDC, OMOP, RXNORM, SCT,
    ecl_implicit_url, ecl_vs, first_edition, p_bool, p_canon, p_cc, p_code, p_coding, p_int, p_res,
    p_str, p_uri, params, pick,
};

const FAM: &str = "xml_translate_and_deep_edge_cases";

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

fn find_non_english_snomed(
    corpus: &FuzzCorpus,
) -> Vec<(&'static str, &'static str, &EditionSample)> {
    let mut out = Vec::new();
    let Some(eds) = corpus.by_system.get(SCT) else {
        return out;
    };
    let mut seen = std::collections::HashSet::new();
    for ed in eds {
        let name_lo = ed.name.to_ascii_lowercase();
        let ver = ed.version.as_deref().unwrap_or("");
        let hit = if ver.contains("11000146104") || name_lo.contains("-nl-") {
            Some(("nl", "nl"))
        } else if ver.contains("449081005") || name_lo.contains("-es-") {
            Some(("es", "es"))
        } else if ver.contains("83821000000107") || name_lo.contains("-uk-") {
            Some(("uk", "en-GB"))
        } else {
            None
        };
        if let Some((tag, lang)) = hit
            && seen.insert(tag)
        {
            out.push((tag, lang, ed));
        }
    }
    out
}

/// Generate Pass 3 (`v6`) stateless differential fuzz cases targeting FHIR XML content
/// negotiation, deep `$translate` ConceptMap semantics, SNOMED ECL `{{ M ... }}` member
/// filters + LOINC multi-axis combined filters, multi-coding `CodeableConcept` & validation
/// modes, and deep `$expand` designation/nesting/property/edition combinations.
pub fn gen_xml_translate_and_deep_edge_cases(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("v6xtd-{rel}-{seq:05}")
    };
    let is_r4 = rel == "r4";

    // =======================================================================
    // Sub-area 2: Deep `$translate` ConceptMap Torture (R4 & R5)
    // (~30–36 cases across R4 & R5 => 15–18 per release)
    // =======================================================================
    let tr_src = format!("urn:v6:tr:src:{rel}");
    let tr_tgt1 = format!("urn:v6:tr:tgt1:{rel}");
    let tr_tgt2 = format!("urn:v6:tr:tgt2:{rel}");
    let tr_cs_src = json!({
        "resourceType": "CodeSystem",
        "id": format!("v6-tr-src-{rel}"),
        "url": tr_src,
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "S1", "display": "Source One"},
            {"code": "S2", "display": "Source Two"},
            {"code": "S3", "display": "Source Three"},
            {"code": "S4", "display": "Source Four"},
            {"code": "S5", "display": "Source Five"},
            {"code": "S_NOMAP", "display": "Source Unmapped"},
            {"code": "S_OOS", "display": "Source Out Of Scope"},
        ]
    });
    let tr_cs_tgt1 = json!({
        "resourceType": "CodeSystem",
        "id": format!("v6-tr-tgt1-{rel}"),
        "url": tr_tgt1,
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "T1", "display": "Target One"},
            {"code": "T2", "display": "Target Two"},
            {"code": "T3", "display": "Target Three"},
            {"code": "T4", "display": "Target Four"},
            {"code": "T5", "display": "Target Five"},
            {"code": "T_FIXED", "display": "Target Fixed Fallback"},
            {"code": "T_UNMAPPED", "display": "Target Unmapped"},
        ]
    });
    let tr_cs_tgt2 = json!({
        "resourceType": "CodeSystem",
        "id": format!("v6-tr-tgt2-{rel}"),
        "url": tr_tgt2,
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "U1", "display": "Alt Target One"},
            {"code": "U2", "display": "Alt Target Two"},
        ]
    });
    let tr_vs_src_scope = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v6:tr:vs-src:{rel}"),
        "status": "active",
        "compose": {"include": [{"system": tr_src, "concept": [
            {"code": "S1"}, {"code": "S2"}, {"code": "S3"}, {"code": "S4"}, {"code": "S5"}
        ]}]}
    });
    let tr_vs_tgt1_scope = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v6:tr:vs-tgt1:{rel}"),
        "status": "active",
        "compose": {"include": [{"system": tr_tgt1}]}
    });
    let tr_vs_tgt2_scope = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v6:tr:vs-tgt2:{rel}"),
        "status": "active",
        "compose": {"include": [{"system": tr_tgt2}]}
    });

    let eq_key = if is_r4 { "equivalence" } else { "relationship" };
    let om_key = if is_r4 { "url" } else { "otherMap" };
    let sys_in_param = if is_r4 { "system" } else { "sourceSystem" };
    let code_in_param = if is_r4 { "code" } else { "sourceCode" };
    let coding_in_param = if is_r4 { "coding" } else { "sourceCoding" };
    let cc_in_param = if is_r4 {
        "codeableConcept"
    } else {
        "sourceCodeableConcept"
    };

    // ConceptMap for dependsOn + product torture (R4 vs R5 schema)
    let cm_dep_url = format!("urn:v6:tr:cm-dep:{rel}");
    let cm_dep = if is_r4 {
        json!({
            "resourceType": "ConceptMap",
            "id": format!("v6-tr-cm-dep-{rel}"),
            "url": cm_dep_url,
            "version": "1.0",
            "status": "active",
            "group": [{
                "source": tr_src,
                "target": tr_tgt1,
                "element": [
                    {
                        "code": "S1",
                        "target": [{
                            "code": "T1",
                            "equivalence": "equivalent",
                            "dependsOn": [
                                {"property": "urn:v6:dep:sex", "system": ADMIN_GENDER, "value": "male"}
                            ],
                            "product": [
                                {"property": "urn:v6:prod:flag", "system": ADMIN_GENDER, "value": "male"}
                            ]
                        }]
                    },
                    {
                        "code": "S2",
                        "target": [{
                            "code": "T2",
                            "equivalence": "equivalent",
                            "dependsOn": [
                                {"property": "urn:v6:dep:sex", "system": ADMIN_GENDER, "value": "female"},
                                {"property": "urn:v6:dep:stage", "system": tr_src, "value": "S3"},
                                {"property": "urn:v6:dep:note", "value": "urgent"}
                            ],
                            "product": [
                                {"property": "urn:v6:prod:p1", "system": ADMIN_GENDER, "value": "female"},
                                {"property": "urn:v6:prod:p2", "system": tr_tgt2, "value": "U1"},
                                {"property": "urn:v6:prod:p3", "value": "multi-out"}
                            ]
                        }]
                    }
                ]
            }]
        })
    } else {
        json!({
            "resourceType": "ConceptMap",
            "id": format!("v6-tr-cm-dep-{rel}"),
            "url": cm_dep_url,
            "version": "1.0",
            "status": "active",
            "additionalAttribute": [
                {"code": "sex", "uri": "urn:v6:dep:sex", "type": "Coding"},
                {"code": "stage", "uri": "urn:v6:dep:stage", "type": "code"},
                {"code": "note", "uri": "urn:v6:dep:note", "type": "string"},
                {"code": "prodCoding", "uri": "urn:v6:prod:p1", "type": "Coding"},
                {"code": "prodStr", "uri": "urn:v6:prod:p2", "type": "string"},
                {"code": "prodCode", "uri": "urn:v6:prod:p3", "type": "code"}
            ],
            "group": [{
                "source": tr_src,
                "target": tr_tgt1,
                "element": [
                    {
                        "code": "S1",
                        "target": [{
                            "code": "T1",
                            "relationship": "equivalent",
                            "dependsOn": [
                                {"attribute": "sex", "valueCoding": {"system": ADMIN_GENDER, "code": "male"}}
                            ],
                            "product": [
                                {"attribute": "prodCoding", "valueCoding": {"system": ADMIN_GENDER, "code": "male"}}
                            ]
                        }]
                    },
                    {
                        "code": "S2",
                        "target": [{
                            "code": "T2",
                            "relationship": "equivalent",
                            "dependsOn": [
                                {"attribute": "sex", "valueCoding": {"system": ADMIN_GENDER, "code": "female"}},
                                {"attribute": "stage", "valueCode": "S3"},
                                {"attribute": "note", "valueString": "urgent"}
                            ],
                            "product": [
                                {"attribute": "prodCoding", "valueCoding": {"system": ADMIN_GENDER, "code": "female"}},
                                {"attribute": "prodStr", "valueString": "multi-out"},
                                {"attribute": "prodCode", "valueCode": "U1"}
                            ]
                        }]
                    }
                ]
            }]
        })
    };

    let make_dep_param = |uri: &str, kind: &str, val: Value| -> Value {
        if is_r4 {
            match kind {
                "coding" => json!({
                    "name": "dependency",
                    "part": [
                        {"name": "element", "valueUri": uri},
                        {"name": "concept", "valueCodeableConcept": {"coding": [val]}}
                    ]
                }),
                _ => json!({
                    "name": "dependency",
                    "part": [
                        {"name": "element", "valueUri": uri},
                        {"name": "concept", "valueCodeableConcept": {"text": val}}
                    ]
                }),
            }
        } else {
            let val_key = match kind {
                "coding" => "valueCoding",
                "code" => "valueCode",
                _ => "valueString",
            };
            json!({
                "name": "dependency",
                "part": [
                    {"name": "attribute", "valueUri": uri},
                    {"name": "value", val_key: val}
                ]
            })
        }
    };

    // 2.1 dependsOn matching (single) + single product
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "tr-dependsOn-match-single-product",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_dep_url),
            p_uri(sys_in_param, &tr_src),
            p_code(code_in_param, "S1"),
            make_dep_param(
                "urn:v6:dep:sex",
                "coding",
                json!({"system": ADMIN_GENDER, "code": "male"}),
            ),
            p_res("tx-resource", cm_dep.clone()),
            p_res("tx-resource", tr_cs_src.clone()),
            p_res("tx-resource", tr_cs_tgt1.clone()),
        ]),
    ));

    // 2.2 dependsOn non-matching (wrong dependency value)
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "tr-dependsOn-mismatch",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_dep_url),
            p_uri(sys_in_param, &tr_src),
            p_code(code_in_param, "S1"),
            make_dep_param(
                "urn:v6:dep:sex",
                "coding",
                json!({"system": ADMIN_GENDER, "code": "other"}),
            ),
            p_res("tx-resource", cm_dep.clone()),
            p_res("tx-resource", tr_cs_src.clone()),
            p_res("tx-resource", tr_cs_tgt1.clone()),
        ]),
    ));

    // 2.3 multi-dependsOn (all 3 provided & matching) + multi-product (3 outputs)
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "tr-dependsOn-multi-all-match-multiproduct",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_dep_url),
            p_coding(coding_in_param, json!({"system": tr_src, "code": "S2"})),
            make_dep_param(
                "urn:v6:dep:sex",
                "coding",
                json!({"system": ADMIN_GENDER, "code": "female"}),
            ),
            make_dep_param("urn:v6:dep:stage", "code", json!("S3")),
            make_dep_param("urn:v6:dep:note", "string", json!("urgent")),
            p_res("tx-resource", cm_dep.clone()),
            p_res("tx-resource", tr_cs_src.clone()),
            p_res("tx-resource", tr_cs_tgt1.clone()),
            p_res("tx-resource", tr_cs_tgt2.clone()),
        ]),
    ));

    // 2.4 multi-dependsOn partial (only 1 of 3 provided)
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "tr-dependsOn-multi-partial",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_dep_url),
            p_uri(sys_in_param, &tr_src),
            p_code(code_in_param, "S2"),
            make_dep_param(
                "urn:v6:dep:sex",
                "coding",
                json!({"system": ADMIN_GENDER, "code": "female"}),
            ),
            p_res("tx-resource", cm_dep.clone()),
            p_res("tx-resource", tr_cs_src.clone()),
            p_res("tx-resource", tr_cs_tgt1.clone()),
        ]),
    ));

    // 2.5 reverse=true with 1-to-many (3 source codes mapping to SAME target T1)
    let cm_rev_url = format!("urn:v6:tr:cm-rev-many:{rel}");
    let (eq_broader, eq_narrower, eq_inexact, eq_disjoint) = if is_r4 {
        ("wider", "narrower", "inexact", "disjoint")
    } else {
        (
            "source-is-broader-than-target",
            "source-is-narrower-than-target",
            "related-to",
            "not-related-to",
        )
    };
    let cm_rev_many = json!({
        "resourceType": "ConceptMap",
        "id": format!("v6-tr-cm-rev-{rel}"),
        "url": cm_rev_url,
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": tr_src,
            "target": tr_tgt1,
            "element": [
                {"code": "S1", "target": [{"code": "T1", eq_key: "equivalent"}]},
                {"code": "S2", "target": [{"code": "T1", eq_key: eq_broader}]},
                {"code": "S3", "target": [{"code": "T1", eq_key: eq_narrower}]},
                {"code": "S4", "target": [
                    {"code": "T2", eq_key: eq_inexact},
                    {"code": "T3", eq_key: eq_disjoint},
                ]},
                if is_r4 {
                    json!({"code": "S5", "target": [{"equivalence": "unmatched"}]})
                } else {
                    json!({"code": "S5", "noMap": true})
                },
            ]
        }]
    });
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "tr-reverse-1-to-many",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_rev_url),
            p_uri("system", &tr_tgt1),
            p_code("code", "T1"),
            p_bool("reverse", true),
            p_res("tx-resource", cm_rev_many.clone()),
            p_res("tx-resource", tr_cs_src.clone()),
            p_res("tx-resource", tr_cs_tgt1.clone()),
        ]),
    ));

    // 2.6–2.8 reverse=true with unmapped: provided/use-source-code, fixed, other-map
    let cm_fallback_url = format!("urn:v6:tr:cm-fallback:{rel}");
    let cm_fallback = json!({
        "resourceType": "ConceptMap",
        "id": format!("v6-tr-cm-fb-{rel}"),
        "url": cm_fallback_url,
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": tr_src,
            "target": tr_tgt1,
            "element": [{"code": "S_NOMAP", "target": [{"code": "T_UNMAPPED", eq_key: "equivalent"}]}]
        }]
    });
    let unmapped_specs: Vec<(&str, Value)> = if is_r4 {
        vec![
            ("provided", json!({"mode": "provided"})),
            (
                "fixed",
                json!({"mode": "fixed", "code": "T_FIXED", "display": "Target Fixed Fallback"}),
            ),
            (
                "other-map",
                json!({"mode": "other-map", om_key: cm_fallback_url}),
            ),
        ]
    } else {
        vec![
            (
                "provided",
                json!({"mode": "use-source-code", "relationship": "equivalent"}),
            ),
            (
                "fixed",
                json!({"mode": "fixed", "code": "T_FIXED", "display": "Target Fixed Fallback", "relationship": "related-to"}),
            ),
            (
                "other-map",
                json!({"mode": "other-map", om_key: cm_fallback_url}),
            ),
        ]
    };
    for (um_tag, um_val) in unmapped_specs {
        let cm_u_url = format!("urn:v6:tr:cm-rev-um-{um_tag}:{rel}");
        let cm_u = json!({
            "resourceType": "ConceptMap",
            "id": format!("v6-tr-um-{um_tag}-{rel}"),
            "url": cm_u_url,
            "version": "1.0",
            "status": "active",
            "group": [{
                "source": tr_src,
                "target": tr_tgt1,
                "element": [{"code": "S1", "target": [{"code": "T1", eq_key: "equivalent"}]}],
                "unmapped": um_val,
            }]
        });
        let mut ps = vec![
            p_uri("url", &cm_u_url),
            p_uri(if is_r4 { "system" } else { "targetSystem" }, &tr_tgt1),
            p_code(if is_r4 { "code" } else { "targetCode" }, "T_UNMAPPED"),
            p_res("tx-resource", cm_u),
            p_res("tx-resource", tr_cs_src.clone()),
            p_res("tx-resource", tr_cs_tgt1.clone()),
        ];
        if is_r4 {
            ps.push(p_bool("reverse", true));
        }
        if um_tag == "other-map" {
            ps.push(p_res("tx-resource", cm_fallback.clone()));
        }
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("tr-reverse-unmapped-{um_tag}"),
            rel,
            "/ConceptMap/$translate",
            params(ps),
        ));
    }

    // 2.9–2.10 Full equivalence/relationship spectrum (forward + reverse)
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "tr-equiv-rel-spectrum-fwd",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_rev_url),
            p_uri(sys_in_param, &tr_src),
            p_code(code_in_param, "S4"),
            p_res("tx-resource", cm_rev_many.clone()),
            p_res("tx-resource", tr_cs_src.clone()),
            p_res("tx-resource", tr_cs_tgt1.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "tr-equiv-rel-spectrum-rev",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_rev_url),
            p_uri(if is_r4 { "system" } else { "targetSystem" }, &tr_tgt1),
            p_code(if is_r4 { "code" } else { "targetCode" }, "T3"),
            p_bool("reverse", true),
            p_res("tx-resource", cm_rev_many.clone()),
            p_res("tx-resource", tr_cs_src.clone()),
            p_res("tx-resource", tr_cs_tgt1.clone()),
        ]),
    ));

    // 2.11 targetScope (R5) / targetsystem (R4) filtering across multi-group ConceptMap
    let cm_mg_url = format!("urn:v6:tr:cm-multigrp:{rel}");
    let cm_mg = json!({
        "resourceType": "ConceptMap",
        "id": format!("v6-tr-cm-mg-{rel}"),
        "url": cm_mg_url,
        "version": "1.0",
        "status": "active",
        "group": [
            {
                "source": tr_src,
                "target": tr_tgt1,
                "element": [{"code": "S1", "target": [{"code": "T1", eq_key: "equivalent"}]}]
            },
            {
                "source": tr_src,
                "target": tr_tgt2,
                "element": [{"code": "S1", "target": [{"code": "U1", eq_key: "equivalent"}]}]
            }
        ]
    });
    let mut ps_mg = vec![
        p_uri("url", &cm_mg_url),
        p_uri(sys_in_param, &tr_src),
        p_code(code_in_param, "S1"),
        p_res("tx-resource", cm_mg.clone()),
        p_res("tx-resource", tr_cs_src.clone()),
        p_res("tx-resource", tr_cs_tgt1.clone()),
        p_res("tx-resource", tr_cs_tgt2.clone()),
    ];
    if is_r4 {
        ps_mg.push(p_uri("targetsystem", &tr_tgt2));
    } else {
        ps_mg.push(p_uri("targetScope", format!("urn:v6:tr:vs-tgt2:{rel}")));
        ps_mg.push(p_res("tx-resource", tr_vs_tgt2_scope.clone()));
    }
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "tr-target-scope-multi-group",
        rel,
        "/ConceptMap/$translate",
        params(ps_mg),
    ));

    // 2.12 R5 noMap: true + additionalAttribute + target property (on R4: unmatched + comment)
    let cm_props_url = format!("urn:v6:tr:cm-props:{rel}");
    let cm_props = if is_r4 {
        json!({
            "resourceType": "ConceptMap",
            "id": format!("v6-tr-cm-props-{rel}"),
            "url": cm_props_url,
            "version": "1.0",
            "status": "active",
            "sourceUri": format!("urn:v6:tr:vs-src:{rel}"),
            "targetUri": format!("urn:v6:tr:vs-tgt1:{rel}"),
            "group": [{
                "source": tr_src,
                "target": tr_tgt1,
                "element": [
                    {"code": "S1", "target": [{"code": "T1", "equivalence": "wider", "comment": "R4 wider mapping"}]},
                    {"code": "S5", "target": [{"equivalence": "unmatched", "comment": "Explicitly unmatched"}]}
                ]
            }]
        })
    } else {
        json!({
            "resourceType": "ConceptMap",
            "id": format!("v6-tr-cm-props-{rel}"),
            "url": cm_props_url,
            "version": "1.0",
            "status": "active",
            "sourceScopeCanonical": format!("urn:v6:tr:vs-src:{rel}"),
            "targetScopeCanonical": format!("urn:v6:tr:vs-tgt1:{rel}"),
            "property": [
                {"code": "confidence", "uri": "urn:v6:prop:confidence", "type": "decimal"},
                {"code": "rank", "uri": "urn:v6:prop:rank", "type": "integer"}
            ],
            "additionalAttribute": [
                {"code": "originTag", "uri": "urn:v6:attr:originTag", "type": "string"}
            ],
            "group": [{
                "source": tr_src,
                "target": tr_tgt1,
                "element": [
                    {
                        "code": "S1",
                        "target": [{
                            "code": "T1",
                            "relationship": "source-is-broader-than-target",
                            "property": [
                                {"code": "confidence", "valueDecimal": 0.95},
                                {"code": "rank", "valueInteger": 1}
                            ],
                            "product": [
                                {"attribute": "originTag", "valueString": "r5-attr-tag"}
                            ]
                        }]
                    },
                    {"code": "S5", "noMap": true}
                ]
            }]
        })
    };
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        if is_r4 {
            "tr-r4-unmatched-explicit"
        } else {
            "tr-r5-nomap-true"
        },
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_props_url),
            p_uri(sys_in_param, &tr_src),
            p_code(code_in_param, "S5"),
            p_res("tx-resource", cm_props.clone()),
            p_res("tx-resource", tr_vs_src_scope.clone()),
            p_res("tx-resource", tr_vs_tgt1_scope.clone()),
            p_res("tx-resource", tr_cs_src.clone()),
            p_res("tx-resource", tr_cs_tgt1.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        if is_r4 {
            "tr-r4-wider-comment-scoped"
        } else {
            "tr-r5-additional-attr-target-prop"
        },
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_props_url),
            p_uri(sys_in_param, &tr_src),
            p_code(code_in_param, "S1"),
            p_res("tx-resource", cm_props.clone()),
            p_res("tx-resource", tr_vs_src_scope.clone()),
            p_res("tx-resource", tr_vs_tgt1_scope.clone()),
            p_res("tx-resource", tr_cs_src.clone()),
            p_res("tx-resource", tr_cs_tgt1.clone()),
        ]),
    ));

    // 2.14 sourceScope / source mismatch (code S_OOS is outside tr_vs_src_scope)
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "tr-source-scope-mismatch",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_props_url),
            p_uri(sys_in_param, &tr_src),
            p_code(code_in_param, "S_OOS"),
            p_uri(
                if is_r4 { "source" } else { "sourceScope" },
                format!("urn:v6:tr:vs-src:{rel}"),
            ),
            p_res("tx-resource", cm_props),
            p_res("tx-resource", tr_vs_src_scope.clone()),
            p_res("tx-resource", tr_vs_tgt1_scope.clone()),
            p_res("tx-resource", tr_cs_src.clone()),
            p_res("tx-resource", tr_cs_tgt1.clone()),
        ]),
    ));

    // 2.15–2.16 CodeableConcept inputs: (1st miss + 2nd hit) and (both hit!)
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "tr-cc-first-miss-second-hit",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_rev_url),
            p_cc(
                cc_in_param,
                json!({
                    "coding": [
                        {"system": "urn:v6:tr:unknown", "code": "NOPE"},
                        {"system": tr_src, "code": "S2"}
                    ],
                    "text": "Fallback second coding"
                }),
            ),
            p_res("tx-resource", cm_rev_many.clone()),
            p_res("tx-resource", tr_cs_src.clone()),
            p_res("tx-resource", tr_cs_tgt1.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "tr-cc-both-hit",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", &cm_rev_url),
            p_cc(
                cc_in_param,
                json!({
                    "coding": [
                        {"system": tr_src, "code": "S1"},
                        {"system": tr_src, "code": "S4"}
                    ],
                    "text": "Dual hit concept"
                }),
            ),
            p_res("tx-resource", cm_rev_many.clone()),
            p_res("tx-resource", tr_cs_src.clone()),
            p_res("tx-resource", tr_cs_tgt1.clone()),
        ]),
    ));

    // Scale-driven extra $translate probes (Coding + reverse + targetScope/targetsystem)
    let tr_extra = scale.saturating_sub(2).min(2);
    const TR_CODES: &[&str] = &["S1", "S2", "S3", "S4"];
    for idx in 0..tr_extra {
        let code = *pick(rng, TR_CODES);
        if (idx + usize::from(!is_r4)).is_multiple_of(2) {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "tr-rand-coding-mg",
                rel,
                "/ConceptMap/$translate",
                params(vec![
                    p_uri("url", &cm_mg_url),
                    p_coding(coding_in_param, json!({"system": tr_src, "code": code})),
                    p_res("tx-resource", cm_mg.clone()),
                    p_res("tx-resource", tr_cs_src.clone()),
                    p_res("tx-resource", tr_cs_tgt1.clone()),
                    p_res("tx-resource", tr_cs_tgt2.clone()),
                ]),
            ));
        } else {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "tr-rand-rev-coding",
                rel,
                "/ConceptMap/$translate",
                params(vec![
                    p_uri("url", &cm_rev_url),
                    p_coding(
                        if is_r4 { "coding" } else { "targetCoding" },
                        json!({"system": tr_tgt1, "code": "T2"}),
                    ),
                    p_bool("reverse", true),
                    p_res("tx-resource", cm_rev_many.clone()),
                    p_res("tx-resource", tr_cs_src.clone()),
                    p_res("tx-resource", tr_cs_tgt1.clone()),
                ]),
            ));
        }
    }

    // =======================================================================
    // Sub-area 3: Deep SNOMED ECL `{{ M ... }}` Member Filters +
    //             LOINC Multi-Axis Combined Filters (corpus-guarded)
    // (~30–36 cases across R4 & R5 => 15–18 per release)
    // =======================================================================
    if let Some(_sct_ed) = first_edition(corpus, SCT) {
        let sct_member_specs: &[(&str, &str, bool, Option<i64>)] = &[
            (
                "ecl-m-icdo-eq",
                "^ 446608001 {{ M mapTarget = \"C80.9\" }}",
                false,
                None,
            ),
            (
                "ecl-m-icdo-ne-efftime",
                "^ 446608001 {{ M mapTarget != \"C80.9\", effectiveTime >= \"20020131\" }}",
                true,
                Some(5),
            ),
            (
                "ecl-m-ctv3-eq",
                "^ 900000000000497000 {{ M mapTarget = \"XU05D\" }}",
                false,
                None,
            ),
            (
                "ecl-m-icd10-group-prio",
                "^ 447562003 {{ M mapGroup = #1, mapPriority = #1 }}",
                false,
                Some(5),
            ),
            (
                "ecl-m-icd10-ge2-rule",
                "^ 447562003 {{ M mapGroup >= #2, mapRule = \"TRUE\" }}",
                true,
                Some(5),
            ),
            (
                "ecl-m-inactivation-efftime",
                "^ 900000000000489007 {{ M effectiveTime >= \"20240101\" }}",
                false,
                Some(5),
            ),
            (
                "ecl-m-sameas-target",
                "^ 900000000000527005 {{ M targetComponentId = << 404684003 }}",
                false,
                Some(5),
            ),
            (
                "ecl-m-compound-and",
                "(<< 404684003) AND (^ 446608001 {{ M mapTarget = \"C80.9\" }})",
                false,
                None,
            ),
            (
                "ecl-m-compound-refined",
                "(<< 404684003 : 363698007 = << 123037004) AND (^ 447562003 {{ M mapGroup = #1 }})",
                false,
                Some(5),
            ),
            (
                "ecl-m-invalid-field",
                "^ 446608001 {{ M nonexistentField = \"X\" }}",
                false,
                None,
            ),
        ];

        for (sub, ecl, use_implicit, count_opt) in sct_member_specs {
            let mut ps = if *use_implicit {
                vec![p_uri("url", ecl_implicit_url(ecl))]
            } else {
                vec![p_res(
                    "valueSet",
                    ecl_vs(&format!("urn:v6:eclm:{sub}:{rel}"), ecl),
                )]
            };
            if let Some(c) = count_opt {
                ps.push(p_int("count", *c));
            }
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                *sub,
                rel,
                "/ValueSet/$expand",
                params(ps),
            ));
        }
    }

    if let Some(loinc_ed) = first_edition(corpus, LOINC) {
        let ll_code = loinc_ed
            .answer_lists
            .first()
            .map(String::as_str)
            .unwrap_or("LL360-9");
        let ll_code_alt = loinc_ed
            .answer_lists
            .get(1)
            .map(String::as_str)
            .unwrap_or("LL1162-8");
        let lp_code = loinc_ed
            .loinc_parts
            .first()
            .map(String::as_str)
            .unwrap_or("LP7790-1");
        let text_word = loinc_ed.words.first().map(String::as_str).unwrap_or("pos");

        // 3.1 LOINC COMPONENT + SYSTEM + SCALE_TYP combined
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "loinc-multi-comp-sys-scale",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:v6:loinc:comp-sys-scale:{rel}"),
                        "status": "active",
                        "compose": {"include": [{
                            "system": LOINC,
                            "filter": [
                                {"property": "COMPONENT", "op": "=", "value": "Glucose"},
                                {"property": "SYSTEM", "op": "=", "value": "Ser/Plas"},
                                {"property": "SCALE_TYP", "op": "=", "value": "Qn"},
                            ]
                        }]}
                    }),
                ),
                p_int("count", 5),
            ]),
        ));

        // 3.2 LOINC CLASS = CHEM + STATUS = ACTIVE + property=* + includeDesignations=true
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "loinc-multi-class-status-props",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:v6:loinc:chem-active:{rel}"),
                        "status": "active",
                        "compose": {"include": [{
                            "system": LOINC,
                            "filter": [
                                {"property": "CLASS", "op": "=", "value": "CHEM"},
                                {"property": "STATUS", "op": "=", "value": "ACTIVE"},
                            ]
                        }]}
                    }),
                ),
                p_code("property", "*"),
                p_bool("includeDesignations", true),
                p_int("count", 5),
            ]),
        ));

        // 3.3–3.4 LOINC answers-for + STATUS = ACTIVE + displayLanguage=de / es / fr
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "loinc-answers-for-status-de",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:v6:loinc:ans-de:{rel}"),
                        "status": "active",
                        "compose": {"include": [{
                            "system": LOINC,
                            "filter": [
                                {"property": "answers-for", "op": "=", "value": ll_code},
                                {"property": "STATUS", "op": "=", "value": "ACTIVE"},
                            ]
                        }]}
                    }),
                ),
                p_code("displayLanguage", "de"),
                p_bool("includeDesignations", true),
                p_int("count", 10),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "loinc-answers-for-obs-lang",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:v6:loinc:ans-obs:{rel}"),
                        "status": "active",
                        "compose": {"include": [{
                            "system": LOINC,
                            "filter": [
                                {"property": "answers-for", "op": "=", "value": "72166-2"},
                                {"property": "STATUS", "op": "=", "value": "ACTIVE"},
                            ]
                        }]}
                    }),
                ),
                p_code("displayLanguage", if is_r4 { "es" } else { "fr" }),
                p_int("count", 10),
            ]),
        ));

        // 3.5 LOINC LIST = LL... + text filter + count=5 + offset=1
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "loinc-list-filter-offset",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:v6:loinc:list-flt:{rel}"),
                        "status": "active",
                        "compose": {"include": [{
                            "system": LOINC,
                            "filter": [
                                {"property": "LIST", "op": "=", "value": ll_code_alt},
                            ]
                        }]}
                    }),
                ),
                p_str("filter", text_word),
                p_int("count", 5),
                p_int("offset", 1),
            ]),
        ));

        // 3.6 LOINC ancestor = LP... + CLASS + exclude METHOD_TYP / STATUS=DEPRECATED
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "loinc-ancestor-class-exclude",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:v6:loinc:anc-excl:{rel}"),
                        "status": "active",
                        "compose": {
                            "include": [{
                                "system": LOINC,
                                "filter": [
                                    {"property": "ancestor", "op": "=", "value": lp_code},
                                    {"property": "CLASS", "op": "=", "value": "CHEM"},
                                ]
                            }],
                            "exclude": [{
                                "system": LOINC,
                                "filter": [
                                    {"property": "METHOD_TYP", "op": "exists", "value": "true"}
                                ]
                            }]
                        }
                    }),
                ),
                p_int("count", 5),
            ]),
        ));

        // Scale-driven extra LOINC multi-axis cases (exclude STATUS=DEPRECATED, etc.)
        let loinc_extra = scale.saturating_sub(2).min(2);
        for idx in 0..loinc_extra {
            let lang = *pick(rng, &["de", "es", "fr"]);
            if idx == 0 {
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    "loinc-ancestor-exclude-deprecated",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res(
                            "valueSet",
                            json!({
                                "resourceType": "ValueSet",
                                "url": format!("urn:v6:loinc:anc-dep:{rel}"),
                                "status": "active",
                                "compose": {
                                    "include": [{
                                        "system": LOINC,
                                        "filter": [
                                            {"property": "ancestor", "op": "=", "value": "LP7790-1"},
                                            {"property": "SCALE_TYP", "op": "=", "value": "Qn"},
                                        ]
                                    }],
                                    "exclude": [{
                                        "system": LOINC,
                                        "filter": [
                                            {"property": "STATUS", "op": "=", "value": "DEPRECATED"}
                                        ]
                                    }]
                                }
                            }),
                        ),
                        p_code("displayLanguage", lang),
                        p_code("property", "*"),
                        p_int("count", 5),
                    ]),
                ));
            } else {
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    "loinc-rand-multi-axis",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res(
                            "valueSet",
                            json!({
                                "resourceType": "ValueSet",
                                "url": format!("urn:v6:loinc:rand-ma:{rel}:{idx}"),
                                "status": "active",
                                "compose": {"include": [{
                                    "system": LOINC,
                                    "filter": [
                                        {"property": "SYSTEM", "op": "=", "value": "Ser/Plas"},
                                        {"property": "SCALE_TYP", "op": "=", "value": "Qn"},
                                        {"property": "STATUS", "op": "=", "value": "ACTIVE"},
                                    ]
                                }]}
                            }),
                        ),
                        p_code("displayLanguage", lang),
                        p_int("count", 5),
                    ]),
                ));
            }
        }
    }

    // =======================================================================
    // Sub-area 4: Deep `$validate-code` Multi-Coding `CodeableConcept` &
    //             Modes Torture (~26–32 cases across R4 & R5 => 13–16/rel)
    // =======================================================================
    let vc_cs_a_url = format!("urn:v6:vc:cs-a:{rel}");
    let vc_cs_b_url = format!("urn:v6:vc:cs-b:{rel}");
    let vc_supp1_url = format!("urn:v6:vc:supp-fr:{rel}");
    let vc_supp2_url = format!("urn:v6:vc:supp-de:{rel}");

    let vc_cs_a_v1 = json!({
        "resourceType": "CodeSystem",
        "id": format!("v6-vc-csa-v1-{rel}"),
        "url": vc_cs_a_url,
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "property": [
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
            {"code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean"},
        ],
        "concept": [
            {
                "code": "ACT1",
                "display": "Alpha Active",
                "designation": [
                    {"language": "en", "value": "Alpha Active"},
                    {"language": "de", "value": "Alpha Aktiv Base"},
                ]
            },
            {
                "code": "INACT1",
                "display": "Retired Concept",
                "property": [{"code": "inactive", "valueBoolean": true}]
            },
            {
                "code": "ABS1",
                "display": "Abstract Header",
                "property": [{"code": "notSelectable", "valueBoolean": true}]
            },
            {"code": "SHARED", "display": "Shared From A"},
            {"code": "ONLY_A", "display": "Exclusive To A"},
            {"code": "OUT_OF_VS", "display": "Outside ValueSet Valid"},
        ]
    });
    let vc_cs_a_v2 = json!({
        "resourceType": "CodeSystem",
        "id": format!("v6-vc-csa-v2-{rel}"),
        "url": vc_cs_a_url,
        "version": "2.0.0",
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "property": [
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
            {"code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean"},
        ],
        "concept": [
            {"code": "ACT1", "display": "Alpha Active V2"},
            {
                "code": "INACT1",
                "display": "Retired Concept V2",
                "property": [{"code": "inactive", "valueBoolean": true}]
            },
            {
                "code": "ABS1",
                "display": "Abstract Header V2",
                "property": [{"code": "notSelectable", "valueBoolean": true}]
            },
            {"code": "ONLY_V2", "display": "Only In V2"},
        ]
    });
    let vc_cs_b = json!({
        "resourceType": "CodeSystem",
        "id": format!("v6-vc-csb-{rel}"),
        "url": vc_cs_b_url,
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "SHARED", "display": "Shared From B"},
            {"code": "ONLY_B", "display": "Exclusive To B"},
        ]
    });
    let vc_supp_fr = json!({
        "resourceType": "CodeSystem",
        "id": format!("v6-vc-supp-fr-{rel}"),
        "url": vc_supp1_url,
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": format!("{vc_cs_a_url}|1.0.0"),
        "concept": [{
            "code": "ACT1",
            "designation": [
                {"language": "fr-CA", "value": "Alpha Actif Quebec"},
                {"language": "fr", "value": "Alpha Actif France"},
            ]
        }]
    });
    let vc_supp_de = json!({
        "resourceType": "CodeSystem",
        "id": format!("v6-vc-supp-de-{rel}"),
        "url": vc_supp2_url,
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": format!("{vc_cs_a_url}|1.0.0"),
        "concept": [{
            "code": "ACT1",
            "designation": [
                {"language": "de", "value": "Alpha Aktiv Supp2"},
            ]
        }]
    });
    let vc_vs_single = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v6:vc:vs-single:{rel}"),
        "status": "active",
        "extension": [
            {"url": EXT_VS_SUPP, "valueCanonical": format!("{vc_supp1_url}|1.0")},
        ],
        "compose": {
            "include": [{
                "system": vc_cs_a_url,
                "version": "1.0.0",
                "concept": [
                    {"code": "ACT1"},
                    {"code": "INACT1"},
                    {"code": "ABS1"},
                    {"code": "SHARED"},
                    {"code": "ONLY_A"},
                ]
            }]
        }
    });
    let vc_vs_multi = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v6:vc:vs-multi:{rel}"),
        "status": "active",
        "compose": {
            "include": [
                {"system": vc_cs_a_url, "version": "1.0.0"},
                {"system": vc_cs_b_url, "version": "1.0.0"},
            ]
        }
    });

    // 4.1–4.3 Multi-coding CodeableConcept torture (4 codings mixing valid, wrong display, inactive, abstract, unknown, supplement, text)
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vc-cc4-mixed-valid-first",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vc_vs_single.clone()),
            p_cc(
                "codeableConcept",
                json!({
                    "coding": [
                        {"system": vc_cs_a_url, "version": "1.0.0", "code": "ACT1", "display": "Alpha Active"},
                        {"system": vc_cs_a_url, "version": "1.0.0", "code": "ACT1", "display": "Wrong Display Here"},
                        {"system": vc_cs_a_url, "version": "1.0.0", "code": "INACT1", "display": "Retired Concept"},
                        {"system": "urn:v6:vc:unknown-sys", "code": "ZZZ"}
                    ],
                    "text": "Mixed 4-coding concept valid first"
                }),
            ),
            p_bool("activeOnly", true),
            p_res("tx-resource", vc_cs_a_v1.clone()),
            p_res("tx-resource", vc_supp_fr.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vc-cc4-mixed-supp-valid-last",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vc_vs_single.clone()),
            p_cc(
                "codeableConcept",
                json!({
                    "coding": [
                        {"system": "urn:v6:vc:unknown-sys", "code": "UNK1"},
                        {"system": vc_cs_a_url, "version": "1.0.0", "code": "ABS1", "display": "Abstract Header"},
                        {"system": vc_cs_a_url, "version": "1.0.0", "code": "INACT1", "display": "Retired Concept"},
                        {"system": vc_cs_a_url, "version": "1.0.0", "code": "ACT1", "display": "Alpha Actif Quebec"}
                    ],
                    "text": "Supplement coding valid last"
                }),
            ),
            p_code("displayLanguage", "fr-CA"),
            p_bool("abstract", false),
            p_bool("activeOnly", true),
            p_res("tx-resource", vc_cs_a_v1.clone()),
            p_res("tx-resource", vc_supp_fr.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vc-cc4-all-flawed",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vc_vs_single.clone()),
            p_cc(
                "codeableConcept",
                json!({
                    "coding": [
                        {"system": vc_cs_a_url, "version": "1.0.0", "code": "ACT1", "display": "Totally Wrong"},
                        {"system": vc_cs_a_url, "version": "1.0.0", "code": "INACT1"},
                        {"system": vc_cs_a_url, "version": "1.0.0", "code": "ABS1"},
                        {"system": "urn:v6:vc:unknown-sys", "code": "MISS"}
                    ],
                    "text": "All four codings flawed"
                }),
            ),
            p_bool("abstract", false),
            p_bool("activeOnly", true),
            p_res("tx-resource", vc_cs_a_v1.clone()),
            p_res("tx-resource", vc_supp_fr.clone()),
        ]),
    ));

    // 4.4–4.6 inferSystem=true on single-system and multi-system (ambiguous vs unambiguous) ValueSets
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vc-infer-single-sys-hit",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vc_vs_single.clone()),
            p_code("code", "ACT1"),
            p_bool("inferSystem", true),
            p_res("tx-resource", vc_cs_a_v1.clone()),
            p_res("tx-resource", vc_supp_fr.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vc-infer-multi-sys-ambig",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vc_vs_multi.clone()),
            p_code("code", "SHARED"),
            p_bool("inferSystem", true),
            p_res("tx-resource", vc_cs_a_v1.clone()),
            p_res("tx-resource", vc_cs_b.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vc-infer-multi-sys-unambig",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vc_vs_multi.clone()),
            p_code("code", "ONLY_A"),
            p_bool("inferSystem", true),
            p_res("tx-resource", vc_cs_a_v1.clone()),
            p_res("tx-resource", vc_cs_b.clone()),
        ]),
    ));

    // 4.7–4.9 lenient-display-validation=true vs mode=lenient-display-validation (wrong display & case/whitespace)
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vc-lenient-bool-wrong-disp",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vc_vs_single.clone()),
            p_uri("system", &vc_cs_a_url),
            p_code("code", "ACT1"),
            p_str("display", "Completely Bogus Display"),
            p_bool("lenient-display-validation", true),
            p_res("tx-resource", vc_cs_a_v1.clone()),
            p_res("tx-resource", vc_supp_fr.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vc-lenient-mode-wrong-disp",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vc_vs_single.clone()),
            p_uri("system", &vc_cs_a_url),
            p_code("code", "ACT1"),
            p_str("display", "Completely Bogus Display"),
            p_code("mode", "lenient-display-validation"),
            p_res("tx-resource", vc_cs_a_v1.clone()),
            p_res("tx-resource", vc_supp_fr.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vc-lenient-mode-case-ws",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vc_vs_single.clone()),
            p_uri("system", &vc_cs_a_url),
            p_code("code", "ACT1"),
            p_str("display", "  alpha   ACTIVE  "),
            p_code("mode", "lenient-display-validation"),
            p_res("tx-resource", vc_cs_a_v1.clone()),
            p_res("tx-resource", vc_supp_fr.clone()),
        ]),
    ));

    // 4.10–4.12 valueSetMode=NO_MEMBERSHIP_CHECK (out-of-VS valid, invalid code, wrong display)
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vc-vsmode-nomemb-out-valid",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vc_vs_single.clone()),
            p_uri("system", &vc_cs_a_url),
            p_str("version", "1.0.0"),
            p_code("code", "OUT_OF_VS"),
            p_str("display", "Outside ValueSet Valid"),
            p_code("valueSetMode", "NO_MEMBERSHIP_CHECK"),
            p_res("tx-resource", vc_cs_a_v1.clone()),
            p_res("tx-resource", vc_supp_fr.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vc-vsmode-nomemb-invalid-code",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vc_vs_single.clone()),
            p_uri("system", &vc_cs_a_url),
            p_str("version", "1.0.0"),
            p_code("code", "NO_SUCH_CODE"),
            p_code("valueSetMode", "NO_MEMBERSHIP_CHECK"),
            p_res("tx-resource", vc_cs_a_v1.clone()),
            p_res("tx-resource", vc_supp_fr.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vc-vsmode-nomemb-wrong-display",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vc_vs_single.clone()),
            p_uri("system", &vc_cs_a_url),
            p_str("version", "1.0.0"),
            p_code("code", "OUT_OF_VS"),
            p_str("display", "Wrong Display Out Of VS"),
            p_code("valueSetMode", "NO_MEMBERSHIP_CHECK"),
            p_res("tx-resource", vc_cs_a_v1.clone()),
            p_res("tx-resource", vc_supp_fr.clone()),
        ]),
    ));

    // 4.13 Weighted displayLanguage / Accept-Language chain across multi-lang CS + stacked supplements
    cases.push(
        FuzzCase::post(
            next_id(),
            FAM,
            "vc-accept-lang-weighted-stacked",
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", vc_vs_single.clone()),
                p_uri("system", &vc_cs_a_url),
                p_str("version", "1.0.0"),
                p_code("code", "ACT1"),
                p_str("display", "Alpha Aktiv Supp2"),
                p_canon("useSupplement", format!("{vc_supp2_url}|1.0")),
                p_res("tx-resource", vc_cs_a_v1.clone()),
                p_res("tx-resource", vc_supp_fr.clone()),
                p_res("tx-resource", vc_supp_de.clone()),
            ]),
        )
        .with_header("Accept-Language", "fr-CA, de;q=0.8, en;q=0.5"),
    );

    // 4.14 abstract=false + activeOnly=true + default-to-latest-version=true + check-system-version / force-system-version
    let vc_vs_unpinned = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v6:vc:vs-unpinned:{rel}"),
        "status": "active",
        "compose": {"include": [{"system": vc_cs_a_url}]}
    });
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vc-abstract-active-latest-check-ver",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vc_vs_unpinned.clone()),
            p_uri("system", &vc_cs_a_url),
            p_code("code", "ACT1"),
            p_str("display", "Alpha Active V2"),
            p_bool("abstract", false),
            p_bool("activeOnly", true),
            p_bool("default-to-latest-version", true),
            p_canon("check-system-version", format!("{vc_cs_a_url}|1.0.0")),
            p_res("tx-resource", vc_cs_a_v1.clone()),
            p_res("tx-resource", vc_cs_a_v2.clone()),
        ]),
    ));

    // Scale-driven extra $validate-code mode probes (force-system-version, displayLanguage weight chain param)
    let vc_extra = scale.saturating_sub(1).min(3);
    for idx in 0..vc_extra {
        if idx == 0 {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "vc-abstract-active-force-ver",
                rel,
                "/ValueSet/$validate-code",
                params(vec![
                    p_res("valueSet", vc_vs_unpinned.clone()),
                    p_uri("system", &vc_cs_a_url),
                    p_code("code", "ABS1"),
                    p_bool("abstract", false),
                    p_bool("activeOnly", true),
                    p_bool("default-to-latest-version", true),
                    p_canon("force-system-version", format!("{vc_cs_a_url}|2.0.0")),
                    p_res("tx-resource", vc_cs_a_v1.clone()),
                    p_res("tx-resource", vc_cs_a_v2.clone()),
                ]),
            ));
        } else if idx == 1 {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "vc-displaylang-param-chain",
                rel,
                "/CodeSystem/$validate-code",
                params(vec![
                    p_uri("url", &vc_cs_a_url),
                    p_str("version", "1.0.0"),
                    p_code("code", "ACT1"),
                    p_str("display", "Alpha Actif Quebec"),
                    p_code("displayLanguage", "fr-CA, de;q=0.8, en;q=0.5"),
                    p_canon("useSupplement", format!("{vc_supp1_url}|1.0")),
                    p_canon("useSupplement", format!("{vc_supp2_url}|1.0")),
                    p_res("tx-resource", vc_cs_a_v1.clone()),
                    p_res("tx-resource", vc_supp_fr.clone()),
                    p_res("tx-resource", vc_supp_de.clone()),
                ]),
            ));
        } else {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "vc-rand-cc-lenient-mode",
                rel,
                "/ValueSet/$validate-code",
                params(vec![
                    p_res("valueSet", vc_vs_multi.clone()),
                    p_cc(
                        "codeableConcept",
                        json!({
                            "coding": [
                                {"system": vc_cs_a_url, "version": "1.0.0", "code": "ONLY_A", "display": "Wrong A"},
                                {"system": vc_cs_b_url, "version": "1.0.0", "code": "ONLY_B", "display": "Exclusive To B"},
                            ],
                            "text": "Multi-system lenient concept"
                        }),
                    ),
                    p_code("mode", "lenient-display-validation"),
                    p_res("tx-resource", vc_cs_a_v1.clone()),
                    p_res("tx-resource", vc_cs_b.clone()),
                ]),
            ));
        }
    }

    // =======================================================================
    // Sub-area 5: Deep `$expand` DisplayLanguage + Designation + Nesting +
    //             Property + Non-English Edition Combos
    // (~26–32 cases across R4 & R5 => 13–16 per release)
    // =======================================================================
    let hier_url = format!("urn:v6:exp:hier4:{rel}");
    let hier_supp_url = format!("urn:v6:exp:hier4-supp:{rel}");
    let l4_leaf_a = json!({
        "code": "L4_LEAF_A",
        "display": "Level 4 Active Leaf Alpha",
        "definition": "Deep active leaf under inactive parent.",
        "designation": [
            {"language": "de", "use": {"system": SCT, "code": "900000000000003001"}, "value": "Ebene 4 Blatt Alpha (FSN)"},
            {"language": "fr", "value": "Niveau 4 Feuille Alpha"},
        ],
        "property": [{"code": "band", "valueCode": "core"}],
    });
    let l2_abs = json!({
        "code": "L2_ABS",
        "display": "Level 2 Abstract Branch",
        "definition": "Abstract intermediate grouping.",
        "designation": [
            {"language": "de", "value": "Ebene 2 Abstrakt"},
        ],
        "property": [
            {"code": "notSelectable", "valueBoolean": true},
            {"code": "band", "valueCode": "core"},
        ],
        "concept": [{
            "code": "L3_INACT",
            "display": "Level 3 Inactive Mid",
            "definition": "Inactive level 3 node.",
            "property": [
                {"code": "inactive", "valueBoolean": true},
                {"code": "band", "valueCode": "legacy"},
            ],
            "concept": [l4_leaf_a]
        }]
    });
    let l4_leaf_b = json!({
        "code": "L4_LEAF_B",
        "display": "Level 4 Active Leaf Beta",
        "definition": "Deep leaf beta.",
        "designation": [
            {"language": "de", "value": "Ebene 4 Blatt Beta"},
            {"language": "en", "use": {"system": SCT, "code": "900000000000003001"}, "value": "Level 4 Active Leaf Beta (FSN)"},
        ],
        "property": [{"code": "band", "valueCode": "core"}],
    });
    let l4_leaf_c = json!({
        "code": "L4_LEAF_C",
        "display": "Level 4 Aux Leaf Gamma",
        "definition": "Auxiliary deep leaf gamma.",
        "property": [{"code": "band", "valueCode": "aux"}],
    });
    let l2_act = json!({
        "code": "L2_ACT",
        "display": "Level 2 Active Branch",
        "definition": "Active level 2 branch.",
        "property": [{"code": "band", "valueCode": "core"}],
        "concept": [{
            "code": "L3_ABS",
            "display": "Level 3 Abstract Group",
            "property": [
                {"code": "notSelectable", "valueBoolean": true},
                {"code": "band", "valueCode": "core"},
            ],
            "concept": [l4_leaf_b, l4_leaf_c]
        }]
    });
    let hier4_cs = json!({
        "resourceType": "CodeSystem",
        "id": format!("v6-exp-hier4-{rel}"),
        "url": hier_url,
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "hierarchyMeaning": "is-a",
        "property": [
            {"code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean"},
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
            {"code": "band", "uri": "urn:v6:prop:band", "type": "code"},
        ],
        "concept": [{
            "code": "L1_ROOT",
            "display": "Level 1 Root",
            "definition": "Root of 4-level hierarchy.",
            "designation": [
                {"language": "de", "use": {"system": SCT, "code": "900000000000003001", "display": "FSN"}, "value": "Ebene 1 Wurzel (FSN)"},
                {"language": "fr", "use": {"system": SCT, "code": "900000000000013009", "display": "Synonym"}, "value": "Niveau 1 Racine"},
            ],
            "property": [{"code": "band", "valueCode": "core"}],
            "concept": [l2_abs, l2_act]
        }]
    });
    let hier4_supp = json!({
        "resourceType": "CodeSystem",
        "id": format!("v6-exp-hier4-supp-{rel}"),
        "url": hier_supp_url,
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": format!("{hier_url}|1.0"),
        "property": [{"code": "suppRank", "uri": "urn:v6:prop:suppRank", "type": "integer"}],
        "concept": [
            {
                "code": "L4_LEAF_A",
                "designation": [{"language": "fr", "value": "Feuille Alpha Supp"}],
                "property": [{"code": "suppRank", "valueInteger": 1}],
            },
            {
                "code": "L4_LEAF_B",
                "designation": [{"language": "fr", "value": "Feuille Beta Supp"}],
                "property": [{"code": "suppRank", "valueInteger": 2}],
            },
        ]
    });
    let vs_hier_all = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v6:exp:vs-hier4:{rel}"),
        "status": "active",
        "compose": {"include": [{"system": hier_url, "version": "1.0"}]}
    });

    // 5.1–5.3 designation parameter filtering (by language, by SNOMED FSN use, combined)
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "exp-desig-lang-de",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_hier_all.clone()),
            p_res("tx-resource", hier4_cs.clone()),
            p_str("designation", "urn:ietf:bcp:47|de"),
            p_bool("includeDesignations", true),
            p_code("displayLanguage", "fr"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "exp-desig-use-fsn",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_hier_all.clone()),
            p_res("tx-resource", hier4_cs.clone()),
            p_str("designation", format!("{SCT}|900000000000003001")),
            p_bool("includeDesignations", true),
            p_code("displayLanguage", "en"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "exp-desig-combined-lang-use",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_hier_all.clone()),
            p_res("tx-resource", hier4_cs.clone()),
            p_res("tx-resource", hier4_supp.clone()),
            p_canon("useSupplement", format!("{hier_supp_url}|1.0")),
            p_str("designation", "urn:ietf:bcp:47|de"),
            p_str("designation", format!("{SCT}|900000000000003001")),
            p_bool("includeDesignations", true),
            p_bool("includeDefinition", true),
            p_code("property", "*"),
            p_code("displayLanguage", "de"),
        ]),
    ));

    // 5.4–5.6 excludeNested=false vs true on 4-level hier CS with excludeNotForUI, activeOnly, filter
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "exp-hier4-nested-false-notforui-active",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_hier_all.clone()),
            p_res("tx-resource", hier4_cs.clone()),
            p_bool("excludeNested", false),
            p_bool("excludeNotForUI", true),
            p_bool("activeOnly", true),
            p_bool("includeDefinition", true),
            p_code("property", "*"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "exp-hier4-nested-true-notforui-filter",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_hier_all.clone()),
            p_res("tx-resource", hier4_cs.clone()),
            p_bool("excludeNested", true),
            p_bool("excludeNotForUI", true),
            p_bool("activeOnly", true),
            p_str("filter", "Leaf"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "exp-hier4-nested-false-filter-supp",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_hier_all.clone()),
            p_res("tx-resource", hier4_cs.clone()),
            p_res("tx-resource", hier4_supp.clone()),
            p_canon("useSupplement", format!("{hier_supp_url}|1.0")),
            p_bool("excludeNested", false),
            p_str("filter", "Leaf"),
            p_bool("includeDesignations", true),
            p_bool("includeDefinition", true),
            p_code("property", "*"),
        ]),
    ));

    // 5.7–5.9 Multi-include ValueSet combining valueSet import + filter + exclude + offset/count boundaries
    let vs_imp_url = format!("urn:v6:exp:vs-imp:{rel}");
    let vs_imp = json!({
        "resourceType": "ValueSet",
        "url": vs_imp_url,
        "status": "active",
        "compose": {"include": [{"system": ADMIN_GENDER, "concept": [{"code": "male"}, {"code": "female"}]}]}
    });
    // Total matched concepts = 2 (male, female from import) + 5 (core band from hier4_cs minus L2_ABS excluded) = 6
    let vs_multi_combo = json!({
        "resourceType": "ValueSet",
        "url": format!("urn:v6:exp:vs-multi-combo:{rel}"),
        "status": "active",
        "compose": {
            "include": [
                {"valueSet": [vs_imp_url]},
                {
                    "system": hier_url,
                    "version": "1.0",
                    "filter": [{"property": "band", "op": "=", "value": "core"}]
                }
            ],
            "exclude": [{
                "system": hier_url,
                "version": "1.0",
                "concept": [{"code": "L2_ABS"}]
            }]
        }
    });
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "exp-multi-include-offset-0",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_multi_combo.clone()),
            p_res("tx-resource", vs_imp.clone()),
            p_res("tx-resource", hier4_cs.clone()),
            p_int("offset", 0),
            p_int("count", 5),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "exp-multi-include-offset-total",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_multi_combo.clone()),
            p_res("tx-resource", vs_imp.clone()),
            p_res("tx-resource", hier4_cs.clone()),
            p_int("offset", 6),
            p_int("count", 5),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "exp-multi-include-count-0",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_multi_combo),
            p_res("tx-resource", vs_imp),
            p_res("tx-resource", hier4_cs),
            p_int("count", 0),
        ]),
    ));

    // 5.10–5.14 Edition-guarded deep $expand (includeDefinition + property=* + designation)
    // across RxNorm, ICD-11 MMS/Foundation, NDC, OMOP, and non-English SNOMED (nl/es/uk)
    if let Some(rx_ed) = first_edition(corpus, RXNORM) {
        let (rx_c, _) = sample_active_or(rx_ed, rng, "161");
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "exp-ed-rxnorm-def-props",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:v6:exp:rx:{rel}"),
                        "status": "active",
                        "compose": {"include": [{"system": RXNORM, "concept": [{"code": rx_c}]}]}
                    }),
                ),
                p_bool("includeDefinition", true),
                p_bool("includeDesignations", true),
                p_code("property", "*"),
                p_str("designation", "urn:ietf:bcp:47|en"),
            ]),
        ));
    }

    let icd_choice = if is_r4 {
        first_edition(corpus, ICD11_MMS)
            .map(|e| (ICD11_MMS, "mms", e))
            .or_else(|| first_edition(corpus, ICD11_FND).map(|e| (ICD11_FND, "fnd", e)))
    } else {
        first_edition(corpus, ICD11_FND)
            .map(|e| (ICD11_FND, "fnd", e))
            .or_else(|| first_edition(corpus, ICD11_MMS).map(|e| (ICD11_MMS, "mms", e)))
    };
    if let Some((icd_sys, icd_tag, icd_ed)) = icd_choice {
        let (icd_c, _) = sample_active_or(icd_ed, rng, "1A00");
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("exp-ed-icd11-{icd_tag}-def-props"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:v6:exp:icd11-{icd_tag}:{rel}"),
                        "status": "active",
                        "compose": {"include": [{"system": icd_sys, "concept": [{"code": icd_c}]}]}
                    }),
                ),
                p_bool("includeDefinition", true),
                p_bool("includeDesignations", true),
                p_code("property", "*"),
                p_str("designation", "urn:ietf:bcp:47|en"),
            ]),
        ));
    }

    if let Some(ndc_ed) = first_edition(corpus, NDC) {
        let (ndc_c, _) = sample_active_or(ndc_ed, rng, "0069-2587-10");
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "exp-ed-ndc-def-props",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:v6:exp:ndc:{rel}"),
                        "status": "active",
                        "compose": {"include": [{"system": NDC, "concept": [{"code": ndc_c}]}]}
                    }),
                ),
                p_bool("includeDefinition", true),
                p_bool("includeDesignations", true),
                p_code("property", "*"),
            ]),
        ));
    }

    if let Some(omop_ed) = first_edition(corpus, OMOP) {
        let (omop_c, _) = sample_active_or(omop_ed, rng, "201826");
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "exp-ed-omop-def-props",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:v6:exp:omop:{rel}"),
                        "status": "active",
                        "compose": {"include": [{"system": OMOP, "concept": [{"code": omop_c}]}]}
                    }),
                ),
                p_bool("includeDefinition", true),
                p_bool("includeDesignations", true),
                p_code("property", "*"),
            ]),
        ));
    }

    let non_en_scts = find_non_english_snomed(corpus);
    if !non_en_scts.is_empty() {
        let pick_idx = if is_r4 { 0 } else { 1 % non_en_scts.len() };
        let (tag, lang, sct_ed) = non_en_scts[pick_idx];
        if let Some(ref ver) = sct_ed.version {
            let (sc, _) = sample_active_or(sct_ed, rng, "73211009");
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("exp-ed-sct-{tag}-def-desig-props"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res(
                        "valueSet",
                        json!({
                            "resourceType": "ValueSet",
                            "url": format!("urn:v6:exp:sct-{tag}:{rel}"),
                            "status": "active",
                            "compose": {"include": [{
                                "system": SCT,
                                "version": ver,
                                "concept": [{"code": "73211009"}, {"code": sc}]
                            }]}
                        }),
                    ),
                    p_code("displayLanguage", lang),
                    p_str("designation", format!("urn:ietf:bcp:47|{lang}")),
                    p_bool("includeDesignations", true),
                    p_bool("includeDefinition", true),
                    p_code("property", "*"),
                ]),
            ));
        }
    }

    // Scale-driven extra $expand designation/nesting probe (ensures monotonic scaling even on empty corpus)
    let exp_extra = scale.saturating_sub(1).min(2);
    for idx in 0..exp_extra {
        let excl_nested = idx % 2 == 0;
        let lang = *pick(rng, &["de", "fr", "en"]);
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "exp-rand-desig-nesting",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_hier_all.clone()),
                p_res(
                    "tx-resource",
                    json!({
                        "resourceType": "CodeSystem",
                        "id": format!("v6-exp-mini-{rel}-{idx}"),
                        "url": hier_url,
                        "version": "1.0",
                        "status": "active",
                        "content": "complete",
                        "hierarchyMeaning": "is-a",
                        "concept": [{
                            "code": "P",
                            "display": "Parent",
                            "designation": [
                                {"language": "de", "value": "Elter"},
                                {"language": "fr", "value": "Parent FR"},
                            ],
                            "concept": [{
                                "code": "C",
                                "display": "Child",
                                "designation": [
                                    {"language": "de", "value": "Kind"},
                                    {"language": "fr", "value": "Enfant FR"},
                                ],
                            }]
                        }]
                    }),
                ),
                p_bool("excludeNested", excl_nested),
                p_bool("includeDesignations", true),
                p_bool("includeDefinition", true),
                p_code("displayLanguage", lang),
                p_str("designation", format!("urn:ietf:bcp:47|{lang}")),
            ]),
        ));
    }

    cases
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generators::{ADMIN_GENDER_VS, all_stateless_families, generate_all};
    use crate::types::PackageSample;
    use std::collections::HashSet;

    fn mock_full_corpus() -> FuzzCorpus {
        let mut corpus = FuzzCorpus::default();
        let editions = vec![
            EditionSample {
                name: "snomed-intl".into(),
                system: SCT.into(),
                version: Some("http://snomed.info/sct/900000000000207008/version/20260701".into()),
                active_codes: vec![
                    ("73211009".into(), "Diabetes mellitus".into()),
                    ("44054006".into(), "Diabetes mellitus type 2".into()),
                ],
                ..Default::default()
            },
            EditionSample {
                name: "sct-nl-20260331".into(),
                system: SCT.into(),
                version: Some("http://snomed.info/sct/11000146104/version/20260331".into()),
                active_codes: vec![("73211009".into(), "diabetes mellitus".into())],
                ..Default::default()
            },
            EditionSample {
                name: "sct-es-20260430".into(),
                system: SCT.into(),
                version: Some("http://snomed.info/sct/449081005/version/20260430".into()),
                active_codes: vec![("73211009".into(), "diabetes mellitus".into())],
                ..Default::default()
            },
            EditionSample {
                name: "loinc-2.83".into(),
                system: LOINC.into(),
                version: Some("2.83".into()),
                active_codes: vec![("2345-7".into(), "Glucose".into())],
                answer_lists: vec!["LL360-9".into(), "LL1162-8".into()],
                loinc_parts: vec!["LP7790-1".into(), "LP14559-6".into()],
                words: vec!["positive".into(), "glucose".into()],
                ..Default::default()
            },
            EditionSample {
                name: "rxnorm".into(),
                system: RXNORM.into(),
                version: Some("03022026".into()),
                active_codes: vec![("161".into(), "acetaminophen".into())],
                ..Default::default()
            },
            EditionSample {
                name: "icd11-mms".into(),
                system: ICD11_MMS.into(),
                version: Some("2025-01".into()),
                active_codes: vec![("1A00".into(), "Cholera".into())],
                ..Default::default()
            },
            EditionSample {
                name: "icd11-fnd".into(),
                system: ICD11_FND.into(),
                version: Some("2025-01".into()),
                active_codes: vec![("1435254666".into(), "Cholera".into())],
                ..Default::default()
            },
            EditionSample {
                name: "ndc".into(),
                system: NDC.into(),
                version: Some("2026".into()),
                active_codes: vec![("0069-2587-10".into(), "Lipitor".into())],
                ..Default::default()
            },
            EditionSample {
                name: "omop".into(),
                system: OMOP.into(),
                version: Some("2026".into()),
                active_codes: vec![("201826".into(), "Type 2 diabetes mellitus".into())],
                ..Default::default()
            },
        ];
        for ed in editions {
            corpus
                .by_system
                .entry(ed.system.clone())
                .or_default()
                .push(ed.clone());
            corpus.editions.insert(ed.name.clone(), ed);
        }
        for rel in ["r4", "r5"] {
            corpus.packages.insert(
                rel.into(),
                PackageSample {
                    release: rel.into(),
                    code_systems: vec![json!({"id": "administrative-gender", "url": ADMIN_GENDER})],
                    value_sets: vec![
                        json!({"id": "administrative-gender", "url": ADMIN_GENDER_VS}),
                    ],
                    ..Default::default()
                },
            );
        }
        corpus
    }

    #[test]
    fn test_v6_registered_determinism_count_and_scale_monotonicity() {
        let fams: Vec<&str> = all_stateless_families().iter().map(|s| s.family).collect();
        assert!(
            fams.contains(&FAM),
            "expected {FAM} to be registered in all_stateless_families()"
        );

        let corpus = mock_full_corpus();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only = vec![FAM.to_string()];

        let run1 = generate_all(&corpus, 20261206, 3, &rels, Some(&only));
        let run2 = generate_all(&corpus, 20261206, 3, &rels, Some(&only));
        assert_eq!(run1.len(), run2.len());
        assert_eq!(
            serde_json::to_string(&run1).unwrap(),
            serde_json::to_string(&run2).unwrap(),
            "{FAM} must be deterministic across runs with the same seed"
        );
        assert!(
            (120..=145).contains(&run1.len()),
            "expected 120..=145 cases at scale=3 across R4 & R5, got {}",
            run1.len()
        );

        // Unique case IDs across all generated cases
        let mut ids = HashSet::new();
        for c in &run1 {
            assert!(
                ids.insert(c.case_id.clone()),
                "duplicate case_id {}",
                c.case_id
            );
        }

        // Scale monotonicity (scale=4 > scale=3 > scale=1)
        let run_s1 = generate_all(&corpus, 20261206, 1, &rels, Some(&only));
        let run_s4 = generate_all(&corpus, 20261206, 4, &rels, Some(&only));
        assert!(
            run1.len() > run_s1.len(),
            "scale=3 ({}) must produce more cases than scale=1 ({})",
            run1.len(),
            run_s1.len()
        );
        assert!(
            run_s4.len() > run1.len(),
            "scale=4 ({}) must produce more cases than scale=3 ({})",
            run_s4.len(),
            run1.len()
        );

        // Verify per-subarea counts at scale=3 and exact total at scale=3 and scale=4
        let count_prefix = |cases: &[FuzzCase], prefixes: &[&str]| -> usize {
            cases
                .iter()
                .filter(|c| prefixes.iter().any(|p| c.subkind.starts_with(p)))
                .count()
        };
        let n_tr = count_prefix(&run1, &["tr-"]);
        let n_ecl_loinc = count_prefix(&run1, &["ecl-m-", "loinc-"]);
        let n_vc = count_prefix(&run1, &["vc-"]);
        let n_exp = count_prefix(&run1, &["exp-"]);
        assert_eq!(n_tr, 34, "expected 34 $translate cases at scale=3");
        assert_eq!(
            n_ecl_loinc, 34,
            "expected 34 SNOMED {{ M }} + LOINC cases at scale=3"
        );
        assert_eq!(
            n_vc, 32,
            "expected 32 $validate-code mode/CC cases at scale=3"
        );
        assert_eq!(n_exp, 32, "expected 32 $expand combo cases at scale=3");
        assert_eq!(n_tr + n_ecl_loinc + n_vc + n_exp, run1.len());
        assert_eq!(run1.len(), 132, "expected 132 total cases at scale=3");
        assert_eq!(run_s1.len(), 120, "expected 120 total cases at scale=1");
        assert_eq!(run_s4.len(), 138, "expected 138 total cases at scale=4");

        // No fhir_vs=ecl%2F anywhere
        let blob = serde_json::to_string(&run1).unwrap();
        assert!(
            !blob.contains("fhir_vs=ecl%2F"),
            "implicit SNOMED ECL URLs must keep literal `ecl/` (never `ecl%2F`)"
        );
    }

    #[test]
    fn test_v6_covers_all_five_subareas() {
        let corpus = mock_full_corpus();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only = vec![FAM.to_string()];
        let cases = generate_all(&corpus, 20261206, 3, &rels, Some(&only));
        let blob = serde_json::to_string(&cases).unwrap();
        let decoded = blob
            .replace("\\\"", "\"")
            .replace("%5B", "[")
            .replace("%5D", "]")
            .replace("%7B", "{")
            .replace("%7D", "}")
            .replace("%3D", "=")
            .replace("%2C", ",")
            .replace("%20", " ")
            .replace("%22", "\"")
            .replace("%21", "!")
            .replace("%3E", ">")
            .replace("%3C", "<")
            .replace("%23", "#")
            .replace("%5E", "^");

        for needle in [
            // Sub-area 2: Deep $translate (dependsOn, product, reverse, unmapped, scopes, R5 noMap/additionalAttribute)
            "\"dependsOn\"",
            "\"product\"",
            "\"dependency\"",
            "\"reverse\"",
            "\"provided\"",
            "\"use-source-code\"",
            "\"fixed\"",
            "\"other-map\"",
            "\"wider\"",
            "\"narrower\"",
            "\"inexact\"",
            "\"disjoint\"",
            "\"unmatched\"",
            "\"source-is-broader-than-target\"",
            "\"source-is-narrower-than-target\"",
            "\"not-related-to\"",
            "\"related-to\"",
            "\"targetScope\"",
            "\"targetsystem\"",
            "\"sourceScope\"",
            "\"noMap\":true",
            "\"additionalAttribute\"",
            // Sub-area 3: SNOMED {{ M ... }} + LOINC multi-axis
            "^ 446608001 {{ M mapTarget = \"C80.9\" }}",
            "mapTarget != \"C80.9\", effectiveTime >= \"20020131\"",
            "^ 900000000000497000 {{ M mapTarget = \"XU05D\" }}",
            "^ 447562003 {{ M mapGroup = #1, mapPriority = #1 }}",
            "mapGroup >= #2, mapRule = \"TRUE\"",
            "^ 900000000000489007 {{ M effectiveTime >= \"20240101\" }}",
            "^ 900000000000527005 {{ M targetComponentId = << 404684003 }}",
            "nonexistentField",
            "\"COMPONENT\"",
            "\"SCALE_TYP\"",
            "\"CLASS\"",
            "\"answers-for\"",
            "\"LIST\"",
            "\"ancestor\"",
            "\"METHOD_TYP\"",
            "\"DEPRECATED\"",
            // Sub-area 4: Multi-coding CodeableConcept & modes
            "\"inferSystem\"",
            "\"lenient-display-validation\"",
            "\"mode\"",
            "\"NO_MEMBERSHIP_CHECK\"",
            "\"valueSetMode\"",
            "fr-CA, de;q=0.8, en;q=0.5",
            "\"default-to-latest-version\"",
            "\"check-system-version\"",
            "\"force-system-version\"",
            // Sub-area 5: $expand designation, excludeNested, excludeNotForUI, includeDefinition, editions
            "\"designation\"",
            "urn:ietf:bcp:47|de",
            "http://snomed.info/sct|900000000000003001",
            "\"excludeNested\"",
            "\"excludeNotForUI\"",
            "\"includeDefinition\"",
            RXNORM,
            ICD11_MMS,
            ICD11_FND,
            NDC,
            OMOP,
            "sct-nl",
        ] {
            assert!(
                blob.contains(needle) || decoded.contains(needle),
                "missing expected v6 feature `{needle}`"
            );
        }
    }

    #[test]
    fn test_v6_gracefully_skips_missing_editions_on_empty_corpus() {
        let empty = FuzzCorpus::default();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only = vec![FAM.to_string()];
        let cases = generate_all(&empty, 20261206, 3, &rels, Some(&only));
        assert!(!cases.is_empty());
        assert!(
            cases.iter().all(|c| !c.subkind.starts_with("ecl-m-")),
            "SNOMED {{ M ... }} cases must be skipped when SNOMED is absent"
        );
        assert!(
            cases.iter().all(|c| !c.subkind.starts_with("loinc-")),
            "LOINC multi-axis cases must be skipped when LOINC is absent"
        );
        assert!(
            cases.iter().all(|c| !c.subkind.starts_with("exp-ed-")),
            "Edition-guarded $expand cases (RxNorm/ICD-11/NDC/OMOP/non-English SNOMED) must be skipped when absent"
        );
        let blob = serde_json::to_string(&cases).unwrap();
        assert!(!blob.contains("fhir_vs=ecl%2F"));
    }
}
