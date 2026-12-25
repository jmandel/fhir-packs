//! Seeded differential fuzzing generator for Custom JSON Parser, Text Search, and ICD-11
//! Post-Coordination (`json_text_postcoord_deep`, alias `jtp`).
//!
//! Targets three lightly-fuzzed subsystems of `fhirsmith-next`:
//! - **Part A — Raw JSON Wire Edge Cases (`src/json_parse.rs`)**: duplicate keys at top level and
//!   nested inside `tx-resource` (`CodeSystem`, `ValueSet`, `concept`, `parameter`), `\uXXXX`
//!   escapes in keys & values, escaped astral surrogate pairs (`\uD83D\uDE00`), unpaired
//!   surrogates, escaped control chars (`\u0000`, `\t`, `\n`), numeric edge forms (`-0`, `0.0`,
//!   `1e0`, `1.5e1`, `100e-1`, `1.00`, `1e309`, `00`) in `count`, `offset`, `valueInteger`,
//!   `valueDecimal`, and `itemWeight`, UTF-8 BOM prefix (`\xEF\xBB\xBF`), unusual whitespace,
//!   trailing commas, unquoted keys, truncated JSON, and deeply nested harmless JSON (depth 40–60).
//! - **Part B — Text Search (`$expand filter=`, `src/text_search.rs`)**: diacritic & Unicode
//!   folding, hyphenated/punctuated terms, multi-word reversed order, 1- and 2-char prefixes,
//!   leading/trailing spaces, regex metacharacters in plain `filter=`, empty/whitespace `filter=`,
//!   and stemming variations paired with `count`, `offset`, `activeOnly`, `excludeNested` across
//!   SNOMED (Intl/NL/ES/US/UK), LOINC, RxNorm, NDC, UNII, OMOP, ICD-11, and a rich inline CS.
//! - **Part C — Deep ICD-11 Post-Coordination (`src/edition/postcoordination.rs`)**: multi-extension
//!   `&` chains (2–4 extensions), reversed ordering, duplicate extensions, `/` cluster combinations,
//!   invalid axes, invalid stem/ext, dangling separators, `$lookup` (`property=*`,
//!   `post-coordination-metadata`), `$validate-code` (CS + VS + `is-a` filter on stem), and
//!   `$subsumes` (stem vs post-coordinated, A vs A&B, reversed, reordered). Gracefully skipped
//!   when ICD-11 is absent from [`FuzzCorpus`].

use serde_json::{Value, json};

use crate::types::{EditionSample, FuzzCase, FuzzCorpus, Rng};

use super::{
    ADMIN_GENDER, ADMIN_GENDER_VS, ICD11_MMS, LOINC, NDC, OMOP, RXNORM, SCT, UNII, case_raw,
    first_edition, p_bool, p_code, p_int, p_res, p_str, p_uri, params, pick, rand_tok,
};

pub const FAM: &str = "json_text_postcoord_deep";
pub const ALIAS: &str = "jtp";

fn raw_json_case(
    case_id: String,
    subkind: impl Into<String>,
    rel: &str,
    path: &str,
    raw_body: String,
) -> FuzzCase {
    case_raw(case_id, FAM, subkind, rel, "POST", path, raw_body)
        .with_header("Content-Type", "application/fhir+json")
        .with_header("Accept", "application/fhir+json")
}

// ---------------------------------------------------------------------------
// Part A — Raw JSON Wire Edge Cases (`src/json_parse.rs`)
// ---------------------------------------------------------------------------

fn gen_raw_json_part(
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    for iter in 0..scale {
        let tok = rand_tok(rng);

        // A1. Duplicate keys: top-level, inside parameter[], inside nested tx-resource CS & VS
        let dup_payloads: Vec<(&str, &str, String)> = vec![
            (
                "json-dup-top-resourcetype",
                "/CodeSystem/$validate-code",
                format!(
                    r#"{{"resourceType":"Parameters","resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"{ADMIN_GENDER}"}},{{"name":"code","valueCode":"male"}}]}}"#
                ),
            ),
            (
                "json-dup-top-parameter",
                "/CodeSystem/$validate-code",
                format!(
                    r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"{ADMIN_GENDER}"}},{{"name":"code","valueCode":"female"}}],"parameter":[{{"name":"url","valueUri":"{ADMIN_GENDER}"}},{{"name":"code","valueCode":"male"}}]}}"#
                ),
            ),
            (
                "json-dup-param-name-and-value",
                "/CodeSystem/$validate-code",
                format!(
                    r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"{ADMIN_GENDER}"}},{{"name":"code","name":"code","valueCode":"female","valueCode":"male"}}]}}"#
                ),
            ),
            (
                "json-dup-txresource-cs-url-and-version",
                "/CodeSystem/$validate-code",
                format!(
                    r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"urn:jtp:dupcs:{tok}"}},{{"name":"code","valueCode":"A1"}},{{"name":"tx-resource","resource":{{"resourceType":"CodeSystem","url":"urn:jtp:wrong:{tok}","url":"urn:jtp:dupcs:{tok}","version":"1.0","version":"2.0","status":"active","content":"complete","concept":[{{"code":"A1","display":"First","display":"Second"}}]}}}}]}}"#
                ),
            ),
            (
                "json-dup-txresource-cs-concept-and-code",
                "/ValueSet/$expand",
                format!(
                    r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"urn:jtp:dupvs:{tok}"}},{{"name":"tx-resource","resource":{{"resourceType":"CodeSystem","url":"urn:jtp:dupcs2:{tok}","status":"active","content":"complete","concept":[{{"code":"X1","display":"One"}}],"concept":[{{"code":"X1","code":"X2","display":"Two"}}]}}}},{{"name":"tx-resource","resource":{{"resourceType":"ValueSet","url":"urn:jtp:dupvs:{tok}","status":"active","compose":{{"include":[{{"system":"urn:jtp:dupcs2:{tok}","system":"urn:jtp:dupcs2:{tok}"}}]}}}}}}]}}"#
                ),
            ),
            (
                "json-dup-txresource-vs-compose",
                "/ValueSet/$expand",
                format!(
                    r#"{{"resourceType":"Parameters","parameter":[{{"name":"valueSet","resource":{{"resourceType":"ValueSet","url":"urn:jtp:dupvs2:{tok}","status":"active","compose":{{"include":[{{"system":"{ADMIN_GENDER}","concept":[{{"code":"male"}}]}}]}},"compose":{{"include":[{{"system":"{ADMIN_GENDER}","concept":[{{"code":"female"}}]}}]}}}}}}]}}"#
                ),
            ),
        ];
        for (sub, path, raw) in dup_payloads {
            cases.push(raw_json_case(next_id(), sub, rel, path, raw));
        }

        // A2. Unicode escapes (`\uXXXX` in keys & values), escaped astral surrogate pairs, lone surrogates, control chars
        let unicode_payloads: Vec<(&str, &str, String)> = vec![
            (
                "json-unicode-escaped-male",
                "/CodeSystem/$validate-code",
                format!(
                    r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"{ADMIN_GENDER}"}},{{"name":"\u0063\u006f\u0064\u0065","valueCode":"\u006d\u0061\u006c\u0065"}},{{"name":"display","valueString":"\u004d\u0061\u006c\u0065"}}]}}"#
                ),
            ),
            (
                "json-unicode-escaped-keys",
                "/CodeSystem/$lookup",
                format!(
                    r#"{{"\u0072esourceType":"Parameters","\u0070arameter":[{{"name":"system","valueUri":"{ADMIN_GENDER}"}},{{"name":"code","valueCode":"\u0066emale"}}]}}"#
                ),
            ),
            (
                "json-unicode-astral-surrogate-pair",
                "/CodeSystem/$validate-code",
                format!(
                    r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"urn:jtp:astral:{tok}"}},{{"name":"code","valueCode":"EMOJI1"}},{{"name":"display","valueString":"Smile \uD83D\uDE00 Microbe \uD83E\uDDA0"}},{{"name":"tx-resource","resource":{{"resourceType":"CodeSystem","url":"urn:jtp:astral:{tok}","status":"active","content":"complete","concept":[{{"code":"EMOJI1","display":"Smile \uD83D\uDE00 Microbe \uD83E\uDDA0"}}]}}}},{{"name":"displayLanguage","valueCode":"en"}}]}}"#
                ),
            ),
            (
                "json-unicode-lone-high-surrogate",
                "/CodeSystem/$validate-code",
                format!(
                    r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"{ADMIN_GENDER}"}},{{"name":"code","valueCode":"male"}},{{"name":"display","valueString":"Bad \uD800 surrogate"}}]}}"#
                ),
            ),
            (
                "json-unicode-lone-low-surrogate",
                "/ValueSet/$expand",
                format!(
                    r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"{ADMIN_GENDER_VS}"}},{{"name":"filter","valueString":"m\uDC00"}}]}}"#
                ),
            ),
            (
                "json-unicode-escaped-controls",
                "/CodeSystem/$validate-code",
                format!(
                    r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"urn:jtp:ctrl:{tok}"}},{{"name":"code","valueCode":"C1"}},{{"name":"display","valueString":"Line1\tTab\nLine2\r\f\b\/\\"}},{{"name":"tx-resource","resource":{{"resourceType":"CodeSystem","url":"urn:jtp:ctrl:{tok}","status":"active","content":"complete","concept":[{{"code":"C1","display":"Line1\tTab\nLine2\r\f\b\/\\"}}]}}}},{{"name":"diagnostics","valueBoolean":false}}]}}"#
                ),
            ),
            (
                "json-unicode-escaped-nul",
                "/CodeSystem/$validate-code",
                format!(
                    r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"{ADMIN_GENDER}"}},{{"name":"code","valueCode":"male\u0000"}}]}}"#
                ),
            ),
        ];
        for (sub, path, raw) in unicode_payloads {
            cases.push(raw_json_case(next_id(), sub, rel, path, raw));
        }

        // A3. Numeric edge forms in count, offset, valueInteger, valueDecimal, and itemWeight
        let num_forms: &[(&str, &str)] = &[
            ("neg-zero", "-0"),
            ("zero-dot-zero", "0.0"),
            ("one-e-zero", "1e0"),
            ("one-dot-zero-zero", "1.00"),
            ("sci-15", "1.5e1"),
            ("sci-10", "100e-1"),
            ("huge-overflow", "1e309"),
            ("tiny-underflow", "1e-309"),
            ("invalid-leading-zero", "00"),
            ("invalid-leading-plus", "+5"),
            ("invalid-leading-dot", ".5"),
            ("invalid-trailing-dot", "5."),
        ];
        // Pick 5 numeric forms per scale iteration so scale=2/3 sweeps them all with seed variation
        for k in 0..5 {
            let (n_tag, n_lit) =
                num_forms[(iter * 5 + k + rng.gen_range(num_forms.len())) % num_forms.len()];
            // count / offset in $expand
            let param_name = if k % 2 == 0 { "count" } else { "offset" };
            let raw_exp = format!(
                r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"{ADMIN_GENDER_VS}"}},{{"name":"{param_name}","valueInteger":{n_lit}}}]}}"#
            );
            cases.push(raw_json_case(
                next_id(),
                format!("json-num-{param_name}-{n_tag}"),
                rel,
                "/ValueSet/$expand",
                raw_exp,
            ));

            // valueDecimal & itemWeight extension inside inline tx-resource CodeSystem
            if k < 2 {
                let raw_dec = format!(
                    r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"urn:jtp:numcs:{tok}:{k}"}},{{"name":"code","valueCode":"N1"}},{{"name":"tx-resource","resource":{{"resourceType":"CodeSystem","url":"urn:jtp:numcs:{tok}:{k}","status":"active","content":"complete","property":[{{"code":"score","type":"decimal"}},{{"code":"rank","type":"integer"}}],"concept":[{{"code":"N1","display":"Num Test","extension":[{{"url":"http://hl7.org/fhir/StructureDefinition/itemWeight","valueDecimal":{n_lit}}}],"property":[{{"code":"score","valueDecimal":{n_lit}}},{{"code":"rank","valueInteger":{n_lit}}}]}}]}}}}]}}"#
                );
                cases.push(raw_json_case(
                    next_id(),
                    format!("json-num-txres-decimal-{n_tag}"),
                    rel,
                    "/CodeSystem/$lookup",
                    raw_dec,
                ));
            }
        }

        // A4. Framing / syntax edge cases: UTF-8 BOM, unusual whitespace, trailing comma, unquoted key, truncated, deep nesting
        let framing_payloads: Vec<(&str, &str, String)> = vec![
            (
                "json-utf8-bom-prefix",
                "/CodeSystem/$validate-code",
                format!(
                    "\u{FEFF}{{\"resourceType\":\"Parameters\",\"parameter\":[{{\"name\":\"url\",\"valueUri\":\"{ADMIN_GENDER}\"}},{{\"name\":\"code\",\"valueCode\":\"male\"}}]}}"
                ),
            ),
            (
                "json-unusual-json-ws",
                "/CodeSystem/$validate-code",
                format!(
                    "\t\r\n  {{\"resourceType\"\t:\r\n\"Parameters\" , \"parameter\" : [ {{\"name\":\"url\",\"valueUri\":\"{ADMIN_GENDER}\"}} , {{\"name\":\"code\",\"valueCode\":\"female\"}} ] }}  \r\n"
                ),
            ),
            (
                "json-nonjson-ws-nbsp-vt",
                "/CodeSystem/$validate-code",
                format!(
                    "\u{000B}{{\"resourceType\":\"Parameters\",\u{00A0}\"parameter\":[{{\"name\":\"url\",\"valueUri\":\"{ADMIN_GENDER}\"}},{{\"name\":\"code\",\"valueCode\":\"male\"}}]}}"
                ),
            ),
            (
                "json-trailing-comma-obj",
                "/CodeSystem/$validate-code",
                format!(
                    r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"{ADMIN_GENDER}"}},{{"name":"code","valueCode":"male"}},],}}"#
                ),
            ),
            (
                "json-unquoted-key",
                "/CodeSystem/$validate-code",
                format!(
                    r#"{{resourceType:"Parameters",parameter:[{{name:"url",valueUri:"{ADMIN_GENDER}"}},{{name:"code",valueCode:"male"}}]}}"#
                ),
            ),
            (
                "json-truncated-mid-object",
                "/CodeSystem/$validate-code",
                format!(
                    r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"{ADMIN_GENDER}"}},{{"name":"code""#
                ),
            ),
        ];
        for (sub, path, raw) in framing_payloads {
            cases.push(raw_json_case(next_id(), sub, rel, path, raw));
        }

        // A5. Deeply nested harmless JSON (depth 40-60): nested concept chain & nested extension chain
        let depth = 40 + (rng.gen_range(21)); // 40..=60
        {
            let mut inner = format!(r#"{{"code":"LEAF_{tok}","display":"Deep Leaf {depth}"}}"#);
            for d in (0..depth).rev() {
                inner =
                    format!(r#"{{"code":"N{d}_{tok}","display":"Level {d}","concept":[{inner}]}}"#);
            }
            let deep_cs_raw = format!(
                r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"urn:jtp:deep:{tok}"}},{{"name":"code","valueCode":"LEAF_{tok}"}},{{"name":"tx-resource","resource":{{"resourceType":"CodeSystem","url":"urn:jtp:deep:{tok}","status":"active","content":"complete","concept":[{inner}]}}}}]}}"#
            );
            cases.push(raw_json_case(
                next_id(),
                format!("json-deep-nested-concepts-d{depth}"),
                rel,
                "/CodeSystem/$validate-code",
                deep_cs_raw,
            ));
        }
        {
            let ext_depth = 42 + rng.gen_range(15); // 42..=56
            let mut ext = r#"{"url":"urn:jtp:ext:leaf","valueString":"ok"}"#.to_string();
            for d in (0..ext_depth).rev() {
                ext = format!(r#"{{"url":"urn:jtp:ext:{d}","extension":[{ext}]}}"#);
            }
            let deep_ext_raw = format!(
                r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"{ADMIN_GENDER}"}},{{"name":"code","valueCode":"male","extension":[{ext}]}}]}}"#
            );
            cases.push(raw_json_case(
                next_id(),
                format!("json-deep-nested-extensions-d{ext_depth}"),
                rel,
                "/CodeSystem/$validate-code",
                deep_ext_raw,
            ));
        }
    }
}

// ---------------------------------------------------------------------------
// Part B — Text Search (`$expand filter=`, `src/text_search.rs`)
// ---------------------------------------------------------------------------

fn text_search_inline_cs(url: &str) -> Value {
    json!({
        "resourceType": "CodeSystem",
        "id": "jtp-text-cs",
        "url": url,
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "hierarchyMeaning": "is-a",
        "language": "en",
        "property": [
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"}
        ],
        "concept": [
            {
                "code": "CAFE",
                "display": "Café au lait spot",
                "designation": [
                    {"language": "fr", "value": "Tache café au lait"},
                    {"language": "de", "value": "Milchkaffeefleck"}
                ]
            },
            {
                "code": "UBER",
                "display": "Überempfindlichkeit reaction",
                "designation": [{"language": "de", "value": "Überempfindlichkeit"}]
            },
            {
                "code": "NINO",
                "display": "Niño febrile syndrome",
                "designation": [{"language": "es", "value": "Síndrome febril del niño"}]
            },
            {
                "code": "GARCON",
                "display": "Garçon façade naive test",
                "designation": [{"language": "fr", "value": "Naïve garçon façade"}]
            },
            {
                "code": "OEDEM",
                "display": "Ødem peripheral swelling",
                "designation": [{"language": "da", "value": "Perifert ødem"}]
            },
            {
                "code": "STRASSE",
                "display": "Straße vascular narrowing",
                "designation": [{"language": "de", "value": "Gefäßstraße"}]
            },
            {
                "code": "XRAY",
                "display": "Chest x-ray imaging study",
                "concept": [
                    {
                        "code": "XRAY_LAT",
                        "display": "Lateral chest x-ray view"
                    },
                    {
                        "code": "XRAY_OLD",
                        "display": "Deprecated x-ray plate",
                        "property": [{"code": "inactive", "valueBoolean": true}]
                    }
                ]
            },
            {
                "code": "COVID19",
                "display": "COVID-19 viral pneumonia"
            },
            {
                "code": "T2DM",
                "display": "Type-2 diabetes mellitus"
            },
            {
                "code": "MGDL",
                "display": "Serum glucose mg/dl measurement"
            },
            {
                "code": "CDIFF",
                "display": "C.difficile colitis infection"
            },
            {
                "code": "REGEX_META",
                "display": "Formula (a+b) [test] a*b 100% oxygen"
            },
            {
                "code": "AMI",
                "display": "Acute myocardial infarction",
                "concept": [
                    {
                        "code": "AMI_STEMI",
                        "display": "Acute ST elevation myocardial infarction"
                    }
                ]
            },
            {
                "code": "CKD",
                "display": "Chronic kidney disease inflammation"
            },
            {
                "code": "STEM_RUN",
                "display": "Running fractures and diabetic infections"
            }
        ]
    })
}

fn gen_text_search_part(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    const INLINE_FILTERS: &[(&str, &str)] = &[
        // Diacritics & Unicode folding
        ("diacritic-cafe-ascii", "cafe"),
        ("diacritic-cafe-accent", "café"),
        ("diacritic-uber-ascii", "uberempfindlichkeit"),
        ("diacritic-uber-umlaut", "über"),
        ("diacritic-nino-ascii", "nino"),
        ("diacritic-nino-tilde", "niño"),
        ("diacritic-garcon-cedilla", "garçon"),
        ("diacritic-garcon-ascii", "garcon"),
        ("diacritic-naive-accent", "naïve"),
        ("diacritic-odem-slash", "ødem"),
        ("diacritic-odem-ascii", "odem"),
        ("diacritic-strasse-eszett", "straße"),
        ("diacritic-strasse-ss", "strasse"),
        // Hyphenated & punctuated
        ("punct-xray-hyphen", "x-ray"),
        ("punct-xray-space", "x ray"),
        ("punct-covid19", "covid-19"),
        ("punct-type2", "type-2"),
        ("punct-mgdl", "mg/dl"),
        ("punct-cdiff", "c.diff"),
        // Multi-word reversed order
        ("multiword-rev-ami", "infarction acute"),
        ("multiword-rev-ckd", "disease kidney chronic"),
        // Short prefixes (1-char & 2-char)
        ("prefix-1char", "a"),
        ("prefix-2char", "ac"),
        // Leading / trailing / repeated spaces
        ("ws-padded", "  acute  myocardial  "),
        // Regex metacharacters in plain filter=
        ("regex-meta-paren", "(a+b)"),
        ("regex-meta-bracket", "[test]"),
        ("regex-meta-star", "a*b"),
        ("regex-meta-pct", "100%"),
        ("regex-meta-caret", "^acute$"),
        // Empty & whitespace-only filter=
        ("filter-empty", ""),
        ("filter-spaces", "   "),
        // Stemming
        ("stem-run", "run"),
        ("stem-infection", "infection"),
        ("stem-fracture", "fracture"),
        ("stem-inflammatory", "inflammatory"),
        ("stem-diabetes", "diabetic"),
    ];

    for iter in 0..scale {
        let tok = rand_tok(rng);
        let cs_url = format!("urn:jtp:textcs:{tok}:{iter}");
        let vs_url = format!("urn:jtp:textvs:{tok}:{iter}");
        let cs = text_search_inline_cs(&cs_url);
        let vs = json!({
            "resourceType": "ValueSet",
            "url": vs_url,
            "status": "active",
            "compose": { "include": [{ "system": cs_url }] }
        });

        // Sweep a diverse slice of inline text filters per scale iteration (12 per iter -> covers almost all by scale=3)
        for k in 0..12 {
            let (f_tag, f_val) = INLINE_FILTERS
                [(iter * 12 + k + rng.gen_range(INLINE_FILTERS.len())) % INLINE_FILTERS.len()];
            let mut ps = vec![
                p_res("valueSet", vs.clone()),
                p_res("tx-resource", cs.clone()),
                p_str("filter", f_val),
                p_int("count", *pick(rng, &[0, 5, 10, 20])),
                p_int("offset", *pick(rng, &[0, 1, 2])),
                p_bool("activeOnly", rng.gen_bool(1, 2)),
                p_bool("excludeNested", rng.gen_bool(1, 2)),
            ];
            if rng.gen_bool(1, 2) {
                ps.push(p_code(
                    "displayLanguage",
                    *pick(rng, &["en", "de", "fr", "es", "da"]),
                ));
            }
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("text-inline-{f_tag}"),
                rel,
                "/ValueSet/$expand",
                params(ps),
            ));
        }

        // Now sweep text search across EVERY available real edition in FuzzCorpus
        // (SNOMED Intl/NL/ES/US/UK, LOINC, RxNorm, NDC, UNII, OMOP, ICD-11)
        let edition_targets: &[(&str, &str, &[&str])] = &[
            (
                SCT,
                "sct",
                &[
                    "acute myocardial",
                    "myocardial acute",
                    "type-2",
                    "x-ray",
                    "diabetes",
                    "infections",
                    "a",
                    "di",
                    "  blood  ",
                    "(a+b)",
                    "[test]",
                    "100%",
                    "   ",
                ],
            ),
            (
                LOINC,
                "loinc",
                &[
                    "glucose serum",
                    "serum glucose",
                    "mg/dl",
                    "covid-19",
                    "c.diff",
                    "hemoglobin",
                    "a",
                    "mg",
                    "100%",
                    "(a+b)",
                ],
            ),
            (
                RXNORM,
                "rxnorm",
                &[
                    "acetaminophen",
                    "mg/ml",
                    "tablet oral",
                    "oral tablet",
                    "insulin",
                    "100%",
                    "[test]",
                    "  mg  ",
                ],
            ),
            (
                NDC,
                "ndc",
                &[
                    "tablet",
                    "sodium chloride",
                    "chloride sodium",
                    "mg/ml",
                    "a*b",
                    "100%",
                ],
            ),
            (
                UNII,
                "unii",
                &["acid", "sodium", "café", "a", "100%", "(a+b)"],
            ),
            (
                OMOP,
                "omop",
                &[
                    "diabetes",
                    "blood pressure",
                    "pressure blood",
                    "type-2",
                    "di",
                ],
            ),
            (
                ICD11_MMS,
                "icd11",
                &[
                    "cholera",
                    "diabetes mellitus",
                    "mellitus diabetes",
                    "type-2",
                    "acute",
                    "café",
                    "  fever  ",
                ],
            ),
        ];

        for (sys, slug, fallback_queries) in edition_targets {
            let Some(eds) = corpus.by_system.get(*sys) else {
                continue;
            };
            // For SNOMED we iterate up to 3 editions (e.g. Intl, NL, ES) to hit non-English stemmers!
            let max_eds = if *sys == SCT { 3 } else { 1 };
            for ed in eds.iter().take(max_eds) {
                let query = pick_edition_text_query(ed, rng, fallback_queries);
                let mut inc = serde_json::Map::new();
                inc.insert("system".into(), json!(sys));
                if let Some(ref v) = ed.version {
                    inc.insert("version".into(), json!(v));
                }
                let vs_ed = json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:jtp:txt:{slug}:{}:{tok}:{iter}", ed.name),
                    "status": "active",
                    "compose": { "include": [Value::Object(inc)] }
                });
                let mut ps = vec![
                    p_res("valueSet", vs_ed),
                    p_str("filter", query),
                    p_int("count", *pick(rng, &[5, 10])),
                    p_int("offset", *pick(rng, &[0, 2])),
                    p_bool("activeOnly", rng.gen_bool(1, 2)),
                    p_bool("excludeNested", rng.gen_bool(1, 2)),
                ];
                if !ed.languages.is_empty() && rng.gen_bool(1, 2) {
                    ps.push(p_code("displayLanguage", pick(rng, &ed.languages).as_str()));
                }
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("text-edition-{slug}-{}", ed.name),
                    rel,
                    "/ValueSet/$expand",
                    params(ps),
                ));
            }
        }
    }
}

fn pick_edition_text_query(ed: &EditionSample, rng: &mut Rng, fallbacks: &[&str]) -> String {
    let roll = rng.gen_range(100);
    if roll < 30 && ed.words.len() >= 2 {
        // Reversed multi-word query built from sampled words in this edition
        let w1 = pick(rng, &ed.words);
        let w2 = pick(rng, &ed.words);
        format!("{w2} {w1}")
    } else if roll < 50 && !ed.words.is_empty() {
        let w = pick(rng, &ed.words);
        if rng.gen_bool(1, 2) {
            format!("  {w}  ")
        } else {
            w.clone()
        }
    } else {
        (*pick(rng, fallbacks)).to_string()
    }
}

// ---------------------------------------------------------------------------
// Part C — Deep ICD-11 Post-Coordination (`src/edition/postcoordination.rs`)
// ---------------------------------------------------------------------------

fn gen_icd11_postcoord_part(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    let Some(mms) = first_edition(corpus, ICD11_MMS) else {
        return;
    };
    let ver_opt = mms.version.as_deref();

    // Rich curated post-coordination expressions exercising multi-extension &, / clusters,
    // reordering, duplicates, invalid axes, invalid stems/exts, and malformed syntax.
    const PC_EXPRESSIONS: &[(&str, &str)] = &[
        // 2-extension, 3-extension, 4-extension chains
        ("ext-1", "1A00&XN8P1"),
        ("ext-2-chain", "NA00.2&XK8G&XJ9NV"),
        ("ext-2-reversed", "NA00.2&XJ9NV&XK8G"),
        ("ext-3-chain", "NA00.2&XK8G&XJ9NV&XA7R50"),
        ("ext-4-chain", "NA00.2&XK8G&XJ9NV&XA7R50&XS8H"),
        ("ext-multi-severity-lat", "FA20.0&XK9K&XS25&XT5R"),
        // Duplicate extensions
        ("ext-dup-same", "NA00.2&XK8G&XK8G"),
        ("ext-dup-cholera", "1A00&XN8P1&XN8P1"),
        // `/` cluster combinations
        ("cluster-2stem", "NA00.2/PG50"),
        ("cluster-2stem-with-exts", "NA00.2&XK8G/PG50&XE3HC"),
        ("cluster-multi-exts", "NA00.2&XK8G&XJ9NV/PG50&XE3HC&XE266"),
        (
            "cluster-reversed-exts",
            "NA00.2&XJ9NV&XK8G/PG50&XE266&XE3HC",
        ),
        ("cluster-diabetes-retino", "5A11/9B71.0Z"),
        ("cluster-dup-stem", "1A00/1A00"),
        ("cluster-3stem", "NA00.2/PG50/XE3HC"),
        // Invalid axes / disallowed combinations
        ("axis-wrong-value", "1A00&XK8G"),
        ("axis-non-multiple-dup", "NA00.2&XK8G&XK9K"),
        ("axis-ext-as-stem", "XK8G&XJ9NV"),
        // Invalid stem + valid ext & valid stem + invalid ext
        ("bad-stem-valid-ext", "ZZZ99&XN8P1"),
        ("bad-stem-valid-ext2", "INVALID1&XK8G"),
        ("valid-stem-bad-ext", "1A00&NOTANEXT"),
        ("valid-stem-bad-ext2", "NA00.2&XK8G&NOEXT99"),
        // Dangling & malformed separators
        ("dangling-trailing-amp", "1A00&"),
        ("dangling-leading-amp", "&XN8P1"),
        ("dangling-trailing-slash", "NA00.2/"),
        ("dangling-leading-slash", "/PG50"),
        ("double-amp", "1A00&&XN8P1"),
        ("double-slash", "NA00.2//PG50"),
        ("amp-slash", "NA00.2&/PG50"),
        ("spaces-around-amp", "1A00 & XN8P1"),
    ];

    const SUBSUMES_PAIRS: &[(&str, &str, &str)] = &[
        ("stem-vs-pc1", "NA00.2", "NA00.2&XK8G"),
        ("pc1-vs-stem-rev", "NA00.2&XK8G", "NA00.2"),
        ("pc1-vs-pc2", "NA00.2&XK8G", "NA00.2&XK8G&XJ9NV"),
        ("pc2-vs-pc1-rev", "NA00.2&XK8G&XJ9NV", "NA00.2&XK8G"),
        ("reordered-equiv", "NA00.2&XK8G&XJ9NV", "NA00.2&XJ9NV&XK8G"),
        ("stem-vs-cluster", "NA00.2", "NA00.2/PG50"),
        ("cluster-vs-stem-rev", "NA00.2/PG50", "NA00.2"),
        ("cluster-ext-vs-cluster", "NA00.2&XK8G/PG50", "NA00.2/PG50"),
        ("cholera-stem-vs-ext", "1A00", "1A00&XN8P1"),
        ("unrelated-stems-pc", "1A00&XN8P1", "NA00.2&XK8G"),
        ("invalid-lhs-pc", "1A00&&XN8P1", "1A00"),
    ];

    for iter in 0..scale {
        let tok = rand_tok(rng);

        // 1. $lookup across 6 post-coordinated expressions per scale iteration
        for k in 0..6 {
            let (tag, expr) = PC_EXPRESSIONS
                [(iter * 6 + k + rng.gen_range(PC_EXPRESSIONS.len())) % PC_EXPRESSIONS.len()];
            let lang = *pick(rng, &["en", "fr", "es"]);
            let mut ps = vec![
                p_uri("system", ICD11_MMS),
                p_code("code", expr),
                p_code("property", "*"),
                p_bool("post-coordination-metadata", rng.gen_bool(1, 2)),
                p_code("displayLanguage", lang),
            ];
            if let Some(v) = ver_opt
                && rng.gen_bool(1, 2)
            {
                ps.push(p_str("version", v));
            }
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("icd11-pc-lookup-{tag}"),
                rel,
                "/CodeSystem/$lookup",
                params(ps),
            ));
        }

        // 2. $validate-code on CodeSystem across 6 post-coordinated expressions
        for k in 0..6 {
            let (tag, expr) = PC_EXPRESSIONS
                [(iter * 6 + k + 3 + rng.gen_range(PC_EXPRESSIONS.len())) % PC_EXPRESSIONS.len()];
            let lang = *pick(rng, &["en", "fr", "es"]);
            let mut ps = vec![
                p_uri("url", ICD11_MMS),
                p_code("code", expr),
                p_code("displayLanguage", lang),
            ];
            if rng.gen_bool(1, 3) {
                ps.push(p_str("display", format!("Wrong PC Display {tok}")));
            }
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("icd11-pc-vc-cs-{tag}"),
                rel,
                "/CodeSystem/$validate-code",
                params(ps),
            ));
        }

        // 3. $validate-code on inline ValueSet with `concept is-a <stem>` filter!
        let (stem_base, pc_candidate, vs_tag) = *pick(
            rng,
            &[
                ("NA00.2", "NA00.2&XK8G", "isa-match-1ext"),
                ("NA00.2", "NA00.2&XK8G&XJ9NV", "isa-match-2ext"),
                ("NA00.2", "NA00.2&XK8G/PG50&XE3HC", "isa-match-cluster"),
                ("1A00", "1A00&XN8P1", "isa-match-cholera"),
                ("1A00", "NA00.2&XK8G", "isa-mismatch"),
                ("NA00.2", "NA00.2&NOTANEXT", "isa-invalid-ext"),
            ],
        );
        let vs_isa_url = format!("urn:jtp:icd11:isa:{tok}:{iter}");
        let mut inc = serde_json::Map::new();
        inc.insert("system".into(), json!(ICD11_MMS));
        if let Some(v) = ver_opt
            && rng.gen_bool(1, 2)
        {
            inc.insert("version".into(), json!(v));
        }
        inc.insert(
            "filter".into(),
            json!([{"property": "concept", "op": "is-a", "value": stem_base}]),
        );
        let vs_isa = json!({
            "resourceType": "ValueSet",
            "url": vs_isa_url,
            "status": "active",
            "compose": { "include": [Value::Object(inc)] }
        });
        cases.push(FuzzCase::post(
            next_id(),
            FAM,
            format!("icd11-pc-vc-vs-{vs_tag}"),
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_uri("url", &vs_isa_url),
                p_uri("system", ICD11_MMS),
                p_code("code", pc_candidate),
                p_res("tx-resource", vs_isa),
            ]),
        ));

        // 4. Dynamic corpus stem combined with extension code via $validate-code & $lookup
        if !mms.active_codes.is_empty() {
            let (dyn_stem, _) = pick(rng, &mms.active_codes);
            let ext = *pick(rng, &["XK8G", "XJ9NV", "XN8P1", "XS8H", "NOEXT"]);
            let dyn_expr = format!("{dyn_stem}&{ext}");
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                "icd11-pc-vc-dynamic-stem-ext",
                rel,
                "/CodeSystem/$validate-code",
                params(vec![p_uri("url", ICD11_MMS), p_code("code", &dyn_expr)]),
            ));
        }

        // 5. $subsumes across 4 post-coordination pairs per scale iteration
        for k in 0..4 {
            let (tag, a, b) = SUBSUMES_PAIRS
                [(iter * 4 + k + rng.gen_range(SUBSUMES_PAIRS.len())) % SUBSUMES_PAIRS.len()];
            cases.push(FuzzCase::post(
                next_id(),
                FAM,
                format!("icd11-pc-subsumes-{tag}"),
                rel,
                "/CodeSystem/$subsumes",
                params(vec![
                    p_uri("system", ICD11_MMS),
                    p_code("codeA", a),
                    p_code("codeB", b),
                ]),
            ));
        }
    }
}

/// Entry point for `json_text_postcoord_deep` (alias `jtp`).
pub fn gen_json_text_postcoord_deep(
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
    gen_raw_json_part(rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_text_search_part(corpus, rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_icd11_postcoord_part(corpus, rng, eff_scale, rel, &mut next_id, &mut cases);
    cases
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rich_corpus() -> FuzzCorpus {
        let mut corpus = FuzzCorpus::default();
        for (name, sys, codes, words, langs) in [
            (
                "sct-intl",
                SCT,
                vec![("404684003", "Clinical finding")],
                vec!["acute", "myocardial", "infarction"],
                vec!["en"],
            ),
            (
                "sct-nl",
                SCT,
                vec![("73211009", "Diabetes mellitus")],
                vec!["diabetes", "bloeddruk"],
                vec!["nl", "en"],
            ),
            (
                "loinc",
                LOINC,
                vec![("2345-7", "Glucose [Mass/volume] in Serum or Plasma")],
                vec!["glucose", "serum", "plasma"],
                vec!["en"],
            ),
            (
                "rxnorm",
                RXNORM,
                vec![("161", "acetaminophen")],
                vec!["acetaminophen", "tablet"],
                vec!["en"],
            ),
            (
                "ndc",
                NDC,
                vec![("0002-3227-30", "Atomoxetine")],
                vec!["capsule", "oral"],
                vec!["en"],
            ),
            (
                "unii",
                UNII,
                vec![("362O9ITL9D", "ACETAMINOPHEN")],
                vec!["acetaminophen", "acid"],
                vec!["en"],
            ),
            (
                "omop",
                OMOP,
                vec![("201826", "Type 2 diabetes mellitus")],
                vec!["diabetes", "mellitus"],
                vec!["en"],
            ),
            (
                "icd11-mms",
                ICD11_MMS,
                vec![
                    ("1A00", "Cholera"),
                    ("NA00.2", "Superficial injury of nose"),
                ],
                vec!["cholera", "injury", "nose"],
                vec!["en", "fr", "es"],
            ),
        ] {
            let ed = EditionSample {
                name: name.into(),
                system: sys.into(),
                version: Some("2026".into()),
                active_codes: codes
                    .into_iter()
                    .map(|(c, d)| (c.into(), d.into()))
                    .collect(),
                words: words.into_iter().map(String::from).collect(),
                languages: langs.into_iter().map(String::from).collect(),
                ..Default::default()
            };
            corpus.editions.insert(name.into(), ed.clone());
            corpus.by_system.entry(sys.into()).or_default().push(ed);
        }
        corpus
    }

    #[test]
    fn test_jtp_determinism_and_seed_sensitivity() {
        let corpus = rich_corpus();
        let c1 = gen_json_text_postcoord_deep(&corpus, &mut Rng::seed(101), 2, "r4");
        let c2 = gen_json_text_postcoord_deep(&corpus, &mut Rng::seed(101), 2, "r4");
        let c3 = gen_json_text_postcoord_deep(&corpus, &mut Rng::seed(202), 2, "r4");

        assert_eq!(
            serde_json::to_string(&c1).unwrap(),
            serde_json::to_string(&c2).unwrap()
        );
        assert_ne!(
            serde_json::to_string(&c1).unwrap(),
            serde_json::to_string(&c3).unwrap()
        );
    }

    #[test]
    fn test_jtp_scale_monotonicity() {
        let corpus = rich_corpus();
        let s1 = gen_json_text_postcoord_deep(&corpus, &mut Rng::seed(55), 1, "r4");
        let s2 = gen_json_text_postcoord_deep(&corpus, &mut Rng::seed(55), 2, "r4");
        let s3 = gen_json_text_postcoord_deep(&corpus, &mut Rng::seed(55), 3, "r4");

        assert!(
            s1.len() >= 60,
            "expected >=60 cases at scale=1, got {}",
            s1.len()
        );
        assert!(s2.len() > s1.len());
        assert!(s3.len() > s2.len());
    }

    #[test]
    fn test_jtp_graceful_skip_without_icd11_and_full_coverage_with_icd11() {
        // Without ICD-11: Parts A and B still run cleanly, Part C is gracefully skipped
        let empty = FuzzCorpus::default();
        let without = gen_json_text_postcoord_deep(&empty, &mut Rng::seed(7), 1, "r4");
        assert!(without.iter().any(|c| c.subkind.starts_with("json-")));
        assert!(
            without
                .iter()
                .any(|c| c.subkind.starts_with("text-inline-"))
        );
        assert!(!without.iter().any(|c| c.subkind.starts_with("icd11-pc-")));

        // With full corpus: Parts A, B (inline + all editions), and C all emit cases
        let full = rich_corpus();
        let with = gen_json_text_postcoord_deep(&full, &mut Rng::seed(7), 2, "r4");
        for prefix in [
            "json-dup-",
            "json-unicode-",
            "json-num-",
            "json-utf8-bom-prefix",
            "json-deep-nested-",
            "text-inline-",
            "text-edition-sct-",
            "text-edition-loinc-",
            "text-edition-rxnorm-",
            "text-edition-ndc-",
            "text-edition-unii-",
            "text-edition-omop-",
            "text-edition-icd11-",
            "icd11-pc-lookup-",
            "icd11-pc-vc-cs-",
            "icd11-pc-vc-vs-",
            "icd11-pc-subsumes-",
        ] {
            assert!(
                with.iter().any(|c| c.subkind.starts_with(prefix)),
                "missing expected subkind prefix {prefix}"
            );
        }

        // Verify raw_body is populated with UTF-8 BOM and surrogate escapes in Part A
        assert!(with.iter().any(|c| {
            c.raw_body
                .as_deref()
                .is_some_and(|b| b.starts_with('\u{FEFF}'))
        }));
        assert!(with.iter().any(|c| {
            c.raw_body
                .as_deref()
                .is_some_and(|b| b.contains(r"\uD83D\uDE00"))
        }));
    }
}
