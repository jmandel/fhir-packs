use crate::*;
use serde_json::{Value, json};

fn c(text: &str) -> Value {
    compile(text).unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn err(text: &str) -> Error {
    match compile(text) {
        Ok(v) => panic!("{text} compiled: {v}"),
        Err(e) => e,
    }
}

/// One expression for each production of the ECL 2.2 brief syntax (and the long-syntax
/// operator spellings), each of which must parse, compile, print and parse back to the same
/// tree.
pub(crate) const PRODUCTIONS: &[&str] = &[
    // focus concepts, terms, wildcard, alternate identifiers
    "404684003",
    "404684003 |Clinical finding|",
    "404684003|Clinical finding (finding)|",
    "*",
    "ANY",
    "LOINC#1234-5",
    "LOINC#1234-5 |Some term|",
    "\"http://loinc.org#1234-5\"",
    // constraint operators, brief and long
    "< 404684003",
    "<< 404684003",
    "<! 404684003",
    "<<! 404684003",
    "> 404684003",
    ">> 404684003",
    ">! 404684003",
    ">>! 404684003",
    "!!> (< 404684003)",
    "!!< (< 404684003)",
    "descendantOf 404684003",
    "descendantOrSelfOf 404684003",
    "childOf 404684003",
    "childOrSelfOf 404684003",
    "ancestorOf 404684003",
    "ancestorOrSelfOf 404684003",
    "parentOf 404684003",
    "parentOrSelfOf 404684003",
    "< *",
    "<< *",
    "> *",
    "!!> *",
    "<< (404684003 OR 71388002)",
    "<<LOINC#1234-5",
    // member of
    "^ 700043003",
    "memberOf 700043003",
    "^ *",
    "^ (< 900000000000455006)",
    "< ^ 734139008",
    "^ [targetComponentId] 900000000000527005",
    "^ 447562003 {{ M mapTarget = \"J45.9\" }}",
    "^ 447562003 {{ M mapTarget != \"\" }}",
    "^ 447562003 {{ M mapTarget = wild:\"J45*\", mapGroup = #1 }}",
    "^ 447562003 {{ M mapPriority >= #2 }} {{ M active = true }}",
    "^ 447562003 {{ M moduleId = 449080006, effectiveTime >= \"20200101\" }}",
    "^ 734139008 {{ M targetComponentId = << 91723000 }}",
    "^ 723264001 {{ M effectiveTime < (\"20200101\" \"20210101\") }}",
    "^ 723264001 {{ M active = 0 }}",
    // compound
    "<< 19829001 AND << 301867009",
    "<< 19829001 , << 301867009",
    "<< 19829001 OR << 301867009",
    "<< 19829001 OR << 301867009 OR << 1234567",
    "<< 19829001 MINUS << 301867009",
    "(<< 19829001 OR << 301867009) AND << 64572001",
    "<< 19829001 and << 301867009",
    "<< 19829001 or << 301867009",
    "<< 19829001 minus << 301867009",
    "404684003 OR < 64572001 : 363698007 = 74281007",
    "404684003 MINUS < 64572001 : 363698007 = 74281007, 116676008 = *",
    // refinements
    "< 404684003 : 363698007 = << 39057004",
    "< 404684003 : 363698007 = 39057004",
    "< 404684003 : 363698007 != << 39057004",
    "< 404684003 : 363698007 NOT = << 39057004",
    "< 404684003 : 363698007 <> << 39057004",
    "< 404684003 : 363698007 = *",
    "< 404684003 : * = << 39057004",
    "< 404684003 : << 762705008 = << 39057004",
    "< 404684003 : (363698007 OR 116676008) = << 39057004",
    "< 404684003 : 363698007 = (<< 39057004 OR << 1234567)",
    "< 404684003 : 363698007 = << 39057004, 116676008 = << 415582006",
    "< 404684003 : 363698007 = << 39057004 AND 116676008 = << 415582006",
    "< 404684003 : 363698007 = << 39057004 OR 116676008 = << 415582006",
    "< 404684003 : { 363698007 = << 39057004, 116676008 = << 415582006 }",
    "< 404684003 : { 363698007 = << 39057004 } OR { 116676008 = << 415582006 }",
    "< 404684003 : [1..3] { 363698007 = << 39057004 }",
    "< 404684003 : [0..0] { [0..1] 363698007 = << 39057004 }",
    "< 404684003 : [1..*] 363698007 = << 39057004",
    "< 404684003 : [0..many] 363698007 = << 39057004",
    "< 404684003 : (363698007 = << 39057004 OR 116676008 = << 415582006), 42752001 = *",
    "< 404684003 : ( ( 363698007 = << 39057004 ) )",
    "< 105590001 : R 127489000 = << 1234567",
    "< 105590001 : reverseOf 127489000 = << 1234567",
    "< 105590001 : [2..*] R 127489000 = *",
    "< 763158003 : 1142135004 = #500",
    "< 763158003 : 1142135004 >= #0.5",
    "< 763158003 : 1142135004 < #-1",
    "< 763158003 : 1142135004 != #+2.25",
    "< 763158003 : 1142135004 <= #0",
    "< 763158003 : 1142135004 > #10",
    "< 763158003 : 1000701000003104 = \"Barium milkshake\"",
    "< 763158003 : 1000701000003104 = wild:\"*capsule\"",
    "< 763158003 : 1000701000003104 = match:\"barium\"",
    "< 763158003 : 1000701000003104 = (\"a\" wild:\"b*\")",
    "< 763158003 : 1000701000003104 != \"x\"",
    "<< 373873005 : 1142139005 != \"\"",
    "<< 373873005 : 1142139005 = \"\"",
    "<< 373873005 : 1142139005 = \"  \"",
    "<< 373873005 : 1142139005 = wild:\"\"",
    "< 763158003 : 1000711000003102 = true",
    "< 763158003 : 1000711000003102 != FALSE",
    "< 404684003 : 363698007 = (< 39057004 : 272741003 = 7771000)",
    // dotted
    "< 404684003 . 363698007",
    "< 404684003 . 363698007 . << 272741003",
    "(< 404684003 : 363698007 = *) . 363698007",
    // filters: description
    "< 404684003 {{ term = \"heart att\" }}",
    "< 404684003 {{ D term = \"heart att\" }}",
    "< 404684003 {{ d term = match:\"heart att\" }}",
    "< 404684003 {{ term = wild:\"heart*\" }}",
    "< 404684003 {{ term = (\"heart\" wild:\"*card*\") }}",
    "< 404684003 {{ term != \"heart\" }}",
    "< 404684003 {{ language = en }}",
    "< 404684003 {{ language = (en es) }}",
    "< 404684003 {{ language != EN }}",
    "< 404684003 {{ typeId = 900000000000013009 |Synonym| }}",
    "< 404684003 {{ typeId = (900000000000013009 900000000000003001) }}",
    "< 404684003 {{ typeId = << 900000000000446008 }}",
    "< 404684003 {{ type = syn }}",
    "< 404684003 {{ type = (syn fsn) }}",
    "< 404684003 {{ type != def }}",
    "< 404684003 {{ dialect = en-gb }}",
    "< 404684003 {{ dialect = en-gb (prefer) }}",
    "< 404684003 {{ dialect = (en-gb en-us) }}",
    "< 404684003 {{ dialect = (en-gb (prefer) en-us (accept)) }}",
    "< 404684003 {{ dialect = (en-gb en-us) (prefer accept) }}",
    "< 404684003 {{ dialectId = 900000000000508004 }}",
    "< 404684003 {{ dialectId = 900000000000508004 (900000000000548007) }}",
    "< 404684003 {{ dialectId = (900000000000508004 900000000000509007 (prefer)) }}",
    "< 404684003 {{ dialectId = << 900000000000506000 }}",
    "< 404684003 {{ moduleId = 900000000000207008 }}",
    "< 404684003 {{ moduleId = (900000000000207008 449080006) }}",
    "< 404684003 {{ effectiveTime >= \"20200101\" }}",
    "< 404684003 {{ effectiveTime = (\"20200101\" \"20210101\") }}",
    "< 404684003 {{ active = true }}",
    "< 404684003 {{ active = 0 }}",
    "< 404684003 {{ id = 123456789011 }}",
    "< 404684003 {{ id = (123456789011 123456789012) }}",
    "< 404684003 {{ term = \"heart\", language = en, type = syn, dialect = en-us (prefer) }}",
    "< 404684003 {{ term = \"heart\" }} {{ term = \"attack\" }}",
    // filters: concept
    "< 404684003 {{ C definitionStatus = primitive }}",
    "< 404684003 {{ C definitionStatus = (primitive defined) }}",
    "< 404684003 {{ C definitionStatus != defined }}",
    "< 404684003 {{ C definitionStatusId = 900000000000074008 }}",
    "< 404684003 {{ C definitionStatusId = (900000000000074008 900000000000073002) }}",
    "< 404684003 {{ C moduleId = 900000000000207008 }}",
    "< 404684003 {{ C moduleId = << 900000000000443000 }}",
    "< 404684003 {{ C moduleId != 900000000000207008 }}",
    "< 404684003 {{ C effectiveTime >= \"20200101\" }}",
    "< 404684003 {{ C effectiveTime != (\"20200101\" \"20210131\") }}",
    "< 404684003 {{ C active = false }}",
    "< 404684003 {{ C active != 1 }}",
    "< 404684003 {{ C active = true, moduleId = 900000000000207008 }}",
    "< 404684003 {{ c active = true }} {{ D term = \"x\" }}",
    // history supplements
    "<< 195967001 {{ + HISTORY }}",
    "<< 195967001 {{ + HISTORY-MIN }}",
    "<< 195967001 {{ + HISTORY-MOD }}",
    "<< 195967001 {{ + HISTORY-MAX }}",
    "<< 195967001 {{ + history-min }}",
    "<< 195967001 {{ + HISTORY (900000000000527005 OR 900000000000526001) }}",
    "<< 195967001 {{ + HISTORY (*) }}",
    "<< 195967001 {{ C active = true }} {{ + HISTORY }}",
    // comments and whitespace
    "< 404684003 /* a comment */ : /* another */ 363698007 = << 39057004",
    "\t< 404684003\r\n:\n363698007=<<39057004 ",
    "(((((< 404684003)))))",
];

#[test]
fn every_production_compiles_and_prints_back() {
    for text in PRODUCTIONS {
        let ast = parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
        let printed = ast.to_string();
        let again = parse(&printed).unwrap_or_else(|e| panic!("{text} printed as {printed}: {e}"));
        assert_eq!(ast, again, "{text} printed as {printed}");
        if text.contains("[targetComponentId]") {
            // (one field selected: concepts)
        }
        let tree = compile_ast(&ast).unwrap_or_else(|e| panic!("{text}: {e}"));
        assert_eq!(tree, compile(&printed).unwrap(), "{text}");
        assert_eq!(tree["resourceType"], "ValueSet");
        assert!(
            tree["compose"]["include"]
                .as_array()
                .is_some_and(|i| !i.is_empty()),
            "{text}"
        );
    }
}

#[test]
fn spellings_that_mean_the_same_compile_the_same() {
    for group in [
        &[
            "< 404684003",
            "descendantOf 404684003",
            "<404684003",
            "< 404684003 |Clinical finding|",
            " < /*x*/ 404684003 ",
        ][..],
        &[
            "<< 404684003",
            "descendantOrSelfOf 404684003",
            "DESCENDANTORSELFOF 404684003",
        ],
        &[
            "* : 363698007 = 39057004",
            "ANY : 363698007 = 39057004",
            "any:363698007=39057004",
        ],
        &[
            "< 1234567 AND < 7654321",
            "< 1234567 , < 7654321",
            "< 1234567 and < 7654321",
        ],
        &[
            "< 1234567 : 363698007 != 39057004",
            "< 1234567 : 363698007 NOT = 39057004",
            "< 1234567 : 363698007 <> 39057004",
        ],
        &[
            "< 1234567 : R 363698007 = *",
            "< 1234567 : reverseOf 363698007 = *",
            "< 1234567 : r 363698007 = *",
        ],
        &[
            "< 1234567 : [1..*] 363698007 = *",
            "< 1234567 : 363698007 = *",
            "< 1234567 : [1..many] 363698007 = *",
        ],
        &[
            "< 1234567 {{ term = \"a b\" }}",
            "< 1234567 {{ D term = \"a  b\" }}",
            "< 1234567 {{ d TERM = match:\"a b\" }}",
            "< 1234567 {{D term=\" a b \"}}",
        ],
        &[
            "< 1234567 {{ type = syn }}",
            "< 1234567 {{ typeId = 900000000000013009 }}",
            "< 1234567 {{ type = SYN }}",
        ],
        &[
            "< 1234567 {{ dialect = en-gb (prefer) }}",
            "< 1234567 {{ dialect = (en-gb) (prefer) }}",
            "< 1234567 {{ dialect = en-GB (PREFER) }}",
        ],
        &[
            "< 1234567 {{ dialectId = 900000000000508004 (900000000000548007) }}",
            "< 1234567 {{ dialectId = (900000000000508004) (prefer) }}",
        ],
        &["< 1234567 : 363698007 = #+2", "< 1234567 : 363698007 = #2"],
        &[
            "< 1234567 {{ active = true }}",
            "< 1234567 {{ active = 1 }}",
            "< 1234567 {{ active != false }}",
        ],
        &[
            "< 1234567 {{ C definitionStatus = primitive }}",
            "< 1234567 {{ C definitionStatusId = 900000000000074008 }}",
        ],
        &[
            "< 1234567 {{ C active = true }}",
            "< 1234567 {{ C active != 0 }}",
        ],
        &[
            "<< 1234567 {{ + HISTORY }}",
            "<< 1234567 {{ + HISTORY-MAX }}",
            "<< 1234567 {{+history}}",
        ],
        &["^ 700043003", "memberOf 700043003", "^700043003"],
        &["(1234567)", "1234567", "((1234567 |x|))"],
        &["<< (1234567)", "<< 1234567"],
        &["< 1234567 AND *", "< 1234567", "* AND < 1234567"],
        &[
            "(< 1234561 OR < 1234562) OR < 1234563",
            "< 1234561 OR (< 1234562 OR < 1234563)",
            "< 1234561 OR < 1234562 OR < 1234563",
        ],
    ] {
        let first = c(group[0]);
        for other in &group[1..] {
            assert_eq!(c(other), first, "{} vs {}", group[0], other);
        }
    }
}

#[test]
fn different_meanings_compile_differently() {
    for (a, b) in [
        ("< 1234567", "<< 1234567"),
        ("<! 1234567", "<<! 1234567"),
        ("> 1234567", ">> 1234567"),
        ("< 1234567 AND < 7654321", "< 1234567 OR < 7654321"),
        ("< 1234567 MINUS < 7654321", "< 7654321 MINUS < 1234567"),
        ("< 1234567 : 363698007 = *", "< 1234567 : R 363698007 = *"),
        (
            "< 1234567 : [0..1] 363698007 = *",
            "< 1234567 : 363698007 = *",
        ),
        (
            "< 1234567 : { 363698007 = *, 116676008 = * }",
            "< 1234567 : 363698007 = *, 116676008 = *",
        ),
        (
            "< 1234567 {{ term = \"a\" }} {{ term = \"b\" }}",
            "< 1234567 {{ term = \"a\", term = \"b\" }}",
        ),
        (
            "< 1234567 {{ + HISTORY-MIN }}",
            "< 1234567 {{ + HISTORY-MOD }}",
        ),
        (
            "< 1234567 {{ term = wild:\"a*\" }}",
            "< 1234567 {{ term = \"a*\" }}",
        ),
    ] {
        assert_ne!(c(a), c(b), "{a} vs {b}");
    }
}

#[test]
fn compiled_forms() {
    let sct = SNOMED;
    let vs =
        |compose: Value| json!({"resourceType":"ValueSet","status":"active","compose":compose});
    let inc = |filters: Value| json!({"system":sct,"filter":filters});
    let f = |p: &str, op: &str, v: &str| json!({"property":p,"op":op,"value":v});
    let ecl = |v: &str| f("constraint", "=", v);
    let concept = |c: &str| json!({"system":sct,"concept":[{"code":c}]});
    for (text, expected) in [
        (
            "404684003 |Clinical finding|",
            vs(json!({"include":[concept("404684003")]})),
        ),
        ("*", vs(json!({"include":[{"system":sct}]}))),
        (
            "<< 404684003",
            vs(json!({"include":[inc(json!([f("concept","is-a","404684003")]))]})),
        ),
        (
            "<<! 404684003",
            vs(
                json!({"include":[concept("404684003"), inc(json!([f("concept","child-of","404684003")]))]}),
            ),
        ),
        (
            "> 404684003",
            vs(
                json!({"include":[inc(json!([f("concept","generalizes","404684003")]))],"exclude":[concept("404684003")]}),
            ),
        ),
        (
            ">! 404684003",
            vs(json!({"include":[inc(json!([ecl(">! 404684003")]))]})),
        ),
        (
            ">>! 404684003",
            vs(json!({"include":[concept("404684003"), inc(json!([ecl(">! 404684003")]))]})),
        ),
        (
            "<< 1234567 MINUS << 7654321",
            vs(
                json!({"include":[inc(json!([f("concept","is-a","1234567")]))],"exclude":[inc(json!([f("concept","is-a","7654321")]))]}),
            ),
        ),
        (
            "<< 1234567 AND << 7654321",
            vs(
                json!({"include":[inc(json!([f("concept","is-a","1234567"),f("concept","is-a","7654321")]))]}),
            ),
        ),
        (
            "<< 1234567 AND (<< 7654321 OR << 1111111)",
            json!({"resourceType":"ValueSet","status":"active",
            "contained":[
                {"resourceType":"ValueSet","id":"e1","status":"active","compose":{"include":[inc(json!([f("concept","is-a","1234567")]))]}},
                {"resourceType":"ValueSet","id":"e2","status":"active","compose":{"include":[inc(json!([f("concept","is-a","7654321")])), inc(json!([f("concept","is-a","1111111")]))]}}],
            "compose":{"include":[{"valueSet":["#e1","#e2"]}]}}),
        ),
        (
            "(<< 7654321 OR << 1111111) AND << 1234567",
            json!({"resourceType":"ValueSet","status":"active",
            "contained":[
                {"resourceType":"ValueSet","id":"e1","status":"active","compose":{"include":[inc(json!([f("concept","is-a","7654321")])), inc(json!([f("concept","is-a","1111111")]))]}}],
            "compose":{"include":[{"system":sct,"filter":[f("concept","is-a","1234567")],"valueSet":["#e1"]}]}}),
        ),
        (
            "< 1234567 : 363698007 = 39057004, [0..1] { 116676008 = << 1111111 |x| }",
            vs(json!({"include":[inc(json!([
            f("concept","descendent-of","1234567"), ecl("* : 363698007 = 39057004"), ecl("* : [0..1] { 116676008 = << 1111111 }")]))]})),
        ),
        (
            "< (1234567 OR 7654321)",
            vs(json!({"include":[inc(json!([ecl("< (1234567 OR 7654321)")]))]})),
        ),
        (
            "< ((1234567))",
            vs(json!({"include":[inc(json!([f("concept","descendent-of","1234567")]))]})),
        ),
        (
            "^ 700043003",
            vs(json!({"include":[inc(json!([ecl("^ 700043003")]))]})),
        ),
        (
            "<< 1234567 {{ + HISTORY-MIN }}",
            vs(json!({"include":[inc(json!([ecl("(<< 1234567) {{ + HISTORY-MIN }}")]))]})),
        ),
        (
            "1234567 {{ + HISTORY }}",
            vs(json!({"include":[inc(json!([ecl("1234567 {{ + HISTORY-MAX }}")]))]})),
        ),
        (
            "< 1234567 {{ C active = true, moduleId = 7654321 }}",
            vs(json!({"include":[inc(json!([
            f("concept","descendent-of","1234567"), ecl("* {{ C active = true }}"), ecl("* {{ C moduleId = 7654321 }}")]))]})),
        ),
        (
            "< 1234567 {{ term = \"heart\", type = syn }}",
            vs(json!({"include":[inc(json!([
            f("concept","descendent-of","1234567"), ecl("* {{ D term = \"heart\", typeId = 900000000000013009 }}")]))]})),
        ),
        (
            "< 1234567 . 363698007",
            vs(json!({"include":[inc(json!([ecl("< 1234567 . 363698007")]))]})),
        ),
        (
            "1234567 : 363698007 = *",
            json!({"resourceType":"ValueSet","status":"active",
            "contained":[{"resourceType":"ValueSet","id":"e1","status":"active","compose":{"include":[concept("1234567")]}}],
            "compose":{"include":[{"system":sct,"filter":[ecl("* : 363698007 = *")],"valueSet":["#e1"]}]}}),
        ),
    ] {
        assert_eq!(
            c(text),
            expected,
            "{text}\n{}",
            serde_json::to_string_pretty(&c(text)).unwrap()
        );
    }
}

/// Each `constraint` filter's text compiles to that same filter: the compiler gives the
/// smallest expression it cannot say otherwise, and nothing further to take apart.
#[test]
fn constraint_filters_are_fixed_points() {
    let mut r = Rng(77);
    let mut texts: Vec<String> = PRODUCTIONS.iter().map(|s| s.to_string()).collect();
    texts.extend((0..2000).map(|_| generate(&mut r, 4)));
    let mut seen = 0;
    for text in texts {
        let Ok(vs) = compile(&text) else { continue };
        let mut values = vec![];
        let mut stack = vec![vs.clone()];
        while let Some(v) = stack.pop() {
            match v {
                Value::Object(m) => {
                    if m.get("property") == Some(&json!("constraint")) {
                        values.push(m["value"].as_str().unwrap().to_owned());
                    }
                    stack.extend(m.into_iter().map(|(_, v)| v));
                }
                Value::Array(a) => stack.extend(a),
                _ => {}
            }
        }
        for v in values {
            seen += 1;
            let again = compile(&v).unwrap_or_else(|e| panic!("{text}: fragment {v}: {e}"));
            assert_eq!(
                again,
                json!({"resourceType":"ValueSet","status":"active","compose":{"include":[
                    {"system":SNOMED,"filter":[{"property":"constraint","op":"=","value":v}]}]}}),
                "{text}: fragment {v}"
            );
        }
    }
    assert!(seen > 1000, "{seen}");
}

#[test]
fn a_set_used_twice_is_contained_once() {
    let vs = c("(<< 1234567 OR << 7654321) AND (< (<< 1234567 OR << 7654321))");
    let contained = vs["contained"].as_array().unwrap();
    assert_eq!(contained.len(), 1, "{vs}");
}

#[test]
fn syntax_errors_say_where_and_what_was_expected() {
    for (text, position, fragment) in [
        ("<<", 2, "expected a concept id"),
        ("<< 10200004 <<", 12, "expected the end of the expression"),
        ("<< abc", 3, "expected"),
        ("(< 1234567", 10, "expected ')'"),
        ("< 1234567 :", 11, "expected"),
        ("< 1234567 : 363698007", 21, "comparison operator"),
        ("< 1234567 : 363698007 = ", 24, "expected a concept id"),
        ("64572001 AND 64572001 OR 64572001", 22, "cannot be mixed"),
        (
            "<< 128045006 OR << 10200004 AND << 64572001",
            28,
            "cannot be mixed",
        ),
        ("<< 1 MINUS << 2", 3, "not a SNOMED CT identifier"),
        (
            "<< 1234567 MINUS << 7654321 MINUS << 1111111",
            28,
            "MINUS takes two operands",
        ),
        (
            "< 1234567 : 363698007 = 1234567 OR 116676008 = 1234567 AND 42752001 = *",
            55,
            "cannot be mixed",
        ),
        ("< 1234567 : [2..1] 363698007 = *", 17, "maximum is less"),
        (
            "< 1234567 : { { 363698007 = * } }",
            14,
            "groups do not nest",
        ),
        (
            "(< 1234567 : 363698007 = 10200004 OR 404684003)",
            46,
            "comparison operator",
        ),
        ("< 1234567 : 363698007 < 1234567", 24, "= or != only"),
        ("< 1234567 : 363698007 = #007", 25, "leading zeros"),
        ("< 1234567 : 363698007 = \"abc", 24, "unterminated string"),
        ("< 1234567 |abc", 10, "unterminated term"),
        ("< 1234567 /* x", 10, "unterminated comment"),
        ("< 1234567 {{ term = \"\" }}", 20, "must not be empty"),
        ("< 1234567 {{ D term = \"   \" }}", 22, "must not be empty"),
        (
            "< 1234567 {{ D term = wild:\"\" }}",
            27,
            "must not be empty",
        ),
        (
            "<< 763158003 {{ + HISTORY-MIN }} {{ + HISTORY-MAX }}",
            33,
            "expected the end of the expression",
        ),
        ("< 1234567 {{ language = english }}", 24, "two-letter"),
        ("< 1234567 {{ foo = 1 }}", 13, "unknown description filter"),
        (
            "< 1234567 {{ C term = \"x\" }}",
            15,
            "unknown concept filter",
        ),
        ("< 1234567 {{ M mapTarget = \"x\" }}", 10, "member filter"),
        ("< 1234567 {{ term = \"x\" ", 24, "'}}'"),
        ("< 1234567 {{ + HISTORY-FOO }}", 23, "MIN, MOD or MAX"),
        ("< 1234567 {{ effectiveTime > \"2020\" }}", 29, "YYYYMMDD"),
        ("< 1234567 {{ active = maybe }}", 22, "true, false, 1 or 0"),
        ("< 1234567 {{ type = foo }}", 20, "syn, fsn or def"),
        ("< 1234567 {{ term > \"x\" }}", 13, "= or != only"),
        ("< 1234567 ANDx < 7654321", 10, "the end of the expression"),
        ("< 1234567 AND< 7654321", 13, "whitespace after AND"),
        ("", 0, "an expression constraint"),
        ("   ", 3, "an expression constraint"),
        ("LOINC#", 6, "a code after LOINC#"),
        ("\"LOINC\"", 0, "alternate identifier"),
        ("^ [mapTarget, mapGroup] 447562003", 0, "rows, not concepts"),
        ("^ [*] 447562003", 0, "rows, not concepts"),
    ] {
        let e = err(text);
        assert!(e.message.contains(fragment), "{text}: {e}");
        assert_eq!(e.position, position, "{text}: {e}");
    }
}

#[test]
fn nesting_is_limited_and_never_overflows() {
    // (on a thread with the 2 MiB stack the server's worker threads have)
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(|| {
            let parens = |n: usize| format!("{}< 404684003{}", "(".repeat(n), ")".repeat(n));
            assert!(compile(&parens(MAX_DEPTH - 1)).is_ok());
            assert_eq!(err(&parens(MAX_DEPTH + 1)).kind, ErrorKind::Limit);
            assert_eq!(err(&parens(50_000)).kind, ErrorKind::Limit);
            let refine = |n: usize| {
                format!(
                    "404684003 : {}363698007 = 404684003{}",
                    "363698007 = ( 404684003 : ".repeat(n),
                    " )".repeat(n)
                )
            };
            assert!(compile(&refine(10)).is_ok());
            assert!(compile(&refine(40)).is_ok());
            assert_eq!(err(&refine(5_000)).kind, ErrorKind::Limit);
            // the deepest expression of each kind of nesting that is read, and one level more
            // (an attribute's value in brackets, alone or after an operator, costs the parser
            // the most stack a level)
            for (open, close, core, per_level) in [
                ("404684003 : 363698007 = ( ", " )", "404684003", 1),
                (
                    "404684003 : 363698007 = ( 404684003 OR ",
                    " )",
                    "404684003",
                    1,
                ),
                (
                    "404684003 : 363698007 = ( 404684003 MINUS ",
                    " )",
                    "404684003",
                    1,
                ),
                ("404684003 : { 363698007 = ( ", " ) }", "404684003", 2),
                ("404684003 : R 363698007 = ( ", " )", "404684003", 1),
                ("^ ( ", " )", "404684003", 1),
                ("< ( ", " )", "404684003", 1),
                ("404684003 . ( ", " )", "363698007", 1),
                ("404684003 {{ +HISTORY ( ", " ) }}", "404684003", 2),
            ] {
                let text = |n: usize| format!("{}{core}{}", open.repeat(n), close.repeat(n));
                let deepest = (MAX_DEPTH - 1) / per_level;
                assert!(compile(&text(deepest)).is_ok(), "{open}");
                assert_eq!(err(&text(deepest + 1)).kind, ErrorKind::Limit, "{open}");
            }
            let brackets = |n: usize| {
                format!(
                    "404684003 : {}363698007 = 404684003{}",
                    "( ".repeat(n),
                    " )".repeat(n)
                )
            };
            assert!(compile(&brackets(50)).is_ok());
            assert_eq!(err(&brackets(20_000)).kind, ErrorKind::Limit);
            let groups = format!("404684003 : {}", vec!["{ 363698007 = * }"; 200].join(", "));
            assert!(compile(&groups).is_ok());
            let chain = |n: usize| vec!["< 404684003"; n].join(" OR ");
            assert!(compile(&chain(MAX_TERMS)).is_ok());
            assert_eq!(err(&chain(MAX_TERMS + 1)).kind, ErrorKind::Limit);
            let history = format!("{}*{}", "< (* {{ + HISTORY (".repeat(60), ")}})".repeat(60));
            assert!(compile(&history).is_err());
            assert_eq!(err(&"x".repeat(MAX_LENGTH + 1)).kind, ErrorKind::Limit);
        })
        .unwrap()
        .join()
        .unwrap();
}

/// A small deterministic generator (xorshift).
pub(crate) struct Rng(pub u64);
impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub(crate) fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    pub(crate) fn pick<'a>(&mut self, v: &[&'a str]) -> &'a str {
        v[self.below(v.len())]
    }
}

/// A random expression from the grammar (always valid), `depth` levels at most.
pub(crate) fn generate(r: &mut Rng, depth: usize) -> String {
    let concept = |r: &mut Rng| {
        r.pick(&[
            "404684003",
            "64572001 |Disease|",
            "363698007",
            "10200004",
            "*",
            "LOINC#1234-5",
        ])
        .to_owned()
    };
    let op = |r: &mut Rng| {
        r.pick(&[
            "",
            "< ",
            "<< ",
            "<! ",
            "<<! ",
            "> ",
            ">> ",
            ">! ",
            ">>! ",
            "^ ",
            "descendantOf ",
            "!!> ",
        ])
        .to_owned()
    };
    let sub = |r: &mut Rng, depth: usize| -> String {
        let focus = if depth > 0 && r.below(4) == 0 {
            format!("({})", generate(r, depth - 1))
        } else {
            concept(r)
        };
        let mut s = format!("{}{focus}", op(r));
        if r.below(6) == 0 {
            s.push_str(r.pick(&[
                " {{ term = \"heart att\" }}",
                " {{ C active = true }}",
                " {{ D language = en, type = syn }}",
                " {{ + HISTORY-MIN }}",
                " {{ dialect = en-gb (prefer) }}",
            ]));
        }
        s
    };
    let attr = |r: &mut Rng, depth: usize| -> String {
        let card = r.pick(&["", "[0..1] ", "[1..*] ", "[0..0] ", "[2..*] "]);
        let rev = r.pick(&["", "", "R "]);
        let value = match r.below(4) {
            0 => format!("#{}", r.pick(&["1", "-2.5", "0.75"])),
            1 => r.pick(&["\"x y\"", "wild:\"*z\"", "true"]).to_owned(),
            _ => sub(r, depth),
        };
        let cmp = if value.starts_with('#') {
            r.pick(&["=", "!=", "<", ">="])
        } else {
            r.pick(&["=", "!="])
        };
        format!("{card}{rev}{} {cmp} {value}", sub(r, depth))
    };
    let refinement = |r: &mut Rng, depth: usize| -> String {
        let n = 1 + r.below(3);
        let sep = r.pick(&[", ", " AND ", " OR "]);
        (0..n)
            .map(|_| {
                if r.below(3) == 0 {
                    format!(
                        "{}{{ {} }}",
                        r.pick(&["", "[1..1] ", "[0..0] "]),
                        attr(r, depth)
                    )
                } else {
                    attr(r, depth)
                }
            })
            .collect::<Vec<_>>()
            .join(sep)
    };
    let d = depth.saturating_sub(1);
    match r.below(6) {
        0 => format!("{} : {}", sub(r, d), refinement(r, d)),
        1 => (0..2 + r.below(2))
            .map(|_| sub(r, d))
            .collect::<Vec<_>>()
            .join(" AND "),
        2 => (0..2 + r.below(2))
            .map(|_| sub(r, d))
            .collect::<Vec<_>>()
            .join(" OR "),
        3 => format!("{} MINUS {}", sub(r, d), sub(r, d)),
        4 => format!("{} . {}", sub(r, d), sub(r, d)),
        _ => sub(r, d),
    }
}

#[test]
fn generated_expressions_compile_deterministically_and_print_back() {
    let mut r = Rng(0x9e3779b97f4a7c15);
    for _ in 0..3000 {
        let text = generate(&mut r, 4);
        let ast = parse(&text).unwrap_or_else(|e| panic!("{text}: {e}"));
        let tree = compile_ast(&ast).unwrap_or_else(|e| panic!("{text}: {e}"));
        assert_eq!(compile(&text).unwrap(), tree, "{text}");
        let printed = ast.to_string();
        assert_eq!(parse(&printed).unwrap(), ast, "{text} printed as {printed}");
        // whitespace and comments (outside strings and terms) change nothing
        let mut spaced = String::new();
        let mut quoted = None;
        for ch in text.chars() {
            match (quoted, ch) {
                (None, '"' | '|') => quoted = Some(ch),
                (Some(q), c) if c == q => quoted = None,
                _ => {}
            }
            if ch == ' ' && quoted.is_none() {
                spaced.push_str("  /* c */ ");
            } else {
                spaced.push(ch);
            }
        }
        assert_eq!(compile(&spaced).unwrap(), tree, "{spaced}");
    }
}

/// The parser never panics, whatever the text, and its time grows about linearly.
#[test]
fn random_text_never_panics() {
    let alphabet = [
        "(",
        ")",
        "{",
        "}",
        "{{",
        "}}",
        "[",
        "]",
        "<",
        "<<",
        "!",
        ">",
        "^",
        "*",
        ":",
        "=",
        "!=",
        ",",
        ".",
        "..",
        "#",
        "\"",
        "|",
        "/*",
        "*/",
        " ",
        "R",
        "AND ",
        "OR ",
        "MINUS ",
        "404684003",
        "0",
        "-",
        "+",
        "term",
        "wild:",
        "HISTORY",
        "M ",
        "C ",
        "D ",
        "a",
        "é",
        "\\",
        "#1.5",
        "en-gb",
        "true",
    ];
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let mut r = Rng(12345);
            for _ in 0..20_000 {
                let n = r.below(40);
                let text: String = (0..n).map(|_| alphabet[r.below(alphabet.len())]).collect();
                let _ = compile(&text);
            }
            // mutations of valid expressions
            for _ in 0..5_000 {
                let mut text = generate(&mut r, 3).into_bytes();
                for _ in 0..1 + r.below(3) {
                    if text.is_empty() {
                        break;
                    }
                    let at = r.below(text.len());
                    match r.below(3) {
                        0 => {
                            text.remove(at);
                        }
                        1 => text.insert(at, alphabet[r.below(alphabet.len())].as_bytes()[0]),
                        _ => text.truncate(at),
                    }
                }
                let _ = compile(&String::from_utf8_lossy(&text));
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn time_is_about_linear_in_length() {
    let time = |text: &str| {
        let t = std::time::Instant::now();
        for _ in 0..3 {
            let _ = compile(text);
        }
        t.elapsed()
    };
    for unit in [
        "< 404684003 OR ",
        "( ",
        "404684003 : 363698007 = ( ",
        "{{ term = \"x\" }} ",
        "/* comment */ ",
        "|term| ",
    ] {
        let small = unit.repeat(40) + "404684003";
        let large = unit.repeat(400) + "404684003";
        let (a, b) = (time(&small), time(&large));
        // ten times the text: well under a hundred times the time (allowing for noise)
        assert!(
            b < a * 60 + std::time::Duration::from_millis(5),
            "{unit:?}: {a:?} -> {b:?}"
        );
    }
}

#[test]
fn value_set_limit_rejects_over_max_values() {
    let ok_vals = vec!["\"a\""; crate::parse::MAX_VALUES].join(" ");
    let ok_ecl = format!("^ 447562003 {{{{ M mapTarget = ({ok_vals}) }}}}");
    assert!(parse(&ok_ecl).is_ok(), "{:?}", parse(&ok_ecl));

    let too_many_vals = vec!["\"a\""; crate::parse::MAX_VALUES + 1].join(" ");
    let bad_ecl = format!("^ 447562003 {{{{ M mapTarget = ({too_many_vals}) }}}}");
    let err = parse(&bad_ecl).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit);
    assert!(err.message.contains("more than 1000 values"), "{err}");

    let too_many_times = vec!["\"20200101\""; crate::parse::MAX_VALUES + 1].join(" ");
    let bad_time_ecl = format!("* {{{{ C effectiveTime = ({too_many_times}) }}}}");
    let err = parse(&bad_time_ecl).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit);
    assert!(err.message.contains("more than 1000 values"), "{err}");
}
