//! Fuzz Suite v2 high-ROI parity generators (5 families ported from `v2_generators.py`).

use serde_json::{Value, json};

use crate::types::{FuzzCase, FuzzCorpus, Rng};

use super::{
    ADMIN_GENDER, ADMIN_GENDER_VS, EXT_COMPOSE_PROP_R5, EXT_EXP_PARAM_HL7, EXT_EXP_PARAM_TOOLS,
    EXT_FILTER_OP_R5, EXT_RESERVED_SPACE, EXT_SUPP_GLOBAL, EXT_SUPP_TYPE, EXT_VS_SUPP, ICD10CM,
    ICD11_FND, ICD11_MMS, IMPLICIT_OMITTED_OP, ISO3166, LOINC, NDC, OMOP, RXNORM, SCT, UNII,
    case_method, case_raw, first_edition, p_bool, p_canon, p_cc, p_code, p_coding, p_int, p_res,
    p_str, p_uri, params, pick, pkg_cm_triples, qs, simple_cs, synth_inline_cs, val_str,
};

// ---------------------------------------------------------------------------
// 1. supplement_filters_deep
// ---------------------------------------------------------------------------

pub fn gen_supplement_filters_deep(
    _corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("v2sf-{rel}-{seq:05}")
    };

    let cs_base = simple_cs("urn:v2:sf:cs", "1.0");
    let supp_inline = json!({
        "resourceType": "CodeSystem",
        "url": "urn:v2:sf:supp-inline",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:v2:sf:cs",
        "property": [
            {"code": "catalogGroup", "uri": "urn:v2:prop:catalogGroup", "type": "code"},
            {"code": "tier", "uri": "urn:v2:prop:tier", "type": "string"},
        ],
        "concept": [
            {"code": "P1", "property": [{"code": "catalogGroup", "valueCode": "renal"}, {"code": "tier", "valueString": "t1"}]},
            {"code": "C1", "property": [{"code": "catalogGroup", "valueCode": "cardiac"}, {"code": "tier", "valueString": "t2"}]},
            {"code": "C2", "property": [{"code": "catalogGroup", "valueCode": "renal"}]},
        ],
    });
    let supp_gender = json!({
        "resourceType": "CodeSystem",
        "url": "urn:v2:sf:supp-gender",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": ADMIN_GENDER,
        "property": [{"code": "cohort", "uri": "urn:v2:prop:cohort", "type": "code"}],
        "concept": [
            {"code": "male", "property": [{"code": "cohort", "valueCode": "binary"}]},
            {"code": "female", "property": [{"code": "cohort", "valueCode": "binary"}]},
            {"code": "other", "property": [{"code": "cohort", "valueCode": "nonbinary"}]},
        ],
    });
    let supp_loinc = json!({
        "resourceType": "CodeSystem",
        "url": "urn:v2:sf:supp-loinc",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": LOINC,
        "property": [{"code": "panelTag", "uri": "urn:v2:prop:panelTag", "type": "code"}],
        "concept": [
            {"code": "2345-7", "property": [{"code": "panelTag", "valueCode": "chem-glu"}]},
            {"code": "4548-4", "property": [{"code": "panelTag", "valueCode": "chem-a1c"}]},
            {"code": "718-7", "property": [{"code": "panelTag", "valueCode": "heme-hgb"}]},
        ],
    });
    let supp_sct = json!({
        "resourceType": "CodeSystem",
        "url": "urn:v2:sf:supp-sct",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": SCT,
        "property": [{"code": "priorityBand", "uri": "urn:v2:prop:priorityBand", "type": "code"}],
        "concept": [
            {"code": "73211009", "property": [{"code": "priorityBand", "valueCode": "high"}]},
            {"code": "64572001", "property": [{"code": "priorityBand", "valueCode": "med"}]},
            {"code": "404684003", "property": [{"code": "priorityBand", "valueCode": "low"}]},
        ],
    });

    // 1a. SupplementPropertyFilter across =, in, not-in, regex, exists=true, exists=false
    struct SuppFilterTarget<'a> {
        name: &'a str,
        system: &'a str,
        supp: &'a Value,
        prop: &'a str,
        v_eq: &'a str,
        v_in: &'a str,
        v_re: &'a str,
        base_flt: Value,
        c_in: &'a str,
        c_out: &'a str,
        extra_res: Vec<&'a Value>,
    }
    let targets = vec![
        SuppFilterTarget {
            name: "inline",
            system: "urn:v2:sf:cs",
            supp: &supp_inline,
            prop: "catalogGroup",
            v_eq: "renal",
            v_in: "renal,cardiac",
            v_re: "ren.*|car.*",
            base_flt: json!({"property": "group", "op": "=", "value": "g1"}),
            c_in: "P1",
            c_out: "P2",
            extra_res: vec![&cs_base],
        },
        SuppFilterTarget {
            name: "gender",
            system: ADMIN_GENDER,
            supp: &supp_gender,
            prop: "cohort",
            v_eq: "binary",
            v_in: "binary,nonbinary",
            v_re: "bin.*",
            base_flt: json!({"property": "code", "op": "in", "value": "male,female,other,unknown"}),
            c_in: "male",
            c_out: "unknown",
            extra_res: vec![],
        },
        SuppFilterTarget {
            name: "loinc",
            system: LOINC,
            supp: &supp_loinc,
            prop: "panelTag",
            v_eq: "chem-glu",
            v_in: "chem-glu,chem-a1c",
            v_re: "chem-.*",
            base_flt: json!({"property": "STATUS", "op": "=", "value": "ACTIVE"}),
            c_in: "2345-7",
            c_out: "718-7",
            extra_res: vec![],
        },
        SuppFilterTarget {
            name: "sct",
            system: SCT,
            supp: &supp_sct,
            prop: "priorityBand",
            v_eq: "high",
            v_in: "high,med",
            v_re: "hi.*|me.*",
            base_flt: json!({"property": "concept", "op": "is-a", "value": "404684003"}),
            c_in: "73211009",
            c_out: "404684003",
            extra_res: vec![],
        },
    ];

    for t in targets {
        let supp_url = val_str(t.supp, "url").unwrap_or("urn:v2:sf:supp");
        let filter_specs = vec![
            (
                "eq",
                vec![json!({"property": t.prop, "op": "=", "value": t.v_eq})],
            ),
            (
                "in",
                vec![json!({"property": t.prop, "op": "in", "value": t.v_in})],
            ),
            (
                "regex",
                vec![json!({"property": t.prop, "op": "regex", "value": t.v_re})],
            ),
            (
                "exists-true",
                vec![json!({"property": t.prop, "op": "exists", "value": "true"})],
            ),
            (
                "not-in-with-base",
                vec![
                    t.base_flt.clone(),
                    json!({"property": t.prop, "op": "not-in", "value": t.v_eq}),
                ],
            ),
            (
                "exists-false-with-base",
                vec![
                    t.base_flt,
                    json!({"property": t.prop, "op": "exists", "value": "false"}),
                ],
            ),
            (
                "not-in-alone",
                vec![json!({"property": t.prop, "op": "not-in", "value": t.v_eq})],
            ),
        ];
        for (fsub, flts) in filter_specs {
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("urn:v2:sf:vs:{}:{fsub}", t.name),
                "status": "active",
                "extension": [{"url": EXT_VS_SUPP, "valueCanonical": supp_url}],
                "compose": {"include": [{"system": t.system, "filter": flts}]},
            });
            let mut tx: Vec<Value> = t
                .extra_res
                .iter()
                .map(|r| p_res("tx-resource", (*r).clone()))
                .collect();
            tx.push(p_res("tx-resource", t.supp.clone()));

            let mut exp_ps = vec![p_res("valueSet", vs.clone())];
            exp_ps.extend(tx.clone());
            exp_ps.push(p_code("property", t.prop));
            exp_ps.push(p_int("count", 5));
            cases.push(FuzzCase::post(
                next_id(),
                "supplement_filters_deep",
                format!("sf-{}-exp-{fsub}", t.name),
                rel,
                "/ValueSet/$expand",
                params(exp_ps),
            ));

            let mut vc_ps = vec![
                p_res("valueSet", vs),
                p_uri("system", t.system),
                p_code(
                    "code",
                    if fsub.contains("not-in") {
                        t.c_out
                    } else {
                        t.c_in
                    },
                ),
            ];
            vc_ps.extend(tx);
            cases.push(FuzzCase::post(
                next_id(),
                "supplement_filters_deep",
                format!("sf-{}-vc-{fsub}", t.name),
                rel,
                "/ValueSet/$validate-code",
                params(vc_ps),
            ));
        }
    }

    // 1b. codesystem-reservedCodeSpace + extension-codes supplement
    let cs_reserved = json!({
        "resourceType": "CodeSystem",
        "url": "urn:v2:sf:reserved-cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "extension": [{
            "url": EXT_RESERVED_SPACE,
            "extension": [
                {"url": "reservedCodeSpace", "valueString": "LOCAL-[0-9]{3}"},
                {"url": "default-display", "valueString": "Local reserved concept"},
            ],
        }],
        "concept": [{"code": "BASE1", "display": "Base Concept One"}],
    });
    let supp_ext_inline = json!({
        "resourceType": "CodeSystem",
        "url": "urn:v2:sf:ext-inline",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:v2:sf:reserved-cs",
        "language": "en",
        "extension": [{"url": EXT_SUPP_TYPE, "valueCode": "extension-codes"}],
        "concept": [{
            "code": "LOCAL-123",
            "display": "Custom Local 123",
            "designation": [{"language": "de", "value": "Lokal 123"}],
        }],
    });
    let supp_ext_iso = json!({
        "resourceType": "CodeSystem",
        "url": "urn:v2:sf:ext-iso3166",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": ISO3166,
        "language": "en",
        "extension": [{"url": EXT_SUPP_TYPE, "valueCode": "extension-codes"}],
        "concept": [
            {"code": "XK", "display": "Kosovo", "designation": [{"language": "de", "value": "Kosovo-DE"}]},
            {"code": "AA", "display": "User Assigned AA"},
        ],
    });
    let sct_scg_code = "64572001:{363698007=39057004}";
    let supp_ext_sct = json!({
        "resourceType": "CodeSystem",
        "url": "urn:v2:sf:ext-sct-pc",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": SCT,
        "language": "en",
        "extension": [{"url": EXT_SUPP_TYPE, "valueCode": "extension-codes"}],
        "concept": [{"code": sct_scg_code, "display": "Pulmonary valve disease (post-coordinated)"}],
    });

    // 1c. Global vs non-global lang-pack + duplicate codes in supplement
    let supp_global_lang = json!({
        "resourceType": "CodeSystem",
        "url": "urn:v2:sf:global-langpack",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:v2:sf:cs",
        "language": "es",
        "extension": [
            {"url": EXT_SUPP_TYPE, "valueCode": "lang-pack"},
            {"url": EXT_SUPP_GLOBAL, "valueBoolean": true},
        ],
        "concept": [
            {"code": "P1", "display": "Padre Uno"},
            {"code": "C1", "display": "Hijo Uno"},
        ],
    });
    let supp_nonglobal_lang = json!({
        "resourceType": "CodeSystem",
        "url": "urn:v2:sf:nonglobal-langpack",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:v2:sf:cs",
        "language": "it",
        "extension": [
            {"url": EXT_SUPP_TYPE, "valueCode": "lang-pack"},
            {"url": EXT_SUPP_GLOBAL, "valueBoolean": false},
        ],
        "concept": [{"code": "P1", "display": "Padre Uno IT"}],
    });
    let supp_dup_codes = json!({
        "resourceType": "CodeSystem",
        "url": "urn:v2:sf:dup-codes",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:v2:sf:cs",
        "concept": [
            {"code": "P1", "designation": [{"language": "fr", "value": "Pere Un A"}]},
            {"code": "P1", "designation": [{"language": "fr", "value": "Pere Un B"}]},
        ],
    });

    for rcode in ["LOCAL-123", "LOCAL-999", "LOCAL-ABC", "BASE1"] {
        cases.push(FuzzCase::post(
            next_id(),
            "supplement_filters_deep",
            format!("reserved-vc-bare-{rcode}"),
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", "urn:v2:sf:reserved-cs"),
                p_code("code", rcode),
                p_res("tx-resource", cs_reserved.clone()),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            "supplement_filters_deep",
            format!("reserved-lk-bare-{rcode}"),
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", "urn:v2:sf:reserved-cs"),
                p_code("code", rcode),
                p_res("tx-resource", cs_reserved.clone()),
            ]),
        ));
    }
    cases.push(FuzzCase::post(
        next_id(),
        "supplement_filters_deep",
        "reserved-vc-with-extsupp",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![
            p_uri("url", "urn:v2:sf:reserved-cs"),
            p_code("code", "LOCAL-123"),
            p_str("display", "Custom Local 123"),
            p_res("tx-resource", cs_reserved.clone()),
            p_res("tx-resource", supp_ext_inline.clone()),
            p_canon("useSupplement", "urn:v2:sf:ext-inline"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "supplement_filters_deep",
        "reserved-lk-with-extsupp",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_uri("system", "urn:v2:sf:reserved-cs"),
            p_code("code", "LOCAL-123"),
            p_code("displayLanguage", "de"),
            p_res("tx-resource", cs_reserved),
            p_res("tx-resource", supp_ext_inline),
            p_canon("useSupplement", "urn:v2:sf:ext-inline"),
        ]),
    ));

    for (ic, disp) in [("XK", "Kosovo"), ("AA", "User Assigned AA")] {
        cases.push(FuzzCase::post(
            next_id(),
            "supplement_filters_deep",
            format!("extcodes-iso-vc-{ic}"),
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", ISO3166),
                p_code("code", ic),
                p_str("display", disp),
                p_res("tx-resource", supp_ext_iso.clone()),
                p_canon("useSupplement", "urn:v2:sf:ext-iso3166"),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            "supplement_filters_deep",
            format!("extcodes-iso-lk-{ic}"),
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", ISO3166),
                p_code("code", ic),
                p_code("property", "*"),
                p_res("tx-resource", supp_ext_iso.clone()),
                p_canon("useSupplement", "urn:v2:sf:ext-iso3166"),
            ]),
        ));
    }
    cases.push(FuzzCase::post(
        next_id(),
        "supplement_filters_deep",
        "extcodes-sct-pc-vc",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![
            p_uri("url", SCT),
            p_code("code", sct_scg_code),
            p_str("display", "Pulmonary valve disease (post-coordinated)"),
            p_res("tx-resource", supp_ext_sct.clone()),
            p_canon("useSupplement", "urn:v2:sf:ext-sct-pc"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "supplement_filters_deep",
        "extcodes-sct-pc-lk",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_uri("system", SCT),
            p_code("code", sct_scg_code),
            p_res("tx-resource", supp_ext_sct),
            p_canon("useSupplement", "urn:v2:sf:ext-sct-pc"),
        ]),
    ));

    let vs_sf_plain = json!({"resourceType": "ValueSet", "url": "urn:v2:sf:vs-plain", "status": "active", "compose": {"include": [{"system": "urn:v2:sf:cs"}]}});
    cases.push(FuzzCase::post(
        next_id(),
        "supplement_filters_deep",
        "global-langpack-expand",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_sf_plain.clone()),
            p_res("tx-resource", cs_base.clone()),
            p_res("tx-resource", supp_global_lang.clone()),
            p_code("displayLanguage", "es"),
            p_bool("includeDesignations", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "supplement_filters_deep",
        "global-langpack-vc",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![
            p_uri("url", "urn:v2:sf:cs"),
            p_code("code", "P1"),
            p_str("display", "Padre Uno"),
            p_code("displayLanguage", "es"),
            p_res("tx-resource", cs_base.clone()),
            p_res("tx-resource", supp_global_lang),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "supplement_filters_deep",
        "nonglobal-langpack-not-applied",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_sf_plain.clone()),
            p_res("tx-resource", cs_base.clone()),
            p_res("tx-resource", supp_nonglobal_lang),
            p_code("displayLanguage", "it"),
            p_bool("includeDesignations", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "supplement_filters_deep",
        "dup-codes-lang-fallback",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_sf_plain),
            p_res("tx-resource", cs_base),
            p_res("tx-resource", supp_dup_codes),
            p_canon("useSupplement", "urn:v2:sf:dup-codes"),
            p_code("displayLanguage", "fr-CA, fr;q=0.8, en;q=0.4"),
            p_bool("includeDesignations", true),
        ]),
    ));

    // Scaled randomized supplement property filter combinations
    for i in 0..(4 * scale) {
        let (mut cs_r, meta) = synth_inline_cs(rng, &format!("v2sf-{rel}-{i}"));
        cs_r.as_object_mut()
            .unwrap()
            .insert("content".into(), json!("complete"));
        if meta.is_empty() {
            continue;
        }
        let cs_url = val_str(&cs_r, "url").unwrap_or("urn:fuzz:cs").to_string();
        const TAGS: &[&str] = &["alpha", "beta", "gamma"];
        let k = (meta.len() / 2).max(1);
        let sconcepts: Vec<Value> = rng
            .sample(&meta, k)
            .into_iter()
            .map(|m| json!({"code": m.code, "property": [{"code": "sBand", "valueCode": *pick(rng, TAGS)}]}))
            .collect();
        let supp_url = format!("urn:v2:sf:rand-supp:{rel}:{i}");
        let supp_r = json!({
            "resourceType": "CodeSystem",
            "url": supp_url,
            "version": "1.0",
            "status": "active",
            "content": "supplement",
            "supplements": cs_url,
            "property": [{"code": "sBand", "uri": "urn:v2:prop:sBand", "type": "code"}],
            "concept": sconcepts,
        });
        let op = *pick(rng, &["=", "in", "not-in", "regex", "exists"]);
        let val = match op {
            "=" => *pick(rng, TAGS),
            "in" | "not-in" => "alpha,beta",
            "regex" => "(alpha|gamma)",
            _ => *pick(rng, &["true", "false"]),
        };
        let mut flts = vec![json!({"property": "sBand", "op": op, "value": val})];
        if op == "not-in" || (op == "exists" && val == "false") {
            flts.insert(
                0,
                json!({"property": "category", "op": "in", "value": "catA,catB,catC"}),
            );
        }
        let vs_r = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:v2:sf:rand-vs:{rel}:{i}"),
            "status": "active",
            "extension": [{"url": EXT_VS_SUPP, "valueCanonical": supp_url}],
            "compose": {"include": [{"system": cs_url, "filter": flts}]},
        });
        if rng.gen_bool(50, 100) {
            cases.push(FuzzCase::post(
                next_id(),
                "supplement_filters_deep",
                format!("rand-sf-exp-{op}"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", vs_r),
                    p_res("tx-resource", cs_r),
                    p_res("tx-resource", supp_r),
                    p_int("count", 10),
                ]),
            ));
        } else {
            let code = &pick(rng, &meta).code;
            cases.push(FuzzCase::post(
                next_id(),
                "supplement_filters_deep",
                format!("rand-sf-vc-{op}"),
                rel,
                "/ValueSet/$validate-code",
                params(vec![
                    p_res("valueSet", vs_r),
                    p_uri("system", &cs_url),
                    p_code("code", code),
                    p_res("tx-resource", cs_r),
                    p_res("tx-resource", supp_r),
                ]),
            ));
        }
    }

    cases
}

// ---------------------------------------------------------------------------
// 2. profile_params_deep
// ---------------------------------------------------------------------------

pub fn gen_profile_params_deep(
    _corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("v2pr-{rel}-{seq:05}")
    };

    let cs1 = simple_cs("urn:v2:prof:cs", "1.0");
    let cs2 = simple_cs("urn:v2:prof:cs", "2.0");
    let supp1 = json!({
        "resourceType": "CodeSystem",
        "url": "urn:v2:prof:supp1",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:v2:prof:cs",
        "property": [{"code": "pTag", "uri": "urn:v2:prop:pTag", "type": "string"}],
        "concept": [{"code": "P1", "designation": [{"language": "es", "value": "Padre Uno"}],
                     "property": [{"code": "pTag", "valueString": "pt-p1"}]}],
    });
    let vs_base = json!({"resourceType": "ValueSet", "url": "urn:v2:prof:vs", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:v2:prof:cs"}]}});
    let vs_sub = json!({"resourceType": "ValueSet", "url": "urn:v2:prof:vs-sub", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:v2:prof:cs", "concept": [{"code": "P1"}, {"code": "C1"}]}]}});

    // 2a. Inline profile on $expand, $validate-code, $lookup, $compare, $subsumes
    let prof_single = params(vec![
        p_int("count", 2),
        p_bool("excludeNested", true),
        p_code("displayLanguage", "de"),
        p_code("property", "group"),
        p_canon("useSupplement", "urn:v2:prof:supp1"),
        p_uri("url", "urn:v2:ignored:inside-profile"),
        p_code("code", "IGNORED_CODE"),
    ]);
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "profile-single-expand",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_base.clone()),
            p_res("profile", prof_single),
            p_res("tx-resource", cs1.clone()),
            p_res("tx-resource", supp1.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "profile-wins-last",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_base.clone()),
            p_int("count", 10),
            p_code("property", "rank"),
            p_res(
                "profile",
                params(vec![
                    p_int("count", 2),
                    p_code("property", "group"),
                    p_bool("excludeNested", true),
                ]),
            ),
            p_res("tx-resource", cs1.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "outer-wins-last",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_base.clone()),
            p_res(
                "profile",
                params(vec![
                    p_int("count", 2),
                    p_code("property", "group"),
                    p_bool("excludeNested", true),
                ]),
            ),
            p_int("count", 4),
            p_code("property", "rank"),
            p_res("tx-resource", cs1.clone()),
        ]),
    ));

    let prof_nested = params(vec![
        p_code("property", "group"),
        p_canon("system-version", "urn:v2:prof:cs|1.0"),
        p_res(
            "profile",
            params(vec![
                p_code("property", "rank"),
                p_code("sort", "-code"),
                p_bool("excludeNested", true),
                p_int("count", 3),
            ]),
        ),
    ]);
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "profile-nested-expand",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_base.clone()),
            p_res("profile", prof_nested),
            p_res("tx-resource", cs1.clone()),
            p_res("tx-resource", cs2),
        ]),
    ));

    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "profile-validate-code",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_base.clone()),
            p_uri("system", "urn:v2:prof:cs"),
            p_code("code", "P1"),
            p_str("display", "Padre Uno"),
            p_res(
                "profile",
                params(vec![
                    p_code("displayLanguage", "es"),
                    p_canon("useSupplement", "urn:v2:prof:supp1"),
                    p_code("code", "WRONG_IGNORED"),
                ]),
            ),
            p_res("tx-resource", cs1.clone()),
            p_res("tx-resource", supp1),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "profile-lookup",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_uri("system", "urn:v2:prof:cs"),
            p_code("code", "P1"),
            p_res(
                "profile",
                params(vec![
                    p_code("displayLanguage", "de"),
                    p_code("property", "group"),
                ]),
            ),
            p_res("tx-resource", cs1.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "profile-compare",
        rel,
        "/ValueSet/$compare",
        params(vec![
            p_res("thisValueSet", vs_base.clone()),
            p_res("otherValueSet", vs_sub),
            p_res("profile", params(vec![p_bool("diagnostics", true)])),
            p_res("tx-resource", cs1.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "profile-subsumes",
        rel,
        "/CodeSystem/$subsumes",
        params(vec![
            p_uri("system", "urn:v2:prof:cs"),
            p_code("codeA", "P1"),
            p_code("codeB", "G1"),
            p_res(
                "profile",
                params(vec![p_canon("system-version", "urn:v2:prof:cs|1.0")]),
            ),
            p_res("tx-resource", cs1.clone()),
        ]),
    ));

    // All 3 profile error paths
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "profile-err-resource",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_res(
                "profile",
                json!({"resourceType": "ExpansionProfile", "status": "active"}),
            ),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "profile-err-value",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_uri("profile", "urn:v2:profile:canonical-ref"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "profile-err-type",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_coding("profile", json!({"system": ADMIN_GENDER, "code": "male"})),
        ]),
    ));

    // 2b. valueset-expansion-parameter (HL7 SD & tools URLs)
    for (ext_label, ext_url) in [("hl7", EXT_EXP_PARAM_HL7), ("tools", EXT_EXP_PARAM_TOOLS)] {
        let vs_ep = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:v2:prof:vs-ep-{ext_label}"),
            "status": "active",
            "compose": {
                "extension": [
                    {"url": ext_url, "extension": [{"url": "name", "valueCode": "displayLanguage"}, {"url": "value", "valueCode": "de"}]},
                    {"url": ext_url, "extension": [{"url": "name", "valueCode": "property"}, {"url": "value", "valueCode": "group"}]},
                    {"url": ext_url, "extension": [{"url": "name", "valueCode": "excludeNested"}, {"url": "value", "valueBoolean": true}]},
                ],
                "include": [{"system": "urn:v2:prof:cs"}],
            },
        });
        cases.push(FuzzCase::post(
            next_id(),
            "profile_params_deep",
            format!("vsep-{ext_label}-default"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_ep.clone()),
                p_res("tx-resource", cs1.clone()),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            "profile_params_deep",
            format!("vsep-{ext_label}-override"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_ep),
                p_code("displayLanguage", "fr"),
                p_code("property", "rank"),
                p_res("tx-resource", cs1.clone()),
            ]),
        ));
    }

    // 2c. R6 compose.property & R5 extension-ValueSet.compose.property + extension-filter.op
    let vs_cprop_r6 = json!({"resourceType": "ValueSet", "url": "urn:v2:prof:cprop-r6", "status": "active",
        "compose": {"property": ["group", "rank"], "include": [{"system": "urn:v2:prof:cs"}]}});
    let vs_cprop_ext = json!({"resourceType": "ValueSet", "url": "urn:v2:prof:cprop-ext", "status": "active",
        "compose": {"extension": [{"url": EXT_COMPOSE_PROP_R5, "valueCode": "rank"}], "include": [{"system": "urn:v2:prof:cs"}]}});
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "compose-property-r6",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_cprop_r6),
            p_bool("excludeNested", true),
            p_res("tx-resource", cs1.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "compose-property-ext",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_cprop_ext),
            p_bool("excludeNested", true),
            p_res("tx-resource", cs1.clone()),
        ]),
    ));

    for ext_op in ["child-of", "descendent-leaf"] {
        let vs_ext_op = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:v2:prof:extop-{ext_op}"),
            "implicitRules": IMPLICIT_OMITTED_OP,
            "status": "active",
            "compose": {"include": [{
                "system": "urn:v2:prof:cs",
                "filter": [{
                    "property": "concept",
                    "_op": {"extension": [{"url": EXT_FILTER_OP_R5, "valueCode": ext_op}]},
                    "value": "P1",
                }],
            }]},
        });
        cases.push(FuzzCase::post(
            next_id(),
            "profile_params_deep",
            format!("ext-filter-op-{ext_op}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_ext_op),
                p_res("tx-resource", cs1.clone()),
            ]),
        ));
    }

    // 2d. sort=design/-design, includeDefinition on implicit VS, lockedDate refusal, rich concept exts + paging
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "sort-design-flat",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_base.clone()),
            p_code("sort", "design"),
            p_bool("excludeNested", true),
            p_res("tx-resource", cs1.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "sort-neg-design-flat",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_base.clone()),
            p_code("sort", "-design"),
            p_bool("excludeNested", true),
            p_res("tx-resource", cs1.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "sort-design-nested",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_base.clone()),
            p_code("sort", "design"),
            p_bool("excludeNested", false),
            p_res("tx-resource", cs1.clone()),
        ]),
    ));

    for (imp_label, imp_url) in [
        ("sct-isa", format!("{SCT}?fhir_vs=isa/73211009")),
        ("loinc-ll", "http://loinc.org/vs/LL360-9".to_string()),
        (
            "ucum-common",
            "http://hl7.org/fhir/ValueSet/ucum-common".to_string(),
        ),
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "profile_params_deep",
            format!("incdef-implicit-{imp_label}"),
            rel,
            qs(
                "/ValueSet/$expand",
                [
                    ("url", imp_url.as_str()),
                    ("includeDefinition", "true"),
                    ("count", "5"),
                ],
            ),
        ));
    }

    let vs_locked = json!({"resourceType": "ValueSet", "url": "urn:v2:prof:locked", "status": "active",
        "compose": {"lockedDate": "2024-06-01", "include": [{"system": "urn:v2:prof:cs"}]}});
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "lockedDate-expand-refusal",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_locked.clone()),
            p_res("tx-resource", cs1.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "profile_params_deep",
        "lockedDate-vc-refusal",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_locked),
            p_uri("system", "urn:v2:prof:cs"),
            p_code("code", "P1"),
            p_res("tx-resource", cs1.clone()),
        ]),
    ));

    let vs_rich_exts = json!({
        "resourceType": "ValueSet", "url": "urn:v2:prof:rich-exts", "status": "active",
        "compose": {"include": [{
            "system": "urn:v2:prof:cs",
            "concept": [
                {"code": "P2", "extension": [
                    {"url": "http://hl7.org/fhir/StructureDefinition/valueset-conceptOrder", "valueInteger": 3},
                    {"url": "http://hl7.org/fhir/StructureDefinition/itemWeight", "valueDecimal": 5.5},
                    {"url": "http://hl7.org/fhir/StructureDefinition/valueset-label", "valueString": "LBL-P2"},
                    {"url": "http://hl7.org/fhir/StructureDefinition/rendering-style", "valueString": "font-weight:bold"},
                ]},
                {"code": "C1", "extension": [
                    {"url": "http://hl7.org/fhir/StructureDefinition/valueset-conceptOrder", "valueInteger": 1},
                    {"url": "http://hl7.org/fhir/StructureDefinition/valueset-deprecated", "valueBoolean": true},
                ]},
                {"code": "P1", "extension": [
                    {"url": "http://hl7.org/fhir/StructureDefinition/valueset-conceptOrder", "valueInteger": 2},
                    {"url": "http://hl7.org/fhir/StructureDefinition/itemWeight", "valueDecimal": 1.25},
                ]},
                {"code": "C2", "extension": [
                    {"url": "http://hl7.org/fhir/StructureDefinition/valueset-conceptOrder", "valueInteger": 4},
                ]},
            ],
        }]},
    });
    for ex_nested in [false, true] {
        cases.push(FuzzCase::post(
            next_id(),
            "profile_params_deep",
            format!("exts-paged-nest-{}", usize::from(ex_nested)),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_rich_exts.clone()),
                p_bool("excludeNested", ex_nested),
                p_int("offset", 1),
                p_int("count", 2),
                p_code("property", "*"),
                p_res("tx-resource", cs1.clone()),
            ]),
        ));
    }

    // Scaled randomized profile combos
    for _ in 0..(4 * scale) {
        let inner_ps = vec![
            p_int("count", *pick(rng, &[1i64, 2, 5])),
            p_bool("excludeNested", rng.gen_bool(1, 2)),
            p_code(
                "sort",
                *pick(rng, &["code", "-code", "design", "-design", "display"]),
            ),
            p_code("property", *pick(rng, &["group", "rank", "*"])),
        ];
        let mut outer_ps = vec![
            p_res("valueSet", vs_base.clone()),
            p_res("tx-resource", cs1.clone()),
        ];
        if rng.gen_bool(50, 100) {
            outer_ps.push(p_int("count", *pick(rng, &[2i64, 4])));
            outer_ps.push(p_res("profile", params(inner_ps)));
        } else {
            outer_ps.push(p_res("profile", params(inner_ps)));
            outer_ps.push(p_int("count", *pick(rng, &[2i64, 4])));
        }
        if rng.gen_bool(40, 100) {
            outer_ps.push(p_code("displayLanguage", *pick(rng, &["de", "fr", "en"])));
        }
        cases.push(FuzzCase::post(
            next_id(),
            "profile_params_deep",
            "rand-profile-combo",
            rel,
            "/ValueSet/$expand",
            params(outer_ps),
        ));
    }

    cases
}

// ---------------------------------------------------------------------------
// 3. translate_r5_and_codings_deep
// ---------------------------------------------------------------------------

pub fn gen_translate_r5_and_codings_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("v2tr-{rel}-{seq:05}")
    };

    let src_sys = "urn:v2:tr:src";
    let tgt_sys = "urn:v2:tr:tgt";
    let cs_s = simple_cs(src_sys, "1.0");
    let cs_t = simple_cs(tgt_sys, "1.0");
    let vs_src_sub = json!({"resourceType": "ValueSet", "id": "vs-src-sub", "url": "urn:v2:tr:vs-src-sub", "status": "active",
        "compose": {"include": [{"system": src_sys, "concept": [{"code": "P1"}, {"code": "C1"}]}]}});
    let vs_tgt_sub = json!({"resourceType": "ValueSet", "id": "vs-tgt-sub", "url": "urn:v2:tr:vs-tgt-sub", "status": "active",
        "compose": {"include": [{"system": tgt_sys, "concept": [{"code": "P2"}, {"code": "C2"}]}]}});
    let vs_unmapped_sub = json!({"resourceType": "ValueSet", "id": "vs-unmap-sub", "url": "urn:v2:tr:vs-unmap-sub", "status": "active",
        "compose": {"include": [{"system": tgt_sys, "concept": [{"code": "G1"}]}]}});

    let is_r4 = rel == "r4";
    let eq_k = if is_r4 { "equivalence" } else { "relationship" };
    let eq_deny = if is_r4 { "disjoint" } else { "not-related-to" };
    let om_key = if is_r4 { "url" } else { "otherMap" };

    let cm_v1 = json!({
        "resourceType": "ConceptMap", "url": "urn:v2:tr:cm", "version": "1.0", "status": "active",
        "group": [{
            "source": src_sys, "target": tgt_sys,
            "element": [
                {"code": "P1", "target": [{"code": "P2", eq_k: "equivalent"}]},
                {"code": "C1", "target": [{"code": "C2", eq_k: "equivalent"}]},
            ],
            "unmapped": {"mode": "fixed", "valueSet": "urn:v2:tr:vs-unmap-sub"},
        }],
    });
    let cm_v2 = json!({
        "resourceType": "ConceptMap", "url": "urn:v2:tr:cm", "version": "2.0", "status": "active",
        "group": [{
            "source": src_sys, "target": tgt_sys,
            "element": [{"code": "P1", "target": [{"code": "C2", eq_k: "equivalent"}]}],
        }],
    });

    let with_base_tx = |mut ps: Vec<Value>| -> Value {
        ps.push(p_res("tx-resource", cm_v1.clone()));
        ps.push(p_res("tx-resource", cm_v2.clone()));
        ps.push(p_res("tx-resource", cs_s.clone()));
        ps.push(p_res("tx-resource", cs_t.clone()));
        ps.push(p_res("tx-resource", vs_src_sub.clone()));
        ps.push(p_res("tx-resource", vs_tgt_sub.clone()));
        ps.push(p_res("tx-resource", vs_unmapped_sub.clone()));
        params(ps)
    };

    // 3a. R5 + R4 source* and target* parameter styles
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "src-code-sys-ver",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm"),
            p_str("conceptMapVersion", "1.0"),
            p_code("sourceCode", "P1"),
            p_uri("sourceSystem", src_sys),
            p_str("sourceVersion", "1.0"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "src-coding",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm"),
            p_coding(
                "sourceCoding",
                json!({"system": src_sys, "version": "1.0", "code": "P1"}),
            ),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "src-cc",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm"),
            p_cc(
                "sourceCodeableConcept",
                json!({"coding": [{"system": src_sys, "code": "C1"}]}),
            ),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "tgt-code-reverse",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm"),
            p_code("targetCode", "P2"),
            p_uri("targetSystem", tgt_sys),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "tgt-coding-reverse",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm"),
            p_coding("targetCoding", json!({"system": tgt_sys, "code": "C2"})),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "tgt-cc-reverse",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm"),
            p_cc(
                "targetCodeableConcept",
                json!({"coding": [{"system": tgt_sys, "code": "P2"}]}),
            ),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "reverse-true-src",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm"),
            p_uri("system", tgt_sys),
            p_code("code", "P2"),
            p_bool("reverse", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "reverse-true-plus-targetCode",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm"),
            p_code("targetCode", "P2"),
            p_uri("targetSystem", tgt_sys),
            p_bool("reverse", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "inline-cm-param",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_res("conceptMap", cm_v1.clone()),
            p_uri("sourceSystem", src_sys),
            p_code("sourceCode", "P1"),
            p_res("tx-resource", cs_s.clone()),
            p_res("tx-resource", cs_t.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "url-ver-match",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm|1.0"),
            p_str("conceptMapVersion", "1.0"),
            p_uri("sourceSystem", src_sys),
            p_code("sourceCode", "P1"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "url-ver-conflict",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm|1.0"),
            p_str("conceptMapVersion", "2.0"),
            p_uri("sourceSystem", src_sys),
            p_code("sourceCode", "P1"),
        ]),
    ));

    let cm_vs_elems = json!({
        "resourceType": "ConceptMap", "url": "urn:v2:tr:cm-vs", "version": "1.0", "status": "active",
        "group": [{
            "source": src_sys, "target": tgt_sys,
            "element": [{"valueSet": "urn:v2:tr:vs-src-sub", "target": [{"valueSet": "urn:v2:tr:vs-tgt-sub", eq_k: "equivalent"}]}],
            "unmapped": {"mode": "fixed", "valueSet": "urn:v2:tr:vs-unmap-sub"},
        }],
    });
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "elem-tgt-vs-match",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm-vs"),
            p_uri("sourceSystem", src_sys),
            p_code("sourceCode", "P1"),
            p_res("tx-resource", cm_vs_elems.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "elem-unmapped-vs",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm-vs"),
            p_uri("sourceSystem", src_sys),
            p_code("sourceCode", "P2"),
            p_res("tx-resource", cm_vs_elems.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "elem-tgt-vs-reverse",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm-vs"),
            p_uri("targetSystem", tgt_sys),
            p_code("targetCode", "P2"),
            p_res("tx-resource", cm_vs_elems),
        ]),
    ));

    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "src-scope-reject",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm"),
            p_uri("sourceSystem", src_sys),
            p_code("sourceCode", "P2"),
            p_uri("sourceScope", "urn:v2:tr:vs-src-sub"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "tgt-scope-drop",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm"),
            p_uri("sourceSystem", src_sys),
            p_code("sourceCode", "P1"),
            p_uri("targetScope", "urn:v2:tr:vs-unmap-sub"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "src-scope-unknown-404",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm"),
            p_uri("sourceSystem", src_sys),
            p_code("sourceCode", "P1"),
            p_uri("sourceScope", "urn:v2:tr:no-such-scope"),
        ]),
    ));

    let cm_modext = json!({
        "resourceType": "ConceptMap", "url": "urn:v2:tr:cm-mod", "version": "1.0", "status": "active",
        "modifierExtension": [{"url": "urn:v2:mod:cm", "valueBoolean": true}],
        "group": [{"source": src_sys, "target": tgt_sys, "element": [{"code": "P1", "target": [{"code": "P2", eq_k: "equivalent"}]}]}],
    });
    cases.push(FuzzCase::post(
        next_id(),
        "translate_r5_and_codings_deep",
        "cm-modifier-ext-refusal",
        rel,
        "/ConceptMap/$translate",
        with_base_tx(vec![
            p_uri("url", "urn:v2:tr:cm-mod"),
            p_uri("sourceSystem", src_sys),
            p_code("sourceCode", "P1"),
            p_res("tx-resource", cm_modext),
        ]),
    ));

    if !is_r4 {
        let cm_dep_typed = json!({
            "resourceType": "ConceptMap", "url": "urn:v2:tr:cm-dep5", "version": "1.0", "status": "active",
            "additionalAttribute": [
                {"code": "ctxCoding", "uri": "urn:v2:attr:ctxCoding", "type": "Coding"},
                {"code": "isUrgent", "uri": "urn:v2:attr:isUrgent", "type": "boolean"},
                {"code": "noteStr", "uri": "urn:v2:attr:noteStr", "type": "string"},
            ],
            "group": [{
                "source": src_sys, "target": tgt_sys,
                "element": [{
                    "code": "P1",
                    "target": [{
                        "code": "P2", "relationship": "equivalent",
                        "dependsOn": [
                            {"attribute": "ctxCoding", "valueCoding": {"system": ADMIN_GENDER, "code": "male"}},
                            {"attribute": "isUrgent", "valueBoolean": true},
                            {"attribute": "noteStr", "valueString": "stat"},
                        ],
                        "product": [
                            {"attribute": "noteStr", "valueString": "prod-stat"},
                            {"attribute": "isUrgent", "valueBoolean": true},
                        ],
                    }],
                }],
            }],
        });
        cases.push(FuzzCase::post(
            next_id(),
            "translate_r5_and_codings_deep",
            "r5-dependsOn-typed-fwd",
            rel,
            "/ConceptMap/$translate",
            params(vec![
                p_uri("url", "urn:v2:tr:cm-dep5"),
                p_uri("sourceSystem", src_sys),
                p_code("sourceCode", "P1"),
                json!({"name": "dependency", "part": [{"name": "attribute", "valueUri": "urn:v2:attr:ctxCoding"}, {"name": "value", "valueCoding": {"system": ADMIN_GENDER, "code": "male"}}]}),
                json!({"name": "dependency", "part": [{"name": "attribute", "valueUri": "urn:v2:attr:isUrgent"}, {"name": "value", "valueBoolean": true}]}),
                json!({"name": "dependency", "part": [{"name": "attribute", "valueUri": "urn:v2:attr:noteStr"}, {"name": "value", "valueString": "stat"}]}),
                p_res("tx-resource", cm_dep_typed.clone()),
                p_res("tx-resource", cs_s.clone()),
                p_res("tx-resource", cs_t.clone()),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            "translate_r5_and_codings_deep",
            "r5-dependsOn-typed-rev",
            rel,
            "/ConceptMap/$translate",
            params(vec![
                p_uri("url", "urn:v2:tr:cm-dep5"),
                p_uri("targetSystem", tgt_sys),
                p_code("targetCode", "P2"),
                p_res("tx-resource", cm_dep_typed),
                p_res("tx-resource", cs_s.clone()),
                p_res("tx-resource", cs_t.clone()),
            ]),
        ));
    } else {
        let cm_dep4 = json!({
            "resourceType": "ConceptMap", "url": "urn:v2:tr:cm-dep4", "version": "1.0", "status": "active",
            "group": [{
                "source": src_sys, "target": tgt_sys,
                "element": [{
                    "code": "P1",
                    "target": [{
                        "code": "P2", "equivalence": "equivalent",
                        "dependsOn": [{"property": "urn:v2:attr:ctxCoding", "system": ADMIN_GENDER, "value": "male"}],
                        "product": [{"property": "urn:v2:attr:prod", "system": ADMIN_GENDER, "value": "female"}],
                    }],
                }],
            }],
        });
        cases.push(FuzzCase::post(
            next_id(),
            "translate_r5_and_codings_deep",
            "r4-dependsOn-product-rev",
            rel,
            "/ConceptMap/$translate",
            params(vec![
                p_uri("url", "urn:v2:tr:cm-dep4"),
                p_uri("system", tgt_sys),
                p_code("code", "P2"),
                p_bool("reverse", true),
                p_res("tx-resource", cm_dep4),
                p_res("tx-resource", cs_s.clone()),
                p_res("tx-resource", cs_t.clone()),
            ]),
        ));
    }

    // Real /ConceptMap/{id}/$translate from sampled packages
    if let Some(pkg) = corpus.packages.get(rel) {
        for cm_info in pkg.concept_maps.iter().take(2) {
            let pairs = pkg_cm_triples(cm_info, "pairs");
            if let (Some(cm_id), Some((psrc, pcode, _))) = (val_str(cm_info, "id"), pairs.first()) {
                cases.push(FuzzCase::get(
                    next_id(),
                    "translate_r5_and_codings_deep",
                    "pkg-inst-cm-translate",
                    rel,
                    qs(
                        &format!("/ConceptMap/{cm_id}/$translate"),
                        [("system", psrc.as_str()), ("code", pcode.as_str())],
                    ),
                ));
            }
        }
    }

    // OMOP implicit ConceptMaps
    let omop_ed = first_edition(corpus, OMOP);
    let pick_omop_code = |sys_key: &str, fallback: &str, take_omop: bool| -> String {
        omop_ed
            .and_then(|e| e.omop_mapped.get(sys_key))
            .and_then(|v| v.first())
            .map(|(oc, tc)| if take_omop { oc.clone() } else { tc.clone() })
            .unwrap_or_else(|| fallback.to_string())
    };
    for (suffix, osys, ocode) in [
        ("from-snomed", SCT, pick_omop_code(SCT, "73211009", false)),
        ("from-loinc", LOINC, pick_omop_code(LOINC, "2345-7", false)),
        ("from-rxnorm", RXNORM, pick_omop_code(RXNORM, "161", false)),
        ("to-icd10cm", OMOP, pick_omop_code(ICD10CM, "201826", true)),
        (
            "from-icd10cm",
            ICD10CM,
            pick_omop_code(ICD10CM, "E11.9", false),
        ),
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "translate_r5_and_codings_deep",
            format!("omop-{suffix}"),
            rel,
            qs(
                "/ConceptMap/$translate",
                [
                    ("url", format!("{OMOP}/ConceptMap/{suffix}")),
                    ("system", osys.to_string()),
                    ("code", ocode),
                ],
            ),
        ));
    }

    // 3b. CodingsChecker ($validate-code multi-coding CodeableConcept)
    let vs_both = json!({
        "resourceType": "ValueSet", "url": "urn:v2:cc:vs-both", "status": "active",
        "compose": {"include": [{"system": src_sys}, {"system": tgt_sys}]},
    });
    let elem_nomap = if is_r4 {
        json!({"code": "P2", "target": [{"equivalence": "unmatched"}]})
    } else {
        json!({"code": "P2", "noMap": true})
    };
    let cm_chk_1 = json!({
        "resourceType": "ConceptMap", "url": "urn:v2:cc:cm1", "version": "1.0", "status": "active",
        "group": [{
            "source": src_sys, "target": tgt_sys,
            "element": [
                {"code": "P1", "target": [{"code": "P2", eq_k: "equivalent"}, {"code": "C2", eq_k: eq_deny}]},
                {"code": "C1", "target": [{"code": "C2", eq_k: eq_deny}]},
                elem_nomap,
            ],
            "unmapped": {"mode": "other-map", om_key: "urn:v2:cc:cm-chain"},
        }],
    });
    let cm_chk_2 = json!({
        "resourceType": "ConceptMap", "url": "urn:v2:cc:cm2", "version": "1.0", "status": "active",
        "group": [{
            "source": src_sys, "target": tgt_sys,
            "element": [
                {"code": "C1", "target": [{"code": "C2", eq_k: eq_deny}]},
                {"code": "P1", "target": [{"code": "P2", eq_k: "equivalent"}]},
            ],
        }],
    });
    let cm_chk_chain = json!({
        "resourceType": "ConceptMap", "url": "urn:v2:cc:cm-chain", "version": "1.0", "status": "active",
        "group": [{
            "source": src_sys, "target": tgt_sys,
            "element": [{"code": "G1", "target": [{"code": "C2", eq_k: eq_deny}]}],
        }],
    });

    for (sub, codings) in [
        (
            "cc-denied-plural",
            json!([{"system": src_sys, "code": "C1"}, {"system": tgt_sys, "code": "C2"}]),
        ),
        (
            "cc-nomap",
            json!([{"system": src_sys, "code": "P2"}, {"system": tgt_sys, "code": "P1"}]),
        ),
        (
            "cc-other-hint",
            json!([{"system": src_sys, "code": "P1"}, {"system": tgt_sys, "code": "G1"}]),
        ),
        (
            "cc-confirmed-and-denied",
            json!([{"system": src_sys, "code": "P1"}, {"system": tgt_sys, "code": "P2"}, {"system": tgt_sys, "code": "C2"}]),
        ),
        (
            "cc-othermap-chain-denied",
            json!([{"system": src_sys, "code": "G1"}, {"system": tgt_sys, "code": "C2"}]),
        ),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            "translate_r5_and_codings_deep",
            sub,
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", vs_both.clone()),
                p_cc("codeableConcept", json!({"coding": codings})),
                p_res("tx-resource", cs_s.clone()),
                p_res("tx-resource", cs_t.clone()),
                p_res("tx-resource", cm_chk_1.clone()),
                p_res("tx-resource", cm_chk_2.clone()),
                p_res("tx-resource", cm_chk_chain.clone()),
            ]),
        ));
    }

    let vs_loinc_sct = json!({
        "resourceType": "ValueSet", "url": "urn:v2:cc:vs-ls", "status": "active",
        "compose": {"include": [
            {"system": LOINC, "concept": [{"code": "LA6576-8"}]},
            {"system": SCT, "concept": [{"code": "73211009"}, {"code": "10828004"}]},
        ]},
    });
    cases.push(FuzzCase::post(next_id(), "translate_r5_and_codings_deep", "cc-implicit-loinc-sct", rel, "/ValueSet/$validate-code", params(vec![p_res("valueSet", vs_loinc_sct), p_cc("codeableConcept", json!({"coding": [{"system": LOINC, "code": "LA6576-8"}, {"system": SCT, "code": "73211009"}]}))])));

    let vs_omop_sct = json!({
        "resourceType": "ValueSet", "url": "urn:v2:cc:vs-os", "status": "active",
        "compose": {"include": [
            {"system": OMOP, "concept": [{"code": "201826"}]},
            {"system": SCT, "concept": [{"code": "44054006"}, {"code": "73211009"}]},
        ]},
    });
    cases.push(FuzzCase::post(next_id(), "translate_r5_and_codings_deep", "cc-implicit-omop-sct", rel, "/ValueSet/$validate-code", params(vec![p_res("valueSet", vs_omop_sct), p_cc("codeableConcept", json!({"coding": [{"system": OMOP, "code": "201826"}, {"system": SCT, "code": "73211009"}]}))])));

    // Scaled randomized CodingsChecker + R5 $translate cases
    let eq_choices: &[&str] = if is_r4 {
        &["equivalent", "disjoint", "unmatched", "wider"]
    } else {
        &["equivalent", "not-related-to", "related-to"]
    };
    const CODES: &[&str] = &["P1", "C1", "C2", "G1", "P2"];
    for i in 0..(5 * scale) {
        let c_src = *pick(rng, CODES);
        let c_tgt1 = *pick(rng, CODES);
        let c_tgt2 = *pick(rng, CODES);
        let cm_url = format!("urn:v2:cc:rand:{rel}:{i}");
        let cm_r = json!({
            "resourceType": "ConceptMap", "url": cm_url, "version": "1.0", "status": "active",
            "group": [{
                "source": src_sys, "target": tgt_sys,
                "element": [{"code": c_src, "target": [{"code": c_tgt1, eq_k: *pick(rng, eq_choices)}]}],
            }],
        });
        if rng.gen_bool(50, 100) {
            let vs_b = json!({"resourceType": "ValueSet", "url": format!("urn:v2:cc:randvs:{rel}:{i}"), "status": "active",
                "compose": {"include": [{"system": src_sys}, {"system": tgt_sys}]}});
            cases.push(FuzzCase::post(next_id(), "translate_r5_and_codings_deep", "rand-codings-checker", rel, "/ValueSet/$validate-code", params(vec![p_res("valueSet", vs_b), p_cc("codeableConcept", json!({"coding": [{"system": src_sys, "code": c_src}, {"system": tgt_sys, "code": c_tgt2}]})), p_res("tx-resource", cs_s.clone()), p_res("tx-resource", cs_t.clone()), p_res("tx-resource", cm_r)])));
        } else {
            let mut ps = if rng.gen_bool(50, 100) {
                vec![
                    p_uri("url", &cm_url),
                    p_code("targetCode", c_tgt1),
                    p_uri("targetSystem", tgt_sys),
                ]
            } else {
                vec![
                    p_uri("url", &cm_url),
                    p_code("sourceCode", c_src),
                    p_uri("sourceSystem", src_sys),
                ]
            };
            ps.push(p_res("tx-resource", cs_s.clone()));
            ps.push(p_res("tx-resource", cs_t.clone()));
            ps.push(p_res("tx-resource", cm_r));
            cases.push(FuzzCase::post(
                next_id(),
                "translate_r5_and_codings_deep",
                "rand-translate-dir",
                rel,
                "/ConceptMap/$translate",
                params(ps),
            ));
        }
    }

    cases
}

// ---------------------------------------------------------------------------
// 4. editions_v2_deep
// ---------------------------------------------------------------------------

pub fn gen_editions_v2_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("v2ed-{rel}-{seq:05}")
    };

    let sct_eds = corpus.by_system.get(SCT);
    let sct_ed = sct_eds.and_then(|v| v.first());
    let loinc_ed = first_edition(corpus, LOINC);
    let rx_ed = first_edition(corpus, RXNORM);
    let ndc_ed = first_edition(corpus, NDC);
    let unii_ed = first_edition(corpus, UNII);
    let omop_ed = first_edition(corpus, OMOP);

    let refset_id = sct_ed
        .and_then(|e| e.refsets.first())
        .map(String::as_str)
        .unwrap_or("447562003");
    let sct_us_ver = "http://snomed.info/sct/731000124108/version/20250901";
    let sct_test_ver = sct_eds
        .and_then(|v| {
            v.iter()
                .filter_map(|e| e.version.as_deref())
                .find(|ver| ver.contains("20250909"))
        })
        .unwrap_or("http://snomed.info/sct/900000000000207008/version/20250909");

    // 4a. SNOMED implicit VSs, filters, {{ D moduleId / effectiveTime }}, module CM, US & Test pinning
    for (sub, vs_url) in [
        ("sct-imp-refsets", format!("{SCT}?fhir_vs=refset")),
        (
            "sct-imp-refset-id",
            format!("{SCT}?fhir_vs=refset/{refset_id}"),
        ),
        (
            "sct-imp-us-edition",
            format!("{SCT}/731000124108?fhir_vs=isa/73211009"),
        ),
        (
            "sct-imp-us-versioned",
            format!("{sct_us_ver}?fhir_vs=isa/73211009"),
        ),
        (
            "sct-imp-xsct",
            "http://snomed.info/xsct/900000000000207008?fhir_vs=isa/73211009".to_string(),
        ),
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "editions_v2_deep",
            sub,
            rel,
            qs(
                "/ValueSet/$expand",
                [
                    ("url", vs_url.as_str()),
                    ("count", "5"),
                    ("includeDefinition", "true"),
                ],
            ),
        ));
    }

    // Explicit SNOMED {{ D moduleId }} & {{ D effectiveTime }} probes
    for (sub, ecl) in [
        (
            "sct-ecl-d-moduleId",
            "<<404684003 {{ D moduleId = 900000000000207008 }}",
        ),
        (
            "sct-ecl-d-effectiveTime-ge",
            "<<404684003 {{ D effectiveTime >= \"20200101\" }}",
        ),
        (
            "sct-ecl-d-effectiveTime-eq-lang",
            "<<404684003 {{ D effectiveTime = \"20200101\", language = en }}",
        ),
        (
            "sct-ecl-d-moduleId-and-active",
            "<<73211009 {{ D moduleId = 900000000000207008, active = true }}",
        ),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            "editions_v2_deep",
            sub,
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", json!({"resourceType": "ValueSet", "url": format!("urn:v2:ed:{rel}:{sub}"), "status": "active", "compose": {"include": [{"system": SCT, "filter": [{"property": "constraint", "op": "=", "value": ecl}]}]}})),
                p_int("count", 5),
            ]),
        ));
    }

    let mapped_prop = format!("mapped:{refset_id}");
    for (sub, flt, extra) in [
        (
            "sct-flt-mapped-exists-true",
            json!({"property": mapped_prop, "op": "exists", "value": "true"}),
            vec![],
        ),
        (
            "sct-flt-mapped-exists-false",
            json!({"property": format!("mapped:{refset_id}"), "op": "exists", "value": "false"}),
            vec![],
        ),
        (
            "sct-flt-numeric-attr",
            json!({"property": "363698007", "op": "=", "value": "39057004"}),
            vec![],
        ),
        (
            "sct-flt-concept-in",
            json!({"property": "concept", "op": "in", "value": "73211009,64572001,404684003"}),
            vec![],
        ),
        (
            "sct-flt-disp-regex-de",
            json!({"property": "display", "op": "regex", "value": ".*Diabetes.*"}),
            vec![p_code("displayLanguage", "de")],
        ),
    ] {
        let mut ps = vec![
            p_res(
                "valueSet",
                json!({"resourceType": "ValueSet", "url": format!("urn:v2:ed:{rel}:{sub}"), "status": "active", "compose": {"include": [{"system": SCT, "filter": [flt]}]}}),
            ),
            p_int("count", 5),
        ];
        ps.extend(extra);
        cases.push(FuzzCase::post(
            next_id(),
            "editions_v2_deep",
            sub,
            rel,
            "/ValueSet/$expand",
            params(ps),
        ));
    }

    cases.push(FuzzCase::get(
        next_id(),
        "editions_v2_deep",
        "sct-module-cm",
        rel,
        qs(
            "/ConceptMap/$translate",
            [
                ("url", format!("{SCT}?fhir_cm=900000000000526001")),
                ("system", SCT.to_string()),
                ("code", "73211009".to_string()),
            ],
        ),
    ));
    for (tag, ver_uri) in [("us", sct_us_ver), ("test", sct_test_ver)] {
        cases.push(FuzzCase::get(
            next_id(),
            "editions_v2_deep",
            format!("sct-pin-{tag}-lk"),
            rel,
            qs(
                "/CodeSystem/$lookup",
                [("system", SCT), ("version", ver_uri), ("code", "73211009")],
            ),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            "editions_v2_deep",
            format!("sct-pin-{tag}-vc"),
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", SCT),
                p_code("code", "73211009"),
                p_canon("system-version", format!("{SCT}|{ver_uri}")),
            ]),
        ));
    }

    // 4b. LOINC exists, refset, ancestor in, answers-for in, LP/LA, 2.82 vs 2.83, explicit 84087-6 property=*
    let ll_pool: Vec<&str> = loinc_ed
        .filter(|e| !e.answer_lists.is_empty())
        .map(|e| e.answer_lists.iter().take(2).map(String::as_str).collect())
        .unwrap_or_else(|| vec!["LL360-9", "LL361-7"]);
    let lp_codes: Vec<&str> = loinc_ed
        .filter(|e| !e.loinc_parts.is_empty())
        .map(|e| e.loinc_parts.iter().take(2).map(String::as_str).collect())
        .unwrap_or_else(|| vec!["LP7790-1", "LP14559-6"]);
    let la_codes: Vec<&str> = loinc_ed
        .filter(|e| !e.loinc_answers.is_empty())
        .map(|e| e.loinc_answers.iter().take(2).map(String::as_str).collect())
        .unwrap_or_else(|| vec!["LA6576-8", "LA6577-6"]);

    // Explicit LOINC 2.82 84087-6 property=* (both $lookup and $expand)
    cases.push(FuzzCase::get(
        next_id(),
        "editions_v2_deep",
        "loinc-282-84087-6-lk-star",
        rel,
        qs(
            "/CodeSystem/$lookup",
            [
                ("system", LOINC),
                ("version", "2.82"),
                ("code", "84087-6"),
                ("property", "*"),
            ],
        ),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "editions_v2_deep",
        "loinc-282-84087-6-exp-star",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", json!({"resourceType": "ValueSet", "url": format!("urn:v2:ed:{rel}:84087-6"), "status": "active", "compose": {"include": [{"system": LOINC, "version": "2.82", "concept": [{"code": "84087-6"}]}]}})),
            p_code("property", "*"),
        ]),
    ));

    for (sub, flt) in [
        (
            "loinc-exists-class-true",
            json!({"property": "CLASS", "op": "exists", "value": "true"}),
        ),
        (
            "loinc-exists-method-false",
            json!({"property": "METHOD_TYP", "op": "exists", "value": "false"}),
        ),
        (
            "loinc-exists-parent-true",
            json!({"property": "parent", "op": "exists", "value": "true"}),
        ),
        (
            "loinc-exists-ancestor-false",
            json!({"property": "ancestor", "op": "exists", "value": "false"}),
        ),
        (
            "loinc-refset-eq",
            json!({"property": "refset", "op": "=", "value": "LG51018-6"}),
        ),
        (
            "loinc-ancestor-in",
            json!({"property": "ancestor", "op": "in", "value": lp_codes.join(",")}),
        ),
        (
            "loinc-answers-for-in",
            json!({"property": "answers-for", "op": "in", "value": ll_pool.join(",")}),
        ),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            "editions_v2_deep",
            sub,
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", json!({"resourceType": "ValueSet", "url": format!("urn:v2:ed:{rel}:{sub}"), "status": "active", "compose": {"include": [{"system": LOINC, "filter": [flt]}]}})),
                p_int("count", 5),
            ]),
        ));
    }
    for lc in [lp_codes[0], la_codes[0]] {
        let pref: String = lc.chars().take(2).collect();
        cases.push(FuzzCase::get(
            next_id(),
            "editions_v2_deep",
            format!("loinc-lpla-lk-{pref}"),
            rel,
            qs(
                "/CodeSystem/$lookup",
                [("system", LOINC), ("code", lc), ("property", "*")],
            ),
        ));
        cases.push(FuzzCase::get(
            next_id(),
            "editions_v2_deep",
            format!("loinc-lpla-vc-{pref}"),
            rel,
            qs("/CodeSystem/$validate-code", [("url", LOINC), ("code", lc)]),
        ));
    }
    cases.push(FuzzCase::get(
        next_id(),
        "editions_v2_deep",
        "loinc-incdef-ll",
        rel,
        qs(
            "/ValueSet/$expand",
            [
                ("url", format!("http://loinc.org/vs/{}", ll_pool[0])),
                ("includeDefinition", "true".to_string()),
                ("count", "5".to_string()),
            ],
        ),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "editions_v2_deep",
        "loinc-incdef-lp",
        rel,
        qs(
            "/ValueSet/$expand",
            [
                ("url", format!("http://loinc.org/vs/{}", lp_codes[0])),
                ("includeDefinition", "true".to_string()),
                ("count", "5".to_string()),
            ],
        ),
    ));

    for (rule, ver) in [
        ("system-version", "2.82"),
        ("force-system-version", "2.82"),
        ("check-system-version", "2.82"),
        ("check-system-version", "2.83"),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            "editions_v2_deep",
            format!("loinc-pin-{rule}-{ver}"),
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", LOINC),
                p_code("code", "2345-7"),
                p_canon(rule, format!("{LOINC}|{ver}")),
            ]),
        ));
    }

    // 4c. RxNorm: explicit has_ingredient = AUI:1485218 + live sampled AUI: filters + CUI in + SAB + inactive
    let rx_c0 = rx_ed
        .and_then(|e| e.active_codes.first())
        .map(|(c, _)| c.as_str())
        .unwrap_or("161");
    let rx_c1 = rx_ed
        .and_then(|e| e.active_codes.get(1))
        .map(|(c, _)| c.as_str())
        .unwrap_or("1191");
    cases.push(FuzzCase::post(
        next_id(),
        "editions_v2_deep",
        "rx-aui-1485218",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", json!({"resourceType": "ValueSet", "url": format!("urn:v2:ed:{rel}:rx-aui-1485218"), "status": "active", "compose": {"include": [{"system": RXNORM, "filter": [{"property": "has_ingredient", "op": "=", "value": "AUI:1485218"}]}]}})),
            p_int("count", 5),
        ]),
    ));
    if let Some(ed) = rx_ed {
        for (i, (aui, _cui)) in ed.rxnorm_auis.iter().take(3).enumerate() {
            cases.push(FuzzCase::post(
                next_id(),
                "editions_v2_deep",
                format!("rx-aui-sampled-{i}"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", json!({"resourceType": "ValueSet", "url": format!("urn:v2:ed:{rel}:rx-aui-s-{i}"), "status": "active", "compose": {"include": [{"system": RXNORM, "filter": [{"property": "has_ingredient", "op": "=", "value": format!("AUI:{aui}")}]}]}})),
                    p_int("count", 5),
                ]),
            ));
        }
    }
    for (sub, flt) in [
        (
            "rx-aui-filter",
            json!({"property": "has_ingredient", "op": "=", "value": format!("AUI:{rx_c0}")}),
        ),
        (
            "rx-rel-in",
            json!({"property": "has_ingredient", "op": "in", "value": format!("CUI:{rx_c0},CUI:{rx_c1}")}),
        ),
        (
            "rx-sab-eq",
            json!({"property": "SAB", "op": "=", "value": "RXNORM"}),
        ),
        (
            "rx-sab-in",
            json!({"property": "SAB", "op": "in", "value": "RXNORM,MTHSPL"}),
        ),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            "editions_v2_deep",
            sub,
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", json!({"resourceType": "ValueSet", "url": format!("urn:v2:ed:{rel}:{sub}"), "status": "active", "compose": {"include": [{"system": RXNORM, "filter": [flt]}]}})),
                p_int("count", 5),
            ]),
        ));
    }
    if let Some((rx_inact, _)) = rx_ed.and_then(|e| e.inactive_codes.first()) {
        cases.push(FuzzCase::get(
            next_id(),
            "editions_v2_deep",
            "rx-inact-lookup",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [
                    ("system", RXNORM),
                    ("code", rx_inact.as_str()),
                    ("property", "*"),
                ],
            ),
        ));
    }

    // NDC, ICD-11, OMOP, UNII edge cases
    let ndc_act = ndc_ed
        .and_then(|e| e.active_codes.first())
        .map(|(c, _)| c.as_str())
        .unwrap_or("0069-3150-83");
    let ndc_inact = ndc_ed
        .and_then(|e| e.inactive_codes.first())
        .map(|(c, _)| c.as_str())
        .unwrap_or(ndc_act);
    cases.push(FuzzCase::post(next_id(), "editions_v2_deep", "ndc-category-in", rel, "/ValueSet/$expand", params(vec![p_res("valueSet", json!({"resourceType": "ValueSet", "url": "urn:v2:ed:ndc-cat", "status": "active", "compose": {"include": [{"system": NDC, "filter": [{"property": "category", "op": "in", "value": "NDA,ANDA"}]}]}})), p_int("count", 5)])));
    cases.push(FuzzCase::post(next_id(), "editions_v2_deep", "ndc-inactive-true-flt", rel, "/ValueSet/$expand", params(vec![p_res("valueSet", json!({"resourceType": "ValueSet", "url": "urn:v2:ed:ndc-inact", "status": "active", "compose": {"include": [{"system": NDC, "filter": [{"property": "inactive", "op": "=", "value": "true"}]}]}})), p_int("count", 5)])));
    for (nc_sub, nc_code) in [
        ("ndc-act", ndc_act),
        ("ndc-inact", ndc_inact),
        ("ndc-11digit", "00069315083"),
        ("ndc-10digit", "0069-3150-83"),
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "editions_v2_deep",
            format!("{nc_sub}-vc"),
            rel,
            qs(
                "/CodeSystem/$validate-code",
                [("url", NDC), ("code", nc_code)],
            ),
        ));
        cases.push(FuzzCase::get(
            next_id(),
            "editions_v2_deep",
            format!("{nc_sub}-lk"),
            rel,
            qs(
                "/CodeSystem/$lookup",
                [("system", NDC), ("code", nc_code), ("property", "*")],
            ),
        ));
    }
    cases.push(FuzzCase::get(
        next_id(),
        "editions_v2_deep",
        "icd11-mms-edge-lk",
        rel,
        qs(
            "/CodeSystem/$lookup",
            [
                ("system", ICD11_MMS),
                ("code", "1A00&XN8P1"),
                ("property", "*"),
            ],
        ),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "editions_v2_deep",
        "icd11-fnd-edge-lk",
        rel,
        qs(
            "/CodeSystem/$lookup",
            [
                ("system", ICD11_FND),
                ("code", "257068234"),
                ("property", "*"),
            ],
        ),
    ));
    if let Some((oc, _)) = omop_ed.and_then(|e| e.active_codes.first()) {
        cases.push(FuzzCase::get(
            next_id(),
            "editions_v2_deep",
            "omop-edge-lk",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [("system", OMOP), ("code", oc.as_str()), ("property", "*")],
            ),
        ));
    }
    if let Some((uc, _)) = unii_ed.and_then(|e| e.active_codes.first()) {
        cases.push(FuzzCase::get(
            next_id(),
            "editions_v2_deep",
            "unii-edge-lk",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [("system", UNII), ("code", uc.as_str()), ("property", "*")],
            ),
        ));
    }

    // 4d. $lookup & $subsumes edge cases
    let cs_ls = simple_cs("urn:v2:ls:cs", "1.0");
    let cs_ls2 = simple_cs("urn:v2:ls:cs", "2.0");
    let supp_gender = json!({
        "resourceType": "CodeSystem", "url": "urn:v2:ls:supp-gender", "version": "1.0",
        "status": "active", "content": "supplement", "supplements": ADMIN_GENDER,
        "property": [{"code": "lsNote", "uri": "urn:v2:prop:lsNote", "type": "string"}],
        "concept": [{"code": "male", "designation": [{"language": "de", "value": "Maennlich-LS"}],
                     "property": [{"code": "lsNote", "valueString": "hello"}]}],
    });
    cases.push(FuzzCase::post(
        next_id(),
        "editions_v2_deep",
        "lk-coding-ver-mismatch",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_coding(
                "coding",
                json!({"system": "urn:v2:ls:cs", "version": "1.0", "code": "P1"}),
            ),
            p_str("version", "2.0"),
            p_res("tx-resource", cs_ls.clone()),
            p_res("tx-resource", cs_ls2.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "editions_v2_deep",
        "lk-lang-fallback-warn",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_uri("system", "urn:v2:ls:cs"),
            p_code("code", "P1"),
            p_code("displayLanguage", "ja"),
            p_res("tx-resource", cs_ls.clone()),
        ]),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "editions_v2_deep",
        "lk-case-insensitive-props",
        rel,
        qs(
            "/CodeSystem/$lookup",
            [
                ("system", LOINC),
                ("code", "2345-7"),
                ("property", "status"),
                ("property", "CLASSTYPE"),
                ("property", "Scale_Typ"),
            ],
        ),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "editions_v2_deep",
        "lk-inst-with-supp",
        rel,
        "/CodeSystem/administrative-gender/$lookup",
        params(vec![
            p_code("code", "male"),
            p_code("displayLanguage", "de"),
            p_code("property", "*"),
            p_res("tx-resource", supp_gender.clone()),
            p_canon("useSupplement", "urn:v2:ls:supp-gender"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "editions_v2_deep",
        "sub-coding-ver-mismatch",
        rel,
        "/CodeSystem/$subsumes",
        params(vec![
            p_coding(
                "codingA",
                json!({"system": "urn:v2:ls:cs", "version": "1.0", "code": "P1"}),
            ),
            p_coding(
                "codingB",
                json!({"system": "urn:v2:ls:cs", "version": "2.0", "code": "C1"}),
            ),
            p_res("tx-resource", cs_ls.clone()),
            p_res("tx-resource", cs_ls2),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "editions_v2_deep",
        "sub-inst-post-txres",
        rel,
        "/CodeSystem/cs/$subsumes",
        params(vec![
            p_code("codeA", "P1"),
            p_code("codeB", "G1"),
            p_res("tx-resource", cs_ls.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "editions_v2_deep",
        "sub-inst-gender-supp",
        rel,
        "/CodeSystem/administrative-gender/$subsumes",
        params(vec![
            p_code("codeA", "male"),
            p_code("codeB", "female"),
            p_res("tx-resource", supp_gender),
            p_canon("useSupplement", "urn:v2:ls:supp-gender"),
        ]),
    ));

    let mut hop_pairs: Vec<(String, String, String)> = Vec::new();
    for ed in corpus.editions.values() {
        for (anc, desc) in ed.multi_hop_pairs.iter().take(2) {
            hop_pairs.push((ed.system.clone(), anc.clone(), desc.clone()));
        }
    }
    if hop_pairs.is_empty() {
        hop_pairs = vec![
            (SCT.into(), "404684003".into(), "44054006".into()),
            (SCT.into(), "64572001".into(), "44054006".into()),
            (LOINC.into(), "LP7790-1".into(), "2345-7".into()),
        ];
    }
    for (hsys, anc, desc) in hop_pairs.iter().take(4) {
        cases.push(FuzzCase::get(
            next_id(),
            "editions_v2_deep",
            "sub-multihop-fwd",
            rel,
            qs(
                "/CodeSystem/$subsumes",
                [
                    ("system", hsys.as_str()),
                    ("codeA", anc.as_str()),
                    ("codeB", desc.as_str()),
                ],
            ),
        ));
        cases.push(FuzzCase::get(
            next_id(),
            "editions_v2_deep",
            "sub-multihop-rev",
            rel,
            qs(
                "/CodeSystem/$subsumes",
                [
                    ("system", hsys.as_str()),
                    ("codeA", desc.as_str()),
                    ("codeB", anc.as_str()),
                ],
            ),
        ));
    }

    // Scaled randomized edition v2 cases
    for _ in 0..(5 * scale) {
        match *pick(
            rng,
            &["sct_pin", "loinc_pin", "rx_flt", "ndc_code", "multihop"],
        ) {
            "sct_pin" if sct_ed.is_some_and(|e| !e.active_codes.is_empty()) => {
                let sc = &pick(rng, &sct_ed.unwrap().active_codes).0;
                let ver = *pick(rng, &[sct_us_ver, sct_test_ver]);
                let dl = *pick(rng, &["en", "en-US", "en-GB", "ja"]);
                cases.push(FuzzCase::get(
                    next_id(),
                    "editions_v2_deep",
                    "rand-sct-pin",
                    rel,
                    qs(
                        "/CodeSystem/$lookup",
                        [
                            ("system", SCT),
                            ("version", ver),
                            ("code", sc.as_str()),
                            ("displayLanguage", dl),
                        ],
                    ),
                ));
            }
            "loinc_pin" if loinc_ed.is_some_and(|e| !e.active_codes.is_empty()) => {
                let lc = &pick(rng, &loinc_ed.unwrap().active_codes).0;
                let rule = *pick(rng, &["system-version", "force-system-version"]);
                let ver = *pick(rng, &["2.82", "2.83"]);
                cases.push(FuzzCase::post(
                    next_id(),
                    "editions_v2_deep",
                    "rand-loinc-pin",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", LOINC),
                        p_code("code", lc),
                        p_canon(rule, format!("{LOINC}|{ver}")),
                    ]),
                ));
            }
            "rx_flt" if rx_ed.is_some_and(|e| !e.active_codes.is_empty()) => {
                let rc = &pick(rng, &rx_ed.unwrap().active_codes).0;
                let prop = *pick(rng, &["TTY", "tty", "SAB", "*"]);
                cases.push(FuzzCase::get(
                    next_id(),
                    "editions_v2_deep",
                    "rand-rx-lk",
                    rel,
                    qs(
                        "/CodeSystem/$lookup",
                        [
                            ("system", RXNORM),
                            ("code", rc.as_str()),
                            ("property", prop),
                        ],
                    ),
                ));
            }
            "ndc_code" if ndc_ed.is_some_and(|e| !e.active_codes.is_empty()) => {
                let nc = &pick(rng, &ndc_ed.unwrap().active_codes).0;
                cases.push(FuzzCase::get(
                    next_id(),
                    "editions_v2_deep",
                    "rand-ndc-vc",
                    rel,
                    qs(
                        "/CodeSystem/$validate-code",
                        [("url", NDC), ("code", nc.as_str())],
                    ),
                ));
            }
            _ => {
                let ca = *pick(rng, &["P1", "C1", "G1", "P2"]);
                let cb = *pick(rng, &["P1", "C1", "G1", "P2"]);
                cases.push(FuzzCase::post(
                    next_id(),
                    "editions_v2_deep",
                    "rand-multihop-cs",
                    rel,
                    "/CodeSystem/$subsumes",
                    params(vec![
                        p_uri("system", "urn:v2:ls:cs"),
                        p_code("codeA", ca),
                        p_code("codeB", cb),
                        p_res("tx-resource", cs_ls.clone()),
                    ]),
                ));
            }
        }
    }

    cases
}

// ---------------------------------------------------------------------------
// 5. mutation_http_deep
// ---------------------------------------------------------------------------

fn nested_concepts(depth: usize) -> Value {
    let mut node = json!({"code": format!("N{depth}"), "display": format!("Level {depth}")});
    for lv in (1..depth).rev() {
        node =
            json!({"code": format!("N{lv}"), "display": format!("Level {lv}"), "concept": [node]});
    }
    json!([node])
}

fn nested_contains(depth: usize) -> Value {
    let mut node = json!({"system": "urn:v2:nest:sys", "code": format!("E{depth}"), "display": format!("Exp {depth}")});
    for lv in (1..depth).rev() {
        node = json!({"system": "urn:v2:nest:sys", "code": format!("E{lv}"), "display": format!("Exp {lv}"), "contains": [node]});
    }
    json!([node])
}

fn mutate_parameters(rng: &mut Rng, base: &Value) -> (Value, &'static str) {
    let mut doc = base.clone();
    let mut_kind = *pick(
        rng,
        &[
            "delete_required",
            "cross_type",
            "null_val",
            "empty_list_obj",
            "extreme_int",
            "drop_rt",
            "dup_param",
        ],
    );
    match mut_kind {
        "delete_required" => {
            if let Some(entries) = doc.get_mut("parameter").and_then(Value::as_array_mut)
                && !entries.is_empty()
            {
                let idx = rng.gen_range(entries.len());
                if rng.gen_bool(50, 100) {
                    entries.remove(idx);
                } else if let Some(obj) = entries[idx].as_object_mut() {
                    obj.remove("name");
                }
            }
        }
        "cross_type" => {
            if let Some(entries) = doc.get_mut("parameter").and_then(Value::as_array_mut)
                && !entries.is_empty()
            {
                let idx = rng.gen_range(entries.len());
                if let Some(obj) = entries[idx].as_object_mut() {
                    let old_k = obj.keys().find(|k| k.starts_with("value")).cloned();
                    if let Some(k) = old_k {
                        let old_v = obj.remove(&k).unwrap_or(Value::Null);
                        let new_k = *pick(
                            rng,
                            &[
                                "valueString",
                                "valueCode",
                                "valueUri",
                                "valueCanonical",
                                "valueBoolean",
                                "valueInteger",
                            ],
                        );
                        let new_v = match new_k {
                            "valueBoolean" => match rng.gen_range(3) {
                                0 => json!(true),
                                1 => json!(false),
                                _ => json!("true"),
                            },
                            "valueInteger" => match rng.gen_range(4) {
                                0 => json!(1),
                                1 => json!(-1),
                                2 => json!(2_147_483_647i64),
                                _ => json!("5"),
                            },
                            _ => json!(old_v.to_string()),
                        };
                        obj.insert(new_k.to_string(), new_v);
                    }
                }
            }
        }
        "null_val" => {
            if let Some(entries) = doc.get_mut("parameter").and_then(Value::as_array_mut)
                && !entries.is_empty()
            {
                let idx = rng.gen_range(entries.len());
                if let Some(obj) = entries[idx].as_object_mut() {
                    let keys: Vec<String> = obj
                        .keys()
                        .filter(|k| k.starts_with("value") || k.as_str() == "resource")
                        .cloned()
                        .collect();
                    for k in keys {
                        obj.insert(k, Value::Null);
                    }
                }
            }
        }
        "empty_list_obj" => {
            if let Some(entries) = doc.get_mut("parameter").and_then(Value::as_array_mut)
                && !entries.is_empty()
            {
                let idx = rng.gen_range(entries.len());
                if let Some(obj) = entries[idx].as_object_mut() {
                    obj.insert(
                        "valueString".into(),
                        if rng.gen_bool(50, 100) {
                            json!([])
                        } else {
                            json!({})
                        },
                    );
                }
            }
        }
        "extreme_int" => {
            if let Some(entries) = doc.get_mut("parameter").and_then(Value::as_array_mut) {
                let name = *pick(rng, &["count", "offset"]);
                let val = *pick(
                    rng,
                    &[2_147_483_647i64, 2_147_483_648, -1, 9_999_999_999_999_999],
                );
                entries.push(json!({"name": name, "valueInteger": val}));
            }
        }
        "drop_rt" => {
            if let Some(obj) = doc.as_object_mut() {
                obj.remove("resourceType");
            }
        }
        _ => {
            if let Some(entries) = doc.get_mut("parameter").and_then(Value::as_array_mut)
                && !entries.is_empty()
            {
                let dup = entries[0].clone();
                entries.push(dup);
            }
        }
    }
    (doc, mut_kind)
}

pub fn gen_mutation_http_deep(
    _corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("v2mut-{rel}-{seq:05}")
    };

    let valid_seeds = vec![
        (
            "expand",
            "/ValueSet/$expand",
            params(vec![p_uri("url", ADMIN_GENDER_VS), p_int("count", 5)]),
        ),
        (
            "vc-vs",
            "/ValueSet/$validate-code",
            params(vec![
                p_uri("url", ADMIN_GENDER_VS),
                p_uri("system", ADMIN_GENDER),
                p_code("code", "male"),
            ]),
        ),
        (
            "lookup",
            "/CodeSystem/$lookup",
            params(vec![p_uri("system", ADMIN_GENDER), p_code("code", "male")]),
        ),
        (
            "translate",
            "/ConceptMap/$translate",
            params(vec![
                p_uri("system", ADMIN_GENDER),
                p_code("code", "male"),
                p_uri("targetSystem", "urn:v2:mut:tgt"),
            ]),
        ),
    ];

    // 5a. Seeded payload mutations (scaled)
    for _ in 0..(6 * scale) {
        let (sname, spath, sbody) = pick(rng, &valid_seeds);
        let (mut_body, mut_kind) = mutate_parameters(rng, sbody);
        cases.push(FuzzCase::post(
            next_id(),
            "mutation_http_deep",
            format!("mut-{sname}-{mut_kind}"),
            rel,
            *spath,
            mut_body,
        ));
    }

    // Duplicate query parameters
    cases.push(FuzzCase::get(
        next_id(),
        "mutation_http_deep",
        "dup-qp-url",
        rel,
        qs(
            "/ValueSet/$expand",
            [("url", ADMIN_GENDER_VS), ("url", "urn:v2:other")],
        ),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "mutation_http_deep",
        "dup-qp-prop",
        rel,
        qs(
            "/ValueSet/$expand",
            [
                ("url", ADMIN_GENDER_VS),
                ("property", "status"),
                ("property", "status"),
            ],
        ),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "mutation_http_deep",
        "dup-qp-count-bool",
        rel,
        qs(
            "/ValueSet/$expand",
            [
                ("url", ADMIN_GENDER_VS),
                ("count", "1"),
                ("count", "3"),
                ("activeOnly", "true"),
                ("activeOnly", "false"),
            ],
        ),
    ));

    // Duplicate JSON keys: nested, >64KB, unrouted + malformed JSON
    cases.push(
        case_raw(
            next_id(),
            "mutation_http_deep",
            "dup-json-nested",
            rel,
            "POST",
            "/ValueSet/$validate-code",
            "{\"resourceType\":\"Parameters\",\"parameter\":[{\"name\":\"url\",\"valueUri\":\"http://hl7.org/fhir/ValueSet/administrative-gender\"},{\"name\":\"coding\",\"valueCoding\":{\"system\":\"http://hl7.org/fhir/administrative-gender\",\"code\":\"male\",\"code\":\"female\"}}]}",
        )
        .with_header("Content-Type", "application/fhir+json"),
    );
    let big_pad = "x".repeat(70_000);
    let dup_large = format!(
        "{{\"resourceType\":\"Parameters\",\"parameter\":[{{\"name\":\"url\",\"valueUri\":\"http://hl7.org/fhir/ValueSet/administrative-gender\"}},{{\"name\":\"filter\",\"valueString\":\"{big_pad}\",\"valueString\":\"male\"}}]}}"
    );
    cases.push(
        case_raw(
            next_id(),
            "mutation_http_deep",
            "dup-json-gt64kb",
            rel,
            "POST",
            "/ValueSet/$expand",
            dup_large,
        )
        .with_header("Content-Type", "application/fhir+json"),
    );
    cases.push(
        case_raw(
            next_id(),
            "mutation_http_deep",
            "dup-json-unrouted",
            rel,
            "POST",
            "/NoSuchResource/$expand",
            "{\"resourceType\":\"Parameters\",\"id\":\"a\",\"id\":\"b\"}",
        )
        .with_header("Content-Type", "application/fhir+json"),
    );
    cases.push(
        case_raw(
            next_id(),
            "mutation_http_deep",
            "malformed-json-truncated",
            rel,
            "POST",
            "/ValueSet/$expand",
            "{\"resourceType\":\"Parameters\",\"parameter\":[",
        )
        .with_header("Content-Type", "application/fhir+json"),
    );

    // 5b. Deep nesting (100 boundary & 101 refusal)
    for depth in [100usize, 101] {
        let cs_nest = json!({
            "resourceType": "CodeSystem",
            "url": format!("urn:v2:nest:cs-{depth}"),
            "version": "1.0",
            "status": "active",
            "content": "complete",
            "concept": nested_concepts(depth),
        });
        let vs_nest_cs = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:v2:nest:vs-cs-{depth}"),
            "status": "active",
            "compose": {"include": [{"system": format!("urn:v2:nest:cs-{depth}")}]},
        });
        cases.push(FuzzCase::post(
            next_id(),
            "mutation_http_deep",
            format!("nest-cs-depth-{depth}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_nest_cs),
                p_res("tx-resource", cs_nest),
                p_int("count", 5),
            ]),
        ));

        let vs_nest_exp = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:v2:nest:vs-exp-{depth}"),
            "status": "active",
            "expansion": {"timestamp": "2026-01-01T00:00:00Z", "contains": nested_contains(depth)},
        });
        cases.push(FuzzCase::post(
            next_id(),
            "mutation_http_deep",
            format!("nest-vsexp-depth-{depth}"),
            rel,
            "/ValueSet/$expand",
            params(vec![p_res("valueSet", vs_nest_exp), p_int("count", 5)]),
        ));
    }

    // Special chars & Unicode/UTF-16 astral codes + NUL
    let special_codes = [
        "a b",
        " male ",
        "a/b:c|d?e#f",
        "a\"b",
        "pct%20code",
        "emoji-\u{1f600}",
        "dna-\u{1f9ec}-1",
    ];
    let uni_concepts: Vec<Value> = special_codes
        .iter()
        .enumerate()
        .map(|(i, c)| json!({"code": c, "display": format!("Disp {i} \u{1f9ec}")}))
        .collect();
    let cs_uni = json!({
        "resourceType": "CodeSystem", "url": "urn:v2:uni:cs", "version": "1.0",
        "status": "active", "content": "complete", "caseSensitive": true, "concept": uni_concepts,
    });
    let vs_uni = json!({"resourceType": "ValueSet", "url": "urn:v2:uni:vs", "status": "active", "compose": {"include": [{"system": "urn:v2:uni:cs"}]}});
    cases.push(FuzzCase::post(
        next_id(),
        "mutation_http_deep",
        "unicode-special-expand",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_uni),
            p_res("tx-resource", cs_uni.clone()),
        ]),
    ));
    for (idx, sc) in special_codes.iter().enumerate() {
        cases.push(FuzzCase::post(
            next_id(),
            "mutation_http_deep",
            format!("unicode-special-vc-{idx}"),
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", "urn:v2:uni:cs"),
                p_code("code", sc),
                p_res("tx-resource", cs_uni.clone()),
            ]),
        ));
    }
    cases.push(FuzzCase::post(
        next_id(),
        "mutation_http_deep",
        "unicode-nul-code",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![
            p_uri("url", "urn:v2:uni:cs"),
            p_code("code", "bad\u{0000}code"),
            p_res("tx-resource", cs_uni),
        ]),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "mutation_http_deep",
        "unicode-astral-get",
        rel,
        qs(
            "/CodeSystem/$validate-code",
            [("url", ADMIN_GENDER), ("code", "\u{1f600}")],
        ),
    ));

    // 5c. Circular references
    let vs_self = json!({"resourceType": "ValueSet", "url": "urn:v2:cyc:self", "status": "active", "compose": {"include": [{"valueSet": ["urn:v2:cyc:self"]}]}});
    cases.push(FuzzCase::post(
        next_id(),
        "mutation_http_deep",
        "cycle-vs-self",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_self.clone()),
            p_res("tx-resource", vs_self),
        ]),
    ));

    let vs_c1 = json!({"resourceType": "ValueSet", "url": "urn:v2:cyc:a", "status": "active", "compose": {"include": [{"valueSet": ["urn:v2:cyc:b"]}]}});
    let vs_c2 = json!({"resourceType": "ValueSet", "url": "urn:v2:cyc:b", "status": "active", "compose": {"include": [{"valueSet": ["urn:v2:cyc:c"]}]}});
    let vs_c3 = json!({"resourceType": "ValueSet", "url": "urn:v2:cyc:c", "status": "active", "compose": {"include": [{"valueSet": ["urn:v2:cyc:a"]}]}});
    cases.push(FuzzCase::post(
        next_id(),
        "mutation_http_deep",
        "cycle-vs-3hop",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_c1.clone()),
            p_res("tx-resource", vs_c1),
            p_res("tx-resource", vs_c2),
            p_res("tx-resource", vs_c3),
        ]),
    ));

    let vs_ex_a = json!({"resourceType": "ValueSet", "url": "urn:v2:cyc:exa", "status": "active", "compose": {"include": [{"system": ADMIN_GENDER}], "exclude": [{"valueSet": ["urn:v2:cyc:exb"]}]}});
    let vs_ex_b = json!({"resourceType": "ValueSet", "url": "urn:v2:cyc:exb", "status": "active", "compose": {"include": [{"valueSet": ["urn:v2:cyc:exa"]}]}});
    cases.push(FuzzCase::post(
        next_id(),
        "mutation_http_deep",
        "cycle-vs-exclude",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_ex_a.clone()),
            p_res("tx-resource", vs_ex_a),
            p_res("tx-resource", vs_ex_b),
        ]),
    ));

    let vs_ct_cyc = json!({
        "resourceType": "ValueSet", "url": "urn:v2:cyc:contained", "status": "active",
        "contained": [
            {"resourceType": "ValueSet", "id": "cc1", "url": "urn:v2:cyc:cc1", "status": "active", "compose": {"include": [{"valueSet": ["#cc2"]}]}},
            {"resourceType": "ValueSet", "id": "cc2", "url": "urn:v2:cyc:cc2", "status": "active", "compose": {"include": [{"valueSet": ["#cc1"]}]}},
        ],
        "compose": {"include": [{"valueSet": ["#cc1"]}]},
    });
    cases.push(FuzzCase::post(
        next_id(),
        "mutation_http_deep",
        "cycle-vs-contained",
        rel,
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_ct_cyc)]),
    ));

    let supp_c1 = json!({"resourceType": "CodeSystem", "url": "urn:v2:cyc:s1", "version": "1.0", "status": "active", "content": "supplement", "supplements": "urn:v2:cyc:s2", "concept": [{"code": "X"}]});
    let supp_c2 = json!({"resourceType": "CodeSystem", "url": "urn:v2:cyc:s2", "version": "1.0", "status": "active", "content": "supplement", "supplements": "urn:v2:cyc:s1", "concept": [{"code": "X"}]});
    cases.push(FuzzCase::post(
        next_id(),
        "mutation_http_deep",
        "cycle-cs-supplements",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![
            p_uri("url", "urn:v2:cyc:s1"),
            p_code("code", "X"),
            p_res("tx-resource", supp_c1),
            p_res("tx-resource", supp_c2),
            p_canon("useSupplement", "urn:v2:cyc:s2"),
        ]),
    ));

    let cs_dag_cyc = json!({
        "resourceType": "CodeSystem", "url": "urn:v2:cyc:dag", "version": "1.0", "status": "active",
        "content": "complete", "hierarchyMeaning": "is-a",
        "property": [{"code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code"}],
        "concept": [
            {"code": "D1", "display": "Node 1", "property": [{"code": "parent", "valueCode": "D2"}]},
            {"code": "D2", "display": "Node 2", "property": [{"code": "parent", "valueCode": "D1"}]},
        ],
    });
    cases.push(FuzzCase::post(next_id(), "mutation_http_deep", "cycle-cs-parent-dag-expand", rel, "/ValueSet/$expand", params(vec![p_res("valueSet", json!({"resourceType": "ValueSet", "url": "urn:v2:cyc:dag-vs", "status": "active", "compose": {"include": [{"system": "urn:v2:cyc:dag", "filter": [{"property": "concept", "op": "is-a", "value": "D1"}]}]}})), p_res("tx-resource", cs_dag_cyc.clone())])));
    cases.push(FuzzCase::post(
        next_id(),
        "mutation_http_deep",
        "cycle-cs-parent-dag-subsumes",
        rel,
        "/CodeSystem/$subsumes",
        params(vec![
            p_uri("system", "urn:v2:cyc:dag"),
            p_code("codeA", "D1"),
            p_code("codeB", "D2"),
            p_res("tx-resource", cs_dag_cyc),
        ]),
    ));

    let om_key = if rel == "r4" { "url" } else { "otherMap" };
    let cm_self = json!({
        "resourceType": "ConceptMap", "url": "urn:v2:cyc:cm-self", "version": "1.0", "status": "active",
        "group": [{"source": ADMIN_GENDER, "target": ADMIN_GENDER, "element": [], "unmapped": {"mode": "other-map", om_key: "urn:v2:cyc:cm-self"}}],
    });
    cases.push(FuzzCase::post(
        next_id(),
        "mutation_http_deep",
        "cycle-cm-self-loop",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", "urn:v2:cyc:cm-self"),
            p_uri("system", ADMIN_GENDER),
            p_code("code", "male"),
            p_res("tx-resource", cm_self),
        ]),
    ));

    // 5d. HTTP content negotiation, weird Accept, empty body, wrong Content-Type, OPTIONS, HEAD, PUT, DELETE, unknown paths
    for (alabel, ahdr) in [
        ("accept-json", "application/json"),
        ("accept-json-fhir", "application/json+fhir"),
        ("accept-fhir-v4", "application/fhir+json; fhirVersion=4.0"),
        ("accept-fhir-v5", "application/fhir+json; fhirVersion=5.0"),
        ("accept-star", "*/*"),
        (
            "accept-weird-xml",
            "application/fhir+xml;q=0.9, text/html;q=0.1",
        ),
    ] {
        cases.push(
            FuzzCase::get(
                next_id(),
                "mutation_http_deep",
                alabel,
                rel,
                qs(
                    "/ValueSet/$expand",
                    [("url", ADMIN_GENDER_VS), ("count", "3")],
                ),
            )
            .with_header("Accept", ahdr),
        );
    }
    cases.push(FuzzCase::get(
        next_id(),
        "mutation_http_deep",
        "format-underscore-json",
        rel,
        qs(
            "/ValueSet/$expand",
            [("url", ADMIN_GENDER_VS), ("_format", "json")],
        ),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "mutation_http_deep",
        "format-plain-json",
        rel,
        qs(
            "/ValueSet/$expand",
            [("url", ADMIN_GENDER_VS), ("format", "json")],
        ),
    ));
    cases.push(case_method(
        next_id(),
        "mutation_http_deep",
        "post-no-body-no-ct",
        rel,
        "POST",
        "/ValueSet/$expand",
    ));
    cases.push(
        case_raw(
            next_id(),
            "mutation_http_deep",
            "post-text-plain-415",
            rel,
            "POST",
            "/ValueSet/$expand",
            "not json at all",
        )
        .with_header("Content-Type", "text/plain"),
    );
    cases.push(
        case_raw(
            next_id(),
            "mutation_http_deep",
            "post-empty-json-body",
            rel,
            "POST",
            "/ValueSet/$expand",
            "",
        )
        .with_header("Content-Type", "application/fhir+json"),
    );
    cases.push(
        case_raw(
            next_id(),
            "mutation_http_deep",
            "form-urlenc-expand",
            rel,
            "POST",
            "/ValueSet/$expand",
            "url=http%3A%2F%2Fhl7.org%2Ffhir%2FValueSet%2Fadministrative-gender&count=3",
        )
        .with_header("Content-Type", "application/x-www-form-urlencoded"),
    );
    cases.push(
        case_raw(
            next_id(),
            "mutation_http_deep",
            "form-urlenc-lookup",
            rel,
            "POST",
            "/CodeSystem/$lookup",
            "system=http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender&code=male",
        )
        .with_header("Content-Type", "application/x-www-form-urlencoded"),
    );
    cases.push(
        case_method(
            next_id(),
            "mutation_http_deep",
            "options-cors-preflight",
            rel,
            "OPTIONS",
            "/ValueSet/$expand",
        )
        .with_header("Origin", "http://example.org")
        .with_header("Access-Control-Request-Method", "POST"),
    );
    cases.push(case_method(
        next_id(),
        "mutation_http_deep",
        "head-metadata",
        rel,
        "HEAD",
        "/metadata",
    ));
    cases.push(case_method(
        next_id(),
        "mutation_http_deep",
        "put-405",
        rel,
        "PUT",
        "/ValueSet/administrative-gender",
    ));
    cases.push(case_method(
        next_id(),
        "mutation_http_deep",
        "delete-405",
        rel,
        "DELETE",
        "/ValueSet/administrative-gender",
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "mutation_http_deep",
        "unknown-path-404",
        rel,
        "/UnknownResource/$bogus",
    ));

    cases
}
