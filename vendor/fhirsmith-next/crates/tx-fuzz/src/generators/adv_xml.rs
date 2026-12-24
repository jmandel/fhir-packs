//! Seeded FHIR XML differential fuzzing generator (`xml_wire_deep`, alias `xml`).
//!
//! 100% seed-driven via `rng: &mut Rng` — different `--seed` values produce distinct
//! XML requests, inline resources, parameters, content-negotiation combinations, and
//! adversarial XML mutations while remaining 100% deterministic for any given seed.
//!
//! Scales cleanly with `scale`: generates `50 * scale` cases per release
//! (`100 * scale` across R4 + R5, e.g., 100 at `scale=1`, 200 at `scale=2`, 300 at `scale=3`).
//!
//! Covers four orthogonal XML surfaces:
//! 1. **Content Negotiation & Format Precedence** (`12 * scale` / release):
//!    `Accept` XML media types, RFC 9110 `q=` weights, `?_format=...` variants, and
//!    `_format` vs `Accept` override precedence across metadata/read/search/operation GETs.
//! 2. **XML POST Terminology Operations** (`18 * scale` / release):
//!    `$expand` (Parameters + raw `<ValueSet>` + `tx-resource` CodeSystem & supplements +
//!    corpus SNOMED/LOINC/UCUM/BCP-47), `$validate-code` (CS & VS, `valueCoding` &
//!    `valueCodeableConcept`, valid/wrong-display/unknown/inactive/abstract), `$lookup`,
//!    `$translate` (R4 `equivalence`/`sourceUri`/`targetUri`/`dependsOn` vs R5
//!    `relationship`/`sourceScopeUri`/`targetScopeUri`/`additionalAttribute`), `$subsumes`,
//!    `$batch-validate-code` (nested `<Parameters>`), `$compare`, and `POST /_search`
//!    (both XML `<Parameters>` body and form `_format=application/fhir+xml`).
//! 3. **Rich FHIR XML Wire Constructs** (`10 * scale` / release):
//!    `_primitive` extensions (with and without `value`), null-aligned primitive arrays,
//!    XHTML `text.div`, `<contained>` resources, choice types (`valueBoolean`, `valueInteger`,
//!    `valueDecimal`, `valueCode`, `valueString`, `valueUri`, `valueCanonical`,
//!    `valueDateTime`), XML escaping (`&`, `<`, `>`, `"`, `'`, Unicode/non-ASCII), and
//!    REST XML GETs (`/metadata`, `/metadata?mode=terminology`, `/CodeSystem/{id}`, `/ValueSet?...`).
//! 4. **Adversarial & Malformed XML** (`10 * scale` / release):
//!    Unclosed tags, mismatched syntax, DTD/DOCTYPE XXE, wrong/missing namespace,
//!    stray character data inside elements, invalid boolean/integer lexicals, unknown
//!    resourceType, `404`/`422` XML `OperationOutcome`s, and `415` (`Content-Type: text/plain`).

use serde_json::{Value, json};

use crate::stateful::HEADER_OMIT_SENTINEL;
use crate::types::{FuzzCase, FuzzCorpus, Rng};
#[cfg(test)]
use crate::xml_cmp::release_from_str;

use super::{
    ADMIN_GENDER, ADMIN_GENDER_VS, BCP47, EXT_VS_SUPP, LOINC, SCT, UCUM, case_raw, form_encode,
    gen_inclusive, p_bool, p_canon_rel as pick_canonical_param, p_cc, p_code, p_coding, p_int,
    p_res, p_str, p_uri, params, pick, pick_edition, qs, rand_tok as rand_token, serialize_xml,
    shuffled_schedule, synth_inline_cs, synth_supplement,
};

pub const FAM: &str = "xml_wire_deep";
pub const ALIAS: &str = "xml";

const XML_CONTENT_TYPES: &[&str] = &[
    "application/fhir+xml",
    "application/xml",
    "text/xml; charset=utf-8",
    "application/fhir+xml; charset=utf-8",
];

const XML_ACCEPT_HEADERS: &[&str] = &[
    "application/fhir+xml",
    "application/xml",
    "text/xml",
    "application/xml+fhir",
];

fn pick_post_accept(rng: &mut Rng, prefer_xml_pct: u64) -> &'static str {
    if rng.gen_bool(prefer_xml_pct, 100) {
        pick(rng, XML_ACCEPT_HEADERS)
    } else {
        pick(rng, &["application/fhir+json", "application/json"])
    }
}

fn pick_post_ct(rng: &mut Rng) -> &'static str {
    pick(rng, XML_CONTENT_TYPES)
}

fn post_xml_case(
    case_id: String,
    subkind: impl Into<String>,
    rel: &str,
    path: impl Into<String>,
    payload: &Value,
    ct: &str,
    accept: &str,
) -> FuzzCase {
    let xml = serialize_xml(payload, rel);
    case_raw(case_id, FAM, subkind, rel, "POST", path, xml)
        .with_header("Content-Type", ct)
        .with_header("Accept", accept)
}

fn pick_xml_escape_text(rng: &mut Rng) -> String {
    let base = *pick(
        rng,
        &[
            "A & B < C > D \"quoted\" 'apos'",
            "mg/dL < 100 & > 20 \"normal\" 'ok'",
            "日本語テスト & 糖尿病 <急性>",
            "السكري & سلام \"قيمة\"",
            "caf\u{00E9} & na\u{00EF}ve — 🏥💊",
            "line1\nline2\ttab & <tag>\"x\"'y'",
        ],
    );
    format!("{base} [{}]", rand_token(rng))
}

/// Recursively rewrite R4-only `CodeSystem.property.type == "decimal"` and
/// `CodeSystem.concept.property[].valueDecimal` to STU3-valid `string` / `valueString`
/// (FHIR STU3 `CodeSystem.concept.property.value[x]` does not include `valueDecimal`).
fn sanitize_cs_for_r3_xml(cs: &mut Value) {
    fn rewrite_concepts(concepts: &mut [Value]) {
        for c in concepts {
            if let Some(props) = c.get_mut("property").and_then(Value::as_array_mut) {
                for p in props {
                    if let Some(pm) = p.as_object_mut()
                        && let Some(dec) = pm.remove("valueDecimal")
                    {
                        pm.insert("valueString".to_string(), Value::String(dec.to_string()));
                    }
                }
            }
            if let Some(children) = c.get_mut("concept").and_then(Value::as_array_mut) {
                rewrite_concepts(children);
            }
        }
    }
    if let Some(props) = cs.get_mut("property").and_then(Value::as_array_mut) {
        for p in props {
            if let Some(pm) = p.as_object_mut()
                && pm.get("type").and_then(Value::as_str) == Some("decimal")
            {
                pm.insert("type".to_string(), Value::String("string".to_string()));
            }
        }
    }
    if let Some(concepts) = cs.get_mut("concept").and_then(Value::as_array_mut) {
        rewrite_concepts(concepts);
    }
}

/// Build a compact, deterministic seed-driven inline CodeSystem with active, inactive,
/// abstract, multi-language designations, and a parent-child hierarchy.
fn make_xml_inline_cs(
    rng: &mut Rng,
    rel: &str,
    tag: &str,
) -> (Value, String, Vec<(String, String)>) {
    let url = format!("urn:xmlfuzz:cs:{tag}");
    let ver = *pick(rng, &["1.0", "2.0.1", "2026-12"]);
    let tok = rand_token(rng);
    let root_disp = format!("Root Concept {tok}");
    let child_disp = format!("Child Concept {tok}");
    let leaf_disp = format!("Leaf Concept {tok}");
    let inact_disp = format!("Retired Concept {tok}");
    let abs_disp = format!("Abstract Group {tok}");
    let is_r3 = rel.eq_ignore_ascii_case("r3");
    let (weight_type, root_weight_prop) = if is_r3 {
        // FHIR STU3 CodeSystem.concept.property.value[x] has no valueDecimal (added in R4).
        ("integer", json!({"code": "weight", "valueInteger": 15}))
    } else {
        ("decimal", json!({"code": "weight", "valueDecimal": 1.5}))
    };

    let cs = json!({
        "resourceType": "CodeSystem",
        "id": format!("xml-cs-{tag}"),
        "url": url,
        "version": ver,
        "name": format!("XmlFuzzCS_{tok}"),
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "hierarchyMeaning": "is-a",
        "property": [
            {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"},
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
            {"code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean"},
            {"code": "rank", "uri": "urn:xmlfuzz:prop:rank", "type": "integer"},
            {"code": "weight", "uri": "urn:xmlfuzz:prop:weight", "type": weight_type},
            {"code": "note", "uri": "urn:xmlfuzz:prop:note", "type": "string"},
        ],
        "concept": [
            {
                "code": "ROOT",
                "display": root_disp,
                "definition": format!("Root definition for {tok}"),
                "designation": [
                    {"language": "de", "value": format!("Wurzel {tok}")},
                    {"language": "fr", "value": format!("Racine {tok}")},
                ],
                "property": [
                    {"code": "rank", "valueInteger": 1},
                    root_weight_prop,
                ],
                "concept": [
                    {
                        "code": "CHILD",
                        "display": child_disp,
                        "designation": [
                            {"language": "de", "value": format!("Kind {tok}")},
                        ],
                        "property": [
                            {"code": "rank", "valueInteger": 2},
                            {"code": "note", "valueString": format!("child-note-{tok}")},
                        ],
                        "concept": [
                            {
                                "code": "LEAF",
                                "display": leaf_disp,
                                "property": [{"code": "rank", "valueInteger": 3}],
                            }
                        ]
                    },
                    {
                        "code": "INACT",
                        "display": inact_disp,
                        "property": [
                            {"code": "inactive", "valueBoolean": true},
                            {"code": "status", "valueCode": "retired"},
                        ],
                    }
                ]
            },
            {
                "code": "ABS",
                "display": abs_disp,
                "property": [
                    {"code": "notSelectable", "valueBoolean": true},
                    {"code": "rank", "valueInteger": 0},
                ],
            }
        ]
    });

    let codes = vec![
        ("ROOT".to_string(), root_disp),
        ("CHILD".to_string(), child_disp),
        ("LEAF".to_string(), leaf_disp),
        ("INACT".to_string(), inact_disp),
        ("ABS".to_string(), abs_disp),
    ];
    (cs, url, codes)
}

/// Pick a read/search/operation GET target for content negotiation testing.
fn pick_conneg_get_path(corpus: &FuzzCorpus, rng: &mut Rng, rel: &str) -> (&'static str, String) {
    match rng.gen_range(7) {
        0 => ("metadata", "/metadata".to_string()),
        1 => ("metadata-tc", "/metadata?mode=terminology".to_string()),
        2 => {
            let id = corpus
                .packages
                .get(rel)
                .and_then(|p| rng.choose(&p.code_systems))
                .and_then(|cs| cs.get("id").and_then(Value::as_str))
                .unwrap_or("x-ucum");
            ("read-cs", format!("/CodeSystem/{id}"))
        }
        3 => ("search-cs", "/CodeSystem?_count=2".to_string()),
        4 => ("search-vs", "/ValueSet?_count=2".to_string()),
        5 => {
            let code = *pick(rng, &["male", "female", "other", "unknown"]);
            (
                "lookup-get",
                qs(
                    "/CodeSystem/$lookup",
                    [("system", ADMIN_GENDER), ("code", code)],
                ),
            )
        }
        _ => (
            "expand-get",
            qs("/ValueSet/$expand", [("url", ADMIN_GENDER_VS)]),
        ),
    }
}

fn append_format_param(path: &str, raw_param: &str) -> String {
    if path.contains('?') {
        format!("{path}&_format={raw_param}")
    } else {
        format!("{path}?_format={raw_param}")
    }
}

// ---------------------------------------------------------------------------
// Surface A: Content Negotiation & Format Precedence (12 * scale / release)
// ---------------------------------------------------------------------------

fn gen_surface_a_conneg(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    let total = 12 * scale;
    let schedule = shuffled_schedule(rng, 12, total);

    for kind in schedule {
        let (ep_tag, base_path) = pick_conneg_get_path(corpus, rng, rel);
        let case = match kind {
            // 0: Accept: application/fhir+xml
            0 => FuzzCase::get(
                next_id(),
                FAM,
                format!("conneg-accept-fhir-xml-{ep_tag}"),
                rel,
                base_path,
            )
            .with_header("Accept", "application/fhir+xml"),

            // 1: Accept: application/xml
            1 => FuzzCase::get(
                next_id(),
                FAM,
                format!("conneg-accept-app-xml-{ep_tag}"),
                rel,
                base_path,
            )
            .with_header("Accept", "application/xml"),

            // 2: Accept: text/xml
            2 => FuzzCase::get(
                next_id(),
                FAM,
                format!("conneg-accept-text-xml-{ep_tag}"),
                rel,
                base_path,
            )
            .with_header("Accept", "text/xml"),

            // 3: q= weights favoring XML over JSON
            3 => FuzzCase::get(
                next_id(),
                FAM,
                format!("conneg-q-xml-wins-{ep_tag}"),
                rel,
                base_path,
            )
            .with_header(
                "Accept",
                "application/fhir+xml;q=0.9, application/fhir+json;q=0.5",
            ),

            // 4: q= weights favoring JSON over XML
            4 => FuzzCase::get(
                next_id(),
                FAM,
                format!("conneg-q-json-wins-{ep_tag}"),
                rel,
                base_path,
            )
            .with_header(
                "Accept",
                "application/fhir+json;q=0.9, application/fhir+xml;q=0.5",
            ),

            // 5: q= weights favoring FHIR XML over plain JSON with wildcard fallback
            5 => FuzzCase::get(
                next_id(),
                FAM,
                format!("conneg-q-fhir-xml-over-plain-json-{ep_tag}"),
                rel,
                base_path,
            )
            .with_header(
                "Accept",
                "application/fhir+xml;q=0.8, application/json;q=0.4, */*;q=0.1",
            ),

            // 6: ?_format=xml (with Accept omitted)
            6 => FuzzCase::get(
                next_id(),
                FAM,
                format!("conneg-format-xml-{ep_tag}"),
                rel,
                append_format_param(&base_path, "xml"),
            )
            .with_header("Accept", HEADER_OMIT_SENTINEL),

            // 7: ?_format=application/fhir%2Bxml
            7 => FuzzCase::get(
                next_id(),
                FAM,
                format!("conneg-format-fhir-pct-xml-{ep_tag}"),
                rel,
                append_format_param(&base_path, "application/fhir%2Bxml"),
            )
            .with_header("Accept", HEADER_OMIT_SENTINEL),

            // 8: ?_format=application/xml
            8 => FuzzCase::get(
                next_id(),
                FAM,
                format!("conneg-format-app-xml-{ep_tag}"),
                rel,
                append_format_param(&base_path, "application/xml"),
            )
            .with_header("Accept", HEADER_OMIT_SENTINEL),

            // 9: ?_format=text/xml
            9 => FuzzCase::get(
                next_id(),
                FAM,
                format!("conneg-format-text-xml-{ep_tag}"),
                rel,
                append_format_param(&base_path, "text/xml"),
            )
            .with_header("Accept", HEADER_OMIT_SENTINEL),

            // 10: ?_format=json overriding Accept: application/fhir+xml
            10 => FuzzCase::get(
                next_id(),
                FAM,
                format!("conneg-format-json-overrides-xml-{ep_tag}"),
                rel,
                append_format_param(&base_path, "json"),
            )
            .with_header("Accept", "application/fhir+xml"),

            // 11: ?_format=xml overriding Accept: application/fhir+json
            _ => FuzzCase::get(
                next_id(),
                FAM,
                format!("conneg-format-xml-overrides-json-{ep_tag}"),
                rel,
                append_format_param(&base_path, "xml"),
            )
            .with_header("Accept", "application/fhir+json"),
        };
        cases.push(case);
    }
}

// ---------------------------------------------------------------------------
// Surface B: XML POST Operations (18 * scale / release)
// ---------------------------------------------------------------------------

fn gen_surface_b_xml_post_ops(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    let total = 18 * scale;
    let schedule = shuffled_schedule(rng, 14, total);
    let is_r5 = rel.eq_ignore_ascii_case("r5");

    for (idx, kind) in schedule.into_iter().enumerate() {
        let ct = pick_post_ct(rng);
        let accept = pick_post_accept(rng, 70);
        let tag = format!("{rel}-{idx}-{}", rand_token(rng));

        match kind {
            // 0: $expand XML <Parameters> with inline <ValueSet> + count/offset/filter/activeOnly/includeDesignations
            0 => {
                let (cs, cs_url, _) = make_xml_inline_cs(rng, rel, &tag);
                let vs = json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:xmlfuzz:vs:{tag}"),
                    "status": "active",
                    "compose": {"include": [{"system": cs_url}]},
                });
                let mut ps = vec![
                    p_res("valueSet", vs),
                    p_res("tx-resource", cs),
                    p_int("count", *pick(rng, &[2, 5, 10])),
                    p_int("offset", *pick(rng, &[0, 1])),
                    p_bool("activeOnly", rng.gen_bool(1, 2)),
                    p_bool("includeDesignations", rng.gen_bool(70, 100)),
                ];
                if rng.gen_bool(50, 100) {
                    ps.push(p_str("filter", *pick(rng, &["Concept", "Leaf", "Root"])));
                }
                if rng.gen_bool(50, 100) {
                    ps.push(p_code("displayLanguage", *pick(rng, &["de", "fr", "en"])));
                }
                cases.push(post_xml_case(
                    next_id(),
                    "op-expand-params-inline-vs",
                    rel,
                    "/ValueSet/$expand",
                    &params(ps),
                    ct,
                    accept,
                ));
            }

            // 1: $expand with raw <ValueSet> XML body (not wrapped in <Parameters>)
            1 => {
                let vs = if rng.gen_bool(50, 100) {
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:xmlfuzz:raw-vs:{tag}"),
                        "status": "active",
                        "compose": {
                            "include": [{
                                "system": ADMIN_GENDER,
                                "concept": [
                                    {"code": "male"},
                                    {"code": "female"},
                                ]
                            }]
                        }
                    })
                } else {
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:xmlfuzz:raw-vs-ucum:{tag}"),
                        "status": "active",
                        "compose": {
                            "include": [{
                                "system": UCUM,
                                "concept": [
                                    {"code": "mg/dL", "display": "milligram per deciliter"},
                                    {"code": "mm[Hg]", "display": "millimeter of mercury"},
                                ]
                            }]
                        }
                    })
                };
                cases.push(post_xml_case(
                    next_id(),
                    "op-expand-raw-vs-body",
                    rel,
                    "/ValueSet/$expand",
                    &vs,
                    ct,
                    accept,
                ));
            }

            // 2: $expand with nested tx-resource <CodeSystem> + supplement <CodeSystem>
            2 => {
                let (mut cs, flat_meta) = synth_inline_cs(rng, &tag);
                let cs_url = cs["url"].as_str().unwrap_or("urn:xmlfuzz:cs").to_string();
                let payload = if rel.eq_ignore_ascii_case("r3") {
                    // STU3 CodeSystem has neither `supplements` nor `concept.property.valueDecimal`;
                    // sanitize the shared inline CS for R3 and use two tx-resource CodeSystems.
                    sanitize_cs_for_r3_xml(&mut cs);
                    let (cs2, cs2_url, _) = make_xml_inline_cs(rng, rel, &format!("{tag}-b"));
                    let vs = json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:xmlfuzz:vs-multi-cs:{tag}"),
                        "status": "active",
                        "compose": {"include": [{"system": cs_url}, {"system": cs2_url}]},
                    });
                    params(vec![
                        p_res("valueSet", vs),
                        p_res("tx-resource", cs),
                        p_res("tx-resource", cs2),
                        p_bool("includeDesignations", true),
                        p_code("displayLanguage", *pick(rng, &["es", "de", "en"])),
                        p_int("count", 10),
                    ])
                } else {
                    let supp = synth_supplement(rng, &cs, &flat_meta, &tag);
                    let supp_url = supp["url"]
                        .as_str()
                        .unwrap_or("urn:xmlfuzz:supp")
                        .to_string();
                    let vs = json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:xmlfuzz:vs-supp:{tag}"),
                        "status": "active",
                        "extension": [{"url": EXT_VS_SUPP, "valueCanonical": supp_url}],
                        "compose": {"include": [{"system": cs_url}]},
                    });
                    params(vec![
                        p_res("valueSet", vs),
                        p_res("tx-resource", cs),
                        p_res("tx-resource", supp),
                        p_bool("includeDesignations", true),
                        p_code("displayLanguage", *pick(rng, &["es", "de", "en"])),
                        p_int("count", 10),
                    ])
                };
                cases.push(post_xml_case(
                    next_id(),
                    "op-expand-tx-resource-supplement",
                    rel,
                    "/ValueSet/$expand",
                    &payload,
                    ct,
                    accept,
                ));
            }

            // 3: $expand corpus SNOMED/LOINC/UCUM/BCP-47 via XML <Parameters>
            3 => {
                let (subkind, payload) = match rng.gen_range(4) {
                    0 if pick_edition(corpus, rng, SCT).is_some() => {
                        let ed = pick_edition(corpus, rng, SCT).unwrap();
                        let (code, _) = if !ed.active_codes.is_empty() {
                            pick(rng, &ed.active_codes).clone()
                        } else {
                            ("73211009".to_string(), String::new())
                        };
                        let vs = json!({
                            "resourceType": "ValueSet",
                            "url": format!("urn:xmlfuzz:vs-sct:{tag}"),
                            "status": "active",
                            "compose": {"include": [{"system": SCT, "concept": [{"code": code}]}]},
                        });
                        (
                            "op-expand-corpus-snomed",
                            params(vec![
                                p_res("valueSet", vs),
                                p_bool("includeDesignations", rng.gen_bool(1, 2)),
                                p_int("count", 5),
                            ]),
                        )
                    }
                    1 if pick_edition(corpus, rng, LOINC).is_some() => {
                        let ed = pick_edition(corpus, rng, LOINC).unwrap();
                        let (code, _) = if !ed.active_codes.is_empty() {
                            pick(rng, &ed.active_codes).clone()
                        } else {
                            ("2339-0".to_string(), String::new())
                        };
                        let vs = json!({
                            "resourceType": "ValueSet",
                            "url": format!("urn:xmlfuzz:vs-loinc:{tag}"),
                            "status": "active",
                            "compose": {"include": [{"system": LOINC, "concept": [{"code": code}]}]},
                        });
                        (
                            "op-expand-corpus-loinc",
                            params(vec![p_res("valueSet", vs), p_int("count", 5)]),
                        )
                    }
                    2 => {
                        let vs = json!({
                            "resourceType": "ValueSet",
                            "url": format!("urn:xmlfuzz:vs-ucum:{tag}"),
                            "status": "active",
                            "compose": {
                                "include": [{
                                    "system": UCUM,
                                    "concept": [
                                        {"code": "mg/dL"},
                                        {"code": "kg/m2"},
                                        {"code": "mL/min"},
                                    ]
                                }]
                            }
                        });
                        (
                            "op-expand-ucum",
                            params(vec![p_res("valueSet", vs), p_int("count", 5)]),
                        )
                    }
                    _ => {
                        let vs = json!({
                            "resourceType": "ValueSet",
                            "url": format!("urn:xmlfuzz:vs-bcp47:{tag}"),
                            "status": "active",
                            "compose": {
                                "include": [{
                                    "system": BCP47,
                                    "concept": [
                                        {"code": "en"},
                                        {"code": "de-DE"},
                                        {"code": "fr-CA"},
                                    ]
                                }]
                            }
                        });
                        (
                            "op-expand-bcp47",
                            params(vec![p_res("valueSet", vs), p_int("count", 5)]),
                        )
                    }
                };
                cases.push(post_xml_case(
                    next_id(),
                    subkind,
                    rel,
                    "/ValueSet/$expand",
                    &payload,
                    ct,
                    accept,
                ));
            }

            // 4: CodeSystem/$validate-code with valid, wrong-display, unknown, inactive, abstract
            4 => {
                let (cs, cs_url, codes) = make_xml_inline_cs(rng, rel, &tag);
                let variant = rng.gen_range(5);
                let (subkind, mut ps) = match variant {
                    0 => {
                        let (c, d) = &codes[0];
                        (
                            "op-validate-cs-valid-display",
                            vec![
                                p_uri("url", &cs_url),
                                p_code("code", c),
                                p_str("display", d),
                            ],
                        )
                    }
                    1 => {
                        let (c, _) = &codes[1];
                        (
                            "op-validate-cs-wrong-display",
                            vec![
                                p_uri("url", &cs_url),
                                p_code("code", c),
                                p_str("display", format!("Wrong Display {}", rand_token(rng))),
                            ],
                        )
                    }
                    2 => (
                        "op-validate-cs-unknown-code",
                        vec![
                            p_uri("url", &cs_url),
                            p_code("code", format!("NO_SUCH_{}", rand_token(rng))),
                        ],
                    ),
                    3 => (
                        "op-validate-cs-inactive",
                        vec![
                            p_uri("url", &cs_url),
                            p_code("code", "INACT"),
                            p_bool("activeOnly", rng.gen_bool(1, 2)),
                        ],
                    ),
                    _ => (
                        "op-validate-cs-abstract",
                        vec![
                            p_uri("url", &cs_url),
                            p_code("code", "ABS"),
                            p_bool("abstract", false),
                        ],
                    ),
                };
                ps.push(p_res("tx-resource", cs));
                cases.push(post_xml_case(
                    next_id(),
                    subkind,
                    rel,
                    "/CodeSystem/$validate-code",
                    &params(ps),
                    ct,
                    accept,
                ));
            }

            // 5: ValueSet/$validate-code with <valueCoding> and <valueCodeableConcept>
            5 => {
                let (cs, cs_url, codes) = make_xml_inline_cs(rng, rel, &tag);
                let vs = json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:xmlfuzz:vs-vc:{tag}"),
                    "status": "active",
                    "compose": {"include": [{"system": cs_url}]},
                });
                let use_cc = rng.gen_bool(1, 2);
                let (c, d) = pick(rng, &codes);
                let (subkind, mut ps) = if use_cc {
                    (
                        "op-validate-vs-codeable-concept",
                        vec![
                            p_res("valueSet", vs),
                            p_cc(
                                "codeableConcept",
                                json!({
                                    "coding": [
                                        {"system": cs_url, "code": c, "display": d},
                                        {"system": ADMIN_GENDER, "code": "male"},
                                    ],
                                    "text": format!("CC text {}", rand_token(rng)),
                                }),
                            ),
                        ],
                    )
                } else {
                    let wrong_disp = rng.gen_bool(35, 100);
                    let disp = if wrong_disp {
                        format!("BadDisp {}", rand_token(rng))
                    } else {
                        d.clone()
                    };
                    (
                        "op-validate-vs-coding",
                        vec![
                            p_res("valueSet", vs),
                            p_coding(
                                "coding",
                                json!({"system": cs_url, "code": c, "display": disp}),
                            ),
                        ],
                    )
                };
                ps.push(p_res("tx-resource", cs));
                if rng.gen_bool(40, 100) {
                    ps.push(p_bool("activeOnly", true));
                }
                cases.push(post_xml_case(
                    next_id(),
                    subkind,
                    rel,
                    "/ValueSet/$validate-code",
                    &params(ps),
                    ct,
                    accept,
                ));
            }

            // 6: CodeSystem/$lookup (system/code, coding, property, displayLanguage, corpus editions)
            6 => {
                let use_coding = rng.gen_bool(45, 100);
                let chosen_sys = *pick(rng, &[SCT, LOINC]);
                let (sys, ver, code) = if rng.gen_bool(45, 100)
                    && let Some(ed) = pick_edition(corpus, rng, chosen_sys)
                    && !ed.active_codes.is_empty()
                {
                    let (c, _) = pick(rng, &ed.active_codes);
                    (ed.system.clone(), ed.version.clone(), c.clone())
                } else if rng.gen_bool(50, 100) {
                    (
                        UCUM.to_string(),
                        None,
                        (*pick(rng, &["mg/dL", "mm[Hg]", "kg/m2"])).to_string(),
                    )
                } else {
                    (
                        ADMIN_GENDER.to_string(),
                        None,
                        (*pick(rng, &["male", "female", "other", "unknown"])).to_string(),
                    )
                };

                let mut ps = Vec::new();
                if use_coding {
                    let mut coding = json!({"system": sys, "code": code});
                    if let Some(v) = &ver {
                        coding["version"] = json!(v);
                    }
                    ps.push(p_coding("coding", coding));
                } else {
                    ps.push(p_uri("system", &sys));
                    ps.push(p_code("code", &code));
                    if let Some(v) = &ver {
                        ps.push(p_str("version", v));
                    }
                }
                if rng.gen_bool(60, 100) {
                    ps.push(p_code(
                        "property",
                        *pick(rng, &["display", "designation", "*"]),
                    ));
                }
                if rng.gen_bool(45, 100) {
                    ps.push(p_code("displayLanguage", *pick(rng, &["en", "de", "fr"])));
                }
                cases.push(post_xml_case(
                    next_id(),
                    if use_coding {
                        "op-lookup-coding"
                    } else {
                        "op-lookup-system-code"
                    },
                    rel,
                    "/CodeSystem/$lookup",
                    &params(ps),
                    ct,
                    accept,
                ));
            }

            // 7: ConceptMap/$translate (R4 vs R5 schema)
            7 => {
                let src_sys = format!("urn:xmlfuzz:tr-src:{tag}");
                let tgt_sys = format!("urn:xmlfuzz:tr-tgt:{tag}");
                let cm_url = format!("urn:xmlfuzz:cm:{tag}");
                let cs_src = json!({
                    "resourceType": "CodeSystem",
                    "url": src_sys,
                    "version": "1.0",
                    "status": "active",
                    "content": "complete",
                    "concept": [
                        {"code": "S1", "display": "Source One"},
                        {"code": "S2", "display": "Source Two"},
                    ]
                });
                let cs_tgt = json!({
                    "resourceType": "CodeSystem",
                    "url": tgt_sys,
                    "version": "1.0",
                    "status": "active",
                    "content": "complete",
                    "concept": [
                        {"code": "T1", "display": "Target One"},
                        {"code": "T2", "display": "Target Two"},
                    ]
                });
                let src_code = *pick(rng, &["S1", "S2"]);
                let (cm, ps) = if is_r5 {
                    let cm_r5 = json!({
                        "resourceType": "ConceptMap",
                        "url": cm_url,
                        "version": "1.0",
                        "status": "active",
                        "sourceScopeUri": format!("urn:xmlfuzz:vs-src:{tag}"),
                        "targetScopeUri": format!("urn:xmlfuzz:vs-tgt:{tag}"),
                        "additionalAttribute": [
                            {"code": "ctx", "uri": "urn:xmlfuzz:attr:ctx", "type": "code"}
                        ],
                        "group": [{
                            "source": src_sys,
                            "target": tgt_sys,
                            "element": [
                                {
                                    "code": "S1",
                                    "target": [{
                                        "code": "T1",
                                        "relationship": "equivalent",
                                        "dependsOn": [{"attribute": "ctx", "valueCode": "inpatient"}]
                                    }]
                                },
                                {
                                    "code": "S2",
                                    "target": [{"code": "T2", "relationship": "narrower"}]
                                }
                            ]
                        }]
                    });
                    let mut p = vec![
                        p_uri("url", &cm_url),
                        p_uri("sourceSystem", &src_sys),
                        p_code("sourceCode", src_code),
                    ];
                    if src_code == "S1" {
                        p.push(json!({
                            "name": "dependency",
                            "part": [
                                {"name": "attribute", "valueUri": "urn:xmlfuzz:attr:ctx"},
                                {"name": "value", "valueCode": "inpatient"}
                            ]
                        }));
                    }
                    p.push(p_res("tx-resource", cm_r5.clone()));
                    p.push(p_res("tx-resource", cs_src));
                    p.push(p_res("tx-resource", cs_tgt));
                    (cm_r5, p)
                } else {
                    let is_r3 = rel.eq_ignore_ascii_case("r3");
                    let dep_entry = if is_r3 {
                        json!({
                            "property": "urn:xmlfuzz:dep:ctx",
                            "system": ADMIN_GENDER,
                            "code": "male"
                        })
                    } else {
                        json!({
                            "property": "urn:xmlfuzz:dep:ctx",
                            "system": ADMIN_GENDER,
                            "value": "male"
                        })
                    };
                    let cm_r4 = json!({
                        "resourceType": "ConceptMap",
                        "url": cm_url,
                        "version": "1.0",
                        "status": "active",
                        "sourceUri": format!("urn:xmlfuzz:vs-src:{tag}"),
                        "targetUri": format!("urn:xmlfuzz:vs-tgt:{tag}"),
                        "group": [{
                            "source": src_sys,
                            "target": tgt_sys,
                            "element": [
                                {
                                    "code": "S1",
                                    "target": [{
                                        "code": "T1",
                                        "equivalence": "equivalent",
                                        "dependsOn": [dep_entry]
                                    }]
                                },
                                {
                                    "code": "S2",
                                    "target": [{"code": "T2", "equivalence": "wider"}]
                                }
                            ]
                        }]
                    });
                    let mut p = vec![
                        p_uri("url", &cm_url),
                        p_uri("system", &src_sys),
                        p_code("code", src_code),
                    ];
                    if src_code == "S1" {
                        p.push(json!({
                            "name": "dependency",
                            "part": [
                                {"name": "element", "valueUri": "urn:xmlfuzz:dep:ctx"},
                                {"name": "concept", "valueCodeableConcept": {
                                    "coding": [{"system": ADMIN_GENDER, "code": "male"}]
                                }}
                            ]
                        }));
                    }
                    p.push(p_res("tx-resource", cm_r4.clone()));
                    p.push(p_res("tx-resource", cs_src));
                    p.push(p_res("tx-resource", cs_tgt));
                    (cm_r4, p)
                };
                let _ = cm;
                cases.push(post_xml_case(
                    next_id(),
                    if is_r5 {
                        "op-translate-r5-xml"
                    } else {
                        "op-translate-r4-xml"
                    },
                    rel,
                    "/ConceptMap/$translate",
                    &params(ps),
                    ct,
                    accept,
                ));
            }

            // 8: CodeSystem/$subsumes with codeA/codeB
            8 => {
                let (cs, cs_url, _) = make_xml_inline_cs(rng, rel, &tag);
                let (a, b) = *pick(
                    rng,
                    &[
                        ("ROOT", "CHILD"),
                        ("CHILD", "ROOT"),
                        ("ROOT", "LEAF"),
                        ("CHILD", "CHILD"),
                        ("LEAF", "ABS"),
                    ],
                );
                let payload = params(vec![
                    p_uri("system", &cs_url),
                    p_code("codeA", a),
                    p_code("codeB", b),
                    p_res("tx-resource", cs),
                ]);
                cases.push(post_xml_case(
                    next_id(),
                    "op-subsumes-codes",
                    rel,
                    "/CodeSystem/$subsumes",
                    &payload,
                    ct,
                    accept,
                ));
            }

            // 9: CodeSystem/$subsumes with codingA/codingB
            9 => {
                let (sys, a, b, extra_cs) = if rng.gen_bool(45, 100)
                    && let Some(ed) = pick_edition(corpus, rng, SCT)
                    && !ed.parent_child.is_empty()
                {
                    let (p, c) = pick(rng, &ed.parent_child);
                    (SCT.to_string(), p.clone(), c.clone(), None)
                } else {
                    let (cs, cs_url, _) = make_xml_inline_cs(rng, rel, &tag);
                    let (x, y) = *pick(rng, &[("ROOT", "LEAF"), ("LEAF", "ROOT")]);
                    (cs_url, x.to_string(), y.to_string(), Some(cs))
                };
                let mut ps = vec![
                    p_coding("codingA", json!({"system": sys, "code": a})),
                    p_coding("codingB", json!({"system": sys, "code": b})),
                ];
                if let Some(cs) = extra_cs {
                    ps.push(p_res("tx-resource", cs));
                }
                cases.push(post_xml_case(
                    next_id(),
                    "op-subsumes-codings",
                    rel,
                    "/CodeSystem/$subsumes",
                    &params(ps),
                    ct,
                    accept,
                ));
            }

            // 10: ValueSet/$batch-validate-code with nested <Parameters> inside <resource>
            10 => {
                let (cs, cs_url, codes) = make_xml_inline_cs(rng, rel, &tag);
                let vs_url = format!("urn:xmlfuzz:vs-batch:{tag}");
                let vs = json!({
                    "resourceType": "ValueSet",
                    "url": vs_url,
                    "status": "active",
                    "compose": {"include": [{"system": cs_url}]},
                });
                let (c1, d1) = &codes[0];
                let (c2, _) = &codes[1];
                let sub1 = params(vec![
                    p_uri("url", &vs_url),
                    p_uri("system", &cs_url),
                    p_code("code", c1),
                    p_str("display", d1),
                ]);
                let sub2 = params(vec![
                    p_uri("url", &vs_url),
                    p_coding(
                        "coding",
                        json!({"system": cs_url, "code": c2, "display": "WrongDisplay"}),
                    ),
                ]);
                let sub3 = params(vec![
                    p_uri("url", &vs_url),
                    p_uri("system", &cs_url),
                    p_code("code", "UNKNOWN_BATCH_CODE"),
                ]);
                let payload = params(vec![
                    p_res("validation", sub1),
                    p_res("validation", sub2),
                    p_res("validation", sub3),
                    p_res("tx-resource", vs),
                    p_res("tx-resource", cs),
                ]);
                cases.push(post_xml_case(
                    next_id(),
                    "op-batch-validate-code-nested-params",
                    rel,
                    "/ValueSet/$batch-validate-code",
                    &payload,
                    ct,
                    accept,
                ));
            }

            // 11: ValueSet/$compare with two inline <ValueSet>s
            11 => {
                let (cs, cs_url, _) = make_xml_inline_cs(rng, rel, &tag);
                let vs_left = json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:xmlfuzz:vs-cmp-l:{tag}"),
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": cs_url,
                            "concept": [{"code": "ROOT"}, {"code": "CHILD"}]
                        }]
                    }
                });
                let vs_right = json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:xmlfuzz:vs-cmp-r:{tag}"),
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": cs_url,
                            "concept": [{"code": "CHILD"}, {"code": "LEAF"}]
                        }]
                    }
                });
                let payload = params(vec![
                    p_res("left", vs_left),
                    p_res("right", vs_right),
                    p_res("tx-resource", cs),
                ]);
                cases.push(post_xml_case(
                    next_id(),
                    "op-compare-two-inline-vs",
                    rel,
                    "/ValueSet/$compare",
                    &payload,
                    ct,
                    accept,
                ));
            }

            // 12: POST /CodeSystem/_search & /ValueSet/_search with XML <Parameters> body
            12 => {
                let is_cs = rng.gen_bool(1, 2);
                let path = if is_cs {
                    "/CodeSystem/_search"
                } else {
                    "/ValueSet/_search"
                };
                let count = gen_inclusive(rng, 1, 4) as i64;
                let mut ps = vec![p_str("_count", count.to_string())];
                if rng.gen_bool(50, 100) {
                    ps.push(p_str(
                        "url",
                        if is_cs { ADMIN_GENDER } else { ADMIN_GENDER_VS },
                    ));
                }
                cases.push(post_xml_case(
                    next_id(),
                    if is_cs {
                        "op-search-post-xml-cs"
                    } else {
                        "op-search-post-xml-vs"
                    },
                    rel,
                    path,
                    &params(ps),
                    ct,
                    accept,
                ));
            }

            // 13: POST /CodeSystem/_search & /ValueSet/_search with form body _format=application/fhir+xml
            _ => {
                let is_cs = rng.gen_bool(1, 2);
                let path = if is_cs {
                    "/CodeSystem/_search"
                } else {
                    "/ValueSet/_search"
                };
                let count = gen_inclusive(rng, 1, 4).to_string();
                let mut pairs = vec![
                    ("_format", "application/fhir+xml"),
                    ("_count", count.as_str()),
                ];
                if rng.gen_bool(50, 100) {
                    pairs.push(("status", "active"));
                }
                let body = form_encode(pairs);
                cases.push(
                    case_raw(
                        next_id(),
                        FAM,
                        if is_cs {
                            "op-search-post-form-xml-cs"
                        } else {
                            "op-search-post-form-xml-vs"
                        },
                        rel,
                        "POST",
                        path,
                        body,
                    )
                    .with_header("Content-Type", "application/x-www-form-urlencoded")
                    .with_header("Accept", HEADER_OMIT_SENTINEL),
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Surface C: Rich FHIR XML Wire Constructs (10 * scale / release)
// ---------------------------------------------------------------------------

fn gen_surface_c_rich_xml_constructs(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    let total = 10 * scale;
    let schedule = shuffled_schedule(rng, 10, total);

    for (idx, kind) in schedule.into_iter().enumerate() {
        let ct = pick_post_ct(rng);
        let accept = pick_post_accept(rng, 85);
        let tag = format!("rich-{rel}-{idx}-{}", rand_token(rng));

        match kind {
            // 0: _primitive extensions WITH value AND WITHOUT value (extension-only primitive)
            0 => {
                let cs_url = format!("urn:xmlfuzz:primext:{tag}");
                let cs = json!({
                    "resourceType": "CodeSystem",
                    "id": format!("prim-{tag}"),
                    "url": cs_url,
                    "version": "1.0",
                    "_title": {
                        "id": "title-ext-only",
                        "extension": [{
                            "url": "http://hl7.org/fhir/StructureDefinition/translation",
                            "valueString": format!("Nur Erweiterung {}", rand_token(rng))
                        }]
                    },
                    "status": "active",
                    "_status": {
                        "id": "status-with-ext",
                        "extension": [{
                            "url": "http://example.org/fhir/StructureDefinition/status-note",
                            "valueString": "verified-xml"
                        }]
                    },
                    "description": format!("Primary description {}", rand_token(rng)),
                    "_description": {
                        "id": "desc-ext-id",
                        "extension": [{
                            "url": "http://example.org/fhir/StructureDefinition/reviewed",
                            "valueBoolean": true
                        }]
                    },
                    "content": "complete",
                    "concept": [{
                        "code": "P1",
                        "display": "Prim Ext Code",
                        "_display": {
                            "id": "disp-ext-1",
                            "extension": [{
                                "url": "http://hl7.org/fhir/StructureDefinition/translation",
                                "valueString": "Primärtext"
                            }]
                        }
                    }]
                });
                let vs = json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:xmlfuzz:vs-prim:{tag}"),
                    "status": "active",
                    "compose": {"include": [{"system": cs_url}]},
                });
                let payload = params(vec![p_res("valueSet", vs), p_res("tx-resource", cs)]);
                cases.push(post_xml_case(
                    next_id(),
                    "rich-primitive-extensions",
                    rel,
                    "/ValueSet/$expand",
                    &payload,
                    ct,
                    accept,
                ));
            }

            // 1: Null-aligned primitive arrays (`meta.profile` + `_profile` with null slots)
            1 => {
                let cs_url = format!("urn:xmlfuzz:nullarr:{tag}");
                let cs = json!({
                    "resourceType": "CodeSystem",
                    "id": format!("nullarr-{tag}"),
                    "meta": {
                        "profile": [
                            "http://example.org/StructureDefinition/prof-1",
                            null,
                            "http://example.org/StructureDefinition/prof-3",
                        ],
                        "_profile": [
                            null,
                            {
                                "id": "null-slot-ext",
                                "extension": [{
                                    "url": "http://hl7.org/fhir/StructureDefinition/data-absent-reason",
                                    "valueCode": "unknown"
                                }]
                            },
                            {"id": "prof-3-id"}
                        ]
                    },
                    "url": cs_url,
                    "status": "active",
                    "content": "complete",
                    "concept": [
                        {"code": "N1", "display": format!("Null Array Item {}", rand_token(rng))}
                    ]
                });
                let vs = json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:xmlfuzz:vs-nullarr:{tag}"),
                    "status": "active",
                    "compose": {"include": [{"system": cs_url}]},
                });
                let payload = params(vec![p_res("valueSet", vs), p_res("tx-resource", cs)]);
                cases.push(post_xml_case(
                    next_id(),
                    "rich-null-aligned-primitive-arrays",
                    rel,
                    "/ValueSet/$expand",
                    &payload,
                    ct,
                    accept,
                ));
            }

            // 2: XHTML `text.div` narrative inside CodeSystem & ValueSet
            2 => {
                let cs_url = format!("urn:xmlfuzz:xhtml:{tag}");
                let tok = rand_token(rng);
                let cs_div = format!(
                    "<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>XML narrative for <b>{tok}</b> &amp; friends</p><ul><li>Item &lt;1&gt;</li><li>日本語</li></ul></div>"
                );
                let vs_div = format!(
                    "<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>ValueSet narrative {tok}</p></div>"
                );
                let cs = json!({
                    "resourceType": "CodeSystem",
                    "id": format!("xhtml-cs-{tag}"),
                    "text": {"status": "generated", "div": cs_div},
                    "url": cs_url,
                    "status": "active",
                    "content": "complete",
                    "concept": [{"code": "X1", "display": format!("XHTML Code {tok}")}],
                });
                let vs = json!({
                    "resourceType": "ValueSet",
                    "id": format!("xhtml-vs-{tag}"),
                    "text": {"status": "generated", "div": vs_div},
                    "url": format!("urn:xmlfuzz:vs-xhtml:{tag}"),
                    "status": "active",
                    "compose": {"include": [{"system": cs_url}]},
                });
                let payload = params(vec![p_res("valueSet", vs), p_res("tx-resource", cs)]);
                cases.push(post_xml_case(
                    next_id(),
                    "rich-xhtml-narrative-div",
                    rel,
                    "/ValueSet/$expand",
                    &payload,
                    ct,
                    accept,
                ));
            }

            // 3: `<contained>` CodeSystem inside `<ValueSet>` sent to `$expand`
            3 => {
                let contained_id = format!("cs-inner-{}", rand_token(rng));
                let cs_url = format!("urn:xmlfuzz:contained-cs:{tag}");
                let vs = json!({
                    "resourceType": "ValueSet",
                    "id": format!("vs-contained-{tag}"),
                    "contained": [{
                        "resourceType": "CodeSystem",
                        "id": contained_id,
                        "url": cs_url,
                        "status": "active",
                        "content": "complete",
                        "concept": [
                            {"code": "CT1", "display": "Contained One"},
                            {"code": "CT2", "display": "Contained Two"},
                        ]
                    }],
                    "url": format!("urn:xmlfuzz:vs-contained:{tag}"),
                    "status": "active",
                    "compose": {"include": [{"system": cs_url}]},
                });
                let payload = if rng.gen_bool(1, 2) {
                    params(vec![p_res("valueSet", vs)])
                } else {
                    vs
                };
                cases.push(post_xml_case(
                    next_id(),
                    "rich-contained-resource",
                    rel,
                    "/ValueSet/$expand",
                    &payload,
                    ct,
                    accept,
                ));
            }

            // 4: Choice types across Parameters and CodeSystem.concept.property
            4 => {
                let cs_url = format!("urn:xmlfuzz:choice:{tag}");
                let tok = rand_token(rng);
                let is_r3 = rel.eq_ignore_ascii_case("r3");
                let (dec_prop_type, dec_prop_val) = if is_r3 {
                    // STU3 CodeSystem.concept.property.value[x] omits valueDecimal (added in R4).
                    ("string", json!({"code": "pDec", "valueString": "3.25"}))
                } else {
                    ("decimal", json!({"code": "pDec", "valueDecimal": 3.25}))
                };
                let cs = json!({
                    "resourceType": "CodeSystem",
                    "url": cs_url,
                    "version": "1.0",
                    "status": "active",
                    "content": "complete",
                    "property": [
                        {"code": "pBool", "uri": "urn:xmlfuzz:p:bool", "type": "boolean"},
                        {"code": "pInt", "uri": "urn:xmlfuzz:p:int", "type": "integer"},
                        {"code": "pDec", "uri": "urn:xmlfuzz:p:dec", "type": dec_prop_type},
                        {"code": "pCode", "uri": "urn:xmlfuzz:p:code", "type": "code"},
                        {"code": "pStr", "uri": "urn:xmlfuzz:p:str", "type": "string"},
                        {"code": "pDt", "uri": "urn:xmlfuzz:p:dt", "type": "dateTime"},
                    ],
                    "concept": [{
                        "code": "CHOICE1",
                        "display": format!("Choice Concept {tok}"),
                        "property": [
                            {"code": "pBool", "valueBoolean": rng.gen_bool(1, 2)},
                            {"code": "pInt", "valueInteger": gen_inclusive(rng, 1, 99) as i64},
                            dec_prop_val,
                            {"code": "pCode", "valueCode": "alpha"},
                            {"code": "pStr", "valueString": format!("str-{tok}")},
                            {"code": "pDt", "valueDateTime": "2026-12-06T10:20:30Z"},
                        ]
                    }]
                });
                let vs_url = format!("urn:xmlfuzz:vs-choice:{tag}");
                let vs = json!({
                    "resourceType": "ValueSet",
                    "url": vs_url,
                    "status": "active",
                    "compose": {"include": [{"system": cs_url}]},
                });
                let payload = params(vec![
                    p_res("valueSet", vs),
                    p_res("tx-resource", cs),
                    p_bool("activeOnly", false),
                    p_int("count", 10),
                    p_code("displayLanguage", "en"),
                    p_str("filter", "Choice"),
                    pick_canonical_param(rel, "system-version", format!("{cs_url}|1.0")),
                    json!({"name": "date", "valueDateTime": "2026-12-06T00:00:00Z"}),
                    p_code("property", "*"),
                ]);
                cases.push(post_xml_case(
                    next_id(),
                    "rich-choice-types-all",
                    rel,
                    "/ValueSet/$expand",
                    &payload,
                    ct,
                    accept,
                ));
            }

            // 5: XML escaping (`&`, `<`, `>`, `"`, `'`) & Unicode / non-ASCII
            5 => {
                let cs_url = format!("urn:xmlfuzz:esc:{tag}");
                let disp1 = pick_xml_escape_text(rng);
                let disp2 = pick_xml_escape_text(rng);
                let cs = json!({
                    "resourceType": "CodeSystem",
                    "url": cs_url,
                    "status": "active",
                    "content": "complete",
                    "concept": [
                        {
                            "code": "ESC1",
                            "display": disp1,
                            "definition": format!("Def: {disp2}"),
                            "designation": [
                                {"language": "ja", "value": "日本語 & <テスト> \"値\" '1'"},
                                {"language": "ar", "value": "السكري & اختبار"},
                            ]
                        },
                        {
                            "code": "ESC2",
                            "display": disp2,
                        }
                    ]
                });
                let vs = json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:xmlfuzz:vs-esc:{tag}"),
                    "status": "active",
                    "compose": {"include": [{"system": cs_url}]},
                });
                let payload = if rng.gen_bool(1, 2) {
                    params(vec![
                        p_res("valueSet", vs),
                        p_res("tx-resource", cs),
                        p_bool("includeDesignations", true),
                        p_bool("includeDefinition", true),
                    ])
                } else {
                    params(vec![
                        p_uri("url", &cs_url),
                        p_code("code", "ESC1"),
                        p_str("display", disp1),
                        p_res("tx-resource", cs),
                    ])
                };
                let path = if payload["parameter"][0]["name"] == "valueSet" {
                    "/ValueSet/$expand"
                } else {
                    "/CodeSystem/$validate-code"
                };
                cases.push(post_xml_case(
                    next_id(),
                    "rich-xml-escaping-unicode",
                    rel,
                    path,
                    &payload,
                    ct,
                    accept,
                ));
            }

            // 6: GET /metadata in XML
            6 => {
                cases.push(
                    FuzzCase::get(next_id(), FAM, "rich-get-metadata-xml", rel, "/metadata")
                        .with_header("Accept", *pick(rng, XML_ACCEPT_HEADERS)),
                );
            }

            // 7: GET /metadata?mode=terminology in XML
            7 => {
                cases.push(
                    FuzzCase::get(
                        next_id(),
                        FAM,
                        "rich-get-metadata-terminology-xml",
                        rel,
                        "/metadata?mode=terminology",
                    )
                    .with_header("Accept", *pick(rng, XML_ACCEPT_HEADERS)),
                );
            }

            // 8: GET /CodeSystem/{id} in XML
            8 => {
                let id = corpus
                    .packages
                    .get(rel)
                    .and_then(|p| rng.choose(&p.code_systems))
                    .and_then(|cs| cs.get("id").and_then(Value::as_str))
                    .unwrap_or_else(|| *pick(rng, &["x-ucum", "x-languages", "x-countries"]));
                let path = if rng.gen_bool(1, 2) {
                    format!("/CodeSystem/{id}")
                } else {
                    format!("/CodeSystem/{id}?_format=xml")
                };
                let mut c = FuzzCase::get(next_id(), FAM, "rich-get-cs-read-xml", rel, path);
                c = c.with_header("Accept", *pick(rng, XML_ACCEPT_HEADERS));
                cases.push(c);
            }

            // 9: GET /ValueSet?... search in XML
            _ => {
                let count = gen_inclusive(rng, 1, 5).to_string();
                let path = match rng.gen_range(3) {
                    0 => qs("/ValueSet", [("url", ADMIN_GENDER_VS)]),
                    1 => qs(
                        "/ValueSet",
                        [("_count", count.as_str()), ("status", "active")],
                    ),
                    _ => qs(
                        "/ValueSet",
                        [
                            ("_count", count.as_str()),
                            ("_format", "application/fhir+xml"),
                        ],
                    ),
                };
                cases.push(
                    FuzzCase::get(next_id(), FAM, "rich-get-vs-search-xml", rel, path)
                        .with_header("Accept", *pick(rng, XML_ACCEPT_HEADERS)),
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Surface D: Adversarial & Malformed XML (10 * scale / release)
// ---------------------------------------------------------------------------

fn gen_surface_d_adversarial_xml(
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    let total = 10 * scale;
    let schedule = shuffled_schedule(rng, 10, total);

    for kind in schedule {
        let ct = pick_post_ct(rng);
        let accept = pick_post_accept(rng, 75);
        let tok = rand_token(rng);
        let op_path = *pick(
            rng,
            &[
                "/ValueSet/$expand",
                "/CodeSystem/$validate-code",
                "/ValueSet/$validate-code",
                "/CodeSystem/$lookup",
            ],
        );

        let case = match kind {
            // 0: Unclosed XML tag
            0 => {
                let body = format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
                     <Parameters xmlns=\"http://hl7.org/fhir\">\
                     <parameter><name value=\"url\"/><valueUri value=\"urn:xmlfuzz:unclosed:{tok}\"/>"
                );
                case_raw(
                    next_id(),
                    FAM,
                    "adv-xml-unclosed-tag",
                    rel,
                    "POST",
                    op_path,
                    body,
                )
                .with_header("Content-Type", ct)
                .with_header("Accept", accept)
            }

            // 1: Mismatched tags / broken syntax
            1 => {
                let body = *pick(
                    rng,
                    &[
                        "<Parameters xmlns=\"http://hl7.org/fhir\"><parameter><name value=\"a\"/></wrong></Parameters>",
                        "<Parameters xmlns=\"http://hl7.org/fhir\"><parameter name=\"missing-quote></Parameters>",
                        "<<<not-valid-xml>>>",
                    ],
                );
                case_raw(
                    next_id(),
                    FAM,
                    "adv-xml-broken-syntax",
                    rel,
                    "POST",
                    op_path,
                    format!("{body}<!--{tok}-->"),
                )
                .with_header("Content-Type", ct)
                .with_header("Accept", accept)
            }

            // 2: DTD / DOCTYPE XXE injection
            2 => {
                let body = format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
                     <!DOCTYPE foo [<!ENTITY xxe \"bad-{tok}\">]>\
                     <Parameters xmlns=\"http://hl7.org/fhir\">\
                     <parameter><name value=\"url\"/><valueUri value=\"&xxe;\"/></parameter>\
                     </Parameters>"
                );
                case_raw(
                    next_id(),
                    FAM,
                    "adv-xml-doctype-dtd",
                    rel,
                    "POST",
                    op_path,
                    body,
                )
                .with_header("Content-Type", ct)
                .with_header("Accept", accept)
            }

            // 3: Wrong root namespace or missing namespace
            3 => {
                let body = if rng.gen_bool(60, 100) {
                    format!(
                        "<Parameters xmlns=\"http://example.org/wrong\">\
                         <parameter><name value=\"url\"/><valueUri value=\"urn:xmlfuzz:ns:{tok}\"/></parameter>\
                         </Parameters>"
                    )
                } else {
                    format!(
                        "<Parameters>\
                         <parameter><name value=\"url\"/><valueUri value=\"urn:xmlfuzz:nons:{tok}\"/></parameter>\
                         </Parameters>"
                    )
                };
                case_raw(
                    next_id(),
                    FAM,
                    "adv-xml-wrong-namespace",
                    rel,
                    "POST",
                    op_path,
                    body,
                )
                .with_header("Content-Type", ct)
                .with_header("Accept", accept)
            }

            // 4: Stray character data inside FHIR element
            4 => {
                let body = if rng.gen_bool(1, 2) {
                    format!(
                        "<Parameters xmlns=\"http://hl7.org/fhir\">\
                         <parameter><name>stray-text-{tok}</name><valueUri value=\"{ADMIN_GENDER_VS}\"/></parameter>\
                         </Parameters>"
                    )
                } else {
                    format!(
                        "<Parameters xmlns=\"http://hl7.org/fhir\">\
                         stray-root-{tok}\
                         <parameter><name value=\"url\"/><valueUri value=\"{ADMIN_GENDER_VS}\"/></parameter>\
                         </Parameters>"
                    )
                };
                case_raw(
                    next_id(),
                    FAM,
                    "adv-xml-stray-text",
                    rel,
                    "POST",
                    op_path,
                    body,
                )
                .with_header("Content-Type", ct)
                .with_header("Accept", accept)
            }

            // 5: Invalid boolean lexical (`value="yes"`, `value="1"`, `value="TRUE"`)
            5 => {
                let bad_bool = *pick(rng, &["yes", "no", "1", "0", "TRUE", "FALSE"]);
                let body = format!(
                    "<Parameters xmlns=\"http://hl7.org/fhir\">\
                     <parameter><name value=\"url\"/><valueUri value=\"{ADMIN_GENDER_VS}\"/></parameter>\
                     <parameter><name value=\"activeOnly\"/><valueBoolean value=\"{bad_bool}\"/></parameter>\
                     </Parameters>"
                );
                case_raw(
                    next_id(),
                    FAM,
                    "adv-xml-invalid-boolean",
                    rel,
                    "POST",
                    "/ValueSet/$expand",
                    body,
                )
                .with_header("Content-Type", ct)
                .with_header("Accept", accept)
            }

            // 6: Invalid integer lexical (`value="abc"`, `value="12.5"`)
            6 => {
                let bad_int = *pick(rng, &["abc", "12.5", "NaN", "999999999999999999999"]);
                let body = format!(
                    "<Parameters xmlns=\"http://hl7.org/fhir\">\
                     <parameter><name value=\"url\"/><valueUri value=\"{ADMIN_GENDER_VS}\"/></parameter>\
                     <parameter><name value=\"count\"/><valueInteger value=\"{bad_int}\"/></parameter>\
                     </Parameters>"
                );
                case_raw(
                    next_id(),
                    FAM,
                    "adv-xml-invalid-integer",
                    rel,
                    "POST",
                    "/ValueSet/$expand",
                    body,
                )
                .with_header("Content-Type", ct)
                .with_header("Accept", accept)
            }

            // 7: Unknown / wrong resourceType (`<Patient .../>`, `<NotAFhirResource .../>`)
            7 => {
                let rt = *pick(rng, &["Patient", "Observation", "NotAFhirResource"]);
                let body = format!(
                    "<{} xmlns=\"http://hl7.org/fhir\"><id value=\"bad-{tok}\"/></{}>",
                    rt, rt
                );
                case_raw(
                    next_id(),
                    FAM,
                    "adv-xml-unknown-resource-type",
                    rel,
                    "POST",
                    op_path,
                    body,
                )
                .with_header("Content-Type", ct)
                .with_header("Accept", accept)
            }

            // 8: 404 / 422 XML OperationOutcome responses
            8 => {
                if rng.gen_bool(1, 2) {
                    FuzzCase::get(
                        next_id(),
                        FAM,
                        "adv-xml-404-outcome",
                        rel,
                        format!("/CodeSystem/xml-missing-{tok}"),
                    )
                    .with_header("Accept", *pick(rng, XML_ACCEPT_HEADERS))
                } else {
                    let payload = params(vec![p_uri(
                        "url",
                        format!("http://example.org/ValueSet/xml-does-not-exist-{tok}"),
                    )]);
                    post_xml_case(
                        next_id(),
                        "adv-xml-422-outcome",
                        rel,
                        "/ValueSet/$expand",
                        &payload,
                        ct,
                        pick(rng, XML_ACCEPT_HEADERS),
                    )
                }
            }

            // 9: 415 Unsupported Media Type (`Content-Type: text/plain`) with XML Accept
            _ => {
                let body = format!(
                    "<Parameters xmlns=\"http://hl7.org/fhir\">\
                     <parameter><name value=\"url\"/><valueUri value=\"urn:xmlfuzz:plain:{tok}\"/></parameter>\
                     </Parameters>"
                );
                case_raw(
                    next_id(),
                    FAM,
                    "adv-xml-415-text-plain",
                    rel,
                    "POST",
                    op_path,
                    body,
                )
                .with_header("Content-Type", "text/plain")
                .with_header("Accept", *pick(rng, XML_ACCEPT_HEADERS))
            }
        };
        cases.push(case);
    }
}

/// Public entry point for the seeded FHIR XML differential fuzz generator (`xml_wire_deep`).
pub fn gen_xml_wire_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let eff_scale = scale.max(1);
    let mut cases = Vec::with_capacity(50 * eff_scale);
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("xmlw-{rel}-{seq:05}")
    };

    gen_surface_a_conneg(corpus, rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_surface_b_xml_post_ops(corpus, rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_surface_c_rich_xml_constructs(corpus, rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_surface_d_adversarial_xml(rng, eff_scale, rel, &mut next_id, &mut cases);

    cases
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generators::{all_stateless_families, generate_all};
    use fhirsmith_next::xml::from_xml;
    use std::collections::HashSet;

    #[test]
    fn test_xml_wire_deep_registered_alias_and_deterministic() {
        let fams: Vec<&str> = all_stateless_families().iter().map(|s| s.family).collect();
        assert!(
            fams.contains(&FAM),
            "expected {FAM} to be registered in all_stateless_families()"
        );

        let corpus = FuzzCorpus::default();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only_full = vec![FAM.to_string()];
        let only_alias = vec![ALIAS.to_string()];

        let run1 = generate_all(&corpus, 20261206, 1, &rels, Some(&only_full));
        let run2 = generate_all(&corpus, 20261206, 1, &rels, Some(&only_full));
        let run_alias = generate_all(&corpus, 20261206, 1, &rels, Some(&only_alias));

        assert_eq!(
            run1.len(),
            100,
            "expected 100 cases at scale=1 (50 R4 + 50 R5)"
        );
        assert_eq!(
            serde_json::to_string(&run1).unwrap(),
            serde_json::to_string(&run2).unwrap(),
            "{FAM} must be 100% deterministic for a given seed"
        );
        assert_eq!(
            serde_json::to_string(&run1).unwrap(),
            serde_json::to_string(&run_alias).unwrap(),
            "alias `{ALIAS}` must select the exact same cases as `{FAM}`"
        );

        // Passing both canonical name and alias must not duplicate cases
        let both = vec![FAM.to_string(), ALIAS.to_string()];
        let run_both = generate_all(&corpus, 20261206, 1, &rels, Some(&both));
        assert_eq!(run_both.len(), run1.len());
    }

    #[test]
    fn test_xml_wire_deep_scale_monotonicity_and_unique_ids() {
        let corpus = FuzzCorpus::default();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only = vec![FAM.to_string()];

        let s1 = generate_all(&corpus, 7, 1, &rels, Some(&only));
        let s2 = generate_all(&corpus, 7, 2, &rels, Some(&only));
        let s3 = generate_all(&corpus, 7, 3, &rels, Some(&only));

        assert_eq!(s1.len(), 100);
        assert_eq!(s2.len(), 200);
        assert_eq!(s3.len(), 300);
        assert!(s1.len() < s2.len() && s2.len() < s3.len());

        let r4_s3 = s3.iter().filter(|c| c.release == "r4").count();
        let r5_s3 = s3.iter().filter(|c| c.release == "r5").count();
        assert_eq!(r4_s3, 150);
        assert_eq!(r5_s3, 150);

        let mut ids = HashSet::new();
        for c in &s3 {
            assert!(
                c.case_id.starts_with("xmlw-"),
                "expected xmlw- prefix, got {}",
                c.case_id
            );
            assert!(
                ids.insert(c.case_id.clone()),
                "duplicate case_id {}",
                c.case_id
            );
        }
    }

    #[test]
    fn test_xml_wire_deep_seed_sensitivity() {
        let corpus = FuzzCorpus::default();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only = vec![FAM.to_string()];

        let a = generate_all(&corpus, 1001, 2, &rels, Some(&only));
        let b = generate_all(&corpus, 2002, 2, &rels, Some(&only));
        assert_eq!(a.len(), b.len());

        let differing = a
            .iter()
            .zip(b.iter())
            .filter(|(x, y)| serde_json::to_string(x).unwrap() != serde_json::to_string(y).unwrap())
            .count();
        assert!(
            differing > a.len() * 3 / 4,
            "expected >75% seed sensitivity, got {differing}/{}",
            a.len()
        );
    }

    #[test]
    fn test_xml_wire_deep_non_adversarial_xml_is_valid_fhir_xml() {
        let corpus = FuzzCorpus::default();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only = vec![FAM.to_string()];

        let cases = generate_all(&corpus, 42, 3, &rels, Some(&only));
        let mut valid_xml_checked = 0usize;
        let mut adv_xml_checked = 0usize;

        for c in &cases {
            let ct = c
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                .map(|(_, v)| v.to_ascii_lowercase())
                .unwrap_or_default();
            let Some(raw) = &c.raw_body else {
                continue;
            };
            if !ct.contains("xml") {
                continue;
            }
            let release = release_from_str(&c.release);
            if c.subkind.starts_with("adv-xml-") && !c.subkind.contains("422-outcome") {
                adv_xml_checked += 1;
                // Adversarial malformed cases should fail roxmltree/from_xml or be non-tx resource types
                let parsed_ok = from_xml(raw, release).is_ok();
                if c.subkind != "adv-xml-unknown-resource-type" {
                    assert!(
                        !parsed_ok,
                        "adversarial case {} ({}) unexpectedly parsed as valid FHIR XML: {raw}",
                        c.case_id, c.subkind
                    );
                }
            } else {
                valid_xml_checked += 1;
                roxmltree::Document::parse(raw).unwrap_or_else(|e| {
                    panic!(
                        "case {} ({}) produced invalid XML: {e}\n{raw}",
                        c.case_id, c.subkind
                    )
                });
                from_xml(raw, release).unwrap_or_else(|e| {
                    panic!(
                        "case {} ({}) failed FHIR from_xml: {e}\n{raw}",
                        c.case_id, c.subkind
                    )
                });
            }
        }

        assert!(
            valid_xml_checked >= 100,
            "expected >=100 valid XML POST bodies at scale=3, got {valid_xml_checked}"
        );
        assert!(
            adv_xml_checked >= 30,
            "expected >=30 adversarial XML bodies at scale=3, got {adv_xml_checked}"
        );
    }

    #[test]
    fn test_xml_wire_deep_covers_all_required_surfaces() {
        let corpus = FuzzCorpus::default();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only = vec![FAM.to_string()];

        let cases = generate_all(&corpus, 99, 2, &rels, Some(&only));
        let subkinds: HashSet<&str> = cases.iter().map(|c| c.subkind.as_str()).collect();

        // Surface A: conneg
        assert!(
            subkinds
                .iter()
                .any(|s| s.starts_with("conneg-accept-fhir-xml-"))
        );
        assert!(subkinds.iter().any(|s| s.starts_with("conneg-q-xml-wins-")));
        assert!(
            subkinds
                .iter()
                .any(|s| s.starts_with("conneg-q-json-wins-"))
        );
        assert!(
            subkinds
                .iter()
                .any(|s| s.starts_with("conneg-q-fhir-xml-over-plain-json-"))
        );
        // Never emit text/html Accept headers (JS HTML UI vs Rust API-only server).
        assert!(
            cases.iter().all(|c| {
                c.headers
                    .get("Accept")
                    .is_none_or(|v| !v.to_ascii_lowercase().contains("text/html"))
            }),
            "xml_wire_deep should not send Accept: text/html"
        );
        assert!(
            subkinds
                .iter()
                .any(|s| s.starts_with("conneg-format-xml-overrides-json-"))
        );
        assert!(
            subkinds
                .iter()
                .any(|s| s.starts_with("conneg-format-json-overrides-xml-"))
        );

        // Surface B: XML POST operations
        assert!(subkinds.contains("op-expand-params-inline-vs"));
        assert!(subkinds.contains("op-expand-raw-vs-body"));
        assert!(subkinds.contains("op-expand-tx-resource-supplement"));
        assert!(subkinds.contains("op-translate-r4-xml"));
        assert!(subkinds.contains("op-translate-r5-xml"));
        assert!(subkinds.contains("op-subsumes-codes"));
        assert!(subkinds.contains("op-subsumes-codings"));
        assert!(subkinds.contains("op-batch-validate-code-nested-params"));
        assert!(subkinds.contains("op-compare-two-inline-vs"));
        assert!(
            subkinds
                .iter()
                .any(|s| s.starts_with("op-search-post-xml-"))
        );
        assert!(
            subkinds
                .iter()
                .any(|s| s.starts_with("op-search-post-form-xml-"))
        );

        // Surface C: rich XML constructs
        assert!(subkinds.contains("rich-primitive-extensions"));
        assert!(subkinds.contains("rich-null-aligned-primitive-arrays"));
        assert!(subkinds.contains("rich-xhtml-narrative-div"));
        assert!(subkinds.contains("rich-contained-resource"));
        assert!(subkinds.contains("rich-choice-types-all"));
        assert!(subkinds.contains("rich-xml-escaping-unicode"));
        assert!(subkinds.contains("rich-get-metadata-xml"));
        assert!(subkinds.contains("rich-get-metadata-terminology-xml"));
        assert!(subkinds.contains("rich-get-cs-read-xml"));
        assert!(subkinds.contains("rich-get-vs-search-xml"));

        // Surface D: adversarial XML
        assert!(subkinds.contains("adv-xml-unclosed-tag"));
        assert!(subkinds.contains("adv-xml-broken-syntax"));
        assert!(subkinds.contains("adv-xml-doctype-dtd"));
        assert!(subkinds.contains("adv-xml-wrong-namespace"));
        assert!(subkinds.contains("adv-xml-stray-text"));
        assert!(subkinds.contains("adv-xml-invalid-boolean"));
        assert!(subkinds.contains("adv-xml-invalid-integer"));
        assert!(subkinds.contains("adv-xml-unknown-resource-type"));
        assert!(subkinds.contains("adv-xml-415-text-plain"));
    }

    #[test]
    fn test_xml_wire_deep_uses_corpus_snomed_and_loinc_and_supports_r3() {
        use crate::types::EditionSample;

        let mut corpus = FuzzCorpus::default();
        let sct = EditionSample {
            name: "snomed-intl".into(),
            system: SCT.into(),
            version: Some("http://snomed.info/sct/900000000000207008/version/20260701".into()),
            active_codes: vec![("73211009".into(), "Diabetes mellitus".into())],
            parent_child: vec![("404684003".into(), "73211009".into())],
            ..Default::default()
        };
        let loinc = EditionSample {
            name: "loinc-2.83".into(),
            system: LOINC.into(),
            version: Some("2.83".into()),
            active_codes: vec![("2339-0".into(), "Glucose".into())],
            ..Default::default()
        };
        corpus.editions.insert(sct.name.clone(), sct.clone());
        corpus.by_system.insert(SCT.into(), vec![sct]);
        corpus.editions.insert(loinc.name.clone(), loinc.clone());
        corpus.by_system.insert(LOINC.into(), vec![loinc]);

        let rels = vec!["r3".to_string(), "r4".to_string(), "r5".to_string()];
        let only = vec![ALIAS.to_string()];
        let cases = generate_all(&corpus, 2026, 3, &rels, Some(&only));
        assert_eq!(cases.len(), 450);

        let has_sct = cases.iter().any(|c| {
            c.raw_body
                .as_deref()
                .is_some_and(|b| b.contains("73211009"))
        });
        let has_loinc = cases
            .iter()
            .any(|c| c.raw_body.as_deref().is_some_and(|b| b.contains("2339-0")));
        assert!(
            has_sct,
            "expected corpus SNOMED code in generated XML cases"
        );
        assert!(
            has_loinc,
            "expected corpus LOINC code in generated XML cases"
        );

        // Verify all non-adversarial R3 XML bodies also parse cleanly under Release::R3
        for c in cases.iter().filter(|c| c.release == "r3") {
            let ct = c
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                .map(|(_, v)| v.to_ascii_lowercase())
                .unwrap_or_default();
            if ct.contains("xml")
                && let Some(raw) = &c.raw_body
                && (!c.subkind.starts_with("adv-xml-") || c.subkind.contains("422-outcome"))
            {
                from_xml(raw, release_from_str("r3")).unwrap_or_else(|e| {
                    panic!(
                        "R3 case {} ({}) failed from_xml: {e}\n{raw}",
                        c.case_id, c.subkind
                    )
                });
                assert!(
                    !raw.contains("<valueDecimal"),
                    "R3 case {} ({}) must not emit R4-only <valueDecimal> in CodeSystem.concept.property",
                    c.case_id,
                    c.subkind
                );
            }
        }
        // R4/R5 valid cases should still exercise <valueDecimal>
        let r4_has_value_decimal = cases.iter().any(|c| {
            c.release == "r4"
                && !c.subkind.starts_with("adv-xml-")
                && c.raw_body
                    .as_deref()
                    .is_some_and(|raw| raw.contains("<valueDecimal"))
        });
        assert!(
            r4_has_value_decimal,
            "expected R4 cases to keep exercising <valueDecimal>"
        );
    }
}
