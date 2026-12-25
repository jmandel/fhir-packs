//! Seeded 3-way differential fuzzing generator for lightly-tested clinical editions
//! (`editions_deep_3way`, alias `ed3`).
//!
//! Designed for 3-way parity runs (Rust `fhirsmith-next` vs classic JS `FHIRsmith` vs
//! Round-4 `sqlite-v2` JS) across ALL real installed editions, gracefully skipping any
//! edition absent from [`FuzzCorpus`]:
//! 1. **NDC** (`http://hl7.org/fhir/sid/ndc`): 10-digit & 11-digit codes, valid/invalid/wrong-display,
//!    filters (`code-type`, `package-type`, `product-type`, `route`, `organization`, `status`,
//!    `kind`, `category`, `type`, `company`, `inactive`, multi-filter intersections), `$expand`
//!    (`property=*`, `count=0`, `count=5&offset=0/5/20`, `activeOnly`, `excludeNested`, text `filter=`),
//!    `$lookup`, and `$validate-code` (CS + VS, with/without version).
//! 2. **UNII** (`http://fdasis.nlm.nih.gov`): whole-system `$expand` (`count=0`, `count=10&offset=0/10`,
//!    text `filter=`, `includeDesignations=true`, `activeOnly=true`), `$lookup` (designations,
//!    properties, `displayLanguage`), and `$validate-code` (valid/wrong/synonym display,
//!    lowercase case-sensitivity, unknown code).
//! 3. **CPT** (`http://www.ama-assn.org/go/cpt`): plain + modifier expressions (`<code>:25`,
//!    `<code>:25:59`, `<code>:ZZ`, `<code>::25`), `$expand` (`kind=` `code`/`category`/`metadata`/
//!    `modifier`/`cat-1`/`cat-2`, `modified=true/false`, closed-filter `#486`, whole-system
//!    1000-code cap check `count=15` with `offset=0/10`), `$validate-code`, `$lookup`, `$subsumes`.
//! 4. **OMOP** (`https://fhir-terminology.ohdsi.org`): `$expand` (`domain_id`/`domain-id`/`domain`,
//!    `vocabulary_id`/`vocabulary-id`, `concept_class_id`/`concept-class-id`,
//!    `standard_concept`/`standard-concept`, `invalid_reason`/`invalid-reason` `D`/`U`,
//!    `activeOnly=true/false`, paging, active-vs-inactive sorting), `$lookup` (dates, invalid-reason,
//!    standard-concept, domain-id, vocabulary-id, `property=*`), `$validate-code` (active vs deleted/updated).
//! 5. **ICD-11** (`http://id.who.int/icd/release/11/mms`, `/icf`, `/entity`): plain stem codes +
//!    post-coordinated expressions (`stem&ext`, `stem/ext`, invalid expressions), hierarchy nesting
//!    (`excludeNested=false/true`), `concept is-a`, multilingual `displayLanguage` (`en`, `fr`, `es`),
//!    `$lookup`, `$validate-code`, `$subsumes`.
//! 6. **Non-English & Multi-Edition SNOMED** (NL, ES, UK, US, Intl): `$expand`, `$lookup`,
//!    `$validate-code` with explicit `version` / `system-version`, `Accept-Language` /
//!    `displayLanguage` (`nl`, `es`, `en-GB`, `en-US`), ECL 2.2 (`{{ C effectiveTime ... }}`,
//!    `{{ D term ... }}`, `{{ M ... }}`, `{{ + HISTORY-MIN/MOD/MAX }}`), and inline `tx-resource`
//!    CodeSystem supplements over SNOMED.

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::types::{EditionSample, FuzzCase, FuzzCorpus, Rng};

use super::{
    CPT, EXT_VS_SUPP, ICD11_FND, ICD11_ICF, ICD11_MMS, NDC, OMOP, SCT, UNII, first_edition, p_bool,
    p_canon_rel, p_code, p_int, p_res, p_str, p_uri, params, pick, rand_tok,
};

pub const FAM: &str = "editions_deep_3way";
pub const ALIAS: &str = "ed3";

fn sample_active_or<'a>(
    ed: &'a EditionSample,
    rng: &mut Rng,
    fallback_code: &'a str,
    fallback_disp: &'a str,
) -> (&'a str, &'a str) {
    if !ed.active_codes.is_empty() {
        let (c, d) = pick(rng, &ed.active_codes);
        (c.as_str(), d.as_str())
    } else {
        (fallback_code, fallback_disp)
    }
}

fn sample_word_or<'a>(ed: &'a EditionSample, rng: &mut Rng, fallback: &'a str) -> &'a str {
    if !ed.words.is_empty() {
        pick(rng, &ed.words).as_str()
    } else {
        fallback
    }
}

/// Convert a 10-digit hyphenated NDC (`4-4-2`, `5-3-2`, or `5-4-1`) into its 11-digit form.
fn ndc_10_to_11(code: &str) -> Option<String> {
    let parts: Vec<&str> = code.split('-').collect();
    if parts.len() != 3 || !parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    match (parts[0].len(), parts[1].len(), parts[2].len()) {
        (4, 4, 2) => Some(format!("0{}{}{}", parts[0], parts[1], parts[2])),
        (5, 3, 2) => Some(format!("{}0{}{}", parts[0], parts[1], parts[2])),
        (5, 4, 1) => Some(format!("{}{}0{}", parts[0], parts[1], parts[2])),
        _ => None,
    }
}

fn make_vs(url: String, includes: Vec<Value>) -> Value {
    json!({
        "resourceType": "ValueSet",
        "url": url,
        "status": "active",
        "compose": {
            "include": includes,
        }
    })
}

fn vs_filter_include(system: &str, version: Option<&str>, filters: Value) -> Value {
    let mut inc = serde_json::Map::new();
    inc.insert("system".into(), json!(system));
    if let Some(v) = version {
        inc.insert("version".into(), json!(v));
    }
    inc.insert("filter".into(), filters);
    Value::Object(inc)
}

// ---------------------------------------------------------------------------
// 1. NDC (`http://hl7.org/fhir/sid/ndc`)
// ---------------------------------------------------------------------------

fn gen_ndc_cases(
    ed: &EditionSample,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    let ver_opt = ed.version.as_deref();
    let ten_digit_pool: Vec<&(String, String)> = ed
        .active_codes
        .iter()
        .filter(|(c, _)| c.matches('-').count() == 2)
        .collect();

    for iter in 0..scale {
        let tok = rand_tok(rng);
        let (code10, disp10) = if !ten_digit_pool.is_empty() {
            let (c, d) = *pick(rng, &ten_digit_pool);
            (c.as_str(), d.as_str())
        } else {
            sample_active_or(ed, rng, "0002-0013-03", "Insulin human")
        };
        let code11 = ndc_10_to_11(code10).unwrap_or_else(|| "00002001303".to_string());
        let (any_code, any_disp) = sample_active_or(ed, rng, "0002-0013-03", "Insulin human");
        let word = sample_word_or(ed, rng, "insulin");

        // 1a. $expand with code-type (10-digit vs 11-digit) + paging + property=*
        let ct_val = *pick(rng, &["10-digit", "11-digit"]);
        let offset = *pick(rng, &[0_i64, 5, 20]);
        let active_only = rng.gen_bool(1, 2);
        let excl_nested = rng.gen_bool(1, 2);
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("ndc-expand-code-type-{ct_val}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    make_vs(
                        format!("urn:ed3:ndc:ct-{tok}:{rel}:{iter}"),
                        vec![vs_filter_include(
                            NDC,
                            if rng.gen_bool(1, 2) { ver_opt } else { None },
                            json!([{"property": "code-type", "op": "=", "value": ct_val}]),
                        )],
                    ),
                ),
                p_int("count", 5),
                p_int("offset", offset),
                p_bool("activeOnly", active_only),
                p_bool("excludeNested", excl_nested),
                p_code("property", "*"),
            ]),
        ));

        // 1b. $expand with count=0 (total-only summary check) + code-type=11-digit / 10-digit
        let ct_val2 = if ct_val == "10-digit" {
            "11-digit"
        } else {
            "10-digit"
        };
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "ndc-expand-count-zero",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    make_vs(
                        format!("urn:ed3:ndc:cnt0-{tok}:{rel}:{iter}"),
                        vec![vs_filter_include(
                            NDC,
                            None,
                            json!([{"property": "code-type", "op": "=", "value": ct_val2}]),
                        )],
                    ),
                ),
                p_int("count", 0),
                p_bool("activeOnly", rng.gen_bool(1, 2)),
            ]),
        ));

        // 1c. $expand with package-type / product-type / route / organization / status filters
        let (flt_sub, flt_prop, flt_val) = *pick(
            rng,
            &[
                ("package-type", "package-type", "package"),
                ("product-type", "product-type", "HUMAN PRESCRIPTION DRUG"),
                ("route-oral", "route", "ORAL"),
                ("route-subcut", "route", "SUBCUTANEOUS"),
                ("organization", "organization", "Eli Lilly and Company"),
                ("company", "company", "Eli Lilly and Company"),
                ("status-active", "status", "active"),
                ("type-rx", "type", "HUMAN PRESCRIPTION DRUG"),
                ("kind-package", "kind", "package"),
                ("category-nda", "category", "NDA"),
            ],
        );
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("ndc-expand-filter-{flt_sub}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    make_vs(
                        format!("urn:ed3:ndc:flt-{flt_sub}-{tok}:{rel}:{iter}"),
                        vec![vs_filter_include(
                            NDC,
                            None,
                            json!([{"property": flt_prop, "op": "=", "value": flt_val}]),
                        )],
                    ),
                ),
                p_int("count", 5),
                p_int("offset", *pick(rng, &[0_i64, 5])),
            ]),
        ));

        // 1d. Explicitly cover another distinct filter family (route / organization / package-type / product-type / status)
        let explicit_filters: &[(&str, &str, &str)] = &[
            ("package-type", "package-type", "package"),
            ("product-type", "product-type", "HUMAN OTC DRUG"),
            ("route", "route", "INTRAVENOUS"),
            ("organization", "organization", "Eli Lilly and Company"),
            ("status", "status", "active"),
        ];
        let (ef_sub, ef_prop, ef_val) = explicit_filters[iter % explicit_filters.len()];
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("ndc-expand-explicit-{ef_sub}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    make_vs(
                        format!("urn:ed3:ndc:ef-{ef_sub}-{tok}:{rel}:{iter}"),
                        vec![vs_filter_include(
                            NDC,
                            None,
                            json!([{"property": ef_prop, "op": "=", "value": ef_val}]),
                        )],
                    ),
                ),
                p_int("count", 5),
            ]),
        ));

        // 1e. Multi-filter intersection + text filter
        let multi_flts = pick(
            rng,
            &[
                json!([
                    {"property": "code-type", "op": "=", "value": "10-digit"},
                    {"property": "kind", "op": "=", "value": "package"},
                ]),
                json!([
                    {"property": "code-type", "op": "=", "value": "11-digit"},
                    {"property": "inactive", "op": "=", "value": "false"},
                ]),
                json!([
                    {"property": "kind", "op": "=", "value": "product"},
                    {"property": "category", "op": "in", "value": "NDA,BLA"},
                ]),
                json!([
                    {"property": "code-type", "op": "=", "value": "10-digit"},
                    {"property": "route", "op": "=", "value": "ORAL"},
                ]),
            ],
        )
        .clone();
        let text_q = if rng.gen_bool(75, 100) {
            word
        } else {
            *pick(rng, &["insulin", "tablet", "zzznomatch"])
        };
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "ndc-expand-multi-filter-text",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    make_vs(
                        format!("urn:ed3:ndc:multi-{tok}:{rel}:{iter}"),
                        vec![vs_filter_include(NDC, None, multi_flts)],
                    ),
                ),
                p_str("filter", text_q),
                p_int("count", 5),
                p_int("offset", *pick(rng, &[0_i64, 5, 20])),
                p_bool("excludeNested", rng.gen_bool(1, 2)),
            ]),
        ));

        // 1f. $lookup plain (10-digit)
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "ndc-lookup-10digit-plain",
            rel,
            "/CodeSystem/$lookup",
            params(vec![p_uri("system", NDC), p_code("code", code10)]),
        ));

        // 1g. $lookup 11-digit with property=*
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "ndc-lookup-11digit-star",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", NDC),
                p_code("code", &code11),
                p_code("property", "*"),
            ]),
        ));

        // 1h. $lookup with specific properties
        let mut lk_props = vec![p_uri("system", NDC), p_code("code", any_code)];
        for pr in rng.sample(
            &[
                "code-type",
                "product",
                "route",
                "dose-form",
                "company",
                "type",
                "active",
                "kind",
            ],
            3,
        ) {
            lk_props.push(p_code("property", *pr));
        }
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "ndc-lookup-specific-props",
            rel,
            "/CodeSystem/$lookup",
            params(lk_props),
        ));

        // 1i. $validate-code CS: 10-digit valid / wrong display (with or without version)
        let mut vc10 = vec![p_uri("url", NDC), p_code("code", code10)];
        if rng.gen_bool(1, 2)
            && let Some(v) = ver_opt
        {
            vc10.push(p_str("version", v));
        }
        if rng.gen_bool(1, 2) {
            vc10.push(p_str("display", format!("Wrong NDC Display {tok}")));
        } else if !disp10.is_empty() {
            vc10.push(p_str("display", disp10));
        }
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "ndc-cs-vc-10digit",
            rel,
            "/CodeSystem/$validate-code",
            params(vc10),
        ));

        // 1j. $validate-code CS: 11-digit + invalid code
        let use_invalid = rng.gen_bool(45, 100);
        let (sub_11, code_11_or_bad) = if use_invalid {
            let bad = *pick(rng, &["99999-9999-99", "00000000000", "NOT-AN-NDC"]);
            ("ndc-cs-vc-invalid", bad.to_string())
        } else {
            ("ndc-cs-vc-11digit", code11.clone())
        };
        let mut vc11 = vec![p_uri("url", NDC), p_code("code", &code_11_or_bad)];
        if !use_invalid && rng.gen_bool(1, 2) {
            vc11.push(p_str("display", format!("Mismatched 11-digit {tok}")));
        }
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            sub_11,
            rel,
            "/CodeSystem/$validate-code",
            params(vc11),
        ));

        // 1k. $validate-code VS with code-type filter (10-digit vs 11-digit membership!)
        let vs_ct = *pick(rng, &["10-digit", "11-digit"]);
        let check_code = if rng.gen_bool(1, 2) {
            code10.to_string()
        } else {
            code11.clone()
        };
        let mut vs_vc = vec![
            p_res(
                "valueSet",
                make_vs(
                    format!("urn:ed3:ndc:vsvc-{tok}:{rel}:{iter}"),
                    vec![vs_filter_include(
                        NDC,
                        if rng.gen_bool(1, 2) { ver_opt } else { None },
                        json!([{"property": "code-type", "op": "=", "value": vs_ct}]),
                    )],
                ),
            ),
            p_uri("system", NDC),
            p_code("code", &check_code),
        ];
        if !any_disp.is_empty() && rng.gen_bool(35, 100) {
            vs_vc.push(p_str("display", any_disp));
        }
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "ndc-vs-vc-code-type",
            rel,
            "/ValueSet/$validate-code",
            params(vs_vc),
        ));
    }
}

// ---------------------------------------------------------------------------
// 2. UNII (`http://fdasis.nlm.nih.gov`)
// ---------------------------------------------------------------------------

fn gen_unii_cases(
    ed: &EditionSample,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    let ver_opt = ed.version.as_deref();

    for iter in 0..scale {
        let tok = rand_tok(rng);
        let (code1, disp1) = sample_active_or(ed, rng, "0001H6R5H1", "CERIUM SALICYLATE");
        let (code2, disp2) = sample_active_or(ed, rng, "000705ZASD", "ADECATUMUMAB");
        let word = sample_word_or(ed, rng, "acid");

        let whole_vs = |rng: &mut Rng, suffix: &str| {
            let mut inc = serde_json::Map::new();
            inc.insert("system".into(), json!(UNII));
            if let Some(v) = ver_opt
                && rng.gen_bool(40, 100)
            {
                inc.insert("version".into(), json!(v));
            }
            make_vs(
                format!("urn:ed3:unii:{suffix}-{tok}:{rel}:{iter}"),
                vec![Value::Object(inc)],
            )
        };

        // 2a. Whole-system $expand count=0
        let vs_cnt0 = whole_vs(rng, "cnt0");
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "unii-expand-whole-count-zero",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_cnt0),
                p_int("count", 0),
                p_bool("activeOnly", rng.gen_bool(1, 2)),
            ]),
        ));

        // 2b. Whole-system $expand count=10 & offset=0/10 + includeDesignations=true
        let off = *pick(rng, &[0_i64, 10]);
        let vs_page = whole_vs(rng, "page");
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("unii-expand-page-off-{off}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_page),
                p_int("count", 10),
                p_int("offset", off),
                p_bool("includeDesignations", true),
                p_bool("activeOnly", true),
            ]),
        ));

        // 2c. Text filter $expand
        let fq = if rng.gen_bool(80, 100) {
            word
        } else {
            *pick(rng, &["acid", "sodium", "zzznomatch"])
        };
        let vs_txt = whole_vs(rng, "txt");
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "unii-expand-text-filter",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_txt),
                p_str("filter", fq),
                p_int("count", 10),
                p_bool("includeDesignations", rng.gen_bool(1, 2)),
            ]),
        ));

        // 2d. $lookup with designations, property=*, displayLanguage
        let lang = *pick(rng, &["en", "en-US", "fr", "es"]);
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "unii-lookup-desig-props-lang",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", UNII),
                p_code("code", code1),
                p_code("property", "*"),
                p_code("property", "designation"),
                p_code("displayLanguage", lang),
            ]),
        ));

        // 2e. $validate-code valid display
        let mut vc_ok = vec![p_uri("url", UNII), p_code("code", code1)];
        if !disp1.is_empty() {
            vc_ok.push(p_str("display", disp1));
        }
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "unii-vc-valid-display",
            rel,
            "/CodeSystem/$validate-code",
            params(vc_ok),
        ));

        // 2f. $validate-code wrong display vs synonym/title-case display
        let alt_disp = if rng.gen_bool(1, 2) {
            format!("Wrong UNII Substance {tok}")
        } else if !disp2.is_empty() {
            disp2.to_ascii_lowercase()
        } else {
            "cerous salicylate".to_string()
        };
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "unii-vc-wrong-or-synonym-display",
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", UNII),
                p_code("code", code2),
                p_str("display", alt_disp),
                p_bool("lenient-display-validation", rng.gen_bool(1, 2)),
            ]),
        ));

        // 2g. $validate-code lowercase code (case-sensitivity probe)
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "unii-vc-lowercase-code",
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", UNII),
                p_code("code", code1.to_ascii_lowercase()),
            ]),
        ));

        // 2h. $validate-code unknown code (VS + CS)
        let bad_code = format!("ZZZ{:07}", rng.gen_range(9_999_999));
        if rng.gen_bool(1, 2) {
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "unii-cs-vc-unknown",
                rel,
                "/CodeSystem/$validate-code",
                params(vec![p_uri("url", UNII), p_code("code", bad_code)]),
            ));
        } else {
            let vs_vsvc = whole_vs(rng, "vsvc");
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "unii-vs-vc-unknown",
                rel,
                "/ValueSet/$validate-code",
                params(vec![
                    p_res("valueSet", vs_vsvc),
                    p_uri("system", UNII),
                    p_code("code", bad_code),
                ]),
            ));
        }
    }
}

// ---------------------------------------------------------------------------
// 3. CPT (`http://www.ama-assn.org/go/cpt`)
// ---------------------------------------------------------------------------

fn gen_cpt_cases(
    ed: &EditionSample,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    let ver_opt = ed.version.as_deref();

    for iter in 0..scale {
        let tok = rand_tok(rng);
        let (base1, disp1) = sample_active_or(ed, rng, "99213", "Office visit");
        let (base2, _) = sample_active_or(ed, rng, "99214", "Office visit");
        let mod1 = if !ed.cpt_modifiers.is_empty() {
            pick(rng, &ed.cpt_modifiers).as_str()
        } else {
            "25"
        };
        let mod2 = if ed.cpt_modifiers.len() >= 2 {
            pick(rng, &ed.cpt_modifiers).as_str()
        } else {
            "59"
        };

        let expr_single = format!("{base1}:25");
        let expr_multi = format!("{base1}:25:59");
        let expr_sampled_mod = format!("{base2}:{mod1}");
        let expr_sampled_multi = format!("{base2}:{mod1}:{mod2}");
        let expr_bad_mod = format!("{base1}:ZZ");
        let expr_bad_syntax = format!("{base1}::25");

        // 3a. $expand with kind= (code, category, metadata, modifier, plus DB kinds cat-1/cat-2)
        let kind_cycle = ["code", "category", "metadata", "modifier", "cat-1", "cat-2"];
        let kind_val = kind_cycle[(iter + rng.gen_range(2)) % kind_cycle.len()];
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("cpt-expand-kind-{kind_val}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    make_vs(
                        format!("urn:ed3:cpt:kind-{kind_val}-{tok}:{rel}:{iter}"),
                        vec![vs_filter_include(
                            CPT,
                            if rng.gen_bool(1, 2) { ver_opt } else { None },
                            json!([{"property": "kind", "op": "=", "value": kind_val}]),
                        )],
                    ),
                ),
                p_int("count", 10),
                p_int("offset", *pick(rng, &[0_i64, 5])),
            ]),
        ));

        // 3b. $expand with modified=true and modified=false (including closed-filter #486)
        let mod_flag = if iter % 2 == 0 { "true" } else { "false" };
        let closed_combo = rng.gen_bool(1, 2);
        let flts = if closed_combo {
            json!([
                {"property": "kind", "op": "=", "value": "code"},
                {"property": "modified", "op": "=", "value": mod_flag},
            ])
        } else {
            json!([{"property": "modified", "op": "=", "value": mod_flag}])
        };
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("cpt-expand-modified-{mod_flag}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    make_vs(
                        format!("urn:ed3:cpt:mod-{mod_flag}-{tok}:{rel}:{iter}"),
                        vec![vs_filter_include(CPT, None, flts)],
                    ),
                ),
                p_int("count", 10),
                p_bool("activeOnly", rng.gen_bool(1, 2)),
            ]),
        ));

        // 3c. Whole-system 1000-code cap check: count=15 with offset=0/10
        let off = *pick(rng, &[0_i64, 10]);
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("cpt-expand-whole-cap-off-{off}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    make_vs(
                        format!("urn:ed3:cpt:whole-{tok}:{rel}:{iter}"),
                        vec![json!({"system": CPT})],
                    ),
                ),
                p_int("count", 15),
                p_int("offset", off),
            ]),
        ));

        // 3d. $validate-code CS: plain + modified + multi-mod + invalid modifier + bad syntax
        let (vc_sub, vc_code, add_wrong_disp) = match iter % 4 {
            0 => ("cpt-cs-vc-single-mod", expr_single.as_str(), false),
            1 => ("cpt-cs-vc-multi-mod", expr_multi.as_str(), false),
            2 => ("cpt-cs-vc-invalid-mod", expr_bad_mod.as_str(), false),
            _ => ("cpt-cs-vc-bad-syntax", expr_bad_syntax.as_str(), false),
        };
        let mut vc_ps = vec![p_uri("url", CPT), p_code("code", vc_code)];
        if add_wrong_disp || (rng.gen_bool(30, 100) && vc_sub == "cpt-cs-vc-single-mod") {
            vc_ps.push(p_str("display", format!("Wrong CPT Display {tok}")));
        }
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            vc_sub,
            rel,
            "/CodeSystem/$validate-code",
            params(vc_ps),
        ));

        // 3e. $validate-code CS: plain code with wrong display + bad syntax probe
        let (plain_sub, plain_code, plain_disp) = if rng.gen_bool(1, 2) {
            (
                "cpt-cs-vc-plain-wrong-display",
                base1,
                Some(format!("Wrong CPT {tok}")),
            )
        } else {
            ("cpt-cs-vc-double-colon", expr_bad_syntax.as_str(), None)
        };
        let mut pps = vec![p_uri("url", CPT), p_code("code", plain_code)];
        if let Some(d) = plain_disp {
            pps.push(p_str("display", d));
        } else if !disp1.is_empty() && rng.gen_bool(1, 3) {
            pps.push(p_str("display", disp1));
        }
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            plain_sub,
            rel,
            "/CodeSystem/$validate-code",
            params(pps),
        ));

        // 3f. $validate-code VS with modified=true / modified=false filter
        let vs_mod = *pick(rng, &["true", "false"]);
        let check_c = *pick(
            rng,
            &[
                base1,
                expr_single.as_str(),
                expr_multi.as_str(),
                expr_sampled_mod.as_str(),
                expr_sampled_multi.as_str(),
            ],
        );
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("cpt-vs-vc-modified-{vs_mod}"),
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_res(
                    "valueSet",
                    make_vs(
                        format!("urn:ed3:cpt:vsvc-{tok}:{rel}:{iter}"),
                        vec![vs_filter_include(
                            CPT,
                            None,
                            json!([{"property": "modified", "op": "=", "value": vs_mod}]),
                        )],
                    ),
                ),
                p_uri("system", CPT),
                p_code("code", check_c),
            ]),
        ));

        // 3g. $lookup (plain, single-mod, multi-mod, invalid-mod)
        let lk_code = *pick(
            rng,
            &[
                base1,
                expr_single.as_str(),
                expr_multi.as_str(),
                expr_sampled_mod.as_str(),
                expr_bad_mod.as_str(),
            ],
        );
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "cpt-lookup-expr",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", CPT),
                p_code("code", lk_code),
                p_code("property", *pick(rng, &["*", "kind", "modified"])),
            ]),
        ));

        // 3h. $subsumes (base vs mod, mod vs multi-mod, unrelated, reverse)
        let (sub_a, sub_b) = match rng.gen_range(4) {
            0 => (base1, expr_single.as_str()),
            1 => (expr_single.as_str(), expr_multi.as_str()),
            2 => (expr_single.as_str(), base1),
            _ => (base1, base2),
        };
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "cpt-subsumes-expr",
            rel,
            "/CodeSystem/$subsumes",
            params(vec![
                p_uri("system", CPT),
                p_code("codeA", sub_a),
                p_code("codeB", sub_b),
            ]),
        ));
    }
}

// ---------------------------------------------------------------------------
// 4. OMOP (`https://fhir-terminology.ohdsi.org`)
// ---------------------------------------------------------------------------

fn gen_omop_cases(
    ed: &EditionSample,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    let ver_opt = ed.version.as_deref();

    for iter in 0..scale {
        let tok = rand_tok(rng);
        let (act_c, act_d) = sample_active_or(ed, rng, "201826", "Type 2 diabetes mellitus");
        let inact_pair = if !ed.inactive_codes.is_empty() {
            let (c, d) = pick(rng, &ed.inactive_codes);
            Some((c.as_str(), d.as_str()))
        } else {
            None
        };

        // 4a. $expand with domain_id / domain-id / domain + activeOnly + paging
        let dom_prop = *pick(rng, &["domain_id", "domain-id", "domain"]);
        let dom_val = *pick(
            rng,
            &[
                "Condition",
                "Drug",
                "Measurement",
                "Procedure",
                "Observation",
                "Device",
            ],
        );
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("omop-expand-{dom_prop}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    make_vs(
                        format!("urn:ed3:omop:dom-{tok}:{rel}:{iter}"),
                        vec![vs_filter_include(
                            OMOP,
                            if rng.gen_bool(1, 2) { ver_opt } else { None },
                            json!([{"property": dom_prop, "op": "=", "value": dom_val}]),
                        )],
                    ),
                ),
                p_bool("activeOnly", rng.gen_bool(1, 2)),
                p_int("count", 5),
                p_int("offset", *pick(rng, &[0_i64, 5, 15])),
            ]),
        ));

        // 4b. $expand with vocabulary_id / vocabulary-id & concept_class_id / concept-class-id
        let (vc_prop, vc_val) = *pick(
            rng,
            &[
                ("vocabulary_id", "SNOMED"),
                ("vocabulary-id", "LOINC"),
                ("vocabulary_id", "RxNorm"),
                ("concept_class_id", "Disorder"),
                ("concept-class-id", "Domain"),
                ("standard_concept", "S"),
                ("standard-concept", "C"),
                ("standard-concept", "NS"),
            ],
        );
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("omop-expand-{vc_prop}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    make_vs(
                        format!("urn:ed3:omop:vc-{tok}:{rel}:{iter}"),
                        vec![vs_filter_include(
                            OMOP,
                            None,
                            json!([{"property": vc_prop, "op": "=", "value": vc_val}]),
                        )],
                    ),
                ),
                p_bool("activeOnly", rng.gen_bool(1, 2)),
                p_int("count", 5),
                p_int("offset", *pick(rng, &[0_i64, 5])),
            ]),
        ));

        // 4c. $expand with invalid_reason / invalid-reason (D / U) + active vs inactive sorting
        let ir_prop = if iter % 2 == 0 {
            "invalid_reason"
        } else {
            "invalid-reason"
        };
        let ir_val = *pick(rng, &["D", "U"]);
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("omop-expand-{ir_prop}-{ir_val}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    make_vs(
                        format!("urn:ed3:omop:ir-{tok}:{rel}:{iter}"),
                        vec![vs_filter_include(
                            OMOP,
                            None,
                            json!([{"property": ir_prop, "op": "=", "value": ir_val}]),
                        )],
                    ),
                ),
                p_bool("activeOnly", false),
                p_int("count", 8),
                p_int("offset", *pick(rng, &[0_i64, 4])),
            ]),
        ));

        // 4d. Multi-filter intersection + activeOnly=false (active vs inactive sorting check cddc3483)
        let dom2 = *pick(rng, &["Condition", "Drug", "Measurement"]);
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "omop-expand-active-inactive-sort",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res(
                    "valueSet",
                    make_vs(
                        format!("urn:ed3:omop:sort-{tok}:{rel}:{iter}"),
                        vec![vs_filter_include(
                            OMOP,
                            None,
                            json!([
                                {"property": "domain-id", "op": "=", "value": dom2},
                                {"property": "vocabulary-id", "op": "=", "value": "SNOMED"},
                            ]),
                        )],
                    ),
                ),
                p_bool("activeOnly", rng.gen_bool(35, 100)),
                p_int("count", 10),
                p_int("offset", *pick(rng, &[0_i64, 10])),
            ]),
        ));

        // 4e. $lookup active concept with dates + domain/vocab/standard/invalid_reason
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "omop-lookup-active-props",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", OMOP),
                p_code("code", act_c),
                p_code("property", "valid-start-date"),
                p_code("property", "valid-end-date"),
                p_code("property", "invalid-reason"),
                p_code("property", "invalid_reason"),
                p_code("property", "standard-concept"),
                p_code("property", "standard_concept"),
                p_code("property", "domain-id"),
                p_code("property", "domain_id"),
                p_code("property", "vocabulary-id"),
                p_code("property", "vocabulary_id"),
            ]),
        ));

        // 4f. $lookup inactive (deleted/updated) concept with property=* (or active fallback)
        let lk_code = inact_pair.map(|(c, _)| c).unwrap_or(act_c);
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            if inact_pair.is_some() {
                "omop-lookup-inactive-star"
            } else {
                "omop-lookup-active-star"
            },
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", OMOP),
                p_code("code", lk_code),
                p_code("property", "*"),
            ]),
        ));

        // 4g. $validate-code active concept (valid display / wrong display)
        let mut vc_act = vec![p_uri("url", OMOP), p_code("code", act_c)];
        if rng.gen_bool(1, 2) && !act_d.is_empty() {
            vc_act.push(p_str("display", act_d));
        } else {
            vc_act.push(p_str("display", format!("Wrong OMOP Display {tok}")));
        }
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "omop-vc-active",
            rel,
            "/CodeSystem/$validate-code",
            params(vc_act),
        ));

        // 4h. $validate-code deleted/updated (inactive) concept with activeOnly=true/false
        let (vc_in_code, vc_in_sub) = if let Some((ic, _)) = inact_pair {
            (ic, "omop-vc-inactive-concept")
        } else {
            ("999999999", "omop-vc-unknown-concept")
        };
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            vc_in_sub,
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", OMOP),
                p_code("code", vc_in_code),
                p_bool("activeOnly", rng.gen_bool(1, 2)),
            ]),
        ));
    }
}

// ---------------------------------------------------------------------------
// 5. ICD-11 (`/mms`, `/icf`, `/entity`)
// ---------------------------------------------------------------------------

fn gen_icd11_cases(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    if let Some(mms) = first_edition(corpus, ICD11_MMS) {
        let ver_opt = mms.version.as_deref();
        for iter in 0..scale {
            let tok = rand_tok(rng);
            let (stem, stem_disp) = sample_active_or(mms, rng, "1A00", "Cholera");
            let (stem2, _) = sample_active_or(mms, rng, "5A11", "Type 2 diabetes mellitus");
            let (pc_child, pc_parent) = if !mms.parent_child.is_empty() {
                let (c, p) = pick(rng, &mms.parent_child);
                (c.as_str(), p.as_str())
            } else {
                ("2099226249", "344162786")
            };
            let lang = *pick(rng, &["en", "fr", "es"]);

            // 5a. $expand concept is-a with excludeNested=false/true + multilingual displayLanguage
            let excl_nested = iter % 2 == 1;
            cases.push(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    if excl_nested {
                        "icd11-mms-expand-isa-flat"
                    } else {
                        "icd11-mms-expand-isa-nested"
                    },
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res(
                            "valueSet",
                            make_vs(
                                format!("urn:ed3:icd11:isa-{tok}:{rel}:{iter}"),
                                vec![vs_filter_include(
                                    ICD11_MMS,
                                    if rng.gen_bool(1, 2) { ver_opt } else { None },
                                    json!([{"property": "concept", "op": "is-a", "value": pc_parent}]),
                                )],
                            ),
                        ),
                        p_bool("excludeNested", excl_nested),
                        p_code("displayLanguage", lang),
                        p_int("count", 8),
                    ]),
                )
                .with_header("Accept-Language", lang),
            );

            // 5b. $lookup plain stem with displayLanguage + property=*
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("icd11-mms-lookup-stem-{lang}"),
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", ICD11_MMS),
                    p_code("code", stem),
                    p_code("displayLanguage", lang),
                    p_code("property", "*"),
                ]),
            ));

            // 5c. $lookup post-coordinated (stem&ext, stem/ext, multi-cluster)
            let post_expr = *pick(
                rng,
                &[
                    "1A00&XN8P1",
                    "NA00.2/PG50",
                    "NA00.2&XK8G&XJ9NV/PG50&XE3HC&XE266",
                ],
            );
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "icd11-mms-lookup-postcoord",
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", ICD11_MMS),
                    p_code("code", post_expr),
                    p_code("property", "*"),
                    p_bool("post-coordination-metadata", rng.gen_bool(1, 2)),
                    p_code("displayLanguage", lang),
                ]),
            ));

            // 5d. $validate-code post-coordinated (valid & invalid expressions)
            let (vc_sub, vc_code) = *pick(
                rng,
                &[
                    ("icd11-mms-vc-stem-amp-ext", "1A00&XN8P1"),
                    ("icd11-mms-vc-stem-slash-ext", "NA00.2/PG50"),
                    ("icd11-mms-vc-bad-ext", "1A00&NOTANEXT"),
                    ("icd11-mms-vc-bad-syntax", "1A00//PG50"),
                    ("icd11-mms-vc-bad-stem", "ZZZ99&XN8P1"),
                ],
            );
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                vc_sub,
                rel,
                "/CodeSystem/$validate-code",
                params(vec![
                    p_uri("url", ICD11_MMS),
                    p_code("code", vc_code),
                    p_code("displayLanguage", lang),
                ]),
            ));

            // 5e. $validate-code plain stem with valid or wrong display
            let mut vc_plain = vec![
                p_uri("url", ICD11_MMS),
                p_code("code", stem),
                p_code("displayLanguage", lang),
            ];
            if rng.gen_bool(1, 2) {
                vc_plain.push(p_str("display", format!("Wrong ICD11 {tok}")));
            } else if !stem_disp.is_empty() {
                vc_plain.push(p_str("display", stem_disp));
            }
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "icd11-mms-vc-plain",
                rel,
                "/CodeSystem/$validate-code",
                params(vc_plain),
            ));

            // 5f. $subsumes (parent/child, stem vs postcoord, reordered, unrelated)
            let (sa, sb) = match rng.gen_range(4) {
                0 => (pc_parent, pc_child),
                1 => ("1A00", "1A00&XN8P1"),
                2 => ("NA00.2&XK8G&XJ9NV", "NA00.2&XJ9NV&XK8G"),
                _ => (stem, stem2),
            };
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "icd11-mms-subsumes",
                rel,
                "/CodeSystem/$subsumes",
                params(vec![
                    p_uri("system", ICD11_MMS),
                    p_code("codeA", sa),
                    p_code("codeB", sb),
                ]),
            ));
        }
    }

    if let Some(icf) = first_edition(corpus, ICD11_ICF) {
        for _iter in 0..scale {
            let (icf_code, _) = sample_active_or(icf, rng, "d5409", "Dressing, unspecified");
            let lang = *pick(rng, &["en", "fr", "es"]);
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "icd11-icf-lookup",
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", ICD11_ICF),
                    p_code("code", icf_code),
                    p_code("property", "*"),
                    p_code("displayLanguage", lang),
                ]),
            ));
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "icd11-icf-vc-postcoord",
                rel,
                "/CodeSystem/$validate-code",
                params(vec![
                    p_uri("url", ICD11_ICF),
                    p_code("code", *pick(rng, &[icf_code, "d5409.qp3", "d5409.BAD"])),
                ]),
            ));
        }
    }

    if let Some(fnd) = first_edition(corpus, ICD11_FND) {
        for _iter in 0..scale {
            let (fnd_code, _) = sample_active_or(fnd, rng, "257068234", "Cholera");
            let lang = *pick(rng, &["en", "fr", "es"]);
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "icd11-entity-lookup",
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", ICD11_FND),
                    p_code("code", fnd_code),
                    p_code("property", "*"),
                    p_code("displayLanguage", lang),
                ]),
            ));
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "icd11-entity-vc",
                rel,
                "/CodeSystem/$validate-code",
                params(vec![
                    p_uri("url", ICD11_FND),
                    p_code("code", fnd_code),
                    p_code("displayLanguage", lang),
                ]),
            ));
        }
    }
}

// ---------------------------------------------------------------------------
// 6. Non-English & Multi-Edition SNOMED (NL, ES, UK, US, Intl)
// ---------------------------------------------------------------------------

struct SctEdInfo<'a> {
    tag: &'static str,
    module_id: &'static str,
    display_lang: &'static str,
    accept_lang: &'static str,
    ecl_term_lang: &'static str,
    ed: &'a EditionSample,
}

fn collect_snomed_editions(corpus: &FuzzCorpus) -> Vec<SctEdInfo<'_>> {
    let mut out = Vec::new();
    let Some(eds) = corpus.by_system.get(SCT) else {
        return out;
    };
    let mut seen = HashSet::new();
    for ed in eds {
        let name_lo = ed.name.to_ascii_lowercase();
        let ver = ed.version.as_deref().unwrap_or("");
        let info = if ver.contains("11000146104") || name_lo.contains("-nl-") {
            Some(("nl", "11000146104", "nl", "nl-NL, nl;q=0.9, en;q=0.4", "nl"))
        } else if ver.contains("449081005") || name_lo.contains("-es-") {
            Some(("es", "449081005", "es", "es;q=0.9, en;q=0.3", "es"))
        } else if ver.contains("83821000000107") || name_lo.contains("-uk-") {
            Some((
                "uk",
                "83821000000107",
                "en-GB",
                "en-GB;q=0.9, en;q=0.5",
                "en",
            ))
        } else if ver.contains("731000124108") || name_lo.contains("-us-") {
            Some(("us", "731000124108", "en-US", "en-US;q=0.9, en;q=0.5", "en"))
        } else if ver.contains("900000000000207008") || name_lo.contains("intl") {
            Some(("intl", "900000000000207008", "en", "en;q=0.9", "en"))
        } else {
            None
        };
        if let Some((tag, module_id, display_lang, accept_lang, ecl_term_lang)) = info
            && seen.insert(tag)
        {
            out.push(SctEdInfo {
                tag,
                module_id,
                display_lang,
                accept_lang,
                ecl_term_lang,
                ed,
            });
        }
    }
    out
}

fn gen_snomed_editions_cases(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    let sct_editions = collect_snomed_editions(corpus);
    for info in &sct_editions {
        let ed = info.ed;
        let ver = ed
            .version
            .as_deref()
            .unwrap_or("http://snomed.info/sct/900000000000207008/version/20260701");
        let sys_ver = format!("{SCT}|{ver}");

        for iter in 0..scale {
            let tok = rand_tok(rng);
            let (c1, d1) = sample_active_or(ed, rng, "73211009", "Diabetes mellitus");
            let focus = if !ed.parent_child.is_empty() {
                pick(rng, &ed.parent_child).1.as_str()
            } else {
                "73211009"
            };
            let word = sample_word_or(ed, rng, "diabetes");

            // 6a. $lookup targeting explicit version + displayLanguage + Accept-Language
            let mut lk_ps = vec![
                p_uri("system", SCT),
                p_code("code", c1),
                p_str("version", ver),
                p_code("displayLanguage", info.display_lang),
                p_code("property", "*"),
            ];
            if rng.gen_bool(1, 2) {
                lk_ps.push(p_canon_rel(rel, "system-version", &sys_ver));
            }
            cases.push(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("sct-{}-lookup-version-lang", info.tag),
                    rel,
                    "/CodeSystem/$lookup",
                    params(lk_ps),
                )
                .with_header("Accept-Language", info.accept_lang),
            );

            // 6b. $validate-code targeting explicit edition version (valid / wrong display)
            let mut vc_ps = vec![
                p_uri("url", SCT),
                p_code("code", c1),
                p_str("version", ver),
                p_code("displayLanguage", info.display_lang),
            ];
            if rng.gen_bool(1, 2) && !d1.is_empty() {
                vc_ps.push(p_str("display", d1));
            } else {
                vc_ps.push(p_str(
                    "display",
                    format!("Wrong {} Display {tok}", info.tag),
                ));
            }
            cases.push(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("sct-{}-vc-version-lang", info.tag),
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vc_ps),
                )
                .with_header("Accept-Language", info.accept_lang),
            );

            // 6c. ECL 2.2: {{ C effectiveTime ... }} or {{ D term ... }}
            let (ecl_sub, ecl_expr) = if iter % 2 == 0 {
                let cmp = *pick(rng, &[">=", "<"]);
                let dt = *pick(rng, &["20150101", "20200101", "20240101"]);
                (
                    format!("sct-{}-ecl-effectiveTime", info.tag),
                    format!("<< {focus} {{{{ C effectiveTime {cmp} \"{dt}\" }}}}"),
                )
            } else {
                (
                    format!("sct-{}-ecl-term-filter", info.tag),
                    format!(
                        "<< {focus} {{{{ D term = \"{word}\", language = {} }}}}",
                        info.ecl_term_lang
                    ),
                )
            };
            cases.push(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    ecl_sub,
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res(
                            "valueSet",
                            make_vs(
                                format!("urn:ed3:sct:{}:ecl1-{tok}:{rel}:{iter}", info.tag),
                                vec![vs_filter_include(
                                    SCT,
                                    Some(ver),
                                    json!([{"property": "constraint", "op": "=", "value": ecl_expr}]),
                                )],
                            ),
                        ),
                        p_canon_rel(rel, "system-version", &sys_ver),
                        p_code("displayLanguage", info.display_lang),
                        p_int("count", 6),
                    ]),
                )
                .with_header("Accept-Language", info.accept_lang),
            );

            // 6d. ECL 2.2: {{ M ... }} (member filter) and {{ + HISTORY-MIN/MOD/MAX }}
            let (ecl2_sub, ecl2_expr) = if rng.gen_bool(1, 2) {
                let refset = if !ed.refsets.is_empty() {
                    pick(rng, &ed.refsets).as_str()
                } else {
                    "900000000000497000"
                };
                let m_expr = if rng.gen_bool(1, 2) {
                    format!("^{refset} {{{{ M active = 1 }}}}")
                } else {
                    format!("^{refset} {{{{ M moduleId = {} }}}}", info.module_id)
                };
                (format!("sct-{}-ecl-member-filter", info.tag), m_expr)
            } else {
                let hist = *pick(rng, &["HISTORY-MIN", "HISTORY-MOD", "HISTORY-MAX"]);
                (
                    format!("sct-{}-ecl-{}", info.tag, hist.to_ascii_lowercase()),
                    format!("<< {focus} {{{{ + {hist} }}}}"),
                )
            };
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                ecl2_sub,
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res(
                        "valueSet",
                        make_vs(
                            format!("urn:ed3:sct:{}:ecl2-{tok}:{rel}:{iter}", info.tag),
                            vec![vs_filter_include(
                                SCT,
                                Some(ver),
                                json!([{"property": "constraint", "op": "=", "value": ecl2_expr}]),
                            )],
                        ),
                    ),
                    p_canon_rel(rel, "system-version", &sys_ver),
                    p_code("displayLanguage", info.display_lang),
                    p_int("count", 6),
                ]),
            ));

            // 6e. Inline tx-resource CodeSystem supplement over SNOMED
            let supp_url = format!("urn:ed3:sct-supp:{}:{tok}:{rel}:{iter}", info.tag);
            let supp_target = if rng.gen_bool(1, 2) {
                sys_ver.clone()
            } else {
                SCT.to_string()
            };
            let supp_cs = json!({
                "resourceType": "CodeSystem",
                "id": format!("ed3-sct-supp-{}-{tok}", info.tag),
                "url": supp_url,
                "version": "1.0.0",
                "status": "active",
                "content": "supplement",
                "supplements": supp_target,
                "property": [{
                    "code": "ed3Tag",
                    "uri": "urn:ed3:prop:tag",
                    "type": "string"
                }],
                "concept": [{
                    "code": c1,
                    "designation": [{
                        "language": info.display_lang,
                        "value": format!("Supp-{} {c1} {tok}", info.tag)
                    }],
                    "property": [{
                        "code": "ed3Tag",
                        "valueString": format!("tag-{}-{tok}", info.tag)
                    }]
                }]
            });
            let mut vs_supp = make_vs(
                format!("urn:ed3:sct:{}:vs-supp-{tok}:{rel}:{iter}", info.tag),
                vec![json!({
                    "system": SCT,
                    "version": ver,
                    "concept": [{"code": c1}]
                })],
            );
            let supp_ext_key = if rel.eq_ignore_ascii_case("r3") {
                "valueUri"
            } else {
                "valueCanonical"
            };
            vs_supp.as_object_mut().unwrap().insert(
                "extension".into(),
                json!([{"url": EXT_VS_SUPP, supp_ext_key: supp_url}]),
            );
            cases.push(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("sct-{}-expand-inline-supplement", info.tag),
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res("valueSet", vs_supp),
                        p_res("tx-resource", supp_cs),
                        p_canon_rel(rel, "useSupplement", &supp_url),
                        p_bool("includeDesignations", true),
                        p_code("property", "ed3Tag"),
                        p_code("displayLanguage", info.display_lang),
                    ]),
                )
                .with_header("Accept-Language", info.accept_lang),
            );
        }
    }
}

/// Generate `editions_deep_3way` (alias `ed3`) differential fuzz cases.
pub fn gen_editions_deep_3way(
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
        format!("ed3-{rel}-{seq:05}")
    };

    if let Some(ndc_ed) = first_edition(corpus, NDC) {
        gen_ndc_cases(ndc_ed, rng, eff_scale, rel, &mut next_id, &mut cases);
    }
    if let Some(unii_ed) = first_edition(corpus, UNII) {
        gen_unii_cases(unii_ed, rng, eff_scale, rel, &mut next_id, &mut cases);
    }
    if let Some(cpt_ed) = first_edition(corpus, CPT) {
        gen_cpt_cases(cpt_ed, rng, eff_scale, rel, &mut next_id, &mut cases);
    }
    if let Some(omop_ed) = first_edition(corpus, OMOP) {
        gen_omop_cases(omop_ed, rng, eff_scale, rel, &mut next_id, &mut cases);
    }
    gen_icd11_cases(corpus, rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_snomed_editions_cases(corpus, rng, eff_scale, rel, &mut next_id, &mut cases);

    cases
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generators::{generate_all, resolve_family_alias};

    fn full_mock_corpus() -> FuzzCorpus {
        let mut corpus = FuzzCorpus::default();

        let add = |c: &mut FuzzCorpus, ed: EditionSample| {
            c.editions.insert(ed.name.clone(), ed.clone());
            c.by_system.entry(ed.system.clone()).or_default().push(ed);
        };

        add(
            &mut corpus,
            EditionSample {
                name: "ndc-20261117".into(),
                system: NDC.into(),
                version: Some("20261117".into()),
                active_codes: vec![
                    ("0002-0013-03".into(), "Insulin human".into()),
                    ("0006-0074-31".into(), "Januvia 100 mg".into()),
                ],
                words: vec!["insulin".into(), "tablet".into()],
                ..Default::default()
            },
        );
        add(
            &mut corpus,
            EditionSample {
                name: "unii-2024-06-22".into(),
                system: UNII.into(),
                version: Some("2024-06-22".into()),
                active_codes: vec![
                    ("0001H6R5H1".into(), "CEROUS SALICYLATE".into()),
                    ("000705ZASD".into(), "ADECATUMUMAB".into()),
                ],
                words: vec!["salicylate".into(), "acid".into()],
                ..Default::default()
            },
        );
        add(
            &mut corpus,
            EditionSample {
                name: "cpt-2023".into(),
                system: CPT.into(),
                version: Some("2023".into()),
                active_codes: vec![
                    ("99213".into(), "Office visit established".into()),
                    ("99214".into(), "Office visit moderate".into()),
                ],
                cpt_modifiers: vec!["25".into(), "59".into(), "76".into()],
                ..Default::default()
            },
        );
        add(
            &mut corpus,
            EditionSample {
                name: "omop-20240716".into(),
                system: OMOP.into(),
                version: Some("20240716".into()),
                active_codes: vec![
                    ("201826".into(), "Type 2 diabetes mellitus".into()),
                    ("4329847".into(), "Myocardial infarction".into()),
                ],
                inactive_codes: vec![("4000001".into(), "Retired OMOP Concept".into())],
                ..Default::default()
            },
        );
        add(
            &mut corpus,
            EditionSample {
                name: "icd11-mms-2026-01".into(),
                system: ICD11_MMS.into(),
                version: Some("2026-01".into()),
                active_codes: vec![
                    ("1A00".into(), "Cholera".into()),
                    ("5A11".into(), "Type 2 diabetes mellitus".into()),
                ],
                parent_child: vec![("2099226249".into(), "344162786".into())],
                ..Default::default()
            },
        );
        add(
            &mut corpus,
            EditionSample {
                name: "icd11-icf-2026-01".into(),
                system: ICD11_ICF.into(),
                version: Some("2026-01".into()),
                active_codes: vec![("d5409".into(), "Dressing, unspecified".into())],
                ..Default::default()
            },
        );
        add(
            &mut corpus,
            EditionSample {
                name: "icd11-foundation-2026-01".into(),
                system: ICD11_FND.into(),
                version: Some("2026-01".into()),
                active_codes: vec![("257068234".into(), "Cholera".into())],
                ..Default::default()
            },
        );
        for (name, ver, word) in [
            (
                "sct-nl-20260930",
                "http://snomed.info/sct/11000146104/version/20260930",
                "suikerziekte",
            ),
            (
                "sct-es-20250510",
                "http://snomed.info/sct/449081005/version/20250510",
                "diabetes",
            ),
            (
                "sct-uk-20261021",
                "http://snomed.info/sct/83821000000107/version/20261021",
                "haemoglobin",
            ),
            (
                "sct-us-20250901",
                "http://snomed.info/sct/731000124108/version/20250901",
                "hemoglobin",
            ),
            (
                "sct-intl-20260701",
                "http://snomed.info/sct/900000000000207008/version/20260701",
                "diabetes",
            ),
        ] {
            add(
                &mut corpus,
                EditionSample {
                    name: name.into(),
                    system: SCT.into(),
                    version: Some(ver.into()),
                    active_codes: vec![("73211009".into(), "Diabetes mellitus".into())],
                    parent_child: vec![("44054006".into(), "73211009".into())],
                    refsets: vec!["900000000000497000".into()],
                    words: vec![word.into()],
                    ..Default::default()
                },
            );
        }

        corpus
    }

    #[test]
    fn test_ed3_graceful_skip_on_empty_corpus() {
        let empty = FuzzCorpus::default();
        let mut rng = Rng::seed(123);
        let cases = gen_editions_deep_3way(&empty, &mut rng, 2, "r4");
        assert!(
            cases.is_empty(),
            "absent editions should be gracefully skipped"
        );
    }

    #[test]
    fn test_ed3_determinism_seed_sensitivity_and_scale_monotonicity() {
        let corpus = full_mock_corpus();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only = vec![ALIAS.to_string()];

        assert_eq!(resolve_family_alias("ed3"), FAM);

        let a1 = generate_all(&corpus, 20261206, 1, &rels, Some(&only));
        let a2 = generate_all(&corpus, 20261206, 1, &rels, Some(&only));
        let b1 = generate_all(&corpus, 999888777, 1, &rels, Some(&only));
        let s2 = generate_all(&corpus, 20261206, 2, &rels, Some(&only));
        let s3 = generate_all(&corpus, 20261206, 3, &rels, Some(&only));

        assert!(!a1.is_empty());
        assert_eq!(
            serde_json::to_string(&a1).unwrap(),
            serde_json::to_string(&a2).unwrap(),
            "ed3 must be 100% deterministic for identical seeds"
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

        // Unique case IDs
        let mut ids = HashSet::new();
        for c in &s2 {
            assert!(ids.insert(c.case_id.clone()), "duplicate id {}", c.case_id);
        }
    }

    #[test]
    fn test_ed3_covers_all_six_edition_surfaces_and_r3_safety() {
        let corpus = full_mock_corpus();
        let rels = vec!["r3".to_string(), "r4".to_string(), "r5".to_string()];
        let only = vec![FAM.to_string()];
        let cases = generate_all(&corpus, 42, 2, &rels, Some(&only));

        let subkinds: HashSet<&str> = cases.iter().map(|c| c.subkind.as_str()).collect();
        for prefix in [
            "ndc-",
            "unii-",
            "cpt-",
            "omop-",
            "icd11-mms-",
            "icd11-icf-",
            "icd11-entity-",
            "sct-nl-",
            "sct-es-",
            "sct-uk-",
            "sct-us-",
            "sct-intl-",
        ] {
            assert!(
                subkinds.iter().any(|s| s.starts_with(prefix)),
                "missing edition surface `{prefix}`"
            );
        }

        // Verify R3 cases never emit R4+ valueCanonical
        for c in cases.iter().filter(|c| c.release == "r3") {
            if let Some(ref b) = c.body {
                assert!(
                    !b.to_string().contains("valueCanonical"),
                    "R3 case {} emitted valueCanonical",
                    c.case_id
                );
            }
        }
    }

    #[test]
    fn test_ndc_10_to_11_conversion() {
        assert_eq!(ndc_10_to_11("0002-0013-03").as_deref(), Some("00002001303"));
        assert_eq!(ndc_10_to_11("12345-123-12").as_deref(), Some("12345012312"));
        assert_eq!(ndc_10_to_11("12345-1234-1").as_deref(), Some("12345123401"));
        assert_eq!(ndc_10_to_11("0002-0013"), None);
    }
}
