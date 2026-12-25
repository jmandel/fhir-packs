//! The VCL compiler: the official shared HL7 `fhir-test-cases/vcl/vcl-tests.json` suite
//! (also run by `org.hl7.fhir.core`'s `VCLParser` and FHIRsmith's `vcl/vcl-parser.js`),
//! nesting/depth limits, `cid:` hashing, and a 50,000-expression deterministic fuzz property.
use super::*;
use serde_json::Value as Json;

const S: &str = "http://example.org/fhir/CodeSystem/vcl";

fn vs(text: &str) -> Json {
    parse_with_system(text, S)
        .unwrap_or_else(|e| panic!("{text}: {e}"))
        .to_json()
}

fn compose(text: &str) -> Json {
    vs(text)["compose"].clone()
}

fn fails(text: &str) -> VclError {
    parse(text).expect_err(text)
}

fn fails_with_system(text: &str) -> VclError {
    parse_with_system(text, S).expect_err(text)
}

/// Every implicit VCL URL in a compose (from `valueSet` or `filter[].value`).
fn implicit_urls_in(compose: &Json) -> Vec<String> {
    let mut out = Vec::new();
    for key in ["include", "exclude"] {
        if let Some(arr) = compose[key].as_array() {
            for cs in arr {
                if let Some(vs_list) = cs["valueSet"].as_array() {
                    for u in vs_list.iter().filter_map(Json::as_str) {
                        if implicit_expression_strict(u).is_some() {
                            out.push(u.to_owned());
                        }
                    }
                }
                if let Some(filters) = cs["filter"].as_array() {
                    for f in filters {
                        if let Some(val) = f["value"].as_str()
                            && implicit_expression_strict(val).is_some()
                        {
                            out.push(val.to_owned());
                        }
                    }
                }
            }
        }
    }
    out
}

/// Runs the complete shared HL7 `fhir-test-cases/vcl/vcl-tests.json` suite:
/// 107 expression cases + 10 implicit-URL decoding cases.
#[test]
fn shared_fhir_test_cases_vcl_suite() {
    let suite: Json = serde_json::from_str(include_str!("../../tests/data/vcl-tests.json"))
        .expect("valid vcl-tests.json");
    let cases = suite["cases"].as_array().expect("cases array");
    assert!(
        cases.len() >= 100,
        "expected >= 100 cases, got {}",
        cases.len()
    );
    for c in cases {
        let name = c["name"].as_str().unwrap();
        let vcl = c["vcl"].as_str().unwrap();
        let sys = c["system"].as_str().unwrap_or("");
        if c["error"].as_bool() == Some(true) {
            let res = parse_with_system(vcl, sys);
            assert!(
                res.is_err(),
                "case '{name}' ({vcl:?}, sys={sys:?}) expected error, got {:?}",
                res.unwrap().to_json()
            );
            continue;
        }
        let got = parse_with_system(vcl, sys)
            .unwrap_or_else(|e| panic!("case '{name}' ({vcl:?}, sys={sys:?}) failed: {e}"))
            .to_json();
        assert_eq!(
            got["compose"], c["compose"],
            "case '{name}' ({vcl:?}, sys={sys:?})"
        );
        // Every implicit value set URL emitted in compose must decode and parse without error.
        for url in implicit_urls_in(&got["compose"]) {
            let expr = implicit_expression_strict(&url)
                .unwrap_or_else(|| panic!("case '{name}': not an implicit url: {url}"))
                .unwrap_or_else(|e| panic!("case '{name}': bad percent-encoding in {url}: {e}"));
            parse(&expr).unwrap_or_else(|e| {
                panic!("case '{name}': implicit url {url} ({expr:?}) failed to parse: {e}")
            });
        }
    }

    let urls = suite["implicitUrls"]
        .as_array()
        .expect("implicitUrls array");
    assert_eq!(urls.len(), 10);
    for c in urls {
        let name = c["name"].as_str().unwrap();
        let url = c["url"].as_str().unwrap();
        let got = implicit_expression_strict(url)
            .unwrap_or_else(|| panic!("implicitUrls case '{name}': not recognized: {url}"));
        if c["error"].as_bool() == Some(true) {
            assert!(
                got.is_err(),
                "implicitUrls case '{name}' ({url:?}) expected error, got {got:?}"
            );
        } else {
            let want = c["vcl"].as_str().unwrap();
            assert_eq!(
                got.unwrap_or_else(|e| panic!("implicitUrls case '{name}': {e}")),
                want,
                "implicitUrls case '{name}'"
            );
        }
    }
}

#[test]
fn compile_sets_a_cid_url() {
    let v = compile("(http://x|1)a=b").unwrap();
    assert_eq!(
        v.to_json_string(),
        format!(
            r#"{{"resourceType":"ValueSet","status":"draft","compose":{{"include":[{{"system":"http://x","version":"1","filter":[{{"property":"a","op":"=","value":"b"}}]}}]}},"url":"cid:{}"}}"#,
            &v.url.as_deref().unwrap()[4..]
        )
    );
    assert_eq!(content_hash(""), 0);
    assert_eq!(content_hash("a"), 97);
    assert_eq!(content_hash("polygenelubricants"), 2_147_483_648);
}

#[test]
fn implicit_urls_and_strict_decoding() {
    let url = implicit_url("(http://loinc.org)(parent^{LP46821-2,LP259418-4})");
    assert_eq!(
        url,
        "http://fhir.org/VCL?v1=%28http%3A%2F%2Floinc.org%29%28parent%5E%7BLP46821-2%2CLP259418-4%7D%29"
    );
    assert_eq!(
        implicit_expression(&url).unwrap(),
        "(http://loinc.org)(parent^{LP46821-2,LP259418-4})"
    );
    // '+' stays '+', not a space
    assert_eq!(
        implicit_expression("http://fhir.org/VCL?v1=a+b%2Cc").unwrap(),
        "a+b,c"
    );
    assert_eq!(
        implicit_expression("http://fhir.org/VCL/(http://x)a%3Bb+c").unwrap(),
        "(http://x)a;b+c"
    );
    assert_eq!(implicit_expression("http://fhir.org/VCL"), None);
    assert_eq!(implicit_expression("http://fhir.org/VCLx?v1=a"), None);
    assert!(
        implicit_expression_strict("http://fhir.org/VCL?v1=a%")
            .unwrap()
            .is_err()
    );
    assert!(
        implicit_expression_strict("http://fhir.org/VCL?v1=%C3")
            .unwrap()
            .is_err()
    );
}

#[test]
fn systemless_and_empty_quoted_and_braces_in_uri() {
    assert!(fails("A").message.contains("no code system"));
    assert!(
        fails("ancestor=LP185676-6")
            .message
            .contains("no code system")
    );
    assert!(fails("*").message.contains("no code system"));
    assert_eq!(compose("A")["include"][0]["system"], S);
    assert!(
        fails_with_system(r#""""#)
            .message
            .contains("can't be empty")
    );
    assert!(
        fails_with_system(r#"p="""#)
            .message
            .contains("can't be empty")
    );
    assert!(
        fails_with_system(r#"""=x"#)
            .message
            .contains("can't be empty")
    );
    assert!(
        fails_with_system("(http://x)a\nb")
            .message
            .contains("Newlines")
    );
    // `{` and `}` terminate URIs so filter lists containing a URI close cleanly
    let c = compose("(http://s)(p^{q^http://a/vs})");
    assert_eq!(c["include"][0]["filter"][0]["property"], "p");
    // `of` with a URI source renders with a space before `.`
    let rendered = canonical("(http://t)(http://a/vs .p)").unwrap();
    assert_eq!(rendered, "(http://t)http://a/vs .p");
}

// ---- FHIRsmith's limits (tests/tx/parser-depth-limits.test.js)

fn nested(n: usize) -> String {
    format!("(http://x){}a{}", "(".repeat(n), ")".repeat(n))
}

#[test]
fn nesting_limit() {
    parse(&nested(MAX_DEPTH)).unwrap();
    let e = fails(&nested(MAX_DEPTH + 1));
    assert_eq!(
        e.to_string(),
        "The expression nests more than 100 levels deep at position 110"
    );
    assert!(fails(&nested(50_000)).message.contains("nests more than"));
    for text in [
        "(http://x){a",
        "(http://x){",
        "(http://x){a{b}",
        "(http://x)x.{a=b",
    ] {
        let start = std::time::Instant::now();
        fails(text);
        assert!(start.elapsed().as_millis() < 500);
    }
    // curly filter lists count toward depth too
    let deep = format!("(http://x)p^{}q=1{}", "{p^".repeat(150), "}".repeat(150));
    assert!(fails(&deep).message.contains("nests more than 100"));
}

/// Port of `large expressions take linear time` from FHIRsmith `tests/tx/parser-depth-limits.test.js`
/// (`e92d64c0`): 49-level and 99-level nested unions/intersections, with and without a default system.
#[test]
fn large_nested_expressions_take_linear_time() {
    let big: String = (0..1000)
        .map(|i| format!("p=c{i}"))
        .collect::<Vec<_>>()
        .join(";");
    let big_scoped = format!("(http://b)({big})");

    // 49-level nested unions and intersections of filters, with a default system
    let mut s = big.clone();
    for i in 0..49 {
        s = format!("(({s}),q{i}=x);({big})");
    }
    let start = std::time::Instant::now();
    let vs_default = parse_with_system(&s, S).expect("49-level nested with default system");
    assert!(!vs_default.compose.include.is_empty());
    assert!(
        start.elapsed().as_secs() < 5,
        "49-level nested with default system took {:?}",
        start.elapsed()
    );

    // 99-level nested intersections in different systems, with a default system
    let mut s = "a".to_owned();
    for i in 0..99 {
        s = format!("(http://s{i})a{i},({s}),({big})");
    }
    let start = std::time::Instant::now();
    let vs_diff = parse_with_system(&s, S).expect("99-level nested with default system");
    assert!(!vs_diff.compose.include.is_empty());
    assert!(
        start.elapsed().as_secs() < 5,
        "99-level nested with default system took {:?}",
        start.elapsed()
    );

    // 49-level nested unions and intersections of filters, with no default system
    let mut s = big_scoped.clone();
    for i in 0..49 {
        s = format!("(({s}),(http://q)q{i}=x);({big_scoped})");
    }
    let start = std::time::Instant::now();
    let vs_no_default = parse(&s).expect("49-level nested with no default system");
    assert!(!vs_no_default.compose.include.is_empty());
    assert!(
        start.elapsed().as_secs() < 5,
        "49-level nested with no default system took {:?}",
        start.elapsed()
    );

    // 99-level nested intersections in different systems, with no default system
    let mut s = "(http://x)a".to_owned();
    for i in 0..99 {
        s = format!("(http://s{i})a{i},({s}),({big_scoped})");
    }
    let start = std::time::Instant::now();
    let vs_diff_no_default = parse(&s).expect("99-level nested with no default system");
    assert!(!vs_diff_no_default.compose.include.is_empty());
    assert!(
        start.elapsed().as_secs() < 5,
        "99-level nested with no default system took {:?}",
        start.elapsed()
    );

    // Missing system deep inside a nested expression is still rejected quickly
    let mut missing = "(http://x)a;b".to_owned();
    for i in 0..49 {
        missing = format!("(({missing}),(http://q)q{i}=x);(http://b)p=c0");
    }
    let err = fails(&missing);
    assert!(err.message.contains("has no code system"));
}

// ---- properties

#[test]
fn never_panics_is_deterministic_holds_the_limits_and_writes_back() {
    let alphabet: Vec<&str> = vec![
        "(",
        ")",
        "{",
        "}",
        ",",
        ";",
        " - ",
        ".",
        "*",
        "=",
        "<<",
        "<",
        "~<<",
        "/",
        "^",
        "~^",
        ">>",
        "<!",
        "!!<",
        "?",
        "\"",
        "\\",
        "|",
        ":",
        "http://x",
        "(http://x|1)",
        "a",
        "1",
        "\"q r\"",
        " ",
        "\t",
        "é",
        "😀",
        "~",
        "!",
        ">",
        "x.y",
        "{a=b}",
        "urn:a:b",
        "concept",
        "^http://v",
    ];
    let mut seed: u64 = 0x1530_0153;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut written = 0;
    for _ in 0..50_000 {
        let n = (next() % 30) as usize;
        let text: String = (0..n)
            .map(|_| alphabet[(next() % alphabet.len() as u64) as usize])
            .collect();
        let a = std::panic::catch_unwind(|| compile_with_system(&text, S))
            .unwrap_or_else(|_| panic!("panicked on {text:?}"));
        assert_eq!(a, compile_with_system(&text, S), "{text:?}");
        match &a {
            Err(e) => {
                if let Some(p) = e.position {
                    assert!(p <= text.encode_utf16().count(), "{text:?} {e}");
                }
            }
            Ok(vs) => {
                written += 1;
                let canon = canonical(&text).unwrap();
                let again = compile_with_system(&canon, S)
                    .unwrap_or_else(|e| panic!("canonical failed: {text:?} -> {canon:?}: {e}"));
                assert_eq!(again.compose, vs.compose, "{text:?} -> {canon:?}");
            }
        }
    }
    assert!(written > 300, "too few valid expressions: {written}");
}
