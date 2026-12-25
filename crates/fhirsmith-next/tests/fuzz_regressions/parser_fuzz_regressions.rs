//! Deterministic regression tests for bugs uncovered by coverage-guided fuzzing
//! across all 7 untrusted-input parser surfaces, plus a fast seeded smoke sweep.

use fhirsmith_next::fuzz_hooks;
use fhirsmith_next::json_deep;
use fhirsmith_next::json_parse::{self, ParseOpts};
use fhirsmith_next::release::Release;
use fhirsmith_next::vcl;
use fhirsmith_next::xml;
use serde_json::{Map, Value};
use std::time::Instant;

#[test]
fn ecl_bracket_attribute_unterminated_filter_string_no_panic() {
    // Exact 107-byte input discovered by libFuzzer (Task 253) that panicked in
    // `crates/ecl-compile/src/parse.rs` (`bracket_is_attribute_name` -> `starts`).
    let libfuzzer_crash: &[u8] = &[
        0x2a, 0x3a, 0x28, 0x28, 0x28, 0x28, 0x0a, 0x3d, 0x54, 0x60, 0x54, 0x54, 0x3d, 0x54, 0x60,
        0x54, 0x54, 0x33, 0x00, 0x54, 0x7c, 0x3a, 0x28, 0x24, 0x28, 0x28, 0x0a, 0x60, 0x00, 0x23,
        0x29, 0x78, 0x29, 0x7c, 0x29, 0x4e, 0x23, 0x29, 0x7b, 0x7b, 0x01, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x03, 0x29, 0x29, 0x7c, 0x33, 0x00, 0x54, 0x7c, 0x3a, 0x00, 0x23, 0x29, 0x78,
        0x29, 0x7c, 0x29, 0x4e, 0x23, 0x29, 0x7b, 0x7b, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x03, 0x3c, 0x20, 0x34, 0x36, 0x38, 0x34, 0x29, 0x29, 0x7c, 0x30, 0x30, 0x33, 0x20, 0x7b,
        0x7b, 0x20, 0x43, 0x20, 0x6d, 0x6f, 0x64, 0x3c, 0x21, 0x22, 0x5d, 0x23, 0x00, 0x7c, 0x00,
        0x00, 0x61,
    ];
    let crash_str = std::str::from_utf8(libfuzzer_crash).expect("valid UTF-8");
    assert!(ecl_compile::parse(crash_str).is_err());
    assert!(ecl_compile::compile(crash_str).is_err());

    // Minimal reproducers covering EOF and trailing escape inside `{{ ...` and `( ...`.
    for input in [
        r#"*:(1){{"a"#,
        r#"*:(1){{"\"#,
        "*:(1){{\"\\\u{00e9}",
        r#"*:(1){{"a\"#,
        r#"*:(1 "{{a"#,
        r#"*:(1 "\"#,
        "*:(1 \"\\\u{00e9}",
        r#"*:(1){{"x"}}="#,
    ] {
        assert!(
            ecl_compile::parse(input).is_err(),
            "expected syntax error for {input:?}"
        );
        assert!(
            ecl_compile::compile(input).is_err(),
            "expected compile error for {input:?}"
        );
    }
}

#[test]
fn json_text_compact_with_id_deep_nesting_no_stack_overflow() {
    // Deep unclosed & closed nesting previously caused stack overflow in `json_text::Writer`.
    let deep_unclosed = format!("{{\"a\":{}", "[".repeat(16_300));
    assert_eq!(fuzz_hooks::json_compact_with_id(&deep_unclosed, "x"), None);

    let deep_closed = format!("{{\"a\":{}{}}}", "[".repeat(8_000), "]".repeat(8_000));
    assert_eq!(fuzz_hooks::json_compact_with_id(&deep_closed, "x"), None);

    let deep_objects = format!("{}1{}", "{\"a\":".repeat(600), "}".repeat(600));
    assert_eq!(fuzz_hooks::json_compact_with_id(&deep_objects, "x"), None);

    // Within MAX_DEPTH still compacts normally.
    let shallow = format!(
        "{{\"a\":{}{}}}",
        "[".repeat(json_deep::MAX_DEPTH - 2),
        "]".repeat(json_deep::MAX_DEPTH - 2)
    );
    let compacted = fuzz_hooks::json_compact_with_id(&shallow, "ok");
    assert!(compacted.is_some());
}

#[test]
fn bcp47_many_distinct_variants_and_mime_params_stay_linear() {
    // Previously O(N^2) string re-joining + linear duplicate scan took >10s on 2,500 variants.
    let variants = (0..2_500)
        .map(|i| format!("v{i:04}"))
        .collect::<Vec<_>>()
        .join("-");
    let tag = format!("en-{variants}");

    let t0 = Instant::now();
    fuzz_hooks::exercise_procedural(&tag);
    assert!(
        t0.elapsed().as_millis() < 2_000,
        "BCP-47 parser regressed to super-linear time: {:?}",
        t0.elapsed()
    );

    // MIME subsumption with many distinct parameters (previously O(N^2) `deciding.contains`).
    let params_a = (0..900)
        .map(|i| format!("p{i}=a{i}"))
        .collect::<Vec<_>>()
        .join(";");
    let params_b = (0..900)
        .map(|i| format!("p{i}=b{i}"))
        .collect::<Vec<_>>()
        .join(";");
    let pair = format!("text/plain;{params_a}\0text/plain;{params_b}");

    let t1 = Instant::now();
    fuzz_hooks::exercise_procedural(&pair);
    assert!(
        t1.elapsed().as_millis() < 2_000,
        "MIME subsumption regressed to super-linear time: {:?}",
        t1.elapsed()
    );
}

#[test]
fn xml_serializer_many_unknown_and_choice_keys_stays_linear() {
    let mut obj = Map::new();
    obj.insert("resourceType".into(), Value::String("Parameters".into()));
    for i in 0..800 {
        obj.insert(format!("extraKey{i}"), Value::String("v".into()));
    }
    let mut param = Map::new();
    param.insert("name".into(), Value::String("x".into()));
    for i in 0..400 {
        param.insert(format!("valueCustom{i}"), Value::String("v".into()));
    }
    obj.insert("parameter".into(), Value::Array(vec![Value::Object(param)]));
    let val = Value::Object(obj);

    let t0 = Instant::now();
    let xml_out = xml::to_xml(&val, Release::R4).expect("serialize");
    let _ = xml::from_xml(&xml_out, Release::R4);
    assert!(
        t0.elapsed().as_millis() < 2_000,
        "XML serializer regressed to super-linear time: {:?}",
        t0.elapsed()
    );
}

#[test]
fn regex_required_literals_many_distinct_runs_stays_linear() {
    let pattern = (0..2_000)
        .map(|i| format!("a{i:04}"))
        .collect::<Vec<_>>()
        .join(".");
    let t0 = Instant::now();
    fuzz_hooks::ecl_helpers(&pattern);
    assert!(
        t0.elapsed().as_millis() < 2_000,
        "regex_literals regressed to super-linear time: {:?}",
        t0.elapsed()
    );
}

#[test]
fn ucum_and_scg_utf8_and_overflow_edge_cases_never_panic() {
    for input in [
        "m-2147483648",
        "m-9223372036854775808",
        "m99999999999999999999999999999999",
        "m{\u{00e9}}",
        "\u{00e9}/m",
        "[\u{00e9}]",
        "m{a\0b}",
        &"(".repeat(256),
        &"/".repeat(2_048),
    ] {
        fuzz_hooks::exercise_procedural(input);
    }

    for input in [
        "123:456=\"\\\u{00e9}",
        "123456/other\u{00e9}&456",
        &format!("123:456=({})", "1:2=(".repeat(120)),
        &format!("123|{}|", "\u{00e9}".repeat(1_500)),
        &format!("123:456=#{}", "9".repeat(2_000)),
    ] {
        fuzz_hooks::exercise_scg_and_icd11(input);
    }
}

#[test]
fn all_seven_parser_surfaces_deterministic_fuzz_smoke() {
    // Fast deterministic xorshift64 mutator over seeded inputs for all 7 parser surfaces.
    let mut state: u64 = 0x5eed_cafe_2530_1234;
    let mut next_u64 = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };

    let seeds: &[&[u8]] = &[
        br#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="a"/><valueCode value="1"/></parameter></Parameters>"#,
        br#"<ValueSet xmlns="http://hl7.org/fhir"><text><status value="generated"/><div xmlns="http://www.w3.org/1999/xhtml"><p>hi</p></div></text><status value="active"/></ValueSet>"#,
        br#"{"resourceType":"Parameters","parameter":[{"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"http://x","content":"complete"}}]}"#,
        br#"(http://snomed.info/sct)73211009,123456-789012"#,
        br#"<< 404684003 : [1..*] { 363698007 = << 39057004 } {{ C active = 1 }}"#,
        br#"=== 46866001 |Fracture| + 428881005 : { 363698007 = (12611008 : 1142135004 = #25.5) }"#,
        br#"NA00.2&XK8G/1363559646/other&194483911"#,
        br#"mg/dL; en-Latn-US-u-ca-gregory; text/plain; charset="utf-8""#,
        &[
            0x3b, 0x30, 0x00, 0x00, 0x01, 0x00, 0x00, 0x87, 0x13, 0x01, 0x00, 0x00, 0x00, 0x87,
            0x13,
        ],
        br#"{"order":"{\"expansion\":[\"id\"]}","grammar":"icd11"}"#,
    ];

    for iter in 0..240usize {
        let base = seeds[iter % seeds.len()];
        let mut buf = base.to_vec();
        let ops = (next_u64() % 5) + 1;
        for _ in 0..ops {
            let kind = next_u64() % 4;
            match kind {
                0 if !buf.is_empty() => {
                    let idx = (next_u64() as usize) % buf.len();
                    buf[idx] ^= 1u8 << (next_u64() % 8);
                }
                1 if !buf.is_empty() => {
                    let idx = (next_u64() as usize) % buf.len();
                    let special = b"<>\"'\\{}[]()|:=&,/;.?*#^~!\0\n\x7f\xc3\xa9";
                    buf[idx] = special[(next_u64() as usize) % special.len()];
                }
                2 if buf.len() > 1 => {
                    let idx = (next_u64() as usize) % buf.len();
                    buf.remove(idx);
                }
                _ => {
                    let idx = if buf.is_empty() {
                        0
                    } else {
                        (next_u64() as usize) % buf.len()
                    };
                    buf.insert(idx, (next_u64() & 0xff) as u8);
                }
            }
        }

        // 7. Binary / Roaring / format1 / reading decoders (arbitrary raw bytes)
        fuzz_hooks::exercise_binary_blobs(&buf);

        // 2. JSON parsers (arbitrary raw bytes)
        let deep = json_deep::too_deep(&buf);
        if let Some(at) = deep {
            let _ = json_deep::too_deep_message(&buf, at);
        }
        let _ = json_parse::parse_value_fast(&buf);
        let _ = json_parse::parse_value_with_digest(&buf);
        let _ = json_parse::parse_operation(
            &buf,
            ParseOpts {
                defer_tx: true,
                upload_bytes: 0,
                need_digest: true,
                check_known: None,
            },
        );

        let text = String::from_utf8_lossy(&buf);
        // 1. XML parser & serializer
        for release in [Release::R3, Release::R4, Release::R5] {
            if let Ok(v) = xml::from_xml(&text, release)
                && let Ok(rt) = xml::to_xml(&v, release)
            {
                let _ = xml::from_xml(&rt, release);
            }
        }
        // 2b. UTF-8 JSON parsers
        let _ = json_parse::parse(&text, &|_| true);
        let _ = fuzz_hooks::json_compact_with_id(&text, "smoke");
        // 3. VCL
        let _ = vcl::parse(&text);
        let _ = vcl::compile_with_system(&text, "http://snomed.info/sct");
        let _ = vcl::implicit_expression_strict(&text);
        // 4. ECL 2.2
        let _ = ecl_compile::parse(&text);
        let _ = ecl_compile::compile(&text);
        fuzz_hooks::ecl_helpers(&text);
        // 5. SNOMED SCG & ICD-11
        fuzz_hooks::exercise_scg_and_icd11(&text);
        // 6. Procedural (UCUM / BCP-47 / BCP-13 MIME / text_search)
        fuzz_hooks::exercise_procedural(&text);
    }
}
