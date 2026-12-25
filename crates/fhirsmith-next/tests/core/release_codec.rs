//! Operation-level raw contracts for the shared R4/R5 engine.
use fhirsmith_next::{Catalog, TxError, engine::execute_release, release::Release};
use serde_json::{Value, json};
use std::sync::Arc;

fn call(
    release: Release,
    resources: Vec<Value>,
    kind: &str,
    op: &str,
    parts: Vec<Value>,
) -> Result<Value, TxError> {
    let catalog = Arc::new(Catalog::load(vec![], resources)?);
    let params = json!({"resourceType":"Parameters","parameter":parts});
    execute_release(release, &catalog.view(vec![], &params), kind, op, &params)
}

#[test]
fn r5_stored_native_properties_round_trip_with_subproperties_and_primitive_metadata() {
    let declaration = json!({"id":"p","code":"tag","uri":"urn:tag","_uri":{"id":"source"}});
    let property = json!({"code":"tag","_code":{"id":"tag-code"},"valueCoding":{"system":"urn:cats","version":"9","code":"B"},"subProperty":[{"code":"rank","valueInteger":4,"_valueInteger":{"id":"i"}},{"code":"checked","valueBoolean":false}],"extension":[{"url":"urn:extra","valueString":"marker"}]});
    let stored = json!({"resourceType":"ValueSet","url":"urn:stored","status":"active","expansion":{"property":[declaration],"extension":[{"url":"urn:ordinary","valueString":"pass"}],"total":2,"contains":[{"system":"urn:none","version":"1","code":"p","contains":[{"code":"q","_code":{"id":"primitive"},"display":"Nested","property":[property,property]}]}]}});
    let run = |release, params: Vec<Value>| {
        call(release, vec![stored.clone()], "ValueSet", "expand", params).unwrap()
    };
    let url = json!({"name":"url","valueUri":"urn:stored"});
    let result = run(Release::R5, vec![url.clone()]);
    let exp = &result["expansion"];
    assert_eq!(exp["property"], json!([declaration]));
    assert_eq!(exp["extension"], stored["expansion"]["extension"]);
    let child = &exp["contains"][0]["contains"][0];
    assert_eq!(child["property"], json!([property, property]));
    assert_eq!(child["_code"]["id"], "primitive");
    let page = run(
        Release::R5,
        vec![
            url.clone(),
            json!({"name":"offset","valueInteger":1}),
            json!({"name":"count","valueInteger":1}),
        ],
    );
    // (a page is expanded from the stored rows: the row has its system and version)
    let row = &page["expansion"]["contains"][0];
    assert_eq!(
        (&row["system"], &row["version"]),
        (&json!("urn:none"), &json!("1"))
    );
    for key in ["code", "_code", "display", "property"] {
        assert_eq!(row[key], child[key], "{key}");
    }
    let zero = run(
        Release::R5,
        vec![url.clone(), json!({"name":"count","valueInteger":0})],
    );
    assert_eq!(zero["expansion"]["total"], 2);
    // (a declaration no returned code uses is dropped: tx/workers/expand.js
    // #pruneUnusedPropertyDeclarations)
    assert!(zero["expansion"]["property"].is_null());
    assert!(zero["expansion"]["contains"].is_null());
    let legacy = run(Release::R4, vec![url.clone()]);
    assert!(legacy["expansion"]["property"].is_null());
    // (its active codes, read from the R4 extensions; asked nothing, it is returned as stored)
    let rerender = call(
        Release::R5,
        vec![],
        "ValueSet",
        "expand",
        vec![
            json!({"name":"valueSet","resource":legacy}),
            json!({"name":"activeOnly","valueBoolean":true}),
        ],
    )
    .unwrap();
    assert_eq!(
        rerender["expansion"]["contains"][0]["contains"][0]["property"],
        json!([property, property])
    );
    let none_cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:none",
        "version": "1",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "p"}, {"code": "q", "display": "Nested"}]
    });
    let valid = call(
        Release::R5,
        vec![stored, none_cs],
        "ValueSet",
        "validate-code",
        vec![
            url,
            json!({"name":"coding","valueCoding":{"system":"urn:none","version":"1","code":"q"}}),
        ],
    )
    .unwrap();
    assert!(
        valid["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "result" && p["valueBoolean"] == true)
    );
}

#[test]
fn r5_lookup_and_expansion_share_typed_supplement_and_designation_facts() {
    let base = json!({"resourceType":"CodeSystem","url":"urn:base","version":"2","status":"active","content":"complete","concept":[{"code":"a","display":"A"}]});
    let coding = json!({"system":"urn:role","version":"1","code":"alt"});
    let prop = json!({"code":"rank","valueInteger":8,"_valueInteger":{"id":"confidence"}});
    let sup = json!({"resourceType":"CodeSystem","url":"urn:sup","version":"1","status":"active","content":"supplement","supplements":"urn:base|2","property":[{"code":"rank","type":"integer","uri":"urn:rank"}],"concept":[{"code":"a","designation":[{"language":"en","value":"Alternate","additionalUse":[coding]}],"property":[prop]}]});
    let resources = vec![base, sup];
    let layer = json!({"name":"useSupplement","valueCanonical":"urn:sup|1"});
    let lookup = call(
        Release::R5,
        resources.clone(),
        "CodeSystem",
        "lookup",
        vec![
            layer.clone(),
            json!({"name":"coding","valueCoding":{"system":"urn:base","code":"a"}}),
        ],
    )
    .unwrap();
    let parts = lookup["parameter"].as_array().unwrap();
    // (FHIRsmith lists no additionalUse in a lookup designation: lookup.js doLookup)
    assert!(!parts.iter().any(|p| {
        p["name"] == "designation"
            && p["part"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["name"] == "additionalUse" && e["valueCoding"] == coding)
    }));
    let rank = parts
        .iter()
        .find(|p| p["name"] == "property" && p["part"][0]["valueCode"] == "rank")
        .unwrap();
    assert_eq!(
        rank["part"][1],
        json!({"name":"value","valueInteger":8,"_valueInteger":{"id":"confidence"}})
    );
    // (a supplement's property names no source: cs-cs.js extendLookup)
    assert_eq!(rank["part"].as_array().unwrap().len(), 2);
    let result=call(Release::R5,resources,"ValueSet","expand",vec![layer,json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"property":["rank"],"include":[{"system":"urn:base"}]}}})]).unwrap();
    assert_eq!(
        result["expansion"]["contains"][0]["property"],
        json!([prop])
    );
    assert_eq!(
        result["expansion"]["property"],
        json!([{"code":"rank","uri":"urn:rank"}])
    );
}

#[test]
fn r5_singles_batches_and_subsumption_share_execution_and_errors() {
    let cs = json!({"resourceType":"CodeSystem","url":"urn:tree","version":"1","status":"active","content":"complete","hierarchyMeaning":"is-a","concept":[{"code":"p","concept":[{"code":"q"}]}]});
    let vs = json!({"resourceType":"ValueSet","url":"urn:list","status":"active","compose":{"include":[{"system":"urn:tree","concept":[{"code":"q"}]}]}});
    for kind in ["ValueSet", "CodeSystem"] {
        let global = if kind == "ValueSet" {
            json!({"name":"valueSet","resource":vs})
        } else {
            json!({"name":"url","valueUri":"urn:tree"})
        };
        let coding = json!({"name":"coding","valueCoding":{"system":"urn:tree","code":"q"}});
        let one = call(
            Release::R5,
            vec![cs.clone()],
            kind,
            "validate-code",
            vec![global.clone(), coding.clone()],
        )
        .unwrap();
        let batch=call(Release::R5,vec![cs.clone()],kind,"batch-validate-code",vec![global,json!({"name":"validation","resource":{"resourceType":"Parameters","parameter":[coding]}}),json!({"name":"validation","resource":{"resourceType":"Parameters","parameter":[{"name":"coding","valueString":"wrong"}]}})]).unwrap();
        assert_eq!(batch["parameter"][0]["resource"], one);
        assert_eq!(
            batch["parameter"][1]["resource"]["resourceType"],
            "OperationOutcome"
        );
    }
    let relation = call(
        Release::R5,
        vec![cs],
        "CodeSystem",
        "subsumes",
        vec![
            json!({"name":"system","valueUri":"urn:tree"}),
            json!({"name":"codeA","valueCode":"p"}),
            json!({"name":"codeB","valueCode":"q"}),
        ],
    )
    .unwrap();
    assert_eq!(relation["parameter"][0]["valueCode"], "subsumes");
}

#[test]
fn r5_dynamic_version_algorithm_is_declined_only_when_comparison_is_needed() {
    let versions:Vec<_>=["1","2"].into_iter().map(|v|json!({"resourceType":"CodeSystem","status":"active","content":"complete","url":"urn:alg","version":v,"versionAlgorithmString":"%version1.length() - %version2.length()","concept":[{"code":"x"}]})).collect();
    let mut params = vec![
        json!({"name":"system","valueUri":"urn:alg"}),
        json!({"name":"code","valueCode":"x"}),
    ];
    let err = call(
        Release::R5,
        versions.clone(),
        "CodeSystem",
        "lookup",
        params.clone(),
    )
    .unwrap_err();
    assert_eq!(err.code, "not-supported");
    params.push(json!({"name":"version","valueString":"1"}));
    assert!(call(Release::R5, versions, "CodeSystem", "lookup", params).is_ok());
}

#[test]
fn r5_semver_uses_numeric_prerelease_precedence_and_release_precedence() {
    let v = |version: &str| json!({"resourceType":"CodeSystem","status":"active","content":"complete","url":"urn:semver","version":version,"versionAlgorithmCoding":{"system":"http://hl7.org/fhir/version-algorithm","code":"semver"},"concept":[{"code":"x"}]});
    let check = |versions: Vec<Value>, expected: &str| {
        let reply = call(
            Release::R5,
            versions,
            "CodeSystem",
            "lookup",
            vec![
                json!({"name":"default-to-latest-version","valueBoolean":true}),
                json!({"name":"system","valueUri":"urn:semver"}),
                json!({"name":"code","valueCode":"x"}),
            ],
        )
        .unwrap();
        assert!(
            reply["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["name"] == "version" && p["valueString"] == expected)
        );
    };
    check(vec![v("1.0.0-beta.11"), v("1.0.0-beta.2")], "1.0.0-beta.11");
    check(vec![v("1.0.0+build.1"), v("1.0.0-rc.3")], "1.0.0+build.1");
}

#[test]
fn stored_rows_with_no_code_are_left_out_and_versions_stay_with_their_system() {
    let group_extension = json!({"url":"urn:group-label","valueString":"group metadata"});
    let stored = json!({"resourceType":"ValueSet","url":"urn:grouped","status":"active","expansion":{"total":4,"contains":[
        {"abstract":true,"display":"Section","extension":[group_extension],"system":"urn:a","version":"v1","contains":[
            {"code":"a","contains":[{"abstract":true,"display":"Heading","contains":[
                {"system":"urn:b","code":"b","contains":[{"code":"bb"}]},
                {"system":"urn:a","code":"aa"}
            ]}]}
        ]},
        {"abstract":true,"display":"Empty"}
    ]}});
    for release in [Release::R4, Release::R5] {
        let execute = |op: &str, mut params: Vec<Value>| {
            params.push(json!({"name":"valueSet","resource":stored}));
            call(release, vec![], "ValueSet", op, params).unwrap()
        };
        // the expansion is made from its coded rows: a row with no code is left out, and the
        // rows under it move up (tx/workers/expand.js handleStored), asked anything or nothing
        for asked in [
            vec![],
            vec![json!({"name":"activeOnly","valueBoolean":true})],
        ] {
            let output = execute("expand", asked);
            let top = output["expansion"]["contains"].as_array().unwrap();
            assert_eq!(top.len(), 1);
            assert_eq!(top[0]["code"], "a");
            assert_eq!(top[0]["version"], "v1");
            let under = &top[0]["contains"];
            assert_eq!(under[0]["code"], "b");
            assert_eq!(under[0]["system"], "urn:b");
            assert!(under[0].get("version").is_none());
            assert_eq!(under[0]["contains"][0]["code"], "bb");
            assert!(under[0]["contains"][0].get("version").is_none());
            assert_eq!(under[1]["code"], "aa");
            assert_eq!(under[1]["version"], "v1");
        }
        // When offset == 0 and count > total (or omitted), FHIRsmith preserves the stored
        // hierarchy (`expand.js:2494,2643`); when count <= total or offset > 0, it flattens.
        let nested_page = execute(
            "expand",
            vec![
                json!({"name":"offset","valueInteger":0}),
                json!({"name":"count","valueInteger":10}),
            ],
        );
        assert_eq!(nested_page["expansion"]["total"], 4);
        let nested_top = nested_page["expansion"]["contains"].as_array().unwrap();
        assert_eq!(nested_top.len(), 1);
        assert_eq!(nested_top[0]["code"], "a");
        assert_eq!(nested_top[0]["contains"][0]["code"], "b");
        assert_eq!(nested_top[0]["contains"][0]["contains"][0]["code"], "bb");
        assert_eq!(nested_top[0]["contains"][1]["code"], "aa");

        for (offset, count, want) in [
            (0, 4, vec!["a", "b", "bb", "aa"]),
            (1, 2, vec!["b", "bb"]),
            (4, 1, vec![]),
            (0, 0, vec![]),
        ] {
            let r = execute(
                "expand",
                vec![
                    json!({"name":"offset","valueInteger":offset}),
                    json!({"name":"count","valueInteger":count}),
                ],
            );
            assert_eq!(r["expansion"]["total"], 4);
            let codes: Vec<_> = r["expansion"]["contains"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| r["code"].as_str().unwrap())
                .collect();
            assert_eq!(codes, want);
        }
        let zero_offset = execute("expand", vec![json!({"name":"offset","valueInteger":0})]);
        assert_eq!(
            zero_offset["expansion"]["contains"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let cs_a = json!({
            "resourceType": "CodeSystem",
            "url": "urn:a",
            "version": "v1",
            "status": "active",
            "content": "complete",
            "concept": [{"code": "a"}, {"code": "aa"}, {"code": "bb"}, {"code": "Section"}]
        });
        let cs_b = json!({
            "resourceType": "CodeSystem",
            "url": "urn:b",
            "status": "active",
            "content": "complete",
            "concept": [{"code": "b"}, {"code": "bb"}]
        });
        for (sys, code, want) in [
            ("urn:b", "bb", true),
            ("urn:a", "bb", false),
            ("urn:a", "Section", false),
        ] {
            let r = execute(
                "validate-code",
                vec![
                    json!({"name":"tx-resource","resource":cs_a}),
                    json!({"name":"tx-resource","resource":cs_b}),
                    json!({"name":"coding","valueCoding":{"system":sys,"code":code}}),
                ],
            );
            assert!(
                r["parameter"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["name"] == "result" && p["valueBoolean"] == want)
            );
        }
    }
}

/// The `designation` selectors decide both the designations an expansion lists and whether a
/// global supplement that only gives designations is reported in `used-supplement` (task 88:
/// an R5 `additionalUse` selection listed the designation without reporting the supplement,
/// and `includeDesignations` with a selector nothing matched reported it). A bare code names a
/// language or a use code of any system, as FHIRsmith's `useDesignation`; selectors list
/// nothing without `includeDesignations` and never match `additionalUse` (task 90).
#[test]
fn designation_selectors_decide_listed_designations_and_used_supplements() {
    let base = json!({"resourceType":"CodeSystem","url":"urn:test:cs","version":"1","status":"active",
        "content":"complete","concept":[{"code":"a","display":"Alpha"},{"code":"b","display":"Beta"}]});
    let supplement = json!({"resourceType":"CodeSystem","url":"urn:test:supp","version":"1",
        "status":"active","content":"supplement","supplements":"urn:test:cs|1",
        "extension":[
            {"url":"http://hl7.org/fhir/StructureDefinition/codesystem-supplement-type","valueCode":"lang-pack"},
            {"url":"http://hl7.org/fhir/StructureDefinition/codesystem-supplement-global","valueBoolean":true}],
        "concept":[{"code":"a","designation":[{"language":"de","value":"Ah",
            "use":{"system":"urn:test:use","code":"primary"},
            "additionalUse":[{"system":"urn:test:use","code":"extra"}]}]}]});
    let vs = json!({"resourceType":"ValueSet","url":"urn:test:vs","status":"active",
        "compose":{"include":[{"system":"urn:test:cs"}]}});
    let expand = |release, include: bool, selectors: &[&str]| {
        let mut parts = vec![json!({"name":"url","valueUri":"urn:test:vs"})];
        if include {
            parts.push(json!({"name":"includeDesignations","valueBoolean":true}));
        }
        parts.extend(
            selectors
                .iter()
                .map(|s| json!({"name":"designation","valueString":s})),
        );
        let body = call(
            release,
            vec![base.clone(), supplement.clone(), vs.clone()],
            "ValueSet",
            "expand",
            parts,
        )
        .unwrap();
        let exp = &body["expansion"];
        let listed = exp["contains"][0]["designation"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d["value"] == "Ah"));
        let used = exp["parameter"].as_array().is_some_and(|ps| {
            ps.iter().any(|p| {
                p["name"] == "used-supplement"
                    && (p["valueUri"] == "urn:test:supp|1"
                        || p["valueCanonical"] == "urn:test:supp|1")
            })
        });
        assert_eq!(
            listed, used,
            "{release:?} include={include} {selectors:?}: {exp}"
        );
        listed
    };
    for release in [Release::R4, Release::R5] {
        assert!(expand(release, true, &[]));
        // selectors narrow includeDesignations and list nothing by themselves (task 90)
        assert!(!expand(release, false, &["urn:test:use|primary"]));
        assert!(!expand(release, false, &["de"]));
        assert!(expand(release, true, &["urn:test:use|primary"]));
        assert!(expand(release, true, &["urn:ietf:bcp:47|de"]));
        assert!(expand(release, true, &["primary"]));
        assert!(expand(release, true, &["|primary"]));
        assert!(expand(release, true, &["de"]));
        assert!(!expand(release, true, &["urn:test:use|other"]));
        assert!(!expand(release, true, &["other"]));
        // only `use` is matched, never R5 `additionalUse` (task 90)
        assert!(!expand(release, true, &["urn:test:use|extra"]));
        assert!(!expand(release, true, &["extra"]));
    }
}
