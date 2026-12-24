//! Seeded differential fuzzing generator for Multilingual i18n & Deep Procedural Providers
//! (`i18n_procedural_deep`, alias `i18np`).
//!
//! Targets two high-surface subsystems of `fhirsmith-next`:
//! - **Part A — Multilingual i18n (`src/engine/messages.rs`)**: exercises all major error, warning,
//!   and informational message families across `$validate-code`, `$expand`, `$lookup`, `$translate`,
//!   and `$subsumes` under 15+ `Accept-Language` locales (`de`, `es`, `fr`, `nl`, `pt`, `ar`, `ja`,
//!   `zh`, `da`, `it`, `nb`, `pl`, `ru`, `sv`, `tl`), weighted quality lists
//!   (`nl-NL, de;q=0.8, fr;q=0.5`), `Content-Language` fallback, and `displayLanguage` combinations.
//! - **Part B — Deep Procedural & Finite Providers (`src/procedural.rs`, `src/finite.rs`,
//!   `src/finite_geography.rs`)**: deep UCUM (compound arithmetic, annotations, special units,
//!   invalid syntax, `$lookup`/`$validate-code`/`$subsumes`/`$expand`), BCP-47 (grandfathered tags,
//!   extensions, private-use, script+region+variant, deprecated, invalid tags, facet filters),
//!   BCP-13 (quoted params, wildcards, invalid MIME, filters), ISO-3166 (alpha-2/3/numeric,
//!   inactive, user-assigned, `-2` subdivisions), ISO-4217 (`decimals`, retired/withdrawn),
//!   RFC 3986 URIs (`urn:oid`, `urn:uuid`, invalid), USPS US States, and UN M49 Area Codes.

use serde_json::{Value, json};

use crate::types::{FuzzCase, FuzzCorpus, Rng};

use super::{
    ADMIN_GENDER, ADMIN_GENDER_VS, BCP47, EXT_VS_SUPP, EXT_VS_UNCLOSED, ISO3166, ISO4217,
    LANGUAGES_VS, M49, MIME, SCT, UCUM, URI_SYS, USPS, first_edition, p_bool, p_canon_rel, p_cc,
    p_code, p_coding, p_int, p_res, p_str, p_uri, params, pick, qs, rand_tok,
};

pub const FAM: &str = "i18n_procedural_deep";
pub const ALIAS: &str = "i18np";

const ISO3166_2: &str = "urn:iso:std:iso:3166:-2";
const UCUM_COMMON_VS: &str = "http://hl7.org/fhir/ValueSet/ucum-common";

/// 15+ target locales plus weighted quality-factor lists covering bundled & unbundled languages.
const I18N_LOCALES: &[&str] = &[
    "de",
    "es",
    "fr",
    "nl",
    "pt",
    "ar",
    "ja",
    "zh",
    "da",
    "it",
    "nb",
    "pl",
    "ru",
    "sv",
    "tl",
    "nl-NL, de;q=0.8, fr;q=0.5",
    "es-MX;q=0.9, pt-BR;q=0.7, ar;q=0.3",
    "ja-JP, zh-CN;q=0.8, tl;q=0.4",
    "de-AT;q=0.9, nl;q=0.6, en;q=0.2",
    "en-GB;q=0.2, nl;q=0.9",
    "fr-CA;q=0.5, nl;q=0.9, de;q=0.7",
    "sv-SE;q=0.9, nb;q=0.8, da;q=0.7",
    "pl-PL, ru;q=0.6, it;q=0.4",
];

/// Simple single-tag locales safe for `displayLanguage` parameter values.
const DISPLAY_LANGS: &[&str] = &[
    "de", "es", "fr", "nl", "pt", "ar", "ja", "zh", "da", "it", "nb", "pl", "ru", "sv", "tl",
    "nl-NL", "de-DE", "es-ES", "fr-FR", "pt-BR",
];

fn with_lang_header(case: FuzzCase, locale: &str, use_content_lang_fallback: bool) -> FuzzCase {
    if use_content_lang_fallback {
        case.with_header("Content-Language", locale)
    } else {
        case.with_header("Accept-Language", locale)
    }
}

/// Build an inline CodeSystem tailored for i18n validation scenarios (single-choice display,
/// multi-choice display, no-display code, inactive code, abstract code, case-insensitive option,
/// draft/retired/experimental metadata, versionNeeded).
#[allow(clippy::too_many_arguments)]
fn i18n_test_cs(
    url: &str,
    version: &str,
    status: &str,
    experimental: bool,
    content: &str,
    case_sensitive: bool,
    version_needed: bool,
    hierarchy_meaning: Option<&str>,
) -> Value {
    let mut cs = serde_json::Map::new();
    cs.insert("resourceType".into(), json!("CodeSystem"));
    cs.insert(
        "id".into(),
        json!(url.rsplit(':').next().unwrap_or("i18n-cs")),
    );
    cs.insert("url".into(), json!(url));
    cs.insert("version".into(), json!(version));
    cs.insert("status".into(), json!(status));
    if experimental {
        cs.insert("experimental".into(), json!(true));
    }
    cs.insert("content".into(), json!(content));
    cs.insert("caseSensitive".into(), json!(case_sensitive));
    if version_needed {
        cs.insert("versionNeeded".into(), json!(true));
    }
    if let Some(hm) = hierarchy_meaning {
        cs.insert("hierarchyMeaning".into(), json!(hm));
    }
    cs.insert("language".into(), json!("en"));
    cs.insert(
        "property".into(),
        json!([
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
            {"code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean"},
            {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"},
            {"code": "deprecated", "uri": "http://hl7.org/fhir/concept-properties#deprecated", "type": "boolean"},
        ]),
    );
    cs.insert(
        "concept".into(),
        json!([
            {
                "code": "ONE",
                "display": "Single Display",
                "designation": [
                    {"language": "de", "value": "Einzelanzeige"}
                ]
            },
            {
                "code": "MULTI",
                "display": "Primary Display",
                "designation": [
                    {"language": "en", "value": "Alternate Display"},
                    {"language": "en", "value": "Third Display"},
                    {"language": "de", "value": "Mehrfachanzeige"}
                ]
            },
            {
                "code": "NODISP"
            },
            {
                "code": "INACT",
                "display": "Retired Concept",
                "property": [
                    {"code": "inactive", "valueBoolean": true},
                    {"code": "status", "valueCode": "retired"}
                ]
            },
            {
                "code": "DEPR",
                "display": "Deprecated Concept",
                "property": [
                    {"code": "status", "valueCode": "deprecated"},
                    {"code": "deprecated", "valueBoolean": true}
                ]
            },
            {
                "code": "ABS",
                "display": "Abstract Root",
                "property": [
                    {"code": "notSelectable", "valueBoolean": true}
                ],
                "concept": [
                    {"code": "LEAF", "display": "Concrete Leaf"}
                ]
            }
        ]),
    );
    Value::Object(cs)
}

fn i18n_vs(
    url: &str,
    status: &str,
    experimental: bool,
    includes: Value,
    extra_ext: Option<Value>,
) -> Value {
    let mut vs = serde_json::Map::new();
    vs.insert("resourceType".into(), json!("ValueSet"));
    vs.insert("url".into(), json!(url));
    vs.insert("version".into(), json!("1.0.0"));
    vs.insert("status".into(), json!(status));
    if experimental {
        vs.insert("experimental".into(), json!(true));
    }
    if let Some(ext) = extra_ext {
        vs.insert("extension".into(), ext);
    }
    vs.insert("compose".into(), json!({ "include": includes }));
    Value::Object(vs)
}

// ---------------------------------------------------------------------------
// Part A — Multilingual i18n (`Accept-Language` x all message families)
// ---------------------------------------------------------------------------

fn gen_i18n_part(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    let sct_ed = first_edition(corpus, SCT);

    // Ensure every single locale in I18N_LOCALES is hit deterministically even at scale=1,
    // cycling across distinct message families so scale=1 already covers all 23 locales!
    for (idx, &locale) in I18N_LOCALES.iter().enumerate() {
        let tok = rand_tok(rng);
        let disp_lang =
            DISPLAY_LANGS[(idx + rng.gen_range(DISPLAY_LANGS.len())) % DISPLAY_LANGS.len()];
        let use_cl = idx % 7 == 6; // periodically test Content-Language fallback
        let cs_url = format!("urn:i18np:cs:{tok}:{idx}");
        let cs = i18n_test_cs(
            &cs_url,
            "1.0.0",
            "active",
            false,
            "complete",
            true,
            false,
            Some("is-a"),
        );

        let scenario = idx % 12;
        let case = match scenario {
            // 0: Wrong display with NO valid display for requested language + lenient toggle
            // (The exact family that surfaced the Dutch `{4}` placeholder leak!)
            0 => {
                let lenient = rng.gen_bool(1, 2);
                FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("i18n-vc-nolang-display-lenient-{lenient}"),
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", &cs_url),
                        p_code("code", "ONE"),
                        p_str("display", format!("Wrong Display {tok}")),
                        p_code("displayLanguage", disp_lang),
                        p_bool("lenient-display-validation", lenient),
                        p_res("tx-resource", cs),
                    ]),
                )
            }
            // 1: Wrong display with 1 choice (English display requested, wrong text supplied)
            1 => FuzzCase::post(
                next_id(),
                FAM,
                "i18n-vc-wrong-display-one",
                rel,
                "/CodeSystem/$validate-code",
                params(vec![
                    p_uri("url", &cs_url),
                    p_code("code", "ONE"),
                    p_str("display", format!("Bogus One {tok}")),
                    p_code("displayLanguage", "en"),
                    p_res("tx-resource", cs),
                ]),
            ),
            // 2: Wrong display with 2+ choices (MULTI has 3 English displays)
            2 => FuzzCase::post(
                next_id(),
                FAM,
                "i18n-vc-wrong-display-other",
                rel,
                "/CodeSystem/$validate-code",
                params(vec![
                    p_uri("url", &cs_url),
                    p_code("code", "MULTI"),
                    p_str("display", format!("Bogus Multi {tok}")),
                    p_code("displayLanguage", "en"),
                    p_res("tx-resource", cs),
                ]),
            ),
            // 3: Whitespace-only display mismatch + NO_KNOWN_DISPLAY
            3 => {
                let (code, disp, sub) = if rng.gen_bool(1, 2) {
                    ("ONE", "Single  Display ", "i18n-vc-ws-display")
                } else {
                    ("NODISP", "Unexpected Display", "i18n-vc-no-known-display")
                };
                FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", &cs_url),
                        p_code("code", code),
                        p_str("display", disp),
                        p_res("tx-resource", cs),
                    ]),
                )
            }
            // 4: Unknown code in CS (and in ValueSet)
            4 => {
                if rng.gen_bool(1, 2) {
                    FuzzCase::post(
                        next_id(),
                        FAM,
                        "i18n-vc-unknown-code-cs",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &cs_url),
                            p_code("code", format!("NO_SUCH_{tok}")),
                            p_res("tx-resource", cs),
                        ]),
                    )
                } else {
                    let vs_url = format!("urn:i18np:vs:{tok}:{idx}");
                    let vs = i18n_vs(
                        &vs_url,
                        "active",
                        false,
                        json!([{"system": cs_url, "concept": [{"code": "ONE"}]}]),
                        None,
                    );
                    FuzzCase::post(
                        next_id(),
                        FAM,
                        "i18n-vc-code-not-in-vs",
                        rel,
                        "/ValueSet/$validate-code",
                        params(vec![
                            p_uri("url", &vs_url),
                            p_uri("system", &cs_url),
                            p_code("code", "LEAF"),
                            p_res("tx-resource", cs),
                            p_res("tx-resource", vs),
                        ]),
                    )
                }
            }
            // 5: Inactive & deprecated code warnings
            5 => {
                let code = if rng.gen_bool(1, 2) { "INACT" } else { "DEPR" };
                FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("i18n-vc-inactive-{code}"),
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", &cs_url),
                        p_code("code", code),
                        p_res("tx-resource", cs),
                    ]),
                )
            }
            // 6: Abstract code not allowed (`abstract=false`)
            6 => FuzzCase::post(
                next_id(),
                FAM,
                "i18n-vc-abstract-not-allowed",
                rel,
                "/CodeSystem/$validate-code",
                params(vec![
                    p_uri("url", &cs_url),
                    p_code("code", "ABS"),
                    p_bool("abstract", false),
                    p_res("tx-resource", cs),
                ]),
            ),
            // 7: Draft / experimental / retired CS & VS status warnings
            7 => {
                let (st, exp) = *pick(
                    rng,
                    &[("draft", false), ("retired", false), ("active", true)],
                );
                let cs_st = i18n_test_cs(&cs_url, "1.0.0", st, exp, "complete", true, false, None);
                let vs_url = format!("urn:i18np:vs-st:{tok}:{idx}");
                let vs_st = i18n_vs(&vs_url, st, exp, json!([{"system": cs_url}]), None);
                FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("i18n-vc-status-{st}-exp-{exp}"),
                    rel,
                    "/ValueSet/$validate-code",
                    params(vec![
                        p_uri("url", &vs_url),
                        p_uri("system", &cs_url),
                        p_code("code", "ONE"),
                        p_res("tx-resource", cs_st),
                        p_res("tx-resource", vs_st),
                    ]),
                )
            }
            // 8: Unknown CodeSystem & wrong CS version (`VALUESET_VERSION_CHECK` / `UNKNOWN_CODESYSTEM_VERSION`)
            8 => {
                if rng.gen_bool(1, 2) {
                    FuzzCase::post(
                        next_id(),
                        FAM,
                        "i18n-vc-unknown-cs",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", format!("urn:i18np:missing-cs:{tok}")),
                            p_code("code", "X1"),
                        ]),
                    )
                } else {
                    let vs_url = format!("urn:i18np:vs-ver:{tok}:{idx}");
                    let vs = i18n_vs(
                        &vs_url,
                        "active",
                        false,
                        json!([{"system": cs_url, "version": "9.9.9"}]),
                        None,
                    );
                    FuzzCase::post(
                        next_id(),
                        FAM,
                        "i18n-vc-version-mismatch",
                        rel,
                        "/ValueSet/$validate-code",
                        params(vec![
                            p_uri("url", &vs_url),
                            p_uri("system", &cs_url),
                            p_str("version", "1.0.0"),
                            p_code("code", "ONE"),
                            p_res("tx-resource", cs),
                            p_res("tx-resource", vs),
                        ]),
                    )
                }
            }
            // 9: Missing required supplement on ValueSet
            9 => {
                let vs_url = format!("urn:i18np:vs-supp:{tok}:{idx}");
                let supp_ext = if rel.eq_ignore_ascii_case("r3") {
                    json!([{
                        "url": EXT_VS_SUPP,
                        "valueUri": format!("urn:i18np:missing-supp:{tok}")
                    }])
                } else {
                    json!([{
                        "url": EXT_VS_SUPP,
                        "valueCanonical": format!("urn:i18np:missing-supp:{tok}")
                    }])
                };
                let vs = i18n_vs(
                    &vs_url,
                    "active",
                    false,
                    json!([{"system": cs_url}]),
                    Some(supp_ext),
                );
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-vc-missing-supplement",
                    rel,
                    "/ValueSet/$validate-code",
                    params(vec![
                        p_uri("url", &vs_url),
                        p_uri("system", &cs_url),
                        p_code("code", "ONE"),
                        p_res("tx-resource", cs),
                        p_res("tx-resource", vs),
                    ]),
                )
            }
            // 10: CodeableConcept partial match / no match / missing system
            10 => {
                let cc = match rng.gen_range(3) {
                    0 => json!({
                        "coding": [
                            {"system": ADMIN_GENDER, "code": "male", "display": "Male"},
                            {"system": ADMIN_GENDER, "code": format!("bad-{tok}")}
                        ],
                        "text": "Partial match test"
                    }),
                    1 => json!({
                        "coding": [
                            {"system": ADMIN_GENDER, "code": format!("bad1-{tok}")},
                            {"system": ADMIN_GENDER, "code": format!("bad2-{tok}")}
                        ]
                    }),
                    _ => json!({
                        "coding": [
                            {"code": "male"}
                        ]
                    }),
                };
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-vc-codeable-concept",
                    rel,
                    "/ValueSet/$validate-code",
                    params(vec![
                        p_uri("url", ADMIN_GENDER_VS),
                        p_cc("codeableConcept", cc),
                    ]),
                )
            }
            // 11: inferSystem ambiguous vs missing
            _ => {
                let cs2_url = format!("urn:i18np:cs2:{tok}:{idx}");
                let cs2 = i18n_test_cs(
                    &cs2_url, "1.0.0", "active", false, "complete", true, false, None,
                );
                let vs_url = format!("urn:i18np:vs-infer:{tok}:{idx}");
                let vs = i18n_vs(
                    &vs_url,
                    "active",
                    false,
                    json!([{"system": cs_url}, {"system": cs2_url}]),
                    None,
                );
                let code = if rng.gen_bool(1, 2) {
                    "ONE".to_string()
                } else {
                    format!("MISSING_{tok}")
                };
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-vc-infer-system",
                    rel,
                    "/ValueSet/$validate-code",
                    params(vec![
                        p_uri("url", &vs_url),
                        p_code("code", code),
                        p_bool("inferSystem", true),
                        p_res("tx-resource", cs),
                        p_res("tx-resource", cs2),
                        p_res("tx-resource", vs),
                    ]),
                )
            }
        };
        cases.push(with_lang_header(case, locale, use_cl));
    }

    // Scale-driven sweep across ALL 5 operations under non-English Accept-Language
    for iter in 0..scale {
        let tok = rand_tok(rng);

        // A1: Fragment CS, case-insensitive CODE_CASE_DIFFERENCE, versionNeeded, relative system
        {
            let loc = *pick(rng, I18N_LOCALES);
            let frag_url = format!("urn:i18np:frag:{tok}:{iter}");
            let frag_cs = i18n_test_cs(
                &frag_url, "2.0.0", "active", false, "fragment", false, true, None,
            );
            // Unknown code in fragment
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-vc-fragment-unknown",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", &frag_url),
                        p_code("code", format!("FRAG_UNK_{tok}")),
                        p_res("tx-resource", frag_cs.clone()),
                    ]),
                ),
                loc,
                false,
            ));
            // Case difference on caseSensitive=false CS
            let loc2 = *pick(rng, I18N_LOCALES);
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-vc-case-diff",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", &frag_url),
                        p_code("code", "one"),
                        p_res("tx-resource", frag_cs),
                    ]),
                ),
                loc2,
                false,
            ));
            // Relative system URI error
            let loc3 = *pick(rng, I18N_LOCALES);
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-vc-relative-system",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", "CodeSystem/relative-not-absolute"),
                        p_code("code", "A"),
                    ]),
                ),
                loc3,
                false,
            ));
        }

        // A2: Real SNOMED unknown code + wrong display under non-English Accept-Language (when SCT loaded)
        if let Some(sct) = sct_ed {
            let loc = *pick(rng, I18N_LOCALES);
            let disp_lang = *pick(rng, DISPLAY_LANGS);
            let code: &str = if !sct.active_codes.is_empty() {
                pick(rng, &sct.active_codes).0.as_str()
            } else {
                "404684003"
            };
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-vc-sct-wrong-display-nolang",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", SCT),
                        p_code("code", code),
                        p_str("display", format!("Wrong SNOMED Display {tok}")),
                        p_code("displayLanguage", disp_lang),
                        p_bool("lenient-display-validation", rng.gen_bool(1, 2)),
                    ]),
                ),
                loc,
                false,
            ));
            let loc2 = *pick(rng, I18N_LOCALES);
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-vc-sct-unknown-code",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", SCT),
                        p_code("code", format!("99999999{:04}", rng.gen_range(9999))),
                    ]),
                ),
                loc2,
                false,
            ));
        }

        // A3: `$expand` error/warning families under non-English Accept-Language
        {
            // Unknown VS
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-expand-unknown-vs",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![p_uri(
                        "url",
                        format!("urn:i18np:missing-vs:{tok}:{iter}"),
                    )]),
                ),
                pick(rng, I18N_LOCALES),
                false,
            ));

            // Unknown CS in compose
            let vs_unk_cs = i18n_vs(
                &format!("urn:i18np:exp-unkcs:{tok}:{iter}"),
                "active",
                false,
                json!([{"system": format!("urn:i18np:nosuch-cs:{tok}")}]),
                None,
            );
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-expand-unknown-cs",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![p_res("valueSet", vs_unk_cs)]),
                ),
                pick(rng, I18N_LOCALES),
                false,
            ));

            // Bad filter property / op / value
            let vs_bad_filter = i18n_vs(
                &format!("urn:i18np:exp-badf:{tok}:{iter}"),
                "active",
                false,
                json!([{
                    "system": BCP47,
                    "filter": [{"property": "region", "op": "exists", "value": "not-a-bool"}]
                }]),
                None,
            );
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-expand-bad-filter",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![p_res("valueSet", vs_bad_filter)]),
                ),
                pick(rng, I18N_LOCALES),
                false,
            ));

            // Unclosed / non-enumerable / too-costly
            let vs_unclosed = i18n_vs(
                &format!("urn:i18np:exp-unclosed:{tok}:{iter}"),
                "active",
                false,
                json!([{"system": URI_SYS}]),
                Some(json!([{"url": EXT_VS_UNCLOSED, "valueBoolean": true}])),
            );
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-expand-non-enumerable",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![p_res("valueSet", vs_unclosed)]),
                ),
                pick(rng, I18N_LOCALES),
                false,
            ));

            // Invalid offset / count type or value
            let bad_param = if rng.gen_bool(1, 2) {
                p_str("count", "not-an-int")
            } else {
                p_int("offset", -5)
            };
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-expand-bad-paging-param",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![p_uri("url", ADMIN_GENDER_VS), bad_param]),
                ),
                pick(rng, I18N_LOCALES),
                false,
            ));

            // Invalid regex filter
            let vs_bad_re = i18n_vs(
                &format!("urn:i18np:exp-badre:{tok}:{iter}"),
                "active",
                false,
                json!([{
                    "system": ISO3166,
                    "filter": [{"property": "code", "op": "regex", "value": "[unclosed(regex"}]
                }]),
                None,
            );
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-expand-invalid-regex",
                    rel,
                    "/ValueSet/$expand",
                    params(vec![p_res("valueSet", vs_bad_re)]),
                ),
                pick(rng, I18N_LOCALES),
                false,
            ));

            // Invalid VCL expression
            cases.push(with_lang_header(
                FuzzCase::get(
                    next_id(),
                    FAM,
                    "i18n-expand-invalid-vcl",
                    rel,
                    qs(
                        "/ValueSet/$expand",
                        [("url", "http://fhir.org/VCL?v1=(((invalid")],
                    ),
                ),
                pick(rng, I18N_LOCALES),
                false,
            ));

            // Invalid SNOMED ECL expression (when SNOMED loaded)
            if sct_ed.is_some() {
                let vs_bad_ecl = i18n_vs(
                    &format!("urn:i18np:exp-badecl:{tok}:{iter}"),
                    "active",
                    false,
                    json!([{
                        "system": SCT,
                        "filter": [{"property": "constraint", "op": "=", "value": "<< 404684003 AND ((("}]
                    }]),
                    None,
                );
                cases.push(with_lang_header(
                    FuzzCase::post(
                        next_id(),
                        FAM,
                        "i18n-expand-invalid-ecl",
                        rel,
                        "/ValueSet/$expand",
                        params(vec![p_res("valueSet", vs_bad_ecl), p_int("count", 5)]),
                    ),
                    pick(rng, I18N_LOCALES),
                    false,
                ));
            }
        }

        // A4: `$lookup` errors under non-English Accept-Language
        {
            // Unknown code
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-lookup-unknown-code",
                    rel,
                    "/CodeSystem/$lookup",
                    params(vec![
                        p_uri("system", ADMIN_GENDER),
                        p_code("code", format!("no-gender-{tok}")),
                    ]),
                ),
                pick(rng, I18N_LOCALES),
                false,
            ));
            // Unknown system
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-lookup-unknown-system",
                    rel,
                    "/CodeSystem/$lookup",
                    params(vec![
                        p_uri("system", format!("urn:i18np:nosuch:{tok}")),
                        p_code("code", "A"),
                    ]),
                ),
                pick(rng, I18N_LOCALES),
                false,
            ));
            // Version mismatch & bad property
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-lookup-version-mismatch",
                    rel,
                    "/CodeSystem/$lookup",
                    params(vec![
                        p_uri("system", ADMIN_GENDER),
                        p_str("version", "99.99.99"),
                        p_code("code", "male"),
                        p_code("property", "nonexistentProperty"),
                    ]),
                ),
                pick(rng, I18N_LOCALES),
                false,
            ));
        }

        // A5: `$translate` errors under non-English Accept-Language
        {
            // Unknown ConceptMap
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-translate-unknown-cm",
                    rel,
                    "/ConceptMap/$translate",
                    params(vec![
                        p_canon_rel(rel, "url", format!("urn:i18np:missing-cm:{tok}:{iter}")),
                        p_uri("system", ADMIN_GENDER),
                        p_code("code", "male"),
                    ]),
                ),
                pick(rng, I18N_LOCALES),
                false,
            ));
            // Inline ConceptMap with no map found for code
            let cm_url = format!("urn:i18np:cm:{tok}:{iter}");
            let cm = if rel.eq_ignore_ascii_case("r5") {
                json!({
                    "resourceType": "ConceptMap",
                    "url": cm_url,
                    "version": "1.0.0",
                    "status": "active",
                    "group": [{
                        "source": ADMIN_GENDER,
                        "target": "urn:i18np:target",
                        "element": [{
                            "code": "female",
                            "target": [{"code": "F", "relationship": "equivalent"}]
                        }]
                    }]
                })
            } else {
                json!({
                    "resourceType": "ConceptMap",
                    "url": cm_url,
                    "version": "1.0.0",
                    "status": "active",
                    "group": [{
                        "source": ADMIN_GENDER,
                        "target": "urn:i18np:target",
                        "element": [{
                            "code": "female",
                            "target": [{"code": "F", "equivalence": "equivalent"}]
                        }]
                    }]
                })
            };
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-translate-nomap",
                    rel,
                    "/ConceptMap/$translate",
                    params(vec![
                        p_canon_rel(rel, "url", &cm_url),
                        p_uri("system", ADMIN_GENDER),
                        p_code("code", "male"),
                        p_res("tx-resource", cm),
                    ]),
                ),
                pick(rng, I18N_LOCALES),
                false,
            ));
        }

        // A6: `$subsumes` errors under non-English Accept-Language
        {
            // Incompatible systems
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-subsumes-incompatible-systems",
                    rel,
                    "/CodeSystem/$subsumes",
                    params(vec![
                        p_coding("codingA", json!({"system": UCUM, "code": "mg"})),
                        p_coding("codingB", json!({"system": BCP47, "code": "en"})),
                    ]),
                ),
                pick(rng, I18N_LOCALES),
                false,
            ));
            // Missing params (no system)
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-subsumes-missing-system",
                    rel,
                    "/CodeSystem/$subsumes",
                    params(vec![p_code("codeA", "male"), p_code("codeB", "female")]),
                ),
                pick(rng, I18N_LOCALES),
                false,
            ));
            // Unknown code in subsumes
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    "i18n-subsumes-unknown-code",
                    rel,
                    "/CodeSystem/$subsumes",
                    params(vec![
                        p_uri("system", ADMIN_GENDER),
                        p_code("codeA", "male"),
                        p_code("codeB", format!("no-code-{tok}")),
                    ]),
                ),
                pick(rng, I18N_LOCALES),
                false,
            ));
        }
    }
}

// ---------------------------------------------------------------------------
// Part B — Deep Procedural & Finite Providers
// ---------------------------------------------------------------------------

fn gen_ucum_deep(
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    const COMPOUND_UNITS: &[&str] = &[
        "mg/kg/d",
        "mL/min/{1.73_m2}",
        "10*3/uL",
        "kg.m/s2",
        "mol/(L.s)",
        "/min",
        "g/(24.h)",
        "mg.m-2",
        "10*6/[iU]",
        "mm[Hg]",
        "mL/kg/h",
        "mmol/L",
    ];
    const ANNOTATED_UNITS: &[&str] = &[
        "{cells}/uL",
        "{score}",
        "{#}/[HPF]",
        "1{ratio}",
        "{beats}/min",
        "mL/{body_surface}",
        "{copies}/mL",
        "1",
    ];
    const SPECIAL_UNITS: &[&str] = &[
        "Cel", "[degF]", "[pH]", "Np", "B[SPL]", "B[mV]", "Bit", "deg", "%", "[ppm]",
    ];
    const INVALID_UNITS: &[&str] = &[
        "mg//d",
        "unknown_unit",
        "10*/L",
        "mg/{unclosed",
        "()",
        "mg..g",
        "10*3/",
        "MG",
        "ML/MIN",
    ];
    const SUBSUMES_PAIRS: &[(&str, &str, &str)] = &[
        ("mg", "g", "comparable-mass"),
        ("g", "mg", "comparable-mass-rev"),
        ("mL", "L", "comparable-vol"),
        ("min", "h", "comparable-time"),
        ("mg/dL", "g/L", "comparable-conc"),
        ("mg", "mg", "identical"),
        ("mg", "mL", "incomparable"),
        ("Cel", "[degF]", "special-temp"),
        ("Cel", "m", "special-incomparable"),
        ("mg//d", "g", "invalid-lhs"),
    ];

    for iter in 0..scale {
        let tok = rand_tok(rng);
        let loc = *pick(rng, I18N_LOCALES);

        // 1. $lookup on compound, annotated, and special units (with property=* and canonical)
        for (tag, pool) in [
            ("compound", COMPOUND_UNITS),
            ("annotated", ANNOTATED_UNITS),
            ("special", SPECIAL_UNITS),
        ] {
            let unit = *pick(rng, pool);
            let prop = if rng.gen_bool(1, 2) { "*" } else { "canonical" };
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("proc-ucum-lookup-{tag}"),
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", UCUM),
                    p_code("code", unit),
                    p_code("property", prop),
                ]),
            ));
        }

        // 2. $validate-code valid (compound/annotated/special), wrong display, case mismatch, invalid
        let valid_u = *pick(rng, COMPOUND_UNITS);
        let mut vc_valid = vec![p_uri("url", UCUM), p_code("code", valid_u)];
        if rng.gen_bool(1, 2) {
            vc_valid.push(p_str("display", format!("Wrong UCUM {tok}")));
        }
        cases.push(with_lang_header(
            FuzzCase::post(
                next_id(),
                FAM,
                "proc-ucum-vc-valid-or-wrongdisp",
                rel,
                "/CodeSystem/$validate-code",
                params(vc_valid),
            ),
            loc,
            false,
        ));

        let ann_u = *pick(rng, ANNOTATED_UNITS);
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "proc-ucum-vc-annotated",
            rel,
            "/CodeSystem/$validate-code",
            params(vec![p_uri("url", UCUM), p_code("code", ann_u)]),
        ));

        let spec_u = *pick(rng, SPECIAL_UNITS);
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "proc-ucum-vc-special",
            rel,
            "/CodeSystem/$validate-code",
            params(vec![p_uri("url", UCUM), p_code("code", spec_u)]),
        ));

        let inv_u =
            INVALID_UNITS[(iter + rng.gen_range(INVALID_UNITS.len())) % INVALID_UNITS.len()];
        cases.push(with_lang_header(
            FuzzCase::post(
                next_id(),
                FAM,
                "proc-ucum-vc-invalid-or-case",
                rel,
                "/CodeSystem/$validate-code",
                params(vec![p_uri("url", UCUM), p_code("code", inv_u)]),
            ),
            loc,
            false,
        ));

        // 3. $subsumes comparable & non-comparable pairs
        for k in 0..2 {
            let (a, b, kind) = SUBSUMES_PAIRS
                [(iter * 2 + k + rng.gen_range(SUBSUMES_PAIRS.len())) % SUBSUMES_PAIRS.len()];
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("proc-ucum-subsumes-{kind}"),
                rel,
                "/CodeSystem/$subsumes",
                params(vec![
                    p_uri("system", UCUM),
                    p_code("codeA", a),
                    p_code("codeB", b),
                ]),
            ));
        }

        // 4. $expand ucum-common vs whole system vs canonical filter
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "proc-ucum-expand-common",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_uri("url", UCUM_COMMON_VS),
                p_int("count", 10),
                p_int("offset", (iter as i64) * 5),
                p_str(
                    "filter",
                    *pick(rng, &["mg", "liter", "per", "meter", "cel"]),
                ),
            ]),
        ));

        let ucum_filters = [
            (
                "canonical-g",
                json!([{"property": "canonical", "op": "=", "value": "g"}]),
            ),
            (
                "canonical-m",
                json!([{"property": "canonical", "op": "=", "value": "m"}]),
            ),
            (
                "canonical-s",
                json!([{"property": "canonical", "op": "=", "value": "s"}]),
            ),
            (
                "bad-prop",
                json!([{"property": "dimension", "op": "=", "value": "mass"}]),
            ),
            ("whole-system", json!([])),
        ];
        let (f_sub, f_val) = pick(rng, &ucum_filters);
        let inc = if f_val.as_array().is_some_and(|a| a.is_empty()) {
            json!([{"system": UCUM}])
        } else {
            json!([{"system": UCUM, "filter": f_val}])
        };
        let vs = i18n_vs(
            &format!("urn:i18np:ucum:{tok}:{iter}"),
            "active",
            false,
            inc,
            None,
        );
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("proc-ucum-expand-{f_sub}"),
            rel,
            "/ValueSet/$expand",
            params(vec![p_res("valueSet", vs), p_int("count", 15)]),
        ));
    }
}

fn gen_bcp47_deep(
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    const GRANDFATHERED: &[&str] = &[
        "i-klingon",
        "en-GB-oed",
        "zh-hakka",
        "art-lojban",
        "cel-gaulish",
        "sgn-BE-FR",
        "zh-min-nan",
    ];
    const EXTENSIONS_AND_PRIV: &[&str] = &[
        "en-US-u-ca-gregory",
        "de-DE-t-en",
        "fr-FR-u-nu-latn",
        "en-US-a-ext1-b-ext2",
        "x-custom",
        "en-x-local",
        "de-CH-x-phonebk",
        "x-a-b-c",
    ];
    const COMPLEX_TAGS: &[&str] = &[
        "zh-Hans-CN",
        "sr-Latn-RS",
        "sl-rozaj-biske",
        "de-CH-1996",
        "ca-ES-valencia",
        "en-Latn-US",
        "zh-cmn-Hans-CN",
        "iw",
        "in",
        "EN-us",
        "zh-HANS-cn",
    ];
    const INVALID_TAGS: &[&str] = &[
        "en--US", "123", "en-12345", "en-", "-US", "en-US-US", "en-a-", "en-x-", "zzzz-ZZ",
    ];

    for iter in 0..scale {
        let tok = rand_tok(rng);
        let loc = *pick(rng, I18N_LOCALES);

        // 1. $lookup & $validate-code across grandfathered, extensions/private-use, complex, invalid
        for (tag_kind, pool) in [
            ("grandfathered", GRANDFATHERED),
            ("ext-priv", EXTENSIONS_AND_PRIV),
            ("complex", COMPLEX_TAGS),
            ("invalid", INVALID_TAGS),
        ] {
            let code = *pick(rng, pool);
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("proc-bcp47-lookup-{tag_kind}"),
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", BCP47),
                    p_code("code", code),
                    p_code("property", "*"),
                ]),
            ));
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("proc-bcp47-vc-{tag_kind}"),
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![p_uri("url", BCP47), p_code("code", code)]),
                ),
                loc,
                false,
            ));
        }

        // 2. $subsumes on BCP-47 tags
        let (a, b) = *pick(
            rng,
            &[
                ("en", "en-US"),
                ("en-US", "en"),
                ("zh", "zh-Hans-CN"),
                ("en-US", "en-GB"),
                ("en-US", "en-US-u-ca-gregory"),
                ("de", "de-CH-1996"),
            ],
        );
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "proc-bcp47-subsumes",
            rel,
            "/CodeSystem/$subsumes",
            params(vec![
                p_uri("system", BCP47),
                p_code("codeA", a),
                p_code("codeB", b),
            ]),
        ));

        // 3. $expand & $validate-code with BCP-47 filters (`language`, `script`, `region`, `variant`, `extension`, `ext-lang`, `private-use`)
        let filter_cases: &[(&str, Value, &str)] = &[
            (
                "lang-eq-en",
                json!([{"property": "language", "op": "=", "value": "en"}]),
                "en-US",
            ),
            (
                "region-eq-us",
                json!([{"property": "region", "op": "=", "value": "US"}]),
                "es-US",
            ),
            (
                "lang-and-region",
                json!([
                    {"property": "language", "op": "=", "value": "zh"},
                    {"property": "region", "op": "=", "value": "CN"}
                ]),
                "zh-Hans-CN",
            ),
            (
                "script-eq-latn",
                json!([{"property": "script", "op": "=", "value": "Latn"}]),
                "sr-Latn-RS",
            ),
            (
                "region-exists-true",
                json!([
                    {"property": "language", "op": "=", "value": "de"},
                    {"property": "region", "op": "exists", "value": "true"}
                ]),
                "de-AT",
            ),
            (
                "script-exists-false",
                json!([
                    {"property": "language", "op": "=", "value": "fr"},
                    {"property": "script", "op": "exists", "value": "false"}
                ]),
                "fr-CA",
            ),
            (
                "variant-exists-true",
                json!([{"property": "variant", "op": "exists", "value": "true"}]),
                "sl-rozaj-biske",
            ),
            (
                "extension-exists-true",
                json!([{"property": "extension", "op": "exists", "value": "true"}]),
                "en-US-u-ca-gregory",
            ),
            (
                "extlang-exists-true",
                json!([{"property": "ext-lang", "op": "exists", "value": "true"}]),
                "zh-cmn-Hans-CN",
            ),
            (
                "privuse-exists-true",
                json!([{"property": "private-use", "op": "exists", "value": "true"}]),
                "en-x-local",
            ),
            (
                "bad-op-in",
                json!([{"property": "language", "op": "in", "value": "en,fr"}]),
                "en",
            ),
            (
                "bad-op-regex",
                json!([{"property": "language", "op": "regex", "value": "^en"}]),
                "en",
            ),
            (
                "bad-lang-code",
                json!([{"property": "language", "op": "=", "value": "zzz99"}]),
                "en",
            ),
            (
                "bad-exists-val",
                json!([{"property": "script", "op": "exists", "value": "maybe"}]),
                "en",
            ),
        ];

        for k in 0..3 {
            let (f_name, filters, probe_code) = &filter_cases
                [(iter * 3 + k + rng.gen_range(filter_cases.len())) % filter_cases.len()];
            let vs_url = format!("urn:i18np:bcp47:{tok}:{iter}:{k}");
            let vs = i18n_vs(
                &vs_url,
                "active",
                false,
                json!([{"system": BCP47, "filter": filters}]),
                None,
            );
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("proc-bcp47-expand-{f_name}"),
                rel,
                "/ValueSet/$expand",
                params(vec![p_res("valueSet", vs.clone()), p_int("count", 10)]),
            ));
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("proc-bcp47-vs-vc-{f_name}"),
                rel,
                "/ValueSet/$validate-code",
                params(vec![
                    p_uri("url", &vs_url),
                    p_uri("system", BCP47),
                    p_code("code", *probe_code),
                    p_res("tx-resource", vs),
                ]),
            ));
        }

        // Whole Languages ValueSet expand with filter & offset
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "proc-bcp47-expand-languages-vs",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_uri("url", LANGUAGES_VS),
                p_int("count", 10),
                p_int("offset", (iter as i64) * 3),
                p_str(
                    "filter",
                    *pick(rng, &["english", "french", "german", "chinese", "dutch"]),
                ),
            ]),
        ));
    }
}

fn gen_bcp13_deep(
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    const VALID_MIMES: &[&str] = &[
        "application/fhir+json",
        "application/fhir+xml; fhirVersion=4.0",
        "text/plain; charset=utf-8",
        "text/plain; charset=\"utf-8\"; version=1",
        "multipart/mixed; boundary=\"abc;def\"",
        "text/vcard; profile=\"http://example.org/a;b=\\\"c\\\"\"",
        "application/vnd.api+json",
        "image/png",
        "application/pdf",
    ];
    const WILDCARD_MIMES: &[&str] = &["text/*", "*/*", "application/*", "image/*"];
    const INVALID_MIMES: &[&str] = &[
        "text/",
        "/plain",
        "text/plain; badparam",
        "text/plain; charset=\"unclosed",
        "a/b/c",
        "text /plain",
        "text/plain; =val",
    ];

    for iter in 0..scale {
        let tok = rand_tok(rng);
        let loc = *pick(rng, I18N_LOCALES);

        for (kind, pool) in [
            ("valid", VALID_MIMES),
            ("wildcard", WILDCARD_MIMES),
            ("invalid", INVALID_MIMES),
        ] {
            let code = *pick(rng, pool);
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("proc-bcp13-lookup-{kind}"),
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", MIME),
                    p_code("code", code),
                    p_code("property", "*"),
                ]),
            ));
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("proc-bcp13-vc-{kind}"),
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![p_uri("url", MIME), p_code("code", code)]),
                ),
                loc,
                false,
            ));
        }

        // $subsumes on BCP-13 MIME types
        let (a, b) = *pick(
            rng,
            &[
                ("text/plain", "text/plain; charset=utf-8"),
                ("text/plain; charset=utf-8", "text/plain"),
                ("text/*", "text/plain"),
                (
                    "text/vcard; profile=\"http://example.org/a;b=c\"",
                    "text/vcard",
                ),
                ("application/json", "text/plain"),
            ],
        );
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "proc-bcp13-subsumes",
            rel,
            "/CodeSystem/$subsumes",
            params(vec![
                p_uri("system", MIME),
                p_code("codeA", a),
                p_code("codeB", b),
            ]),
        ));

        // $expand & $validate-code with BCP-13 filters
        let filter_cases: &[(&str, Value, &str)] = &[
            (
                "registered-true",
                json!([{"property": "registered", "op": "=", "value": "true"}]),
                "application/json",
            ),
            (
                "registered-false",
                json!([{"property": "registered", "op": "=", "value": "false"}]),
                "application/x-custom-unregistered",
            ),
            (
                "registered-badbool",
                json!([{"property": "registered", "op": "=", "value": "yes"}]),
                "text/plain",
            ),
            (
                "base-type",
                json!([{"property": "base", "op": "=", "value": "text"}]),
                "text/plain; charset=utf-8",
            ),
            (
                "base-type-subtype",
                json!([{"property": "base", "op": "=", "value": "application/fhir+json"}]),
                "application/fhir+json; fhirVersion=4.0",
            ),
            (
                "base-bad-wildcard",
                json!([{"property": "base", "op": "=", "value": "text/*"}]),
                "text/plain",
            ),
            (
                "base-bad-params",
                json!([{"property": "base", "op": "=", "value": "text/plain; charset=utf-8"}]),
                "text/plain",
            ),
            (
                "unsupported-type",
                json!([{"property": "type", "op": "=", "value": "text"}]),
                "text/plain",
            ),
            (
                "unsupported-subtype",
                json!([{"property": "subtype", "op": "=", "value": "plain"}]),
                "text/plain",
            ),
        ];

        for k in 0..2 {
            let (f_name, filters, probe_code) = &filter_cases
                [(iter * 2 + k + rng.gen_range(filter_cases.len())) % filter_cases.len()];
            let vs_url = format!("urn:i18np:bcp13:{tok}:{iter}:{k}");
            let vs = i18n_vs(
                &vs_url,
                "active",
                false,
                json!([{"system": MIME, "filter": filters}]),
                None,
            );
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("proc-bcp13-expand-{f_name}"),
                rel,
                "/ValueSet/$expand",
                params(vec![p_res("valueSet", vs.clone()), p_int("count", 10)]),
            ));
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("proc-bcp13-vs-vc-{f_name}"),
                rel,
                "/ValueSet/$validate-code",
                params(vec![
                    p_uri("url", &vs_url),
                    p_uri("system", MIME),
                    p_code("code", *probe_code),
                    p_res("tx-resource", vs),
                ]),
            ));
        }
    }
}

fn gen_geo_currency_uri_deep(
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    const ISO3166_CODES: &[(&str, &str)] = &[
        ("US", "alpha2"),
        ("DE", "alpha2"),
        ("FR", "alpha2"),
        ("NL", "alpha2"),
        ("JP", "alpha2"),
        ("XA", "user-assigned"),
        ("ZZ", "user-assigned"),
        ("YU", "inactive"),
        ("CS", "inactive"),
        ("USA", "alpha3"),
        ("DEU", "alpha3"),
        ("FRA", "alpha3"),
        ("840", "numeric"),
        ("276", "numeric"),
        ("250", "numeric"),
        ("us", "bad-case"),
        ("XX9", "invalid"),
    ];
    const ISO3166_2_CODES: &[&str] = &["US-CA", "DE-BY", "GB-ENG", "FR-75", "US-ZZ", "BAD"];
    const ISO4217_CODES: &[(&str, &str)] = &[
        ("USD", "active-2dec"),
        ("EUR", "active-2dec"),
        ("JPY", "active-0dec"),
        ("KWD", "active-3dec"),
        ("XAU", "active-neg1"),
        ("DEM", "retired"),
        ("FRF", "retired"),
        ("ITL", "retired"),
        ("NLG", "retired"),
        ("TRL", "retired"),
        ("ZZZ", "invalid"),
        ("usd", "bad-case"),
    ];
    const URI_CODES: &[(&str, &str)] = &[
        ("urn:oid:1.2.840.10008.1.2.1", "valid-oid"),
        (
            "urn:uuid:550e8400-e29b-41d4-a716-446655440000",
            "valid-uuid",
        ),
        ("http://hl7.org/fhir", "valid-http"),
        ("https://example.org/path?a=1#frag", "valid-https"),
        ("urn:iso:std:iso:3166", "valid-urn"),
        ("mailto:user@example.org", "valid-mailto"),
        ("not a uri", "invalid-space"),
        ("://missing-scheme", "invalid-scheme"),
        ("urn:oid:not.an.oid", "invalid-oid"),
        ("urn:uuid:not-a-uuid", "invalid-uuid"),
    ];
    const USPS_CODES: &[&str] = &["CA", "NY", "MA", "TX", "DC", "PR", "VI", "ZZ", "ca", "99"];
    const M49_CODES: &[&str] = &[
        "001", "002", "019", "150", "142", "021", "840", "276", "999", "abc",
    ];

    for iter in 0..scale {
        let tok = rand_tok(rng);
        let loc = *pick(rng, I18N_LOCALES);

        // 1. ISO-3166 (`urn:iso:std:iso:3166` and `urn:iso:std:iso:3166:-2`)
        for k in 0..2 {
            let (code, kind) = ISO3166_CODES
                [(iter * 2 + k + rng.gen_range(ISO3166_CODES.len())) % ISO3166_CODES.len()];
            let dl = if rng.gen_bool(1, 2) { "fr" } else { "en" };
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("proc-iso3166-lookup-{kind}"),
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", ISO3166),
                    p_code("code", code),
                    p_code("displayLanguage", dl),
                    p_code("property", "*"),
                ]),
            ));
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("proc-iso3166-vc-{kind}"),
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", ISO3166),
                        p_code("code", code),
                        p_code("displayLanguage", dl),
                    ]),
                ),
                loc,
                false,
            ));
        }

        // ISO-3166-2 subdivisions
        let sub_code = *pick(rng, ISO3166_2_CODES);
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "proc-iso3166-2-vc",
            rel,
            "/CodeSystem/$validate-code",
            params(vec![p_uri("url", ISO3166_2), p_code("code", sub_code)]),
        ));

        // ISO-3166 $expand with regex filter (alpha-2 vs numeric vs alpha-3) + activeOnly
        let (re_sub, re_val) = *pick(
            rng,
            &[
                ("alpha2", "^[A-Z]{2}$"),
                ("alpha3", "^[A-Z]{3}$"),
                ("numeric", "^[0-9]{3}$"),
            ],
        );
        let vs_3166 = i18n_vs(
            &format!("urn:i18np:iso3166:{tok}:{iter}"),
            "active",
            false,
            json!([{
                "system": ISO3166,
                "filter": [{"property": "code", "op": "regex", "value": re_val}]
            }]),
            None,
        );
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("proc-iso3166-expand-{re_sub}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_3166),
                p_int("count", 15),
                p_bool("activeOnly", rng.gen_bool(1, 2)),
            ]),
        ));

        // 2. ISO-4217 (`urn:iso:std:iso:4217`)
        for k in 0..2 {
            let (code, kind) = ISO4217_CODES
                [(iter * 2 + k + rng.gen_range(ISO4217_CODES.len())) % ISO4217_CODES.len()];
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("proc-iso4217-lookup-{kind}"),
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", ISO4217),
                    p_code("code", code),
                    p_code("property", "*"),
                ]),
            ));
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("proc-iso4217-vc-{kind}"),
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![p_uri("url", ISO4217), p_code("code", code)]),
                ),
                loc,
                false,
            ));
        }
        let dec_filters = [
            (
                "dec-0",
                json!([{"property": "decimals", "op": "=", "value": "0"}]),
            ),
            (
                "dec-2",
                json!([{"property": "decimals", "op": "=", "value": "2"}]),
            ),
            (
                "dec-3",
                json!([{"property": "decimals", "op": "=", "value": "3"}]),
            ),
            (
                "dec-neg1",
                json!([{"property": "decimals", "op": "=", "value": "-1"}]),
            ),
            (
                "dec-bad",
                json!([{"property": "decimals", "op": "=", "value": "abc"}]),
            ),
            (
                "status-bad",
                json!([{"property": "status", "op": "=", "value": "retired"}]),
            ),
        ];
        let (dec_sub, dec_filter) = pick(rng, &dec_filters);
        let vs_4217 = i18n_vs(
            &format!("urn:i18np:iso4217:{tok}:{iter}"),
            "active",
            false,
            json!([{"system": ISO4217, "filter": dec_filter}]),
            None,
        );
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("proc-iso4217-expand-{dec_sub}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_4217),
                p_int("count", 15),
                p_bool("activeOnly", rng.gen_bool(1, 2)),
            ]),
        ));

        // 3. RFC 3986 URIs (`urn:ietf:rfc:3986`)
        for k in 0..2 {
            let (code, kind) =
                URI_CODES[(iter * 2 + k + rng.gen_range(URI_CODES.len())) % URI_CODES.len()];
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("proc-uri-lookup-{kind}"),
                rel,
                "/CodeSystem/$lookup",
                params(vec![p_uri("system", URI_SYS), p_code("code", code)]),
            ));
            cases.push(with_lang_header(
                FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("proc-uri-vc-{kind}"),
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![p_uri("url", URI_SYS), p_code("code", code)]),
                ),
                loc,
                false,
            ));
        }

        // 4. US States (`https://www.usps.com/`)
        let st_code = *pick(rng, USPS_CODES);
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "proc-usps-lookup",
            rel,
            "/CodeSystem/$lookup",
            params(vec![p_uri("system", USPS), p_code("code", st_code)]),
        ));
        cases.push(with_lang_header(
            FuzzCase::post(
                next_id(),
                FAM,
                "proc-usps-vc",
                rel,
                "/CodeSystem/$validate-code",
                params(vec![p_uri("url", USPS), p_code("code", st_code)]),
            ),
            loc,
            false,
        ));
        let vs_usps = i18n_vs(
            &format!("urn:i18np:usps:{tok}:{iter}"),
            "active",
            false,
            json!([{"system": USPS}]),
            None,
        );
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "proc-usps-expand",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_usps),
                p_int("count", 10),
                p_str(
                    "filter",
                    *pick(rng, &["new", "cal", "north", "mass", "virgin"]),
                ),
            ]),
        ));

        // 5. UN M49 Area Codes (`http://unstats.un.org/unsd/methods/m49/m49.htm`)
        let area_code = *pick(rng, M49_CODES);
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            "proc-m49-lookup",
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", M49),
                p_code("code", area_code),
                p_code("property", "*"),
            ]),
        ));
        cases.push(with_lang_header(
            FuzzCase::post(
                next_id(),
                FAM,
                "proc-m49-vc",
                rel,
                "/CodeSystem/$validate-code",
                params(vec![p_uri("url", M49), p_code("code", area_code)]),
            ),
            loc,
            false,
        ));
        let m49_filters = [
            (
                "class-region",
                json!([{"property": "class", "op": "=", "value": "region"}]),
            ),
            (
                "class-country",
                json!([{"property": "class", "op": "=", "value": "country"}]),
            ),
            (
                "type-region",
                json!([{"property": "type", "op": "=", "value": "region"}]),
            ),
            (
                "type-country",
                json!([{"property": "type", "op": "=", "value": "country"}]),
            ),
            (
                "class-bogus",
                json!([{"property": "class", "op": "=", "value": "bogus"}]),
            ),
        ];
        let (m49_sub, m49_filter) = pick(rng, &m49_filters);
        let vs_m49 = i18n_vs(
            &format!("urn:i18np:m49:{tok}:{iter}"),
            "active",
            false,
            json!([{"system": M49, "filter": m49_filter}]),
            None,
        );
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("proc-m49-expand-{m49_sub}"),
            rel,
            "/ValueSet/$expand",
            params(vec![p_res("valueSet", vs_m49), p_int("count", 15)]),
        ));
    }
}

/// Entry point for `i18n_procedural_deep` (alias `i18np`).
pub fn gen_i18n_procedural_deep(
    corpus: &FuzzCorpus,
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
    gen_i18n_part(corpus, rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_ucum_deep(rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_bcp47_deep(rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_bcp13_deep(rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_geo_currency_uri_deep(rng, eff_scale, rel, &mut next_id, &mut cases);
    cases
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comparator::{CompareOptions, compare_responses};
    use crate::types::{EditionSample, HttpResponse, Tier};
    use std::collections::{BTreeMap, HashSet};

    fn sample_corpus_with_sct() -> FuzzCorpus {
        let mut corpus = FuzzCorpus::default();
        let sct = EditionSample {
            name: "sct-intl".into(),
            system: SCT.into(),
            version: Some("http://snomed.info/sct/900000000000207008/version/20260701".into()),
            active_codes: vec![
                ("404684003".into(), "Clinical finding".into()),
                ("73211009".into(), "Diabetes mellitus".into()),
            ],
            ..Default::default()
        };
        corpus.editions.insert("sct-intl".into(), sct.clone());
        corpus.by_system.insert(SCT.into(), vec![sct]);
        corpus
    }

    #[test]
    fn test_i18np_determinism_and_seed_sensitivity() {
        let corpus = sample_corpus_with_sct();
        let c1 = gen_i18n_procedural_deep(&corpus, &mut Rng::seed(42), 2, "r4");
        let c2 = gen_i18n_procedural_deep(&corpus, &mut Rng::seed(42), 2, "r4");
        let c3 = gen_i18n_procedural_deep(&corpus, &mut Rng::seed(99), 2, "r4");

        assert_eq!(
            serde_json::to_string(&c1).unwrap(),
            serde_json::to_string(&c2).unwrap(),
            "same seed must produce byte-identical cases"
        );
        assert_ne!(
            serde_json::to_string(&c1).unwrap(),
            serde_json::to_string(&c3).unwrap(),
            "different seeds must produce different cases"
        );
    }

    #[test]
    fn test_i18np_scale_monotonicity() {
        let corpus = sample_corpus_with_sct();
        let s1 = gen_i18n_procedural_deep(&corpus, &mut Rng::seed(7), 1, "r4");
        let s2 = gen_i18n_procedural_deep(&corpus, &mut Rng::seed(7), 2, "r4");
        let s3 = gen_i18n_procedural_deep(&corpus, &mut Rng::seed(7), 3, "r4");

        assert!(
            s1.len() >= 80,
            "expected rich scale=1 coverage, got {}",
            s1.len()
        );
        assert!(
            s2.len() > s1.len(),
            "scale=2 ({}) must exceed scale=1 ({})",
            s2.len(),
            s1.len()
        );
        assert!(
            s3.len() > s2.len(),
            "scale=3 ({}) must exceed scale=2 ({})",
            s3.len(),
            s2.len()
        );
    }

    #[test]
    fn test_i18np_r3_safety_and_full_coverage() {
        let corpus = sample_corpus_with_sct();
        let r3_cases = gen_i18n_procedural_deep(&corpus, &mut Rng::seed(2026), 2, "r3");
        for c in &r3_cases {
            if let Some(body) = &c.body {
                let s = serde_json::to_string(body).unwrap();
                // Parameters in STU3 must not use top-level valueCanonical parameters
                if let Some(params_arr) = body.get("parameter").and_then(Value::as_array) {
                    for p in params_arr {
                        assert!(
                            p.get("valueCanonical").is_none(),
                            "R3 case {} emitted valueCanonical parameter: {s}",
                            c.case_id
                        );
                    }
                }
            }
        }

        let r4_cases = gen_i18n_procedural_deep(&corpus, &mut Rng::seed(2026), 2, "r4");
        let locales_seen: HashSet<&str> = r4_cases
            .iter()
            .filter_map(|c| {
                c.headers
                    .get("Accept-Language")
                    .or_else(|| c.headers.get("Content-Language"))
                    .map(String::as_str)
            })
            .collect();
        for &loc in I18N_LOCALES {
            assert!(locales_seen.contains(loc), "missing locale {loc}");
        }

        let subkinds: Vec<&str> = r4_cases.iter().map(|c| c.subkind.as_str()).collect();
        for needle in [
            "i18n-vc-",
            "i18n-expand-",
            "i18n-lookup-",
            "i18n-translate-",
            "i18n-subsumes-",
            "proc-ucum-",
            "proc-bcp47-",
            "proc-bcp13-",
            "proc-iso3166-",
            "proc-iso4217-",
            "proc-uri-",
            "proc-usps-",
            "proc-m49-",
        ] {
            assert!(
                subkinds.iter().any(|s| s.starts_with(needle)),
                "expected subkind prefix {needle}"
            );
        }
    }

    #[test]
    fn test_comparator_never_masks_unsubstituted_placeholder_in_rust() {
        let case = FuzzCase::post(
            "i18np-r4-placeholder-check",
            FAM,
            "i18n-vc-nolang-display",
            "r4",
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", SCT),
                p_code("code", "404684003"),
                p_str("display", "Wrong"),
            ]),
        )
        .with_header("Accept-Language", "nl");

        let rust_body = json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "result", "valueBoolean": true},
                {"name": "message", "valueString": "Er is geen geldige weergave gevonden voor 'Wrong' (taal {4})"},
                {"name": "issues", "resource": {
                    "resourceType": "OperationOutcome",
                    "issue": [{
                        "severity": "warning",
                        "code": "invalid",
                        "details": {"text": "Er is geen geldige weergave gevonden voor 'Wrong' (taal {4})"}
                    }]
                }}
            ]
        });
        let js_body = json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "result", "valueBoolean": true},
                {"name": "message", "valueString": "Er is geen geldige weergave gevonden voor 'Wrong' (taal nl)"},
                {"name": "issues", "resource": {
                    "resourceType": "OperationOutcome",
                    "issue": [{
                        "severity": "warning",
                        "code": "invalid",
                        "details": {"text": "Er is geen geldige weergave gevonden voor 'Wrong' (taal nl)"}
                    }]
                }}
            ]
        });

        let headers = BTreeMap::from([("content-type".into(), "application/fhir+json".into())]);
        let r_resp = HttpResponse {
            status: 200,
            headers: headers.clone(),
            raw_body: serde_json::to_string(&rust_body).unwrap(),
            elapsed_ms: 1.0,
            non_utf8: None,
            transport_error: None,
        };
        let j_resp = HttpResponse {
            status: 200,
            headers,
            raw_body: serde_json::to_string(&js_body).unwrap(),
            elapsed_ms: 1.0,
            non_utf8: None,
            transport_error: None,
        };

        let cmp = compare_responses(&case, &r_resp, &j_resp, &CompareOptions::strict());
        assert_eq!(
            cmp.tier,
            Tier::SemanticDiff,
            "unsubstituted {{4}} placeholder in Rust MUST be flagged as SEMANTIC_DIFF, got {:?} ({})",
            cmp.tier,
            cmp.signature
        );
    }
}
