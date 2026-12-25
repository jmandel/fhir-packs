//! Seeded XML × All-Operations × R3/R4/R5 cross-product differential fuzz generator
//! (`xml_xop_stu3_deep`, alias `xmlx`).
//!
//! Exercises **XML POST ↔ XML Response** (`Content-Type: application/fhir+xml`,
//! `Accept: application/fhir+xml`) across ALL complex terminology operations on
//! **R3 (STU3), R4, and R5**, using strictly release-valid FHIR XML syntax for each
//! release (e.g. `valueUri` instead of `valueCanonical`, STU3 `ConceptMap`
//! `sourceReference`/`targetReference` + `dependsOn.code` + `equivalence`, no R4-only
//! `CodeSystem.concept.property.valueDecimal` on R3):
//! 1. **`$batch-validate-code` in XML** (R3, R4, R5): multi-entry `<Parameters>` with nested
//!    `<resource><Parameters>`, `<valueCoding>`, `<valueCodeableConcept>`, `<valueUri>` /
//!    `<valueCanonical>`, and inline `tx-resource` `<CodeSystem>` / `<ValueSet>`.
//! 2. **`$translate` in XML** (R3, R4, R5): inline `<ConceptMap>` with `dependsOn`, `product`,
//!    `unmapped` (`fixed` and `provided`), forward and reverse (`reverse=true`).
//! 3. **`$expand` in XML** (R3, R4, R5): rich inline `<CodeSystem>` + `<ValueSet>` producing
//!    nested `<contains>`, `<designation>`, `<property>` covering ALL FHIR `value[x]` types
//!    (`valueCode`, `valueCoding`, `valueString`, `valueInteger`, `valueBoolean`,
//!    `valueDateTime`, `valueDecimal`), `<extension>`, `<contained>`, XHTML
//!    `<text><div xmlns="http://www.w3.org/1999/xhtml">...</div></text>`, and `_primitive`
//!    extensions (`<display value="..."><extension .../></display>`).
//! 4. **`$lookup` in XML** (R3, R4, R5): SNOMED (plain + SCG), LOINC, RxNorm, NDC, UNII, CPT,
//!    OMOP, ICD-11, UCUM, and inline CodeSystem with `property=*` and `designation`.
//! 5. **`$subsumes`, `$compare`, REST search `Bundle`, and `OperationOutcome` errors in XML**
//!    across R3, R4, and R5.

#[cfg(test)]
use fhirsmith_next::xml::to_xml;
use serde_json::{Value, json};

use crate::types::{EditionSample, FuzzCase, FuzzCorpus, Rng};
#[cfg(test)]
use crate::xml_cmp::release_from_str;

use super::{
    ADMIN_GENDER, ADMIN_GENDER_VS, CPT, EXT_VS_SUPP, ICD11_MMS, LOINC, NDC, OMOP, RXNORM, SCT,
    UCUM, UNII, case_raw, first_edition, is_r3, is_r5, p_bool, p_canon_rel, p_cc, p_code, p_coding,
    p_int, p_res, p_uri, params, pick, qs, rand_tok, serialize_xml,
};

pub const FAM: &str = "xml_xop_stu3_deep";
pub const ALIAS: &str = "xmlx";

const FHIR_XML: &str = "application/fhir+xml";

fn post_xml(
    case_id: String,
    subkind: impl Into<String>,
    rel: &str,
    path: impl Into<String>,
    payload: &Value,
) -> FuzzCase {
    let xml = serialize_xml(payload, rel);
    case_raw(case_id, FAM, subkind, rel, "POST", path, xml)
        .with_header("Content-Type", FHIR_XML)
        .with_header("Accept", FHIR_XML)
}

fn get_xml(
    case_id: String,
    subkind: impl Into<String>,
    rel: &str,
    path: impl Into<String>,
) -> FuzzCase {
    FuzzCase::get(case_id, FAM, subkind, rel, path).with_header("Accept", FHIR_XML)
}

fn sample_active_or<'a>(ed: &'a EditionSample, rng: &mut Rng, fallback: &'a str) -> &'a str {
    if !ed.active_codes.is_empty() {
        pick(rng, &ed.active_codes).0.as_str()
    } else {
        fallback
    }
}

/// Build a release-valid rich inline CodeSystem with nested hierarchy, multi-language
/// designations, all FHIR `value[x]` property types (omitting R4-only `valueDecimal` in
/// `CodeSystem.concept.property` on R3 while still exercising `valueDecimal` in extensions),
/// XHTML narrative `<text><div xmlns="http://www.w3.org/1999/xhtml">`, and `_primitive`
/// extensions on `display`.
fn make_rich_xml_cs(rng: &mut Rng, rel: &str, tag: &str) -> (String, Value) {
    let url = format!("http://example.org/fhir/{rel}/CodeSystem/xmlx-{tag}");
    let tok = rand_tok(rng);
    let r3 = is_r3(rel);

    let mut prop_defs = vec![
        json!({"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"}),
        json!({"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"}),
        json!({"code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean"}),
        json!({"code": "tagCode", "uri": "http://example.org/prop/tagCode", "type": "code"}),
        json!({"code": "refCoding", "uri": "http://example.org/prop/refCoding", "type": "Coding"}),
        json!({"code": "note", "uri": "http://example.org/prop/note", "type": "string"}),
        json!({"code": "rank", "uri": "http://example.org/prop/rank", "type": "integer"}),
        json!({"code": "flagged", "uri": "http://example.org/prop/flagged", "type": "boolean"}),
        json!({"code": "effectiveDate", "uri": "http://example.org/prop/effectiveDate", "type": "dateTime"}),
    ];
    if !r3 {
        prop_defs.push(
            json!({"code": "weightScore", "uri": "http://example.org/prop/weightScore", "type": "decimal"}),
        );
    }

    let mut alpha_props = vec![
        json!({"code": "tagCode", "valueCode": "primary"}),
        json!({"code": "refCoding", "valueCoding": {"system": ADMIN_GENDER, "code": "female", "display": "Female"}}),
        json!({"code": "note", "valueString": format!("alpha-note & <ok> {tok}")}),
        json!({"code": "rank", "valueInteger": 10}),
        json!({"code": "flagged", "valueBoolean": true}),
        json!({"code": "effectiveDate", "valueDateTime": "2026-06-15T10:30:00Z"}),
    ];
    if !r3 {
        alpha_props.push(json!({"code": "weightScore", "valueDecimal": 4.25}));
    }

    let mut child_props = vec![
        json!({"code": "tagCode", "valueCode": "secondary"}),
        json!({"code": "rank", "valueInteger": 20}),
        json!({"code": "flagged", "valueBoolean": false}),
        json!({"code": "effectiveDate", "valueDateTime": "2026-07-01"}),
    ];
    if !r3 {
        child_props.push(json!({"code": "weightScore", "valueDecimal": 1.75}));
    }

    let mut cs = serde_json::Map::new();
    cs.insert("resourceType".into(), json!("CodeSystem"));
    cs.insert("id".into(), json!(format!("xmlx-cs-{tag}")));
    cs.insert(
        "text".into(),
        json!({
            "status": "generated",
            "div": format!("<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>XMLX CodeSystem <b>{tok}</b> &amp; hierarchy</p></div>")
        }),
    );
    cs.insert("url".into(), json!(url));
    cs.insert("version".into(), json!("1.0.0"));
    cs.insert("name".into(), json!(format!("XmlxRichCs_{tok}")));
    cs.insert("status".into(), json!("active"));
    cs.insert("caseSensitive".into(), json!(true));
    cs.insert("hierarchyMeaning".into(), json!("is-a"));
    cs.insert("content".into(), json!("complete"));
    cs.insert("property".into(), Value::Array(prop_defs));
    cs.insert(
        "concept".into(),
        json!([
            {
                "code": "ROOT",
                "display": format!("Root Group {tok}"),
                "_display": {
                    "extension": [{
                        "url": "http://hl7.org/fhir/StructureDefinition/translation",
                        "extension": [
                            {"url": "lang", "valueCode": "fr"},
                            {"url": "content", "valueString": format!("Groupe Racine {tok}")}
                        ]
                    }]
                },
                "definition": format!("Abstract root concept {tok}"),
                "extension": [{
                    "url": "http://hl7.org/fhir/StructureDefinition/itemWeight",
                    "valueDecimal": 0.5
                }],
                "designation": [
                    {"language": "de", "value": format!("Wurzelgruppe {tok}")},
                    {"language": "fr", "value": format!("Racine {tok}")}
                ],
                "property": [
                    {"code": "notSelectable", "valueBoolean": true},
                    {"code": "rank", "valueInteger": 1}
                ],
                "concept": [
                    {
                        "code": "ALPHA",
                        "display": format!("Alpha Concept {tok}"),
                        "definition": format!("Active alpha leaf {tok}"),
                        "extension": [{
                            "url": "http://hl7.org/fhir/StructureDefinition/itemWeight",
                            "valueDecimal": 2.5
                        }],
                        "designation": [
                            {
                                "language": "de",
                                "use": {"system": SCT, "code": "900000000000013009", "display": "Synonym"},
                                "value": format!("Alpha Deutsch {tok}")
                            },
                            {"language": "es", "value": format!("Alfa Espanol {tok}")}
                        ],
                        "property": alpha_props,
                        "concept": [
                            {
                                "code": "ALPHA-SUB",
                                "display": format!("Alpha Subconcept {tok}"),
                                "property": child_props
                            }
                        ]
                    },
                    {
                        "code": "BETA",
                        "display": format!("Beta Concept {tok}"),
                        "designation": [
                            {"language": "fr", "value": format!("Beta Francais {tok}")}
                        ],
                        "property": [
                            {"code": "tagCode", "valueCode": "beta"},
                            {"code": "rank", "valueInteger": 30}
                        ]
                    },
                    {
                        "code": "RETIRED",
                        "display": format!("Retired Concept {tok}"),
                        "property": [
                            {"code": "inactive", "valueBoolean": true},
                            {"code": "status", "valueCode": "retired"}
                        ]
                    }
                ]
            }
        ]),
    );

    (url, Value::Object(cs))
}

/// Build a release-valid inline ConceptMap with `dependsOn`, `product`, and `unmapped`.
fn make_release_concept_map(
    rng: &mut Rng,
    rel: &str,
    tag: &str,
    src_cs: &str,
    dst_cs: &str,
    unmapped_mode: &str,
) -> (String, Value) {
    let url = format!("http://example.org/fhir/{rel}/ConceptMap/xmlx-cm-{tag}");
    let tok = rand_tok(rng);
    let dep_val = *pick(rng, &["inpatient", "outpatient", "emergency"]);
    let prod_val = *pick(rng, &["tier-1", "tier-2", "tier-3"]);

    let mut cm = serde_json::Map::new();
    cm.insert("resourceType".into(), json!("ConceptMap"));
    cm.insert("id".into(), json!(format!("xmlx-cm-{tag}")));
    cm.insert(
        "text".into(),
        json!({
            "status": "generated",
            "div": format!("<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>XMLX ConceptMap {tok}</p></div>")
        }),
    );
    cm.insert("url".into(), json!(url));
    cm.insert("version".into(), json!("1.0.0"));
    cm.insert("status".into(), json!("active"));

    let src_vs = format!("http://example.org/fhir/{rel}/ValueSet/src-{tag}");
    let dst_vs = format!("http://example.org/fhir/{rel}/ValueSet/dst-{tag}");

    let group = if is_r3(rel) {
        if rng.gen_bool(1, 2) {
            cm.insert("sourceReference".into(), json!({"reference": src_vs}));
            cm.insert("targetReference".into(), json!({"reference": dst_vs}));
        } else {
            cm.insert("sourceUri".into(), json!(src_vs));
            cm.insert("targetUri".into(), json!(dst_vs));
        }
        let unmapped = if unmapped_mode == "fixed" {
            json!({"mode": "fixed", "code": "FALLBACK", "display": "Fallback Target"})
        } else {
            json!({"mode": "provided"})
        };
        json!({
            "source": src_cs,
            "target": dst_cs,
            "element": [
                {
                    "code": "ALPHA",
                    "display": "Alpha",
                    "target": [{
                        "code": "DST-A",
                        "display": "Destination Alpha",
                        "equivalence": *pick(rng, &["equivalent", "equal"]),
                        "dependsOn": [{
                            "property": "http://example.org/attr/encounter",
                            "system": "http://example.org/cs/encounter",
                            "code": dep_val
                        }],
                        "product": [{
                            "property": "http://example.org/attr/tier",
                            "system": "http://example.org/cs/tier",
                            "code": prod_val
                        }]
                    }]
                },
                {
                    "code": "BETA",
                    "display": "Beta",
                    "target": [{
                        "code": "DST-B",
                        "display": "Destination Beta",
                        "equivalence": "narrower",
                        "comment": format!("Mapped beta {tok}")
                    }]
                }
            ],
            "unmapped": unmapped
        })
    } else if is_r5(rel) {
        cm.insert("sourceScopeUri".into(), json!(src_vs));
        cm.insert("targetScopeUri".into(), json!(dst_vs));
        let unmapped = if unmapped_mode == "fixed" {
            json!({
                "mode": "fixed",
                "code": "FALLBACK",
                "display": "Fallback Target",
                "relationship": "related-to"
            })
        } else {
            json!({
                "mode": "use-source-code",
                "relationship": "equivalent"
            })
        };
        json!({
            "source": src_cs,
            "target": dst_cs,
            "element": [
                {
                    "code": "ALPHA",
                    "display": "Alpha",
                    "target": [{
                        "code": "DST-A",
                        "display": "Destination Alpha",
                        "relationship": *pick(rng, &["equivalent", "source-is-broader-than-target"]),
                        "dependsOn": [{
                            "attribute": "encounter",
                            "valueCode": dep_val
                        }],
                        "product": [{
                            "attribute": "tier",
                            "valueCode": prod_val
                        }]
                    }]
                },
                {
                    "code": "BETA",
                    "display": "Beta",
                    "target": [{
                        "code": "DST-B",
                        "display": "Destination Beta",
                        "relationship": "source-is-narrower-than-target",
                        "comment": format!("Mapped beta {tok}")
                    }]
                }
            ],
            "unmapped": unmapped
        })
    } else {
        // R4
        cm.insert("sourceUri".into(), json!(src_vs));
        cm.insert("targetUri".into(), json!(dst_vs));
        let unmapped = if unmapped_mode == "fixed" {
            json!({"mode": "fixed", "code": "FALLBACK", "display": "Fallback Target"})
        } else {
            json!({"mode": "provided"})
        };
        json!({
            "source": src_cs,
            "target": dst_cs,
            "element": [
                {
                    "code": "ALPHA",
                    "display": "Alpha",
                    "target": [{
                        "code": "DST-A",
                        "display": "Destination Alpha",
                        "equivalence": *pick(rng, &["equivalent", "equal"]),
                        "dependsOn": [{
                            "property": "http://example.org/attr/encounter",
                            "system": "http://example.org/cs/encounter",
                            "value": dep_val
                        }],
                        "product": [{
                            "property": "http://example.org/attr/tier",
                            "system": "http://example.org/cs/tier",
                            "value": prod_val
                        }]
                    }]
                },
                {
                    "code": "BETA",
                    "display": "Beta",
                    "target": [{
                        "code": "DST-B",
                        "display": "Destination Beta",
                        "equivalence": "narrower",
                        "comment": format!("Mapped beta {tok}")
                    }]
                }
            ],
            "unmapped": unmapped
        })
    };

    cm.insert("group".into(), json!([group]));
    (url, Value::Object(cm))
}

/// Generate `xml_xop_stu3_deep` (alias `xmlx`) cases for one release (`"r3"`, `"r4"`, or `"r5"`).
pub fn gen_xml_xop_stu3_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let eff_scale = scale.max(1);
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("xmlx-{rel}-{seq:05}")
    };

    for iter in 0..eff_scale {
        let tok = rand_tok(rng);
        let tag = format!("{rel}-{iter}-{tok}");
        let (cs_url, rich_cs) = make_rich_xml_cs(rng, rel, &tag);
        let dst_cs_url = format!("http://example.org/fhir/{rel}/CodeSystem/xmlx-dst-{tag}");
        let dst_cs = json!({
            "resourceType": "CodeSystem",
            "id": format!("xmlx-dst-{tag}"),
            "url": dst_cs_url,
            "version": "1.0.0",
            "status": "active",
            "content": "complete",
            "concept": [
                {"code": "DST-A", "display": "Destination Alpha"},
                {"code": "DST-B", "display": "Destination Beta"},
                {"code": "FALLBACK", "display": "Fallback Target"}
            ]
        });
        let vs_url = format!("http://example.org/fhir/{rel}/ValueSet/xmlx-vs-{tag}");
        let rich_vs = json!({
            "resourceType": "ValueSet",
            "id": format!("xmlx-vs-{tag}"),
            "text": {
                "status": "generated",
                "div": format!("<div xmlns=\"http://www.w3.org/1999/xhtml\"><p>Rich VS {tok}</p></div>")
            },
            "url": vs_url,
            "version": "1.0.0",
            "status": "active",
            "compose": {
                "inactive": true,
                "include": [{"system": cs_url}]
            }
        });

        // -------------------------------------------------------------------
        // 1. $batch-validate-code in XML (ValueSet + CodeSystem, nested Parameters,
        //    valueCoding, valueCodeableConcept, valueUri, inline tx-resource)
        // -------------------------------------------------------------------
        let batch_vs_body = params(vec![
            p_res(
                "validation",
                params(vec![
                    p_canon_rel(rel, "url", &vs_url),
                    p_coding(
                        "coding",
                        json!({"system": cs_url, "code": "ALPHA", "display": format!("Alpha Concept {tok}")}),
                    ),
                ]),
            ),
            p_res(
                "validation",
                params(vec![
                    p_uri("url", &vs_url),
                    p_cc(
                        "codeableConcept",
                        json!({
                            "coding": [
                                {"system": cs_url, "code": "BETA", "display": "Wrong Beta Display"},
                                {"system": cs_url, "code": "ALPHA-SUB"}
                            ],
                            "text": format!("Batch CC {tok}")
                        }),
                    ),
                ]),
            ),
            p_res(
                "validation",
                params(vec![
                    p_uri("url", &vs_url),
                    p_uri("system", &cs_url),
                    p_code("code", *pick(rng, &["RETIRED", "ROOT", "NO_SUCH_CODE"])),
                    p_bool("activeOnly", rng.gen_bool(1, 2)),
                ]),
            ),
            p_res("tx-resource", rich_cs.clone()),
            p_res("tx-resource", rich_vs.clone()),
        ]);
        cases.push(post_xml(
            next_id(),
            "xmlx-batch-vc-vs-multi-txres",
            rel,
            "/ValueSet/$batch-validate-code",
            &batch_vs_body,
        ));

        let batch_cs_body = params(vec![
            p_res(
                "validation",
                params(vec![
                    p_uri("url", ADMIN_GENDER),
                    p_coding(
                        "coding",
                        json!({"system": ADMIN_GENDER, "code": *pick(rng, &["male", "female", "other"])}),
                    ),
                ]),
            ),
            p_res(
                "validation",
                params(vec![
                    p_uri("url", &cs_url),
                    p_cc(
                        "codeableConcept",
                        json!({"coding": [{"system": cs_url, "code": "ALPHA"}]}),
                    ),
                ]),
            ),
            p_res("tx-resource", rich_cs.clone()),
        ]);
        cases.push(post_xml(
            next_id(),
            "xmlx-batch-vc-cs-coding-cc",
            rel,
            "/CodeSystem/$batch-validate-code",
            &batch_cs_body,
        ));

        // -------------------------------------------------------------------
        // 2. $translate in XML (dependsOn, product, unmapped fixed & provided, forward & reverse)
        // -------------------------------------------------------------------
        let (cm_url_fix, cm_fix) = make_release_concept_map(
            rng,
            rel,
            &format!("fix-{tag}"),
            &cs_url,
            &dst_cs_url,
            "fixed",
        );
        let (cm_url_prov, cm_prov) = make_release_concept_map(
            rng,
            rel,
            &format!("prov-{tag}"),
            &cs_url,
            &dst_cs_url,
            "provided",
        );

        // 2a. Forward $translate hitting dependsOn + product
        let tr_fwd = params(vec![
            p_canon_rel(rel, "url", &cm_url_fix),
            p_uri("system", &cs_url),
            p_code("code", "ALPHA"),
            p_res("tx-resource", cm_fix.clone()),
            p_res("tx-resource", rich_cs.clone()),
            p_res("tx-resource", dst_cs.clone()),
        ]);
        cases.push(post_xml(
            next_id(),
            "xmlx-translate-forward-dependson-product",
            rel,
            "/ConceptMap/$translate",
            &tr_fwd,
        ));

        // 2b. Forward $translate hitting unmapped (fixed vs provided)
        let use_fixed = iter % 2 == 0;
        let (um_url, um_cm) = if use_fixed {
            (&cm_url_fix, &cm_fix)
        } else {
            (&cm_url_prov, &cm_prov)
        };
        let tr_unmapped = params(vec![
            p_uri("url", um_url),
            p_coding("coding", json!({"system": cs_url, "code": "ALPHA-SUB"})),
            p_res("tx-resource", um_cm.clone()),
            p_res("tx-resource", rich_cs.clone()),
            p_res("tx-resource", dst_cs.clone()),
        ]);
        cases.push(post_xml(
            next_id(),
            if use_fixed {
                "xmlx-translate-unmapped-fixed"
            } else {
                "xmlx-translate-unmapped-provided"
            },
            rel,
            "/ConceptMap/$translate",
            &tr_unmapped,
        ));

        // 2c. Reverse $translate
        let tr_rev = params(vec![
            p_canon_rel(rel, "url", &cm_url_fix),
            p_uri("system", &dst_cs_url),
            p_code("code", *pick(rng, &["DST-A", "DST-B"])),
            p_bool("reverse", true),
            p_res("tx-resource", cm_fix),
            p_res("tx-resource", rich_cs.clone()),
            p_res("tx-resource", dst_cs),
        ]);
        cases.push(post_xml(
            next_id(),
            "xmlx-translate-reverse",
            rel,
            "/ConceptMap/$translate",
            &tr_rev,
        ));

        // -------------------------------------------------------------------
        // 3. $expand in XML (nested contains, designations, ALL value[x] props,
        //    extensions, contained, XHTML text.div, _primitive extensions)
        // -------------------------------------------------------------------
        // 3a. Parameters POST $expand with rich inline CS + all properties + designations + nested
        let exp_rich = params(vec![
            p_res("valueSet", rich_vs.clone()),
            p_res("tx-resource", rich_cs.clone()),
            p_bool("excludeNested", false),
            p_bool("includeDesignations", true),
            p_bool("includeDefinition", true),
            p_code("property", "*"),
            p_code("displayLanguage", *pick(rng, &["en", "de", "fr", "es"])),
        ]);
        cases.push(post_xml(
            next_id(),
            "xmlx-expand-rich-all-valuex-nested",
            rel,
            "/ValueSet/$expand",
            &exp_rich,
        ));

        // 3b. Raw <ValueSet> POST with <contained> CodeSystem, XHTML narrative, extension, and _primitive
        let contained_cs_id = format!("cnt-cs-{tok}");
        let mut contained_cs = rich_cs.clone();
        contained_cs
            .as_object_mut()
            .unwrap()
            .insert("id".into(), json!(contained_cs_id));
        let supp_url = format!("http://example.org/fhir/{rel}/CodeSystem/xmlx-supp-{tag}");
        let supp_ext_key = if is_r3(rel) {
            "valueUri"
        } else {
            "valueCanonical"
        };
        let raw_vs_contained = json!({
            "resourceType": "ValueSet",
            "id": format!("xmlx-raw-vs-{tag}"),
            "text": {
                "status": "generated",
                "div": format!("<div xmlns=\"http://www.w3.org/1999/xhtml\"><h3>Contained VS {tok}</h3><p>a &lt; b &amp; c &gt; d</p></div>")
            },
            "contained": [contained_cs],
            "extension": [
                {
                    "url": "http://hl7.org/fhir/StructureDefinition/valueset-concept-comments",
                    "valueString": format!("Raw VS comment {tok}")
                },
                {
                    "url": "http://hl7.org/fhir/StructureDefinition/itemWeight",
                    "valueDecimal": 3.25
                }
            ],
            "url": format!("http://example.org/fhir/{rel}/ValueSet/xmlx-contained-{tag}"),
            "version": "1.0.0",
            "name": format!("ContainedVs_{tok}"),
            "_name": {
                "extension": [{
                    "url": "http://example.org/fhir/StructureDefinition/xmlx-note",
                    "valueString": format!("prim-ext-{tok}")
                }]
            },
            "status": "active",
            "compose": {
                "include": [{
                    "system": cs_url,
                    "concept": [
                        {
                            "code": "ALPHA",
                            "display": format!("Alpha Concept {tok}"),
                            "_display": {
                                "extension": [{
                                    "url": "http://hl7.org/fhir/StructureDefinition/itemWeight",
                                    "valueDecimal": 9.5
                                }]
                            }
                        },
                        {"code": "BETA"}
                    ]
                }]
            }
        });
        cases.push(post_xml(
            next_id(),
            "xmlx-expand-raw-vs-contained-xhtml-primext",
            rel,
            "/ValueSet/$expand",
            &raw_vs_contained,
        ));

        // 3c. $expand with inline supplement (R4/R5) or multi-CodeSystem STU3 extensible VS (R3)
        //     + excludeNested=true + paging
        let exp_flat_payload = if is_r3(rel) {
            let cs2_url = format!("http://example.org/fhir/r3/CodeSystem/xmlx-extra-{tag}");
            let cs2 = json!({
                "resourceType": "CodeSystem",
                "id": format!("xmlx-extra-{tag}"),
                "url": cs2_url,
                "version": "1.0.0",
                "status": "active",
                "content": "complete",
                "property": [{"code": "rank", "uri": "http://example.org/prop/rank", "type": "integer"}],
                "concept": [{
                    "code": "GAMMA",
                    "display": format!("Gamma STU3 {tok}"),
                    "designation": [{"language": "fr", "value": format!("Gamma FR {tok}")}],
                    "property": [{"code": "rank", "valueInteger": 40}]
                }]
            });
            let vs_stu3 = json!({
                "resourceType": "ValueSet",
                "url": format!("http://example.org/fhir/r3/ValueSet/xmlx-multi-vs-{tag}"),
                "status": "active",
                "extensible": true,
                "compose": {
                    "include": [{"system": cs_url}, {"system": cs2_url}]
                }
            });
            params(vec![
                p_res("valueSet", vs_stu3),
                p_res("tx-resource", rich_cs.clone()),
                p_res("tx-resource", cs2),
                p_bool("excludeNested", true),
                p_bool("includeDesignations", true),
                p_code("property", "rank"),
                p_int("count", 3),
                p_int("offset", *pick(rng, &[0_i64, 1])),
            ])
        } else {
            let supp_cs = json!({
                "resourceType": "CodeSystem",
                "id": format!("xmlx-supp-{tag}"),
                "url": supp_url,
                "version": "1.0.0",
                "status": "active",
                "content": "supplement",
                "supplements": cs_url,
                "property": [{"code": "suppNote", "uri": "http://example.org/prop/suppNote", "type": "string"}],
                "concept": [{
                    "code": "ALPHA",
                    "designation": [{"language": "fr", "value": format!("Supp Alpha FR {tok}")}],
                    "property": [{"code": "suppNote", "valueString": format!("supp-{tok}")}]
                }]
            });
            let vs_with_supp = json!({
                "resourceType": "ValueSet",
                "url": format!("http://example.org/fhir/{rel}/ValueSet/xmlx-supp-vs-{tag}"),
                "status": "active",
                "extension": [{"url": EXT_VS_SUPP, supp_ext_key: supp_url}],
                "compose": {
                    "include": [{"system": cs_url}]
                }
            });
            params(vec![
                p_res("valueSet", vs_with_supp),
                p_res("tx-resource", rich_cs.clone()),
                p_res("tx-resource", supp_cs),
                p_canon_rel(rel, "useSupplement", &supp_url),
                p_bool("excludeNested", true),
                p_bool("includeDesignations", true),
                p_code("property", "suppNote"),
                p_code("property", "rank"),
                p_int("count", 3),
                p_int("offset", *pick(rng, &[0_i64, 1])),
            ])
        };
        cases.push(post_xml(
            next_id(),
            "xmlx-expand-flat-supplement-paged",
            rel,
            "/ValueSet/$expand",
            &exp_flat_payload,
        ));

        // -------------------------------------------------------------------
        // 4. $lookup in XML across UCUM, inline CS, and ALL installed editions
        //    (SNOMED plain + SCG, LOINC, RxNorm, NDC, UNII, CPT, OMOP, ICD-11)
        // -------------------------------------------------------------------
        // 4a. Inline rich CS $lookup with property=* & designation
        cases.push(post_xml(
            next_id(),
            "xmlx-lookup-inline-rich-star",
            rel,
            "/CodeSystem/$lookup",
            &params(vec![
                p_uri("system", &cs_url),
                p_code("code", *pick(rng, &["ALPHA", "ROOT", "RETIRED"])),
                p_code("property", "*"),
                p_code("property", "designation"),
                p_code("displayLanguage", *pick(rng, &["en", "de", "fr"])),
                p_res("tx-resource", rich_cs.clone()),
            ]),
        ));

        // 4b. UCUM $lookup in XML
        let ucum_code = *pick(rng, &["mg/dL", "kg/m2", "mm[Hg]", "mmol/L", "10*3/uL"]);
        cases.push(post_xml(
            next_id(),
            "xmlx-lookup-ucum",
            rel,
            "/CodeSystem/$lookup",
            &params(vec![
                p_uri("system", UCUM),
                p_code("code", ucum_code),
                p_code("property", "*"),
            ]),
        ));

        // 4c. SNOMED plain + SCG $lookup in XML (when installed)
        if let Some(sct_ed) = first_edition(corpus, SCT) {
            let sct_code = sample_active_or(sct_ed, rng, "73211009");
            cases.push(post_xml(
                next_id(),
                "xmlx-lookup-snomed-plain",
                rel,
                "/CodeSystem/$lookup",
                &params(vec![
                    p_uri("system", SCT),
                    p_code("code", sct_code),
                    p_code("property", "*"),
                    p_code("property", "designation"),
                ]),
            ));
            let scg = *pick(
                rng,
                &[
                    "44054006 : 363698007 = 113331007",
                    "73211009 : 363698007 = 113331007",
                ],
            );
            cases.push(post_xml(
                next_id(),
                "xmlx-lookup-snomed-scg",
                rel,
                "/CodeSystem/$lookup",
                &params(vec![
                    p_uri("system", SCT),
                    p_code("code", scg),
                    p_code("property", "*"),
                ]),
            ));
        }

        // 4d. LOINC, RxNorm, NDC, UNII, CPT, OMOP, ICD-11 $lookup in XML (when installed)
        let edition_lookups: &[(&str, &str, &str)] = &[
            ("loinc", LOINC, "2339-0"),
            ("rxnorm", RXNORM, "44"),
            ("ndc", NDC, "0002-0013-03"),
            ("unii", UNII, "0001H6R5H1"),
            ("cpt", CPT, "99213"),
            ("omop", OMOP, "201826"),
            ("icd11", ICD11_MMS, "1A00"),
        ];
        for (ed_tag, sys, fallback) in edition_lookups {
            if let Some(ed) = first_edition(corpus, sys) {
                let code = sample_active_or(ed, rng, fallback);
                cases.push(post_xml(
                    next_id(),
                    format!("xmlx-lookup-{ed_tag}"),
                    rel,
                    "/CodeSystem/$lookup",
                    &params(vec![
                        p_uri("system", sys),
                        p_code("code", code),
                        p_code("property", "*"),
                        p_code("property", "designation"),
                    ]),
                ));
            }
        }

        // -------------------------------------------------------------------
        // 5. $subsumes, $compare, REST search Bundle, and OperationOutcome errors in XML
        // -------------------------------------------------------------------
        // 5a. $subsumes in XML (inline CS codes + codings)
        let (sa, sb) = *pick(
            rng,
            &[
                ("ROOT", "ALPHA-SUB"),
                ("ALPHA-SUB", "ROOT"),
                ("ALPHA", "BETA"),
                ("ALPHA", "ALPHA"),
            ],
        );
        let subsumes_body = if iter % 2 == 0 {
            params(vec![
                p_uri("system", &cs_url),
                p_code("codeA", sa),
                p_code("codeB", sb),
                p_res("tx-resource", rich_cs.clone()),
            ])
        } else {
            params(vec![
                p_coding("codingA", json!({"system": cs_url, "code": sa})),
                p_coding("codingB", json!({"system": cs_url, "code": sb})),
                p_res("tx-resource", rich_cs.clone()),
            ])
        };
        cases.push(post_xml(
            next_id(),
            "xmlx-subsumes-inline",
            rel,
            "/CodeSystem/$subsumes",
            &subsumes_body,
        ));

        // 5b. $compare two inline ValueSets in XML
        let vs_left = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/{rel}/ValueSet/xmlx-cmp-l-{tag}"),
            "status": "active",
            "compose": {
                "include": [{
                    "system": cs_url,
                    "concept": [{"code": "ALPHA"}, {"code": "BETA"}]
                }]
            }
        });
        let vs_right = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/{rel}/ValueSet/xmlx-cmp-r-{tag}"),
            "status": "active",
            "compose": {
                "include": [{
                    "system": cs_url,
                    "concept": [{"code": "ALPHA"}, {"code": "ALPHA-SUB"}]
                }]
            }
        });
        cases.push(post_xml(
            next_id(),
            "xmlx-compare-inline-vs",
            rel,
            "/ValueSet/$compare",
            &params(vec![
                p_res("left", vs_left),
                p_res("right", vs_right),
                p_res("tx-resource", rich_cs.clone()),
            ]),
        ));

        // 5c. REST search Bundle in XML: GET /CodeSystem?...&_format=application/fhir+xml
        let cs_search_path = qs(
            "/CodeSystem",
            [
                ("url", ADMIN_GENDER),
                ("_count", "5"),
                ("_format", FHIR_XML),
            ],
        );
        cases.push(get_xml(
            next_id(),
            "xmlx-search-bundle-codesystem",
            rel,
            cs_search_path,
        ));

        // 5d. REST search Bundle in XML: GET /ValueSet?...&_format=application/fhir+xml
        let vs_search_path = qs(
            "/ValueSet",
            [
                ("url", ADMIN_GENDER_VS),
                ("_count", "5"),
                ("_format", FHIR_XML),
            ],
        );
        cases.push(get_xml(
            next_id(),
            "xmlx-search-bundle-valueset",
            rel,
            vs_search_path,
        ));

        // 5e. OperationOutcome errors in XML (404 not found, 400 missing params, 422 unresolvable / bad regex)
        cases.push(get_xml(
            next_id(),
            "xmlx-error-404-unknown-vs-read",
            rel,
            format!("/ValueSet/nonexistent-xmlx-{tok}?_format=application%2Ffhir%2Bxml"),
        ));

        cases.push(post_xml(
            next_id(),
            "xmlx-error-400-lookup-missing-code",
            rel,
            "/CodeSystem/$lookup",
            &params(vec![p_uri("system", ADMIN_GENDER)]),
        ));

        let bad_regex_vs = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/{rel}/ValueSet/xmlx-bad-re-{tag}"),
            "status": "active",
            "compose": {
                "include": [{
                    "system": cs_url,
                    "filter": [{"property": "code", "op": "regex", "value": "[unclosed(group"}]
                }]
            }
        });
        cases.push(post_xml(
            next_id(),
            "xmlx-error-422-invalid-regex",
            rel,
            "/ValueSet/$expand",
            &params(vec![
                p_res("valueSet", bad_regex_vs),
                p_res("tx-resource", rich_cs),
            ]),
        ));
    }

    cases
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use fhirsmith_next::xml::from_xml;

    use super::*;
    use crate::comparator::strict_json_equal;
    use crate::generators::{generate_all, resolve_family_alias};

    fn full_mock_corpus() -> FuzzCorpus {
        let mut corpus = FuzzCorpus::default();
        for (name, sys, code) in [
            ("sct-intl", SCT, "73211009"),
            ("loinc-2.83", LOINC, "2339-0"),
            ("rxnorm", RXNORM, "44"),
            ("ndc", NDC, "0002-0013-03"),
            ("unii", UNII, "0001H6R5H1"),
            ("cpt", CPT, "99213"),
            ("omop", OMOP, "201826"),
            ("icd11-mms", ICD11_MMS, "1A00"),
        ] {
            let ed = EditionSample {
                name: name.into(),
                system: sys.into(),
                version: Some("1.0".into()),
                active_codes: vec![(code.into(), format!("{name} display"))],
                ..Default::default()
            };
            corpus.editions.insert(ed.name.clone(), ed.clone());
            corpus.by_system.entry(sys.into()).or_default().push(ed);
        }
        corpus
    }

    #[test]
    fn test_xmlx_determinism_seed_sensitivity_and_scale_monotonicity() {
        let corpus = full_mock_corpus();
        let rels = vec!["r3".to_string(), "r4".to_string(), "r5".to_string()];
        let only = vec![ALIAS.to_string()];

        assert_eq!(resolve_family_alias("xmlx"), FAM);

        let a1 = generate_all(&corpus, 20261206, 1, &rels, Some(&only));
        let a2 = generate_all(&corpus, 20261206, 1, &rels, Some(&only));
        let b1 = generate_all(&corpus, 777666555, 1, &rels, Some(&only));
        let s2 = generate_all(&corpus, 20261206, 2, &rels, Some(&only));
        let s3 = generate_all(&corpus, 20261206, 3, &rels, Some(&only));

        assert!(!a1.is_empty());
        assert_eq!(
            serde_json::to_string(&a1).unwrap(),
            serde_json::to_string(&a2).unwrap()
        );

        let differing = a1
            .iter()
            .zip(b1.iter())
            .filter(|(x, y)| serde_json::to_string(x).unwrap() != serde_json::to_string(y).unwrap())
            .count();
        assert!(
            differing > a1.len() / 2,
            "expected >50% seed sensitivity, got {differing}/{}",
            a1.len()
        );

        assert_eq!(s2.len(), a1.len() * 2);
        assert_eq!(s3.len(), a1.len() * 3);

        // Runs on all three releases (r3, r4, r5)
        for rel in ["r3", "r4", "r5"] {
            assert!(
                a1.iter().any(|c| c.release == rel),
                "xmlx must emit cases for release {rel}"
            );
        }

        // Unique case IDs
        let mut ids = HashSet::new();
        for c in &s2 {
            assert!(ids.insert(c.case_id.clone()), "duplicate id {}", c.case_id);
        }
    }

    #[test]
    fn test_xmlx_all_bodies_valid_fhir_xml_and_lossless_roundtrip_r3_r4_r5() {
        let corpus = full_mock_corpus();
        let rels = vec!["r3".to_string(), "r4".to_string(), "r5".to_string()];
        let only = vec![FAM.to_string()];
        let cases = generate_all(&corpus, 42, 2, &rels, Some(&only));

        let mut xml_checked = 0usize;
        for c in &cases {
            // Every case asks for application/fhir+xml response
            assert_eq!(
                c.headers.get("Accept").map(String::as_str),
                Some(FHIR_XML),
                "case {} missing Accept: application/fhir+xml",
                c.case_id
            );

            let Some(ref raw) = c.raw_body else {
                continue;
            };
            xml_checked += 1;
            let release = release_from_str(&c.release);

            roxmltree::Document::parse(raw).unwrap_or_else(|e| {
                panic!(
                    "case {} ({}) malformed XML: {e}\n{raw}",
                    c.case_id, c.subkind
                )
            });
            let json1 = from_xml(raw, release).unwrap_or_else(|e| {
                panic!(
                    "case {} ({}) from_xml failed: {e}\n{raw}",
                    c.case_id, c.subkind
                )
            });
            let xml2 = to_xml(&json1, release).unwrap_or_else(|e| {
                panic!("case {} ({}) to_xml failed: {e}", c.case_id, c.subkind)
            });
            let json2 = from_xml(&xml2, release).unwrap_or_else(|e| {
                panic!(
                    "case {} ({}) second from_xml failed: {e}",
                    c.case_id, c.subkind
                )
            });
            assert!(
                strict_json_equal(&json1, &json2),
                "case {} ({}) lost semantic fidelity on XML round-trip",
                c.case_id,
                c.subkind
            );

            if c.release == "r3" {
                assert!(
                    !raw.contains("<valueCanonical"),
                    "R3 XML case {} emitted <valueCanonical>",
                    c.case_id
                );
            }
        }
        assert!(
            xml_checked >= 120,
            "expected >=120 XML bodies at scale=2, got {xml_checked}"
        );
    }

    #[test]
    fn test_xmlx_covers_all_required_operations_and_editions() {
        let corpus = full_mock_corpus();
        let rels = vec!["r3".to_string(), "r4".to_string(), "r5".to_string()];
        let only = vec![FAM.to_string()];
        let cases = generate_all(&corpus, 99, 2, &rels, Some(&only));
        let subkinds: HashSet<&str> = cases.iter().map(|c| c.subkind.as_str()).collect();

        for required in [
            "xmlx-batch-vc-vs-multi-txres",
            "xmlx-batch-vc-cs-coding-cc",
            "xmlx-translate-forward-dependson-product",
            "xmlx-translate-unmapped-fixed",
            "xmlx-translate-unmapped-provided",
            "xmlx-translate-reverse",
            "xmlx-expand-rich-all-valuex-nested",
            "xmlx-expand-raw-vs-contained-xhtml-primext",
            "xmlx-expand-flat-supplement-paged",
            "xmlx-lookup-inline-rich-star",
            "xmlx-lookup-ucum",
            "xmlx-lookup-snomed-plain",
            "xmlx-lookup-snomed-scg",
            "xmlx-lookup-loinc",
            "xmlx-lookup-rxnorm",
            "xmlx-lookup-ndc",
            "xmlx-lookup-unii",
            "xmlx-lookup-cpt",
            "xmlx-lookup-omop",
            "xmlx-lookup-icd11",
            "xmlx-subsumes-inline",
            "xmlx-compare-inline-vs",
            "xmlx-search-bundle-codesystem",
            "xmlx-search-bundle-valueset",
            "xmlx-error-404-unknown-vs-read",
            "xmlx-error-400-lookup-missing-code",
            "xmlx-error-422-invalid-regex",
        ] {
            assert!(
                subkinds.contains(required),
                "missing required xmlx subkind `{required}`"
            );
        }
    }
}
