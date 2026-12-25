//! Fuzz Suite v3 high-yield parity generators (3 families):
//! - `stored_expansion_deep`: Stored-expansion compatibility matrix (`stored_expansion.rs` /
//!   `stored-expansion.js`) across `$expand` and `$validate-code`, plus non-English SNOMED
//!   dialect/language probes when non-English SNOMED editions are loaded.
//! - `vcl_v2_deep`: Rewritten shared Java/JS VCL end-to-end (`/VCL`, `http://fhir.org/VCL?v1=...`,
//!   inline `cid:` ValueSets, conjunction/disjunction/exclusion/`of`/filter ops/invalid syntax).
//! - `param_types_modifiers_batch_deep`: Parameter type validation (`parameter-types.js`),
//!   modifier extensions (`modifiers.rs`), deferred `tx-resource` fast-path (`uploads.rs`),
//!   withdrawn `cache-id`, and FHIR batch `Bundle` (`POST /`).

use serde_json::{Value, json};

use crate::types::{FuzzCase, FuzzCorpus, Rng};

use super::{
    ADMIN_GENDER, ADMIN_GENDER_VS, EXT_VS_SUPP, ISO3166, SCT, p_bool, p_canon, p_cc, p_code,
    p_coding, p_int, p_res, p_str, p_uri, params, pick, qs, simple_cs, vcl_implicit_url,
};

const EXT_ADDITIONAL_USE_R4: &str = "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.include.concept.designation.additionalUse";
const EXT_EXP_PROP_R5: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.property";
const EXT_CONTAINS_PROP_R5: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property";
const EXT_CM_TARGET_EQUIV: &str =
    "http://hl7.org/fhir/1.0/StructureDefinition/extension-ConceptMap.element.target.equivalence";

/// Java `String.hashCode()` absolute value for `cid:` ValueSet URLs.
fn vcl_cid_hash(text: &str) -> u32 {
    let hash = text
        .encode_utf16()
        .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(i32::from(c)));
    hash.unsigned_abs()
}

// ---------------------------------------------------------------------------
// 1. stored_expansion_deep
// ---------------------------------------------------------------------------

/// Build a stored-expansion `ValueSet` with customizable metadata, compose, parameters, and contains.
#[allow(clippy::too_many_arguments)]
fn make_stored_vs(
    url: &str,
    version: Option<&str>,
    language: Option<&str>,
    compose: Option<Value>,
    extensions: Vec<Value>,
    exp_params: Vec<Value>,
    contains: Vec<Value>,
    total: Option<u64>,
    offset: Option<u64>,
    exp_props: Vec<Value>,
    rel: &str,
) -> Value {
    let mut exp = serde_json::Map::new();
    exp.insert(
        "identifier".into(),
        json!("urn:uuid:11111111-2222-4333-8444-555555555555"),
    );
    exp.insert("timestamp".into(), json!("2026-06-01T00:00:00Z"));
    if let Some(t) = total {
        exp.insert("total".into(), json!(t));
    }
    if let Some(o) = offset {
        exp.insert("offset".into(), json!(o));
    }
    if !exp_params.is_empty() {
        exp.insert("parameter".into(), Value::Array(exp_params));
    }
    if !exp_props.is_empty() {
        if rel == "r5" {
            exp.insert("property".into(), Value::Array(exp_props));
        } else {
            let exts: Vec<Value> = exp_props
                .into_iter()
                .map(|p| {
                    let code = p.get("code").and_then(Value::as_str).unwrap_or("status");
                    let uri = p
                        .get("uri")
                        .and_then(Value::as_str)
                        .unwrap_or("http://hl7.org/fhir/concept-properties#status");
                    json!({
                        "url": EXT_EXP_PROP_R5,
                        "extension": [
                            {"url": "code", "valueCode": code},
                            {"url": "uri", "valueUri": uri},
                        ]
                    })
                })
                .collect();
            exp.insert("extension".into(), Value::Array(exts));
        }
    }
    if !contains.is_empty() {
        exp.insert("contains".into(), Value::Array(contains));
    }

    let mut vs = serde_json::Map::new();
    vs.insert("resourceType".into(), json!("ValueSet"));
    vs.insert("url".into(), json!(url));
    if let Some(v) = version {
        vs.insert("version".into(), json!(v));
    }
    if let Some(lang) = language {
        vs.insert("language".into(), json!(lang));
    }
    vs.insert("status".into(), json!("active"));
    if !extensions.is_empty() {
        vs.insert("extension".into(), Value::Array(extensions));
    }
    if let Some(comp) = compose {
        vs.insert("compose".into(), comp);
    }
    vs.insert("expansion".into(), Value::Object(exp));
    Value::Object(vs)
}

fn contains_prop_entry(code: &str, val_key: &str, val: Value, rel: &str) -> Value {
    if rel == "r5" {
        json!({ "code": code, val_key: val })
    } else {
        json!({
            "url": EXT_CONTAINS_PROP_R5,
            "extension": [
                {"url": "code", "valueCode": code},
                {"url": "value", val_key: val},
            ]
        })
    }
}

pub fn gen_stored_expansion_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("v3se-{rel}-{seq:05}")
    };
    const FAM: &str = "stored_expansion_deep";

    let sys_missing = "urn:v3:se:missing-cs";
    let base_contains = vec![
        json!({
            "system": sys_missing,
            "version": "1.2.3",
            "code": "ALPHA",
            "display": "Alpha Concept",
            "designation": [
                {"language": "de", "value": "Alpha Deutsch"},
                {"language": "fr", "value": "Alpha Francais"},
            ],
        }),
        json!({
            "system": sys_missing,
            "version": "1.2.3",
            "code": "BETA",
            "display": "Beta Inactive",
            "inactive": true,
        }),
        json!({
            "system": sys_missing,
            "version": "1.2.3",
            "code": "GAMMA",
            "display": "Gamma Abstract",
            "abstract": true,
        }),
    ];

    // -----------------------------------------------------------------------
    // 1A. Compose precedence & fallback (no compose / unavailable compose / available compose)
    // -----------------------------------------------------------------------
    let vs_no_compose = make_stored_vs(
        "urn:v3:se:no-compose",
        Some("1.0"),
        None,
        None,
        vec![],
        vec![json!({"name": "used-codesystem", "valueUri": format!("{sys_missing}|1.2.3")})],
        base_contains.clone(),
        Some(3),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "no-compose-expand",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_no_compose.clone())]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "no-compose-vc-true",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_no_compose.clone()),
            p_uri("system", sys_missing),
            p_code("code", "ALPHA"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "no-compose-vc-false",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_no_compose.clone()),
            p_uri("system", sys_missing),
            p_code("code", "NOT_IN_VS"),
        ]),
    ));

    // Stored expansion + unavailable compose -> falls back to stored expansion
    let vs_unavail_compose = make_stored_vs(
        "urn:v3:se:unavail-compose",
        Some("1.0"),
        None,
        Some(json!({"include": [{"system": sys_missing, "version": "1.2.3"}]})),
        vec![],
        vec![json!({"name": "used-codesystem", "valueUri": format!("{sys_missing}|1.2.3")})],
        base_contains.clone(),
        Some(3),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "unavail-compose-fallback-expand",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_unavail_compose.clone())]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "unavail-compose-fallback-vc",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_unavail_compose.clone()),
            p_uri("system", sys_missing),
            p_code("code", "ALPHA"),
        ]),
    ));

    // Stored expansion + available compose -> compose takes precedence over stale expansion!
    let vs_avail_compose = make_stored_vs(
        "urn:v3:se:avail-compose",
        Some("1.0"),
        None,
        Some(
            json!({"include": [{"system": ADMIN_GENDER, "concept": [{"code": "male"}, {"code": "female"}]}]}),
        ),
        vec![],
        vec![json!({"name": "used-codesystem", "valueUri": format!("{ADMIN_GENDER}|4.0.1")})],
        vec![json!({"system": ADMIN_GENDER, "code": "other", "display": "Stale Stored Other"})],
        Some(1),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "avail-compose-precedence-expand",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_avail_compose.clone())]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "avail-compose-precedence-vc",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_avail_compose),
            p_uri("system", ADMIN_GENDER),
            p_code("code", "male"),
        ]),
    ));

    // -----------------------------------------------------------------------
    // 1B. versionSearchMatches by format (SNOMED URI, SemVer, Date, Integer, composeFixesVersion)
    // -----------------------------------------------------------------------
    let sct_ver = "http://snomed.info/sct/900000000000207008/version/20260701";
    let vs_sct_stored = make_stored_vs(
        "urn:v3:se:ver-sct",
        None,
        None,
        None,
        vec![],
        vec![json!({"name": "used-codesystem", "valueUri": format!("{SCT}|{sct_ver}")})],
        vec![
            json!({"system": SCT, "version": sct_ver, "code": "73211009", "display": "Diabetes mellitus"}),
        ],
        Some(1),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "ver-sct-partial-edition-match",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_sct_stored.clone()),
            p_canon(
                "system-version",
                format!("{SCT}|http://snomed.info/sct/900000000000207008"),
            ),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "ver-sct-other-edition-422",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_sct_stored.clone()),
            p_canon(
                "force-system-version",
                format!("{SCT}|http://snomed.info/sct/731000124108"),
            ),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "ver-sct-vc-check-mismatch-422",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_sct_stored),
            p_uri("system", SCT),
            p_code("code", "73211009"),
            p_canon(
                "check-system-version",
                format!("{SCT}|http://snomed.info/sct/731000124108"),
            ),
        ]),
    ));

    // SemVer 1.2.3 vs 1.2.x (match), 1.2? (match), 1.2 (mismatch), 1.3.x (mismatch)
    for (sub, req_ver) in [
        ("ver-semver-1-2-x-match", "1.2.x"),
        ("ver-semver-1-2-q-match", "1.2?"),
        ("ver-semver-1-2-mismatch-422", "1.2"),
        ("ver-semver-1-3-x-mismatch-422", "1.3.x"),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            sub,
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_no_compose.clone()),
                p_canon("check-system-version", format!("{sys_missing}|{req_ver}")),
            ]),
        ));
    }

    // Date version 2026-01-15 vs 2026-01 (prefix match) and 2025-01 (mismatch)
    let sys_date = "urn:v3:se:date-cs";
    let vs_date = make_stored_vs(
        "urn:v3:se:ver-date",
        None,
        None,
        None,
        vec![],
        vec![json!({"name": "version", "valueUri": format!("{sys_date}|2026-01-15")})],
        vec![json!({"system": sys_date, "code": "D1", "display": "Date Code"})],
        Some(1),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "ver-date-prefix-match",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_date.clone()),
            p_canon("system-version", format!("{sys_date}|2026-01")),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "ver-date-mismatch-422",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_date),
            p_canon("system-version", format!("{sys_date}|2025-01")),
        ]),
    ));

    // Plain integer version 2 vs 2 (exact match) and 2.0 (mismatch), plus 10 vs 1 (no prefix match!)
    let sys_int = "urn:v3:se:int-cs";
    let vs_int2 = make_stored_vs(
        "urn:v3:se:ver-int2",
        None,
        None,
        None,
        vec![],
        vec![json!({"name": "used-codesystem", "valueUri": format!("{sys_int}|2")})],
        vec![json!({"system": sys_int, "code": "I1", "display": "Int Two"})],
        Some(1),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "ver-int-exact-match",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_int2.clone()),
            p_canon("system-version", format!("{sys_int}|2")),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "ver-int-2-vs-2-0-422",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_int2),
            p_canon("system-version", format!("{sys_int}|2.0")),
        ]),
    ));

    let vs_int10 = make_stored_vs(
        "urn:v3:se:ver-int10",
        None,
        None,
        None,
        vec![],
        vec![json!({"name": "used-codesystem", "valueUri": format!("{sys_int}|10")})],
        vec![json!({"system": sys_int, "code": "I10", "display": "Int Ten"})],
        Some(1),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "ver-int-10-vs-1-422",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_int10),
            p_canon("system-version", format!("{sys_int}|1")),
        ]),
    ));

    // Unrelated system-version ignored; composeFixesVersion ignored for system-version; unrecorded version -> 422
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "ver-unrelated-system-ignored",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_no_compose.clone()),
            p_canon("force-system-version", "urn:v3:se:never-used|9.9.9"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "ver-compose-fixes-version-ignored",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_unavail_compose),
            p_canon("system-version", format!("{sys_missing}|9.9.9")),
        ]),
    ));
    let vs_no_ver = make_stored_vs(
        "urn:v3:se:ver-unrecorded",
        None,
        None,
        None,
        vec![],
        vec![],
        vec![json!({"system": sys_missing, "code": "NV1", "display": "No Version"})],
        Some(1),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "ver-unrecorded-422",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_no_ver),
            p_canon("check-system-version", format!("{sys_missing}|1.0")),
        ]),
    ));

    // -----------------------------------------------------------------------
    // 1C. displayLanguage / Accept-Language / ValueSet.language
    // -----------------------------------------------------------------------
    let vs_lang_en_us = make_stored_vs(
        "urn:v3:se:lang-en-us",
        None,
        None,
        None,
        vec![],
        vec![json!({"name": "displayLanguage", "valueCode": "en-US"})],
        base_contains.clone(),
        Some(3),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "lang-stored-en-us-req-en-match",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_lang_en_us.clone()),
            p_code("displayLanguage", "en"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "lang-stored-en-us-req-de-422",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_lang_en_us.clone()),
            p_code("displayLanguage", "de"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "lang-vc-ignores-mismatch",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_lang_en_us),
            p_uri("system", sys_missing),
            p_code("code", "ALPHA"),
            p_code("displayLanguage", "de"),
        ]),
    ));

    // Top-level ValueSet.language = "fr" (no stored displayLanguage param)
    let vs_lang_fr = make_stored_vs(
        "urn:v3:se:lang-vs-fr",
        None,
        Some("fr"),
        None,
        vec![],
        vec![],
        base_contains.clone(),
        Some(3),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "lang-vs-fr-req-fr-FR-match",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_lang_fr.clone()),
            p_code("displayLanguage", "fr-FR"),
        ]),
    ));
    cases.push(
        FuzzCase::post(
            next_id(),
            FAM,
            "lang-vs-fr-accept-de-q09-422",
            rel,
            "/ValueSet/$expand",
            params(vec![p_res("valueSet", vs_lang_fr)]),
        )
        .with_header("Accept-Language", "de;q=0.9, en;q=0.5"),
    );

    // Default (no stored displayLanguage, no ValueSet.language) -> default English
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "lang-default-req-star-match",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_no_compose.clone()),
            p_code("displayLanguage", "*"),
        ]),
    ));
    cases.push(
        FuzzCase::post(
            next_id(),
            FAM,
            "lang-default-accept-es-422",
            rel,
            "/ValueSet/$expand",
            params(vec![p_res("valueSet", vs_no_compose.clone())]),
        )
        .with_header("Accept-Language", "es"),
    );

    // -----------------------------------------------------------------------
    // 1D. Narrowing vs Widening params (activeOnly, excludeNotForUI, excludeNested,
    //     includeDesignations, includeDefinition, property, designation, useSupplement)
    // -----------------------------------------------------------------------
    // activeOnly compatible narrowing (stored false -> req true)
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "activeOnly-narrow-ok",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_no_compose.clone()),
            p_bool("activeOnly", true),
        ]),
    ));
    let vs_active_only = make_stored_vs(
        "urn:v3:se:active-only",
        None,
        None,
        None,
        vec![],
        vec![json!({"name": "activeOnly", "valueBoolean": true})],
        vec![base_contains[0].clone()],
        Some(1),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "activeOnly-widen-expand-422",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_active_only.clone())]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "activeOnly-widen-vc-422",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_active_only),
            p_uri("system", sys_missing),
            p_code("code", "ALPHA"),
        ]),
    ));

    // excludeNotForUI compatible narrowing vs incompatible widening
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "excludeNotForUI-narrow-ok",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_no_compose.clone()),
            p_bool("excludeNotForUI", true),
        ]),
    ));
    let vs_no_ui = make_stored_vs(
        "urn:v3:se:no-ui",
        None,
        None,
        None,
        vec![],
        vec![json!({"name": "excludeNotForUI", "valueBoolean": true})],
        vec![base_contains[0].clone()],
        Some(1),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "excludeNotForUI-widen-422",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_no_ui)]),
    ));

    // includeDesignations & designation & includeDefinition
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "includeDesignations-widen-422",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_no_compose.clone()),
            p_bool("includeDesignations", true),
        ]),
    ));
    let vs_with_desig = make_stored_vs(
        "urn:v3:se:with-desig",
        None,
        None,
        None,
        vec![],
        vec![
            json!({"name": "includeDesignations", "valueBoolean": true}),
            json!({"name": "designation", "valueString": "urn:ietf:bcp:47|de"}),
        ],
        base_contains.clone(),
        Some(3),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "includeDesignations-narrow-strip",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_with_desig.clone()),
            p_bool("includeDesignations", false),
            p_bool("includeDefinition", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "designation-match-ok",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_with_desig.clone()),
            p_bool("includeDesignations", true),
            p_str("designation", "urn:ietf:bcp:47|de"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "designation-missing-422",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_with_desig),
            p_bool("includeDesignations", true),
            p_str("designation", "urn:ietf:bcp:47|fr"),
        ]),
    ));

    // expansion.property pruning & missing property & property=*
    let prop_field = if rel == "r5" { "property" } else { "extension" };
    let vs_props = make_stored_vs(
        "urn:v3:se:props",
        None,
        None,
        None,
        vec![],
        vec![
            json!({"name": "property", "valueCode": "status"}),
            json!({"name": "property", "valueCode": "category"}),
        ],
        vec![json!({
            "system": sys_missing,
            "code": "P1",
            "display": "Prop One",
            prop_field: [
                contains_prop_entry("status", "valueCode", json!("active"), rel),
                contains_prop_entry("category", "valueCode", json!("catA"), rel),
            ],
        })],
        Some(1),
        None,
        vec![
            json!({"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status"}),
            json!({"code": "category", "uri": "urn:v3:se:prop:category"}),
        ],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "property-prune-subset-ok",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_props.clone()),
            p_code("property", "status"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "property-missing-422",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_props.clone()),
            p_code("property", "unknownProp"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "property-star-missing-422",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_props), p_code("property", "*")]),
    ));
    let vs_props_star = make_stored_vs(
        "urn:v3:se:props-star",
        None,
        None,
        None,
        vec![],
        vec![json!({"name": "property", "valueCode": "*"})],
        vec![json!({
            "system": sys_missing,
            "code": "P1",
            "display": "Prop Star",
            prop_field: [contains_prop_entry("status", "valueCode", json!("active"), rel)],
        })],
        Some(1),
        None,
        vec![json!({"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status"})],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "property-star-stored-ok",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_props_star),
            p_code("property", "*"),
        ]),
    ));

    // useSupplement & valueset-supplement extension
    let vs_supp = make_stored_vs(
        "urn:v3:se:supp",
        None,
        None,
        None,
        vec![],
        vec![json!({"name": "used-supplement", "valueUri": "urn:v3:se:supp-cs|1.0"})],
        base_contains.clone(),
        Some(3),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "useSupplement-unversioned-match-ok",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_supp.clone()),
            p_canon("useSupplement", "urn:v3:se:supp-cs"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "useSupplement-version-mismatch-422",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_supp),
            p_canon("useSupplement", "urn:v3:se:supp-cs|2.0"),
        ]),
    ));
    let vs_ext_supp_missing = make_stored_vs(
        "urn:v3:se:ext-supp-missing",
        None,
        None,
        None,
        vec![json!({"url": EXT_VS_SUPP, "valueCanonical": "urn:v3:se:required-supp|1.0"})],
        vec![],
        base_contains.clone(),
        Some(3),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "vs-ext-supplement-missing-422",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_ext_supp_missing)]),
    ));

    // -----------------------------------------------------------------------
    // 1E. Partial stored expansions, nested contains, empty, R4/R5 additionalUse
    // -----------------------------------------------------------------------
    let vs_offset_partial = make_stored_vs(
        "urn:v3:se:partial-offset",
        None,
        None,
        None,
        vec![],
        vec![json!({"name": "offset", "valueInteger": 2})],
        vec![base_contains[0].clone()],
        Some(3),
        Some(2),
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "partial-offset-expand-422",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_offset_partial.clone())]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "partial-offset-vc-422",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_offset_partial),
            p_uri("system", sys_missing),
            p_code("code", "ALPHA"),
        ]),
    ));

    let vs_total_partial = make_stored_vs(
        "urn:v3:se:partial-total",
        None,
        None,
        None,
        vec![],
        vec![],
        vec![base_contains[0].clone(), base_contains[1].clone()],
        Some(10),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "partial-total-gt-len-422",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_total_partial)]),
    ));

    let vs_count_partial = make_stored_vs(
        "urn:v3:se:partial-count",
        None,
        None,
        None,
        vec![],
        vec![json!({"name": "count", "valueInteger": 2})],
        vec![base_contains[0].clone(), base_contains[1].clone()],
        None,
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "partial-count-filled-422",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_count_partial)]),
    ));

    // Stored filter param: absent filter -> 422, same filter (case-insensitive) -> 200, $validate-code -> 422
    let vs_stored_filter = make_stored_vs(
        "urn:v3:se:stored-filter",
        None,
        None,
        None,
        vec![],
        vec![json!({"name": "filter", "valueString": "alpha"})],
        vec![base_contains[0].clone()],
        Some(1),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "stored-filter-missing-req-422",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_stored_filter.clone())]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "stored-filter-same-ci-ok",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_stored_filter.clone()),
            p_str("filter", "ALPHA"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "stored-filter-vc-422",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_stored_filter),
            p_uri("system", sys_missing),
            p_code("code", "ALPHA"),
        ]),
    ));

    // Nested expansion.contains with abstract grouping node + excludeNested flattening & pagination
    let vs_nested = make_stored_vs(
        "urn:v3:se:nested",
        None,
        None,
        None,
        vec![],
        vec![],
        vec![json!({
            "display": "All Group",
            "abstract": true,
            "contains": [
                {
                    "system": sys_missing,
                    "code": "N1",
                    "display": "Node One",
                    "contains": [
                        {"system": sys_missing, "code": "N1A", "display": "Leaf Alpha"},
                        {"system": sys_missing, "code": "N1B", "display": "Leaf Beta"},
                    ],
                },
                {"system": sys_missing, "code": "N2", "display": "Node Two"},
            ],
        })],
        Some(4),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "nested-excludeNested-true-ok",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_nested.clone()),
            p_bool("excludeNested", true),
            p_int("offset", 1),
            p_int("count", 2),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "nested-text-filter-ok",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_nested), p_str("filter", "Leaf")]),
    ));

    // Empty stored expansion
    let vs_empty = make_stored_vs(
        "urn:v3:se:empty",
        None,
        None,
        None,
        vec![],
        vec![],
        vec![],
        Some(0),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "empty-stored-expand-ok",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_empty.clone())]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "empty-stored-vc-false",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_empty),
            p_uri("system", sys_missing),
            p_code("code", "ANY"),
        ]),
    ));

    // R4 additionalUse extension vs R5 additionalUse field on stored designations
    let desig_r4_ext = json!({
        "language": "en",
        "use": {"system": SCT, "code": "900000000000013009", "display": "Synonym"},
        "extension": [{
            "url": EXT_ADDITIONAL_USE_R4,
            "valueCoding": {"system": "http://terminology.hl7.org/CodeSystem/designation-usage", "code": "display"},
        }],
        "value": "R4 Ext AdditionalUse",
    });
    let desig_r5_field = json!({
        "language": "en",
        "use": {"system": SCT, "code": "900000000000013009", "display": "Synonym"},
        "additionalUse": [
            {"system": "http://terminology.hl7.org/CodeSystem/designation-usage", "code": "display"},
        ],
        "value": "R5 Field AdditionalUse",
    });
    let vs_add_use = make_stored_vs(
        "urn:v3:se:additional-use",
        None,
        None,
        None,
        vec![],
        vec![json!({"name": "includeDesignations", "valueBoolean": true})],
        vec![json!({
            "system": sys_missing,
            "code": "AU1",
            "display": "Additional Use Concept",
            "designation": [if rel == "r5" { desig_r5_field } else { desig_r4_ext }],
        })],
        Some(1),
        None,
        vec![],
        rel,
    );
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "additional-use-stored-desig",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_add_use),
            p_bool("includeDesignations", true),
        ]),
    ));

    // Scale-driven randomized cross-product probes (ensures scale > 2 adds fresh coverage)
    let extra_n = scale.saturating_sub(1) * 2;
    for i in 0..extra_n {
        let lang = *pick(rng, &["en", "en-US", "de", "fr", "nl", "es"]);
        let stored_lang = *pick(rng, &["en", "en-US", "de", "fr"]);
        let act = rng.gen_bool(1, 2);
        let req_act = rng.gen_bool(1, 2);
        let vs_rand = make_stored_vs(
            &format!("urn:v3:se:rand:{rel}:{i}"),
            Some("1.0"),
            None,
            None,
            vec![],
            vec![
                json!({"name": "displayLanguage", "valueCode": stored_lang}),
                json!({"name": "activeOnly", "valueBoolean": act}),
            ],
            base_contains.clone(),
            Some(3),
            None,
            vec![],
            rel,
        );
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("rand-matrix-{i}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_rand),
                p_code("displayLanguage", lang),
                p_bool("activeOnly", req_act),
            ]),
        ));
    }

    // Targeted non-English SNOMED dialect/language cases when those editions are loaded
    for (ed_name, dialect_lang, fallback_code) in [
        ("sct-nl-20260930", "nl", "73211009"),
        ("sct-es-20250510", "es", "73211009"),
        ("sct-uk-20261021", "en-GB", "73211009"),
    ] {
        if let Some(ed) = corpus.editions.get(ed_name)
            && let Some(ref ver) = ed.version
        {
            let code = ed
                .active_codes
                .first()
                .map(|(c, _)| c.as_str())
                .unwrap_or(fallback_code);
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("non-en-{ed_name}-lookup"),
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", SCT),
                    p_str("version", ver),
                    p_code("code", code),
                    p_code("displayLanguage", dialect_lang),
                ]),
            ));
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("non-en-{ed_name}-expand"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res(
                        "valueSet",
                        json!({
                            "resourceType": "ValueSet",
                            "url": format!("urn:v3:se:non-en:{ed_name}:{rel}"),
                            "status": "active",
                            "compose": {
                                "include": [{
                                    "system": SCT,
                                    "version": ver,
                                    "concept": [{"code": code}],
                                }]
                            }
                        }),
                    ),
                    p_code("displayLanguage", dialect_lang),
                    p_bool("includeDesignations", true),
                ]),
            ));
        }
    }

    cases
}

// ---------------------------------------------------------------------------
// 2. vcl_v2_deep
// ---------------------------------------------------------------------------

fn vcl_animals_cs(url: &str) -> Value {
    json!({
        "resourceType": "CodeSystem",
        "id": "v3-vcl-animals",
        "url": url,
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "hierarchyMeaning": "is-a",
        "property": [
            {"code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code"},
            {"code": "group", "uri": "urn:v3:vcl:prop:group", "type": "code"},
            {"code": "tag", "uri": "urn:v3:vcl:prop:tag", "type": "string"},
        ],
        "concept": [
            {
                "code": "mammal",
                "display": "Mammal",
                "property": [{"code": "group", "valueCode": "vert"}],
                "concept": [
                    {
                        "code": "dog",
                        "display": "Dog",
                        "property": [
                            {"code": "group", "valueCode": "pet"},
                            {"code": "tag", "valueString": "domestic"},
                        ],
                        "concept": [
                            {
                                "code": "beagle",
                                "display": "Beagle",
                                "property": [{"code": "group", "valueCode": "pet"}],
                            }
                        ],
                    },
                    {
                        "code": "cat",
                        "display": "Cat",
                        "property": [
                            {"code": "group", "valueCode": "pet"},
                            {"code": "tag", "valueString": "feline"},
                        ],
                    },
                    {
                        "code": "wolf",
                        "display": "Wolf",
                        "property": [{"code": "group", "valueCode": "wild"}],
                    },
                ],
            },
            {
                "code": "bird",
                "display": "Bird",
                "property": [{"code": "group", "valueCode": "wild"}],
            },
        ],
    })
}

pub fn gen_vcl_v2_deep(
    _corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("v3vcl-{rel}-{seq:05}")
    };
    const FAM: &str = "vcl_v2_deep";

    let animals_sys = "urn:v3:vcl:animals";
    let extra_sys = "urn:v3:vcl:extra";
    let cs_animals = vcl_animals_cs(animals_sys);
    let cs_extra = simple_cs(extra_sys, "1.0");
    let vs_pets = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:vcl:vs-pets",
        "status": "active",
        "compose": {"include": [{"system": animals_sys, "concept": [{"code": "dog"}, {"code": "cat"}]}]},
    });
    let vs_groups = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:vcl:vs-groups",
        "status": "active",
        "compose": {"include": [{"system": animals_sys, "concept": [{"code": "pet"}]}]},
    });

    // -----------------------------------------------------------------------
    // 2A. GET /VCL endpoint (root-relative) — default system, limits, implicit URLs, operators
    // -----------------------------------------------------------------------
    let vcl_get = |id: String, sub: &str, path: String| {
        FuzzCase::get(id, FAM, sub, rel, path).with_root_relative()
    };

    cases.push(vcl_get(
        next_id(),
        "endpoint-default-sys-url",
        qs("/VCL", [("vcl", "male;female"), ("system", ADMIN_GENDER)]),
    ));
    cases.push(vcl_get(
        next_id(),
        "endpoint-default-sys-url-ver",
        qs(
            "/VCL",
            [
                ("vcl", "male"),
                ("system", &format!("{ADMIN_GENDER}|4.0.1")),
            ],
        ),
    ));
    cases.push(vcl_get(
        next_id(),
        "endpoint-empty-sys-400",
        qs("/VCL", [("vcl", "male"), ("system", "")]),
    ));
    let sys_1001 = format!("http://example.org/{}", "a".repeat(982));
    cases.push(vcl_get(
        next_id(),
        "endpoint-sys-gt-1000-400",
        qs("/VCL", [("vcl", "A"), ("system", sys_1001.as_str())]),
    ));
    let sys_1000 = format!("http://example.org/{}", "a".repeat(981));
    cases.push(vcl_get(
        next_id(),
        "endpoint-sys-eq-1000-ok",
        qs("/VCL", [("vcl", "A"), ("system", sys_1000.as_str())]),
    ));
    let implicit_arg = vcl_implicit_url(&format!("({ADMIN_GENDER})(male;female)"));
    cases.push(vcl_get(
        next_id(),
        "endpoint-implicit-v1-url",
        qs("/VCL", [("vcl", implicit_arg.as_str())]),
    ));

    for (sub, expr) in [
        (
            "endpoint-conj-cross-sys",
            "(http://example.org/a)c1,(http://example.org/b)c2",
        ),
        (
            "endpoint-and-code-filter",
            "(http://hl7.org/fhir/administrative-gender)(male,concept<<female)",
        ),
        ("endpoint-nested-excl", "(http://example.org/cs)(a;(b-c))"),
        (
            "endpoint-vs-incl-excl",
            "((http://hl7.org/fhir/administrative-gender)*)-(^http://hl7.org/fhir/ValueSet/administrative-gender)",
        ),
        (
            "endpoint-of-code-and-list",
            "(http://example.org/cs)(mammal.parent;{dog,cat}.parent)",
        ),
        (
            "endpoint-urn-and-star",
            "(urn:ietf:bcp:47)en;(urn:iso:std:iso:3166)*",
        ),
        (
            "endpoint-filter-ops-1",
            "(http://example.org/cs)(concept<<A,concept<B,concept>>C,concept<!D,concept!!<E,concept~<<F)",
        ),
        (
            "endpoint-filter-ops-2",
            "(http://example.org/cs)(prop=v1,prop/\"^A.*\",prop^{x,y},prop~^{z},prop^http://example.org/vs,prop~^http://example.org/vs,prop?true)",
        ),
    ] {
        cases.push(vcl_get(next_id(), sub, qs("/VCL", [("vcl", expr)])));
    }

    // -----------------------------------------------------------------------
    // 2B. GET & POST /ValueSet/$expand and POST /ValueSet/$validate-code
    //     with url=http://fhir.org/VCL?v1=... and inline cid: ValueSets
    // -----------------------------------------------------------------------
    for (sub, expr) in [
        ("get-expand-wildcard", format!("({ADMIN_GENDER})*")),
        ("get-expand-disj", format!("({ADMIN_GENDER})(male;female)")),
        ("get-expand-excl", format!("({ADMIN_GENDER})(*-unknown)")),
        ("get-expand-vs-caret", format!("^{ADMIN_GENDER_VS}")),
        ("get-expand-urn-iso", format!("({ISO3166})(US;CA;GB)")),
    ] {
        let u = vcl_implicit_url(&expr);
        cases.push(FuzzCase::get(
            next_id(),
            FAM,
            sub,
            rel,
            qs("/ValueSet/$expand", [("url", u.as_str())]),
        ));
    }

    // and-code-filter on ADMIN_GENDER
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "post-expand-and-code-filter-gender",
        rel,
        "/ValueSet/$expand",
        params(vec![p_uri(
            "url",
            vcl_implicit_url(&format!("({ADMIN_GENDER})(male,concept<<female)")),
        )]),
    ));

    // Inline CS expressions: and-code-filter, same-sys conj, cross-sys conj, nested exclusion,
    // ^url inclusion/exclusion, `of` filter, in/not-in/regex/exists/hierarchy filter ops
    let animals_tx = |mut ps: Vec<Value>| -> Value {
        ps.push(p_res("tx-resource", cs_animals.clone()));
        ps.push(p_res("tx-resource", cs_extra.clone()));
        ps.push(p_res("tx-resource", vs_pets.clone()));
        ps.push(p_res("tx-resource", vs_groups.clone()));
        params(ps)
    };

    let inline_and_cf_url = vcl_implicit_url(&format!("({animals_sys})(dog,concept<<mammal)"));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "post-expand-inline-and-code-filter",
        rel,
        "/ValueSet/$expand",
        animals_tx(vec![p_uri("url", &inline_and_cf_url)]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "post-vc-inline-and-code-filter-true",
        rel,
        "/ValueSet/$validate-code",
        animals_tx(vec![
            p_uri("url", &inline_and_cf_url),
            p_uri("system", animals_sys),
            p_code("code", "dog"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "post-vc-inline-and-code-filter-false",
        rel,
        "/ValueSet/$validate-code",
        animals_tx(vec![
            p_uri("url", &inline_and_cf_url),
            p_uri("system", animals_sys),
            p_code("code", "cat"),
        ]),
    ));

    for (sub, expr) in [
        (
            "post-expand-same-sys-conj",
            format!("({animals_sys})(concept<<mammal,group=pet)"),
        ),
        (
            "post-expand-cross-sys-conj",
            format!("({animals_sys})dog,({extra_sys})P1"),
        ),
        (
            "post-expand-nested-excl",
            format!("({animals_sys})(bird;(mammal-cat))"),
        ),
        ("post-expand-vs-incl", "^urn:v3:vcl:vs-pets".to_string()),
        (
            "post-expand-vs-excl",
            format!("(({animals_sys})*)-(^urn:v3:vcl:vs-pets)"),
        ),
        (
            "post-expand-of-code",
            format!("({animals_sys})(mammal.parent)"),
        ),
        (
            "post-expand-of-vs",
            format!("({animals_sys})(urn:v3:vcl:vs-pets.parent)"),
        ),
        (
            "post-expand-in-braces",
            format!("({animals_sys})(group^{{pet,wild}})"),
        ),
        (
            "post-expand-not-in-braces",
            format!("({animals_sys})(group~^{{wild}})"),
        ),
        (
            "post-expand-in-vs",
            format!("({animals_sys})(group^urn:v3:vcl:vs-groups)"),
        ),
        (
            "post-expand-not-in-vs",
            format!("({animals_sys})(group~^urn:v3:vcl:vs-groups)"),
        ),
        (
            "post-expand-desc-of",
            format!("({animals_sys})(concept<mammal)"),
        ),
        (
            "post-expand-generalizes",
            format!("({animals_sys})(concept>>beagle)"),
        ),
        (
            "post-expand-child-of",
            format!("({animals_sys})(concept<!mammal)"),
        ),
        (
            "post-expand-regex",
            format!("({animals_sys})(display/\"^D.*\")"),
        ),
        ("post-expand-exists", format!("({animals_sys})(tag?true)")),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            sub,
            rel,
            "/ValueSet/$expand",
            animals_tx(vec![p_uri("url", vcl_implicit_url(&expr))]),
        ));
    }

    // $validate-code with VCL url on ADMIN_GENDER (true + false)
    let gender_disj_url = vcl_implicit_url(&format!("({ADMIN_GENDER})(male;female)"));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "post-vc-vcl-gender-true",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_uri("url", &gender_disj_url),
            p_uri("system", ADMIN_GENDER),
            p_code("code", "male"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "post-vc-vcl-gender-false",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_uri("url", &gender_disj_url),
            p_uri("system", ADMIN_GENDER),
            p_code("code", "other"),
        ]),
    ));

    // Inline cid: ValueSet (compiled shape) on $expand and $validate-code
    let cid_base = json!({
        "resourceType": "ValueSet",
        "status": "draft",
        "compose": {
            "include": [{
                "system": ADMIN_GENDER,
                "concept": [{"code": "male"}, {"code": "female"}],
            }]
        }
    });
    let cid_url = format!("cid:{}", vcl_cid_hash(&cid_base.to_string()));
    let mut cid_vs = cid_base;
    cid_vs["url"] = json!(cid_url);
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "post-expand-inline-cid-vs",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", cid_vs.clone())]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "post-vc-inline-cid-vs-true",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", cid_vs),
            p_uri("system", ADMIN_GENDER),
            p_code("code", "female"),
        ]),
    ));

    // -----------------------------------------------------------------------
    // 2C. Invalid VCL syntax edge cases
    // -----------------------------------------------------------------------
    let deep_105 = format!("{}({ADMIN_GENDER})male{}", "(".repeat(105), ")".repeat(105));
    for (sub, expr) in [
        ("invalid-whitespace", "   "),
        ("invalid-newline-quoted", "(http://example.org/cs)\"a\nb\""),
        ("invalid-cr-quoted", "(http://example.org/cs)\"a\rb\""),
        ("invalid-empty-quoted", "(http://example.org/cs)\"\""),
        ("invalid-braces-in-uri", "(http://example.org/a{b})c"),
        ("invalid-semi-in-uri", "(http://example.org/a;b)c"),
        ("invalid-comma-in-uri", "(http://example.org/a,b)c"),
        ("invalid-systemless-code", "male"),
        ("invalid-systemless-filter", "concept<<male"),
        ("invalid-unmatched-open", "((http://example.org/cs)a"),
        ("invalid-unmatched-close", "(http://example.org/cs)a))"),
        (
            "invalid-top-tilde-caret",
            "~^http://hl7.org/fhir/ValueSet/administrative-gender",
        ),
        ("invalid-deep-nesting-105", deep_105.as_str()),
    ] {
        cases.push(vcl_get(next_id(), sub, qs("/VCL", [("vcl", expr)])));
    }

    // Bad percent-encoding & deep nesting via $expand / $validate-code url=http://fhir.org/VCL?v1=...
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "invalid-pct-zz-expand",
        rel,
        "/ValueSet/$expand",
        params(vec![p_uri("url", "http://fhir.org/VCL?v1=%ZZ")]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "invalid-pct-utf8-expand",
        rel,
        "/ValueSet/$expand",
        params(vec![p_uri("url", "http://fhir.org/VCL?v1=%E0%A4%A")]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "invalid-pct-trunc-vc",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_uri("url", "http://fhir.org/VCL?v1=%2"),
            p_uri("system", ADMIN_GENDER),
            p_code("code", "male"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "invalid-deep-nesting-expand",
        rel,
        "/ValueSet/$expand",
        params(vec![p_uri("url", vcl_implicit_url(&deep_105))]),
    ));

    // Scale-driven randomized VCL combinations for scale >= 3
    let extra_n = scale.saturating_sub(2) * 4;
    for i in 0..extra_n {
        let c1 = *pick(rng, &["male", "female", "other", "unknown"]);
        let c2 = *pick(rng, &["male", "female", "other", "unknown"]);
        let op = *pick(rng, &[";", ",", "-"]);
        let expr = format!("({ADMIN_GENDER})({c1}{op}{c2})");
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("rand-vcl-expand-{i}"),
            rel,
            "/ValueSet/$expand",
            params(vec![p_uri("url", vcl_implicit_url(&expr))]),
        ));
    }

    cases
}

// ---------------------------------------------------------------------------
// 3. param_types_modifiers_batch_deep
// ---------------------------------------------------------------------------

/// Build a valid inline CodeSystem > 36 KB (exceeding both 20 KB and `UPLOAD_BYTES` = 32 KB)
/// to exercise `uploads.rs` deferred `tx-resource` fast-path & FHIRPath `Parameters.parameter[N]`.
fn large_inline_cs(url: &str, version: &str) -> Value {
    let mut concepts = Vec::with_capacity(280);
    for i in 0..280 {
        concepts.push(json!({
            "code": format!("BIG{i:04}"),
            "display": format!("Large Deferred CodeSystem Concept Entry Number {i:04}"),
            "definition": format!("Detailed clinical definition payload for concept BIG{i:04} ensuring the serialized CodeSystem exceeds 32 KiB."),
        }));
    }
    json!({
        "resourceType": "CodeSystem",
        "id": "v3-large-cs",
        "url": url,
        "version": version,
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "concept": concepts,
    })
}

pub fn gen_param_types_modifiers_batch_deep(
    _corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("v3pmb-{rel}-{seq:05}")
    };
    const FAM: &str = "param_types_modifiers_batch_deep";
    let eq_k = if rel == "r5" {
        "relationship"
    } else {
        "equivalence"
    };
    let unk_mod = json!([{"url": "urn:v3:mod:unknown", "valueBoolean": true}]);

    // -----------------------------------------------------------------------
    // 3A. Nested Coding / CodeableConcept invalid primitives + positive baselines
    // -----------------------------------------------------------------------
    // Positive baselines across $validate-code (true & false), $lookup, $subsumes
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "coding-valid-cs-vc-true",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![p_coding(
            "coding",
            json!({"system": ADMIN_GENDER, "code": "male", "userSelected": true}),
        )]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "coding-valid-cs-vc-false",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![p_coding(
            "coding",
            json!({"system": ADMIN_GENDER, "code": "no-such-code"}),
        )]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "cc-valid-vs-vc-true",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_cc(
                "codeableConcept",
                json!({"coding": [{"system": ADMIN_GENDER, "code": "female"}], "text": "Female"}),
            ),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "coding-valid-lookup",
        rel,
        "/CodeSystem/$lookup",
        params(vec![p_coding(
            "coding",
            json!({"system": ADMIN_GENDER, "code": "male"}),
        )]),
    ));

    // Invalid nested Coding primitives across $validate-code, $lookup, $subsumes, $translate
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "coding-code-int-vc-400",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![p_coding(
            "coding",
            json!({"system": ADMIN_GENDER, "code": 42}),
        )]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "coding-system-int-vs-vc-400",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_coding("coding", json!({"system": 123, "code": "male"})),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "coding-userSelected-str-vc-400",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_coding(
                "coding",
                json!({"system": ADMIN_GENDER, "code": "male", "userSelected": "true"}),
            ),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "coding-code-int-lookup-400",
        rel,
        "/CodeSystem/$lookup",
        params(vec![p_coding(
            "coding",
            json!({"system": ADMIN_GENDER, "code": 42}),
        )]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "coding-code-int-subsumes-400",
        rel,
        "/CodeSystem/$subsumes",
        params(vec![
            p_coding("codingA", json!({"system": ADMIN_GENDER, "code": 42})),
            p_coding("codingB", json!({"system": ADMIN_GENDER, "code": "male"})),
        ]),
    ));
    let cm_base = json!({
        "resourceType": "ConceptMap",
        "url": "urn:v3:pmb:cm",
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": ADMIN_GENDER,
            "target": ADMIN_GENDER,
            "element": [{
                "code": "male",
                "target": [{"code": "female", eq_k: "equivalent"}],
            }],
        }],
    });
    let tr_coding_param = if rel == "r5" {
        "sourceCoding"
    } else {
        "coding"
    };
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "coding-code-int-translate-400",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_res("tx-resource", cm_base.clone()),
            p_uri("url", "urn:v3:pmb:cm"),
            p_coding(tr_coding_param, json!({"system": ADMIN_GENDER, "code": 42})),
        ]),
    ));

    // Invalid nested CodeableConcept primitives
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "cc-text-int-400",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_cc(
                "codeableConcept",
                json!({"text": 99, "coding": [{"system": ADMIN_GENDER, "code": "male"}]}),
            ),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "cc-coding-elem-int-400",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_cc(
                "codeableConcept",
                json!({"coding": [{"system": ADMIN_GENDER, "code": 42, "display": 7}]}),
            ),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "cc-coding-not-array-400",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_cc("codeableConcept", json!({"coding": "not-an-array"})),
        ]),
    ));

    // -----------------------------------------------------------------------
    // 3B. Multi-value[x], scalar type mismatches, withdrawn cache-id
    // -----------------------------------------------------------------------
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "multi-valuex-array",
        rel,
        "/ValueSet/$expand",
        params(vec![json!({
            "name": "url",
            "valueUri": ADMIN_GENDER_VS,
            "valueString": [],
        })]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "multi-valuex-object",
        rel,
        "/ValueSet/$expand",
        params(vec![json!({
            "name": "url",
            "valueUri": ADMIN_GENDER_VS,
            "valueString": {},
        })]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "multi-valuex-string",
        rel,
        "/ValueSet/$expand",
        params(vec![json!({
            "name": "url",
            "valueUri": ADMIN_GENDER_VS,
            "valueString": "foo",
        })]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "bool-as-str-invalid-type-400",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            json!({"name": "activeOnly", "valueBoolean": "false"}),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "int-as-str-invalid-type-400",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            json!({"name": "count", "valueInteger": "5"}),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "int-as-valueString-valid-200",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_str("count", "5"),
            p_str("activeOnly", "false"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "int-float-1-5-400",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            json!({"name": "count", "valueInteger": 1.5}),
        ]),
    ));

    // Withdrawn cache-id in query, top-level, nested profile, and $batch-validate-code entry
    cases.push(FuzzCase::get(
        next_id(),
        FAM,
        "cache-id-withdrawn-query-400",
        rel,
        qs(
            "/ValueSet/$expand",
            [("url", ADMIN_GENDER_VS), ("cache-id", "test-cid")],
        ),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "cache-id-withdrawn-top-400",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            json!({"name": "cache-id", "valueId": "test-cid"}),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "cache-id-withdrawn-profile-400",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_res(
                "profile",
                params(vec![json!({"name": "cache-id", "valueId": "test-cid"})]),
            ),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "cache-id-withdrawn-batch-entry-400",
        rel,
        "/ValueSet/$batch-validate-code",
        params(vec![p_res(
            "validation",
            params(vec![
                p_uri("url", ADMIN_GENDER_VS),
                p_uri("system", ADMIN_GENDER),
                p_code("code", "male"),
                json!({"name": "cache-id", "valueId": "test-cid"}),
            ]),
        )]),
    ));

    // -----------------------------------------------------------------------
    // 3C. Large (>32 KB) inline tx-resource CodeSystems BEFORE & AFTER invalid params
    // -----------------------------------------------------------------------
    let big_url_1 = "urn:v3:pmb:large-cs-1";
    let big_url_2 = "urn:v3:pmb:large-cs-2";
    let big_cs_1 = large_inline_cs(big_url_1, "1.0");
    let big_cs_2 = large_inline_cs(big_url_2, "1.0");
    let big_vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:pmb:large-vs",
        "status": "active",
        "compose": {"include": [{"system": big_url_1}]},
    });

    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "large-tx-valid-expand",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("tx-resource", big_cs_1.clone()),
            p_res("valueSet", big_vs),
            p_int("count", 5),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "large-tx-before-invalid-coding",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![
            p_res("tx-resource", big_cs_1.clone()),
            p_coding("coding", json!({"system": big_url_1, "code": 42})),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "two-large-tx-before-invalid-count",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("tx-resource", big_cs_1.clone()),
            p_res("tx-resource", big_cs_2),
            json!({"name": "count", "valueInteger": 1.5}),
            p_uri("url", ADMIN_GENDER_VS),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "large-tx-after-invalid-coding",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![
            p_coding("coding", json!({"system": big_url_1, "code": 42})),
            p_res("tx-resource", big_cs_1.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "large-tx-before-param-modifier",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("tx-resource", big_cs_1.clone()),
            json!({
                "name": "url",
                "valueUri": ADMIN_GENDER_VS,
                "modifierExtension": unk_mod.clone(),
            }),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "large-tx-before-cache-id",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("tx-resource", big_cs_1),
            json!({"name": "cache-id", "valueId": "after-large-tx"}),
            p_uri("url", ADMIN_GENDER_VS),
        ]),
    ));

    // -----------------------------------------------------------------------
    // 3D. modifierExtension matrix across $expand, $validate-code, $lookup, $translate, $compare
    // -----------------------------------------------------------------------
    // Parameters.parameter & nested part modifierExtension -> 400
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "mod-param-top-400",
        rel,
        "/ValueSet/$expand",
        params(vec![json!({
            "name": "url",
            "valueUri": ADMIN_GENDER_VS,
            "modifierExtension": unk_mod.clone(),
        })]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "mod-param-part-400",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            json!({
                "name": "extra",
                "part": [{"name": "sub", "valueString": "x", "modifierExtension": unk_mod.clone()}],
            }),
        ]),
    ));

    // ValueSet, ValueSet.compose, ValueSet.compose.include modifierExtension
    let vs_mod_root = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:pmb:vs-mod-root",
        "status": "active",
        "modifierExtension": unk_mod.clone(),
        "compose": {"include": [{"system": ADMIN_GENDER}]},
    });
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "mod-vs-root-expand-422",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_mod_root.clone())]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "mod-vs-root-vc-422",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_mod_root.clone()),
            p_uri("system", ADMIN_GENDER),
            p_code("code", "male"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "mod-vs-root-compare-422",
        rel,
        "/ValueSet/$compare",
        params(vec![
            p_res("tx-resource", vs_mod_root),
            p_uri("left", "urn:v3:pmb:vs-mod-root"),
            p_uri("right", ADMIN_GENDER_VS),
        ]),
    ));

    let vs_mod_compose = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:pmb:vs-mod-compose",
        "status": "active",
        "compose": {
            "modifierExtension": unk_mod.clone(),
            "include": [{"system": ADMIN_GENDER}],
        },
    });
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "mod-vs-compose-expand-422",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_mod_compose)]),
    ));

    let vs_mod_include = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:pmb:vs-mod-include",
        "status": "active",
        "compose": {
            "include": [{"system": ADMIN_GENDER, "modifierExtension": unk_mod.clone()}],
        },
    });
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "mod-vs-include-vc-422",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_mod_include),
            p_uri("system", ADMIN_GENDER),
            p_code("code", "male"),
        ]),
    ));

    // CodeSystem & CodeSystem supplement modifierExtension
    let mut cs_mod = simple_cs("urn:v3:pmb:cs-mod", "1.0");
    cs_mod["modifierExtension"] = unk_mod.clone();
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "mod-cs-lookup-422",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_res("tx-resource", cs_mod.clone()),
            p_uri("system", "urn:v3:pmb:cs-mod"),
            p_code("code", "P1"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "mod-cs-vc-422",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![
            p_res("tx-resource", cs_mod),
            p_uri("system", "urn:v3:pmb:cs-mod"),
            p_code("code", "P1"),
        ]),
    ));

    let supp_mod = json!({
        "resourceType": "CodeSystem",
        "url": "urn:v3:pmb:supp-mod",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": ADMIN_GENDER,
        "concept": [{
            "code": "male",
            "modifierExtension": unk_mod.clone(),
            "designation": [{"language": "de", "value": "Maennlich"}],
        }],
    });
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "mod-cs-supp-expand-422",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("tx-resource", supp_mod.clone()),
            p_uri("url", ADMIN_GENDER_VS),
            p_canon("useSupplement", "urn:v3:pmb:supp-mod"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "mod-cs-supp-vc-422",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("tx-resource", supp_mod),
            p_uri("url", ADMIN_GENDER_VS),
            p_uri("system", ADMIN_GENDER),
            p_code("code", "male"),
            p_canon("useSupplement", "urn:v3:pmb:supp-mod"),
        ]),
    ));

    // ConceptMap, ConceptMap.group, ConceptMap.group.element, and KNOWN target equivalence modifier
    let mut cm_mod_root = cm_base.clone();
    cm_mod_root["url"] = json!("urn:v3:pmb:cm-mod-root");
    cm_mod_root["modifierExtension"] = unk_mod.clone();
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "mod-cm-root-translate-422",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_res("tx-resource", cm_mod_root),
            p_uri("url", "urn:v3:pmb:cm-mod-root"),
            p_uri("system", ADMIN_GENDER),
            p_code("code", "male"),
        ]),
    ));

    let mut cm_mod_group = cm_base.clone();
    cm_mod_group["url"] = json!("urn:v3:pmb:cm-mod-group");
    cm_mod_group["group"][0]["modifierExtension"] = unk_mod.clone();
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "mod-cm-group-translate-422",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_res("tx-resource", cm_mod_group),
            p_uri("url", "urn:v3:pmb:cm-mod-group"),
            p_uri("system", ADMIN_GENDER),
            p_code("code", "male"),
        ]),
    ));

    let mut cm_mod_elem = cm_base.clone();
    cm_mod_elem["url"] = json!("urn:v3:pmb:cm-mod-elem");
    cm_mod_elem["group"][0]["element"][0]["modifierExtension"] = unk_mod;
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "mod-cm-elem-translate-422",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_res("tx-resource", cm_mod_elem),
            p_uri("url", "urn:v3:pmb:cm-mod-elem"),
            p_uri("system", ADMIN_GENDER),
            p_code("code", "male"),
        ]),
    ));

    // Known ConceptMap target equivalence modifierExtension -> accepted (200)
    let mut cm_known_mod = cm_base.clone();
    cm_known_mod["url"] = json!("urn:v3:pmb:cm-known-mod");
    cm_known_mod["group"][0]["element"][0]["target"][0]["modifierExtension"] =
        json!([{"url": EXT_CM_TARGET_EQUIV, "valueCode": "equal"}]);
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "mod-cm-known-target-equiv-ok",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_res("tx-resource", cm_known_mod),
            p_uri("url", "urn:v3:pmb:cm-known-mod"),
            p_uri("system", ADMIN_GENDER),
            p_code("code", "male"),
        ]),
    ));

    // -----------------------------------------------------------------------
    // 3E. POST / (FHIR batch Bundle at /r4 and /r5)
    // -----------------------------------------------------------------------
    let batch_mixed = json!({
        "resourceType": "Bundle",
        "type": "batch",
        "entry": [
            {
                "request": {"method": "POST", "url": "ValueSet/$expand"},
                "resource": params(vec![p_uri("url", ADMIN_GENDER_VS), p_int("count", 3)]),
            },
            {
                "request": {"method": "POST", "url": "ValueSet/$validate-code"},
                "resource": params(vec![
                    p_uri("url", ADMIN_GENDER_VS),
                    p_uri("system", ADMIN_GENDER),
                    p_code("code", "male"),
                ]),
            },
            {
                "request": {
                    "method": "GET",
                    "url": format!("CodeSystem/$lookup?system={ADMIN_GENDER}&code=male"),
                },
            },
            {
                "request": {"method": "POST", "url": "CodeSystem/$subsumes"},
                "resource": params(vec![
                    p_uri("system", ADMIN_GENDER),
                    p_code("codeA", "male"),
                    p_code("codeB", "male"),
                ]),
            },
            {
                "request": {"method": "POST", "url": "ConceptMap/$translate"},
                "resource": params(vec![
                    p_res("tx-resource", cm_base),
                    p_uri("url", "urn:v3:pmb:cm"),
                    p_uri("system", ADMIN_GENDER),
                    p_code("code", "male"),
                ]),
            },
        ],
    });
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "batch-bundle-mixed-ops",
        rel,
        "/",
        batch_mixed,
    ));

    let batch_with_invalid = json!({
        "resourceType": "Bundle",
        "type": "batch",
        "entry": [
            {
                "request": {"method": "GET", "url": format!("CodeSystem/$lookup?system={ADMIN_GENDER}&code=female")},
            },
            {
                "resource": params(vec![p_uri("url", ADMIN_GENDER_VS)]),
            },
            {
                "request": {"method": "POST", "url": "Patient/$everything"},
            },
            {
                "request": {"method": "DELETE", "url": "ValueSet/administrative-gender"},
            },
        ],
    });
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "batch-bundle-mixed-invalid-entries",
        rel,
        "/",
        batch_with_invalid,
    ));

    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "batch-bundle-transaction-type",
        rel,
        "/",
        json!({"resourceType": "Bundle", "type": "transaction", "entry": []}),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "batch-bundle-empty",
        rel,
        "/",
        json!({"resourceType": "Bundle", "type": "batch", "entry": []}),
    ));

    // Scale-driven randomized invalid-type probes for scale >= 3
    let extra_n = scale.saturating_sub(2) * 3;
    let bad_vals = [json!(42), json!(true), json!([]), json!({})];
    for i in 0..extra_n {
        let bad_val = pick(rng, &bad_vals).clone();
        let field = *pick(rng, &["code", "system", "display", "version"]);
        let mut coding = serde_json::Map::new();
        coding.insert("system".into(), json!(ADMIN_GENDER));
        coding.insert("code".into(), json!("male"));
        coding.insert(field.into(), bad_val);
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("rand-invalid-coding-{i}"),
            rel,
            "/CodeSystem/$validate-code",
            params(vec![p_coding("coding", Value::Object(coding))]),
        ));
    }

    cases
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::generators::{all_stateless_families, generate_all};
    use crate::types::EditionSample;

    #[test]
    fn test_v3_families_registered_deterministic_and_target_counts() {
        let registered: HashSet<&str> = all_stateless_families()
            .into_iter()
            .map(|s| s.family)
            .collect();
        for fam in [
            "stored_expansion_deep",
            "vcl_v2_deep",
            "param_types_modifiers_batch_deep",
        ] {
            assert!(
                registered.contains(fam),
                "expected {fam} to be registered in all_stateless_families()"
            );
        }

        let corpus = FuzzCorpus::default();
        let releases = vec!["r4".to_string(), "r5".to_string()];
        let only = vec![
            "stored_expansion_deep".to_string(),
            "vcl_v2_deep".to_string(),
            "param_types_modifiers_batch_deep".to_string(),
        ];
        let run1 = generate_all(&corpus, 20261202, 2, &releases, Some(&only));
        let run2 = generate_all(&corpus, 20261202, 2, &releases, Some(&only));
        assert_eq!(run1.len(), run2.len());
        for (a, b) in run1.iter().zip(run2.iter()) {
            assert_eq!(a.case_id, b.case_id);
            assert_eq!(a.path, b.path);
            assert_eq!(a.body, b.body);
            assert_eq!(a.headers, b.headers);
        }

        let mut seen_ids = HashSet::new();
        for c in &run1 {
            assert!(
                seen_ids.insert(c.case_id.clone()),
                "duplicate case_id {}",
                c.case_id
            );
        }

        for fam in &only {
            for rel in &releases {
                let n = run1
                    .iter()
                    .filter(|c| c.family == *fam && c.release == *rel)
                    .count();
                assert!(
                    (40..=60).contains(&n),
                    "expected 40..=60 cases for {fam} ({rel}) at scale=2, got {n}"
                );
            }
        }
    }

    #[test]
    fn test_v3_stored_expansion_and_non_english_editions() {
        let mut corpus = FuzzCorpus::default();
        for (name, ver) in [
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
            corpus.editions.insert(
                name.to_string(),
                EditionSample {
                    name: name.to_string(),
                    system: SCT.to_string(),
                    version: Some(ver.to_string()),
                    active_codes: vec![("73211009".to_string(), "Diabetes".to_string())],
                    ..Default::default()
                },
            );
        }

        let mut rng_r4 = Rng::seed(1);
        let r4_cases = gen_stored_expansion_deep(&corpus, &mut rng_r4, 2, "r4");
        let mut rng_r5 = Rng::seed(1);
        let r5_cases = gen_stored_expansion_deep(&corpus, &mut rng_r5, 2, "r5");

        assert!(r4_cases.iter().any(|c| c.path == "/ValueSet/$expand"));
        assert!(
            r4_cases
                .iter()
                .any(|c| c.path == "/ValueSet/$validate-code")
        );
        assert!(
            r4_cases
                .iter()
                .any(|c| c.subkind == "non-en-sct-nl-20260930-lookup")
        );
        assert!(
            r4_cases
                .iter()
                .any(|c| c.subkind == "non-en-sct-es-20250510-expand")
        );
        assert!(
            r4_cases
                .iter()
                .any(|c| c.subkind == "non-en-sct-uk-20261021-expand")
        );

        // Verify R4 uses extension for additionalUse while R5 uses native additionalUse field
        let r4_au = r4_cases
            .iter()
            .find(|c| c.subkind == "additional-use-stored-desig")
            .unwrap();
        let r4_str = r4_au.body.as_ref().unwrap().to_string();
        assert!(r4_str.contains(EXT_ADDITIONAL_USE_R4));

        let r5_au = r5_cases
            .iter()
            .find(|c| c.subkind == "additional-use-stored-desig")
            .unwrap();
        let r5_str = r5_au.body.as_ref().unwrap().to_string();
        assert!(r5_str.contains("\"additionalUse\""));
    }

    #[test]
    fn test_v3_vcl_v2_deep_coverage() {
        let corpus = FuzzCorpus::default();
        let mut rng = Rng::seed(7);
        let cases = gen_vcl_v2_deep(&corpus, &mut rng, 2, "r4");

        assert!(
            cases
                .iter()
                .any(|c| c.root_relative && c.path.starts_with("/VCL?"))
        );
        assert!(
            cases
                .iter()
                .any(|c| c.subkind == "endpoint-sys-gt-1000-400")
        );
        assert!(
            cases
                .iter()
                .any(|c| c.subkind == "post-expand-inline-and-code-filter")
        );
        assert!(cases.iter().any(|c| c.subkind == "post-expand-of-code"));
        assert!(
            cases
                .iter()
                .any(|c| c.subkind == "post-expand-inline-cid-vs")
        );
        assert!(
            cases
                .iter()
                .any(|c| c.subkind == "invalid-deep-nesting-105")
        );
        assert!(cases.iter().any(|c| c.subkind == "invalid-pct-zz-expand"));
    }

    #[test]
    fn test_v3_param_types_modifiers_batch_coverage() {
        let corpus = FuzzCorpus::default();
        let mut rng = Rng::seed(9);
        let cases = gen_param_types_modifiers_batch_deep(&corpus, &mut rng, 2, "r5");

        // Verify large inline tx-resource exceeds both 20 KB and 32 KB UPLOAD_BYTES
        let big = cases
            .iter()
            .find(|c| c.subkind == "large-tx-before-invalid-coding")
            .unwrap();
        let body_len = big.body.as_ref().unwrap().to_string().len();
        assert!(
            body_len > 32 * 1024,
            "expected large tx-resource body > 32 KiB, got {body_len}"
        );

        assert!(
            cases
                .iter()
                .any(|c| c.subkind == "large-tx-after-invalid-coding")
        );
        assert!(
            cases
                .iter()
                .any(|c| c.subkind == "cache-id-withdrawn-profile-400")
        );
        assert!(
            cases
                .iter()
                .any(|c| c.subkind == "cache-id-withdrawn-batch-entry-400")
        );
        assert!(
            cases
                .iter()
                .any(|c| c.subkind == "mod-cm-known-target-equiv-ok")
        );
        assert!(
            cases.iter().any(|c| c.method == "POST"
                && c.path == "/"
                && c.subkind == "batch-bundle-mixed-ops")
        );
    }
}
