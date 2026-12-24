use super::request::{CHECK_CODINGS_STEPS, check_codings};
use super::*;
use crate::Catalog;
use std::sync::Arc;

/// The validation's answer, read back.
fn validate(view: &View, kind: &str, p: &Value) -> Tx<Value> {
    super::validate(view, kind, p).map(Answer::into_value)
}

#[test]
fn unknown_snomed_code_message_names_the_edition() {
    // IKNL PZP replay request 39 names the Netherlands edition; FHIRsmith's message ends
    // "version '.../11000146104/version/20240930' (Netherlands Edition)".
    for (version, name) in [
        (
            "http://snomed.info/sct/11000146104/version/20240930",
            "Netherlands Edition",
        ),
        (
            "http://snomed.info/sct/554471000005108/version/20250930",
            "Danish Edition",
        ),
        (
            "http://snomed.info/xsct/31000003106/version/20250909",
            "Test Edition",
        ),
        ("http://snomed.info/sct/999/version/20250101", "unknown"),
        (
            "http://snomed.info/sct/900000000000207008",
            "International Edition",
        ),
    ] {
        assert_eq!(sct_edition_name(version), name);
    }
}

#[test]
fn unknown_code_message_names_the_version_and_the_snomed_edition() {
    // tx/workers/worker.js Unknown_Code_in_VersionSCT, as $lookup, $subsumes and
    // $validate-code word it
    assert_eq!(
        unknown_code_message("x", "http://loinc.org", ""),
        (
            "Unknown code 'x' in the CodeSystem 'http://loinc.org'".into(),
            "Unknown_Code_in"
        )
    );
    assert_eq!(
        unknown_code_message("x", "http://loinc.org", "2.83"),
        (
            "Unknown code 'x' in the CodeSystem 'http://loinc.org' version '2.83'".into(),
            "Unknown_Code_in_Version"
        )
    );
    assert_eq!(
        unknown_code_message(
            "1",
            crate::edition::SCT,
            "http://snomed.info/sct/731000124108/version/20250901"
        )
        .1,
        "Unknown_Code_in_Version_SCT"
    );
    assert!(
        unknown_code_message(
            "1",
            crate::edition::SCT,
            "http://snomed.info/sct/731000124108/version/20250901"
        )
        .0
        .ends_with("version/20250901' (US Edition)")
    );
}

/// `check_codings` as it was before it grouped the codings (task 155): each coding against
/// every other one by a scan, the findings found by a scan.
fn check_codings_reference(view: &View, codings: &[Value]) -> Tx<Vec<Value>> {
    let codings: Vec<&Value> = codings
        .iter()
        .filter(|c| field(c, "system").is_some() && field(c, "code").is_some())
        .collect();
    if codings.len() < 2 {
        return Ok(vec![]);
    }
    let describe = |c: &Value| {
        let system = field(c, "system").unwrap();
        let code = field(c, "code").unwrap();
        match field(c, "version") {
            Some(v) => format!("{system}|{v}#{code}"),
            None => format!("{system}#{code}"),
        }
    };
    // (message id, source, other, detail) -> maps
    type Key = (&'static str, String, String, String);
    let mut findings: Vec<(Key, Vec<String>)> = vec![];
    let mut add = |key: Key, map: &str| {
        let at = match findings.iter().position(|(k, _)| *k == key) {
            Some(i) => i,
            None => {
                findings.push((key, vec![]));
                findings.len() - 1
            }
        };
        if !findings[at].1.iter().any(|m| m == map) {
            findings[at].1.push(map.to_owned());
        }
    };
    for (i, source) in codings.iter().enumerate() {
        let mut targets: Vec<(String, Vec<&Value>)> = vec![];
        for (j, other) in codings.iter().enumerate() {
            if i == j {
                continue;
            }
            let system = field(other, "system").unwrap();
            let dest = match field(other, "version") {
                Some(v) => format!("{system}|{v}"),
                None => system.to_owned(),
            };
            match targets.iter_mut().find(|(d, _)| *d == dest) {
                Some((_, list)) => list.push(other),
                None => targets.push((dest, vec![other])),
            }
        }
        let src = describe(source);
        for (dest, candidates) in &targets {
            let mut target = super::translate::CodingTarget::new(dest.clone());
            for st in super::translate::statements(view, source, &mut target)? {
                let mut confirmed = vec![];
                let mut denied = vec![];
                let mut mapped: Vec<&str> = vec![];
                for (code, not_related) in &st.targets {
                    if !not_related && !mapped.contains(&code.as_str()) {
                        mapped.push(code);
                    }
                    for (k, c) in candidates.iter().enumerate() {
                        if field(c, "code") == Some(code.as_str()) {
                            if *not_related {
                                &mut denied
                            } else {
                                &mut confirmed
                            }
                            .push(k);
                        }
                    }
                }
                for (k, c) in candidates.iter().enumerate() {
                    if denied.contains(&k) && !confirmed.contains(&k) {
                        add(
                            (
                                "TRANSLATION_WARNING_DENIED",
                                src.clone(),
                                describe(c),
                                String::new(),
                            ),
                            &st.map,
                        );
                    }
                }
                if !confirmed.is_empty() {
                    continue;
                }
                if st.no_map {
                    let others = candidates
                        .iter()
                        .map(|c| describe(c))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let system = field(candidates[0], "system").unwrap().to_owned();
                    add(
                        ("TRANSLATION_WARNING_NOMAP", src.clone(), others, system),
                        &st.map,
                    );
                } else if !mapped.is_empty() {
                    mapped.sort_unstable();
                    let codes = mapped.join(", ");
                    for (k, c) in candidates.iter().enumerate() {
                        if !denied.contains(&k) {
                            add(
                                (
                                    "TRANSLATION_WARNING_OTHER",
                                    src.clone(),
                                    describe(c),
                                    codes.clone(),
                                ),
                                &st.map,
                            );
                        }
                    }
                }
            }
        }
    }
    Ok(findings
        .into_iter()
        .map(|((id, source, other, detail), mut maps)| {
            maps.sort();
            let one = maps.len() == 1;
            let (noun, maps) = (
                if one { "ConceptMap" } else { "ConceptMaps" },
                maps.join(", "),
            );
            let head = format!(
                "This CodeableConcept has the codes {source} and {other}, but the {noun} {maps}"
            );
            let msg = match id {
                "TRANSLATION_WARNING_NOMAP" => format!(
                    "{head} {} that {source} has no mapping to {detail}",
                    if one { "says" } else { "say" }
                ),
                "TRANSLATION_WARNING_DENIED" => format!(
                    "{head} {} that {source} is not related to {other}",
                    if one { "says" } else { "say" }
                ),
                _ => format!(
                    "{head} {} {source} to {detail}. Check that these codes belong together",
                    if one { "maps" } else { "map" }
                ),
            };
            let severity = if id == "TRANSLATION_WARNING_OTHER" {
                "information"
            } else {
                "warning"
            };
            issue(
                severity,
                "business-rule",
                "code-comment",
                id,
                &msg,
                Some("CodeableConcept"),
            )
        })
        .collect())
}

#[test]
fn codings_grouped_by_system_say_what_the_pairwise_scan_said() {
    let cs = |url: &str, codes: &[&str]| {
        json!({"resourceType":"CodeSystem","url":url,"version":"1","content":"complete",
            "concept":codes.iter().map(|c| json!({"code":c})).collect::<Vec<_>>()})
    };
    let maps = [
        json!({"resourceType":"ConceptMap","url":"urn:map","version":"1","group":[{
            "source":"urn:s","target":"urn:t","element":[
                {"code":"a","target":[{"code":"x","relationship":"equivalent"}]},
                {"code":"b","target":[{"code":"y","relationship":"not-related-to"},
                    {"code":"x","relationship":"equivalent"}]},
                {"code":"c","noMap":true}]}]}),
        json!({"resourceType":"ConceptMap","url":"urn:map2","version":"1","group":[{
            "source":"urn:s","target":"urn:t","element":[
                {"code":"a","target":[{"code":"y","relationship":"not-related-to"}]},
                {"code":"c","noMap":true}]},{
            "source":"urn:t","target":"urn:s","element":[
                {"code":"x","target":[{"code":"b","relationship":"equivalent"}]},
                {"code":"y","noMap":true}]}]}),
    ];
    let mut resources = vec![cs("urn:s", &["a", "b", "c"]), cs("urn:t", &["x", "y"])];
    resources.extend(maps);
    let catalog = Arc::new(Catalog::load(vec![], resources).unwrap());
    let coding = |system: &str, code: &str| json!({"system":system,"code":code});
    let mixes = [
        vec![coding("urn:s", "a"), coding("urn:t", "y")],
        vec![
            coding("urn:s", "a"),
            coding("urn:s", "b"),
            coding("urn:t", "y"),
            coding("urn:s", "c"),
            coding("urn:t", "x"),
            coding("urn:t", "y"),
            coding("urn:s", "a"),
        ],
        vec![
            coding("urn:t", "y"),
            coding("urn:s", "c"),
            json!({"system":"urn:t","version":"1","code":"x"}),
            coding("urn:s", "b"),
            coding("urn:u", "q"),
            coding("urn:t", "x"),
        ],
    ];
    let p = parameters(vec![]);
    let view = catalog.view(vec![], &p);
    for codings in mixes {
        let now = check_codings(&view, &codings).unwrap();
        assert!(!now.is_empty());
        assert_eq!(now, check_codings_reference(&view, &codings).unwrap());
    }
}

#[test]
fn checking_codings_together_takes_steps_in_proportion_to_what_it_says() {
    let cs = |url: &str, codes: Vec<String>| {
        json!({"resourceType":"CodeSystem","url":url,"version":"1","content":"complete",
            "concept":codes.into_iter().map(|c| json!({"code":c})).collect::<Vec<_>>()})
    };
    let n = 400;
    let codes = |p: &str| (0..n).map(|i| format!("{p}{i}")).collect::<Vec<_>>();
    // every s-code maps to t0 only: each s coding is told about every other t coding
    let map = json!({"resourceType":"ConceptMap","url":"urn:map","version":"1","group":[{
        "source":"urn:s","target":"urn:t","element":codes("s").iter().map(|c|
            json!({"code":c,"target":[{"code":"t0","relationship":"equivalent"}]})).collect::<Vec<_>>()}]});
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![cs("urn:s", codes("s")), cs("urn:t", codes("t")), map],
        )
        .unwrap(),
    );
    let p = parameters(vec![]);
    let view = catalog.view(vec![], &p);
    let run = |k: usize| {
        let codings: Vec<Value> = (0..k)
            .flat_map(|i| {
                [
                    json!({"system":"urn:s","code":format!("s{i}")}),
                    json!({"system":"urn:t","code":format!("t{}", i + 1)}),
                ]
            })
            .collect();
        CHECK_CODINGS_STEPS.with(|s| s.set(0));
        let findings = check_codings(&view, &codings).unwrap().len();
        (CHECK_CODINGS_STEPS.with(|s| s.get()), findings)
    };
    let (small, said_small) = run(100);
    let (large, said_large) = run(200);
    // the answer is quadratic: each of k s-codings against each of k t-codings
    assert_eq!((said_small, said_large), (100 * 100, 200 * 200));
    // and the work no more than a few steps for each thing said
    assert!(
        small <= 4 * said_small && large <= 4 * said_large,
        "{small} {large}"
    );
}

/// Official cases translate-cc-*: what the maps say about the codings together.
#[test]
fn codeable_concept_codings_are_checked_against_the_maps() {
    let cs = |url: &str, codes: &[&str]| {
        json!({"resourceType":"CodeSystem","url":url,"version":"1","content":"complete",
            "concept":codes.iter().map(|c| json!({"code":c})).collect::<Vec<_>>()})
    };
    let map = json!({"resourceType":"ConceptMap","url":"urn:map","version":"1","group":[{
        "source":"urn:s","target":"urn:t","element":[
            {"code":"a","target":[{"code":"x","relationship":"equivalent"}]},
            {"code":"b","target":[{"code":"y","relationship":"not-related-to"}]},
            {"code":"c","noMap":true}]}]});
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![cs("urn:s", &["a", "b", "c"]), cs("urn:t", &["x", "y"]), map],
        )
        .unwrap(),
    );
    let ask = |source: &str, target: &str| -> Vec<(String, String)> {
        let params = parameters(vec![part(
            "codeableConcept",
            "valueCodeableConcept",
            json!({"coding":[{"system":"urn:s","code":source},{"system":"urn:t","code":target}]}),
        )]);
        let v = validate(&catalog.view(vec![], &params), "CodeSystem", &params).unwrap();
        list(arg(&v, "issues").unwrap_or(&Value::Null), "issue")
            .iter()
            .filter(|i| i["code"] == "business-rule")
            .map(|i| {
                (
                    i["severity"].as_str().unwrap().to_owned(),
                    i["details"]["text"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    assert!(ask("a", "x").is_empty());
    assert_eq!(
        ask("a", "y"),
        [("information".into(), "This CodeableConcept has the codes urn:s#a and urn:t#y, but the ConceptMap urn:map|1 maps urn:s#a to x. Check that these codes belong together".into())]
    );
    assert_eq!(
        ask("b", "y"),
        [("warning".into(), "This CodeableConcept has the codes urn:s#b and urn:t#y, but the ConceptMap urn:map|1 says that urn:s#b is not related to urn:t#y".into())]
    );
    assert_eq!(
        ask("c", "x"),
        [("warning".into(), "This CodeableConcept has the codes urn:s#c and urn:t#x, but the ConceptMap urn:map|1 says that urn:s#c has no mapping to urn:t".into())]
    );
}

#[test]
fn unknown_code_system_preserves_publisher_prepare_error_shape() {
    // EU Health Data API Publisher request 21, with the non-semantic options omitted.
    let system = "http://profiles.ihe.net/fhir/ihe.securityTypes/CodeSystem/securityTypes";
    let params = parameters(vec![
        part(
            "coding",
            "valueCoding",
            json!({"system":system,"code":"IUA"}),
        ),
        part("diagnostics", "valueBoolean", true),
    ]);
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let actual = validate(&catalog.view(vec![], &params), "CodeSystem", &params).unwrap();
    let message = "A definition for CodeSystem 'http://profiles.ihe.net/fhir/ihe.securityTypes/CodeSystem/securityTypes' could not be found, so the code cannot be validated";
    assert_eq!(
        actual,
        json!({
            "resourceType":"Parameters",
            "parameter":[
                {"name":"issues","resource":{"resourceType":"OperationOutcome","issue":[{
                    "severity":"error","code":"not-found","details":{"text":message,"coding":[{
                        "system":"http://hl7.org/fhir/tools/CodeSystem/tx-issue-type","code":"not-found"
                    }]},"expression":["Coding.system"],"extension":[{
                        "url":"http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id",
                        "valueString":"UNKNOWN_CODESYSTEM"
                    }]
                }]}},
                {"name":"result","valueBoolean":false},
                {"name":"message","valueString":message},
                {"name":"system","valueUri":system},
                {"name":"code","valueCode":"IUA"},
                {"name":"x-caused-by-unknown-system","valueCanonical":system}
            ]
        })
    );
}

#[test]
fn code_system_validation_picks_first_known_coding_system() {
    // Upstream 4be18cdf / b35799fc (`resolveCodeSystemForCoded`): CodeSystem/$validate-code
    // with no `url`/`codeSystem` picks the first coding whose system is known, so coding
    // order doesn't matter and the unknown coding is reported as a warning.
    let concept = json!({"coding":[
        {"system":"http://cap.org/eCC","code":"40307.100004300"},
        {"system":"urn:test:present","code":"y"}
    ]});
    let params = parameters(vec![
        part("codeableConcept", "valueCodeableConcept", concept.clone()),
        part("diagnostics", "valueBoolean", true),
    ]);
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![json!({
                "resourceType":"CodeSystem","url":"urn:test:present","content":"complete",
                "concept":[{"code":"y"}]
            })],
        )
        .unwrap(),
    );
    let actual = validate(&catalog.view(vec![], &params), "CodeSystem", &params).unwrap();
    assert_eq!(arg(&actual, "result"), Some(&json!(true)));
    assert_eq!(arg(&actual, "system"), Some(&json!("urn:test:present")));
    assert_eq!(arg(&actual, "code"), Some(&json!("y")));
    assert!(arg(&actual, "x-caused-by-unknown-system").is_none());
    let issues = arg(&actual, "issues").unwrap()["issue"].as_array().unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0]["severity"], "warning");
    assert_eq!(issues[0]["code"], "not-found");
    assert_eq!(
        issues[0]["expression"],
        json!(["CodeableConcept.coding[0].system"])
    );
}

#[test]
fn a_missing_code_system_does_not_mask_another_valid_coding() {
    let params = parameters(vec![part(
        "codeableConcept",
        "valueCodeableConcept",
        json!({
            "coding":[{"system":"urn:test:present","code":"y"},{"system":"urn:test:missing","code":"x"}]
        }),
    )]);
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![json!({
                "resourceType":"CodeSystem","url":"urn:test:present","content":"complete",
                "concept":[{"code":"y"}]
            })],
        )
        .unwrap(),
    );
    let response = validate(&catalog.view(vec![], &params), "CodeSystem", &params).unwrap();
    assert_eq!(arg(&response, "result"), Some(&json!(true)));
    assert_eq!(arg(&response, "system"), Some(&json!("urn:test:present")));
    assert!(arg(&response, "x-caused-by-unknown-system").is_none());
}

#[test]
fn listed_include_of_an_unknown_system_leaves_membership_unknown() {
    // hl7.fhir.us.cancer-reporting Publisher request 60: the value set lists five
    // http://cap.org/eCC codes, the coding is a sixth, and FHIRsmith reports only
    // that the code system is unknown.
    let system = "http://cap.org/eCC";
    let params = parameters(vec![
        part(
            "coding",
            "valueCoding",
            json!({"system":system,"code":"42418.100004300"}),
        ),
        json!({"name":"valueSet","resource":{
            "resourceType":"ValueSet","url":"urn:test:cap-answers","version":"2.0.0","status":"active",
            "compose":{"include":[{"system":system,"concept":[{"code":"31357.100004300"}]}]}
        }}),
    ]);
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let response = validate(&catalog.view(vec![], &params), "ValueSet", &params).unwrap();
    let message = "A definition for CodeSystem 'http://cap.org/eCC' could not be found, so the code cannot be validated";
    assert_eq!(arg(&response, "result"), Some(&json!(false)));
    assert_eq!(arg(&response, "message"), Some(&json!(message)));
    assert_eq!(
        arg(&response, "x-caused-by-unknown-system"),
        Some(&json!(system))
    );
    assert!(arg(&response, "x-unknown-system").is_none());
    let issues = response["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|part| part["name"] == "issues")
        .unwrap();
    assert_eq!(
        issues["resource"]["issue"],
        json!([{
            "severity":"error","code":"not-found","details":{"text":message,"coding":[{
                "system":"http://hl7.org/fhir/tools/CodeSystem/tx-issue-type","code":"not-found"
            }]},"expression":["Coding.system"],"extension":[{
                "url":"http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id",
                "valueString":"UNKNOWN_CODESYSTEM"
            }]
        }])
    );
}

#[test]
fn unavailable_companion_only_blocks_membership_if_it_could_be_included() {
    let available = "urn:test:available";
    let unavailable = "urn:test:unavailable";
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![json!({
                "resourceType":"CodeSystem","url":available,"content":"complete",
                "concept":[{"code":"yes"},{"code":"no"}]
            })],
        )
        .unwrap(),
    );
    for (unavailable_clause, available_code, marker) in [
        (None, "no", Some("x-unknown-system")),
        (
            Some(json!({"system":unavailable})),
            "no",
            Some("x-caused-by-unknown-system"),
        ),
        (Some(json!({"system":unavailable})), "yes", None),
        (
            Some(json!({"system":unavailable,"concept":[{"code":"other"}]})),
            "no",
            Some("x-caused-by-unknown-system"),
        ),
        (
            Some(json!({"system":unavailable,"concept":[{"code":"unknown"}]})),
            "no",
            Some("x-caused-by-unknown-system"),
        ),
    ] {
        let mut includes = vec![json!({"system":available,"concept":[{"code":"yes"}]})];
        includes.extend(unavailable_clause);
        let params = parameters(vec![
            part(
                "codeableConcept",
                "valueCodeableConcept",
                json!({"coding":[
                    {"system":unavailable,"code":"unknown"},
                    {"system":available,"code":available_code}
                ]}),
            ),
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","compose":{"include":includes}}}),
        ]);
        let response = validate(&catalog.view(vec![], &params), "ValueSet", &params).unwrap();
        assert_eq!(
            arg(&response, "result"),
            Some(&json!(available_code == "yes"))
        );
        for name in ["x-unknown-system", "x-caused-by-unknown-system"] {
            assert_eq!(
                arg(&response, name).and_then(Value::as_str),
                (marker == Some(name)).then_some(unavailable)
            );
        }
        let message = string(&response, "message").unwrap();
        assert_eq!(
            message.contains("No valid coding"),
            marker == Some("x-unknown-system")
        );
        assert_eq!(
            message.contains("this coding was not checked"),
            available_code == "yes"
        );
    }
}

#[test]
fn bound_version_drives_display_and_check_errors_while_force_rebinds() {
    let system = "urn:test:version-rule";
    let versions = [("1.0.0", "First"), ("1.2.0", "Second")];
    let resources = versions
        .into_iter()
        .map(|(version, display)| {
            json!({
                "resourceType":"CodeSystem","url":system,"version":version,"content":"complete",
                "versionAlgorithmString":"semver","concept":[{"code":"a","display":display}]
            })
        })
        .collect();
    // (supplied: an installed code system answers its exact version only)
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let resources: Vec<Value> = resources;
    for (rule, version, display, valid, errors) in [
        (None, "1.2.0", "Second", false, 1),
        (Some("check-system-version"), "1.2.0", "Second", false, 2),
        (Some("force-system-version"), "1.0.0", "First", true, 0),
    ] {
        let mut parts = vec![
            part(
                "coding",
                "valueCoding",
                json!({"system":system,"code":"a","version":"1.0.0"}),
            ),
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","compose":{"include":[
                {"system":system,"version":"1.2.0"}
            ]}}}),
        ];
        if let Some(rule) = rule {
            parts.push(part(rule, "valueCanonical", format!("{system}|1.0.x")));
        }
        let params = parameters(parts);
        let response = validate(
            &catalog.view(resources.clone(), &params).for_validation(),
            "ValueSet",
            &params,
        )
        .unwrap();
        assert_eq!(arg(&response, "result"), Some(&json!(valid)));
        assert_eq!(arg(&response, "version"), Some(&json!(version)));
        assert_eq!(arg(&response, "display"), Some(&json!(display)));
        assert_eq!(
            arg(&response, "issues").map_or(0, |outcome| list(outcome, "issue").len()),
            errors
        );
    }
}

#[test]
fn a_code_not_in_the_value_set_reports_only_what_was_looked_up() {
    // FHIRsmith validate.js: a coding the value set check does not find is looked up again
    // in the coding's version, else the include's; the version answered is the coding's
    // or that of the code system the code was found in
    let system = "urn:test:looked-up";
    let resources = vec![json!({
        "resourceType":"CodeSystem","url":system,"version":"2.0","content":"complete",
        "concept":[{"code":"a","display":"A"},{"code":"b","display":"B"}]
    })];
    let catalog = Arc::new(Catalog::load(vec![], resources).unwrap());
    for (include, coding, display, version) in [
        // the include pins a version that is not installed
        (
            json!({"system":system,"version":"3.0"}),
            json!({"system":system,"code":"a"}),
            None,
            None,
        ),
        (
            json!({"system":system,"version":"3.0"}),
            json!({"system":system,"code":"a","version":"2.0"}),
            Some("A"),
            Some("2.0"),
        ),
        // an unknown code in a filter value set
        (
            json!({"system":system,"filter":[{"property":"concept","op":"=","value":"b"}]}),
            json!({"system":system,"code":"zz"}),
            None,
            None,
        ),
        // a known code outside it
        (
            json!({"system":system,"filter":[{"property":"concept","op":"=","value":"b"}]}),
            json!({"system":system,"code":"a"}),
            Some("A"),
            Some("2.0"),
        ),
    ] {
        let params = parameters(vec![
            part("coding", "valueCoding", coding.clone()),
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","compose":{"include":[include]}}}),
        ]);
        let response = validate(
            &catalog.view(vec![], &params).for_validation(),
            "ValueSet",
            &params,
        )
        .unwrap();
        assert_eq!(arg(&response, "result"), Some(&json!(false)), "{coding}");
        assert_eq!(
            arg(&response, "display"),
            display.map(|d| json!(d)).as_ref(),
            "{coding}"
        );
        assert_eq!(
            arg(&response, "version"),
            version.map(|v| json!(v)).as_ref(),
            "{coding}"
        );
    }
}

#[test]
fn versionless_include_binds_to_an_installed_coding_version() {
    let system = "urn:test:versionless";
    let resources = [("1.0.0", "First"), ("1.2.0", "Second")]
        .into_iter()
        .map(|(version, display)| {
            json!({
                "resourceType":"CodeSystem","url":system,"version":version,"content":"complete",
                "versionAlgorithmString":"semver","concept":[{"code":"a","display":display}]
            })
        })
        .collect();
    let catalog = Arc::new(Catalog::load(vec![], resources).unwrap());
    // (coding version, include version, result, version answered)
    for (coding, include, valid, version) in [
        ("1.0.0", None, true, "1.0.0"),
        ("2.4", None, false, "1.2.0"),
        ("1.0.0", Some("1.2.0"), false, "1.2.0"),
    ] {
        let mut clause = json!({"system":system});
        if let Some(include) = include {
            clause["version"] = include.into();
        }
        let params = parameters(vec![
            part(
                "coding",
                "valueCoding",
                json!({"system":system,"code":"a","version":coding}),
            ),
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","compose":{"include":[clause]}}}),
        ]);
        let response = validate(
            &catalog.view(vec![], &params).for_validation(),
            "ValueSet",
            &params,
        )
        .unwrap();
        assert_eq!(arg(&response, "result"), Some(&json!(valid)), "{coding}");
        assert_eq!(arg(&response, "version"), Some(&json!(version)), "{coding}");
    }
}

#[test]
fn version_projection_preserves_members_and_resolves_known_nonmembers() {
    let system = "urn:test:versioned";
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![json!({
                "resourceType":"CodeSystem","url":system,"version":"1","content":"complete",
                "concept":[{"code":"a"},{"code":"b"},{"code":"c"},{"code":"d"}]
            })],
        )
        .unwrap(),
    );
    let concept = json!({"coding":[
        {"system":system,"code":"a"},
        {"system":system,"code":"b"},
        {"system":system,"code":"c","version":"1"},
        {"system":system,"code":"d","version":"1"}
    ]});
    let params = parameters(vec![
        part("codeableConcept", "valueCodeableConcept", concept.clone()),
        json!({"name":"valueSet","resource":{"resourceType":"ValueSet","compose":{"include":[
            {"system":system,"version":"1","concept":[{"code":"a"},{"code":"c"}]}
        ]}}}),
    ]);
    let response = validate(&catalog.view(vec![], &params), "ValueSet", &params).unwrap();
    assert_eq!(arg(&response, "version"), Some(&json!("1")));
    let mut expected = concept;
    expected["coding"][1]["version"] = json!("1");
    assert_eq!(arg(&response, "codeableConcept"), Some(&expected));

    let batch = parameters(vec![json!({"name":"validation","resource":params})]);
    let result = crate::engine::execute(
        &catalog.view(vec![], &batch),
        "ValueSet",
        "batch-validate-code",
        &batch,
    )
    .unwrap();
    let entry = &result["parameter"][0]["resource"];
    assert_eq!(arg(entry, "version"), Some(&json!("1")));
    assert_eq!(arg(entry, "codeableConcept"), Some(&expected));
}

/// CodeSystem/$validate-code checks a CodeableConcept against all of the code system it
/// names (`url`, else the first coding's system): a coding of another code system that
/// has its code is echoed with that code system's version, as one outside a value set.
#[test]
fn code_system_validation_echoes_versions_of_codings_of_other_systems() {
    let (first, other) = ("urn:test:first", "urn:test:other");
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![
                json!({"resourceType":"CodeSystem","url":first,"version":"1","content":"complete",
                    "concept":[{"code":"a"},{"code":"b"}]}),
                json!({"resourceType":"CodeSystem","url":other,"version":"7","content":"complete",
                    "concept":[{"code":"x"}]}),
            ],
        )
        .unwrap(),
    );
    // (codings, the versions echoed)
    for (codings, echoed) in [
        (
            vec![(first, "a", None), (other, "x", None)],
            [None, Some("7")],
        ),
        (
            vec![(other, "x", None), (first, "a", None)],
            [None, Some("1")],
        ),
        (vec![(first, "a", None), (first, "b", None)], [None, None]),
        (vec![(first, "a", None), (other, "zz", None)], [None, None]),
        (
            vec![(first, "a", None), (other, "x", Some("7"))],
            [None, Some("7")],
        ),
    ] {
        let concept = json!({"coding": codings
            .iter()
            .map(|(system, code, version)| {
                let mut c = json!({"system":system,"code":code});
                if let Some(v) = version {
                    c["version"] = json!(v);
                }
                c
            })
            .collect::<Vec<_>>()});
        let params = parameters(vec![part(
            "codeableConcept",
            "valueCodeableConcept",
            concept.clone(),
        )]);
        let response = validate(
            &catalog.view(vec![], &params).for_validation(),
            "CodeSystem",
            &params,
        )
        .unwrap();
        let mut expected = concept;
        for (i, version) in echoed.iter().enumerate() {
            if let Some(v) = version {
                expected["coding"][i]["version"] = json!(v);
            }
        }
        assert_eq!(
            arg(&response, "codeableConcept"),
            Some(&expected),
            "{codings:?}"
        );
    }
}

/// (message ids, issue severities) of a validation's issues
fn issue_ids(response: &Value) -> Vec<(String, String)> {
    arg(response, "issues")
        .map(|o| list(o, "issue").to_vec())
        .unwrap_or_default()
        .iter()
        .map(|i| {
            (
                i["extension"][0]["valueString"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                field(i, "severity").unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

#[test]
fn code_system_validation_holds_codings_to_the_code_system_it_names() {
    // validate.js makeVsForCS: the value set of all of the code system named by `url`
    // (else the first coding), in its version
    let (first, other) = ("urn:test:first", "urn:test:other");
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![
                json!({"resourceType":"CodeSystem","url":first,"version":"1","content":"complete",
                    "concept":[{"code":"a"},{"code":"b"}]}),
                json!({"resourceType":"CodeSystem","url":first,"version":"2","content":"complete",
                    "concept":[{"code":"a"},{"code":"b"}]}),
                json!({"resourceType":"CodeSystem","url":other,"version":"7","content":"complete",
                    "concept":[{"code":"x","display":"Ex"}]}),
            ],
        )
        .unwrap(),
    );
    let run = |params: Vec<Value>| {
        let params = parameters(params);
        validate(
            &catalog.view(vec![], &params).for_validation(),
            "CodeSystem",
            &params,
        )
        .unwrap()
    };
    let cc = |codings: Value| {
        part(
            "codeableConcept",
            "valueCodeableConcept",
            json!({"coding":codings}),
        )
    };
    let message = |r: &Value| arg(r, "message").and_then(Value::as_str).map(str::to_owned);
    // a coding of another system is not in the value set, and is not an error of its own
    let r = run(vec![
        part("url", "valueUri", first),
        cc(json!([{"system":other,"code":"x"}])),
    ]);
    assert_eq!(arg(&r, "result"), Some(&json!(false)));
    assert_eq!(
        message(&r).as_deref(),
        Some("No valid coding was found for the value set 'urn:test:first/vs|2'")
    );
    assert!(arg(&r, "system").is_none());
    let r = run(vec![
        part("url", "valueUri", first),
        part("coding", "valueCoding", json!({"system":other,"code":"x"})),
    ]);
    assert_eq!(
        message(&r).as_deref(),
        Some("The provided code 'urn:test:other#x' is not in the value set 'urn:test:first/vs|2'")
    );
    assert_eq!(r["parameter"][0]["name"], "version");
    assert_eq!(arg(&r, "display"), Some(&json!("Ex")));
    // nor is it the coding reported when the coding of the system named is not valid
    let r = run(vec![cc(
        json!([{"system":first,"code":"zz"},{"system":other,"code":"x"}]),
    )]);
    assert!(arg(&r, "system").is_none() && arg(&r, "code").is_none());
    // another code system that is not available beside a valid coding: warning keeping
    // UNKNOWN_CODESYSTEM (no value set on CodeSystem/$validate-code, upstream `0710cbbd`)
    let r = run(vec![cc(
        json!([{"system":first,"code":"a"},{"system":"urn:test:none","code":"q"}]),
    )]);
    assert_eq!(arg(&r, "result"), Some(&json!(true)));
    assert_eq!(
        issue_ids(&r),
        [("UNKNOWN_CODESYSTEM".to_owned(), "warning".to_owned())]
    );
    // a coding of the system named in another version does not match the include
    let r = run(vec![cc(
        json!([{"system":first,"code":"a","version":"1"},{"system":first,"code":"b","version":"2"}]),
    )]);
    assert_eq!(arg(&r, "result"), Some(&json!(false)));
    assert_eq!(
        message(&r).as_deref(),
        Some(
            "The code system 'urn:test:first' version '1' in the ValueSet include is different to the one in the value ('2')"
        )
    );
    let r = run(vec![cc(
        json!([{"system":first,"code":"a","version":"2"},{"system":first,"code":"zz","version":"1"}]),
    )]);
    assert_eq!(
        issue_ids(&r)
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>(),
        [
            "VALUESET_VALUE_MISMATCH",
            "Unknown_Code_in_Version",
            "Unknown_Code_in_Version"
        ]
    );
}

#[test]
fn an_unknown_code_is_reported_before_membership_only_where_the_value_set_looks_it_up() {
    // validate.js: checkConceptSet looks the code up in an include of all of its system;
    // otherwise the code is looked up after it is found not to be in the value set
    let (first, other) = ("urn:test:first", "urn:test:other");
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![
                json!({"resourceType":"CodeSystem","url":first,"version":"1","content":"complete",
                    "concept":[{"code":"a"}]}),
                json!({"resourceType":"CodeSystem","url":other,"version":"7","content":"complete",
                    "concept":[{"code":"x"}]}),
                json!({"resourceType":"ValueSet","url":"urn:test:vs","status":"active",
                    "compose":{"include":[{"system":first}]}}),
                json!({"resourceType":"ValueSet","url":"urn:test:listed","status":"active",
                    "compose":{"include":[{"system":first,"concept":[{"code":"a"}]}]}}),
            ],
        )
        .unwrap(),
    );
    for (url, codings, expected) in [
        (
            "urn:test:vs",
            json!([{"system":other,"code":"zz"},{"system":first,"code":"a"}]),
            [
                "None_of_the_provided_codes_are_in_the_value_set_one",
                "Unknown_Code_in_Version",
            ],
        ),
        (
            "urn:test:vs",
            json!([{"system":first,"code":"zz"},{"system":other,"code":"x"}]),
            [
                "Unknown_Code_in_Version",
                "None_of_the_provided_codes_are_in_the_value_set_one",
            ],
        ),
        // a list of the system's codes does not look the code up in the code system
        (
            "urn:test:listed",
            json!([{"system":first,"code":"zz"},{"system":other,"code":"x"}]),
            [
                "None_of_the_provided_codes_are_in_the_value_set_one",
                "Unknown_Code_in_Version",
            ],
        ),
    ] {
        let params = parameters(vec![
            part("url", "valueUri", url),
            part(
                "codeableConcept",
                "valueCodeableConcept",
                json!({"coding":codings}),
            ),
        ]);
        let r = validate(
            &catalog.view(vec![], &params).for_validation(),
            "ValueSet",
            &params,
        )
        .unwrap();
        let ids = issue_ids(&r);
        let ids: Vec<_> = ids.iter().take(2).map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, expected, "{codings}");
    }
}

#[test]
fn lenient_swiss_german_validation_reports_untranslated_input() {
    let params = parameters(vec![
        part(
            "coding",
            "valueCoding",
            json!({
                "system":crate::procedural::LANG,"code":"de-CH","display":"German (Switzerland)"
            }),
        ),
        part("displayLanguage", "valueCode", "de-CH"),
        part("lenient-display-validation", "valueBoolean", true),
    ]);
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let response = validate(&catalog.view(vec![], &params), "CodeSystem", &params).unwrap();
    assert_eq!(arg(&response, "result"), Some(&json!(true)));
    assert_eq!(arg(&response, "display"), Some(&json!("Deutsch (Schweiz)")));
    assert!(string(&response,"message").unwrap().contains(
        "one of 4 choices: 'Deutsch (Schweiz)' (de), 'Deutsch (Region=Schweiz)' (de), 'Deutsch-Schweiz' (de) or 'Deutsch-SCHWEIZ' (de)"
    ));
}

#[test]
fn listed_value_set_labels_do_not_replace_ucum_or_mime_validation_displays() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    for (system, code, label) in [
        (crate::procedural::UCUM, "wk", "week"),
        (crate::procedural::MIME, "application/pdf", "PDF"),
    ] {
        let params = parameters(vec![
            part(
                "coding",
                "valueCoding",
                json!({"system":system,"code":code}),
            ),
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","compose":{"include":[
                {"system":system,"concept":[{"code":code,"display":label}]}
            ]}}}),
        ]);
        let response = validate(&catalog.view(vec![], &params), "ValueSet", &params).unwrap();
        assert_eq!(arg(&response, "result"), Some(&json!(true)));
        assert_eq!(arg(&response, "display"), Some(&json!(code)));
    }
}

#[test]
fn regional_request_can_validate_generic_language_designation() {
    let system = "urn:test:terms";
    let resource = json!({"resourceType":"CodeSystem","url":system,"language":"en",
        "content":"complete","concept":[{"code":"a","display":"Evaluation procedure",
            "designation":[{"language":"en","use":{"system":"http://snomed.info/sct","code":"900000000000003001"},
            "value":"Evaluation procedure (procedure)"}]}]});
    let p = parameters(vec![
        part(
            "coding",
            "valueCoding",
            json!({"system":system,"code":"a","display":"Evaluation procedure (procedure)"}),
        ),
        part("displayLanguage", "valueCode", "en-US"),
    ]);
    let catalog = Arc::new(Catalog::load(vec![], vec![resource]).unwrap());
    let response = validate(&catalog.view(vec![], &p), "CodeSystem", &p).unwrap();
    assert_eq!(arg(&response, "result"), Some(&json!(true)));
}

#[test]
fn unknown_version_distinguishes_absent_system_from_available_editions() {
    let system = "urn:test:codes";
    for available in [false, true] {
        let resources = if available {
            vec![
                json!({"resourceType":"CodeSystem","url":system,"version":"1",
                        "content":"complete","concept":[{"code":"a"}]}),
            ]
        } else {
            vec![]
        };
        let catalog = Arc::new(Catalog::load(vec![], resources).unwrap());
        let params = parameters(vec![part(
            "coding",
            "valueCoding",
            json!({"system":system,"version":"2","code":"a"}),
        )]);
        let actual = validate(&catalog.view(vec![], &params), "CodeSystem", &params).unwrap();
        let diagnostic = &actual["parameter"][0]["resource"]["issue"][0];
        let marker = if available {
            "UNKNOWN_CODESYSTEM_VERSION"
        } else {
            "UNKNOWN_CODESYSTEM_VERSION_NONE"
        };
        assert_eq!(diagnostic["extension"][0]["valueString"], marker);
        assert_eq!(actual["parameter"][1]["valueBoolean"], false);
        assert_eq!(actual["parameter"][4]["valueString"], "2");
        assert_eq!(
            actual["parameter"][6]["valueCanonical"],
            if available {
                "urn:test:codes|2"
            } else {
                "urn:test:codes"
            }
        );
    }
}

#[test]
fn nested_draft_cs_status_checks_match_include_exclude_and_fallback_root() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:draft-cs",
        "version": "1.0",
        "status": "draft",
        "content": "complete",
        "concept": [
            {"code": "IN_BOTH", "display": "In Both"},
            {"code": "IN_B_ONLY", "display": "In B Only"}
        ]
    });
    let vs_a = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:vs:a",
        "status": "active",
        "compose": {"include": [{"system": "urn:test:draft-cs", "concept": [{"code": "IN_BOTH"}]}]}
    });
    let vs_b = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:vs:b",
        "status": "active",
        "compose": {"include": [{"system": "urn:test:draft-cs", "concept": [{"code": "IN_BOTH"}, {"code": "IN_B_ONLY"}]}]}
    });
    let vs_top = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:vs:top",
        "status": "active",
        "compose": {
            "include": [{"valueSet": ["urn:test:vs:a"]}],
            "exclude": [{"valueSet": ["urn:test:vs:b"]}]
        }
    });
    let run = |code: &str| {
        let params = parameters(vec![
            json!({"name": "valueSet", "resource": vs_top}),
            part("system", "valueUri", "urn:test:draft-cs"),
            part("code", "valueCode", code),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "tx-resource", "resource": vs_a}),
            json!({"name": "tx-resource", "resource": vs_b}),
        ]);
        let resp = validate(&catalog.view(vec![], &params), "ValueSet", &params).unwrap();
        resp["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "issues")
            .unwrap()["resource"]["issue"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["extension"][0]["valueString"] == "MSG_DRAFT_SRC_STATUS")
            .map(|i| i["details"]["text"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    // Included in `a`, excluded by `b`, then fallback CS check on `top`: a, b, top.
    assert_eq!(
        run("IN_BOTH"),
        vec![
            "Reference to draft CodeSystem urn:test:draft-cs|1.0 from active ValueSet urn:test:vs:a",
            "Reference to draft CodeSystem urn:test:draft-cs|1.0 from active ValueSet urn:test:vs:b",
            "Reference to draft CodeSystem urn:test:draft-cs|1.0 from active ValueSet urn:test:vs:top",
        ]
    );
    // Not in `a` -> `exclude` (`b`) is skipped, fallback CS check emits `top`: a, top.
    assert_eq!(
        run("IN_B_ONLY"),
        vec![
            "Reference to draft CodeSystem urn:test:draft-cs|1.0 from active ValueSet urn:test:vs:a",
            "Reference to draft CodeSystem urn:test:draft-cs|1.0 from active ValueSet urn:test:vs:top",
        ]
    );
}

#[test]
fn codeable_concept_dedups_unknown_system_and_respects_membership_only_and_display_error() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:vc:cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "property": [
            {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"},
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
            {"code": "group", "type": "code"}
        ],
        "concept": [
            {"code": "A1", "display": "Alpha", "property": [{"code": "group", "valueCode": "g1"}]},
            {
                "code": "A2",
                "display": "Retired",
                "property": [
                    {"code": "status", "valueCode": "retired"},
                    {"code": "inactive", "valueBoolean": true},
                    {"code": "group", "valueCode": "g2"}
                ]
            },
            {"code": "B2", "display": "Beta", "property": [{"code": "group", "valueCode": "g2"}]}
        ]
    });
    let vs_exc = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:vc:vs-exc",
        "status": "active",
        "compose": {
            "include": [{"system": "urn:test:vc:cs"}],
            "exclude": [{"system": "urn:test:vc:cs", "concept": [{"code": "A2"}]}]
        }
    });
    let vs_flt = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:vc:vs-flt",
        "status": "active",
        "compose": {
            "include": [{"system": "urn:test:vc:cs", "filter": [{"property": "group", "op": "=", "value": "g1"}]}]
        }
    });
    let issue_ids = |resp: &Value| -> Vec<(String, String)> {
        resp["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "issues")
            .map(|p| {
                p["resource"]["issue"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|i| {
                        (
                            i["severity"].as_str().unwrap().to_owned(),
                            i["extension"][0]["valueString"]
                                .as_str()
                                .unwrap_or("")
                                .to_owned(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    };

    // 1. Duplicate unknown system in CodeableConcept emits UNKNOWN_CODESYSTEM only once.
    let p_dup = parameters(vec![
        json!({"name": "valueSet", "resource": vs_flt}),
        json!({"name": "tx-resource", "resource": cs}),
        part(
            "codeableConcept",
            "valueCodeableConcept",
            json!({"coding": [
                {"system": "urn:test:missing", "code": "Z1"},
                {"system": "urn:test:missing", "code": "Z2"}
            ]}),
        ),
    ]);
    let r_dup = validate(&catalog.view(vec![], &p_dup), "ValueSet", &p_dup).unwrap();
    let unk_count = issue_ids(&r_dup)
        .iter()
        .filter(|(_, id)| id == "UNKNOWN_CODESYSTEM")
        .count();
    assert_eq!(unk_count, 1);

    // 2. valueset-membership-only=true skips UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED and keeps
    //    INACTIVE_CONCEPT_FOUND when matched by include before exclude, but skips it when
    //    filtered out.
    let p_mem_exc = parameters(vec![
        json!({"name": "valueSet", "resource": vs_exc}),
        json!({"name": "tx-resource", "resource": cs}),
        part("valueset-membership-only", "valueBoolean", true),
        part(
            "codeableConcept",
            "valueCodeableConcept",
            json!({"coding": [
                {"system": "urn:test:missing", "code": "Z9"},
                {"system": "urn:test:vc:cs", "code": "A2"}
            ]}),
        ),
    ]);
    let r_mem_exc = validate(&catalog.view(vec![], &p_mem_exc), "ValueSet", &p_mem_exc).unwrap();
    let ids_exc = issue_ids(&r_mem_exc);
    assert!(arg(&r_mem_exc, "x-unknown-system").is_none());
    assert!(
        !ids_exc
            .iter()
            .any(|(_, id)| id.starts_with("UNKNOWN_CODESYSTEM"))
    );
    assert!(ids_exc.iter().any(|(_, id)| id == "INACTIVE_CONCEPT_FOUND"));

    let p_mem_flt = parameters(vec![
        json!({"name": "valueSet", "resource": vs_flt}),
        json!({"name": "tx-resource", "resource": cs}),
        part("valueset-membership-only", "valueBoolean", true),
        part("activeOnly", "valueBoolean", true),
        part(
            "codeableConcept",
            "valueCodeableConcept",
            json!({"coding": [{"system": "urn:test:vc:cs", "code": "A2"}]}),
        ),
    ]);
    let r_mem_flt = validate(&catalog.view(vec![], &p_mem_flt), "ValueSet", &p_mem_flt).unwrap();
    assert!(
        !issue_ids(&r_mem_flt)
            .iter()
            .any(|(_, id)| id == "INACTIVE_CONCEPT_FOUND")
    );

    // 3. Out-of-VS wrong display without lenient-display-validation stays an error even when
    //    another coding matches, causing result=false and x-caused-by-unknown-system.
    let p_disp = parameters(vec![
        json!({"name": "valueSet", "resource": vs_exc}),
        json!({"name": "tx-resource", "resource": cs}),
        part(
            "codeableConcept",
            "valueCodeableConcept",
            json!({"coding": [
                {"system": "urn:test:missing", "code": "Z9"},
                {"system": "urn:test:vc:cs", "code": "A2", "display": "Wrong"},
                {"system": "urn:test:vc:cs", "code": "B2"}
            ]}),
        ),
    ]);
    let r_disp = validate(&catalog.view(vec![], &p_disp), "ValueSet", &p_disp).unwrap();
    assert_eq!(arg(&r_disp, "result"), Some(&json!(false)));
    assert_eq!(
        arg(&r_disp, "x-caused-by-unknown-system"),
        Some(&json!("urn:test:missing"))
    );
    assert!(issue_ids(&r_disp).contains(&(
        "error".to_owned(),
        "Display_Name_for__should_be_one_of__instead_of".to_owned()
    )));
}

#[test]
fn inline_example_and_not_present_cs_use_normal_parameter_order() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    for content in ["not-present", "example"] {
        let cs = json!({
            "resourceType": "CodeSystem",
            "url": "urn:test:inline-cs",
            "status": "draft",
            "content": content
        });
        let params = parameters(vec![
            part("url", "valueUri", "urn:test:inline-cs"),
            json!({"name": "tx-resource", "resource": cs}),
            part(
                "codeableConcept",
                "valueCodeableConcept",
                json!({"coding": [{"system": "urn:test:inline-cs", "code": "NO_SUCH_CODE"}]}),
            ),
        ]);
        let resp = validate(&catalog.view(vec![], &params), "CodeSystem", &params).unwrap();
        let names: Vec<&str> = resp["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "result",
                "x-caused-by-unknown-system",
                "message",
                "codeableConcept",
                "issues"
            ],
            "content={content}"
        );
    }
    // HTTP path: `uploads::parse_body` defers `tx-resource` out of `params` into
    // `LazyExtra.unindexed_cs` (vcs-01338 / vcs-01370).
    let deferred_params = parameters(vec![
        part("url", "valueUri", "urn:test:deferred-cs"),
        part(
            "codeableConcept",
            "valueCodeableConcept",
            json!({"coding": [{"system": "urn:test:deferred-cs", "code": "NO_SUCH_CODE"}]}),
        ),
    ]);
    let lazy = std::rc::Rc::new(
        crate::catalog::LazyExtra::new(&catalog, axum::body::Bytes::new(), vec![])
            .with_unindexed_cs(vec![(
                "urn:test:deferred-cs".into(),
                String::new(),
                "example".into(),
            )]),
    );
    let view = catalog.view_supplied_lazy(vec![], vec![], Some(lazy), &deferred_params, true);
    let resp = validate(&view, "CodeSystem", &deferred_params).unwrap();
    let names: Vec<&str> = resp["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "result",
            "x-caused-by-unknown-system",
            "message",
            "codeableConcept",
            "issues"
        ]
    );
}

#[test]
fn null_url_on_valueset_validate_code_returns_validate_code_missing_vs_issue() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let params = parameters(vec![
        json!({"name": "url", "valueUri": null}),
        part(
            "system",
            "valueUri",
            "http://hl7.org/fhir/administrative-gender",
        ),
        part("code", "valueCode", "male"),
    ]);
    let err = validate(&catalog.view(vec![], &params), "ValueSet", &params).unwrap_err();
    assert_eq!(err.status, 400);
    assert_eq!(
        err.message,
        "No ValueSet specified - provide url parameter or valueSet resource"
    );
    let oo = err.outcome();
    assert!(oo["issue"][0].get("diagnostics").is_none());
}

#[test]
fn a_wrong_ucum_display_is_only_information() {
    // FHIRsmith fd98355a (validate.js displaySeverity): UCUM's displays are only advisory
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let params = parameters(vec![
        part(
            "coding",
            "valueCoding",
            json!({"system":crate::procedural::UCUM,"code":"mg","display":"not a milligram"}),
        ),
        json!({"name":"valueSet","resource":{"resourceType":"ValueSet","compose":{"include":[
            {"system":crate::procedural::UCUM}
        ]}}}),
    ]);
    let response = validate(&catalog.view(vec![], &params), "ValueSet", &params).unwrap();
    assert_eq!(arg(&response, "result"), Some(&json!(true)), "{response}");
    let issues = arg(&response, "issues").unwrap()["issue"]
        .as_array()
        .unwrap();
    let display: Vec<_> = issues
        .iter()
        .filter(|i| i["details"]["coding"][0]["code"] == "invalid-display")
        .collect();
    assert_eq!(display.len(), 1, "{response}");
    assert_eq!(display[0]["severity"], "information");
    assert!(
        string(&response, "message")
            .unwrap()
            .contains("not a milligram")
    );
}

#[test]
fn an_import_of_an_unknown_system_is_not_overwritten_by_a_later_import() {
    // FHIRsmith 9a599627 (validate-grouping-vs-unknown-system.test.js): the includes are a
    // union, so the import whose code system version is unknown leaves the answer unknown,
    // whatever order the imports are in
    let a = "http://example.org/fhir/CodeSystem/grouping-vs-a";
    let b = "http://example.org/fhir/CodeSystem/grouping-vs-b";
    let missing = "http://example.org/fhir/ValueSet/grouping-child-missing-ver";
    let other = "http://example.org/fhir/ValueSet/grouping-child-other";
    let resources = vec![
        json!({"resourceType":"CodeSystem","url":a,"version":"1.0.0","status":"active","content":"complete",
            "concept":[{"code":"a1","display":"A1"}]}),
        json!({"resourceType":"CodeSystem","url":b,"version":"1.0.0","status":"active","content":"complete",
            "concept":[{"code":"b1","display":"B1"}]}),
        json!({"resourceType":"ValueSet","url":missing,"version":"1.0.0","status":"active",
            "compose":{"include":[{"system":a,"version":"2.0.0"}]}}),
        json!({"resourceType":"ValueSet","url":other,"version":"1.0.0","status":"active",
            "compose":{"include":[{"system":b,"version":"1.0.0"}]}}),
    ];
    let catalog = Arc::new(Catalog::load(vec![], resources).unwrap());
    for order in [[missing, other], [other, missing]] {
        let params = parameters(vec![
            part("coding", "valueCoding", json!({"system":a,"code":"a1"})),
            json!({"name":"valueSet","resource":{
                "resourceType":"ValueSet","url":"http://example.org/fhir/ValueSet/grouping-parent",
                "version":"1.0.0","status":"active",
                "compose":{"include":order.iter().map(|u| json!({"valueSet":[u]})).collect::<Vec<_>>()}
            }}),
        ]);
        let response = validate(&catalog.view(vec![], &params), "ValueSet", &params).unwrap();
        assert_eq!(arg(&response, "result"), Some(&json!(false)), "{response}");
        assert!(
            arg(&response, "x-caused-by-unknown-system").is_some(),
            "{order:?}: {response}"
        );
        assert!(arg(&response, "x-unknown-system").is_none(), "{response}");
        let ids = issue_ids(&response);
        assert!(
            !ids.iter().any(|(id, _)| id == "TX_GENERAL_CC_ERROR_MESSAGE"
                || id.starts_with("None_of_the_provided_codes")),
            "{order:?}: {ids:?}"
        );
    }
}

#[test]
fn an_include_of_an_unknown_version_beside_an_unversioned_one() {
    // tx-ecosystem validation-include-unknown-{first,last}-{good,bad} (ec07530), as JS 3d51805a
    // answers them: the includes are a union (FHIRsmith 9a599627), so the code is looked up in the
    // include with no version; not there, it is an unknown code, and the unknown version
    // leaves the answer unknown
    let simple = "http://hl7.org/fhir/test/CodeSystem/simple";
    let cs = json!({"resourceType":"CodeSystem","url":simple,"version":"0.1.0","status":"active",
        "content":"complete","concept":[{"code":"code1","display":"Display 1"}]});
    let catalog = Arc::new(Catalog::load(vec![], vec![cs]).unwrap());
    for unknown_first in [true, false] {
        let mut includes = vec![json!({"system":simple})];
        let at = if unknown_first { 0 } else { 1 };
        includes.insert(at, json!({"system":simple,"version":"9.9.9"}));
        let ask = |code: &str| {
            let params = parameters(vec![
                part(
                    "coding",
                    "valueCoding",
                    json!({"system":simple,"code":code}),
                ),
                json!({"name":"valueSet","resource":{"resourceType":"ValueSet","url":"urn:test:iu",
                    "status":"active","compose":{"include":includes.clone()}}}),
            ]);
            validate(&catalog.view(vec![], &params), "ValueSet", &params).unwrap()
        };
        let good = ask("code1");
        assert_eq!(arg(&good, "result"), Some(&json!(true)), "{good}");
        assert_eq!(arg(&good, "display"), Some(&json!("Display 1")), "{good}");
        let bad = ask("code99");
        assert_eq!(arg(&bad, "result"), Some(&json!(false)), "{bad}");
        assert_eq!(
            issue_ids(&bad),
            [
                ("Unknown_Code_in_Version".to_owned(), "error".to_owned()),
                ("UNKNOWN_CODESYSTEM_VERSION".to_owned(), "error".to_owned())
            ],
            "{bad}"
        );
        assert_eq!(
            string(&bad, "message"),
            Some(
                "A definition for CodeSystem 'http://hl7.org/fhir/test/CodeSystem/simple' version '9.9.9' could not be found, so the code cannot be validated. Valid versions: 0.1.0; Unknown code 'code99' in the CodeSystem 'http://hl7.org/fhir/test/CodeSystem/simple' version '0.1.0'"
            ),
            "{bad}"
        );
        assert_eq!(
            arg(&bad, "x-caused-by-unknown-system"),
            Some(&json!(format!("{simple}|9.9.9")))
        );
    }
}

#[test]
fn procedural_version_selection_still_checks_the_supplied_base_resource() {
    let system = "http://unitsofmeasure.org";
    let cs = json!({"resourceType":"CodeSystem","url":system,"version":"2.2",
        "content":"not-present","implicitRules":"urn:unknown-rules"});
    let catalog = Arc::new(Catalog::load(vec![], vec![cs]).unwrap());
    let p = parameters(vec![]);
    let view = catalog.view(vec![], &p);
    for version in [None, Some("2.2")] {
        let error = view.version(system, version).unwrap_err();
        assert_eq!(error.status, 422);
        assert!(error.message.contains("urn:unknown-rules"), "{error:?}");
    }
}
