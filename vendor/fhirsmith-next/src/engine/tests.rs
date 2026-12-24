use super::*;
use crate::Catalog;
use std::sync::Arc;

fn base() -> Value {
    json!({"resourceType":"CodeSystem","url":"urn:fruit","name":"Fruit","version":"1","content":"complete","caseSensitive":true,"concept":[
        {"code":"a","display":"Apple","concept":[{"code":"b","display":"Banana","property":[{"code":"group","valueCode":"yellow"},{"code":"group","valueCode":"ripe"}],"designation":[{"language":"de","value":"Banane"}]},{"code":"c","display":"Coconut"}]},
        {"code":"d","display":"Date"}]})
}
fn vs(url: &str, include: Value) -> Value {
    json!({"resourceType":"ValueSet","url":url,"status":"active","compose":{"include":include}})
}
fn run(resources: Vec<Value>, kind: &str, op: &str, params: Vec<Value>) -> Tx<Value> {
    let cat = Arc::new(Catalog::load(vec![], resources)?);
    let params = parameters(params);
    execute(&cat.view(vec![], &params), kind, op, &params)
}
fn codes(r: &Value) -> Vec<&str> {
    list(&r["expansion"], "contains")
        .iter()
        .map(|v| v["code"].as_str().unwrap())
        .collect()
}

#[test]
fn publisher_unpaged_count_obeys_the_server_limit() {
    let input = vs("urn:all-fruit", json!([{"system":"urn:fruit"}]));
    let expand = |count, limit| {
        run(
            vec![base(), input.clone()],
            "ValueSet",
            "expand",
            vec![
                part("url", "valueUri", "urn:all-fruit"),
                part("excludeNested", "valueBoolean", true),
                part("count", "valueInteger", count),
                part("limit", "valueInteger", limit),
            ],
        )
    };
    let page = expand(-1, 100).unwrap();
    assert_eq!(codes(&page).len() as u64, page["expansion"]["total"]);
    assert!(
        list(&page["expansion"], "parameter")
            .iter()
            .all(|p| p["name"] != "count")
    );
    assert!(expand(-1, 1).is_err());
    assert!(expand(-2, 100).is_err());
}

#[test]
fn expansion_without_definition_drops_contact_as_other_metadata() {
    // tx/workers/expand.js expandSeen: contact goes with publisher, description, ... unless
    // includeDefinition
    let mut input = vs("urn:contact-fruit", json!([{"system":"urn:fruit"}]));
    input["contact"] = json!([{"name":"Someone"}]);
    input["publisher"] = json!("P");
    input["name"] = json!("ContactFruit");
    let expand = |definition| {
        run(
            vec![base(), input.clone()],
            "ValueSet",
            "expand",
            vec![
                part("url", "valueUri", "urn:contact-fruit"),
                part("includeDefinition", "valueBoolean", definition),
            ],
        )
        .unwrap()
    };
    let plain = expand(false);
    assert!(plain.get("contact").is_none() && plain.get("publisher").is_none());
    assert_eq!(plain["name"], "ContactFruit");
    let definition = expand(true);
    assert_eq!(definition["contact"][0]["name"], "Someone");
    assert_eq!(definition["publisher"], "P");
}

#[test]
fn multi_provider_pages_and_open_membership() {
    let units = "http://unitsofmeasure.org";
    let one = vs(
        "urn:leaf",
        json!([{"system":"urn:fruit","concept":[{"code":"d"},{"code":"b","display":"Override"},{"code":"c"}]},{"system":units,"concept":[{"code":"mg"},{"code":"g"}]}]),
    );
    let common = vs(
        "http://hl7.org/fhir/ValueSet/ucum-common",
        json!([{"system":units,"concept":[{"code":"mg"},{"code":"g"}]}]),
    );
    let mut mix = vs(
        "urn:mix",
        json!([{"valueSet":["urn:leaf"]},{"system":"urn:fruit","concept":[{"code":"b"},{"code":"a"}]},{"system":units,"filter":[{"property":"canonical","op":"=","value":"g"}]}]),
    );
    mix["compose"]["exclude"] = json!([{"system":"urn:fruit","concept":[{"code":"c"}]}]);
    let resources = vec![base(), one, common, mix];
    let expected = ["d", "b", "mg", "g", "a"];
    for (offset, count) in [(3, 3), (0, 0), (20, 1), (1, 3), (0, 5), (2, 1)] {
        let r = run(
            resources.clone(),
            "ValueSet",
            "expand",
            vec![
                part("url", "valueUri", "urn:mix"),
                part("offset", "valueInteger", offset),
                part("count", "valueInteger", count),
            ],
        )
        .unwrap();
        assert_eq!(r["expansion"]["total"], 5);
        assert_eq!(
            codes(&r),
            expected
                .iter()
                .skip(offset as usize)
                .take(count as usize)
                .copied()
                .collect::<Vec<_>>()
        );
        let rows = list(&r["expansion"], "contains");
        // (urn:leaf's display, in place of the code system's: expand.js includeCode,
        // FHIRsmith d7681bf9; urn:leaf is imported before mix's own include of b)
        if let Some(b) = rows.iter().find(|c| c["code"] == "b") {
            assert_eq!(b["display"], "Override")
        }
        assert!(
            list(&r["expansion"], "extension")
                .iter()
                .any(|e| e["valueBoolean"] == true)
        );
    }
    for (s, c, expected) in [
        (units, "ng", true),
        ("urn:fruit", "c", false),
        ("urn:fruit", "a", true),
    ] {
        let r = run(
            resources.clone(),
            "ValueSet",
            "validate-code",
            vec![
                part("url", "valueUri", "urn:mix"),
                part("system", "valueUri", s),
                part("code", "valueCode", c),
            ],
        )
        .unwrap();
        assert_eq!(arg(&r, "result").unwrap(), &Value::Bool(expected));
    }
}

#[test]
fn inline_intersections_keep_the_first_closed_sources_order_and_annotations() {
    let mut fruit = base();
    fruit["concept"][0]["concept"][1]["property"] =
        json!([{"code":"inactive","valueBoolean":true}]);
    let whole = json!({"resourceType":"ValueSet","id":"tree","compose":{"include":[
        {"system":"urn:fruit","filter":[{"property":"concept","op":"is-a","value":"a"}]}
    ]}});
    let small = json!({"resourceType":"ValueSet","id":"list","compose":{"include":[
        {"system":"urn:fruit","concept":[{"code":"c","display":"Local coconut"},
         {"code":"d"},{"code":"b","display":"Local banana"},{"code":"c","display":"Duplicate"}]}
    ]}});
    let cat = Arc::new(Catalog::load(vec![], vec![fruit]).unwrap());
    for release in [crate::release::Release::R4, crate::release::Release::R5] {
        for (imports, expected) in [
            (
                json!(["#tree", "#list"]),
                [("b", "Banana"), ("c", "Coconut")],
            ),
            (
                json!(["#list", "#tree"]),
                // (the include's displays, in place of the code system's: expand.js
                // includeCode, FHIRsmith d7681bf9; a code listed twice keeps its first)
                [("c", "Local coconut"), ("b", "Local banana")],
            ),
        ] {
            let root = json!({"resourceType":"ValueSet","contained":[whole,small],
                "compose":{"include":[{"valueSet":imports}]}});
            for (offset, count, active) in [
                (1, 1, false),
                (0, 5, false),
                (0, 0, false),
                (8, 2, false),
                (0, 2, true),
            ] {
                let p = parameters(vec![
                    json!({"name":"valueSet","resource":root}),
                    part("offset", "valueInteger", offset),
                    part("count", "valueInteger", count),
                    part("activeOnly", "valueBoolean", active),
                ]);
                let result =
                    execute_release(release, &cat.view(vec![], &p), "ValueSet", "expand", &p)
                        .unwrap();
                let eligible: Vec<_> = expected
                    .iter()
                    .copied()
                    .filter(|(code, _)| !active || *code != "c")
                    .collect();
                assert_eq!(result["expansion"]["total"], eligible.len());
                let rows: Vec<_> = list(&result["expansion"], "contains")
                    .iter()
                    .map(|r| (field(r, "code").unwrap(), field(r, "display").unwrap()))
                    .collect();
                assert_eq!(
                    rows,
                    eligible
                        .into_iter()
                        .skip(offset)
                        .take(count)
                        .collect::<Vec<_>>()
                );
            }
        }
    }
}

#[test]
fn finite_intersection_can_return_a_unit_outside_the_common_enumeration() {
    let system = crate::procedural::UCUM;
    let common = vs(
        "http://hl7.org/fhir/ValueSet/ucum-common",
        json!([{"system":system,"concept":[{"code":"g"}]}]),
    );
    let mass = vs(
        "urn:mass",
        json!([{"system":system,"filter":[{"property":"canonical","op":"=","value":"g"}]}]),
    );
    let list = vs(
        "urn:units",
        json!([{"system":system,"concept":[{"code":"ng"},{"code":"s"},{"code":"g"}]}]),
    );
    for imports in [
        json!(["urn:mass", "urn:units"]),
        json!(["urn:units", "urn:mass"]),
    ] {
        let root = json!({"resourceType":"ValueSet","compose":{"include":[{"valueSet":imports}]}});
        let p = parameters(vec![json!({"name":"valueSet","resource":root})]);
        let cat = Arc::new(
            Catalog::load(vec![], vec![common.clone(), mass.clone(), list.clone()]).unwrap(),
        );
        let result = execute(&cat.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
        assert_eq!(codes(&result), ["ng", "g"]);
        assert_eq!(result["expansion"]["total"], 2);
    }
}

#[test]
fn imports_intersect_and_cycles_fail_with_path() {
    let a = vs(
        "urn:a",
        json!([{"system":"urn:fruit","concept":[{"code":"c"},{"code":"b"}]}]),
    );
    let b = vs(
        "urn:b",
        json!([{"system":"urn:fruit","filter":[{"property":"group","op":"=","value":"yellow"}]}]),
    );
    let i = vs("urn:i", json!([{"valueSet":["urn:a","urn:b"]}]));
    // (a filter names a property the code system defines: cs-cs.js)
    let mut fruit = base();
    fruit["property"] = json!([{"code":"group","type":"code"}]);
    let r = run(
        vec![fruit, a, b, i],
        "ValueSet",
        "expand",
        vec![part("url", "valueUri", "urn:i")],
    )
    .unwrap();
    assert_eq!(codes(&r), ["b"]);
    let cyclic = vs("urn:i", json!([{"valueSet":["urn:i"]}]));
    let error = run(
        vec![cyclic],
        "ValueSet",
        "expand",
        vec![part("url", "valueUri", "urn:i")],
    )
    .unwrap_err();
    assert!(error.message.contains("circularity pointing to urn:i"));
    assert_eq!(error.status, 400);
    let missing = vs("urn:i", json!([{"valueSet":["urn:unknown"]}]));
    let error = run(
        vec![missing],
        "ValueSet",
        "expand",
        vec![part("url", "valueUri", "urn:i")],
    )
    .unwrap_err();
    assert_eq!(
        error.message,
        "Unable to find included value set 'urn:unknown'"
    );
    let pinned = vs("urn:i", json!([{"valueSet":["urn:unknown|2"]}]));
    let error = run(
        vec![pinned],
        "ValueSet",
        "expand",
        vec![part("url", "valueUri", "urn:i")],
    )
    .unwrap_err();
    assert_eq!(
        error.message,
        "Unable to find included value set 'urn:unknown' version '2'"
    );
}

#[test]
fn localized_generic_display_applies_to_a_direct_page_without_a_supplement() {
    let fruit = vs(
        "urn:fruit-list",
        json!([{"system":"urn:fruit","concept":[
            {"code":"a"},{"code":"b","display":"Banana (listed)"}
        ]}]),
    );
    let r = run(
        vec![base(), fruit],
        "ValueSet",
        "expand",
        vec![
            part("url", "valueUri", "urn:fruit-list"),
            part("displayLanguage", "valueCode", "de"),
            part("offset", "valueInteger", 1),
            part("count", "valueInteger", 1),
        ],
    )
    .unwrap();
    assert_eq!(codes(&r), ["b"]);
    assert_eq!(r["expansion"]["contains"][0]["display"], "Banane");
}

#[test]
fn hierarchy_projection_and_lookup_use_typed_facts() {
    let fruit = vs("urn:all", json!([{"system":"urn:fruit"}]));
    let r = run(
        vec![base(), fruit],
        "ValueSet",
        "expand",
        vec![
            part("url", "valueUri", "urn:all"),
            part("property", "valueCode", "group"),
            part("includeDesignations", "valueBoolean", true),
        ],
    )
    .unwrap();
    assert_eq!(codes(&r), ["a", "d"]);
    let b = &r["expansion"]["contains"][0]["contains"][0];
    assert_eq!(b["designation"][0]["value"], "Banane");
    assert_eq!(list(b, "extension").len(), 2);
    let r = run(
        vec![base()],
        "CodeSystem",
        "lookup",
        vec![
            part("system", "valueUri", "urn:fruit"),
            part("code", "valueCode", "b"),
            part("property", "valueCode", "group"),
        ],
    )
    .unwrap();
    let facts: Vec<_> = list(&r, "parameter")
        .iter()
        .filter(|p| p["name"] == "property")
        .map(|p| p["part"][1]["valueCode"].clone())
        .collect();
    assert_eq!(facts, vec![json!("yellow"), json!("ripe")]);
}

#[test]
fn versionless_provider_still_checks_membership_and_reports_unavailable_version() {
    let cs = json!({"resourceType":"CodeSystem", "url":"urn:bench","status":"active",
        "content":"complete","caseSensitive":true,"concept":[{"code":"0","display":"Zero"},{"code":"1","display":"One"}]});
    let good = json!({"system":"urn:bench","code":"1"});
    let bad = json!({"system":"urn:bench","code":"0","version":"unknown"});
    for (codings, index, display) in [
        (json!([bad]), 0, "Zero"),
        (json!([bad, good]), 0, "Zero"),
        (json!([good, bad, bad]), 1, "One"),
    ] {
        let result = run(
            vec![],
            "ValueSet",
            "validate-code",
            vec![
                json!({"name":"valueSet","resource":vs("urn:all",json!([{"system":"urn:bench"}]))}),
                json!({"name":"tx-resource","resource":cs}),
                part(
                    "codeableConcept",
                    "valueCodeableConcept",
                    json!({"coding":codings}),
                ),
            ],
        )
        .unwrap();
        assert_eq!(arg(&result, "result"), Some(&json!(false)), "{result}");
        assert_eq!(arg(&result, "display"), Some(&json!(display)));
        assert_eq!(
            arg(&result, "x-caused-by-unknown-system"),
            Some(&json!("urn:bench|unknown"))
        );
        assert!(arg(&result, "version").is_none());
        let issues = list(resource(&result, "issues").unwrap(), "issue");
        assert_eq!(issues.len(), 2, "{result}");
        for (issue, (id, field, severity)) in issues.iter().zip([
            ("VALUESET_VALUE_MISMATCH_DEFAULT", "version", "warning"),
            ("UNKNOWN_CODESYSTEM_VERSION", "system", "error"),
        ]) {
            assert_eq!(issue["extension"][0]["valueString"], id);
            assert_eq!(
                issue["expression"][0],
                format!("CodeableConcept.coding[{index}].{field}")
            );
            assert_eq!(issue["severity"], severity);
        }
    }
}

#[test]
fn unmatched_version_errors_do_not_veto_another_member() {
    let mut cs = base();
    cs.as_object_mut().unwrap().remove("version");
    let target = vs(
        "urn:only-a",
        json!([{"system":"urn:fruit","concept":[{"code":"a"}]}]),
    );
    let validate = |bad: Value, extra: Vec<Value>| {
        let mut params = vec![
            part("url", "valueUri", "urn:only-a"),
            part(
                "codeableConcept",
                "valueCodeableConcept",
                json!({"coding":[{"system":"urn:fruit","code":"a"}, bad]}),
            ),
        ];
        params.extend(extra);
        run(
            vec![cs.clone(), target.clone()],
            "ValueSet",
            "validate-code",
            params,
        )
        .unwrap()
    };
    let result = validate(
        json!({"system":"urn:fruit","code":"b","version":"unknown"}),
        vec![],
    );
    assert_eq!(arg(&result, "result"), Some(&json!(true)), "{result}");
    assert!(arg(&result, "x-caused-by-unknown-system").is_none());
    assert!(
        list(resource(&result, "issues").unwrap(), "issue")
            .iter()
            .all(|issue| issue["severity"] != "error")
    );
    let result = validate(
        json!({"system":"urn:fruit","code":"a"}),
        vec![part("systemVersion", "valueString", "unknown")],
    );
    assert_eq!(arg(&result, "result"), Some(&json!(true)), "{result}");
    assert!(resource(&result, "issues").is_none());
}

#[test]
fn batch_local_definitions_with_equal_canonicals_are_isolated() {
    let mut params = vec![];
    for code in ["a", "a", "b", "b", "a"] {
        let mut target = vs(
            "urn:same",
            json!([{"system":"urn:fruit","concept":[{"code":code}]}]),
        );
        target["version"] = json!("1");
        let entry = parameters(vec![
            json!({"name":"valueSet","resource":target}),
            part(
                "coding",
                "valueCoding",
                json!({"system":"urn:fruit","code":"a"}),
            ),
        ]);
        params.push(json!({"name":"validation","resource":entry}));
    }
    let batch = run(vec![base()], "ValueSet", "batch-validate-code", params).unwrap();
    let results: Vec<_> = list(&batch, "parameter")
        .iter()
        .map(|p| flag(&p["resource"], "result"))
        .collect();
    assert_eq!(results, [true, true, false, false, true]);
}

#[test]
fn batch_inherited_value_set_matches_independent_validations() {
    let resources = vec![
        base(),
        vs(
            "urn:only-a",
            json!([{"system":"urn:fruit","concept":[{"code":"a"}]}]),
        ),
        vs("urn:all", json!([{"system":"urn:fruit"}])),
    ];
    let url = |v| part("url", "valueUri", v);
    let coding = |code| {
        part(
            "coding",
            "valueCoding",
            json!({"system":"urn:fruit","code":code}),
        )
    };
    let entries = [
        vec![coding("a")],
        vec![coding("b"), url("urn:all")],
        vec![
            coding("a"),
            part("useSupplement", "valueCanonical", "urn:missing"),
        ],
        vec![
            coding("b"),
            url("urn:all"),
            part("displayLanguage", "valueCode", "de"),
        ],
        vec![coding("b")],
        vec![],
        vec![
            part("system", "valueUri", "urn:fruit"),
            part("code", "valueCode", "a"),
            part("display", "valueString", "wrong"),
        ],
        vec![coding("a")],
    ];
    let mut params = vec![url("urn:only-a")];
    params.extend(
        entries
            .iter()
            .map(|entry| json!({"name":"validation","resource":parameters(entry.clone())})),
    );
    let batch = run(resources.clone(), "ValueSet", "batch-validate-code", params).unwrap();
    let output = list(&batch, "parameter");
    assert_eq!(output.len(), entries.len());
    for (mut entry, actual) in entries.into_iter().zip(output) {
        if entry.is_empty() {
            assert_eq!(actual["resource"]["resourceType"], "OperationOutcome");
            continue;
        }
        if !entry.iter().any(|p| p["name"] == "url") {
            entry.insert(0, url("urn:only-a"));
        }
        let expected = run(resources.clone(), "ValueSet", "validate-code", entry)
            .unwrap_or_else(|error| error.outcome());
        assert_eq!(actual["resource"], expected);
    }
}

#[test]
fn repeated_codings_preserve_display_diagnostic_positions() {
    let apple = json!({"system":"urn:fruit","code":"a","display":"Apple"});
    let wrong = json!({"system":"urn:fruit","code":"a","display":"Banana"});
    let cc = json!({"coding":[apple,wrong,apple,wrong]});
    let result = run(
        vec![base(), vs("urn:all", json!([{"system":"urn:fruit"}]))],
        "ValueSet",
        "validate-code",
        vec![
            part("url", "valueUri", "urn:all"),
            part("codeableConcept", "valueCodeableConcept", cc),
        ],
    )
    .unwrap();
    let text = result.to_string();
    assert!(text.contains("coding[1].display"), "{text}");
    assert!(text.contains("coding[3].display"), "{text}");
    assert!(!text.contains("coding[0].display"));
    assert!(!text.contains("coding[2].display"));
}

#[test]
fn batch_route_overrides_are_isolated_and_ordered() {
    let batch = |code: &str, extra: Vec<Value>| {
        let mut p = vec![part("code", "valueCode", code)];
        p.extend(extra);
        json!({"name":"validation","resource":parameters(p)})
    };
    let result = run(
        vec![],
        "CodeSystem",
        "batch-validate-code",
        vec![
            part("url", "valueUri", "urn:fruit"),
            batch("b", vec![json!({"name":"tx-resource","resource":base()})]),
            batch("b", vec![]),
        ],
    )
    .unwrap();
    let outcomes = list(&result, "parameter");
    assert_eq!(arg(&outcomes[0]["resource"], "result"), Some(&json!(true)));
    assert_eq!(arg(&outcomes[1]["resource"], "result"), Some(&json!(false)));
}

#[test]
fn stored_partial_pages_cannot_imply_absence() {
    // A page of an expansion is not the value set: an expansion and a validation of it are
    // refused, whatever they ask (tx/library/stored-expansion.js storedExpansionProblem)
    let partial = json!({"resourceType":"ValueSet","url":"urn:part","expansion":{"timestamp":"2025-01-01T00:00:00Z","offset":0,"total":2,"contains":[{"system":"urn:fruit","code":"b"}]}});
    for (operation, extra) in [
        ("expand", vec![]),
        ("expand", vec![part("count", "valueInteger", 10)]),
        (
            "validate-code",
            vec![
                part("system", "valueUri", "urn:fruit"),
                part("code", "valueCode", "a"),
            ],
        ),
    ] {
        let mut p = vec![part("url", "valueUri", "urn:part")];
        p.extend(extra);
        let e = run(vec![base(), partial.clone()], "ValueSet", operation, p).unwrap_err();
        assert_eq!((e.status, e.code.as_str()), (422, "not-supported"));
        assert!(
            e.has_message_id("VALUESET_STORED_EXPANSION_PARTIAL"),
            "{e:?}"
        );
        assert!(e.message.contains("(1 of 2 codes)"), "{}", e.message);
    }
}

#[test]
fn implicit_edition_and_query_shapes() {
    let implicit = |url| implicit_fhir_vs(url, "http://snomed.info/sct");
    let s = implicit("http://snomed.info/sct/123?fhir_vs=ecl/%3C%3C404684003").unwrap();
    assert_eq!(
        s["compose"]["include"][0]["version"],
        "http://snomed.info/sct/123"
    );
    assert_eq!(
        s["compose"]["include"][0]["filter"][0]["value"],
        "<<404684003"
    );
    // Empty `?fhir_vs=ecl/` and percent-encoded slash (`ecl%2F`) are not recognized as implicit
    // ValueSets so $expand emits 422 not-found (matching cs-snomed.js:5237-5247 and
    // sqlite-v2/snomed.js:794-802).
    assert!(implicit("http://snomed.info/sct?fhir_vs=ecl/").is_none());
    assert!(implicit("http://snomed.info/sct?fhir_vs=ecl/%20").is_none());
    assert!(implicit("http://snomed.info/sct?fhir_vs=ecl%2F%3C%3C404684003").is_none());
    // `?fhir_vs` is the grammar's form on its own system only
    for url in [
        "http://loinc.org?fhir_vs",
        "http://loinc.org/vs?fhir_vs=isa/LP390358-2",
        "http://www.nlm.nih.gov/research/umls/rxnorm?fhir_vs",
    ] {
        assert!(implicit(url).is_none(), "{url}");
    }
}

#[test]
fn value_sets_that_need_a_costly_set_evaluation() {
    let sct = |filter: Value| json!([{"system":"http://snomed.info/sct","filter":[filter]}]);
    let ecl = |value: &str| json!({"property":"constraint","op":"=","value":value});
    let cat = Catalog::load(
        vec![],
        vec![
            vs("urn:ecl", sct(ecl("(* : 363698007 = *) MINUS << 22298006"))),
            vs("urn:descendants", sct(ecl(" << 404684003"))),
            vs("urn:all", sct(ecl("*"))),
            vs("urn:isa", sct(json!({"property":"concept","op":"is-a","value":"404684003"}))),
            vs("urn:regex", json!([{"system":"urn:fruit","filter":[{"property":"code","op":"regex","value":"a.*"}]}])),
            vs("urn:imports", json!([{"valueSet":["urn:ecl|1"]}])),
            vs("urn:imports-imports", json!([{"valueSet":["urn:imports"]}])),
            vs("urn:imports-isa", json!([{"valueSet":["urn:isa"]}])),
        ],
    )
    .unwrap();
    for (url, costly) in [
        ("urn:ecl", true),
        ("urn:ecl|2", true),
        ("urn:descendants", false),
        ("urn:all", false),
        ("urn:isa", false),
        ("urn:regex", true),
        ("urn:imports", true),
        ("urn:imports-imports", true),
        ("urn:imports-isa", false),
        ("urn:unknown", false),
        // (a grammar value set needs an installed edition whose file states the grammar's
        // forms, `implicitValueSets`: none here)
        ("http://snomed.info/sct?fhir_vs=ecl/%3C%3C404684003", false),
        (
            "http://snomed.info/sct?fhir_vs=ecl/%3C%3C404684003%20MINUS%20%3C%3C22298006",
            false,
        ),
        ("http://snomed.info/sct?fhir_vs=isa/404684003", false),
        ("http://snomed.info/sct?fhir_vs", false),
    ] {
        assert_eq!(costly_value_set(&cat, url), costly, "{url}");
    }
}

#[test]
fn inapplicable_required_supplement_is_only_reported_when_the_walk_completes() {
    // FHIRsmith checks required supplements after the compose walk; a paged walk that stops
    // at a full page never reaches the check (tx/workers/expand.js #finishIfPageFilled).
    let layer = json!({"resourceType":"CodeSystem","url":"urn:elsewhere-names","version":"1",
        "status":"active","content":"supplement","supplements":"urn:elsewhere",
        "concept":[{"code":"b","designation":[{"language":"uz","value":"Banan"}]}]});
    let mut v = vs("urn:needs-layer", json!([{"system":"urn:fruit"}]));
    v["extension"] = json!([{"url":"http://hl7.org/fhir/StructureDefinition/valueset-supplement",
        "valueCanonical":"urn:elsewhere-names"}]);
    let expand = |extra: Vec<Value>| {
        let mut params = vec![part("url", "valueUri", "urn:needs-layer")];
        params.extend(extra);
        run(
            vec![base(), layer.clone(), v.clone()],
            "ValueSet",
            "expand",
            params,
        )
    };
    let full_page = expand(vec![part("count", "valueInteger", 1)]).unwrap();
    assert_eq!(list(&full_page["expansion"], "contains").len(), 1);
    for extra in [vec![], vec![part("count", "valueInteger", 1000)]] {
        let error = expand(extra).unwrap_err();
        assert_eq!(error.status, 422);
        assert_eq!(
            error.outcome()["issue"][0]["extension"][0]["valueString"],
            "VALUESET_SUPPLEMENT_MISSING"
        );
    }
    let error = run(
        vec![base(), layer.clone(), v.clone()],
        "ValueSet",
        "validate-code",
        vec![
            part("url", "valueUri", "urn:needs-layer"),
            part("system", "valueUri", "urn:fruit"),
            part("code", "valueCode", "b"),
        ],
    )
    .unwrap_err();
    assert_eq!(
        error.outcome()["issue"][0]["extension"][0]["valueString"],
        "VALUESET_SUPPLEMENT_MISSING"
    );
}

#[test]
fn full_page_of_a_selection_over_the_response_limit_has_no_total() {
    // FHIRsmith reports a paged expansion's total only while the selection is within the
    // response limit or the page is not full (tx/workers/expand.js #finishIfPageFilled).
    let v = vs("urn:all-fruit", json!([{"system":"urn:fruit"}]));
    let expand = |extra: Vec<Value>| {
        let mut params = vec![part("url", "valueUri", "urn:all-fruit")];
        params.extend(extra);
        run(vec![base(), v.clone()], "ValueSet", "expand", params).unwrap()
    };
    let size = expand(vec![])["expansion"]["total"].as_u64().unwrap();
    assert!(size >= 2);
    let over = expand(vec![
        part("count", "valueInteger", 1),
        part("limit", "valueInteger", size),
    ]);
    assert_eq!(list(&over["expansion"], "contains").len(), 1);
    assert!(over["expansion"].get("total").is_none());
    for extra in [
        vec![part("count", "valueInteger", 1)],
        vec![
            part("count", "valueInteger", size),
            part("limit", "valueInteger", size),
            part("offset", "valueInteger", 1),
        ],
        vec![part("count", "valueInteger", 0)],
    ] {
        assert_eq!(expand(extra)["expansion"]["total"], size);
    }
}

#[test]
fn required_supplement_contributes_filter_display_and_typed_property() {
    let layer = json!({"resourceType":"CodeSystem","url":"urn:translations","version":"2","status":"active","content":"supplement","supplements":"urn:fruit|1",
      "property":[{"code":"catalog-group","type":"Coding","uri":"urn:catalog-group"}],
      "concept":[{"code":"b","designation":[{"language":"uz","value":"Banan"}],"property":[{"code":"catalog-group","valueCoding":{"system":"urn:groups","version":"3","code":"renal","display":"Renal"}}]}]});
    let selected = |op: &str, value: &str| {
        let mut v = vs(
            "urn:layered",
            json!([{"system":"urn:fruit","filter":[{"property":"catalog-group","op":op,"value":value}]}]),
        );
        v["extension"] = json!([{"url":"http://hl7.org/fhir/StructureDefinition/valueset-supplement","valueCanonical":"urn:translations|2"}]);
        v
    };
    let r = run(
        vec![base(), layer.clone(), selected("=", "renal")],
        "ValueSet",
        "expand",
        vec![
            part("url", "valueUri", "urn:layered"),
            part("displayLanguage", "valueCode", "uz"),
            part("property", "valueCode", "catalog-group"),
            part("filter", "valueString", "Banan"),
        ],
    )
    .unwrap();
    assert_eq!(codes(&r), ["b"]);
    let b = &r["expansion"]["contains"][0];
    assert_eq!(b["display"], "Banan");
    assert_eq!(
        b["extension"][0]["extension"][1]["valueCoding"]["version"],
        "3"
    );
    assert!(list(&r["expansion"], "extension").iter().any(|e| {
        e["url"] == PROPERTY_DECL
            && list(e, "extension")
                .iter()
                .any(|v| v["valueUri"] == "urn:catalog-group")
    }));
    assert!(
        list(&r["expansion"], "parameter")
            .iter()
            .any(|p| p["name"] == "used-supplement" && p["valueUri"] == "urn:translations|2")
    );
    // A negative filter alone on a supplement property selects nothing to list: FHIRsmith
    // refuses it (tx/workers/expand.js #supplementFilterConcepts).
    for (op, value) in [("exists", "false"), ("not-in", "renal")] {
        let e = run(
            vec![base(), layer.clone(), selected(op, value)],
            "ValueSet",
            "expand",
            vec![
                part("url", "valueUri", "urn:layered"),
                part("excludeNested", "valueBoolean", true),
            ],
        )
        .unwrap_err();
        assert_eq!((e.status, e.code.as_str()), (422, "not-supported"));
        assert_eq!(
            e.message,
            format!("The filter \"catalog-group {op} {value}\" is not understood or supported")
        );
    }
    // With a filter of the code system it narrows that one.
    let mut narrowed = selected("exists", "false");
    narrowed["compose"]["include"][0]["filter"]
        .as_array_mut()
        .unwrap()
        .insert(0, json!({"property":"concept","op":"is-a","value":"a"}));
    let r = run(
        vec![base(), layer, narrowed],
        "ValueSet",
        "expand",
        vec![
            part("url", "valueUri", "urn:layered"),
            part("excludeNested", "valueBoolean", true),
        ],
    )
    .unwrap();
    assert_eq!(codes(&r), ["a", "c"]);
}

#[test]
fn imported_editions_preserve_order_and_ignore_exclusions_for_version_selection() {
    let fruit = |version: &str| {
        let mut system = base();
        system["version"] = json!(version);
        system
    };
    let child = vs("urn:child", json!([{"system":"urn:fruit","version":"2"}]));
    let mut parent = vs(
        "urn:parent",
        json!([
            {"valueSet":["urn:child"]},
            {"system":"urn:fruit","version":"1"},
            {"system":"urn:fruit","version":"2"}
        ]),
    );
    parent["compose"]["exclude"] =
        json!([{"system":"urn:fruit","version":"3","concept":[{"code":"d"}]}]);
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![fruit("1"), fruit("2"), fruit("3"), child, parent],
        )
        .unwrap(),
    );
    let params = parameters(vec![part("url", "valueUri", "urn:parent")]);
    let view = catalog.view(vec![], &params);
    let (_, node) = compose::root(&view, &params, true).unwrap();
    let included = node.included_editions();
    assert_eq!(
        included,
        [
            ("urn:fruit".to_owned(), "2".to_owned()),
            ("urn:fruit".to_owned(), "1".to_owned())
        ]
    );
    let mut all = Vec::new();
    node.editions(&mut all, true);
    assert_eq!(all.last().unwrap().1, "3");
    assert!(std::ptr::eq(included, node.included_editions()));
}

#[test]
fn infer_system_by_membership_and_report_ambiguity() {
    let v = vs(
        "urn:languages",
        json!([{"system":"urn:fruit"},{"system":"http://unitsofmeasure.org","concept":[{"code":"g"}]}]),
    );
    let r = run(
        vec![v.clone(), base()],
        "ValueSet",
        "validate-code",
        vec![
            part("url", "valueUri", "urn:languages"),
            part("inferSystem", "valueBoolean", true),
            part("code", "valueCode", "b"),
        ],
    )
    .unwrap();
    assert_eq!(arg(&r, "result"), Some(&json!(true)));
    assert_eq!(arg(&r, "system"), Some(&json!("urn:fruit")));
    let r = run(
        vec![v, base()],
        "ValueSet",
        "validate-code",
        vec![
            part("url", "valueUri", "urn:languages"),
            part("inferSystem", "valueBoolean", true),
            part("code", "valueCode", "missing"),
        ],
    )
    .unwrap();
    assert_eq!(arg(&r, "result"), Some(&json!(false)));
}

#[test]
#[ignore = "requires pinned LOINC, RxNorm and International SNOMED edition files"]
fn release_editions_match_full_lookup_oracle_and_mixed_boundaries() {
    use sha2::{Digest, Sha256};
    let dir = crate::edition::test_fixtures_dir();
    let versions = [
        "loinc-2.83-ko.db",
        "rxnorm-03022026-disp.db",
        "sct-intl-20250201-lo.db",
    ];
    let lo = "http://loinc.org";
    let sct = "http://snomed.info/sct";
    let uc = "http://unitsofmeasure.org";
    let list_vs = vs(
        "urn:loinc-list",
        json!([{"system":lo,"concept":[{"code":"100906-7"},{"code":"72287-6"}]}]),
    );
    let remove = vs(
        "urn:remove",
        json!([{"system":lo,"concept":[{"code":"72287-6"}]}]),
    );
    let common = vs(
        "http://hl7.org/fhir/ValueSet/ucum-common",
        json!([{"system":uc,"concept":[{"code":"mg"},{"code":"g"},{"code":"kg"}]}]),
    );
    let sct_filter =
        json!({"system":sct,"filter":[{"property":"concept","op":"is-a","value":"404684003"}]});
    let mut mixed = vs(
        "urn:page",
        json!([
            {"system":lo,"concept":[{"code":"72287-6"},{"code":"100150-2"}]},
            {"system":lo,"valueSet":["urn:loinc-list"],"filter":[{"property":"COMPONENT","op":"=","value":"LP14082-9"}]},
            sct_filter,{"system":uc,"filter":[{"property":"canonical","op":"=","value":"g"}]}
        ]),
    );
    mixed["compose"]["exclude"] = json!([{"valueSet":["urn:remove"]}]);
    let cat = Arc::new(
        Catalog::load(
            versions.iter().map(|s| dir.join(s)).collect(),
            vec![list_vs, remove, common, mixed],
        )
        .unwrap()
        .with_fhirsmith_expansion_order(true),
    );
    let query = |kind: &str, operation: &str, params: Vec<Value>| {
        let params = parameters(params);
        execute(&cat.view(vec![], &params), kind, operation, &params).unwrap()
    };
    // Hash the complete Parameters object, with sorted object keys and original array order.
    // Golden captures are the pinned reference LookupWorker.doLookup responses; the LOINC
    // ones since have the relationships' `description` parts (task 93, as cs-loinc.js).
    for (sys, code, default, all) in [
        (
            "http://loinc.org",
            "72287-6",
            "31604a8e96aec90c1f0562e83d016d830ba6b1664f356174c6ef76666fb74c03",
            "c18b4d993ed45314c713ec79e3c95d4ef6724d32dbf78f66b6dcd14338d56f67",
        ),
        (
            "http://www.nlm.nih.gov/research/umls/rxnorm",
            "44",
            "6c961ff92508e675627d3faa6ebcda5820e242009f5ad35b8cc04d8064d5576a",
            "312d6baef07a2af15fd73d627b80a8834e15d4f73988aa61cdc677809bd6cf71",
        ),
        (
            "http://snomed.info/sct",
            "404684003",
            "70c0d973ecf7c924575f98386f8148db45265bb64ecc816511c40f0d438faea2",
            "d716272562af3450d9a3a75cd89ca4a105f66bf23bbd447d04747bec04620aed",
        ),
    ] {
        for (wildcard, expected) in [(false, default), (true, all)] {
            let mut p = vec![
                part("system", "valueUri", sys),
                part("code", "valueCode", code),
            ];
            if wildcard {
                p.push(part("property", "valueCode", "*"))
            }
            let mut r = query("CodeSystem", "lookup", p);
            r.sort_all_objects();
            assert_eq!(
                format!("{:x}", Sha256::digest(serde_json::to_vec(&r).unwrap())),
                expected,
                "{sys} wildcard={wildcard}"
            );
        }
    }
    // Pinned International edition: independently walk active is-a edges (recursive
    // UNION on concept_link); order the root first, then descendants by ascending code.
    for (offset, count, wanted) in [
        (124413, 3, vec!["991898981000119108", "mg", "g"]),
        (1, 3, vec!["100906-7", "404684003", "109006"]),
        (124417, 5, vec![]),
        (124415, 2, vec!["g", "kg"]),
        (0, 0, vec![]),
    ] {
        let r = query(
            "ValueSet",
            "expand",
            vec![
                part("url", "valueUri", "urn:page"),
                part("offset", "valueInteger", offset),
                part("count", "valueInteger", count),
                part("excludeNested", "valueBoolean", true),
            ],
        );
        // The exclude is of a value set alone, so no page carries a total (FHIRsmith
        // tx/workers/expand.js excludeCodes: `noTotal()`).
        assert!(r["expansion"].get("total").is_none());
        assert_eq!(codes(&r), wanted);
    }
    let r = query(
        "ValueSet",
        "validate-code",
        vec![
            part("url", "valueUri", "urn:page"),
            part("system", "valueUri", uc),
            part("code", "valueCode", "ng"),
        ],
    );
    assert_eq!(arg(&r, "result"), Some(&json!(true)));
}

#[test]
#[ignore = "requires the pinned UK SNOMED edition file"]
fn union_of_native_filter_selections_pages_past_the_materialized_key_ceiling() {
    let dir = crate::edition::test_fixtures_dir();
    let sct = "http://snomed.info/sct";
    let below = |code: &str| json!({"system":sct,"filter":[{"property":"concept","op":"descendent-of","value":code}]});
    let cat = Arc::new(
        Catalog::load(
            vec![dir.join("sct-uk-20230412-lo.db")],
            vec![
                vs("urn:root", json!([below("138875005")])),
                vs("urn:union", json!([below("138875005"), below("373873005")])),
            ],
        )
        .unwrap(),
    );
    let page = |url: &str, offset: usize, count: usize| {
        let params = parameters(vec![
            part("url", "valueUri", url),
            part("offset", "valueInteger", offset),
            part("count", "valueInteger", count),
        ]);
        execute(&cat.view(vec![], &params), "ValueSet", "expand", &params).unwrap()
    };
    // Every member of the second selection is already in the first.
    let total = page("urn:root", 0, 0)["expansion"]["total"]
        .as_u64()
        .unwrap();
    assert!(total > 600_000);
    assert_eq!(page("urn:union", 0, 0)["expansion"]["total"], total);
    for offset in [0, 700_000, total as usize - 3] {
        let wanted = page("urn:root", offset, 10);
        assert!(!codes(&wanted).is_empty());
        assert_eq!(codes(&page("urn:union", offset, 10)), codes(&wanted));
    }
}

#[test]
fn complete_stored_expansion_is_independent_of_code_system_availability() {
    let v = json!({"resourceType":"ValueSet","status":"active","url":"urn:stored","expansion":{"timestamp":"2026-01-01T00:00:00Z","total":1,"contains":[{"system":"urn:remote","version":"dated","code":"one","display":"One"}]}});
    let r = run(
        vec![v.clone()],
        "ValueSet",
        "expand",
        vec![part("url", "valueUri", "urn:stored")],
    )
    .unwrap();
    assert_eq!(codes(&r), ["one"]);
    assert_eq!(r["expansion"]["contains"][0]["display"], "One");
    // validate.js:970-1002 still looks up the CodeSystem when validating against a
    // stored-expansion-only ValueSet: an unavailable CodeSystem returns result=false with
    // x-caused-by-unknown-system (when the code is in the expansion) or x-unknown-system (when not).
    for (code, marker) in [
        ("one", "x-caused-by-unknown-system"),
        ("two", "x-unknown-system"),
    ] {
        let r = run(
            vec![v.clone()],
            "ValueSet",
            "validate-code",
            vec![
                part("url", "valueUri", "urn:stored"),
                part("system", "valueUri", "urn:remote"),
                part("code", "valueCode", code),
            ],
        )
        .unwrap();
        assert_eq!(arg(&r, "result"), Some(&json!(false)));
        assert_eq!(arg(&r, marker), Some(&json!("urn:remote")));
    }
    // Stored-expansion version matching uses version format (VersionUtilities.versionSearchMatches),
    // so a SNOMED CT edition URI matches any version of that edition even when not installed.
    let sct = "http://snomed.info/sct";
    let au = "http://snomed.info/sct/32506021000036107";
    let au_ver = "http://snomed.info/sct/32506021000036107/version/20261130";
    let sct_vs = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "url": "urn:stored-sct",
        "expansion": {
            "timestamp": "2026-01-01T00:00:00Z",
            "total": 1,
            "parameter": [{"name": "used-codesystem", "valueUri": format!("{sct}|{au_ver}")}],
            "contains": [{"system": sct, "version": au_ver, "code": "22298006", "display": "Myocardial infarction"}]
        }
    });
    let ok = run(
        vec![sct_vs.clone()],
        "ValueSet",
        "expand",
        vec![
            part("url", "valueUri", "urn:stored-sct"),
            part("system-version", "valueCanonical", format!("{sct}|{au}")),
        ],
    )
    .unwrap();
    assert_eq!(codes(&ok), ["22298006"]);
    let wrong = run(
        vec![sct_vs],
        "ValueSet",
        "expand",
        vec![
            part("url", "valueUri", "urn:stored-sct"),
            part(
                "system-version",
                "valueCanonical",
                format!("{sct}|http://snomed.info/sct/900000000000207008"),
            ),
        ],
    )
    .unwrap_err();
    assert_eq!(wrong.status, 422);
    assert!(wrong.has_message_id("VALUESET_STORED_EXPANSION_VERSION"));
}

#[test]
fn validation_defers_unavailable_system_until_a_coding_needs_it() {
    let mix = vs(
        "urn:mixed",
        json!([{"system":"urn:uninstalled"},{"system":"urn:fruit"}]),
    );
    let resources = vec![base(), mix];
    let query = |sys: &str| {
        run(
            resources.clone(),
            "ValueSet",
            "validate-code",
            vec![
                part("url", "valueUri", "urn:mixed"),
                part("system", "valueUri", sys),
                part("code", "valueCode", "b"),
            ],
        )
    };
    let known = query("urn:fruit").unwrap();
    assert_eq!(arg(&known, "result"), Some(&json!(true)));
    let unknown = query("urn:uninstalled").unwrap();
    assert_eq!(
        arg(&unknown, "x-caused-by-unknown-system"),
        Some(&json!("urn:uninstalled"))
    );
    assert!(arg(&unknown, "issues").is_some());
    assert!(
        run(
            resources,
            "ValueSet",
            "expand",
            vec![part("url", "valueUri", "urn:mixed")]
        )
        .is_err()
    );
}

#[test]
fn single_edition_expansion_reports_version_in_dependencies_and_collisions_in_rows() {
    let mut v2 = base();
    v2["version"] = "2".into();
    let single = vs(
        "urn:single",
        json!([{"system":"urn:fruit","version":"1","concept":[{"code":"b"}]}]),
    );
    let mixed = vs(
        "urn:mixed",
        json!([{"system":"urn:fruit","version":"1","concept":[{"code":"b"}]},{"system":"urn:fruit","version":"2","concept":[{"code":"b"}]}]),
    );
    for (v, expected) in [(single, vec![None]), (mixed, vec![Some("2"), Some("1")])] {
        let r = run(
            vec![base(), v2.clone()],
            "ValueSet",
            "expand",
            vec![
                json!({"name":"valueSet","resource":v}),
                part("offset", "valueInteger", 0),
                part("count", "valueInteger", 5),
            ],
        )
        .unwrap();
        let actual: Vec<_> = list(&r["expansion"], "contains")
            .iter()
            .map(|row| field(row, "version"))
            .collect();
        assert_eq!(actual, expected);
        assert!(
            list(&r["expansion"], "parameter")
                .iter()
                .any(|p| p["name"] == "used-codesystem" && p["valueUri"] == "urn:fruit|1")
        );
    }
}

#[test]
fn cold_disjoint_page_crosses_arbitrary_boundaries_with_projection() {
    let make = |url: &str, count: usize| json!({"resourceType":"CodeSystem","url":url,"version":"one","content":"complete","concept":(0..count).map(|i|json!({"code":format!("k{i}"),"display":format!("{url} {i}")})).collect::<Vec<_>>()});
    for lengths in [[0, 5, 3], [9, 1, 7]] {
        let mut loaded = vec![];
        let mut includes = vec![];
        let mut expected = vec![];
        for (n, len) in lengths.into_iter().enumerate() {
            let system = format!("urn:segment-{n}");
            loaded.push(make(&system, len));
            includes.push(json!({"system":system}));
            for i in 0..len {
                expected.push(json!({"system":system,"code":format!("k{i}"),"display":format!("{system} {i}")}))
            }
        }
        loaded.push(vs("urn:segments", includes.into()));
        for (offset, count) in [(8, 3), (4, 2), (18, 3), (0, 0), (9, 1), (0, 5)] {
            let r = run(
                loaded.clone(),
                "ValueSet",
                "expand",
                vec![
                    part("url", "valueUri", "urn:segments"),
                    part("offset", "valueInteger", offset),
                    part("count", "valueInteger", count),
                    part("excludeNested", "valueBoolean", true),
                ],
            )
            .unwrap();
            assert_eq!(r["expansion"]["total"], expected.len());
            assert_eq!(
                list(&r["expansion"], "contains"),
                expected
                    .iter()
                    .skip(offset as usize)
                    .take(count as usize)
                    .cloned()
                    .collect::<Vec<_>>()
            );
        }
    }
}

#[test]
fn r4_expansion_preserves_typed_status_and_meaningful_failure_details() {
    let mut f = base();
    f["concept"][0]["property"] = json!([{"code":"status","valueCode":"retired"}]);
    let v = vs(
        "urn:retired",
        json!([{"system":"urn:fruit","concept":[{"code":"a"}]}]),
    );
    let r = run(
        vec![f, v],
        "ValueSet",
        "expand",
        vec![part("url", "valueUri", "urn:retired")],
    )
    .unwrap();
    let e = &r["expansion"];
    assert_eq!(
        e["extension"],
        json!([{"url":PROPERTY_DECL,"extension":[{"url":"code","valueCode":"status"},{"url":"uri","valueUri":"http://hl7.org/fhir/concept-properties#status"}]}])
    );
    assert_eq!(
        e["contains"][0]["extension"],
        json!([{"url":PROPERTY_VALUE,"extension":[{"url":"code","valueCode":"status"},{"url":"value","valueCode":"retired"}]}])
    );
    for (s, id) in [
        ("urn:unknown", "UNKNOWN_CODESYSTEM_EXP"),
        ("urn:ietf:bcp:13", "CODESYSTEM_NOT_ENUMERABLE"),
    ] {
        let v = vs("urn:all", json!([{"system":s}]));
        let err = run(
            vec![v],
            "ValueSet",
            "expand",
            vec![part("url", "valueUri", "urn:all")],
        )
        .unwrap_err();
        assert_eq!(err.status, 422);
        let issue = &err.outcome()["issue"][0];
        assert_eq!(
            issue["details"]["coding"][0]["system"],
            "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type"
        );
        assert_eq!(issue["extension"][0]["valueString"], id);
        assert!(issue["diagnostics"].is_null());
    }
}

#[test]
fn localized_text_filter_agrees_across_compose_drivers() {
    let concepts = json!([
        {"code":"a","display":"Red apple","designation":[{"language":"es","value":"Manzana roja"}]},
        {"code":"b","display":"Yellow apple","designation":[{"language":"es","value":"Manzana amarilla"},{"language":"es","value":"Ciruela roja"}]}
    ]);
    let system = json!({"resourceType":"CodeSystem","url":"urn:fruit","version":"1","content":"complete","language":"en","concept":concepts});
    let native = vs("urn:whole", json!([{"system":"urn:fruit"}]));
    let explicit = vs(
        "urn:list",
        json!([{"system":"urn:fruit","concept":[{"code":"a"},{"code":"b"}]}]),
    );
    let mut stored_rows = concepts.clone();
    for row in stored_rows.as_array_mut().unwrap() {
        row["system"] = json!("urn:fruit");
        row["version"] = json!("1");
    }
    let stored = json!({"resourceType":"ValueSet","url":"urn:stored","language":"en","status":"active","expansion":{"total":2,"contains":stored_rows}});
    let imported = vs("urn:imported", json!([{"valueSet":["urn:stored"]}]));
    let resources = vec![system, native, explicit, stored, imported];
    // (the stored expansion is in English, its value set's language: a request that prefers
    // another language is refused rather than answered from it, also through an import)
    for (language, query, expected) in [
        ("es-MX", "manz roj", vec!["a"]),
        ("en", "manzana", vec![]),
        ("es", "anz", vec![]),
        ("en", "red app", vec!["a"]),
        ("es", "apple", vec![]),
        ("es;q=0.1,en;q=0.9", "apple", vec!["a", "b"]),
        ("ja,es;q=0.5", "manzana", vec!["a", "b"]),
        ("ja", "apple", vec!["a", "b"]),
        ("es;q=0,en;q=0.5", "manzana", vec![]),
    ] {
        let english = matches!(language, "en" | "es;q=0.1,en;q=0.9" | "es;q=0,en;q=0.5");
        for url in ["urn:whole", "urn:list", "urn:stored", "urn:imported"] {
            let result = run(
                resources.clone(),
                "ValueSet",
                "expand",
                vec![
                    part("url", "valueUri", url),
                    part("displayLanguage", "valueCode", language),
                    part("filter", "valueString", query),
                ],
            );
            if !english && matches!(url, "urn:stored" | "urn:imported") {
                let e = result.expect_err(url);
                assert!(
                    e.has_message_id("VALUESET_STORED_EXPANSION_PARAMETER"),
                    "{url} ({language}): {e:?}"
                );
                continue;
            }
            assert_eq!(
                codes(&result.unwrap()),
                expected,
                "{url} with {query} ({language})"
            );
        }
    }
}

#[test]
fn translated_display_with_the_same_label_keeps_the_base_designation() {
    let system = "urn:places";
    let preferred = json!({"system":"http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra",
        "code":"preferredForLanguage","display":"Preferred For Language"});
    let result = run(
        vec![
            json!({"resourceType":"CodeSystem","url":system,"content":"complete","language":"en",
                "concept":[{"code":"AI","display":"Anguilla","designation":[
                    {"language":"en","value":"Anguilla","use":preferred},
                    {"language":"fr","value":"Anguilla","use":preferred}
                ]}]
            }),
            vs("urn:selection", json!([{"system":system}])),
        ],
        "ValueSet",
        "expand",
        vec![
            part("url", "valueUri", "urn:selection"),
            part("displayLanguage", "valueCode", "en;q=0.1,fr;q=0.9"),
            part("includeDesignations", "valueBoolean", true),
        ],
    )
    .unwrap();
    assert_eq!(result["expansion"]["contains"][0]["display"], "Anguilla");
    assert_eq!(
        result["expansion"]["contains"][0]["designation"],
        json!([{"language":"en","value":"Anguilla","use":preferred}])
    );
}

#[test]
fn validation_of_metadata_only_valueset_and_uri_valued_media_parameter() {
    let metadata = json!({"resourceType":"ValueSet","url":"urn:catalogue-only"});
    let result = run(
        vec![],
        "ValueSet",
        "validate-code",
        vec![
            json!({"name":"valueSet","resource":metadata}),
            part(
                "coding",
                "valueCoding",
                json!({"system":"urn:uninstalled","code":"sample"}),
            ),
            part("valueset-membership-only", "valueBoolean", true),
        ],
    )
    .unwrap();
    assert_eq!(arg(&result, "result"), Some(&json!(false)));
    assert!(arg(&result, "version").is_none());
    assert_eq!(
        arg(&result, "message"),
        Some(&json!(
            "The provided code 'urn:uninstalled#sample' is not in the value set 'urn:catalogue-only'"
        ))
    );
    // a URI-valued parameter is quoted (RFC 9110 section 8.3.1: a token has no `:` or `/`)
    let media = "application/fhir+json;profile=\"https://example.org/x#anchor\";charset=UTF-8";
    let whole = vs("urn:media", json!([{"system":crate::procedural::MIME}]));
    let validate = |media: &str| {
        run(
            vec![whole.clone()],
            "ValueSet",
            "validate-code",
            vec![
                part("url", "valueUri", "urn:media"),
                part("code", "valueCode", media),
                part("inferSystem", "valueBoolean", true),
            ],
        )
        .unwrap()
    };
    let result = validate(media);
    assert_eq!(arg(&result, "result"), Some(&json!(true)));
    assert_eq!(
        arg(&result, "normalized-code"),
        Some(&json!(
            "application/fhir+json; charset=utf-8; profile=\"https://example.org/x#anchor\""
        ))
    );
    // unquoted, it is not a media type: no system is inferred for it
    let unquoted = validate(&media.replace('"', ""));
    assert_eq!(arg(&unquoted, "result"), Some(&json!(false)));
}

#[test]
fn rfc3986_finite_selection_and_open_membership() {
    let system = crate::procedural::URI;
    let whole = vs("urn:uris", json!([{"system":system}]));
    let listed = vs(
        "urn:listed",
        json!([{"system":system,"concept":[{"code":"urn:X","display":"Identifier"},{"code":"urn:x","display":"Second"}]}]),
    );
    let expanded = run(
        vec![listed],
        "ValueSet",
        "expand",
        vec![
            part("url", "valueUri", "urn:listed"),
            part("offset", "valueInteger", 1),
            part("count", "valueInteger", 1),
        ],
    )
    .unwrap();
    assert_eq!(expanded["expansion"]["total"], 2);
    assert_eq!(codes(&expanded), ["urn:x"]);
    assert_eq!(expanded["expansion"]["contains"][0]["display"], "Second");
    assert!(expanded["expansion"]["extension"].is_null());
    for count in [0, 1, 50] {
        let err = run(
            vec![whole.clone()],
            "ValueSet",
            "expand",
            vec![
                part("url", "valueUri", "urn:uris"),
                part("count", "valueInteger", count),
            ],
        )
        .unwrap_err();
        assert_eq!(err.status, 422);
        assert!(
            err.outcome()
                .to_string()
                .contains("CODESYSTEM_NOT_ENUMERABLE")
        );
    }
    for operation in ["lookup", "validate-code"] {
        let mut params = vec![
            part("system", "valueUri", system),
            part("code", "valueCode", "arbitrary literal"),
            part("displayLanguage", "valueCode", "en"),
        ];
        if operation == "validate-code" {
            params.push(part("display", "valueString", "unverified label"));
        }
        let r = run(vec![], "CodeSystem", operation, params).unwrap();
        assert!(arg(&r, "version").is_none());
        if operation == "lookup" {
            assert_eq!(arg(&r, "name"), Some(&json!("Internal URI services")));
            assert_eq!(arg(&r, "display"), Some(&json!("arbitrary literal")));
            assert!(arg(&r, "warning").is_some());
        } else {
            assert_eq!(arg(&r, "result"), Some(&json!(true)));
            assert!(arg(&r, "display").is_none() && arg(&r, "issues").is_none());
        }
    }
}

#[test]
fn rfc3986_versionless_lookup_applies_supplement_displays() {
    let uri = crate::procedural::URI;
    let base = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let layer = json!({"resourceType":"CodeSystem","url":"urn:uri-names","status":"active","language":"en","content":"supplement","supplements":uri,"concept":[{"code":"urn:test","display":"Test identifier","designation":[{"language":"fr","value":"Identifiant"}]}]});
    let params = parameters(vec![
        part("useSupplement", "valueCanonical", "urn:uri-names"),
        part("system", "valueUri", uri),
        part("code", "valueCode", "urn:test"),
    ]);
    let view = base.view(vec![layer], &params);
    let name = execute(&view, "CodeSystem", "lookup", &params).unwrap();
    assert_eq!(arg(&name, "display"), Some(&json!("Test identifier")));
    assert_eq!(arg(&name, "used-supplement"), Some(&json!("urn:uri-names")));
    assert!(view.lookup(uri, None, "").unwrap().is_none());
    assert!(view.version(uri, Some("unknown")).is_err());
    assert!(
        view.matches(
            uri,
            None,
            "urn:test",
            &[json!({"property":"concept","op":"is-a","value":"urn:test"})]
        )
        .is_err()
    );
}

#[test]
fn subsumption_uses_transitive_multiple_parents_and_binds_codings() {
    let sys = "urn:taxonomy";
    let cs = json!({"resourceType":"CodeSystem","url":sys,"version":"v1","content":"complete","caseSensitive":false,"hierarchyMeaning":"is-a","property":[{"code":"broader","uri":"http://hl7.org/fhir/concept-properties#parent","type":"code"}],"concept":[{"code":"root","concept":[{"code":"branch"}]},{"code":"second"},{"code":"leaf","property":[{"code":"broader","valueCode":"branch"},{"code":"subsumedBy","valueCode":"second"}]}]});
    let catalog = Arc::new(Catalog::load(vec![], vec![cs]).unwrap());
    let params = |a: &str, b: &str| {
        parameters(vec![
            part("system", "valueUri", sys),
            part("codeA", "valueCode", a),
            part("codeB", "valueCode", b),
        ])
    };
    let view = catalog.view(vec![], &params("root", "leaf"));
    for (a, b, expected) in [
        ("root", "leaf", "subsumes"),
        ("leaf", "second", "subsumed-by"),
        ("branch", "second", "not-subsumed"),
        ("leaf", "LEAF", "equivalent"),
    ] {
        let result = execute(&view, "CodeSystem", "subsumes", &params(a, b)).unwrap();
        assert_eq!(result["parameter"][0]["valueCode"], expected);
    }
    let e = execute(&view, "CodeSystem", "subsumes", &params("absent", "absent")).unwrap_err();
    assert_eq!(e.status, 404);
    let mixed = parameters(vec![
        part(
            "codingA",
            "valueCoding",
            json!({"system":sys,"code":"leaf"}),
        ),
        part(
            "codingB",
            "valueCoding",
            json!({"system":"urn:other","code":"leaf"}),
        ),
    ]);
    assert_eq!(
        execute(&view, "CodeSystem", "subsumes", &mixed)
            .unwrap_err()
            .status,
        400
    );
}

#[test]
fn expand_projects_requested_definition_and_inherits_designation_language() {
    let mut cs = base();
    cs["language"] = json!("fr");
    let concept = &mut cs["concept"][0];
    concept["definition"] = json!("A definition");
    concept["designation"] = json!([{"value":"Pomme"},{"language":"de","value":"Apfel"}]);
    let target = vs(
        "urn:definitions",
        json!([{"system":"urn:fruit","concept":[{"code":"a"}]}]),
    );
    let expand = |property| {
        run(
            vec![cs.clone(), target.clone()],
            "ValueSet",
            "expand",
            vec![
                part("url", "valueUri", "urn:definitions"),
                part("property", "valueCode", property),
                part("includeDefinition", "valueBoolean", false),
                part("includeDesignations", "valueBoolean", true),
            ],
        )
        .unwrap()
    };
    let out = expand("definition");
    let row = &out["expansion"]["contains"][0];
    assert_eq!(
        row["designation"],
        json!([{"language":"fr","value":"Pomme"},{"language":"de","value":"Apfel"}])
    );
    assert!(
        row["extension"][0]["extension"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["url"] == "value" && p["valueString"] == "A definition")
    );
    assert!(
        out["expansion"]["extension"][0]["extension"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["valueUri"] == "http://hl7.org/fhir/concept-properties#definition")
    );
    let wildcard = expand("*");
    assert!(
        !list(&wildcard["expansion"]["contains"][0], "extension")
            .iter()
            .flat_map(|e| list(e, "extension"))
            .any(|p| p["valueCode"] == "definition")
    );
}

#[test]
fn wildcard_resolves_highest_matching_scoped_release_by_complete_component() {
    let versioned = |version| {
        let mut cs = base();
        cs["version"] = json!(version);
        cs
    };
    let cat = Arc::new(Catalog::load(vec![], vec![versioned("1.12.0")]).unwrap());
    let view = cat.view(
        vec![versioned("1.1.0"), versioned("1.10.0"), versioned("10.1.0")],
        &parameters(vec![]),
    );
    let resolve = |v| view.resolve("CodeSystem", "urn:fruit", Some(v));
    assert_eq!(resolve("1.x.x").unwrap()["version"], "1.10.0");
    assert_eq!(resolve("10.x.x").unwrap()["version"], "10.1.0");
    assert!(resolve("1").is_none());
    assert!(resolve("2.x.x").is_none());
}

#[test]
fn expansion_version_rules_report_only_criteria_used_for_selection() {
    let system = "urn:test:edition";
    let canonical = "urn:test:editions";
    // (supplied code systems: an installed one answers its exact version only, so version
    // patterns select among supplied ones: worker.js findInAdditionalResources)
    let systems = [
        json!({"resourceType":"CodeSystem","url":system,"version":"1.0.0","versionAlgorithmString":"semver",
            "content":"complete","concept":[{"code":"old"}]}),
        json!({"resourceType":"CodeSystem","url":system,"version":"1.2.0","versionAlgorithmString":"semver",
            "content":"complete","concept":[{"code":"new"}]}),
    ];
    let resources = vec![
        json!({"resourceType":"ValueSet","url":canonical,"version":"2.0.0","compose":{"include":[
            {"system":system,"version":"1.2.0"}]}}),
        json!({"resourceType":"ValueSet","url":canonical,"version":"1.0.0","compose":{"include":[
            {"system":system}]}}),
    ];
    let query = |requested: &str, rule: &'static str, criterion: &str| {
        run(
            resources.clone(),
            "ValueSet",
            "expand",
            vec![
                part("url", "valueUri", requested),
                part(rule, "valueCanonical", format!("{system}|{criterion}")),
                json!({"name":"tx-resource","resource":systems[0]}),
                json!({"name":"tx-resource","resource":systems[1]}),
            ],
        )
    };
    let fixed = query(canonical, "system-version", "1.0.0").unwrap();
    assert_eq!(fixed["version"], "2.0.0");
    assert_eq!(codes(&fixed), ["new"]);
    assert!(arg(&fixed["expansion"], "system-version").is_none());
    let forced = query(canonical, "force-system-version", "1.0.x").unwrap();
    assert_eq!(forced["version"], "2.0.0");
    assert_eq!(codes(&forced), ["old"]);
    assert_eq!(
        arg(&forced["expansion"], "force-system-version"),
        Some(&json!("urn:test:edition|1.0.x"))
    );
    // The applied rule is echoed after the code system it selected.
    let names: Vec<&str> = list(&forced["expansion"], "parameter")
        .iter()
        .filter_map(|p| p["name"].as_str())
        .filter(|n| matches!(*n, "used-codesystem" | "force-system-version"))
        .collect();
    assert_eq!(names, ["used-codesystem", "force-system-version"]);
    // A check does not choose the version of a versionless include: the default (1.2.0)
    // is used, and fails the check (worker.js determineVersionBase, December 2026).
    let versionless =
        query("urn:test:editions|1.0.0", "check-system-version", "1.0.x").unwrap_err();
    assert_eq!(versionless.status, 400);
    assert_eq!(
        versionless.message,
        "The version '1.2.0' is not allowed for system 'urn:test:edition': required to be '1.0.x' by a version-check parameter"
    );
    let conflict = query(canonical, "check-system-version", "1.0.x").unwrap_err();
    assert_eq!(conflict.status, 400);
    assert_eq!(conflict.code, "exception");
}

#[test]
fn default_to_latest_version_does_not_change_the_version_chosen() {
    // FHIRsmith parses the parameter (tx/params.js) and no worker reads it: an unversioned
    // request gets the most recent loaded CodeSystem with or without it.
    let system = "urn:test:latest";
    let version = |v: &str, display: &str| {
        json!({"resourceType":"CodeSystem","url":system,"version":v,
            "content":"complete","concept":[{"code":"a","display":display}]})
    };
    for resources in [
        vec![version("1.0.0", "Old"), version("2.0.0", "New")],
        vec![version("2.0.0", "New"), version("1.0.0", "Old")],
    ] {
        let answers: Vec<_> = [None, Some(true), Some(false)]
            .into_iter()
            .map(|flag| {
                let mut params = vec![
                    part("url", "valueUri", system),
                    part("code", "valueCode", "a"),
                ];
                params.extend(flag.map(|f| part("default-to-latest-version", "valueBoolean", f)));
                run(resources.clone(), "CodeSystem", "validate-code", params).unwrap()
            })
            .collect();
        assert_eq!(arg(&answers[0], "version"), Some(&json!("2.0.0")));
        assert_eq!(arg(&answers[0], "display"), Some(&json!("New")));
        assert_eq!(answers[0], answers[1]);
        assert_eq!(answers[0], answers[2]);
    }
}

#[test]
fn expansion_refuses_a_system_that_embeds_a_version_the_include_does_not_state() {
    // FHIRsmith: tx/provider.js getCodeSystemProvider throws "Version inconsistent" when
    // the system carries |version and the version beside it (empty when absent) differs.
    let system = "urn:test:embedded";
    let resources = vec![
        json!({"resourceType":"CodeSystem","url":system,"version":"2.7",
        "content":"complete","concept":[{"code":"a","display":"A"}]}),
    ];
    let expand = |include: Value| {
        run(
            resources.clone(),
            "ValueSet",
            "expand",
            vec![
                json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[include]}}}),
            ],
        )
    };
    for (include, other) in [
        (json!({"system":"urn:test:embedded|2.7"}), ""),
        (
            json!({"system":"urn:test:embedded|2.7","version":"2.6"}),
            "2.6",
        ),
    ] {
        let error = expand(include).unwrap_err();
        assert_eq!(error.status, 422);
        assert_eq!(
            error.outcome()["issue"][0],
            json!({"severity":"error","code":"processing",
                "details":{"text":format!("Version inconsistent in urn:test:embedded|2.7: 2.7 vs {other}"),
                    "coding":[{"system":"http://hl7.org/fhir/tools/CodeSystem/tx-issue-type","code":"invalid-data"}]},
                "diagnostics":format!("Version inconsistent in urn:test:embedded|2.7: 2.7 vs {other}")})
        );
    }
    let plain = expand(json!({"system":system,"version":"2.7"})).unwrap();
    assert_eq!(plain["expansion"]["contains"][0]["code"], "a");
}

#[test]
fn validation_selects_newest_eligible_edition_and_keeps_value_set_binding() {
    let system = "urn:test:overloads";
    let resources = vec![
        json!({"resourceType":"CodeSystem","url":system,"version":"1.0.0",
            "content":"complete","concept":[{"code":"a","display":"Original"}]}),
        json!({"resourceType":"CodeSystem","url":system,"version":"2.0.0",
            "content":"complete","concept":[{"code":"a","display":"Revision"}]}),
    ];
    let check = |include: Value, coding: Value, expected| {
        let result = run(resources.clone(), "ValueSet", "validate-code", vec![
            part("coding", "valueCoding", coding),
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","compose":{"include":include}}}),
        ]).unwrap();
        assert_eq!(arg(&result, "result"), Some(&json!(true)));
        assert_eq!(arg(&result, "version"), Some(&json!(expected)));
    };
    let both = json!([{"system":system,"version":"1.0.0"},{"system":system,"version":"2.0.0"}]);
    check(both.clone(), json!({"system":system,"code":"a"}), "2.0.0");
    check(
        both,
        json!({"system":system,"code":"a","display":"Original"}),
        "1.0.0",
    );
    check(
        json!([
            {"system":system,"version":"1.0.0","concept":[{"code":"a"}]},
            {"system":system,"version":"2.0.0","concept":[{"code":"b"}]}
        ]),
        json!({"system":system,"code":"a"}),
        "1.0.0",
    );
}

#[test]
fn edition_overlap_merges_before_paging_and_excludes_by_shared_identity() {
    let system = "urn:test:overlapping-editions";
    let resources = vec![
        json!({"resourceType":"CodeSystem","url":system,"version":"1.0.0","content":"complete",
            "concept":[{"code":"a","display":"a old"},{"code":"b"}]}),
        json!({"resourceType":"CodeSystem","url":system,"version":"2.0.0","content":"complete",
            "concept":[{"code":"a","display":"a new"},{"code":"c"}]}),
    ];
    let request = |includes: Value, excludes: Value| {
        json!({"name":"valueSet","resource":{"resourceType":"ValueSet","compose":{
            "include":includes,"exclude":excludes
        }}})
    };
    let versions = json!([{"system":system,"version":"1.0.0"},{"system":system,"version":"2.0.0"}]);
    let both = request(versions.clone(), json!([]));
    let merged = run(
        resources.clone(),
        "ValueSet",
        "expand",
        vec![
            both.clone(),
            part("versionsMatch", "valueBoolean", true),
            part("count", "valueInteger", 1),
        ],
    )
    .unwrap();
    assert_eq!(merged["expansion"]["total"], 3);
    assert_eq!(merged["expansion"]["contains"][0]["display"], "a new");
    let separate = run(resources.clone(), "ValueSet", "expand", vec![both]).unwrap();
    assert_eq!(separate["expansion"]["total"], 4);
    let subtract = request(json!([versions[1].clone()]), json!([versions[0].clone()]));
    let expanded = run(
        resources.clone(),
        "ValueSet",
        "expand",
        vec![subtract.clone()],
    )
    .unwrap();
    assert_eq!(codes(&expanded), ["c"]);
    let validate = run(
        resources,
        "ValueSet",
        "validate-code",
        vec![
            subtract,
            part("coding", "valueCoding", json!({"system":system,"code":"a"})),
        ],
    )
    .unwrap();
    assert_eq!(arg(&validate, "result"), Some(&json!(false)));
}

#[test]
fn validation_does_not_infer_through_an_unavailable_code_system() {
    let set = vs(
        "urn:test:incomplete-inference",
        json!([
            {"system":"urn:fruit"},
            {"system":"urn:test:unavailable"}
        ]),
    );
    let failure = run(
        vec![base(), set],
        "ValueSet",
        "validate-code",
        vec![
            part("url", "valueUri", "urn:test:incomplete-inference"),
            part("code", "valueCode", "b"),
            part("inferSystem", "valueBoolean", true),
        ],
    )
    .unwrap_err();
    assert_eq!(failure.status, 422);
    assert_eq!(
        failure.outcome()["issue"][0]["extension"][0]["valueString"],
        "UNABLE_TO_INFER_CODESYSTEM_UNKNOWN_SYSTEM"
    );
}

#[test]
fn unknown_fragment_code_preserves_explicit_valueset_exclusions() {
    let mut cs = base();
    cs["content"] = json!("fragment");
    let mut target = vs("urn:partial", json!([{"system":"urn:fruit"}]));
    target["compose"]["exclude"] = json!([{"system":"urn:fruit","concept":[{"code":"excluded"}]}]);
    let validate = |code| {
        run(
            vec![cs.clone(), target.clone()],
            "ValueSet",
            "validate-code",
            vec![
                part("url", "valueUri", "urn:partial"),
                part("system", "valueUri", "urn:fruit"),
                part("code", "valueCode", code),
            ],
        )
        .unwrap()
    };
    for (code, valid) in [("unseen", true), ("excluded", false)] {
        let result = validate(code);
        assert_eq!(arg(&result, "result"), Some(&json!(valid)));
        let issues = list(arg(&result, "issues").unwrap(), "issue");
        assert!(issues.iter().any(|issue| issue["severity"] == "warning"
            && issue["extension"][0]["valueString"] == "UNKNOWN_CODE_IN_FRAGMENT"));
    }
}

#[test]
fn expansion_warns_once_for_the_selected_draft_release() {
    let mut draft = base();
    draft["status"] = json!("draft");
    let mut active = base();
    active["version"] = json!("2");
    active["status"] = json!("active");
    for (version, expected) in [("1", vec!["urn:fruit|1"]), ("2", vec![])] {
        let clause = json!({"system":"urn:fruit","version":version});
        let request = vs("urn:selection", json!([clause, clause]));
        let expanded = run(
            vec![draft.clone(), active.clone(), request],
            "ValueSet",
            "expand",
            vec![part("url", "valueUri", "urn:selection")],
        )
        .unwrap();
        let warnings: Vec<_> = list(&expanded["expansion"], "parameter")
            .iter()
            .filter(|p| p["name"] == "warning-draft")
            .filter_map(|p| field(p, "valueUri"))
            .collect();
        assert_eq!(warnings, expected);
    }
}

#[test]
fn stored_hierarchy_uses_parent_occurrences_across_systems_and_versions() {
    let mut roots = Vec::new();
    for (system, version, child) in [
        ("urn:a", "1", "x"),
        ("urn:a", "2", "y"),
        ("urn:b", "2", "z"),
        ("urn:b", "2", "w"),
    ] {
        roots.push(
            json!({"system":system,"version":version,"code":"p","contains":[{"code":child}]}),
        );
    }
    let vs = json!({"resourceType":"ValueSet","status":"active","expansion":{"total":8,"contains":roots}});
    // (its active codes, which are expanded from the stored rows; asked nothing, it is
    // returned as stored)
    let result = run(
        vec![],
        "ValueSet",
        "expand",
        vec![
            json!({"name":"valueSet","resource":vs}),
            part("activeOnly", "valueBoolean", true),
        ],
    )
    .unwrap();
    let rows = list(&result["expansion"], "contains");
    assert_eq!(rows.len(), 4);
    for (i, child) in ["x", "y", "z", "w"].iter().enumerate() {
        assert_eq!(rows[i]["code"], "p");
        assert_eq!(rows[i]["contains"][0]["code"], *child);
        assert_eq!(rows[i]["contains"][0]["system"], rows[i]["system"]);
        assert_eq!(rows[i]["contains"][0]["version"], rows[i]["version"]);
    }
}

#[test]
fn supplement_selection_provenance_is_independent_of_page_hydration() {
    let layer = json!({"resourceType":"CodeSystem","url":"urn:layer","version":"3","status":"active","content":"supplement","supplements":"urn:fruit|1","property":[{"code":"catalog-group","type":"code"}],"concept":[{"code":"b","designation":[{"language":"en","value":"rareword"}],"property":[{"code":"catalog-group","valueCode":"renal"}]}]});
    let other = json!({"resourceType":"CodeSystem","url":"urn:other","status":"active","content":"complete","concept":[{"code":"x","display":"rareword"}]});
    for by_text in [false, true] {
        let mut clause = json!({"system":"urn:fruit"});
        if !by_text {
            clause["filter"] = json!([{"property":"catalog-group","op":"=","value":"renal"}]);
        }
        let mix = vs("urn:test:mix", json!([clause,{"system":"urn:other"}]));
        let resources = vec![base(), layer.clone(), other.clone(), mix];
        for (offset, count, expected) in [
            (0, 2, vec!["b", "x"]),
            (1, 1, vec!["x"]),
            (2, 1, vec![]),
            (0, 0, vec![]),
        ] {
            let mut params = vec![
                part("url", "valueUri", "urn:test:mix"),
                part("offset", "valueInteger", offset),
                part("count", "valueInteger", count),
                part("useSupplement", "valueCanonical", "urn:layer|3"),
            ];
            if by_text {
                params.push(part("filter", "valueString", "rareword"));
            }
            let result = run(resources.clone(), "ValueSet", "expand", params).unwrap();
            // a text filter over whole code systems reports a total only for count=0
            if by_text && count != 0 {
                assert!(result["expansion"].get("total").is_none());
            } else {
                assert_eq!(result["expansion"]["total"], 2);
            }
            assert_eq!(codes(&result), expected);
            let used: Vec<_> = list(&result["expansion"], "parameter")
                .iter()
                .filter(|p| p["name"] == "used-supplement")
                .collect();
            assert_eq!(used.len(), 1, "{result}");
            assert_eq!(used[0]["valueUri"], "urn:layer|3");
        }
    }
}

fn packaged(resources: Vec<(&str, Value)>) -> Arc<Catalog> {
    let installed = resources
        .into_iter()
        .map(|(package, r)| {
            Arc::new(
                crate::Indexed::installed(r, None)
                    .unwrap()
                    .from_package(Some(package)),
            )
        })
        .collect();
    Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .bind_resources(installed),
    )
}
fn moved_code_system(version: Option<&str>, display: &str) -> Value {
    let mut cs = json!({"resourceType":"CodeSystem","id":"moved","url":"urn:moved","content":"complete","caseSensitive":true,"concept":[{"code":"a","display":display}]});
    if let Some(version) = version {
        cs["version"] = version.into();
    }
    cs
}

#[test]
fn terminology_package_code_system_is_the_default_over_a_core_package_copy() {
    let user = vs("urn:user", json!([{"system":"urn:moved"}]));
    for core_first in [true, false] {
        let mut resources = vec![
            ("hl7.fhir.r4.core", moved_code_system(Some("4.0.1"), "Core")),
            (
                "hl7.terminology.r4",
                moved_code_system(Some("1.0.1"), "Tho"),
            ),
        ];
        if !core_first {
            resources.reverse();
        }
        resources.push(("example.ig", user.clone()));
        let cat = packaged(resources);
        let validate = |version: Option<&str>| {
            let mut p = vec![
                part("url", "valueUri", "urn:moved"),
                part("code", "valueCode", "a"),
            ];
            if let Some(version) = version {
                p.push(part("version", "valueString", version));
            }
            let p = parameters(p);
            execute(&cat.view(vec![], &p), "CodeSystem", "validate-code", &p).unwrap()
        };
        // No version: the terminology package's copy, although 4.0.1 is the later version.
        let default = validate(None);
        assert_eq!(arg(&default, "version"), Some(&json!("1.0.1")), "{default}");
        assert_eq!(arg(&default, "display"), Some(&json!("Tho")));
        // Each copy answers a request that names its version.
        assert_eq!(
            arg(&validate(Some("4.0.1")), "display"),
            Some(&json!("Core"))
        );
        assert_eq!(
            arg(&validate(Some("1.0.1")), "display"),
            Some(&json!("Tho"))
        );
        // A value set that includes the system without a version expands the default.
        let p = parameters(vec![part("url", "valueUri", "urn:user")]);
        let expansion = execute(&cat.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
        assert_eq!(expansion["expansion"]["contains"][0]["display"], "Tho");
        // Both copies stay listed, with different ids.
        let (total, rows) =
            cat.view(vec![], &Value::Null)
                .rest_page("CodeSystem", None, 0, 10, |r| r["url"] == "urn:moved");
        assert_eq!(total, 2);
        assert_ne!(rows[0]["id"], rows[1]["id"]);
    }
    // Without a terminology package the usual latest-version rule applies.
    let cat = packaged(vec![
        ("hl7.fhir.r4.core", moved_code_system(Some("4.0.1"), "Core")),
        ("example.ig", moved_code_system(Some("1.0.1"), "Other")),
    ]);
    let p = parameters(vec![
        part("url", "valueUri", "urn:moved"),
        part("code", "valueCode", "a"),
    ]);
    let r = execute(&cat.view(vec![], &p), "CodeSystem", "validate-code", &p).unwrap();
    assert_eq!(arg(&r, "version"), Some(&json!("4.0.1")));
    // A core copy with no version cannot be named, so it is not listed either.
    let cat = packaged(vec![
        ("hl7.fhir.r4.core", moved_code_system(None, "Core")),
        (
            "hl7.terminology.r4",
            moved_code_system(Some("1.0.0"), "Tho"),
        ),
    ]);
    let (total, rows) = cat
        .view(vec![], &Value::Null)
        .rest_page("CodeSystem", None, 0, 10, |r| r["url"] == "urn:moved");
    assert_eq!((total, &rows[0]["version"]), (1, &json!("1.0.0")));
    let listed = cat.view(vec![], &Value::Null).systems();
    let moved = listed.iter().find(|s| s["uri"] == "urn:moved").unwrap();
    assert_eq!(moved["version"], json!([{"code":"1.0.0","isDefault":true}]));
}

fn moved_value_set(version: &str, code: &str) -> Value {
    json!({"resourceType":"ValueSet","id":"moved-vs","url":"urn:moved-vs","version":version,"status":"active",
        "compose":{"include":[{"system":"urn:fruit","concept":[{"code":code}]}]}})
}
fn moved_value_sets() -> Arc<Catalog> {
    packaged(vec![
        ("example.ig", base()),
        ("hl7.fhir.r4.core", moved_value_set("4.0.1", "a")),
        ("hl7.terminology.r4", moved_value_set("1.0.1", "d")),
    ])
}

#[test]
fn terminology_package_value_set_is_the_default_over_a_core_package_copy() {
    let cat = moved_value_sets();
    let expand = |version: Option<&str>| {
        let mut p = vec![part("url", "valueUri", "urn:moved-vs")];
        if let Some(version) = version {
            p.push(part("valueSetVersion", "valueString", version));
        }
        let p = parameters(p);
        let r = execute(&cat.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
        (
            r["version"].clone(),
            r["expansion"]["contains"][0]["code"].clone(),
        )
    };
    assert_eq!(expand(None), (json!("1.0.1"), json!("d")));
    assert_eq!(expand(Some("1.0.1")), (json!("1.0.1"), json!("d")));
    assert_eq!(expand(Some("4.0.1")), (json!("4.0.1"), json!("a")));
    let validate = |version: Option<&str>, code: &str| {
        let mut p = vec![
            part("url", "valueUri", "urn:moved-vs"),
            part("system", "valueUri", "urn:fruit"),
            part("code", "valueCode", code),
        ];
        if let Some(version) = version {
            p.push(part("valueSetVersion", "valueString", version));
        }
        let p = parameters(p);
        let r = execute(&cat.view(vec![], &p), "ValueSet", "validate-code", &p).unwrap();
        arg(&r, "result").cloned()
    };
    assert_eq!(validate(None, "d"), Some(json!(true)));
    assert_eq!(validate(None, "a"), Some(json!(false)));
    assert_eq!(validate(Some("4.0.1"), "a"), Some(json!(true)));
}

#[test]
fn core_package_value_set_shadowed_by_the_terminology_package_is_not_listed() {
    let cat = moved_value_sets();
    let view = cat.view(vec![], &Value::Null);
    let (total, rows) = view.rest_page("ValueSet", None, 0, 10, |r| r["url"] == "urn:moved-vs");
    assert_eq!((total, &rows[0]["version"]), (1, &json!("1.0.1")));
    assert_eq!(rows[0]["id"], "moved-vs");
    // The core copy has no id to read it by, but still expands when its version is named.
    let (total, _) = view.rest_page("ValueSet", None, 0, 10, |r| r["version"] == "4.0.1");
    assert_eq!(total, 0);
    let p = parameters(vec![
        part("url", "valueUri", "urn:moved-vs"),
        part("valueSetVersion", "valueString", "4.0.1"),
    ]);
    let r = execute(&cat.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
    assert_eq!(r["expansion"]["contains"][0]["code"], "a");
}

#[test]
#[ignore = "requires the pinned LOINC 2.82 edition file"]
fn implicit_loinc_value_set_carries_the_edition_version() {
    let dir = crate::edition::test_fixtures_dir();
    let cat = Arc::new(Catalog::load(vec![dir.join("loinc-2.82.db")], vec![]).unwrap());
    let expand = |extra: Vec<Value>| {
        let mut parts = vec![part("url", "valueUri", "http://loinc.org/vs")];
        parts.extend(extra);
        let params = parameters(parts);
        execute(&cat.view(vec![], &params), "ValueSet", "expand", &params)
    };
    for extra in [vec![], vec![part("valueSetVersion", "valueString", "2.82")]] {
        let mut parts = vec![part("count", "valueInteger", 2)];
        parts.extend(extra);
        let page = expand(parts).unwrap();
        assert_eq!(page["url"], "http://loinc.org/vs");
        assert_eq!(page["version"], "2.82");
        assert_eq!(page["name"], "LOINC Value Set - all LOINC codes");
        assert_eq!(page["experimental"], false);
        // (dated when it is made: sqlite-v2/provider.js _templateValueSet)
        assert!(
            page["date"].as_str().is_some_and(|d| d.ends_with('Z')),
            "{page}"
        );
        assert_eq!(codes(&page).len(), 2);
    }
    // The count refusal names the versioned value set; the one that stops at the limit while
    // filtering does not.
    let whole = expand(vec![]).unwrap_err();
    assert_eq!(whole.code, "too-costly");
    assert!(
        whole.message.starts_with(
            "The value set 'http://loinc.org/vs|2.82' expansion has 252207 codes, which is too many"
        ),
        "{}",
        whole.message
    );
    let filtered = expand(vec![part("filter", "valueString", "of")]).unwrap_err();
    assert_eq!(
        filtered.message,
        "The value set 'http://loinc.org/vs' expansion has too many codes to produce (>10000)"
    );
    // FHIRsmith has no such value set for an edition it has not loaded.
    let other = expand(vec![part("valueSetVersion", "valueString", "2.81")]).unwrap_err();
    assert_eq!(other.code, "not-found");
}

#[test]
fn compare_reasons_from_definitions_and_falls_back_to_expansions() {
    let isa = |url: &str, code: &str| {
        vs(
            url,
            json!([{"system":"urn:fruit","filter":[{"property":"concept","op":"is-a","value":code}]}]),
        )
    };
    let compare = |this: Value, other: Value| {
        let r = run(
            vec![base()],
            "ValueSet",
            "compare",
            vec![
                json!({"name":"thisValueSet","resource":this}),
                json!({"name":"otherValueSet","resource":other}),
                part("diagnostics", "valueBoolean", true),
            ],
        )
        .unwrap();
        let get = |name: &str| arg(&r, name).cloned();
        (
            get("result"),
            get("performed-expansion"),
            get("common-codes"),
        )
    };
    // is-a a subsumes is-a b: decided from the filters
    let (result, expanded, _) = compare(isa("urn:a", "a"), isa("urn:b", "b"));
    assert_eq!(result, Some(json!("superset")));
    assert_eq!(expanded, Some(json!(false)));
    // a filter against a list needs the expansions
    let list = vs(
        "urn:l",
        json!([{"system":"urn:fruit","concept":[{"code":"b"},{"code":"c"}]}]),
    );
    let (result, expanded, common) = compare(isa("urn:b", "b"), list);
    assert_eq!(result, Some(json!("subset")));
    assert_eq!(expanded, Some(json!(true)));
    assert_eq!(common, Some(json!("b")));
    // unrelated branches of a single hierarchy share nothing
    let (result, expanded, _) = compare(isa("urn:a", "a"), isa("urn:d", "d"));
    assert_eq!(result, Some(json!("disjoint")));
    assert_eq!(expanded, Some(json!(false)));
}

#[test]
fn errors_name_a_tx_issue_type_and_unknown_display_languages_are_refused() {
    let lookup = |params: Vec<Value>| run(vec![base()], "CodeSystem", "lookup", params);
    let unknown = lookup(vec![
        part("system", "valueUri", "urn:nope"),
        part("code", "valueCode", "a"),
    ])
    .unwrap_err();
    assert_eq!(
        unknown.outcome()["issue"][0]["details"]["coding"][0]["code"],
        "not-found"
    );
    let language = |tag: &str| {
        lookup(vec![
            part("system", "valueUri", "urn:fruit"),
            part("code", "valueCode", "a"),
            part("displayLanguage", "valueCode", tag),
        ])
    };
    let refused = language("zz").unwrap_err();
    assert_eq!(refused.status, 400);
    assert_eq!(
        refused.outcome()["issue"][0]["extension"][0]["valueString"],
        "INVALID_DISPLAY_NAME"
    );
    assert!(language("de").is_ok());
    let missing = run(
        vec![base()],
        "ValueSet",
        "expand",
        vec![part("url", "valueUri", "urn:no-such-vs")],
    )
    .unwrap_err();
    assert_eq!(missing.message, "ValueSet not found: urn:no-such-vs");
    assert!(missing.outcome()["issue"][0].get("extension").is_none());
    // the message repeated as diagnostics (FHIRsmith operation-outcome.js buildIssue)
    assert_eq!(
        missing.outcome()["issue"][0]["diagnostics"],
        "ValueSet not found: urn:no-such-vs"
    );
}

#[test]
fn versioned_coding_of_an_unknown_system_the_value_set_includes() {
    let input = vs("urn:unknown-vs", json!([{"system":"urn:nowhere"}]));
    let r = run(
        vec![input],
        "ValueSet",
        "validate-code",
        vec![
            part("url", "valueUri", "urn:unknown-vs"),
            part(
                "coding",
                "valueCoding",
                json!({"system":"urn:nowhere","version":"1.0","code":"x"}),
            ),
        ],
    )
    .unwrap();
    let issue = &arg(&r, "issues").unwrap()["issue"][0];
    assert_eq!(issue["extension"][0]["valueString"], "UNKNOWN_CODESYSTEM");
    assert_eq!(
        string(&r, "message"),
        Some(
            "A definition for CodeSystem 'urn:nowhere' could not be found, so the code cannot be validated; \
             A definition for CodeSystem 'urn:nowhere' version '1.0' could not be found, so the code cannot be validated. \
             No versions of this code system are known"
        )
    );
}

#[test]
fn supplement_with_the_code_system_url_is_warned_about() {
    let supplement = json!({"resourceType":"CodeSystem","url":"urn:fruit","version":"2","content":"supplement",
        "supplements":"urn:fruit","concept":[{"code":"a","designation":[{"language":"da","value":"Æble"}]}]});
    let input = vs(
        "urn:fruit-vs",
        json!([{"system":"urn:fruit","version":"1","concept":[{"code":"a"}]}]),
    );
    let expansion = run(
        vec![base(), input],
        "ValueSet",
        "expand",
        vec![
            part("url", "valueUri", "urn:fruit-vs"),
            json!({"name":"tx-resource","resource":supplement}),
            part("useSupplement", "valueCanonical", "urn:fruit|2"),
            part("displayLanguage", "valueCode", "da"),
        ],
    )
    .unwrap();
    assert_eq!(
        expansion["contained"][0]["issue"][0]["extension"][0]["valueString"],
        "CODESYSTEM_CS_SUPP_SAME_URL"
    );
    assert_eq!(
        expansion["expansion"]["extension"][0]["valueReference"]["reference"],
        "#oo1"
    );
}

#[test]
fn include_version_that_exists_only_as_a_supplement() {
    let supplement = json!({"resourceType":"CodeSystem","url":"urn:fruit","version":"2","content":"supplement",
        "supplements":"urn:fruit","concept":[{"code":"a","designation":[{"language":"da","value":"Æble"}]}]});
    let input = vs(
        "urn:fruit-vs2",
        json!([{"system":"urn:fruit","version":"2","concept":[{"code":"a"}]}]),
    );
    let r = run(
        vec![base(), supplement, input],
        "ValueSet",
        "validate-code",
        vec![
            part("url", "valueUri", "urn:fruit-vs2"),
            part(
                "coding",
                "valueCoding",
                json!({"system":"urn:fruit","version":"2","code":"a"}),
            ),
        ],
    )
    .unwrap();
    // FHIRsmith reports the supplement and the unknown version, and does not look the code up
    assert_eq!(arg(&r, "result"), Some(&json!(false)));
    assert_eq!(string(&r, "version"), Some("2"));
    assert!(arg(&r, "display").is_none());
    let ids: Vec<_> = list(arg(&r, "issues").unwrap(), "issue")
        .iter()
        .map(|i| i["extension"][0]["valueString"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["CODESYSTEM_CS_NO_SUPPLEMENT", "UNKNOWN_CODESYSTEM_VERSION"]
    );
    assert_eq!(
        string(&r, "message"),
        Some(
            "A definition for CodeSystem 'urn:fruit' version '2' could not be found, so the code cannot be validated. \
             Valid versions: 1; CodeSystem urn:fruit|2 is a supplement, so can't be used as a value in Coding.system"
        )
    );
}

/// `$expand` of value sets naming codes urn:fruit does not have, with the manifest's
/// `errors_for_invalid_codes` off (the default) and on (FHIRsmith
/// `modules.tx.errorsForInvalidCodes`, tx/workers/expand.js `#unknownCode`).
#[test]
fn unknown_codes_in_an_expansion_follow_errors_for_invalid_codes() {
    let expand = |errors: bool, resources: Vec<Value>, url: &str| {
        let cat = Arc::new(
            Catalog::load(vec![], resources)
                .unwrap()
                .with_errors_for_invalid_codes(errors),
        );
        let params = parameters(vec![part("url", "valueUri", url)]);
        execute(&cat.view(vec![], &params), "ValueSet", "expand", &params)
    };
    let warnings = |r: &Value| -> Vec<(String, String)> {
        r["expansion"]["extension"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["url"] == "http://hl7.org/fhir/StructureDefinition/expansion-issue")
            .flat_map(|e| {
                let reference = e["valueReference"]["reference"]
                    .as_str()
                    .unwrap()
                    .trim_start_matches('#');
                let oo = list(r, "contained")
                    .iter()
                    .find(|c| c["id"] == reference)
                    .unwrap();
                list(oo, "issue").iter().map(|i| {
                    assert_eq!(i["severity"], "warning");
                    assert_eq!(i["code"], "code-invalid");
                    (
                        i["extension"][0]["valueString"]
                            .as_str()
                            .unwrap()
                            .to_owned(),
                        i["details"]["text"].as_str().unwrap().to_owned(),
                    )
                })
            })
            .collect()
    };
    let listed = |code: &str, cs: &str| {
        (
            "VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE".to_owned(),
            format!(
                "The value set includes the code '{code}', which is not in the code system '{cs}', so it is not in the expansion"
            ),
        )
    };
    let filtered = |filter: &str, cs: &str| {
        (
            "VALUESET_EXPANSION_FILTER_UNKNOWN_CODE".to_owned(),
            format!(
                "The value set include filter '{filter}' refers to a code that is not in the code system '{cs}', so the filter matches no codes"
            ),
        )
    };
    let import = vs(
        "urn:import",
        json!([{"system":"urn:fruit","concept":[{"code":"d"},{"code":"x4"}]}]),
    );
    let mixed = vs(
        "urn:mixed",
        json!([
            {"system":"urn:fruit","concept":[{"code":"a"},{"code":"x1"}]},
            {"system":"urn:fruit","filter":[{"property":"concept","op":"is-a","value":"x2"}]},
            {"system":"urn:fruit","filter":[{"property":"concept","op":"in","value":"c, x3"}]},
            {"system":"urn:fruit","filter":[{"property":"concept","op":"=","value":"x5"}]},
            {"system":"urn:fruit","concept":[{"code":"x1"}]},
            {"valueSet":["urn:import"]}
        ]),
    );
    let resources = vec![base(), import.clone(), mixed.clone()];
    let answer = expand(false, resources.clone(), "urn:mixed").unwrap();
    assert_eq!(codes(&answer), ["a", "d"]);
    assert_eq!(
        warnings(&answer),
        [
            listed("x1", "urn:fruit|1"),
            filtered("concept is-a x2", "urn:fruit|1"),
            filtered("concept in c, x3", "urn:fruit|1"),
            filtered("concept = x5", "urn:fruit|1"),
            listed("x4", "urn:fruit|1"),
        ]
    );

    // With the setting each of them alone fails the expansion.
    let one = |include: Value| {
        let url = "urn:one";
        let e = expand(true, vec![base(), import.clone(), vs(url, include)], url).unwrap_err();
        assert_eq!(e.status, 422);
        assert_eq!(e.code, "code-invalid");
        (
            e.outcome()["issue"][0]["extension"][0]["valueString"]
                .as_str()
                .unwrap()
                .to_owned(),
            e.message,
        )
    };
    let error = |(id, text): (String, String)| {
        (
            format!("{id}_ERROR"),
            text.replace(
                ", so it is not in the expansion",
                ", so the value set can't be expanded",
            )
            .replace(
                ", so the filter matches no codes",
                ", so the value set can't be expanded",
            ),
        )
    };
    assert_eq!(
        one(json!([{"system":"urn:fruit","concept":[{"code":"a"},{"code":"x1"}]}])),
        error(listed("x1", "urn:fruit|1"))
    );
    for (op, value) in [
        ("is-a", "x2"),
        ("descendent-of", "x2"),
        ("child-of", "x2"),
        ("descendent-leaf", "x2"),
        ("generalizes", "x2"),
        ("=", "x2"),
        ("in", "a,x2"),
    ] {
        assert_eq!(
            one(
                json!([{"system":"urn:fruit","filter":[{"property":"concept","op":op,"value":value}]}])
            ),
            error(filtered(&format!("concept {op} {value}"), "urn:fruit|1"))
        );
    }
    assert_eq!(
        one(json!([{"valueSet":["urn:import"]}])),
        error(listed("x4", "urn:fruit|1"))
    );

    // An exclude naming an unknown code excludes nothing, and is not reported.
    let mut excluding = vs(
        "urn:excluding",
        json!([{"system":"urn:fruit","concept":[{"code":"a"}]}]),
    );
    excluding["compose"]["exclude"] =
        json!([{"system":"urn:fruit","filter":[{"property":"concept","op":"is-a","value":"x2"}]}]);
    let answer = expand(false, vec![base(), excluding.clone()], "urn:excluding").unwrap();
    assert_eq!(codes(&answer), ["a"]);
    assert!(answer["expansion"]["extension"].is_null());
    assert_eq!(
        expand(true, vec![base(), excluding], "urn:excluding")
            .unwrap_err()
            .status,
        422
    );

    // A fragment may have the code elsewhere: only ever a warning. An unversioned code
    // system is named by its url alone.
    let mut fragment = base();
    fragment["content"] = json!("fragment");
    fragment.as_object_mut().unwrap().remove("version");
    for errors in [false, true] {
        let answer = expand(
            errors,
            vec![fragment.clone(), mixed.clone(), import.clone()],
            "urn:mixed",
        )
        .unwrap();
        assert_eq!(codes(&answer), ["a", "d"]);
        assert_eq!(
            warnings(&answer),
            [
                listed("x1", "urn:fruit"),
                filtered("concept is-a x2", "urn:fruit"),
                filtered("concept in c, x3", "urn:fruit"),
                filtered("concept = x5", "urn:fruit"),
                listed("x4", "urn:fruit"),
            ]
        );
    }
}

/// `$validate-code` against a value set naming unknown codes answers the same with
/// `errors_for_invalid_codes` on and off: the value set is not valid.
#[test]
fn errors_for_invalid_codes_leaves_validation_alone() {
    let target = vs(
        "urn:invalid",
        json!([
            {"system":"urn:fruit","concept":[{"code":"a"},{"code":"x1"}]},
            {"system":"urn:fruit","filter":[{"property":"concept","op":"is-a","value":"x2"}]}
        ]),
    );
    let validate = |errors: bool| {
        let cat = Arc::new(
            Catalog::load(vec![], vec![base(), target.clone()])
                .unwrap()
                .with_errors_for_invalid_codes(errors),
        );
        let params = parameters(vec![
            part("url", "valueUri", "urn:invalid"),
            part("system", "valueUri", "urn:fruit"),
            part("code", "valueCode", "yyyy"),
        ]);
        execute(
            &cat.view(vec![], &params),
            "ValueSet",
            "validate-code",
            &params,
        )
        .unwrap()
    };
    let off = validate(false);
    assert_eq!(off, validate(true));
    assert!(list(arg(&off, "issues").unwrap(), "issue").iter().any(|i| {
        i["details"]["text"]
            .as_str()
            .is_some_and(|t| t.starts_with("The value set 'urn:invalid' is not valid"))
    }));
}

/// An include that lists codes and has filters selects both: the listed codes and the
/// codes the filters select, each limited by the include's imports (FHIRsmith
/// tx/workers/expand.js includeCodes and excludeCodes, tx/workers/validate.js
/// checkConceptSet). A filter on an unknown code drops only the filter half.
#[test]
fn listed_codes_and_filters_in_one_include_are_a_union() {
    let expand = |resources: Vec<Value>, url: &str| {
        let mut r = run(
            resources,
            "ValueSet",
            "expand",
            vec![part("url", "valueUri", url)],
        )
        .unwrap();
        let mut found: Vec<String> = codes(&r).into_iter().map(str::to_owned).collect();
        found.sort();
        r["expansion"]["contains"] = json!(null);
        (found, r)
    };
    let validate = |resources: Vec<Value>, url: &str, code: &str| {
        let r = run(
            resources,
            "ValueSet",
            "validate-code",
            vec![
                part("url", "valueUri", url),
                part("system", "valueUri", "urn:fruit"),
                part("code", "valueCode", code),
            ],
        )
        .unwrap();
        let invalid: Vec<String> = arg(&r, "issues")
            .map(|oo| {
                list(oo, "issue")
                    .iter()
                    .filter(|i| {
                        i["extension"][0]["valueString"] == "VALUESET_INVALID_FOR_VALIDATION"
                    })
                    .map(|i| i["details"]["text"].as_str().unwrap().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        (arg(&r, "result").unwrap() == &json!(true), invalid)
    };
    let both = vs(
        "urn:both",
        json!([{"system":"urn:fruit","concept":[{"code":"d"}],"filter":[{"property":"concept","op":"is-a","value":"a"}]}]),
    );
    let r = vec![base(), both];
    assert_eq!(expand(r.clone(), "urn:both").0, ["a", "b", "c", "d"]);
    for (code, member) in [("d", true), ("b", true), ("a", true)] {
        assert_eq!(validate(r.clone(), "urn:both", code).0, member, "{code}");
    }

    // The import limits both halves.
    let limited = vs(
        "urn:limited",
        json!([{"system":"urn:fruit","concept":[{"code":"d"},{"code":"c"}],"filter":[{"property":"concept","op":"is-a","value":"a"}],"valueSet":["urn:limit"]}]),
    );
    let limit = vs(
        "urn:limit",
        json!([{"system":"urn:fruit","concept":[{"code":"c"},{"code":"b"}]}]),
    );
    assert_eq!(
        expand(vec![base(), limited, limit], "urn:limited").0,
        ["b", "c"]
    );

    // An exclude removes both.
    let mut excluding = vs("urn:excluding", json!([{"system":"urn:fruit"}]));
    excluding["compose"]["exclude"] = json!([{"system":"urn:fruit","concept":[{"code":"d"}],"filter":[{"property":"concept","op":"is-a","value":"b"}]}]);
    let r = vec![base(), excluding];
    assert_eq!(expand(r.clone(), "urn:excluding").0, ["a", "c"]);
    assert!(!validate(r.clone(), "urn:excluding", "d").0);
    assert!(validate(r, "urn:excluding", "c").0);

    // A filter on an unknown code: the listed codes stay, with both warnings.
    let unknown = vs(
        "urn:unknown",
        json!([{"system":"urn:fruit","concept":[{"code":"d"},{"code":"x1"}],"filter":[{"property":"concept","op":"is-a","value":"x2"}]}]),
    );
    let r = vec![base(), unknown];
    let (found, answer) = expand(r.clone(), "urn:unknown");
    assert_eq!(found, ["d"]);
    let ids: Vec<_> = list(&answer, "contained")
        .iter()
        .flat_map(|oo| list(oo, "issue"))
        .map(|i| i["extension"][0]["valueString"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE",
            "VALUESET_EXPANSION_FILTER_UNKNOWN_CODE"
        ]
    );
    assert_eq!(validate(r.clone(), "urn:unknown", "d"), (true, vec![]));
    // A code not in it: the value set is not valid, for each unknown code, listed first.
    let (member, invalid) = validate(r, "urn:unknown", "a");
    assert!(!member);
    assert_eq!(
        invalid,
        [
            "The value set 'urn:unknown' is not valid: The value set includes the code 'x1', which is not in the code system 'urn:fruit|1'",
            "The value set 'urn:unknown' is not valid: The value set include filter 'concept is-a x2' refers to a code that is not in the code system 'urn:fruit|1'",
        ]
    );
}

#[test]
fn used_parameters_name_every_include_and_exclude_excludes_first() {
    // FHIRsmith (tx/workers/expand.js) expands the excludes, then the includes, and each
    // with a system adds `used-codesystem` before it imports value sets or looks at its
    // filters or codes: an include or exclude that selects nothing because a filter names
    // an unknown code, or because every code it lists is unknown, is still reported.
    let veg = json!({"resourceType":"CodeSystem","url":"urn:veg","version":"2","content":"complete","concept":[{"code":"p"},{"code":"q"}]});
    let inner = vs(
        "urn:inner",
        json!([{"system":"urn:fruit","concept":[{"code":"b"}]}]),
    );
    let used = |include: Value, exclude: Value| -> Vec<(String, String)> {
        let mut v = vs("urn:used", include);
        v["compose"]["exclude"] = exclude;
        let r = run(
            vec![base(), veg.clone(), inner.clone(), v],
            "ValueSet",
            "expand",
            vec![part("url", "valueUri", "urn:used")],
        )
        .unwrap();
        list(&r["expansion"], "parameter")
            .iter()
            .filter(|p| p["name"].as_str().unwrap().starts_with("used-"))
            .map(|p| {
                (
                    p["name"].as_str().unwrap().to_owned(),
                    p["valueUri"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let p = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    let unknown_isa = json!([{"property":"concept","op":"is-a","value":"x1"}]);
    // The filter's code is unknown: the include is dropped but reported, with its import.
    assert_eq!(
        used(
            json!([{"system":"urn:veg","concept":[{"code":"p"}]},
                   {"system":"urn:fruit","filter":unknown_isa,"valueSet":["urn:inner"]}]),
            json!(null)
        ),
        [
            p("used-codesystem", "urn:veg|2"),
            p("used-codesystem", "urn:fruit|1"),
            p("used-valueset", "urn:inner"),
        ]
    );
    // Every listed code unknown.
    assert_eq!(
        used(
            json!([{"system":"urn:fruit","concept":[{"code":"x1"},{"code":"x2"}]}]),
            json!(null)
        ),
        [p("used-codesystem", "urn:fruit|1")]
    );
    // Excludes come first, a dropped one too.
    assert_eq!(
        used(
            json!([{"system":"urn:veg"}]),
            json!([{"system":"urn:fruit","filter":unknown_isa}])
        ),
        [
            p("used-codesystem", "urn:fruit|1"),
            p("used-codesystem", "urn:veg|2")
        ]
    );
    assert_eq!(
        used(
            json!([{"system":"urn:veg"}]),
            json!([{"system":"urn:fruit","concept":[{"code":"a"}]}])
        ),
        [
            p("used-codesystem", "urn:fruit|1"),
            p("used-codesystem", "urn:veg|2")
        ]
    );
}

#[test]
fn unknown_system_the_include_pins_a_version_of() {
    // The include's version is the one looked for (FHIRsmith validate.js determineVersion),
    // whether the coding states none or the same one: the issue names that version.
    let input = vs(
        "urn:pinned-vs",
        json!([{"system":"urn:nowhere","version":"2019-07-02","concept":[{"code":"x"}]}]),
    );
    for coding in [
        json!({"system":"urn:nowhere","code":"x"}),
        json!({"system":"urn:nowhere","version":"2019-07-02","code":"x"}),
    ] {
        let r = run(
            vec![input.clone()],
            "ValueSet",
            "validate-code",
            vec![
                part("url", "valueUri", "urn:pinned-vs"),
                part("coding", "valueCoding", coding),
            ],
        )
        .unwrap();
        let issue = &arg(&r, "issues").unwrap()["issue"][0];
        assert_eq!(
            issue["extension"][0]["valueString"],
            "UNKNOWN_CODESYSTEM_VERSION_NONE"
        );
        let text = "A definition for CodeSystem 'urn:nowhere' version '2019-07-02' could not be found, so the code cannot be validated. No versions of this code system are known";
        assert_eq!(issue["details"]["text"], text);
        assert_eq!(string(&r, "message"), Some(text));
    }
}

#[test]
fn uzbek_loinc_pack_applies_unnamed_as_fhirsmith_hard_codes_it() {
    // FHIRsmith treats this one url as a global supplement whatever its extensions say
    // (tx/library/codesystem.js isGlobalSupplement); any other lang-pack needs naming.
    let pack = |url: &str| {
        json!({"resourceType":"CodeSystem","url":url,"version":"1","status":"active","content":"supplement",
            "supplements":"urn:fruit","extension":[{"url":"http://hl7.org/fhir/StructureDefinition/codesystem-supplement-type","valueCode":"lang-pack"}],
            "concept":[{"code":"d","designation":[{"language":"uz","value":"Xurmo"}]}]})
    };
    let display = |url: &str| {
        let r = run(
            vec![base(), pack(url)],
            "CodeSystem",
            "lookup",
            vec![
                part("system", "valueUri", "urn:fruit"),
                part("code", "valueCode", "d"),
                part("displayLanguage", "valueCode", "uz"),
            ],
        )
        .unwrap();
        string(&r, "display").map(str::to_owned)
    };
    assert_eq!(
        display("https://terminology.dhp.uz/fhir/CodeSystem/loinc-supplement-uz").as_deref(),
        Some("Xurmo")
    );
    assert_eq!(display("urn:other-pack").as_deref(), Some("Date"));
}

#[test]
fn batch_entries_do_not_inherit_a_top_level_use_supplement() {
    // FHIRsmith passes only its listed globals on to a batch's entries
    // (tx/workers/batch-validate.js valueSetGlobalNames): useSupplement is not one.
    let layer = json!({"resourceType":"CodeSystem","url":"urn:review","version":"1","status":"active","content":"supplement",
        "supplements":"urn:fruit","property":[{"code":"x-review","type":"code"}],
        "concept":[{"code":"b","property":[{"code":"x-review","valueCode":"draft"}]}]});
    let draft = json!({"resourceType":"ValueSet","status":"active","compose":{"include":[
        {"system":"urn:fruit","filter":[{"property":"x-review","op":"=","value":"draft"}]}]}});
    let entry = |extra: Vec<Value>| {
        let mut p = vec![json!({"name":"coding","valueCoding":{"system":"urn:fruit","code":"b"}})];
        p.extend(extra);
        json!({"name":"validation","resource":parameters(p)})
    };
    let result = run(
        vec![base(), layer],
        "ValueSet",
        "batch-validate-code",
        vec![
            json!({"name":"valueSet","resource":draft}),
            part("useSupplement", "valueCanonical", "urn:review"),
            entry(vec![]),
            entry(vec![part("useSupplement", "valueCanonical", "urn:review")]),
        ],
    )
    .unwrap();
    let outcomes = list(&result, "parameter");
    assert_eq!(arg(&outcomes[0]["resource"], "result"), None);
    assert_eq!(outcomes[0]["resource"]["resourceType"], "OperationOutcome");
    assert_eq!(arg(&outcomes[1]["resource"], "result"), Some(&json!(true)));
}

#[test]
fn a_named_supplement_is_used_by_every_page_with_a_code_of_its_system() {
    // FHIRsmith reports every non-global supplement in use for each included code's code
    // system (tx/workers/expand.js includeCode), whether or not the supplement has the code;
    // a global one only when it gives a display or designation.
    let named = json!({"resourceType":"CodeSystem","url":"urn:named","version":"1","status":"active","content":"supplement",
        "supplements":"urn:fruit","concept":[{"code":"b","designation":[{"language":"nl","value":"Banaan"}]}]});
    let used = |count: i64| {
        let r = run(
            vec![base(), named.clone()],
            "ValueSet",
            "expand",
            vec![
                json!({"name":"valueSet","resource":vs("urn:x", json!([{"system":"urn:fruit","concept":[{"code":"a"},{"code":"d"}]}]))}),
                part("count", "valueInteger", count),
                part("useSupplement", "valueCanonical", "urn:named"),
            ],
        )
        .unwrap();
        list(&r["expansion"], "parameter")
            .iter()
            .filter(|p| p["name"] == "used-supplement")
            .map(|p| p["valueUri"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(used(1), ["urn:named|1"]);
}

/// FHIRsmith nests a filtered code system resource whatever the text filter, also over two
/// includes and an exclude, but not with two filters in an include, nor without a total
/// (tx/workers/expand.js `canBeHierarchy`; ATC probes vs JS f394a293 and fba0dcd3, task 97).
#[test]
fn hierarchy_of_a_filtered_resource_follows_fhirsmith() {
    let expand = |include: Value, exclude: Value, text: Option<&str>| {
        let mut params = vec![
            part(
                "valueSet",
                "resource",
                json!({"resourceType":"ValueSet","status":"active",
                    "compose":{"include":include,"exclude":exclude}}),
            ),
            part("count", "valueInteger", 100),
        ];
        if let Some(q) = text {
            params.push(part("filter", "valueString", q));
        }
        let red = json!({"resourceType":"CodeSystem","url":"urn:red","version":"1","content":"complete",
            "concept":[{"code":"r","display":"Red fruit","concept":[{"code":"r1","display":"Red apple"}]},
                {"code":"g","display":"Green fruit"}]});
        run(vec![base(), red], "ValueSet", "expand", params).unwrap()
    };
    let regex = json!([{"property":"code","op":"regex","value":"r.*"}]);
    let r = expand(
        json!([{"system":"urn:red","filter":regex}]),
        json!([]),
        Some("red"),
    );
    assert_eq!(codes(&r), ["r"], "{r}");
    assert_eq!(r["expansion"]["contains"][0]["contains"][0]["code"], "r1");
    let isa = |code: &str| json!({"system":"urn:fruit","filter":[{"property":"concept","op":"is-a","value":code}]});
    let r = expand(json!([isa("a"), isa("d")]), json!([isa("c")]), None);
    assert_eq!(codes(&r), ["a", "d"], "{r}");
    let two = json!([{"system":"urn:fruit","filter":[
        {"property":"concept","op":"is-a","value":"a"},{"property":"code","op":"regex","value":".*"}]}]);
    assert_eq!(codes(&expand(two, json!([]), None)), ["a", "b", "c"]);
    // a whole-system text search has no total: flat
    let r = expand(json!([{"system":"urn:red"}]), json!([]), Some("red"));
    if r["expansion"]["total"].is_null() {
        assert_eq!(codes(&r), ["r", "r1"], "{r}");
    }
}

/// Filters on a code system resource as FHIRsmith's tx/cs/cs-cs.js evaluates them (ATC probes
/// vs JS f394a293 and fba0dcd3, task 97; `not-in` and `exists` as upstream 4c4faac0, task 126):
/// `not-in` and `exists = false` on a declared property take the concepts without any
/// property; `exists = true` the concepts with a value; another operator on it selects nothing
/// in an expansion and is not understood in a validation; an undeclared property, `concept exists`,
/// `concept generalizes` and `parent =` are not understood; `child exists` is.
#[test]
fn code_system_resource_filters_follow_fhirsmith() {
    let mut cs = base();
    cs["property"] = json!([{"code":"group","type":"code"}]);
    // b has group yellow, ripe; c gets another property only; a and d have none
    cs["property"]
        .as_array_mut()
        .unwrap()
        .push(json!({"code":"other","type":"string"}));
    cs["concept"][0]["concept"][1]["property"] = json!([{"code":"other","valueString":"x"}]);
    let expand = |filter: Value| {
        run(
            vec![cs.clone()],
            "ValueSet",
            "expand",
            vec![part(
                "valueSet",
                "resource",
                json!({"resourceType":"ValueSet","status":"active",
                    "compose":{"include":[{"system":"urn:fruit","filter":[filter]}]}}),
            )],
        )
    };
    let validate = |filter: Value, code: &str| {
        run(
            vec![cs.clone()],
            "ValueSet",
            "validate-code",
            vec![
                part(
                    "valueSet",
                    "resource",
                    json!({"resourceType":"ValueSet","status":"active",
                        "compose":{"include":[{"system":"urn:fruit","filter":[filter]}]}}),
                ),
                part(
                    "coding",
                    "valueCoding",
                    json!({"system":"urn:fruit","code":code}),
                ),
            ],
        )
    };
    let f = |p: &str, op: &str, v: &str| json!({"property":p,"op":op,"value":v});
    let all = |r: &Value| {
        let mut out = vec![];
        fn walk<'a>(rows: &'a [Value], out: &mut Vec<&'a str>) {
            for row in rows {
                out.push(row["code"].as_str().unwrap());
                walk(list(row, "contains"), out);
            }
        }
        walk(list(&r["expansion"], "contains"), &mut out);
        out.sort();
        out.into_iter().map(str::to_owned).collect::<Vec<_>>()
    };
    let r = expand(f("group", "not-in", "ripe")).unwrap();
    assert_eq!(all(&r), ["a", "c", "d"], "{r}");
    assert_eq!(
        all(&expand(f("group", "exists", "false")).unwrap()),
        ["a", "c", "d"]
    );
    assert_eq!(all(&expand(f("group", "exists", "true")).unwrap()), ["b"]);
    assert!(all(&expand(f("group", "exists", "maybe")).unwrap()).is_empty());
    let result = |r: Value| {
        r["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "result")
            .unwrap()["valueBoolean"]
            == true
    };
    assert!(result(validate(f("group", "exists", "true"), "b").unwrap()));
    assert!(!result(
        validate(f("group", "exists", "false"), "b").unwrap()
    ));
    assert!(result(
        validate(f("group", "exists", "false"), "a").unwrap()
    ));
    assert!(!result(
        validate(f("group", "exists", "maybe"), "b").unwrap()
    ));
    let r = expand(f("group", "is-a", "ripe")).unwrap();
    assert!(all(&r).is_empty(), "{r}");
    let e = validate(f("group", "is-a", "ripe"), "b").expect_err("is-a");
    assert!(e.outcome().to_string().contains("FILTER_NOT_UNDERSTOOD"));
    for (p, op, v) in [
        ("foo", "=", "x"),
        ("concept", "exists", "true"),
        ("parent", "=", "a"),
    ] {
        let e = expand(f(p, op, v)).expect_err(p);
        assert_eq!(e.status, 422);
        assert_eq!(
            e.message,
            format!("The filter \"{p} {op} {v}\" is not understood or supported")
        );
    }
    assert_eq!(all(&expand(f("child", "exists", "true")).unwrap()), ["a"]);
}

/// An excluded value set is expanded only for its codes: the systems it uses are not reported
/// as used-codesystem, the value set itself is used-valueset (tx/workers/expand.js
/// excludeValueSet; JS f394a293 and fba0dcd3, task 97).
#[test]
fn an_excluded_import_reports_no_code_system_it_uses() {
    let other = json!({"resourceType":"CodeSystem","url":"urn:other","version":"1","content":"complete",
        "concept":[{"code":"x"}]});
    let excluded = vs("urn:vs:other", json!([{"system":"urn:other"}]));
    let r = run(
        vec![base(), other, excluded],
        "ValueSet",
        "expand",
        vec![part(
            "valueSet",
            "resource",
            json!({"resourceType":"ValueSet","status":"active","compose":{
                "include":[{"system":"urn:fruit"}],"exclude":[{"valueSet":["urn:vs:other"]}]}}),
        )],
    )
    .unwrap();
    let used: Vec<_> = list(&r["expansion"], "parameter")
        .iter()
        .map(|p| {
            format!(
                "{}={}",
                p["name"].as_str().unwrap(),
                p["valueUri"].as_str().unwrap_or("")
            )
        })
        .collect();
    assert!(
        used.contains(&"used-codesystem=urn:fruit|1".to_owned()),
        "{used:?}"
    );
    assert!(
        used.iter()
            .any(|u| u.starts_with("used-valueset=urn:vs:other")),
        "{used:?}"
    );
    assert!(
        !used
            .iter()
            .any(|u| u.starts_with("used-codesystem=urn:other")),
        "{used:?}"
    );
}

/// FHIRsmith expands an imported value set on its own up to 100,000 codes: an import of the
/// whole of a larger code system is too costly, whatever the paging (JS f394a293 and
/// fba0dcd3 refuse an import of all of SNOMED CT, task 97).
#[test]
fn an_import_of_more_than_100000_codes_is_too_costly() {
    let concepts: Vec<Value> = (0..100_001)
        .map(|i| json!({"code":format!("c{i}")}))
        .collect();
    let big = json!({"resourceType":"CodeSystem","url":"urn:big","version":"1","content":"complete",
        "concept":concepts});
    let all = vs("urn:vs:big", json!([{"system":"urn:big"}]));
    for count in [5, 0] {
        let e = run(
            vec![big.clone(), all.clone()],
            "ValueSet",
            "expand",
            vec![
                part(
                    "valueSet",
                    "resource",
                    json!({"resourceType":"ValueSet","status":"active","compose":{
                        "include":[{"valueSet":["urn:vs:big"]}]}}),
                ),
                part("count", "valueInteger", count),
            ],
        )
        .expect_err("too costly");
        assert_eq!(
            (e.status, e.code.as_str()),
            (422, "too-costly"),
            "{}",
            e.message
        );
        assert!(e.message.contains("urn:vs:big"), "{}", e.message);
    }
}

/// A coding version that is not installed, against an include that pins another version that
/// is not installed either: both versions are reported unknown, with the mismatch, nothing is
/// looked up (no display), and the unknown system named is the coding's (JS f394a293 and
/// fba0dcd3 on LOINC and ATC, task 97).
#[test]
fn an_uninstalled_coding_version_against_an_uninstalled_pinned_include() {
    let r = run(
        vec![base()],
        "ValueSet",
        "validate-code",
        vec![
            part(
                "valueSet",
                "resource",
                json!({"resourceType":"ValueSet","status":"active","url":"urn:vs:pinned",
                    "compose":{"include":[{"system":"urn:fruit","version":"9"}]}}),
            ),
            part(
                "coding",
                "valueCoding",
                json!({"system":"urn:fruit","code":"a","version":"8"}),
            ),
        ],
    )
    .unwrap();
    let arg = |name: &str| {
        list(&r, "parameter")
            .iter()
            .find(|p| p["name"] == name)
            .cloned()
    };
    assert!(arg("display").is_none(), "{r}");
    assert_eq!(arg("version").unwrap()["valueString"], "8", "{r}");
    assert_eq!(
        arg("x-caused-by-unknown-system").unwrap()["valueCanonical"],
        "urn:fruit|8"
    );
    let issues: Vec<String> = list(&arg("issues").unwrap()["resource"], "issue")
        .iter()
        .map(|i| i["details"]["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(issues.len(), 3, "{issues:?}");
    assert!(
        issues
            .iter()
            .any(|i| i.contains("version '8' could not be found"))
    );
    assert!(
        issues
            .iter()
            .any(|i| i.contains("version '9' could not be found"))
    );
    assert!(
        issues
            .iter()
            .any(|i| i.contains("in the ValueSet include is different"))
    );
}

/// notSelectable, status, inactive and deprecated read as cs-cs.js does, defined or not
/// (official notSelectable/notSelectable-noprop-*; ATC probes vs JS, task 97).
#[test]
fn known_concept_properties_need_no_definition() {
    let mut cs = base();
    cs["concept"][1]["property"] = json!([{"code":"notSelectable","valueBoolean":true},
        {"code":"status","valueCode":"retired"}]);
    let expand = |filter: Value| {
        let r = run(
            vec![cs.clone()],
            "ValueSet",
            "expand",
            vec![
                part(
                    "valueSet",
                    "resource",
                    json!({"resourceType":"ValueSet","status":"active",
                    "compose":{"include":[{"system":"urn:fruit","filter":[filter]}]}}),
                ),
                part("excludeNested", "valueBoolean", true),
            ],
        )
        .unwrap();
        let mut c: Vec<String> = codes(&r).into_iter().map(str::to_owned).collect();
        c.sort();
        c
    };
    let f = |p: &str, op: &str, v: &str| json!({"property":p,"op":op,"value":v});
    assert_eq!(expand(f("notSelectable", "=", "true")), ["d"]);
    assert_eq!(
        expand(f("notSelectable", "not-in", "true")),
        ["a", "b", "c"]
    );
    assert_eq!(expand(f("status", "=", "retired")), ["d"]);
    assert_eq!(expand(f("inactive", "=", "true")), ["d"]);
    // (a retired concept is inactive, not deprecated: cs-cs.js _isDeprecated, FHIRsmith #452)
    assert!(expand(f("deprecated", "=", "true")).is_empty());
    assert_eq!(expand(f("inactive", "=", "false")), ["a", "b", "c"]);
}

/// A code system not installed at all, an include pinning version 2 and a coding of version 1:
/// as both JS servers (task 97 probes), the mismatch is an issue and the coding's version is
/// named unknown in the message only.
#[test]
fn an_uninstalled_code_system_with_a_pinned_include_and_another_coding_version() {
    let r = run(
        vec![],
        "ValueSet",
        "validate-code",
        vec![
            part(
                "valueSet",
                "resource",
                json!({"resourceType":"ValueSet","status":"active","url":"urn:vs:pinned",
                    "compose":{"include":[{"system":"urn:nowhere","version":"2.0"}]}}),
            ),
            part(
                "coding",
                "valueCoding",
                json!({"system":"urn:nowhere","code":"x","version":"1.0"}),
            ),
        ],
    )
    .unwrap();
    let arg = |name: &str| {
        list(&r, "parameter")
            .iter()
            .find(|p| p["name"] == name)
            .cloned()
            .unwrap()
    };
    let message = arg("message")["valueString"].as_str().unwrap().to_owned();
    let parts: Vec<&str> = message.split("; ").collect();
    assert_eq!(parts.len(), 3, "{message}");
    assert!(
        parts[0].contains("version '1.0' could not be found"),
        "{message}"
    );
    assert!(
        parts[1].contains("version '2.0' could not be found"),
        "{message}"
    );
    assert!(
        parts[2].contains("in the ValueSet include is different"),
        "{message}"
    );
    let issues = arg("issues");
    let ids: Vec<&str> = list(&issues["resource"], "issue")
        .iter()
        .map(|i| i["extension"][0]["valueString"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["VALUESET_VALUE_MISMATCH", "UNKNOWN_CODESYSTEM_VERSION_NONE"]
    );
}

/// An imported value set over 100,000 codes is too costly also when it is a filter of a code
/// system, or an import of such an import (JS f394a293 and fba0dcd3 refuse an import of
/// `?fhir_vs=isa/404684003`, task 99).
#[test]
fn a_filtered_or_nested_import_of_more_than_100000_codes_is_too_costly() {
    let concepts: Vec<Value> = (0..100_001)
        .map(|i| json!({"code":format!("c{i}"),"property":[{"code":"kind","valueCode":"k"}]}))
        .collect();
    let big = json!({"resourceType":"CodeSystem","url":"urn:big","version":"1","content":"complete",
        "property":[{"code":"kind","type":"code"}],"concept":concepts});
    let filtered = vs(
        "urn:vs:filtered",
        json!([{"system":"urn:big","filter":[{"property":"kind","op":"=","value":"k"}]}]),
    );
    let nested = vs("urn:vs:nested", json!([{"valueSet":["urn:vs:filtered"]}]));
    for imported in ["urn:vs:filtered", "urn:vs:nested"] {
        let e = run(
            vec![big.clone(), filtered.clone(), nested.clone()],
            "ValueSet",
            "expand",
            vec![
                part(
                    "valueSet",
                    "resource",
                    json!({"resourceType":"ValueSet","status":"active","compose":{
                        "include":[{"valueSet":[imported]}]}}),
                ),
                part("count", "valueInteger", 5),
            ],
        )
        .expect_err("too costly");
        assert_eq!(
            (e.status, e.code.as_str()),
            (422, "too-costly"),
            "{}",
            e.message
        );
        assert!(e.message.contains("urn:vs:filtered"), "{}", e.message);
    }
}

/// A code system resource with no language gives its display none, and FHIRsmith counts such
/// a display as in every language (cs-cs.js designations(), designations.js _langsMatch): no
/// `displayLanguage` warning (administrative-gender in both JS servers, task 98 matrix).
#[test]
fn a_display_with_no_language_is_in_every_display_language() {
    for (resource, warned) in [
        (base(), false),
        (
            {
                let mut cs = base();
                cs["language"] = json!("en");
                cs
            },
            true,
        ),
    ] {
        let r = run(
            vec![resource],
            "CodeSystem",
            "lookup",
            vec![
                part("system", "valueUri", "urn:fruit"),
                part("code", "valueCode", "a"),
                part("displayLanguage", "valueCode", "fr"),
            ],
        )
        .unwrap();
        assert_eq!(
            list(&r, "parameter").iter().any(|p| p["name"] == "warning"),
            warned,
            "{r}"
        );
    }
}

/// FHIRsmith's Designations.preferredDesignation for a code system resource, in every
/// operation: an exact language match first, then language-region, then the language alone;
/// the code system's own display when no designation is in the language asked.
#[test]
fn a_code_system_display_is_its_designation_in_the_language_asked() {
    let cs = json!({"resourceType":"CodeSystem","url":"urn:colour","name":"Colour","version":"1",
        "language":"en","content":"complete","concept":[{"code":"a","display":"Color","designation":[
            {"language":"en-GB","value":"Colour"},{"language":"en-US","value":"Color (US)"},
            {"language":"fr-CA","value":"Couleur (CA)"},{"language":"fr","value":"Couleur"}]}]});
    let value_set = vs("urn:colours", json!([{"system":"urn:colour"}]));
    for (language, expected) in [
        ("en-US", "Color (US)"),
        ("en-GB", "Colour"),
        ("en-AU", "Color"),
        ("en", "Color"),
        ("fr", "Couleur"),
        ("fr-BE", "Couleur (CA)"),
        ("de", "Color"),
    ] {
        let language = part("displayLanguage", "valueCode", language);
        let lookup = run(
            vec![cs.clone()],
            "CodeSystem",
            "lookup",
            vec![
                part("system", "valueUri", "urn:colour"),
                part("code", "valueCode", "a"),
                language.clone(),
            ],
        )
        .unwrap();
        let validation = run(
            vec![cs.clone()],
            "CodeSystem",
            "validate-code",
            vec![
                part("url", "valueUri", "urn:colour"),
                part("code", "valueCode", "a"),
                language.clone(),
            ],
        )
        .unwrap();
        let expansion = run(
            vec![cs.clone(), value_set.clone()],
            "ValueSet",
            "expand",
            vec![part("url", "valueUri", "urn:colours"), language],
        )
        .unwrap();
        let display = |r: &Value| {
            list(r, "parameter")
                .iter()
                .find(|p| p["name"] == "display")
                .map(|p| p["valueString"].clone())
        };
        assert_eq!(display(&lookup), Some(json!(expected)), "{lookup}");
        assert_eq!(display(&validation), Some(json!(expected)), "{validation}");
        assert_eq!(
            expansion["expansion"]["contains"][0]["display"],
            json!(expected),
            "{expansion}"
        );
    }
}

/// A code system resource with no version is no version of its code system in the
/// valid-versions list (FHIRsmith provider.js listCodeSystemVersions).
#[test]
fn a_code_system_resource_with_no_version_is_not_listed_as_a_version() {
    let mut unversioned = base();
    unversioned.as_object_mut().unwrap().remove("version");
    let r = run(
        vec![base(), unversioned],
        "CodeSystem",
        "validate-code",
        vec![
            part("url", "valueUri", "urn:fruit"),
            part("version", "valueString", "9"),
            part("code", "valueCode", "a"),
        ],
    )
    .unwrap();
    let message = list(&r, "parameter")
        .iter()
        .find(|p| p["name"] == "message")
        .and_then(|p| p["valueString"].as_str())
        .unwrap_or_default()
        .to_owned();
    assert!(message.ends_with("Valid versions: 1"), "{message}");
}

fn expansion_parameters(r: &Value) -> Vec<(String, Value)> {
    list(&r["expansion"], "parameter")
        .iter()
        .map(|p| {
            let (_, value) = typed(p).unwrap();
            (p["name"].as_str().unwrap().to_owned(), value.clone())
        })
        .collect()
}

/// FHIRsmith's order of expansion parameters (tx/workers/expand.js): an include of value
/// sets reports each `used-valueset`, then copies the first one's own expansion parameters
/// (its display language from its `language`, what it used, the version rules it applied);
/// the importer's own version rules come last.
#[test]
fn expansion_parameters_follow_the_walk_and_copy_the_first_import() {
    let veg = json!({"resourceType":"CodeSystem","url":"urn:veg","version":"2","content":"complete","concept":[{"code":"p"},{"code":"q"}]});
    let mut inner1 = vs(
        "urn:inner1",
        json!([{"system":"urn:fruit","concept":[{"code":"b"}]}]),
    );
    inner1["language"] = "en".into();
    let inner2 = vs(
        "urn:inner2",
        json!([{"system":"urn:veg","concept":[{"code":"p"}]}]),
    );
    let outer = vs(
        "urn:outer",
        json!([{"valueSet":["urn:inner1","urn:inner2"]},{"system":"urn:veg"}]),
    );
    let r = run(
        vec![base(), veg, inner1, inner2, outer],
        "ValueSet",
        "expand",
        vec![
            part("url", "valueUri", "urn:outer"),
            part("system-version", "valueCanonical", "urn:fruit|1"),
            part("system-version", "valueCanonical", "urn:veg|2"),
        ],
    )
    .unwrap();
    let p = |name: &str, value: &str| (name.to_owned(), json!(value));
    assert_eq!(
        expansion_parameters(&r),
        [
            p("used-valueset", "urn:inner1"),
            p("used-valueset", "urn:inner2"),
            p("displayLanguage", "en"),
            p("used-codesystem", "urn:fruit|1"),
            p("system-version", "urn:fruit|1"),
            p("used-codesystem", "urn:veg|2"),
            p("system-version", "urn:veg|2"),
        ]
    );
}

/// A paged walk stops in the include where the codes it has seen reach the page's end and
/// the response limit: a later include is neither reported as used nor, when its code
/// system is not available, an error (tx/workers/expand.js #finishIfPageFilled; checkSource
/// allows a missing code system, includeCodes refuses it when reached).
#[test]
fn a_paged_walk_that_stops_does_not_reach_later_includes() {
    let outer = vs(
        "urn:outer",
        json!([{"system":"urn:fruit"},{"system":"urn:nope"}]),
    );
    let expand = |extra: Vec<Value>| {
        let mut params = vec![part("url", "valueUri", "urn:outer")];
        params.extend(extra);
        run(vec![base(), outer.clone()], "ValueSet", "expand", params)
    };
    let r = expand(vec![
        part("count", "valueInteger", 1),
        part("limit", "valueInteger", 2),
    ])
    .unwrap();
    assert_eq!(codes(&r), ["a"]);
    assert!(r["expansion"].get("total").is_none(), "{r}");
    assert_eq!(
        expansion_parameters(&r)
            .into_iter()
            .filter(|(n, _)| n.starts_with("used-"))
            .collect::<Vec<_>>(),
        [("used-codesystem".to_owned(), json!("urn:fruit|1"))]
    );
    // the walk reaches the unknown include: refused, as without a count
    for extra in [vec![part("count", "valueInteger", 1)], vec![]] {
        let e = expand(extra).unwrap_err();
        assert_eq!(e.status, 422);
        assert!(e.message.contains("urn:nope"), "{}", e.message);
    }
}

/// A coding that is not in the value set but whose code its code system has: FHIRsmith adds
/// the version while it reads the code there, before the result (tx/workers/validate.js);
/// the unknown-system markers follow the system.
#[test]
fn validation_parameters_in_fhirsmith_order() {
    let names = |r: &Value| -> Vec<String> {
        list(r, "parameter")
            .iter()
            .map(|p| p["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let v = vs(
        "urn:vs",
        json!([{"system":"urn:fruit","concept":[{"code":"a"}]}]),
    );
    let r = run(
        vec![base(), v.clone()],
        "ValueSet",
        "validate-code",
        vec![
            part("url", "valueUri", "urn:vs"),
            part(
                "coding",
                "valueCoding",
                json!({"system":"urn:fruit","code":"d"}),
            ),
        ],
    )
    .unwrap();
    assert_eq!(
        names(&r),
        [
            "version", "result", "system", "code", "display", "message", "issues"
        ]
    );
    let r = run(
        vec![base(), v],
        "ValueSet",
        "validate-code",
        vec![
            part("url", "valueUri", "urn:vs"),
            part(
                "coding",
                "valueCoding",
                json!({"system":"urn:nope","code":"d"}),
            ),
        ],
    )
    .unwrap();
    let n = names(&r);
    let at = |name: &str| n.iter().position(|x| x == name);
    assert!(
        at("x-caused-by-unknown-system").or(at("x-unknown-system")) < at("code"),
        "{n:?}"
    );
    assert_eq!(at("result"), Some(0), "{n:?}");
}

/// With no map to use, the message names the version the source is taken to be: none when
/// the version rules for it conflict (translate.js describeSourceSystem catches the
/// refusal of findCodeSystem).
#[test]
fn translate_names_no_version_when_rules_conflict() {
    let mut two = base();
    two["version"] = "2".into();
    let message = |rules: &[&str]| {
        let mut params = vec![
            part(
                "sourceCoding",
                "valueCoding",
                json!({"system":"urn:fruit","code":"a"}),
            ),
            part("targetsystem", "valueUri", "urn:other"),
        ];
        params.extend(rules.iter().map(|r| part("system-version", "valueUri", *r)));
        let r = run(vec![base(), two.clone()], "ConceptMap", "translate", params).unwrap();
        list(&r, "parameter")
            .iter()
            .find(|p| p["name"] == "message")
            .and_then(|p| p["valueString"].as_str())
            .unwrap()
            .to_owned()
    };
    assert!(
        message(&["urn:fruit|1"]).contains("'urn:fruit' (no version given, so 'urn:fruit|1')"),
        "{}",
        message(&["urn:fruit|1"])
    );
    let conflicting = message(&["urn:fruit|1", "urn:fruit|2"]);
    assert!(
        conflicting.contains("'urn:fruit' (no version given) to"),
        "{conflicting}"
    );
}

#[test]
fn diamond_dag_30_levels_validates_in_milliseconds() {
    let mut resources = vec![json!({
        "resourceType": "CodeSystem",
        "url": "urn:diamond-cs",
        "version": "1",
        "content": "complete",
        "concept": [
            {"code": "hit", "display": "Hit"},
            {"code": "miss", "display": "Miss"}
        ]
    })];
    // Level 0 leaves: only includes "hit" (not "miss"), so checking "miss" traverses every path.
    resources.push(vs(
        "urn:diamond:0:a",
        json!([{"system": "urn:diamond-cs", "concept": [{"code": "hit"}]}]),
    ));
    resources.push(vs(
        "urn:diamond:0:b",
        json!([{"system": "urn:diamond-cs", "concept": [{"code": "hit"}]}]),
    ));
    // Build a 30-level diamond DAG (depth 31, 2^31 > 2B distinct root-to-leaf paths):
    // at each level, both `a` and `b` import both `a` and `b` from the level below.
    for level in 1..=30 {
        let prev_a = format!("urn:diamond:{}:a", level - 1);
        let prev_b = format!("urn:diamond:{}:b", level - 1);
        resources.push(vs(
            &format!("urn:diamond:{level}:a"),
            json!([{"valueSet": [prev_a]}, {"valueSet": [prev_b]}]),
        ));
        resources.push(vs(
            &format!("urn:diamond:{level}:b"),
            json!([{"valueSet": [prev_a]}, {"valueSet": [prev_b]}]),
        ));
    }
    resources.push(vs(
        "urn:diamond:root",
        json!([{"valueSet": ["urn:diamond:30:a"]}, {"valueSet": ["urn:diamond:30:b"]}]),
    ));
    let started = crate::clock::Instant::now();
    let hit = run(
        resources.clone(),
        "ValueSet",
        "validate-code",
        vec![
            part("url", "valueUri", "urn:diamond:root"),
            part("system", "valueUri", "urn:diamond-cs"),
            part("code", "valueCode", "hit"),
        ],
    )
    .unwrap();
    let miss = run(
        resources.clone(),
        "ValueSet",
        "validate-code",
        vec![
            part("url", "valueUri", "urn:diamond:root"),
            part("system", "valueUri", "urn:diamond-cs"),
            part("code", "valueCode", "miss"),
        ],
    )
    .unwrap();
    let unavailable = run(
        resources,
        "ValueSet",
        "validate-code",
        vec![
            part("url", "valueUri", "urn:diamond:root"),
            part("system", "valueUri", "urn:unknown-diamond-cs"),
            part("code", "valueCode", "x"),
        ],
    )
    .unwrap();
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(5),
        "30-level diamond ValueSet took too long: {elapsed:?}"
    );
    let result_of = |v: &Value| {
        list(v, "parameter")
            .iter()
            .find(|p| p["name"] == "result")
            .and_then(|p| p["valueBoolean"].as_bool())
    };
    assert_eq!(result_of(&hit), Some(true), "{hit}");
    assert_eq!(result_of(&miss), Some(false), "{miss}");
    assert_eq!(result_of(&unavailable), Some(false), "{unavailable}");
}

#[test]
fn stored_expansion_flatten_caps_excessive_nesting_depth() {
    let build_nested_vs = |depth: usize| {
        let mut node = json!({"system": "urn:depth", "code": format!("c{depth}")});
        for d in (0..depth).rev() {
            node = json!({
                "system": "urn:depth",
                "code": format!("c{d}"),
                "contains": [node]
            });
        }
        json!({
            "resourceType": "ValueSet",
            "url": format!("urn:vs-depth-{depth}"),
            "expansion": {
                "timestamp": "2026-01-01T00:00:00Z",
                "contains": [node]
            }
        })
    };
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:depth",
        "version": "1",
        "content": "complete",
        "concept": [{"code": "c0", "display": "C0"}]
    });
    // Shallow nesting (20 levels) succeeds.
    let ok = run(
        vec![cs.clone(), build_nested_vs(20)],
        "ValueSet",
        "validate-code",
        vec![
            part("url", "valueUri", "urn:vs-depth-20"),
            part("system", "valueUri", "urn:depth"),
            part("code", "valueCode", "c0"),
        ],
    );
    assert!(ok.is_ok(), "shallow stored expansion must succeed: {ok:?}");

    // Excessive nesting (140 levels > MAX_STORED_CONTAINS_DEPTH = 128) is rejected cleanly.
    let err = run(
        vec![cs, build_nested_vs(140)],
        "ValueSet",
        "validate-code",
        vec![
            part("url", "valueUri", "urn:vs-depth-140"),
            part("system", "valueUri", "urn:depth"),
            part("code", "valueCode", "c0"),
        ],
    )
    .unwrap_err();
    assert_eq!(err.status, 400);
    assert!(
        err.message.contains("maximum nesting depth"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn expand_used_supplement_with_offset_and_filtered_exclude() {
    let cs_a = json!({
        "resourceType": "CodeSystem",
        "url": "urn:supp-a",
        "version": "1",
        "content": "complete",
        "property": [{"code": "kind", "type": "code"}],
        "concept": [
            {"code": "a1", "display": "A1", "property": [{"code": "kind", "valueCode": "x"}]},
            {"code": "a2", "display": "A2", "property": [{"code": "kind", "valueCode": "x"}]},
            {"code": "a3", "display": "A3", "property": [{"code": "kind", "valueCode": "y"}]}
        ]
    });
    let supp_a = json!({
        "resourceType": "CodeSystem",
        "url": "urn:supp-a-ext",
        "version": "1",
        "content": "supplement",
        "supplements": "urn:supp-a|1",
        "concept": [{"code": "a1", "designation": [{"language": "fr", "value": "Un"}]}]
    });
    let cs_b = json!({
        "resourceType": "CodeSystem",
        "url": "urn:supp-b",
        "version": "1",
        "content": "complete",
        "concept": [
            {"code": "b1", "display": "B1"},
            {"code": "b2", "display": "B2"}
        ]
    });
    // 1. Offset slices completely past include[0] (urn:supp-a) into include[1] (urn:supp-b).
    let vs_offset = json!({
        "resourceType": "ValueSet",
        "url": "urn:vs-offset-supp",
        "extension": [{
            "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
            "valueCanonical": "urn:supp-a-ext|1"
        }],
        "compose": {
            "include": [
                {"system": "urn:supp-a"},
                {"system": "urn:supp-b"}
            ]
        }
    });
    let expanded = run(
        vec![cs_a.clone(), supp_a.clone(), cs_b.clone(), vs_offset],
        "ValueSet",
        "expand",
        vec![
            part("url", "valueUri", "urn:vs-offset-supp"),
            part("offset", "valueInteger", 3),
            part("count", "valueInteger", 2),
        ],
    )
    .unwrap();
    let used_supps = |v: &Value| -> Vec<String> {
        list(&v["expansion"], "parameter")
            .iter()
            .filter(|p| p["name"] == "used-supplement")
            .filter_map(|p| p["valueUri"].as_str().map(str::to_owned))
            .collect()
    };
    assert_eq!(used_supps(&expanded), vec!["urn:supp-a-ext|1"]);

    // 2. PR `#492` (`f0d1494f`, `tx/workers/expand.js:1938`): both matching and empty filtered
    //    excludes retain `used-supplement` for the referenced code system.
    let vs_excl_hit = json!({
        "resourceType": "ValueSet",
        "url": "urn:vs-excl-hit",
        "extension": [{
            "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
            "valueCanonical": "urn:supp-a-ext|1"
        }],
        "compose": {
            "include": [{"system": "urn:supp-b"}],
            "exclude": [{
                "system": "urn:supp-a",
                "filter": [{"property": "kind", "op": "=", "value": "x"}]
            }]
        }
    });
    let hit = run(
        vec![cs_a.clone(), supp_a.clone(), cs_b.clone(), vs_excl_hit],
        "ValueSet",
        "expand",
        vec![part("url", "valueUri", "urn:vs-excl-hit")],
    )
    .unwrap();
    assert_eq!(used_supps(&hit), vec!["urn:supp-a-ext|1"]);

    let vs_excl_empty = json!({
        "resourceType": "ValueSet",
        "url": "urn:vs-excl-empty",
        "extension": [{
            "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
            "valueCanonical": "urn:supp-a-ext|1"
        }],
        "compose": {
            "include": [{"system": "urn:supp-b"}],
            "exclude": [{
                "system": "urn:supp-a",
                "filter": [{"property": "kind", "op": "=", "value": "none"}]
            }]
        }
    });
    let empty = run(
        vec![cs_a, supp_a, cs_b, vs_excl_empty],
        "ValueSet",
        "expand",
        vec![part("url", "valueUri", "urn:vs-excl-empty")],
    )
    .unwrap();
    assert_eq!(used_supps(&empty), vec!["urn:supp-a-ext|1"], "{empty}");
}

#[test]
fn pr492_expand_deduplicates_include_concept_preferred_for_language() {
    // PR `#492` (`a8d5dc28`, `tx/workers/expand.js` `listDisplaysFromIncludeConcept`):
    // when a FHIR CodeSystem without `language` already defines `display: "Child Two"`,
    // repeating `display: "Child Two"` in `compose.include.concept` must not emit a
    // duplicate `preferredForLanguage` designation.
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:pr492:desig:cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{
            "code": "C2",
            "display": "Child Two",
            "designation": [{"language": "fr", "value": "Enfant Deux"}]
        }]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:pr492:desig:vs",
        "status": "active",
        "compose": {
            "include": [{
                "system": "urn:pr492:desig:cs",
                "concept": [{"code": "C2", "display": "Child Two"}]
            }]
        }
    });
    let expanded = run(
        vec![cs, vs],
        "ValueSet",
        "expand",
        vec![
            part("url", "valueUri", "urn:pr492:desig:vs"),
            part("includeDesignations", "valueBoolean", true),
        ],
    )
    .unwrap();
    let row = &expanded["expansion"]["contains"][0];
    assert_eq!(row["display"], "Child Two");
    assert_eq!(
        row["designation"],
        json!([{"language": "fr", "value": "Enfant Deux"}])
    );
}

#[test]
fn stored_expansion_hash_index_and_case_insensitive_concept_list() {
    let n = 500usize;
    let concepts: Vec<Value> = (0..n)
        .map(|i| json!({"code": format!("Code-{i:04}"), "display": format!("Display {i}")}))
        .collect();
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:ci-index",
        "version": "1",
        "caseSensitive": false,
        "content": "complete",
        "concept": concepts
    });
    let listed: Vec<Value> = (0..n)
        .map(|i| json!({"code": format!("Code-{i:04}")}))
        .collect();
    let vs_listed = vs(
        "urn:vs-ci-listed",
        json!([{"system": "urn:ci-index", "concept": listed}]),
    );
    let contains: Vec<Value> = (0..n)
        .map(|i| {
            json!({
                "system": "urn:ci-index",
                "version": "1",
                "code": format!("Code-{i:04}"),
                "display": format!("Display {i}")
            })
        })
        .collect();
    let vs_stored = json!({
        "resourceType": "ValueSet",
        "url": "urn:vs-stored-index",
        "expansion": {
            "timestamp": "2026-01-01T00:00:00Z",
            "contains": contains
        }
    });
    let cat = Arc::new(Catalog::load(vec![], vec![cs, vs_listed, vs_stored]).unwrap());
    let view = cat.view(vec![], &Value::Null).for_validation();

    // Exercise Node::stored hash index (first lookup builds OnceCell, subsequent are O(1)).
    let p_stored = parameters(vec![part("url", "valueUri", "urn:vs-stored-index")]);
    let (_, stored_node) = super::compose::root(&view, &p_stored, true).unwrap();
    for i in [0usize, 250, 499] {
        let k = super::compose::Key {
            system: "urn:ci-index".into(),
            version: "1".into(),
            code: format!("Code-{i:04}"),
        };
        assert!(stored_node.accepts(&k).unwrap());
    }
    assert!(
        !stored_node
            .accepts(&super::compose::Key {
                system: "urn:ci-index".into(),
                version: "1".into(),
                code: "Code-9999".into(),
            })
            .unwrap()
    );

    // Exercise ConceptList case-folded OnceCell across >4 lookups (crosses scan threshold).
    let p_listed = parameters(vec![part("url", "valueUri", "urn:vs-ci-listed")]);
    let (_, listed_node) = super::compose::root(&view, &p_listed, true).unwrap();
    for i in [0usize, 10, 50, 100, 200, 300, 499] {
        let k = super::compose::Key {
            system: "urn:ci-index".into(),
            version: "1".into(),
            code: format!("code-{i:04}"),
        };
        assert!(listed_node.accepts(&k).unwrap());
    }
    assert!(
        !listed_node
            .accepts(&super::compose::Key {
                system: "urn:ci-index".into(),
                version: "1".into(),
                code: "code-9999".into(),
            })
            .unwrap()
    );
}

#[test]
fn implicit_rules_not_understood_are_refused() {
    // FHIRsmith d7681bf9 (extensions.js checkNoImplicitRules, checkNoParameterImplicitRules)
    let with_rules = |rules: &str| {
        let mut v = vs("urn:ruled", json!([{"system":"urn:fruit"}]));
        v["implicitRules"] = rules.into();
        v
    };
    let refused = run(
        vec![base(), with_rules("urn:test:rules")],
        "ValueSet",
        "expand",
        vec![part("url", "valueUri", "urn:ruled")],
    )
    .unwrap_err();
    assert_eq!(refused.status, 422);
    let outcome = refused.outcome();
    assert_eq!(
        outcome["issue"][0]["details"]["text"],
        "The value set urn:ruled can't be processed: it has implicit rules that aren't understood (urn:test:rules)",
        "{outcome}"
    );
    assert_eq!(
        outcome["issue"][0]["expression"],
        json!(["ValueSet.implicitRules"])
    );
    assert!(
        outcome
            .to_string()
            .contains("VALUESET_IMPLICIT_RULES_UNKNOWN")
    );
    // the rules the server understands
    let understood = run(
        vec![
            base(),
            with_rules(crate::modifiers::IMPLICIT_RULES_UNDERSTOOD),
        ],
        "ValueSet",
        "expand",
        vec![part("url", "valueUri", "urn:ruled")],
    )
    .unwrap();
    assert_eq!(understood["expansion"]["total"], 4);
    // on a code system in use
    let mut cs = base();
    cs["implicitRules"] = "urn:test:rules".into();
    let refused = run(
        vec![cs, vs("urn:all", json!([{"system":"urn:fruit"}]))],
        "ValueSet",
        "expand",
        vec![part("url", "valueUri", "urn:all")],
    )
    .unwrap_err();
    assert!(
        refused
            .outcome()
            .to_string()
            .contains("CODESYSTEM_IMPLICIT_RULES_UNKNOWN"),
        "{}",
        refused.outcome()
    );
    // on the request's Parameters
    let mut p = parameters(vec![part("url", "valueUri", "urn:all")]);
    p["implicitRules"] = "urn:test:rules".into();
    let refused = crate::modifiers::check_parameters(&p).unwrap_err();
    assert_eq!(refused.status, 400);
    assert!(
        refused
            .outcome()
            .to_string()
            .contains("PARAMETERS_IMPLICIT_RULES_UNKNOWN")
    );
}

#[test]
fn a_whole_bcp47_expansion_takes_the_languages_value_set_displays() {
    // tx-ecosystem langcodes/expand-langcodes-all (ec07530), as JS 3d51805a answers it: the
    // enumeration is THO Languages (cs-lang.js specialEnumeration), whose displays take the place
    // of the code system's (expand.js includeCode, FHIRsmith d7681bf9)
    let languages = vs(
        crate::procedural::LANG_COMMON,
        json!([{"system":crate::procedural::LANG,"concept":[{"code":"ady","display":"Adyghe; Adygei"}]}]),
    );
    let all = vs(
        "urn:all-languages",
        json!([{"system":crate::procedural::LANG}]),
    );
    let r = run(
        vec![languages, all],
        "ValueSet",
        "expand",
        vec![part("url", "valueUri", "urn:all-languages")],
    )
    .unwrap();
    let row = &list(&r["expansion"], "contains")[0];
    assert_eq!(row["code"], "ady", "{r}");
    assert_eq!(row["display"], "Adyghe; Adygei", "{r}");
    // (the code system's display as an acceptable designation: "Adyghe" with the language
    // registry the servers load, the code without it, as here)
    let designation = &row["designation"][0];
    assert_eq!(designation["language"], "en", "{r}");
    assert_eq!(designation["use"]["code"], "900000000000549004", "{r}");
    assert_ne!(designation["value"], "Adyghe; Adygei", "{r}");
}
