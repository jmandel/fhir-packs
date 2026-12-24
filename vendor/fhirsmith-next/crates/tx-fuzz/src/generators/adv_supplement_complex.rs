//! Seed-driven combinatorial "Complex Supplement `$lookup` / `$expand` / Grouping-VS"
//! differential fuzzer (`supplement_complex_deep`, short alias `supx`).
//!
//! Deliberately probes four orthogonal complex-supplement blind spots across
//! **R3 (`/r3`), R4 (`/r4`), and R5 (`/r5`)** in both **JSON** and **XML**:
//!
//! 1. **Axis 1 — `valueset-expansion-parameter` compose extensions + `useSupplement`**:
//!    ValueSets carrying HL7 SD and FHIR Tools `valueset-expansion-parameter` extensions
//!    (`useSupplement`, `displayLanguage`, `property`, `includeDesignations`, `activeOnly`,
//!    `excludeNotForUI`) combined with caller `useSupplement`, root `valueset-supplement`
//!    extensions, caller parameter overrides, and stacked/matching/conflicting/missing
//!    inline `tx-resource` supplements across `$expand` and `$validate-code`.
//! 2. **Axis 2 — Multi-level Grouping ValueSets + Supplements**:
//!    2- and 3-level `compose.include[].valueSet` trees (union, intersection, exclusion)
//!    where outer ValueSets declare `valueset-supplement` or receive caller `useSupplement` /
//!    `displayLanguage` while importing child/grandchild ValueSets with different,
//!    version-pinned, or `valueset-expansion-parameter` supplements, tested in BOTH
//!    `$expand` AND `$validate-code`.
//! 3. **Axis 3 — Cross-Cutting Supplement Filters, Excludes, VCL & Property Overrides**:
//!    - Intersecting edition filters (SNOMED ECL/`is-a`, LOINC axes, RxNorm `TTY`/concept)
//!      with supplement property filters (`=`, `in`, `not-in`, `regex`, `exists`) or
//!      supplement text search (`filter=`)
//!    - `compose.exclude` filtered on a *second* supplement's property
//!    - VCL `of` (`v.p`) and `^` filters reading supplement properties via
//!      `http://fhir.org/VCL?v1=...` + `useSupplement`
//!    - Supplement `inactive` / `status` / `notSelectable` property overrides under
//!      `activeOnly`, `excludeNotForUI`, `property=*` vs explicit `property=`,
//!      `includeDesignations`, `designation=` selectors, and paging (`offset`/`count`)
//! 4. **Axis 4 — Complex `$lookup` with Supplements**:
//!    - Explicit `property=` subsetting mixing base properties, derived hierarchy
//!      (`parent`/`child`), and typed/multi-valued supplement properties (`valueCoding`,
//!      `valueBoolean`, `valueDecimal` [R4/R5], `valueDateTime`, `valueInteger`, `valueString`,
//!      `valueCode`)
//!    - `$lookup` on SNOMED SCG and ICD-11 post-coordinated expressions with active
//!      supplements (`useSupplement` + `displayLanguage` + `Accept-Language`)
//!    - Conflicting versioned (`supplements: http://cs|1.0`) vs unversioned
//!      (`supplements: http://cs`) supplements on the same base CodeSystem
//!    - Missing/unknown `useSupplement` combined with `property=` / `excludeNested=false` /
//!      `activeOnly=true`
//!    - Installed global `loinc-supplement-uz` stacked with inline LOINC supplements across
//!      `$lookup`, `$expand`, and `$validate-code`

use serde_json::{Value, json};

use crate::types::{FuzzCase, FuzzCorpus, Rng};

use super::{
    ADMIN_GENDER, EXT_EXP_PARAM_HL7, EXT_EXP_PARAM_TOOLS, EXT_VS_SUPP, ICD11_MMS, LOINC, RXNORM,
    SCT, case_raw, is_r3, p_bool, p_canon_rel, p_cc, p_code, p_coding, p_int, p_res, p_str, p_uri,
    params, pick, rand_tok, serialize_xml, vcl_implicit_url,
};

pub const FAM: &str = "supplement_complex_deep";
pub const ALIAS: &str = "supx";

const FHIR_XML: &str = "application/fhir+xml";
const FHIR_JSON: &str = "application/fhir+json";

const LOINC_SUPP_UZ_URL: &str = "https://terminology.dhp.uz/fhir/CodeSystem/loinc-supplement-uz";
const LOINC_SUPP_UZ_VER: &str = "2.82";

const SCT_INTL_2026: &str = "http://snomed.info/sct/900000000000207008/version/20260701";
const SCT_INTL_2025: &str = "http://snomed.info/sct/900000000000207008/version/20250201";

const PROP_INACTIVE_URI: &str = "http://hl7.org/fhir/concept-properties#inactive";
const PROP_STATUS_URI: &str = "http://hl7.org/fhir/concept-properties#status";
const PROP_NOT_SELECTABLE_URI: &str = "http://hl7.org/fhir/concept-properties#notSelectable";

const DESIG_USE_SYS: &str = "http://terminology.hl7.org/CodeSystem/designation-usage";

/// Extension `valueset-supplement` value field: `valueUri` on R3, `valueCanonical` on R4/R5.
fn vs_supp_ext(rel: &str, supp_canonical: impl AsRef<str>) -> Value {
    if is_r3(rel) {
        json!({ "url": EXT_VS_SUPP, "valueUri": supp_canonical.as_ref() })
    } else {
        json!({ "url": EXT_VS_SUPP, "valueCanonical": supp_canonical.as_ref() })
    }
}

/// Build a `valueset-expansion-parameter` compose extension entry.
fn vsep_ext(ext_url: &str, name: &str, val_key: &str, val: Value) -> Value {
    json!({
        "url": ext_url,
        "extension": [
            { "url": "name", "valueString": name },
            { "url": "value", (val_key): val }
        ]
    })
}

/// Build a `valueset-expansion-parameter` for `useSupplement` (`valueUri` on R3, `valueCanonical` on R4/R5).
fn vsep_use_supp(rel: &str, ext_url: &str, supp: &str) -> Value {
    let key = if is_r3(rel) {
        "valueUri"
    } else {
        "valueCanonical"
    };
    vsep_ext(ext_url, "useSupplement", key, json!(supp))
}

/// Emit either JSON POST or XML POST (`application/fhir+xml`) deterministically via `as_xml`.
fn emit_case(
    case_id: String,
    subkind: impl Into<String>,
    rel: &str,
    path: impl Into<String>,
    payload: Value,
    as_xml: bool,
    extra_headers: &[(&str, &str)],
) -> FuzzCase {
    let mut c = if as_xml {
        let xml = serialize_xml(&payload, rel);
        case_raw(case_id, FAM, subkind, rel, "POST", path, xml)
            .with_header("Content-Type", FHIR_XML)
            .with_header("Accept", FHIR_XML)
    } else {
        FuzzCase::post(case_id, FAM, subkind, rel, path, payload)
            .with_header("Content-Type", FHIR_JSON)
            .with_header("Accept", FHIR_JSON)
    };
    for &(k, v) in extra_headers {
        c = c.with_header(k, v);
    }
    c
}

// ---------------------------------------------------------------------------
// Shared synthetic CodeSystems & Supplements
// ---------------------------------------------------------------------------

/// Build a rich 3-level hierarchical inline CodeSystem with two versions (`1.0` & `2.0`),
/// active & inactive concepts, abstract/notSelectable concepts, and custom base properties.
struct InlineSuite {
    base_url: String,
    cs_v1: Value,
    cs_v2: Value,
    supp_a_url: String,
    supp_a_v1: Value,
    supp_a_v2: Value,
    supp_b_url: String,
    supp_b: Value,
    supp_override_url: String,
    supp_override: Value,
}

fn make_inline_suite(rel: &str, tok: &str) -> InlineSuite {
    let base_url = format!("http://example.org/fhir/{rel}/CodeSystem/supx-base-{tok}");
    let supp_a_url = format!("http://example.org/fhir/{rel}/CodeSystem/supx-supp-a-{tok}");
    let supp_b_url = format!("http://example.org/fhir/{rel}/CodeSystem/supx-supp-b-{tok}");
    let supp_override_url = format!("http://example.org/fhir/{rel}/CodeSystem/supx-override-{tok}");

    let base_props = json!([
        { "code": "status", "uri": PROP_STATUS_URI, "type": "code" },
        { "code": "inactive", "uri": PROP_INACTIVE_URI, "type": "boolean" },
        { "code": "notSelectable", "uri": PROP_NOT_SELECTABLE_URI, "type": "boolean" },
        { "code": "baseGroup", "uri": format!("urn:supx:prop:baseGroup:{tok}"), "type": "code" },
        { "code": "category", "uri": format!("urn:supx:prop:category:{tok}"), "type": "string" }
    ]);

    let make_cs = |ver: &str, extra_code: &str, extra_disp: &str| {
        json!({
            "resourceType": "CodeSystem",
            "url": base_url,
            "version": ver,
            "name": format!("SupxBase_{tok}"),
            "status": "active",
            "language": "en",
            "hierarchyMeaning": "is-a",
            "content": "complete",
            "property": base_props,
            "concept": [
                {
                    "code": "ROOT",
                    "display": "Clinical Root",
                    "property": [
                        { "code": "notSelectable", "valueBoolean": true },
                        { "code": "baseGroup", "valueCode": "core" },
                        { "code": "category", "valueString": "root-cat" }
                    ],
                    "concept": [
                        {
                            "code": "A1",
                            "display": "Alpha Primary",
                            "designation": [
                                { "language": "en", "value": "Alpha One" }
                            ],
                            "property": [
                                { "code": "baseGroup", "valueCode": "g1" },
                                { "code": "category", "valueString": "base-alpha" }
                            ],
                            "concept": [
                                {
                                    "code": "A1a",
                                    "display": "Alpha Leaf One",
                                    "property": [
                                        { "code": "baseGroup", "valueCode": "g1" },
                                        { "code": "category", "valueString": "leaf-a" }
                                    ]
                                },
                                {
                                    "code": "A1b",
                                    "display": "Alpha Leaf Two",
                                    "property": [
                                        { "code": "baseGroup", "valueCode": "g1" },
                                        { "code": "category", "valueString": "leaf-b" }
                                    ]
                                }
                            ]
                        },
                        {
                            "code": "B1",
                            "display": "Beta Secondary",
                            "property": [
                                { "code": "baseGroup", "valueCode": "g2" },
                                { "code": "category", "valueString": "base-beta" }
                            ],
                            "concept": [
                                {
                                    "code": "B1a",
                                    "display": "Beta Leaf Retired",
                                    "property": [
                                        { "code": "inactive", "valueBoolean": true },
                                        { "code": "status", "valueCode": "retired" },
                                        { "code": "baseGroup", "valueCode": "g2" }
                                    ]
                                }
                            ]
                        }
                    ]
                },
                {
                    "code": extra_code,
                    "display": extra_disp,
                    "property": [
                        { "code": "baseGroup", "valueCode": "g3" }
                    ]
                }
            ]
        })
    };

    let cs_v1 = make_cs("1.0", "V1ONLY", "Version One Exclusive");
    let cs_v2 = make_cs("2.0", "V2ONLY", "Version Two Exclusive");

    // Supplement A v1 (unversioned target, multilingual fr/de/nl, rich typed & multi-valued properties)
    let mut supp_a_prop_defs = vec![
        json!({ "code": "band", "uri": format!("urn:supx:prop:band:{tok}"), "type": "code" }),
        json!({ "code": "refCode", "uri": format!("urn:supx:prop:refCode:{tok}"), "type": "Coding" }),
        json!({ "code": "flagBool", "uri": format!("urn:supx:prop:flagBool:{tok}"), "type": "boolean" }),
        json!({ "code": "rankInt", "uri": format!("urn:supx:prop:rankInt:{tok}"), "type": "integer" }),
        json!({ "code": "reviewDate", "uri": format!("urn:supx:prop:reviewDate:{tok}"), "type": "dateTime" }),
        json!({ "code": "noteStr", "uri": format!("urn:supx:prop:noteStr:{tok}"), "type": "string" }),
        json!({ "code": "suppTarget", "uri": format!("urn:supx:prop:suppTarget:{tok}"), "type": "code" }),
        json!({ "code": "category", "uri": format!("urn:supx:prop:category:{tok}"), "type": "string" }),
    ];
    if !is_r3(rel) {
        supp_a_prop_defs.push(json!({
            "code": "scoreDec",
            "uri": format!("urn:supx:prop:scoreDec:{tok}"),
            "type": "decimal"
        }));
    }

    let mut a1_props_v1 = vec![
        json!({ "code": "band", "valueCode": "gold" }),
        json!({ "code": "band", "valueCode": "priority" }),
        json!({ "code": "refCode", "valueCoding": { "system": ADMIN_GENDER, "code": "female", "display": "Female" } }),
        json!({ "code": "refCode", "valueCoding": { "system": ADMIN_GENDER, "code": "male", "display": "Male" } }),
        json!({ "code": "flagBool", "valueBoolean": true }),
        json!({ "code": "rankInt", "valueInteger": 10 }),
        json!({ "code": "reviewDate", "valueDateTime": "2026-04-01T12:00:00Z" }),
        json!({ "code": "noteStr", "valueString": "alpha-note-v1" }),
        json!({ "code": "noteStr", "valueString": "alpha-second-note" }),
        json!({ "code": "suppTarget", "valueCode": "A1a" }),
        json!({ "code": "suppTarget", "valueCode": "B1" }),
        json!({ "code": "category", "valueString": "supp-alpha-override" }),
    ];
    if !is_r3(rel) {
        a1_props_v1.push(json!({ "code": "scoreDec", "valueDecimal": 9.75 }));
    }

    let supp_a_v1 = json!({
        "resourceType": "CodeSystem",
        "url": supp_a_url,
        "version": "1.0",
        "status": "active",
        "language": "fr",
        "content": "supplement",
        "supplements": base_url,
        "property": supp_a_prop_defs,
        "concept": [
            {
                "code": "A1",
                "display": "Alpha Primaire FR",
                "designation": [
                    {
                        "language": "fr",
                        "use": { "system": DESIG_USE_SYS, "code": "display" },
                        "value": "Alpha Principal V1"
                    },
                    {
                        "language": "de",
                        "value": "Alpha Primaer DE"
                    },
                    {
                        "language": "nl",
                        "value": "Alfa Primair NL"
                    }
                ],
                "property": a1_props_v1
            },
            {
                "code": "A1a",
                "display": "Feuille Alpha Un",
                "designation": [
                    { "language": "fr", "value": "Feuille Alpha Un Syn" },
                    { "language": "de", "value": "Alpha Blatt Eins" }
                ],
                "property": [
                    { "code": "band", "valueCode": "gold" },
                    { "code": "flagBool", "valueBoolean": false },
                    { "code": "rankInt", "valueInteger": 20 },
                    { "code": "noteStr", "valueString": "leaf-note-a1a" },
                    { "code": "suppTarget", "valueCode": "A1b" }
                ]
            },
            {
                "code": "A1b",
                "display": "Feuille Alpha Deux",
                "designation": [
                    { "language": "fr", "value": "Feuille Alpha Deux" },
                    { "language": "de", "value": "Alpha Blatt Zwei" }
                ],
                "property": [
                    { "code": "band", "valueCode": "silver" },
                    { "code": "rankInt", "valueInteger": 30 }
                ]
            },
            {
                "code": "B1",
                "display": "Beta Secondaire FR",
                "designation": [
                    { "language": "fr", "value": "Beta Secondaire" },
                    { "language": "es", "value": "Beta Secundario ES" }
                ],
                "property": [
                    { "code": "band", "valueCode": "bronze" },
                    { "code": "rankInt", "valueInteger": 40 },
                    { "code": "suppTarget", "valueCode": "A1" }
                ]
            }
        ]
    });

    // Supplement A v2 (different French display and shifted band values to test version pinning)
    let supp_a_v2 = json!({
        "resourceType": "CodeSystem",
        "url": supp_a_url,
        "version": "2.0",
        "status": "active",
        "language": "fr",
        "content": "supplement",
        "supplements": base_url,
        "property": supp_a_prop_defs,
        "concept": [
            {
                "code": "A1",
                "display": "Alpha Primaire V2 FR",
                "designation": [
                    { "language": "fr", "value": "Alpha Principal V2" },
                    { "language": "de", "value": "Alpha Primaer V2 DE" }
                ],
                "property": [
                    { "code": "band", "valueCode": "platinum" },
                    { "code": "rankInt", "valueInteger": 99 },
                    { "code": "noteStr", "valueString": "alpha-note-v2" }
                ]
            },
            {
                "code": "A1b",
                "display": "Feuille Alpha Deux V2",
                "property": [
                    { "code": "band", "valueCode": "gold" },
                    { "code": "rankInt", "valueInteger": 31 }
                ]
            },
            {
                "code": "B1",
                "display": "Beta Secondaire V2 FR",
                "property": [
                    { "code": "band", "valueCode": "silver" }
                ]
            }
        ]
    });

    // Supplement B (second independent supplement used for compose.exclude & multi-supplement stacking)
    let supp_b = json!({
        "resourceType": "CodeSystem",
        "url": supp_b_url,
        "version": "1.0",
        "status": "active",
        "language": "de",
        "content": "supplement",
        "supplements": base_url,
        "property": [
            { "code": "excludeFlag", "uri": format!("urn:supx:prop:excludeFlag:{tok}"), "type": "code" },
            { "code": "auditTag", "uri": format!("urn:supx:prop:auditTag:{tok}"), "type": "string" }
        ],
        "concept": [
            {
                "code": "A1a",
                "display": "Alpha Blatt Eins B",
                "designation": [
                    { "language": "de", "value": "Alpha Ausschluss Eins" }
                ],
                "property": [
                    { "code": "excludeFlag", "valueCode": "drop" },
                    { "code": "auditTag", "valueString": "flagged-a1a" }
                ]
            },
            {
                "code": "B1",
                "display": "Beta Sekundaer B",
                "designation": [
                    { "language": "de", "value": "Beta Behalten" }
                ],
                "property": [
                    { "code": "excludeFlag", "valueCode": "keep" },
                    { "code": "auditTag", "valueString": "verified-b1" }
                ]
            },
            {
                "code": "A1",
                "designation": [
                    { "language": "es", "value": "Alfa Primario ES" }
                ],
                "property": [
                    { "code": "excludeFlag", "valueCode": "keep" },
                    { "code": "auditTag", "valueString": "verified-a1" }
                ]
            }
        ]
    });

    // Supplement Override (overrides inactive / status / notSelectable on active & retired concepts)
    let supp_override = json!({
        "resourceType": "CodeSystem",
        "url": supp_override_url,
        "version": "1.0",
        "status": "active",
        "language": "fr",
        "content": "supplement",
        "supplements": base_url,
        "property": [
            { "code": "inactive", "uri": PROP_INACTIVE_URI, "type": "boolean" },
            { "code": "status", "uri": PROP_STATUS_URI, "type": "code" },
            { "code": "notSelectable", "uri": PROP_NOT_SELECTABLE_URI, "type": "boolean" },
            { "code": "overrideNote", "uri": format!("urn:supx:prop:overrideNote:{tok}"), "type": "string" }
        ],
        "concept": [
            {
                "code": "A1a",
                "designation": [
                    {
                        "language": "fr",
                        "use": { "system": DESIG_USE_SYS, "code": "display" },
                        "value": "Feuille Inactive Par Supplement"
                    }
                ],
                "property": [
                    { "code": "inactive", "valueBoolean": true },
                    { "code": "status", "valueCode": "retired" },
                    { "code": "overrideNote", "valueString": "made-inactive" }
                ]
            },
            {
                "code": "A1b",
                "designation": [
                    {
                        "language": "fr",
                        "use": { "system": SCT, "code": "900000000000013009" },
                        "value": "Feuille Non Selectionnable"
                    }
                ],
                "property": [
                    { "code": "notSelectable", "valueBoolean": true },
                    { "code": "overrideNote", "valueString": "made-abstract" }
                ]
            },
            {
                "code": "B1",
                "property": [
                    { "code": "status", "valueCode": "deprecated" },
                    { "code": "overrideNote", "valueString": "made-deprecated" }
                ]
            },
            {
                "code": "B1a",
                "property": [
                    { "code": "inactive", "valueBoolean": false },
                    { "code": "status", "valueCode": "active" },
                    { "code": "overrideNote", "valueString": "reactivated-by-supp" }
                ]
            }
        ]
    });

    InlineSuite {
        base_url,
        cs_v1,
        cs_v2,
        supp_a_url,
        supp_a_v1,
        supp_a_v2,
        supp_b_url,
        supp_b,
        supp_override_url,
        supp_override,
    }
}

/// Build two complementary SNOMED CT supplements (for filter intersection, exclude-by-supp-B,
/// inactive/notSelectable override, and SCG `$lookup`).
fn make_sct_supplements(rel: &str, tok: &str) -> (String, Value, String, Value) {
    let url_a = format!("http://example.org/fhir/{rel}/CodeSystem/supx-sct-a-{tok}");
    let url_b = format!("http://example.org/fhir/{rel}/CodeSystem/supx-sct-b-{tok}");

    let mut props_a = vec![
        json!({ "code": "triageBand", "uri": format!("urn:supx:sct:triageBand:{tok}"), "type": "code" }),
        json!({ "code": "inactive", "uri": PROP_INACTIVE_URI, "type": "boolean" }),
        json!({ "code": "notSelectable", "uri": PROP_NOT_SELECTABLE_URI, "type": "boolean" }),
        json!({ "code": "sctCoding", "uri": format!("urn:supx:sct:coding:{tok}"), "type": "Coding" }),
        json!({ "code": "priorityNum", "uri": format!("urn:supx:sct:priorityNum:{tok}"), "type": "integer" }),
    ];
    if !is_r3(rel) {
        props_a.push(json!({
            "code": "riskScore",
            "uri": format!("urn:supx:sct:riskScore:{tok}"),
            "type": "decimal"
        }));
    }

    let mut asthma_props = vec![
        json!({ "code": "triageBand", "valueCode": "urgent" }),
        json!({ "code": "triageBand", "valueCode": "respiratory" }),
        json!({ "code": "sctCoding", "valueCoding": { "system": ADMIN_GENDER, "code": "other", "display": "Other" } }),
        json!({ "code": "priorityNum", "valueInteger": 1 }),
    ];
    if !is_r3(rel) {
        asthma_props.push(json!({ "code": "riskScore", "valueDecimal": 4.25 }));
    }

    let supp_a = json!({
        "resourceType": "CodeSystem",
        "url": url_a,
        "version": "1.0",
        "status": "active",
        "language": "fr",
        "content": "supplement",
        "supplements": SCT,
        "property": props_a,
        "concept": [
            {
                "code": "195967001",
                "display": "Asthme Chronique Supx",
                "designation": [
                    { "language": "fr", "value": "Asthme Respiratoire Zest" },
                    { "language": "de", "value": "Asthma Bronchiale Supx" },
                    { "language": "nl", "value": "Astma Supx NL" }
                ],
                "property": asthma_props
            },
            {
                "code": "73211009",
                "display": "Diabete Sucre Supx",
                "designation": [
                    { "language": "fr", "value": "Diabete Mellitus Zest" },
                    { "language": "de", "value": "Diabetes Mellitus Supx" }
                ],
                "property": [
                    { "code": "triageBand", "valueCode": "urgent" },
                    { "code": "priorityNum", "valueInteger": 2 }
                ]
            },
            {
                "code": "233604007",
                "display": "Pneumonie Supx",
                "designation": [
                    { "language": "fr", "value": "Pneumonie Aigue Zest" }
                ],
                "property": [
                    { "code": "triageBand", "valueCode": "moderate" },
                    { "code": "notSelectable", "valueBoolean": true }
                ]
            },
            {
                "code": "22298006",
                "display": "Infarctus Myocarde Supx",
                "designation": [
                    { "language": "fr", "value": "Infarctus Zest" }
                ],
                "property": [
                    { "code": "triageBand", "valueCode": "urgent" },
                    { "code": "inactive", "valueBoolean": true }
                ]
            },
            {
                "code": "64572001",
                "display": "Maladie Generale Supx",
                "designation": [
                    { "language": "fr", "value": "Trouble Clinique Supx" },
                    { "language": "de", "value": "Krankheit Supx" }
                ],
                "property": [
                    { "code": "triageBand", "valueCode": "baseline" }
                ]
            },
            {
                "code": "64572001:363698007=39057004",
                "display": "Maladie Pulmonaire SCG Supx",
                "designation": [
                    { "language": "fr", "value": "Expression SCG Pulmonaire FR" }
                ],
                "property": [
                    { "code": "triageBand", "valueCode": "scg-direct" },
                    { "code": "priorityNum", "valueInteger": 77 }
                ]
            }
        ]
    });

    let supp_b = json!({
        "resourceType": "CodeSystem",
        "url": url_b,
        "version": "1.0",
        "status": "active",
        "language": "de",
        "content": "supplement",
        "supplements": SCT,
        "property": [
            { "code": "suppressReason", "uri": format!("urn:supx:sct:suppress:{tok}"), "type": "code" }
        ],
        "concept": [
            {
                "code": "73211009",
                "property": [
                    { "code": "suppressReason", "valueCode": "exclude-endo" }
                ]
            },
            {
                "code": "22298006",
                "property": [
                    { "code": "suppressReason", "valueCode": "exclude-cardio" }
                ]
            },
            {
                "code": "195967001",
                "property": [
                    { "code": "suppressReason", "valueCode": "retain" }
                ]
            }
        ]
    });

    (url_a, supp_a, url_b, supp_b)
}

/// Build two complementary LOINC supplements (including one that competes with global
/// `loinc-supplement-uz` and carries typed properties).
fn make_loinc_supplements(rel: &str, tok: &str) -> (String, Value, String, Value) {
    let url_a = format!("http://example.org/fhir/{rel}/CodeSystem/supx-loinc-a-{tok}");
    let url_b = format!("http://example.org/fhir/{rel}/CodeSystem/supx-loinc-b-{tok}");

    let mut props_a = vec![
        json!({ "code": "panelGroup", "uri": format!("urn:supx:loinc:panelGroup:{tok}"), "type": "code" }),
        json!({ "code": "fastingReq", "uri": format!("urn:supx:loinc:fastingReq:{tok}"), "type": "boolean" }),
        json!({ "code": "loincRank", "uri": format!("urn:supx:loinc:rank:{tok}"), "type": "integer" }),
        json!({ "code": "loincReviewed", "uri": format!("urn:supx:loinc:reviewed:{tok}"), "type": "dateTime" }),
        json!({ "code": "loincRef", "uri": format!("urn:supx:loinc:ref:{tok}"), "type": "Coding" }),
        json!({ "code": "inactive", "uri": PROP_INACTIVE_URI, "type": "boolean" }),
    ];
    if !is_r3(rel) {
        props_a.push(json!({
            "code": "costFactor",
            "uri": format!("urn:supx:loinc:costFactor:{tok}"),
            "type": "decimal"
        }));
    }

    let mut glu_props = vec![
        json!({ "code": "panelGroup", "valueCode": "chem" }),
        json!({ "code": "panelGroup", "valueCode": "metabolic" }),
        json!({ "code": "fastingReq", "valueBoolean": true }),
        json!({ "code": "loincRank", "valueInteger": 5 }),
        json!({ "code": "loincReviewed", "valueDateTime": "2026-03-15" }),
        json!({ "code": "loincRef", "valueCoding": { "system": ADMIN_GENDER, "code": "unknown", "display": "Unknown" } }),
    ];
    if !is_r3(rel) {
        glu_props.push(json!({ "code": "costFactor", "valueDecimal": 1.5 }));
    }

    let supp_a = json!({
        "resourceType": "CodeSystem",
        "url": url_a,
        "version": "1.0",
        "status": "active",
        "language": "fr",
        "content": "supplement",
        "supplements": LOINC,
        "property": props_a,
        "concept": [
            {
                "code": "2345-7",
                "display": "Glycemie Serique Supx",
                "designation": [
                    { "language": "fr", "value": "Glucose Serum Zest" },
                    { "language": "de", "value": "Glukose Serum Supx" },
                    { "language": "uz", "value": "Inline Glyukoza Supx UZ" }
                ],
                "property": glu_props
            },
            {
                "code": "4548-4",
                "display": "Hemoglobine A1c Supx",
                "designation": [
                    { "language": "fr", "value": "HbA1c Sang Zest" },
                    { "language": "de", "value": "HbA1c Blut Supx" }
                ],
                "property": [
                    { "code": "panelGroup", "valueCode": "chem" },
                    { "code": "fastingReq", "valueBoolean": false },
                    { "code": "loincRank", "valueInteger": 6 }
                ]
            },
            {
                "code": "718-7",
                "display": "Hemoglobine Sang Supx",
                "designation": [
                    { "language": "fr", "value": "Hemoglobine Zest" }
                ],
                "property": [
                    { "code": "panelGroup", "valueCode": "heme" },
                    { "code": "inactive", "valueBoolean": true }
                ]
            },
            {
                "code": "2160-0",
                "display": "Creatinine Serique Supx",
                "designation": [
                    { "language": "fr", "value": "Creatinine Zest" }
                ],
                "property": [
                    { "code": "panelGroup", "valueCode": "chem" },
                    { "code": "fastingReq", "valueBoolean": false }
                ]
            },
            {
                "code": "8310-5",
                "display": "Temperature Corporelle Supx",
                "designation": [
                    { "language": "fr", "value": "Temperature Zest" },
                    { "language": "uz", "value": "Tana Harorati Supx UZ" }
                ],
                "property": [
                    { "code": "panelGroup", "valueCode": "vitals" },
                    { "code": "loincRank", "valueInteger": 12 }
                ]
            }
        ]
    });

    let supp_b = json!({
        "resourceType": "CodeSystem",
        "url": url_b,
        "version": "1.0",
        "status": "active",
        "language": "de",
        "content": "supplement",
        "supplements": LOINC,
        "property": [
            { "code": "dropClass", "uri": format!("urn:supx:loinc:dropClass:{tok}"), "type": "code" }
        ],
        "concept": [
            {
                "code": "4548-4",
                "property": [
                    { "code": "dropClass", "valueCode": "omit-a1c" }
                ]
            },
            {
                "code": "2345-7",
                "property": [
                    { "code": "dropClass", "valueCode": "keep" }
                ]
            },
            {
                "code": "2160-0",
                "property": [
                    { "code": "dropClass", "valueCode": "keep" }
                ]
            }
        ]
    });

    (url_a, supp_a, url_b, supp_b)
}

/// Build RxNorm supplements for edition filter + supplement filter + exclude-by-supp-B.
fn make_rxnorm_supplements(rel: &str, tok: &str) -> (String, Value, String, Value) {
    let url_a = format!("http://example.org/fhir/{rel}/CodeSystem/supx-rx-a-{tok}");
    let url_b = format!("http://example.org/fhir/{rel}/CodeSystem/supx-rx-b-{tok}");

    let supp_a = json!({
        "resourceType": "CodeSystem",
        "url": url_a,
        "version": "1.0",
        "status": "active",
        "language": "fr",
        "content": "supplement",
        "supplements": RXNORM,
        "property": [
            { "code": "formularyTier", "uri": format!("urn:supx:rx:tier:{tok}"), "type": "code" }
        ],
        "concept": [
            {
                "code": "161",
                "display": "Paracetamol Supx",
                "designation": [
                    { "language": "fr", "value": "Paracetamol Analgesique Zest" }
                ],
                "property": [
                    { "code": "formularyTier", "valueCode": "tier1" }
                ]
            },
            {
                "code": "1191",
                "display": "Aspirine Supx",
                "designation": [
                    { "language": "fr", "value": "Acide Acetylsalicylique Zest" }
                ],
                "property": [
                    { "code": "formularyTier", "valueCode": "tier1" }
                ]
            },
            {
                "code": "5640",
                "display": "Ibuprofene Supx",
                "designation": [
                    { "language": "fr", "value": "Ibuprofene Antiinflammatoire Zest" }
                ],
                "property": [
                    { "code": "formularyTier", "valueCode": "tier2" }
                ]
            },
            {
                "code": "6809",
                "display": "Metformine Supx",
                "designation": [
                    { "language": "fr", "value": "Metformine Diabete Zest" }
                ],
                "property": [
                    { "code": "formularyTier", "valueCode": "tier1" }
                ]
            },
            {
                "code": "197361",
                "display": "Amlodipine Comprime Supx",
                "property": [
                    { "code": "formularyTier", "valueCode": "tier2" }
                ]
            }
        ]
    });

    let supp_b = json!({
        "resourceType": "CodeSystem",
        "url": url_b,
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": RXNORM,
        "property": [
            { "code": "rxHold", "uri": format!("urn:supx:rx:hold:{tok}"), "type": "code" }
        ],
        "concept": [
            {
                "code": "1191",
                "property": [
                    { "code": "rxHold", "valueCode": "blocked" }
                ]
            },
            {
                "code": "161",
                "property": [
                    { "code": "rxHold", "valueCode": "clear" }
                ]
            }
        ]
    });

    (url_a, supp_a, url_b, supp_b)
}

/// Build an ICD-11 MMS supplement targeting both stem/extension codes and a post-coordinated string.
fn make_icd11_supplement(rel: &str, tok: &str) -> (String, Value) {
    let url = format!("http://example.org/fhir/{rel}/CodeSystem/supx-icd11-{tok}");
    let supp = json!({
        "resourceType": "CodeSystem",
        "url": url,
        "version": "1.0",
        "status": "active",
        "language": "fr",
        "content": "supplement",
        "supplements": ICD11_MMS,
        "property": [
            { "code": "icdTag", "uri": format!("urn:supx:icd11:tag:{tok}"), "type": "code" },
            { "code": "icdRank", "uri": format!("urn:supx:icd11:rank:{tok}"), "type": "integer" }
        ],
        "concept": [
            {
                "code": "NA00.2",
                "display": "Contusion Superficielle Tete Supx",
                "designation": [
                    { "language": "fr", "value": "Contusion Tete FR" },
                    { "language": "de", "value": "Kopfprellung DE" }
                ],
                "property": [
                    { "code": "icdTag", "valueCode": "trauma-stem" },
                    { "code": "icdRank", "valueInteger": 11 }
                ]
            },
            {
                "code": "XK8G",
                "display": "Gauche Extension Supx",
                "designation": [
                    { "language": "fr", "value": "Lateralite Gauche FR" }
                ],
                "property": [
                    { "code": "icdTag", "valueCode": "ext-laterality" }
                ]
            },
            {
                "code": "NA00.2&XK8G",
                "display": "Contusion Tete Gauche PostCoord Supx",
                "designation": [
                    { "language": "fr", "value": "Contusion PostCoord FR" },
                    { "language": "es", "value": "Contusion PostCoord ES" }
                ],
                "property": [
                    { "code": "icdTag", "valueCode": "pc-direct" },
                    { "code": "icdRank", "valueInteger": 22 }
                ]
            },
            {
                "code": "1A00",
                "display": "Cholera Supx FR",
                "designation": [
                    { "language": "fr", "value": "Cholera Infectieux FR" }
                ],
                "property": [
                    { "code": "icdTag", "valueCode": "infectious-stem" }
                ]
            }
        ]
    });
    (url, supp)
}

// ---------------------------------------------------------------------------
// Axis 1: valueset-expansion-parameter compose extensions + useSupplement
// ---------------------------------------------------------------------------

fn gen_axis1_vsep_and_usesupp(
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    for iter in 0..scale {
        let tok = rand_tok(rng);
        let suite = make_inline_suite(rel, &tok);
        let ext_url = if (iter + rng.gen_range(2)).is_multiple_of(2) {
            EXT_EXP_PARAM_HL7
        } else {
            EXT_EXP_PARAM_TOOLS
        };
        let unknown_supp = format!("http://example.org/fhir/{rel}/CodeSystem/supx-missing-{tok}");

        // 1A: VSEP carrying useSupplement + displayLanguage + property + includeDesignations + activeOnly + excludeNotForUI
        // crossed with caller overrides, valueset-supplement extension, and stacked/conflicting/missing supplements.
        let combos: &[(&str, bool, bool, bool, &str)] = &[
            ("vsep-only-supp-a", false, false, false, "none"),
            ("vsep-plus-caller-matching", true, false, false, "match"),
            (
                "vsep-plus-caller-second-supp",
                true,
                false,
                false,
                "stack-b",
            ),
            (
                "vsep-vs-caller-version-conflict",
                true,
                false,
                false,
                "conflict-ver",
            ),
            ("vsep-plus-vs-ext-stacked", false, true, false, "stack-b"),
            (
                "vsep-plus-override-activeonly-ui",
                false,
                true,
                true,
                "override",
            ),
            (
                "vsep-unknown-supp-with-valid",
                true,
                false,
                false,
                "unknown-vsep",
            ),
            (
                "vsep-valid-caller-unknown",
                true,
                false,
                false,
                "unknown-caller",
            ),
        ];

        for (c_idx, &(label, with_caller_supp, with_vs_ext, use_override, mode)) in
            combos.iter().enumerate()
        {
            let as_xml = (iter + c_idx + rng.gen_range(2)).is_multiple_of(3);
            let vsep_lang = *pick(rng, &["fr", "de", "nl", "es"]);
            let caller_lang = *pick(rng, &["de", "en", "fr"]);
            let override_caller_flags = rng.gen_bool(1, 2);

            let mut compose_exts = vec![
                vsep_ext(ext_url, "displayLanguage", "valueCode", json!(vsep_lang)),
                vsep_ext(ext_url, "property", "valueCode", json!("band")),
                vsep_ext(ext_url, "includeDesignations", "valueBoolean", json!(true)),
                vsep_ext(
                    ext_url,
                    "activeOnly",
                    "valueBoolean",
                    json!(use_override || rng.gen_bool(1, 2)),
                ),
                vsep_ext(
                    ext_url,
                    "excludeNotForUI",
                    "valueBoolean",
                    json!(use_override || rng.gen_bool(1, 2)),
                ),
            ];

            match mode {
                "unknown-vsep" => {
                    compose_exts.push(vsep_use_supp(rel, ext_url, &unknown_supp));
                    compose_exts.push(vsep_use_supp(
                        rel,
                        ext_url,
                        &format!("{}|1.0", suite.supp_a_url),
                    ));
                }
                "override" => {
                    compose_exts.push(vsep_use_supp(rel, ext_url, &suite.supp_override_url));
                    compose_exts.push(vsep_ext(
                        ext_url,
                        "property",
                        "valueCode",
                        json!("overrideNote"),
                    ));
                }
                _ => {
                    compose_exts.push(vsep_use_supp(
                        rel,
                        ext_url,
                        &format!("{}|1.0", suite.supp_a_url),
                    ));
                }
            }

            let mut vs_exts = Vec::new();
            if with_vs_ext {
                if use_override {
                    vs_exts.push(vs_supp_ext(rel, &suite.supp_a_url));
                } else {
                    vs_exts.push(vs_supp_ext(rel, &suite.supp_b_url));
                }
            }

            let vs_url = format!("http://example.org/fhir/{rel}/ValueSet/supx-a1-{tok}-{c_idx}");
            let mut vs_obj = json!({
                "resourceType": "ValueSet",
                "url": vs_url,
                "version": "1.0",
                "status": "active",
                "compose": {
                    "extension": compose_exts,
                    "include": [
                        {
                            "system": suite.base_url,
                            "version": "1.0"
                        }
                    ]
                }
            });
            if !vs_exts.is_empty() {
                vs_obj["extension"] = Value::Array(vs_exts);
            }

            let build_tx = || {
                vec![
                    p_res("tx-resource", suite.cs_v1.clone()),
                    p_res("tx-resource", suite.supp_a_v1.clone()),
                    p_res("tx-resource", suite.supp_a_v2.clone()),
                    p_res("tx-resource", suite.supp_b.clone()),
                    p_res("tx-resource", suite.supp_override.clone()),
                ]
            };

            let mut exp_ps = vec![p_res("valueSet", vs_obj.clone())];
            exp_ps.extend(build_tx());

            if with_caller_supp {
                match mode {
                    "match" => exp_ps.push(p_canon_rel(
                        rel,
                        "useSupplement",
                        format!("{}|1.0", suite.supp_a_url),
                    )),
                    "stack-b" => exp_ps.push(p_canon_rel(rel, "useSupplement", &suite.supp_b_url)),
                    "conflict-ver" => exp_ps.push(p_canon_rel(
                        rel,
                        "useSupplement",
                        format!("{}|2.0", suite.supp_a_url),
                    )),
                    "unknown-caller" => {
                        exp_ps.push(p_canon_rel(rel, "useSupplement", &unknown_supp))
                    }
                    "unknown-vsep" => {
                        exp_ps.push(p_canon_rel(rel, "useSupplement", &suite.supp_b_url))
                    }
                    _ => {}
                }
            }
            if override_caller_flags {
                exp_ps.push(p_code("displayLanguage", caller_lang));
                exp_ps.push(p_code("property", "auditTag"));
                exp_ps.push(p_bool("includeDesignations", false));
                exp_ps.push(p_bool("activeOnly", false));
                exp_ps.push(p_bool("excludeNotForUI", false));
            }

            cases.push(emit_case(
                next_id(),
                format!("a1-expand-{label}"),
                rel,
                "/ValueSet/$expand",
                params(exp_ps),
                as_xml,
                &[],
            ));

            // Matching $validate-code on the same VSEP ValueSet!
            let test_code = *pick(rng, &["A1", "A1a", "A1b", "B1", "B1a", "ROOT"]);
            let test_disp = match (test_code, vsep_lang) {
                ("A1", "fr") => "Alpha Primaire FR",
                ("A1", "de") => "Alpha Primaer DE",
                ("A1", "nl") => "Alfa Primair NL",
                ("A1a", "fr") => "Feuille Alpha Un",
                _ => "Alpha Primary",
            };
            let mut vc_ps = vec![
                p_res("valueSet", vs_obj),
                p_uri("system", &suite.base_url),
                p_code("code", test_code),
                p_str("display", test_disp),
            ];
            vc_ps.extend(build_tx());
            if with_caller_supp {
                match mode {
                    "match" => vc_ps.push(p_canon_rel(
                        rel,
                        "useSupplement",
                        format!("{}|1.0", suite.supp_a_url),
                    )),
                    "stack-b" => vc_ps.push(p_canon_rel(rel, "useSupplement", &suite.supp_b_url)),
                    "conflict-ver" => vc_ps.push(p_canon_rel(
                        rel,
                        "useSupplement",
                        format!("{}|2.0", suite.supp_a_url),
                    )),
                    "unknown-caller" => {
                        vc_ps.push(p_canon_rel(rel, "useSupplement", &unknown_supp))
                    }
                    _ => {}
                }
            }
            if override_caller_flags {
                vc_ps.push(p_code("displayLanguage", caller_lang));
                vc_ps.push(p_bool("activeOnly", false));
            }
            cases.push(emit_case(
                next_id(),
                format!("a1-vc-{label}"),
                rel,
                "/ValueSet/$validate-code",
                params(vc_ps),
                !as_xml && rng.gen_bool(1, 3),
                &[],
            ));
        }

        // 1B: VSEP on an edition ValueSet (LOINC & SNOMED) with filter + useSupplement + property=*
        let (sct_a_url, sct_a, _, _) = make_sct_supplements(rel, &tok);
        let vs_sct_vsep = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/{rel}/ValueSet/supx-a1-sct-{tok}"),
            "status": "active",
            "compose": {
                "extension": [
                    vsep_use_supp(rel, EXT_EXP_PARAM_HL7, &sct_a_url),
                    vsep_ext(EXT_EXP_PARAM_HL7, "displayLanguage", "valueCode", json!("fr")),
                    vsep_ext(EXT_EXP_PARAM_HL7, "property", "valueCode", json!("*")),
                    vsep_ext(EXT_EXP_PARAM_HL7, "includeDesignations", "valueBoolean", json!(true)),
                    vsep_ext(EXT_EXP_PARAM_HL7, "activeOnly", "valueBoolean", json!(true)),
                    vsep_ext(EXT_EXP_PARAM_HL7, "excludeNotForUI", "valueBoolean", json!(true)),
                ],
                "include": [{
                    "system": SCT,
                    "concept": [
                        { "code": "195967001" },
                        { "code": "73211009" },
                        { "code": "233604007" },
                        { "code": "22298006" }
                    ]
                }]
            }
        });
        cases.push(emit_case(
            next_id(),
            "a1-expand-sct-vsep-all-flags",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_sct_vsep.clone()),
                p_res("tx-resource", sct_a.clone()),
            ]),
            rng.gen_bool(1, 3),
            &[],
        ));
        cases.push(emit_case(
            next_id(),
            "a1-vc-sct-vsep-activeonly-override",
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", vs_sct_vsep),
                p_uri("system", SCT),
                p_code("code", *pick(rng, &["195967001", "22298006", "233604007"])),
                p_str("display", "Asthme Chronique Supx"),
                p_res("tx-resource", sct_a),
            ]),
            rng.gen_bool(1, 3),
            &[],
        ));
    }
}

// ---------------------------------------------------------------------------
// Axis 2: Multi-level Grouping ValueSets + Supplements
// ---------------------------------------------------------------------------

fn gen_axis2_grouping_vs_supplements(
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    for iter in 0..scale {
        let tok = rand_tok(rng);
        let suite = make_inline_suite(rel, &tok);
        let (sct_a_url, sct_a, sct_b_url, sct_b) = make_sct_supplements(rel, &tok);

        let leaf_a_url = format!("http://example.org/fhir/{rel}/ValueSet/supx-g-leaf-a-{tok}");
        let leaf_b_url = format!("http://example.org/fhir/{rel}/ValueSet/supx-g-leaf-b-{tok}");
        let leaf_vsep_url =
            format!("http://example.org/fhir/{rel}/ValueSet/supx-g-leaf-vsep-{tok}");
        let excl_child_url = format!("http://example.org/fhir/{rel}/ValueSet/supx-g-excl-{tok}");
        let mid_url = format!("http://example.org/fhir/{rel}/ValueSet/supx-g-mid-{tok}");

        // Leaf A: version-pinned supp A v1 (`band=gold`)
        let leaf_a = json!({
            "resourceType": "ValueSet",
            "url": leaf_a_url,
            "version": "1.0",
            "status": "active",
            "extension": [vs_supp_ext(rel, format!("{}|1.0", suite.supp_a_url))],
            "compose": {
                "include": [{
                    "system": suite.base_url,
                    "version": "1.0",
                    "filter": [{ "property": "band", "op": "=", "value": "gold" }]
                }]
            }
        });

        // Leaf B: version-pinned supp A v2 (`band in gold,platinum`)
        let leaf_b = json!({
            "resourceType": "ValueSet",
            "url": leaf_b_url,
            "version": "1.0",
            "status": "active",
            "extension": [vs_supp_ext(rel, format!("{}|2.0", suite.supp_a_url))],
            "compose": {
                "include": [{
                    "system": suite.base_url,
                    "version": "1.0",
                    "filter": [{ "property": "band", "op": "in", "value": "gold,platinum" }]
                }]
            }
        });

        // Leaf VSEP: child VS declaring valueset-expansion-parameter (useSupplement + displayLanguage + activeOnly)
        let leaf_vsep = json!({
            "resourceType": "ValueSet",
            "url": leaf_vsep_url,
            "version": "1.0",
            "status": "active",
            "compose": {
                "extension": [
                    vsep_use_supp(rel, EXT_EXP_PARAM_HL7, &suite.supp_override_url),
                    vsep_ext(EXT_EXP_PARAM_HL7, "displayLanguage", "valueCode", json!("fr")),
                    vsep_ext(EXT_EXP_PARAM_HL7, "activeOnly", "valueBoolean", json!(true)),
                    vsep_ext(EXT_EXP_PARAM_HL7, "property", "valueCode", json!("overrideNote")),
                ],
                "include": [{
                    "system": suite.base_url,
                    "version": "1.0",
                    "concept": [
                        { "code": "A1" },
                        { "code": "A1a" },
                        { "code": "A1b" },
                        { "code": "B1" }
                    ]
                }]
            }
        });

        // Exclude child: uses Supplement B (`excludeFlag=drop`)
        let excl_child = json!({
            "resourceType": "ValueSet",
            "url": excl_child_url,
            "version": "1.0",
            "status": "active",
            "extension": [vs_supp_ext(rel, &suite.supp_b_url)],
            "compose": {
                "include": [{
                    "system": suite.base_url,
                    "version": "1.0",
                    "filter": [{ "property": "excludeFlag", "op": "=", "value": "drop" }]
                }]
            }
        });

        // Mid-level grouping VS (level 2): imports leaf_a & leaf_vsep, excludes excl_child, adds supp_b ext
        let mid_vs = json!({
            "resourceType": "ValueSet",
            "url": mid_url,
            "version": "1.0",
            "status": "active",
            "extension": [vs_supp_ext(rel, &suite.supp_b_url)],
            "compose": {
                "include": [
                    { "valueSet": [leaf_a_url] },
                    { "valueSet": [leaf_vsep_url] }
                ],
                "exclude": [
                    { "valueSet": [excl_child_url] }
                ]
            }
        });

        // Outer trees (2-level and 3-level):
        // Tree 1: Outer with supp A v2 importing Leaf A (supp A v1) + Leaf B (supp A v2) — version clash across tree!
        let outer_clash_url = format!("http://example.org/fhir/{rel}/ValueSet/supx-g-clash-{tok}");
        let outer_clash = json!({
            "resourceType": "ValueSet",
            "url": outer_clash_url,
            "version": "1.0",
            "status": "active",
            "extension": [vs_supp_ext(rel, format!("{}|2.0", suite.supp_a_url))],
            "compose": {
                "include": [
                    { "valueSet": [leaf_a_url] },
                    { "valueSet": [leaf_b_url] }
                ]
            }
        });

        // Tree 2: 2-level Intersection (`include: [{ valueSet: [leaf_a, leaf_vsep] }]`) with outer supp B
        let outer_inter_url = format!("http://example.org/fhir/{rel}/ValueSet/supx-g-inter-{tok}");
        let outer_inter = json!({
            "resourceType": "ValueSet",
            "url": outer_inter_url,
            "version": "1.0",
            "status": "active",
            "extension": [vs_supp_ext(rel, &suite.supp_b_url)],
            "compose": {
                "include": [
                    { "valueSet": [leaf_a_url, leaf_vsep_url] }
                ]
            }
        });

        // Tree 3: 3-level tree (`outer_3lvl -> mid_vs -> leaf_a, leaf_vsep, excl_child`) with outer VSEP + caller useSupplement
        let outer_3lvl_url = format!("http://example.org/fhir/{rel}/ValueSet/supx-g-3lvl-{tok}");
        let outer_3lvl = json!({
            "resourceType": "ValueSet",
            "url": outer_3lvl_url,
            "version": "1.0",
            "status": "active",
            "extension": [vs_supp_ext(rel, format!("{}|1.0", suite.supp_a_url))],
            "compose": {
                "extension": [
                    vsep_ext(EXT_EXP_PARAM_TOOLS, "displayLanguage", "valueCode", json!("de")),
                    vsep_ext(EXT_EXP_PARAM_TOOLS, "property", "valueCode", json!("band")),
                    vsep_ext(EXT_EXP_PARAM_TOOLS, "property", "valueCode", json!("auditTag")),
                ],
                "include": [
                    { "valueSet": [mid_url] }
                ]
            }
        });

        // Tree 4: 2-level SNOMED grouping VS where child filters on supp A (`triageBand=urgent`)
        // and outer excludes a child filtering on supp B (`suppressReason=exclude-endo`)
        let sct_child_inc_url =
            format!("http://example.org/fhir/{rel}/ValueSet/supx-g-sct-inc-{tok}");
        let sct_child_exc_url =
            format!("http://example.org/fhir/{rel}/ValueSet/supx-g-sct-exc-{tok}");
        let sct_child_inc = json!({
            "resourceType": "ValueSet",
            "url": sct_child_inc_url,
            "status": "active",
            "extension": [vs_supp_ext(rel, &sct_a_url)],
            "compose": {
                "include": [{
                    "system": SCT,
                    "filter": [
                        { "property": "concept", "op": "is-a", "value": "404684003" },
                        { "property": "triageBand", "op": "=", "value": "urgent" }
                    ]
                }]
            }
        });
        let sct_child_exc = json!({
            "resourceType": "ValueSet",
            "url": sct_child_exc_url,
            "status": "active",
            "extension": [vs_supp_ext(rel, &sct_b_url)],
            "compose": {
                "include": [{
                    "system": SCT,
                    "filter": [
                        { "property": "suppressReason", "op": "=", "value": "exclude-endo" }
                    ]
                }]
            }
        });
        let outer_sct = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/{rel}/ValueSet/supx-g-sct-root-{tok}"),
            "status": "active",
            "compose": {
                "include": [{ "valueSet": [sct_child_inc_url] }],
                "exclude": [{ "valueSet": [sct_child_exc_url] }]
            }
        });

        let common_tx = || {
            vec![
                p_res("tx-resource", suite.cs_v1.clone()),
                p_res("tx-resource", suite.supp_a_v1.clone()),
                p_res("tx-resource", suite.supp_a_v2.clone()),
                p_res("tx-resource", suite.supp_b.clone()),
                p_res("tx-resource", suite.supp_override.clone()),
                p_res("tx-resource", leaf_a.clone()),
                p_res("tx-resource", leaf_b.clone()),
                p_res("tx-resource", leaf_vsep.clone()),
                p_res("tx-resource", excl_child.clone()),
                p_res("tx-resource", mid_vs.clone()),
            ]
        };

        for (t_idx, (label, root_vs, probe_code, probe_disp, pass_caller_supp)) in [
            (
                "2lvl-version-clash",
                &outer_clash,
                "A1",
                "Alpha Primaire V2 FR",
                false,
            ),
            (
                "2lvl-version-clash-caller-v1",
                &outer_clash,
                "A1b",
                "Feuille Alpha Deux V2",
                true,
            ),
            (
                "2lvl-intersect-child-vsep",
                &outer_inter,
                "A1a",
                "Feuille Alpha Un",
                false,
            ),
            (
                "3lvl-chain-excl-supp-b",
                &outer_3lvl,
                "A1a",
                "Alpha Blatt Eins",
                false,
            ),
            (
                "3lvl-chain-surviving",
                &outer_3lvl,
                "A1",
                "Alpha Primaer DE",
                true,
            ),
        ]
        .iter()
        .enumerate()
        {
            let as_xml = (iter + t_idx + rng.gen_range(2)).is_multiple_of(3);
            let lang = *pick(rng, &["fr", "de", "en", "es"]);

            let mut exp_ps = vec![
                p_res("valueSet", (*root_vs).clone()),
                p_code("displayLanguage", lang),
                p_code("property", "*"),
                p_bool("includeDesignations", true),
            ];
            if *pass_caller_supp {
                exp_ps.push(p_canon_rel(
                    rel,
                    "useSupplement",
                    format!("{}|1.0", suite.supp_a_url),
                ));
            }
            exp_ps.extend(common_tx());
            cases.push(emit_case(
                next_id(),
                format!("a2-expand-{label}"),
                rel,
                "/ValueSet/$expand",
                params(exp_ps),
                as_xml,
                &[],
            ));

            // $validate-code with Coding / CodeableConcept / plain code+display
            let mut vc_ps = vec![
                p_res("valueSet", (*root_vs).clone()),
                p_code("displayLanguage", lang),
            ];
            if (iter + t_idx).is_multiple_of(2) {
                vc_ps.push(p_coding(
                    "coding",
                    json!({
                        "system": suite.base_url,
                        "version": "1.0",
                        "code": probe_code,
                        "display": probe_disp
                    }),
                ));
            } else {
                vc_ps.push(p_cc(
                    "codeableConcept",
                    json!({
                        "coding": [
                            {
                                "system": suite.base_url,
                                "code": probe_code,
                                "display": probe_disp
                            },
                            {
                                "system": ADMIN_GENDER,
                                "code": "male"
                            }
                        ],
                        "text": probe_disp
                    }),
                ));
            }
            if *pass_caller_supp {
                vc_ps.push(p_canon_rel(
                    rel,
                    "useSupplement",
                    format!("{}|1.0", suite.supp_a_url),
                ));
            }
            vc_ps.extend(common_tx());
            cases.push(emit_case(
                next_id(),
                format!("a2-vc-{label}"),
                rel,
                "/ValueSet/$validate-code",
                params(vc_ps),
                !as_xml && rng.gen_bool(1, 3),
                &[],
            ));
        }

        // SNOMED 2-level grouping VS with child supp A + excluded child supp B
        let sct_tx = vec![
            p_res("tx-resource", sct_a.clone()),
            p_res("tx-resource", sct_b.clone()),
            p_res("tx-resource", sct_child_inc.clone()),
            p_res("tx-resource", sct_child_exc.clone()),
        ];
        let mut sct_exp = vec![
            p_res("valueSet", outer_sct.clone()),
            p_code("displayLanguage", "fr"),
            p_code("property", "triageBand"),
            p_int("count", 10),
        ];
        sct_exp.extend(sct_tx.clone());
        cases.push(emit_case(
            next_id(),
            "a2-expand-sct-grouping-supp-excl",
            rel,
            "/ValueSet/$expand",
            params(sct_exp),
            rng.gen_bool(1, 3),
            &[],
        ));

        for (code, tag) in [
            ("195967001", "included"),
            ("73211009", "excluded-by-supp-b"),
        ] {
            let mut sct_vc = vec![
                p_res("valueSet", outer_sct.clone()),
                p_uri("system", SCT),
                p_code("code", code),
                p_code("displayLanguage", "fr"),
            ];
            sct_vc.extend(sct_tx.clone());
            cases.push(emit_case(
                next_id(),
                format!("a2-vc-sct-grouping-{tag}"),
                rel,
                "/ValueSet/$validate-code",
                params(sct_vc),
                rng.gen_bool(1, 3),
                &[],
            ));
        }
    }
}

// ---------------------------------------------------------------------------
// Axis 3: Cross-Cutting Supplement Filters, Excludes, VCL & Property Overrides
// ---------------------------------------------------------------------------

fn gen_axis3_filters_excludes_vcl_overrides(
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    for iter in 0..scale {
        let tok = rand_tok(rng);
        let suite = make_inline_suite(rel, &tok);
        let (sct_a_url, sct_a, sct_b_url, sct_b) = make_sct_supplements(rel, &tok);
        let (loinc_a_url, loinc_a, loinc_b_url, loinc_b) = make_loinc_supplements(rel, &tok);
        let (rx_a_url, rx_a, rx_b_url, rx_b) = make_rxnorm_supplements(rel, &tok);

        // -------------------------------------------------------------------
        // 3A: Intersecting edition filters (SNOMED ECL, LOINC axis, RxNorm)
        //     with supplement property filters & supplement text search (`filter=`)
        // -------------------------------------------------------------------

        // 3A.1 SNOMED ECL + supplement property filter + exclude on supp B + text filter
        let sct_ecl_expr = *pick(
            rng,
            &[
                "<< 404684003",
                "<< 64572001",
                "195967001 OR 73211009 OR 233604007 OR 22298006",
            ],
        );
        let sct_supp_op = *pick(
            rng,
            &[
                ("eq", "=", "urgent"),
                ("in", "in", "urgent,moderate"),
                ("regex", "regex", "urg.*|mod.*"),
                ("exists", "exists", "true"),
            ],
        );
        let vs_sct_x = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/{rel}/ValueSet/supx-a3-sct-ecl-{tok}"),
            "status": "active",
            "extension": [
                vs_supp_ext(rel, &sct_a_url),
                vs_supp_ext(rel, &sct_b_url),
            ],
            "compose": {
                "include": [{
                    "system": SCT,
                    "filter": [
                        { "property": "constraint", "op": "=", "value": sct_ecl_expr },
                        { "property": "triageBand", "op": sct_supp_op.1, "value": sct_supp_op.2 }
                    ]
                }],
                "exclude": [{
                    "system": SCT,
                    "filter": [
                        { "property": "suppressReason", "op": "in", "value": "exclude-endo,exclude-cardio" }
                    ]
                }]
            }
        });
        let sct_text = *pick(rng, &["Zest", "Asthme", "asthma"]);
        cases.push(emit_case(
            next_id(),
            format!("a3-sct-ecl-supp-excl-expand-{}", sct_supp_op.0),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_sct_x.clone()),
                p_code("displayLanguage", "fr"),
                p_code("property", "triageBand"),
                p_int("count", 10),
                p_res("tx-resource", sct_a.clone()),
                p_res("tx-resource", sct_b.clone()),
            ]),
            rng.gen_bool(1, 3),
            &[],
        ));
        cases.push(emit_case(
            next_id(),
            "a3-sct-ecl-supp-text-filter",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_sct_x.clone()),
                p_str("filter", sct_text),
                p_code("displayLanguage", "fr"),
                p_int("count", 10),
                p_res("tx-resource", sct_a.clone()),
                p_res("tx-resource", sct_b.clone()),
            ]),
            rng.gen_bool(1, 3),
            &[],
        ));
        for (code, tag) in [("195967001", "keep"), ("73211009", "excl-supp-b")] {
            cases.push(emit_case(
                next_id(),
                format!("a3-sct-ecl-supp-excl-vc-{tag}"),
                rel,
                "/ValueSet/$validate-code",
                params(vec![
                    p_res("valueSet", vs_sct_x.clone()),
                    p_uri("system", SCT),
                    p_code("code", code),
                    p_res("tx-resource", sct_a.clone()),
                    p_res("tx-resource", sct_b.clone()),
                ]),
                false,
                &[],
            ));
        }

        // 3A.2 LOINC axis filter (STATUS/SCALE_TYP/CLASS) + supplement property + exclude supp B + text filter
        let loinc_axis = *pick(
            rng,
            &[
                ("STATUS", "=", "ACTIVE"),
                ("SCALE_TYP", "=", "Qn"),
                ("CLASS", "in", "CHEM,HEM/BC"),
            ],
        );
        let vs_loinc_x = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/{rel}/ValueSet/supx-a3-loinc-{tok}"),
            "status": "active",
            "extension": [
                vs_supp_ext(rel, &loinc_a_url),
                vs_supp_ext(rel, &loinc_b_url),
            ],
            "compose": {
                "include": [{
                    "system": LOINC,
                    "filter": [
                        { "property": loinc_axis.0, "op": loinc_axis.1, "value": loinc_axis.2 },
                        { "property": "panelGroup", "op": "in", "value": "chem,heme" }
                    ]
                }],
                "exclude": [{
                    "system": LOINC,
                    "filter": [
                        { "property": "dropClass", "op": "=", "value": "omit-a1c" }
                    ]
                }]
            }
        });
        let loinc_text = *pick(rng, &["Glycemie", "Zest", "glyukoza", "Glucose"]);
        let loinc_lang = *pick(rng, &["fr", "uz", "en"]);
        cases.push(emit_case(
            next_id(),
            "a3-loinc-axis-supp-excl-expand",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_loinc_x.clone()),
                p_code("displayLanguage", loinc_lang),
                p_code("property", "panelGroup"),
                p_int("count", 10),
                p_res("tx-resource", loinc_a.clone()),
                p_res("tx-resource", loinc_b.clone()),
            ]),
            rng.gen_bool(1, 3),
            &[],
        ));
        cases.push(emit_case(
            next_id(),
            "a3-loinc-axis-supp-text-filter",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_loinc_x.clone()),
                p_str("filter", loinc_text),
                p_code("displayLanguage", loinc_lang),
                p_int("count", 10),
                p_res("tx-resource", loinc_a.clone()),
                p_res("tx-resource", loinc_b.clone()),
            ]),
            rng.gen_bool(1, 3),
            &[],
        ));
        cases.push(emit_case(
            next_id(),
            "a3-loinc-axis-supp-excl-vc",
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", vs_loinc_x),
                p_uri("system", LOINC),
                p_code("code", *pick(rng, &["2345-7", "4548-4", "718-7"])),
                p_res("tx-resource", loinc_a),
                p_res("tx-resource", loinc_b),
            ]),
            false,
            &[],
        ));

        // 3A.3 RxNorm TTY filter + supplement property + exclude on supp B + text filter
        let vs_rx_x = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/{rel}/ValueSet/supx-a3-rx-{tok}"),
            "status": "active",
            "extension": [
                vs_supp_ext(rel, &rx_a_url),
                vs_supp_ext(rel, &rx_b_url),
            ],
            "compose": {
                "include": [{
                    "system": RXNORM,
                    "filter": [
                        { "property": "TTY", "op": "in", "value": "IN,SCD" },
                        { "property": "formularyTier", "op": "=", "value": "tier1" }
                    ]
                }],
                "exclude": [{
                    "system": RXNORM,
                    "filter": [
                        { "property": "rxHold", "op": "=", "value": "blocked" }
                    ]
                }]
            }
        });
        cases.push(emit_case(
            next_id(),
            "a3-rxnorm-tty-supp-excl-expand",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_rx_x.clone()),
                p_code("displayLanguage", "fr"),
                p_code("property", "formularyTier"),
                p_int("count", 10),
                p_res("tx-resource", rx_a.clone()),
                p_res("tx-resource", rx_b.clone()),
            ]),
            rng.gen_bool(1, 3),
            &[],
        ));
        cases.push(emit_case(
            next_id(),
            "a3-rxnorm-tty-supp-text-filter",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_rx_x.clone()),
                p_str("filter", *pick(rng, &["Paracetamol", "Zest", "metformin"])),
                p_code("displayLanguage", "fr"),
                p_int("count", 10),
                p_res("tx-resource", rx_a.clone()),
                p_res("tx-resource", rx_b.clone()),
            ]),
            false,
            &[],
        ));
        cases.push(emit_case(
            next_id(),
            "a3-rxnorm-tty-supp-excl-vc",
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", vs_rx_x),
                p_uri("system", RXNORM),
                p_code("code", *pick(rng, &["161", "1191", "6809"])),
                p_res("tx-resource", rx_a),
                p_res("tx-resource", rx_b),
            ]),
            false,
            &[],
        ));

        // -------------------------------------------------------------------
        // 3B: VCL `of` (`v.p`) and `^` filters reading supplement properties
        // -------------------------------------------------------------------
        let vs_bands_url = format!("http://example.org/fhir/{rel}/ValueSet/supx-vcl-bands-{tok}");
        let vs_bands = json!({
            "resourceType": "ValueSet",
            "url": vs_bands_url,
            "status": "active",
            "compose": {
                "include": [{
                    "system": format!("urn:supx:vcl:bands:{tok}"),
                    "concept": [
                        { "code": "gold" },
                        { "code": "silver" }
                    ]
                }]
            }
        });
        let cs_bands = json!({
            "resourceType": "CodeSystem",
            "url": format!("urn:supx:vcl:bands:{tok}"),
            "status": "active",
            "content": "complete",
            "concept": [
                { "code": "gold", "display": "Gold Band" },
                { "code": "silver", "display": "Silver Band" },
                { "code": "bronze", "display": "Bronze Band" }
            ]
        });
        let vs_supp_ref_url =
            format!("http://example.org/fhir/{rel}/ValueSet/supx-vcl-suppref-{tok}");
        let vs_supp_ref = json!({
            "resourceType": "ValueSet",
            "url": vs_supp_ref_url,
            "status": "active",
            "extension": [vs_supp_ext(rel, format!("{}|1.0", suite.supp_a_url))],
            "compose": {
                "include": [{
                    "system": suite.base_url,
                    "filter": [{ "property": "band", "op": "=", "value": "gold" }]
                }]
            }
        });

        let vcl_exprs: Vec<(&str, String, &str)> = vec![
            (
                "vcl-of-code-supp-prop",
                format!("({})({{A1}}.suppTarget)", suite.base_url),
                "A1a",
            ),
            (
                "vcl-of-list-supp-prop",
                format!("({})({{A1;A1a}}.suppTarget)", suite.base_url),
                "A1b",
            ),
            (
                "vcl-in-list-supp-prop",
                format!("({})(band^{{gold,silver}})", suite.base_url),
                "A1",
            ),
            (
                "vcl-not-in-supp-prop",
                format!("({})(baseGroup=g1,band~^{{silver}})", suite.base_url),
                "A1",
            ),
            (
                "vcl-in-vs-supp-prop",
                format!("({})(band^{vs_bands_url})", suite.base_url),
                "A1b",
            ),
            (
                "vcl-caret-vs-with-supp-minus-supp-b",
                format!(
                    "(^{vs_supp_ref_url})-(({})(excludeFlag=drop))",
                    suite.base_url
                ),
                "A1",
            ),
        ];

        for (v_idx, (vlabel, expr, probe)) in vcl_exprs.iter().enumerate() {
            let vcl_url = vcl_implicit_url(expr);
            let as_xml = (iter + v_idx).is_multiple_of(3);
            let vcl_tx = vec![
                p_res("tx-resource", suite.cs_v1.clone()),
                p_res("tx-resource", suite.supp_a_v1.clone()),
                p_res("tx-resource", suite.supp_b.clone()),
                p_res("tx-resource", cs_bands.clone()),
                p_res("tx-resource", vs_bands.clone()),
                p_res("tx-resource", vs_supp_ref.clone()),
                p_canon_rel(rel, "useSupplement", format!("{}|1.0", suite.supp_a_url)),
                p_canon_rel(rel, "useSupplement", &suite.supp_b_url),
            ];
            let mut exp_ps = vec![p_uri("url", &vcl_url), p_code("property", "band")];
            exp_ps.extend(vcl_tx.clone());
            cases.push(emit_case(
                next_id(),
                format!("a3-expand-{vlabel}"),
                rel,
                "/ValueSet/$expand",
                params(exp_ps),
                as_xml,
                &[],
            ));

            let mut vc_ps = vec![
                p_uri("url", &vcl_url),
                p_uri("system", &suite.base_url),
                p_code("code", probe),
            ];
            vc_ps.extend(vcl_tx);
            cases.push(emit_case(
                next_id(),
                format!("a3-vc-{vlabel}"),
                rel,
                "/ValueSet/$validate-code",
                params(vc_ps),
                false,
                &[],
            ));
        }

        // -------------------------------------------------------------------
        // 3C: Supplement inactive / status / notSelectable property overrides
        //     under activeOnly, excludeNotForUI, property=*/explicit,
        //     includeDesignations, designation= selectors, and paging!
        // -------------------------------------------------------------------
        let vs_ov = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/{rel}/ValueSet/supx-a3-ov-{tok}"),
            "status": "active",
            "extension": [
                vs_supp_ext(rel, &suite.supp_override_url),
                vs_supp_ext(rel, format!("{}|1.0", suite.supp_a_url)),
            ],
            "compose": {
                "include": [{
                    "system": suite.base_url,
                    "version": "1.0"
                }]
            }
        });

        type OvSpec<'a> = (
            &'a str,
            bool,
            bool,
            &'a str,
            bool,
            Option<&'a str>,
            Option<(i64, i64)>,
        );
        let ov_matrix: &[OvSpec<'_>] = &[
            ("active-only-star-props", true, false, "*", true, None, None),
            (
                "exclude-not-for-ui-explicit",
                false,
                true,
                "notSelectable",
                true,
                Some("urn:ietf:bcp:47|fr"),
                None,
            ),
            (
                "both-active-and-ui-no-desig",
                true,
                true,
                "status",
                false,
                None,
                None,
            ),
            (
                "desig-use-selector-paged-0",
                false,
                false,
                "inactive",
                true,
                Some("http://terminology.hl7.org/CodeSystem/designation-usage|display"),
                Some((0, 2)),
            ),
            (
                "desig-sct-syn-paged-2",
                true,
                false,
                "*",
                true,
                Some("http://snomed.info/sct|900000000000013009"),
                Some((2, 2)),
            ),
            (
                "paged-past-end",
                true,
                true,
                "overrideNote",
                false,
                None,
                Some((10, 3)),
            ),
        ];

        for (o_idx, &(olabel, active_only, excl_ui, prop, inc_desig, desig_sel, page)) in
            ov_matrix.iter().enumerate()
        {
            let as_xml = (iter + o_idx + rng.gen_range(2)).is_multiple_of(3);
            let mut ps = vec![
                p_res("valueSet", vs_ov.clone()),
                p_bool("activeOnly", active_only),
                p_bool("excludeNotForUI", excl_ui),
                p_code("property", prop),
                p_bool("includeDesignations", inc_desig),
                p_code("displayLanguage", *pick(rng, &["fr", "de", "en"])),
                p_res("tx-resource", suite.cs_v1.clone()),
                p_res("tx-resource", suite.supp_override.clone()),
                p_res("tx-resource", suite.supp_a_v1.clone()),
            ];
            if let Some(sel) = desig_sel {
                ps.push(p_str("designation", sel));
            }
            if let Some((off, cnt)) = page {
                ps.push(p_int("offset", off));
                ps.push(p_int("count", cnt));
            }
            cases.push(emit_case(
                next_id(),
                format!("a3-override-expand-{olabel}"),
                rel,
                "/ValueSet/$expand",
                params(ps),
                as_xml,
                &[],
            ));
        }

        // Dedicated probe: conflicting formal URIs on base vs supplement for same property code under property=*
        let supp_conflict_url =
            format!("http://example.org/fhir/{rel}/CodeSystem/supx-conflict-uri-{tok}");
        let supp_conflict = json!({
            "resourceType": "CodeSystem",
            "url": supp_conflict_url,
            "version": "1.0",
            "status": "active",
            "content": "supplement",
            "supplements": suite.base_url,
            "property": [
                { "code": "category", "uri": format!("urn:supx:prop:conflictCategory:{tok}"), "type": "string" }
            ],
            "concept": [
                {
                    "code": "A1",
                    "property": [{ "code": "category", "valueString": "conflicting-uri-val" }]
                }
            ]
        });
        let vs_conflict = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/{rel}/ValueSet/supx-a3-conflict-{tok}"),
            "status": "active",
            "extension": [vs_supp_ext(rel, &supp_conflict_url)],
            "compose": {
                "include": [{ "system": suite.base_url, "version": "1.0" }]
            }
        });
        cases.push(emit_case(
            next_id(),
            "a3-override-expand-conflicting-prop-uri",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_conflict),
                p_code("property", "*"),
                p_res("tx-resource", suite.cs_v1.clone()),
                p_res("tx-resource", supp_conflict),
            ]),
            rng.gen_bool(1, 3),
            &[],
        ));

        // $validate-code on the override ValueSet checking A1a (made inactive by supp),
        // A1b (made notSelectable by supp), B1 (made deprecated by supp), B1a (reactivated by supp)
        for (code, active_only) in [
            ("A1a", true),
            ("A1b", true),
            ("B1", true),
            ("B1a", true),
            ("A1a", false),
        ] {
            cases.push(emit_case(
                next_id(),
                format!("a3-override-vc-{code}-ao-{active_only}"),
                rel,
                "/ValueSet/$validate-code",
                params(vec![
                    p_res("valueSet", vs_ov.clone()),
                    p_uri("system", &suite.base_url),
                    p_code("code", code),
                    p_bool("activeOnly", active_only),
                    p_res("tx-resource", suite.cs_v1.clone()),
                    p_res("tx-resource", suite.supp_override.clone()),
                    p_res("tx-resource", suite.supp_a_v1.clone()),
                ]),
                rng.gen_bool(1, 4),
                &[],
            ));
        }
    }
}

// ---------------------------------------------------------------------------
// Axis 4: Complex $lookup with Supplements
// ---------------------------------------------------------------------------

fn gen_axis4_complex_lookup_supplements(
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    for iter in 0..scale {
        let tok = rand_tok(rng);
        let suite = make_inline_suite(rel, &tok);
        let (sct_a_url, sct_a, _, _) = make_sct_supplements(rel, &tok);
        let (loinc_a_url, loinc_a, _, _) = make_loinc_supplements(rel, &tok);
        let (icd11_url, icd11_supp) = make_icd11_supplement(rel, &tok);

        // -------------------------------------------------------------------
        // 4A: Explicit property= subsetting mixing base, hierarchy (parent/child),
        //     and typed/multi-valued supplement properties
        // -------------------------------------------------------------------
        let mut prop_subsets: Vec<(&str, Vec<&str>)> = vec![
            ("omitted-all", vec![]),
            ("star-all", vec!["*"]),
            (
                "parent-plus-typed-supp",
                vec!["parent", "refCode", "flagBool", "rankInt"],
            ),
            (
                "child-plus-date-str-desig",
                vec!["child", "reviewDate", "noteStr", "designation"],
            ),
            (
                "parent-child-overlap-cat",
                vec!["parent", "child", "category", "band"],
            ),
            (
                "base-and-unknown-and-supp",
                vec!["baseGroup", "noSuchProp", "band", "display"],
            ),
            (
                "duplicate-props",
                vec!["band", "band", "parent", "parent", "refCode"],
            ),
        ];
        if !is_r3(rel) {
            prop_subsets.push((
                "decimal-plus-hierarchy",
                vec!["parent", "child", "scoreDec", "refCode", "flagBool"],
            ));
        }

        for (p_idx, (plabel, props)) in prop_subsets.iter().enumerate() {
            let as_xml = (iter + p_idx + rng.gen_range(2)).is_multiple_of(3);
            let target_code = *pick(rng, &["A1", "A1a", "ROOT"]);
            let lang = *pick(rng, &["fr", "de", "en", "nl"]);
            let mut ps = vec![
                p_uri("system", &suite.base_url),
                p_str("version", "1.0"),
                p_code("code", target_code),
                p_code("displayLanguage", lang),
                p_canon_rel(rel, "useSupplement", format!("{}|1.0", suite.supp_a_url)),
                p_canon_rel(rel, "useSupplement", &suite.supp_b_url),
                p_res("tx-resource", suite.cs_v1.clone()),
                p_res("tx-resource", suite.supp_a_v1.clone()),
                p_res("tx-resource", suite.supp_b.clone()),
            ];
            for pr in props {
                ps.push(p_code("property", pr));
            }
            cases.push(emit_case(
                next_id(),
                format!("a4-lookup-subset-{plabel}"),
                rel,
                "/CodeSystem/$lookup",
                params(ps),
                as_xml,
                &[],
            ));
        }

        // Also test URI-form property= selection on supplement property URI
        cases.push(emit_case(
            next_id(),
            "a4-lookup-subset-uri-prop",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", &suite.base_url),
                p_code("code", "A1"),
                p_code("property", format!("urn:supx:prop:band:{tok}")),
                p_code("property", "parent"),
                p_canon_rel(rel, "useSupplement", format!("{}|1.0", suite.supp_a_url)),
                p_res("tx-resource", suite.cs_v1.clone()),
                p_res("tx-resource", suite.supp_a_v1.clone()),
            ]),
            rng.gen_bool(1, 3),
            &[],
        ));

        // -------------------------------------------------------------------
        // 4B: $lookup on SNOMED SCG and ICD-11 post-coordinated expressions
        //     with active supplements + displayLanguage + Accept-Language
        // -------------------------------------------------------------------
        let scg_exprs: &[(&str, &str)] = &[
            ("sct-scg-direct-in-supp", "64572001:363698007=39057004"),
            ("sct-scg-severity", "195967001:246112005=24484000"),
            (
                "sct-scg-role-group",
                "71388002:{260686004=129304002,405815000=442083009}",
            ),
            ("sct-scg-conjunction", "73211009+195967001"),
            ("sct-base-with-supp", "195967001"),
        ];
        for (s_idx, &(slabel, expr)) in scg_exprs.iter().enumerate() {
            let as_xml = (iter + s_idx).is_multiple_of(3);
            let lang = *pick(rng, &["fr", "de", "en", "nl"]);
            let acc_lang = *pick(rng, &["fr, en;q=0.8", "de-DE, fr;q=0.7", "en"]);
            let mut ps = vec![
                p_uri("system", SCT),
                p_code("code", expr),
                p_code("displayLanguage", lang),
                p_canon_rel(rel, "useSupplement", &sct_a_url),
                p_res("tx-resource", sct_a.clone()),
            ];
            if (iter + s_idx).is_multiple_of(2) {
                ps.push(p_code("property", "*"));
            } else {
                ps.push(p_code("property", "triageBand"));
                ps.push(p_code("property", "parent"));
                ps.push(p_code("property", "designation"));
            }
            cases.push(emit_case(
                next_id(),
                format!("a4-lookup-{slabel}"),
                rel,
                "/CodeSystem/$lookup",
                params(ps),
                as_xml,
                &[("Accept-Language", acc_lang)],
            ));
        }

        let icd_exprs: &[(&str, &str)] = &[
            ("icd11-pc-direct-in-supp", "NA00.2&XK8G"),
            ("icd11-pc-2ext", "NA00.2&XK8G&XJ9NV"),
            ("icd11-pc-cluster", "NA00.2&XK8G/PG50&XE3HC"),
            ("icd11-pc-cholera", "1A00&XN8P1"),
            ("icd11-stem-with-supp", "NA00.2"),
        ];
        for (i_idx, &(ilabel, expr)) in icd_exprs.iter().enumerate() {
            let as_xml = (iter + i_idx).is_multiple_of(3);
            let lang = *pick(rng, &["fr", "de", "es", "en"]);
            let acc_lang = *pick(rng, &["fr, es;q=0.8", "de, en;q=0.5"]);
            let mut ps = vec![
                p_uri("system", ICD11_MMS),
                p_code("code", expr),
                p_code("displayLanguage", lang),
                p_bool(
                    "post-coordination-metadata",
                    (iter + i_idx).is_multiple_of(2),
                ),
                p_canon_rel(rel, "useSupplement", &icd11_url),
                p_res("tx-resource", icd11_supp.clone()),
            ];
            if (iter + i_idx).is_multiple_of(2) {
                ps.push(p_code("property", "*"));
            } else {
                ps.push(p_code("property", "icdTag"));
                ps.push(p_code("property", "icdRank"));
                ps.push(p_code("property", "parent"));
            }
            cases.push(emit_case(
                next_id(),
                format!("a4-lookup-{ilabel}"),
                rel,
                "/CodeSystem/$lookup",
                params(ps),
                as_xml,
                &[("Accept-Language", acc_lang)],
            ));
        }

        // -------------------------------------------------------------------
        // 4C: Conflicting versioned (`supplements: http://cs|1.0`) vs unversioned
        //     (`supplements: http://cs`) supplements on the same base CodeSystem
        // -------------------------------------------------------------------
        let supp_target_v1_url =
            format!("http://example.org/fhir/{rel}/CodeSystem/supx-tgt-v1-{tok}");
        let supp_target_v2_url =
            format!("http://example.org/fhir/{rel}/CodeSystem/supx-tgt-v2-{tok}");
        let supp_target_v1 = json!({
            "resourceType": "CodeSystem",
            "url": supp_target_v1_url,
            "version": "1.0",
            "status": "active",
            "language": "fr",
            "content": "supplement",
            "supplements": format!("{}|1.0", suite.base_url),
            "property": [{ "code": "verSource", "type": "string" }],
            "concept": [{
                "code": "A1",
                "display": "Alpha Target V1 Only",
                "property": [{ "code": "verSource", "valueString": "target-v1" }]
            }]
        });
        let supp_target_v2 = json!({
            "resourceType": "CodeSystem",
            "url": supp_target_v2_url,
            "version": "1.0",
            "status": "active",
            "language": "fr",
            "content": "supplement",
            "supplements": format!("{}|2.0", suite.base_url),
            "property": [{ "code": "verSource", "type": "string" }],
            "concept": [{
                "code": "A1",
                "display": "Alpha Target V2 Only",
                "property": [{ "code": "verSource", "valueString": "target-v2" }]
            }]
        });

        for (v_idx, (vlabel, base_ver, ask_supps, use_coding)) in [
            (
                "v1-with-v1-and-unver",
                Some("1.0"),
                vec![supp_target_v1_url.as_str(), suite.supp_a_url.as_str()],
                false,
            ),
            (
                "v2-with-v1-mismatch-and-unver",
                Some("2.0"),
                vec![supp_target_v1_url.as_str(), suite.supp_a_url.as_str()],
                false,
            ),
            (
                "v2-with-v2-and-unver-coding",
                Some("2.0"),
                vec![supp_target_v2_url.as_str(), suite.supp_a_url.as_str()],
                true,
            ),
            (
                "omitted-ver-with-v1-and-v2",
                None,
                vec![supp_target_v1_url.as_str(), supp_target_v2_url.as_str()],
                false,
            ),
        ]
        .iter()
        .enumerate()
        {
            let mut ps = Vec::new();
            if *use_coding {
                let mut coding = json!({ "system": suite.base_url, "code": "A1" });
                if let Some(v) = base_ver {
                    coding["version"] = json!(v);
                }
                ps.push(p_coding("coding", coding));
            } else {
                ps.push(p_uri("system", &suite.base_url));
                ps.push(p_code("code", "A1"));
                if let Some(v) = base_ver {
                    ps.push(p_str("version", v));
                }
            }
            ps.push(p_code("displayLanguage", "fr"));
            ps.push(p_code("property", "*"));
            for s in ask_supps {
                ps.push(p_canon_rel(rel, "useSupplement", s));
            }
            ps.push(p_res("tx-resource", suite.cs_v1.clone()));
            ps.push(p_res("tx-resource", suite.cs_v2.clone()));
            ps.push(p_res("tx-resource", suite.supp_a_v1.clone()));
            ps.push(p_res("tx-resource", supp_target_v1.clone()));
            ps.push(p_res("tx-resource", supp_target_v2.clone()));

            cases.push(emit_case(
                next_id(),
                format!("a4-lookup-ver-conflict-{vlabel}"),
                rel,
                "/CodeSystem/$lookup",
                params(ps),
                (iter + v_idx).is_multiple_of(3),
                &[],
            ));
        }

        // Versioned SNOMED supplement targeting Intl 20250201 vs Intl 20260701 (default)
        let sct_v2025_url = format!("http://example.org/fhir/{rel}/CodeSystem/supx-sct-2025-{tok}");
        let sct_v2025_supp = json!({
            "resourceType": "CodeSystem",
            "url": sct_v2025_url,
            "version": "1.0",
            "status": "active",
            "language": "fr",
            "content": "supplement",
            "supplements": format!("{SCT}|{SCT_INTL_2025}"),
            "property": [{ "code": "edTag", "type": "code" }],
            "concept": [{
                "code": "195967001",
                "display": "Asthme Intl 2025",
                "property": [{ "code": "edTag", "valueCode": "intl-2025" }]
            }]
        });
        for (ed_label, ed_ver) in [
            ("match-2025", SCT_INTL_2025),
            ("mismatch-2026", SCT_INTL_2026),
        ] {
            cases.push(emit_case(
                next_id(),
                format!("a4-lookup-sct-ver-supp-{ed_label}"),
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", SCT),
                    p_str("version", ed_ver),
                    p_code("code", "195967001"),
                    p_code("displayLanguage", "fr"),
                    p_code("property", "edTag"),
                    p_code("property", "triageBand"),
                    p_canon_rel(rel, "useSupplement", &sct_v2025_url),
                    p_canon_rel(rel, "useSupplement", &sct_a_url),
                    p_res("tx-resource", sct_v2025_supp.clone()),
                    p_res("tx-resource", sct_a.clone()),
                ]),
                rng.gen_bool(1, 3),
                &[],
            ));
        }

        // -------------------------------------------------------------------
        // 4D: Missing/unknown useSupplement combined with property= /
        //     excludeNested=false / activeOnly=true
        // -------------------------------------------------------------------
        let missing_supp =
            format!("http://example.org/fhir/{rel}/CodeSystem/supx-does-not-exist-{tok}");

        cases.push(emit_case(
            next_id(),
            "a4-lookup-missing-usesupp-with-props",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", &suite.base_url),
                p_code("code", "A1"),
                p_code("property", "band"),
                p_code("property", "parent"),
                p_canon_rel(rel, "useSupplement", &missing_supp),
                p_canon_rel(rel, "useSupplement", format!("{}|1.0", suite.supp_a_url)),
                p_res("tx-resource", suite.cs_v1.clone()),
                p_res("tx-resource", suite.supp_a_v1.clone()),
            ]),
            rng.gen_bool(1, 2),
            &[],
        ));

        let vs_hier = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/{rel}/ValueSet/supx-a4-hier-{tok}"),
            "status": "active",
            "compose": {
                "include": [{
                    "system": suite.base_url,
                    "version": "1.0"
                }]
            }
        });
        cases.push(emit_case(
            next_id(),
            "a4-expand-missing-usesupp-nested-activeonly",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_hier.clone()),
                p_bool("excludeNested", false),
                p_bool("activeOnly", true),
                p_code("property", "*"),
                p_bool("includeDesignations", true),
                p_canon_rel(rel, "useSupplement", &missing_supp),
                p_res("tx-resource", suite.cs_v1.clone()),
            ]),
            rng.gen_bool(1, 2),
            &[],
        ));
        cases.push(emit_case(
            next_id(),
            "a4-vc-missing-usesupp-activeonly",
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", vs_hier),
                p_uri("system", &suite.base_url),
                p_code("code", "A1"),
                p_bool("activeOnly", true),
                p_code("displayLanguage", "fr"),
                p_canon_rel(rel, "useSupplement", &missing_supp),
                p_res("tx-resource", suite.cs_v1.clone()),
            ]),
            false,
            &[],
        ));

        // -------------------------------------------------------------------
        // 4E: Installed global `loinc-supplement-uz` stacked with inline LOINC supplements
        // -------------------------------------------------------------------
        let uz_codes: &[(&str, &str)] = &[
            ("2345-7", "in-uz-and-inline"),
            ("4548-4", "in-uz-and-inline-a1c"),
            ("718-7", "in-uz-and-inline-inactive"),
            ("2093-3", "in-uz-only"),
            ("8310-5", "in-inline-only-not-uz"),
        ];
        for (u_idx, &(lcode, ulabel)) in uz_codes.iter().enumerate() {
            let as_xml = (iter + u_idx).is_multiple_of(3);
            let lver = *pick(rng, &[None, Some("2.83"), Some("2.82")]);
            let lang = *pick(rng, &["uz", "fr", "en", "de"]);
            let explicit_uz = (iter + u_idx).is_multiple_of(2);

            let mut ps = vec![
                p_uri("system", LOINC),
                p_code("code", lcode),
                p_code("displayLanguage", lang),
                p_canon_rel(rel, "useSupplement", &loinc_a_url),
                p_res("tx-resource", loinc_a.clone()),
            ];
            if let Some(v) = lver {
                ps.push(p_str("version", v));
            }
            if explicit_uz {
                let uz_ref = if rng.gen_bool(1, 2) {
                    format!("{LOINC_SUPP_UZ_URL}|{LOINC_SUPP_UZ_VER}")
                } else {
                    LOINC_SUPP_UZ_URL.to_string()
                };
                ps.push(p_canon_rel(rel, "useSupplement", uz_ref));
            }
            if (iter + u_idx).is_multiple_of(2) {
                ps.push(p_code("property", "*"));
            } else {
                ps.push(p_code("property", "panelGroup"));
                ps.push(p_code("property", "fastingReq"));
                ps.push(p_code("property", "COMPONENT"));
                ps.push(p_code("property", "designation"));
            }
            cases.push(emit_case(
                next_id(),
                format!("a4-lookup-loinc-uz-stacked-{ulabel}"),
                rel,
                "/CodeSystem/$lookup",
                params(ps),
                as_xml,
                &[("Accept-Language", "uz, fr;q=0.7")],
            ));
        }

        // Stacked `loinc-supplement-uz` + inline LOINC supplement in $expand & $validate-code
        let vs_loinc_uz = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/{rel}/ValueSet/supx-a4-loinc-uz-{tok}"),
            "status": "active",
            "extension": [vs_supp_ext(rel, &loinc_a_url)],
            "compose": {
                "include": [{
                    "system": LOINC,
                    "concept": [
                        { "code": "2345-7" },
                        { "code": "4548-4" },
                        { "code": "2093-3" },
                        { "code": "8310-5" }
                    ]
                }]
            }
        });
        cases.push(emit_case(
            next_id(),
            "a4-expand-loinc-uz-stacked-uz-lang",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_loinc_uz.clone()),
                p_code("displayLanguage", "uz"),
                p_bool("includeDesignations", true),
                p_code("property", "panelGroup"),
                p_code("property", "loincRank"),
                p_res("tx-resource", loinc_a.clone()),
            ]),
            rng.gen_bool(1, 3),
            &[],
        ));
        cases.push(emit_case(
            next_id(),
            "a4-vc-loinc-uz-stacked-display",
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", vs_loinc_uz),
                p_uri("system", LOINC),
                p_code("code", "2345-7"),
                p_str(
                    "display",
                    *pick(
                        rng,
                        &[
                            "Zardob yoki plazmada glyukoza miqdori",
                            "Inline Glyukoza Supx UZ",
                            "Glycemie Serique Supx",
                        ],
                    ),
                ),
                p_code("displayLanguage", "uz"),
                p_res("tx-resource", loinc_a),
            ]),
            rng.gen_bool(1, 3),
            &[],
        ));
    }
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Entry point for `supplement_complex_deep` (alias `supx`).
pub fn gen_supplement_complex_deep(
    _corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let eff_scale = scale.max(1);
    let mut seq = 0usize;
    let mut next_id = || {
        seq += 1;
        format!("{ALIAS}-{rel}-{seq:05}")
    };

    let mut cases = Vec::new();
    gen_axis1_vsep_and_usesupp(rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_axis2_grouping_vs_supplements(rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_axis3_filters_excludes_vcl_overrides(rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_axis4_complex_lookup_supplements(rng, eff_scale, rel, &mut next_id, &mut cases);
    cases
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generators::{all_stateless_families, generate_all, resolve_family_alias};
    use std::collections::HashSet;

    #[test]
    fn alias_and_registration_work_across_r3_r4_r5() {
        assert_eq!(resolve_family_alias(ALIAS), FAM);
        assert_eq!(resolve_family_alias(FAM), FAM);
        assert!(
            all_stateless_families().iter().any(|s| s.family == FAM),
            "{FAM} must be registered in all_stateless_families()"
        );

        let corpus = FuzzCorpus::default();
        let releases = vec!["r3".to_string(), "r4".to_string(), "r5".to_string()];
        let cases = generate_all(&corpus, 20270401, 2, &releases, Some(&[ALIAS.to_string()]));
        assert!(
            cases.len() >= 300,
            "expected rich cross-product at scale=2 across r3/r4/r5, got {}",
            cases.len()
        );
        for rel in ["r3", "r4", "r5"] {
            assert!(
                cases.iter().any(|c| c.release == rel),
                "missing release {rel}"
            );
        }
    }

    #[test]
    fn deterministic_and_seed_sensitive() {
        let corpus = FuzzCorpus::default();
        let releases = vec!["r3".to_string(), "r4".to_string(), "r5".to_string()];
        let a = generate_all(&corpus, 20270401, 2, &releases, Some(&[ALIAS.to_string()]));
        let b = generate_all(&corpus, 20270401, 2, &releases, Some(&[ALIAS.to_string()]));
        let c = generate_all(&corpus, 20270402, 2, &releases, Some(&[ALIAS.to_string()]));

        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(b.iter()) {
            assert_eq!(x.case_id, y.case_id);
            assert_eq!(x.subkind, y.subkind);
            assert_eq!(x.body, y.body);
            assert_eq!(x.raw_body, y.raw_body);
            assert_eq!(x.headers, y.headers);
        }

        let diffs = a
            .iter()
            .zip(c.iter())
            .filter(|(x, y)| x.body != y.body || x.raw_body != y.raw_body)
            .count();
        assert!(
            diffs > a.len() / 2,
            "different seeds must mutate payloads ({diffs}/{})",
            a.len()
        );
    }

    #[test]
    fn covers_all_four_axes_json_xml_and_r3_safety() {
        let corpus = FuzzCorpus::default();
        let releases = vec!["r3".to_string(), "r4".to_string(), "r5".to_string()];
        let cases = generate_all(&corpus, 20270401, 3, &releases, Some(&[ALIAS.to_string()]));

        let mut ids = HashSet::new();
        let mut has_json = false;
        let mut has_xml = false;
        let mut has_a1 = false;
        let mut has_a2 = false;
        let mut has_a3_ecl = false;
        let mut has_a3_vcl = false;
        let mut has_a3_ov = false;
        let mut has_a4_subset = false;
        let mut has_a4_scg = false;
        let mut has_a4_icd11 = false;
        let mut has_a4_ver = false;
        let mut has_a4_missing = false;
        let mut has_a4_uz = false;

        for c in &cases {
            assert!(
                ids.insert(c.case_id.clone()),
                "duplicate case_id {}",
                c.case_id
            );
            assert_eq!(c.family, FAM);

            if let Some(ref xml) = c.raw_body {
                has_xml = true;
                assert_eq!(
                    c.headers.get("Content-Type").map(String::as_str),
                    Some(FHIR_XML)
                );
                assert!(xml.contains("<Parameters"));
                if is_r3(&c.release) {
                    assert!(
                        !xml.contains("valueCanonical"),
                        "R3 XML case {} must not contain valueCanonical",
                        c.case_id
                    );
                    assert!(
                        !xml.contains("valueDecimal"),
                        "R3 XML case {} must not contain valueDecimal in CodeSystem.concept.property",
                        c.case_id
                    );
                }
            } else {
                has_json = true;
                let body = c.body.as_ref().expect("JSON case must have body");
                let text = serde_json::to_string(body).unwrap();
                if is_r3(&c.release) {
                    assert!(
                        !text.contains("\"valueCanonical\""),
                        "R3 JSON case {} must not contain valueCanonical",
                        c.case_id
                    );
                }
            }

            if c.subkind.starts_with("a1-") {
                has_a1 = true;
            }
            if c.subkind.starts_with("a2-") {
                has_a2 = true;
            }
            if c.subkind.contains("sct-ecl") {
                has_a3_ecl = true;
            }
            if c.subkind.contains("vcl-") {
                has_a3_vcl = true;
            }
            if c.subkind.contains("override-") {
                has_a3_ov = true;
            }
            if c.subkind.contains("lookup-subset-") {
                has_a4_subset = true;
            }
            if c.subkind.contains("sct-scg-") {
                has_a4_scg = true;
            }
            if c.subkind.contains("icd11-pc-") {
                has_a4_icd11 = true;
            }
            if c.subkind.contains("ver-conflict-") {
                has_a4_ver = true;
            }
            if c.subkind.contains("missing-usesupp-") {
                has_a4_missing = true;
            }
            if c.subkind.contains("loinc-uz-stacked-") {
                has_a4_uz = true;
            }
        }

        assert!(has_json && has_xml, "must generate both JSON and XML");
        assert!(has_a1, "missing Axis 1");
        assert!(has_a2, "missing Axis 2");
        assert!(has_a3_ecl, "missing Axis 3 SNOMED ECL + supp");
        assert!(has_a3_vcl, "missing Axis 3 VCL + supp");
        assert!(
            has_a3_ov,
            "missing Axis 3 inactive/status/notSelectable override"
        );
        assert!(has_a4_subset, "missing Axis 4 property= subsetting");
        assert!(has_a4_scg, "missing Axis 4 SNOMED SCG + supp");
        assert!(has_a4_icd11, "missing Axis 4 ICD-11 post-coord + supp");
        assert!(
            has_a4_ver,
            "missing Axis 4 versioned vs unversioned supp conflict"
        );
        assert!(has_a4_missing, "missing Axis 4 missing useSupplement");
        assert!(has_a4_uz, "missing Axis 4 loinc-supplement-uz stacked");
    }
}
