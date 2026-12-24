//! Core stateless differential fuzz generators (17 families ported from `generators.py`).

use serde_json::{Value, json};

use crate::types::{EditionSample, FuzzCase, FuzzCorpus, Rng};

use super::{
    ADMIN_GENDER, ADMIN_GENDER_VS, BCP47, CPT, EXT_VS_SUPP, HGVS, ICD11_FND, ICD11_ICF, ICD11_MMS,
    ISO3166, ISO4217, LANGUAGES_VS, LOINC, M49, MIME, NDC, OMOP, PLACEHOLDER_CS_IDS, RXNORM, SCT,
    UCUM, UNII, URI_SYS, USPS, all_editions, case_method, case_raw, choose_weighted,
    corpus_languages, form_encode, gen_inclusive, p_bool, p_canon, p_cc, p_code, p_coding, p_int,
    p_res, p_str, p_uri, params, pick, pick_edition, pick_edition_code, pick_lang_for,
    pkg_cm_triples, pkg_cs_codes, pkg_vs_members, qs, random_expand_params, synth_inline_cs,
    synth_supplement, val_str,
};

// ---------------------------------------------------------------------------
// Recursive VCL & ECL grammar generators
// ---------------------------------------------------------------------------

pub(crate) fn gen_vcl_expr(rng: &mut Rng, depth: usize, max_depth: usize) -> String {
    const SYSTEMS: &[&str] = &[
        ADMIN_GENDER,
        "http://hl7.org/fhir/administrative-gender|4.0.1",
        ISO4217,
        M49,
        USPS,
        LOINC,
        "http://loinc.org|2.83",
        SCT,
        RXNORM,
    ];
    const SAMPLE_CODES: &[&str] = &[
        "male",
        "female",
        "other",
        "unknown",
        "73211009",
        "404684003",
        "LP46821-2",
        "USD",
        "CA",
    ];
    const QUOTED_CODES: &[&str] = &[
        "\"code with spaces\"",
        "\"esc\\\"quote\"",
        "\"back\\\\slash\"",
        "\"😀\"",
        "\"prefix😀suffix\"",
        "\"café\"",
    ];

    fn atom(rng: &mut Rng) -> String {
        let kind = *choose_weighted(
            rng,
            &[
                ("code", 22),
                ("quoted", 12),
                ("star", 10),
                ("vs_import", 12),
                ("filter_op", 22),
                ("filter_in", 12),
                ("filter_of", 10),
            ],
        );
        match kind {
            "code" => (*pick(rng, SAMPLE_CODES)).to_string(),
            "quoted" => (*pick(rng, QUOTED_CODES)).to_string(),
            "star" => "*".to_string(),
            "vs_import" => {
                let u = *pick(
                    rng,
                    &[
                        ADMIN_GENDER_VS,
                        LANGUAGES_VS,
                        "http://hl7.org/fhir/ValueSet/ucum-common",
                        "urn:fuzz:vs:import",
                    ],
                );
                format!("^{u}")
            }
            "filter_op" => {
                let prop = *pick(
                    rng,
                    &[
                        "concept", "STATUS", "decimals", "TTY", "category", "code", "inactive",
                    ],
                );
                let op = *pick(rng, &["=", "<<", "<", "~<<", ">>", "<!", "!!<", "/", "?"]);
                let val = match op {
                    "/" => *pick(
                        rng,
                        &["\"^m.*\"", "\"^[A-Z]+$\"", "\"a\\\\.b\"", "\"😀.*\""],
                    ),
                    "?" => *pick(rng, &["true", "false"]),
                    "<<" | "<" | "~<<" | ">>" | "<!" | "!!<" => {
                        *pick(rng, &["73211009", "404684003", "male", "LP46821-2"])
                    }
                    _ => *pick(
                        rng,
                        &["ACTIVE", "2", "IN", "catA", "\"val with space\"", "\"😀\""],
                    ),
                };
                format!("{prop}{op}{val}")
            }
            "filter_in" => {
                let prop = *pick(rng, &["parent", "TTY", "category", "code"]);
                let op = *pick(rng, &["^", "~^"]);
                if rng.gen_bool(70, 100) {
                    const VALS: &[&str] = &[
                        "LP46821-2",
                        "LP259418-4",
                        "IN",
                        "BN",
                        "male",
                        "female",
                        "\"😀\"",
                    ];
                    let k = gen_inclusive(rng, 1, 3);
                    let picked: Vec<&str> = rng.sample(VALS, k).into_iter().copied().collect();
                    format!("{prop}{op}{{{}}}", picked.join(","))
                } else {
                    format!("{prop}{op}{ADMIN_GENDER_VS}")
                }
            }
            _ => {
                let src = *pick(
                    rng,
                    &[
                        "*",
                        "73211009",
                        "{male,female}",
                        "{\"a\",\"😀\"}",
                        "(male;female)",
                    ],
                );
                let prop = *pick(rng, &["parent", "component", "363698007", "part"]);
                format!("{src}.{prop}")
            }
        }
    }

    fn sub_expr(rng: &mut Rng, d: usize, max_depth: usize) -> String {
        let prefix = if rng.gen_bool(55, 100) {
            format!("({})", *pick(rng, SYSTEMS))
        } else {
            String::new()
        };
        if d >= max_depth || rng.gen_bool(55, 100) {
            format!("{prefix}{}", atom(rng))
        } else {
            format!("{prefix}({})", gen_vcl_expr(rng, d + 1, max_depth))
        }
    }

    if depth >= max_depth || rng.gen_bool(25, 100) {
        return sub_expr(rng, depth, max_depth);
    }

    match *pick(rng, &["or", "and", "minus"]) {
        "minus" => format!(
            "{} - {}",
            sub_expr(rng, depth + 1, max_depth),
            sub_expr(rng, depth + 1, max_depth)
        ),
        comb => {
            let sep = if comb == "or" { ";" } else { "," };
            let n = gen_inclusive(rng, 2, 3);
            let parts: Vec<String> = (0..n)
                .map(|_| sub_expr(rng, depth + 1, max_depth))
                .collect();
            parts.join(sep)
        }
    }
}

pub(crate) fn gen_ecl_expr(
    ed: &EditionSample,
    rng: &mut Rng,
    depth: usize,
    max_depth: usize,
) -> String {
    fn pick_cid(ed: &EditionSample, rng: &mut Rng) -> String {
        if !ed.multi_hop_pairs.is_empty() && rng.gen_bool(35, 100) {
            return pick(rng, &ed.multi_hop_pairs).0.clone();
        }
        if !ed.parent_child.is_empty() && rng.gen_bool(55, 100) {
            return pick(rng, &ed.parent_child).1.clone();
        }
        if !ed.multi_parent_codes.is_empty() && rng.gen_bool(15, 100) {
            return pick(rng, &ed.multi_parent_codes).clone();
        }
        if !ed.active_codes.is_empty() {
            pick(rng, &ed.active_codes).0.clone()
        } else {
            "404684003".to_string()
        }
    }

    fn focus_atom(ed: &EditionSample, rng: &mut Rng) -> String {
        let kind = *choose_weighted(
            rng,
            &[
                ("op_cid", 55),
                ("refset", 16),
                ("large_refset", 8),
                ("nested_refset", 10),
                ("wildcard", 11),
            ],
        );
        if kind == "refset" && !ed.refsets.is_empty() {
            return format!("^{}", pick(rng, &ed.refsets));
        }
        if kind == "large_refset" && !ed.large_refsets.is_empty() {
            return format!("^{}", pick(rng, &ed.large_refsets));
        }
        if kind == "nested_refset" {
            return format!("^(<<{})", pick_cid(ed, rng));
        }
        if kind == "wildcard" {
            return "*".to_string();
        }
        let op = *pick(rng, &["<<", "<", ">>", ">", "", "<!", ">!", "<<!", ">>!"]);
        format!("{op}{}", pick_cid(ed, rng))
    }

    fn attr_clause(ed: &EditionSample, rng: &mut Rng) -> String {
        if !ed.concrete_props.is_empty() && rng.gen_bool(28, 100) {
            let cprop = pick(rng, &ed.concrete_props);
            let fallback = vec!["1".to_string(), "250".to_string(), "500".to_string()];
            let sample_vals = ed
                .literal_values
                .get(cprop)
                .filter(|v| !v.is_empty())
                .unwrap_or(&fallback);
            let raw_v = pick(rng, sample_vals);
            if raw_v.parse::<f64>().is_ok() {
                let cmp_op = *pick(rng, &["=", "!=", ">", ">=", "<", "<="]);
                return format!("{cprop} {cmp_op} #{raw_v}");
            }
            let lower = raw_v.to_ascii_lowercase();
            let cmp_op = *pick(rng, &["=", "!="]);
            if lower == "true" || lower == "false" {
                return format!("{cprop} {cmp_op} {lower}");
            }
            return format!("{cprop} {cmp_op} \"{raw_v}\"");
        }

        if ed.attributes.is_empty() {
            return format!("* = <<{}", pick_cid(ed, rng));
        }
        let (attr, val) = pick(rng, &ed.attributes);
        let card = if rng.gen_bool(35, 100) {
            *pick(
                rng,
                &["", "[1..*] ", "[0..0] ", "[1..1] ", "[0..1] ", "[1..2] "],
            )
        } else {
            ""
        };
        let rev = if rng.gen_bool(18, 100) { "R " } else { "" };
        let attr_op = if rng.gen_bool(35, 100) {
            *pick(rng, &["", "<<", "<"])
        } else {
            ""
        };
        let attr_expr = if rng.gen_bool(12, 100) {
            "*".to_string()
        } else {
            format!("{attr_op}{attr}")
        };
        let cmp_op = *pick(rng, &["=", "!="]);
        let val_expr = if rng.gen_bool(25, 100) {
            let (_, val2) = pick(rng, &ed.attributes);
            format!("(<<{val} OR <<{val2})")
        } else {
            format!("{}{val}", *pick(rng, &["", "<<", "<"]))
        };
        format!("{card}{rev}{attr_expr} {cmp_op} {val_expr}")
    }

    fn refinement(ed: &EditionSample, rng: &mut Rng) -> String {
        match *pick(rng, &["single", "group", "multi_group", "card_group"]) {
            "single" => attr_clause(ed, rng),
            "group" => {
                let n_a = gen_inclusive(rng, 1, 2);
                let inner: Vec<String> = (0..n_a).map(|_| attr_clause(ed, rng)).collect();
                format!("{{ {} }}", inner.join(" , "))
            }
            "card_group" => {
                let gcard = *pick(rng, &["[1..2]", "[0..0]", "[1..*]", "[0..1]"]);
                format!("{gcard} {{ {} }}", attr_clause(ed, rng))
            }
            _ => {
                let op = *pick(rng, &[" , ", " AND ", " OR "]);
                format!(
                    "{{ {} , {} }}{op}{{ {} }}",
                    attr_clause(ed, rng),
                    attr_clause(ed, rng),
                    attr_clause(ed, rng)
                )
            }
        }
    }

    fn meta_suffix(ed: &EditionSample, rng: &mut Rng) -> String {
        match *pick(rng, &["D", "C", "M", "HISTORY"]) {
            "D" => {
                let mut parts = Vec::new();
                let w = if !ed.words.is_empty() {
                    pick(rng, &ed.words).as_str()
                } else {
                    "finding"
                };
                let w_clean = w
                    .split_whitespace()
                    .next()
                    .unwrap_or("finding")
                    .replace('"', "");
                if rng.gen_bool(60, 100) {
                    parts.push(format!("term = \"{w_clean}\""));
                }
                if rng.gen_bool(50, 100) {
                    parts.push(format!(
                        "language = {}",
                        *pick(rng, &["en", "es", "fr", "de"])
                    ));
                }
                if rng.gen_bool(40, 100) {
                    parts.push(
                        (*pick(
                            rng,
                            &[
                                "type = 900000000000003001",
                                "type = 900000000000013009",
                                "type = <<900000000000003001",
                            ],
                        ))
                        .to_string(),
                    );
                }
                if rng.gen_bool(35, 100) {
                    parts.push(
                        (*pick(
                            rng,
                            &[
                                "dialect = en-US (preferred)",
                                "dialect = en-GB (acceptable)",
                                "dialect = 900000000000509007",
                            ],
                        ))
                        .to_string(),
                    );
                }
                if rng.gen_bool(25, 100) {
                    parts.push("moduleId = 900000000000207008".to_string());
                }
                if rng.gen_bool(25, 100) {
                    let cmp = *pick(rng, &[">=", "<=", "="]);
                    let dt = *pick(rng, &["20150101", "20200101", "20250101"]);
                    parts.push(format!("effectiveTime {cmp} \"{dt}\""));
                }
                if rng.gen_bool(30, 100) || parts.is_empty() {
                    parts.push(format!("active = {}", *pick(rng, &["true", "false"])));
                }
                format!(" {{{{ D {} }}}}", parts.join(", "))
            }
            "C" => {
                let mut parts = Vec::new();
                if rng.gen_bool(55, 100) {
                    parts.push(format!("active = {}", *pick(rng, &["true", "false"])));
                }
                if rng.gen_bool(50, 100) {
                    parts.push(format!(
                        "definitionStatus = {}",
                        *pick(rng, &["primitive", "defined", "900000000000074008"])
                    ));
                }
                if rng.gen_bool(40, 100) {
                    parts.push("moduleId = 900000000000207008".to_string());
                }
                if rng.gen_bool(35, 100) || parts.is_empty() {
                    let cmp = *pick(rng, &[">=", "<=", "="]);
                    let dt = *pick(rng, &["20150101", "20200101", "20250101"]);
                    parts.push(format!("effectiveTime {cmp} \"{dt}\""));
                }
                format!(" {{{{ C {} }}}}", parts.join(", "))
            }
            "M" => {
                let mut parts = vec![format!("active = {}", *pick(rng, &["true", "false"]))];
                if rng.gen_bool(50, 100) {
                    parts.push("moduleId = 900000000000207008".to_string());
                }
                format!(" {{{{ M {} }}}}", parts.join(", "))
            }
            _ => {
                let prof = *pick(rng, &["HISTORY-MIN", "HISTORY-MOD", "HISTORY-MAX"]);
                format!(" {{{{ + {prof} }}}}")
            }
        }
    }

    if depth >= max_depth {
        return focus_atom(ed, rng);
    }

    let node_kind = *choose_weighted(
        rng,
        &[
            ("atom", 16),
            ("bool_paren", 18),
            ("bool_unparen", 12),
            ("refined", 20),
            ("dotted", 10),
            ("meta_desc_or_c", 10),
            ("meta_member", 7),
            ("meta_hist", 7),
        ],
    );

    match node_kind {
        "atom" => focus_atom(ed, rng),
        "bool_paren" => {
            let left = gen_ecl_expr(ed, rng, depth + 1, max_depth);
            let right = gen_ecl_expr(ed, rng, depth + 1, max_depth);
            let op = *pick(rng, &[" AND ", " OR ", " MINUS "]);
            let mut expr = format!("({left}){op}({right})");
            if depth == 0 && rng.gen_bool(40, 100) {
                let third = gen_ecl_expr(ed, rng, depth + 1, max_depth);
                let op2 = *pick(rng, &[" AND ", " OR ", " MINUS "]);
                expr = format!("({expr}){op2}({third})");
            }
            expr
        }
        "bool_unparen" => {
            let a = focus_atom(ed, rng);
            let b = focus_atom(ed, rng);
            let c = focus_atom(ed, rng);
            let op1 = *pick(rng, &[" AND ", " OR ", " MINUS "]);
            let op2 = *pick(rng, &[" AND ", " OR ", " MINUS "]);
            format!("{a}{op1}{b}{op2}{c}")
        }
        "refined" => {
            let base = if rng.gen_bool(70, 100) {
                focus_atom(ed, rng)
            } else {
                format!("({})", gen_ecl_expr(ed, rng, depth + 1, max_depth))
            };
            format!("{base} : {}", refinement(ed, rng))
        }
        "dotted" if !ed.attributes.is_empty() => {
            let a1 = &pick(rng, &ed.attributes).0;
            let a2 = &pick(rng, &ed.attributes).0;
            let base = if rng.gen_bool(60, 100) {
                format!("({})", focus_atom(ed, rng))
            } else {
                focus_atom(ed, rng)
            };
            if rng.gen_bool(55, 100) {
                format!("{base}.{a1}.{a2}")
            } else {
                format!("{base}.{a1}")
            }
        }
        "meta_member" if !ed.record_refsets.is_empty() => {
            let (rs_code, fnames) = pick(rng, &ed.record_refsets);
            let mut mfilters = vec![format!("active = {}", *pick(rng, &["true", "false"]))];
            if fnames.iter().any(|f| f == "mapPriority") && rng.gen_bool(60, 100) {
                mfilters.push("mapPriority = #1".to_string());
            } else if fnames.iter().any(|f| f == "mapGroup") && rng.gen_bool(60, 100) {
                mfilters.push("mapGroup = #1".to_string());
            } else if fnames.iter().any(|f| f == "targetComponentId") && rng.gen_bool(60, 100) {
                mfilters.push(format!("targetComponentId = <<{}", pick_cid(ed, rng)));
            } else if fnames.iter().any(|f| f == "effectiveTime") && rng.gen_bool(50, 100) {
                mfilters.push("effectiveTime >= \"20180101\"".to_string());
            }
            format!("^{rs_code} {{{{ M {} }}}}", mfilters.join(", "))
        }
        "meta_hist" => {
            let prof = *pick(rng, &["HISTORY-MIN", "HISTORY-MOD", "HISTORY-MAX"]);
            let base = if rng.gen_bool(70, 100) {
                format!("<<{}", pick_cid(ed, rng))
            } else {
                focus_atom(ed, rng)
            };
            format!("{base} {{{{ + {prof} }}}}")
        }
        _ => format!("{}{}", focus_atom(ed, rng), meta_suffix(ed, rng)),
    }
}

// ---------------------------------------------------------------------------
// 1. expand_inline_cs
// ---------------------------------------------------------------------------

pub fn gen_expand_inline_cs(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let n = 40 * scale;
    let langs = corpus_languages(corpus);
    let lang_slice = (!langs.is_empty()).then_some(langs.as_slice());
    let mut out = Vec::with_capacity(n);

    for idx in 0..n {
        let cid = format!("expand_inline_cs-{rel}-{:05}", idx + 1);
        if let Some(pkg) = corpus.packages.get(rel)
            && !pkg.code_systems.is_empty()
            && rng.gen_bool(14, 100)
        {
            let hier: Vec<&Value> = pkg
                .code_systems
                .iter()
                .filter(|c| c.get("has_hierarchy").and_then(Value::as_bool) == Some(true))
                .collect();
            let cs_info = if !hier.is_empty() {
                *pick(rng, &hier)
            } else {
                pick(rng, &pkg.code_systems)
            };
            let codes = pkg_cs_codes(cs_info);
            if let (Some(cs_url), Some((code0, _))) = (val_str(cs_info, "url"), rng.choose(&codes))
            {
                let flt = match rng.gen_range(6) {
                    0 => json!({"property": "concept", "op": "child-of", "value": code0}),
                    1 => json!({"property": "concept", "op": "descendent-leaf", "value": code0}),
                    2 => json!({"property": "concept", "op": "descendent-of", "value": code0}),
                    3 => {
                        json!({"property": "child", "op": "exists", "value": *pick(rng, &["true", "false"])})
                    }
                    4 => {
                        json!({"property": "notSelectable", "op": "=", "value": *pick(rng, &["true", "false"])})
                    }
                    _ => {
                        json!({"property": "status", "op": "=", "value": *pick(rng, &["active", "retired", "deprecated"])})
                    }
                };
                let vs = json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:fuzz:vs:pkgflt:{rel}:{idx}"),
                    "status": "active",
                    "compose": {"include": [{"system": cs_url, "filter": [flt]}]},
                });
                let mut ps = vec![p_res("valueSet", vs)];
                ps.extend(random_expand_params(rng, true, None, lang_slice));
                out.push(FuzzCase::post(
                    cid,
                    "expand_inline_cs",
                    "pkg-cs-filter",
                    rel,
                    "/ValueSet/$expand",
                    params(ps),
                ));
                continue;
            }
        }

        let (cs, meta) = synth_inline_cs(rng, &format!("exp-{rel}-{idx}"));
        let cs_url = cs
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("urn:fuzz:cs")
            .to_string();
        let cs_ver = cs
            .get("version")
            .and_then(Value::as_str)
            .map(str::to_string);
        let mut tx_res = vec![p_res("tx-resource", cs.clone())];
        let supp = if !meta.is_empty() && rng.gen_bool(35, 100) {
            let s = synth_supplement(rng, &cs, &meta, &format!("exp-{rel}-{idx}"));
            tx_res.push(p_res("tx-resource", s.clone()));
            Some(s)
        } else {
            None
        };

        let n_inc = gen_inclusive(rng, 1, 2);
        let mut include_clauses = Vec::with_capacity(n_inc);
        for _ in 0..n_inc {
            let mut inc = serde_json::Map::new();
            inc.insert("system".into(), json!(cs_url));
            if let Some(ref v) = cs_ver
                && rng.gen_bool(40, 100)
            {
                inc.insert("version".into(), json!(v));
            }
            let mode = *pick(
                rng,
                &[
                    "whole",
                    "explicit",
                    "filter_prop",
                    "filter_isa",
                    "filter_child_leaf",
                    "filter_child_exists",
                    "filter_status_flags",
                    "filter_regex",
                    "filter_exists",
                    "filter_in",
                    "multi_filter",
                ],
            );
            match mode {
                "explicit" if !meta.is_empty() => {
                    let k = meta.len().min(gen_inclusive(rng, 1, 4));
                    let picked = rng.sample(&meta, k);
                    let concepts: Vec<Value> = picked
                        .into_iter()
                        .map(|m| {
                            if rng.gen_bool(30, 100) {
                                json!({"code": m.code, "display": format!("Override {}", m.code)})
                            } else {
                                json!({"code": m.code})
                            }
                        })
                        .collect();
                    inc.insert("concept".into(), Value::Array(concepts));
                }
                "filter_prop" => {
                    let fk = match rng.gen_range(7) {
                        0 => {
                            json!({"property": "category", "op": "=", "value": *pick(rng, &["catA", "catB", "catC", "catZ"])})
                        }
                        1 => json!({"property": "category", "op": "in", "value": "catA,catB"}),
                        2 => json!({"property": "category", "op": "not-in", "value": "catA"}),
                        3 => {
                            json!({"property": "weight", "op": "=", "value": gen_inclusive(rng, 1, 5).to_string()})
                        }
                        4 => {
                            json!({"property": "flagged", "op": "=", "value": *pick(rng, &["true", "false"])})
                        }
                        5 => {
                            json!({"property": "note", "op": "regex", "value": "note-(alpha|beta|cardiac).*"})
                        }
                        _ => {
                            json!({"property": "inactive", "op": "=", "value": *pick(rng, &["true", "false"])})
                        }
                    };
                    inc.insert("filter".into(), json!([fk]));
                }
                "filter_isa" if !meta.is_empty() => {
                    let target = &pick(rng, &meta).code;
                    let op = *pick(rng, &["is-a", "descendent-of", "is-not-a", "generalizes"]);
                    inc.insert(
                        "filter".into(),
                        json!([{"property": "concept", "op": op, "value": target}]),
                    );
                }
                "filter_child_leaf" if !meta.is_empty() => {
                    let with_ch: Vec<_> = meta.iter().filter(|m| !m.children.is_empty()).collect();
                    let target = if !with_ch.is_empty() {
                        &pick(rng, &with_ch).code
                    } else {
                        &pick(rng, &meta).code
                    };
                    let op = *pick(rng, &["child-of", "descendent-leaf"]);
                    inc.insert(
                        "filter".into(),
                        json!([{"property": "concept", "op": op, "value": target}]),
                    );
                }
                "filter_child_exists" => {
                    inc.insert(
                        "filter".into(),
                        json!([{"property": "child", "op": "exists", "value": *pick(rng, &["true", "false"])}]),
                    );
                }
                "filter_status_flags" => {
                    let fk = match rng.gen_range(3) {
                        0 => {
                            json!({"property": "notSelectable", "op": "=", "value": *pick(rng, &["true", "false"])})
                        }
                        1 => {
                            json!({"property": "deprecated", "op": "=", "value": *pick(rng, &["true", "false"])})
                        }
                        _ => {
                            json!({"property": "status", "op": "=", "value": *pick(rng, &["active", "retired", "deprecated", "inactive"])})
                        }
                    };
                    inc.insert("filter".into(), json!([fk]));
                }
                "filter_regex" => {
                    let re = *pick(rng, &["C[12].*", ".*_C1", "^D[1-9]_.*", "DAG.*"]);
                    inc.insert(
                        "filter".into(),
                        json!([{"property": "code", "op": "regex", "value": re}]),
                    );
                }
                "filter_exists" => {
                    let p = *pick(
                        rng,
                        &[
                            "weight", "score", "note", "flagged", "inactive", "parent", "child",
                        ],
                    );
                    let v = *pick(rng, &["true", "false"]);
                    inc.insert(
                        "filter".into(),
                        json!([{"property": p, "op": "exists", "value": v}]),
                    );
                }
                "filter_in" if !meta.is_empty() => {
                    let k = meta.len().min(3);
                    let picked: Vec<&str> = rng
                        .sample(&meta, k)
                        .into_iter()
                        .map(|m| m.code.as_str())
                        .collect();
                    let op = *pick(rng, &["in", "not-in"]);
                    inc.insert(
                        "filter".into(),
                        json!([{"property": "code", "op": op, "value": picked.join(",")}]),
                    );
                }
                "multi_filter" if !meta.is_empty() => {
                    let f2 = match rng.gen_range(3) {
                        0 => {
                            json!({"property": "child", "op": "exists", "value": *pick(rng, &["true", "false"])})
                        }
                        1 => json!({"property": "notSelectable", "op": "=", "value": "false"}),
                        _ => json!({"property": "inactive", "op": "=", "value": "false"}),
                    };
                    inc.insert(
                        "filter".into(),
                        json!([
                            {"property": "category", "op": "in", "value": "catA,catB"},
                            f2,
                        ]),
                    );
                }
                _ => {}
            }
            include_clauses.push(Value::Object(inc));
        }

        let mut compose = serde_json::Map::new();
        compose.insert("include".into(), Value::Array(include_clauses));
        if rng.gen_bool(35, 100) {
            compose.insert("inactive".into(), json!(rng.gen_bool(1, 2)));
        }
        if !meta.is_empty() && rng.gen_bool(45, 100) {
            if rng.gen_bool(1, 2) {
                let k = meta.len().min(2);
                let ex_codes: Vec<Value> = rng
                    .sample(&meta, k)
                    .into_iter()
                    .map(|m| json!({"code": m.code}))
                    .collect();
                compose.insert(
                    "exclude".into(),
                    json!([{"system": cs_url, "concept": ex_codes}]),
                );
            } else {
                let exf = match rng.gen_range(3) {
                    0 => json!({"property": "category", "op": "=", "value": "catC"}),
                    1 => json!({"property": "notSelectable", "op": "=", "value": "true"}),
                    _ => json!({"property": "deprecated", "op": "=", "value": "true"}),
                };
                compose.insert(
                    "exclude".into(),
                    json!([{"system": cs_url, "filter": [exf]}]),
                );
            }
        }

        let mut vs = serde_json::Map::new();
        vs.insert("resourceType".into(), json!("ValueSet"));
        vs.insert("url".into(), json!(format!("urn:fuzz:vs:exp:{rel}:{idx}")));
        vs.insert("status".into(), json!("active"));
        vs.insert("compose".into(), Value::Object(compose));

        if let Some(ref s) = supp
            && rng.gen_bool(60, 100)
            && let Some(surl) = val_str(s, "url")
        {
            vs.insert(
                "extension".into(),
                json!([{"url": EXT_VS_SUPP, "valueCanonical": surl}]),
            );
        }

        let mut ps = vec![p_res("valueSet", Value::Object(vs))];
        ps.extend(tx_res);
        ps.extend(random_expand_params(
            rng,
            true,
            Some(&["alpha", "beta", "deutsch", "francais", "cardiac"]),
            lang_slice,
        ));
        if let Some(ref s) = supp
            && rng.gen_bool(50, 100)
            && let Some(surl) = val_str(s, "url")
        {
            ps.push(p_canon("useSupplement", surl));
        }

        out.push(FuzzCase::post(
            cid,
            "expand_inline_cs",
            "inline-cs-expand",
            rel,
            "/ValueSet/$expand",
            params(ps),
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// 2. expand_inline_compose
// ---------------------------------------------------------------------------

pub fn gen_expand_inline_compose(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let n = 40 * scale;
    let eds = all_editions(corpus);
    let langs = corpus_languages(corpus);
    let lang_slice = (!langs.is_empty()).then_some(langs.as_slice());
    let mut out = Vec::with_capacity(n);

    for idx in 0..n {
        let cid = format!("expand_compose-{rel}-{:05}", idx + 1);
        let (mut synth_cs, synth_meta) = synth_inline_cs(rng, &format!("comp-{rel}-{idx}"));
        if let Some(obj) = synth_cs.as_object_mut() {
            obj.insert("content".into(), json!("complete"));
        }
        let synth_url = synth_cs
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("urn:fuzz:cs")
            .to_string();

        let mut tx_res: Vec<Value> = Vec::new();
        let mut contained: Vec<Value> = Vec::new();
        if !synth_meta.is_empty() {
            tx_res.push(p_res("tx-resource", synth_cs));
        }
        let mut node_counter = 0usize;

        #[allow(clippy::too_many_arguments)]
        fn build_nested_vs(
            rng: &mut Rng,
            eds: &[&EditionSample],
            synth_url: &str,
            synth_meta: &[super::ConceptMeta],
            rel: &str,
            idx: usize,
            depth: usize,
            max_depth: usize,
            node_counter: &mut usize,
            tx_res: &mut Vec<Value>,
            contained: &mut Vec<Value>,
        ) -> String {
            *node_counter += 1;
            let my_id = *node_counter;
            let use_contained = depth == 1 && rng.gen_bool(30, 100);
            let vs_id = format!("c-vs-{rel}-{idx}-{my_id}");

            let mut incs = Vec::new();
            let mut excs = Vec::new();
            let n_inc = gen_inclusive(rng, 1, 2);
            for _ in 0..n_inc {
                if depth < max_depth && rng.gen_bool(50, 100) {
                    let child_a = build_nested_vs(
                        rng,
                        eds,
                        synth_url,
                        synth_meta,
                        rel,
                        idx,
                        depth + 1,
                        max_depth,
                        node_counter,
                        tx_res,
                        contained,
                    );
                    if rng.gen_bool(45, 100) {
                        let child_b = build_nested_vs(
                            rng,
                            eds,
                            synth_url,
                            synth_meta,
                            rel,
                            idx,
                            depth + 1,
                            max_depth,
                            node_counter,
                            tx_res,
                            contained,
                        );
                        incs.push(json!({"valueSet": [child_a, child_b]}));
                    } else if !synth_meta.is_empty() && rng.gen_bool(50, 100) {
                        if rng.gen_bool(50, 100) {
                            incs.push(json!({
                                "system": synth_url,
                                "valueSet": [child_a],
                                "filter": [{"property": "category", "op": "in", "value": "catA,catB"}],
                            }));
                        } else {
                            let k = synth_meta.len().min(3);
                            let picked: Vec<Value> = rng
                                .sample(synth_meta, k)
                                .into_iter()
                                .map(|m| json!({"code": m.code}))
                                .collect();
                            incs.push(json!({
                                "system": synth_url,
                                "valueSet": [child_a],
                                "concept": picked,
                            }));
                        }
                    } else {
                        incs.push(json!({"valueSet": [child_a]}));
                    }
                } else {
                    let leaf_kind = *pick(
                        rng,
                        &[
                            "synth_multi_filter",
                            "synth_explicit",
                            "ed_explicit",
                            "ed_filter",
                            "core_explicit",
                            "finite",
                            "languages_vs",
                        ],
                    );
                    match leaf_kind {
                        "synth_multi_filter" if !synth_meta.is_empty() => {
                            let f2 = match rng.gen_range(3) {
                                0 => {
                                    json!({"property": "child", "op": "exists", "value": *pick(rng, &["true", "false"])})
                                }
                                1 => {
                                    json!({"property": "notSelectable", "op": "=", "value": "false"})
                                }
                                _ => json!({"property": "status", "op": "=", "value": "active"}),
                            };
                            incs.push(json!({
                                "system": synth_url,
                                "filter": [
                                    {"property": "category", "op": "in", "value": *pick(rng, &["catA,catB", "catB,catC"])},
                                    f2,
                                ],
                            }));
                        }
                        "synth_explicit" if !synth_meta.is_empty() => {
                            let k = synth_meta.len().min(gen_inclusive(rng, 2, 5));
                            let picked: Vec<Value> = rng
                                .sample(synth_meta, k)
                                .into_iter()
                                .map(|m| json!({"code": m.code}))
                                .collect();
                            incs.push(json!({"system": synth_url, "concept": picked}));
                        }
                        "ed_explicit" if !eds.is_empty() => {
                            let ed = *pick(rng, eds);
                            let mut pool: Vec<&str> = ed
                                .active_codes
                                .iter()
                                .chain(ed.inactive_codes.iter())
                                .map(|(c, _)| c.as_str())
                                .collect();
                            if pool.is_empty() {
                                pool.push("male");
                            }
                            let k = pool.len().min(gen_inclusive(rng, 1, 5));
                            let concepts: Vec<Value> = rng
                                .sample(&pool, k)
                                .into_iter()
                                .map(|c| json!({"code": c}))
                                .collect();
                            let mut inc = serde_json::Map::new();
                            inc.insert("system".into(), json!(ed.system));
                            if let Some(ref v) = ed.version
                                && rng.gen_bool(40, 100)
                            {
                                inc.insert("version".into(), json!(v));
                            }
                            inc.insert("concept".into(), Value::Array(concepts));
                            incs.push(Value::Object(inc));
                        }
                        "ed_filter" if !eds.is_empty() => {
                            let ed = *pick(rng, eds);
                            if !ed.parent_child.is_empty() {
                                let parent = &pick(rng, &ed.parent_child).1;
                                let mut inc = serde_json::Map::new();
                                inc.insert("system".into(), json!(ed.system));
                                if let Some(ref v) = ed.version
                                    && rng.gen_bool(50, 100)
                                {
                                    inc.insert("version".into(), json!(v));
                                }
                                inc.insert(
                                    "filter".into(),
                                    json!([{"property": "concept", "op": "is-a", "value": parent}]),
                                );
                                incs.push(Value::Object(inc));
                            } else {
                                let k = ed.active_codes.len().min(3);
                                let concepts: Vec<Value> = rng
                                    .sample(&ed.active_codes, k)
                                    .into_iter()
                                    .map(|(c, _)| json!({"code": c}))
                                    .collect();
                                incs.push(json!({"system": ed.system, "concept": concepts}));
                            }
                        }
                        "languages_vs" => {
                            incs.push(json!({"valueSet": [LANGUAGES_VS]}));
                        }
                        "finite" => {
                            let (sys_u, codes): (&str, &[&str]) = match rng.gen_range(4) {
                                0 => (ISO4217, &["USD", "EUR", "JPY", "BHD", "CLF", "ADP"]),
                                1 => (USPS, &["CA", "NY", "TX", "MA", "UM", "PR"]),
                                2 => (M49, &["001", "840", "002", "150"]),
                                _ => (ISO3166, &["US", "GB", "DE", "FR", "AQ"]),
                            };
                            let k = codes.len().min(3);
                            let concepts: Vec<Value> = rng
                                .sample(codes, k)
                                .into_iter()
                                .map(|c| json!({"code": c}))
                                .collect();
                            incs.push(json!({"system": sys_u, "concept": concepts}));
                        }
                        _ => {
                            const G: &[&str] = &["male", "female", "other", "unknown"];
                            let k = gen_inclusive(rng, 1, 4);
                            let concepts: Vec<Value> = rng
                                .sample(G, k)
                                .into_iter()
                                .map(|c| json!({"code": c}))
                                .collect();
                            incs.push(json!({"system": ADMIN_GENDER, "concept": concepts}));
                        }
                    }
                }
            }

            if rng.gen_bool(40, 100) {
                if depth < max_depth && rng.gen_bool(50, 100) {
                    let exc_vs = build_nested_vs(
                        rng,
                        eds,
                        synth_url,
                        synth_meta,
                        rel,
                        idx,
                        depth + 1,
                        max_depth,
                        node_counter,
                        tx_res,
                        contained,
                    );
                    excs.push(json!({"valueSet": [exc_vs]}));
                } else if !synth_meta.is_empty() && rng.gen_bool(50, 100) {
                    excs.push(json!({
                        "system": synth_url,
                        "concept": [{"code": pick(rng, synth_meta).code}],
                    }));
                } else {
                    excs.push(json!({
                        "system": ADMIN_GENDER,
                        "concept": [{"code": "unknown"}],
                    }));
                }
            }

            let mut sub_compose = serde_json::Map::new();
            sub_compose.insert("include".into(), Value::Array(incs));
            if !excs.is_empty() {
                sub_compose.insert("exclude".into(), Value::Array(excs));
            }
            let sub_url = format!("urn:fuzz:tree:{rel}:{idx}:{my_id}");
            let sub_vs = json!({
                "resourceType": "ValueSet",
                "id": vs_id,
                "url": sub_url,
                "status": "active",
                "compose": Value::Object(sub_compose),
            });
            if use_contained {
                contained.push(sub_vs);
                format!("#{vs_id}")
            } else {
                tx_res.push(p_res("tx-resource", sub_vs));
                sub_url
            }
        }

        let tree_depth = *pick(rng, &[2usize, 3, 4]);
        let mut root_includes = Vec::new();
        let mut root_excludes = Vec::new();
        let top_kind = *pick(
            rng,
            &[
                "recursive_tree",
                "concept_filter_vs_intersect",
                "contained_import",
                "languages_combo",
                "exclude_by_vs",
            ],
        );

        match top_kind {
            "recursive_tree" => {
                let u1 = build_nested_vs(
                    rng,
                    &eds,
                    &synth_url,
                    &synth_meta,
                    rel,
                    idx,
                    1,
                    tree_depth,
                    &mut node_counter,
                    &mut tx_res,
                    &mut contained,
                );
                root_includes.push(json!({"valueSet": [u1]}));
                if rng.gen_bool(50, 100) {
                    let u2 = build_nested_vs(
                        rng,
                        &eds,
                        &synth_url,
                        &synth_meta,
                        rel,
                        idx,
                        1,
                        tree_depth.min(2),
                        &mut node_counter,
                        &mut tx_res,
                        &mut contained,
                    );
                    root_includes.push(json!({"valueSet": [u2]}));
                }
            }
            "concept_filter_vs_intersect" if !synth_meta.is_empty() => {
                let inner_u = build_nested_vs(
                    rng,
                    &eds,
                    &synth_url,
                    &synth_meta,
                    rel,
                    idx,
                    1,
                    2,
                    &mut node_counter,
                    &mut tx_res,
                    &mut contained,
                );
                let k = synth_meta.len().min(4);
                let picked: Vec<Value> = rng
                    .sample(&synth_meta, k)
                    .into_iter()
                    .map(|m| json!({"code": m.code}))
                    .collect();
                root_includes.push(json!({
                    "system": synth_url,
                    "concept": picked,
                    "valueSet": [inner_u],
                }));
                root_includes.push(json!({
                    "system": synth_url,
                    "filter": [
                        {"property": "category", "op": "=", "value": "catA"},
                        {"property": "notSelectable", "op": "=", "value": "false"},
                    ],
                }));
            }
            "contained_import" => {
                let c_id = format!("contained-inner-{rel}-{idx}");
                contained.push(json!({
                    "resourceType": "ValueSet",
                    "id": c_id,
                    "url": format!("urn:fuzz:contained:{rel}:{idx}"),
                    "status": "active",
                    "compose": {"include": [{"system": ADMIN_GENDER, "concept": [{"code": "male"}, {"code": "female"}]}]},
                }));
                root_includes.push(json!({"valueSet": [format!("#{c_id}")]}));
                if !synth_meta.is_empty() {
                    root_includes.push(json!({
                        "system": synth_url,
                        "filter": [{"property": "category", "op": "=", "value": "catA"}],
                    }));
                }
            }
            "languages_combo" => {
                root_includes.push(json!({"valueSet": [LANGUAGES_VS]}));
                if rng.gen_bool(50, 100) {
                    root_excludes.push(json!({"system": BCP47, "concept": [{"code": "en"}]}));
                }
            }
            _ => {
                let u_in = build_nested_vs(
                    rng,
                    &eds,
                    &synth_url,
                    &synth_meta,
                    rel,
                    idx,
                    1,
                    2,
                    &mut node_counter,
                    &mut tx_res,
                    &mut contained,
                );
                let u_ex = build_nested_vs(
                    rng,
                    &eds,
                    &synth_url,
                    &synth_meta,
                    rel,
                    idx,
                    1,
                    2,
                    &mut node_counter,
                    &mut tx_res,
                    &mut contained,
                );
                root_includes.push(json!({"valueSet": [u_in]}));
                root_excludes.push(json!({"valueSet": [u_ex]}));
            }
        }

        let mut compose = serde_json::Map::new();
        compose.insert("include".into(), Value::Array(root_includes));
        if !root_excludes.is_empty() {
            compose.insert("exclude".into(), Value::Array(root_excludes));
        }
        if rng.gen_bool(30, 100) {
            compose.insert("inactive".into(), json!(rng.gen_bool(1, 2)));
        }

        let mut vs = serde_json::Map::new();
        vs.insert("resourceType".into(), json!("ValueSet"));
        vs.insert("url".into(), json!(format!("urn:fuzz:compose:{rel}:{idx}")));
        vs.insert("status".into(), json!("active"));
        vs.insert("compose".into(), Value::Object(compose));
        if !contained.is_empty() {
            vs.insert("contained".into(), Value::Array(contained));
        }

        let mut ps = vec![p_res("valueSet", Value::Object(vs))];
        ps.extend(tx_res);
        ps.extend(random_expand_params(rng, true, None, lang_slice));
        if !ps
            .iter()
            .any(|p| p.get("name").and_then(Value::as_str) == Some("count"))
        {
            ps.push(p_int("count", *pick(rng, &[5, 10, 15])));
        }
        out.push(FuzzCase::post(
            cid,
            "expand_inline_compose",
            top_kind,
            rel,
            "/ValueSet/$expand",
            params(ps),
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// 3. expand_snomed_ecl
// ---------------------------------------------------------------------------

pub fn gen_expand_snomed_ecl(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let n = 35 * scale;
    let mut out = Vec::with_capacity(n);

    for idx in 0..n {
        let Some(ed) = pick_edition(corpus, rng, SCT).filter(|e| !e.active_codes.is_empty()) else {
            out.push(one_grammar_finite_case(rng, rel, idx, "expand_snomed_ecl"));
            continue;
        };

        let cid = format!("ecl-{rel}-{:05}", idx + 1);
        let (kind, ecl) = if rng.gen_bool(12, 100) {
            let inv = *pick(
                rng,
                &[
                    "<<<12345",
                    "((<<404684003",
                    "<<404684003 AND",
                    "NOT_AN_ECL",
                    "<<99999999999999",
                    " : 363698007 = 123",
                    "<<404684003 {{ D moduleId = 900000000000207008 }}",
                    "",
                ],
            );
            ("invalid".to_string(), inv.to_string())
        } else {
            let max_depth = *pick(rng, &[1usize, 2, 3]);
            (
                format!("ast-d{max_depth}"),
                gen_ecl_expr(ed, rng, 0, max_depth),
            )
        };

        let via_implicit = rng.gen_bool(40, 100);
        let cnt = *pick(rng, &[0i64, 3, 5, 10]);
        if via_implicit {
            let mut q: Vec<(&str, String)> = vec![
                ("url", format!("{SCT}?fhir_vs=ecl/{ecl}")),
                ("count", cnt.to_string()),
            ];
            if let Some(ref v) = ed.version
                && rng.gen_bool(60, 100)
            {
                q.push(("system-version", format!("{SCT}|{v}")));
            }
            if rng.gen_bool(25, 100) {
                q.push(("offset", (*pick(rng, &[0, 1, 2])).to_string()));
            }
            if rng.gen_bool(20, 100) {
                q.push(("activeOnly", (*pick(rng, &["true", "false"])).to_string()));
            }
            if rng.gen_bool(20, 100) && !ed.words.is_empty() {
                q.push(("filter", pick(rng, &ed.words).clone()));
            }
            if rng.gen_bool(20, 100) {
                q.push(("displayLanguage", pick_lang_for(corpus, rng, Some(ed))));
            }
            if rng.gen_bool(20, 100) {
                q.push(("includeDesignations", "true".to_string()));
            }
            if rng.gen_bool(18, 100) {
                q.push(("property", "*".to_string()));
            }
            out.push(FuzzCase::get(
                cid,
                "expand_snomed_ecl",
                format!("implicit-{kind}"),
                rel,
                qs("/ValueSet/$expand", q),
            ));
        } else {
            let mut inc = serde_json::Map::new();
            inc.insert("system".into(), json!(SCT));
            if let Some(ref v) = ed.version
                && rng.gen_bool(60, 100)
            {
                inc.insert("version".into(), json!(v));
            }
            inc.insert(
                "filter".into(),
                json!([{"property": "constraint", "op": "=", "value": ecl}]),
            );
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("urn:fuzz:ecl:{rel}:{idx}"),
                "status": "active",
                "compose": {"include": [Value::Object(inc)]},
            });
            let mut ps = vec![p_res("valueSet", vs), p_int("count", cnt)];
            if rng.gen_bool(25, 100) {
                ps.push(p_int("offset", *pick(rng, &[0, 1, 2])));
            }
            if rng.gen_bool(25, 100) {
                ps.push(p_bool("activeOnly", rng.gen_bool(1, 2)));
            }
            if rng.gen_bool(25, 100) && !ed.words.is_empty() {
                ps.push(p_str("filter", pick(rng, &ed.words)));
            }
            if rng.gen_bool(25, 100) {
                ps.push(p_code(
                    "displayLanguage",
                    pick_lang_for(corpus, rng, Some(ed)),
                ));
            }
            if rng.gen_bool(20, 100) {
                ps.push(p_bool("includeDesignations", true));
            }
            if rng.gen_bool(20, 100) {
                ps.push(p_code("property", "*"));
            }
            out.push(FuzzCase::post(
                cid,
                "expand_snomed_ecl",
                format!("filter-{kind}"),
                rel,
                "/ValueSet/$expand",
                params(ps),
            ));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 4. expand_loinc_filters
// ---------------------------------------------------------------------------

pub fn gen_expand_loinc_filters(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let n = 35 * scale;
    let mut out = Vec::with_capacity(n + 2);

    // Explicit anti-mirage probe: LOINC 84087-6 with property=* on 2.82 & 2.83
    for (i, ver) in ["2.82", "2.83"].iter().enumerate() {
        let vs = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:fuzz:loinc:84087:{rel}:{i}"),
            "status": "active",
            "compose": {"include": [{"system": LOINC, "version": ver, "concept": [{"code": "84087-6"}]}]},
        });
        out.push(FuzzCase::post(
            format!("loinc-{rel}-fixed-{:02}", i + 1),
            "expand_loinc_filters",
            format!("explicit-84087-6-{ver}"),
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs),
                p_code("property", "*"),
                p_bool("includeDesignations", true),
            ]),
        ));
    }

    for idx in 0..n {
        let Some(ed) = pick_edition(corpus, rng, LOINC) else {
            out.push(one_grammar_finite_case(
                rng,
                rel,
                idx,
                "expand_loinc_filters",
            ));
            continue;
        };

        let cid = format!("loinc-{rel}-{:05}", idx + 1);
        let kind = *pick(
            rng,
            &[
                "prop_eq",
                "prop_in",
                "prop_regex",
                "prop_exists",
                "multi_filter",
                "answer_list",
                "answers_for",
                "copyright",
                "refset",
                "implicit_vs",
                "parent_ancestor",
                "part_answer_explicit",
                "invalid_filter",
            ],
        );
        let cnt = *pick(rng, &[0i64, 3, 5, 10]);
        let ver_pin: Option<String> = if rng.gen_bool(55, 100) {
            ed.version
                .clone()
                .or_else(|| Some((*pick(rng, &["2.82", "2.83"])).to_string()))
        } else {
            None
        };

        if kind == "answer_list" && !ed.answer_lists.is_empty() {
            let ll = pick(rng, &ed.answer_lists);
            let mut q = vec![
                ("url", format!("http://loinc.org/vs/{ll}")),
                ("count", cnt.to_string()),
            ];
            if let Some(ref v) = ver_pin {
                q.push(("system-version", format!("{LOINC}|{v}")));
            }
            if rng.gen_bool(35, 100) {
                q.push(("displayLanguage", pick_lang_for(corpus, rng, Some(ed))));
            }
            out.push(FuzzCase::get(
                cid,
                "expand_loinc_filters",
                "answer-list",
                rel,
                qs("/ValueSet/$expand", q),
            ));
            continue;
        }

        if kind == "implicit_vs" {
            let imp = *pick(rng, &["http://loinc.org/vs", "http://loinc.org?fhir_vs"]);
            let mut q = vec![("url", imp.to_string()), ("count", cnt.to_string())];
            if !ed.words.is_empty() {
                q.push(("filter", pick(rng, &ed.words).clone()));
            }
            if let Some(ref v) = ver_pin {
                q.push(("system-version", format!("{LOINC}|{v}")));
            }
            if rng.gen_bool(30, 100) {
                q.push(("displayLanguage", pick_lang_for(corpus, rng, Some(ed))));
            }
            out.push(FuzzCase::get(
                cid,
                "expand_loinc_filters",
                "implicit-vs",
                rel,
                qs("/ValueSet/$expand", q),
            ));
            continue;
        }

        if kind == "part_answer_explicit"
            && (!ed.loinc_parts.is_empty() || !ed.loinc_answers.is_empty())
        {
            let mut pool: Vec<&str> = ed
                .loinc_parts
                .iter()
                .take(10)
                .chain(ed.loinc_answers.iter().take(10))
                .map(String::as_str)
                .collect();
            pool.push("84087-6");
            let k = pool.len().min(gen_inclusive(rng, 2, 4));
            let concepts: Vec<Value> = rng
                .sample(&pool, k)
                .into_iter()
                .map(|c| json!({"code": c}))
                .collect();
            let mut inc = serde_json::Map::new();
            inc.insert("system".into(), json!(LOINC));
            if let Some(ref v) = ver_pin {
                inc.insert("version".into(), json!(v));
            }
            inc.insert("concept".into(), Value::Array(concepts));
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("urn:fuzz:loinc:pa:{rel}:{idx}"),
                "status": "active",
                "compose": {"include": [Value::Object(inc)]},
            });
            let mut ps = vec![p_res("valueSet", vs), p_int("count", cnt)];
            if rng.gen_bool(35, 100) {
                ps.push(p_code(
                    "displayLanguage",
                    pick_lang_for(corpus, rng, Some(ed)),
                ));
            }
            if rng.gen_bool(40, 100) {
                ps.push(p_code("property", "*"));
            }
            out.push(FuzzCase::post(
                cid,
                "expand_loinc_filters",
                kind,
                rel,
                "/ValueSet/$expand",
                params(ps),
            ));
            continue;
        }

        const LOINC_PROPS: &[&str] = &[
            "CLASS",
            "CLASSTYPE",
            "STATUS",
            "SCALE_TYP",
            "PROPERTY",
            "TIME_ASPCT",
            "SYSTEM",
            "ORDER_OBS",
            "COMPONENT",
        ];
        let mut avail: Vec<&str> = LOINC_PROPS
            .iter()
            .copied()
            .filter(|p| ed.literal_values.get(*p).is_some_and(|v| !v.is_empty()))
            .collect();
        if avail.is_empty() {
            avail = ed
                .literal_values
                .iter()
                .filter(|(_, v)| !v.is_empty())
                .map(|(k, _)| k.as_str())
                .collect();
        }

        let make_filter = |rng: &mut Rng| -> Value {
            match kind {
                "invalid_filter" => match rng.gen_range(3) {
                    0 => json!({"property": "NO_SUCH_LOINC_PROP", "op": "=", "value": "x"}),
                    1 => json!({"property": "STATUS", "op": "is-a", "value": "ACTIVE"}),
                    _ => json!({"property": "CLASS", "op": "generalizes", "value": "CHEM"}),
                },
                "copyright" => json!({
                    "property": "copyright",
                    "op": "=",
                    "value": *pick(rng, &["LOINC", "3rdParty"]),
                }),
                "answers_for" => {
                    let prop = *pick(rng, &["answers-for", "LIST", "answer-list"]);
                    let val = if prop == "answer-list" {
                        ed.loinc_answers
                            .first()
                            .map(String::as_str)
                            .unwrap_or("LA6576-8")
                            .to_string()
                    } else if !ed.answer_lists.is_empty() {
                        pick(rng, &ed.answer_lists).clone()
                    } else {
                        "LL360-9".to_string()
                    };
                    json!({"property": prop, "op": "=", "value": val})
                }
                "refset" => {
                    let rs = if !ed.loinc_refsets.is_empty() {
                        pick(rng, &ed.loinc_refsets).as_str()
                    } else {
                        "LG51018-6"
                    };
                    json!({"property": "refset", "op": "=", "value": rs})
                }
                "prop_exists" => {
                    let prop = *pick(rng, &["CLASS", "METHOD_TYP", "parent", "ancestor"]);
                    let v = *pick(rng, &["true", "false"]);
                    json!({"property": prop, "op": "exists", "value": v})
                }
                "parent_ancestor" if !ed.parent_child.is_empty() || !ed.loinc_parts.is_empty() => {
                    let parent = if !ed.loinc_parts.is_empty()
                        && (ed.parent_child.is_empty() || rng.gen_bool(50, 100))
                    {
                        pick(rng, &ed.loinc_parts).clone()
                    } else {
                        pick(rng, &ed.parent_child).1.clone()
                    };
                    let prop = *pick(rng, &["parent", "ancestor", "concept"]);
                    let op = *pick(rng, &["=", "is-a", "descendent-of"]);
                    json!({"property": prop, "op": op, "value": parent})
                }
                _ if !avail.is_empty() => {
                    let p = *pick(rng, &avail);
                    let vals = &ed.literal_values[p];
                    if kind == "prop_in" {
                        let k = vals.len().min(gen_inclusive(rng, 2, 3));
                        let chosen: Vec<&str> = rng
                            .sample(vals, k)
                            .into_iter()
                            .map(String::as_str)
                            .collect();
                        json!({"property": p, "op": "in", "value": chosen.join(",")})
                    } else if kind == "prop_regex" {
                        let v = pick(rng, vals);
                        let pref: String = v.chars().take(3).collect();
                        json!({"property": p, "op": "regex", "value": format!("^{pref}.*")})
                    } else {
                        json!({"property": p, "op": "=", "value": pick(rng, vals)})
                    }
                }
                _ => json!({"property": "STATUS", "op": "=", "value": "ACTIVE"}),
            }
        };

        let mut filters = vec![make_filter(rng)];
        if kind == "multi_filter" && avail.len() >= 2 {
            filters.push(make_filter(rng));
        }

        let mut inc = serde_json::Map::new();
        inc.insert("system".into(), json!(LOINC));
        if let Some(ref v) = ver_pin {
            inc.insert("version".into(), json!(v));
        }
        inc.insert("filter".into(), Value::Array(filters));

        let vs = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:fuzz:loinc:{rel}:{idx}"),
            "status": "active",
            "compose": {"include": [Value::Object(inc)]},
        });
        let mut ps = vec![p_res("valueSet", vs), p_int("count", cnt)];
        if rng.gen_bool(30, 100) && !ed.words.is_empty() {
            ps.push(p_str("filter", pick(rng, &ed.words)));
        }
        if rng.gen_bool(30, 100) {
            ps.push(p_code(
                "displayLanguage",
                pick_lang_for(corpus, rng, Some(ed)),
            ));
        }
        if rng.gen_bool(25, 100) {
            ps.push(p_bool("includeDesignations", true));
        }
        if rng.gen_bool(25, 100) {
            ps.push(p_code(
                "property",
                *pick(rng, &["STATUS", "CLASSTYPE", "SCALE_TYP", "*"]),
            ));
        }
        out.push(FuzzCase::post(
            cid,
            "expand_loinc_filters",
            kind,
            rel,
            "/ValueSet/$expand",
            params(ps),
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// 5. expand_rxnorm_filters
// ---------------------------------------------------------------------------

pub fn gen_expand_rxnorm_filters(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let n = 30 * scale;
    let mut out = Vec::with_capacity(n);

    for idx in 0..n {
        let Some(ed) = pick_edition(corpus, rng, RXNORM) else {
            out.push(one_grammar_finite_case(
                rng,
                rel,
                idx,
                "expand_rxnorm_filters",
            ));
            continue;
        };

        let cid = format!("rx-{rel}-{:05}", idx + 1);
        let kind = *pick(
            rng,
            &[
                "tty_eq",
                "tty_in",
                "sty",
                "rel_cui",
                "rel_aui",
                "rel_in",
                "concept",
                "multi",
                "exclude_tty",
                "text",
                "invalid",
            ],
        );
        let cnt = *pick(rng, &[0i64, 3, 5, 10]);
        let default_ttys: Vec<String> = ["IN", "SCD", "SBD", "BN", "DF", "BPCK", "GPCK"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let ttys = ed
            .literal_values
            .get("TTY")
            .filter(|v| !v.is_empty())
            .unwrap_or(&default_ttys);

        let mut filters = Vec::new();
        let mut excludes = Vec::new();
        match kind {
            "tty_eq" => {
                filters.push(json!({"property": "TTY", "op": "=", "value": pick(rng, ttys)}));
            }
            "tty_in" => {
                let k = ttys.len().min(2);
                let picked: Vec<&str> = rng
                    .sample(ttys, k)
                    .into_iter()
                    .map(String::as_str)
                    .collect();
                filters.push(json!({"property": "TTY", "op": "in", "value": picked.join(",")}));
            }
            "sty" if ed.literal_values.get("STY").is_some_and(|v| !v.is_empty()) => {
                let stys = &ed.literal_values["STY"];
                filters.push(json!({"property": "STY", "op": "=", "value": pick(rng, stys)}));
            }
            "rel_cui" if !ed.active_codes.is_empty() => {
                let c = &pick(rng, &ed.active_codes).0;
                let prop = *pick(
                    rng,
                    &[
                        "has_ingredient",
                        "has_tradename",
                        "consists_of",
                        "isa",
                        "tradename_of",
                    ],
                );
                let val = if rng.gen_bool(70, 100) {
                    format!("CUI:{c}")
                } else {
                    c.clone()
                };
                filters.push(json!({"property": prop, "op": "=", "value": val}));
            }
            "rel_aui" => {
                let aui = if !ed.rxnorm_auis.is_empty() && rng.gen_bool(75, 100) {
                    pick(rng, &ed.rxnorm_auis).0.as_str()
                } else {
                    "1485218"
                };
                filters.push(json!({
                    "property": "has_ingredient",
                    "op": "=",
                    "value": format!("AUI:{aui}"),
                }));
            }
            "rel_in" if !ed.active_codes.is_empty() => {
                let c1 = &pick(rng, &ed.active_codes).0;
                let c2 = &pick(rng, &ed.active_codes).0;
                filters.push(json!({
                    "property": "has_ingredient",
                    "op": "in",
                    "value": format!("CUI:{c1},CUI:{c2}"),
                }));
            }
            "concept" if !ed.active_codes.is_empty() => {
                let c = &pick(rng, &ed.active_codes).0;
                filters.push(json!({"property": "concept", "op": "in", "value": c}));
            }
            "multi" => {
                filters.push(json!({"property": "TTY", "op": "=", "value": pick(rng, ttys)}));
                if let Some(sabs) = ed.literal_values.get("SAB").filter(|v| !v.is_empty()) {
                    filters.push(json!({"property": "SAB", "op": "=", "value": pick(rng, sabs)}));
                }
            }
            "exclude_tty" => {
                let (t1, t2) = if ttys.len() >= 2 {
                    let s = rng.sample(ttys, 2);
                    (s[0].as_str(), s[1].as_str())
                } else {
                    (ttys[0].as_str(), ttys[0].as_str())
                };
                filters.push(json!({"property": "TTY", "op": "in", "value": format!("{t1},{t2}")}));
                excludes.push(json!({
                    "system": RXNORM,
                    "filter": [{"property": "TTY", "op": "=", "value": t2}],
                }));
            }
            "text" => {
                filters.push(json!({"property": "TTY", "op": "=", "value": pick(rng, ttys)}));
            }
            _ => {
                filters.push(json!({"property": "BOGUS_RX", "op": "=", "value": "123"}));
            }
        }

        let mut compose = serde_json::Map::new();
        compose.insert(
            "include".into(),
            json!([{"system": RXNORM, "filter": filters}]),
        );
        if !excludes.is_empty() {
            compose.insert("exclude".into(), Value::Array(excludes));
        }
        let vs = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:fuzz:rx:{rel}:{idx}"),
            "status": "active",
            "compose": Value::Object(compose),
        });
        let mut ps = vec![p_res("valueSet", vs), p_int("count", cnt)];
        if kind == "text" || rng.gen_bool(30, 100) {
            let mut wpool: Vec<&str> = ed.words.iter().map(String::as_str).collect();
            wpool.extend_from_slice(&["metformin", "aspirin", "oral", "tablet"]);
            ps.push(p_str("filter", *pick(rng, &wpool)));
        }
        if rng.gen_bool(25, 100) {
            ps.push(p_bool("activeOnly", rng.gen_bool(1, 2)));
        }
        if rng.gen_bool(20, 100) {
            ps.push(p_code(
                "property",
                *pick(rng, &["TTY", "STY", "status", "*"]),
            ));
        }
        out.push(FuzzCase::post(
            cid,
            "expand_rxnorm_filters",
            kind,
            rel,
            "/ValueSet/$expand",
            params(ps),
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// 6. expand_other_editions
// ---------------------------------------------------------------------------

pub fn gen_expand_other_editions(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let n = 35 * scale;
    let mut out = Vec::with_capacity(n);

    for idx in 0..n {
        let target_sys = *pick(
            rng,
            &[ICD11_MMS, ICD11_ICF, ICD11_FND, NDC, OMOP, UNII, CPT],
        );
        let Some(ed) = pick_edition(corpus, rng, target_sys).filter(|e| !e.active_codes.is_empty())
        else {
            out.push(one_grammar_finite_case(
                rng,
                rel,
                idx,
                "expand_other_editions",
            ));
            continue;
        };

        let cid = format!("ed-{rel}-{:05}", idx + 1);
        let cnt = *pick(rng, &[0i64, 3, 5, 10]);

        if target_sys == OMOP {
            let kind = *pick(
                rng,
                &["domain", "implicit", "explicit", "whole", "bad_filter"],
            );
            if kind == "implicit" {
                let dom = *pick(
                    rng,
                    &[
                        "Drug",
                        "Measurement",
                        "Condition",
                        "Procedure",
                        "NoSuchDomain",
                    ],
                );
                out.push(FuzzCase::get(
                    cid,
                    "expand_other_editions",
                    "omop-implicit",
                    rel,
                    qs(
                        "/ValueSet/$expand",
                        [
                            ("url", format!("{OMOP}/ValueSet/{dom}")),
                            ("count", cnt.to_string()),
                        ],
                    ),
                ));
                continue;
            }
            let inc = match kind {
                "domain" => json!({
                    "system": OMOP,
                    "filter": [{"property": "domain", "op": "=", "value": *pick(rng, &["Drug", "Condition", "Measurement", "Unknown"])}],
                }),
                "explicit" => {
                    let k = ed.active_codes.len().min(4);
                    let concepts: Vec<Value> = rng
                        .sample(&ed.active_codes, k)
                        .into_iter()
                        .map(|(c, _)| json!({"code": c}))
                        .collect();
                    json!({"system": OMOP, "concept": concepts})
                }
                "whole" => json!({"system": OMOP}),
                _ => json!({
                    "system": OMOP,
                    "filter": [{"property": "concept-class-id", "op": "=", "value": "Ingredient"}],
                }),
            };
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("urn:fuzz:omop:{rel}:{idx}"),
                "status": "active",
                "compose": {"include": [inc]},
            });
            let mut ps = vec![p_res("valueSet", vs), p_int("count", cnt)];
            if rng.gen_bool(30, 100) && !ed.words.is_empty() {
                ps.push(p_str("filter", pick(rng, &ed.words)));
            }
            if rng.gen_bool(30, 100) {
                ps.push(p_code(
                    "property",
                    *pick(
                        rng,
                        &["domain-id", "concept-class-id", "vocabulary-id", "*"],
                    ),
                ));
            }
            out.push(FuzzCase::post(
                cid,
                "expand_other_editions",
                format!("omop-{kind}"),
                rel,
                "/ValueSet/$expand",
                params(ps),
            ));
            continue;
        }

        if target_sys == NDC && rng.gen_bool(55, 100) {
            let (sub, inc) = match rng.gen_range(5) {
                0 => (
                    "ndc-kind",
                    json!({"system": NDC, "filter": [{"property": "kind", "op": "=", "value": *pick(rng, &["product", "package"])}]}),
                ),
                1 => (
                    "ndc-category",
                    json!({"system": NDC, "filter": [{"property": "category", "op": "=", "value": *pick(rng, &["NDA", "ANDA", "OTC"])}]}),
                ),
                2 => (
                    "ndc-code-type",
                    json!({"system": NDC, "filter": [{"property": "code-type", "op": "=", "value": *pick(rng, &["11-digit", "10-digit", "product"])}]}),
                ),
                3 => (
                    "ndc-inactive",
                    json!({"system": NDC, "filter": [{"property": "inactive", "op": "=", "value": *pick(rng, &["true", "false"])}]}),
                ),
                _ => (
                    "ndc-11digit-alias",
                    json!({"system": NDC, "concept": [{"code": "00069315083"}, {"code": "0069-3150-83"}]}),
                ),
            };
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("urn:fuzz:ndc:{rel}:{idx}"),
                "status": "active",
                "compose": {"include": [inc]},
            });
            out.push(FuzzCase::post(
                cid,
                "expand_other_editions",
                sub,
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", vs),
                    p_int("count", cnt),
                    p_code("property", "*"),
                ]),
            ));
            continue;
        }

        if target_sys == CPT && rng.gen_bool(50, 100) {
            let (sub, flt) = match rng.gen_range(3) {
                0 => (
                    "cpt-modifier",
                    json!({"property": "modifier", "op": "=", "value": *pick(rng, &["true", "false"])}),
                ),
                1 => (
                    "cpt-modified",
                    json!({"property": "modified", "op": "=", "value": *pick(rng, &["true", "false"])}),
                ),
                _ => (
                    "cpt-kind",
                    json!({"property": "kind", "op": "=", "value": *pick(rng, &["code", "cat-2", "metadata"])}),
                ),
            };
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("urn:fuzz:cpt:{rel}:{idx}"),
                "status": "active",
                "compose": {"include": [{"system": CPT, "filter": [flt]}]},
            });
            out.push(FuzzCase::post(
                cid,
                "expand_other_editions",
                sub,
                rel,
                "/ValueSet/$expand",
                params(vec![p_res("valueSet", vs), p_int("count", cnt)]),
            ));
            continue;
        }

        let is_icd11 = matches!(target_sys, ICD11_MMS | ICD11_ICF | ICD11_FND);
        let kind = *pick(
            rng,
            &[
                "explicit",
                "whole_text",
                "isa",
                "icd11_prop",
                "regex",
                "invalid_filter",
            ],
        );
        let inc = if kind == "icd11_prop" && is_icd11 {
            match rng.gen_range(3) {
                0 if !ed.parent_child.is_empty() => {
                    let par = &pick(rng, &ed.parent_child).1;
                    json!({"system": target_sys, "filter": [{"property": "parent", "op": "=", "value": par}]})
                }
                1 => {
                    json!({"system": target_sys, "filter": [{"property": "classKind", "op": "=", "value": *pick(rng, &["category", "block", "chapter"])}]})
                }
                _ => {
                    json!({"system": target_sys, "filter": [{"property": "notSelectable", "op": "=", "value": *pick(rng, &["true", "false"])}]})
                }
            }
        } else if kind == "isa" && (!ed.parent_child.is_empty() || !ed.multi_hop_pairs.is_empty()) {
            let parent = if !ed.multi_hop_pairs.is_empty()
                && (ed.parent_child.is_empty() || rng.gen_bool(40, 100))
            {
                pick(rng, &ed.multi_hop_pairs).0.as_str()
            } else {
                pick(rng, &ed.parent_child).1.as_str()
            };
            let op = *pick(rng, &["is-a", "descendent-of", "child-of"]);
            json!({"system": target_sys, "filter": [{"property": "concept", "op": op, "value": parent}]})
        } else if kind == "regex" {
            let pref: String = ed.active_codes[0].0.chars().take(2).collect();
            json!({"system": target_sys, "filter": [{"property": "code", "op": "regex", "value": format!("^{pref}.*")}]})
        } else if kind == "invalid_filter" {
            json!({"system": target_sys, "filter": [{"property": "bogus-prop", "op": "=", "value": "x"}]})
        } else if kind == "whole_text" {
            json!({"system": target_sys})
        } else {
            let k = ed.active_codes.len().min(gen_inclusive(rng, 1, 5));
            let concepts: Vec<Value> = rng
                .sample(&ed.active_codes, k)
                .into_iter()
                .map(|(c, _)| json!({"code": c}))
                .collect();
            json!({"system": target_sys, "concept": concepts})
        };

        let vs = json!({
            "resourceType": "ValueSet",
            "url": format!("urn:fuzz:ed:{rel}:{idx}"),
            "status": "active",
            "compose": {"include": [inc]},
        });
        let mut ps = vec![p_res("valueSet", vs), p_int("count", cnt)];
        if kind == "whole_text" && !ed.words.is_empty() {
            ps.push(p_str("filter", pick(rng, &ed.words)));
        }
        if rng.gen_bool(25, 100) {
            ps.push(p_bool("activeOnly", rng.gen_bool(1, 2)));
        }
        if rng.gen_bool(25, 100) {
            ps.push(p_code(
                "displayLanguage",
                pick_lang_for(corpus, rng, Some(ed)),
            ));
        }
        if is_icd11 && rng.gen_bool(40, 100) {
            ps.push(p_code("property", "*"));
        }
        out.push(FuzzCase::post(
            cid,
            "expand_other_editions",
            format!("{}-{kind}", ed.name),
            rel,
            "/ValueSet/$expand",
            params(ps),
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// 7. expand_grammar_finite
// ---------------------------------------------------------------------------

fn one_grammar_finite_case(rng: &mut Rng, rel: &str, idx: usize, family: &str) -> FuzzCase {
    let cid = format!("gf-{family}-{rel}-{:05}", idx + 1);
    let prov = *pick(
        rng,
        &[
            "ucum", "bcp47", "mime", "iso3166", "iso4217", "m49", "usps", "uri", "hgvs",
        ],
    );
    let cnt = *pick(rng, &[0i64, 3, 5, 10]);

    match prov {
        "ucum" => {
            let sub = *pick(rng, &["common_vs", "explicit", "canonical_filter", "whole"]);
            if sub == "common_vs" {
                let mut q = vec![
                    (
                        "url",
                        "http://hl7.org/fhir/ValueSet/ucum-common".to_string(),
                    ),
                    ("count", cnt.to_string()),
                ];
                if rng.gen_bool(40, 100) {
                    q.push((
                        "filter",
                        (*pick(rng, &["gram", "meter", "mg", "second", "liter"])).to_string(),
                    ));
                }
                if rng.gen_bool(30, 100) {
                    q.push(("offset", (*pick(rng, &[0, 2, 10])).to_string()));
                }
                if rng.gen_bool(30, 100) {
                    q.push(("includeDesignations", "true".to_string()));
                }
                return FuzzCase::get(cid, family, "ucum-common", rel, qs("/ValueSet/$expand", q));
            }
            let inc = match sub {
                "canonical_filter" => json!({
                    "system": UCUM,
                    "filter": [{"property": "canonical", "op": "=", "value": *pick(rng, &["g", "m", "s", "g/L", "invalid_unit"])}],
                }),
                "whole" => json!({"system": UCUM}),
                _ => {
                    const CODES: &[&str] = &[
                        "mg",
                        "kg",
                        "mL",
                        "mm[Hg]",
                        "mg/dL",
                        "10*3/uL",
                        "{cells}/uL",
                        "m/s2",
                        "NOT_UCUM",
                    ];
                    let k = gen_inclusive(rng, 2, 4);
                    let cs: Vec<Value> = rng
                        .sample(CODES, k)
                        .into_iter()
                        .map(|c| json!({"code": c}))
                        .collect();
                    json!({"system": UCUM, "concept": cs})
                }
            };
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("urn:fuzz:ucum:{rel}:{idx}"),
                "status": "active",
                "compose": {"include": [inc]},
            });
            let mut ps = vec![p_res("valueSet", vs), p_int("count", cnt)];
            if rng.gen_bool(30, 100) {
                ps.push(p_bool("includeDesignations", true));
            }
            FuzzCase::post(
                cid,
                family,
                format!("ucum-{sub}"),
                rel,
                "/ValueSet/$expand",
                params(ps),
            )
        }
        "bcp47" => {
            let sub = *pick(rng, &["explicit", "filter_ext", "whole"]);
            let inc = match sub {
                "filter_ext" => json!({
                    "system": BCP47,
                    "filter": [{
                        "property": *pick(rng, &["ext-lang", "script", "region", "variant", "extension", "private-use"]),
                        "op": "exists",
                        "value": *pick(rng, &["true", "false"]),
                    }],
                }),
                "whole" => json!({"system": BCP47}),
                _ => {
                    const TAGS: &[&str] = &[
                        "en",
                        "en-US",
                        "fr-CA",
                        "zh-Hant-TW",
                        "de-DE",
                        "es-419",
                        "x-custom",
                        "en-x-custom",
                        "zz-INVALID-999",
                    ];
                    let k = gen_inclusive(rng, 2, 4);
                    let cs: Vec<Value> = rng
                        .sample(TAGS, k)
                        .into_iter()
                        .map(|c| json!({"code": c}))
                        .collect();
                    json!({"system": BCP47, "concept": cs})
                }
            };
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("urn:fuzz:bcp47:{rel}:{idx}"),
                "status": "active",
                "compose": {"include": [inc]},
            });
            FuzzCase::post(
                cid,
                family,
                format!("bcp47-{sub}"),
                rel,
                "/ValueSet/$expand",
                params(vec![p_res("valueSet", vs), p_int("count", cnt)]),
            )
        }
        "mime" => {
            let sub = *pick(rng, &["base", "type", "explicit", "whole", "subsumes"]);
            if sub == "subsumes" {
                let (a, b) = *pick(
                    rng,
                    &[
                        (
                            "text/plain",
                            "text/plain; charset=\"utf-8\"; note=\"hi \\\"there\\\"\"",
                        ),
                        ("text/plain", "text/plain; charset=US-ASCII"),
                        (
                            "application/fhir+json",
                            "application/fhir+json; fhirVersion=4.0",
                        ),
                        ("text/plain", "application/json"),
                    ],
                );
                return FuzzCase::get(
                    cid,
                    family,
                    "mime-subsumes",
                    rel,
                    qs(
                        "/CodeSystem/$subsumes",
                        [("system", MIME), ("codeA", a), ("codeB", b)],
                    ),
                );
            }
            let inc = match sub {
                "base" => json!({
                    "system": MIME,
                    "filter": [{"property": "base", "op": "=", "value": *pick(rng, &["text", "application", "image", "bogus"])}],
                }),
                "type" => json!({
                    "system": MIME,
                    "filter": [{"property": "type", "op": "=", "value": *pick(rng, &["json", "xml", "plain"])}],
                }),
                "whole" => json!({"system": MIME}),
                _ => {
                    const CODES: &[&str] = &[
                        "application/json",
                        "text/plain",
                        "text/plain;charset=UTF-8",
                        "text/plain; charset=\"utf-8\"; note=\"hello \\\"world\\\"\"",
                        "application/fhir+json",
                        "bad/mime;x",
                    ];
                    let cs: Vec<Value> = rng
                        .sample(CODES, 3)
                        .into_iter()
                        .map(|c| json!({"code": c}))
                        .collect();
                    json!({"system": MIME, "concept": cs})
                }
            };
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("urn:fuzz:mime:{rel}:{idx}"),
                "status": "active",
                "compose": {"include": [inc]},
            });
            FuzzCase::post(
                cid,
                family,
                format!("mime-{sub}"),
                rel,
                "/ValueSet/$expand",
                params(vec![p_res("valueSet", vs), p_int("count", cnt)]),
            )
        }
        "iso3166" => {
            let sub = *pick(rng, &["whole", "regex", "explicit"]);
            let inc = match sub {
                "regex" => json!({
                    "system": ISO3166,
                    "filter": [{"property": "code", "op": "regex", "value": *pick(rng, &["[A-Z]{2}", "[A-Z]{3}", "[0-9]{3}", "U.*"])}],
                }),
                "explicit" => {
                    const C: &[&str] = &["US", "USA", "840", "GB", "DE", "FR", "XX", "YU"];
                    let cs: Vec<Value> = rng
                        .sample(C, 3)
                        .into_iter()
                        .map(|c| json!({"code": c}))
                        .collect();
                    json!({"system": ISO3166, "concept": cs})
                }
                _ => json!({"system": ISO3166}),
            };
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("urn:fuzz:iso3166:{rel}:{idx}"),
                "status": "active",
                "compose": {"include": [inc]},
            });
            let mut ps = vec![p_res("valueSet", vs), p_int("count", cnt)];
            if rng.gen_bool(35, 100) {
                ps.push(p_bool("activeOnly", rng.gen_bool(1, 2)));
            }
            if rng.gen_bool(30, 100) {
                ps.push(p_code("displayLanguage", *pick(rng, &["en", "fr", "de"])));
            }
            FuzzCase::post(
                cid,
                family,
                format!("iso3166-{sub}"),
                rel,
                "/ValueSet/$expand",
                params(ps),
            )
        }
        "iso4217" => {
            let sub = *pick(rng, &["whole", "decimals", "explicit"]);
            let inc = match sub {
                "decimals" => json!({
                    "system": ISO4217,
                    "filter": [{"property": "decimals", "op": *pick(rng, &["=", "equals", "in"]), "value": *pick(rng, &["0", "2", "3", "-1", "x"])}],
                }),
                "explicit" => {
                    const C: &[&str] = &["USD", "EUR", "JPY", "BHD", "CLF", "XAU", "ADP"];
                    let cs: Vec<Value> = rng
                        .sample(C, 3)
                        .into_iter()
                        .map(|c| json!({"code": c}))
                        .collect();
                    json!({"system": ISO4217, "concept": cs})
                }
                _ => json!({"system": ISO4217}),
            };
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("urn:fuzz:iso4217:{rel}:{idx}"),
                "status": "active",
                "compose": {"include": [inc]},
            });
            let mut ps = vec![p_res("valueSet", vs), p_int("count", cnt)];
            if rng.gen_bool(35, 100) {
                ps.push(p_bool("activeOnly", rng.gen_bool(1, 2)));
            }
            if rng.gen_bool(30, 100) {
                ps.push(p_code("property", *pick(rng, &["decimals", "symbol", "*"])));
            }
            FuzzCase::post(
                cid,
                family,
                format!("iso4217-{sub}"),
                rel,
                "/ValueSet/$expand",
                params(ps),
            )
        }
        "m49" => {
            let sub = *pick(rng, &["whole", "class", "type"]);
            let inc = if sub == "whole" {
                json!({"system": M49})
            } else {
                json!({
                    "system": M49,
                    "filter": [{"property": sub, "op": "=", "value": *pick(rng, &["region", "country", "subregion", "bogus"])}],
                })
            };
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("urn:fuzz:m49:{rel}:{idx}"),
                "status": "active",
                "compose": {"include": [inc]},
            });
            FuzzCase::post(
                cid,
                family,
                format!("m49-{sub}"),
                rel,
                "/ValueSet/$expand",
                params(vec![p_res("valueSet", vs), p_int("count", cnt)]),
            )
        }
        "usps" => {
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("urn:fuzz:usps:{rel}:{idx}"),
                "status": "active",
                "compose": {"include": [{"system": USPS}]},
            });
            let mut ps = vec![p_res("valueSet", vs), p_int("count", cnt)];
            if rng.gen_bool(40, 100) {
                ps.push(p_str(
                    "filter",
                    *pick(rng, &["new", "cal", "virginia", "zz"]),
                ));
            }
            FuzzCase::post(cid, family, "usps", rel, "/ValueSet/$expand", params(ps))
        }
        "hgvs" => {
            let hcode = *pick(
                rng,
                &[
                    "NC_000023.10:g.33038255C>A",
                    "NM_004006.2:c.4375C>T",
                    "NP_003997.1:p.Arg1459Ter",
                    "NOT_VALID_HGVS",
                ],
            );
            FuzzCase::get(
                cid,
                family,
                "hgvs-vc",
                rel,
                qs(
                    "/CodeSystem/$validate-code",
                    [("url", HGVS), ("code", hcode)],
                ),
            )
        }
        _ => {
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("urn:fuzz:uri:{rel}:{idx}"),
                "status": "active",
                "compose": {"include": [{"system": URI_SYS, "concept": [{"code": "http://example.org"}, {"code": "urn:oid:1.2.3.4"}]}]},
            });
            FuzzCase::post(
                cid,
                family,
                "uri",
                rel,
                "/ValueSet/$expand",
                params(vec![p_res("valueSet", vs), p_int("count", cnt)]),
            )
        }
    }
}

pub fn gen_expand_grammar_finite(
    _corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let n = 35 * scale;
    (0..n)
        .map(|idx| one_grammar_finite_case(rng, rel, idx, "expand_grammar_finite"))
        .collect()
}

// ---------------------------------------------------------------------------
// 8. expand_stored_packages
// ---------------------------------------------------------------------------

pub fn gen_expand_stored_packages(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let n = 30 * scale;
    let langs = corpus_languages(corpus);
    let lang_slice = (!langs.is_empty()).then_some(langs.as_slice());
    let mut out = Vec::with_capacity(n);

    for idx in 0..n {
        let cid = format!("pkg-{rel}-{:05}", idx + 1);
        let pkg = corpus.packages.get(rel);
        if rng.gen_bool(35, 100) || pkg.is_none_or(|p| p.value_sets.is_empty()) {
            let nested = rng.gen_bool(45, 100);
            let mut other_item = json!({
                "system": ADMIN_GENDER,
                "code": "other",
                "display": "Other",
                "abstract": true,
            });
            if nested && let Some(obj) = other_item.as_object_mut() {
                obj.insert(
                    "contains".into(),
                    json!([{"system": ADMIN_GENDER, "code": "unknown", "display": "Unknown"}]),
                );
            }
            let mut vs = json!({
                "resourceType": "ValueSet",
                "url": format!("urn:fuzz:stored:{rel}:{idx}"),
                "status": "active",
                "expansion": {
                    "timestamp": "2026-01-01T00:00:00Z",
                    "total": if nested { 4 } else { 3 },
                    "contains": [
                        {"system": ADMIN_GENDER, "code": "male", "display": "Male"},
                        {"system": ADMIN_GENDER, "code": "female", "display": "Female", "inactive": true},
                        other_item,
                    ],
                },
            });
            if rng.gen_bool(30, 100)
                && let Some(obj) = vs.as_object_mut()
            {
                obj.insert(
                    "compose".into(),
                    json!({"include": [{"system": ADMIN_GENDER}]}),
                );
            }
            let mut ps = vec![p_res("valueSet", vs)];
            ps.extend(random_expand_params(
                rng,
                true,
                Some(&["male", "female", "other"]),
                lang_slice,
            ));
            out.push(FuzzCase::post(
                cid,
                "expand_stored_packages",
                "stored-expansion",
                rel,
                "/ValueSet/$expand",
                params(ps),
            ));
            continue;
        }

        let vs_info = pick(rng, &pkg.unwrap().value_sets);
        let vs_url = val_str(vs_info, "url").unwrap_or(ADMIN_GENDER_VS);
        let mut q = vec![
            ("url", vs_url.to_string()),
            ("count", (*pick(rng, &[0, 5, 10])).to_string()),
        ];
        if let Some(v) = val_str(vs_info, "version")
            && rng.gen_bool(35, 100)
        {
            q.push(("valueSetVersion", v.to_string()));
        }
        if rng.gen_bool(25, 100) {
            q.push(("offset", (*pick(rng, &[0, 1, 3])).to_string()));
        }
        if rng.gen_bool(25, 100) {
            q.push(("activeOnly", (*pick(rng, &["true", "false"])).to_string()));
        }
        if rng.gen_bool(20, 100) {
            q.push((
                "excludeNested",
                (*pick(rng, &["true", "false"])).to_string(),
            ));
        }
        if rng.gen_bool(20, 100) {
            q.push((
                "includeDesignations",
                (*pick(rng, &["true", "false"])).to_string(),
            ));
        }
        if rng.gen_bool(20, 100) {
            q.push((
                "includeDefinition",
                (*pick(rng, &["true", "false"])).to_string(),
            ));
        }
        if rng.gen_bool(20, 100) {
            q.push((
                "filter",
                (*pick(rng, &["a", "test", "code", "unknown"])).to_string(),
            ));
        }
        out.push(FuzzCase::get(
            cid,
            "expand_stored_packages",
            "package-vs",
            rel,
            qs("/ValueSet/$expand", q),
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// 9. expand_vcl
// ---------------------------------------------------------------------------

pub fn gen_expand_vcl(
    _corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let n = 30 * scale;
    let mut out = Vec::with_capacity(n);

    for idx in 0..n {
        let cid = format!("vcl-{rel}-{:05}", idx + 1);
        let mode = *choose_weighted(
            rng,
            &[
                ("grammar_valid", 50),
                ("prefix_url", 10),
                ("adversarial_expr", 20),
                ("query_edges", 14),
                ("path_variants", 6),
            ],
        );

        let case = match mode {
            "query_edges" => {
                let (name, path) = match rng.gen_range(10) {
                    0 => ("missing_vcl", "/VCL".to_string()),
                    1 => ("empty_vcl", "/VCL?vcl=".to_string()),
                    2 => ("bare_vcl", "/VCL?vcl".to_string()),
                    3 => (
                        "with_system",
                        qs("/VCL", [("vcl", "male"), ("system", ADMIN_GENDER)]),
                    ),
                    4 => ("dup_vcl", "/VCL?vcl=male&vcl=female".to_string()),
                    5 => (
                        "meta_params",
                        qs(
                            "/VCL",
                            [
                                ("vcl", "male"),
                                ("url", "urn:fuzz:vcl"),
                                ("name", "FuzzVCL"),
                                ("version", "1.0"),
                            ],
                        ),
                    ),
                    6 => (
                        "unknown_param",
                        qs("/VCL", [("vcl", "male"), ("extra", "1")]),
                    ),
                    7 => (
                        "proto_constructor",
                        qs("/VCL", [("constructor", "x"), ("vcl", "male")]),
                    ),
                    8 => {
                        let long_a = "a".repeat(256);
                        (
                            "proto_too_long",
                            qs("/VCL", [("valueOf", long_a.as_str()), ("vcl", "male")]),
                        )
                    }
                    _ => ("numeric_keys", "/VCL?vcl=a&2=x&1=y".to_string()),
                };
                FuzzCase::get(cid, "expand_vcl", format!("query-{name}"), rel, path)
                    .with_root_relative()
            }
            "path_variants" => {
                let expr = gen_vcl_expr(rng, 0, 2);
                let p = *pick(rng, &["/vcl", "/VCL/", "/vcl/"]);
                FuzzCase::get(
                    cid,
                    "expand_vcl",
                    "path-variant",
                    rel,
                    qs(p, [("vcl", expr.as_str())]),
                )
                .with_root_relative()
            }
            "adversarial_expr" => {
                let (adv_name, expr) = match rng.gen_range(15) {
                    0 => ("hash_syntax", format!("{ADMIN_GENDER}#male")),
                    1 => ("tilde_regex", format!("({ADMIN_GENDER})(code~\"^m.*\")")),
                    2 => ("unbalanced_open", format!("({ADMIN_GENDER})(male;female")),
                    3 => ("unbalanced_close", format!("({ADMIN_GENDER})male;female)")),
                    4 => ("unterminated_quote", "\"unterminated string".to_string()),
                    5 => ("astral_unquoted", "😀".to_string()),
                    6 => ("astral_quoted_err", "\"😀\" + \"x\"".to_string()),
                    7 => ("whitespace_only", "   \t  ".to_string()),
                    8 => ("trailing_op", "male;".to_string()),
                    9 => ("mixed_no_parens", "male,female;other".to_string()),
                    10 => (
                        "deep_nesting",
                        format!("{}male{}", "(".repeat(105), ")".repeat(105)),
                    ),
                    11 => ("too_long", "a".repeat(10_005)),
                    12 => ("max_len_boundary", "a".repeat(10_000)),
                    13 => ("bad_uri_chars", "(invalid:uri:here)A".to_string()),
                    _ => ("empty_parens", "()".to_string()),
                };
                FuzzCase::get(
                    cid,
                    "expand_vcl",
                    format!("adv-{adv_name}"),
                    rel,
                    qs("/VCL", [("vcl", expr.as_str())]),
                )
                .with_root_relative()
            }
            "prefix_url" => {
                let max_d = *pick(rng, &[1usize, 2, 3]);
                let expr = format!("http://fhir.org/VCL/{}", gen_vcl_expr(rng, 0, max_d));
                FuzzCase::get(
                    cid,
                    "expand_vcl",
                    "prefix-url",
                    rel,
                    qs("/VCL", [("vcl", expr.as_str())]),
                )
                .with_root_relative()
            }
            _ => {
                let max_d = *pick(rng, &[1usize, 2, 3]);
                let expr = gen_vcl_expr(rng, 0, max_d);
                FuzzCase::get(
                    cid,
                    "expand_vcl",
                    format!("grammar-d{max_d}"),
                    rel,
                    qs("/VCL", [("vcl", expr.as_str())]),
                )
                .with_root_relative()
            }
        };
        out.push(case);
    }
    out
}

// ---------------------------------------------------------------------------
// 10. validate_cs
// ---------------------------------------------------------------------------

pub fn gen_validate_cs(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let n = 55 * scale;
    let eds = all_editions(corpus);
    let mut out = Vec::with_capacity(n);

    for idx in 0..n {
        let cid = format!("vcs-{rel}-{:05}", idx + 1);
        let kind = *choose_weighted(
            rng,
            &[
                ("edition", 20),
                ("inline_cs", 15),
                ("package_cs", 12),
                ("ucum", 8),
                ("bcp47", 8),
                ("mime", 8),
                ("sct_scg", 8),
                ("icd11_expr", 6),
                ("cpt_mod", 5),
                ("finite", 5),
                ("errors", 5),
            ],
        );

        match kind {
            "inline_cs" => {
                let (cs, meta) = synth_inline_cs(rng, &format!("vcs-{rel}-{idx}"));
                let cs_url = cs
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or("urn:fuzz:cs")
                    .to_string();
                let cs_ver = cs
                    .get("version")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let mut tx_res = vec![p_res("tx-resource", cs.clone())];
                let supp = if !meta.is_empty() && rng.gen_bool(35, 100) {
                    let s = synth_supplement(rng, &cs, &meta, &format!("vcs-{rel}-{idx}"));
                    tx_res.push(p_res("tx-resource", s.clone()));
                    Some(s)
                } else {
                    None
                };
                let (t_code, t_disp) = if let Some(m) = rng.choose(&meta) {
                    (m.code.clone(), m.display.clone())
                } else {
                    ("C1".to_string(), "X".to_string())
                };
                let mut code = if rng.gen_bool(80, 100) {
                    t_code.clone()
                } else {
                    "NO_SUCH_CODE".to_string()
                };
                if rng.gen_bool(15, 100) {
                    code = code.to_lowercase();
                }

                let mut ps = vec![p_uri("url", &cs_url)];
                ps.extend(tx_res);
                if let Some(ref v) = cs_ver
                    && rng.gen_bool(40, 100)
                {
                    ps.push(p_str("version", v));
                }
                let disp_choice: Option<String> = match rng.gen_range(6) {
                    0 => None,
                    1 => (!t_disp.is_empty()).then_some(t_disp.clone()),
                    2 => (!t_disp.is_empty()).then(|| t_disp.to_uppercase()),
                    3 => Some("Wrong Display".to_string()),
                    4 => Some(format!("Deutsch {t_code}")),
                    _ => Some(format!("Espanol {t_code}")),
                };

                match *pick(rng, &["code", "coding", "cc"]) {
                    "code" => {
                        ps.push(p_code("code", &code));
                        if let Some(ref d) = disp_choice {
                            ps.push(p_str("display", d));
                        }
                    }
                    "coding" => {
                        let mut cd = json!({"system": cs_url, "code": code});
                        if let Some(ref d) = disp_choice
                            && let Some(obj) = cd.as_object_mut()
                        {
                            obj.insert("display".into(), json!(d));
                        }
                        ps.push(p_coding("coding", cd));
                    }
                    _ => {
                        let mut cd = json!({"system": cs_url, "code": code});
                        if let Some(ref d) = disp_choice
                            && let Some(obj) = cd.as_object_mut()
                        {
                            obj.insert("display".into(), json!(d));
                        }
                        ps.push(p_cc(
                            "codeableConcept",
                            json!({"coding": [cd], "text": "test text"}),
                        ));
                    }
                }
                if rng.gen_bool(35, 100) {
                    ps.push(p_code("displayLanguage", pick_lang_for(corpus, rng, None)));
                }
                if rng.gen_bool(30, 100) {
                    ps.push(p_bool("abstract", rng.gen_bool(1, 2)));
                }
                if rng.gen_bool(25, 100) {
                    ps.push(p_code(
                        "mode",
                        *pick(rng, &["lenient-display-validation", "default"]),
                    ));
                }
                if rng.gen_bool(18, 100) {
                    ps.push(p_bool("inferSystem", rng.gen_bool(1, 2)));
                }
                if rng.gen_bool(12, 100) {
                    ps.push(p_str(
                        "x-system-cache-id",
                        format!("fuzz-cache-{rel}-{idx}"),
                    ));
                }
                if rng.gen_bool(12, 100) {
                    ps.push(p_res(
                        "profile",
                        params(vec![p_bool("lenient-display-validation", true)]),
                    ));
                }
                if let Some(ref s) = supp
                    && rng.gen_bool(60, 100)
                    && let Some(surl) = val_str(s, "url")
                {
                    ps.push(p_canon("useSupplement", surl));
                }
                out.push(FuzzCase::post(
                    cid,
                    "validate_cs",
                    "inline-cs",
                    rel,
                    "/CodeSystem/$validate-code",
                    params(ps),
                ));
            }
            "edition" if !eds.is_empty() => {
                let ed = *pick(rng, &eds);
                let (mut code, disp) = pick_edition_code(ed, rng);
                if rng.gen_bool(14, 100) {
                    code = "FUZZ-UNKNOWN-CODE-999".to_string();
                }
                let disp_mode = *pick(rng, &["none", "exact", "lower", "wrong", "padded"]);
                let d_val: Option<String> = match disp_mode {
                    "none" => None,
                    "exact" => (!disp.is_empty()).then_some(disp.clone()),
                    "lower" => (!disp.is_empty()).then(|| disp.to_lowercase()),
                    "wrong" => Some("Completely Wrong Display Text".to_string()),
                    _ => (!disp.is_empty()).then(|| format!("  {disp}  ")),
                };
                if rng.gen_bool(50, 100) {
                    let mut q = vec![("url", ed.system.clone()), ("code", code)];
                    if let Some(ref v) = ed.version
                        && rng.gen_bool(45, 100)
                    {
                        q.push(("version", v.clone()));
                    }
                    if let Some(d) = d_val {
                        q.push(("display", d));
                    }
                    if rng.gen_bool(35, 100) {
                        q.push(("displayLanguage", pick_lang_for(corpus, rng, Some(ed))));
                    }
                    if rng.gen_bool(20, 100) {
                        q.push((
                            "lenient-display-validation",
                            (*pick(rng, &["true", "false"])).to_string(),
                        ));
                    }
                    out.push(FuzzCase::get(
                        cid,
                        "validate_cs",
                        format!("ed-{}-{disp_mode}", ed.name),
                        rel,
                        qs("/CodeSystem/$validate-code", q),
                    ));
                } else {
                    let mut ps = vec![p_uri("url", &ed.system)];
                    if let Some(ref v) = ed.version
                        && rng.gen_bool(45, 100)
                    {
                        ps.push(p_str("version", v));
                    }
                    let mut cd = json!({"system": ed.system, "code": code});
                    if let Some(d) = d_val
                        && let Some(obj) = cd.as_object_mut()
                    {
                        obj.insert("display".into(), json!(d));
                    }
                    ps.push(p_coding("coding", cd));
                    if rng.gen_bool(35, 100) {
                        ps.push(p_code(
                            "displayLanguage",
                            pick_lang_for(corpus, rng, Some(ed)),
                        ));
                    }
                    out.push(FuzzCase::post(
                        cid,
                        "validate_cs",
                        format!("ed-post-{}-{disp_mode}", ed.name),
                        rel,
                        "/CodeSystem/$validate-code",
                        params(ps),
                    ));
                }
            }
            "package_cs" if corpus.packages.contains_key(rel) => {
                let pkg = &corpus.packages[rel];
                let special_pool: Vec<&Value> = pkg
                    .package_examples
                    .iter()
                    .chain(pkg.package_not_present.iter())
                    .chain(pkg.package_supplements.iter())
                    .collect();
                let (cs_url, cs_ver, mut code, disp) =
                    if !special_pool.is_empty() && rng.gen_bool(18, 100) {
                        let item = *pick(rng, &special_pool);
                        let codes = pkg_cs_codes(item);
                        let (c, d) = rng
                            .choose(&codes)
                            .cloned()
                            .unwrap_or_else(|| ("sample-code".to_string(), String::new()));
                        (
                            val_str(item, "url").unwrap_or(ADMIN_GENDER).to_string(),
                            val_str(item, "version").map(str::to_string),
                            c,
                            d,
                        )
                    } else if !pkg.code_systems.is_empty() {
                        let item = pick(rng, &pkg.code_systems);
                        let codes = pkg_cs_codes(item);
                        let (c, d) = rng
                            .choose(&codes)
                            .cloned()
                            .unwrap_or_else(|| ("male".to_string(), "Male".to_string()));
                        (
                            val_str(item, "url").unwrap_or(ADMIN_GENDER).to_string(),
                            val_str(item, "version").map(str::to_string),
                            c,
                            d,
                        )
                    } else {
                        (
                            ADMIN_GENDER.to_string(),
                            None,
                            "male".to_string(),
                            "Male".to_string(),
                        )
                    };
                if rng.gen_bool(20, 100) {
                    code = "unknown-pkg-code".to_string();
                }
                let mut q = vec![("url", cs_url), ("code", code)];
                if !disp.is_empty() && rng.gen_bool(50, 100) {
                    let d = match rng.gen_range(3) {
                        0 => disp.clone(),
                        1 => disp.to_uppercase(),
                        _ => "Wrong".to_string(),
                    };
                    q.push(("display", d));
                }
                if let Some(v) = cs_ver
                    && rng.gen_bool(30, 100)
                {
                    q.push(("version", v));
                }
                out.push(FuzzCase::get(
                    cid,
                    "validate_cs",
                    "package-cs",
                    rel,
                    qs("/CodeSystem/$validate-code", q),
                ));
            }
            "ucum" => {
                let code = *pick(
                    rng,
                    &[
                        "mg",
                        "kg/m2",
                        "mm[Hg]",
                        "10*3/uL",
                        "{copies}/mL",
                        "m.s-1",
                        "mg/(24.h)",
                        "NOT_A_UNIT",
                        "mg/",
                        "kg..m",
                        "1",
                        "",
                    ],
                );
                let mut q = vec![("url", UCUM), ("code", code)];
                if rng.gen_bool(35, 100) {
                    q.push(("display", *pick(rng, &["milligram", "mg", "Wrong unit"])));
                }
                out.push(FuzzCase::get(
                    cid,
                    "validate_cs",
                    "ucum",
                    rel,
                    qs("/CodeSystem/$validate-code", q),
                ));
            }
            "bcp47" => {
                let code = *pick(
                    rng,
                    &[
                        "en",
                        "en-US",
                        "zh-Hans-CN",
                        "sr-Latn-RS",
                        "de-CH-1901",
                        "en-x-private",
                        "x-private",
                        "en--US",
                        "en-zzzzzzzzz",
                        "en-US-US",
                        "en-QQ",
                        "en-Zzzz",
                        "fr-x-",
                        "*",
                        "xx-!!",
                        "123",
                    ],
                );
                out.push(FuzzCase::get(
                    cid,
                    "validate_cs",
                    "bcp47",
                    rel,
                    qs(
                        "/CodeSystem/$validate-code",
                        [("url", BCP47), ("code", code)],
                    ),
                ));
            }
            "mime" => {
                let code = *pick(
                    rng,
                    &[
                        "application/json",
                        "text/plain",
                        "text/plain; charset=utf-8",
                        "Text/Plain;Charset=UTF-8",
                        "text/plain; charset=\"utf-8\"; note=\"hi \\\"there\\\"\"",
                        "application/fhir+json",
                        "text/plain;x",
                        "text/plain;",
                        "notamime",
                        "text/unknown-sub",
                        "application/pdf;foo=bar",
                    ],
                );
                out.push(FuzzCase::get(
                    cid,
                    "validate_cs",
                    "mime",
                    rel,
                    qs(
                        "/CodeSystem/$validate-code",
                        [("url", MIME), ("code", code)],
                    ),
                ));
            }
            "sct_scg" => {
                let code = *pick(
                    rng,
                    &[
                        "73211009",
                        "73211009 |Diabetes mellitus|",
                        "===73211009",
                        "<<<73211009",
                        "71388002:405815000=442083009",
                        "64572001:{363698007=39057004}",
                        "367430006:{405813007=85562004:272741003=24028007}",
                        "73211009:",
                        "73211009:{363698007=39057004",
                        "73211009 |unterminated",
                        "73211009-1",
                        "abc",
                    ],
                );
                out.push(FuzzCase::get(
                    cid,
                    "validate_cs",
                    "sct-scg",
                    rel,
                    qs("/CodeSystem/$validate-code", [("url", SCT), ("code", code)]),
                ));
            }
            "icd11_expr" => {
                let ed_icd = pick_edition(corpus, rng, ICD11_MMS);
                let code = *pick(
                    rng,
                    &[
                        "1A00",
                        "1A00&XN8P1",
                        "BA00/XK8G",
                        "2110065613&271422288&2040998541/1847586521&1021954298&1670965842",
                        "1A00&NO_SUCH_EXT",
                        "BAD_ICD11_CODE",
                    ],
                );
                let mut q = vec![("url", ICD11_MMS.to_string()), ("code", code.to_string())];
                if rng.gen_bool(40, 100) {
                    q.push(("displayLanguage", pick_lang_for(corpus, rng, ed_icd)));
                }
                out.push(FuzzCase::get(
                    cid,
                    "validate_cs",
                    "icd11-expr",
                    rel,
                    qs("/CodeSystem/$validate-code", q),
                ));
            }
            "cpt_mod" => {
                let ed_cpt = pick_edition(corpus, rng, CPT);
                let (code, base_d) = if let Some(ed) = ed_cpt
                    && !ed.active_codes.is_empty()
                    && !ed.cpt_modifiers.is_empty()
                    && rng.gen_bool(65, 100)
                {
                    let (bc, bd) = pick(rng, &ed.active_codes);
                    let m1 = pick(rng, &ed.cpt_modifiers);
                    let m2 = pick(rng, &ed.cpt_modifiers);
                    let c = match rng.gen_range(4) {
                        0 => bc.clone(),
                        1 => format!("{bc}:{m1}"),
                        2 => format!("{bc}:{m1}:{m2}"),
                        _ => format!("{bc}:ZZ"),
                    };
                    (c, bd.clone())
                } else {
                    (
                        (*pick(
                            rng,
                            &[
                                "99213",
                                "99213:25",
                                "99213:25:59",
                                "99213:ZZ",
                                "99999",
                                "abc:25",
                            ],
                        ))
                        .to_string(),
                        String::new(),
                    )
                };
                let mut q = vec![("url", CPT.to_string()), ("code", code.clone())];
                if !base_d.is_empty() && !code.contains(':') && rng.gen_bool(35, 100) {
                    q.push((
                        "display",
                        if rng.gen_bool(50, 100) {
                            base_d
                        } else {
                            "Wrong CPT Display".to_string()
                        },
                    ));
                }
                out.push(FuzzCase::get(
                    cid,
                    "validate_cs",
                    "cpt-mod",
                    rel,
                    qs("/CodeSystem/$validate-code", q),
                ));
            }
            "finite" => {
                let (sys_u, code) = *pick(
                    rng,
                    &[
                        (ISO3166, "US"),
                        (ISO3166, "USA"),
                        (ISO3166, "840"),
                        (ISO3166, "YU"),
                        (ISO3166, "ZZ"),
                        (ISO4217, "USD"),
                        (ISO4217, "ADP"),
                        (ISO4217, "ZZZ"),
                        (M49, "001"),
                        (M49, "840"),
                        (M49, "999"),
                        (USPS, "CA"),
                        (USPS, "UM"),
                        (USPS, "ZZ"),
                        (URI_SYS, "http://example.org/a"),
                        (URI_SYS, "not a uri with spaces"),
                    ],
                );
                out.push(FuzzCase::get(
                    cid,
                    "validate_cs",
                    "finite",
                    rel,
                    qs(
                        "/CodeSystem/$validate-code",
                        [("url", sys_u), ("code", code)],
                    ),
                ));
            }
            _ => {
                let q: Vec<(&str, &str)> = match rng.gen_range(5) {
                    0 => vec![("url", "urn:fuzz:no-such-system"), ("code", "abc")],
                    1 => vec![
                        ("url", ADMIN_GENDER),
                        ("code", "male"),
                        ("version", "99.99.99"),
                    ],
                    2 => vec![("url", ADMIN_GENDER)],
                    3 => vec![("code", "male")],
                    _ => vec![
                        ("url", SCT),
                        ("code", "73211009"),
                        (
                            "version",
                            "http://snomed.info/sct/999999999/version/20200101",
                        ),
                    ],
                };
                out.push(FuzzCase::get(
                    cid,
                    "validate_cs",
                    "error",
                    rel,
                    qs("/CodeSystem/$validate-code", q),
                ));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 11. validate_vs
// ---------------------------------------------------------------------------

pub fn gen_validate_vs(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let n = 55 * scale;
    let mut out = Vec::with_capacity(n);

    for idx in 0..n {
        let cid = format!("vvs-{rel}-{:05}", idx + 1);
        let kind = *choose_weighted(
            rng,
            &[
                ("inline_vs_cs", 22),
                ("cc_multi", 18),
                ("implicit_vs", 16),
                ("package_vs", 24),
                ("version_controls", 10),
                ("exclude_edge", 10),
            ],
        );

        match kind {
            "inline_vs_cs" => {
                let (cs, meta) = synth_inline_cs(rng, &format!("vvs-{rel}-{idx}"));
                let cs_url = cs
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or("urn:fuzz:cs")
                    .to_string();
                let mut tx_res = vec![p_res("tx-resource", cs.clone())];
                let supp = if !meta.is_empty() && rng.gen_bool(30, 100) {
                    let s = synth_supplement(rng, &cs, &meta, &format!("vvs-{rel}-{idx}"));
                    tx_res.push(p_res("tx-resource", s.clone()));
                    Some(s)
                } else {
                    None
                };

                let mut inc = serde_json::Map::new();
                inc.insert("system".into(), json!(cs_url));
                if !meta.is_empty() && rng.gen_bool(50, 100) {
                    let fk = match rng.gen_range(3) {
                        0 => json!({"property": "category", "op": "=", "value": "catA"}),
                        1 => json!({"property": "notSelectable", "op": "=", "value": "false"}),
                        _ => json!({"property": "child", "op": "exists", "value": "false"}),
                    };
                    inc.insert("filter".into(), json!([fk]));
                }
                let mut compose = json!({"include": [Value::Object(inc)]});
                if !meta.is_empty()
                    && rng.gen_bool(30, 100)
                    && let Some(obj) = compose.as_object_mut()
                {
                    obj.insert(
                        "exclude".into(),
                        json!([{"system": cs_url, "concept": [{"code": pick(rng, &meta).code}]}]),
                    );
                }
                let mut vs = json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:fuzz:vvs:{rel}:{idx}"),
                    "status": "active",
                    "compose": compose,
                });
                if let Some(ref s) = supp
                    && let Some(surl) = val_str(s, "url")
                    && let Some(obj) = vs.as_object_mut()
                {
                    obj.insert(
                        "extension".into(),
                        json!([{"url": EXT_VS_SUPP, "valueCanonical": surl}]),
                    );
                }
                let (t_code, t_disp) = rng
                    .choose(&meta)
                    .map(|m| (m.code.clone(), m.display.clone()))
                    .unwrap_or_else(|| ("C1".to_string(), "D".to_string()));
                let code = if rng.gen_bool(80, 100) {
                    t_code
                } else {
                    "NOPE".to_string()
                };
                let mut ps = vec![p_res("valueSet", vs)];
                ps.extend(tx_res);
                ps.push(p_uri("system", &cs_url));
                ps.push(p_code("code", &code));
                if !t_disp.is_empty() && rng.gen_bool(45, 100) {
                    ps.push(p_str(
                        "display",
                        if rng.gen_bool(50, 100) {
                            t_disp.as_str()
                        } else {
                            "Wrong Display"
                        },
                    ));
                }
                if rng.gen_bool(30, 100) {
                    ps.push(p_bool("activeOnly", rng.gen_bool(1, 2)));
                }
                if rng.gen_bool(30, 100) {
                    ps.push(p_bool("abstract", rng.gen_bool(1, 2)));
                }
                if rng.gen_bool(35, 100) {
                    ps.push(p_code("displayLanguage", pick_lang_for(corpus, rng, None)));
                }
                if rng.gen_bool(25, 100) {
                    ps.push(p_bool("inferSystem", rng.gen_bool(1, 2)));
                }
                out.push(FuzzCase::post(
                    cid,
                    "validate_vs",
                    "inline-vs-cs",
                    rel,
                    "/ValueSet/$validate-code",
                    params(ps),
                ));
            }
            "cc_multi" => {
                let cc = match rng.gen_range(6) {
                    0 => json!({"text": "Patient gender", "coding": [
                        {"system": ADMIN_GENDER, "code": "male"},
                        {"system": ADMIN_GENDER, "code": "bogus"},
                    ]}),
                    1 => json!({"text": "Patient gender", "coding": [
                        {"system": ADMIN_GENDER, "code": "bogus"},
                        {"system": ADMIN_GENDER, "code": "female", "display": "Wrong"},
                    ]}),
                    2 => json!({"text": "Patient gender", "coding": [
                        {"system": "urn:fuzz:unknown", "code": "x"},
                        {"system": ADMIN_GENDER, "code": "other"},
                    ]}),
                    3 => json!({"text": "Patient gender", "coding": [
                        {"system": ADMIN_GENDER, "code": "male", "display": "Male"},
                        {"system": "http://terminology.hl7.org/CodeSystem/v3-AdministrativeGender", "code": "M"},
                    ]}),
                    4 => json!({"text": "Patient gender", "coding": [{"code": "male"}]}),
                    _ => json!({"text": "Patient gender"}),
                };
                let mut ps = vec![p_uri("url", ADMIN_GENDER_VS), p_cc("codeableConcept", cc)];
                if rng.gen_bool(30, 100) {
                    ps.push(p_bool("inferSystem", true));
                }
                if rng.gen_bool(35, 100) {
                    ps.push(p_code("displayLanguage", pick_lang_for(corpus, rng, None)));
                }
                out.push(FuzzCase::post(
                    cid,
                    "validate_vs",
                    "cc-multi",
                    rel,
                    "/ValueSet/$validate-code",
                    params(ps),
                ));
            }
            "implicit_vs" => {
                if let Some(ed) = pick_edition(corpus, rng, SCT)
                    && (!ed.parent_child.is_empty() || !ed.multi_hop_pairs.is_empty())
                {
                    let (par, ch) = if !ed.multi_hop_pairs.is_empty()
                        && (ed.parent_child.is_empty() || rng.gen_bool(45, 100))
                    {
                        let p = pick(rng, &ed.multi_hop_pairs);
                        (p.0.clone(), p.1.clone())
                    } else {
                        let p = pick(rng, &ed.parent_child);
                        (p.1.clone(), p.0.clone())
                    };
                    let vs_url = match rng.gen_range(3) {
                        0 => format!("{SCT}?fhir_vs=isa/{par}"),
                        1 => format!("{SCT}?fhir_vs"),
                        _ => format!("{SCT}?fhir_vs=ecl/<<{par}"),
                    };
                    let code = match rng.gen_range(4) {
                        0 => ch,
                        1 => par,
                        2 => "73211009".to_string(),
                        _ => "999999999".to_string(),
                    };
                    let mut q = vec![("url", vs_url), ("system", SCT.to_string()), ("code", code)];
                    if let Some(ref v) = ed.version
                        && rng.gen_bool(50, 100)
                    {
                        q.push(("systemVersion", v.clone()));
                    }
                    if rng.gen_bool(30, 100) {
                        q.push(("displayLanguage", pick_lang_for(corpus, rng, Some(ed))));
                    }
                    out.push(FuzzCase::get(
                        cid,
                        "validate_vs",
                        "implicit-sct",
                        rel,
                        qs("/ValueSet/$validate-code", q),
                    ));
                    continue;
                }
                out.push(FuzzCase::get(
                    cid,
                    "validate_vs",
                    "implicit-fallback",
                    rel,
                    qs(
                        "/ValueSet/$validate-code",
                        [
                            ("url", ADMIN_GENDER_VS),
                            ("system", ADMIN_GENDER),
                            ("code", "male"),
                        ],
                    ),
                ));
            }
            "package_vs"
                if corpus
                    .packages
                    .get(rel)
                    .is_some_and(|p| !p.value_sets.is_empty()) =>
            {
                let pkg = &corpus.packages[rel];
                let with_members: Vec<&Value> = pkg
                    .value_sets
                    .iter()
                    .filter(|v| !pkg_vs_members(v).is_empty())
                    .collect();
                let vs_info = if !with_members.is_empty() {
                    *pick(rng, &with_members)
                } else {
                    pick(rng, &pkg.value_sets)
                };
                let vs_url = val_str(vs_info, "url").unwrap_or(ADMIN_GENDER_VS);
                let members = pkg_vs_members(vs_info);
                let positive = !members.is_empty() && rng.gen_bool(52, 100);
                let (sub, mut q) = if positive {
                    let (m_sys, m_code, m_disp) = pick(rng, &members);
                    let mut q = vec![
                        ("url", vs_url.to_string()),
                        ("system", m_sys.clone()),
                        ("code", m_code.clone()),
                    ];
                    if !m_disp.is_empty() && rng.gen_bool(50, 100) {
                        q.push(("display", m_disp.clone()));
                    }
                    ("package-vs-pos", q)
                } else {
                    let q = if !members.is_empty() && rng.gen_bool(55, 100) {
                        let (m_sys, m_code, _) = pick(rng, &members);
                        match rng.gen_range(3) {
                            0 => vec![
                                ("url", vs_url.to_string()),
                                ("system", m_sys.clone()),
                                ("code", m_code.clone()),
                                ("display", "Wrong Display Text".to_string()),
                            ],
                            1 => vec![
                                ("url", vs_url.to_string()),
                                ("system", m_sys.clone()),
                                ("code", "FUZZ-NON-MEMBER-999".to_string()),
                            ],
                            _ => vec![
                                ("url", vs_url.to_string()),
                                ("system", "urn:fuzz:wrong-system".to_string()),
                                ("code", m_code.clone()),
                            ],
                        }
                    } else {
                        vec![
                            ("url", vs_url.to_string()),
                            ("system", ADMIN_GENDER.to_string()),
                            ("code", (*pick(rng, &["male", "bogus"])).to_string()),
                        ]
                    };
                    ("package-vs-neg", q)
                };
                if let Some(v) = val_str(vs_info, "version")
                    && rng.gen_bool(30, 100)
                {
                    q.push(("valueSetVersion", v.to_string()));
                }
                if rng.gen_bool(25, 100) {
                    q.push(("inferSystem", "true".to_string()));
                }
                if rng.gen_bool(30, 100) {
                    q.push(("displayLanguage", pick_lang_for(corpus, rng, None)));
                }
                out.push(FuzzCase::get(
                    cid,
                    "validate_vs",
                    sub,
                    rel,
                    qs("/ValueSet/$validate-code", q),
                ));
            }
            "version_controls" => {
                let ctrl = *pick(
                    rng,
                    &[
                        "system-version",
                        "check-system-version",
                        "force-system-version",
                        "exclude-system",
                    ],
                );
                let ver = *pick(
                    rng,
                    &[
                        "http://loinc.org|2.83",
                        "http://loinc.org|2.82",
                        "http://loinc.org|9.99",
                    ],
                );
                let ed = pick_edition(corpus, rng, LOINC);
                let code = ed
                    .filter(|e| !e.active_codes.is_empty())
                    .map(|e| pick(rng, &e.active_codes).0.clone())
                    .unwrap_or_else(|| "100150-2".to_string());
                let vs = json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:fuzz:vc:{rel}:{idx}"),
                    "status": "active",
                    "compose": {"include": [{"system": LOINC, "version": "2.83", "concept": [{"code": code}]}]},
                });
                let mut ps = vec![
                    p_res("valueSet", vs),
                    p_uri("system", LOINC),
                    p_code("code", &code),
                    p_canon(ctrl, ver),
                ];
                if rng.gen_bool(30, 100) {
                    ps.push(p_code("displayLanguage", pick_lang_for(corpus, rng, ed)));
                }
                out.push(FuzzCase::post(
                    cid,
                    "validate_vs",
                    format!("ctrl-{ctrl}"),
                    rel,
                    "/ValueSet/$validate-code",
                    params(ps),
                ));
            }
            _ => {
                let vs = json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:fuzz:exc:{rel}:{idx}"),
                    "status": "active",
                    "compose": {
                        "include": [{"system": ADMIN_GENDER}],
                        "exclude": [{"system": ADMIN_GENDER, "concept": [{"code": "unknown"}]}],
                    },
                });
                let code = *pick(rng, &["male", "unknown", "bogus"]);
                out.push(FuzzCase::post(
                    cid,
                    "validate_vs",
                    "exclude-edge",
                    rel,
                    "/ValueSet/$validate-code",
                    params(vec![
                        p_res("valueSet", vs),
                        p_uri("system", ADMIN_GENDER),
                        p_code("code", code),
                    ]),
                ));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 12. lookup
// ---------------------------------------------------------------------------

pub fn gen_lookup(corpus: &FuzzCorpus, rng: &mut Rng, scale: usize, rel: &str) -> Vec<FuzzCase> {
    let n = 55 * scale;
    let eds = all_editions(corpus);
    let mut out = Vec::with_capacity(n);

    for idx in 0..n {
        let cid = format!("lk-{rel}-{:05}", idx + 1);
        let kind = *choose_weighted(
            rng,
            &[
                ("edition", 38),
                ("inline_cs", 16),
                ("package_cs", 14),
                ("grammar_finite", 15),
                ("compositional", 9),
                ("errors", 8),
            ],
        );

        match kind {
            "edition" if !eds.is_empty() => {
                let ed = *pick(rng, &eds);
                let (mut code, _) = pick_edition_code(ed, rng);
                if rng.gen_bool(12, 100) {
                    code = "FUZZ-NO-CODE".to_string();
                }
                let prop_mode = *pick(
                    rng,
                    &[
                        "none",
                        "star",
                        "single",
                        "multi",
                        "designation",
                        "parent_child",
                        "unknown_prop",
                    ],
                );
                let props: Vec<String> = match prop_mode {
                    "star" => vec!["*".to_string()],
                    "designation" => vec!["designation".to_string()],
                    "parent_child" => vec!["parent".to_string(), "child".to_string()],
                    "unknown_prop" => vec!["not-a-real-property".to_string()],
                    "single" if !ed.properties.is_empty() => {
                        vec![pick(rng, &ed.properties).clone()]
                    }
                    "multi" if !ed.properties.is_empty() => {
                        let k = ed.properties.len().min(3);
                        rng.sample(&ed.properties, k).into_iter().cloned().collect()
                    }
                    _ => Vec::new(),
                };
                if rng.gen_bool(55, 100) {
                    let mut q = vec![("system", ed.system.clone()), ("code", code)];
                    if let Some(ref v) = ed.version
                        && rng.gen_bool(45, 100)
                    {
                        q.push(("version", v.clone()));
                    }
                    for p in &props {
                        q.push(("property", p.clone()));
                    }
                    if rng.gen_bool(40, 100) {
                        q.push(("displayLanguage", pick_lang_for(corpus, rng, Some(ed))));
                    }
                    out.push(FuzzCase::get(
                        cid,
                        "lookup",
                        format!("ed-{}-{prop_mode}", ed.name),
                        rel,
                        qs("/CodeSystem/$lookup", q),
                    ));
                } else {
                    let mut ps = Vec::new();
                    if rng.gen_bool(50, 100) {
                        let mut cd = json!({"system": ed.system, "code": code});
                        if let Some(ref v) = ed.version
                            && rng.gen_bool(45, 100)
                            && let Some(obj) = cd.as_object_mut()
                        {
                            obj.insert("version".into(), json!(v));
                        }
                        ps.push(p_coding("coding", cd));
                    } else {
                        ps.push(p_uri("system", &ed.system));
                        ps.push(p_code("code", &code));
                        if let Some(ref v) = ed.version
                            && rng.gen_bool(45, 100)
                        {
                            ps.push(p_str("version", v));
                        }
                    }
                    for p in &props {
                        ps.push(p_code("property", p));
                    }
                    if rng.gen_bool(40, 100) {
                        ps.push(p_code(
                            "displayLanguage",
                            pick_lang_for(corpus, rng, Some(ed)),
                        ));
                    }
                    out.push(FuzzCase::post(
                        cid,
                        "lookup",
                        format!("ed-post-{}-{prop_mode}", ed.name),
                        rel,
                        "/CodeSystem/$lookup",
                        params(ps),
                    ));
                }
            }
            "inline_cs" => {
                let (cs, meta) = synth_inline_cs(rng, &format!("lk-{rel}-{idx}"));
                let cs_url = cs
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or("urn:fuzz:cs")
                    .to_string();
                let mut tx_res = vec![p_res("tx-resource", cs.clone())];
                if !meta.is_empty() && rng.gen_bool(40, 100) {
                    let supp = synth_supplement(rng, &cs, &meta, &format!("lk-{rel}-{idx}"));
                    if let Some(surl) = val_str(&supp, "url").map(str::to_string) {
                        tx_res.push(p_res("tx-resource", supp));
                        tx_res.push(p_canon("useSupplement", surl));
                    }
                }
                let code = rng.choose(&meta).map(|m| m.code.as_str()).unwrap_or("C1");
                let mut ps = vec![p_uri("system", &cs_url), p_code("code", code)];
                ps.extend(tx_res);
                if rng.gen_bool(50, 100) {
                    ps.push(p_code(
                        "property",
                        *pick(
                            rng,
                            &[
                                "*",
                                "designation",
                                "parent",
                                "child",
                                "category",
                                "weight",
                                "score",
                                "refCoding",
                                "suppTag",
                            ],
                        ),
                    ));
                }
                if rng.gen_bool(40, 100) {
                    ps.push(p_code("displayLanguage", pick_lang_for(corpus, rng, None)));
                }
                out.push(FuzzCase::post(
                    cid,
                    "lookup",
                    "inline-cs",
                    rel,
                    "/CodeSystem/$lookup",
                    params(ps),
                ));
            }
            "package_cs"
                if corpus
                    .packages
                    .get(rel)
                    .is_some_and(|p| !p.code_systems.is_empty()) =>
            {
                let item = pick(rng, &corpus.packages[rel].code_systems);
                let codes = pkg_cs_codes(item);
                let code = rng
                    .choose(&codes)
                    .map(|(c, _)| c.as_str())
                    .unwrap_or("male");
                let cs_url = val_str(item, "url").unwrap_or(ADMIN_GENDER);
                let mut q = vec![("system", cs_url), ("code", code)];
                if rng.gen_bool(40, 100) {
                    q.push(("property", "*"));
                }
                out.push(FuzzCase::get(
                    cid,
                    "lookup",
                    "package-cs",
                    rel,
                    qs("/CodeSystem/$lookup", q),
                ));
            }
            "compositional" => {
                let (sys_u, code, sub) = *pick(
                    rng,
                    &[
                        (SCT, "64572001:{363698007=39057004}", "sct-scg"),
                        (SCT, "73211009 |Diabetes mellitus|", "sct-scg-term"),
                        (CPT, "99213:25", "cpt-mod"),
                        (CPT, "99213:25:59", "cpt-mod2"),
                        (ICD11_MMS, "1A00&XN8P1", "icd11-pc"),
                        (ICD11_MMS, "BA00/XK8G", "icd11-slash"),
                        (LOINC, "84087-6", "loinc-84087-6"),
                    ],
                );
                let mut q = vec![("system", sys_u), ("code", code), ("property", "*")];
                if sys_u == LOINC {
                    q.push(("version", *pick(rng, &["2.82", "2.83"])));
                }
                out.push(FuzzCase::get(
                    cid,
                    "lookup",
                    sub,
                    rel,
                    qs("/CodeSystem/$lookup", q),
                ));
            }
            "grammar_finite" => {
                let (sys_u, code) = *pick(
                    rng,
                    &[
                        (UCUM, "mg"),
                        (UCUM, "kg/m2"),
                        (UCUM, "mm[Hg]"),
                        (UCUM, "bad_unit"),
                        (BCP47, "en-US"),
                        (BCP47, "zh-Hant-TW"),
                        (BCP47, "en-x-foo"),
                        (BCP47, "xx-!!"),
                        (MIME, "application/json"),
                        (MIME, "text/plain;charset=UTF-8"),
                        (MIME, "not/valid;x"),
                        (ISO3166, "US"),
                        (ISO3166, "YU"),
                        (ISO4217, "USD"),
                        (ISO4217, "ADP"),
                        (M49, "001"),
                        (M49, "840"),
                        (USPS, "CA"),
                        (URI_SYS, "http://example.org"),
                        (HGVS, "NC_000023.10:g.33038255C>A"),
                    ],
                );
                let mut q = vec![("system", sys_u.to_string()), ("code", code.to_string())];
                if rng.gen_bool(40, 100) {
                    q.push((
                        "property",
                        (*pick(rng, &["*", "designation", "decimals", "inactive"])).to_string(),
                    ));
                }
                if rng.gen_bool(35, 100) {
                    q.push(("displayLanguage", pick_lang_for(corpus, rng, None)));
                }
                out.push(FuzzCase::get(
                    cid,
                    "lookup",
                    "grammar-finite",
                    rel,
                    qs("/CodeSystem/$lookup", q),
                ));
            }
            _ => {
                let q: Vec<(&str, &str)> = match rng.gen_range(5) {
                    0 => vec![("system", UCUM)],
                    1 => vec![("code", "mg")],
                    2 => vec![("system", "urn:fuzz:unknown"), ("code", "a")],
                    3 => vec![("system", UCUM), ("code", "mg"), ("version", "99.9")],
                    _ => vec![("system", SCT), ("code", "73211009:")],
                };
                out.push(FuzzCase::get(
                    cid,
                    "lookup",
                    "error",
                    rel,
                    qs("/CodeSystem/$lookup", q),
                ));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 13. subsumes
// ---------------------------------------------------------------------------

pub fn gen_subsumes(corpus: &FuzzCorpus, rng: &mut Rng, scale: usize, rel: &str) -> Vec<FuzzCase> {
    let n = 35 * scale;
    let eds = all_editions(corpus);
    let hier_eds: Vec<&EditionSample> = eds
        .iter()
        .copied()
        .filter(|e| !e.parent_child.is_empty())
        .collect();
    let mhop_eds: Vec<&EditionSample> = eds
        .iter()
        .copied()
        .filter(|e| !e.multi_hop_pairs.is_empty())
        .collect();
    let mut out = Vec::with_capacity(n);

    for idx in 0..n {
        let cid = format!("sub-{rel}-{:05}", idx + 1);
        let kind = *pick(
            rng,
            &[
                "edition_hier",
                "edition_multihop",
                "edition_eq",
                "edition_unrel",
                "inline_hier",
                "inline_cycle",
                "grammar",
                "error",
            ],
        );

        match kind {
            "edition_multihop" if !mhop_eds.is_empty() => {
                let ed = *pick(rng, &mhop_eds);
                let (anc, desc) = pick(rng, &ed.multi_hop_pairs);
                let (a, b) = if rng.gen_bool(50, 100) {
                    (anc, desc)
                } else {
                    (desc, anc)
                };
                if rng.gen_bool(50, 100) {
                    let mut q = vec![
                        ("system", ed.system.clone()),
                        ("codeA", a.clone()),
                        ("codeB", b.clone()),
                    ];
                    if let Some(ref v) = ed.version
                        && rng.gen_bool(50, 100)
                    {
                        q.push(("version", v.clone()));
                    }
                    out.push(FuzzCase::get(
                        cid,
                        "subsumes",
                        format!("{}-multihop", ed.name),
                        rel,
                        qs("/CodeSystem/$subsumes", q),
                    ));
                } else {
                    let mut ca = json!({"system": ed.system, "code": a});
                    let mut cb = json!({"system": ed.system, "code": b});
                    if let Some(ref v) = ed.version
                        && rng.gen_bool(50, 100)
                    {
                        ca.as_object_mut()
                            .unwrap()
                            .insert("version".into(), json!(v));
                        cb.as_object_mut()
                            .unwrap()
                            .insert("version".into(), json!(v));
                    }
                    out.push(FuzzCase::post(
                        cid,
                        "subsumes",
                        format!("post-{}-multihop", ed.name),
                        rel,
                        "/CodeSystem/$subsumes",
                        params(vec![p_coding("codingA", ca), p_coding("codingB", cb)]),
                    ));
                }
            }
            "edition_hier" | "edition_eq" | "edition_unrel" if !hier_eds.is_empty() => {
                let ed = *pick(rng, &hier_eds);
                let (ch, par) = pick(rng, &ed.parent_child);
                let (a, b) = match kind {
                    "edition_hier" => {
                        if rng.gen_bool(50, 100) {
                            (par.clone(), ch.clone())
                        } else {
                            (ch.clone(), par.clone())
                        }
                    }
                    "edition_eq" => (ch.clone(), ch.clone()),
                    _ => (
                        pick(rng, &ed.active_codes).0.clone(),
                        pick(rng, &ed.active_codes).0.clone(),
                    ),
                };
                if rng.gen_bool(50, 100) {
                    let mut q = vec![("system", ed.system.clone()), ("codeA", a), ("codeB", b)];
                    if let Some(ref v) = ed.version
                        && rng.gen_bool(50, 100)
                    {
                        q.push(("version", v.clone()));
                    }
                    out.push(FuzzCase::get(
                        cid,
                        "subsumes",
                        format!("{}-{kind}", ed.name),
                        rel,
                        qs("/CodeSystem/$subsumes", q),
                    ));
                } else {
                    let mut ca = json!({"system": ed.system, "code": a});
                    let mut cb = json!({"system": ed.system, "code": b});
                    if let Some(ref v) = ed.version
                        && rng.gen_bool(50, 100)
                    {
                        ca.as_object_mut()
                            .unwrap()
                            .insert("version".into(), json!(v));
                        cb.as_object_mut()
                            .unwrap()
                            .insert("version".into(), json!(v));
                    }
                    out.push(FuzzCase::post(
                        cid,
                        "subsumes",
                        format!("post-{}-{kind}", ed.name),
                        rel,
                        "/CodeSystem/$subsumes",
                        params(vec![p_coding("codingA", ca), p_coding("codingB", cb)]),
                    ));
                }
            }
            "inline_hier" => {
                let (cs, meta) = synth_inline_cs(rng, &format!("sub-{rel}-{idx}"));
                let cs_url = cs
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or("urn:fuzz:cs")
                    .to_string();
                let with_ch: Vec<_> = meta.iter().filter(|m| !m.children.is_empty()).collect();
                let (a, b) = if !with_ch.is_empty() {
                    let par = *pick(rng, &with_ch);
                    let ch = pick(rng, &par.children);
                    match rng.gen_range(3) {
                        0 => (par.code.clone(), ch.clone()),
                        1 => (ch.clone(), par.code.clone()),
                        _ => (ch.clone(), ch.clone()),
                    }
                } else if meta.len() >= 2 {
                    (meta[0].code.clone(), meta[1].code.clone())
                } else {
                    ("C1".to_string(), "C1".to_string())
                };
                out.push(FuzzCase::post(
                    cid,
                    "subsumes",
                    "inline-hier",
                    rel,
                    "/CodeSystem/$subsumes",
                    params(vec![
                        p_uri("system", &cs_url),
                        p_code("codeA", &a),
                        p_code("codeB", &b),
                        p_res("tx-resource", cs),
                    ]),
                ));
            }
            "inline_cycle" => {
                let cyc_url = format!("urn:fuzz:sub:cyc:{rel}:{idx}");
                let cs_cyc = json!({
                    "resourceType": "CodeSystem",
                    "url": cyc_url,
                    "version": "1.0",
                    "status": "active",
                    "content": "complete",
                    "hierarchyMeaning": "is-a",
                    "property": [{"code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code"}],
                    "concept": [
                        {"code": "CYC_A", "display": "Cycle A", "property": [{"code": "parent", "valueCode": "CYC_B"}]},
                        {"code": "CYC_B", "display": "Cycle B", "property": [{"code": "parent", "valueCode": "CYC_A"}]},
                    ],
                });
                out.push(FuzzCase::post(
                    cid,
                    "subsumes",
                    "inline-cycle",
                    rel,
                    "/CodeSystem/$subsumes",
                    params(vec![
                        p_uri("system", &cyc_url),
                        p_code("codeA", "CYC_A"),
                        p_code("codeB", "CYC_B"),
                        p_res("tx-resource", cs_cyc),
                    ]),
                ));
            }
            "grammar" => {
                let (sys_u, a, b) = *pick(
                    rng,
                    &[
                        (BCP47, "en", "en-US"),
                        (BCP47, "en-US", "en"),
                        (BCP47, "en-US", "fr-FR"),
                        (BCP47, "en", "en"),
                        (MIME, "text/plain", "text/plain;charset=UTF-8"),
                        (
                            MIME,
                            "text/plain",
                            "text/plain; charset=\"utf-8\"; note=\"a \\\"b\\\"\"",
                        ),
                        (MIME, "text/plain", "application/json"),
                        (UCUM, "mg", "mg"),
                        (UCUM, "mg", "g"),
                        (ADMIN_GENDER, "male", "male"),
                        (ADMIN_GENDER, "male", "female"),
                    ],
                );
                out.push(FuzzCase::get(
                    cid,
                    "subsumes",
                    "grammar",
                    rel,
                    qs(
                        "/CodeSystem/$subsumes",
                        [("system", sys_u), ("codeA", a), ("codeB", b)],
                    ),
                ));
            }
            _ => {
                let body = match rng.gen_range(5) {
                    0 => params(vec![
                        p_coding("codingA", json!({"system": UCUM, "code": "mg"})),
                        p_coding("codingB", json!({"system": BCP47, "code": "en"})),
                    ]),
                    1 => params(vec![p_uri("system", ADMIN_GENDER), p_code("codeA", "male")]),
                    2 => params(vec![p_code("codeA", "male"), p_code("codeB", "female")]),
                    3 => params(vec![
                        p_uri("system", SCT),
                        p_code("codeA", "73211009"),
                        p_code("codeB", "73211009:"),
                    ]),
                    _ => params(vec![
                        p_uri("system", ADMIN_GENDER),
                        p_code("codeA", "male"),
                        p_code("codeB", "no-such-code"),
                    ]),
                };
                out.push(FuzzCase::post(
                    cid,
                    "subsumes",
                    "error",
                    rel,
                    "/CodeSystem/$subsumes",
                    body,
                ));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 14. translate
// ---------------------------------------------------------------------------

pub fn gen_translate(corpus: &FuzzCorpus, rng: &mut Rng, scale: usize, rel: &str) -> Vec<FuzzCase> {
    let n = 40 * scale;
    let mut out = Vec::with_capacity(n);

    for idx in 0..n {
        let cid = format!("tr-{rel}-{:05}", idx + 1);
        let kind = *choose_weighted(
            rng,
            &[
                ("inline_cm", 28),
                ("package_cm", 24),
                ("sct_implicit", 15),
                ("loinc_map", 10),
                ("omop_map", 13),
                ("errors", 10),
            ],
        );

        match kind {
            "inline_cm" => {
                let src = format!("urn:fuzz:cm:src:{rel}:{idx}");
                let tgt = format!("urn:fuzz:cm:tgt:{rel}:{idx}");
                let tgt2 = format!("urn:fuzz:cm:tgt2:{rel}:{idx}");
                let cs_s = json!({
                    "resourceType": "CodeSystem",
                    "url": src,
                    "version": "1.0",
                    "status": "active",
                    "content": "complete",
                    "concept": [
                        {"code": "a", "display": "Src a"},
                        {"code": "b", "display": "Src b"},
                        {"code": "c", "display": "Src c"},
                        {"code": "d", "display": "Src d"},
                        {"code": "e", "display": "Src e"},
                    ],
                });
                let cs_t = json!({
                    "resourceType": "CodeSystem",
                    "url": tgt,
                    "version": "1.0",
                    "status": "active",
                    "content": "complete",
                    "concept": [
                        {"code": "A", "display": "Tgt A"},
                        {"code": "B", "display": "Tgt B"},
                        {"code": "C", "display": "Tgt C"},
                        {"code": "X", "display": "Tgt X"},
                    ],
                });
                let is_r4 = rel == "r4";
                let eq_key = if is_r4 { "equivalence" } else { "relationship" };
                let eq_vals: &[&str] = if is_r4 {
                    &["equivalent", "wider", "narrower", "inexact", "equal"]
                } else {
                    &[
                        "equivalent",
                        "source-is-broader-than-target",
                        "source-is-narrower-than-target",
                        "related-to",
                    ]
                };
                let elem_c = if is_r4 {
                    json!({"code": "c", "target": [{"equivalence": "unmatched", "comment": "none"}]})
                } else {
                    json!({"code": "c", "noMap": true})
                };
                let mut grp1 = json!({
                    "source": src,
                    "target": tgt,
                    "element": [
                        {"code": "a", "target": [{"code": "A", "display": "Disp A", eq_key: *pick(rng, eq_vals)}]},
                        {"code": "b", "target": [{"code": "B", eq_key: *pick(rng, eq_vals), "comment": "note b"}]},
                        elem_c,
                        {"code": "d", "target": [{"code": "C", eq_key: *pick(rng, eq_vals), "product": [{"property": "urn:p", "system": tgt, "value": "A"}]}]},
                    ],
                });
                match rng.gen_range(3) {
                    1 => {
                        grp1.as_object_mut().unwrap().insert(
                            "unmapped".into(),
                            json!({"mode": "fixed", "code": "X", "display": "Fixed X"}),
                        );
                    }
                    2 => {
                        let mode = if is_r4 { "provided" } else { "use-source-code" };
                        grp1.as_object_mut()
                            .unwrap()
                            .insert("unmapped".into(), json!({"mode": mode}));
                    }
                    _ => {}
                }
                let cm_url = format!("urn:fuzz:cm:{rel}:{idx}");
                let cm = json!({
                    "resourceType": "ConceptMap",
                    "url": cm_url,
                    "version": "1.0",
                    "status": "active",
                    "group": [
                        grp1,
                        {"source": src, "target": tgt2, "element": [{"code": "a", "target": [{"code": "Z", eq_key: eq_vals[0]}]}]},
                    ],
                });
                let mut ps = Vec::new();
                if rng.gen_bool(65, 100) {
                    ps.push(p_uri("url", &cm_url));
                }
                let reverse = rng.gen_bool(35, 100);
                if reverse {
                    let c = *pick(rng, &["A", "B", "X", "Z"]);
                    if is_r4 {
                        ps.push(p_uri("system", &tgt));
                        ps.push(p_code("code", c));
                        ps.push(p_bool("reverse", true));
                        if rng.gen_bool(50, 100) {
                            ps.push(p_uri("targetsystem", &src));
                        }
                    } else {
                        ps.push(p_uri("targetSystem", &tgt));
                        ps.push(p_code("targetCode", c));
                    }
                } else {
                    let c = *pick(rng, &["a", "b", "c", "d", "e", "unknown"]);
                    match rng.gen_range(3) {
                        0 => {
                            ps.push(p_uri("system", &src));
                            ps.push(p_code("code", c));
                        }
                        1 => {
                            ps.push(p_coding("coding", json!({"system": src, "code": c})));
                        }
                        _ => {
                            ps.push(p_cc(
                                "codeableConcept",
                                json!({"coding": [{"system": src, "code": c}]}),
                            ));
                        }
                    }
                    if rng.gen_bool(50, 100) {
                        ps.push(p_uri(
                            "targetsystem",
                            if rng.gen_bool(50, 100) { &tgt } else { &tgt2 },
                        ));
                    }
                }
                ps.push(p_res("tx-resource", cs_s));
                ps.push(p_res("tx-resource", cs_t));
                ps.push(p_res("tx-resource", cm));
                out.push(FuzzCase::post(
                    cid,
                    "translate",
                    "inline-cm",
                    rel,
                    "/ConceptMap/$translate",
                    params(ps),
                ));
            }
            "package_cm"
                if corpus
                    .packages
                    .get(rel)
                    .is_some_and(|p| !p.concept_maps.is_empty()) =>
            {
                let cm_info = pick(rng, &corpus.packages[rel].concept_maps);
                let cm_url =
                    val_str(cm_info, "url").unwrap_or("http://hl7.org/fhir/ConceptMap/101");
                let target_codes = pkg_cm_triples(cm_info, "target_codes");
                let pairs = pkg_cm_triples(cm_info, "pairs");
                if !target_codes.is_empty() && rng.gen_bool(35, 100) {
                    let (tgt_sys, tgt_code, src_sys) = pick(rng, &target_codes);
                    let mut q = vec![
                        ("url", cm_url.to_string()),
                        ("system", tgt_sys.clone()),
                        ("code", tgt_code.clone()),
                        ("reverse", "true".to_string()),
                    ];
                    if !src_sys.is_empty() && rng.gen_bool(50, 100) {
                        q.push(("targetsystem", src_sys.clone()));
                    }
                    out.push(FuzzCase::get(
                        cid,
                        "translate",
                        "package-cm-rev",
                        rel,
                        qs("/ConceptMap/$translate", q),
                    ));
                } else if !pairs.is_empty() {
                    let (src, code, tgt) = pick(rng, &pairs);
                    let mut q = vec![
                        ("url", cm_url.to_string()),
                        ("system", src.clone()),
                        ("code", code.clone()),
                    ];
                    if !tgt.is_empty() && rng.gen_bool(50, 100) {
                        q.push(("targetsystem", tgt.clone()));
                    }
                    out.push(FuzzCase::get(
                        cid,
                        "translate",
                        "package-cm",
                        rel,
                        qs("/ConceptMap/$translate", q),
                    ));
                } else {
                    out.push(FuzzCase::get(
                        cid,
                        "translate",
                        "package-cm-empty",
                        rel,
                        qs(
                            "/ConceptMap/$translate",
                            [("url", cm_url), ("system", ADMIN_GENDER), ("code", "male")],
                        ),
                    ));
                }
            }
            "sct_implicit" => {
                let code = *pick(
                    rng,
                    &[
                        "22298006",
                        "73211009",
                        "195967001",
                        "38341003",
                        "44054006",
                        "99999999",
                    ],
                );
                let q = match rng.gen_range(3) {
                    0 => vec![
                        ("url", format!("{SCT}?fhir_cm=447562003")),
                        ("system", "http://hl7.org/fhir/sid/icd-10".to_string()),
                        ("code", (*pick(rng, &["I21.9", "E11.9"])).to_string()),
                        ("targetsystem", SCT.to_string()),
                        ("reverse", "true".to_string()),
                    ],
                    1 => vec![
                        (
                            "url",
                            "http://snomed.info/sct/731000124108?fhir_cm=edition/900000000000207008"
                                .to_string(),
                        ),
                        ("system", SCT.to_string()),
                        ("code", code.to_string()),
                    ],
                    _ => vec![
                        ("url", format!("{SCT}?fhir_cm=447562003")),
                        ("system", SCT.to_string()),
                        ("code", code.to_string()),
                    ],
                };
                out.push(FuzzCase::get(
                    cid,
                    "translate",
                    "sct-implicit",
                    rel,
                    qs("/ConceptMap/$translate", q),
                ));
            }
            "loinc_map" => {
                let code = if let Some(ed) = pick_edition(corpus, rng, LOINC)
                    && (!ed.loinc_answers.is_empty() || !ed.loinc_parts.is_empty())
                    && rng.gen_bool(50, 100)
                {
                    let pool: Vec<&str> = ed
                        .loinc_answers
                        .iter()
                        .chain(ed.loinc_parts.iter())
                        .map(String::as_str)
                        .collect();
                    (*pick(rng, &pool)).to_string()
                } else {
                    (*pick(rng, &["LA6576-8", "LA6113-0", "LP405117-5"])).to_string()
                };
                out.push(FuzzCase::get(
                    cid,
                    "translate",
                    "loinc-map",
                    rel,
                    qs(
                        "/ConceptMap/$translate",
                        [
                            ("system", LOINC),
                            ("code", code.as_str()),
                            ("targetsystem", SCT),
                        ],
                    ),
                ));
            }
            "omop_map" => {
                if let Some(ed_o) = pick_edition(corpus, rng, OMOP)
                    && !ed_o.omop_mapped.is_empty()
                    && rng.gen_bool(70, 100)
                {
                    let keys: Vec<&String> = ed_o.omop_mapped.keys().collect();
                    let tsys = *pick(rng, &keys);
                    if let Some((ocode, tcode)) = rng.choose(&ed_o.omop_mapped[tsys]) {
                        let q = if rng.gen_bool(45, 100) {
                            vec![
                                ("system", tsys.as_str()),
                                ("code", tcode.as_str()),
                                ("targetsystem", OMOP),
                            ]
                        } else {
                            vec![
                                ("system", OMOP),
                                ("code", ocode.as_str()),
                                ("targetsystem", tsys.as_str()),
                            ]
                        };
                        out.push(FuzzCase::get(
                            cid,
                            "translate",
                            "omop-map-sampled",
                            rel,
                            qs("/ConceptMap/$translate", q),
                        ));
                        continue;
                    }
                }
                let q = match rng.gen_range(5) {
                    0 => vec![
                        ("system", OMOP),
                        ("code", "37073203"),
                        ("targetsystem", LOINC),
                    ],
                    1 => vec![
                        ("system", OMOP),
                        ("code", "45772705"),
                        ("targetsystem", SCT),
                    ],
                    2 => vec![
                        ("system", OMOP),
                        ("code", "45772705"),
                        ("targetsystem", "http://www.whocc.no/atc"),
                    ],
                    3 => vec![
                        ("system", SCT),
                        ("code", "704198001"),
                        ("targetsystem", OMOP),
                    ],
                    _ => vec![
                        (
                            "url",
                            "https://fhir-terminology.ohdsi.org/ConceptMap/to-snomed",
                        ),
                        ("system", OMOP),
                        ("code", "37073203"),
                    ],
                };
                out.push(FuzzCase::get(
                    cid,
                    "translate",
                    "omop-map",
                    rel,
                    qs("/ConceptMap/$translate", q),
                ));
            }
            _ => {
                let q: Vec<(&str, &str)> = match rng.gen_range(3) {
                    0 => vec![
                        ("url", "urn:fuzz:no-such-cm"),
                        ("system", ADMIN_GENDER),
                        ("code", "male"),
                    ],
                    1 => vec![("system", ADMIN_GENDER)],
                    _ => vec![("url", "http://hl7.org/fhir/ConceptMap/101")],
                };
                out.push(FuzzCase::get(
                    cid,
                    "translate",
                    "error",
                    rel,
                    qs("/ConceptMap/$translate", q),
                ));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 15. batch_validate
// ---------------------------------------------------------------------------

pub fn gen_batch_validate(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let n = 28 * scale;
    let eds = all_editions(corpus);
    let mut out = Vec::with_capacity(n);

    let edition_entry = |rng: &mut Rng| -> Vec<Value> {
        let choice = *pick(rng, &["ed", "ucum", "bcp47", "mime", "gender"]);
        if choice == "ed" && !eds.is_empty() {
            let ed = *pick(rng, &eds);
            let (code, disp) = pick_edition_code(ed, rng);
            let mut e = vec![p_uri("url", &ed.system), p_code("code", &code)];
            if let Some(ref v) = ed.version
                && rng.gen_bool(40, 100)
            {
                e.push(p_str("version", v));
            }
            if !disp.is_empty() && rng.gen_bool(45, 100) {
                e.push(p_str(
                    "display",
                    if rng.gen_bool(50, 100) {
                        disp.as_str()
                    } else {
                        "Wrong Display"
                    },
                ));
            }
            if rng.gen_bool(30, 100) {
                e.push(p_code(
                    "displayLanguage",
                    pick_lang_for(corpus, rng, Some(ed)),
                ));
            }
            return e;
        }
        match choice {
            "ucum" => vec![
                p_uri("url", UCUM),
                p_code("code", *pick(rng, &["mg", "mm[Hg]", "bad_unit"])),
            ],
            "bcp47" => vec![
                p_uri("url", BCP47),
                p_code("code", *pick(rng, &["en-US", "fr-CA", "xx-!!"])),
            ],
            "mime" => vec![
                p_uri("url", MIME),
                p_code(
                    "code",
                    *pick(rng, &["application/json", "text/plain", "bad/mime;x"]),
                ),
            ],
            _ => vec![
                p_uri("url", ADMIN_GENDER),
                p_code("code", *pick(rng, &["male", "female", "bogus"])),
            ],
        }
    };

    for idx in 0..n {
        let cid = format!("batch-{rel}-{:05}", idx + 1);
        let scenario = *choose_weighted(
            rng,
            &[
                ("mixed_vs_cs", 20),
                ("overrides", 16),
                ("editions", 18),
                ("inline_tx_supp", 16),
                ("cache_and_malformed", 12),
                ("large_batch", 8),
                ("get_405", 5),
                ("empty_or_cs", 5),
            ],
        );

        match scenario {
            "get_405" => {
                let path = *pick(
                    rng,
                    &[
                        "/ValueSet/$batch-validate-code",
                        "/CodeSystem/$batch-validate-code",
                    ],
                );
                out.push(FuzzCase::get(cid, "batch_validate", "get-405", rel, path));
            }
            "mixed_vs_cs" => {
                let mut entries = vec![
                    p_res(
                        "validation",
                        params(vec![
                            p_uri("url", ADMIN_GENDER_VS),
                            p_uri("system", ADMIN_GENDER),
                            p_code("code", "male"),
                        ]),
                    ),
                    p_res(
                        "validation",
                        params(vec![
                            p_uri("url", ADMIN_GENDER_VS),
                            p_coding(
                                "coding",
                                json!({"system": ADMIN_GENDER, "code": "female", "display": "Wrong"}),
                            ),
                        ]),
                    ),
                    p_res("validation", params(edition_entry(rng))),
                    p_res(
                        "validation",
                        params(vec![
                            p_uri("url", LANGUAGES_VS),
                            p_uri("system", BCP47),
                            p_code("code", *pick(rng, &["en", "fr-CA", "xx-!!"])),
                        ]),
                    ),
                ];
                let (mut cs_in, meta_in) = synth_inline_cs(rng, &format!("bcs-{rel}-{idx}"));
                if let Some(obj) = cs_in.as_object_mut() {
                    obj.insert("content".into(), json!("complete"));
                }
                if let Some(m0) = meta_in.first() {
                    entries.push(p_res(
                        "validation",
                        params(vec![p_res("codeSystem", cs_in), p_code("code", &m0.code)]),
                    ));
                }
                let mut ps = vec![p_uri("url", ADMIN_GENDER_VS)];
                ps.extend(entries);
                out.push(FuzzCase::post(
                    cid,
                    "batch_validate",
                    "mixed-vs-cs",
                    rel,
                    "/ValueSet/$batch-validate-code",
                    params(ps),
                ));
            }
            "overrides" => {
                let ed_l = pick_edition(corpus, rng, LOINC);
                let lcode = ed_l
                    .filter(|e| !e.active_codes.is_empty())
                    .map(|e| pick(rng, &e.active_codes).0.clone())
                    .unwrap_or_else(|| "100150-2".to_string());
                let ps = vec![
                    p_uri("url", ADMIN_GENDER_VS),
                    p_bool("lenient-display-validation", true),
                    p_code("displayLanguage", "en"),
                    p_canon("system-version", format!("{LOINC}|2.83")),
                    p_res(
                        "validation",
                        params(vec![
                            p_uri("system", ADMIN_GENDER),
                            p_code("code", "male"),
                            p_str("display", "Wrong Global Lenient"),
                        ]),
                    ),
                    p_res(
                        "validation",
                        params(vec![
                            p_uri("system", ADMIN_GENDER),
                            p_code("code", "female"),
                            p_str("display", "Wrong Override Strict"),
                            p_bool("lenient-display-validation", false),
                        ]),
                    ),
                    p_res(
                        "validation",
                        params(vec![
                            p_uri("url", "http://loinc.org/vs"),
                            p_uri("system", LOINC),
                            p_code("code", &lcode),
                            p_canon("system-version", format!("{LOINC}|2.82")),
                            p_code("displayLanguage", pick_lang_for(corpus, rng, ed_l)),
                        ]),
                    ),
                    p_res(
                        "validation",
                        params(vec![
                            p_uri("url", ADMIN_GENDER_VS),
                            p_code("code", "other"),
                            p_code("displayLanguage", "de"),
                        ]),
                    ),
                ];
                out.push(FuzzCase::post(
                    cid,
                    "batch_validate",
                    "global-vs-entry-overrides",
                    rel,
                    "/ValueSet/$batch-validate-code",
                    params(ps),
                ));
            }
            "editions" => {
                let is_vs = rng.gen_bool(50, 100);
                let count = gen_inclusive(rng, 3, 6);
                let op = if is_vs {
                    "/ValueSet/$batch-validate-code"
                } else {
                    "/CodeSystem/$batch-validate-code"
                };
                let mut ps = vec![p_uri(
                    "url",
                    if is_vs { ADMIN_GENDER_VS } else { ADMIN_GENDER },
                )];
                for _ in 0..count {
                    ps.push(p_res("validation", params(edition_entry(rng))));
                }
                out.push(FuzzCase::post(
                    cid,
                    "batch_validate",
                    format!("editions-n{count}"),
                    rel,
                    op,
                    params(ps),
                ));
            }
            "inline_tx_supp" => {
                let (mut cs, meta) = synth_inline_cs(rng, &format!("bsupp-{rel}-{idx}"));
                if let Some(obj) = cs.as_object_mut() {
                    obj.insert("content".into(), json!("complete"));
                }
                let cs_url = cs
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or("urn:fuzz:cs")
                    .to_string();
                let supp = if !meta.is_empty() {
                    Some(synth_supplement(
                        rng,
                        &cs,
                        &meta,
                        &format!("bsupp-{rel}-{idx}"),
                    ))
                } else {
                    None
                };
                let c0 = meta.first().map(|m| m.code.as_str()).unwrap_or("C1");
                let vs_in = json!({
                    "resourceType": "ValueSet",
                    "url": format!("urn:fuzz:bvs:{rel}:{idx}"),
                    "status": "active",
                    "compose": {"include": [{"system": cs_url}]},
                });
                let e1 = vec![
                    p_res("valueSet", vs_in),
                    p_res("tx-resource", cs.clone()),
                    p_uri("system", &cs_url),
                    p_code("code", c0),
                ];
                let mut e2 = vec![
                    p_uri("url", &cs_url),
                    p_res("tx-resource", cs),
                    p_code("code", c0),
                ];
                if let Some(s) = supp
                    && let Some(surl) = val_str(&s, "url").map(str::to_string)
                {
                    e2.push(p_res("tx-resource", s));
                    e2.push(p_canon("useSupplement", surl));
                    e2.push(p_str("display", format!("Espanol {c0}")));
                    e2.push(p_code("displayLanguage", "es"));
                }
                let e3 = vec![
                    p_uri("url", ADMIN_GENDER_VS),
                    p_uri("system", ADMIN_GENDER),
                    p_code("code", "male"),
                ];
                out.push(FuzzCase::post(
                    cid,
                    "batch_validate",
                    "per-entry-tx-supp",
                    rel,
                    "/ValueSet/$batch-validate-code",
                    params(vec![
                        p_res("validation", params(e1)),
                        p_res("validation", params(e2)),
                        p_res("validation", params(e3)),
                    ]),
                ));
            }
            "cache_and_malformed" => {
                let ps = vec![
                    p_uri("url", ADMIN_GENDER_VS),
                    p_res(
                        "validation",
                        params(vec![p_uri("system", ADMIN_GENDER), p_code("code", "male")]),
                    ),
                    p_res(
                        "validation",
                        params(vec![
                            p_str("cache-id", format!("fuzz-unknown-cache-{rel}-{idx}")),
                            p_uri("system", ADMIN_GENDER),
                            p_code("code", "female"),
                        ]),
                    ),
                    p_res("validation", params(vec![p_uri("system", ADMIN_GENDER)])),
                    p_res(
                        "validation",
                        params(vec![
                            p_uri("url", "urn:fuzz:unknown-system"),
                            p_code("code", "x"),
                        ]),
                    ),
                    p_res(
                        "validation",
                        params(vec![p_coding(
                            "coding",
                            json!({"system": ADMIN_GENDER, "code": "other", "display": "Other"}),
                        )]),
                    ),
                ];
                out.push(FuzzCase::post(
                    cid,
                    "batch_validate",
                    "cache-and-malformed",
                    rel,
                    "/ValueSet/$batch-validate-code",
                    params(ps),
                ));
            }
            "large_batch" => {
                let n_entries = gen_inclusive(rng, 10, 20);
                let is_vs = rng.gen_bool(55, 100);
                let op = if is_vs {
                    "/ValueSet/$batch-validate-code"
                } else {
                    "/CodeSystem/$batch-validate-code"
                };
                let mut ps = vec![p_uri(
                    "url",
                    if is_vs { ADMIN_GENDER_VS } else { ADMIN_GENDER },
                )];
                for _ in 0..n_entries {
                    ps.push(p_res("validation", params(edition_entry(rng))));
                }
                out.push(FuzzCase::post(
                    cid,
                    "batch_validate",
                    format!("large-n{n_entries}"),
                    rel,
                    op,
                    params(ps),
                ));
            }
            _ => {
                let n_entries = *pick(rng, &[0usize, 1, 2]);
                let op = *pick(
                    rng,
                    &[
                        "/ValueSet/$batch-validate-code",
                        "/CodeSystem/$batch-validate-code",
                    ],
                );
                let mut ps = vec![p_uri(
                    "url",
                    if op.contains("ValueSet") {
                        ADMIN_GENDER_VS
                    } else {
                        ADMIN_GENDER
                    },
                )];
                for _ in 0..n_entries {
                    ps.push(p_res(
                        "validation",
                        params(vec![
                            p_uri("system", ADMIN_GENDER),
                            p_code("code", *pick(rng, &["male", "bogus"])),
                        ]),
                    ));
                }
                out.push(FuzzCase::post(
                    cid,
                    "batch_validate",
                    format!("small-n{n_entries}"),
                    rel,
                    op,
                    params(ps),
                ));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 16. search_read
// ---------------------------------------------------------------------------

pub fn gen_search_read(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let n = 48 * scale;
    let pkg = corpus.packages.get(rel);
    let mut out = Vec::with_capacity(n);

    for idx in 0..n {
        let cid = format!("rest-{rel}-{:05}", idx + 1);
        let kind = *choose_weighted(
            rng,
            &[
                ("search", 42),
                ("search_post_form", 12),
                ("search_post_json", 8),
                ("read_pkg", 14),
                ("read_placeholder", 10),
                ("metadata_http", 14),
            ],
        );
        let rtype = *pick(rng, &["CodeSystem", "ValueSet", "ConceptMap"]);

        match kind {
            "metadata_http" => {
                let c = match *pick(
                    rng,
                    &[
                        "metadata",
                        "metadata_tx",
                        "tc_tx",
                        "versions_json",
                        "versions_fhir",
                        "endpoint_root",
                        "release_redirect",
                        "options_preflight",
                        "method_405_put",
                        "method_405_delete",
                    ],
                ) {
                    "metadata" => FuzzCase::get(cid, "search_read", "metadata", rel, "/metadata"),
                    "metadata_tx" => FuzzCase::get(
                        cid,
                        "search_read",
                        "metadata-tx",
                        rel,
                        "/metadata?mode=terminology",
                    ),
                    "tc_tx" => FuzzCase::get(
                        cid,
                        "search_read",
                        "tc-tx",
                        rel,
                        "/TerminologyCapabilities/tx",
                    ),
                    "versions_json" => {
                        FuzzCase::get(cid, "search_read", "versions-json", rel, "/$versions")
                            .with_header("Accept", "application/json")
                    }
                    "versions_fhir" => {
                        FuzzCase::get(cid, "search_read", "versions-fhir", rel, "/$versions")
                    }
                    "endpoint_root" => FuzzCase::get(cid, "search_read", "endpoint-root", rel, "/"),
                    "release_redirect" => {
                        FuzzCase::get(cid, "search_read", "release-redirect", rel, "")
                    }
                    "options_preflight" => {
                        let p = *pick(rng, &["/metadata", "/CodeSystem/$lookup"]);
                        let mut c =
                            case_method(cid, "search_read", "options-preflight", rel, "OPTIONS", p)
                                .with_header("Origin", "http://example.org")
                                .with_header(
                                    "Access-Control-Request-Method",
                                    *pick(rng, &["GET", "POST"]),
                                );
                        if rng.gen_bool(50, 100) {
                            c = c.with_header(
                                "Access-Control-Request-Headers",
                                "Content-Type, Accept",
                            );
                        }
                        c
                    }
                    "method_405_put" => {
                        let mut c = FuzzCase::post(
                            cid,
                            "search_read",
                            "method-405-put",
                            rel,
                            "/CodeSystem/core-administrative-gender",
                            json!({
                                "resourceType": "CodeSystem",
                                "id": "core-administrative-gender",
                                "status": "active",
                                "content": "complete",
                            }),
                        )
                        .with_header("Content-Type", "application/fhir+json");
                        c.method = "PUT".into();
                        c
                    }
                    _ => case_method(
                        cid,
                        "search_read",
                        "method-405-delete",
                        rel,
                        "DELETE",
                        "/CodeSystem/core-administrative-gender",
                    ),
                };
                out.push(c);
            }
            "read_placeholder" => {
                let pid = *pick(rng, PLACEHOLDER_CS_IDS);
                out.push(FuzzCase::get(
                    cid,
                    "search_read",
                    format!("read-placeholder-{pid}"),
                    rel,
                    format!("/CodeSystem/{pid}"),
                ));
            }
            "read_pkg" => {
                let rid = if rng.gen_bool(20, 100) {
                    (*pick(
                        rng,
                        &[
                            "no-such-id-999",
                            "core-administrative-gender",
                            "tho-v3-ActCode",
                            "bad!id",
                            "123456789",
                        ],
                    ))
                    .to_string()
                } else if let Some(p) = pkg {
                    let pool: Vec<&Value> = match rtype {
                        "CodeSystem" => p
                            .code_systems
                            .iter()
                            .chain(p.package_supplements.iter())
                            .chain(p.package_examples.iter())
                            .chain(p.package_not_present.iter())
                            .collect(),
                        "ValueSet" => p.value_sets.iter().collect(),
                        _ => p.concept_maps.iter().collect(),
                    };
                    if let Some(item) = rng.choose(&pool)
                        && let (Some(sp), Some(id)) = (val_str(item, "space"), val_str(item, "id"))
                    {
                        format!("{sp}-{id}")
                    } else if rtype == "ConceptMap" {
                        "core-101".to_string()
                    } else {
                        "core-administrative-gender".to_string()
                    }
                } else {
                    "core-administrative-gender".to_string()
                };
                out.push(FuzzCase::get(
                    cid,
                    "search_read",
                    format!("read-{rtype}"),
                    rel,
                    format!("/{rtype}/{rid}"),
                ));
            }
            "search_post_json" => {
                let body = match rng.gen_range(6) {
                    0 => json!({"_count": 5, "status": "active"}),
                    1 => json!({"_count": 2, "_offset": 1, "url:contains": "gender"}),
                    2 => json!({"_count": 0, "_summary": "count", "status": "active"}),
                    3 => json!({"_count": 3, "version": 4}),
                    4 => json!({"_count": 4, "_summary": false, "name": "gender"}),
                    _ => json!({"_count": 3, "status": ["active", "draft"]}),
                };
                out.push(
                    FuzzCase::post(
                        cid,
                        "search_read",
                        format!("post-json-search-{rtype}"),
                        rel,
                        format!("/{rtype}/_search"),
                        body,
                    )
                    .with_header("Content-Type", "application/json"),
                );
            }
            _ => {
                let supp_target = pkg
                    .and_then(|p| p.package_supplements.first())
                    .and_then(|v| val_str(v, "supplements"))
                    .unwrap_or(ADMIN_GENDER)
                    .to_string();
                let all_criteria: Vec<(&str, String)> = vec![
                    (
                        "url",
                        (*pick(
                            rng,
                            &[
                                ADMIN_GENDER,
                                ADMIN_GENDER_VS,
                                LOINC,
                                SCT,
                                "http://hl7.org/fhir/no-such",
                            ],
                        ))
                        .to_string(),
                    ),
                    (
                        "url:below",
                        (*pick(
                            rng,
                            &[
                                "http://hl7.org/fhir/ValueSet/a",
                                "http://hl7.org/fhir/CodeSystem/",
                            ],
                        ))
                        .to_string(),
                    ),
                    (
                        "url:contains",
                        (*pick(rng, &["gender", "GENDER", "admin", "status"])).to_string(),
                    ),
                    (
                        "name",
                        (*pick(
                            rng,
                            &[
                                "gender",
                                "AdministrativeGender",
                                "status",
                                "zzznomatch",
                                "%gender%",
                                "admin_strative",
                            ],
                        ))
                        .to_string(),
                    ),
                    (
                        "title",
                        (*pick(rng, &["Gender", "Status", "Code", "Admin%"])).to_string(),
                    ),
                    (
                        "publisher",
                        (*pick(rng, &["HL7", "FHIR", "WHO"])).to_string(),
                    ),
                    (
                        "status",
                        (*pick(rng, &["active", "draft", "retired", "act"])).to_string(),
                    ),
                    (
                        "version",
                        (*pick(
                            rng,
                            &["4.0.1", "5.0.0", "4.0.*", "4.0.x", "5.0.*", "2.83", "2.8*"],
                        ))
                        .to_string(),
                    ),
                    (
                        "content-mode",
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
                        .to_string(),
                    ),
                    ("date", (*pick(rng, &["2019", "2020", "2023"])).to_string()),
                    (
                        "description",
                        (*pick(rng, &["gender", "code", "status", "100%", "admin_"])).to_string(),
                    ),
                    ("supplements", supp_target),
                    (
                        "source-system",
                        (*pick(
                            rng,
                            &[
                                ADMIN_GENDER,
                                "http://terminology.hl7.org/CodeSystem/v3-AdministrativeGender",
                            ],
                        ))
                        .to_string(),
                    ),
                    (
                        "target-system",
                        (*pick(
                            rng,
                            &[
                                ADMIN_GENDER,
                                "http://terminology.hl7.org/CodeSystem/v2-0001",
                            ],
                        ))
                        .to_string(),
                    ),
                    (
                        "source",
                        (*pick(
                            rng,
                            &[ADMIN_GENDER_VS, "http://hl7.org/fhir/ValueSet/address-use"],
                        ))
                        .to_string(),
                    ),
                    (
                        "text",
                        (*pick(rng, &["gender", "observation", "address"])).to_string(),
                    ),
                    (
                        "system",
                        (*pick(
                            rng,
                            &[
                                LOINC,
                                SCT,
                                ADMIN_GENDER,
                                "http://hl7.org/fhir/administrative-gender|4.0.1",
                                "http://loinc.org|2.83",
                            ],
                        ))
                        .to_string(),
                    ),
                    ("jurisdiction", (*pick(rng, &["001", "US"])).to_string()),
                    ("identifier", "urn:ietf:rfc:3986".to_string()),
                    ("_id", "core-administrative-gender,core-101".to_string()),
                ];
                let k = gen_inclusive(rng, 0, 2);
                let mut q_items: Vec<(&str, String)> =
                    rng.sample(&all_criteria, k).into_iter().cloned().collect();
                if rng.gen_bool(18, 100) {
                    q_items.push(("status", "active".to_string()));
                    q_items.push(("status", "draft".to_string()));
                }
                if rng.gen_bool(45, 100) {
                    q_items.push((
                        "_summary",
                        (*pick(rng, &["count", "true", "text", "data", "false"])).to_string(),
                    ));
                }
                if rng.gen_bool(60, 100) {
                    q_items.push((
                        "_count",
                        (*pick(rng, &["0", "1", "2", "5", "abc"])).to_string(),
                    ));
                }
                if rng.gen_bool(35, 100) {
                    q_items.push(("_offset", (*pick(rng, &["0", "1", "3", "50"])).to_string()));
                }
                if rng.gen_bool(40, 100) {
                    q_items.push((
                        "_sort",
                        (*pick(
                            rng,
                            &[
                                "url", "name", "version", "-url", "id", "date", "vurl", "-date",
                                "-vurl",
                            ],
                        ))
                        .to_string(),
                    ));
                }
                if rng.gen_bool(40, 100) {
                    q_items.push((
                        "_elements",
                        (*pick(
                            rng,
                            &["url", "url,version", "id,url,status", "id,url,concept"],
                        ))
                        .to_string(),
                    ));
                }
                if rng.gen_bool(20, 100) {
                    q_items.push((
                        "_total",
                        (*pick(rng, &["none", "accurate", "estimate"])).to_string(),
                    ));
                }

                if kind == "search_post_form" {
                    let form_str = if q_items.is_empty() {
                        "_count=2".to_string()
                    } else {
                        form_encode(q_items)
                    };
                    out.push(
                        case_raw(
                            cid,
                            "search_read",
                            format!("post-form-search-{rtype}"),
                            rel,
                            "POST",
                            format!("/{rtype}/_search"),
                            form_str,
                        )
                        .with_header("Content-Type", "application/x-www-form-urlencoded"),
                    );
                } else {
                    let path = if q_items.is_empty() {
                        format!("/{rtype}?_count=2")
                    } else {
                        qs(&format!("/{rtype}"), q_items)
                    };
                    out.push(FuzzCase::get(
                        cid,
                        "search_read",
                        format!("search-{rtype}"),
                        rel,
                        path,
                    ));
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 17. adversarial_http
// ---------------------------------------------------------------------------

pub fn gen_adversarial_http(
    _corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let n = 30 * scale;
    let mut out = Vec::with_capacity(n);

    for idx in 0..n {
        let cid = format!("adv-{rel}-{:05}", idx + 1);
        let case_type = *pick(
            rng,
            &[
                "wrong_param_type",
                "repeated_singleton",
                "unknown_param",
                "bad_count_offset",
                "wrong_resource_body",
                "valueset_body",
                "vs_cycle",
                "missing_import",
                "bad_route",
                "malformed_json",
                "empty_params",
                "compare_op",
            ],
        );

        let c = match case_type {
            "wrong_param_type" => {
                let body = match rng.gen_range(5) {
                    0 => params(vec![p_uri("url", ADMIN_GENDER_VS), p_str("count", "5")]),
                    1 => params(vec![
                        p_uri("url", ADMIN_GENDER_VS),
                        p_str("activeOnly", "true"),
                    ]),
                    2 => params(vec![p_int("url", 123)]),
                    3 => params(vec![p_uri("url", ADMIN_GENDER), p_int("code", 42)]),
                    _ => params(vec![p_uri("url", ADMIN_GENDER_VS), p_bool("filter", true)]),
                };
                let op = if rng.gen_bool(70, 100) {
                    "/ValueSet/$expand"
                } else {
                    "/CodeSystem/$validate-code"
                };
                FuzzCase::post(cid, "adversarial_http", case_type, rel, op, body)
            }
            "repeated_singleton" => {
                let (op, body) = match rng.gen_range(3) {
                    0 => (
                        "/ValueSet/$expand",
                        params(vec![
                            p_uri("url", ADMIN_GENDER_VS),
                            p_int("count", 1),
                            p_int("count", 2),
                        ]),
                    ),
                    1 => (
                        "/ValueSet/$expand",
                        params(vec![
                            p_uri("url", ADMIN_GENDER_VS),
                            p_bool("activeOnly", true),
                            p_bool("activeOnly", false),
                        ]),
                    ),
                    _ => (
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", ADMIN_GENDER),
                            p_code("code", "male"),
                            p_code("code", "female"),
                        ]),
                    ),
                };
                FuzzCase::post(cid, "adversarial_http", case_type, rel, op, body)
            }
            "unknown_param" => FuzzCase::get(
                cid,
                "adversarial_http",
                case_type,
                rel,
                qs(
                    "/CodeSystem/$lookup",
                    [
                        ("system", ADMIN_GENDER),
                        ("code", "male"),
                        ("fuzz_unknown_xyz", "1"),
                    ],
                ),
            ),
            "bad_count_offset" => {
                let q: Vec<(&str, &str)> = match rng.gen_range(5) {
                    0 => vec![("url", ADMIN_GENDER_VS), ("count", "-1")],
                    1 => vec![("url", ADMIN_GENDER_VS), ("count", "abc")],
                    2 => vec![("url", ADMIN_GENDER_VS), ("offset", "-5"), ("count", "2")],
                    3 => vec![("url", ADMIN_GENDER_VS), ("offset", "abc"), ("count", "2")],
                    _ => vec![("url", ADMIN_GENDER_VS), ("count", "0"), ("offset", "10")],
                };
                FuzzCase::get(
                    cid,
                    "adversarial_http",
                    case_type,
                    rel,
                    qs("/ValueSet/$expand", q),
                )
            }
            "wrong_resource_body" => {
                let op = *pick(
                    rng,
                    &[
                        "/CodeSystem/$lookup",
                        "/CodeSystem/$validate-code",
                        "/ValueSet/$expand",
                        "/ConceptMap/$translate",
                    ],
                );
                FuzzCase::post(
                    cid,
                    "adversarial_http",
                    case_type,
                    rel,
                    op,
                    json!({"resourceType": "Patient", "id": "p1"}),
                )
            }
            "valueset_body" => {
                let vs = match rng.gen_range(3) {
                    0 => json!({
                        "resourceType": "ValueSet",
                        "url": "urn:fuzz:direct:1",
                        "status": "active",
                        "compose": {"include": [{"system": ADMIN_GENDER}]},
                    }),
                    1 => json!({
                        "resourceType": "ValueSet",
                        "url": "urn:fuzz:direct:empty",
                        "status": "active",
                    }),
                    _ => json!({
                        "resourceType": "ValueSet",
                        "url": "urn:fuzz:direct:empty-concepts",
                        "status": "active",
                        "compose": {"include": [{"system": ADMIN_GENDER, "concept": []}]},
                    }),
                };
                FuzzCase::post(
                    cid,
                    "adversarial_http",
                    case_type,
                    rel,
                    "/ValueSet/$expand",
                    vs,
                )
            }
            "vs_cycle" => {
                let vs_a = json!({
                    "resourceType": "ValueSet",
                    "url": "urn:fuzz:cycle:a",
                    "status": "active",
                    "compose": {"include": [{"valueSet": ["urn:fuzz:cycle:b"]}]},
                });
                let vs_b = json!({
                    "resourceType": "ValueSet",
                    "url": "urn:fuzz:cycle:b",
                    "status": "active",
                    "compose": {"include": [{"valueSet": ["urn:fuzz:cycle:a"]}]},
                });
                FuzzCase::post(
                    cid,
                    "adversarial_http",
                    case_type,
                    rel,
                    "/ValueSet/$expand",
                    params(vec![p_res("valueSet", vs_a), p_res("tx-resource", vs_b)]),
                )
            }
            "missing_import" => {
                let vs = json!({
                    "resourceType": "ValueSet",
                    "url": "urn:fuzz:miss",
                    "status": "active",
                    "compose": {"include": [{"valueSet": ["urn:fuzz:does-not-exist"]}]},
                });
                FuzzCase::post(
                    cid,
                    "adversarial_http",
                    case_type,
                    rel,
                    "/ValueSet/$expand",
                    params(vec![p_res("valueSet", vs)]),
                )
            }
            "bad_route" => {
                let path = *pick(
                    rng,
                    &[
                        "/Patient",
                        "/ValueSet/$does-not-exist",
                        "/CodeSystem/$expand",
                        "/ValueSet/x/$lookup",
                        "/CodeSystem/no_such_id/$validate-code?code=a",
                        "/ValueSet/no_such_id/$expand",
                        "/ConceptMap/no_such_id/$translate?system=a&code=b",
                        "/$cache-control",
                        "/$cache-control?mode=bogus",
                        "/$closure?name=x",
                    ],
                );
                FuzzCase::get(cid, "adversarial_http", case_type, rel, path)
            }
            "malformed_json" => case_raw(
                cid,
                "adversarial_http",
                case_type,
                rel,
                "POST",
                "/ValueSet/$expand",
                "{not valid json",
            )
            .with_header("Content-Type", "application/fhir+json"),
            "compare_op" => {
                let va = json!({
                    "resourceType": "ValueSet",
                    "url": "urn:fuzz:cmp:a",
                    "status": "active",
                    "compose": {"include": [{"system": ADMIN_GENDER, "concept": [{"code": "male"}]}]},
                });
                let vb = json!({
                    "resourceType": "ValueSet",
                    "url": "urn:fuzz:cmp:b",
                    "status": "active",
                    "compose": {"include": [{"system": ADMIN_GENDER, "concept": [{"code": "male"}, {"code": "female"}]}]},
                });
                FuzzCase::post(
                    cid,
                    "adversarial_http",
                    case_type,
                    rel,
                    "/ValueSet/$compare",
                    params(vec![p_res("thisValueSet", va), p_res("otherValueSet", vb)]),
                )
            }
            _ => {
                let op = *pick(
                    rng,
                    &[
                        "/ValueSet/$expand",
                        "/ValueSet/$validate-code",
                        "/CodeSystem/$validate-code",
                        "/CodeSystem/$lookup",
                        "/CodeSystem/$subsumes",
                        "/ConceptMap/$translate",
                    ],
                );
                FuzzCase::post(cid, "adversarial_http", case_type, rel, op, params(vec![]))
            }
        };
        out.push(c);
    }
    out
}
