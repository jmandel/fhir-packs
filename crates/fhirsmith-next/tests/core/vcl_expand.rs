//! Implicit VCL value sets (`http://fhir.org/VCL?v1={expression}`) through `$expand`,
//! `$validate-code` and imports: each answers as the compose the expression compiles to,
//! supplied inline, answers.
use crate::common::editions as edition_files;
use fhirsmith_next::{Catalog, engine::execute, vcl};
use serde_json::{Value, json};
use std::sync::Arc;

const CS: &str = "http://example.org/cs/vcl";

fn resources() -> Vec<Value> {
    let c =
        |code: &str, display: &str, parent: Option<&str>, colour: &str, children: Vec<Value>| {
            let mut property = vec![json!({"code":"colour","valueCode":colour})];
            if let Some(p) = parent {
                property.push(json!({"code":"origin","valueCode":p}));
            }
            let mut concept = json!({"code":code,"display":display,"property":property});
            if !children.is_empty() {
                concept["concept"] = children.into();
            }
            concept
        };
    vec![
        json!({"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":CS,"version":"1",
            "status":"active","content":"complete","hierarchyMeaning":"is-a",
            "property":[{"code":"colour","type":"code"},{"code":"origin","type":"code"}],
            "concept":[
                c("animal","Animal",None,"none",vec![
                    c("mammal","Mammal",Some("animal"),"brown",vec![
                        c("dog","Dog",Some("mammal"),"brown",vec![]),
                        c("cat","Cat",Some("mammal"),"black",vec![])]),
                    c("bird","Bird",Some("animal"),"blue",vec![
                        c("robin","Robin",Some("bird"),"red",vec![]),
                        c("crow","Crow",Some("bird"),"black",vec![])])]),
                c("plant","Plant",None,"green",vec![
                    c("fern","Fern",Some("plant"),"green",vec![])])]}}),
        json!({"name":"tx-resource","resource":{"resourceType":"ValueSet","url":"http://example.org/vs/birds",
            "status":"active","compose":{"include":[{"system":CS,"concept":[{"code":"robin"},{"code":"crow"}]}]}}}),
    ]
}

fn run(op: &str, mut parameter: Vec<Value>) -> Value {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    parameter.extend(resources());
    let p = json!({"resourceType":"Parameters","parameter":parameter});
    let mut out = match execute(&catalog.view(vec![], &p), "ValueSet", op, &p) {
        Ok(v) => v,
        Err(e) => json!({"error": e.status, "message": e.message}),
    };
    if let Some(e) = out.get_mut("expansion").and_then(Value::as_object_mut) {
        e.remove("timestamp");
        e.remove("identifier");
    }
    out
}

fn by_url(expression: &str, extra: &[Value]) -> (Value, Value) {
    let url = vcl::implicit_url(expression);
    let mut inline = vcl::parse(expression).unwrap().to_json();
    inline["url"] = url.clone().into();
    inline["status"] = "active".into();
    inline["name"] = "VCL".into();
    let a = run(
        "expand",
        [vec![json!({"name":"url","valueUri":url})], extra.to_vec()].concat(),
    );
    let b = run(
        "expand",
        [
            vec![json!({"name":"valueSet","resource":inline})],
            extra.to_vec(),
        ]
        .concat(),
    );
    (a, b)
}

/// The codes of an expansion in order, nested ones after their parent.
fn codes(v: &Value) -> Vec<String> {
    fn walk(rows: &Value, out: &mut Vec<String>) {
        for r in rows.as_array().into_iter().flatten() {
            out.push(r["code"].as_str().unwrap().to_owned());
            walk(&r["contains"], out);
        }
    }
    let mut out = vec![];
    walk(&v["expansion"]["contains"], &mut out);
    out
}

const EXPRESSIONS: [&str; 46] = [
    "(http://example.org/cs/vcl)dog",
    "(http://example.org/cs/vcl)(dog;cat;fern)",
    "(http://example.org/cs/vcl)*",
    "(http://example.org/cs/vcl)concept<<mammal",
    "(http://example.org/cs/vcl)concept<mammal",
    "(http://example.org/cs/vcl)concept~<<animal",
    "(http://example.org/cs/vcl)concept>>dog",
    "(http://example.org/cs/vcl)concept<!animal",
    "(http://example.org/cs/vcl)colour=black",
    "(http://example.org/cs/vcl)colour^{black,red}",
    "(http://example.org/cs/vcl)colour~^{black,red}",
    "(http://example.org/cs/vcl)code/\"c.*\"",
    "(http://example.org/cs/vcl)origin?true",
    "(http://example.org/cs/vcl)(concept<<animal,colour=black)",
    "(http://example.org/cs/vcl)(concept<<animal)-((http://example.org/cs/vcl)colour=brown)",
    "(http://example.org/cs/vcl)concept<<animal - (http://example.org/cs/vcl)colour=brown",
    "^http://example.org/vs/birds",
    "(http://example.org/cs/vcl)(concept<<bird;concept<<plant)-((http://example.org/cs/vcl)crow)",
    "(http://example.org/cs/vcl|1)concept<<mammal",
    "(http://example.org/cs/vcl)*",
    "(http://example.org/cs/vcl)* - (http://example.org/cs/vcl)concept<<animal",
    "(http://example.org/cs/vcl)(concept<<animal,concept<<bird)",
    "(http://example.org/cs/vcl)(dog,concept<<mammal)",
    "(http://example.org/cs/vcl)(dog,cat)",
    "(http://example.org/cs/vcl)((concept<<bird - crow);fern)",
    "(http://example.org/cs/vcl)concept^http://example.org/vs/birds",
    "(http://example.org/cs/vcl)concept~^{dog,cat}",
    "(http://example.org/cs/vcl)concept^{concept<<bird,colour=black}",
    "(http://example.org/cs/vcl)concept~^{concept<<animal}",
    // `of` operator (v.p)
    "(http://example.org/cs/vcl)dog.origin",
    "(http://example.org/cs/vcl){dog,cat}.origin",
    "(http://example.org/cs/vcl){dog,robin}.origin",
    "(http://example.org/cs/vcl)*.origin",
    "(http://example.org/cs/vcl){concept<<mammal}.origin",
    "(http://example.org/cs/vcl){dog.origin}.origin",
    "(http://example.org/cs/vcl)http://example.org/vs/birds .origin",
    "(http://example.org/cs/vcl)dog.parent",
    "(http://example.org/cs/vcl)mammal.child",
    "(http://example.org/cs/vcl)({concept<<animal}.origin,colour=brown)",
    "(http://example.org/cs/vcl)(dog.origin;fern.origin)",
    "(http://example.org/cs/vcl)(*.origin)-((http://example.org/cs/vcl)dog.origin)",
    // set-valued property in / not-in
    "(http://example.org/cs/vcl)origin^{concept<<mammal}",
    "(http://example.org/cs/vcl)origin~^{concept<<mammal}",
    "(http://example.org/cs/vcl)origin^http://example.org/vs/birds",
    "(http://example.org/cs/vcl)origin~^http://example.org/vs/birds",
    "(http://example.org/cs/vcl)origin^{origin^{concept<<animal}}",
];

#[test]
fn an_implicit_vcl_value_set_expands_as_its_compose_inline() {
    for expression in EXPRESSIONS {
        for extra in [
            vec![],
            vec![
                json!({"name":"count","valueInteger":2}),
                json!({"name":"offset","valueInteger":1}),
            ],
            vec![json!({"name":"filter","valueString":"r"})],
            vec![json!({"name":"includeDefinition","valueBoolean":true})],
        ] {
            let (a, b) = by_url(expression, &extra);
            assert_eq!(a, b, "{expression} {extra:?}");
        }
    }
    let (a, _) = by_url("(http://example.org/cs/vcl)concept<<mammal", &[]);
    assert_eq!(codes(&a), ["mammal", "dog", "cat"], "{a}");
    // the system applies to the bracket (FHIRsmith's parser dropped it)
    let (a, _) = by_url(
        "(http://example.org/cs/vcl)(concept<<animal)-((http://example.org/cs/vcl)colour=brown)",
        &[],
    );
    // (cat, whose parent is excluded, comes after the rest)
    assert_eq!(codes(&a), ["animal", "bird", "robin", "crow", "cat"], "{a}");
    let (b, _) = by_url(
        "(http://example.org/cs/vcl)concept<<animal - (http://example.org/cs/vcl)colour=brown",
        &[],
    );
    assert_eq!(codes(&a), codes(&b));
    for (expression, want) in [
        (
            "(http://example.org/cs/vcl)*",
            vec![
                "animal", "bird", "cat", "crow", "dog", "fern", "mammal", "plant", "robin",
            ],
        ),
        (
            "(http://example.org/cs/vcl)* - (http://example.org/cs/vcl)concept<<animal",
            vec!["fern", "plant"],
        ),
        (
            "(http://example.org/cs/vcl)(concept<<animal,concept<<bird)",
            vec!["bird", "crow", "robin"],
        ),
        (
            "(http://example.org/cs/vcl)(dog,concept<<mammal)",
            vec!["dog"],
        ),
        ("(http://example.org/cs/vcl)(dog,cat)", vec![]),
        (
            "(http://example.org/cs/vcl)((concept<<bird - crow);fern)",
            vec!["bird", "fern", "robin"],
        ),
        (
            "(http://example.org/cs/vcl)concept^http://example.org/vs/birds",
            vec!["crow", "robin"],
        ),
        (
            "(http://example.org/cs/vcl)concept~^{dog,cat}",
            vec!["animal", "bird", "crow", "fern", "mammal", "plant", "robin"],
        ),
        (
            "(http://example.org/cs/vcl)concept^{concept<<bird,colour=black}",
            vec!["crow"],
        ),
        (
            "(http://example.org/cs/vcl)concept~^{concept<<animal}",
            vec!["fern", "plant"],
        ),
    ] {
        let (a, _) = by_url(expression, &[]);
        let mut got = codes(&a);
        got.sort();
        assert_eq!(got, want, "{expression}: {a}");
    }
    let (a, _) = by_url("^http://example.org/vs/birds", &[]);
    assert_eq!(codes(&a), ["robin", "crow"]);
}

#[test]
fn validate_code_against_an_implicit_vcl_value_set() {
    for expression in EXPRESSIONS {
        let url = vcl::implicit_url(expression);
        let mut inline = vcl::parse(expression).unwrap().to_json();
        inline["url"] = url.clone().into();
        for code in ["dog", "robin", "fern", "unicorn"] {
            let coding = || {
                vec![
                    json!({"name":"system","valueUri":CS}),
                    json!({"name":"code","valueCode":code}),
                ]
            };
            let a = run(
                "validate-code",
                [vec![json!({"name":"url","valueUri":url})], coding()].concat(),
            );
            let b = run(
                "validate-code",
                [vec![json!({"name":"valueSet","resource":inline})], coding()].concat(),
            );
            assert_eq!(a, b, "{expression} {code}");
        }
    }
}

#[test]
fn an_implicit_vcl_value_set_can_be_imported() {
    let url = vcl::implicit_url("(http://example.org/cs/vcl)concept<<bird");
    let vs = json!({"resourceType":"ValueSet","status":"active","compose":{
        "include":[{"valueSet":[url]}],"exclude":[{"system":CS,"concept":[{"code":"crow"}]}]}});
    let out = run("expand", vec![json!({"name":"valueSet","resource":vs})]);
    assert_eq!(codes(&out), ["bird", "robin"]);
}

#[test]
fn a_vcl_url_that_does_not_parse_is_an_error() {
    let url = vcl::implicit_url("(http://example.org/cs/vcl)((dog");
    let out = run("expand", vec![json!({"name":"url","valueUri":url})]);
    assert_eq!(out["error"], 400, "{out}");
    assert!(
        out["message"]
            .as_str()
            .unwrap()
            .ends_with("is not valid VCL: Expected CLOSE but got EOF at position 32"),
        "{out}"
    );
    // an unencoded expression in the url is read as the query gives it
    let out = run(
        "expand",
        vec![
            json!({"name":"url","valueUri":"http://fhir.org/VCL?v1=(http://example.org/cs/vcl)(dog;cat)"}),
        ],
    );
    assert_eq!(codes(&out), ["dog", "cat"]);
}

#[test]
fn of_and_property_value_sets_evaluate_and_validate() {
    for (expression, want) in [
        ("(http://example.org/cs/vcl)dog.origin", vec!["mammal"]),
        (
            "(http://example.org/cs/vcl){dog,cat}.origin",
            vec!["mammal"],
        ),
        (
            "(http://example.org/cs/vcl){dog,robin}.origin",
            vec!["bird", "mammal"],
        ),
        (
            "(http://example.org/cs/vcl)*.origin",
            vec!["animal", "bird", "mammal", "plant"],
        ),
        (
            "(http://example.org/cs/vcl){concept<<mammal}.origin",
            vec!["animal", "mammal"],
        ),
        (
            "(http://example.org/cs/vcl){dog.origin}.origin",
            vec!["animal"],
        ),
        (
            "(http://example.org/cs/vcl)http://example.org/vs/birds .origin",
            vec!["bird"],
        ),
        ("(http://example.org/cs/vcl)dog.parent", vec!["mammal"]),
        (
            "(http://example.org/cs/vcl)mammal.child",
            vec!["cat", "dog"],
        ),
        (
            "(http://example.org/cs/vcl)({concept<<animal}.origin,colour=brown)",
            vec!["mammal"],
        ),
        (
            "(http://example.org/cs/vcl)(dog.origin;fern.origin)",
            vec!["mammal", "plant"],
        ),
        (
            "(http://example.org/cs/vcl)(*.origin)-((http://example.org/cs/vcl)dog.origin)",
            vec!["animal", "bird", "plant"],
        ),
        (
            "(http://example.org/cs/vcl)origin^{concept<<mammal}",
            vec!["cat", "dog"],
        ),
        (
            "(http://example.org/cs/vcl)origin~^{concept<<mammal}",
            vec!["animal", "bird", "crow", "fern", "mammal", "plant", "robin"],
        ),
        (
            "(http://example.org/cs/vcl)origin^{concept<<animal}",
            vec!["bird", "cat", "crow", "dog", "mammal", "robin"],
        ),
        (
            "(http://example.org/cs/vcl)origin^http://example.org/vs/birds",
            vec![],
        ),
        (
            "(http://example.org/cs/vcl)origin~^http://example.org/vs/birds",
            vec![
                "animal", "bird", "cat", "crow", "dog", "fern", "mammal", "plant", "robin",
            ],
        ),
        (
            "(http://example.org/cs/vcl)origin^{origin^{concept<<animal}}",
            vec!["cat", "crow", "dog", "robin"],
        ),
    ] {
        let (a, b) = by_url(expression, &[]);
        assert_eq!(a, b, "{expression}");
        let mut got = codes(&a);
        got.sort();
        assert_eq!(got, want, "{expression}: {a}");
        let url = vcl::implicit_url(expression);
        for code in ["animal", "mammal", "dog", "bird", "robin", "plant", "fern"] {
            let out = run(
                "validate-code",
                vec![
                    json!({"name":"url","valueUri":url}),
                    json!({"name":"system","valueUri":CS}),
                    json!({"name":"code","valueCode":code}),
                ],
            );
            let result = out["parameter"]
                .as_array()
                .and_then(|ps| ps.iter().find(|p| p["name"] == "result"))
                .and_then(|p| p["valueBoolean"].as_bool())
                .unwrap_or_else(|| panic!("no result for {expression} {code}: {out}"));
            assert_eq!(
                result,
                want.contains(&code),
                "validate-code {expression} {code}: {out}"
            );
        }
    }

    // Supplement-declared property with `of` and property `in`/`not-in`
    let supp = json!({"name":"tx-resource","resource":{
        "resourceType":"CodeSystem",
        "url":"http://example.org/cs/vcl-supp",
        "version":"1",
        "status":"active",
        "content":"supplement",
        "supplements":CS,
        "property":[{"code":"ally","type":"code"}],
        "concept":[
            {"code":"dog","property":[{"code":"ally","valueCode":"robin"}]},
            {"code":"cat","property":[{"code":"ally","valueCode":"fern"}]}
        ]
    }});
    for (expr, want) in [
        ("(http://example.org/cs/vcl)dog.ally", vec!["robin"]),
        ("(http://example.org/cs/vcl)*.ally", vec!["fern", "robin"]),
        (
            "(http://example.org/cs/vcl)ally^http://example.org/vs/birds",
            vec!["dog"],
        ),
        (
            "(http://example.org/cs/vcl)ally~^http://example.org/vs/birds",
            vec![
                "animal", "bird", "cat", "crow", "fern", "mammal", "plant", "robin",
            ],
        ),
    ] {
        let url = vcl::implicit_url(expr);
        let out = run(
            "expand",
            vec![
                json!({"name":"url","valueUri":url}),
                supp.clone(),
                json!({"name":"useSupplement","valueCanonical":"http://example.org/cs/vcl-supp"}),
            ],
        );
        let mut got = codes(&out);
        got.sort();
        assert_eq!(got, want, "{expr}: {out}");
    }

    // `valueCoding` property + `activeOnly=true` on `of` and property `in`/`not-in`
    let extra_cs = json!({"name":"tx-resource","resource":{
        "resourceType":"CodeSystem",
        "url":"http://example.org/cs/vcl-coding",
        "version":"1",
        "status":"active",
        "content":"complete",
        "property":[
            {"code":"ref","type":"Coding"},
            {"code":"status","type":"code"}
        ],
        "concept":[
            {"code":"a","display":"Alpha","property":[
                {"code":"ref","valueCoding":{"system":"http://example.org/cs/vcl-coding","code":"b"}}
            ]},
            {"code":"b","display":"Beta","property":[
                {"code":"status","valueCode":"inactive"},
                {"code":"ref","valueCoding":{"system":"http://example.org/cs/vcl-coding","code":"c"}}
            ]},
            {"code":"c","display":"Gamma"}
        ]
    }});
    let of_all = run(
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url("(http://example.org/cs/vcl-coding)*.ref")}),
            extra_cs.clone(),
        ],
    );
    assert_eq!(codes(&of_all), ["b", "c"], "{of_all}");
    let of_active = run(
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url("(http://example.org/cs/vcl-coding)*.ref")}),
            json!({"name":"activeOnly","valueBoolean":true}),
            extra_cs.clone(),
        ],
    );
    assert_eq!(codes(&of_active), ["c"], "{of_active}");
    let in_coding = run(
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url("(http://example.org/cs/vcl-coding)ref^{concept=b}")}),
            extra_cs,
        ],
    );
    assert_eq!(codes(&in_coding), ["a"], "{in_coding}");
}

#[test]
fn of_and_property_value_sets_errors_and_cycles() {
    // Unknown property in `of` and property `in` -> 422 FILTER_NOT_UNDERSTOOD in expand & validate
    for expr in [
        "(http://example.org/cs/vcl)dog.nonexistent",
        "(http://example.org/cs/vcl)nonexistent^http://example.org/vs/birds",
        "(http://example.org/cs/vcl)nonexistent^{concept<<mammal}",
    ] {
        let url = vcl::implicit_url(expr);
        let exp = run("expand", vec![json!({"name":"url","valueUri":url})]);
        assert_eq!(exp["error"], 422, "expand {expr}: {exp}");
        assert!(
            exp["message"]
                .as_str()
                .unwrap_or("")
                .contains("is not understood or supported"),
            "expand {expr}: {exp}"
        );
        let val = run(
            "validate-code",
            vec![
                json!({"name":"url","valueUri":url}),
                json!({"name":"system","valueUri":CS}),
                json!({"name":"code","valueCode":"dog"}),
            ],
        );
        assert_eq!(val["error"], 422, "validate {expr}: {val}");
    }

    // Missing ValueSet reference -> 422 not-found
    for expr in [
        "(http://example.org/cs/vcl)http://example.org/vs/missing .origin",
        "(http://example.org/cs/vcl)origin^http://example.org/vs/missing",
    ] {
        let url = vcl::implicit_url(expr);
        let exp = run("expand", vec![json!({"name":"url","valueUri":url})]);
        assert_eq!(exp["error"], 422, "missing VS {expr}: {exp}");
    }

    // Cycle detection through `of` and through property `in`: a value set that imports the
    // VCL value set naming it (an ordinary compose does not read `of` or `in` a value set)
    for (url, expr) in [
        (
            "http://example.org/vs/cycle-of",
            "(http://example.org/cs/vcl)http://example.org/vs/cycle-of .origin",
        ),
        (
            "http://example.org/vs/cycle-in",
            "(http://example.org/cs/vcl)origin^http://example.org/vs/cycle-in",
        ),
    ] {
        let cycle = json!({"name":"tx-resource","resource":{
            "resourceType":"ValueSet",
            "url":url,
            "status":"active",
            "compose":{"include":[{"valueSet":[vcl::implicit_url(expr)]}]}
        }});
        let out = run("expand", vec![json!({"name":"url","valueUri":url}), cycle]);
        assert_eq!(out["error"], 400, "{url}: {out}");
        assert!(
            out["message"]
                .as_str()
                .unwrap_or("")
                .contains("circularity"),
            "{url}: {out}"
        );
    }
}

#[test]
fn the_path_form_of_the_url() {
    let out = run(
        "expand",
        vec![
            json!({"name":"url","valueUri":"http://fhir.org/VCL/(http://example.org/cs/vcl)(dog%3Bcat)"}),
        ],
    );
    assert_eq!(codes(&out), ["dog", "cat"], "{out}");
}

fn fixture_catalog(file: &str) -> Arc<Catalog> {
    let dir = edition_files::fixtures_dir();
    Arc::new(Catalog::load(vec![dir.join(file)], vec![]).unwrap())
}

fn run_on(catalog: &Arc<Catalog>, op: &str, parameter: Vec<Value>) -> Value {
    let p = json!({"resourceType":"Parameters","parameter":parameter});
    let mut out = match execute(&catalog.view(vec![], &p), "ValueSet", op, &p) {
        Ok(v) => v,
        Err(e) => json!({"error": e.status, "message": e.message}),
    };
    if let Some(e) = out.get_mut("expansion").and_then(Value::as_object_mut) {
        e.remove("timestamp");
        e.remove("identifier");
    }
    out
}

fn validate_bool(out: &Value) -> bool {
    out["parameter"]
        .as_array()
        .and_then(|ps| ps.iter().find(|p| p["name"] == "result"))
        .and_then(|p| p["valueBoolean"].as_bool())
        .unwrap_or_else(|| panic!("expected validate-code result: {out}"))
}

#[test]
#[ignore = "requires pinned SNOMED CT edition fixture"]
fn snomed_of_and_property_in_value_sets() {
    let catalog = fixture_catalog("sct-intl-20260701-lo.db");
    let sct = "http://snomed.info/sct";

    // 1. Single-concept `of`: Finding site (363698007) of Myocardial infarction (22298006)
    let expr = "(http://snomed.info/sct)22298006.363698007";
    let url = vcl::implicit_url(expr);
    let exp = run_on(
        &catalog,
        "expand",
        vec![json!({"name":"url","valueUri":url})],
    );
    let got = codes(&exp);
    assert!(
        got.iter().any(|c| c == "74281007"),
        "expected Myocardium structure 74281007 in {got:?}"
    );
    // Inline parity
    let mut inline = vcl::parse(expr).unwrap().to_json();
    inline["url"] = url.clone().into();
    inline["status"] = "active".into();
    inline["name"] = "VCL".into();
    let exp_inline = run_on(
        &catalog,
        "expand",
        vec![json!({"name":"valueSet","resource":inline})],
    );
    assert_eq!(exp, exp_inline);
    // Validate code
    let v_ok = run_on(
        &catalog,
        "validate-code",
        vec![
            json!({"name":"url","valueUri":url}),
            json!({"name":"system","valueUri":sct}),
            json!({"name":"code","valueCode":"74281007"}),
        ],
    );
    assert!(validate_bool(&v_ok), "{v_ok}");
    let v_no = run_on(
        &catalog,
        "validate-code",
        vec![
            json!({"name":"url","valueUri":url}),
            json!({"name":"system","valueUri":sct}),
            json!({"name":"code","valueCode":"22298006"}),
        ],
    );
    assert!(!validate_bool(&v_no), "{v_no}");

    // 2. Filter-list `of` + chained `of`: Finding sites of MI descendants, then their parents
    let chained = "(http://snomed.info/sct){{concept<<22298006}.363698007}.116680003";
    let exp_chain = run_on(
        &catalog,
        "expand",
        vec![json!({"name":"url","valueUri":vcl::implicit_url(chained)})],
    );
    assert!(!codes(&exp_chain).is_empty(), "{exp_chain}");

    // 3. `parent`, `child`, and `*.363698007` (paged)
    let exp_par = run_on(
        &catalog,
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url("(http://snomed.info/sct)22298006.parent")}),
        ],
    );
    assert!(!codes(&exp_par).is_empty(), "{exp_par}");
    let exp_ch = run_on(
        &catalog,
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url("(http://snomed.info/sct)22298006.child")}),
        ],
    );
    assert!(!codes(&exp_ch).is_empty(), "{exp_ch}");
    let exp_star = run_on(
        &catalog,
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url("(http://snomed.info/sct)*.363698007")}),
            json!({"name":"count","valueInteger":5}),
            json!({"name":"offset","valueInteger":0}),
        ],
    );
    assert_eq!(codes(&exp_star).len(), 5, "{exp_star}");
    assert!(exp_star["expansion"]["total"].as_u64().unwrap_or(0) > 100);

    // 4. Property `in` filter list & implicit ValueSet: finding site in Heart structure (80891009)
    let in_filter = "(http://snomed.info/sct)363698007^{concept<<80891009}";
    let in_vs = "(http://snomed.info/sct)363698007^http://snomed.info/sct?fhir_vs=isa/80891009";
    let exp_f = run_on(
        &catalog,
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url(in_filter)}),
            json!({"name":"count","valueInteger":10}),
        ],
    );
    let exp_v = run_on(
        &catalog,
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url(in_vs)}),
            json!({"name":"count","valueInteger":10}),
        ],
    );
    assert_eq!(exp_f["expansion"]["total"], exp_v["expansion"]["total"]);
    assert_eq!(codes(&exp_f), codes(&exp_v));
    assert!(exp_f["expansion"]["total"].as_u64().unwrap_or(0) > 50);
    // MI (22298006) has finding site in Heart structure
    let v_mi = run_on(
        &catalog,
        "validate-code",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url(in_filter)}),
            json!({"name":"system","valueUri":sct}),
            json!({"name":"code","valueCode":"22298006"}),
        ],
    );
    assert!(validate_bool(&v_mi), "{v_mi}");

    // 5. Property `not-in`
    let not_in = "(http://snomed.info/sct)363698007~^{concept<<80891009}";
    let v_mi_out = run_on(
        &catalog,
        "validate-code",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url(not_in)}),
            json!({"name":"system","valueUri":sct}),
            json!({"name":"code","valueCode":"22298006"}),
        ],
    );
    assert!(!validate_bool(&v_mi_out), "{v_mi_out}");
    let v_heart_in = run_on(
        &catalog,
        "validate-code",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url(not_in)}),
            json!({"name":"system","valueUri":sct}),
            json!({"name":"code","valueCode":"80891009"}),
        ],
    );
    assert!(validate_bool(&v_heart_in), "{v_heart_in}");

    // 6. Unknown property -> 422 FILTER_NOT_UNDERSTOOD
    let bad = run_on(
        &catalog,
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url("(http://snomed.info/sct)22298006.999999999")}),
        ],
    );
    assert_eq!(bad["error"], 422, "{bad}");
}

#[test]
#[ignore = "requires pinned LOINC edition fixture"]
fn loinc_of_and_property_in_value_sets() {
    let catalog = fixture_catalog("loinc-2.83-ko.db");
    let loinc = "http://loinc.org";

    // `of`: COMPONENT and parent of 2345-7 (Glucose [Mass/volume] in Serum or Plasma)
    let comp = run_on(
        &catalog,
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url("(http://loinc.org)2345-7.COMPONENT")}),
        ],
    );
    assert_eq!(codes(&comp), ["LP14635-4"], "{comp}");

    // Chained `{2345-7.parent}.child` includes 2345-7
    let siblings = run_on(
        &catalog,
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url("(http://loinc.org){2345-7.parent}.child")}),
        ],
    );
    assert!(codes(&siblings).iter().any(|c| c == "2345-7"), "{siblings}");

    // Property `in` filter list: COMPONENT in {concept=LP14635-4}
    let in_expr = "(http://loinc.org)COMPONENT^{concept=LP14635-4}";
    let exp_in = run_on(
        &catalog,
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url(in_expr)}),
            json!({"name":"count","valueInteger":10}),
        ],
    );
    assert!(exp_in["expansion"]["total"].as_u64().unwrap_or(0) > 10);
    let v_in = run_on(
        &catalog,
        "validate-code",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url(in_expr)}),
            json!({"name":"system","valueUri":loinc}),
            json!({"name":"code","valueCode":"2345-7"}),
        ],
    );
    assert!(validate_bool(&v_in), "{v_in}");

    // Property `not-in`
    let not_in_expr = "(http://loinc.org)COMPONENT~^{concept=LP14635-4}";
    let v_out = run_on(
        &catalog,
        "validate-code",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url(not_in_expr)}),
            json!({"name":"system","valueUri":loinc}),
            json!({"name":"code","valueCode":"2345-7"}),
        ],
    );
    assert!(!validate_bool(&v_out), "{v_out}");

    // Unknown property -> 422
    let bad = run_on(
        &catalog,
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url("(http://loinc.org)2345-7.NO_SUCH_PROP")}),
        ],
    );
    assert_eq!(bad["error"], 422, "{bad}");
}

#[test]
#[ignore = "requires pinned RxNorm edition fixture"]
fn rxnorm_of_and_property_in_value_sets() {
    let catalog = fixture_catalog("rxnorm-03022026-disp.db");
    let rxn = "http://www.nlm.nih.gov/research/umls/rxnorm";

    // `of`: 142113 (mesna 400 MG Oral Tablet).consists_of -> 334033 (mesna 400 MG)
    let step1 = run_on(
        &catalog,
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url("(http://www.nlm.nih.gov/research/umls/rxnorm)142113.consists_of")}),
        ],
    );
    assert_eq!(codes(&step1), ["334033"], "{step1}");

    // Chained `of`: {142113.consists_of}.has_ingredient -> 44 (mesna)
    let step2 = run_on(
        &catalog,
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url("(http://www.nlm.nih.gov/research/umls/rxnorm){142113.consists_of}.has_ingredient")}),
        ],
    );
    assert_eq!(codes(&step2), ["44"], "{step2}");

    // Nested property `in`: consists_of^{has_ingredient="CUI:44"}
    let expr =
        "(http://www.nlm.nih.gov/research/umls/rxnorm)consists_of^{has_ingredient=\"CUI:44\"}";
    let exp = run_on(
        &catalog,
        "expand",
        vec![json!({"name":"url","valueUri":vcl::implicit_url(expr)})],
    );
    let got = codes(&exp);
    assert!(got.iter().any(|c| c == "142113"), "{exp}");
    assert!(got.iter().any(|c| c == "142114"), "{exp}");
    let v_ok = run_on(
        &catalog,
        "validate-code",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url(expr)}),
            json!({"name":"system","valueUri":rxn}),
            json!({"name":"code","valueCode":"142113"}),
        ],
    );
    assert!(validate_bool(&v_ok), "{v_ok}");
    let v_no = run_on(
        &catalog,
        "validate-code",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url(expr)}),
            json!({"name":"system","valueUri":rxn}),
            json!({"name":"code","valueCode":"44"}),
        ],
    );
    assert!(!validate_bool(&v_no), "{v_no}");

    // Property `not-in`
    let not_in = "(http://www.nlm.nih.gov/research/umls/rxnorm)has_ingredient~^{concept=44}";
    let v_exc = run_on(
        &catalog,
        "validate-code",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url(not_in)}),
            json!({"name":"system","valueUri":rxn}),
            json!({"name":"code","valueCode":"334033"}),
        ],
    );
    assert!(!validate_bool(&v_exc), "{v_exc}");
    let v_inc = run_on(
        &catalog,
        "validate-code",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url(not_in)}),
            json!({"name":"system","valueUri":rxn}),
            json!({"name":"code","valueCode":"44"}),
        ],
    );
    assert!(validate_bool(&v_inc), "{v_inc}");

    // Unknown property -> 422
    let bad = run_on(
        &catalog,
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url("(http://www.nlm.nih.gov/research/umls/rxnorm)142113.no_such_rel")}),
        ],
    );
    assert_eq!(bad["error"], 422, "{bad}");
}

/// The codes and total of the expansion of VCL `expr` on `catalog`.
fn expanded(catalog: &Arc<Catalog>, expr: &str) -> (std::collections::BTreeSet<String>, u64) {
    let out = run_on(
        catalog,
        "expand",
        vec![json!({"name":"url","valueUri":vcl::implicit_url(expr)})],
    );
    let total = out["expansion"]["total"]
        .as_u64()
        .unwrap_or_else(|| panic!("{expr}: {out}"));
    (codes(&out).into_iter().collect(), total)
}

/// Adjacent includes of one edition, one of them selected by an `of` or a set-valued `in`
/// filter alone, expand to the union of their parts (not to the whole edition).
fn assert_union_of_parts(catalog: &Arc<Catalog>, system: &str, parts: &[&str]) {
    let mut union = std::collections::BTreeSet::new();
    for part in parts {
        let (got, total) = expanded(catalog, &format!("({system}){part}"));
        assert_eq!(got.len() as u64, total, "{part}");
        assert!(!got.is_empty(), "{part}");
        union.extend(got);
    }
    let expr = format!("({system})({})", parts.join(";"));
    let (got, total) = expanded(catalog, &expr);
    assert_eq!(total, union.len() as u64, "{expr}");
    assert_eq!(got, union, "{expr}");
    // (and the ValueSet `/VCL` gives, an ordinary compose with url `cid:{n}`, when no part
    // is a property `in` a value set)
    if !parts.iter().any(|p| p.contains('^')) {
        let compiled = vcl::compile(&expr).unwrap().to_json();
        let out = run_on(
            catalog,
            "expand",
            vec![json!({"name":"valueSet","resource":compiled})],
        );
        let got: std::collections::BTreeSet<String> = codes(&out).into_iter().collect();
        assert_eq!(
            out["expansion"]["total"],
            union.len() as u64,
            "{expr}: {out}"
        );
        assert_eq!(got, union, "{expr} compiled");
    }
}

#[test]
#[ignore = "requires pinned SNOMED CT edition fixture"]
fn snomed_of_and_property_in_next_to_another_include() {
    let catalog = fixture_catalog("sct-intl-20260701-lo.db");
    let sct = "http://snomed.info/sct";
    assert_union_of_parts(&catalog, sct, &["22298006.parent", "concept<<22298006"]);
    assert_union_of_parts(&catalog, sct, &["22298006.parent", "22298006.363698007"]);
    assert_union_of_parts(
        &catalog,
        sct,
        &["22298006.parent", "concept<<22298006", "22298006.child"],
    );
    assert_union_of_parts(
        &catalog,
        sct,
        &["concept<<22298006", "363698007^{concept<<74281007}"],
    );
}

#[test]
#[ignore = "requires pinned LOINC edition fixture"]
fn loinc_of_next_to_another_include() {
    let catalog = fixture_catalog("loinc-2.83-ko.db");
    assert_union_of_parts(
        &catalog,
        "http://loinc.org",
        &["2345-7.COMPONENT", "2345-7"],
    );
    assert_union_of_parts(
        &catalog,
        "http://loinc.org",
        &["2345-7.COMPONENT", "COMPONENT=LP14635-4"],
    );
}

/// Any compose reads `=` carrying the R6 `of` operator extension as `of` (FHIRsmith ignores
/// the extension and reads `=`: a deliberate step beyond it, so that `/VCL`'s output expands).
/// An ordinary compose reads `of` from the R6 `_op` extension, and a property `in` /
/// `not-in` an absolute url as the property's value in the value set the url names, as R6
/// reads an `in` value (valueset.html "Using Filter Values"); FHIRsmith reads that url as a
/// code. A comma-separated value is a list of codes, as before.
#[test]
fn an_ordinary_compose_reads_of_and_in_a_value_set_as_r6_does() {
    let inline = |include: Value| {
        json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[include]}}})
    };
    let of = |value: &str| {
        json!({"property":"origin","op":"=","value":value,
            "_op":{"extension":[{"url":vcl::OF_EXTENSION,"valueString":"of"}]}})
    };
    let read = run(
        "expand",
        vec![inline(json!({"system":CS,"filter":[of("mammal")]}))],
    );
    assert_eq!(codes(&read), ["animal"], "{read}");
    // (with listed codes: the listed codes and those the `of` selects, as an include's
    // concepts and filters are read, tx/workers/expand.js includeCodes)
    let listed = run(
        "expand",
        vec![inline(
            json!({"system":CS,"concept":[{"code":"dog"}],"filter":[of("cat")]}),
        )],
    );
    assert_eq!(codes(&listed), ["dog", "mammal"], "{listed}");
    let inline = |filter: Value| inline(json!({"system":CS,"filter":[filter]}));
    let filter =
        |property: &str, op: &str, value: &str| json!({"property":property,"op":op,"value":value});
    let mammals = json!({"name":"tx-resource","resource":{"resourceType":"ValueSet",
        "url":"http://example.org/vs/mammals","status":"active",
        "compose":{"include":[{"system":CS,"concept":[{"code":"mammal"}]}]}}});
    // (an absolute url: the value set it names, a plain canonical or a nested VCL url)
    for (value, want) in [
        ("http://example.org/vs/mammals", vec!["cat", "dog"]),
        (
            vcl::implicit_url("(http://example.org/cs/vcl)concept<<mammal").as_str(),
            vec!["cat", "dog"],
        ),
        ("http://example.org/vs/birds", vec![]),
    ] {
        let out = run(
            "expand",
            vec![inline(filter("origin", "in", value)), mammals.clone()],
        );
        let mut got = codes(&out);
        got.sort();
        assert_eq!(got, want, "in {value}: {out}");
        let out = run(
            "expand",
            vec![inline(filter("origin", "not-in", value)), mammals.clone()],
        );
        let got = codes(&out);
        assert_eq!(got.len(), 9 - want.len(), "not-in {value}: {out}");
        assert!(want.iter().all(|c| !got.contains(&c.to_string())), "{out}");
    }
    // (a stored value set reads it the same way)
    let stored = json!({"name":"tx-resource","resource":{"resourceType":"ValueSet",
        "url":"http://example.org/vs/of-mammals","status":"active","compose":{"include":[
            {"system":CS,"filter":[filter("origin","in","http://example.org/vs/mammals")]}]}}});
    let out = run(
        "expand",
        vec![
            json!({"name":"url","valueUri":"http://example.org/vs/of-mammals"}),
            stored,
            mammals.clone(),
        ],
    );
    assert_eq!(codes(&out), ["dog", "cat"], "{out}");
    // (a list of codes stays a list of codes, as FHIRsmith and R4 read it)
    let out = run(
        "expand",
        vec![inline(filter("origin", "in", "mammal,bird"))],
    );
    assert_eq!(codes(&out), ["dog", "cat", "robin", "crow"], "{out}");
    // (`concept in` a url is a list of codes still: this server reads only a property other
    // than the code as a value in a value set; `concept^url` in VCL is a value set import)
    let out = run(
        "expand",
        vec![
            inline(filter("concept", "in", "http://example.org/vs/mammals")),
            mammals,
        ],
    );
    assert_eq!(out["expansion"]["total"], 0, "{out}");
    // (in a VCL expression's compose)
    let of = run(
        "expand",
        vec![
            json!({"name":"url","valueUri":vcl::implicit_url("(http://example.org/cs/vcl)mammal.origin")}),
        ],
    );
    assert_eq!(codes(&of), ["animal"], "{of}");
}

/// An include selected by an `of` or set-valued `in` filter alone is a filter selection, as
/// an include with one ordinary filter is, for the shape of the expansion (FHIRsmith nests
/// unless an include has two or more filters or a duplicate code is encountered across includes,
/// tx/workers/expand.js `canBeHierarchy`).
#[test]
fn an_of_include_nests_as_a_filter_include_does() {
    let contains = |expr: &str| {
        run(
            "expand",
            vec![json!({"name":"url","valueUri":vcl::implicit_url(expr)})],
        )["expansion"]["contains"]
            .clone()
    };
    let pairs = [
        (
            "(http://example.org/cs/vcl)(mammal.origin;dog.origin)",
            "(http://example.org/cs/vcl)(concept=animal;concept=mammal)",
            true,
        ),
        (
            "(http://example.org/cs/vcl)(concept<<animal;dog.origin)",
            "(http://example.org/cs/vcl)(concept<<animal;concept=mammal)",
            false,
        ),
    ];
    for (of, filtered, nested) in pairs {
        let (a, b) = (contains(of), contains(filtered));
        assert_eq!(b[0]["contains"].is_array(), nested, "{filtered}: {b}");
        assert_eq!(a, b, "{of}");
    }
}

/// A property `in` a value set matches a code-typed value, a parent or a child only by a
/// member of the code system itself: a code of another system with the same text is not it.
#[test]
fn property_in_a_value_set_matches_codes_of_the_same_system() {
    let other = [
        json!({"name":"tx-resource","resource":{"resourceType":"CodeSystem",
            "url":"http://example.org/cs/other","version":"1","status":"active",
            "content":"complete","concept":[{"code":"mammal"},{"code":"bird"}]}}),
        json!({"name":"tx-resource","resource":{"resourceType":"ValueSet",
            "url":"http://example.org/vs/other","status":"active","compose":{"include":[
                {"system":"http://example.org/cs/other"}]}}}),
    ];
    for expr in [
        "(http://example.org/cs/vcl)origin^http://example.org/vs/other",
        "(http://example.org/cs/vcl)parent^http://example.org/vs/other",
    ] {
        let out = run(
            "expand",
            [
                vec![json!({"name":"url","valueUri":vcl::implicit_url(expr)})],
                other.to_vec(),
            ]
            .concat(),
        );
        assert_eq!(out["expansion"]["total"], 0, "{expr}: {out}");
    }
    // (the same codes of this system are matched)
    let out = run(
        "expand",
        vec![json!({"name":"url","valueUri":vcl::implicit_url(
            "(http://example.org/cs/vcl)origin^{mammal,bird}"
        )})],
    );
    assert_eq!(codes(&out), ["dog", "cat", "robin", "crow"], "{out}");
}

/// The ValueSet `/VCL` gives (`vcl::compile`, url `cid:{n}`) expands and validates inline,
/// and by its `cid:` url when supplied as a tx-resource, as its VCL url does, for every
/// expression: `of` from its `_op` extension, a property `in` a value set or filter list
/// from the url in the filter's value.
#[test]
fn the_compiled_value_set_of_an_expression_answers_as_its_url() {
    let expansion = |out: Value| {
        let mut e = out["expansion"].clone();
        if let Some(e) = e.as_object_mut() {
            e.remove("parameter");
        }
        (e, out["error"].clone())
    };
    let valid = |out: &Value| {
        out["parameter"]
            .as_array()
            .and_then(|ps| ps.iter().find(|p| p["name"] == "result"))
            .map(|p| p["valueBoolean"].clone())
            .unwrap_or_else(|| out["error"].clone())
    };
    for expr in EXPRESSIONS.iter().copied().chain([
        "(http://example.org/cs/vcl)(mammal.origin;dog.origin)",
        "(http://example.org/cs/vcl)(concept<<animal;dog.origin)",
    ]) {
        let compiled = vcl::compile(expr).unwrap().to_json();
        let cid = compiled["url"].as_str().unwrap().to_owned();
        let url = vcl::implicit_url(expr);
        let by_url = run("expand", vec![json!({"name":"url","valueUri":url})]);
        let inline = run(
            "expand",
            vec![json!({"name":"valueSet","resource":compiled})],
        );
        let by_cid = run(
            "expand",
            vec![
                json!({"name":"url","valueUri":cid}),
                json!({"name":"tx-resource","resource":compiled}),
            ],
        );
        assert_eq!(expansion(inline), expansion(by_url.clone()), "{expr}");
        assert_eq!(
            expansion(by_cid),
            expansion(by_url.clone()),
            "{expr} by {cid}"
        );
        // (every code of the system, in or out of the value set)
        for code in [
            "animal", "mammal", "dog", "cat", "bird", "robin", "crow", "plant", "fern",
        ] {
            let validate = |vs: Value| {
                run(
                    "validate-code",
                    vec![
                        vs,
                        json!({"name":"system","valueUri":CS}),
                        json!({"name":"code","valueCode":code}),
                    ],
                )
            };
            let a = validate(json!({"name":"url","valueUri":url}));
            let b = validate(json!({"name":"valueSet","resource":compiled}));
            assert_eq!(valid(&b), valid(&a), "{expr} {code}: {b} / {a}");
        }
    }
}

/// An `of` filter, like any filter, needs the include's system: an include with only value
/// sets carries no filter of any kind, so the value-set-only exclude paths never see one.
#[test]
fn an_of_filter_without_a_system_is_refused() {
    let of = json!({"property":"origin","op":"=","value":"mammal",
        "_op":{"extension":[{"url":vcl::OF_EXTENSION,"valueString":"of"}]}});
    for compose in [
        json!({"include":[{"valueSet":["http://example.org/vs/birds"],"filter":[of.clone()]}]}),
        json!({"include":[{"system":CS}],
            "exclude":[{"valueSet":["http://example.org/vs/birds"],"filter":[of.clone()]}]}),
    ] {
        let out = run(
            "expand",
            vec![
                json!({"name":"valueSet","resource":{"resourceType":"ValueSet",
                "status":"active","compose":compose}}),
            ],
        );
        assert_eq!(out["error"], 400, "{out}");
        assert!(
            out["message"]
                .as_str()
                .unwrap()
                .ends_with("filter requires a system"),
            "{out}"
        );
    }
}

/// A filter a validation refuses is named by its position in the compose as written, whatever
/// kind the filters before it are.
#[test]
fn a_refused_filter_is_named_by_its_position_in_the_compose() {
    let of = |property: &str, value: &str| {
        json!({"property":property,"op":"=","value":value,
            "_op":{"extension":[{"url":vcl::OF_EXTENSION,"valueString":"of"}]}})
    };
    let unknown = json!({"property":"nonexistent","op":"=","value":"x"});
    let known = json!({"property":"colour","op":"=","value":"brown"});
    for (filters, want) in [
        (vec![of("origin", "dog"), unknown.clone()], "filter[1]"),
        (
            vec![of("origin", "dog"), known.clone(), unknown],
            "filter[2]",
        ),
        (vec![known, of("nonexistent", "dog")], "filter[1]"),
    ] {
        let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
        let mut parameter = vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[{"system":CS,"filter":filters}]}}}),
            json!({"name":"system","valueUri":CS}),
            json!({"name":"code","valueCode":"dog"}),
        ];
        parameter.extend(resources());
        let p = json!({"resourceType":"Parameters","parameter":parameter});
        let e = execute(&catalog.view(vec![], &p), "ValueSet", "validate-code", &p)
            .expect_err("a filter is not understood");
        let outcome = e.outcome().to_string();
        assert!(
            outcome.contains(&format!("ValueSet.compose.include[0].{want}")),
            "{want}: {outcome}"
        );
    }
}

/// A property `in` / `not-in` a value set url that names no value set fails as the same
/// filter in a VCL expression does.
#[test]
fn a_property_in_an_unknown_value_set_fails_as_in_a_vcl_expression() {
    for op in ["in", "not-in"] {
        let missing = "http://example.org/vs/missing";
        let expr = format!(
            "(http://example.org/cs/vcl)origin{}{missing}",
            if op == "in" { "^" } else { "~^" }
        );
        let by_url = run(
            "expand",
            vec![json!({"name":"url","valueUri":vcl::implicit_url(&expr)})],
        );
        let inline = run(
            "expand",
            vec![
                json!({"name":"valueSet","resource":{"resourceType":"ValueSet",
                "status":"active","compose":{"include":[{"system":CS,"filter":[
                    {"property":"origin","op":op,"value":missing}]}]}}}),
            ],
        );
        assert_eq!(by_url["error"], 422, "{by_url}");
        assert_eq!(inline["error"], by_url["error"], "{inline}");
        assert_eq!(inline["message"], by_url["message"], "{inline}");
    }
}

/// On native editions, the `/VCL` ValueSet (`cid:`) of each `of` and property-in-value-set
/// expression expands inline as its VCL url does.
#[test]
#[ignore = "requires pinned SNOMED CT, LOINC and RxNorm edition fixtures"]
fn the_compiled_value_set_answers_as_its_url_on_editions() {
    for (file, exprs) in [
        (
            "sct-intl-20260701-lo.db",
            &[
                "(http://snomed.info/sct)22298006.363698007",
                "(http://snomed.info/sct){{concept<<22298006}.363698007}.116680003",
                "(http://snomed.info/sct)363698007^{concept<<80891009}",
                "(http://snomed.info/sct)363698007~^{concept<<80891009}",
                "(http://snomed.info/sct)363698007^http://snomed.info/sct?fhir_vs=isa/80891009",
                "(http://snomed.info/sct)(22298006.363698007;363698007^{concept<<80891009})",
            ][..],
        ),
        (
            "loinc-2.83-ko.db",
            &[
                "(http://loinc.org)2345-7.COMPONENT",
                "(http://loinc.org){2345-7.parent}.child",
                "(http://loinc.org)COMPONENT^{concept=LP14635-4}",
                "(http://loinc.org)COMPONENT~^{concept=LP14635-4}",
            ][..],
        ),
        (
            "rxnorm-03022026-disp.db",
            &[
                "(http://www.nlm.nih.gov/research/umls/rxnorm)142113.consists_of",
                "(http://www.nlm.nih.gov/research/umls/rxnorm)consists_of^{has_ingredient=\"CUI:44\"}",
                "(http://www.nlm.nih.gov/research/umls/rxnorm)has_ingredient~^{concept=44}",
            ][..],
        ),
    ] {
        let catalog = fixture_catalog(file);
        for expr in exprs {
            let strip = |mut out: Value| {
                if let Some(e) = out.get_mut("expansion").and_then(Value::as_object_mut) {
                    e.remove("parameter");
                }
                (out["expansion"].clone(), out["error"].clone())
            };
            let by_url = run_on(
                &catalog,
                "expand",
                vec![
                    json!({"name":"url","valueUri":vcl::implicit_url(expr)}),
                    json!({"name":"count","valueInteger":20}),
                ],
            );
            let compiled = vcl::compile(expr).unwrap().to_json();
            let inline = run_on(
                &catalog,
                "expand",
                vec![
                    json!({"name":"valueSet","resource":compiled}),
                    json!({"name":"count","valueInteger":20}),
                ],
            );
            assert!(by_url["error"].is_null(), "{expr}: {by_url}");
            assert_eq!(strip(inline), strip(by_url), "{expr}");
        }
    }
}
