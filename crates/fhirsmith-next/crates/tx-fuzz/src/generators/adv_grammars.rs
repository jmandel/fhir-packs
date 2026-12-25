//! Seeded adversarial & grammar-mutated stateless fuzz generator (`adversarial_grammars`).
//!
//! Procedurally builds *valid-but-hairy* ASTs and *adversarial/mutated/malformed* inputs across
//! five terminology grammar surfaces using `rng: &mut Rng`, producing 100% deterministic output for
//! any given seed while varying structurally across different seeds:
//! 1. **SNOMED ECL 2.2 ASTs** (`$expand` inline `constraint`, implicit `?fhir_vs=ecl/...`, `$validate-code`)
//! 2. **SNOMED CT Post-Coordinated Expressions / SCGs** (`$lookup`, `$validate-code`, `$subsumes`, `$expand`)
//! 3. **VCL Expressions** (root-relative `GET /VCL?vcl=...`, `$expand`/`$validate-code` on `http://fhir.org/VCL?v1=...`)
//! 4. **UCUM Expressions** (`$validate-code`, `$lookup`, `$subsumes`, `$expand`)
//! 5. **BCP-47 & BCP-13 (MIME) Codes & Filters** (`$validate-code`, `$lookup`, `$subsumes`, `$expand`)

use serde_json::{Value, json};

use crate::types::{EditionSample, FuzzCase, FuzzCorpus, Rng};

use super::{
    ADMIN_GENDER, ADMIN_GENDER_VS, BCP47, ISO3166, MIME, SCT, UCUM, ecl_implicit_url, ecl_vs,
    first_edition, gen_inclusive, p_code, p_int, p_res, p_str, p_uri, params, pick, pick_edition,
    qs, vcl_implicit_url,
};

const FAM: &str = "adversarial_grammars";

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

fn bounded_count(rng: &mut Rng) -> i64 {
    if rng.gen_bool(50, 100) { 5 } else { 10 }
}

/// Truncate a string by dropping `drop_chars` Unicode scalar values from the end, safely.
fn drop_tail_chars(s: &str, drop_chars: usize) -> String {
    let total = s.chars().count();
    let keep = total.saturating_sub(drop_chars).max(1);
    s.chars().take(keep).collect()
}

/// Remove the last occurrence of any of `targets` to create unbalanced delimiters.
fn drop_last_delimiter(s: &str, targets: &[char]) -> Option<String> {
    let pos = s.char_indices().rev().find(|(_, c)| targets.contains(c))?.0;
    let ch = s[pos..].chars().next()?;
    let mut out = String::with_capacity(s.len());
    out.push_str(&s[..pos]);
    out.push_str(&s[pos + ch.len_utf8()..]);
    Some(out)
}

// ---------------------------------------------------------------------------
// Surface A: Mutated SNOMED ECL 2.2 ASTs
// ---------------------------------------------------------------------------

/// Bounded clinical & product SNOMED CT concepts so valid queries stay fast.
const SCT_ANCHORS: &[(&str, &str)] = &[
    ("73211009", "Diabetes mellitus"),
    ("44054006", "Diabetes mellitus type 2"),
    ("38341003", "Hypertensive disorder"),
    ("195967001", "Asthma"),
    ("233604007", "Pneumonia"),
    ("22298006", "Myocardial infarction"),
    ("113331007", "Endocrine system structure"),
    ("39057004", "Pulmonary valve structure"),
    ("49755003", "Morphologically abnormal structure"),
    ("123037004", "Body structure"),
    ("373873005", "Pharmaceutical / biologic product"),
    ("763158003", "Medicinal product"),
];

const SCT_ATTRS: &[(&str, &str)] = &[
    ("363698007", "Finding site"),
    ("116676008", "Associated morphology"),
    ("246075003", "Causative agent"),
    ("272741003", "Laterality"),
    ("370135005", "Pathological process"),
    ("263502005", "Clinical course"),
];

const SCT_CONCRETE_ATTRS: &[&str] = &[
    "1142139005", // Count of base of active ingredient
    "1142135004", // Presentation strength numerator value
    "1142136003", // Presentation strength denominator value
    "1142142004", // Concentration strength numerator value
];

const SCT_REFSETS: &[&str] = &[
    "446608001",
    "900000000000497000",
    "447562003",
    "900000000000489007",
    "900000000000527005",
    "700043003",
    "900000000000509007",
];

fn pick_sct_concept(ed: &EditionSample, rng: &mut Rng) -> (String, String) {
    if !ed.active_codes.is_empty() && rng.gen_bool(35, 100) {
        let (c, d) = pick(rng, &ed.active_codes);
        return (c.clone(), d.clone());
    }
    let (c, d) = *pick(rng, SCT_ANCHORS);
    (c.to_string(), d.to_string())
}

fn pick_sct_attr(ed: &EditionSample, rng: &mut Rng) -> String {
    if !ed.attributes.is_empty() && rng.gen_bool(30, 100) {
        return pick(rng, &ed.attributes).0.clone();
    }
    pick(rng, SCT_ATTRS).0.to_string()
}

fn pick_sct_concrete(ed: &EditionSample, rng: &mut Rng) -> String {
    if !ed.concrete_props.is_empty() && rng.gen_bool(35, 100) {
        return pick(rng, &ed.concrete_props).clone();
    }
    (*pick(rng, SCT_CONCRETE_ATTRS)).to_string()
}

fn pick_sct_refset(ed: &EditionSample, rng: &mut Rng) -> String {
    if !ed.refsets.is_empty() && rng.gen_bool(35, 100) {
        return pick(rng, &ed.refsets).clone();
    }
    (*pick(rng, SCT_REFSETS)).to_string()
}

fn format_sct_ref(code: &str, term: &str, rng: &mut Rng) -> String {
    if !term.is_empty() && !term.contains('|') && rng.gen_bool(25, 100) {
        format!("{code} |{term}|")
    } else {
        code.to_string()
    }
}

fn gen_ecl_cardinality(rng: &mut Rng) -> &'static str {
    pick(
        rng,
        &["[0..0]", "[1..*]", "[2..3]", "[0..*]", "[0..1]", "[1..2]"],
    )
}

fn gen_ecl_concrete_comparison(rng: &mut Rng) -> String {
    let op = *pick(rng, &["=", "!=", "<", "<=", ">", ">="]);
    match rng.gen_range(8) {
        0 => format!("{op} #{}", gen_inclusive(rng, 0, 500)),
        1 => format!("{op} #0.{}", gen_inclusive(rng, 1, 95)),
        2 => format!("{op} #-{}", gen_inclusive(rng, 1, 10)),
        3 => format!("{op} #1"),
        4 => format!("{op} #0.5"),
        5 => {
            let s = *pick(rng, &["500", "str", "tablet", "C80.9"]);
            format!("{} \"{s}\"", *pick(rng, &["=", "!="]))
        }
        6 => format!("{} \"a\\\"b\"", *pick(rng, &["=", "!="])),
        _ => format!("{} \"\"", *pick(rng, &["=", "!="])),
    }
}

fn gen_ecl_sub_expr(ed: &EditionSample, rng: &mut Rng, depth: usize) -> String {
    let (c, term) = pick_sct_concept(ed, rng);
    let cref = format_sct_ref(&c, &term, rng);
    if depth >= 3 {
        let op = *pick(rng, &["<<", "<", ">>", ">", "<!", ">!", "<<!", ">>!"]);
        return format!("{op} {cref}");
    }

    match rng.gen_range(12) {
        0..=3 => {
            let op = *pick(rng, &["<<", "<", ">>", ">", "<!", ">!", "<<!", ">>!"]);
            format!("{op} {cref}")
        }
        4 => {
            let rs = pick_sct_refset(ed, rng);
            format!("^ {rs}")
        }
        5 => {
            // Bounded wildcard intersected with a clinical anchor so we never blow up
            let op = *pick(rng, &["<<", "<"]);
            format!("(* AND {op} {cref})")
        }
        6 => {
            // Top / bottom operator over bounded hierarchy
            let tb = *pick(rng, &["!!>", "!!<"]);
            format!("{tb} << {c}")
        }
        7 => {
            // Dotted attribute chain: (<< X).A or (<< X).A.B
            let a1 = pick_sct_attr(ed, rng);
            if rng.gen_bool(45, 100) {
                let a2 = *pick(rng, &["272741003", "363698007", "116676008"]);
                format!("(<< {c}).{a1}.{a2}")
            } else {
                format!("(<< {c}).{a1}")
            }
        }
        8 => {
            // Description filter {{ D ... }}
            let filter = match rng.gen_range(5) {
                0 => {
                    let w = *pick(rng, &["diabetes", "heart", "acute", "valve", "pain"]);
                    format!("term = \"{w}\"")
                }
                1 => {
                    let w = *pick(rng, &["diab*", "card*", "hyper*"]);
                    let lang = *pick(rng, &["en", "es", "nl"]);
                    format!("term = wild:\"{w}\", language = {lang}")
                }
                2 => "language = (en, es)".to_string(),
                3 => {
                    let d = *pick(rng, &["en-US", "en-GB"]);
                    format!("dialect = {d} (preferred)")
                }
                _ => "term = match:\"finding\", active = true".to_string(),
            };
            format!("<< {c} {{{{ D {filter} }}}}")
        }
        9 => {
            // Member filter {{ M ... }}
            if !ed.record_refsets.is_empty() && rng.gen_bool(35, 100) {
                let (rr, fields) = pick(rng, &ed.record_refsets);
                if let Some(f0) = fields.first() {
                    format!("^ {rr} {{{{ M {f0} != \"\" }}}}")
                } else {
                    format!("^ {rr} {{{{ M active = true }}}}")
                }
            } else {
                match rng.gen_range(4) {
                    0 => "^ 446608001 {{ M mapTarget = \"C80.9\" }}".to_string(),
                    1 => "^ 447562003 {{ M mapGroup = #1, mapPriority = #1 }}".to_string(),
                    2 => "^ 900000000000489007 {{ M effectiveTime >= \"20200101\" }}".to_string(),
                    _ => format!("^ 900000000000527005 {{{{ M targetComponentId = << {c} }}}}"),
                }
            }
        }
        10 => {
            // Concept filter {{ C ... }}
            let flt = *pick(
                rng,
                &[
                    "active = true, definitionStatus = primitive",
                    "moduleId = 900000000000207008",
                    "effectiveTime >= \"20200101\"",
                    "active = false",
                ],
            );
            format!("<< {c} {{{{ C {flt} }}}}")
        }
        _ => {
            // History supplement {{ + HISTORY-MIN/MOD/MAX }}
            let h = *pick(rng, &["HISTORY-MIN", "HISTORY-MOD", "HISTORY-MAX"]);
            format!("<< {c} {{{{ + {h} }}}}")
        }
    }
}

fn gen_ecl_attribute(ed: &EditionSample, rng: &mut Rng, depth: usize) -> String {
    let with_card = rng.gen_bool(45, 100);
    let card_prefix = if with_card {
        format!("{} ", gen_ecl_cardinality(rng))
    } else {
        String::new()
    };

    match rng.gen_range(5) {
        0 => {
            // Concrete value attribute
            let ca = pick_sct_concrete(ed, rng);
            let cmp = gen_ecl_concrete_comparison(rng);
            format!("{card_prefix}{ca} {cmp}")
        }
        1 => {
            // Reverse attribute
            let rev_attr = *pick(rng, &["116680003", "363698007", "116676008"]);
            let (tgt, _) = pick_sct_concept(ed, rng);
            format!("{card_prefix}R {rev_attr} = << {tgt}")
        }
        _ => {
            // Normal concept attribute
            let attr = pick_sct_attr(ed, rng);
            let op = *pick(rng, &["=", "!="]);
            let val = if depth < 2 && rng.gen_bool(30, 100) {
                format!("({})", gen_ecl_sub_expr(ed, rng, depth + 1))
            } else {
                let (tgt, _) = pick_sct_concept(ed, rng);
                let constraint_op = *pick(rng, &["<<", "<", ""]);
                if constraint_op.is_empty() {
                    tgt
                } else {
                    format!("{constraint_op} {tgt}")
                }
            };
            format!("{card_prefix}{attr} {op} {val}")
        }
    }
}

fn gen_valid_ecl_ast(ed: &EditionSample, rng: &mut Rng) -> (String, &'static str) {
    match rng.gen_range(8) {
        0 => {
            // Refined expression with role group(s) & optional cardinalities
            let anchor = *pick(rng, &["73211009", "404684003", "373873005", "195967001"]);
            let g1_card = if rng.gen_bool(50, 100) {
                format!("{} ", gen_ecl_cardinality(rng))
            } else {
                String::new()
            };
            let a1 = gen_ecl_attribute(ed, rng, 1);
            let a2 = gen_ecl_attribute(ed, rng, 1);
            let conj = *pick(rng, &[",", "AND", "OR"]);
            let expr = if rng.gen_bool(45, 100) {
                let a3 = gen_ecl_attribute(ed, rng, 2);
                format!("<< {anchor} : {g1_card}{{ {a1} {conj} {a2} }}, {{ {a3} }}")
            } else {
                format!("<< {anchor} : {g1_card}{{ {a1} {conj} {a2} }}")
            };
            (expr, "ecl-valid-refinement-groups")
        }
        1 => {
            // Concrete refinement on pharmaceutical product
            let ca = pick_sct_concrete(ed, rng);
            let cmp = gen_ecl_concrete_comparison(rng);
            let expr = format!("<< 373873005 : {ca} {cmp}");
            (expr, "ecl-valid-concrete")
        }
        2 => {
            // Reverse attribute refinement
            let (base, _) = pick_sct_concept(ed, rng);
            let (tgt, _) = pick_sct_concept(ed, rng);
            let rev = *pick(rng, &["116680003", "363698007"]);
            let expr = format!("<< {base} : R {rev} = << {tgt}");
            (expr, "ecl-valid-reverse-attr")
        }
        3 => {
            // Dotted attribute chain
            let (base, _) = pick_sct_concept(ed, rng);
            let a1 = pick_sct_attr(ed, rng);
            let expr = if rng.gen_bool(50, 100) {
                let a2 = *pick(rng, &["272741003", "363698007"]);
                format!("(<< {base}).{a1}.{a2}")
            } else {
                format!("(<< {base}).{a1}")
            };
            (expr, "ecl-valid-dotted")
        }
        4 => {
            // Chained MINUS / AND / OR with 2-3 sub-expressions
            let e1 = gen_ecl_sub_expr(ed, rng, 1);
            let e2 = gen_ecl_sub_expr(ed, rng, 1);
            let op1 = *pick(rng, &["AND", "OR", "MINUS"]);
            let expr = if rng.gen_bool(55, 100) {
                let e3 = gen_ecl_sub_expr(ed, rng, 2);
                let op2 = *pick(rng, &["MINUS", "AND", "OR"]);
                format!("(({e1}) {op1} ({e2})) {op2} ({e3})")
            } else {
                format!("({e1}) {op1} ({e2})")
            };
            (expr, "ecl-valid-compound-bool")
        }
        5 => {
            // Deep nested parens (depth 4..=10, <= 12)
            let inner = gen_ecl_sub_expr(ed, rng, 1);
            let depth = gen_inclusive(rng, 4, 10);
            let expr = format!("{}{}{}", "(".repeat(depth), inner, ")".repeat(depth));
            (expr, "ecl-valid-deep-parens")
        }
        6 => {
            // History supplement combined with compound/refinement
            let h1 = *pick(rng, &["HISTORY-MIN", "HISTORY-MOD", "HISTORY-MAX"]);
            let h2 = *pick(rng, &["HISTORY-MIN", "HISTORY-MOD", "HISTORY-MAX"]);
            let (c1, _) = pick_sct_concept(ed, rng);
            let (c2, _) = pick_sct_concept(ed, rng);
            let op = *pick(rng, &["MINUS", "AND", "OR"]);
            let expr = format!("(<< {c1} {{{{ + {h1} }}}}) {op} (<< {c2} {{{{ + {h2} }}}})");
            (expr, "ecl-valid-history-compound")
        }
        _ => {
            // Direct ECL 2.2 filter ({{ D }}, {{ M }}, {{ C }}) or hierarchy ops
            let expr = gen_ecl_sub_expr(ed, rng, 0);
            (expr, "ecl-valid-filter-or-op")
        }
    }
}

fn mutate_ecl(base: &str, ed: &EditionSample, rng: &mut Rng) -> (String, &'static str) {
    let (c, _) = pick_sct_concept(ed, rng);
    match rng.gen_range(12) {
        0 => {
            // Drop a closing delimiter
            let mutated = drop_last_delimiter(base, &[')', '}', '"', ']', '|'])
                .unwrap_or_else(|| format!("({base}"));
            (mutated, "ecl-mut-unclosed-delim")
        }
        1 => {
            // Swap / corrupt operator
            let mutated = if base.contains("<<") {
                base.replacen("<<", pick(rng, &["<<<", "<=<", "!<"]), 1)
            } else if base.contains("AND") {
                base.replacen("AND", pick(rng, &["&&", "ANDD", "AND OR"]), 1)
            } else if base.contains("MINUS") {
                base.replacen("MINUS", pick(rng, &["--", "NOT", "MINUS MINUS"]), 1)
            } else {
                format!("<<< {c}")
            };
            (mutated, "ecl-mut-bad-op")
        }
        2 => {
            // Invalid cardinality bounds
            let bad_card = *pick(rng, &["[3..1]", "[5..2]", "[*..1]", "[0..0..1]", "[-1..2]"]);
            (
                format!("<< {c} : {bad_card} 363698007 = << 123037004"),
                "ecl-mut-bad-cardinality",
            )
        }
        3 => {
            // Mismatched concrete literal types or concrete value on non-concrete attr
            let mutated = match rng.gen_range(4) {
                0 => "<< 373873005 : 1142139005 = #\"notnum\"".to_string(),
                1 => "<< 373873005 : 1142139005 >= #1.2.3".to_string(),
                2 => format!("<< {c} : 363698007 = #42"),
                _ => format!("<< {c} : 363698007 = \"literal\""),
            };
            (mutated, "ecl-mut-concrete-mismatch")
        }
        4 => {
            // Inject whitespace / tabs / newlines / Unicode / comments
            let inj = *pick(
                rng,
                &[
                    "\t\n",
                    "\u{00A0}",
                    " /* comment */ ",
                    " /* unterminated ",
                    " café ",
                    " α ",
                ],
            );
            let split_at = base
                .char_indices()
                .nth(base.chars().count() / 2)
                .map(|(i, _)| i)
                .unwrap_or(0);
            let mut out = String::with_capacity(base.len() + inj.len());
            out.push_str(&base[..split_at]);
            out.push_str(inj);
            out.push_str(&base[split_at..]);
            (out, "ecl-mut-ws-unicode-comment")
        }
        5 => {
            // Duplicate or conflicting modifiers
            let mutated = match rng.gen_range(4) {
                0 => format!("<< {c} {{{{ + HISTORY-MIN }}}} {{{{ + HISTORY-MAX }}}}"),
                1 => format!("<< {c} : R R 116680003 = << 73211009"),
                2 => format!("<< {c} : [1..*] [0..1] 363698007 = << 123037004"),
                _ => format!("<< >> {c}"),
            };
            (mutated, "ecl-mut-dup-modifier")
        }
        6 => {
            // Mutate filter field names or unknown filter type
            let mutated = match rng.gen_range(4) {
                0 => "^ 446608001 {{ M nonexistentField = \"C80.9\" }}".to_string(),
                1 => format!("<< {c} {{{{ D bogusDescProp = \"abc\" }}}}"),
                2 => format!("<< {c} {{{{ C badConceptProp = true }}}}"),
                _ => format!("<< {c} {{{{ Z active = true }}}}"),
            };
            (mutated, "ecl-mut-bad-filter-field")
        }
        7 => {
            // Empty sub-expressions / empty pipe / trailing colon
            let mutated = match rng.gen_range(5) {
                0 => format!("<< {c} AND ()"),
                1 => format!("<< {c} : {{}}"),
                2 => format!("<< {c} : "),
                3 => format!("<< {c} ||"),
                _ => "^ ".to_string(),
            };
            (mutated, "ecl-mut-empty-subexpr")
        }
        8 => {
            // Truncated tail
            let drop_n = gen_inclusive(rng, 1, 5);
            (drop_tail_chars(base, drop_n), "ecl-mut-truncated")
        }
        9 => {
            // Over-nested unbalanced parens (depth 10..=12, missing 1..=2 closes)
            let d = gen_inclusive(rng, 10, 12);
            let miss = gen_inclusive(rng, 1, 2);
            (
                format!("{}<< {c}{}", "(".repeat(d), ")".repeat(d - miss)),
                "ecl-mut-unbalanced-deep-parens",
            )
        }
        10 => {
            // Bad dotted attribute chain
            let mutated = match rng.gen_range(3) {
                0 => format!("(<< {c})..363698007"),
                1 => format!("(<< {c})."),
                _ => ".363698007".to_string(),
            };
            (mutated, "ecl-mut-bad-dotted")
        }
        _ => {
            // Unclosed string escape in description/member filter
            let mutated = match rng.gen_range(3) {
                0 => format!("<< {c} {{{{ D term = \"unterminated\\\" }}}}"),
                1 => format!("<< {c} {{{{ D term = wild:\"\" }}}}"),
                _ => format!("<< {c} {{{{ D language = () }}}}"),
            };
            (mutated, "ecl-mut-bad-filter-val")
        }
    }
}

fn gen_surface_ecl(
    sct_ed: &EditionSample,
    rng: &mut Rng,
    count_cases: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    for idx in 0..count_cases {
        let is_mutated = idx % 5 >= 3; // 60% valid-but-hairy, 40% adversarial/mutated
        let (valid_ecl, valid_sub) = gen_valid_ecl_ast(sct_ed, rng);
        let (ecl, sub) = if is_mutated {
            let (m1, msub) = mutate_ecl(&valid_ecl, sct_ed, rng);
            // Occasionally stack a second mutation for deeper parser stress
            if rng.gen_bool(25, 100) {
                let (m2, _) = mutate_ecl(&m1, sct_ed, rng);
                (m2, msub)
            } else {
                (m1, msub)
            }
        } else {
            (valid_ecl, valid_sub)
        };

        let cnt = bounded_count(rng);
        match idx % 4 {
            0 | 1 => {
                // POST /ValueSet/$expand with inline compose constraint filter
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res(
                            "valueSet",
                            ecl_vs(&format!("urn:advg:ecl:{rel}:{idx}"), &ecl),
                        ),
                        p_int("count", cnt),
                    ]),
                ));
            }
            2 => {
                // Implicit ?fhir_vs=ecl/... (alternate POST and GET)
                let imp = ecl_implicit_url(&ecl);
                if rng.gen_bool(50, 100) {
                    cases.push(FuzzCase::post(
                        next_id(),
                        FAM,
                        sub,
                        rel,
                        "/ValueSet/$expand",
                        params(vec![p_uri("url", imp), p_int("count", cnt)]),
                    ));
                } else {
                    let cnt_s = cnt.to_string();
                    cases.push(FuzzCase::get(
                        next_id(),
                        FAM,
                        sub,
                        rel,
                        qs(
                            "/ValueSet/$expand",
                            [("url", imp.as_str()), ("count", cnt_s.as_str())],
                        ),
                    ));
                }
            }
            _ => {
                // POST /ValueSet/$validate-code against the ECL ValueSet
                let (probe_code, _) = pick_sct_concept(sct_ed, rng);
                let code_val = if rng.gen_bool(30, 100) {
                    // Validate a post-coordinated SCG against the ECL ValueSet
                    format!("{probe_code} : 363698007 = 113331007")
                } else {
                    probe_code
                };
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/ValueSet/$validate-code",
                    params(vec![
                        p_res(
                            "valueSet",
                            ecl_vs(&format!("urn:advg:eclvc:{rel}:{idx}"), &ecl),
                        ),
                        p_uri("system", SCT),
                        p_code("code", code_val),
                    ]),
                ));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Surface B: Mutated SNOMED CT Post-Coordinated Expressions (SCGs)
// ---------------------------------------------------------------------------

const SCG_SPECIAL_TERMS: &[&str] = &[
    "Diabetes mellitus (disorder)",
    "Type 2 / non-insulin-dependent",
    "Crohn's disease, acute",
    "Café-au-lait spot",
    "Finding site [body structure]",
    "Pain (sensation) - severe",
];

fn gen_scg_focus(ed: &EditionSample, rng: &mut Rng) -> String {
    let (c, term) = pick_sct_concept(ed, rng);
    if rng.gen_bool(35, 100) {
        let pipe = if rng.gen_bool(50, 100) {
            (*pick(rng, SCG_SPECIAL_TERMS)).to_string()
        } else if !term.is_empty() && !term.contains('|') {
            term
        } else {
            "Clinical concept".to_string()
        };
        format!("{c} |{pipe}|")
    } else {
        c
    }
}

fn gen_scg_attr_assignment(ed: &EditionSample, rng: &mut Rng, depth: usize) -> String {
    match rng.gen_range(5) {
        0 => {
            // Concrete numeric value
            let ca = pick_sct_concrete(ed, rng);
            let num = match rng.gen_range(4) {
                0 => format!("#{}", gen_inclusive(rng, 1, 500)),
                1 => format!("#0.{}", gen_inclusive(rng, 1, 99)),
                2 => format!("#-{}", gen_inclusive(rng, 1, 5)),
                _ => "#250.5".to_string(),
            };
            format!("{ca} = {num}")
        }
        1 => {
            // Concrete string value (with optional escape)
            let ca = pick_sct_concrete(ed, rng);
            let s = *pick(rng, &["500mg", "oral", "a\\\"b", "café"]);
            format!("{ca} = \"{s}\"")
        }
        2 if depth < 2 => {
            // Nested sub-expression attribute value (A : B = C)
            let attr = pick_sct_attr(ed, rng);
            let inner_focus = gen_scg_focus(ed, rng);
            let inner_attr = gen_scg_attr_assignment(ed, rng, depth + 1);
            format!("{attr} = ({inner_focus} : {inner_attr})")
        }
        _ => {
            let attr = pick_sct_attr(ed, rng);
            let val = gen_scg_focus(ed, rng);
            format!("{attr} = {val}")
        }
    }
}

fn gen_valid_scg(ed: &EditionSample, rng: &mut Rng) -> (String, &'static str) {
    let prefix = *pick(rng, &["", "", "=== ", "<<< "]);
    let n_focus = gen_inclusive(rng, 1, 3);
    let focuses: Vec<String> = (0..n_focus).map(|_| gen_scg_focus(ed, rng)).collect();
    let head = format!("{prefix}{}", focuses.join(" + "));

    match rng.gen_range(5) {
        0 => {
            // Multi-focus without refinement (or with ===/<<< prefix)
            (head, "scg-valid-focus")
        }
        1 => {
            // Ungrouped attribute refinement(s)
            let a1 = gen_scg_attr_assignment(ed, rng, 0);
            if rng.gen_bool(45, 100) {
                let a2 = gen_scg_attr_assignment(ed, rng, 1);
                (format!("{head} : {a1}, {a2}"), "scg-valid-ungrouped")
            } else {
                (format!("{head} : {a1}"), "scg-valid-ungrouped")
            }
        }
        2 => {
            // Single role group with 1-2 attributes
            let a1 = gen_scg_attr_assignment(ed, rng, 0);
            let a2 = gen_scg_attr_assignment(ed, rng, 1);
            (format!("{head} : {{ {a1}, {a2} }}"), "scg-valid-role-group")
        }
        3 => {
            // Multi role groups
            let a1 = gen_scg_attr_assignment(ed, rng, 1);
            let a2 = gen_scg_attr_assignment(ed, rng, 1);
            let a3 = gen_scg_attr_assignment(ed, rng, 1);
            (
                format!("{head} : {{ {a1}, {a2} }}, {{ {a3} }}"),
                "scg-valid-multi-group",
            )
        }
        _ => {
            // Nested sub-expression inside role group
            let attr = pick_sct_attr(ed, rng);
            let inner = gen_scg_focus(ed, rng);
            let inner_a = gen_scg_attr_assignment(ed, rng, 2);
            (
                format!("{head} : {{ {attr} = ({inner} : {inner_a}) }}"),
                "scg-valid-nested-subexpr",
            )
        }
    }
}

fn mutate_scg(base: &str, ed: &EditionSample, rng: &mut Rng) -> (String, &'static str) {
    let (c, _) = pick_sct_concept(ed, rng);
    match rng.gen_range(10) {
        0 => (format!("{c} :"), "scg-mut-trailing-colon"),
        1 => {
            let bad = pick(
                rng,
                &[
                    format!("{c} : {{}}"),
                    format!("{c} : {{ , }}"),
                    format!("{c} : {{ 363698007 = 113331007 }}, {{}}"),
                ],
            )
            .clone();
            (bad, "scg-mut-empty-group")
        }
        2 => {
            // Nested role groups (spec forbids role groups inside role groups)
            (
                format!("{c} : {{ 363698007 = 113331007, {{ 116676008 = 49755003 }} }}"),
                "scg-mut-nested-group",
            )
        }
        3 => {
            // Duplicate `=` or missing `=`
            let bad = match rng.gen_range(3) {
                0 => format!("{c} : 363698007 == 113331007"),
                1 => format!("{c} : 363698007 = = 113331007"),
                _ => format!("{c} : 363698007 113331007"),
            };
            (bad, "scg-mut-bad-equals")
        }
        4 => {
            // Bogus concept IDs
            let bogus = *pick(
                rng,
                &[
                    "999999999999999999",
                    "0",
                    "00123",
                    "12345abc",
                    "123456789012345678901234567890",
                ],
            );
            (
                format!("{bogus} : 363698007 = {c}"),
                "scg-mut-bogus-concept-id",
            )
        }
        5 => {
            // Huge / malformed concrete numbers
            let bad_num = *pick(
                rng,
                &[
                    "#99999999999999999999999999",
                    "#1e309",
                    "#-",
                    "#1.2.3",
                    "#NaN",
                    "#",
                ],
            );
            (
                format!("763158003 : 1142139005 = {bad_num}"),
                "scg-mut-bad-concrete-num",
            )
        }
        6 => {
            // Bad pipe terms
            let bad = match rng.gen_range(4) {
                0 => format!("{c} |unclosed pipe"),
                1 => format!("{c} ||"),
                2 => format!("|leading pipe| {c}"),
                _ => format!("{c} |a|b|"),
            };
            (bad, "scg-mut-bad-pipes")
        }
        7 => {
            // Bad prefix or double `+`
            let bad = match rng.gen_range(4) {
                0 => format!("==== {c}"),
                1 => format!("<<< === {c}"),
                2 => format!("{c} + + 38341003"),
                _ => format!("{c} + "),
            };
            (bad, "scg-mut-bad-prefix-plus")
        }
        8 => {
            // Drop a closing delimiter from valid SCG
            let mutated = drop_last_delimiter(base, &[')', '}', '"', '|'])
                .unwrap_or_else(|| format!("({base}"));
            (mutated, "scg-mut-unclosed-delim")
        }
        _ => {
            // Embedded control/Unicode/trailing comma
            let bad = match rng.gen_range(3) {
                0 => format!("{c} : 363698007 = 113331007,"),
                1 => format!("{c}\t:\n363698007 = \"unterminated"),
                _ => format!("{c} : 363698007 = ({c} : )"),
            };
            (bad, "scg-mut-syntax-corrupt")
        }
    }
}

fn gen_surface_scg(
    sct_ed: &EditionSample,
    rng: &mut Rng,
    count_cases: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    for idx in 0..count_cases {
        let is_mutated = idx % 11 >= 6; // ~55% valid, ~45% mutated
        let (valid_scg, valid_sub) = gen_valid_scg(sct_ed, rng);
        let (scg, sub) = if is_mutated {
            mutate_scg(&valid_scg, sct_ed, rng)
        } else {
            (valid_scg, valid_sub)
        };

        match idx % 5 {
            0 => {
                // $lookup
                let mut ps = vec![p_uri("system", SCT), p_code("code", scg)];
                if rng.gen_bool(50, 100) {
                    ps.push(p_code("property", "*"));
                }
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/CodeSystem/$lookup",
                    params(ps),
                ));
            }
            1 => {
                // CodeSystem/$validate-code
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![p_uri("url", SCT), p_code("code", scg)]),
                ));
            }
            2 => {
                // ValueSet/$validate-code against implicit SNOMED VS
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/ValueSet/$validate-code",
                    params(vec![
                        p_uri("url", format!("{SCT}?fhir_vs")),
                        p_uri("system", SCT),
                        p_code("code", scg),
                    ]),
                ));
            }
            3 => {
                // $subsumes comparing two SCGs (or an SCG and a simple concept)
                let other = if rng.gen_bool(50, 100) {
                    gen_valid_scg(sct_ed, rng).0
                } else {
                    pick_sct_concept(sct_ed, rng).0
                };
                let (a, b) = if rng.gen_bool(50, 100) {
                    (scg, other)
                } else {
                    (other, scg)
                };
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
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
                // $expand with listed SCG concept(s) + bounded count
                let cnt = bounded_count(rng);
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res(
                            "valueSet",
                            json!({
                                "resourceType": "ValueSet",
                                "url": format!("urn:advg:scg:vs:{rel}:{idx}"),
                                "status": "active",
                                "compose": {
                                    "include": [{
                                        "system": SCT,
                                        "concept": [{"code": scg}],
                                    }]
                                }
                            }),
                        ),
                        p_int("count", cnt),
                    ]),
                ));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Surface C: Mutated VCL Expressions
// ---------------------------------------------------------------------------

fn vcl_synth_cs(url: &str) -> Value {
    json!({
        "resourceType": "CodeSystem",
        "id": "advg-vcl-cs",
        "url": url,
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "hierarchyMeaning": "is-a",
        "property": [
            {"code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code"},
            {"code": "group", "uri": "urn:advg:vcl:prop:group", "type": "code"},
            {"code": "tag", "uri": "urn:advg:vcl:prop:tag", "type": "string"},
        ],
        "concept": [
            {
                "code": "root",
                "display": "Root Node",
                "property": [{"code": "group", "valueCode": "core"}],
                "concept": [
                    {
                        "code": "alpha",
                        "display": "Alpha Café",
                        "property": [
                            {"code": "group", "valueCode": "g1"},
                            {"code": "tag", "valueString": "a;b\"c"},
                        ],
                        "concept": [
                            {
                                "code": "alpha1",
                                "display": "Alpha One",
                                "property": [{"code": "group", "valueCode": "g1"}],
                            }
                        ]
                    },
                    {
                        "code": "beta",
                        "display": "Beta Node",
                        "property": [
                            {"code": "group", "valueCode": "g2"},
                            {"code": "tag", "valueString": "plain"},
                        ]
                    }
                ]
            },
            {
                "code": "gamma",
                "display": "Gamma Leaf",
                "property": [{"code": "group", "valueCode": "g2"}]
            }
        ]
    })
}

fn gen_vcl_filter_atom(rng: &mut Rng, sys_codes: &[&str], vs_ref: &str) -> String {
    match rng.gen_range(12) {
        0 => format!("group={}", *pick(rng, &["g1", "g2", "core"])),
        1 => format!("concept<<{}", *pick(rng, sys_codes)),
        2 => format!("concept<{}", *pick(rng, sys_codes)),
        3 => format!("concept~<<{}", *pick(rng, sys_codes)),
        4 => format!("concept>>{}", *pick(rng, sys_codes)),
        5 => format!("concept<!{}", *pick(rng, sys_codes)),
        6 => format!("concept!!<{}", *pick(rng, sys_codes)),
        7 => {
            // `in` / `not-in` with brace list or VS URI
            let op = *pick(rng, &["^", "~^"]);
            if rng.gen_bool(60, 100) {
                let v1 = *pick(rng, &["g1", "g2", "core"]);
                let v2 = *pick(rng, &["g2", "core", "g1"]);
                format!("group{op}{{{v1},{v2}}}")
            } else {
                format!("group{op}{vs_ref}")
            }
        }
        8 => {
            // `of` filter (single code or brace list)
            if rng.gen_bool(55, 100) {
                format!("{}.parent", *pick(rng, sys_codes))
            } else {
                let c1 = *pick(rng, sys_codes);
                let c2 = *pick(rng, sys_codes);
                format!("{{{c1},{c2}}}.parent")
            }
        }
        9 => {
            // `regex` filter with escapes / non-ASCII
            let pat = *pick(
                rng,
                &[
                    "^A.*",
                    "^[a-z]+1?$",
                    "Café|Beta",
                    "a\\\"b",
                    "\\\\d+",
                    "^Alpha.*$",
                ],
            );
            format!("display/\"{pat}\"")
        }
        10 => {
            // `exists` filter
            let b = *pick(rng, &["true", "false"]);
            format!("tag?{b}")
        }
        _ => {
            // Quoted string equality with escapes & non-ASCII
            let val = *pick(
                rng,
                &[
                    "\"plain\"",
                    "\"a;b\\\"c\"",
                    "\"café\\\\x\"",
                    "\"α-β,γ\"",
                    "\"hello world\"",
                ],
            );
            format!("tag={val}")
        }
    }
}

fn gen_valid_vcl(
    rng: &mut Rng,
    synth_sys: &str,
    vs_g1: &str,
    vs_groups: &str,
) -> (String, &'static str) {
    let synth_codes = &["root", "alpha", "alpha1", "beta", "gamma"];
    let gender_codes = &["male", "female", "other", "unknown"];

    match rng.gen_range(8) {
        0 => {
            // Conjunction of 2-3 filters inside (synth_sys)(...)
            let f1 = gen_vcl_filter_atom(rng, synth_codes, vs_groups);
            let f2 = gen_vcl_filter_atom(rng, synth_codes, vs_groups);
            let expr = if rng.gen_bool(45, 100) {
                let f3 = gen_vcl_filter_atom(rng, synth_codes, vs_groups);
                format!("({synth_sys})({f1},{f2},{f3})")
            } else {
                format!("({synth_sys})({f1},{f2})")
            };
            (expr, "vcl-valid-conj-filters")
        }
        1 => {
            // Disjunction + nested exclusion
            let f1 = gen_vcl_filter_atom(rng, synth_codes, vs_groups);
            let c_ex = *pick(rng, synth_codes);
            let c_in = *pick(rng, synth_codes);
            let expr = format!("({synth_sys})(({f1};{c_in})-{c_ex})");
            (expr, "vcl-valid-disj-excl")
        }
        2 => {
            // ValueSet inclusion/exclusion via ^
            let expr = if rng.gen_bool(50, 100) {
                format!("(({synth_sys})*)-(^{vs_g1})")
            } else {
                format!("(^{ADMIN_GENDER_VS});(^{vs_g1})")
            };
            (expr, "vcl-valid-vs-caret")
        }
        3 => {
            // Built-in system (ADMIN_GENDER or ISO3166) with disjunction/exclusion/wildcard
            let expr = if rng.gen_bool(55, 100) {
                let g1 = *pick(rng, gender_codes);
                let g2 = *pick(rng, gender_codes);
                match rng.gen_range(3) {
                    0 => format!("({ADMIN_GENDER})({g1};{g2})"),
                    1 => format!("({ADMIN_GENDER})(*-{g1})"),
                    _ => format!("({ADMIN_GENDER})({g1},concept<<{g2})"),
                }
            } else {
                let c1 = *pick(rng, &["US", "CA", "GB", "DE", "FR", "JP"]);
                let c2 = *pick(rng, &["AU", "NZ", "NL", "ES", "BR"]);
                format!("({ISO3166})({c1};{c2})")
            };
            (expr, "vcl-valid-builtin")
        }
        4 => {
            // Nested sub-filter { ... } / multi-op chain
            let f1 = gen_vcl_filter_atom(rng, synth_codes, vs_groups);
            let f2 = gen_vcl_filter_atom(rng, synth_codes, vs_groups);
            let expr = format!("({synth_sys})({f1};({f2}))");
            (expr, "vcl-valid-nested-sub")
        }
        5 => {
            // Cross-system disjunction or conjunction
            let g = *pick(rng, gender_codes);
            let c = *pick(rng, synth_codes);
            let op = *pick(rng, &[";", ","]);
            (
                format!("({ADMIN_GENDER}){g}{op}({synth_sys}){c}"),
                "vcl-valid-cross-sys",
            )
        }
        6 => {
            // Deep paren nesting (depth 4..=9, <= 12)
            let d = gen_inclusive(rng, 4, 9);
            let g = *pick(rng, gender_codes);
            (
                format!("({ADMIN_GENDER}){}{g}{}", "(".repeat(d), ")".repeat(d)),
                "vcl-valid-deep-parens",
            )
        }
        _ => {
            // Versioned system + single filter atom with whitespace/tab
            let f1 = gen_vcl_filter_atom(rng, synth_codes, vs_groups);
            let ws = *pick(rng, &[" ", "\t", "  "]);
            (
                format!("({synth_sys}|1.0){ws}({f1})"),
                "vcl-valid-versioned-ws",
            )
        }
    }
}

fn mutate_vcl(base: &str, synth_sys: &str, rng: &mut Rng) -> (String, &'static str) {
    match rng.gen_range(10) {
        0 => {
            // Drop closing paren / brace / quote
            let mutated =
                drop_last_delimiter(base, &[')', '}', '"']).unwrap_or_else(|| format!("({base}"));
            (mutated, "vcl-mut-unclosed-delim")
        }
        1 => {
            // Empty quotes / unclosed quote with escape
            let bad = pick(
                rng,
                &[
                    format!("({synth_sys})(tag=\"\")"),
                    format!("({synth_sys})(display/\"unclosed\\\")"),
                    format!("({synth_sys})(tag=\"abc)"),
                ],
            )
            .clone();
            (bad, "vcl-mut-bad-quotes")
        }
        2 => {
            // Stray `;`, `,`, `-`, `^`, `{}`
            let bad = pick(
                rng,
                &[
                    format!("({synth_sys})(;alpha)"),
                    format!("({synth_sys})(alpha;;beta)"),
                    format!("({synth_sys})(alpha,)"),
                    format!("({synth_sys})({{}})"),
                    "^".to_string(),
                    ";;-".to_string(),
                ],
            )
            .clone();
            (bad, "vcl-mut-stray-punct")
        }
        3 => {
            // Invalid operators or non-quoted regex / non-bool exists
            let bad = pick(
                rng,
                &[
                    format!("({synth_sys})(group===g1)"),
                    format!("({synth_sys})(concept<<<root)"),
                    format!("({synth_sys})(concept~<root)"),
                    format!("({synth_sys})(display/^A.*)"),
                    format!("({synth_sys})(tag?maybe)"),
                    format!("({synth_sys})(group!=g1)"),
                ],
            )
            .clone();
            (bad, "vcl-mut-bad-op")
        }
        4 => {
            // Missing code system (bare filter or code)
            let bad = *pick(rng, &["alpha;beta", "concept<<root", "group=g1", "*-alpha"]);
            (bad.to_string(), "vcl-mut-no-system")
        }
        5 => {
            // Unclosed braces in `in` / `of`
            let bad = pick(
                rng,
                &[
                    format!("({synth_sys})(group^{{g1,g2)"),
                    format!("({synth_sys})({{alpha,beta.parent)"),
                    format!("({synth_sys})(group^{{}})"),
                ],
            )
            .clone();
            (bad, "vcl-mut-bad-braces")
        }
        6 => {
            // Empty system parens or malformed version
            let bad = pick(
                rng,
                &[
                    "()alpha".to_string(),
                    format!("({synth_sys}|)alpha"),
                    "(|1.0)alpha".to_string(),
                ],
            )
            .clone();
            (bad, "vcl-mut-bad-system")
        }
        7 => {
            // Truncated tail
            let drop_n = gen_inclusive(rng, 1, 4);
            (drop_tail_chars(base, drop_n), "vcl-mut-truncated")
        }
        8 => {
            // Unicode / control chars injected
            let bad = pick(
                rng,
                &[
                    format!("({synth_sys})(alpha\u{2003};\u{00A0}beta)"),
                    format!("({synth_sys})(tag=\"café\\n\\t\")"),
                    format!("({synth_sys})(α<<β)"),
                ],
            )
            .clone();
            (bad, "vcl-mut-unicode-ws")
        }
        _ => {
            // Unbalanced nested parens (depth 10..=12)
            let d = gen_inclusive(rng, 10, 12);
            (
                format!("({ADMIN_GENDER}){}male{}", "(".repeat(d), ")".repeat(d - 1)),
                "vcl-mut-unbalanced-deep-parens",
            )
        }
    }
}

fn gen_surface_vcl(
    rng: &mut Rng,
    count_cases: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    let synth_sys = format!("urn:advg:vcl:cs:{rel}");
    let vs_g1_url = format!("urn:advg:vcl:vs-g1:{rel}");
    let vs_groups_url = format!("urn:advg:vcl:vs-groups:{rel}");

    let cs_synth = vcl_synth_cs(&synth_sys);
    let vs_g1 = json!({
        "resourceType": "ValueSet",
        "url": vs_g1_url,
        "status": "active",
        "compose": {"include": [{"system": synth_sys, "concept": [{"code": "alpha"}, {"code": "alpha1"}]}]}
    });
    let vs_groups = json!({
        "resourceType": "ValueSet",
        "url": vs_groups_url,
        "status": "active",
        "compose": {"include": [{"system": synth_sys, "concept": [{"code": "g1"}]}]}
    });

    for idx in 0..count_cases {
        let is_mutated = idx % 11 >= 6; // ~55% valid, ~45% mutated
        let (valid_expr, valid_sub) = gen_valid_vcl(rng, &synth_sys, &vs_g1_url, &vs_groups_url);
        let (expr, sub) = if is_mutated {
            mutate_vcl(&valid_expr, &synth_sys, rng)
        } else {
            (valid_expr, valid_sub)
        };

        // Special percent-encoding edge case on http://fhir.org/VCL?v1=... for some mutated cases
        let bad_pct_url = if is_mutated && idx % 5 == 4 {
            Some(
                (*pick(
                    rng,
                    &[
                        "http://fhir.org/VCL?v1=%2",
                        "http://fhir.org/VCL?v1=%ZZ(male)",
                        "http://fhir.org/VCL?v1=%FF%FE",
                        "http://fhir.org/VCL?v1=(http://hl7.org/fhir/administrative-gender)%2520male",
                        "http://fhir.org/VCL?v1=(http://hl7.org/fhir/administrative-gender)male%2",
                    ],
                ))
                .to_string(),
            )
        } else {
            None
        };

        let cnt = bounded_count(rng);
        match idx % 4 {
            0 => {
                // Root-relative GET /VCL?vcl=... (with optional default system)
                let path = if rng.gen_bool(25, 100) {
                    qs("/VCL", [("vcl", expr.as_str()), ("system", ADMIN_GENDER)])
                } else {
                    qs("/VCL", [("vcl", expr.as_str())])
                };
                cases.push(FuzzCase::get(next_id(), FAM, sub, rel, path).with_root_relative());
            }
            1 => {
                // POST /ValueSet/$expand with http://fhir.org/VCL?v1=... + tx-resource + count
                let vcl_url = bad_pct_url.unwrap_or_else(|| vcl_implicit_url(&expr));
                let sub_eff = if vcl_url.contains("%ZZ")
                    || vcl_url.contains("%FF")
                    || vcl_url.ends_with("%2")
                {
                    "vcl-mut-percent-encoding"
                } else {
                    sub
                };
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub_eff,
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_uri("url", vcl_url),
                        p_int("count", cnt),
                        p_res("tx-resource", cs_synth.clone()),
                        p_res("tx-resource", vs_g1.clone()),
                        p_res("tx-resource", vs_groups.clone()),
                    ]),
                ));
            }
            2 => {
                // GET /ValueSet/$expand?url=http://fhir.org/VCL?v1=...&count=...
                let vcl_url = bad_pct_url.unwrap_or_else(|| {
                    // For GET without tx-resource, use ADMIN_GENDER/ISO3166 unless mutated
                    if !is_mutated && expr.contains(&synth_sys) {
                        let g = *pick(rng, &["male", "female", "other", "unknown"]);
                        vcl_implicit_url(&format!("({ADMIN_GENDER})(*-{g})"))
                    } else {
                        vcl_implicit_url(&expr)
                    }
                });
                let cnt_s = cnt.to_string();
                cases.push(FuzzCase::get(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    qs(
                        "/ValueSet/$expand",
                        [("url", vcl_url.as_str()), ("count", cnt_s.as_str())],
                    ),
                ));
            }
            _ => {
                // POST /ValueSet/$validate-code on http://fhir.org/VCL?v1=...
                let vcl_url = bad_pct_url.unwrap_or_else(|| vcl_implicit_url(&expr));
                let (probe_sys, probe_code) = if expr.contains(ADMIN_GENDER) {
                    (ADMIN_GENDER, *pick(rng, &["male", "female", "unknown"]))
                } else {
                    (
                        synth_sys.as_str(),
                        *pick(rng, &["alpha", "alpha1", "beta", "gamma", "root"]),
                    )
                };
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/ValueSet/$validate-code",
                    params(vec![
                        p_uri("url", vcl_url),
                        p_uri("system", probe_sys),
                        p_code("code", probe_code),
                        p_res("tx-resource", cs_synth.clone()),
                        p_res("tx-resource", vs_g1.clone()),
                        p_res("tx-resource", vs_groups.clone()),
                    ]),
                ));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Surface D: Mutated UCUM Expressions
// ---------------------------------------------------------------------------

const UCUM_METRIC_ATOMS: &[&str] = &[
    "g", "m", "s", "L", "mol", "eq", "Hz", "Pa", "J", "W", "V", "Ohm", "K", "U", "kat",
];
const UCUM_PREFIXES: &[&str] = &["", "", "k", "m", "u", "n", "p", "c", "d", "M", "G", "da"];
const UCUM_SPECIAL_ATOMS: &[&str] = &[
    "m[H2O]", "mm[Hg]", "[lb_av]", "[in_i]", "[degF]", "[IU]", "[pH]", "[arb'U]", "10*3", "10*6",
    "10*-3", "10^3", "%", "1", "min", "h", "d", "Cel",
];
const UCUM_ANNOTATIONS: &[&str] = &[
    "{cells}", "{copies}", "{score}", "{beats}", "{ratio}", "{#}", "{tbl}", "{dl}",
];

fn gen_ucum_term(rng: &mut Rng) -> String {
    let base = match rng.gen_range(4) {
        0..=1 => {
            let pfx = *pick(rng, UCUM_PREFIXES);
            let atom = *pick(rng, UCUM_METRIC_ATOMS);
            format!("{pfx}{atom}")
        }
        2 => (*pick(rng, UCUM_SPECIAL_ATOMS)).to_string(),
        _ => (*pick(rng, UCUM_ANNOTATIONS)).to_string(),
    };
    // Optionally attach small valid exponent (not on bare annotations or 10*N)
    if !base.starts_with('{') && !base.starts_with("10") && base != "%" && rng.gen_bool(30, 100) {
        let exp = *pick(rng, &["2", "3", "-1", "-2", "+2"]);
        format!("{base}{exp}")
    } else {
        base
    }
}

fn gen_valid_ucum(rng: &mut Rng) -> (String, &'static str) {
    match rng.gen_range(6) {
        0 => {
            // Simple compound ratio a/b or a.b/c
            let t1 = gen_ucum_term(rng);
            let t2 = gen_ucum_term(rng);
            if rng.gen_bool(50, 100) {
                let t3 = gen_ucum_term(rng);
                (format!("{t1}.{t2}/{t3}"), "ucum-valid-compound")
            } else {
                (format!("{t1}/{t2}"), "ucum-valid-ratio")
            }
        }
        1 => {
            // Annotated compound unit
            let ann = *pick(rng, UCUM_ANNOTATIONS);
            let denom = *pick(rng, &["uL", "mL", "L", "min", "h", "d", "kg"]);
            if rng.gen_bool(50, 100) {
                (format!("{ann}/{denom}"), "ucum-valid-annotated")
            } else {
                let num = *pick(rng, &["mg", "mmol", "10*3", "10*6", "m[H2O]"]);
                (format!("{num}.{ann}/{denom}"), "ucum-valid-annotated")
            }
        }
        2 => {
            // Parenthesized compound unit
            let t1 = gen_ucum_term(rng);
            let t2 = gen_ucum_term(rng);
            let t3 = gen_ucum_term(rng);
            (format!("({t1}.{t2})/({t3})"), "ucum-valid-parens")
        }
        3 => {
            // Leading solidus reciprocal unit (/min, /s2, /uL)
            let denom = *pick(rng, &["s", "min", "h", "d", "uL", "m2", "kg"]);
            (format!("/{denom}"), "ucum-valid-reciprocal")
        }
        4 => {
            // Power-of-10 clinical lab unit
            let p = *pick(rng, &["10*3", "10*6", "10*9", "10*12", "10*-3", "10^3"]);
            let denom = *pick(rng, &["uL", "L", "mL", "dL"]);
            let ann = if rng.gen_bool(40, 100) {
                format!(".{}", *pick(rng, UCUM_ANNOTATIONS))
            } else {
                String::new()
            };
            (format!("{p}{ann}/{denom}"), "ucum-valid-pow10")
        }
        _ => {
            // Bracketed / special unit combo
            let sp = *pick(rng, &["m[H2O]", "mm[Hg]", "[IU]", "[lb_av]", "[arb'U]"]);
            let d = *pick(rng, &["L", "mL", "d", "min", "kg"]);
            (format!("{sp}/{d}"), "ucum-valid-bracketed")
        }
    }
}

fn mutate_ucum(base: &str, rng: &mut Rng) -> (String, &'static str) {
    match rng.gen_range(11) {
        0 => {
            // Nested or unclosed or empty annotations
            let bad = *pick(
                rng,
                &[
                    "{a{b}}/uL",
                    "{cells/uL",
                    "mg/{dl",
                    "cells}/uL",
                    "{}/L",
                    "{a}2/L",
                ],
            );
            (bad.to_string(), "ucum-mut-bad-annotation")
        }
        1 => {
            // Negative / huge / boundary exponents (> MAX_EXPONENT=30, > MAX_TOTAL_EXPONENT=60)
            let bad = *pick(
                rng,
                &[
                    "m999",
                    "m-999",
                    "m31",
                    "m-31",
                    "kg20.m20.s25",
                    "m0",
                    "m2.5",
                    "10*999/L",
                ],
            );
            (bad.to_string(), "ucum-mut-bad-exponent")
        }
        2 => {
            // Double solidus / double period / leading-trailing operators
            let bad = *pick(
                rng,
                &[
                    "mg//dL", "kg..m/s2", "mg/dL/", ".mg/dL", "mg/dL.", "/", ".", "mg./dL",
                    "mg/.dL",
                ],
            );
            (bad.to_string(), "ucum-mut-bad-ops")
        }
        3 => {
            // Empty or unbalanced parens
            let bad = *pick(
                rng,
                &["()", "mg/()", "(mg/dL", "mg/dL)", "((kg.m)/s2", "()mg/dL"],
            );
            (bad.to_string(), "ucum-mut-bad-parens")
        }
        4 => {
            // Unbalanced / empty brackets
            let bad = *pick(rng, &["m[H2O", "mH2O]", "[]", "mm[[Hg]]", "m[H2O]/L]"]);
            (bad.to_string(), "ucum-mut-bad-brackets")
        }
        5 => {
            // Non-ASCII symbols
            let bad = *pick(
                rng,
                &["µg/dL", "°C", "Ω", "m²/s", "mg/dL\u{00A0}", "μmol/L"],
            );
            (bad.to_string(), "ucum-mut-non-ascii")
        }
        6 => {
            // Invalid metric prefix on non-metric atom or double prefix
            let bad = *pick(rng, &["k[lb_av]", "m[degF]", "kmm[Hg]", "kkmg/L", "c%/L"]);
            (bad.to_string(), "ucum-mut-bad-prefix")
        }
        7 => {
            // Exceeds MAX_NESTING=10 (depth 11..=12)
            let d = gen_inclusive(rng, 11, 12);
            (
                format!("{}m{}", "(".repeat(d), ")".repeat(d)),
                "ucum-mut-deep-nesting",
            )
        }
        8 => {
            // Overlong unit (> 100 chars to exercise message truncation parity)
            let repeats = gen_inclusive(rng, 18, 24);
            let long = (0..repeats).map(|_| "kg.m").collect::<Vec<_>>().join(".");
            (long, "ucum-mut-overlong")
        }
        9 => {
            // Drop closing delimiter or inject space/tab
            let mutated = if rng.gen_bool(50, 100) {
                drop_last_delimiter(base, &[')', ']', '}']).unwrap_or_else(|| format!("({base}"))
            } else {
                format!("{base} /L")
            };
            (mutated, "ucum-mut-corrupt-derived")
        }
        _ => {
            // Case-sensitivity / bogus unit symbol
            let bad = *pick(rng, &["MG/DL", "KG/M2", "bogusUnit/L", "10*3/UL", "MM[HG]"]);
            (bad.to_string(), "ucum-mut-case-or-unknown")
        }
    }
}

fn gen_surface_ucum(
    rng: &mut Rng,
    count_cases: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    for idx in 0..count_cases {
        let is_mutated = idx % 11 >= 6; // ~55% valid, ~45% mutated
        let (valid_u, valid_sub) = gen_valid_ucum(rng);
        let (unit, sub) = if is_mutated {
            mutate_ucum(&valid_u, rng)
        } else {
            (valid_u, valid_sub)
        };

        match idx % 4 {
            0 => {
                // $validate-code
                let mut ps = vec![p_uri("url", UCUM), p_code("code", unit)];
                if rng.gen_bool(25, 100) {
                    ps.push(p_str("display", "Wrong Display Check"));
                }
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/CodeSystem/$validate-code",
                    params(ps),
                ));
            }
            1 => {
                // $lookup
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/CodeSystem/$lookup",
                    params(vec![
                        p_uri("system", UCUM),
                        p_code("code", unit),
                        p_code("property", "*"),
                    ]),
                ));
            }
            2 => {
                // $subsumes
                let (u2, _) = gen_valid_ucum(rng);
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/CodeSystem/$subsumes",
                    params(vec![
                        p_uri("system", UCUM),
                        p_code("codeA", unit),
                        p_code("codeB", u2),
                    ]),
                ));
            }
            _ => {
                // $expand (either enumerated concepts or canonical= filter) with bounded count
                let cnt = bounded_count(rng);
                let vs = if rng.gen_bool(65, 100) {
                    let (u2, _) = gen_valid_ucum(rng);
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:advg:ucum:enum:{rel}:{idx}"),
                        "status": "active",
                        "compose": {
                            "include": [{
                                "system": UCUM,
                                "concept": [{"code": unit}, {"code": u2}]
                            }]
                        }
                    })
                } else {
                    json!({
                        "resourceType": "ValueSet",
                        "url": format!("urn:advg:ucum:flt:{rel}:{idx}"),
                        "status": "active",
                        "compose": {
                            "include": [{
                                "system": UCUM,
                                "filter": [{
                                    "property": "canonical",
                                    "op": "=",
                                    "value": unit
                                }]
                            }]
                        }
                    })
                };
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/ValueSet/$expand",
                    params(vec![p_res("valueSet", vs), p_int("count", cnt)]),
                ));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Surface E: Mutated BCP-47 & BCP-13 (MIME) Codes & Filters
// ---------------------------------------------------------------------------

const BCP47_LANGS: &[&str] = &[
    "en", "fr", "de", "es", "zh", "ar", "sr", "pt", "ja", "nl", "it", "sv", "da", "sl",
];
const BCP47_EXTLANGS: &[(&str, &str)] = &[
    ("zh", "yue"),
    ("zh", "cmn"),
    ("zh", "wuu"),
    ("ar", "afb"),
    ("ar", "aao"),
];
const BCP47_SCRIPTS: &[&str] = &["Latn", "Hans", "Hant", "Cyrl", "Arab", "Grek", "Jpan"];
const BCP47_REGIONS: &[&str] = &[
    "US", "GB", "CA", "CN", "TW", "DE", "CH", "AT", "RS", "BR", "419", "001", "150",
];
const BCP47_VARIANTS: &[(&str, &str)] = &[
    ("de", "1996"),
    ("de", "1901"),
    ("sl", "rozaj"),
    ("en", "scotland"),
    ("zh", "pinyin"),
];
const BCP47_EXTENSIONS: &[&str] = &["u-ca-gregory", "u-nu-latn", "t-en-m0-ungegn", "a-foo-bar"];
const BCP47_PRIVATES: &[&str] = &["x-custom", "x-twain", "x-a-b"];

fn gen_valid_bcp47(rng: &mut Rng) -> (String, &'static str) {
    if rng.gen_bool(12, 100) {
        let gf = *pick(rng, &["i-klingon", "en-GB-oed", "zh-min-nan", "art-lojban"]);
        return (gf.to_string(), "bcp47-valid-grandfathered");
    }

    let mut parts: Vec<String> = Vec::new();
    let lang = if rng.gen_bool(25, 100) {
        let (ml, ext) = *pick(rng, BCP47_EXTLANGS);
        parts.push(ml.to_string());
        parts.push(ext.to_string());
        ml
    } else {
        let l = *pick(rng, BCP47_LANGS);
        parts.push(l.to_string());
        l
    };

    if rng.gen_bool(45, 100) {
        parts.push((*pick(rng, BCP47_SCRIPTS)).to_string());
    }
    if rng.gen_bool(60, 100) {
        parts.push((*pick(rng, BCP47_REGIONS)).to_string());
    }
    if rng.gen_bool(30, 100) {
        if let Some((_, v)) = BCP47_VARIANTS.iter().find(|(l, _)| *l == lang) {
            parts.push((*v).to_string());
        } else {
            parts.push("fonipa".to_string());
        }
    }
    if rng.gen_bool(35, 100) {
        parts.push((*pick(rng, BCP47_EXTENSIONS)).to_string());
    }
    if rng.gen_bool(35, 100) {
        parts.push((*pick(rng, BCP47_PRIVATES)).to_string());
    }

    (parts.join("-"), "bcp47-valid-composed")
}

fn mutate_bcp47(base: &str, rng: &mut Rng) -> (String, &'static str) {
    match rng.gen_range(8) {
        0 => (format!("{base}-abcdefghij"), "bcp47-mut-overlong-subtag"),
        1 => {
            // Duplicate subtags / duplicate singleton
            let bad = *pick(
                rng,
                &[
                    "en-US-US",
                    "en-u-ca-gregory-u-nu-latn",
                    "de-1996-1996",
                    "en-Latn-Cyrl",
                ],
            );
            (bad.to_string(), "bcp47-mut-dup-subtag")
        }
        2 => {
            // Weird / inverted casing
            let flipped: String = base
                .chars()
                .enumerate()
                .map(|(i, c)| {
                    if i % 2 == 0 {
                        c.to_ascii_uppercase()
                    } else {
                        c.to_ascii_lowercase()
                    }
                })
                .collect();
            (flipped, "bcp47-mut-mixed-case")
        }
        3 => {
            // Trailing / leading / double hyphen
            let bad = match rng.gen_range(4) {
                0 => format!("{base}-"),
                1 => format!("-{base}"),
                2 => base.replacen('-', "--", 1),
                _ => format!("{base}--US"),
            };
            (bad, "bcp47-mut-bad-hyphens")
        }
        4 => {
            // Unregistered / invalid subtags
            let bad = *pick(
                rng,
                &["zz-999", "99-en", "en-Zzzz-999", "qaa-X999", "x-", "u-"],
            );
            (bad.to_string(), "bcp47-mut-invalid-subtag")
        }
        5 => {
            // Whitespace / non-ASCII
            let bad = *pick(rng, &["en US", "en-US\t", "fr-é", "de_DE"]);
            (bad.to_string(), "bcp47-mut-ws-nonascii")
        }
        6 => {
            // Wrong ext-lang / variant prefix combination
            let bad = *pick(rng, &["fr-yue-CN", "en-1996", "ja-rozaj"]);
            (bad.to_string(), "bcp47-mut-prefix-mismatch")
        }
        _ => {
            // Empty or bare wildcard
            let bad = *pick(rng, &["*", "*-US", "en-*"]);
            (bad.to_string(), "bcp47-mut-wildcard")
        }
    }
}

const MIME_TYPES: &[&str] = &[
    "text",
    "application",
    "image",
    "audio",
    "video",
    "multipart",
    "font",
    "model",
];
const MIME_SUBTYPES: &[&str] = &[
    "plain",
    "html",
    "css",
    "csv",
    "xml",
    "json",
    "fhir+json",
    "fhir+xml",
    "pdf",
    "octet-stream",
    "ld+json",
    "vnd.api+json",
    "x-custom",
    "svg+xml",
];
const MIME_PARAMS: &[&str] = &[
    "charset=utf-8",
    "charset=\"UTF-8\"",
    "format=flowed",
    "delsp=yes",
    "fhirVersion=4.0",
    "boundary=\"a;b\\\"c\"",
    "foo=\"x=y; z\"",
    "profile=\"http://hl7.org/fhir\"",
    "version=1",
    "q=0.9",
];

fn gen_valid_mime(rng: &mut Rng) -> (String, &'static str) {
    let t = *pick(rng, MIME_TYPES);
    let st = *pick(rng, MIME_SUBTYPES);
    let mut s = if rng.gen_bool(20, 100) {
        format!("{}/{}", t.to_ascii_uppercase(), st)
    } else {
        format!("{t}/{st}")
    };
    let n_params = gen_inclusive(rng, 0, 3);
    let sampled = rng.sample(MIME_PARAMS, n_params);
    for p in sampled {
        let sep = *pick(rng, &["; ", ";", " ; "]);
        s.push_str(sep);
        s.push_str(p);
    }
    if rng.gen_bool(15, 100) {
        // Trailing semicolon (empty parameter allowed by RFC 9110 OWS ";" OWS)
        s.push(';');
    }
    (s, "mime-valid-composed")
}

fn mutate_mime(base: &str, rng: &mut Rng) -> (String, &'static str) {
    match rng.gen_range(8) {
        0 => {
            // Unclosed quote or trailing escape
            let bad = *pick(
                rng,
                &[
                    "text/plain; charset=\"utf-8",
                    "text/plain; foo=\"a;b\\\"",
                    "application/json; profile=\"http://hl7.org/fhir",
                ],
            );
            (bad.to_string(), "mime-mut-unclosed-quote")
        }
        1 => {
            // Duplicate parameter names
            (
                "text/plain; charset=utf-8; charset=iso-8859-1".to_string(),
                "mime-mut-dup-param",
            )
        }
        2 => {
            // Empty / missing parameter name or value or bare token
            let bad = *pick(
                rng,
                &[
                    "text/plain; charset=",
                    "text/plain; =utf-8",
                    "text/plain; ; charset=utf-8",
                    "text/plain; baretoken",
                    "text/plain; a=b=c",
                ],
            );
            (bad.to_string(), "mime-mut-bad-param")
        }
        3 => {
            // Whitespace around `/` or `=`
            let bad = *pick(
                rng,
                &[
                    "text / plain",
                    "text/ plain",
                    "text/plain; charset = utf-8",
                    " text/plain ",
                ],
            );
            (bad.to_string(), "mime-mut-bad-ws")
        }
        4 => {
            // Wildcards or malformed type/subtype
            let bad = *pick(
                rng,
                &[
                    "*/*",
                    "text/*",
                    "*/json",
                    "text/",
                    "/plain",
                    "text/plain/extra",
                    "not-a-mime-type",
                ],
            );
            (bad.to_string(), "mime-mut-bad-type-subtype")
        }
        5 => {
            // Illegal token chars / non-ASCII / control chars
            let bad = *pick(
                rng,
                &[
                    "text/pl@in",
                    "text/café",
                    "text/plain; foo=\"line\nbreak\"",
                    "text/plain; bad(name)=1",
                ],
            );
            (bad.to_string(), "mime-mut-illegal-chars")
        }
        6 => {
            // Drop closing quote or truncate
            let mutated =
                drop_last_delimiter(base, &['"']).unwrap_or_else(|| format!("{base}; broken=\""));
            (mutated, "mime-mut-corrupt-derived")
        }
        _ => {
            // Trailing whitespace after empty semicolon
            (format!("{base};   "), "mime-mut-trailing-ws-semi")
        }
    }
}

fn gen_surface_bcp(
    rng: &mut Rng,
    count_cases: usize,
    rel: &str,
    next_id: &mut impl FnMut() -> String,
    cases: &mut Vec<FuzzCase>,
) {
    let bcp47_n = count_cases / 2;
    let mime_n = count_cases - bcp47_n;

    // --- Part 1: BCP-47 ---
    for idx in 0..bcp47_n {
        let is_mutated = idx % 11 >= 6;
        let (valid_tag, valid_sub) = gen_valid_bcp47(rng);
        let (tag, sub) = if is_mutated {
            mutate_bcp47(&valid_tag, rng)
        } else {
            (valid_tag, valid_sub)
        };

        match idx % 5 {
            0 => {
                // CodeSystem/$validate-code
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![
                        p_uri("url", BCP47),
                        p_code("code", tag),
                        p_code("displayLanguage", *pick(rng, &["en", "de", "fr", "es"])),
                    ]),
                ));
            }
            1 => {
                // CodeSystem/$lookup
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/CodeSystem/$lookup",
                    params(vec![
                        p_uri("system", BCP47),
                        p_code("code", tag),
                        p_code("property", "*"),
                    ]),
                ));
            }
            2 => {
                // CodeSystem/$subsumes
                let (tag2, _) = gen_valid_bcp47(rng);
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/CodeSystem/$subsumes",
                    params(vec![
                        p_uri("system", BCP47),
                        p_code("codeA", tag),
                        p_code("codeB", tag2),
                    ]),
                ));
            }
            3 => {
                // ValueSet/$expand with BCP-47 filters (language/script/region/variant/ext-lang)
                let cnt = bounded_count(rng);
                let filters = if is_mutated {
                    let bad_flt = match rng.gen_range(5) {
                        0 => json!({"property": "variant", "op": "=", "value": "1996"}),
                        1 => json!({"property": "ext-lang", "op": "=", "value": "yue"}),
                        2 => json!({"property": "script", "op": "exists", "value": "maybe"}),
                        3 => json!({"property": "language", "op": "=", "value": "zzz"}),
                        _ => json!({"property": "region", "op": "regex", "value": "^US$"}),
                    };
                    vec![bad_flt]
                } else {
                    let lang = *pick(rng, &["en", "zh", "de", "fr", "es", "sr"]);
                    let extra = match rng.gen_range(5) {
                        0 => {
                            json!({"property": "region", "op": "=", "value": *pick(rng, &["US", "GB", "CN", "DE"])})
                        }
                        1 => {
                            json!({"property": "script", "op": "=", "value": *pick(rng, &["Latn", "Hans", "Cyrl"])})
                        }
                        2 => {
                            json!({"property": "variant", "op": "exists", "value": *pick(rng, &["true", "false"])})
                        }
                        3 => {
                            json!({"property": "ext-lang", "op": "exists", "value": *pick(rng, &["true", "false"])})
                        }
                        _ => json!({"property": "region", "op": "exists", "value": "true"}),
                    };
                    vec![
                        json!({"property": "language", "op": "=", "value": lang}),
                        extra,
                    ]
                };
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    if is_mutated {
                        "bcp47-mut-filter-expand"
                    } else {
                        "bcp47-valid-filter-expand"
                    },
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res(
                            "valueSet",
                            json!({
                                "resourceType": "ValueSet",
                                "url": format!("urn:advg:bcp47:vs:{rel}:{idx}"),
                                "status": "active",
                                "compose": {
                                    "include": [{
                                        "system": BCP47,
                                        "filter": filters,
                                    }]
                                }
                            }),
                        ),
                        p_int("count", cnt),
                    ]),
                ));
            }
            _ => {
                // ValueSet/$validate-code against a BCP-47 filtered ValueSet
                let prop = *pick(
                    rng,
                    &["language", "script", "region", "variant", "ext-lang"],
                );
                let (op, val) = match prop {
                    "language" => ("=", *pick(rng, &["en", "zh", "de", "fr"])),
                    "script" => ("=", *pick(rng, &["Latn", "Hans"])),
                    "region" => ("=", *pick(rng, &["US", "CN", "DE"])),
                    _ => ("exists", *pick(rng, &["true", "false"])),
                };
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/ValueSet/$validate-code",
                    params(vec![
                        p_res(
                            "valueSet",
                            json!({
                                "resourceType": "ValueSet",
                                "url": format!("urn:advg:bcp47:vc:{rel}:{idx}"),
                                "status": "active",
                                "compose": {
                                    "include": [{
                                        "system": BCP47,
                                        "filter": [{"property": prop, "op": op, "value": val}]
                                    }]
                                }
                            }),
                        ),
                        p_uri("system", BCP47),
                        p_code("code", tag),
                    ]),
                ));
            }
        }
    }

    // --- Part 2: BCP-13 (MIME) ---
    for idx in 0..mime_n {
        let is_mutated = idx % 11 >= 6;
        let (valid_mime, valid_sub) = gen_valid_mime(rng);
        let (mime, sub) = if is_mutated {
            mutate_mime(&valid_mime, rng)
        } else {
            (valid_mime, valid_sub)
        };

        match idx % 5 {
            0 => {
                // CodeSystem/$validate-code
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/CodeSystem/$validate-code",
                    params(vec![p_uri("url", MIME), p_code("code", mime)]),
                ));
            }
            1 => {
                // CodeSystem/$lookup
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/CodeSystem/$lookup",
                    params(vec![
                        p_uri("system", MIME),
                        p_code("code", mime),
                        p_code("property", "*"),
                    ]),
                ));
            }
            2 => {
                // CodeSystem/$subsumes
                let (m2, _) = gen_valid_mime(rng);
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/CodeSystem/$subsumes",
                    params(vec![
                        p_uri("system", MIME),
                        p_code("codeA", mime),
                        p_code("codeB", m2),
                    ]),
                ));
            }
            3 => {
                // ValueSet/$expand with MIME filters (base/registered + adversarial type/subtype/param)
                let cnt = bounded_count(rng);
                let flt = if is_mutated {
                    match rng.gen_range(5) {
                        0 => {
                            json!({"property": "type", "op": "=", "value": *pick(rng, MIME_TYPES)})
                        }
                        1 => {
                            json!({"property": "subtype", "op": "=", "value": *pick(rng, MIME_SUBTYPES)})
                        }
                        2 => json!({"property": "param", "op": "=", "value": "charset=utf-8"}),
                        3 => {
                            json!({"property": "base", "op": "=", "value": "text/plain; charset=utf-8"})
                        }
                        _ => json!({"property": "registered", "op": "=", "value": "notabool"}),
                    }
                } else {
                    match rng.gen_range(3) {
                        0 => {
                            json!({"property": "base", "op": "=", "value": *pick(rng, &["text", "application/json", "image/png", "text/plain"])})
                        }
                        1 => {
                            json!({"property": "registered", "op": "=", "value": *pick(rng, &["true", "false"])})
                        }
                        _ => json!({"property": "type", "op": "=", "value": "text"}),
                    }
                };
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    if is_mutated {
                        "mime-mut-filter-expand"
                    } else {
                        "mime-valid-filter-expand"
                    },
                    rel,
                    "/ValueSet/$expand",
                    params(vec![
                        p_res(
                            "valueSet",
                            json!({
                                "resourceType": "ValueSet",
                                "url": format!("urn:advg:mime:vs:{rel}:{idx}"),
                                "status": "active",
                                "compose": {
                                    "include": [{
                                        "system": MIME,
                                        "filter": [flt],
                                    }]
                                }
                            }),
                        ),
                        p_int("count", cnt),
                    ]),
                ));
            }
            _ => {
                // ValueSet/$validate-code against a MIME filtered ValueSet
                let flt = match rng.gen_range(5) {
                    0 => {
                        json!({"property": "base", "op": "=", "value": *pick(rng, &["text", "application/json", "text/plain", "application"])})
                    }
                    1 => json!({"property": "registered", "op": "=", "value": "true"}),
                    2 => {
                        json!({"property": "type", "op": "=", "value": *pick(rng, &["text", "application"])})
                    }
                    3 => {
                        json!({"property": "subtype", "op": "=", "value": *pick(rng, &["plain", "json", "fhir+json"])})
                    }
                    _ => json!({"property": "param", "op": "=", "value": "charset=utf-8"}),
                };
                cases.push(FuzzCase::post(
                    next_id(),
                    FAM,
                    sub,
                    rel,
                    "/ValueSet/$validate-code",
                    params(vec![
                        p_res(
                            "valueSet",
                            json!({
                                "resourceType": "ValueSet",
                                "url": format!("urn:advg:mime:vc:{rel}:{idx}"),
                                "status": "active",
                                "compose": {
                                    "include": [{
                                        "system": MIME,
                                        "filter": [flt]
                                    }]
                                }
                            }),
                        ),
                        p_uri("system", MIME),
                        p_code("code", mime),
                    ]),
                ));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Public entry point
// ---------------------------------------------------------------------------

/// Generate seeded adversarial & grammar-mutated fuzz cases across SNOMED ECL 2.2, SNOMED SCGs,
/// VCL, UCUM, and BCP-47 / BCP-13 (MIME).
///
/// Scales cleanly with `scale` (~104 cases/release at `scale=2`, ~156 cases/release at `scale=3`
/// when SNOMED is present in `corpus`; gracefully skips SNOMED surfaces when absent).
pub fn gen_adversarial_grammars(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let s = scale.max(1);
    let mut cases = Vec::with_capacity(52 * s);
    let mut seq = 0usize;
    let mut next_id = || -> String {
        seq += 1;
        format!("advg-{rel}-{seq:05}")
    };

    // Surfaces A & B: SNOMED ECL 2.2 ASTs + SNOMED SCGs (gracefully skipped if SNOMED absent)
    let sct_ed = pick_edition(corpus, rng, SCT).or_else(|| first_edition(corpus, SCT));
    if let Some(ed) = sct_ed {
        gen_surface_ecl(ed, rng, 12 * s, rel, &mut next_id, &mut cases);
        gen_surface_scg(ed, rng, 10 * s, rel, &mut next_id, &mut cases);
    }

    // Surface C: VCL Expressions
    gen_surface_vcl(rng, 11 * s, rel, &mut next_id, &mut cases);

    // Surface D: UCUM Expressions
    gen_surface_ucum(rng, 9 * s, rel, &mut next_id, &mut cases);

    // Surface E: BCP-47 & BCP-13 (MIME) Codes & Filters
    gen_surface_bcp(rng, 10 * s, rel, &mut next_id, &mut cases);

    cases
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::generators::{all_stateless_families, generate_all};

    fn mock_snomed_corpus() -> FuzzCorpus {
        let mut corpus = FuzzCorpus::default();
        let sct = EditionSample {
            name: "sct-intl".into(),
            system: SCT.into(),
            version: Some("http://snomed.info/sct/900000000000207008/version/20260701".into()),
            active_codes: vec![
                ("73211009".into(), "Diabetes mellitus".into()),
                ("44054006".into(), "Type 2 diabetes mellitus".into()),
                ("38341003".into(), "Hypertensive disorder".into()),
                ("195967001".into(), "Asthma".into()),
                ("233604007".into(), "Pneumonia".into()),
                ("22298006".into(), "Myocardial infarction".into()),
            ],
            inactive_codes: vec![("237602007".into(), "Old metabolic disorder".into())],
            parent_child: vec![
                ("44054006".into(), "73211009".into()),
                ("73211009".into(), "404684003".into()),
            ],
            refsets: vec!["446608001".into(), "900000000000497000".into()],
            attributes: vec![
                ("363698007".into(), "113331007".into()),
                ("116676008".into(), "49755003".into()),
            ],
            concrete_props: vec!["1142139005".into(), "1142135004".into()],
            record_refsets: vec![(
                "447562003".into(),
                vec!["mapGroup".into(), "mapTarget".into()],
            )],
            ..Default::default()
        };
        corpus.editions.insert(sct.name.clone(), sct.clone());
        corpus.by_system.insert(SCT.into(), vec![sct]);
        corpus
    }

    #[test]
    fn test_adv_grammars_registered_nonempty_and_scaling() {
        let fams: Vec<&str> = all_stateless_families().iter().map(|s| s.family).collect();
        assert!(
            fams.contains(&FAM),
            "expected {FAM} to be registered in all_stateless_families()"
        );

        let corpus = mock_snomed_corpus();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only = vec![FAM.to_string()];

        let s2 = generate_all(&corpus, 101, 2, &rels, Some(&only));
        let s3 = generate_all(&corpus, 101, 3, &rels, Some(&only));

        // 104/release at scale=2 (208 total), 156/release at scale=3 (312 total)
        let s2_r4 = s2.iter().filter(|c| c.release == "r4").count();
        let s2_r5 = s2.iter().filter(|c| c.release == "r5").count();
        let s3_r4 = s3.iter().filter(|c| c.release == "r4").count();
        let s3_r5 = s3.iter().filter(|c| c.release == "r5").count();

        assert!((80..=120).contains(&s2_r4), "scale=2 r4 got {s2_r4}");
        assert!((80..=120).contains(&s2_r5), "scale=2 r5 got {s2_r5}");
        assert!((120..=180).contains(&s3_r4), "scale=3 r4 got {s3_r4}");
        assert!((120..=180).contains(&s3_r5), "scale=3 r5 got {s3_r5}");
        assert!(s3.len() > s2.len());

        // Unique case IDs with `advg-` prefix
        let mut ids = HashSet::new();
        for c in &s3 {
            assert!(c.case_id.starts_with("advg-"), "bad case_id: {}", c.case_id);
            assert!(ids.insert(c.case_id.clone()), "duplicate {}", c.case_id);
        }

        // Empty corpus still emits VCL + UCUM + BCP-47/MIME gracefully
        let empty = FuzzCorpus::default();
        let empty_cases = generate_all(&empty, 101, 2, &rels, Some(&only));
        assert!(!empty_cases.is_empty());
        assert!(
            empty_cases
                .iter()
                .all(|c| !c.subkind.starts_with("ecl-") && !c.subkind.starts_with("scg-")),
            "SNOMED cases must be skipped when SNOMED is absent from corpus"
        );
    }

    #[test]
    fn test_adv_grammars_deterministic_and_seed_sensitive() {
        let corpus = mock_snomed_corpus();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only = vec![FAM.to_string()];

        let run_101_a = generate_all(&corpus, 101, 2, &rels, Some(&only));
        let run_101_b = generate_all(&corpus, 101, 2, &rels, Some(&only));
        let run_202 = generate_all(&corpus, 202, 2, &rels, Some(&only));

        // 100% deterministic for the same seed
        assert_eq!(
            serde_json::to_string(&run_101_a).unwrap(),
            serde_json::to_string(&run_101_b).unwrap(),
            "same seed must produce identical cases"
        );

        // Genuinely different across different seeds
        assert_eq!(run_101_a.len(), run_202.len());
        let diff_count = run_101_a
            .iter()
            .zip(run_202.iter())
            .filter(|(a, b)| {
                a.path != b.path
                    || serde_json::to_string(&a.body).unwrap()
                        != serde_json::to_string(&b.body).unwrap()
            })
            .count();
        assert!(
            diff_count > run_101_a.len() / 2,
            "expected >50% of cases to differ between seed 101 and seed 202, got {diff_count}/{}",
            run_101_a.len()
        );
    }

    #[test]
    fn test_adv_grammars_valid_requests_and_expand_count_bounds() {
        let corpus = mock_snomed_corpus();
        let rels = vec!["r4".to_string(), "r5".to_string()];
        let only = vec![FAM.to_string()];
        let cases = generate_all(&corpus, 42, 3, &rels, Some(&only));

        let mut seen_ecl = false;
        let mut seen_scg = false;
        let mut seen_vcl = false;
        let mut seen_ucum = false;
        let mut seen_bcp47 = false;
        let mut seen_mime = false;

        for c in &cases {
            assert!(
                c.method == "GET" || c.method == "POST",
                "unexpected method {} in {}",
                c.method,
                c.case_id
            );
            assert!(
                c.path.starts_with('/'),
                "path must start with `/`, got {} in {}",
                c.path,
                c.case_id
            );
            // Never request unsupported FHIR XML
            assert!(
                c.headers
                    .values()
                    .all(|v| !v.to_ascii_lowercase().contains("xml")),
                "unexpected XML header in {}",
                c.case_id
            );

            // Track surface coverage
            if c.subkind.starts_with("ecl-") {
                seen_ecl = true;
            } else if c.subkind.starts_with("scg-") {
                seen_scg = true;
            } else if c.subkind.starts_with("vcl-") {
                seen_vcl = true;
            } else if c.subkind.starts_with("ucum-") {
                seen_ucum = true;
            } else if c.subkind.starts_with("bcp47-") {
                seen_bcp47 = true;
            } else if c.subkind.starts_with("mime-") {
                seen_mime = true;
            }

            if c.method == "POST" {
                let body = c
                    .body
                    .as_ref()
                    .unwrap_or_else(|| panic!("POST case {} missing JSON body", c.case_id));
                assert_eq!(
                    body.get("resourceType").and_then(Value::as_str),
                    Some("Parameters"),
                    "POST body must be FHIR Parameters in {}",
                    c.case_id
                );
                assert!(
                    body.get("parameter").and_then(Value::as_array).is_some(),
                    "Parameters.parameter must be an array in {}",
                    c.case_id
                );
            } else {
                assert!(
                    c.body.is_none(),
                    "GET case {} must not carry body",
                    c.case_id
                );
            }

            // Every $expand request MUST carry a bounded `count` (5 or 10)
            if c.path.starts_with("/ValueSet/$expand") {
                if c.method == "POST" {
                    let params_arr = c
                        .body
                        .as_ref()
                        .unwrap()
                        .get("parameter")
                        .unwrap()
                        .as_array()
                        .unwrap();
                    let cnt = params_arr
                        .iter()
                        .find(|p| p.get("name").and_then(Value::as_str) == Some("count"))
                        .and_then(|p| p.get("valueInteger"))
                        .and_then(Value::as_i64);
                    assert!(
                        matches!(cnt, Some(5 | 10)),
                        "POST $expand {} must have bounded count (5 or 10), got {:?}",
                        c.case_id,
                        cnt
                    );
                } else {
                    assert!(
                        c.path.contains("count=5") || c.path.contains("count=10"),
                        "GET $expand {} must have bounded count (5 or 10), path={}",
                        c.case_id,
                        c.path
                    );
                }
            }
        }

        assert!(seen_ecl, "missing ECL cases");
        assert!(seen_scg, "missing SCG cases");
        assert!(seen_vcl, "missing VCL cases");
        assert!(seen_ucum, "missing UCUM cases");
        assert!(seen_bcp47, "missing BCP-47 cases");
        assert!(seen_mime, "missing MIME cases");

        let blob = serde_json::to_string(&cases).unwrap();
        assert!(
            !blob.contains("fhir_vs=ecl%2F"),
            "implicit SNOMED ECL URLs must keep literal `ecl/`"
        );
    }
}
