//! Fuzz Suite v5 adversarial torture generators (2 families):
//! - `procedural_search_and_ecl_deep` (stateless, ~160–200 cases at `scale=3` across R4 & R5):
//!   1. All 7 built-in procedural providers (`UCUM`, `BCP-47`, `BCP-13 MIME`, `ISO-3166`,
//!      `ISO-4217`, `USPS`, `RFC 3986`) across `$lookup`, `$validate-code`, `$subsumes`, and
//!      filtered `$expand`.
//!   2. Deep REST search torture on `/CodeSystem`, `/ValueSet`, and `/ConceptMap` (`_count`,
//!      `_offset`, `_elements`, `_summary`, `:below`, `:contains`, `:exact`, `content-mode`,
//!      `supplements`, `system`, `source-uri`, `target-uri`, `_sort`, combined multi-criteria,
//!      without duplicate param names).
//!   3. Deep SNOMED ECL v2 stress (concrete value refinements, cardinality, multi-group,
//!      reverse attributes, dotted/chained attributes, `!!>`/`!!<`, `{{ M ... }}`, `{{ C ... }}`,
//!      `{{ + HISTORY-MIN/MOD/MAX }}` with refinements & `MINUS`/`AND`/`OR`, plus `$validate-code`
//!      of SNOMED concepts and SCG expressions against ECL ValueSets). Gracefully skipped when
//!      SNOMED is absent from `FuzzCorpus`.
//! - `closure_and_session_deep` (stateful, deterministic under `--seed` and `--scale`, wired into
//!   the stateful runner alongside `stateful_cache` and `stateful_closure`):
//!   1. Deep `$closure` torture: multi-CodeSystem (SNOMED + 4-hop & diamond DAG inline CS +
//!      ICD-11 / LOINC when present), incremental adds, idempotency, `version=0` full resync,
//!      explicit older `version=1`, mixed unknown/invalid + valid codes, `displayLanguage=de` +
//!      `useSupplement`, and non-`is-a` `hierarchyMeaning` (`part-of`, `grouped-by`,
//!      `classified-with`).
//!   2. Deep `X-Cache-Id` session torture: upload inline CodeSystem + ValueSets + ConceptMap +
//!      supplement under `X-Cache-Id`, then reuse them WITHOUT resending `tx-resource` across
//!      `$expand` (`activeOnly`, `count`, `offset`, `property=*`), `$validate-code`, `$lookup`,
//!      `$translate`, `$compare`, and `$batch-validate-code`; plus in-session semver shadowing/
//!      updating (`1.0.0` -> `1.1.0` -> `2.0.0`).

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::stateful::{StatefulScenario, StatefulStep};
use crate::types::{EditionSample, FuzzCase, FuzzCorpus, Rng};

use super::{
    ADMIN_GENDER, ADMIN_GENDER_VS, BCP47, EXT_VS_SUPP, ICD11_MMS, ISO3166, ISO4217, LOINC, MIME,
    SCT, UCUM, URI_SYS, USPS, case_raw, derive_seed, ecl_implicit_url, ecl_vs, first_edition,
    form_encode, p_bool, p_canon, p_code, p_coding, p_int, p_res, p_str, p_uri, params, pick, qs,
    val_str,
};

fn p_datetime(name: &str, val: &str) -> Value {
    json!({ "name": name, "valueDateTime": val })
}

fn hdr_cache(var: &str) -> BTreeMap<String, String> {
    let mut h = BTreeMap::new();
    h.insert("X-Cache-Id".to_string(), format!("{{{{{var}}}}}"));
    h
}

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

// ---------------------------------------------------------------------------
// 1. procedural_search_and_ecl_deep (~160–200 cases at scale=3 across R4 & R5)
// ---------------------------------------------------------------------------

pub fn gen_procedural_search_and_ecl_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("v5pse-{rel}-{seq:05}")
    };
    const FAM: &str = "procedural_search_and_ecl_deep";

    // =======================================================================
    // 1A. All 7 built-in procedural providers: $lookup, $validate-code,
    //     $subsumes, and filtered $expand
    // =======================================================================

    // --- $lookup across all 7 procedural providers ---
    let ucum_lookup_codes = ["mg/{dl}", "10*6/uL", "mm[Hg]", "[lb_av]", "1"];
    let ucum_l1 = *pick(rng, &ucum_lookup_codes);
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "proc-ucum-lk-star-annotated",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_uri("system", UCUM),
            p_code("code", "mg/{dl}"),
            p_code("property", "*"),
            p_code("displayLanguage", "de"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "proc-ucum-lk-coding-date",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_coding("coding", json!({"system": UCUM, "code": "10*6/uL"})),
            p_code("property", "display"),
            p_datetime("date", "2025-01-01"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "proc-ucum-lk-unity-and-lb",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_uri("system", UCUM),
            p_code("code", if rel == "r4" { "[lb_av]" } else { "1" }),
            p_code("property", "parent"),
            p_code("property", "child"),
            p_code("displayLanguage", "en"),
        ]),
    ));

    // BCP-47 $lookup: script+region, variant, private-use, grandfathered, invalid
    for (sub, code, prop, lang) in [
        ("proc-bcp47-lk-script-region", "zh-Hans-CN", "*", "fr"),
        ("proc-bcp47-lk-sr-latn", "sr-Latn-RS", "parent", "de"),
        ("proc-bcp47-lk-grandfathered", "i-klingon", "display", "es"),
        ("proc-bcp47-lk-variant", "de-CH-1996", "child", "de"),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            sub,
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", BCP47),
                p_code("code", code),
                p_code("property", prop),
                p_code("displayLanguage", lang),
            ]),
        ));
    }

    // BCP-13 MIME $lookup: quoted/escaped params & FHIR media type
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "proc-mime-lk-fhir-coding",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_coding(
                "coding",
                json!({"system": MIME, "code": "application/fhir+json; fhirVersion=4.0"}),
            ),
            p_code("property", "*"),
            p_datetime("date", "2024-06-01"),
        ]),
    ));

    // ISO-3166 $lookup: 2-letter, 3-letter, numeric
    for (sub, code, prop, lang) in [
        ("proc-iso3166-lk-alpha2", "US", "*", "de"),
        ("proc-iso3166-lk-alpha3", "USA", "parent", "fr"),
        ("proc-iso3166-lk-numeric", "840", "child", "es"),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            sub,
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", ISO3166),
                p_code("code", code),
                p_code("property", prop),
                p_code("displayLanguage", lang),
            ]),
        ));
    }

    // ISO-4217 $lookup: active & historical/inactive
    for (sub, code, lang) in [
        ("proc-iso4217-lk-usd", "USD", "en"),
        ("proc-iso4217-lk-dem-inactive", "DEM", "de"),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            sub,
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", ISO4217),
                p_code("code", code),
                p_code("property", "*"),
                p_code("displayLanguage", lang),
                p_datetime("date", "2024-01-15"),
            ]),
        ));
    }

    // USPS $lookup + RFC 3986 $lookup
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "proc-usps-lk-ca",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_coding("coding", json!({"system": USPS, "code": "CA"})),
            p_code("property", "*"),
            p_code("displayLanguage", "en"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "proc-rfc3986-lk-uri",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_uri("system", URI_SYS),
            p_code("code", "http://hl7.org/fhir"),
            p_code("property", "*"),
        ]),
    ));

    // --- $validate-code across all 7 procedural providers ---
    type ProcVcSpec<'a> = (&'a str, &'a str, &'a str, Option<&'a str>, Option<bool>);
    let proc_vc_specs: &[ProcVcSpec<'_>] = &[
        (
            "proc-ucum-vc-wrong-display",
            UCUM,
            "mm[Hg]",
            Some("Wrong Pressure Unit"),
            None,
        ),
        ("proc-ucum-vc-case-sensitive", UCUM, "MG/DL", None, None),
        (
            "proc-bcp47-vc-valid-ext",
            BCP47,
            "en-US-x-twain",
            None,
            None,
        ),
        ("proc-bcp47-vc-invalid", BCP47, "zz-999", None, None),
        (
            "proc-mime-vc-quoted",
            MIME,
            "text/html; charset=\"utf-8\"; boundary=\"a;b\"",
            None,
            None,
        ),
        ("proc-mime-vc-invalid", MIME, "not-a-mime-type", None, None),
        ("proc-iso3166-vc-de-active", ISO3166, "DE", None, Some(true)),
        (
            "proc-iso3166-vc-deu-case",
            ISO3166,
            if rel == "r4" { "DEU" } else { "us" },
            None,
            None,
        ),
        (
            "proc-iso4217-vc-dem-activeonly",
            ISO4217,
            "DEM",
            None,
            Some(true),
        ),
        (
            "proc-iso4217-vc-eur-wrong-disp",
            ISO4217,
            "EUR",
            Some("US Dollar"),
            None,
        ),
        (
            "proc-usps-vc-dc-or-pr",
            USPS,
            if rel == "r4" { "DC" } else { "PR" },
            None,
            Some(true),
        ),
        ("proc-usps-vc-ny-case", USPS, "ny", None, None),
        (
            "proc-rfc3986-vc-valid-or-bad",
            URI_SYS,
            if rel == "r4" {
                "urn:oid:2.16.840.1.113883.6.96"
            } else {
                "not a valid uri!!"
            },
            None,
            None,
        ),
    ];
    for (sub, sys, code, disp, active_only) in proc_vc_specs {
        let mut ps = vec![p_uri("url", sys), p_code("code", code)];
        if let Some(d) = disp {
            ps.push(p_str("display", d));
        }
        if let Some(ao) = active_only {
            ps.push(p_bool("activeOnly", *ao));
        }
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            *sub,
            rel,
            "/CodeSystem/$validate-code",
            params(ps),
        ));
    }

    // --- $subsumes across procedural providers (supported vs unsupported) ---
    for (sub, sys, a, b) in [
        ("proc-bcp47-subsumes-lang-region", BCP47, "en", "en-US"),
        ("proc-ucum-subsumes-unsupported", UCUM, "mg/dL", "g/L"),
        ("proc-iso3166-subsumes-alpha", ISO3166, "US", "USA"),
        (
            "proc-mime-or-4217-subsumes",
            if rel == "r4" { MIME } else { ISO4217 },
            if rel == "r4" { "text/html" } else { "USD" },
            if rel == "r4" {
                "text/html; charset=utf-8"
            } else {
                "EUR"
            },
        ),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            sub,
            rel,
            "/CodeSystem/$subsumes",
            params(vec![
                p_uri("system", sys),
                p_code("codeA", a),
                p_code("codeB", b),
            ]),
        ));
    }

    // --- $expand with filters on procedural providers ---
    let proc_expands: Vec<(&str, Value, Vec<Value>)> = vec![
        (
            "proc-bcp47-expand-lang-region-script",
            json!({
                "resourceType": "ValueSet",
                "url": format!("urn:v5:proc:bcp47-flt:{rel}"),
                "status": "active",
                "compose": {
                    "include": [
                        {
                            "system": BCP47,
                            "filter": [
                                {"property": "language", "op": "=", "value": "en"},
                                {"property": "region", "op": "=", "value": "US"}
                            ]
                        },
                        {
                            "system": BCP47,
                            "filter": [
                                {"property": "script", "op": "=", "value": "Hans"}
                            ]
                        }
                    ]
                }
            }),
            vec![
                p_int("count", 5),
                p_int("offset", 0),
                p_bool("activeOnly", true),
            ],
        ),
        (
            "proc-iso3166-expand-regex-page",
            json!({
                "resourceType": "ValueSet",
                "url": format!("urn:v5:proc:iso3166-a2:{rel}"),
                "status": "active",
                "compose": {
                    "include": [{
                        "system": ISO3166,
                        "filter": [{"property": "code", "op": "regex", "value": "^[A-Z]{2}$"}]
                    }]
                }
            }),
            vec![
                p_int("count", 5),
                p_int("offset", 2),
                p_bool("activeOnly", true),
            ],
        ),
        (
            "proc-iso4217-expand-activeonly-page",
            json!({
                "resourceType": "ValueSet",
                "url": format!("urn:v5:proc:iso4217-ao:{rel}"),
                "status": "active",
                "compose": {
                    "include": [{
                        "system": ISO4217,
                        "concept": [
                            {"code": "USD"},
                            {"code": "EUR"},
                            {"code": "DEM"},
                            {"code": "XTS"}
                        ]
                    }]
                }
            }),
            vec![
                p_bool("activeOnly", true),
                p_int("count", 3),
                p_int("offset", 1),
            ],
        ),
        (
            "proc-usps-expand-display-filter",
            json!({
                "resourceType": "ValueSet",
                "url": format!("urn:v5:proc:usps-disp:{rel}"),
                "status": "active",
                "compose": {
                    "include": [{
                        "system": USPS,
                        "filter": [{"property": "display", "op": "=", "value": "California"}]
                    }]
                }
            }),
            vec![p_int("count", 5)],
        ),
        (
            "proc-ucum-expand-enum-filter",
            json!({
                "resourceType": "ValueSet",
                "url": format!("urn:v5:proc:ucum-enum:{rel}"),
                "status": "active",
                "compose": {
                    "include": [{
                        "system": UCUM,
                        "concept": [
                            {"code": "mg/{dl}"},
                            {"code": "10*6/uL"},
                            {"code": "mm[Hg]"},
                            {"code": "[lb_av]"},
                            {"code": "1"}
                        ]
                    }]
                }
            }),
            vec![p_int("count", 3), p_int("offset", 1), p_str("filter", "mm")],
        ),
    ];
    for (sub, vs, extra) in proc_expands {
        let mut ps = vec![p_res("valueSet", vs)];
        ps.extend(extra);
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            sub,
            rel,
            "/ValueSet/$expand",
            params(ps),
        ));
    }

    // Randomized scale-driven procedural probes (deterministic under seed & scale)
    let rand_proc_n = scale;
    let rand_langs = ["de", "fr", "es", "en"];
    for idx in 0..rand_proc_n {
        let lang = *pick(rng, &rand_langs);
        let probe = match idx % 4 {
            0 => FuzzCase::post(
                next_id(),
                FAM,
                "proc-rand-ucum-lk",
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", UCUM),
                    p_code(
                        "code",
                        if idx == 0 {
                            ucum_l1
                        } else {
                            *pick(rng, &ucum_lookup_codes)
                        },
                    ),
                    p_code("property", "*"),
                    p_code("displayLanguage", lang),
                ]),
            ),
            1 => {
                let tag = *pick(
                    rng,
                    &[
                        "zh-Hans-CN",
                        "sr-Latn-RS",
                        "en-US-x-twain",
                        "de-CH-1996",
                        "i-klingon",
                    ],
                );
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "proc-rand-bcp47-vc",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", BCP47),
                        p_code("code", tag),
                        p_code("displayLanguage", lang),
                    ]),
                )
            }
            2 => {
                let iso = *pick(rng, &["US", "USA", "840", "DE", "DEU"]);
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "proc-rand-iso3166-vc",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", ISO3166),
                        p_code("code", iso),
                        p_code("displayLanguage", lang),
                    ]),
                )
            }
            _ => {
                let st = *pick(rng, &["CA", "NY", "DC", "PR"]);
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "proc-rand-usps-lk",
                    rel,
                    "/CodeSystem/$lookup",
                    params(vec![
                        p_uri("system", USPS),
                        p_code("code", st),
                        p_code("property", "*"),
                        p_code("displayLanguage", lang),
                    ]),
                )
            }
        };
        cases.push(probe);
    }

    // =======================================================================
    // 1B. Deep REST search torture on /CodeSystem, /ValueSet, /ConceptMap
    //     (strictly unique query param names per request — never hits BUG-046)
    // =======================================================================
    let pkg = corpus.packages.get(rel);
    let sample_cs_name = pkg
        .and_then(|p| p.code_systems.first())
        .and_then(|v| val_str(v, "name"))
        .unwrap_or("AdministrativeGender");
    let sample_vs_name = pkg
        .and_then(|p| p.value_sets.first())
        .and_then(|v| val_str(v, "name"))
        .unwrap_or("AdministrativeGender");
    let sample_supp_target = pkg
        .and_then(|p| p.package_supplements.first())
        .and_then(|v| val_str(v, "supplements"))
        .unwrap_or(ADMIN_GENDER);
    let sample_cm_source = pkg
        .and_then(|p| p.concept_maps.first())
        .and_then(|v| val_str(v, "source"))
        .unwrap_or(ADMIN_GENDER_VS);
    let sample_cm_target = pkg
        .and_then(|p| p.concept_maps.first())
        .and_then(|v| val_str(v, "target"))
        .unwrap_or(ADMIN_GENDER_VS);

    let rest_searches: Vec<(&str, String)> = vec![
        ("rest-cs-count-0", qs("/CodeSystem", [("_count", "0")])),
        (
            "rest-vs-offset-count",
            qs("/ValueSet", [("_offset", "2"), ("_count", "3")]),
        ),
        (
            "rest-cm-elements",
            qs(
                "/ConceptMap",
                [("_elements", "url,version,status"), ("_count", "3")],
            ),
        ),
        (
            "rest-cs-summary-true",
            qs("/CodeSystem", [("_summary", "true"), ("_count", "3")]),
        ),
        (
            "rest-vs-summary-text",
            qs("/ValueSet", [("_summary", "text"), ("_count", "3")]),
        ),
        (
            "rest-cs-summary-data",
            qs("/CodeSystem", [("_summary", "data"), ("_count", "3")]),
        ),
        (
            "rest-vs-summary-count",
            qs("/ValueSet", [("_summary", "count")]),
        ),
        (
            "rest-cm-summary-false",
            qs("/ConceptMap", [("_summary", "false"), ("_count", "2")]),
        ),
        (
            "rest-cs-url-below",
            qs(
                "/CodeSystem",
                [("url:below", "http://hl7.org/fhir/"), ("_count", "4")],
            ),
        ),
        (
            "rest-cs-name-contains",
            qs(
                "/CodeSystem",
                [
                    ("name:contains", "Gender"),
                    ("status", "active"),
                    ("_count", "4"),
                ],
            ),
        ),
        (
            "rest-cs-name-exact",
            qs(
                "/CodeSystem",
                [("name:exact", sample_cs_name), ("_count", "4")],
            ),
        ),
        (
            "rest-vs-title-contains",
            qs("/ValueSet", [("title:contains", "Gender"), ("_count", "4")]),
        ),
        (
            "rest-cs-content-mode-supplement",
            qs(
                "/CodeSystem",
                [("content-mode", "supplement"), ("_count", "3")],
            ),
        ),
        (
            "rest-cs-content-mode-fragment",
            qs(
                "/CodeSystem",
                [("content-mode", "fragment"), ("_count", "3")],
            ),
        ),
        (
            "rest-cs-supplements",
            qs(
                "/CodeSystem",
                [("supplements", sample_supp_target), ("_count", "4")],
            ),
        ),
        (
            "rest-vs-system",
            qs("/ValueSet", [("system", ADMIN_GENDER), ("_count", "4")]),
        ),
        (
            "rest-cm-source-target-uri",
            qs(
                "/ConceptMap",
                [
                    ("source-uri", sample_cm_source),
                    ("target-uri", sample_cm_target),
                    ("_count", "4"),
                ],
            ),
        ),
        (
            "rest-cs-combined-multi",
            qs(
                "/CodeSystem",
                [
                    ("status", "active"),
                    ("content-mode", "complete"),
                    ("url:below", "http://hl7.org/fhir/"),
                    ("_sort", "-url,version"),
                    ("_offset", "1"),
                    ("_count", "3"),
                    ("_elements", "url,version,status"),
                ],
            ),
        ),
        (
            "rest-vs-combined-multi",
            qs(
                "/ValueSet",
                [
                    ("status", "active"),
                    ("url:below", "http://hl7.org/fhir/"),
                    ("_sort", "name,-version"),
                    ("_offset", "1"),
                    ("_count", "3"),
                    ("_summary", "data"),
                ],
            ),
        ),
    ];
    for (sub, path) in rest_searches {
        cases.push(FuzzCase::get(next_id(), FAM, sub, rel, path));
    }

    // POST /CodeSystem/_search form-urlencoded + randomized scale-driven REST searches
    cases.push(
        case_raw(
            next_id(),
            FAM,
            "rest-cs-post-form-search",
            rel,
            "POST",
            "/CodeSystem/_search",
            form_encode([
                ("status", "active"),
                ("content-mode", "complete"),
                ("_sort", "name,-version"),
                ("_count", "3"),
            ]),
        )
        .with_header("Content-Type", "application/x-www-form-urlencoded"),
    );

    let rand_rest_n = scale;
    for idx in 0..rand_rest_n {
        let rt = *pick(rng, &["/CodeSystem", "/ValueSet", "/ConceptMap"]);
        let summary = *pick(rng, &["true", "text", "data", "count", "false"]);
        let sort = *pick(rng, &["-url,version", "name,-version"]);
        let path = match idx % 3 {
            0 => qs(
                rt,
                [
                    ("status", "active"),
                    ("_summary", summary),
                    ("_sort", sort),
                    ("_count", "3"),
                ],
            ),
            1 => qs(
                "/ValueSet",
                [
                    ("name:exact", sample_vs_name),
                    ("_elements", "url,version,status"),
                    ("_count", "3"),
                ],
            ),
            _ => qs(rt, [("_sort", sort), ("_offset", "1"), ("_count", "2")]),
        };
        cases.push(FuzzCase::get(next_id(), FAM, "rest-rand-combo", rel, path));
    }

    // =======================================================================
    // 1C. Deep SNOMED ECL v2 stress (gracefully skipped when SNOMED absent)
    // =======================================================================
    if let Some(sct_ed) = first_edition(corpus, SCT) {
        let sampled_concrete = sct_ed
            .concrete_props
            .first()
            .map(String::as_str)
            .unwrap_or("1142139005");
        let (sampled_attr, sampled_target) = sct_ed
            .attributes
            .first()
            .map(|(a, t)| (a.as_str(), t.as_str()))
            .unwrap_or(("363698007", "73211009"));
        let (sampled_child, sampled_parent) = sct_ed
            .parent_child
            .first()
            .map(|(c, p)| (c.as_str(), p.as_str()))
            .unwrap_or(("44054006", "73211009"));
        let sampled_refset = sct_ed
            .refsets
            .first()
            .map(String::as_str)
            .unwrap_or("700043003");
        let member_filter_ecl = if let Some((rr_code, fields)) = sct_ed.record_refsets.first() {
            if let Some(f0) = fields.first() {
                format!("^ {rr_code} {{{{ M {f0} != \"\" }}}}")
            } else {
                format!("^ {rr_code} {{{{ M active = true }}}}")
            }
        } else {
            format!("^ {sampled_refset} {{{{ M active = true }}}}")
        };
        let (sampled_active, _) = sample_active_or(sct_ed, rng, "73211009");
        let sampled_hist_inactive = sct_ed
            .inactive_with_hist
            .first()
            .map(String::as_str)
            .or_else(|| sct_ed.inactive_codes.first().map(|(c, _)| c.as_str()))
            .unwrap_or("237602007");

        let ecl_expand_specs: Vec<(&str, String)> = vec![
            // Concrete value refinements (=, >=, <, !=, decimal, string, sampled attr)
            (
                "ecl-concrete-eq-500",
                "<< 373873005 : 1142139005 = #500".to_string(),
            ),
            (
                "ecl-concrete-ge-1",
                "<< 373873005 : 1142139005 >= #1".to_string(),
            ),
            (
                "ecl-concrete-lt-100",
                "<< 373873005 : 1142139005 < #100".to_string(),
            ),
            (
                "ecl-concrete-ne-0",
                "<< 373873005 : 1142139005 != #0".to_string(),
            ),
            (
                "ecl-concrete-decimal",
                "<< 373873005 : 1142135004 >= #0.5".to_string(),
            ),
            (
                "ecl-concrete-sampled-attr",
                format!("<< 373873005 : {sampled_concrete} = #1"),
            ),
            (
                "ecl-concrete-1142136003-str",
                "<< 373873005 : 1142136003 = \"500\"".to_string(),
            ),
            // Attribute & group cardinality ([0..0], [1..*], [2..3], [0..1])
            (
                "ecl-card-attr-0-0",
                "<< 73211009 : [0..0] 363698007 = << 123037004".to_string(),
            ),
            (
                "ecl-card-attr-1-star",
                "<< 73211009 : [1..*] 363698007 = << 113331007".to_string(),
            ),
            (
                "ecl-card-group-2-3",
                "<< 404684003 : [2..3] { 363698007 = << 123037004 }".to_string(),
            ),
            (
                "ecl-card-group-0-1-nested",
                "<< 73211009 : [0..1] { [1..*] 363698007 = << 113331007 }".to_string(),
            ),
            // Multi-group refinements ({ ... }, { ... })
            (
                "ecl-multi-group-two",
                "<< 404684003 : { 363698007 = << 39057004 }, { 116676008 = << 49755003 }"
                    .to_string(),
            ),
            // Reverse attributes (R 116680003, R 363698007)
            (
                "ecl-reverse-isa",
                "< 404684003 : R 116680003 = << 73211009".to_string(),
            ),
            (
                "ecl-reverse-finding-site",
                "<< 123037004 : R 363698007 = << 73211009".to_string(),
            ),
            // Dotted attributes & chained A.B.C
            (
                "ecl-dotted-single",
                "(<< 404684003).363698007".to_string(),
            ),
            (
                "ecl-dotted-chained-abc",
                "(<< 73211009).363698007.272741003".to_string(),
            ),
            // Top (!!>) and Bottom (!!<)
            ("ecl-top-operator", "!!> << 73211009".to_string()),
            ("ecl-bottom-operator", "!!< << 73211009".to_string()),
            // Member filter {{ M ... }}
            ("ecl-member-filter", member_filter_ecl),
            // Concept filters {{ C ... }}
            (
                "ecl-concept-inactive-primitive",
                "<< 73211009 {{ C active = false, definitionStatus = primitive }}".to_string(),
            ),
            (
                "ecl-concept-moduleid",
                "<< 73211009 {{ C moduleId = 900000000000207008 }}".to_string(),
            ),
            (
                "ecl-concept-effectivetime",
                "<< 73211009 {{ C effectiveTime >= \"20200101\" }}".to_string(),
            ),
            // History supplements combined with refinements and MINUS/AND/OR
            (
                "ecl-history-min-minus",
                "(<< 73211009 {{ + HISTORY-MIN }}) MINUS (<< 44054006 {{ + HISTORY-MIN }})"
                    .to_string(),
            ),
            (
                "ecl-history-mod-refined-and",
                "((<< 73211009 : 363698007 = << 113331007) {{ + HISTORY-MOD }}) AND (<< 404684003 {{ + HISTORY-MAX }})"
                    .to_string(),
            ),
            (
                "ecl-history-max-or",
                "(<< 73211009 {{ + HISTORY-MAX }}) OR (<< 38341003 {{ + HISTORY-MIN }})"
                    .to_string(),
            ),
        ];

        for (idx, (sub, ecl)) in ecl_expand_specs.into_iter().enumerate() {
            // Alternate inline compose filter vs implicit ?fhir_vs=ecl/... URL
            if idx % 4 == 3 {
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_uri("url", ecl_implicit_url(&ecl)),
                        p_int("count", 5),
                    ]),
                ));
            } else {
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res("valueSet", ecl_vs(&format!("urn:v5:ecl:{sub}:{rel}"), &ecl)),
                        p_int("count", 5),
                    ]),
                ));
            }
        }

        // $validate-code of SNOMED concepts AND SCG expressions against ECL ValueSets
        let ecl_vc_specs: Vec<(&str, String, String)> = vec![
            (
                "ecl-vc-concept-in-refined",
                "<< 404684003 : 363698007 = << 113331007".to_string(),
                "73211009".to_string(),
            ),
            (
                "ecl-vc-concept-in-bottom",
                "!!< << 73211009".to_string(),
                sampled_active.to_string(),
            ),
            (
                "ecl-vc-inactive-in-history-max",
                "<< 404684003 {{ + HISTORY-MAX }}".to_string(),
                sampled_hist_inactive.to_string(),
            ),
            (
                "ecl-vc-scg-finding-site",
                "<< 404684003 : 363698007 = << 113331007".to_string(),
                "73211009 : 363698007 = 113331007".to_string(),
            ),
            (
                "ecl-vc-scg-multi-group",
                "<< 404684003 : { 363698007 = << 39057004 }".to_string(),
                "404684003 : { 363698007 = 39057004, 116676008 = 49755003 }".to_string(),
            ),
            (
                "ecl-vc-scg-concrete",
                "<< 373873005 : 1142139005 >= #100".to_string(),
                "763158003 : 1142139005 = #500".to_string(),
            ),
        ];
        for (sub, ecl, code) in ecl_vc_specs {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                sub,
                rel,
                "/ValueSet/$validate-code",
                params(vec![
                    p_res(
                        "valueSet",
                        ecl_vs(&format!("urn:v5:eclvc:{sub}:{rel}"), &ecl),
                    ),
                    p_uri("system", SCT),
                    p_code("code", code),
                ]),
            ));
        }

        // Randomized scale-driven SNOMED ECL probes using sampled corpus concepts
        let rand_ecl_n = scale;
        for idx in 0..rand_ecl_n {
            let (c_code, _) = sample_active_or(sct_ed, rng, sampled_child);
            let ecl = match idx % 3 {
                0 => format!("!!> (<< {sampled_parent} : {sampled_attr} = << {sampled_target})"),
                1 => format!("(<< {sampled_parent}).{sampled_attr}"),
                _ => format!("(<< {sampled_parent} {{{{ + HISTORY-MOD }}}}) MINUS << {c_code}"),
            };
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "ecl-rand-sampled",
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res(
                        "valueSet",
                        ecl_vs(&format!("urn:v5:ecl:rand:{rel}:{idx}"), &ecl),
                    ),
                    p_int("count", 5),
                ]),
            ));
        }
    }

    cases
}

// ---------------------------------------------------------------------------
// 2. closure_and_session_deep (stateful scenarios, deterministic under seed & scale)
// ---------------------------------------------------------------------------

const CLOSURE_SESSION_FAM: &str = "closure_and_session_deep";

/// Build a 4-hop chain (`N0 -> N1 -> N2 -> N3 -> N4`) + diamond DAG (`TOP -> LEFT, RIGHT -> BOTTOM`)
/// + extra leaf `N5` inline CodeSystem.
fn build_4hop_diamond_cs(url: &str, version: &str) -> Value {
    json!({
        "resourceType": "CodeSystem",
        "id": "v5-4hop-diamond",
        "url": url,
        "version": version,
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "hierarchyMeaning": "is-a",
        "property": [
            {"code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code"}
        ],
        "concept": [
            {
                "code": "N0",
                "display": "Chain Level 0",
                "concept": [{
                    "code": "N1",
                    "display": "Chain Level 1",
                    "concept": [{
                        "code": "N2",
                        "display": "Chain Level 2",
                        "concept": [{
                            "code": "N3",
                            "display": "Chain Level 3",
                            "concept": [
                                {"code": "N4", "display": "Chain Level 4"},
                                {"code": "N5", "display": "Chain Level 4 Sibling"}
                            ]
                        }]
                    }]
                }]
            },
            {
                "code": "TOP",
                "display": "Diamond Top",
                "concept": [
                    {"code": "LEFT", "display": "Diamond Left"},
                    {"code": "RIGHT", "display": "Diamond Right"}
                ]
            },
            {
                "code": "BOTTOM",
                "display": "Diamond Bottom",
                "property": [
                    {"code": "parent", "valueCode": "LEFT"},
                    {"code": "parent", "valueCode": "RIGHT"}
                ]
            }
        ]
    })
}

/// Build an R4- or R5-compliant ConceptMap for `X-Cache-Id` session `$translate` reuse.
fn build_session_concept_map(
    rel: &str,
    cm_url: &str,
    src_cs_url: &str,
    tgt_cs_url: &str,
    src_vs_url: &str,
    tgt_vs_url: &str,
) -> Value {
    if rel == "r5" {
        json!({
            "resourceType": "ConceptMap",
            "id": "v5-sess-cm",
            "url": cm_url,
            "version": "1.0.0",
            "status": "active",
            "sourceScopeUri": src_vs_url,
            "targetScopeUri": tgt_vs_url,
            "group": [{
                "source": src_cs_url,
                "target": tgt_cs_url,
                "element": [
                    {
                        "code": "A1",
                        "target": [{"code": "T1", "relationship": "equivalent"}]
                    },
                    {
                        "code": "A2",
                        "target": [{"code": "T2", "relationship": "narrower", "comment": "Narrower match"}]
                    }
                ]
            }]
        })
    } else {
        json!({
            "resourceType": "ConceptMap",
            "id": "v5-sess-cm",
            "url": cm_url,
            "version": "1.0.0",
            "status": "active",
            "sourceUri": src_vs_url,
            "targetUri": tgt_vs_url,
            "group": [{
                "source": src_cs_url,
                "target": tgt_cs_url,
                "element": [
                    {
                        "code": "A1",
                        "target": [{"code": "T1", "equivalence": "equivalent"}]
                    },
                    {
                        "code": "A2",
                        "target": [{"code": "T2", "equivalence": "narrower", "comment": "Narrower match"}]
                    }
                ]
            }]
        })
    }
}

/// Deterministically build all stateful scenarios for `closure_and_session_deep` across `releases`.
///
/// Every closure table name and session resource URL is scoped by `(seed, release, scenario)` so
/// `r4` and `r5` never collide and runs with identical `(seed, scale, releases)` produce identical
/// step sequences.
pub(crate) fn build_closure_and_session_deep_scenarios(
    corpus: &FuzzCorpus,
    seed: u64,
    scale: usize,
    releases: &[String],
) -> Vec<StatefulScenario> {
    let eff_scale = scale.max(1);
    let mut scenarios = Vec::new();
    let mut seq = 0usize;
    let mut next_id = |prefix: &str, rel: &str| {
        seq += 1;
        format!("v5cs-{prefix}-{rel}-{seq:04}")
    };

    for rel in releases {
        let sub_seed = derive_seed(seed, CLOSURE_SESSION_FAM, rel);
        let mut rng = Rng::seed(sub_seed);
        let tag_root = format!("{rel}-{:06x}", sub_seed & 0xff_ffff);

        // ===================================================================
        // 2A-1: Multi-CodeSystem `$closure` (4-hop + diamond DAG inline CS +
        //       SNOMED + ICD-11 + LOINC when present), incremental adds,
        //       idempotency, version=0 reset, explicit version=1, unknown mix
        // ===================================================================
        {
            let tname = format!("v5-multi-{tag_root}");
            let inline_url = format!("urn:v5:cl:diamond:{tag_root}");
            let inline_cs = build_4hop_diamond_cs(&inline_url, "1.0.0");

            let sct_pair: Option<(String, String)> = first_edition(corpus, SCT).and_then(|ed| {
                if !ed.multi_hop_pairs.is_empty() {
                    Some(pick(&mut rng, &ed.multi_hop_pairs).clone())
                } else if !ed.parent_child.is_empty() {
                    Some(pick(&mut rng, &ed.parent_child).clone())
                } else {
                    None
                }
            });
            let icd_pair: Option<(String, String)> =
                first_edition(corpus, ICD11_MMS).and_then(|ed| {
                    if !ed.parent_child.is_empty() {
                        Some(pick(&mut rng, &ed.parent_child).clone())
                    } else {
                        None
                    }
                });
            let loinc_code: Option<String> = first_edition(corpus, LOINC)
                .filter(|ed| !ed.active_codes.is_empty())
                .map(|ed| pick(&mut rng, &ed.active_codes).0.clone());

            let mut step1_concepts = vec![
                p_str("name", &tname),
                p_coding("concept", json!({"system": inline_url, "code": "N0"})),
                p_coding("concept", json!({"system": inline_url, "code": "N2"})),
                p_coding("concept", json!({"system": inline_url, "code": "TOP"})),
            ];
            if let Some((_, ref p)) = sct_pair {
                step1_concepts.push(p_coding("concept", json!({"system": SCT, "code": p})));
            }
            if let Some((_, ref p)) = icd_pair {
                step1_concepts.push(p_coding("concept", json!({"system": ICD11_MMS, "code": p})));
            }
            if let Some(ref lc) = loinc_code {
                step1_concepts.push(p_coding("concept", json!({"system": LOINC, "code": lc})));
            }

            let mut step2_concepts = vec![
                p_str("name", &tname),
                p_coding("concept", json!({"system": inline_url, "code": "N4"})),
                p_coding("concept", json!({"system": inline_url, "code": "LEFT"})),
                p_coding("concept", json!({"system": inline_url, "code": "RIGHT"})),
                p_coding("concept", json!({"system": inline_url, "code": "BOTTOM"})),
            ];
            if let Some((ref c, _)) = sct_pair {
                step2_concepts.push(p_coding("concept", json!({"system": SCT, "code": c})));
            }
            if let Some((ref c, _)) = icd_pair {
                step2_concepts.push(p_coding("concept", json!({"system": ICD11_MMS, "code": c})));
            }

            let mut step4_idemp = vec![
                p_str("name", &tname),
                p_coding("concept", json!({"system": inline_url, "code": "N4"})),
                p_coding("concept", json!({"system": inline_url, "code": "BOTTOM"})),
            ];
            if let Some((ref c, _)) = sct_pair {
                step4_idemp.push(p_coding("concept", json!({"system": SCT, "code": c})));
            }

            let mut step7_mixed_unknown = vec![
                p_str("name", &tname),
                p_coding("concept", json!({"system": inline_url, "code": "N5"})),
                p_coding(
                    "concept",
                    json!({"system": inline_url, "code": "NO_SUCH_CODE"}),
                ),
                p_coding(
                    "concept",
                    json!({"system": "urn:v5:unknown:system", "code": "X999"}),
                ),
            ];
            if sct_pair.is_some() {
                step7_mixed_unknown.push(p_coding(
                    "concept",
                    json!({"system": SCT, "code": "9999999999999"}),
                ));
            }

            scenarios.push(StatefulScenario {
                scenario_id: next_id("clmulti", rel),
                family: CLOSURE_SESSION_FAM.to_string(),
                subkind: "closure_multi_cs_diamond_and_editions".to_string(),
                steps: vec![
                    StatefulStep::post(
                        "init-with-diamond-cs",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_res("tx-resource", inline_cs)]),
                    ),
                    StatefulStep::post(
                        "add-batch-1-roots",
                        rel,
                        "/$closure",
                        params(step1_concepts),
                    ),
                    StatefulStep::post(
                        "add-batch-2-leaves-dag",
                        rel,
                        "/$closure",
                        params(step2_concepts),
                    ),
                    StatefulStep::post(
                        "add-batch-3-intermediates",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", json!({"system": inline_url, "code": "N1"})),
                            p_coding("concept", json!({"system": inline_url, "code": "N3"})),
                        ]),
                    ),
                    StatefulStep::post(
                        "resubmit-idempotent",
                        rel,
                        "/$closure",
                        params(step4_idemp),
                    ),
                    StatefulStep::post(
                        "resync-version-0-full",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_str("version", "0")]),
                    ),
                    StatefulStep::post(
                        "resync-version-1-delta",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_str("version", "1")]),
                    ),
                    StatefulStep::post(
                        "add-mixed-valid-and-unknown",
                        rel,
                        "/$closure",
                        params(step7_mixed_unknown),
                    ),
                    StatefulStep::post(
                        "dispose",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_bool("dispose", true)]),
                    ),
                ],
            });
        }

        // ===================================================================
        // 2A-2: `$closure` with `displayLanguage=de` + `useSupplement`
        // ===================================================================
        {
            let tname = format!("v5-langsupp-{tag_root}");
            let cs_url = format!("urn:v5:cl:langcs:{tag_root}");
            let supp_url = format!("urn:v5:cl:langsupp:{tag_root}");
            let cs = json!({
                "resourceType": "CodeSystem",
                "id": "v5-cl-lang-cs",
                "url": cs_url,
                "version": "1.0.0",
                "status": "active",
                "content": "complete",
                "hierarchyMeaning": "is-a",
                "concept": [{
                    "code": "P",
                    "display": "Parent English",
                    "designation": [{"language": "de", "value": "Elternteil Deutsch"}],
                    "concept": [{
                        "code": "C",
                        "display": "Child English"
                    }]
                }]
            });
            let supp = json!({
                "resourceType": "CodeSystem",
                "id": "v5-cl-lang-supp",
                "url": supp_url,
                "version": "1.0.0",
                "status": "active",
                "content": "supplement",
                "supplements": format!("{cs_url}|1.0.0"),
                "concept": [{
                    "code": "C",
                    "designation": [{"language": "de", "value": "Kind Supplement Deutsch"}]
                }]
            });

            scenarios.push(StatefulScenario {
                scenario_id: next_id("cllang", rel),
                family: CLOSURE_SESSION_FAM.to_string(),
                subkind: "closure_display_lang_and_supplement".to_string(),
                steps: vec![
                    StatefulStep::post(
                        "init-with-cs-and-supp",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_code("displayLanguage", "de"),
                            p_canon("useSupplement", format!("{supp_url}|1.0.0")),
                            p_res("tx-resource", cs),
                            p_res("tx-resource", supp),
                        ]),
                    ),
                    StatefulStep::post(
                        "add-parent-de",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_code("displayLanguage", "de"),
                            p_canon("useSupplement", format!("{supp_url}|1.0.0")),
                            p_coding("concept", json!({"system": cs_url, "code": "P"})),
                        ]),
                    ),
                    StatefulStep::post(
                        "add-child-de",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_code("displayLanguage", "de"),
                            p_canon("useSupplement", format!("{supp_url}|1.0.0")),
                            p_coding("concept", json!({"system": cs_url, "code": "C"})),
                        ]),
                    ),
                    StatefulStep::post(
                        "resync-v0-de",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_str("version", "0"),
                            p_code("displayLanguage", "de"),
                        ]),
                    ),
                    StatefulStep::post(
                        "dispose",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_bool("dispose", true)]),
                    ),
                ],
            });
        }

        // ===================================================================
        // 2A-3: `$closure` with non-`is-a` `hierarchyMeaning`
        //       (`part-of`, `grouped-by`, `classified-with`)
        // ===================================================================
        for hm in ["part-of", "grouped-by", "classified-with"] {
            let tname = format!("v5-hm-{hm}-{tag_root}");
            let cs_url = format!("urn:v5:cl:hm-{hm}:{tag_root}");
            let cs = json!({
                "resourceType": "CodeSystem",
                "id": format!("v5-hm-{hm}"),
                "url": cs_url,
                "version": "1.0.0",
                "status": "active",
                "content": "complete",
                "hierarchyMeaning": hm,
                "concept": [{
                    "code": "H_ROOT",
                    "display": format!("{hm} Root"),
                    "concept": [{
                        "code": "H_MID",
                        "display": format!("{hm} Mid"),
                        "concept": [{
                            "code": "H_LEAF",
                            "display": format!("{hm} Leaf")
                        }]
                    }]
                }]
            });
            scenarios.push(StatefulScenario {
                scenario_id: next_id("clhm", rel),
                family: CLOSURE_SESSION_FAM.to_string(),
                subkind: format!("closure_hierarchy_meaning_{hm}"),
                steps: vec![
                    StatefulStep::post(
                        "init",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_res("tx-resource", cs)]),
                    ),
                    StatefulStep::post(
                        "add-root-and-leaf",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", json!({"system": cs_url, "code": "H_ROOT"})),
                            p_coding("concept", json!({"system": cs_url, "code": "H_LEAF"})),
                        ]),
                    ),
                    StatefulStep::post(
                        "add-mid",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", json!({"system": cs_url, "code": "H_MID"})),
                        ]),
                    ),
                    StatefulStep::post(
                        "resync-v0",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_str("version", "0")]),
                    ),
                    StatefulStep::post(
                        "dispose",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_bool("dispose", true)]),
                    ),
                ],
            });
        }

        // ===================================================================
        // 2B-1: Deep `X-Cache-Id` session: upload CS + VS1 + VS2 + TargetCS +
        //       ConceptMap + Supplement once, then reuse WITHOUT `tx-resource`
        //       across $expand, $validate-code, $lookup, $translate, $compare,
        //       and $batch-validate-code
        // ===================================================================
        {
            let cs_url = format!("urn:v5:sess:src-cs:{tag_root}");
            let tgt_cs_url = format!("urn:v5:sess:tgt-cs:{tag_root}");
            let supp_url = format!("urn:v5:sess:supp:{tag_root}");
            let vs1_url = format!("urn:v5:sess:vs1:{tag_root}");
            let vs2_url = format!("urn:v5:sess:vs2:{tag_root}");
            let tgt_vs_url = format!("urn:v5:sess:tgt-vs:{tag_root}");
            let cm_url = format!("urn:v5:sess:cm:{tag_root}");
            let hdr = hdr_cache("cid");

            let src_cs = json!({
                "resourceType": "CodeSystem",
                "id": "v5-sess-src-cs",
                "url": cs_url,
                "version": "1.0.0",
                "status": "active",
                "content": "complete",
                "caseSensitive": true,
                "hierarchyMeaning": "is-a",
                "property": [
                    {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"},
                    {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
                    {"code": "group", "uri": "urn:v5:prop:group", "type": "code"}
                ],
                "concept": [
                    {
                        "code": "A1",
                        "display": "Alpha Active One",
                        "designation": [{"language": "de", "value": "Alpha Aktiv Eins"}],
                        "property": [{"code": "group", "valueCode": "g1"}]
                    },
                    {
                        "code": "A2",
                        "display": "Alpha Active Two",
                        "designation": [{"language": "fr", "value": "Alpha Actif Deux"}],
                        "property": [{"code": "group", "valueCode": "g1"}]
                    },
                    {
                        "code": "A3",
                        "display": "Alpha Active Three",
                        "property": [{"code": "group", "valueCode": "g2"}]
                    },
                    {
                        "code": "A4",
                        "display": "Alpha Active Four",
                        "property": [{"code": "group", "valueCode": "g2"}]
                    },
                    {
                        "code": "A_RET",
                        "display": "Alpha Retired",
                        "property": [
                            {"code": "status", "valueCode": "retired"},
                            {"code": "inactive", "valueBoolean": true},
                            {"code": "group", "valueCode": "g1"}
                        ]
                    }
                ]
            });
            let tgt_cs = json!({
                "resourceType": "CodeSystem",
                "id": "v5-sess-tgt-cs",
                "url": tgt_cs_url,
                "version": "1.0.0",
                "status": "active",
                "content": "complete",
                "concept": [
                    {"code": "T1", "display": "Target One"},
                    {"code": "T2", "display": "Target Two"}
                ]
            });
            let supp = json!({
                "resourceType": "CodeSystem",
                "id": "v5-sess-supp",
                "url": supp_url,
                "version": "1.0.0",
                "status": "active",
                "content": "supplement",
                "supplements": format!("{cs_url}|1.0.0"),
                "property": [
                    {"code": "suppBadge", "uri": "urn:v5:prop:suppBadge", "type": "string"}
                ],
                "concept": [
                    {
                        "code": "A1",
                        "designation": [{"language": "es", "value": "Alfa Uno Suplemento"}],
                        "property": [{"code": "suppBadge", "valueString": "gold"}]
                    },
                    {
                        "code": "A2",
                        "designation": [{"language": "es", "value": "Alfa Dos Suplemento"}],
                        "property": [{"code": "suppBadge", "valueString": "silver"}]
                    }
                ]
            });
            let vs1 = json!({
                "resourceType": "ValueSet",
                "id": "v5-sess-vs1",
                "url": vs1_url,
                "version": "1.0.0",
                "status": "active",
                "extension": [{"url": EXT_VS_SUPP, "valueCanonical": format!("{supp_url}|1.0.0")}],
                "compose": {
                    "include": [{"system": cs_url}]
                }
            });
            let vs2 = json!({
                "resourceType": "ValueSet",
                "id": "v5-sess-vs2",
                "url": vs2_url,
                "version": "1.0.0",
                "status": "active",
                "compose": {
                    "include": [{
                        "system": cs_url,
                        "filter": [{"property": "group", "op": "=", "value": "g1"}]
                    }]
                }
            });
            let tgt_vs = json!({
                "resourceType": "ValueSet",
                "id": "v5-sess-tgt-vs",
                "url": tgt_vs_url,
                "version": "1.0.0",
                "status": "active",
                "compose": {"include": [{"system": tgt_cs_url}]}
            });
            let cm = build_session_concept_map(
                rel,
                &cm_url,
                &cs_url,
                &tgt_cs_url,
                &vs1_url,
                &tgt_vs_url,
            );

            scenarios.push(StatefulScenario {
                scenario_id: next_id("sessops", rel),
                family: CLOSURE_SESSION_FAM.to_string(),
                subkind: "session_full_ops_reuse_without_tx_resource".to_string(),
                steps: vec![
                    StatefulStep::post(
                        "start-cache",
                        rel,
                        qs("/$cache-control", [("mode", "start")]),
                        params(vec![]),
                    )
                    .with_capture("cache-id", "cid"),
                    StatefulStep::post(
                        "upload-bundle-via-expand",
                        rel,
                        "/ValueSet/$expand",
                        params(vec![
                            p_uri("url", &vs1_url),
                            p_int("count", 5),
                            p_res("tx-resource", src_cs),
                            p_res("tx-resource", tgt_cs),
                            p_res("tx-resource", supp),
                            p_res("tx-resource", vs1),
                            p_res("tx-resource", vs2),
                            p_res("tx-resource", tgt_vs),
                            p_res("tx-resource", cm),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "reuse-expand-activeonly-page-star",
                        rel,
                        "/ValueSet/$expand",
                        params(vec![
                            p_uri("url", &vs1_url),
                            p_bool("activeOnly", true),
                            p_int("count", 2),
                            p_int("offset", 1),
                            p_code("property", "*"),
                            p_bool("includeDesignations", true),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "reuse-expand-supp-es",
                        rel,
                        "/ValueSet/$expand",
                        params(vec![
                            p_uri("url", &vs1_url),
                            p_code("displayLanguage", "es"),
                            p_bool("includeDesignations", true),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "reuse-validate-vs-active",
                        rel,
                        "/ValueSet/$validate-code",
                        params(vec![
                            p_uri("url", &vs1_url),
                            p_uri("system", &cs_url),
                            p_code("code", "A1"),
                            p_str("display", "Alfa Uno Suplemento"),
                            p_code("displayLanguage", "es"),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "reuse-validate-vs-inactive-activeonly",
                        rel,
                        "/ValueSet/$validate-code",
                        params(vec![
                            p_uri("url", &vs1_url),
                            p_uri("system", &cs_url),
                            p_code("code", "A_RET"),
                            p_bool("activeOnly", true),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "reuse-lookup-with-supp",
                        rel,
                        "/CodeSystem/$lookup",
                        params(vec![
                            p_uri("system", &cs_url),
                            p_code("code", "A1"),
                            p_code("property", "*"),
                            p_code("displayLanguage", "es"),
                            p_canon("useSupplement", format!("{supp_url}|1.0.0")),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "reuse-translate-fwd",
                        rel,
                        "/ConceptMap/$translate",
                        params(vec![
                            p_uri("url", &cm_url),
                            p_uri("system", &cs_url),
                            p_code("code", "A1"),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "reuse-translate-rev",
                        rel,
                        "/ConceptMap/$translate",
                        params(vec![
                            p_uri("url", &cm_url),
                            p_uri("system", &tgt_cs_url),
                            p_code("code", "T2"),
                            p_bool("reverse", true),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "reuse-compare-cached-vs",
                        rel,
                        "/ValueSet/$compare",
                        params(vec![
                            p_uri("thisUrl", &vs1_url),
                            p_uri("otherUrl", &vs2_url),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "reuse-batch-validate",
                        rel,
                        "/ValueSet/$batch-validate-code",
                        params(vec![
                            p_res(
                                "validation",
                                params(vec![
                                    p_uri("url", &vs1_url),
                                    p_uri("system", &cs_url),
                                    p_code("code", "A1"),
                                    p_str("display", "Alpha Active One"),
                                ]),
                            ),
                            p_res(
                                "validation",
                                params(vec![
                                    p_uri("url", &vs1_url),
                                    p_uri("system", &cs_url),
                                    p_code("code", "A_RET"),
                                    p_bool("activeOnly", true),
                                ]),
                            ),
                            p_res(
                                "validation",
                                params(vec![
                                    p_uri("url", &vs2_url),
                                    p_uri("system", &cs_url),
                                    p_code("code", "A3"),
                                ]),
                            ),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "end-cache",
                        rel,
                        qs("/$cache-control", [("mode", "end")]),
                        params(vec![]),
                    )
                    .with_headers(hdr),
                ],
            });
        }

        // ===================================================================
        // 2B-2: Semver shadowing/updating inside the same `X-Cache-Id` session
        //       (`1.0.0` -> `1.1.0` -> `2.0.0`)
        // ===================================================================
        {
            let cs_url = format!("urn:v5:sess:shadow-cs:{tag_root}");
            let vs_url = format!("urn:v5:sess:shadow-vs:{tag_root}");
            let hdr = hdr_cache("cid_sh");

            let cs_v100 = json!({
                "resourceType": "CodeSystem",
                "id": "v5-shadow-cs",
                "url": cs_url,
                "version": "1.0.0",
                "status": "active",
                "content": "complete",
                "concept": [
                    {"code": "S1", "display": "Shadow One v1.0.0"},
                    {"code": "S2", "display": "Shadow Two v1.0.0"}
                ]
            });
            let cs_v110 = json!({
                "resourceType": "CodeSystem",
                "id": "v5-shadow-cs",
                "url": cs_url,
                "version": "1.1.0",
                "status": "active",
                "content": "complete",
                "concept": [
                    {"code": "S1", "display": "Shadow One v1.1.0"},
                    {"code": "S2", "display": "Shadow Two v1.1.0"},
                    {"code": "S3", "display": "Shadow Three Added in 1.1.0"}
                ]
            });
            let cs_v200 = json!({
                "resourceType": "CodeSystem",
                "id": "v5-shadow-cs",
                "url": cs_url,
                "version": "2.0.0",
                "status": "active",
                "content": "complete",
                "concept": [
                    {"code": "S1", "display": "Shadow One v2.0.0"},
                    {"code": "S2", "display": "Shadow Two v2.0.0"},
                    {"code": "S3", "display": "Shadow Three v2.0.0"},
                    {"code": "S4", "display": "Shadow Four Added in 2.0.0"}
                ]
            });
            let vs_unpinned = json!({
                "resourceType": "ValueSet",
                "id": "v5-shadow-vs",
                "url": vs_url,
                "version": "1.0.0",
                "status": "active",
                "compose": {"include": [{"system": cs_url}]}
            });

            scenarios.push(StatefulScenario {
                scenario_id: next_id("sesssh", rel),
                family: CLOSURE_SESSION_FAM.to_string(),
                subkind: "session_semver_shadow_update".to_string(),
                steps: vec![
                    StatefulStep::post(
                        "start-cache",
                        rel,
                        "/$cache-control",
                        params(vec![p_code("mode", "start")]),
                    )
                    .with_capture("cache-id", "cid_sh"),
                    StatefulStep::post(
                        "upload-v100",
                        rel,
                        "/ValueSet/$expand",
                        params(vec![
                            p_uri("url", &vs_url),
                            p_res("tx-resource", cs_v100),
                            p_res("tx-resource", vs_unpinned),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "validate-s3-before-upgrade",
                        rel,
                        "/ValueSet/$validate-code",
                        params(vec![
                            p_uri("url", &vs_url),
                            p_uri("system", &cs_url),
                            p_code("code", "S3"),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "upload-v110-shadow",
                        rel,
                        "/ValueSet/$expand",
                        params(vec![p_uri("url", &vs_url), p_res("tx-resource", cs_v110)]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "reuse-expand-picks-v110",
                        rel,
                        "/ValueSet/$expand",
                        params(vec![p_uri("url", &vs_url)]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "reuse-validate-s3-after-v110",
                        rel,
                        "/ValueSet/$validate-code",
                        params(vec![
                            p_uri("url", &vs_url),
                            p_uri("system", &cs_url),
                            p_code("code", "S3"),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "reuse-lookup-s1-latest",
                        rel,
                        "/CodeSystem/$lookup",
                        params(vec![p_uri("system", &cs_url), p_code("code", "S1")]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "reuse-lookup-s1-pinned-v100",
                        rel,
                        "/CodeSystem/$lookup",
                        params(vec![
                            p_uri("system", &cs_url),
                            p_str("version", "1.0.0"),
                            p_code("code", "S1"),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "upload-v200-shadow",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &cs_url),
                            p_code("code", "S4"),
                            p_res("tx-resource", cs_v200),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::post(
                        "reuse-validate-s4-after-v200",
                        rel,
                        "/ValueSet/$validate-code",
                        params(vec![
                            p_uri("url", &vs_url),
                            p_uri("system", &cs_url),
                            p_code("code", "S4"),
                        ]),
                    )
                    .with_headers(hdr.clone()),
                    StatefulStep::get("end-cache", rel, qs("/$cache-control", [("mode", "end")]))
                        .with_headers(hdr),
                ],
            });
        }

        // ===================================================================
        // Scale-driven randomized `$closure` / session variation scenarios
        // (1 extra scenario per scale step above 1, deterministic under seed)
        // ===================================================================
        for extra_idx in 1..eff_scale {
            let tname = format!("v5-randcl-{tag_root}-{extra_idx}");
            let cs_url = format!("urn:v5:cl:rand:{tag_root}:{extra_idx}");
            let hm = *pick(&mut rng, &["is-a", "part-of", "grouped-by"]);
            let cs = json!({
                "resourceType": "CodeSystem",
                "id": format!("v5-randcl-{extra_idx}"),
                "url": cs_url,
                "version": "1.0.0",
                "status": "active",
                "content": "complete",
                "hierarchyMeaning": hm,
                "concept": [{
                    "code": "R",
                    "display": "Rand Root",
                    "concept": [{
                        "code": "M",
                        "display": "Rand Mid",
                        "concept": [{"code": "L", "display": "Rand Leaf"}]
                    }]
                }]
            });
            let extra_sys_coding = first_edition(corpus, SCT)
                .filter(|ed| !ed.active_codes.is_empty())
                .map(|ed| {
                    let (c, _) = pick(&mut rng, &ed.active_codes);
                    p_coding("concept", json!({"system": SCT, "code": c}))
                })
                .unwrap_or_else(|| {
                    p_coding("concept", json!({"system": ADMIN_GENDER, "code": "male"}))
                });
            scenarios.push(StatefulScenario {
                scenario_id: next_id("clrand", rel),
                family: CLOSURE_SESSION_FAM.to_string(),
                subkind: format!("closure_rand_scale_{extra_idx}"),
                steps: vec![
                    StatefulStep::post(
                        "init",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_res("tx-resource", cs)]),
                    ),
                    StatefulStep::post(
                        "add-1",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", json!({"system": cs_url, "code": "R"})),
                            extra_sys_coding,
                        ]),
                    ),
                    StatefulStep::post(
                        "add-2",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding("concept", json!({"system": cs_url, "code": "L"})),
                            p_coding("concept", json!({"system": cs_url, "code": "M"})),
                        ]),
                    ),
                    StatefulStep::post(
                        "resync-0",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_str("version", "0")]),
                    ),
                    StatefulStep::post(
                        "dispose",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_bool("dispose", true)]),
                    ),
                ],
            });
        }
    }

    scenarios
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generators::{all_stateless_families, generate_all};
    use crate::types::PackageSample;
    use std::collections::HashSet;

    fn mock_full_corpus() -> FuzzCorpus {
        let mut corpus = FuzzCorpus::default();
        let sct = EditionSample {
            name: "snomed-intl".into(),
            system: SCT.into(),
            version: Some("http://snomed.info/sct/900000000000207008/version/20260701".into()),
            active_codes: vec![
                ("73211009".into(), "Diabetes mellitus".into()),
                ("44054006".into(), "Diabetes mellitus type 2".into()),
                ("38341003".into(), "Hypertensive disorder".into()),
            ],
            inactive_codes: vec![("237602007".into(), "Inactive diabetes".into())],
            parent_child: vec![("44054006".into(), "73211009".into())],
            multi_hop_pairs: vec![("44054006".into(), "404684003".into())],
            attributes: vec![("363698007".into(), "113331007".into())],
            concrete_props: vec!["1142139005".into(), "1142135004".into()],
            refsets: vec!["700043003".into()],
            record_refsets: vec![("6011000124106".into(), vec!["mapTarget".into()])],
            inactive_with_hist: vec!["237602007".into()],
            ..Default::default()
        };
        let icd = EditionSample {
            name: "icd11-mms".into(),
            system: ICD11_MMS.into(),
            version: Some("2025-01".into()),
            active_codes: vec![("1A00".into(), "Cholera".into())],
            parent_child: vec![("1A00".into(), "344162786".into())],
            ..Default::default()
        };
        let loinc = EditionSample {
            name: "loinc-2.83".into(),
            system: LOINC.into(),
            version: Some("2.83".into()),
            active_codes: vec![("2093-3".into(), "Cholesterol".into())],
            ..Default::default()
        };
        for ed in [sct, icd, loinc] {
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
                    code_systems: vec![
                        json!({"name": "AdministrativeGender", "url": ADMIN_GENDER}),
                    ],
                    value_sets: vec![
                        json!({"name": "AdministrativeGender", "url": ADMIN_GENDER_VS}),
                    ],
                    concept_maps: vec![
                        json!({"source": ADMIN_GENDER_VS, "target": ADMIN_GENDER_VS}),
                    ],
                    package_supplements: vec![json!({"supplements": ADMIN_GENDER})],
                    ..Default::default()
                },
            );
        }
        corpus
    }

    #[test]
    fn test_v5_stateless_registered_and_count_and_determinism() {
        let fams: Vec<&str> = all_stateless_families().iter().map(|s| s.family).collect();
        assert!(fams.contains(&"procedural_search_and_ecl_deep"));

        let corpus = mock_full_corpus();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only = vec!["procedural_search_and_ecl_deep".to_string()];

        let run1 = generate_all(&corpus, 20261202, 3, &rels, Some(&only));
        let run2 = generate_all(&corpus, 20261202, 3, &rels, Some(&only));
        assert_eq!(run1.len(), run2.len());
        assert!(
            (160..=200).contains(&run1.len()),
            "expected ~160–200 cases at scale=3 across R4 & R5, got {}",
            run1.len()
        );
        assert_eq!(
            serde_json::to_string(&run1).unwrap(),
            serde_json::to_string(&run2).unwrap(),
            "procedural_search_and_ecl_deep must be deterministic under --seed and --scale"
        );

        // Unique case IDs and no duplicate query parameter names in REST searches (avoid BUG-046)
        let mut ids = HashSet::new();
        for c in &run1 {
            assert!(
                ids.insert(c.case_id.clone()),
                "duplicate case_id {}",
                c.case_id
            );
            if c.subkind.starts_with("rest-")
                && let Some((_, q)) = c.path.split_once('?')
            {
                let mut seen_keys = HashSet::new();
                for (k, _) in form_urlencoded::parse(q.as_bytes()) {
                    assert!(
                        seen_keys.insert(k.to_string()),
                        "duplicate query param `{k}` in {} ({})",
                        c.case_id,
                        c.path
                    );
                }
            }
        }

        // Verify all 7 procedural providers, key REST search params, and deep ECL v2 features appear
        let blob = serde_json::to_string(&run1).unwrap();
        let decoded_blob: String = blob
            .replace("%5B", "[")
            .replace("%5D", "]")
            .replace("%7B", "{")
            .replace("%7D", "}")
            .replace("%3D", "=")
            .replace("%2C", ",")
            .replace("%20", " ")
            .replace("%2B", "+")
            .replace('+', " ");
        assert!(
            !blob.contains("fhir_vs=ecl%2F"),
            "implicit SNOMED ECL URLs must keep literal `ecl/`"
        );
        for needle in [
            UCUM,
            BCP47,
            MIME,
            ISO3166,
            ISO4217,
            USPS,
            URI_SYS,
            "mg/{dl}",
            "10*6/uL",
            "mm[Hg]",
            "[lb_av]",
            "zh-Hans-CN",
            "sr-Latn-RS",
            "en-US-x-twain",
            "i-klingon",
            "de-CH-1996",
            "zz-999",
            "fhirVersion=4.0",
            "_count=0",
            "_offset=2",
            "_elements=",
            "_summary=count",
            "url%3Abelow=",
            "name%3Acontains=",
            "name%3Aexact=",
            "title%3Acontains=",
            "content-mode=supplement",
            "supplements=",
            "source-uri=",
            "target-uri=",
            "_sort=-url",
            "1142139005 = #500",
            "1142135004 >= #0.5",
            "[0..0]",
            "[1..*]",
            "[2..3]",
            "[0..1]",
            "R 116680003",
            "R 363698007",
            "(<< 404684003).363698007",
            ".272741003",
            "!!>",
            "!!<",
            "{{ M ",
            "{{ C active = false, definitionStatus = primitive }}",
            "{{ C moduleId =",
            "effectiveTime >=",
            "HISTORY-MIN",
            "HISTORY-MOD",
            "HISTORY-MAX",
            "73211009 : 363698007 = 113331007",
        ] {
            assert!(
                blob.contains(needle) || decoded_blob.contains(needle),
                "missing expected feature `{needle}` in procedural_search_and_ecl_deep"
            );
        }

        // Scale monotonicity
        let run_s1 = generate_all(&corpus, 20261202, 1, &rels, Some(&only));
        assert!(
            run1.len() > run_s1.len(),
            "scale=3 should produce more cases than scale=1"
        );
    }

    #[test]
    fn test_v5_stateless_gracefully_skips_snomed_when_absent() {
        let empty = FuzzCorpus::default();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only = vec!["procedural_search_and_ecl_deep".to_string()];
        let cases = generate_all(&empty, 20261202, 3, &rels, Some(&only));
        assert!(!cases.is_empty());
        assert!(
            cases.iter().all(|c| !c.subkind.starts_with("ecl-")),
            "ECL cases must be skipped when SNOMED is absent from corpus"
        );
    }

    #[test]
    fn test_v5_closure_and_session_deep_determinism_and_coverage() {
        let corpus = mock_full_corpus();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let s1 = build_closure_and_session_deep_scenarios(&corpus, 20261202, 3, &rels);
        let s2 = build_closure_and_session_deep_scenarios(&corpus, 20261202, 3, &rels);
        assert_eq!(s1.len(), s2.len());
        let total_steps: usize = s1.iter().map(|sc| sc.steps.len()).sum();
        assert!(
            total_steps >= 90,
            "expected substantial stateful step coverage across R4 & R5, got {total_steps}"
        );
        for (a, b) in s1.iter().zip(s2.iter()) {
            assert_eq!(a.scenario_id, b.scenario_id);
            assert_eq!(a.family, "closure_and_session_deep");
            assert_eq!(a.subkind, b.subkind);
            assert_eq!(a.steps.len(), b.steps.len());
            for (sa, sb) in a.steps.iter().zip(b.steps.iter()) {
                assert_eq!(sa.step_name, sb.step_name);
                assert_eq!(sa.path, sb.path);
                assert_eq!(sa.body, sb.body);
                assert_eq!(sa.headers, sb.headers);
            }
        }

        // Verify fresh table names per release & all required features
        let mut r4_tables = HashSet::new();
        let mut r5_tables = HashSet::new();
        let mut all_paths = HashSet::new();
        let mut full_text = String::new();
        for sc in &s1 {
            for st in &sc.steps {
                all_paths.insert(st.path.clone());
                if let Some(b) = &st.body {
                    let s = serde_json::to_string(b).unwrap();
                    full_text.push_str(&s);
                    if st.path == "/$closure"
                        && let Some(ps) = b.get("parameter").and_then(Value::as_array)
                    {
                        for p in ps {
                            if p.get("name").and_then(Value::as_str) == Some("name")
                                && let Some(tn) = p.get("valueString").and_then(Value::as_str)
                            {
                                if st.release == "r4" {
                                    r4_tables.insert(tn.to_string());
                                } else {
                                    r5_tables.insert(tn.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(
            r4_tables.is_disjoint(&r5_tables),
            "R4 and R5 closure table names must be fresh/disjoint"
        );
        for ep in [
            "/$closure",
            "/ValueSet/$expand",
            "/ValueSet/$validate-code",
            "/CodeSystem/$lookup",
            "/ConceptMap/$translate",
            "/ValueSet/$compare",
            "/ValueSet/$batch-validate-code",
        ] {
            assert!(
                all_paths.contains(ep),
                "missing endpoint `{ep}` in closure_and_session_deep"
            );
        }
        for needle in [
            "\"BOTTOM\"",
            "\"N4\"",
            "\"part-of\"",
            "\"grouped-by\"",
            "\"classified-with\"",
            "\"useSupplement\"",
            "\"displayLanguage\"",
            "\"1.1.0\"",
            "\"2.0.0\"",
        ] {
            assert!(
                full_text.contains(needle),
                "missing feature `{needle}` in closure_and_session_deep"
            );
        }

        // Scale monotonicity
        let s_scale1 = build_closure_and_session_deep_scenarios(&corpus, 20261202, 1, &rels);
        assert!(
            s1.len() > s_scale1.len(),
            "scale=3 should produce more scenarios than scale=1"
        );
    }
}
