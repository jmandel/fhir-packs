//! Deep provider, supplement, blindspot, inline-CS, and compose-tree fuzz generators
//! (11 families ported from `deep_generators.py` & `blindspots_generators.py`).

use serde_json::{Value, json};

use crate::types::{EditionSample, FuzzCase, FuzzCorpus, Rng};

use super::{
    ADMIN_GENDER, ADMIN_GENDER_VS, BCP47, CPT, EXT_EXP_PARAM_HL7, EXT_VS_SUPP, EXT_VS_UNCLOSED,
    HGVS, ICD11_CLASS_CODE_EXT, ICD11_FND, ICD11_ICF, ICD11_MMS, ICF_HL7, ISO3166, ISO4217, LOINC,
    M49, MIME, NDC, OMOP, RXNORM, SCT, UCUM, UNII, URI_SYS, case_method, case_raw, first_edition,
    gen_inclusive, p_bool, p_canon, p_cc, p_code, p_coding, p_int, p_res, p_str, p_uri, params,
    pick, qs, rich_cs, synth_inline_cs, synth_supplement, val_str,
};

// ---------------------------------------------------------------------------
// Grammar generators: BCP-47, MIME, UCUM, SNOMED SCG
// ---------------------------------------------------------------------------

fn gen_bcp47_tag(rng: &mut Rng) -> (String, &'static str) {
    let kind = *pick(
        rng,
        &[
            "lang_region",
            "lang_script_region",
            "extlang",
            "variant",
            "ext_u",
            "private",
            "case_mix",
            "dup_singleton",
            "invalid_extlang",
            "invalid_subtag",
        ],
    );
    const LANGS: &[&str] = &[
        "en", "de", "fr", "es", "zh", "ar", "sr", "pt", "ja", "nl", "sl",
    ];
    const SCRIPTS: &[&str] = &["Latn", "Cyrl", "Hans", "Hant", "Arab", "Grek"];
    const REGIONS: &[&str] = &["US", "GB", "DE", "CH", "TW", "CN", "RS", "BR", "419", "001"];
    let tag = match kind {
        "lang_region" => format!("{}-{}", *pick(rng, LANGS), *pick(rng, REGIONS)),
        "lang_script_region" => format!(
            "{}-{}-{}",
            *pick(rng, LANGS),
            *pick(rng, SCRIPTS),
            *pick(rng, REGIONS)
        ),
        "extlang" => (*pick(rng, &["zh-yue", "zh-cmn-Hans-CN", "ar-afb", "zh-hak-TW"])).into(),
        "variant" => (*pick(
            rng,
            &["de-CH-1901", "de-DE-1996", "sl-rozaj-biske", "en-scotland"],
        ))
        .into(),
        "ext_u" => (*pick(
            rng,
            &[
                "en-u-ca-gregory",
                "en-u-ca-iso8601-nu-latn",
                "de-DE-u-co-phonebk",
                "ja-JP-t-en",
                "fr-CA-a-ext1-b-ext2",
            ],
        ))
        .into(),
        "private" => format!(
            "{}-{}-x-{}",
            *pick(rng, LANGS),
            *pick(rng, REGIONS),
            *pick(rng, &["local", "a-b", "med01"])
        ),
        "case_mix" => (*pick(
            rng,
            &["en-us", "EN-us", "zh-hant-tw", "SR-LATN-rs", "DE-ch-1901"],
        ))
        .into(),
        "dup_singleton" => (*pick(
            rng,
            &[
                "en-a-foo-a-bar",
                "en-u-ca-gregory-u-nu-latn",
                "de-b-x1-b-x2",
            ],
        ))
        .into(),
        "invalid_extlang" => (*pick(rng, &["en-yue", "fr-cmn", "de-afb"])).into(),
        _ => (*pick(
            rng,
            &[
                "en-US-US",
                "en-a",
                "en-x-",
                "en--GB",
                "en-QQ",
                "zz-123456789",
            ],
        ))
        .into(),
    };
    (tag, kind)
}

fn gen_mime_code(rng: &mut Rng) -> (String, &'static str) {
    let kind = *pick(
        rng,
        &[
            "basic",
            "quoted_params",
            "multi_params",
            "case_mix",
            "fhir_param",
            "unregistered",
            "invalid_syntax",
        ],
    );
    let (top, subs): (&str, &[&str]) = match rng.gen_range(3) {
        0 => ("text", &["plain", "html", "csv", "markdown", "vcard"]),
        1 => (
            "application",
            &[
                "json",
                "xml",
                "pdf",
                "fhir+json",
                "fhir+xml",
                "octet-stream",
            ],
        ),
        _ => ("image", &["png", "jpeg", "svg+xml"]),
    };
    let sub = *pick(rng, subs);
    let code = match kind {
        "basic" => format!("{top}/{sub}"),
        "quoted_params" => match rng.gen_range(3) {
            0 => format!("{top}/{sub}; charset=\"utf-8\"; foo=\"a;b\""),
            1 => format!("{top}/{sub}; profile=\"http://example.org/a;b=c\""),
            _ => "text/plain; charset=\"US-ASCII\"; note=\"hello \\\"world\\\"\"".to_string(),
        },
        "multi_params" => format!(
            "{top}/{sub}; charset={}; version={}",
            *pick(rng, &["UTF-8", "utf-8", "US-ASCII"]),
            *pick(rng, &["1.0", "4.0"])
        ),
        "case_mix" => {
            let mut t_cap = top.to_string();
            if let Some(c) = t_cap.get_mut(0..1) {
                c.make_ascii_uppercase();
            }
            format!("{t_cap}/{}; CHARSET=utf-8", sub.to_uppercase())
        }
        "fhir_param" => format!(
            "application/fhir+{}; fhirVersion={}",
            *pick(rng, &["json", "xml"]),
            *pick(rng, &["4.0", "5.0"])
        ),
        "unregistered" => format!("{top}/x-fuzz-{}", gen_inclusive(rng, 10, 999)),
        _ => match rng.gen_range(6) {
            0 => format!("{top}/{sub}; bad param=1"),
            1 => format!("{top}/{sub}; charset=\"unclosed"),
            2 => format!("{top}/"),
            3 => format!("{top}/{sub};"),
            4 => format!("{top}/{sub}; =missingname"),
            _ => "notamimetype".to_string(),
        },
    };
    (code, kind)
}

fn gen_ucum_expr(rng: &mut Rng) -> (String, String) {
    let kind = *pick(
        rng,
        &[
            "compound",
            "leading_solidus",
            "dimensionless",
            "temp_special",
            "paren_complex",
            "invalid",
            "boundary_terms",
        ],
    );
    const NUM: &[&str] = &[
        "mg", "ug", "g", "kg", "mmol", "umol", "mL", "L", "m", "cm", "s", "min", "h",
    ];
    const DEN: &[&str] = &["dL", "L", "m2", "kg", "min", "h", "s2", "uL"];
    const ANNS: &[&str] = &[
        "{cells}", "{score}", "{ratio}", "{foo}", "{#}", "{WBC}", "{beats}",
    ];
    match kind {
        "compound" => {
            let u1 = *pick(rng, NUM);
            let u2 = *pick(rng, DEN);
            let u3 = *pick(rng, &["m-2", "kg-1", "s-1", "24.h"]);
            let ann = *pick(rng, ANNS);
            (format!("({u1}/{u2}).{u3}/{ann}"), kind.to_string())
        }
        "leading_solidus" => {
            let expr = if rng.gen_bool(1, 6) {
                format!("/{}", *pick(rng, DEN))
            } else {
                (*pick(rng, &["/min", "/m2", "/L", "/s2", "/10*3.uL"])).to_string()
            };
            (expr, kind.to_string())
        }
        "dimensionless" => (
            (*pick(
                rng,
                &[
                    "{#}",
                    "1",
                    "{score}",
                    "{ratio}",
                    "10*3/{cells}",
                    "{a}.{b}",
                    "%",
                    "10*6/{uL}",
                ],
            ))
            .to_string(),
            kind.to_string(),
        ),
        "temp_special" => (
            (*pick(rng, &["Cel", "[degF]", "K", "Cel/min", "[degF]/h"])).to_string(),
            kind.to_string(),
        ),
        "paren_complex" => (
            format!(
                "({}/{})/({}/{})",
                *pick(rng, NUM),
                *pick(rng, DEN),
                *pick(rng, NUM),
                *pick(rng, DEN)
            ),
            kind.to_string(),
        ),
        "boundary_terms" => {
            let n = *pick(rng, &[12usize, 101]);
            (vec!["m"; n].join("."), format!("terms-{n}"))
        }
        _ => (
            (*pick(
                rng,
                &[
                    "mg//dL",
                    "kg..m",
                    "10^3/uL",
                    "m{unclosed",
                    "mg/(dL",
                    "[bogusUnit]",
                ],
            ))
            .to_string(),
            kind.to_string(),
        ),
    }
}

fn gen_sct_scg(rng: &mut Rng, sct_ed: Option<&EditionSample>) -> (String, &'static str) {
    let kind = *pick(
        rng,
        &[
            "multi_focus",
            "nested_attr",
            "multi_group",
            "concrete_valid",
            "concrete_invalid_range",
            "concrete_invalid_type",
            "mrcm_domain_violation",
            "mrcm_range_violation",
            "pre_refined",
        ],
    );
    const FINDINGS: &[&str] = &["64572001", "73211009", "404684003", "22298006"];
    const SITES: &[&str] = &["39057004", "80891009", "113331007", "39607008"];
    const MORPHS: &[&str] = &["409774005", "415582006", "55641003"];
    const SEVS: &[&str] = &["24484000", "6736007", "255604002"];
    const PROCS: &[&str] = &["71388002", "80146002"];

    let expr = match kind {
        "multi_focus" => {
            let f = rng.sample(FINDINGS, 2);
            let s = *pick(rng, SITES);
            let prefix = *pick(rng, &["", "=== ", "<<< "]);
            format!("{prefix}{} + {} : {{ 363698007 = {s} }}", f[0], f[1])
        }
        "nested_attr" => {
            let f = *pick(rng, FINDINGS);
            let s = *pick(rng, SITES);
            let lat = *pick(rng, &["24028007", "7771000"]);
            format!("{f} : 363698007 = ({s} : 272741003 = {lat})")
        }
        "multi_group" => {
            let f = *pick(rng, FINDINGS);
            let ss = rng.sample(SITES, 2);
            let m = *pick(rng, MORPHS);
            let sev = *pick(rng, SEVS);
            format!(
                "{f} : 246112005 = {sev}, {{ 363698007 = {}, 116676008 = {m} }}{{ 363698007 = {} }}",
                ss[0], ss[1]
            )
        }
        "concrete_valid" => (*pick(
            rng,
            &[
                "763158003 : 1142139005 = #1",
                "373873005 : 1142139005 = #2",
                "373873005 : { 732943007 = #500 }",
                "373873005 : { 732943007 = #2.5 }",
            ],
        ))
        .to_string(),
        "concrete_invalid_range" => (*pick(
            rng,
            &[
                "373873005 : 1142139005 = #0",
                "373873005 : 1142139005 = #-5",
                "373873005 : 1142139005 = #2.5",
                "373873005 : { 732943007 = #0 }",
                "373873005 : { 732943007 = #-1.5 }",
            ],
        ))
        .to_string(),
        "concrete_invalid_type" => (*pick(
            rng,
            &[
                "373873005 : 1142139005 = \"str\"",
                "373873005 : 1142139005 = 73211009",
                "64572001 : 363698007 = #500",
            ],
        ))
        .to_string(),
        "mrcm_domain_violation" => match rng.gen_range(3) {
            0 => format!("{} : 363698007 = {}", *pick(rng, PROCS), *pick(rng, SITES)),
            1 => "373873005 : 363698007 = 80891009".to_string(),
            _ => "64572001 : 1142139005 = #1".to_string(),
        },
        "mrcm_range_violation" => format!("64572001 : 363698007 = {}", *pick(rng, FINDINGS)),
        _ => {
            if let Some(ed) = sct_ed
                && !ed.attributes.is_empty()
                && rng.gen_bool(50, 100)
            {
                let (attr, val) = pick(rng, &ed.attributes);
                let f = *pick(rng, FINDINGS);
                format!("{f} : {{ {attr} = {val} }}")
            } else {
                format!(
                    "64572001 : {{ 363698007 = {}, 246112005 = {} }}",
                    *pick(rng, SITES),
                    *pick(rng, SEVS)
                )
            }
        }
    };
    (expr, kind)
}

// ---------------------------------------------------------------------------
// 1. providers_deep
// ---------------------------------------------------------------------------

pub fn gen_providers_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    #[derive(Clone, Copy)]
    struct Seq<'a>(&'a std::cell::Cell<usize>);
    impl Seq<'_> {
        fn get(self) -> usize {
            self.0.get()
        }
        fn next(self) -> usize {
            let n = self.0.get() + 1;
            self.0.set(n);
            n
        }
    }

    let mut cases = Vec::new();
    let seq_cell = std::cell::Cell::new(0usize);
    let seq = Seq(&seq_cell);
    let next_id = || -> String { format!("pdeep-{rel}-{:05}", seq.next()) };

    let expand_vs = |seq_n: Seq<'_>, inc: Value, extra: Vec<Value>| -> Value {
        let vs = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:fuzz:pdeep:{rel}:{}", seq_n.get()),
            "status": "active",
            "compose": {"include": [inc]},
        });
        let mut ps = vec![p_res("valueSet", vs)];
        ps.extend(extra);
        params(ps)
    };
    let vc_vs = |seq_n: Seq<'_>, inc: Value, sys_u: &str, code: &str| -> Value {
        let vs = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:fuzz:pdeep:vc:{rel}:{}", seq_n.get()),
            "status": "active",
            "compose": {"include": [inc]},
        });
        params(vec![
            p_res("valueSet", vs),
            p_uri("system", sys_u),
            p_code("code", code),
        ])
    };

    // 1. BCP-47 deep + scaled grammar
    const BCP_TAGS: &[&str] = &[
        "i-klingon",
        "I-KLINGON",
        "en-GB-oed",
        "art-lojban",
        "zh-Hans",
        "zh-Hant-TW",
        "x-custom",
        "x-a-b-c",
        "en-x-private",
        "en-US-x-twain",
        "en-u-ca-gregory",
        "en-u-ca-gregory-nu-latn",
        "en-t-ja",
        "en-a-ext1-b-ext2",
        "en-us",
        "EN-US",
        "zh-hant-tw",
        "sr-latn-rs",
        "de-ch-1901",
        "fr-ca",
        "zh-yue",
        "zh-cmn-Hans-CN",
        "de-CH-1901",
        "de-DE-1996",
        "sl-rozaj-biske",
        "es-419",
        "en-001",
        "en-yue",
        "en-US-US",
        "de-1901-1901",
        "en-a-foo-a-bar",
        "en-a",
        "en-x-",
        "en--US",
        "en-Zzzz",
        "en-QQ",
        "en-zzzzzzzzz",
        "*",
        "en-*",
        "*-US",
        "123",
        "xx-!!",
    ];
    for tag in BCP_TAGS {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "bcp47-vc",
            rel,
            qs(
                "/CodeSystem/$validate-code",
                [("url", BCP47), ("code", *tag)],
            ),
        ));
    }
    for tag in [
        "en-us",
        "zh-Hant-TW",
        "i-klingon",
        "de-CH-1901",
        "en-u-ca-gregory",
        "x-custom",
        "es-419",
        "en-QQ",
    ] {
        let dl = *pick(rng, &["en", "fr", "de", "es", "ja", "zh"]);
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "bcp47-lk",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [
                    ("system", BCP47),
                    ("code", tag),
                    ("property", "*"),
                    ("displayLanguage", dl),
                ],
            ),
        ));
    }
    for (a, b) in [
        ("en", "en-US"),
        ("en-US", "en"),
        ("en", "en-Latn"),
        ("en-Latn", "en-Latn-US"),
        ("en-US", "en-us"),
        ("en-Latn-US", "en-US"),
        ("i-klingon", "i-klingon"),
        ("i-klingon", "en"),
        ("en-x-a", "en-x-a-b"),
        ("en-x-a-b", "en-x-a"),
        ("zh-Hans", "zh-Hans-CN"),
        ("en-u-ca-gregory", "en"),
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "bcp47-subsumes",
            rel,
            qs(
                "/CodeSystem/$subsumes",
                [("system", BCP47), ("codeA", a), ("codeB", b)],
            ),
        ));
    }
    let bcp_filters = vec![
        json!([{"property": "language", "op": "=", "value": "en"}]),
        json!([{"property": "region", "op": "=", "value": "US"}]),
        json!([{"property": "language", "op": "=", "value": "en"}, {"property": "region", "op": "=", "value": "US"}]),
        json!([{"property": "script", "op": "=", "value": "Latn"}]),
        json!([{"property": "region", "op": "exists", "value": "true"}]),
        json!([{"property": "script", "op": "exists", "value": "false"}]),
        json!([{"property": "language", "op": "=", "value": "notalang"}]),
    ];
    for flts in bcp_filters {
        let id1 = next_id();
        cases.push(FuzzCase::post(
            id1,
            "providers_deep",
            "bcp47-expand-filter",
            rel,
            "/ValueSet/$expand",
            expand_vs(
                seq,
                json!({"system": BCP47, "filter": flts}),
                vec![p_int("count", 5)],
            ),
        ));
        let id2 = next_id();
        let code = *pick(rng, &["en", "en-US", "en-Latn-US", "fr-FR"]);
        cases.push(FuzzCase::post(
            id2,
            "providers_deep",
            "bcp47-vc-filter",
            rel,
            "/ValueSet/$validate-code",
            vc_vs(seq, json!({"system": BCP47, "filter": flts}), BCP47, code),
        ));
    }
    for _ in 0..(4 * scale) {
        let (tag, tkind) = gen_bcp47_tag(rng);
        match *pick(rng, &["vc", "lk", "subsumes"]) {
            "vc" => cases.push(FuzzCase::get(
                next_id(),
                "providers_deep",
                format!("bcp47-gram-vc-{tkind}"),
                rel,
                qs(
                    "/CodeSystem/$validate-code",
                    [("url", BCP47), ("code", tag.as_str())],
                ),
            )),
            "lk" => cases.push(FuzzCase::get(
                next_id(),
                "providers_deep",
                format!("bcp47-gram-lk-{tkind}"),
                rel,
                qs(
                    "/CodeSystem/$lookup",
                    [("system", BCP47), ("code", tag.as_str()), ("property", "*")],
                ),
            )),
            _ => {
                let (tag2, _) = gen_bcp47_tag(rng);
                cases.push(FuzzCase::get(
                    next_id(),
                    "providers_deep",
                    format!("bcp47-gram-sub-{tkind}"),
                    rel,
                    qs(
                        "/CodeSystem/$subsumes",
                        [
                            ("system", BCP47),
                            ("codeA", tag.as_str()),
                            ("codeB", tag2.as_str()),
                        ],
                    ),
                ));
            }
        }
    }

    // 2. UCUM deep + scaled grammar
    let ucum_100 = vec!["m"; 100].join(".");
    let ucum_101 = vec!["m"; 101].join(".");
    let ucum_codes: Vec<&str> = vec![
        "mg",
        "g",
        "kg/m2",
        "m/s2",
        "m.s-1",
        "1/min",
        "min-1",
        "/min",
        "/m2",
        "mm[Hg]",
        "Cel",
        "[degF]",
        "[pH]",
        "Np",
        "B",
        "10*3/uL",
        "{cells}/uL",
        "mg/{total_protein}",
        "{#}",
        "1",
        "{score}",
        "%",
        "mol/L",
        "m[H2O]",
        "mg/(24.h)",
        "(mg/dL).m-2/{foo}",
        "cm[Hg]",
        "NOT_UCUM",
        "mg/",
        "kg..m",
        "10^3",
        "[unknown]",
        "m{unclosed",
        &ucum_100,
        &ucum_101,
    ];
    for code in ucum_codes {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "ucum-vc",
            rel,
            qs(
                "/CodeSystem/$validate-code",
                [("url", UCUM), ("code", code)],
            ),
        ));
    }
    for code in [
        "mg",
        "mm[Hg]",
        "Cel",
        "[degF]",
        "10*3/uL",
        "{cells}/uL",
        "1/min",
        "/min",
        "mg/dL",
        "{#}",
        "{score}",
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "ucum-lk-canon",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [("system", UCUM), ("code", code), ("property", "canonical")],
            ),
        ));
        let dl = *pick(rng, &["en", "de"]);
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "ucum-lk-star",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [
                    ("system", UCUM),
                    ("code", code),
                    ("property", "*"),
                    ("displayLanguage", dl),
                ],
            ),
        ));
    }
    for (a, b) in [
        ("1/min", "min-1"),
        ("/min", "min-1"),
        ("m", "cm"),
        ("mg/L", "ug/mL"),
        ("Cel", "K"),
        ("Cel", "[degF]"),
        ("[degF]", "Cel"),
        ("g", "g"),
        ("{cells}/uL", "1/uL"),
        ("{#}", "1"),
        ("{score}", "1"),
        ("m.s-1", "m/s"),
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "ucum-subsumes",
            rel,
            qs(
                "/CodeSystem/$subsumes",
                [("system", UCUM), ("codeA", a), ("codeB", b)],
            ),
        ));
    }
    for canon in [
        "g",
        "m",
        "s",
        "K",
        "Cel",
        "[degF]",
        "g/m3",
        "m-3",
        "invalid_canon",
    ] {
        let id = next_id();
        let code = *pick(rng, &["mg", "cm", "Cel", "[degF]", "K", "kg/m3", "bad"]);
        cases.push(FuzzCase::post(
            id,
            "providers_deep",
            "ucum-canon-vc",
            rel,
            "/ValueSet/$validate-code",
            vc_vs(
                seq,
                json!({"system": UCUM, "filter": [{"property": "canonical", "op": "=", "value": canon}]}),
                UCUM,
                code,
            ),
        ));
    }
    let id_uc = next_id();
    cases.push(FuzzCase::post(
        id_uc,
        "providers_deep",
        "ucum-expand-prop-canon",
        rel,
        "/ValueSet/$expand",
        expand_vs(
            seq,
            json!({
                "system": UCUM,
                "concept": [
                    {"code": "mg"}, {"code": "mL"}, {"code": "Cel"},
                    {"code": "[degF]"}, {"code": "/min"}, {"code": "{#}"},
                    {"code": "(mg/dL).m-2/{foo}"},
                ],
            }),
            vec![p_code("property", "canonical")],
        ),
    ));
    for _ in 0..(5 * scale) {
        let (uexpr, ukind) = gen_ucum_expr(rng);
        match *pick(rng, &["vc", "lk", "subsumes", "expand_canon"]) {
            "vc" => cases.push(FuzzCase::get(
                next_id(),
                "providers_deep",
                format!("ucum-gram-vc-{ukind}"),
                rel,
                qs(
                    "/CodeSystem/$validate-code",
                    [("url", UCUM), ("code", uexpr.as_str())],
                ),
            )),
            "lk" => cases.push(FuzzCase::get(
                next_id(),
                "providers_deep",
                format!("ucum-gram-lk-{ukind}"),
                rel,
                qs(
                    "/CodeSystem/$lookup",
                    [
                        ("system", UCUM),
                        ("code", uexpr.as_str()),
                        ("property", "canonical"),
                    ],
                ),
            )),
            "subsumes" => {
                let (uexpr2, _) = gen_ucum_expr(rng);
                cases.push(FuzzCase::get(
                    next_id(),
                    "providers_deep",
                    format!("ucum-gram-sub-{ukind}"),
                    rel,
                    qs(
                        "/CodeSystem/$subsumes",
                        [
                            ("system", UCUM),
                            ("codeA", uexpr.as_str()),
                            ("codeB", uexpr2.as_str()),
                        ],
                    ),
                ));
            }
            _ => {
                let id = next_id();
                cases.push(FuzzCase::post(
                    id,
                    "providers_deep",
                    format!("ucum-gram-exp-{ukind}"),
                    rel,
                    "/ValueSet/$expand",
                    expand_vs(
                        seq,
                        json!({"system": UCUM, "concept": [{"code": uexpr}, {"code": "mg"}]}),
                        vec![p_code("property", "canonical")],
                    ),
                ));
            }
        }
    }

    // 3. MIME deep + scaled grammar
    for code in [
        "text/plain",
        "Text/Plain",
        "text/plain; charset=UTF-8",
        "text/plain;charset=utf-8",
        "text/plain; charset=\"utf-8\"; foo=\"a;b\"",
        "text/plain; format=Flowed; charset=US-ASCII",
        "text/plain; boundary=AbC; charset=UTF-8",
        "application/fhir+json",
        "application/fhir+json; fhirVersion=4.0",
        "application/json",
        "text/vcard; charset=UTF-8",
        "text/html",
        "text/markdown",
        "text/plain;x",
        "text/plain;",
        "text/plain; =v",
        "text",
        "text/a/b",
        "text/not-registered-xyz",
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "mime-vc",
            rel,
            qs(
                "/CodeSystem/$validate-code",
                [("url", MIME), ("code", code)],
            ),
        ));
    }
    for (a, b) in [
        ("text/plain", "text/plain; charset=US-ASCII"),
        ("text/plain", "text/plain; charset=utf-8"),
        (
            "text/plain; charset=us-ascii; format=fixed; delsp=no",
            "text/plain",
        ),
        ("text/vcard", "text/vcard; charset=utf-8"),
        ("text/html", "text/html; charset=utf-8"),
        ("text/markdown", "text/markdown; charset=utf-8"),
        ("text/csv", "text/csv; charset=utf-8"),
        ("application/json", "application/json; profile=foo"),
        (
            "application/fhir+json",
            "application/fhir+json; fhirVersion=4.0",
        ),
        ("application/xml", "application/xml; version=1.0"),
        ("text/plain", "application/json"),
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "mime-subsumes",
            rel,
            qs(
                "/CodeSystem/$subsumes",
                [("system", MIME), ("codeA", a), ("codeB", b)],
            ),
        ));
    }
    for (prop, val) in [
        ("base", "text"),
        ("base", "text/plain"),
        ("base", "text/*"),
        ("base", "text/plain;charset=utf-8"),
        ("registered", "true"),
        ("registered", "false"),
        ("registered", "maybe"),
    ] {
        let id1 = next_id();
        cases.push(FuzzCase::post(
            id1,
            "providers_deep",
            "mime-expand-filter",
            rel,
            "/ValueSet/$expand",
            expand_vs(
                seq,
                json!({"system": MIME, "filter": [{"property": prop, "op": "=", "value": val}]}),
                vec![p_int("count", 5)],
            ),
        ));
        let id2 = next_id();
        let code = *pick(
            rng,
            &["text/plain;charset=UTF-8", "text/not-registered-xyz"],
        );
        cases.push(FuzzCase::post(
            id2,
            "providers_deep",
            "mime-vc-filter",
            rel,
            "/ValueSet/$validate-code",
            vc_vs(
                seq,
                json!({"system": MIME, "filter": [{"property": prop, "op": "=", "value": val}]}),
                MIME,
                code,
            ),
        ));
    }
    for _ in 0..(4 * scale) {
        let (mc, mkind) = gen_mime_code(rng);
        match *pick(rng, &["vc", "lk", "subsumes"]) {
            "vc" => cases.push(FuzzCase::post(
                next_id(),
                "providers_deep",
                format!("mime-gram-vc-{mkind}"),
                rel,
                "/CodeSystem/$validate-code",
                params(vec![p_uri("url", MIME), p_code("code", &mc)]),
            )),
            "lk" => cases.push(FuzzCase::post(
                next_id(),
                "providers_deep",
                format!("mime-gram-lk-{mkind}"),
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", MIME),
                    p_code("code", &mc),
                    p_code("property", "*"),
                ]),
            )),
            _ => {
                let (mc2, _) = gen_mime_code(rng);
                cases.push(FuzzCase::post(
                    next_id(),
                    "providers_deep",
                    format!("mime-gram-sub-{mkind}"),
                    rel,
                    "/CodeSystem/$subsumes",
                    params(vec![
                        p_uri("system", MIME),
                        p_code("codeA", &mc),
                        p_code("codeB", &mc2),
                    ]),
                ));
            }
        }
    }

    // 4. ICF HL7 qualifiers deep
    for code in [
        "b110",
        "b1100",
        "b1100.2",
        "b1100.8",
        "b1100.9",
        "b1100.23",
        "b1100+2",
        "s7300",
        "s7300.2",
        "s7300.21",
        "s7300.213",
        "s7300.883",
        "s7300.2134",
        "d4500",
        "d4500.1",
        "d4500.12",
        "d4500.1234",
        "d4500.8888",
        "d4500.12345",
        "e1100",
        "e1100.2",
        "e1100+2",
        "e1100+9",
        "e1100.9",
        "e1100+8",
        "b1",
        "b1.2",
        "z999",
        "b1100.",
        "b1100.x",
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "icf-vc",
            rel,
            qs(
                "/CodeSystem/$validate-code",
                [("url", ICF_HL7), ("code", code)],
            ),
        ));
    }
    for code in [
        "b1100",
        "b1100.2",
        "s7300.213",
        "d4500.1234",
        "e1100+2",
        "e1100.2",
        "b1100.8",
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "icf-lk",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [("system", ICF_HL7), ("code", code), ("property", "*")],
            ),
        ));
    }
    for (a, b) in [
        ("b110", "b1100.2"),
        ("b1100", "b1100.2"),
        ("b1100.2", "b1100"),
        ("b1100.2", "b1100.3"),
        ("b1100.2", "b1100.2"),
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "icf-subsumes",
            rel,
            qs(
                "/CodeSystem/$subsumes",
                [("system", ICF_HL7), ("codeA", a), ("codeB", b)],
            ),
        ));
    }
    for (prop, op, val, code) in [
        ("qualified", "=", "true", "b1100.2"),
        ("qualified", "=", "true", "b1100.8"),
        ("qualified", "=", "false", "b1100"),
        ("qualified", "=", "false", "b1100.2"),
        ("extent", "exists", "true", "b1100.2"),
        ("extent", "exists", "true", "b1100.8"),
        ("nature", "exists", "true", "s7300.21"),
        ("facilitator", "exists", "true", "e1100+2"),
        ("barrier", "exists", "true", "e1100.2"),
        ("extent", "exists", "maybe", "b1100.2"),
    ] {
        let id = next_id();
        cases.push(FuzzCase::post(
            id,
            "providers_deep",
            "icf-vc-filter",
            rel,
            "/ValueSet/$validate-code",
            vc_vs(
                seq,
                json!({"system": ICF_HL7, "filter": [{"property": prop, "op": op, "value": val}]}),
                ICF_HL7,
                code,
            ),
        ));
    }

    // 5. ISO-3166, ISO-4217, M49, URI deep
    for code in [
        "US", "USA", "840", "EU", "UK", "AA", "XK", "XX", "ZZ", "YU", "SU", "DD", "AN", "ZR",
    ] {
        let dl1 = *pick(rng, &["en", "fr"]);
        let dl2 = *pick(rng, &["en", "fr"]);
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "iso3166-vc",
            rel,
            qs(
                "/CodeSystem/$validate-code",
                [("url", ISO3166), ("code", code), ("displayLanguage", dl1)],
            ),
        ));
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "iso3166-lk",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [
                    ("system", ISO3166),
                    ("code", code),
                    ("property", "*"),
                    ("displayLanguage", dl2),
                ],
            ),
        ));
    }
    for code in [
        "USD", "BHD", "CLF", "JPY", "ANG", "BGN", "CUC", "HRK", "SLL", "VEF", "ZWL", "ZZZ",
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "iso4217-vc",
            rel,
            qs(
                "/CodeSystem/$validate-code",
                [("url", ISO4217), ("code", code)],
            ),
        ));
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "iso4217-lk",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [("system", ISO4217), ("code", code), ("property", "*")],
            ),
        ));
    }
    for d in ["-1", "0", "2", "3", "4", "9"] {
        let id = next_id();
        cases.push(FuzzCase::post(
            id,
            "providers_deep",
            "iso4217-dec",
            rel,
            "/ValueSet/$expand",
            expand_vs(
                seq,
                json!({"system": ISO4217, "filter": [{"property": "decimals", "op": "=", "value": d}]}),
                vec![p_int("count", 5), p_bool("activeOnly", rng.gen_bool(1, 2))],
            ),
        ));
    }
    for (prop, val) in [
        ("type", "country"),
        ("type", "region"),
        ("class", "country"),
        ("class", "region"),
        ("class", "bad"),
    ] {
        let id = next_id();
        cases.push(FuzzCase::post(
            id,
            "providers_deep",
            "m49-filter",
            rel,
            "/ValueSet/$expand",
            expand_vs(
                seq,
                json!({"system": M49, "filter": [{"property": prop, "op": "=", "value": val}]}),
                vec![p_int("count", 5)],
            ),
        ));
    }
    for code in [
        "http://example.org",
        "urn:oid:1.2.3",
        "anything-non-empty",
        "",
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "uri-vc",
            rel,
            qs(
                "/CodeSystem/$validate-code",
                [("url", URI_SYS), ("code", code)],
            ),
        ));
    }

    // 6. CPT modifier grammar & filters + scaled combos
    for code in [
        "99213",
        "99213:25",
        "99213:25:57",
        "99213:52:53",
        "99213:76:77",
        "99213:93:95",
        "00100:P1",
        "99213:P1",
        "86701:92",
        "99213:92",
        "99213:63",
        "20100:63",
        "92920:63",
        "99213:95",
        "99213:LT",
        "99213:LT:59",
        "99213:99214",
        "99213:ZZ",
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "cpt-vc",
            rel,
            qs("/CodeSystem/$validate-code", [("url", CPT), ("code", code)]),
        ));
    }
    for code in ["99213", "99213:25", "25"] {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "cpt-lk",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [("system", CPT), ("code", code), ("property", "*")],
            ),
        ));
    }
    for (prop, val) in [
        ("modifier", "true"),
        ("modifier", "false"),
        ("modified", "true"),
        ("modified", "false"),
        ("kind", "code"),
        ("kind", "cat-2"),
        ("kind", "metadata"),
    ] {
        let id1 = next_id();
        cases.push(FuzzCase::post(
            id1,
            "providers_deep",
            "cpt-expand-flt",
            rel,
            "/ValueSet/$expand",
            expand_vs(
                seq,
                json!({"system": CPT, "filter": [{"property": prop, "op": "=", "value": val}]}),
                vec![p_int("count", 5)],
            ),
        ));
        let id2 = next_id();
        let c = *pick(rng, &["99213", "99213:25", "25"]);
        cases.push(FuzzCase::post(
            id2,
            "providers_deep",
            "cpt-vc-flt",
            rel,
            "/ValueSet/$validate-code",
            vc_vs(
                seq,
                json!({"system": CPT, "filter": [{"property": prop, "op": "=", "value": val}]}),
                CPT,
                c,
            ),
        ));
    }
    let cpt_ed = first_edition(corpus, CPT);
    let cpt_mods: Vec<String> = cpt_ed
        .filter(|e| !e.cpt_modifiers.is_empty())
        .map(|e| e.cpt_modifiers.clone())
        .unwrap_or_else(|| {
            [
                "25", "26", "50", "51", "52", "53", "57", "59", "63", "76", "77", "92", "93", "95",
                "LT", "RT", "P1", "P2", "TC",
            ]
            .iter()
            .map(|s| (*s).to_string())
            .collect()
        });
    let mut cpt_bases: Vec<String> = cpt_ed
        .map(|e| {
            e.active_codes
                .iter()
                .filter(|(c, _)| c.len() == 5 && c.as_bytes()[0].is_ascii_digit())
                .map(|(c, _)| c.clone())
                .collect()
        })
        .unwrap_or_default();
    if cpt_bases.is_empty() {
        cpt_bases = ["99213", "00100", "20100", "86701", "92920"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
    }
    for _ in 0..(3 * scale) {
        let base = pick(rng, &cpt_bases).clone();
        let n_mods = *pick(rng, &[1usize, 2, 3]);
        let k = cpt_mods.len().min(n_mods);
        let mut parts = vec![base];
        for m in rng.sample(&cpt_mods, k) {
            parts.push(m.clone());
        }
        if rng.gen_bool(20, 100) {
            parts.push((*pick(rng, &["ZZ", "99214", ""])).to_string());
        }
        let expr = parts.join(":");
        if rng.gen_bool(60, 100) {
            cases.push(FuzzCase::get(
                next_id(),
                "providers_deep",
                "cpt-gram-vc",
                rel,
                qs(
                    "/CodeSystem/$validate-code",
                    [("url", CPT), ("code", expr.as_str())],
                ),
            ));
        } else {
            cases.push(FuzzCase::get(
                next_id(),
                "providers_deep",
                "cpt-gram-lk",
                rel,
                qs(
                    "/CodeSystem/$lookup",
                    [("system", CPT), ("code", expr.as_str()), ("property", "*")],
                ),
            ));
        }
    }

    // 7. SNOMED CT deep filters, ECL, SCG grammar generator, lookup, implicit CMs
    let sct_ed = first_edition(corpus, SCT);
    if let Some(ed) = sct_ed
        && !ed.parent_child.is_empty()
    {
        let (ch, par) = pick(rng, &ed.parent_child).clone();
        let sct_flts = vec![
            json!({"property": "concept", "op": "child-of", "value": par}),
            json!({"property": "concept", "op": "descendent-leaf", "value": par}),
            json!({"property": "concept", "op": "generalizes", "value": ch}),
            json!({"property": "concept", "op": "is-not-a", "value": par}),
            json!({"property": "inactive", "op": "=", "value": "true"}),
            json!({"property": "inactive", "op": "=", "value": "false"}),
            json!({"property": "inactive", "op": "=", "value": "maybe"}),
            json!({"property": "moduleId", "op": "=", "value": "900000000000207008"}),
            json!({"property": "expressions", "op": "=", "value": "true"}),
            json!({"property": "expressions", "op": "=", "value": "false"}),
            json!({"property": "display", "op": "regex", "value": ".*Diabetes.*"}),
        ];
        for flt in sct_flts {
            let id = next_id();
            cases.push(FuzzCase::post(
                id,
                "providers_deep",
                "sct-deep-flt",
                rel,
                "/ValueSet/$expand",
                expand_vs(
                    seq,
                    json!({"system": SCT, "filter": [flt]}),
                    vec![p_int("count", 5)],
                ),
            ));
        }
        for ecl in [
            format!("<!{par}"),
            format!("<<!{par}"),
            format!(">{ch}"),
            format!(">>!{ch}"),
            format!("!!> <<{par}"),
            format!("!!< <<{par}"),
            format!("/* comment */ <<{par}"),
            format!("<<{par} {{{{ C active = 1 }}}}"),
            format!("<<{par} {{{{ D term = \"diabetes\" }}}}"),
        ] {
            let id = next_id();
            cases.push(FuzzCase::post(
                id,
                "providers_deep",
                "sct-deep-ecl",
                rel,
                "/ValueSet/$expand",
                expand_vs(
                    seq,
                    json!({"system": SCT, "filter": [{"property": "constraint", "op": "=", "value": ecl}]}),
                    vec![p_int("count", 5)],
                ),
            ));
        }
        for prop in [
            "normalForm",
            "normalFormTerse",
            "semanticTag",
            "sufficientlyDefined",
            "module",
            "moduleId",
            "effectiveTime",
            "*",
        ] {
            cases.push(FuzzCase::get(
                next_id(),
                "providers_deep",
                "sct-deep-lk",
                rel,
                qs(
                    "/CodeSystem/$lookup",
                    [("system", SCT), ("code", "73211009"), ("property", prop)],
                ),
            ));
        }
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "sct-partial-ver",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [
                    ("system", SCT),
                    ("version", "http://snomed.info/sct/731000124108"),
                    ("code", "73211009"),
                ],
            ),
        ));
        let inact_c = ed
            .inactive_codes
            .first()
            .map(|(c, _)| c.as_str())
            .unwrap_or("10000006");
        for cm_id in [
            "900000000000523009",
            "900000000000526001",
            "900000000000527005",
            "900000000000530003",
        ] {
            let url = format!("{SCT}?fhir_cm={cm_id}");
            cases.push(FuzzCase::get(
                next_id(),
                "providers_deep",
                "sct-hist-cm",
                rel,
                qs(
                    "/ConceptMap/$translate",
                    [("url", url.as_str()), ("system", SCT), ("code", inact_c)],
                ),
            ));
            cases.push(FuzzCase::get(
                next_id(),
                "providers_deep",
                "sct-hist-cm-rev",
                rel,
                qs(
                    "/ConceptMap/$translate",
                    [
                        ("url", url.as_str()),
                        ("system", SCT),
                        ("code", "73211009"),
                        ("reverse", "true"),
                    ],
                ),
            ));
        }
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "sct-edition-cm",
            rel,
            qs(
                "/ConceptMap/$translate",
                [
                    (
                        "url",
                        "http://snomed.info/sct/731000124108?fhir_cm=edition/900000000000207008",
                    ),
                    ("system", SCT),
                    ("code", "73211009"),
                ],
            ),
        ));
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "sct-scg-subsumes",
            rel,
            qs(
                "/CodeSystem/$subsumes",
                [
                    ("system", SCT),
                    ("codeA", "64572001:{363698007=39057004}"),
                    ("codeB", "64572001"),
                ],
            ),
        ));
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "sct-scg-subsumes-unrel",
            rel,
            qs(
                "/CodeSystem/$subsumes",
                [
                    ("system", SCT),
                    ("codeA", "64572001:{363698007=39057004}"),
                    ("codeB", "73211009"),
                ],
            ),
        ));
    }

    for _ in 0..(5 * scale) {
        let (scg, skind) = gen_sct_scg(rng, sct_ed);
        match *pick(rng, &["vc", "lk", "subsumes_pre", "subsumes_scg"]) {
            "vc" => cases.push(FuzzCase::post(
                next_id(),
                "providers_deep",
                format!("sct-scg-vc-{skind}"),
                rel,
                "/CodeSystem/$validate-code",
                params(vec![p_uri("url", SCT), p_code("code", &scg)]),
            )),
            "lk" => cases.push(FuzzCase::post(
                next_id(),
                "providers_deep",
                format!("sct-scg-lk-{skind}"),
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", SCT),
                    p_code("code", &scg),
                    p_code(
                        "property",
                        *pick(rng, &["normalForm", "normalFormTerse", "*"]),
                    ),
                ]),
            )),
            "subsumes_pre" => {
                let other = *pick(rng, &["64572001", "404684003", "373873005", "73211009"]);
                let (a, b) = if rng.gen_bool(50, 100) {
                    (other, scg.as_str())
                } else {
                    (scg.as_str(), other)
                };
                cases.push(FuzzCase::post(
                    next_id(),
                    "providers_deep",
                    format!("sct-scg-subpre-{skind}"),
                    rel,
                    "/CodeSystem/$subsumes",
                    params(vec![
                        p_uri("system", SCT),
                        p_code("codeA", a),
                        p_code("codeB", b),
                    ]),
                ));
            }
            _ => {
                let (scg2, _) = gen_sct_scg(rng, sct_ed);
                cases.push(FuzzCase::post(
                    next_id(),
                    "providers_deep",
                    format!("sct-scg-subscg-{skind}"),
                    rel,
                    "/CodeSystem/$subsumes",
                    params(vec![
                        p_uri("system", SCT),
                        p_code("codeA", &scg),
                        p_code("codeB", &scg2),
                    ]),
                ));
            }
        }
    }

    // 8. LOINC deep
    if let Some(loinc_ed) = first_edition(corpus, LOINC) {
        let loinc_flts = vec![
            json!({"property": "CLASSTYPE", "op": "=", "value": "Laboratory class"}),
            json!({"property": "CLASSTYPE", "op": "=", "value": "Claims attachments"}),
            json!({"property": "CLASSTYPE", "op": "in", "value": "1,Clinical class"}),
            json!({"property": "SCALE_TYP", "op": "in", "value": "Doc,Nar"}),
            json!({"property": "copyright", "op": "=", "value": "LOINC"}),
            json!({"property": "copyright", "op": "=", "value": "3rdParty"}),
            json!({"property": "STATUS", "op": "=", "value": "DISCOURAGED"}),
            json!({"property": "STATUS", "op": "=", "value": "DEPRECATED"}),
            json!({"property": "STATUS", "op": "=", "value": "TRIAL"}),
            json!({"property": "concept", "op": "not-in", "value": "2345-7,4548-4"}),
        ];
        for flt in loinc_flts {
            let id = next_id();
            cases.push(FuzzCase::post(
                id,
                "providers_deep",
                "loinc-deep-flt",
                rel,
                "/ValueSet/$expand",
                expand_vs(
                    seq,
                    json!({"system": LOINC, "filter": [flt]}),
                    vec![p_int("count", 5), p_bool("activeOnly", rng.gen_bool(1, 2))],
                ),
            ));
        }
        if let Some(ll) = loinc_ed.answer_lists.first() {
            for prop in ["answers-for", "LIST"] {
                let id = next_id();
                cases.push(FuzzCase::post(
                    id,
                    "providers_deep",
                    "loinc-answers",
                    rel,
                    "/ValueSet/$expand",
                    expand_vs(
                        seq,
                        json!({"system": LOINC, "filter": [{"property": prop, "op": "=", "value": ll}]}),
                        vec![p_int("count", 5)],
                    ),
                ));
            }
        }
        let id_al = next_id();
        cases.push(FuzzCase::post(
            id_al,
            "providers_deep",
            "loinc-answer-list",
            rel,
            "/ValueSet/$expand",
            expand_vs(
                seq,
                json!({"system": LOINC, "filter": [{"property": "answer-list", "op": "=", "value": "LA6576-8"}]}),
                vec![p_int("count", 5)],
            ),
        ));
        for cm_key in ["sct", "rxnorm", "loinc", "mdc", "race", "unknown-key"] {
            cases.push(FuzzCase::get(
                next_id(),
                "providers_deep",
                "loinc-cm",
                rel,
                qs(
                    "/ConceptMap/$translate",
                    [
                        ("url", format!("http://loinc.org/cm/{cm_key}")),
                        ("system", LOINC.to_string()),
                        ("code", "LA6576-8".to_string()),
                    ],
                ),
            ));
        }
    }

    // 9. RxNorm deep
    if let Some(rx_ed) = first_edition(corpus, RXNORM)
        && !rx_ed.active_codes.is_empty()
    {
        let c0 = &rx_ed.active_codes[0].0;
        let rx_flts = vec![
            json!({"property": "has_ingredient", "op": "=", "value": format!("CUI:{c0}")}),
            json!({"property": "has_ingredient", "op": "=", "value": c0}),
            json!({"property": "TTY", "op": "=", "value": "IN"}),
            json!({"property": "tty", "op": "=", "value": "SCD"}),
        ];
        for flt in rx_flts {
            let id = next_id();
            cases.push(FuzzCase::post(
                id,
                "providers_deep",
                "rx-deep-flt",
                rel,
                "/ValueSet/$expand",
                expand_vs(
                    seq,
                    json!({"system": RXNORM, "filter": [flt]}),
                    vec![p_int("count", 5)],
                ),
            ));
        }
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "rx-deep-lk",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [("system", RXNORM), ("code", c0.as_str()), ("property", "*")],
            ),
        ));
        if let Some((ic, _)) = rx_ed.inactive_codes.first() {
            cases.push(FuzzCase::get(
                next_id(),
                "providers_deep",
                "rx-inact-lk",
                rel,
                qs(
                    "/CodeSystem/$lookup",
                    [("system", RXNORM), ("code", ic.as_str()), ("property", "*")],
                ),
            ));
            cases.push(FuzzCase::get(
                next_id(),
                "providers_deep",
                "rx-inact-vc",
                rel,
                qs(
                    "/CodeSystem/$validate-code",
                    [("url", RXNORM), ("code", ic.as_str())],
                ),
            ));
        }
    }

    // 10. NDC deep
    if let Some(ndc_ed) = first_edition(corpus, NDC)
        && !ndc_ed.active_codes.is_empty()
    {
        let nc = &ndc_ed.active_codes[0].0;
        for (prop, val) in [
            ("inactive", "false"),
            ("kind", "product"),
            ("kind", "package"),
            ("code-type", "11-digit"),
            ("code-type", "10-digit"),
            ("code-type", "product"),
            ("category", "NDA"),
        ] {
            let id = next_id();
            cases.push(FuzzCase::post(
                id,
                "providers_deep",
                "ndc-deep-flt",
                rel,
                "/ValueSet/$expand",
                expand_vs(
                    seq,
                    json!({"system": NDC, "filter": [{"property": prop, "op": "=", "value": val}]}),
                    vec![p_int("count", 5)],
                ),
            ));
        }
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "ndc-deep-lk",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [("system", NDC), ("code", nc.as_str()), ("property", "*")],
            ),
        ));
    }

    // 11. ICD-11 deep: MMS + ICF + Foundation + post-coordination + scaled variants
    for code in [
        "1A00",
        "257068234",
        "1A00&XN8P1",
        "1A00&XN8P1&XN8P1",
        "1A00&XK8G",
        "BA00/XK8G",
        "NA00.2&XK8G/PG50&XE3HC",
        "1A00&BADEXT",
        "1A00&XN8P1&XN6P4",
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "icd11-mms-vc",
            rel,
            qs(
                "/CodeSystem/$validate-code",
                [("url", ICD11_MMS), ("code", code)],
            ),
        ));
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "icd11-mms-lk",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [("system", ICD11_MMS), ("code", code), ("property", "*")],
            ),
        ));
    }
    cases.push(FuzzCase::post(
        next_id(),
        "providers_deep",
        "icd11-pc-meta",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_uri("system", ICD11_MMS),
            p_code("code", "1A00"),
            p_bool("post-coordination-metadata", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "providers_deep",
        "icd11-pc-meta-expr",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_uri("system", ICD11_MMS),
            p_code("code", "1A00&XN8P1"),
            p_bool("post-coordination-metadata", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "providers_deep",
        "icd11-coding-ext",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![p_coding(
            "coding",
            json!({
                "system": ICD11_MMS,
                "code": "257068234",
                "extension": [{"url": ICD11_CLASS_CODE_EXT, "valueString": "1A00"}],
            }),
        )]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "providers_deep",
        "icd11-coding-ext-bad",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![p_coding(
            "coding",
            json!({
                "system": ICD11_MMS,
                "code": "257068234",
                "extension": [{"url": ICD11_CLASS_CODE_EXT, "valueString": "WRONG"}],
            }),
        )]),
    ));
    for (a, b) in [
        ("1A00", "1A00&XN8P1"),
        ("1A00&XN8P1", "1A00"),
        ("1A00&XN8P1", "1A00&XN8P1"),
        ("1A00&XN8P1", "BA00"),
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "icd11-mms-pc-subsumes",
            rel,
            qs(
                "/CodeSystem/$subsumes",
                [("system", ICD11_MMS), ("codeA", a), ("codeB", b)],
            ),
        ));
    }
    let id_mms_u = next_id();
    cases.push(FuzzCase::post(
        id_mms_u,
        "providers_deep",
        "icd11-mms-unknown-isa",
        rel,
        "/ValueSet/$expand",
        expand_vs(
            seq,
            json!({"system": ICD11_MMS, "filter": [{"property": "concept", "op": "is-a", "value": "NO_SUCH_ICD11"}]}),
            vec![p_int("count", 5)],
        ),
    ));

    // ICD-11 ICF
    let icf11_ed = first_edition(corpus, ICD11_ICF);
    let mut icf11_codes: Vec<&str> = vec!["d5409.qp3", "d5409", "b110"];
    if let Some(ed) = icf11_ed {
        for (c, _) in ed.active_codes.iter().take(4) {
            icf11_codes.push(c.as_str());
        }
    }
    for code in icf11_codes {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "icd11-icf-vc",
            rel,
            qs(
                "/CodeSystem/$validate-code",
                [("url", ICD11_ICF), ("code", code)],
            ),
        ));
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "icd11-icf-lk",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [("system", ICD11_ICF), ("code", code), ("property", "*")],
            ),
        ));
    }
    cases.push(FuzzCase::post(
        next_id(),
        "providers_deep",
        "icd11-icf-pc-meta",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_uri("system", ICD11_ICF),
            p_code("code", "d5409"),
            p_bool("post-coordination-metadata", true),
        ]),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "providers_deep",
        "icd11-icf-subsumes",
        rel,
        qs(
            "/CodeSystem/$subsumes",
            [
                ("system", ICD11_ICF),
                ("codeA", "d5409"),
                ("codeB", "d5409.qp3"),
            ],
        ),
    ));
    let id_icf_u = next_id();
    cases.push(FuzzCase::post(
        id_icf_u,
        "providers_deep",
        "icd11-icf-unknown-isa",
        rel,
        "/ValueSet/$expand",
        expand_vs(
            seq,
            json!({"system": ICD11_ICF, "filter": [{"property": "concept", "op": "is-a", "value": "NO_SUCH_ICF11"}]}),
            vec![p_int("count", 5)],
        ),
    ));

    // ICD-11 Foundation
    let fnd_ed = first_edition(corpus, ICD11_FND);
    let mut fnd_codes: Vec<&str> = vec!["257068234"];
    if let Some(ed) = fnd_ed {
        for (c, _) in ed.active_codes.iter().take(4) {
            fnd_codes.push(c.as_str());
        }
    }
    for code in fnd_codes {
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "icd11-fnd-vc",
            rel,
            qs(
                "/CodeSystem/$validate-code",
                [("url", ICD11_FND), ("code", code)],
            ),
        ));
        cases.push(FuzzCase::get(
            next_id(),
            "providers_deep",
            "icd11-fnd-lk",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [("system", ICD11_FND), ("code", code), ("property", "*")],
            ),
        ));
    }
    cases.push(FuzzCase::post(
        next_id(),
        "providers_deep",
        "icd11-fnd-reject-classcode",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![p_coding(
            "coding",
            json!({
                "system": ICD11_FND,
                "code": "257068234",
                "extension": [{"url": ICD11_CLASS_CODE_EXT, "valueString": "1A00"}],
            }),
        )]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "providers_deep",
        "icd11-fnd-pc-meta",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_uri("system", ICD11_FND),
            p_code("code", "257068234"),
            p_bool("post-coordination-metadata", true),
        ]),
    ));
    let id_fnd_u = next_id();
    cases.push(FuzzCase::post(
        id_fnd_u,
        "providers_deep",
        "icd11-fnd-unknown-isa",
        rel,
        "/ValueSet/$expand",
        expand_vs(
            seq,
            json!({"system": ICD11_FND, "filter": [{"property": "concept", "op": "is-a", "value": "NO_SUCH_FND"}]}),
            vec![p_int("count", 5)],
        ),
    ));

    // Scaled ICD-11 variants
    let mms_ed = first_edition(corpus, ICD11_MMS);
    let icd_triples = [
        (ICD11_MMS, mms_ed),
        (ICD11_ICF, icf11_ed),
        (ICD11_FND, fnd_ed),
    ];
    for _ in 0..(4 * scale) {
        let (ed_sys, ed_opt) = *pick(rng, &icd_triples);
        let Some(ed) = ed_opt.filter(|e| !e.active_codes.is_empty()) else {
            continue;
        };
        let c1 = &pick(rng, &ed.active_codes).0;
        let c2 = &pick(rng, &ed.active_codes).0;
        match *pick(rng, &["pc_amp", "pc_slash", "isa", "subsumes", "pc_meta"]) {
            "pc_amp" => cases.push(FuzzCase::get(
                next_id(),
                "providers_deep",
                format!("icd11-gram-{}-amp", ed.name),
                rel,
                qs(
                    "/CodeSystem/$validate-code",
                    [("url", ed_sys), ("code", &format!("{c1}&{c2}"))],
                ),
            )),
            "pc_slash" => cases.push(FuzzCase::get(
                next_id(),
                "providers_deep",
                format!("icd11-gram-{}-slash", ed.name),
                rel,
                qs(
                    "/CodeSystem/$lookup",
                    [
                        ("system", ed_sys),
                        ("code", &format!("{c1}/{c2}")),
                        ("property", "*"),
                    ],
                ),
            )),
            "isa" => {
                let par = if !ed.parent_child.is_empty() {
                    pick(rng, &ed.parent_child).1.as_str()
                } else {
                    c1.as_str()
                };
                let id = next_id();
                cases.push(FuzzCase::post(
                    id,
                    "providers_deep",
                    format!("icd11-gram-{}-isa", ed.name),
                    rel,
                    "/ValueSet/$expand",
                    expand_vs(
                        seq,
                        json!({"system": ed_sys, "filter": [{"property": "concept", "op": "is-a", "value": par}]}),
                        vec![p_int("count", 5)],
                    ),
                ));
            }
            "subsumes" => {
                let (a, b) = if !ed.parent_child.is_empty() {
                    let (ch, par) = pick(rng, &ed.parent_child);
                    (par.as_str(), ch.as_str())
                } else {
                    (c1.as_str(), c2.as_str())
                };
                cases.push(FuzzCase::get(
                    next_id(),
                    "providers_deep",
                    format!("icd11-gram-{}-sub", ed.name),
                    rel,
                    qs(
                        "/CodeSystem/$subsumes",
                        [("system", ed_sys), ("codeA", a), ("codeB", b)],
                    ),
                ));
            }
            _ => cases.push(FuzzCase::post(
                next_id(),
                "providers_deep",
                format!("icd11-gram-{}-meta", ed.name),
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", ed_sys),
                    p_code("code", c1),
                    p_bool("post-coordination-metadata", true),
                ]),
            )),
        }
    }

    cases
}

// ---------------------------------------------------------------------------
// 2. supplements_deep
// ---------------------------------------------------------------------------

pub fn gen_supplements_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut add = |subkind: String, path: &str, body: Value| {
        seq += 1;
        cases.push(FuzzCase::post(
            format!("supp-{rel}-{seq:05}"),
            "supplements_deep",
            subkind,
            rel,
            path,
            body,
        ));
    };

    let supp_de = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:supp:gender-de",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": ADMIN_GENDER,
        "property": [
            {"code": "germanGroup", "uri": "urn:fuzz:prop:germanGroup", "type": "code"},
            {"code": "score", "uri": "urn:fuzz:prop:score", "type": "integer"},
        ],
        "concept": [
            {
                "code": "male",
                "designation": [
                    {"language": "de", "value": "Männlich"},
                    {"language": "de", "use": {"system": SCT, "code": "900000000000013009"}, "value": "Mann"},
                ],
                "property": [{"code": "germanGroup", "valueCode": "G1"}, {"code": "score", "valueInteger": 10}],
            },
            {
                "code": "female",
                "designation": [{"language": "de", "value": "Weiblich"}],
                "property": [{"code": "germanGroup", "valueCode": "G2"}, {"code": "score", "valueInteger": 20}],
            },
        ],
    });
    let supp_fr = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:supp:gender-fr",
        "version": "2.0",
        "status": "active",
        "content": "supplement",
        "supplements": format!("{ADMIN_GENDER}|4.0.1"),
        "property": [{"code": "frenchFlag", "uri": "urn:fuzz:prop:frenchFlag", "type": "boolean"}],
        "concept": [
            {
                "code": "male",
                "designation": [{"language": "fr", "value": "Masculin"}],
                "property": [{"code": "frenchFlag", "valueBoolean": true}],
            },
            {
                "code": "female",
                "designation": [{"language": "fr", "value": "Féminin"}],
                "property": [{"code": "frenchFlag", "valueBoolean": false}],
            },
        ],
    });
    let vs_plain = json!({
        "resourceType": "ValueSet",
        "url": "urn:fuzz:vs:supp-gender",
        "status": "active",
        "compose": {"include": [{"system": ADMIN_GENDER}]},
    });
    let vs_ext = json!({
        "resourceType": "ValueSet",
        "url": "urn:fuzz:vs:supp-gender-ext",
        "status": "active",
        "extension": [{"url": EXT_VS_SUPP, "valueCanonical": "urn:fuzz:supp:gender-de"}],
        "compose": {"include": [{"system": ADMIN_GENDER}]},
    });
    let vs_missing_ext = json!({
        "resourceType": "ValueSet",
        "url": "urn:fuzz:vs:supp-missing",
        "status": "active",
        "extension": [{"url": EXT_VS_SUPP, "valueCanonical": "urn:fuzz:supp:does-not-exist"}],
        "compose": {"include": [{"system": ADMIN_GENDER}]},
    });

    add(
        "expand-useSupp-de".into(),
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_plain.clone()),
            p_res("tx-resource", supp_de.clone()),
            p_canon("useSupplement", "urn:fuzz:supp:gender-de"),
            p_code("displayLanguage", "de"),
            p_bool("includeDesignations", true),
            p_code("property", "germanGroup"),
            p_code("property", "score"),
        ]),
    );
    add(
        "expand-ext-de".into(),
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_ext.clone()),
            p_res("tx-resource", supp_de.clone()),
            p_code("displayLanguage", "de"),
            p_bool("includeDesignations", true),
        ]),
    );
    add(
        "expand-stacked-de-fr".into(),
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_plain.clone()),
            p_res("tx-resource", supp_de.clone()),
            p_res("tx-resource", supp_fr),
            p_canon("useSupplement", "urn:fuzz:supp:gender-de"),
            p_canon("useSupplement", "urn:fuzz:supp:gender-fr|2.0"),
            p_code("displayLanguage", "fr"),
            p_bool("includeDesignations", true),
            p_code("property", "*"),
        ]),
    );
    add(
        "expand-text-on-supp".into(),
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_plain.clone()),
            p_res("tx-resource", supp_de.clone()),
            p_canon("useSupplement", "urn:fuzz:supp:gender-de"),
            p_str("filter", "Männlich"),
            p_code("displayLanguage", "de"),
        ]),
    );
    add(
        "expand-missing-required-supp".into(),
        "/ValueSet/$expand",
        params(vec![p_res("valueSet", vs_missing_ext.clone())]),
    );
    add(
        "expand-missing-useSupp".into(),
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_plain),
            p_canon("useSupplement", "urn:fuzz:supp:missing-param"),
        ]),
    );
    for (disp, lang) in [
        ("Männlich", "de"),
        ("Mann", "de"),
        ("Männlich", "en"),
        ("Male", "de"),
        ("Wrong", "de"),
    ] {
        add(
            format!("vc-cs-supp-{lang}"),
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", ADMIN_GENDER),
                p_code("code", "male"),
                p_str("display", disp),
                p_code("displayLanguage", lang),
                p_res("tx-resource", supp_de.clone()),
                p_canon("useSupplement", "urn:fuzz:supp:gender-de"),
            ]),
        );
        add(
            format!("vc-vs-supp-{lang}"),
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", vs_ext.clone()),
                p_uri("system", ADMIN_GENDER),
                p_code("code", "male"),
                p_str("display", disp),
                p_code("displayLanguage", lang),
                p_res("tx-resource", supp_de.clone()),
            ]),
        );
    }
    add(
        "vc-vs-missing-supp".into(),
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_missing_ext),
            p_uri("system", ADMIN_GENDER),
            p_code("code", "male"),
        ]),
    );
    for prop in ["*", "germanGroup", "score", "designation"] {
        add(
            format!("lk-supp-{prop}"),
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", ADMIN_GENDER),
                p_code("code", "male"),
                p_code("property", prop),
                p_code("displayLanguage", "de"),
                p_res("tx-resource", supp_de.clone()),
                p_canon("useSupplement", "urn:fuzz:supp:gender-de"),
            ]),
        );
    }

    // Supplements on large edition & procedural providers
    let rx_code = first_edition(corpus, RXNORM)
        .and_then(|e| e.active_codes.first())
        .map(|(c, _)| c.as_str())
        .unwrap_or("161");
    for (pname, psys, pcode) in [
        ("sct", SCT, "73211009"),
        ("loinc", LOINC, "2345-7"),
        ("rxnorm", RXNORM, rx_code),
        ("ucum", UCUM, "mg"),
        ("iso3166", ISO3166, "XK"),
        ("uri", URI_SYS, "http://example.org/custom"),
    ] {
        let surl = format!("urn:fuzz:supp:prov-{pname}");
        let psupp = json!({
            "resourceType": "CodeSystem",
            "url": surl,
            "version": "1.0",
            "status": "active",
            "content": "supplement",
            "supplements": psys,
            "property": [{"code": "localNote", "uri": "urn:fuzz:prop:localNote", "type": "string"}],
            "concept": [{
                "code": pcode,
                "designation": [
                    {"language": "de", "value": format!("Deutsch-{pname}-{pcode}")},
                    {"language": "en", "value": format!("CustomEn-{pname}-{pcode}")},
                ],
                "property": [{"code": "localNote", "valueString": format!("note-{pname}")}],
            }],
        });
        let pvs = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:fuzz:vs:supp-{pname}"),
            "status": "active",
            "compose": {"include": [{"system": psys, "concept": [{"code": pcode}]}]},
        });
        add(
            format!("prov-{pname}-expand"),
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", pvs),
                p_res("tx-resource", psupp.clone()),
                p_canon("useSupplement", &surl),
                p_code("displayLanguage", "de"),
                p_bool("includeDesignations", true),
                p_code("property", "localNote"),
            ]),
        );
        add(
            format!("prov-{pname}-lk"),
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", psys),
                p_code("code", pcode),
                p_code("displayLanguage", "de"),
                p_code("property", "*"),
                p_res("tx-resource", psupp.clone()),
                p_canon("useSupplement", &surl),
            ]),
        );
        add(
            format!("prov-{pname}-vc"),
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", psys),
                p_code("code", pcode),
                p_str("display", format!("Deutsch-{pname}-{pcode}")),
                p_code("displayLanguage", "de"),
                p_res("tx-resource", psupp),
                p_canon("useSupplement", &surl),
            ]),
        );
    }

    // Scaled randomized synthetic CS + supplement + supplement-property filter & batch
    for i in 0..(6 * scale) {
        let (mut cs, meta) = synth_inline_cs(rng, &format!("sdeep-{rel}-{i}"));
        if let Some(obj) = cs.as_object_mut() {
            obj.insert("content".into(), json!("complete"));
        }
        if meta.is_empty() {
            continue;
        }
        let cs_url = val_str(&cs, "url").unwrap_or("urn:fuzz:cs").to_string();
        let supp = synth_supplement(rng, &cs, &meta, &format!("sdeep-{rel}-{i}"));
        let supp_url = val_str(&supp, "url").unwrap_or("urn:fuzz:supp").to_string();
        let supp_codes: Vec<String> = supp
            .get("concept")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|c| c.get("code").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let c0 = supp_codes
            .first()
            .map(String::as_str)
            .unwrap_or(meta[0].code.as_str());
        let vs = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:fuzz:vs:sdeep:{rel}:{i}"),
            "status": "active",
            "compose": {"include": [{"system": cs_url}]},
        });
        add(
            "synth-expand-supp".into(),
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs.clone()),
                p_res("tx-resource", cs.clone()),
                p_res("tx-resource", supp.clone()),
                p_canon("useSupplement", &supp_url),
                p_code("displayLanguage", *pick(rng, &["es", "en", "de"])),
                p_bool("includeDesignations", true),
                p_code("property", "suppTag"),
                p_int("count", 10),
            ]),
        );
        let fop = *pick(rng, &["=", "in", "regex", "exists", "not-in"]);
        let flt = match fop {
            "=" => json!({"property": "suppTag", "op": "=", "value": format!("tag-{c0}")}),
            "in" => {
                let vals = if supp_codes.len() >= 2 {
                    format!("tag-{},tag-{}", supp_codes[0], supp_codes[1])
                } else {
                    format!("tag-{c0}")
                };
                json!({"property": "suppTag", "op": "in", "value": vals})
            }
            "regex" => json!({"property": "suppTag", "op": "regex", "value": "tag-C.*"}),
            "exists" => {
                json!({"property": "suppTag", "op": "exists", "value": *pick(rng, &["true", "false"])})
            }
            _ => json!({"property": "suppTag", "op": "not-in", "value": format!("tag-{c0}")}),
        };
        let vs_sflt = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:fuzz:vs:sdeep-flt:{rel}:{i}"),
            "status": "active",
            "extension": [{"url": EXT_VS_SUPP, "valueCanonical": supp_url}],
            "compose": {"include": [{"system": cs_url, "filter": [flt]}]},
        });
        add(
            format!("synth-expand-supp-flt-{fop}"),
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_sflt.clone()),
                p_res("tx-resource", cs.clone()),
                p_res("tx-resource", supp.clone()),
                p_code("property", "suppTag"),
                p_int("count", 10),
            ]),
        );
        let pick_c = &pick(rng, &meta).code;
        add(
            format!("synth-vc-supp-flt-{fop}"),
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", vs_sflt),
                p_uri("system", &cs_url),
                p_code("code", pick_c),
                p_res("tx-resource", cs.clone()),
                p_res("tx-resource", supp.clone()),
            ]),
        );
        add(
            "synth-batch-supp".into(),
            "/ValueSet/$batch-validate-code",
            params(vec![
                p_res("valueSet", vs),
                p_res("tx-resource", cs),
                p_res("tx-resource", supp),
                p_canon("useSupplement", &supp_url),
                p_res(
                    "validation",
                    params(vec![
                        p_uri("system", &cs_url),
                        p_code("code", c0),
                        p_str("display", format!("Espanol {c0}")),
                        p_code("displayLanguage", "es"),
                    ]),
                ),
                p_res(
                    "validation",
                    params(vec![
                        p_uri("system", &cs_url),
                        p_code("code", c0),
                        p_str("display", "Wrong"),
                    ]),
                ),
            ]),
        );
    }

    cases
}

// ---------------------------------------------------------------------------
// 3. compare_deep
// ---------------------------------------------------------------------------

pub fn gen_compare_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("cmp-{rel}-{seq:05}")
    };

    let cs1 = rich_cs(
        "urn:fuzz:cmp:cs",
        "1.0",
        "active",
        false,
        None,
        Some("is-a"),
        true,
        false,
    );
    let cs2 = rich_cs(
        "urn:fuzz:cmp:cs",
        "2.0",
        "active",
        false,
        None,
        Some("is-a"),
        true,
        false,
    );
    let cs_tree = rich_cs(
        "urn:fuzz:cmp:tree",
        "1.0",
        "active",
        false,
        None,
        Some("is-a"),
        false,
        false,
    );
    let cs_vn1 = rich_cs(
        "urn:fuzz:cmp:vn",
        "1.0",
        "active",
        false,
        None,
        Some("is-a"),
        true,
        true,
    );
    let cs_vn2 = rich_cs(
        "urn:fuzz:cmp:vn",
        "2.0",
        "active",
        false,
        None,
        Some("is-a"),
        true,
        true,
    );

    let vs_all = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:all", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:cmp:cs", "version": "1.0"}]}});
    let vs_g1 = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:g1", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:cmp:cs", "filter": [{"property": "group", "op": "=", "value": "g1"}]}]}});
    let vs_g2 = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:g2", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:cmp:cs", "filter": [{"property": "group", "op": "=", "value": "g2"}]}]}});
    let vs_g1_enum = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:g1-enum", "version": "1.0", "status": "active",
    "compose": {"include": [{"system": "urn:fuzz:cmp:cs", "concept": [
        {"code": "A"}, {"code": "L2"}, {"code": "L3"}, {"code": "L4"}, {"code": "L5"}, {"code": "A1"}, {"code": "B2"},
    ]}]}});
    let vs_list_a = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:list-a", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:cmp:cs", "concept": [{"code": "A1"}, {"code": "B1"}]}]}});
    let vs_list_b = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:list-b", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:cmp:cs", "concept": [{"code": "A1"}, {"code": "B2"}]}]}});
    let vs_list_c = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:list-c", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:cmp:cs", "concept": [{"code": "B2"}]}]}});
    let vs_list_a_reordered = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:list-a2", "version": "1.0", "status": "active",
    "compose": {"include": [
        {"system": "urn:fuzz:cmp:cs", "concept": [{"code": "B1"}]},
        {"system": "urn:fuzz:cmp:cs", "concept": [{"code": "A1"}]},
    ]}});
    let vs_empty_1 = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:empty1", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:cmp:cs", "filter": [{"property": "group", "op": "=", "value": "no_such_group"}]}]}});
    let vs_empty_2 = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:empty2", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:cmp:cs", "concept": [{"code": "A1"}]}],
                    "exclude": [{"system": "urn:fuzz:cmp:cs", "concept": [{"code": "A1"}]}]}});
    let vs_no_compose = json!({
        "resourceType": "ValueSet", "url": "urn:fuzz:cmp:nocompose", "version": "1.0", "status": "active",
        "expansion": {
            "timestamp": "2026-01-01T00:00:00Z",
            "contains": [
                {"system": "urn:fuzz:cmp:cs", "code": "A1", "display": "Alpha Active Leaf"},
                {"system": "urn:fuzz:cmp:cs", "code": "B1", "display": "Beta Zebra"},
            ],
        },
    });
    let vs_unexp = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:unexp", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:cmp:unknown-cs", "filter": [{"property": "x", "op": "=", "value": "y"}]}]}});
    let vs_ucum_whole = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:ucum-all", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": UCUM}]}});
    let vs_ucum_list = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:ucum-list", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": UCUM, "concept": [{"code": "mg"}]}]}});
    let vs_v2 = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:all", "version": "2.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:cmp:cs", "version": "2.0"}],
                    "exclude": [{"system": "urn:fuzz:cmp:cs", "concept": [{"code": "A2"}]}]}});
    let vs_vn_v1 = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:vn1", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:cmp:vn", "version": "1.0", "concept": [{"code": "A1"}, {"code": "B1"}]}]}});
    let vs_vn_v2 = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:vn2", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:cmp:vn", "version": "2.0", "concept": [{"code": "A1"}, {"code": "B1"}]}]}});
    let vs_isa_a = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:isa-a", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:cmp:tree", "filter": [{"property": "concept", "op": "is-a", "value": "A"}]}]}});
    let vs_isa_l2 = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:isa-l2", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:cmp:tree", "filter": [{"property": "concept", "op": "is-a", "value": "L2"}]}]}});
    let vs_isa_b = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:isa-b", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:cmp:tree", "filter": [{"property": "concept", "op": "is-a", "value": "B"}]}]}});
    let vs_locked = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:locked", "version": "1.0", "status": "active",
        "compose": {"lockedDate": "2025-01-01", "include": [{"system": "urn:fuzz:cmp:cs", "concept": [{"code": "A1"}]}]}});
    let vs_modext = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:modext", "version": "1.0", "status": "active",
        "compose": {"modifierExtension": [{"url": "urn:fuzz:mod:cmp", "valueBoolean": true}],
                    "include": [{"system": "urn:fuzz:cmp:cs", "concept": [{"code": "A1"}]}]}});
    let vs_gender_sub = json!({"resourceType": "ValueSet", "url": "urn:fuzz:cmp:gender-sub", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": ADMIN_GENDER, "concept": [{"code": "male"}, {"code": "female"}]}]}});

    let post_specs: Vec<(&str, &str, Value)> = vec![
        (
            "outcome-same-url",
            "/ValueSet/$compare",
            params(vec![
                p_uri("thisUrl", ADMIN_GENDER_VS),
                p_uri("otherUrl", ADMIN_GENDER_VS),
            ]),
        ),
        (
            "outcome-same-reordered-diag",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_list_a.clone()),
                p_res("otherValueSet", vs_list_a_reordered),
                p_bool("diagnostics", true),
                p_res("tx-resource", cs1.clone()),
            ]),
        ),
        (
            "outcome-subset-enum-diag",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_list_c.clone()),
                p_res("otherValueSet", vs_list_b.clone()),
                p_bool("diagnostics", true),
                p_res("tx-resource", cs1.clone()),
            ]),
        ),
        (
            "outcome-superset-enum-diag",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_list_b.clone()),
                p_res("otherValueSet", vs_list_c.clone()),
                p_bool("diagnostics", true),
                p_res("tx-resource", cs1.clone()),
            ]),
        ),
        (
            "outcome-overlapping-enum-diag",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_list_a.clone()),
                p_res("otherValueSet", vs_list_b),
                p_bool("diagnostics", true),
                p_res("tx-resource", cs1.clone()),
            ]),
        ),
        (
            "outcome-disjoint-enum-diag",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_list_a.clone()),
                p_res("otherValueSet", vs_list_c),
                p_bool("diagnostics", true),
                p_res("tx-resource", cs1.clone()),
            ]),
        ),
        (
            "outcome-empty-expand-diag",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_empty_1),
                p_res("otherValueSet", vs_empty_2),
                p_bool("diagnostics", true),
                p_res("tx-resource", cs1.clone()),
            ]),
        ),
        (
            "outcome-indeterminate-nocompose-this",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_no_compose.clone()),
                p_res("otherValueSet", vs_g1.clone()),
                p_res("tx-resource", cs1.clone()),
            ]),
        ),
        (
            "outcome-indeterminate-nocompose-other",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_g1.clone()),
                p_res("otherValueSet", vs_no_compose),
                p_res("tx-resource", cs1.clone()),
            ]),
        ),
        (
            "outcome-indeterminate-unexpandable",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_unexp),
                p_res("otherValueSet", vs_list_a.clone()),
                p_res("tx-resource", cs1.clone()),
            ]),
        ),
        (
            "outcome-superset-ucum-full",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_ucum_whole),
                p_res("otherValueSet", vs_ucum_list),
            ]),
        ),
        (
            "filter-vs-enum-same-diag",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_g1.clone()),
                p_res("otherValueSet", vs_g1_enum),
                p_bool("diagnostics", true),
                p_res("tx-resource", cs1.clone()),
            ]),
        ),
        (
            "filter-vs-enum-overlap-diag",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_g1.clone()),
                p_res("otherValueSet", vs_list_a.clone()),
                p_bool("diagnostics", true),
                p_res("tx-resource", cs1.clone()),
            ]),
        ),
        (
            "filter-vs-filter-disjoint",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_g1),
                p_res("otherValueSet", vs_g2),
                p_bool("diagnostics", true),
                p_res("tx-resource", cs1.clone()),
            ]),
        ),
        (
            "filter-isa-superset",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_isa_a.clone()),
                p_res("otherValueSet", vs_isa_l2.clone()),
                p_res("tx-resource", cs_tree.clone()),
            ]),
        ),
        (
            "filter-isa-subset",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_isa_l2),
                p_res("otherValueSet", vs_isa_a.clone()),
                p_res("tx-resource", cs_tree.clone()),
            ]),
        ),
        (
            "filter-isa-disjoint-single-hier",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_isa_a),
                p_res("otherValueSet", vs_isa_b),
                p_res("tx-resource", cs_tree),
            ]),
        ),
        (
            "version-needed-disjoint",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_vn_v1),
                p_res("otherValueSet", vs_vn_v2),
                p_bool("diagnostics", true),
                p_res("tx-resource", cs_vn1),
                p_res("tx-resource", cs_vn2),
            ]),
        ),
        (
            "version-url-valueSetVersion",
            "/ValueSet/$compare",
            params(vec![
                p_uri("thisUrl", "urn:fuzz:cmp:all"),
                p_uri("otherUrl", "urn:fuzz:cmp:all"),
                p_str("valueSetVersion", "1.0"),
                p_res("tx-resource", cs1.clone()),
                p_res("tx-resource", cs2.clone()),
                p_res("tx-resource", vs_all.clone()),
                p_res("tx-resource", vs_v2.clone()),
            ]),
        ),
        (
            "version-exclude-expand",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_all),
                p_res("otherValueSet", vs_v2),
                p_bool("diagnostics", true),
                p_res("tx-resource", cs1.clone()),
                p_res("tx-resource", cs2),
            ]),
        ),
        (
            "refusal-lockedDate-this",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_locked.clone()),
                p_res("otherValueSet", vs_list_a.clone()),
                p_res("tx-resource", cs1.clone()),
            ]),
        ),
        (
            "refusal-lockedDate-other",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_list_a.clone()),
                p_res("otherValueSet", vs_locked),
                p_res("tx-resource", cs1.clone()),
            ]),
        ),
        (
            "refusal-compose-modifierExt",
            "/ValueSet/$compare",
            params(vec![
                p_res("thisValueSet", vs_modext),
                p_res("otherValueSet", vs_list_a),
                p_res("tx-resource", cs1),
            ]),
        ),
        (
            "err-missing-this-url",
            "/ValueSet/$compare",
            params(vec![
                p_uri("thisUrl", "urn:fuzz:nonexistent:this"),
                p_uri("otherUrl", ADMIN_GENDER_VS),
            ]),
        ),
        (
            "err-missing-other-param",
            "/ValueSet/$compare",
            params(vec![p_uri("thisUrl", ADMIN_GENDER_VS)]),
        ),
        (
            "err-missing-this-param",
            "/ValueSet/$compare",
            params(vec![p_uri("otherUrl", ADMIN_GENDER_VS)]),
        ),
        (
            "inst-post-superset",
            "/ValueSet/administrative-gender/$compare",
            params(vec![
                p_res("otherValueSet", vs_gender_sub),
                p_bool("diagnostics", true),
            ]),
        ),
    ];
    for (sub, path, body) in post_specs {
        cases.push(FuzzCase::post(
            next_id(),
            "compare_deep",
            sub,
            rel,
            path,
            body,
        ));
    }

    cases.push(FuzzCase::get(
        next_id(),
        "compare_deep",
        "get-url-same",
        rel,
        qs(
            "/ValueSet/$compare",
            [
                ("thisUrl", ADMIN_GENDER_VS),
                ("otherUrl", ADMIN_GENDER_VS),
                ("diagnostics", "true"),
            ],
        ),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "compare_deep",
        "inst-get-same",
        rel,
        qs(
            "/ValueSet/administrative-gender/$compare",
            [("otherUrl", ADMIN_GENDER_VS), ("diagnostics", "true")],
        ),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "compare_deep",
        "inst-get-not-found",
        rel,
        qs(
            "/ValueSet/does-not-exist-999/$compare",
            [("otherUrl", ADMIN_GENDER_VS)],
        ),
    ));

    // Scaled random synthetic ValueSet pairs
    for i in 0..(5 * scale) {
        let (mut cs_r, meta) = synth_inline_cs(rng, &format!("cmpr-{rel}-{i}"));
        if let Some(obj) = cs_r.as_object_mut() {
            obj.insert("content".into(), json!("complete"));
            if rng.gen_bool(35, 100) {
                obj.insert("versionNeeded".into(), json!(true));
            }
        }
        if meta.is_empty() {
            continue;
        }
        let cs_url = val_str(&cs_r, "url").unwrap_or("urn:fuzz:cs").to_string();
        let codes: Vec<&str> = meta.iter().map(|m| m.code.as_str()).collect();
        let rand_vs = |rng: &mut Rng, tag: &str| -> Value {
            let comp = match *pick(rng, &["enum", "filter", "whole", "enum_exclude", "empty"]) {
                "whole" => json!({"include": [{"system": cs_url}]}),
                "filter" => {
                    json!({"include": [{"system": cs_url, "filter": [{"property": "category", "op": "=", "value": *pick(rng, &["catA", "catB", "catC"])}]}]})
                }
                "enum_exclude" => {
                    let k = gen_inclusive(rng, 1, codes.len());
                    let picked: Vec<&str> = rng.sample(&codes, k).into_iter().copied().collect();
                    let ex = *pick(rng, &picked);
                    let inc_c: Vec<Value> =
                        picked.into_iter().map(|c| json!({"code": c})).collect();
                    json!({
                        "include": [{"system": cs_url, "concept": inc_c}],
                        "exclude": [{"system": cs_url, "concept": [{"code": ex}]}],
                    })
                }
                "empty" => {
                    json!({"include": [{"system": cs_url, "filter": [{"property": "category", "op": "=", "value": "catNONE"}]}]})
                }
                _ => {
                    let k = gen_inclusive(rng, 1, codes.len());
                    let inc_c: Vec<Value> = rng
                        .sample(&codes, k)
                        .into_iter()
                        .map(|c| json!({"code": c}))
                        .collect();
                    json!({"include": [{"system": cs_url, "concept": inc_c}]})
                }
            };
            json!({
                "resourceType": "ValueSet",
                "url": format!("urn:fuzz:cmpr:{rel}:{i}:{tag}"),
                "version": "1.0",
                "status": "active",
                "compose": comp,
            })
        };
        let va = rand_vs(rng, "a");
        let vb = rand_vs(rng, "b");
        let mut ps = vec![
            p_res("thisValueSet", va),
            p_res("otherValueSet", vb),
            p_res("tx-resource", cs_r),
        ];
        if rng.gen_bool(65, 100) {
            ps.push(p_bool("diagnostics", true));
        }
        cases.push(FuzzCase::post(
            next_id(),
            "compare_deep",
            "rand-synth-pair",
            rel,
            "/ValueSet/$compare",
            params(ps),
        ));
    }

    // Scaled package ValueSet pairs
    if let Some(pkg) = corpus.packages.get(rel)
        && pkg.value_sets.len() >= 2
    {
        for _ in 0..(3 * scale) {
            let pair = rng.sample(&pkg.value_sets, 2);
            let u1 = val_str(pair[0], "url").unwrap_or(ADMIN_GENDER_VS);
            let u2 = val_str(pair[1], "url").unwrap_or(ADMIN_GENDER_VS);
            let mut ps = vec![p_uri("thisUrl", u1), p_uri("otherUrl", u2)];
            if rng.gen_bool(50, 100) {
                ps.push(p_bool("diagnostics", true));
            }
            cases.push(FuzzCase::post(
                next_id(),
                "compare_deep",
                "pkg-vs-pair",
                rel,
                "/ValueSet/$compare",
                params(ps),
            ));
        }
    }

    cases
}

// ---------------------------------------------------------------------------
// 4. http_forms_deep
// ---------------------------------------------------------------------------

pub fn gen_http_forms_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("httpf-{rel}-{seq:05}")
    };

    let mut cs_inst = rich_cs(
        "urn:fuzz:http:cs",
        "1.0",
        "active",
        false,
        None,
        Some("is-a"),
        true,
        false,
    );
    cs_inst
        .as_object_mut()
        .unwrap()
        .insert("id".into(), json!("fuzz-http-cs"));
    let vs_inst = json!({
        "resourceType": "ValueSet",
        "id": "fuzz-http-vs",
        "url": "urn:fuzz:http:vs",
        "version": "1.0",
        "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:http:cs"}]},
    });

    // Instance-level ops
    cases.push(FuzzCase::get(
        next_id(),
        "http_forms_deep",
        "inst-vs-expand-get",
        rel,
        "/ValueSet/administrative-gender/$expand?count=5",
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "inst-vs-expand-post",
        rel,
        "/ValueSet/administrative-gender/$expand",
        params(vec![p_bool("includeDesignations", true), p_int("count", 5)]),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "http_forms_deep",
        "inst-vs-vc-get",
        rel,
        qs(
            "/ValueSet/administrative-gender/$validate-code",
            [("system", ADMIN_GENDER), ("code", "male")],
        ),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "inst-vs-vc-post",
        rel,
        "/ValueSet/administrative-gender/$validate-code",
        params(vec![p_coding(
            "coding",
            json!({"system": ADMIN_GENDER, "code": "female", "display": "Female"}),
        )]),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "http_forms_deep",
        "inst-cs-lookup-get",
        rel,
        qs(
            "/CodeSystem/administrative-gender/$lookup",
            [("code", "male")],
        ),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "http_forms_deep",
        "inst-cs-vc-get",
        rel,
        qs(
            "/CodeSystem/administrative-gender/$validate-code",
            [("code", "male"), ("display", "Male")],
        ),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "http_forms_deep",
        "inst-cs-subsumes-get",
        rel,
        qs(
            "/CodeSystem/administrative-gender/$subsumes",
            [("codeA", "male"), ("codeB", "female")],
        ),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "http_forms_deep",
        "inst-missing-vs",
        rel,
        "/ValueSet/does-not-exist-999/$expand",
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "http_forms_deep",
        "inst-missing-cs",
        rel,
        "/CodeSystem/does-not-exist-999/$lookup?code=x",
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "http_forms_deep",
        "inst-missing-cm",
        rel,
        "/ConceptMap/does-not-exist-999/$translate?system=urn:x&code=a",
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "inst-vs-tx-res",
        rel,
        "/ValueSet/fuzz-http-vs/$expand",
        params(vec![
            p_res("tx-resource", cs_inst.clone()),
            p_res("tx-resource", vs_inst.clone()),
            p_int("count", 5),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "inst-cs-tx-res",
        rel,
        "/CodeSystem/fuzz-http-cs/$validate-code",
        params(vec![
            p_res("tx-resource", cs_inst.clone()),
            p_code("code", "A1"),
            p_str("display", "Alpha Active Leaf"),
        ]),
    ));

    // Raw ValueSet POST + query params
    cases.push(FuzzCase::post(next_id(), "http_forms_deep", "raw-vs-post", rel, "/ValueSet/$expand?count=2&offset=1&activeOnly=true", json!({"resourceType": "ValueSet", "url": "urn:fuzz:raw:vs1", "status": "active", "compose": {"include": [{"system": ADMIN_GENDER}]}})));
    cases.push(FuzzCase::post(next_id(), "http_forms_deep", "raw-vs-post-sort", rel, "/ValueSet/$expand?sort=-code&excludeNested=true", json!({"resourceType": "ValueSet", "url": "urn:fuzz:raw:vs2", "status": "active", "compose": {"include": [{"system": ADMIN_GENDER}]}})));

    // codeSystem param on CodeSystem/$validate-code
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "cs-param-vc",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![
            p_res("codeSystem", cs_inst.clone()),
            p_code("code", "A1"),
            p_str("display", "Alpha Active Leaf"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "cs-param-vc-unknown",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![
            p_res("codeSystem", cs_inst.clone()),
            p_code("code", "NOPE"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "cs-param-vc-mismatch-sys",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![
            p_res("codeSystem", cs_inst.clone()),
            p_coding("coding", json!({"system": "urn:other:sys", "code": "A1"})),
        ]),
    ));

    // HEAD requests
    cases.push(case_method(
        next_id(),
        "http_forms_deep",
        "head-read-vs",
        rel,
        "HEAD",
        "/ValueSet/administrative-gender",
    ));
    cases.push(case_method(
        next_id(),
        "http_forms_deep",
        "head-versions",
        rel,
        "HEAD",
        "/$versions",
    ));

    // Accept-Language / Content-Language / displayLanguage
    cases.push(
        FuzzCase::post(
            next_id(),
            "http_forms_deep",
            "lang-accept-hdr",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_inst.clone()),
                p_res("tx-resource", cs_inst.clone()),
            ]),
        )
        .with_header("Accept-Language", "de, fr;q=0.8, en;q=0.5"),
    );
    cases.push(
        FuzzCase::post(
            next_id(),
            "http_forms_deep",
            "lang-content-hdr",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_inst.clone()),
                p_res("tx-resource", cs_inst.clone()),
            ]),
        )
        .with_header("Content-Language", "fr"),
    );
    cases.push(
        FuzzCase::post(
            next_id(),
            "http_forms_deep",
            "lang-param-beats-hdr",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_inst.clone()),
                p_res("tx-resource", cs_inst.clone()),
                p_code("displayLanguage", "fr"),
            ]),
        )
        .with_header("Accept-Language", "de"),
    );
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "lang-strict-star-zero",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_inst.clone()),
            p_res("tx-resource", cs_inst.clone()),
            p_code("displayLanguage", "ja, *;q=0"),
        ]),
    ));
    cases.push(
        FuzzCase::post(
            next_id(),
            "http_forms_deep",
            "lang-lookup-hdr",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", "urn:fuzz:http:cs"),
                p_code("code", "A1"),
                p_res("tx-resource", cs_inst.clone()),
            ]),
        )
        .with_header("Accept-Language", "de"),
    );

    // Form-urlencoded POST /_search & dup JSON key
    cases.push(
        case_raw(
            next_id(),
            "http_forms_deep",
            "form-search-cs",
            rel,
            "POST",
            "/CodeSystem/_search",
            "url=http://hl7.org/fhir/administrative-gender&_count=5",
        )
        .with_header("Content-Type", "application/x-www-form-urlencoded"),
    );
    cases.push(
        case_raw(
            next_id(),
            "http_forms_deep",
            "form-search-vs",
            rel,
            "POST",
            "/ValueSet/_search",
            "status=active&_sort=url&_count=3",
        )
        .with_header("Content-Type", "application/x-www-form-urlencoded"),
    );
    cases.push(case_raw(next_id(), "http_forms_deep", "dup-json-key", rel, "POST", "/ValueSet/$expand", "{\"resourceType\":\"Parameters\",\"parameter\":[{\"name\":\"url\",\"valueUri\":\"http://hl7.org/fhir/ValueSet/administrative-gender\"}],\"parameter\":[]}").with_header("Content-Type", "application/fhir+json"));

    // x-too-costly-threshold & limit
    cases.push(
        FuzzCase::get(
            next_id(),
            "http_forms_deep",
            "too-costly-hdr-no-count",
            rel,
            qs(
                "/ValueSet/$expand",
                [("url", format!("{SCT}?fhir_vs=isa/73211009"))],
            ),
        )
        .with_header("x-too-costly-threshold", "10"),
    );
    cases.push(
        FuzzCase::get(
            next_id(),
            "http_forms_deep",
            "too-costly-hdr-with-count",
            rel,
            qs(
                "/ValueSet/$expand",
                [
                    ("url", format!("{SCT}?fhir_vs=isa/73211009")),
                    ("count", "20".to_string()),
                ],
            ),
        )
        .with_header("x-too-costly-threshold", "10"),
    );
    cases.push(
        FuzzCase::get(
            next_id(),
            "http_forms_deep",
            "too-costly-hdr-small-vs",
            rel,
            qs("/ValueSet/$expand", [("url", ADMIN_GENDER_VS)]),
        )
        .with_header("x-too-costly-threshold", "2"),
    );
    cases.push(
        FuzzCase::get(
            next_id(),
            "http_forms_deep",
            "too-costly-hdr-invalid",
            rel,
            qs("/ValueSet/$expand", [("url", ADMIN_GENDER_VS)]),
        )
        .with_header("x-too-costly-threshold", "not-a-number"),
    );

    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "expand-limit-exceeded",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_inst.clone()),
            p_res("tx-resource", cs_inst.clone()),
            p_int("limit", 3),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "expand-limit-ok",
        rel,
        "/ValueSet/$expand",
        params(vec![p_uri("url", ADMIN_GENDER_VS), p_int("limit", 10)]),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "http_forms_deep",
        "expand-limit-get",
        rel,
        qs(
            "/ValueSet/$expand",
            [("url", ADMIN_GENDER_VS), ("limit", "2")],
        ),
    ));

    // Refused params & operational flags
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "expand-context-refused",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_uri(
                "context",
                "http://hl7.org/fhir/StructureDefinition/Patient#Patient.gender",
            ),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "expand-exclude-system-refused",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_canon("exclude-system", format!("{ADMIN_GENDER}|4.0.1")),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "vc-exclude-system-refused",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_uri("system", ADMIN_GENDER),
            p_code("code", "male"),
            p_canon("exclude-system", format!("{ADMIN_GENDER}|4.0.1")),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "expand-exclude-postcoord-true",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_bool("excludePostCoordinated", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "expand-exclude-postcoord-false",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_bool("excludePostCoordinated", false),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "expand-no-cache-true",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_bool("no-cache", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "expand-no-cache-false",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", ADMIN_GENDER_VS),
            p_bool("no-cache", false),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "vc-vs-diagnostics-true",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_inst.clone()),
            p_uri("system", "urn:fuzz:http:cs"),
            p_code("code", "A1"),
            p_bool("diagnostics", true),
            p_res("tx-resource", cs_inst.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "vc-cs-diagnostics-true",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![
            p_uri("url", "urn:fuzz:http:cs"),
            p_code("code", "NOPE"),
            p_bool("diagnostics", true),
            p_res("tx-resource", cs_inst.clone()),
        ]),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "http_forms_deep",
        "expand-term-alias-get",
        rel,
        qs(
            "/ValueSet/$expand",
            [("url", ADMIN_GENDER_VS), ("term", "fem")],
        ),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "expand-term-alias-post",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_inst.clone()),
            p_res("tx-resource", cs_inst.clone()),
            p_str("term", "alpha"),
        ]),
    ));

    for (vparam, vval) in [
        ("system-version", "http://loinc.org"),
        ("force-system-version", "http://loinc.org|"),
        ("check-system-version", "|2.83"),
        ("default-valueset-version", "urn:fuzz:no-pipe"),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            "http_forms_deep",
            format!("malformed-{vparam}"),
            rel,
            "/ValueSet/$expand",
            params(vec![p_uri("url", ADMIN_GENDER_VS), p_canon(vparam, vval)]),
        ));
    }

    // Lenient coercion
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "coerce-abstract-maybe",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_inst.clone()),
            p_uri("system", "urn:fuzz:http:cs"),
            p_code("code", "B"),
            p_str("abstract", "maybe"),
            p_res("tx-resource", cs_inst.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "coerce-activeOnly-yes",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_inst.clone()),
            p_res("tx-resource", cs_inst.clone()),
            p_str("activeOnly", "yes"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "coerce-activeOnly-TRUE",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_inst.clone()),
            p_res("tx-resource", cs_inst.clone()),
            p_str("activeOnly", "TRUE"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "coerce-count-str-float",
        rel,
        "/ValueSet/$expand",
        params(vec![p_uri("url", ADMIN_GENDER_VS), p_str("count", "3.5")]),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "http_forms_deep",
        "coerce-count-query-float",
        rel,
        qs(
            "/ValueSet/$expand",
            [("url", ADMIN_GENDER_VS), ("count", "3.5")],
        ),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "http_forms_deep",
        "coerce-activeOnly-query-yes",
        rel,
        qs(
            "/ValueSet/$expand",
            [("url", ADMIN_GENDER_VS), ("activeOnly", "yes")],
        ),
    ));
    cases.push(FuzzCase::post(next_id(), "http_forms_deep", "coerce-json-float-int", rel, "/ValueSet/$expand", json!({"resourceType": "Parameters", "parameter": [p_uri("url", ADMIN_GENDER_VS), {"name": "count", "valueInteger": 2.5}]})));

    // CPT 1000-code cap boundary
    cases.push(FuzzCase::post(
        next_id(),
        "http_forms_deep",
        "cpt-cap-boundary",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", json!({"resourceType": "ValueSet", "url": "urn:fuzz:cpt:cap", "status": "active", "compose": {"include": [{"system": CPT}]}})),
            p_int("offset", 995),
            p_int("count", 10),
        ]),
    ));

    // Scaled randomized cases
    for _ in 0..(4 * scale) {
        match *pick(rng, &["threshold", "limit", "term", "pkg_inst", "coerce"]) {
            "threshold" => {
                let thr = *pick(rng, &["1", "3", "5", "0", "-2"]);
                let mut q = vec![("url", ADMIN_GENDER_VS.to_string())];
                if rng.gen_bool(50, 100) {
                    q.push(("count", (*pick(rng, &["1", "4", "10"])).to_string()));
                }
                cases.push(
                    FuzzCase::get(
                        next_id(),
                        "http_forms_deep",
                        "rand-threshold",
                        rel,
                        qs("/ValueSet/$expand", q),
                    )
                    .with_header("x-too-costly-threshold", thr),
                );
            }
            "limit" => {
                let lim = *pick(rng, &[1i64, 2, 4, 20]);
                cases.push(FuzzCase::post(
                    next_id(),
                    "http_forms_deep",
                    "rand-limit",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res("valueSet", vs_inst.clone()),
                        p_res("tx-resource", cs_inst.clone()),
                        p_int("limit", lim),
                    ]),
                ));
            }
            "term" => {
                let tok = *pick(rng, &["alpha", "beta", "leaf", "male", "nomatch99"]);
                let nc = *pick(rng, &["true", "false"]);
                cases.push(FuzzCase::get(
                    next_id(),
                    "http_forms_deep",
                    "rand-term",
                    rel,
                    qs(
                        "/ValueSet/$expand",
                        [("url", ADMIN_GENDER_VS), ("term", tok), ("no-cache", nc)],
                    ),
                ));
            }
            "pkg_inst" => {
                if let Some(pkg) = corpus.packages.get(rel)
                    && !pkg.value_sets.is_empty()
                    && let Some(id) = val_str(pick(rng, &pkg.value_sets), "id")
                {
                    let cnt = *pick(rng, &["0", "3", "5"]);
                    cases.push(FuzzCase::get(
                        next_id(),
                        "http_forms_deep",
                        "rand-pkg-inst",
                        rel,
                        qs(&format!("/ValueSet/{id}/$expand"), [("count", cnt)]),
                    ));
                    continue;
                }
                cases.push(FuzzCase::get(
                    next_id(),
                    "http_forms_deep",
                    "rand-pkg-inst-fb",
                    rel,
                    "/ValueSet/administrative-gender/$expand?count=3",
                ));
            }
            _ => {
                let bval = *pick(rng, &["true", "false", "yes", "1", "maybe", ""]);
                let pname = *pick(
                    rng,
                    &[
                        "activeOnly",
                        "excludeNested",
                        "includeDesignations",
                        "excludePostCoordinated",
                        "no-cache",
                    ],
                );
                cases.push(FuzzCase::post(
                    next_id(),
                    "http_forms_deep",
                    "rand-coerce",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![p_uri("url", ADMIN_GENDER_VS), p_str(pname, bval)]),
                ));
            }
        }
    }

    cases
}

// ---------------------------------------------------------------------------
// 5. expand_flags_deep
// ---------------------------------------------------------------------------

pub fn gen_expand_flags_deep(
    _corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("eflag-{rel}-{seq:05}")
    };

    let cs_v1 = rich_cs(
        "urn:fuzz:flags:cs",
        "1.0",
        "active",
        false,
        None,
        Some("is-a"),
        true,
        false,
    );
    let cs_v2 = rich_cs(
        "urn:fuzz:flags:cs",
        "2.0",
        "active",
        false,
        None,
        Some("is-a"),
        true,
        false,
    );
    let vs_base = json!({"resourceType": "ValueSet", "url": "urn:fuzz:flags:vs", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:flags:cs"}]}});
    let vs_base_v2 = json!({"resourceType": "ValueSet", "url": "urn:fuzz:flags:vs", "version": "2.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:flags:cs", "filter": [{"property": "group", "op": "=", "value": "g1"}]}]}});
    let vs_multi_ver = json!({"resourceType": "ValueSet", "url": "urn:fuzz:flags:mv", "status": "active",
    "compose": {"include": [
        {"system": "urn:fuzz:flags:cs", "version": "1.0", "concept": [{"code": "A1"}]},
        {"system": "urn:fuzz:flags:cs", "version": "2.0", "concept": [{"code": "A1"}, {"code": "B1"}]},
    ]}});

    for sort_val in [
        "code",
        "-code",
        "display",
        "-display",
        "design",
        "-design",
        "prop:rank",
        "-prop:rank",
        "prop:group",
        "invalid-sort-mode",
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            "expand_flags_deep",
            format!("sort-{sort_val}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_base.clone()),
                p_res("tx-resource", cs_v1.clone()),
                p_code("sort", sort_val),
                p_bool("excludeNested", true),
            ]),
        ));
    }
    cases.push(FuzzCase::post(
        next_id(),
        "expand_flags_deep",
        "sort-paged",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_base.clone()),
            p_res("tx-resource", cs_v1.clone()),
            p_code("sort", "-display"),
            p_int("offset", 1),
            p_int("count", 4),
            p_bool("excludeNested", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "expand_flags_deep",
        "ui-whole",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_base.clone()),
            p_res("tx-resource", cs_v1.clone()),
            p_bool("excludeNotForUI", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "expand_flags_deep",
        "ui-whole-flat",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_base.clone()),
            p_res("tx-resource", cs_v1.clone()),
            p_bool("excludeNotForUI", true),
            p_bool("excludeNested", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "expand_flags_deep",
        "ui-listed-abs",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", json!({"resourceType": "ValueSet", "url": "urn:fuzz:ui:listed", "status": "active", "compose": {"include": [{"system": "urn:fuzz:flags:cs", "concept": [{"code": "B"}, {"code": "B1"}]}]}})),
            p_res("tx-resource", cs_v1.clone()),
            p_bool("excludeNotForUI", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "expand_flags_deep",
        "ui-filtered-abs",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", json!({"resourceType": "ValueSet", "url": "urn:fuzz:ui:flt", "status": "active", "compose": {"include": [{"system": "urn:fuzz:flags:cs", "filter": [{"property": "concept", "op": "is-a", "value": "B"}]}]}})),
            p_res("tx-resource", cs_v1.clone()),
            p_bool("excludeNotForUI", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "expand_flags_deep",
        "versions-match-default",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_multi_ver.clone()),
            p_res("tx-resource", cs_v1.clone()),
            p_res("tx-resource", cs_v2.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "expand_flags_deep",
        "versions-match-true",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_multi_ver),
            p_res("tx-resource", cs_v1.clone()),
            p_res("tx-resource", cs_v2.clone()),
            p_bool("versionsMatch", true),
        ]),
    ));

    for (label, prop_sel) in [
        ("prop-star", vec!["*"]),
        ("prop-parent-child", vec!["parent", "child"]),
        ("prop-rank-uri", vec!["urn:fuzz:prop:rank"]),
        (
            "prop-notsel-uri",
            vec!["http://hl7.org/fhir/concept-properties#notSelectable"],
        ),
        ("prop-multi", vec!["status", "inactive", "rank"]),
    ] {
        let mut ps = vec![
            p_res("valueSet", vs_base.clone()),
            p_res("tx-resource", cs_v1.clone()),
            p_bool("excludeNested", true),
        ];
        for pr in prop_sel {
            ps.push(p_code("property", pr));
        }
        cases.push(FuzzCase::post(
            next_id(),
            "expand_flags_deep",
            label,
            rel,
            "/ValueSet/$expand",
            params(ps),
        ));
    }

    let vs_outer = json!({"resourceType": "ValueSet", "url": "urn:fuzz:flags:outer", "status": "active",
        "compose": {"include": [{"valueSet": ["urn:fuzz:flags:vs"]}]}});
    for (rule_name, rule_val) in [
        ("default-valueset-version", "urn:fuzz:flags:vs|1.0"),
        ("force-valueset-version", "urn:fuzz:flags:vs|2.0"),
        ("check-valueset-version", "urn:fuzz:flags:vs|1.0"),
        ("check-valueset-version", "urn:fuzz:flags:vs|9.9"),
        ("system-version", "urn:fuzz:flags:cs|1.0"),
        ("force-system-version", "urn:fuzz:flags:cs|2.0"),
        ("check-system-version", "urn:fuzz:flags:cs|9.9"),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            "expand_flags_deep",
            format!("vrule-{rule_name}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_outer.clone()),
                p_res("tx-resource", cs_v1.clone()),
                p_res("tx-resource", cs_v2.clone()),
                p_res("tx-resource", vs_base.clone()),
                p_res("tx-resource", vs_base_v2.clone()),
                p_canon(rule_name, rule_val),
            ]),
        ));
    }
    cases.push(FuzzCase::post(
        next_id(),
        "expand_flags_deep",
        "include-def-true",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_uri("url", "urn:fuzz:flags:vs"),
            p_str("valueSetVersion", "1.0"),
            p_bool("includeDefinition", true),
            p_bool("limitedExpansion", true),
            p_res("tx-resource", cs_v1.clone()),
            p_res("tx-resource", vs_base.clone()),
        ]),
    ));

    // Scaled randomized pairwise flag cross-product stress
    for _ in 0..(9 * scale) {
        let mut ps = vec![
            p_res("valueSet", vs_base.clone()),
            p_res("tx-resource", cs_v1.clone()),
        ];
        if rng.gen_bool(60, 100) {
            ps.push(p_bool("activeOnly", rng.gen_bool(1, 2)));
        }
        if rng.gen_bool(60, 100) {
            ps.push(p_bool("excludeNested", rng.gen_bool(1, 2)));
        }
        if rng.gen_bool(60, 100) {
            ps.push(p_bool("includeDesignations", rng.gen_bool(1, 2)));
        }
        if rng.gen_bool(40, 100) {
            ps.push(p_bool("excludeNotForUI", true));
        }
        if rng.gen_bool(40, 100) {
            ps.push(p_bool("includeDefinition", true));
        }
        if rng.gen_bool(45, 100) {
            ps.push(p_code(
                "sort",
                *pick(
                    rng,
                    &[
                        "code",
                        "-code",
                        "display",
                        "-display",
                        "design",
                        "-design",
                        "prop:rank",
                        "-prop:rank",
                    ],
                ),
            ));
        }
        if rng.gen_bool(50, 100) {
            ps.push(p_code(
                "displayLanguage",
                *pick(rng, &["de", "fr", "en", "de;q=0.9,fr;q=0.5"]),
            ));
        }
        if rng.gen_bool(40, 100) {
            ps.push(p_str(
                "filter",
                *pick(rng, &["alpha", "beta", "leaf", "zebra", "blatt"]),
            ));
        }
        if rng.gen_bool(50, 100) {
            ps.push(p_int("offset", *pick(rng, &[0, 1, 2, 10])));
        }
        if rng.gen_bool(50, 100) {
            ps.push(p_int("count", *pick(rng, &[0, 2, 5, 20])));
        }
        if rng.gen_bool(40, 100) {
            ps.push(p_code(
                "property",
                *pick(rng, &["*", "rank", "group", "status", "notSelectable"]),
            ));
        }
        cases.push(FuzzCase::post(
            next_id(),
            "expand_flags_deep",
            "combo-cross",
            rel,
            "/ValueSet/$expand",
            params(ps),
        ));
    }

    cases
}

// ---------------------------------------------------------------------------
// 6. nesting_extensions_deep
// ---------------------------------------------------------------------------

pub fn gen_nesting_extensions_deep(
    _corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("nest-{rel}-{seq:05}")
    };

    let cs_deep = rich_cs(
        "urn:fuzz:nest:cs",
        "1.0",
        "active",
        false,
        None,
        Some("is-a"),
        true,
        false,
    );
    let cs_dep = rich_cs(
        "urn:fuzz:nest:dep",
        "1.0",
        "active",
        false,
        Some("deprecated"),
        Some("is-a"),
        true,
        false,
    );
    let cs_wd = rich_cs(
        "urn:fuzz:nest:wd",
        "1.0",
        "active",
        false,
        Some("withdrawn"),
        Some("is-a"),
        true,
        false,
    );
    let cs_exp = rich_cs(
        "urn:fuzz:nest:exp",
        "1.0",
        "active",
        true,
        None,
        Some("is-a"),
        true,
        false,
    );
    let cs_draft = rich_cs(
        "urn:fuzz:nest:draft",
        "1.0",
        "draft",
        false,
        None,
        Some("is-a"),
        true,
        false,
    );

    let vs_d_base = json!({"resourceType": "ValueSet", "url": "urn:fuzz:nest:base", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:nest:cs"}]}});
    let vs_d_left = json!({"resourceType": "ValueSet", "url": "urn:fuzz:nest:left", "status": "active",
        "compose": {"include": [{"valueSet": ["urn:fuzz:nest:base"]}],
                    "exclude": [{"system": "urn:fuzz:nest:cs", "filter": [{"property": "group", "op": "=", "value": "g2"}]}]}});
    let vs_d_right = json!({"resourceType": "ValueSet", "url": "urn:fuzz:nest:right", "status": "active",
        "compose": {"include": [{"valueSet": ["urn:fuzz:nest:base"]}],
                    "exclude": [{"system": "urn:fuzz:nest:cs", "concept": [{"code": "A2"}, {"code": "L2"}]}]}});
    let vs_diamond_union = json!({"resourceType": "ValueSet", "url": "urn:fuzz:nest:d-union", "status": "active",
        "compose": {"include": [{"valueSet": ["urn:fuzz:nest:left"]}, {"valueSet": ["urn:fuzz:nest:right"]}]}});
    let vs_diamond_inter = json!({"resourceType": "ValueSet", "url": "urn:fuzz:nest:d-inter", "status": "active",
        "compose": {"include": [{"valueSet": ["urn:fuzz:nest:left", "urn:fuzz:nest:right"]}]}});
    let vs_sys_inter = json!({"resourceType": "ValueSet", "url": "urn:fuzz:nest:sys-inter", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:nest:cs", "valueSet": ["urn:fuzz:nest:right"],
                                 "filter": [{"property": "group", "op": "=", "value": "g1"}]}]}});
    let vs_exc_of_exc = json!({"resourceType": "ValueSet", "url": "urn:fuzz:nest:exc-exc", "status": "active",
        "compose": {"include": [{"valueSet": ["urn:fuzz:nest:base"]}],
                    "exclude": [{"valueSet": ["urn:fuzz:nest:left"]}]}});
    let vs_contained = json!({
        "resourceType": "ValueSet", "url": "urn:fuzz:nest:contained", "status": "active",
        "contained": [{
            "resourceType": "ValueSet", "id": "inner-vs", "url": "urn:fuzz:nest:inner-c", "status": "active",
            "compose": {"include": [{"system": "urn:fuzz:nest:cs", "concept": [{"code": "A1"}, {"code": "B1"}]}]},
        }],
        "compose": {"include": [{"valueSet": ["#inner-vs"]}]},
    });
    let vs_contained_missing = json!({
        "resourceType": "ValueSet", "url": "urn:fuzz:nest:contained-bad", "status": "active",
        "compose": {"include": [{"valueSet": ["#no-such-contained"]}]},
    });
    let vs_exts = json!({
        "resourceType": "ValueSet", "url": "urn:fuzz:nest:exts", "status": "active",
        "extension": [{"url": EXT_VS_UNCLOSED, "valueBoolean": true}],
        "compose": {
            "extension": [{
                "url": EXT_EXP_PARAM_HL7,
                "extension": [
                    {"url": "name", "valueCode": "displayLanguage"},
                    {"url": "value", "valueCode": "de"},
                ],
            }],
            "include": [{
                "system": "urn:fuzz:nest:cs",
                "concept": [
                    {
                        "code": "B1",
                        "extension": [
                            {"url": "http://hl7.org/fhir/StructureDefinition/valueset-conceptOrder", "valueInteger": 2},
                            {"url": "http://hl7.org/fhir/StructureDefinition/itemWeight", "valueDecimal": 9.5},
                            {"url": "http://hl7.org/fhir/StructureDefinition/valueset-label", "valueString": "B-ONE"},
                            {"url": "http://hl7.org/fhir/StructureDefinition/rendering-style", "valueString": "color:blue"},
                        ],
                    },
                    {
                        "code": "A1",
                        "extension": [
                            {"url": "http://hl7.org/fhir/StructureDefinition/valueset-conceptOrder", "valueInteger": 1},
                            {"url": "http://hl7.org/fhir/StructureDefinition/valueset-deprecated", "valueBoolean": true},
                        ],
                    },
                ],
            }],
        },
    });
    let vs_mod_ext = json!({
        "resourceType": "ValueSet", "url": "urn:fuzz:nest:modext", "status": "active",
        "modifierExtension": [{"url": "urn:fuzz:mod:unknown", "valueBoolean": true}],
        "compose": {"include": [{"system": "urn:fuzz:nest:cs"}]},
    });

    let tx_diamond = |extra: Vec<Value>| -> Value {
        let mut ps = extra;
        ps.push(p_res("tx-resource", cs_deep.clone()));
        ps.push(p_res("tx-resource", vs_d_base.clone()));
        ps.push(p_res("tx-resource", vs_d_left.clone()));
        ps.push(p_res("tx-resource", vs_d_right.clone()));
        params(ps)
    };

    cases.push(FuzzCase::post(
        next_id(),
        "nesting_extensions_deep",
        "diamond-union",
        rel,
        "/ValueSet/$expand",
        tx_diamond(vec![p_res("valueSet", vs_diamond_union)]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "nesting_extensions_deep",
        "diamond-intersect",
        rel,
        "/ValueSet/$expand",
        tx_diamond(vec![p_res("valueSet", vs_diamond_inter.clone())]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "nesting_extensions_deep",
        "sys-vs-filter-intersect",
        rel,
        "/ValueSet/$expand",
        tx_diamond(vec![p_res("valueSet", vs_sys_inter)]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "nesting_extensions_deep",
        "exclude-of-exclude",
        rel,
        "/ValueSet/$expand",
        tx_diamond(vec![p_res("valueSet", vs_exc_of_exc)]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "nesting_extensions_deep",
        "diamond-validate-in",
        rel,
        "/ValueSet/$validate-code",
        tx_diamond(vec![
            p_res("valueSet", vs_diamond_inter.clone()),
            p_uri("system", "urn:fuzz:nest:cs"),
            p_code("code", "A1"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "nesting_extensions_deep",
        "diamond-validate-out",
        rel,
        "/ValueSet/$validate-code",
        tx_diamond(vec![
            p_res("valueSet", vs_diamond_inter),
            p_uri("system", "urn:fuzz:nest:cs"),
            p_code("code", "B1"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "nesting_extensions_deep",
        "contained-vs-expand",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_contained.clone()),
            p_res("tx-resource", cs_deep.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "nesting_extensions_deep",
        "contained-vs-validate",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_contained),
            p_uri("system", "urn:fuzz:nest:cs"),
            p_code("code", "A1"),
            p_res("tx-resource", cs_deep.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "nesting_extensions_deep",
        "contained-vs-missing",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_contained_missing),
            p_res("tx-resource", cs_deep.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "nesting_extensions_deep",
        "deep-tree-active-nested",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_d_base.clone()),
            p_res("tx-resource", cs_deep.clone()),
            p_bool("activeOnly", true),
            p_bool("excludeNested", false),
            p_code("property", "*"),
            p_str("designation", "urn:ietf:bcp:47|de"),
        ]),
    ));
    cases.push(FuzzCase::post(next_id(), "nesting_extensions_deep", "dag-isa-a1", rel, "/ValueSet/$expand", params(vec![p_res("valueSet", json!({"resourceType": "ValueSet", "url": "urn:fuzz:nest:daga1", "status": "active", "compose": {"include": [{"system": "urn:fuzz:nest:cs", "filter": [{"property": "concept", "op": "is-a", "value": "A1"}]}]}})), p_res("tx-resource", cs_deep.clone())])));
    cases.push(FuzzCase::post(
        next_id(),
        "nesting_extensions_deep",
        "dag-subsumes",
        rel,
        "/CodeSystem/$subsumes",
        params(vec![
            p_uri("system", "urn:fuzz:nest:cs"),
            p_code("codeA", "B1"),
            p_code("codeB", "DAG1"),
            p_res("tx-resource", cs_deep.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "nesting_extensions_deep",
        "vs-concept-exts",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_exts),
            p_res("tx-resource", cs_deep.clone()),
            p_code("property", "*"),
            p_bool("includeDesignations", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "nesting_extensions_deep",
        "vs-modifier-ext",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_mod_ext),
            p_res("tx-resource", cs_deep),
        ]),
    ));

    for (label, r_cs) in [
        ("deprecated", cs_dep),
        ("withdrawn", cs_wd),
        ("experimental", cs_exp),
        ("draft", cs_draft),
    ] {
        let r_url = val_str(&r_cs, "url")
            .unwrap_or("urn:fuzz:nest:cs")
            .to_string();
        let vs_st = json!({"resourceType": "ValueSet", "url": format!("urn:fuzz:nest:st:{label}"), "status": "active",
            "compose": {"include": [{"system": r_url}]}});
        cases.push(FuzzCase::post(
            next_id(),
            "nesting_extensions_deep",
            format!("status-{label}-exp"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_st.clone()),
                p_res("tx-resource", r_cs.clone()),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            "nesting_extensions_deep",
            format!("status-{label}-vc"),
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", vs_st),
                p_uri("system", &r_url),
                p_code("code", "A1"),
                p_res("tx-resource", r_cs),
            ]),
        ));
    }

    // Scaled randomized nested/contained/extension ValueSets
    for i in 0..(4 * scale) {
        let (mut cs_r, meta) = synth_inline_cs(rng, &format!("nestr-{rel}-{i}"));
        if let Some(obj) = cs_r.as_object_mut() {
            obj.insert("content".into(), json!("complete"));
        }
        if meta.len() < 2 {
            continue;
        }
        let cs_url = val_str(&cs_r, "url").unwrap_or("urn:fuzz:cs").to_string();
        let codes: Vec<&str> = meta.iter().map(|m| m.code.as_str()).collect();
        let half = (codes.len() / 2).max(1);
        let sub_a: Vec<Value> = rng
            .sample(&codes, half)
            .into_iter()
            .map(|c| json!({"code": c}))
            .collect();
        let sub_b: Vec<Value> = rng
            .sample(&codes, half)
            .into_iter()
            .map(|c| json!({"code": c}))
            .collect();
        let vs_ia = json!({"resourceType": "ValueSet", "id": format!("ia-{i}"), "url": format!("urn:fuzz:nestr:{rel}:{i}:a"), "status": "active", "compose": {"include": [{"system": cs_url, "concept": sub_a}]}});
        let vs_ib = json!({"resourceType": "ValueSet", "id": format!("ib-{i}"), "url": format!("urn:fuzz:nestr:{rel}:{i}:b"), "status": "active", "compose": {"include": [{"system": cs_url, "concept": sub_b}]}});

        match *pick(
            rng,
            &["intersect", "union_exclude", "contained", "concept_order"],
        ) {
            "contained" => {
                let vs_top = json!({
                    "resourceType": "ValueSet", "url": format!("urn:fuzz:nestr:{rel}:{i}:top"), "status": "active",
                    "contained": [vs_ia, vs_ib],
                    "compose": {"include": [{"valueSet": [format!("#ia-{i}"), format!("#ib-{i}")]}]},
                });
                cases.push(FuzzCase::post(
                    next_id(),
                    "nesting_extensions_deep",
                    "rand-contained-inter",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res("valueSet", vs_top),
                        p_res("tx-resource", cs_r),
                        p_bool("excludeNested", rng.gen_bool(1, 2)),
                    ]),
                ));
            }
            "concept_order" => {
                let k = codes.len().min(4);
                let picked: Vec<&str> = rng.sample(&codes, k).into_iter().copied().collect();
                let plen = picked.len();
                let concepts: Vec<Value> = picked
                    .into_iter()
                    .enumerate()
                    .map(|(j, c)| {
                        let w = (gen_inclusive(rng, 5, 95) as f64) / 10.0;
                        json!({
                            "code": c,
                            "extension": [
                                {"url": "http://hl7.org/fhir/StructureDefinition/valueset-conceptOrder", "valueInteger": plen - j},
                                {"url": "http://hl7.org/fhir/StructureDefinition/itemWeight", "valueDecimal": w},
                            ],
                        })
                    })
                    .collect();
                let vs_top = json!({
                    "resourceType": "ValueSet", "url": format!("urn:fuzz:nestr:{rel}:{i}:ord"), "status": "active",
                    "compose": {"include": [{"system": cs_url, "concept": concepts}]},
                });
                cases.push(FuzzCase::post(
                    next_id(),
                    "nesting_extensions_deep",
                    "rand-concept-order",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res("valueSet", vs_top),
                        p_res("tx-resource", cs_r),
                        p_bool("excludeNested", true),
                    ]),
                ));
            }
            "intersect" => {
                let vs_top = json!({
                    "resourceType": "ValueSet", "url": format!("urn:fuzz:nestr:{rel}:{i}:top"), "status": "active",
                    "compose": {"include": [{"valueSet": [format!("urn:fuzz:nestr:{rel}:{i}:a"), format!("urn:fuzz:nestr:{rel}:{i}:b")]}]},
                });
                cases.push(FuzzCase::post(
                    next_id(),
                    "nesting_extensions_deep",
                    "rand-vs-intersect",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res("valueSet", vs_top),
                        p_res("tx-resource", cs_r),
                        p_res("tx-resource", vs_ia),
                        p_res("tx-resource", vs_ib),
                    ]),
                ));
            }
            _ => {
                let vs_top = json!({
                    "resourceType": "ValueSet", "url": format!("urn:fuzz:nestr:{rel}:{i}:top"), "status": "active",
                    "compose": {
                        "include": [{"valueSet": [format!("urn:fuzz:nestr:{rel}:{i}:a")]}],
                        "exclude": [{"valueSet": [format!("urn:fuzz:nestr:{rel}:{i}:b")]}],
                    },
                });
                let code = *pick(rng, &codes);
                cases.push(FuzzCase::post(
                    next_id(),
                    "nesting_extensions_deep",
                    "rand-vs-exc",
                    rel,
                    "/ValueSet/$validate-code",
                    params(vec![
                        p_res("valueSet", vs_top),
                        p_uri("system", &cs_url),
                        p_code("code", code),
                        p_res("tx-resource", cs_r),
                        p_res("tx-resource", vs_ia),
                        p_res("tx-resource", vs_ib),
                    ]),
                ));
            }
        }
    }

    cases
}

// ---------------------------------------------------------------------------
// 7. validate_combos_deep
// ---------------------------------------------------------------------------

pub fn gen_validate_combos_deep(
    _corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("vcombo-{rel}-{seq:05}")
    };

    let cs_v1 = rich_cs(
        "urn:fuzz:vc:cs",
        "1.0",
        "active",
        false,
        None,
        Some("is-a"),
        true,
        false,
    );
    let cs_v2 = rich_cs(
        "urn:fuzz:vc:cs",
        "2.0",
        "active",
        false,
        None,
        Some("is-a"),
        true,
        false,
    );
    let vs_flt = json!({"resourceType": "ValueSet", "url": "urn:fuzz:vc:vs-flt", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:vc:cs", "filter": [{"property": "group", "op": "=", "value": "g1"}]}]}});
    let vs_all = json!({"resourceType": "ValueSet", "url": "urn:fuzz:vc:vs-all", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:vc:cs"}]}});
    let vs_exc = json!({"resourceType": "ValueSet", "url": "urn:fuzz:vc:vs-exc", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:vc:cs"}],
                    "exclude": [{"system": "urn:fuzz:vc:cs", "concept": [{"code": "B"}, {"code": "A2"}]}]}});
    let cm_cons = json!({
        "resourceType": "ConceptMap", "url": "urn:fuzz:vc:cm", "version": "1.0", "status": "active",
        "group": [{
            "source": "urn:fuzz:vc:cs", "target": ADMIN_GENDER,
            "element": [
                {"code": "A1", "target": [{"code": "male", "equivalence": "equivalent"}]},
                {"code": "B1", "target": [{"code": "female", "equivalence": "disjoint"}]},
            ],
        }],
    });

    let cc_scenarios = vec![
        (
            "cc-valid-plus-invalid",
            json!({"coding": [{"system": "urn:fuzz:vc:cs", "code": "A1", "display": "Alpha Active Leaf"}, {"system": "urn:fuzz:vc:cs", "code": "UNKNOWN_CODE"}]}),
        ),
        (
            "cc-invalid-plus-valid",
            json!({"coding": [{"system": "urn:fuzz:vc:cs", "code": "B1"}, {"system": "urn:fuzz:vc:cs", "code": "A1", "display": "Alpha Active Leaf"}]}),
        ),
        (
            "cc-valid-plus-unknown-sys",
            json!({"coding": [{"system": "urn:fuzz:vc:cs", "code": "A1"}, {"system": "urn:fuzz:never:exists", "code": "X1"}]}),
        ),
        (
            "cc-unknown-sys-plus-valid",
            json!({"coding": [{"system": "urn:fuzz:never:exists", "code": "X1"}, {"system": "urn:fuzz:vc:cs", "code": "A1"}]}),
        ),
        (
            "cc-valid-plus-wrong-display",
            json!({"coding": [{"system": "urn:fuzz:vc:cs", "code": "A1", "display": "Alpha Active Leaf"}, {"system": "urn:fuzz:vc:cs", "code": "B2", "display": "WRONG DISPLAY"}]}),
        ),
        (
            "cc-nocode-breaks-loop",
            json!({"coding": [{"system": "urn:fuzz:vc:cs", "display": "Missing code here"}, {"system": "urn:fuzz:vc:cs", "code": "A1"}]}),
        ),
        (
            "cc-inactive-and-abstract",
            json!({"coding": [{"system": "urn:fuzz:vc:cs", "code": "A2"}, {"system": "urn:fuzz:vc:cs", "code": "B"}]}),
        ),
        (
            "cc-cm-inconsistent",
            json!({"coding": [{"system": "urn:fuzz:vc:cs", "code": "A1"}, {"system": ADMIN_GENDER, "code": "female"}]}),
        ),
    ];

    for (sub, cc) in cc_scenarios {
        let mut base = vec![
            p_res("valueSet", vs_flt.clone()),
            p_cc("codeableConcept", cc),
            p_res("tx-resource", cs_v1.clone()),
        ];
        if sub == "cc-cm-inconsistent" && rel == "r4" {
            base.push(p_res("tx-resource", cm_cons.clone()));
        }
        cases.push(FuzzCase::post(
            next_id(),
            "validate_combos_deep",
            sub,
            rel,
            "/ValueSet/$validate-code",
            params(base.clone()),
        ));
        if sub == "cc-valid-plus-wrong-display" || sub == "cc-inactive-and-abstract" {
            let mut ps_len = base.clone();
            ps_len.push(p_bool("lenient-display-validation", true));
            cases.push(FuzzCase::post(
                next_id(),
                "validate_combos_deep",
                format!("{sub}-lenient"),
                rel,
                "/ValueSet/$validate-code",
                params(ps_len),
            ));
            let mut ps_mem = base;
            ps_mem.push(p_bool("valueset-membership-only", true));
            cases.push(FuzzCase::post(
                next_id(),
                "validate_combos_deep",
                format!("{sub}-memberonly"),
                rel,
                "/ValueSet/$validate-code",
                params(ps_mem),
            ));
        }
    }

    for (sub, vs_obj, code) in [
        ("abs-false-whole", &vs_all, "B"),
        ("abs-false-flt-in", &vs_flt, "L3"),
        ("abs-false-flt-out", &vs_flt, "B"),
        ("abs-false-excluded", &vs_exc, "B"),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            "validate_combos_deep",
            sub,
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", vs_obj.clone()),
                p_uri("system", "urn:fuzz:vc:cs"),
                p_code("code", code),
                p_bool("abstract", false),
                p_res("tx-resource", cs_v1.clone()),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            "validate_combos_deep",
            format!("{sub}-memberonly"),
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", vs_obj.clone()),
                p_uri("system", "urn:fuzz:vc:cs"),
                p_code("code", code),
                p_bool("abstract", false),
                p_bool("valueset-membership-only", true),
                p_res("tx-resource", cs_v1.clone()),
            ]),
        ));
    }

    cases.push(FuzzCase::post(
        next_id(),
        "validate_combos_deep",
        "vcoll-force-beats-coding",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_all.clone()),
            p_coding(
                "coding",
                json!({"system": "urn:fuzz:vc:cs", "version": "1.0", "code": "A1"}),
            ),
            p_canon("force-system-version", "urn:fuzz:vc:cs|2.0"),
            p_res("tx-resource", cs_v1.clone()),
            p_res("tx-resource", cs_v2.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "validate_combos_deep",
        "vcoll-check-mismatch",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_all.clone()),
            p_coding(
                "coding",
                json!({"system": "urn:fuzz:vc:cs", "version": "1.0", "code": "A1"}),
            ),
            p_canon("check-system-version", "urn:fuzz:vc:cs|2.0"),
            p_res("tx-resource", cs_v1.clone()),
            p_res("tx-resource", cs_v2.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "validate_combos_deep",
        "vcoll-piped-url",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![
            p_uri("url", "urn:fuzz:vc:cs|1.0"),
            p_code("code", "A1"),
            p_res("tx-resource", cs_v1.clone()),
            p_res("tx-resource", cs_v2.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "validate_combos_deep",
        "vcoll-default-latest",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![
            p_uri("url", "urn:fuzz:vc:cs"),
            p_code("code", "A1"),
            p_bool("default-to-latest-version", true),
            p_res("tx-resource", cs_v1.clone()),
            p_res("tx-resource", cs_v2.clone()),
        ]),
    ));
    cases.push(
        FuzzCase::post(
            next_id(),
            "validate_combos_deep",
            "lang-weighted-display",
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", "urn:fuzz:vc:cs"),
                p_code("code", "A1"),
                p_str("display", "Alpha Aktiv"),
                p_code("displayLanguage", "de;q=0.9, en;q=0.1"),
                p_res("tx-resource", cs_v1.clone()),
            ]),
        )
        .with_header("Accept-Language", "de;q=0.9, fr;q=0.5, en;q=0.1"),
    );
    cases.push(FuzzCase::post(
        next_id(),
        "validate_combos_deep",
        "lang-strict-reject",
        rel,
        "/CodeSystem/$validate-code",
        params(vec![
            p_uri("url", "urn:fuzz:vc:cs"),
            p_code("code", "A1"),
            p_str("display", "Alpha Active Leaf"),
            p_code("displayLanguage", "de, *;q=0"),
            p_res("tx-resource", cs_v1.clone()),
        ]),
    ));
    cases.push(
        FuzzCase::post(
            next_id(),
            "validate_combos_deep",
            "unknown-param-diagnostics",
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", vs_all.clone()),
                p_uri("system", "urn:fuzz:vc:cs"),
                p_code("code", "A1"),
                p_bool("diagnostics", true),
                p_str("bogusUnknownParam", "xyz"),
                p_res("tx-resource", cs_v1.clone()),
            ]),
        )
        .with_header("x-too-costly-threshold", "50"),
    );

    // Scaled randomized multi-coding + flag combos
    const CODE_POOL: &[(&str, &str, &str)] = &[
        ("urn:fuzz:vc:cs", "A1", "Alpha Active Leaf"),
        ("urn:fuzz:vc:cs", "A2", "Alpha Retired Leaf"),
        ("urn:fuzz:vc:cs", "B", "Beta Abstract Root"),
        ("urn:fuzz:vc:cs", "B1", "Beta Zebra"),
        ("urn:fuzz:vc:cs", "B2", "Beta Apple"),
        ("urn:fuzz:vc:cs", "L3", "Abstract Bridge"),
        ("urn:fuzz:vc:cs", "BAD_CODE", "Wrong Display"),
        ("urn:fuzz:never:exists", "Z9", "Unknown Sys"),
    ];
    for _ in 0..(5 * scale) {
        let vs_pick = match rng.gen_range(3) {
            0 => &vs_all,
            1 => &vs_flt,
            _ => &vs_exc,
        };
        let n_codings = gen_inclusive(rng, 2, 4);
        let mut codings = Vec::with_capacity(n_codings);
        for _ in 0..n_codings {
            let (s, c, d) = *pick(rng, CODE_POOL);
            let mut cd = json!({"system": s, "code": c});
            if rng.gen_bool(50, 100) {
                let d_use = if rng.gen_bool(60, 100) {
                    d
                } else {
                    "Mismatched Display"
                };
                cd.as_object_mut()
                    .unwrap()
                    .insert("display".into(), json!(d_use));
            }
            if s == "urn:fuzz:vc:cs" && rng.gen_bool(25, 100) {
                cd.as_object_mut()
                    .unwrap()
                    .insert("version".into(), json!(*pick(rng, &["1.0", "2.0"])));
            }
            codings.push(cd);
        }
        let mut ps = vec![
            p_res("valueSet", vs_pick.clone()),
            p_cc("codeableConcept", json!({"coding": codings})),
            p_res("tx-resource", cs_v1.clone()),
            p_res("tx-resource", cs_v2.clone()),
        ];
        if rng.gen_bool(40, 100) {
            ps.push(p_bool("abstract", rng.gen_bool(1, 2)));
        }
        if rng.gen_bool(40, 100) {
            ps.push(p_bool("activeOnly", rng.gen_bool(1, 2)));
        }
        if rng.gen_bool(35, 100) {
            ps.push(p_bool("lenient-display-validation", true));
        }
        if rng.gen_bool(35, 100) {
            ps.push(p_bool("valueset-membership-only", true));
        }
        if rng.gen_bool(35, 100) {
            ps.push(p_bool("diagnostics", true));
        }
        if rng.gen_bool(35, 100) {
            ps.push(p_code(
                "displayLanguage",
                *pick(rng, &["en", "de", "fr", "de;q=0.8,en;q=0.4", "ja, *;q=0"]),
            ));
        }
        let mut c = FuzzCase::post(
            next_id(),
            "validate_combos_deep",
            "rand-cc-combo",
            rel,
            "/ValueSet/$validate-code",
            params(ps),
        );
        if rng.gen_bool(30, 100) {
            c = c.with_header(
                "Accept-Language",
                *pick(rng, &["de;q=0.9,en;q=0.3", "fr;q=0.8, de;q=0.5"]),
            );
        }
        cases.push(c);
    }

    cases
}

// ---------------------------------------------------------------------------
// 8. translate_deep
// ---------------------------------------------------------------------------

pub fn gen_translate_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("trd-{rel}-{seq:05}")
    };

    let is_r4 = rel == "r4";
    let eq_k = if is_r4 { "equivalence" } else { "relationship" };
    let unmapped_provided = if is_r4 { "provided" } else { "use-source-code" };
    let src_sys = "urn:fuzz:trd:src";
    let tgt_sys = "urn:fuzz:trd:tgt";
    let cs_s = rich_cs(
        src_sys,
        "1.0",
        "active",
        false,
        None,
        Some("is-a"),
        true,
        false,
    );
    let cs_t = rich_cs(
        tgt_sys,
        "1.0",
        "active",
        false,
        None,
        Some("is-a"),
        true,
        false,
    );
    let vs_src_scope = json!({"resourceType": "ValueSet", "url": "urn:fuzz:trd:vs-src", "status": "active",
        "compose": {"include": [{"system": src_sys, "concept": [{"code": "A1"}, {"code": "B1"}]}]}});
    let vs_tgt_scope = json!({"resourceType": "ValueSet", "url": "urn:fuzz:trd:vs-tgt", "status": "active",
        "compose": {"include": [{"system": tgt_sys, "concept": [{"code": "A1"}]}]}});

    let dep_prop_key = if is_r4 { "property" } else { "attribute" };
    let dep_val_key = if is_r4 { "value" } else { "valueCode" };
    let cm_dep = json!({
        "resourceType": "ConceptMap", "url": "urn:fuzz:trd:cm-dep", "version": "1.0", "status": "active",
        "group": [{
            "source": src_sys, "target": tgt_sys,
            "element": [{
                "code": "A1",
                "target": [
                    {
                        "code": "B1", eq_k: "equivalent",
                        "dependsOn": [{dep_prop_key: "urn:fuzz:dep:ctx", dep_val_key: "pediatric"}],
                        "product": [{dep_prop_key: "urn:fuzz:prod:out", dep_val_key: "child-dose"}],
                    },
                    {
                        "code": "B2", eq_k: "equivalent",
                        "dependsOn": [{dep_prop_key: "urn:fuzz:dep:ctx", dep_val_key: "adult"}],
                    },
                ],
            }],
        }],
    });
    let dep_part = if is_r4 {
        json!({"name": "dependency", "part": [
            {"name": "element", "valueUri": "urn:fuzz:dep:ctx"},
            {"name": "concept", "valueCodeableConcept": {"coding": [{"code": "pediatric"}]}},
        ]})
    } else {
        json!({"name": "dependency", "part": [
            {"name": "attribute", "valueUri": "urn:fuzz:dep:ctx"},
            {"name": "value", "valueCode": "pediatric"},
        ]})
    };
    cases.push(FuzzCase::post(
        next_id(),
        "translate_deep",
        "depends-on-match",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", "urn:fuzz:trd:cm-dep"),
            p_uri("system", src_sys),
            p_code("code", "A1"),
            dep_part,
            p_res("tx-resource", cm_dep.clone()),
            p_res("tx-resource", cs_s.clone()),
            p_res("tx-resource", cs_t.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_deep",
        "depends-on-none",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", "urn:fuzz:trd:cm-dep"),
            p_uri("system", src_sys),
            p_code("code", "A1"),
            p_res("tx-resource", cm_dep),
            p_res("tx-resource", cs_s.clone()),
            p_res("tx-resource", cs_t.clone()),
        ]),
    ));

    let om_key = if is_r4 { "url" } else { "otherMap" };
    let cm_chain_1 = json!({
        "resourceType": "ConceptMap", "url": "urn:fuzz:trd:chain1", "version": "1.0", "status": "active", "date": "2026-01-01",
        "group": [{"source": src_sys, "target": tgt_sys,
                   "element": [{"code": "A1", "target": [{"code": "B1", eq_k: "equivalent"}]}],
                   "unmapped": {"mode": "other-map", om_key: "urn:fuzz:trd:chain2"}}],
    });
    let cm_chain_2 = json!({
        "resourceType": "ConceptMap", "url": "urn:fuzz:trd:chain2", "version": "1.0", "status": "active", "date": "2026-06-01",
        "group": [{"source": src_sys, "target": tgt_sys,
                   "element": [{"code": "B1", "target": [{"code": "B2", eq_k: "equivalent"}]}],
                   "unmapped": {"mode": unmapped_provided}}],
    });
    let cm_cyc_1 = json!({
        "resourceType": "ConceptMap", "url": "urn:fuzz:trd:cyc1", "version": "1.0", "status": "active",
        "group": [{"source": src_sys, "target": tgt_sys, "element": [], "unmapped": {"mode": "other-map", om_key: "urn:fuzz:trd:cyc2"}}],
    });
    let cm_cyc_2 = json!({
        "resourceType": "ConceptMap", "url": "urn:fuzz:trd:cyc2", "version": "1.0", "status": "active",
        "group": [{"source": src_sys, "target": tgt_sys, "element": [], "unmapped": {"mode": "other-map", om_key: "urn:fuzz:trd:cyc1"}}],
    });
    cases.push(FuzzCase::post(
        next_id(),
        "translate_deep",
        "other-map-2hop",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", "urn:fuzz:trd:chain1"),
            p_uri("system", src_sys),
            p_code("code", "B1"),
            p_res("tx-resource", cm_chain_1.clone()),
            p_res("tx-resource", cm_chain_2.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_deep",
        "other-map-fallthrough",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", "urn:fuzz:trd:chain1"),
            p_uri("system", src_sys),
            p_code("code", "L5"),
            p_res("tx-resource", cm_chain_1.clone()),
            p_res("tx-resource", cm_chain_2.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_deep",
        "other-map-cycle",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", "urn:fuzz:trd:cyc1"),
            p_uri("system", src_sys),
            p_code("code", "A1"),
            p_res("tx-resource", cm_cyc_1),
            p_res("tx-resource", cm_cyc_2),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_deep",
        "multi-cm-no-url",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("system", src_sys),
            p_code("code", "A1"),
            p_res("tx-resource", cm_chain_1.clone()),
            p_res("tx-resource", cm_chain_2),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "translate_deep",
        "input-coding",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", "urn:fuzz:trd:chain1"),
            p_coding("coding", json!({"system": src_sys, "code": "A1"})),
            p_res("tx-resource", cm_chain_1.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(next_id(), "translate_deep", "input-cc", rel, "/ConceptMap/$translate", params(vec![p_uri("url", "urn:fuzz:trd:chain1"), p_cc("codeableConcept", json!({"coding": [{"system": "urn:other", "code": "X"}, {"system": src_sys, "code": "A1"}]})), p_res("tx-resource", cm_chain_1.clone())])));

    let src_scope_param = if is_r4 { "source" } else { "sourceScope" };
    let tgt_scope_param = if is_r4 { "target" } else { "targetScope" };
    cases.push(FuzzCase::post(
        next_id(),
        "translate_deep",
        "with-scopes",
        rel,
        "/ConceptMap/$translate",
        params(vec![
            p_uri("url", "urn:fuzz:trd:chain1"),
            p_uri("system", src_sys),
            p_code("code", "A1"),
            p_uri(src_scope_param, "urn:fuzz:trd:vs-src"),
            p_uri(tgt_scope_param, "urn:fuzz:trd:vs-tgt"),
            p_res("tx-resource", cm_chain_1),
            p_res("tx-resource", cs_s),
            p_res("tx-resource", cs_t),
            p_res("tx-resource", vs_src_scope),
            p_res("tx-resource", vs_tgt_scope),
        ]),
    ));

    if let Some(omop_ed) = first_edition(corpus, OMOP).filter(|e| !e.active_codes.is_empty()) {
        let cap = omop_ed.active_codes.len().min(20);
        for suffix in ["to-snomed", "to-loinc", "to-rxnorm"] {
            let code = &omop_ed.active_codes[rng.gen_range(cap)].0;
            cases.push(FuzzCase::get(
                next_id(),
                "translate_deep",
                format!("omop-{suffix}"),
                rel,
                qs(
                    "/ConceptMap/$translate",
                    [
                        ("url", format!("{OMOP}/ConceptMap/{suffix}")),
                        ("system", OMOP.to_string()),
                        ("code", code.clone()),
                    ],
                ),
            ));
        }
    }

    // Scaled randomized ConceptMaps
    const R4_EQS: &[&str] = &[
        "equal",
        "equivalent",
        "wider",
        "subsumes",
        "narrower",
        "specializes",
        "inexact",
        "relatedto",
        "unmatched",
        "disjoint",
    ];
    const R5_RELS: &[&str] = &[
        "equivalent",
        "related-to",
        "source-is-broader-than-target",
        "source-is-narrower-than-target",
        "not-related-to",
    ];
    let eq_pool = if is_r4 { R4_EQS } else { R5_RELS };
    for i in 0..(4 * scale) {
        let (mut cs_a, meta_a) = synth_inline_cs(rng, &format!("trs-{rel}-{i}"));
        let (mut cs_b, meta_b) = synth_inline_cs(rng, &format!("trt-{rel}-{i}"));
        cs_a.as_object_mut()
            .unwrap()
            .insert("content".into(), json!("complete"));
        cs_b.as_object_mut()
            .unwrap()
            .insert("content".into(), json!("complete"));
        if meta_a.is_empty() || meta_b.is_empty() {
            continue;
        }
        let ua = val_str(&cs_a, "url").unwrap_or("urn:fuzz:a").to_string();
        let ub = val_str(&cs_b, "url").unwrap_or("urn:fuzz:b").to_string();
        let mut elems = Vec::new();
        for m in meta_a.iter().take(4) {
            let tgt_m = pick(rng, &meta_b);
            let eq = *pick(rng, eq_pool);
            if (eq == "unmatched" || eq == "disjoint") && rng.gen_bool(40, 100) {
                elems.push(json!({"code": m.code, "target": [{eq_k: eq, "comment": format!("no map for {}", m.code)}]}));
            } else {
                elems.push(json!({"code": m.code, "target": [{"code": tgt_m.code, eq_k: eq}]}));
            }
        }
        let unmapped = if rng.gen_bool(50, 100) {
            json!({"mode": "fixed", "code": meta_b[0].code, "display": meta_b[0].display})
        } else {
            json!({"mode": unmapped_provided})
        };
        let cm_url = format!("urn:fuzz:trr:{rel}:{i}");
        let cm_r = json!({
            "resourceType": "ConceptMap", "url": cm_url, "version": "1.0", "status": "active",
            "group": [{"source": ua, "target": ub, "element": elems, "unmapped": unmapped}],
        });
        let pick_code = if rng.gen_bool(75, 100) {
            pick(rng, &meta_a).code.as_str()
        } else {
            "UNMAPPED_CODE"
        };
        let mut ps = if !is_r4 && rng.gen_bool(35, 100) {
            vec![
                p_uri("url", &cm_url),
                p_code("targetCode", &pick(rng, &meta_b).code),
                p_uri("targetSystem", &ub),
            ]
        } else {
            let mut v = vec![
                p_uri("url", &cm_url),
                p_uri(if is_r4 { "system" } else { "sourceSystem" }, &ua),
                p_code(if is_r4 { "code" } else { "sourceCode" }, pick_code),
            ];
            if is_r4 && rng.gen_bool(25, 100) {
                v.push(p_bool("reverse", true));
            }
            v
        };
        ps.push(p_res("tx-resource", cm_r));
        ps.push(p_res("tx-resource", cs_a));
        ps.push(p_res("tx-resource", cs_b));
        cases.push(FuzzCase::post(
            next_id(),
            "translate_deep",
            "rand-cm-translate",
            rel,
            "/ConceptMap/$translate",
            params(ps),
        ));
    }

    cases
}

// ---------------------------------------------------------------------------
// 9. editions_advanced_deep
// ---------------------------------------------------------------------------

pub fn gen_editions_advanced_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("edadv-{rel}-{seq:05}")
    };

    // HGVS
    for hcode in [
        "NC_000023.10:g.33038255C>A",
        "NM_004006.2:c.4375C>T",
        "NP_003997.1:p.Arg1459Ter",
        "NOT_A_VALID_HGVS",
    ] {
        cases.push(FuzzCase::get(
            next_id(),
            "editions_advanced_deep",
            "hgvs-vc",
            rel,
            qs(
                "/CodeSystem/$validate-code",
                [("url", HGVS), ("code", hcode)],
            ),
        ));
        cases.push(FuzzCase::get(
            next_id(),
            "editions_advanced_deep",
            "hgvs-lk",
            rel,
            qs("/CodeSystem/$lookup", [("system", HGVS), ("code", hcode)]),
        ));
    }

    // SNOMED ?fhir_vs=refset + advanced ECL
    cases.push(FuzzCase::get(
        next_id(),
        "editions_advanced_deep",
        "sct-imp-refset",
        rel,
        qs(
            "/ValueSet/$expand",
            [
                ("url", format!("{SCT}?fhir_vs=refset")),
                ("count", "5".to_string()),
            ],
        ),
    ));
    let adv_ecls = [
        "<< 64572001 {{ term = \"diabetes\" }}",
        "< 404684003 {{ term = \"heart\", language = en }}",
        "< 404684003 {{ term = wild:\"*fracture*\" }}",
        "< 404684003 {{ typeId = 900000000000003001, term = \"disorder\" }}",
        "< 404684003 {{ C active = true, definitionStatusId = 900000000000073002 }}",
        "<< 73211009 {{ + HISTORY-MIN }}",
        "<< 73211009 {{ + HISTORY-MOD }}",
        "<< 73211009 {{ + HISTORY-MAX }}",
        "< 404684003 : [1..*] 363698007 = << 39057004",
        "< 404684003 : [0..0] 363698007 = << 39057004",
        "(< 404684003 : 363698007 = << 39057004).363698007",
        "< 373873005 : 1142139005 >= #500",
        "<< 64572001 : { 363698007 = << 113331007, 116676008 = << 409774005 }",
        "^ 447562003 {{ M active = true }}",
    ];
    for (idx, expr) in adv_ecls.iter().enumerate() {
        cases.push(FuzzCase::post(
            next_id(),
            "editions_advanced_deep",
            format!("sct-adv-ecl-{idx}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", json!({"resourceType": "ValueSet", "url": format!("urn:fuzz:advecl:{rel}:{idx}"), "status": "active", "compose": {"include": [{"system": SCT, "filter": [{"property": "constraint", "op": "=", "value": expr}]}]}})),
                p_int("count", 5),
            ]),
        ));
    }

    // SNOMED SCG
    let scg_a = "64572001:{363698007=39057004}";
    let scg_b = "64572001:{363698007=80891009}";
    cases.push(FuzzCase::post(next_id(), "editions_advanced_deep", "sct-scg-vc-ecl", rel, "/ValueSet/$validate-code", params(vec![p_res("valueSet", json!({"resourceType": "ValueSet", "url": "urn:fuzz:scg:vs", "status": "active", "compose": {"include": [{"system": SCT, "filter": [{"property": "constraint", "op": "=", "value": "<< 64572001"}]}]}})), p_uri("system", SCT), p_code("code", scg_a)])));
    cases.push(FuzzCase::post(
        next_id(),
        "editions_advanced_deep",
        "sct-scg-subsumes-scg",
        rel,
        "/CodeSystem/$subsumes",
        params(vec![
            p_uri("system", SCT),
            p_code("codeA", scg_a),
            p_code("codeB", scg_b),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "editions_advanced_deep",
        "sct-scg-subsumes-pre",
        rel,
        "/CodeSystem/$subsumes",
        params(vec![
            p_uri("system", SCT),
            p_code("codeA", "64572001"),
            p_code("codeB", scg_a),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "editions_advanced_deep",
        "sct-scg-lookup-props",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_uri("system", SCT),
            p_code("code", scg_a),
            p_code("property", "normalForm"),
            p_code("property", "normalFormTerse"),
            p_code("property", "parent"),
        ]),
    ));

    // LOINC multi-axis, parent/ancestor, LL, LP
    for (sub, flts) in [
        (
            "multi-axis",
            json!([{"property": "SYSTEM", "op": "=", "value": "Ser/Plas"}, {"property": "SCALE_TYP", "op": "=", "value": "Qn"}]),
        ),
        (
            "classtype",
            json!([{"property": "CLASSTYPE", "op": "=", "value": "1"}, {"property": "STATUS", "op": "=", "value": "ACTIVE"}]),
        ),
        (
            "order-obs",
            json!([{"property": "ORDER_OBS", "op": "=", "value": "Observation"}]),
        ),
        (
            "ancestor-lp",
            json!([{"property": "ancestor", "op": "=", "value": "LP7790-1"}]),
        ),
        (
            "parent-lp",
            json!([{"property": "parent", "op": "=", "value": "LP7790-1"}]),
        ),
        (
            "copyright",
            json!([{"property": "copyright", "op": "=", "value": "LOINC"}]),
        ),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            "editions_advanced_deep",
            format!("loinc-{sub}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", json!({"resourceType": "ValueSet", "url": format!("urn:fuzz:loinc:{rel}:{sub}"), "status": "active", "compose": {"include": [{"system": LOINC, "filter": flts}]}})),
                p_int("count", 5),
            ]),
        ));
    }
    cases.push(FuzzCase::get(
        next_id(),
        "editions_advanced_deep",
        "loinc-lp-lookup",
        rel,
        qs(
            "/CodeSystem/$lookup",
            [("system", LOINC), ("code", "LP7790-1")],
        ),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "editions_advanced_deep",
        "loinc-ll-vs",
        rel,
        qs(
            "/ValueSet/$expand",
            [("url", "http://loinc.org/vs/LL360-9"), ("count", "10")],
        ),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "editions_advanced_deep",
        "loinc-lp-vs",
        rel,
        qs(
            "/ValueSet/$expand",
            [("url", "http://loinc.org/vs/LP7790-1"), ("count", "5")],
        ),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "editions_advanced_deep",
        "loinc-subsumes",
        rel,
        qs(
            "/CodeSystem/$subsumes",
            [
                ("system", LOINC),
                ("codeA", "LP7790-1"),
                ("codeB", "2345-7"),
            ],
        ),
    ));

    // ICD-11 postcoord & Foundation parents + NDC 11-digit & multi-valued properties
    cases.push(FuzzCase::get(
        next_id(),
        "editions_advanced_deep",
        "icd11-fnd-parents",
        rel,
        qs(
            "/CodeSystem/$lookup",
            [
                ("system", ICD11_FND),
                ("code", "257068234"),
                ("property", "parent"),
                ("property", "*"),
            ],
        ),
    ));
    cases.push(FuzzCase::get(
        next_id(),
        "editions_advanced_deep",
        "icd11-mms-postcoord",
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
        "editions_advanced_deep",
        "ndc-11digit-props",
        rel,
        qs(
            "/CodeSystem/$lookup",
            [("system", NDC), ("code", "00069315083"), ("property", "*")],
        ),
    ));

    // UNII & OMOP deep
    let unii_ed = first_edition(corpus, UNII);
    if let Some(ed) = unii_ed
        && let Some((uc, _)) = ed.active_codes.first()
    {
        cases.push(FuzzCase::get(
            next_id(),
            "editions_advanced_deep",
            "unii-lookup",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [("system", UNII), ("code", uc.as_str())],
            ),
        ));
        cases.push(FuzzCase::get(
            next_id(),
            "editions_advanced_deep",
            "unii-vc-valid",
            rel,
            qs(
                "/CodeSystem/$validate-code",
                [("url", UNII), ("code", uc.as_str())],
            ),
        ));
        cases.push(FuzzCase::get(
            next_id(),
            "editions_advanced_deep",
            "unii-vc-invalid",
            rel,
            qs(
                "/CodeSystem/$validate-code",
                [("url", UNII), ("code", "ZZZZZZZZZZ")],
            ),
        ));
    }
    let omop_ed = first_edition(corpus, OMOP);
    if let Some(ed) = omop_ed
        && let Some((oc, _)) = ed.active_codes.first()
    {
        cases.push(FuzzCase::get(
            next_id(),
            "editions_advanced_deep",
            "omop-lookup-all",
            rel,
            qs(
                "/CodeSystem/$lookup",
                [("system", OMOP), ("code", oc.as_str()), ("property", "*")],
            ),
        ));
        cases.push(FuzzCase::post(
            next_id(),
            "editions_advanced_deep",
            "omop-domain-paged",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", json!({"resourceType": "ValueSet", "url": "urn:fuzz:omop:dom", "status": "active", "compose": {"include": [{"system": OMOP, "filter": [{"property": "domain", "op": "=", "value": "Condition"}]}]}})),
                p_int("offset", 2),
                p_int("count", 5),
            ]),
        ));
    }

    // Scaled randomized advanced edition cases
    let sct_ed = first_edition(corpus, SCT);
    let loinc_ed = first_edition(corpus, LOINC);
    for i in 0..(5 * scale) {
        match *pick(rng, &["sct_ecl", "loinc_multi", "unii", "omop", "hgvs"]) {
            "sct_ecl" if sct_ed.is_some_and(|e| !e.parent_child.is_empty()) => {
                let ed = sct_ed.unwrap();
                let par = &pick(rng, &ed.parent_child).1;
                let w = ed.words.first().map(String::as_str).unwrap_or("disorder");
                let expr = match rng.gen_range(4) {
                    0 => format!("<< {par} {{{{ term = \"{w}\" }}}}"),
                    1 => format!("<< {par} {{{{ C active = true }}}}"),
                    2 => format!("<< {par} {{{{ + HISTORY-MIN }}}}"),
                    _ => format!("<! {par}"),
                };
                cases.push(FuzzCase::post(
                    next_id(),
                    "editions_advanced_deep",
                    "rand-sct-ecl",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res("valueSet", json!({"resourceType": "ValueSet", "url": format!("urn:fuzz:recl:{rel}:{i}"), "status": "active", "compose": {"include": [{"system": SCT, "filter": [{"property": "constraint", "op": "=", "value": expr}]}]}})),
                        p_int("count", *pick(rng, &[3, 5])),
                    ]),
                ));
            }
            "loinc_multi" if loinc_ed.is_some_and(|e| !e.literal_values.is_empty()) => {
                let ed = loinc_ed.unwrap();
                let props: Vec<&str> = [
                    "SYSTEM",
                    "SCALE_TYP",
                    "CLASS",
                    "CLASSTYPE",
                    "STATUS",
                    "ORDER_OBS",
                ]
                .iter()
                .copied()
                .filter(|p| ed.literal_values.get(*p).is_some_and(|v| !v.is_empty()))
                .collect();
                if props.len() >= 2 {
                    let pair = rng.sample(&props, 2);
                    let p1 = *pair[0];
                    let p2 = *pair[1];
                    let flts = json!([
                        {"property": p1, "op": "=", "value": pick(rng, &ed.literal_values[p1])},
                        {"property": p2, "op": "=", "value": pick(rng, &ed.literal_values[p2])},
                    ]);
                    cases.push(FuzzCase::post(
                        next_id(),
                        "editions_advanced_deep",
                        "rand-loinc-multi",
                        rel,
                        "/ValueSet/$expand",
                        params(vec![
                            p_res("valueSet", json!({"resourceType": "ValueSet", "url": format!("urn:fuzz:rloinc:{rel}:{i}"), "status": "active", "compose": {"include": [{"system": LOINC, "filter": flts}]}})),
                            p_int("count", 5),
                        ]),
                    ));
                } else {
                    cases.push(FuzzCase::get(
                        next_id(),
                        "editions_advanced_deep",
                        "rand-loinc-fb",
                        rel,
                        qs(
                            "/CodeSystem/$lookup",
                            [("system", LOINC), ("code", "2345-7"), ("property", "*")],
                        ),
                    ));
                }
            }
            "unii" if unii_ed.is_some_and(|e| !e.active_codes.is_empty()) => {
                let (uc, ud) = pick(rng, &unii_ed.unwrap().active_codes);
                let disp = if rng.gen_bool(70, 100) {
                    ud.as_str()
                } else {
                    "WRONG"
                };
                cases.push(FuzzCase::get(
                    next_id(),
                    "editions_advanced_deep",
                    "rand-unii-vc",
                    rel,
                    qs(
                        "/CodeSystem/$validate-code",
                        [("url", UNII), ("code", uc.as_str()), ("display", disp)],
                    ),
                ));
            }
            "omop" if omop_ed.is_some_and(|e| !e.active_codes.is_empty()) => {
                let (oc, _) = pick(rng, &omop_ed.unwrap().active_codes);
                cases.push(FuzzCase::get(
                    next_id(),
                    "editions_advanced_deep",
                    "rand-omop-lk",
                    rel,
                    qs(
                        "/CodeSystem/$lookup",
                        [("system", OMOP), ("code", oc.as_str()), ("property", "*")],
                    ),
                ));
            }
            _ => {
                let pos = gen_inclusive(rng, 100, 99_999);
                const BASES: &[&str] = &["A", "C", "G", "T"];
                let pair = rng.sample(BASES, 2);
                let hc = match rng.gen_range(3) {
                    0 => format!("NC_000023.10:g.{pos}{}>{}", pair[0], pair[1]),
                    1 => format!("NM_004006.2:c.{pos}{}>{}", pair[0], pair[1]),
                    _ => format!("INVALID_HGVS_{pos}"),
                };
                cases.push(FuzzCase::get(
                    next_id(),
                    "editions_advanced_deep",
                    "rand-hgvs-vc",
                    rel,
                    qs(
                        "/CodeSystem/$validate-code",
                        [("url", HGVS), ("code", hc.as_str())],
                    ),
                ));
            }
        }
    }

    cases
}

// ---------------------------------------------------------------------------
// 10. inline_cs_deep (depth 3-5 DAGs, multi-parent, cyclic, supplements,
//                     tx-resource, valueset-conceptOrder, itemWeight, draft CS)
// ---------------------------------------------------------------------------

pub fn gen_inline_cs_deep(
    _corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("icsd-{rel}-{seq:05}")
    };

    let cs_dag = rich_cs(
        "urn:fuzz:icsd:dag",
        "1.0",
        "active",
        false,
        None,
        Some("is-a"),
        true,
        false,
    );
    let cs_draft = rich_cs(
        "urn:fuzz:icsd:draft",
        "0.1",
        "draft",
        true,
        None,
        Some("is-a"),
        true,
        false,
    );
    let cs_cycle = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:icsd:cycle",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "hierarchyMeaning": "is-a",
        "property": [
            {"code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code"},
            {"code": "child", "uri": "http://hl7.org/fhir/concept-properties#child", "type": "code"},
        ],
        "concept": [
            {"code": "N1", "display": "Cycle Node 1", "property": [{"code": "parent", "valueCode": "N3"}]},
            {"code": "N2", "display": "Cycle Node 2", "property": [{"code": "parent", "valueCode": "N1"}]},
            {"code": "N3", "display": "Cycle Node 3", "property": [{"code": "parent", "valueCode": "N2"}]},
        ],
    });
    let supp_dag = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:icsd:supp",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:fuzz:icsd:dag",
        "property": [{"code": "band", "uri": "urn:fuzz:prop:band", "type": "code"}],
        "concept": [
            {"code": "L5", "designation": [{"language": "es", "value": "Hoja Profunda"}], "property": [{"code": "band", "valueCode": "deep"}]},
            {"code": "DAG1", "designation": [{"language": "es", "value": "Nodo Compartido"}], "property": [{"code": "band", "valueCode": "shared"}]},
        ],
    });

    // Multi-parent DAG expand, validate, lookup, subsumes
    let vs_dag_all = json!({
        "resourceType": "ValueSet", "url": "urn:fuzz:icsd:vs-dag", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:icsd:dag"}]},
    });
    cases.push(FuzzCase::post(
        next_id(),
        "inline_cs_deep",
        "dag-expand-nested",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_dag_all.clone()),
            p_res("tx-resource", cs_dag.clone()),
            p_res("tx-resource", supp_dag.clone()),
            p_canon("useSupplement", "urn:fuzz:icsd:supp"),
            p_bool("excludeNested", false),
            p_bool("includeDesignations", true),
            p_code("property", "*"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "inline_cs_deep",
        "dag-expand-flat-active",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_dag_all),
            p_res("tx-resource", cs_dag.clone()),
            p_bool("excludeNested", true),
            p_bool("activeOnly", true),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "inline_cs_deep",
        "dag-subsumes-p1",
        rel,
        "/CodeSystem/$subsumes",
        params(vec![
            p_uri("system", "urn:fuzz:icsd:dag"),
            p_code("codeA", "A"),
            p_code("codeB", "DAG1"),
            p_res("tx-resource", cs_dag.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "inline_cs_deep",
        "dag-subsumes-p2",
        rel,
        "/CodeSystem/$subsumes",
        params(vec![
            p_uri("system", "urn:fuzz:icsd:dag"),
            p_code("codeA", "B"),
            p_code("codeB", "DAG1"),
            p_res("tx-resource", cs_dag.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "inline_cs_deep",
        "dag-lookup-supp",
        rel,
        "/CodeSystem/$lookup",
        params(vec![
            p_uri("system", "urn:fuzz:icsd:dag"),
            p_code("code", "L5"),
            p_code("displayLanguage", "es"),
            p_code("property", "*"),
            p_res("tx-resource", cs_dag.clone()),
            p_res("tx-resource", supp_dag.clone()),
            p_canon("useSupplement", "urn:fuzz:icsd:supp"),
        ]),
    ));

    // Cyclic parent/child CS expand & subsumes
    let vs_cyc = json!({
        "resourceType": "ValueSet", "url": "urn:fuzz:icsd:vs-cyc", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:icsd:cycle", "filter": [{"property": "concept", "op": "is-a", "value": "N1"}]}]},
    });
    cases.push(FuzzCase::post(
        next_id(),
        "inline_cs_deep",
        "cycle-expand-isa",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_cyc),
            p_res("tx-resource", cs_cycle.clone()),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "inline_cs_deep",
        "cycle-subsumes",
        rel,
        "/CodeSystem/$subsumes",
        params(vec![
            p_uri("system", "urn:fuzz:icsd:cycle"),
            p_code("codeA", "N1"),
            p_code("codeB", "N3"),
            p_res("tx-resource", cs_cycle),
        ]),
    ));

    // Draft CS + valueset-conceptOrder + itemWeight
    let vs_draft_ord = json!({
        "resourceType": "ValueSet", "url": "urn:fuzz:icsd:vs-draft-ord", "status": "draft",
        "compose": {"include": [{
            "system": "urn:fuzz:icsd:draft",
            "concept": [
                {"code": "L5", "extension": [
                    {"url": "http://hl7.org/fhir/StructureDefinition/valueset-conceptOrder", "valueInteger": 1},
                    {"url": "http://hl7.org/fhir/StructureDefinition/itemWeight", "valueDecimal": 9.25},
                ]},
                {"code": "A1", "extension": [
                    {"url": "http://hl7.org/fhir/StructureDefinition/valueset-conceptOrder", "valueInteger": 2},
                    {"url": "http://hl7.org/fhir/StructureDefinition/itemWeight", "valueDecimal": 4.5},
                ]},
                {"code": "DAG1", "extension": [
                    {"url": "http://hl7.org/fhir/StructureDefinition/valueset-conceptOrder", "valueInteger": 3},
                ]},
            ],
        }]},
    });
    cases.push(FuzzCase::post(
        next_id(),
        "inline_cs_deep",
        "draft-order-expand",
        rel,
        "/ValueSet/$expand",
        params(vec![
            p_res("valueSet", vs_draft_ord.clone()),
            p_res("tx-resource", cs_draft.clone()),
            p_code("property", "*"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "inline_cs_deep",
        "draft-order-vc",
        rel,
        "/ValueSet/$validate-code",
        params(vec![
            p_res("valueSet", vs_draft_ord),
            p_uri("system", "urn:fuzz:icsd:draft"),
            p_code("code", "L5"),
            p_res("tx-resource", cs_draft),
        ]),
    ));

    // Scaled randomized deep inline CS DAGs
    for i in 0..(6 * scale) {
        let (mut cs, meta) = synth_inline_cs(rng, &format!("icsd-{rel}-{i}"));
        cs.as_object_mut()
            .unwrap()
            .insert("content".into(), json!("complete"));
        if meta.is_empty() {
            continue;
        }
        let cs_url = val_str(&cs, "url").unwrap_or("urn:fuzz:cs").to_string();
        let supp = synth_supplement(rng, &cs, &meta, &format!("icsd-{rel}-{i}"));
        let supp_url = val_str(&supp, "url").unwrap_or("urn:fuzz:supp").to_string();
        let vs = json!({
            "resourceType": "ValueSet", "url": format!("urn:fuzz:icsd:rvs:{rel}:{i}"), "status": "active",
            "compose": {"include": [{"system": cs_url}]},
        });
        cases.push(FuzzCase::post(
            next_id(),
            "inline_cs_deep",
            "rand-dag-expand",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs),
                p_res("tx-resource", cs),
                p_res("tx-resource", supp),
                p_canon("useSupplement", supp_url),
                p_bool("excludeNested", rng.gen_bool(1, 2)),
                p_bool("activeOnly", rng.gen_bool(1, 2)),
                p_code("property", "*"),
            ]),
        ));
    }

    cases
}

// ---------------------------------------------------------------------------
// 11. compose_trees_deep (recursive compose/include/exclude/valueSet intersections,
//                         lockedDate, system-version, force-/check-system-version)
// ---------------------------------------------------------------------------

pub fn gen_compose_trees_deep(
    _corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("ctree-{rel}-{seq:05}")
    };

    let cs_v1 = rich_cs(
        "urn:fuzz:ctree:cs",
        "1.0",
        "active",
        false,
        None,
        Some("is-a"),
        true,
        false,
    );
    let cs_v2 = rich_cs(
        "urn:fuzz:ctree:cs",
        "2.0",
        "active",
        false,
        None,
        Some("is-a"),
        true,
        false,
    );
    let vs_g1 = json!({"resourceType": "ValueSet", "url": "urn:fuzz:ctree:g1", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:ctree:cs", "filter": [{"property": "group", "op": "=", "value": "g1"}]}]}});
    let vs_g2 = json!({"resourceType": "ValueSet", "url": "urn:fuzz:ctree:g2", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:ctree:cs", "filter": [{"property": "group", "op": "=", "value": "g2"}]}]}});
    let vs_act = json!({"resourceType": "ValueSet", "url": "urn:fuzz:ctree:act", "version": "1.0", "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:ctree:cs"}], "exclude": [{"system": "urn:fuzz:ctree:cs", "filter": [{"property": "inactive", "op": "=", "value": "true"}]}]}});
    let vs_inter = json!({"resourceType": "ValueSet", "url": "urn:fuzz:ctree:inter", "version": "1.0", "status": "active",
        "compose": {"include": [{"valueSet": ["urn:fuzz:ctree:g1", "urn:fuzz:ctree:act"]}],
                    "exclude": [{"valueSet": ["urn:fuzz:ctree:g2"]}]}});
    let vs_locked = json!({"resourceType": "ValueSet", "url": "urn:fuzz:ctree:locked", "version": "1.0", "status": "active",
        "compose": {"lockedDate": "2025-06-01", "include": [{"valueSet": ["urn:fuzz:ctree:g1"]}]}});

    let base_tx = |extra: Vec<Value>| -> Value {
        let mut ps = extra;
        ps.push(p_res("tx-resource", cs_v1.clone()));
        ps.push(p_res("tx-resource", cs_v2.clone()));
        ps.push(p_res("tx-resource", vs_g1.clone()));
        ps.push(p_res("tx-resource", vs_g2.clone()));
        ps.push(p_res("tx-resource", vs_act.clone()));
        params(ps)
    };

    for (sub, rule, val) in [
        ("sys-ver-1", "system-version", "urn:fuzz:ctree:cs|1.0"),
        ("sys-ver-2", "system-version", "urn:fuzz:ctree:cs|2.0"),
        (
            "force-sys-ver-2",
            "force-system-version",
            "urn:fuzz:ctree:cs|2.0",
        ),
        (
            "check-sys-ver-1",
            "check-system-version",
            "urn:fuzz:ctree:cs|1.0",
        ),
        (
            "check-sys-ver-bad",
            "check-system-version",
            "urn:fuzz:ctree:cs|9.9",
        ),
        (
            "default-vs-ver",
            "default-valueset-version",
            "urn:fuzz:ctree:g1|1.0",
        ),
        (
            "force-vs-ver",
            "force-valueset-version",
            "urn:fuzz:ctree:g1|1.0",
        ),
        (
            "check-vs-ver-bad",
            "check-valueset-version",
            "urn:fuzz:ctree:g1|9.9",
        ),
    ] {
        cases.push(FuzzCase::post(
            next_id(),
            "compose_trees_deep",
            sub,
            rel,
            "/ValueSet/$expand",
            base_tx(vec![
                p_res("valueSet", vs_inter.clone()),
                p_canon(rule, val),
            ]),
        ));
    }

    cases.push(FuzzCase::post(
        next_id(),
        "compose_trees_deep",
        "locked-date-nested",
        rel,
        "/ValueSet/$expand",
        base_tx(vec![p_res("valueSet", vs_locked.clone())]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "compose_trees_deep",
        "locked-date-vc",
        rel,
        "/ValueSet/$validate-code",
        base_tx(vec![
            p_res("valueSet", vs_locked),
            p_uri("system", "urn:fuzz:ctree:cs"),
            p_code("code", "A1"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "compose_trees_deep",
        "inter-vc-in",
        rel,
        "/ValueSet/$validate-code",
        base_tx(vec![
            p_res("valueSet", vs_inter.clone()),
            p_uri("system", "urn:fuzz:ctree:cs"),
            p_code("code", "A1"),
            p_canon("force-system-version", "urn:fuzz:ctree:cs|2.0"),
        ]),
    ));
    cases.push(FuzzCase::post(
        next_id(),
        "compose_trees_deep",
        "inter-vc-excluded",
        rel,
        "/ValueSet/$validate-code",
        base_tx(vec![
            p_res("valueSet", vs_inter),
            p_uri("system", "urn:fuzz:ctree:cs"),
            p_code("code", "A2"),
        ]),
    ));

    // Scaled randomized multi-level compose trees with version pins
    for i in 0..(6 * scale) {
        let (mut cs, meta) = synth_inline_cs(rng, &format!("ctr-{rel}-{i}"));
        cs.as_object_mut()
            .unwrap()
            .insert("content".into(), json!("complete"));
        if meta.len() < 2 {
            continue;
        }
        let cs_url = val_str(&cs, "url").unwrap_or("urn:fuzz:cs").to_string();
        let cs_ver = val_str(&cs, "version").map(str::to_string);
        let codes: Vec<&str> = meta.iter().map(|m| m.code.as_str()).collect();
        let k1 = gen_inclusive(rng, 1, codes.len());
        let k2 = gen_inclusive(rng, 1, codes.len());
        let va = json!({
            "resourceType": "ValueSet", "url": format!("urn:fuzz:ctr:{rel}:{i}:a"), "version": "1.0", "status": "active",
            "compose": {"include": [{"system": cs_url, "concept": rng.sample(&codes, k1).into_iter().map(|c| json!({"code": c})).collect::<Vec<_>>()}]},
        });
        let vb = json!({
            "resourceType": "ValueSet", "url": format!("urn:fuzz:ctr:{rel}:{i}:b"), "version": "1.0", "status": "active",
            "compose": {"include": [{"system": cs_url, "concept": rng.sample(&codes, k2).into_iter().map(|c| json!({"code": c})).collect::<Vec<_>>()}]},
        });
        let vc = json!({
            "resourceType": "ValueSet", "url": format!("urn:fuzz:ctr:{rel}:{i}:c"), "version": "1.0", "status": "active",
            "compose": {
                "include": [{"valueSet": [format!("urn:fuzz:ctr:{rel}:{i}:a"), format!("urn:fuzz:ctr:{rel}:{i}:b")]}],
                "exclude": [{"system": cs_url, "concept": [{"code": codes[0]}]}],
            },
        });
        let mut ps = vec![
            p_res("valueSet", vc),
            p_res("tx-resource", cs),
            p_res("tx-resource", va),
            p_res("tx-resource", vb),
        ];
        if let Some(ref v) = cs_ver
            && rng.gen_bool(50, 100)
        {
            let rule = *pick(
                rng,
                &[
                    "system-version",
                    "force-system-version",
                    "check-system-version",
                ],
            );
            ps.push(p_canon(rule, format!("{cs_url}|{v}")));
        }
        cases.push(FuzzCase::post(
            next_id(),
            "compose_trees_deep",
            "rand-compose-tree",
            rel,
            "/ValueSet/$expand",
            params(ps),
        ));
    }

    cases
}
