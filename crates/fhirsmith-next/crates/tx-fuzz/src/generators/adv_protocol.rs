//! Seeded adversarial compose-graph, protocol & HTTP mutator generator (`adversarial_protocol`).
//!
//! Genuinely seed-driven via `rng: &mut Rng` — different `--seed` values produce distinct
//! mutated compose graphs, parameter combinations, Unicode/boundary strings, batch/ConceptMap
//! payloads, and HTTP/REST search mutations while remaining 100% deterministic for any given seed.
//!
//! Strictly JSON-only (`fhirsmith-next` does not support FHIR XML).
//!
//! Targets four high-yield adversarial surfaces:
//! 1. **Mutated `tx-resource` Compose Graphs & Supplement Meshes** (`$expand`, `$validate-code`)
//! 2. **Adversarial Parameters / JSON Types / Unicode / Boundary Values** (`$expand`,
//!    `$validate-code`, `$lookup`, `$subsumes`, `$translate`)
//! 3. **Mutated `$batch-validate-code` & `$translate` ConceptMaps**
//! 4. **Adversarial HTTP & REST Search** (JSON-only)

use serde_json::{Map, Value, json};

use crate::types::{FuzzCase, FuzzCorpus, Rng};

use super::{
    ADMIN_GENDER, ADMIN_GENDER_VS, BCP47, EXT_SUPP_GLOBAL, EXT_SUPP_TYPE, EXT_VS_SUPP,
    EXT_VS_UNCLOSED, ISO3166, ISO4217, LANGUAGES_VS, LOINC, MIME, RXNORM, SCT, UCUM, USPS,
    case_raw, choose_weighted, form_encode, gen_inclusive, p_bool, p_canon, p_cc, p_code, p_coding,
    p_int, p_res, p_str, p_uri, params, pick, pick_edition, qs, rand_tok as rand_token,
    shuffled_schedule, synth_inline_cs,
};

pub const FAM: &str = "adversarial_protocol";

// ---------------------------------------------------------------------------
// Procedural string, Unicode, boundary, and resource helpers
// ---------------------------------------------------------------------------

/// Generate a seed-driven adversarial string spanning CJK, RTL/BiDi, diacritics/NFC-NFD,
/// astral emoji/ZWJ, quotes/backslashes/control chars, SQL-like probes, regex metachars,
/// overlong strings (500+ chars), and whitespace edge cases.
fn adv_string(rng: &mut Rng) -> String {
    let cat = rng.gen_range(9);
    adv_string_category(rng, cat)
}

fn adv_string_category(rng: &mut Rng, cat: usize) -> String {
    match cat % 9 {
        // 0: CJK
        0 => (*pick(
            rng,
            &[
                "糖尿病",
                "東京病院",
                "中文测试コード",
                "한국어코드",
                "診療記録-2026",
                "心筋梗塞",
            ],
        ))
        .to_string(),
        // 1: Arabic / Hebrew RTL & BiDi control chars
        1 => (*pick(
            rng,
            &[
                "السكري",
                "שלום",
                "code\u{202E}txet\u{202C}",
                "مريض-42",
                "מערכת\u{200F}א-123",
                "عربي/עברית",
            ],
        ))
        .to_string(),
        // 2: Diacritics & combining marks (NFC vs NFD)
        2 => (*pick(
            rng,
            &[
                "caf\u{00E9}",
                "cafe\u{0301}",
                "na\u{00EF}ve",
                "a\u{0300}\u{0301}\u{0302}\u{0303}\u{0308}",
                "Z\u{0336}a\u{0301}l\u{0323}g\u{0308}o",
                "re\u{0301}sume\u{0301}",
            ],
        ))
        .to_string(),
        // 3: Astral emoji & ZWJ sequences
        3 => (*pick(
            rng,
            &[
                "🏥💊",
                "👨\u{200D}👩\u{200D}👧\u{200D}👦",
                "🩺-test-🧬",
                "🏳\u{FE0F}\u{200D}🌈",
                "🧬🔬🧪",
            ],
        ))
        .to_string(),
        // 4: Quotes, backslashes & control characters
        4 => (*pick(
            rng,
            &[
                "a\"b'c\\d",
                "line1\nline2",
                "tab\there",
                "cr\r\nlf",
                "ctrl\u{0007}\u{0008}end",
                "\\\"quoted\\\"",
            ],
        ))
        .to_string(),
        // 5: SQL-injection-like strings
        5 => (*pick(
            rng,
            &[
                "' OR 1=1 --",
                "'; DROP TABLE concepts; --",
                "%; DROP TABLE",
                "%\" OR \"\"=\"",
                "1 UNION SELECT * FROM sqlite_master --",
                "admin'--",
            ],
        ))
        .to_string(),
        // 6: Regex metacharacters & ReDoS-like probes
        6 => (*pick(
            rng,
            &[
                "(a+)+$",
                "[unclosed",
                "\\d+\\w*(",
                "^.*(?<!foo)[a-z]{1,99}$",
                "a|b|c*+?",
                "\\",
                "((a|a)+)$",
            ],
        ))
        .to_string(),
        // 7: Overlong strings (520..900 chars)
        7 => {
            let chunk = *pick(rng, &["advcode_", "糖尿病_", "caf\u{00E9}-", "X9-0/"]);
            let reps = gen_inclusive(rng, 70, 120);
            let mut s = String::with_capacity(chunk.len() * reps + 16);
            for _ in 0..reps {
                s.push_str(chunk);
            }
            s.push_str(&rand_token(rng));
            s
        }
        // 8: Whitespace-only & leading/trailing whitespace
        _ => (*pick(
            rng,
            &[
                "   ",
                "\t\n ",
                " male",
                "male ",
                "  male  ",
                "\u{00A0}male\u{200B}",
                " ",
            ],
        ))
        .to_string(),
    }
}

/// Build a shuffled schedule of length `total` that covers all `num_kinds` kinds fairly
/// before cycling with fresh random shuffles.
/// Pick a `(system, code, display)` from loaded corpus editions when available,
/// or fall back to built-in FHIR/procedural terminologies.
fn pick_system_code(corpus: &FuzzCorpus, rng: &mut Rng) -> (String, String, String) {
    let candidates: &[&str] = &[SCT, LOINC, RXNORM];
    if rng.gen_bool(35, 100) {
        let sys = *pick(rng, candidates);
        if let Some(ed) = pick_edition(corpus, rng, sys)
            && !ed.active_codes.is_empty()
        {
            let (c, d) = pick(rng, &ed.active_codes);
            return (sys.to_string(), c.clone(), d.clone());
        }
    }
    match rng.gen_range(5) {
        0 => {
            let (c, d) = *pick(
                rng,
                &[
                    ("male", "Male"),
                    ("female", "Female"),
                    ("other", "Other"),
                    ("unknown", "Unknown"),
                ],
            );
            (ADMIN_GENDER.to_string(), c.to_string(), d.to_string())
        }
        1 => {
            let c = *pick(rng, &["mg/dL", "mm[Hg]", "kg/m2", "10*6/uL", "mL/min"]);
            (UCUM.to_string(), c.to_string(), c.to_string())
        }
        2 => {
            let c = *pick(rng, &["en", "en-US", "de-DE", "fr-CA", "ja"]);
            (BCP47.to_string(), c.to_string(), String::new())
        }
        3 => {
            let c = *pick(rng, &["US", "DE", "FR", "JP", "GB"]);
            (ISO3166.to_string(), c.to_string(), String::new())
        }
        _ => {
            let c = *pick(rng, &["USD", "EUR", "JPY", "GBP"]);
            (ISO4217.to_string(), c.to_string(), String::new())
        }
    }
}

/// Build a compact procedural CodeSystem with predictable codes + hierarchy + properties +
/// designations + inactive/abstract flags, parameterized by version and content mode.
fn make_mutated_cs(
    rng: &mut Rng,
    url: &str,
    version: Option<&str>,
    content: &str,
    include_extra_unicode: bool,
    tag: &str,
) -> (Value, Vec<String>) {
    let n_roots = gen_inclusive(rng, 2, 4);
    let mut codes = Vec::new();
    let mut concepts = Vec::new();

    if content != "not-present" {
        for r in 0..n_roots {
            let root_code = format!("R{r}");
            codes.push(root_code.clone());
            let root_abstract = r == 0 && rng.gen_bool(55, 100);
            let root_inactive = r == 1 && rng.gen_bool(45, 100);
            let grp = *pick(rng, &["gA", "gB", "gC"]);
            let rank = gen_inclusive(rng, 1, 50) as i64;

            let n_ch = gen_inclusive(rng, 1, 3);
            let mut children = Vec::new();
            for j in 0..n_ch {
                let ch_code = format!("R{r}_{j}");
                codes.push(ch_code.clone());
                let ch_inactive = rng.gen_bool(28, 100);
                let ch_abstract = rng.gen_bool(20, 100);
                let ch_grp = *pick(rng, &["gA", "gB", "gC"]);
                let mut ch_props = vec![
                    json!({"code": "group", "valueCode": ch_grp}),
                    json!({"code": "rank", "valueInteger": (rank + (j as i64) + 1)}),
                ];
                if ch_inactive {
                    ch_props.push(json!({"code": "inactive", "valueBoolean": true}));
                    ch_props.push(json!({"code": "status", "valueCode": "retired"}));
                } else {
                    ch_props.push(json!({"code": "status", "valueCode": "active"}));
                }
                if ch_abstract {
                    ch_props.push(json!({"code": "notSelectable", "valueBoolean": true}));
                }
                let mut ch = json!({
                    "code": ch_code,
                    "display": format!("Child {ch_code} ({tag})"),
                    "property": ch_props,
                    "designation": [
                        {"language": "de", "value": format!("Kind {ch_code}")},
                        {"language": "fr", "value": format!("Enfant {ch_code}")},
                    ]
                });
                if j == 0 && rng.gen_bool(50, 100) {
                    let gc_code = format!("R{r}_{j}_G");
                    codes.push(gc_code.clone());
                    ch.as_object_mut().unwrap().insert(
                        "concept".into(),
                        json!([{
                            "code": gc_code,
                            "display": format!("Grandchild {gc_code}"),
                            "property": [
                                {"code": "group", "valueCode": ch_grp},
                                {"code": "status", "valueCode": "active"},
                            ],
                            "designation": [
                                {"language": "es", "value": format!("Nieto {gc_code}")},
                            ]
                        }]),
                    );
                }
                children.push(ch);
            }

            let mut root_props = vec![
                json!({"code": "group", "valueCode": grp}),
                json!({"code": "rank", "valueInteger": rank}),
            ];
            if root_abstract {
                root_props.push(json!({"code": "notSelectable", "valueBoolean": true}));
            }
            if root_inactive {
                root_props.push(json!({"code": "inactive", "valueBoolean": true}));
                root_props.push(json!({"code": "status", "valueCode": "retired"}));
            } else {
                root_props.push(json!({"code": "status", "valueCode": "active"}));
            }
            concepts.push(json!({
                "code": root_code,
                "display": format!("Root {root_code} ({tag})"),
                "property": root_props,
                "designation": [
                    {"language": "de", "value": format!("Wurzel {root_code}")},
                    {"language": "fr", "value": format!("Racine {root_code}")},
                ],
                "concept": children,
            }));
        }

        if include_extra_unicode {
            let uni_codes = [
                ("caf\u{00E9}", "NFC Cafe"),
                ("cafe\u{0301}", "NFD Cafe"),
                ("糖尿病", "CJK Diabetes"),
                ("السكري", "Arabic Diabetes"),
                ("🏥💊", "Emoji Clinic"),
                ("a\"b\\c", "Quotes Slash"),
            ];
            let k = gen_inclusive(rng, 2, 4);
            for (uc, ud) in rng.sample(&uni_codes, k) {
                codes.push((*uc).to_string());
                concepts.push(json!({
                    "code": uc,
                    "display": ud,
                    "property": [{"code": "group", "valueCode": "gU"}],
                }));
            }
        }
    }

    let mut obj = Map::new();
    obj.insert("resourceType".into(), json!("CodeSystem"));
    obj.insert("id".into(), json!(format!("advp-cs-{tag}")));
    obj.insert("url".into(), json!(url));
    if let Some(v) = version {
        obj.insert("version".into(), json!(v));
    }
    obj.insert("status".into(), json!(*pick(rng, &["active", "draft"])));
    obj.insert("content".into(), json!(content));
    obj.insert("caseSensitive".into(), json!(rng.gen_bool(75, 100)));
    obj.insert(
        "hierarchyMeaning".into(),
        json!(*pick(rng, &["is-a", "grouped-by", "part-of"])),
    );
    if rng.gen_bool(30, 100) {
        obj.insert("versionNeeded".into(), json!(true));
    }
    obj.insert(
        "property".into(),
        json!([
            {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"},
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
            {"code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean"},
            {"code": "group", "uri": "urn:advp:prop:group", "type": "code"},
            {"code": "rank", "uri": "urn:advp:prop:rank", "type": "integer"},
        ]),
    );
    if !concepts.is_empty() {
        obj.insert("concept".into(), Value::Array(concepts));
    }
    (Value::Object(obj), codes)
}

/// Build a supplement CodeSystem targeting `base_url` (optionally pinned to `base_ver`).
fn make_mutated_supplement(
    rng: &mut Rng,
    base_url: &str,
    base_ver: Option<&str>,
    codes: &[String],
    layer: usize,
    tag: &str,
) -> (String, Value) {
    let supp_url = format!("urn:advp:supp:{tag}:L{layer}");
    let target = match base_ver {
        Some(v) if rng.gen_bool(55, 100) => format!("{base_url}|{v}"),
        _ => base_url.to_string(),
    };
    let lang = *pick(rng, &["de", "fr", "es", "ja", "en", "nl"]);
    let prop_code = format!("suppProp{layer}");
    let k = codes.len().min(gen_inclusive(rng, 2, 5));
    let sampled = rng.sample(codes, k);
    let concepts: Vec<Value> = sampled
        .into_iter()
        .map(|c| {
            json!({
                "code": c,
                "designation": [
                    {
                        "language": lang,
                        "value": format!("L{layer}-{lang}-{c}")
                    },
                    {
                        "language": "en",
                        "use": {"system": SCT, "code": "900000000000013009", "display": "Synonym"},
                        "value": format!("SuppL{layer} Syn {c}")
                    }
                ],
                "property": [
                    {"code": prop_code, "valueString": format!("v{layer}-{c}")},
                    {"code": "suppTier", "valueCode": format!("tier{layer}")},
                ]
            })
        })
        .collect();

    let mut exts = Vec::new();
    if rng.gen_bool(40, 100) {
        exts.push(json!({
            "url": EXT_SUPP_GLOBAL,
            "valueBoolean": true,
        }));
    }
    if rng.gen_bool(45, 100) {
        exts.push(json!({
            "url": EXT_SUPP_TYPE,
            "valueCode": *pick(rng, &["designation", "property", "display"]),
        }));
    }

    let mut obj = Map::new();
    obj.insert("resourceType".into(), json!("CodeSystem"));
    obj.insert("id".into(), json!(format!("advp-supp-{tag}-l{layer}")));
    obj.insert("url".into(), json!(supp_url));
    obj.insert("version".into(), json!(format!("1.{layer}.0")));
    obj.insert("status".into(), json!("active"));
    obj.insert("content".into(), json!("supplement"));
    obj.insert("supplements".into(), json!(target));
    if !exts.is_empty() {
        obj.insert("extension".into(), Value::Array(exts));
    }
    obj.insert(
        "property".into(),
        json!([
            {"code": prop_code, "uri": format!("urn:advp:prop:{prop_code}"), "type": "string"},
            {"code": "suppTier", "uri": "urn:advp:prop:suppTier", "type": "code"},
        ]),
    );
    obj.insert("concept".into(), Value::Array(concepts));
    (supp_url, Value::Object(obj))
}

/// Randomly attach expand flags (`activeOnly`, `excludeNotForUI`, `excludeNested`,
/// `includeDesignations`, `includeDefinition`, `property`, `displayLanguage`, `count`, `offset`).
fn push_random_expand_flags(rng: &mut Rng, ps: &mut Vec<Value>) {
    if rng.gen_bool(55, 100) {
        ps.push(p_bool("activeOnly", rng.gen_bool(1, 2)));
    }
    if rng.gen_bool(45, 100) {
        ps.push(p_bool("excludeNotForUI", rng.gen_bool(1, 2)));
    }
    if rng.gen_bool(50, 100) {
        ps.push(p_bool("excludeNested", rng.gen_bool(1, 2)));
    }
    if rng.gen_bool(50, 100) {
        ps.push(p_bool("includeDesignations", rng.gen_bool(1, 2)));
    }
    if rng.gen_bool(30, 100) {
        ps.push(p_bool("includeDefinition", rng.gen_bool(1, 2)));
    }
    if rng.gen_bool(55, 100) {
        let props: &[&str] = &[
            "*",
            "status",
            "inactive",
            "notSelectable",
            "group",
            "rank",
            "suppTier",
            "suppProp0",
        ];
        let k = gen_inclusive(rng, 1, 2);
        for p in rng.sample(props, k) {
            ps.push(p_code("property", *p));
        }
    }
    if rng.gen_bool(50, 100) {
        let lang = *pick(
            rng,
            &["de", "fr", "es", "ja", "en", "fr-CA, de;q=0.7, en;q=0.4"],
        );
        ps.push(p_code("displayLanguage", lang));
    }
    if rng.gen_bool(60, 100) {
        ps.push(p_int("count", *pick(rng, &[0, 1, 3, 5, 15])));
    }
    if rng.gen_bool(45, 100) {
        ps.push(p_int("offset", *pick(rng, &[0, 1, 2, 10])));
    }
}

// ---------------------------------------------------------------------------
// Surface A: Mutated `tx-resource` Compose Graphs & Supplement Meshes
// ---------------------------------------------------------------------------

fn gen_surface_a_compose_and_supplements(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    out: &mut Vec<FuzzCase>,
) {
    let total = 10 + 9 * scale;
    let schedule = shuffled_schedule(rng, 7, total);

    for (idx, kind) in schedule.into_iter().enumerate() {
        let tok = rand_token(rng);
        let tag = format!("{rel}-{idx}-{tok}");

        match kind {
            // 0: Multi-hop ValueSet import chain (depth 2..6)
            0 => {
                let depth = gen_inclusive(rng, 2, 6);
                let cs_url = format!("urn:advp:chain:cs:{tag}");
                let (cs, codes) =
                    make_mutated_cs(rng, &cs_url, Some("1.0"), "complete", false, &tag);
                let mut vs_list = Vec::with_capacity(depth);
                let vs_urls: Vec<String> = (0..depth)
                    .map(|d| format!("urn:advp:chain:vs:{tag}:d{d}"))
                    .collect();

                for d in 0..depth {
                    let is_leaf = d + 1 == depth;
                    let mut includes = Vec::new();
                    let mut excludes = Vec::new();

                    if is_leaf {
                        if rng.gen_bool(50, 100) {
                            includes.push(json!({
                                "system": cs_url,
                                "filter": [{
                                    "property": "group",
                                    "op": *pick(rng, &["=", "in"]),
                                    "value": *pick(rng, &["gA", "gA,gB", "gB,gC"]),
                                }]
                            }));
                        } else {
                            let k = codes.len().min(gen_inclusive(rng, 2, 5));
                            let picked: Vec<Value> = rng
                                .sample(&codes, k)
                                .into_iter()
                                .map(|c| json!({"code": c}))
                                .collect();
                            includes.push(json!({"system": cs_url, "concept": picked}));
                        }
                    } else {
                        // Import next hop; occasionally intersect with a CS filter at the same include
                        if rng.gen_bool(35, 100) {
                            includes.push(json!({
                                "valueSet": [vs_urls[d + 1]],
                                "system": cs_url,
                                "filter": [{
                                    "property": "group",
                                    "op": "in",
                                    "value": "gA,gB",
                                }]
                            }));
                        } else {
                            includes.push(json!({ "valueSet": [vs_urls[d + 1]] }));
                        }
                        if rng.gen_bool(30, 100) && !codes.is_empty() {
                            let extra_c = pick(rng, &codes);
                            includes.push(json!({
                                "system": cs_url,
                                "concept": [{"code": extra_c}],
                            }));
                        }
                        if rng.gen_bool(35, 100) && !codes.is_empty() {
                            let excl_c = pick(rng, &codes);
                            excludes.push(json!({
                                "system": cs_url,
                                "concept": [{"code": excl_c}],
                            }));
                        }
                    }

                    let mut compose = Map::new();
                    if rng.gen_bool(35, 100) {
                        compose.insert("inactive".into(), json!(rng.gen_bool(1, 2)));
                    }
                    compose.insert("include".into(), Value::Array(includes));
                    if !excludes.is_empty() {
                        compose.insert("exclude".into(), Value::Array(excludes));
                    }
                    vs_list.push(json!({
                        "resourceType": "ValueSet",
                        "id": format!("advp-chain-{tag}-d{d}"),
                        "url": vs_urls[d],
                        "version": "1.0",
                        "status": "active",
                        "compose": Value::Object(compose),
                    }));
                }

                // Optionally drop one deep hop to probe missing-VS chain errors
                let drop_deep = depth >= 3 && rng.gen_bool(20, 100);
                let use_expand = rng.gen_bool(65, 100);
                let mut tx_res: Vec<Value> = vec![cs];
                for (d, vs) in vs_list.iter().enumerate().skip(1) {
                    if drop_deep && d == depth - 1 {
                        continue;
                    }
                    tx_res.push(vs.clone());
                }
                rng.shuffle(&mut tx_res);

                let mut ps = Vec::new();
                if rng.gen_bool(55, 100) {
                    ps.push(p_res("valueSet", vs_list[0].clone()));
                } else {
                    ps.push(p_uri("url", &vs_urls[0]));
                    tx_res.push(vs_list[0].clone());
                }
                for r in tx_res {
                    ps.push(p_res("tx-resource", r));
                }

                if use_expand {
                    push_random_expand_flags(rng, &mut ps);
                    out.push(FuzzCase::post(
                        next_id(),
                        FAM,
                        format!("graph-chain-d{depth}"),
                        rel,
                        "/ValueSet/$expand",
                        params(ps),
                    ));
                } else {
                    let probe = codes
                        .first()
                        .map(|_| pick(rng, &codes).as_str())
                        .unwrap_or("R0");
                    ps.push(p_uri("system", &cs_url));
                    ps.push(p_code("code", probe));
                    out.push(FuzzCase::post(
                        next_id(),
                        FAM,
                        format!("graph-chain-vc-d{depth}"),
                        rel,
                        "/ValueSet/$validate-code",
                        params(ps),
                    ));
                }
            }

            // 1: Diamond DAG (A -> B, C -> D) with union, intersection, or set-difference
            1 => {
                let cs_url = format!("urn:advp:dag:cs:{tag}");
                let (cs, codes) =
                    make_mutated_cs(rng, &cs_url, Some("1.0"), "complete", false, &tag);
                let url_a = format!("urn:advp:dag:a:{tag}");
                let url_b = format!("urn:advp:dag:b:{tag}");
                let url_c = format!("urn:advp:dag:c:{tag}");
                let url_d = format!("urn:advp:dag:d:{tag}");

                let vs_d = json!({
                    "resourceType": "ValueSet",
                    "url": url_d,
                    "status": "active",
                    "compose": { "include": [{ "system": cs_url }] }
                });
                let excl_b = codes.first().cloned().unwrap_or_else(|| "R0".into());
                let excl_c = codes.last().cloned().unwrap_or_else(|| "R1".into());
                let vs_b = json!({
                    "resourceType": "ValueSet",
                    "url": url_b,
                    "status": "active",
                    "compose": {
                        "include": [{ "valueSet": [url_d] }],
                        "exclude": [{ "system": cs_url, "concept": [{"code": excl_b}] }]
                    }
                });
                let vs_c = json!({
                    "resourceType": "ValueSet",
                    "url": url_c,
                    "status": "active",
                    "compose": {
                        "include": [{
                            "valueSet": [url_d],
                            "system": cs_url,
                            "filter": [{"property": "group", "op": "in", "value": "gA,gB"}]
                        }],
                        "exclude": [{ "system": cs_url, "concept": [{"code": excl_c}] }]
                    }
                });

                let mode = *pick(rng, &["union", "intersect", "diff"]);
                let vs_a = match mode {
                    "union" => json!({
                        "resourceType": "ValueSet",
                        "url": url_a,
                        "status": "active",
                        "compose": {
                            "include": [
                                { "valueSet": [url_b] },
                                { "valueSet": [url_c] }
                            ]
                        }
                    }),
                    "intersect" => json!({
                        "resourceType": "ValueSet",
                        "url": url_a,
                        "status": "active",
                        "compose": {
                            "include": [{ "valueSet": [url_b, url_c] }]
                        }
                    }),
                    _ => json!({
                        "resourceType": "ValueSet",
                        "url": url_a,
                        "status": "active",
                        "compose": {
                            "include": [{ "valueSet": [url_b] }],
                            "exclude": [{ "valueSet": [url_c] }]
                        }
                    }),
                };

                let mut tx_res = vec![cs, vs_b, vs_c, vs_d];
                rng.shuffle(&mut tx_res);
                let mut ps = vec![p_res("valueSet", vs_a)];
                for r in tx_res {
                    ps.push(p_res("tx-resource", r));
                }

                if rng.gen_bool(65, 100) {
                    push_random_expand_flags(rng, &mut ps);
                    out.push(FuzzCase::post(
                        next_id(),
                        FAM,
                        format!("graph-diamond-{mode}"),
                        rel,
                        "/ValueSet/$expand",
                        params(ps),
                    ));
                } else {
                    let probe = if codes.is_empty() {
                        "R0"
                    } else {
                        pick(rng, &codes).as_str()
                    };
                    ps.push(p_uri("system", &cs_url));
                    ps.push(p_code("code", probe));
                    out.push(FuzzCase::post(
                        next_id(),
                        FAM,
                        format!("graph-diamond-vc-{mode}"),
                        rel,
                        "/ValueSet/$validate-code",
                        params(ps),
                    ));
                }
            }

            // 2: Cycles (self-cycle, 2-cycle, 3-cycle, exclude-cycle; inline vs deferred)
            2 => {
                let cs_url = format!("urn:advp:cyc:cs:{tag}");
                let (cs, codes) =
                    make_mutated_cs(rng, &cs_url, Some("1.0"), "complete", false, &tag);
                let cyc_kind = *pick(rng, &["self", "2cycle", "3cycle", "exclude-cycle"]);
                let inline_root = rng.gen_bool(50, 100);

                let u0 = format!("urn:advp:cyc:v0:{tag}");
                let u1 = format!("urn:advp:cyc:v1:{tag}");
                let u2 = format!("urn:advp:cyc:v2:{tag}");

                let mut tx_res = vec![cs];
                let root_vs = match cyc_kind {
                    "self" => {
                        let mut inc = vec![json!({"valueSet": [u0]})];
                        if rng.gen_bool(50, 100) {
                            inc.push(json!({"system": cs_url}));
                        }
                        json!({
                            "resourceType": "ValueSet",
                            "url": u0,
                            "status": "active",
                            "compose": { "include": inc }
                        })
                    }
                    "2cycle" => {
                        tx_res.push(json!({
                            "resourceType": "ValueSet",
                            "url": u1,
                            "status": "active",
                            "compose": { "include": [{"valueSet": [u0]}, {"system": cs_url}] }
                        }));
                        json!({
                            "resourceType": "ValueSet",
                            "url": u0,
                            "status": "active",
                            "compose": { "include": [{"valueSet": [u1]}] }
                        })
                    }
                    "3cycle" => {
                        tx_res.push(json!({
                            "resourceType": "ValueSet",
                            "url": u1,
                            "status": "active",
                            "compose": { "include": [{"valueSet": [u2]}] }
                        }));
                        tx_res.push(json!({
                            "resourceType": "ValueSet",
                            "url": u2,
                            "status": "active",
                            "compose": { "include": [{"valueSet": [u0]}, {"system": cs_url}] }
                        }));
                        json!({
                            "resourceType": "ValueSet",
                            "url": u0,
                            "status": "active",
                            "compose": { "include": [{"valueSet": [u1]}] }
                        })
                    }
                    _ => {
                        // exclude-cycle: u0 includes cs & excludes u1; u1 includes u0
                        tx_res.push(json!({
                            "resourceType": "ValueSet",
                            "url": u1,
                            "status": "active",
                            "compose": {
                                "include": [{"valueSet": [u0]}],
                            }
                        }));
                        json!({
                            "resourceType": "ValueSet",
                            "url": u0,
                            "status": "active",
                            "compose": {
                                "include": [{"system": cs_url}],
                                "exclude": [{"valueSet": [u1]}]
                            }
                        })
                    }
                };

                let mut ps = Vec::new();
                if inline_root {
                    ps.push(p_res("valueSet", root_vs));
                } else {
                    ps.push(p_uri("url", &u0));
                    tx_res.push(root_vs);
                }
                rng.shuffle(&mut tx_res);
                for r in tx_res {
                    ps.push(p_res("tx-resource", r));
                }

                let mode_lbl = if inline_root { "inline" } else { "deferred" };
                if rng.gen_bool(65, 100) {
                    out.push(FuzzCase::post(
                        next_id(),
                        FAM,
                        format!("graph-cycle-{cyc_kind}-{mode_lbl}"),
                        rel,
                        "/ValueSet/$expand",
                        params(ps),
                    ));
                } else {
                    let probe = codes.first().map(String::as_str).unwrap_or("R0");
                    ps.push(p_uri("system", &cs_url));
                    ps.push(p_code("code", probe));
                    out.push(FuzzCase::post(
                        next_id(),
                        FAM,
                        format!("graph-cycle-vc-{cyc_kind}-{mode_lbl}"),
                        rel,
                        "/ValueSet/$validate-code",
                        params(ps),
                    ));
                }
            }

            // 3: Mixed CodeSystem versions & content modes + version-pinning conflicts
            3 => {
                let cs_url = format!("urn:advp:ver:cs:{tag}");
                let cm1 = *choose_weighted(
                    rng,
                    &[
                        ("complete", 45),
                        ("fragment", 25),
                        ("example", 15),
                        ("not-present", 15),
                    ],
                );
                let cm2 = *choose_weighted(
                    rng,
                    &[
                        ("complete", 50),
                        ("fragment", 25),
                        ("example", 15),
                        ("not-present", 10),
                    ],
                );
                let ver1: Option<&str> = if rng.gen_bool(80, 100) {
                    Some("1.0.0")
                } else {
                    None
                };
                let (cs1, codes1) =
                    make_mutated_cs(rng, &cs_url, ver1, cm1, false, &format!("{tag}v1"));
                let (cs2, codes2) =
                    make_mutated_cs(rng, &cs_url, Some("2.0.0"), cm2, false, &format!("{tag}v2"));

                let mut inc = json!({ "system": cs_url });
                if rng.gen_bool(65, 100) {
                    inc.as_object_mut().unwrap().insert(
                        "version".into(),
                        json!(*pick(rng, &["1.0.0", "2.0.0", "9.9.9"])),
                    );
                }
                if rng.gen_bool(40, 100) && !codes1.is_empty() {
                    inc.as_object_mut()
                        .unwrap()
                        .insert("concept".into(), json!([{"code": pick(rng, &codes1)}]));
                }
                let vs = json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:advp:ver:vs:{tag}"),
                    "status": "active",
                    "compose": { "include": [inc] }
                });

                let mut ps = vec![
                    p_res("valueSet", vs),
                    p_res("tx-resource", cs1),
                    p_res("tx-resource", cs2),
                ];

                // Inject conflicting version parameters
                let pin_mode = *pick(
                    rng,
                    &[
                        "sys-ver",
                        "force-ver",
                        "check-ver",
                        "conflict-all",
                        "missing-ver",
                    ],
                );
                match pin_mode {
                    "sys-ver" => ps.push(p_canon(
                        "system-version",
                        format!("{cs_url}|{}", *pick(rng, &["1.0.0", "2.0.0"])),
                    )),
                    "force-ver" => ps.push(p_canon(
                        "force-system-version",
                        format!("{cs_url}|{}", *pick(rng, &["1.0.0", "2.0.0"])),
                    )),
                    "check-ver" => ps.push(p_canon(
                        "check-system-version",
                        format!("{cs_url}|{}", *pick(rng, &["1.0.0", "2.0.0", "3.0.0"])),
                    )),
                    "conflict-all" => {
                        ps.push(p_canon("system-version", format!("{cs_url}|1.0.0")));
                        ps.push(p_canon("force-system-version", format!("{cs_url}|2.0.0")));
                        ps.push(p_canon("check-system-version", format!("{cs_url}|1.0.0")));
                        ps.push(p_bool("default-to-latest-version", rng.gen_bool(1, 2)));
                    }
                    _ => {
                        ps.push(p_canon("system-version", format!("{cs_url}|9.9.9-missing")));
                    }
                }

                if rng.gen_bool(55, 100) {
                    push_random_expand_flags(rng, &mut ps);
                    out.push(FuzzCase::post(
                        next_id(),
                        FAM,
                        format!("ver-conflict-{pin_mode}-{cm1}"),
                        rel,
                        "/ValueSet/$expand",
                        params(ps),
                    ));
                } else {
                    let probe = codes1
                        .first()
                        .or_else(|| codes2.first())
                        .map(String::as_str)
                        .unwrap_or("R0");
                    ps.push(p_uri("system", &cs_url));
                    ps.push(p_code("code", probe));
                    out.push(FuzzCase::post(
                        next_id(),
                        FAM,
                        format!("ver-conflict-vc-{pin_mode}-{cm1}"),
                        rel,
                        "/ValueSet/$validate-code",
                        params(ps),
                    ));
                }
            }

            // 4: Stacked Supplement Mesh (valueset-supplement + useSupplement + global supplements)
            4 => {
                let cs_url = format!("urn:advp:supp:cs:{tag}");
                let (cs, codes) =
                    make_mutated_cs(rng, &cs_url, Some("1.0"), "complete", false, &tag);
                let n_supps = gen_inclusive(rng, 2, 3);
                let mut supp_urls = Vec::new();
                let mut tx_res = vec![cs];
                for layer in 0..n_supps {
                    let (su, sv) =
                        make_mutated_supplement(rng, &cs_url, Some("1.0"), &codes, layer, &tag);
                    supp_urls.push(su);
                    tx_res.push(sv);
                }

                // Wire supplements via EXT_VS_SUPP and/or useSupplement param
                let mut vs_exts = Vec::new();
                let mut ps = Vec::new();
                for (i, su) in supp_urls.iter().enumerate() {
                    if i == 0 || rng.gen_bool(50, 100) {
                        vs_exts.push(json!({
                            "url": EXT_VS_SUPP,
                            "valueCanonical": su,
                        }));
                    }
                    if i == 1 || rng.gen_bool(50, 100) {
                        ps.push(p_canon("useSupplement", su));
                    }
                }
                let mut inc = json!({ "system": cs_url });
                if rng.gen_bool(35, 100) {
                    inc.as_object_mut().unwrap().insert(
                        "filter".into(),
                        json!([{"property": "suppTier", "op": "=", "value": "tier0"}]),
                    );
                }
                let mut vs = json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:advp:supp:vs:{tag}"),
                    "status": "active",
                    "compose": { "include": [inc] }
                });
                if !vs_exts.is_empty() {
                    vs.as_object_mut()
                        .unwrap()
                        .insert("extension".into(), Value::Array(vs_exts));
                }

                ps.insert(0, p_res("valueSet", vs));
                rng.shuffle(&mut tx_res);
                for r in tx_res {
                    ps.push(p_res("tx-resource", r));
                }

                if rng.gen_bool(60, 100) {
                    ps.push(p_bool("includeDesignations", true));
                    ps.push(p_code(
                        "displayLanguage",
                        *pick(rng, &["de", "fr", "es", "ja", "en"]),
                    ));
                    ps.push(p_code(
                        "property",
                        *pick(rng, &["*", "suppTier", "suppProp0"]),
                    ));
                    out.push(FuzzCase::post(
                        next_id(),
                        FAM,
                        format!("supp-mesh-n{n_supps}"),
                        rel,
                        "/ValueSet/$expand",
                        params(ps),
                    ));
                } else {
                    let probe = if codes.is_empty() {
                        "R0"
                    } else {
                        pick(rng, &codes).as_str()
                    };
                    ps.push(p_uri("system", &cs_url));
                    ps.push(p_code("code", probe));
                    ps.push(p_code(
                        "displayLanguage",
                        *pick(rng, &["de", "fr", "es", "en"]),
                    ));
                    out.push(FuzzCase::post(
                        next_id(),
                        FAM,
                        format!("supp-mesh-vc-n{n_supps}"),
                        rel,
                        "/ValueSet/$validate-code",
                        params(ps),
                    ));
                }
            }

            // 5: Stored Expansions (with/without total, nested contains, inactive/abstract, version mismatch)
            5 => {
                let cs_url = format!("urn:advp:stexp:cs:{tag}");
                let (cs, _) = make_mutated_cs(rng, &cs_url, Some("2.0"), "complete", false, &tag);
                let exp_ver = *pick(rng, &["1.0", "2.0", "9.9-mismatch"]);
                let leaf1 = json!({
                    "system": cs_url,
                    "version": exp_ver,
                    "code": "R0_0",
                    "display": "Stored Active Leaf",
                    "designation": [{"language": "de", "value": "Gespeichertes Blatt"}]
                });
                let leaf2 = json!({
                    "system": cs_url,
                    "version": exp_ver,
                    "code": "R0_1",
                    "inactive": true,
                    "display": "Stored Inactive Leaf"
                });
                let nested_parent = json!({
                    "system": cs_url,
                    "version": exp_ver,
                    "code": "R0",
                    "abstract": true,
                    "display": "Stored Abstract Parent",
                    "contains": [leaf1, leaf2]
                });
                let flat_no_disp = json!({
                    "system": cs_url,
                    "version": exp_ver,
                    "code": "R1",
                    "inactive": rng.gen_bool(1, 2)
                });
                let contains = if rng.gen_bool(65, 100) {
                    vec![nested_parent, flat_no_disp]
                } else {
                    vec![leaf1, leaf2, flat_no_disp]
                };

                let mut expansion = Map::new();
                expansion.insert("identifier".into(), json!(format!("urn:uuid:{tok}-0000")));
                expansion.insert("timestamp".into(), json!("2026-01-01T00:00:00Z"));
                match *pick(rng, &["omit", "exact", "mismatch-high", "zero"]) {
                    "exact" => {
                        expansion.insert("total".into(), json!(contains.len()));
                    }
                    "mismatch-high" => {
                        expansion.insert("total".into(), json!(99));
                    }
                    "zero" => {
                        expansion.insert("total".into(), json!(0));
                    }
                    _ => {}
                }
                if rng.gen_bool(35, 100) {
                    expansion.insert(
                        "extension".into(),
                        json!([{"url": EXT_VS_UNCLOSED, "valueBoolean": true}]),
                    );
                }
                expansion.insert("contains".into(), Value::Array(contains));

                let mut vs = Map::new();
                vs.insert("resourceType".into(), json!("ValueSet"));
                vs.insert("url".into(), json!(format!("urn:advp:stexp:vs:{tag}")));
                vs.insert("status".into(), json!("active"));
                if rng.gen_bool(45, 100) {
                    vs.insert(
                        "compose".into(),
                        json!({"include": [{"system": cs_url, "concept": [{"code": "R0"}]}]}),
                    );
                }
                vs.insert("expansion".into(), Value::Object(expansion));

                let mut ps = vec![
                    p_res("valueSet", Value::Object(vs)),
                    p_res("tx-resource", cs),
                ];
                if rng.gen_bool(60, 100) {
                    push_random_expand_flags(rng, &mut ps);
                    if rng.gen_bool(35, 100) {
                        ps.push(p_str(
                            "filter",
                            *pick(rng, &["Leaf", "Stored", "Inactive", "xyz"]),
                        ));
                    }
                    out.push(FuzzCase::post(
                        next_id(),
                        FAM,
                        "stored-exp-expand",
                        rel,
                        "/ValueSet/$expand",
                        params(ps),
                    ));
                } else {
                    ps.push(p_uri("system", &cs_url));
                    ps.push(p_code(
                        "code",
                        *pick(rng, &["R0", "R0_0", "R0_1", "R1", "MISSING"]),
                    ));
                    if rng.gen_bool(50, 100) {
                        ps.push(p_bool("activeOnly", rng.gen_bool(1, 2)));
                    }
                    if rng.gen_bool(40, 100) {
                        ps.push(p_bool("abstract", rng.gen_bool(1, 2)));
                    }
                    out.push(FuzzCase::post(
                        next_id(),
                        FAM,
                        "stored-exp-vc",
                        rel,
                        "/ValueSet/$validate-code",
                        params(ps),
                    ));
                }
            }

            // 6: Random include/exclude filter + explicit concept + flags matrix
            _ => {
                let (cs, meta) = synth_inline_cs(rng, &format!("mat-{tag}"));
                let cs_url = cs
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or("urn:advp:mat")
                    .to_string();
                let mut codes: Vec<String> = meta.iter().map(|m| m.code.clone()).collect();
                if codes.is_empty() {
                    codes.push("C1".into());
                }

                let flt_op = *pick(rng, &["=", "in", "not-in", "regex", "exists"]);
                let (flt_prop, flt_val) = match flt_op {
                    "regex" => ("code", *pick(rng, &["^C.*", ".*1$", "[A-Z]+.*"])),
                    "exists" => ("notSelectable", *pick(rng, &["true", "false"])),
                    "in" | "not-in" => ("category", *pick(rng, &["catA,catB", "catB,catC"])),
                    _ => ("category", *pick(rng, &["catA", "catB", "catC"])),
                };

                let mut includes = vec![json!({
                    "system": cs_url,
                    "filter": [{"property": flt_prop, "op": flt_op, "value": flt_val}]
                })];
                if rng.gen_bool(65, 100) {
                    let k = codes.len().min(gen_inclusive(rng, 1, 3));
                    let c_list: Vec<Value> = rng
                        .sample(&codes, k)
                        .into_iter()
                        .map(|c| json!({"code": c}))
                        .collect();
                    includes.push(json!({ "system": cs_url, "concept": c_list }));
                }
                // Occasionally mix a second system (corpus or ADMIN_GENDER)
                if rng.gen_bool(30, 100) {
                    let (ext_sys, ext_code, _) = pick_system_code(corpus, rng);
                    includes.push(json!({
                        "system": ext_sys,
                        "concept": [{"code": ext_code}]
                    }));
                }

                let mut excludes = Vec::new();
                if rng.gen_bool(75, 100) {
                    excludes.push(json!({
                        "system": cs_url,
                        "filter": [{"property": "category", "op": "=", "value": *pick(rng, &["catC", "catB"])}]
                    }));
                }
                if rng.gen_bool(50, 100) {
                    excludes.push(json!({
                        "system": cs_url,
                        "concept": [{"code": pick(rng, &codes)}]
                    }));
                }

                let mut compose = Map::new();
                compose.insert("inactive".into(), json!(rng.gen_bool(1, 2)));
                compose.insert("include".into(), Value::Array(includes));
                if !excludes.is_empty() {
                    compose.insert("exclude".into(), Value::Array(excludes));
                }

                let vs = json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:advp:mat:vs:{tag}"),
                    "status": "active",
                    "compose": Value::Object(compose),
                });

                let mut ps = vec![p_res("valueSet", vs), p_res("tx-resource", cs)];
                push_random_expand_flags(rng, &mut ps);
                if rng.gen_bool(35, 100) {
                    ps.push(p_str(
                        "filter",
                        *pick(rng, &["alpha", "beta", "C1", "nomatch"]),
                    ));
                }
                out.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("compose-matrix-{flt_op}"),
                    rel,
                    "/ValueSet/$expand",
                    params(ps),
                ));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Surface B: Adversarial Parameters / JSON Types / Unicode / Boundary Values
// ---------------------------------------------------------------------------

fn gen_surface_b_params_types_unicode(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    out: &mut Vec<FuzzCase>,
) {
    let total = 10 + 9 * scale;
    let schedule = shuffled_schedule(rng, 6, total);

    const BOUNDARY_INTS: &[i64] = &[
        0,
        1,
        -1,
        -999,
        -2_147_483_648,
        100_000,
        2_147_483_647,
        9_007_199_254_740_991,
    ];

    for (idx, kind) in schedule.into_iter().enumerate() {
        let tok = rand_token(rng);
        let tag = format!("{rel}-{idx}-{tok}");

        match kind {
            // 0: Boundary integers & numeric type confusion for count & offset
            0 => {
                let mut ps = vec![p_uri("url", ADMIN_GENDER_VS)];
                let count_mut = rng.gen_range(6);
                match count_mut {
                    0..=2 => ps.push(p_int("count", *pick(rng, BOUNDARY_INTS))),
                    3 => ps.push(json!({
                        "name": "count",
                        "valueString": *pick(rng, &["10", "-5", "abc", "9999999999999999999999999", ""])
                    })),
                    4 => ps.push(json!({
                        "name": "count",
                        "valueDecimal": *pick(rng, &[2.5_f64, -0.5, 0.0, 1e12])
                    })),
                    _ => ps.push(json!({
                        "name": "count",
                        "valueInteger": *pick(rng, &[json!("5"), json!(3.75), json!(null), json!(true)])
                    })),
                }
                let off_mut = rng.gen_range(5);
                match off_mut {
                    0..=2 => ps.push(p_int("offset", *pick(rng, BOUNDARY_INTS))),
                    3 => ps.push(json!({
                        "name": "offset",
                        "valueBoolean": rng.gen_bool(1, 2)
                    })),
                    _ => ps.push(json!({
                        "name": "offset",
                        "valueString": *pick(rng, &["0", "-1", "notanint", "2147483648"])
                    })),
                }
                out.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("param-boundary-int-c{count_mut}-o{off_mut}"),
                    rel,
                    "/ValueSet/$expand",
                    params(ps),
                ));
            }

            // 1: Wrong FHIR value[x] types across all 5 operations
            1 => {
                let op_idx = rng.gen_range(5);
                match op_idx {
                    0 => {
                        // $expand with wrong value[x]
                        let ps = vec![
                            json!({"name": "url", "valueInteger": 12345}),
                            json!({"name": "activeOnly", "valueInteger": 1}),
                            json!({"name": "count", "valueBoolean": true}),
                            json!({"name": "displayLanguage", "valueInteger": 42}),
                        ];
                        out.push(FuzzCase::post(
                            next_id(),
                            FAM,
                            "param-wrong-valuex-expand",
                            rel,
                            "/ValueSet/$expand",
                            params(ps),
                        ));
                    }
                    1 => {
                        // $validate-code with wrong value[x]
                        let ps = vec![
                            p_uri("url", ADMIN_GENDER_VS),
                            json!({"name": "system", "valueBoolean": false}),
                            json!({"name": "code", "valueInteger": 999}),
                            json!({"name": "display", "valueBoolean": true}),
                            json!({"name": "activeOnly", "valueString": "maybe"}),
                        ];
                        out.push(FuzzCase::post(
                            next_id(),
                            FAM,
                            "param-wrong-valuex-vc",
                            rel,
                            "/ValueSet/$validate-code",
                            params(ps),
                        ));
                    }
                    2 => {
                        // $lookup with wrong value[x]
                        let ps = vec![
                            json!({"name": "system", "valueInteger": 7}),
                            json!({"name": "code", "valueBoolean": true}),
                            json!({"name": "property", "valueInteger": 100}),
                            json!({"name": "date", "valueInteger": 20260101}),
                        ];
                        out.push(FuzzCase::post(
                            next_id(),
                            FAM,
                            "param-wrong-valuex-lookup",
                            rel,
                            "/CodeSystem/$lookup",
                            params(ps),
                        ));
                    }
                    3 => {
                        // $subsumes with wrong value[x]
                        let ps = vec![
                            p_uri("system", ADMIN_GENDER),
                            json!({"name": "codeA", "valueInteger": 1}),
                            json!({"name": "codeB", "valueBoolean": false}),
                        ];
                        out.push(FuzzCase::post(
                            next_id(),
                            FAM,
                            "param-wrong-valuex-subsumes",
                            rel,
                            "/CodeSystem/$subsumes",
                            params(ps),
                        ));
                    }
                    _ => {
                        // $translate with wrong value[x]
                        let ps = vec![
                            json!({"name": "url", "valueBoolean": true}),
                            json!({"name": if rel == "r4" { "code" } else { "sourceCode" }, "valueInteger": 55}),
                            json!({"name": "reverse", "valueString": "not-a-bool"}),
                        ];
                        out.push(FuzzCase::post(
                            next_id(),
                            FAM,
                            "param-wrong-valuex-translate",
                            rel,
                            "/ConceptMap/$translate",
                            params(ps),
                        ));
                    }
                }
            }

            // 2: Structural Parameters mutations (missing name, empty part, deep part, duplicates, null/empty)
            2 => {
                let mut_kind = *pick(
                    rng,
                    &[
                        "missing-name",
                        "empty-part",
                        "deep-part",
                        "dup-scalars",
                        "null-empty-vals",
                        "wrong-res-type",
                    ],
                );
                let endpoint = *pick(
                    rng,
                    &[
                        "/ValueSet/$expand",
                        "/ValueSet/$validate-code",
                        "/CodeSystem/$lookup",
                        "/CodeSystem/$subsumes",
                        "/ConceptMap/$translate",
                    ],
                );
                let body = match mut_kind {
                    "missing-name" => params(vec![
                        json!({"valueUri": ADMIN_GENDER_VS}),
                        json!({"name": "", "valueCode": "male"}),
                        json!({"name": "url", "valueUri": ADMIN_GENDER_VS}),
                    ]),
                    "empty-part" => params(vec![
                        p_uri("url", ADMIN_GENDER_VS),
                        json!({"name": "code", "valueCode": "male", "part": []}),
                        json!({"name": "extra", "part": []}),
                    ]),
                    "deep-part" => {
                        let depth = gen_inclusive(rng, 4, 8);
                        let mut node = json!({"name": "leaf", "valueString": "deep-val"});
                        for d in (0..depth).rev() {
                            node = json!({
                                "name": format!("level_{d}"),
                                "part": [node]
                            });
                        }
                        params(vec![
                            p_uri("url", ADMIN_GENDER_VS),
                            p_uri("system", ADMIN_GENDER),
                            p_code("code", "male"),
                            node,
                        ])
                    }
                    "dup-scalars" => params(vec![
                        p_uri("url", ADMIN_GENDER_VS),
                        p_uri("url", LANGUAGES_VS),
                        p_uri("system", ADMIN_GENDER),
                        p_uri("system", UCUM),
                        p_code("code", "male"),
                        p_code("code", "female"),
                        p_bool("activeOnly", true),
                        p_bool("activeOnly", false),
                        p_int("count", 1),
                        p_int("count", 5),
                    ]),
                    "null-empty-vals" => params(vec![
                        json!({"name": "url", "valueUri": ""}),
                        json!({"name": "system", "valueUri": null}),
                        json!({"name": "code", "valueCode": ""}),
                        json!({"name": "display", "valueString": null}),
                        json!({"name": "valueSet", "resource": null}),
                    ]),
                    _ => json!({
                        "resourceType": *pick(rng, &["Observation", "Patient", "Bundle"]),
                        "id": format!("wrong-rt-{tok}"),
                    }),
                };
                out.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("param-struct-{mut_kind}"),
                    rel,
                    endpoint,
                    body,
                ));
            }

            // 3: Adversarial Unicode / overlong / whitespace / SQLi / control chars in codes & displays
            3 => {
                let cs_url = format!("urn:advp:uni:cs:{tag}");
                let (mut cs, _) =
                    make_mutated_cs(rng, &cs_url, Some("1.0"), "complete", true, &tag);
                let s_code = adv_string(rng);
                let s_disp = adv_string(rng);
                // Insert the generated adversarial string into the inline CS ~50% of the time
                // so we hit both match and non-match codepaths.
                let inserted = rng.gen_bool(50, 100);
                if inserted && let Some(arr) = cs.get_mut("concept").and_then(Value::as_array_mut) {
                    arr.push(json!({
                        "code": s_code,
                        "display": s_disp,
                    }));
                }

                let op = *pick(rng, &["vc-cs", "vc-vs", "lookup", "subsumes"]);
                match op {
                    "vc-cs" => {
                        out.push(FuzzCase::post(
                            next_id(),
                            FAM,
                            "unicode-code-vc-cs",
                            rel,
                            "/CodeSystem/$validate-code",
                            params(vec![
                                p_res("codeSystem", cs),
                                p_code("code", &s_code),
                                p_str("display", &s_disp),
                                p_bool("lenient-display-validation", rng.gen_bool(1, 2)),
                            ]),
                        ));
                    }
                    "vc-vs" => {
                        let vs = json!({
                            "resourceType": "ValueSet",
                            "url": format!("urn:advp:uni:vs:{tag}"),
                            "status": "active",
                            "compose": { "include": [{ "system": cs_url }] }
                        });
                        out.push(FuzzCase::post(
                            next_id(),
                            FAM,
                            "unicode-code-vc-vs",
                            rel,
                            "/ValueSet/$validate-code",
                            params(vec![
                                p_res("valueSet", vs),
                                p_res("tx-resource", cs),
                                p_uri("system", &cs_url),
                                p_code("code", &s_code),
                                p_str("display", &s_disp),
                            ]),
                        ));
                    }
                    "lookup" => {
                        let (sys, probe_code) = if rng.gen_bool(65, 100) {
                            (cs_url.clone(), s_code.clone())
                        } else {
                            let (es, _, _) = pick_system_code(corpus, rng);
                            (es, s_code.clone())
                        };
                        let mut ps = vec![
                            p_uri("system", &sys),
                            p_code("code", &probe_code),
                            p_code("property", "*"),
                        ];
                        if sys == cs_url {
                            ps.push(p_res("tx-resource", cs));
                        }
                        out.push(FuzzCase::post(
                            next_id(),
                            FAM,
                            "unicode-code-lookup",
                            rel,
                            "/CodeSystem/$lookup",
                            params(ps),
                        ));
                    }
                    _ => {
                        out.push(FuzzCase::post(
                            next_id(),
                            FAM,
                            "unicode-code-subsumes",
                            rel,
                            "/CodeSystem/$subsumes",
                            params(vec![
                                p_uri("system", &cs_url),
                                p_code("codeA", &s_code),
                                p_code("codeB", &s_disp),
                                p_res("tx-resource", cs),
                            ]),
                        ));
                    }
                }
            }

            // 4: Adversarial Unicode / regex-meta / SQLi / overlong strings in filter, displayLanguage, URL
            4 => {
                let cs_url = format!("urn:advp:flt:cs:{tag}");
                let (cs, _) = make_mutated_cs(rng, &cs_url, Some("1.0"), "complete", true, &tag);
                let regex_probe = adv_string_category(rng, 6);
                let text_probe = adv_string(rng);
                let lang_probe = if rng.gen_bool(50, 100) {
                    adv_string(rng)
                } else {
                    (*pick(rng, &["zh-Hans-CN", "ar-SA", "he-IL", "en-US;q=0.9", ""])).to_string()
                };

                let use_regex_filter = rng.gen_bool(55, 100);
                let vs = if use_regex_filter {
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:advp:flt:vs:{tag}"),
                        "status": "active",
                        "compose": {
                            "include": [{
                                "system": cs_url,
                                "filter": [{
                                    "property": *pick(rng, &["code", "display", "group"]),
                                    "op": "regex",
                                    "value": regex_probe,
                                }]
                            }]
                        }
                    })
                } else {
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:advp:flt:vs:{tag}"),
                        "status": "active",
                        "compose": { "include": [{ "system": cs_url }] }
                    })
                };

                let mut ps = vec![
                    p_res("valueSet", vs),
                    p_res("tx-resource", cs),
                    p_str("filter", &text_probe),
                    p_code("displayLanguage", &lang_probe),
                ];
                if rng.gen_bool(30, 100) {
                    // Adversarial URL in system-version
                    ps.push(p_canon(
                        "system-version",
                        format!("urn:advp:bad:{}", adv_string_category(rng, 5)),
                    ));
                }
                out.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    if use_regex_filter {
                        "unicode-regex-filter-expand"
                    } else {
                        "unicode-text-filter-expand"
                    },
                    rel,
                    "/ValueSet/$expand",
                    params(ps),
                ));
            }

            // 5: Mixed adversarial parameter soup across $translate / $lookup / $validate-code
            _ => {
                let s1 = adv_string(rng);
                let s2 = adv_string(rng);
                let use_coding = rng.gen_bool(50, 100);
                let mut ps = vec![p_uri("url", ADMIN_GENDER_VS)];
                if use_coding {
                    ps.push(p_coding(
                        "coding",
                        json!({
                            "system": if rng.gen_bool(50, 100) { ADMIN_GENDER.to_string() } else { s1.clone() },
                            "code": s2,
                            "display": s1,
                        }),
                    ));
                } else {
                    ps.push(p_uri("system", ADMIN_GENDER));
                    ps.push(p_code("code", &s2));
                    ps.push(p_str("display", &s1));
                }
                let lang_cat = rng.gen_range(9);
                ps.push(p_code(
                    "displayLanguage",
                    adv_string_category(rng, lang_cat),
                ));
                if rng.gen_bool(45, 100) {
                    ps.push(json!({"name": "unknownAdvParam", "valueString": adv_string(rng)}));
                }
                out.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    "param-adv-soup-vc",
                    rel,
                    "/ValueSet/$validate-code",
                    params(ps),
                ));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Surface C: Mutated `$batch-validate-code` & `$translate` ConceptMaps
// ---------------------------------------------------------------------------

fn gen_surface_c_batch_and_translate(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    out: &mut Vec<FuzzCase>,
) {
    let total = 8 + 8 * scale;
    let schedule = shuffled_schedule(rng, 6, total);
    let is_r4 = rel == "r4";

    for (idx, kind) in schedule.into_iter().enumerate() {
        let tok = rand_token(rng);
        let tag = format!("{rel}-{idx}-{tok}");

        match kind {
            // 0: Multi-entry $batch-validate-code mixing valid, invalid, unknown system, supplements
            0 => {
                let cs_url = format!("urn:advp:bcs:{tag}");
                let (cs, codes) =
                    make_mutated_cs(rng, &cs_url, Some("1.0"), "complete", false, &tag);
                let (supp_url, supp) =
                    make_mutated_supplement(rng, &cs_url, Some("1.0"), &codes, 0, &tag);
                let vs_url = format!("urn:advp:bvs:{tag}");
                let vs = json!({
                    "resourceType": "ValueSet",
                    "url": vs_url,
                    "status": "active",
                    "extension": [{"url": EXT_VS_SUPP, "valueCanonical": supp_url}],
                    "compose": { "include": [{ "system": cs_url }] }
                });

                let n_entries = gen_inclusive(rng, 3, 6);
                let mut entries = Vec::with_capacity(n_entries);
                for e in 0..n_entries {
                    let entry = match e % 5 {
                        0 => {
                            let (sys, code, disp) = pick_system_code(corpus, rng);
                            let mut ep = vec![
                                p_uri("url", ADMIN_GENDER_VS),
                                p_uri("system", &sys),
                                p_code("code", &code),
                            ];
                            if !disp.is_empty() && rng.gen_bool(50, 100) {
                                ep.push(p_str("display", &disp));
                            }
                            params(ep)
                        }
                        1 => {
                            // Invalid code + wrong display
                            params(vec![
                                p_uri("url", ADMIN_GENDER_VS),
                                p_uri("system", ADMIN_GENDER),
                                p_code("code", format!("INVALID-{tok}-{e}")),
                                p_str("display", "Wrong Display"),
                            ])
                        }
                        2 => {
                            // Unknown CodeSystem
                            params(vec![
                                p_uri("url", ADMIN_GENDER_VS),
                                p_uri("system", format!("urn:advp:unknown:cs:{tag}:{e}")),
                                p_code("code", "X1"),
                            ])
                        }
                        3 => {
                            // Inline CS + supplement entry
                            let c = if codes.is_empty() {
                                "R0"
                            } else {
                                pick(rng, &codes).as_str()
                            };
                            params(vec![
                                p_uri("url", &vs_url),
                                p_uri("system", &cs_url),
                                p_code("code", c),
                                p_code("displayLanguage", *pick(rng, &["de", "fr", "en"])),
                            ])
                        }
                        _ => {
                            // Adversarial Unicode code inside batch entry
                            params(vec![
                                p_uri("url", ADMIN_GENDER_VS),
                                p_uri("system", ADMIN_GENDER),
                                p_code("code", adv_string(rng)),
                            ])
                        }
                    };
                    entries.push(p_res("validation", entry));
                }

                let mut ps = vec![
                    p_uri("url", ADMIN_GENDER_VS),
                    p_res("tx-resource", cs),
                    p_res("tx-resource", supp),
                    p_res("tx-resource", vs),
                ];
                if rng.gen_bool(50, 100) {
                    ps.push(p_canon("useSupplement", &supp_url));
                }
                ps.extend(entries);

                let op = if rng.gen_bool(75, 100) {
                    "/ValueSet/$batch-validate-code"
                } else {
                    "/CodeSystem/$batch-validate-code"
                };
                out.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("batch-mixed-n{n_entries}"),
                    rel,
                    op,
                    params(ps),
                ));
            }

            // 1: $batch-validate-code with tx-resource cycles & per-entry system-version overrides
            1 => {
                let cs_url = format!("urn:advp:bver:cs:{tag}");
                let (cs1, codes1) = make_mutated_cs(
                    rng,
                    &cs_url,
                    Some("1.0"),
                    "complete",
                    false,
                    &format!("{tag}a"),
                );
                let (cs2, _) = make_mutated_cs(
                    rng,
                    &cs_url,
                    Some("2.0"),
                    "complete",
                    false,
                    &format!("{tag}b"),
                );
                let vs_ok_url = format!("urn:advp:bver:vs-ok:{tag}");
                let vs_ok = json!({
                    "resourceType": "ValueSet",
                    "url": vs_ok_url,
                    "status": "active",
                    "compose": { "include": [{ "system": cs_url }] }
                });
                let cyc_a = format!("urn:advp:bver:cyc-a:{tag}");
                let cyc_b = format!("urn:advp:bver:cyc-b:{tag}");
                let vs_ca = json!({
                    "resourceType": "ValueSet",
                    "url": cyc_a,
                    "status": "active",
                    "compose": { "include": [{ "valueSet": [cyc_b] }] }
                });
                let vs_cb = json!({
                    "resourceType": "ValueSet",
                    "url": cyc_b,
                    "status": "active",
                    "compose": { "include": [{ "valueSet": [cyc_a] }] }
                });

                let probe = codes1.first().map(String::as_str).unwrap_or("R0");
                let ps = vec![
                    p_uri("url", &vs_ok_url),
                    p_canon("system-version", format!("{cs_url}|1.0")),
                    p_res("tx-resource", cs1),
                    p_res("tx-resource", cs2),
                    p_res("tx-resource", vs_ok),
                    p_res("tx-resource", vs_ca),
                    p_res("tx-resource", vs_cb),
                    // Entry 1: inherits top-level system-version 1.0
                    p_res(
                        "validation",
                        params(vec![p_uri("system", &cs_url), p_code("code", probe)]),
                    ),
                    // Entry 2: overrides system-version to 2.0
                    p_res(
                        "validation",
                        params(vec![
                            p_uri("system", &cs_url),
                            p_code("code", probe),
                            p_canon("system-version", format!("{cs_url}|2.0")),
                        ]),
                    ),
                    // Entry 3: force-system-version to missing version
                    p_res(
                        "validation",
                        params(vec![
                            p_uri("system", &cs_url),
                            p_code("code", probe),
                            p_canon("force-system-version", format!("{cs_url}|9.9")),
                        ]),
                    ),
                    // Entry 4: targets cyclic ValueSet in tx-resource
                    p_res(
                        "validation",
                        params(vec![
                            p_uri("url", &cyc_a),
                            p_uri("system", &cs_url),
                            p_code("code", probe),
                        ]),
                    ),
                ];

                out.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    "batch-cycles-and-ver-override",
                    rel,
                    "/ValueSet/$batch-validate-code",
                    params(ps),
                ));
            }

            // 2: $batch-validate-code with CodeableConcept (0/1/3 codings) & inferSystem
            2 => {
                let cs_a_url = format!("urn:advp:bcc:a:{tag}");
                let cs_b_url = format!("urn:advp:bcc:b:{tag}");
                let (cs_a, _) = make_mutated_cs(
                    rng,
                    &cs_a_url,
                    Some("1.0"),
                    "complete",
                    false,
                    &format!("{tag}a"),
                );
                let (cs_b, _) = make_mutated_cs(
                    rng,
                    &cs_b_url,
                    Some("1.0"),
                    "complete",
                    false,
                    &format!("{tag}b"),
                );
                let vs_multi_url = format!("urn:advp:bcc:multi:{tag}");
                let vs_multi = json!({
                    "resourceType": "ValueSet",
                    "url": vs_multi_url,
                    "status": "active",
                    "compose": {
                        "include": [
                            { "system": cs_a_url },
                            { "system": cs_b_url }
                        ]
                    }
                });

                let mut entries = vec![
                    // 0 codings (text only)
                    p_res(
                        "validation",
                        params(vec![
                            p_uri("url", ADMIN_GENDER_VS),
                            p_cc(
                                "codeableConcept",
                                json!({"text": format!("Text only {tok}")}),
                            ),
                        ]),
                    ),
                    // 1 coding
                    p_res(
                        "validation",
                        params(vec![
                            p_uri("url", ADMIN_GENDER_VS),
                            p_cc(
                                "codeableConcept",
                                json!({
                                    "coding": [{"system": ADMIN_GENDER, "code": *pick(rng, &["male", "female", "bogus"])}]
                                }),
                            ),
                        ]),
                    ),
                    // 3 codings (unknown + wrong display + valid)
                    p_res(
                        "validation",
                        params(vec![
                            p_uri("url", ADMIN_GENDER_VS),
                            p_cc(
                                "codeableConcept",
                                json!({
                                    "coding": [
                                        {"system": format!("urn:advp:unknown:{tok}"), "code": "U1"},
                                        {"system": ADMIN_GENDER, "code": "male", "display": "Bad Display"},
                                        {"system": ADMIN_GENDER, "code": "female", "display": "Female"}
                                    ],
                                    "text": "Three codings mix"
                                }),
                            ),
                        ]),
                    ),
                    // inferSystem on single-system VS
                    p_res(
                        "validation",
                        params(vec![
                            p_uri("url", ADMIN_GENDER_VS),
                            p_code("code", *pick(rng, &["male", "unknown", "badcode"])),
                            p_bool("inferSystem", true),
                        ]),
                    ),
                    // inferSystem on multi-system ambiguous VS
                    p_res(
                        "validation",
                        params(vec![
                            p_uri("url", &vs_multi_url),
                            p_code("code", "R0"),
                            p_bool("inferSystem", true),
                        ]),
                    ),
                ];

                if rng.gen_bool(30, 100) {
                    // Add an intentionally malformed entry (missing code/coding/cc)
                    entries.push(p_res(
                        "validation",
                        params(vec![p_uri("url", ADMIN_GENDER_VS)]),
                    ));
                }
                rng.shuffle(&mut entries);

                let mut ps = vec![
                    p_res("tx-resource", cs_a),
                    p_res("tx-resource", cs_b),
                    p_res("tx-resource", vs_multi),
                ];
                ps.extend(entries);

                out.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    "batch-cc-and-infer-system",
                    rel,
                    "/ValueSet/$batch-validate-code",
                    params(ps),
                ));
            }

            // 3: Multi-group ConceptMap $translate with overlapping source/target & R4/R5 edge cases
            3 => {
                let src = format!("urn:advp:cm:src:{tag}");
                let tgt1 = format!("urn:advp:cm:tgt1:{tag}");
                let tgt2 = format!("urn:advp:cm:tgt2:{tag}");
                let cm_url = format!("urn:advp:cm:mg:{tag}");

                // Deliberately test cross-version R4 equivalence vs R5 relationship ~30% of the time
                let cross_ver = rng.gen_bool(30, 100);
                let use_r4_schema = if cross_ver { !is_r4 } else { is_r4 };
                let eq_key = if use_r4_schema {
                    "equivalence"
                } else {
                    "relationship"
                };
                let eq_vals: &[&str] = if use_r4_schema {
                    &[
                        "equivalent",
                        "equal",
                        "wider",
                        "subsumes",
                        "narrower",
                        "specializes",
                        "inexact",
                        "unmatched",
                        "disjoint",
                    ]
                } else {
                    &[
                        "equivalent",
                        "related-to",
                        "source-is-broader-than-target",
                        "source-is-narrower-than-target",
                        "not-related-to",
                    ]
                };

                let mut groups = vec![
                    json!({
                        "source": src,
                        "target": tgt1,
                        "element": [
                            {"code": "S1", "target": [
                                {"code": "T1", eq_key: *pick(rng, eq_vals)},
                                {"code": "T2", eq_key: *pick(rng, eq_vals)},
                            ]},
                            {"code": "S2", "target": [{"code": "T1", eq_key: *pick(rng, eq_vals)}]},
                        ]
                    }),
                    // Overlapping same source -> same target1 (duplicate group!)
                    json!({
                        "source": src,
                        "target": tgt1,
                        "element": [
                            {"code": "S1", "target": [{"code": "T3", eq_key: *pick(rng, eq_vals)}]},
                        ]
                    }),
                    // Overlapping same source -> second target2
                    json!({
                        "source": src,
                        "target": tgt2,
                        "element": [
                            {"code": "S1", "target": [{"code": "U1", eq_key: *pick(rng, eq_vals)}]},
                            {"code": "S2", "target": [{"code": "U2", eq_key: *pick(rng, eq_vals)}]},
                        ]
                    }),
                ];
                rng.shuffle(&mut groups);

                let cm = json!({
                    "resourceType": "ConceptMap",
                    "id": format!("advp-cm-mg-{tag}"),
                    "url": cm_url,
                    "version": "1.0",
                    "status": "active",
                    "group": groups,
                });

                let reverse = rng.gen_bool(45, 100);
                let (q_sys, q_code) = if reverse {
                    (tgt1.as_str(), *pick(rng, &["T1", "T2", "T3"]))
                } else {
                    (src.as_str(), *pick(rng, &["S1", "S2"]))
                };

                let mut ps = vec![p_uri("url", &cm_url), p_res("tx-resource", cm)];
                let input_style = rng.gen_range(3);
                match input_style {
                    0 => {
                        let sys_p = if is_r4 {
                            "system"
                        } else if reverse {
                            "targetSystem"
                        } else {
                            "sourceSystem"
                        };
                        let code_p = if is_r4 {
                            "code"
                        } else if reverse {
                            "targetCode"
                        } else {
                            "sourceCode"
                        };
                        ps.push(p_uri(sys_p, q_sys));
                        ps.push(p_code(code_p, q_code));
                    }
                    1 => {
                        let coding_p = if is_r4 {
                            "coding"
                        } else if reverse {
                            "targetCoding"
                        } else {
                            "sourceCoding"
                        };
                        ps.push(p_coding(coding_p, json!({"system": q_sys, "code": q_code})));
                    }
                    _ => {
                        let cc_p = if is_r4 {
                            "codeableConcept"
                        } else if reverse {
                            "targetCodeableConcept"
                        } else {
                            "sourceCodeableConcept"
                        };
                        ps.push(p_cc(
                            cc_p,
                            json!({
                                "coding": [
                                    {"system": format!("urn:advp:miss:{tok}"), "code": "NOPE"},
                                    {"system": q_sys, "code": q_code},
                                ]
                            }),
                        ));
                    }
                }
                if reverse {
                    ps.push(p_bool("reverse", true));
                }
                if rng.gen_bool(45, 100) && !reverse {
                    if is_r4 {
                        ps.push(p_uri(
                            "targetsystem",
                            *pick(rng, &[tgt1.as_str(), tgt2.as_str()]),
                        ));
                    } else {
                        ps.push(p_uri("targetScope", format!("urn:advp:scope:{tag}")));
                    }
                }

                out.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    format!(
                        "tr-multigroup-{}{}",
                        if reverse { "rev" } else { "fwd" },
                        if cross_ver { "-xver" } else { "" }
                    ),
                    rel,
                    "/ConceptMap/$translate",
                    params(ps),
                ));
            }

            // 4: ConceptMap unmapped mutations (fixed, provided/use-source-code, other-map chains & cycles)
            4 => {
                let src = format!("urn:advp:cm:um:src:{tag}");
                let tgt = format!("urn:advp:cm:um:tgt:{tag}");
                let eq_key = if is_r4 { "equivalence" } else { "relationship" };
                let om_key = if is_r4 { "url" } else { "otherMap" };
                let um_mode = *pick(
                    rng,
                    &[
                        "fixed",
                        "provided",
                        "other-chain",
                        "other-self-cycle",
                        "other-2cycle",
                        "other-missing",
                    ],
                );
                let reverse = rng.gen_bool(40, 100);

                let cm0_url = format!("urn:advp:cm:um0:{tag}");
                let cm1_url = format!("urn:advp:cm:um1:{tag}");
                let cm2_url = format!("urn:advp:cm:um2:{tag}");

                let mut tx_res = Vec::new();
                let unmapped = match um_mode {
                    "fixed" => {
                        if is_r4 {
                            json!({"mode": "fixed", "code": "T_FIX", "display": "Fixed Fallback"})
                        } else {
                            json!({"mode": "fixed", "code": "T_FIX", "display": "Fixed Fallback", "relationship": "related-to"})
                        }
                    }
                    "provided" => {
                        // Occasionally swap R4 provided vs R5 use-source-code
                        let m = if rng.gen_bool(70, 100) {
                            if is_r4 { "provided" } else { "use-source-code" }
                        } else if is_r4 {
                            "use-source-code"
                        } else {
                            "provided"
                        };
                        if is_r4 {
                            json!({"mode": m})
                        } else {
                            json!({"mode": m, "relationship": "equivalent"})
                        }
                    }
                    "other-chain" => {
                        tx_res.push(json!({
                            "resourceType": "ConceptMap",
                            "url": cm1_url,
                            "status": "active",
                            "group": [{
                                "source": src,
                                "target": tgt,
                                "element": [{"code": "S_ONLY1", "target": [{"code": "T1", eq_key: "equivalent"}]}],
                                "unmapped": {"mode": "other-map", om_key: cm2_url}
                            }]
                        }));
                        tx_res.push(json!({
                            "resourceType": "ConceptMap",
                            "url": cm2_url,
                            "status": "active",
                            "group": [{
                                "source": src,
                                "target": tgt,
                                "element": [{"code": "S_UNMAP", "target": [{"code": "T_CHAIN_HIT", eq_key: "equivalent"}]}]
                            }]
                        }));
                        json!({"mode": "other-map", om_key: cm1_url})
                    }
                    "other-self-cycle" => json!({"mode": "other-map", om_key: cm0_url}),
                    "other-2cycle" => {
                        tx_res.push(json!({
                            "resourceType": "ConceptMap",
                            "url": cm1_url,
                            "status": "active",
                            "group": [{
                                "source": src,
                                "target": tgt,
                                "element": [{"code": "S1", "target": [{"code": "T1", eq_key: "equivalent"}]}],
                                "unmapped": {"mode": "other-map", om_key: cm0_url}
                            }]
                        }));
                        json!({"mode": "other-map", om_key: cm1_url})
                    }
                    _ => json!({"mode": "other-map", om_key: format!("urn:advp:cm:missing:{tag}")}),
                };

                let cm0 = json!({
                    "resourceType": "ConceptMap",
                    "url": cm0_url,
                    "status": "active",
                    "group": [{
                        "source": src,
                        "target": tgt,
                        "element": [{"code": "S_MAPPED", "target": [{"code": "T_MAPPED", eq_key: "equivalent"}]}],
                        "unmapped": unmapped,
                    }]
                });
                tx_res.push(cm0);
                rng.shuffle(&mut tx_res);

                let (q_sys, q_code) = if reverse {
                    (tgt.as_str(), "T_UNMAP")
                } else {
                    (src.as_str(), "S_UNMAP")
                };
                let mut ps = vec![
                    p_uri("url", &cm0_url),
                    p_uri(
                        if is_r4 {
                            "system"
                        } else if reverse {
                            "targetSystem"
                        } else {
                            "sourceSystem"
                        },
                        q_sys,
                    ),
                    p_code(
                        if is_r4 {
                            "code"
                        } else if reverse {
                            "targetCode"
                        } else {
                            "sourceCode"
                        },
                        q_code,
                    ),
                ];
                if reverse {
                    ps.push(p_bool("reverse", true));
                }
                for r in tx_res {
                    ps.push(p_res("tx-resource", r));
                }

                out.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("tr-unmapped-{um_mode}"),
                    rel,
                    "/ConceptMap/$translate",
                    params(ps),
                ));
            }

            // 5: ConceptMap dependsOn/product mismatches & empty group/element/target edge cases
            _ => {
                let src = format!("urn:advp:cm:dp:src:{tag}");
                let tgt = format!("urn:advp:cm:dp:tgt:{tag}");
                let cm_url = format!("urn:advp:cm:dp:{tag}");
                let sub = *pick(
                    rng,
                    &[
                        "depends-mismatch",
                        "depends-partial",
                        "depends-wrong-type",
                        "empty-groups",
                        "empty-elements",
                        "empty-targets",
                    ],
                );

                let cm = match sub {
                    "empty-groups" => json!({
                        "resourceType": "ConceptMap",
                        "url": cm_url,
                        "status": "active",
                        "group": []
                    }),
                    "empty-elements" => json!({
                        "resourceType": "ConceptMap",
                        "url": cm_url,
                        "status": "active",
                        "group": [{"source": src, "target": tgt, "element": []}]
                    }),
                    "empty-targets" => json!({
                        "resourceType": "ConceptMap",
                        "url": cm_url,
                        "status": "active",
                        "group": [{
                            "source": src,
                            "target": tgt,
                            "element": [{"code": "S1", "target": []}]
                        }]
                    }),
                    _ => {
                        if is_r4 {
                            json!({
                                "resourceType": "ConceptMap",
                                "url": cm_url,
                                "status": "active",
                                "group": [{
                                    "source": src,
                                    "target": tgt,
                                    "element": [{
                                        "code": "S1",
                                        "target": [{
                                            "code": "T1",
                                            "equivalence": "equivalent",
                                            "dependsOn": [
                                                {"property": "urn:advp:dep:a", "system": ADMIN_GENDER, "value": "male"},
                                                {"property": "urn:advp:dep:b", "value": "exact-val"},
                                            ],
                                            "product": [
                                                {"property": "urn:advp:prod:p", "system": ADMIN_GENDER, "value": "female"}
                                            ]
                                        }]
                                    }]
                                }]
                            })
                        } else {
                            json!({
                                "resourceType": "ConceptMap",
                                "url": cm_url,
                                "status": "active",
                                "additionalAttribute": [
                                    {"code": "depA", "uri": "urn:advp:dep:a", "type": "Coding"},
                                    {"code": "depB", "uri": "urn:advp:dep:b", "type": "string"},
                                    {"code": "prodP", "uri": "urn:advp:prod:p", "type": "Coding"},
                                ],
                                "group": [{
                                    "source": src,
                                    "target": tgt,
                                    "element": [{
                                        "code": "S1",
                                        "target": [{
                                            "code": "T1",
                                            "relationship": "equivalent",
                                            "dependsOn": [
                                                {"attribute": "depA", "valueCoding": {"system": ADMIN_GENDER, "code": "male"}},
                                                {"attribute": "depB", "valueString": "exact-val"},
                                            ],
                                            "product": [
                                                {"attribute": "prodP", "valueCoding": {"system": ADMIN_GENDER, "code": "female"}}
                                            ]
                                        }]
                                    }]
                                }]
                            })
                        }
                    }
                };

                let mut ps = vec![
                    p_uri("url", &cm_url),
                    p_uri(if is_r4 { "system" } else { "sourceSystem" }, &src),
                    p_code(if is_r4 { "code" } else { "sourceCode" }, "S1"),
                    p_res("tx-resource", cm),
                ];

                match sub {
                    "depends-mismatch" => {
                        ps.push(json!({
                            "name": "dependency",
                            "part": [
                                {"name": if is_r4 { "element" } else { "attribute" }, "valueUri": "urn:advp:dep:a"},
                                if is_r4 {
                                    json!({"name": "concept", "valueCodeableConcept": {"coding": [{"system": ADMIN_GENDER, "code": "female"}]}})
                                } else {
                                    json!({"name": "value", "valueCoding": {"system": ADMIN_GENDER, "code": "female"}})
                                }
                            ]
                        }));
                    }
                    "depends-partial" => {
                        ps.push(json!({
                            "name": "dependency",
                            "part": [
                                {"name": if is_r4 { "element" } else { "attribute" }, "valueUri": "urn:advp:dep:a"},
                                if is_r4 {
                                    json!({"name": "concept", "valueCodeableConcept": {"coding": [{"system": ADMIN_GENDER, "code": "male"}]}})
                                } else {
                                    json!({"name": "value", "valueCoding": {"system": ADMIN_GENDER, "code": "male"}})
                                }
                            ]
                        }));
                    }
                    "depends-wrong-type" => {
                        ps.push(json!({
                            "name": "dependency",
                            "part": [
                                {"name": if is_r4 { "element" } else { "attribute" }, "valueUri": "urn:advp:dep:a"},
                                {"name": "value", "valueInteger": 42}
                            ]
                        }));
                    }
                    _ => {}
                }

                out.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    format!("tr-{sub}"),
                    rel,
                    "/ConceptMap/$translate",
                    params(ps),
                ));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Surface D: Adversarial HTTP & REST Search (strictly JSON-only!)
// ---------------------------------------------------------------------------

fn gen_surface_d_http_and_search(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    out: &mut Vec<FuzzCase>,
) {
    let total = 8 + 8 * scale;
    let schedule = shuffled_schedule(rng, 5, total);

    for (idx, kind) in schedule.into_iter().enumerate() {
        let tok = rand_token(rng);

        match kind {
            // 0: Tricky URL query encodings (%20, %2B, +, %2F, %2520, bad %ZZ, duplicates, empty, trailing &)
            0 => {
                let variant = *pick(
                    rng,
                    &[
                        "pct-spaces-plus",
                        "double-encode",
                        "bad-percent",
                        "dup-query",
                        "empty-trailing-amp",
                        "form-post-enc",
                    ],
                );
                match variant {
                    "pct-spaces-plus" => {
                        let code = *pick(
                            rng,
                            &[
                                "mg%2FdL",
                                "10*6%2FuL",
                                "a%20b+c%2Bd",
                                "mm%5BHg%5D",
                                "en-US%20",
                            ],
                        );
                        let sys = *pick(
                            rng,
                            &[
                                "http%3A%2F%2Funitsofmeasure.org",
                                "http%3A%2F%2Fhl7.org%2Ffhir%2Fadministrative-gender",
                            ],
                        );
                        let op = *pick(rng, &["/CodeSystem/$lookup", "/CodeSystem/$validate-code"]);
                        let key = if op.contains("validate") {
                            "url"
                        } else {
                            "system"
                        };
                        let path = format!("{op}?{key}={sys}&code={code}");
                        out.push(
                            FuzzCase::get(next_id(), FAM, "http-query-pct-spaces-plus", rel, path)
                                .with_header("Accept", "application/fhir+json"),
                        );
                    }
                    "double-encode" => {
                        let q = *pick(
                            rng,
                            &[
                                "/ValueSet/$expand?url=http%3A%2F%2Fhl7.org%2Ffhir%2FValueSet%2Fadministrative-gender&filter=ma%2520le&count=5",
                                "/CodeSystem/$lookup?system=http%3A%2F%2Funitsofmeasure.org&code=mg%252FdL",
                                "/ValueSet?url=http%3A%2F%2Fhl7.org%2Ffhir%2FValueSet%2Fadministrative-gender%2520&_count=3",
                            ],
                        );
                        out.push(FuzzCase::get(
                            next_id(),
                            FAM,
                            "http-query-double-encode",
                            rel,
                            q,
                        ));
                    }
                    "bad-percent" => {
                        let bad = *pick(rng, &["%ZZ", "%2", "abc%", "%G0male", "male%20%ZZ"]);
                        let op = pick(
                            rng,
                            &[
                                format!("/CodeSystem/$lookup?system={ADMIN_GENDER}&code={bad}"),
                                format!("/ValueSet/$expand?url={ADMIN_GENDER_VS}&filter={bad}"),
                                format!("/CodeSystem?name:contains={bad}&_count=2"),
                            ],
                        )
                        .clone();
                        out.push(FuzzCase::get(
                            next_id(),
                            FAM,
                            "http-query-bad-percent",
                            rel,
                            op,
                        ));
                    }
                    "dup-query" => {
                        let path = pick(
                            rng,
                            &[
                                format!(
                                    "/CodeSystem/$lookup?system={ADMIN_GENDER}&code=male&code=female"
                                ),
                                format!(
                                    "/ValueSet/$expand?url={ADMIN_GENDER_VS}&count=1&count=5&activeOnly=true&activeOnly=false"
                                ),
                                "/CodeSystem?_count=1&_count=4&status=active&status=draft"
                                    .to_string(),
                                format!(
                                    "/ValueSet/$validate-code?url={ADMIN_GENDER_VS}&url={LANGUAGES_VS}&system={ADMIN_GENDER}&code=male"
                                ),
                            ],
                        )
                        .clone();
                        out.push(FuzzCase::get(next_id(), FAM, "http-query-dup", rel, path));
                    }
                    "empty-trailing-amp" => {
                        let path = pick(
                            rng,
                            &[
                                format!(
                                    "/ValueSet/$expand?url={ADMIN_GENDER_VS}&filter=&count=&offset=&"
                                ),
                                format!(
                                    "/CodeSystem/$lookup?system={ADMIN_GENDER}&code=&&activeOnly&"
                                ),
                                "/CodeSystem?_count=&_offset=&status=&".to_string(),
                                format!(
                                    "/ValueSet/$validate-code?url={ADMIN_GENDER_VS}&system={ADMIN_GENDER}&code=male&&"
                                ),
                            ],
                        )
                        .clone();
                        out.push(FuzzCase::get(
                            next_id(),
                            FAM,
                            "http-query-empty-trailing-amp",
                            rel,
                            path,
                        ));
                    }
                    _ => {
                        let body = *pick(
                            rng,
                            &[
                                "url=http%3A%2F%2Fhl7.org%2Ffhir%2FValueSet%2Fadministrative-gender&count=2&count=4&filter=a%2Bb+",
                                "system=http%3A%2F%2Funitsofmeasure.org&code=mg%2FdL&displayLanguage=",
                                "status=active&_count=3&_sort=-url&&",
                            ],
                        );
                        let ep = if body.starts_with("status=") {
                            "/CodeSystem/_search"
                        } else if body.starts_with("system=") {
                            "/CodeSystem/$lookup"
                        } else {
                            "/ValueSet/$expand"
                        };
                        out.push(
                            case_raw(next_id(), FAM, "http-form-post-enc", rel, "POST", ep, body)
                                .with_header("Content-Type", "application/x-www-form-urlencoded")
                                .with_header("Accept", "application/fhir+json"),
                        );
                    }
                }
            }

            // 1: Accept-Language edge cases (weighted chains, malformed q-values, empty, conflict)
            1 => {
                let lang_kind = rng.gen_range(5);
                let accept_lang = match lang_kind {
                    0 => {
                        // Procedurally build a random weighted locale chain
                        let locales = [
                            "fr-CA", "en-US", "de-DE", "es-ES", "nl-NL", "ja", "zh-CN", "*",
                        ];
                        let n = gen_inclusive(rng, 2, 4);
                        let picked = rng.sample(&locales, n);
                        let mut parts = Vec::with_capacity(n);
                        for (i, loc) in picked.into_iter().enumerate() {
                            let q_tenths = 9usize.saturating_sub(i * 2).max(1);
                            parts.push(format!("{loc};q=0.{q_tenths}"));
                        }
                        parts.join(", ")
                    }
                    1 => (*pick(
                        rng,
                        &[
                            "en;q=abc",
                            "de;q=1.5, en;q=-0.2",
                            "fr;q=, en;q=0.123456",
                            ";;;, en-US;q=0",
                            "de-DE;level=2;q=NaN",
                        ],
                    ))
                    .to_string(),
                    2 => (*pick(rng, &["", "   ", "*", "*, en;q=0"])).to_string(),
                    3 => {
                        // Long chain of 12 locales
                        "fr-CA;q=0.95, de-CH;q=0.9, nl-BE;q=0.85, es-MX;q=0.8, pt-BR;q=0.75, it-IT;q=0.7, ja-JP;q=0.65, ko-KR;q=0.6, zh-Hant-TW;q=0.55, ar-SA;q=0.5, en-GB;q=0.45, en-US;q=0.4".to_string()
                    }
                    _ => (*pick(rng, &["123-!@#", "zz-ZZ-x-private", "en--US", "x"])).to_string(),
                };

                let (sys, code, _) = pick_system_code(corpus, rng);
                let op = *pick(rng, &["expand", "lookup", "vc"]);
                let mut case = match op {
                    "expand" => {
                        let mut ps = vec![p_uri("url", ADMIN_GENDER_VS), p_int("count", 5)];
                        if rng.gen_bool(45, 100) {
                            // Conflicting displayLanguage param vs Accept-Language header
                            ps.push(p_code("displayLanguage", *pick(rng, &["de", "fr", "en"])));
                        }
                        FuzzCase::post(
                            next_id(),
                            FAM,
                            format!("http-accept-lang-k{lang_kind}-expand"),
                            rel,
                            "/ValueSet/$expand",
                            params(ps),
                        )
                    }
                    "lookup" => FuzzCase::post(
                        next_id(),
                        FAM,
                        format!("http-accept-lang-k{lang_kind}-lookup"),
                        rel,
                        "/CodeSystem/$lookup",
                        params(vec![p_uri("system", &sys), p_code("code", &code)]),
                    ),
                    _ => FuzzCase::post(
                        next_id(),
                        FAM,
                        format!("http-accept-lang-k{lang_kind}-vc"),
                        rel,
                        "/ValueSet/$validate-code",
                        params(vec![
                            p_uri("url", ADMIN_GENDER_VS),
                            p_uri("system", ADMIN_GENDER),
                            p_code("code", "male"),
                        ]),
                    ),
                };
                case = case
                    .with_header("Accept-Language", accept_lang)
                    .with_header("Accept", "application/fhir+json");
                out.push(case);
            }

            // 2: Randomized REST Search on /CodeSystem, /ValueSet, /ConceptMap
            2 => {
                let rt = *pick(rng, &["/CodeSystem", "/ValueSet", "/ConceptMap"]);
                let mut q: Vec<(String, String)> = Vec::new();
                if rng.gen_bool(70, 100) {
                    q.push((
                        "_count".into(),
                        (*pick(rng, &["0", "1", "2", "5", "10"])).into(),
                    ));
                }
                if rng.gen_bool(50, 100) {
                    q.push((
                        "_offset".into(),
                        (*pick(rng, &["0", "1", "3", "25"])).into(),
                    ));
                }
                if rng.gen_bool(75, 100) {
                    let sort = *pick(
                        rng,
                        &[
                            "url",
                            "-url",
                            "name,-version",
                            "-status,title",
                            "date,-url",
                            "version",
                            "nonexistentSortField",
                            "-bogus_field",
                        ],
                    );
                    q.push(("_sort".into(), sort.into()));
                }
                if rng.gen_bool(55, 100) {
                    q.push((
                        "status".into(),
                        (*pick(rng, &["active", "draft", "retired", "unknown-status"])).into(),
                    ));
                }
                if rng.gen_bool(45, 100) {
                    let k = *pick(rng, &["url", "url:below", "url:above"]);
                    let v = *pick(
                        rng,
                        &[
                            "http://hl7.org/fhir/",
                            ADMIN_GENDER,
                            ADMIN_GENDER_VS,
                            "http://terminology.hl7.org/",
                        ],
                    );
                    q.push((k.into(), v.into()));
                }
                if rng.gen_bool(40, 100) {
                    let k = *pick(
                        rng,
                        &["name", "name:contains", "name:exact", "title:contains"],
                    );
                    let v = *pick(rng, &["Gender", "AdministrativeGender", "Language", "Code"]);
                    q.push((k.into(), v.into()));
                }
                if rng.gen_bool(35, 100) {
                    q.push((
                        "version".into(),
                        (*pick(rng, &["4.0.1", "5.0.0", "1.0.0", "9.9.9"])).into(),
                    ));
                }
                if rt == "/CodeSystem" && rng.gen_bool(55, 100) {
                    q.push((
                        "content-mode".into(),
                        (*pick(
                            rng,
                            &[
                                "complete",
                                "fragment",
                                "supplement",
                                "example",
                                "not-present",
                            ],
                        ))
                        .into(),
                    ));
                }
                if rt == "/ValueSet" && rng.gen_bool(55, 100) {
                    q.push((
                        "system".into(),
                        (*pick(rng, &[ADMIN_GENDER, BCP47, UCUM, MIME, USPS])).into(),
                    ));
                }
                if rng.gen_bool(35, 100) {
                    q.push((
                        "_summary".into(),
                        (*pick(rng, &["true", "false", "count", "text", "data"])).into(),
                    ));
                }
                if rng.gen_bool(30, 100) {
                    // Strictly JSON _format values only!
                    q.push((
                        "_format".into(),
                        (*pick(rng, &["json", "application/fhir+json", "application/json"])).into(),
                    ));
                }

                let use_post_search = rng.gen_bool(25, 100);
                if use_post_search {
                    let body = form_encode(q.iter().map(|(k, v)| (k.as_str(), v.as_str())));
                    out.push(
                        case_raw(
                            next_id(),
                            FAM,
                            format!("search-post-{}", rt.trim_start_matches('/')),
                            rel,
                            "POST",
                            format!("{rt}/_search"),
                            body,
                        )
                        .with_header("Content-Type", "application/x-www-form-urlencoded")
                        .with_header("Accept", "application/fhir+json"),
                    );
                } else {
                    let path = qs(rt, q.iter().map(|(k, v)| (k.as_str(), v.as_str())));
                    out.push(
                        FuzzCase::get(
                            next_id(),
                            FAM,
                            format!("search-get-{}", rt.trim_start_matches('/')),
                            rel,
                            path,
                        )
                        .with_header("Accept", "application/fhir+json"),
                    );
                }
            }

            // 3: Adversarial REST Search (boundary _count/_offset, unknown _sort, SQLi/Unicode filters)
            3 => {
                let rt = *pick(rng, &["/CodeSystem", "/ValueSet", "/ConceptMap"]);
                let mut q: Vec<(String, String)> = vec![
                    (
                        "_count".into(),
                        (*pick(rng, &["0", "-1", "-50", "999999", "abc", ""])).into(),
                    ),
                    (
                        "_offset".into(),
                        (*pick(rng, &["-1", "100000", "xyz", ""])).into(),
                    ),
                    (
                        "_sort".into(),
                        (*pick(rng, &["unknownField", "-not_a_field,url", "", ",,,"])).into(),
                    ),
                ];
                let adv_cat = *pick(rng, &[0, 1, 2, 5, 6]);
                let adv_val = adv_string_category(rng, adv_cat);
                q.push((
                    (*pick(rng, &["name:contains", "title:contains", "url", "version"])).into(),
                    adv_val,
                ));
                let path = qs(rt, q.iter().map(|(k, v)| (k.as_str(), v.as_str())));
                out.push(
                    FuzzCase::get(
                        next_id(),
                        FAM,
                        format!("search-adv-{}", rt.trim_start_matches('/')),
                        rel,
                        path,
                    )
                    .with_header("Accept", "application/fhir+json"),
                );
            }

            // 4: Invalid/missing resource IDs, unknown ops & malformed JSON bodies (no XML!)
            _ => {
                let sub = *pick(
                    rng,
                    &[
                        "missing-id-lookup",
                        "missing-id-expand",
                        "missing-id-translate",
                        "missing-id-read",
                        "weird-id-op",
                        "malformed-json",
                    ],
                );
                match sub {
                    "missing-id-lookup" => {
                        let id = format!("does-not-exist-{tok}");
                        if rng.gen_bool(50, 100) {
                            out.push(FuzzCase::post(
                                next_id(),
                                FAM,
                                "http-missing-id-lookup-post",
                                rel,
                                format!("/CodeSystem/{id}/$lookup"),
                                params(vec![p_code("code", "male")]),
                            ));
                        } else {
                            out.push(FuzzCase::get(
                                next_id(),
                                FAM,
                                "http-missing-id-lookup-get",
                                rel,
                                format!("/CodeSystem/{id}/$lookup?code=male"),
                            ));
                        }
                    }
                    "missing-id-expand" => {
                        let id = format!("does-not-exist-{tok}");
                        out.push(FuzzCase::post(
                            next_id(),
                            FAM,
                            "http-missing-id-expand",
                            rel,
                            format!("/ValueSet/{id}/$expand"),
                            params(vec![p_int("count", 5)]),
                        ));
                    }
                    "missing-id-translate" => {
                        let id = format!("does-not-exist-{tok}");
                        out.push(FuzzCase::post(
                            next_id(),
                            FAM,
                            "http-missing-id-translate",
                            rel,
                            format!("/ConceptMap/{id}/$translate"),
                            params(vec![
                                p_uri(
                                    if rel == "r4" {
                                        "system"
                                    } else {
                                        "sourceSystem"
                                    },
                                    ADMIN_GENDER,
                                ),
                                p_code(if rel == "r4" { "code" } else { "sourceCode" }, "male"),
                            ]),
                        ));
                    }
                    "missing-id-read" => {
                        let rt = *pick(rng, &["/CodeSystem", "/ValueSet", "/ConceptMap"]);
                        let id = format!("does-not-exist-{tok}-{idx}");
                        out.push(
                            FuzzCase::get(
                                next_id(),
                                FAM,
                                "http-missing-id-read",
                                rel,
                                format!("{rt}/{id}"),
                            )
                            .with_header("Accept", "application/fhir+json"),
                        );
                    }
                    "weird-id-op" => {
                        let long_id = format!("{}{tok}", "id".repeat(90));
                        let path = pick(
                            rng,
                            &[
                                format!("/CodeSystem/{long_id}/$lookup?code=x"),
                                "/CodeSystem/%2e%2e/$lookup?code=x".to_string(),
                                "/ValueSet/does-not-exist/$validate-code?code=male".to_string(),
                                "/ValueSet/$nonexistent-operation".to_string(),
                            ],
                        )
                        .clone();
                        out.push(FuzzCase::get(next_id(), FAM, "http-weird-id-op", rel, path));
                    }
                    _ => {
                        let raw = *pick(
                            rng,
                            &[
                                "{\"resourceType\":\"Parameters\",\"parameter\":[",
                                "[]",
                                "\"just-a-json-string\"",
                                "12345",
                                "{not valid json}",
                                "",
                            ],
                        );
                        let ct = *pick(
                            rng,
                            &["application/fhir+json", "application/json", "text/plain"],
                        );
                        let ep = *pick(
                            rng,
                            &[
                                "/ValueSet/$expand",
                                "/CodeSystem/$lookup",
                                "/ValueSet/$validate-code",
                            ],
                        );
                        out.push(
                            case_raw(next_id(), FAM, "http-malformed-json", rel, "POST", ep, raw)
                                .with_header("Content-Type", ct)
                                .with_header("Accept", "application/fhir+json"),
                        );
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Public entry point
// ---------------------------------------------------------------------------

/// Generate seeded adversarial compose-graph, protocol, batch/translate, and HTTP/search
/// differential fuzz cases (`adversarial_protocol`, prefix `advp`).
///
/// Scales gracefully with `scale`:
/// - `scale=1`: 70 cases per release
/// - `scale=2`: 104 cases per release
/// - `scale=3`: 138 cases per release
pub fn gen_adversarial_protocol(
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
        format!("advp-{rel}-{seq:05}")
    };

    gen_surface_a_compose_and_supplements(corpus, rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_surface_b_params_types_unicode(corpus, rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_surface_c_batch_and_translate(corpus, rng, eff_scale, rel, &mut next_id, &mut cases);
    gen_surface_d_http_and_search(corpus, rng, eff_scale, rel, &mut next_id, &mut cases);

    cases
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generators::{all_stateless_families, generate_all};
    use std::collections::HashSet;

    #[test]
    fn test_adv_protocol_registered_and_deterministic() {
        let fams: Vec<&str> = all_stateless_families().iter().map(|s| s.family).collect();
        assert!(
            fams.contains(&FAM),
            "expected {FAM} to be registered in all_stateless_families()"
        );

        let corpus = FuzzCorpus::default();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only = vec![FAM.to_string()];

        let run1 = generate_all(&corpus, 42, 2, &rels, Some(&only));
        let run2 = generate_all(&corpus, 42, 2, &rels, Some(&only));
        assert_eq!(run1.len(), run2.len());
        assert_eq!(
            serde_json::to_string(&run1).unwrap(),
            serde_json::to_string(&run2).unwrap(),
            "{FAM} must be 100% deterministic for a given seed"
        );

        // Non-empty R4 and R5 generation & scale targets
        let r4_s2: Vec<&FuzzCase> = run1.iter().filter(|c| c.release == "r4").collect();
        let r5_s2: Vec<&FuzzCase> = run1.iter().filter(|c| c.release == "r5").collect();
        assert!(
            (80..=120).contains(&r4_s2.len()),
            "expected 80..=120 R4 cases at scale=2, got {}",
            r4_s2.len()
        );
        assert!(
            (80..=120).contains(&r5_s2.len()),
            "expected 80..=120 R5 cases at scale=2, got {}",
            r5_s2.len()
        );

        let run_s3 = generate_all(&corpus, 42, 3, &rels, Some(&only));
        let r4_s3 = run_s3.iter().filter(|c| c.release == "r4").count();
        let r5_s3 = run_s3.iter().filter(|c| c.release == "r5").count();
        assert!(
            (120..=180).contains(&r4_s3),
            "expected 120..=180 R4 cases at scale=3, got {r4_s3}"
        );
        assert!(
            (120..=180).contains(&r5_s3),
            "expected 120..=180 R5 cases at scale=3, got {r5_s3}"
        );

        // Unique case IDs with expected advp prefix
        let mut ids = HashSet::new();
        for c in &run_s3 {
            assert!(
                c.case_id.starts_with("advp-"),
                "expected advp- prefix, got {}",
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
    fn test_adv_protocol_seed_sensitivity() {
        let corpus = FuzzCorpus::default();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only = vec![FAM.to_string()];

        let seed1 = generate_all(&corpus, 1, 2, &rels, Some(&only));
        let seed2 = generate_all(&corpus, 2, 2, &rels, Some(&only));
        assert_eq!(seed1.len(), seed2.len());

        let json1 = serde_json::to_string(&seed1).unwrap();
        let json2 = serde_json::to_string(&seed2).unwrap();
        assert_ne!(
            json1, json2,
            "different seeds must produce different mutated cases"
        );

        // Verify that the vast majority of individual cases differ between seed 1 and seed 2
        let differing = seed1
            .iter()
            .zip(seed2.iter())
            .filter(|(a, b)| serde_json::to_string(a).unwrap() != serde_json::to_string(b).unwrap())
            .count();
        assert!(
            differing > seed1.len() * 3 / 4,
            "expected >75% of cases to differ across seeds, got {differing}/{}",
            seed1.len()
        );
    }

    #[test]
    fn test_adv_protocol_no_fhir_xml_and_covers_all_surfaces() {
        let corpus = FuzzCorpus::default();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only = vec![FAM.to_string()];

        let cases = generate_all(&corpus, 20261206, 3, &rels, Some(&only));
        for c in &cases {
            for (k, v) in &c.headers {
                let vl = v.to_ascii_lowercase();
                assert!(
                    !vl.contains("xml"),
                    "case {} header {k}: {v} must not request or send XML",
                    c.case_id
                );
            }
            let pl = c.path.to_ascii_lowercase();
            assert!(
                !pl.contains("_format=xml")
                    && !pl.contains("fhir+xml")
                    && !pl.contains("application/xml"),
                "case {} path {} must not request FHIR XML",
                c.case_id,
                c.path
            );
            if let Some(raw) = &c.raw_body {
                assert!(
                    !raw.trim_start().starts_with('<'),
                    "case {} raw_body must not be XML: {raw}",
                    c.case_id
                );
            }
        }

        // Verify all 4 surfaces are represented
        let has_surface_a = cases.iter().any(|c| {
            c.subkind.starts_with("graph-")
                || c.subkind.starts_with("ver-conflict-")
                || c.subkind.starts_with("supp-mesh-")
                || c.subkind.starts_with("stored-exp-")
        });
        let has_surface_b = cases
            .iter()
            .any(|c| c.subkind.starts_with("param-") || c.subkind.starts_with("unicode-"));
        let has_surface_c = cases
            .iter()
            .any(|c| c.subkind.starts_with("batch-") || c.subkind.starts_with("tr-"));
        let has_surface_d = cases
            .iter()
            .any(|c| c.subkind.starts_with("http-") || c.subkind.starts_with("search-"));
        assert!(has_surface_a, "missing Surface A compose/supplement cases");
        assert!(has_surface_b, "missing Surface B param/type/unicode cases");
        assert!(has_surface_c, "missing Surface C batch/translate cases");
        assert!(has_surface_d, "missing Surface D HTTP/REST search cases");
    }
}
