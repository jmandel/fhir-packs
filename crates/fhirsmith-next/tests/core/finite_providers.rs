use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

const CURRENCY: &str = "urn:iso:std:iso:4217";
const STATES: &str = "https://www.usps.com/";

fn call(kind: &str, operation: &str, parameters: Vec<Value>) -> Value {
    let p = json!({"resourceType":"Parameters","parameter":parameters});
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    execute(&catalog.view(vec![], &p), kind, operation, &p).unwrap()
}

fn expand(system: &str, offset: usize, count: usize, filter: Vec<Value>) -> Value {
    let result = call(
        "ValueSet",
        "expand",
        vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[{"system":system,"filter":filter}]}}}),
            json!({"name":"activeOnly","valueBoolean":true}),
            json!({"name":"offset","valueInteger":offset}),
            json!({"name":"count","valueInteger":count}),
        ],
    );
    result["expansion"].clone()
}

#[test]
fn built_in_finite_provider_pages_and_integer_filter() {
    let filtered = expand(
        CURRENCY,
        0,
        4,
        vec![json!({"property":"decimals","op":"=","value":"4"})],
    );
    // (UYW is in ISO 4217's current list: #451)
    assert_eq!(filtered["total"], 2);
    assert_eq!(filtered["contains"][0]["code"], "CLF");
    assert_eq!(filtered["contains"][1]["code"], "UYW");
    let missing = expand(
        CURRENCY,
        0,
        20,
        vec![json!({"property":"decimals","op":"=","value":"-1"})],
    );
    assert_eq!(missing["total"], 13);
    assert!(
        missing["contains"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["code"] == "XXX")
    );
    // cs-currency.js understands `decimals = <n>` only (#438: not `equals`, which is no FHIR
    // filter operator)
    for (op, property) in [("equals", "decimals"), ("in", "decimals"), ("=", "symbol")] {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[
                {"system":CURRENCY,"filter":[{"property":property,"op":op,"value":"3"}]}]}}}]});
        let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
        let e = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap_err();
        assert_eq!(e.status, 422, "{property} {op}");
        assert!(
            e.message.contains("is not understood or supported"),
            "{}",
            e.message
        );
    }
    // (activeOnly: the withdrawn codes ANG, BGN, CUC, HRK, SLL, VEF and ZWL are left out of
    // the 185)
    for (system, total, final_code) in [(CURRENCY, 178, "ZWG"), (STATES, 62, "AA")] {
        let page = expand(system, total - 1, 10, vec![]);
        assert_eq!(page["total"], total);
        assert_eq!(page["contains"].as_array().unwrap().len(), 1);
        assert_eq!(page["contains"][0]["code"], final_code);
        let end = expand(system, total, 10, vec![]);
        assert_eq!(end["total"], total);
        assert!(end["contains"].as_array().is_none_or(Vec::is_empty));
    }
}

#[test]
fn built_in_finite_provider_validation_and_lookup() {
    for (system, code) in [(CURRENCY, "USD"), (STATES, "AP")] {
        for (candidate, expected) in [
            (code.to_string(), true),
            (code.to_lowercase(), false),
            ("ZZZZ".into(), false),
        ] {
            let r = call(
                "CodeSystem",
                "validate-code",
                vec![
                    json!({"name":"url","valueUri":system}),
                    json!({"name":"code","valueCode":candidate}),
                ],
            );
            assert!(
                r["parameter"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["name"] == "result" && p["valueBoolean"] == expected)
            );
        }
    }
    let r = call(
        "CodeSystem",
        "lookup",
        vec![
            json!({"name":"system","valueUri":CURRENCY}),
            json!({"name":"code","valueCode":"JPY"}),
            json!({"name":"property","valueCode":"*"}),
        ],
    );
    let pairs: Vec<_> = r["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "property")
        .map(|p| &p["part"])
        .collect();
    // filter data only: cs-currency.js has no extendLookup
    for key in ["symbol", "decimals"] {
        assert!(
            !pairs.iter().any(|p| p
                .as_array()
                .unwrap()
                .contains(&json!({"name":"code","valueCode":key}))),
            "{r}"
        );
    }
    // the display as an English designation for the language (cs-currency.js designations)
    let designation = r["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "designation")
        .unwrap();
    assert!(
        designation["part"]
            .as_array()
            .unwrap()
            .contains(&json!({"name":"language","valueCode":"en"})),
        "{r}"
    );
    assert!(
        designation.to_string().contains("preferredForLanguage"),
        "{r}"
    );
}

#[test]
fn finite_bindings_respect_declared_editions_and_private_replacements() {
    let stub = json!({"resourceType":"CodeSystem","id":"stub","url":CURRENCY,"status":"active","content":"not-present"});
    let custom = json!({"resourceType":"CodeSystem","id":"custom","url":CURRENCY,"version":"local","status":"active","content":"complete","concept":[{"code":"LOCAL","display":"Local currency"}]});
    let catalog = Arc::new(Catalog::load(vec![], vec![stub.clone()]).unwrap());
    assert!(
        catalog
            .view(vec![], &Value::Null)
            .lookup(CURRENCY, None, "USD")
            .unwrap()
            .is_some()
    );
    let catalog = Arc::new(Catalog::load(vec![], vec![custom, stub]).unwrap());
    let public = catalog.view(vec![], &Value::Null);
    assert_eq!(public.version(CURRENCY, None).unwrap(), "local");
    let system = public
        .systems()
        .into_iter()
        .find(|s| s["uri"] == CURRENCY)
        .unwrap();
    let defaults = system["version"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["isDefault"] == true)
        .collect::<Vec<_>>();
    assert_eq!(defaults.len(), 1);
    assert_eq!(defaults[0]["code"], "local");
    // An installed resource of the same release replaces a bundled table, except where
    // FHIRsmith's internal provider answers first (ISO 4217, UN M49, USPS: tx/provider.js
    // getCodeSystemProvider asks the factories before the code system resources).
    let replacement = json!({"resourceType":"CodeSystem","url":CURRENCY,"status":"active","content":"complete","concept":[{"code":"XYZ"}]});
    let duplicate_stub = json!({"resourceType":"CodeSystem","url":CURRENCY,"status":"active","content":"not-present"});
    let overridden = Arc::new(Catalog::load(vec![], vec![replacement, duplicate_stub]).unwrap())
        .view(vec![], &Value::Null);
    assert!(overridden.lookup(CURRENCY, None, "XYZ").unwrap().is_none());
    assert!(overridden.lookup(CURRENCY, None, "USD").unwrap().is_some());
    let package_states = json!({"resourceType":"CodeSystem","url":STATES,"status":"active","content":"complete","concept":[{"code":"UM","display":"U.S. Minor Outlying Islands"}]});
    let states =
        Arc::new(Catalog::load(vec![], vec![package_states]).unwrap()).view(vec![], &Value::Null);
    assert!(states.lookup(STATES, None, "UM").unwrap().is_none());
    assert!(states.lookup(STATES, None, "AA").unwrap().is_some());
    let countries = "urn:iso:std:iso:3166";
    let replacement = json!({"resourceType":"CodeSystem","url":countries,"version":"2018","status":"active","content":"complete","concept":[{"code":"XYZ"}]});
    let overridden =
        Arc::new(Catalog::load(vec![], vec![replacement]).unwrap()).view(vec![], &Value::Null);
    assert!(overridden.lookup(countries, None, "XYZ").unwrap().is_some());
    assert!(overridden.lookup(countries, None, "US").unwrap().is_none());

    assert!(
        public
            .lookup(CURRENCY, Some("local"), "LOCAL")
            .unwrap()
            .is_some()
    );
    let private = json!({"resourceType":"CodeSystem","url":STATES,"content":"complete","status":"active","concept":[{"code":"ZZ","display":"Private"}]});
    let session = catalog.view(vec![private], &Value::Null);
    assert!(session.lookup(STATES, None, "AL").unwrap().is_none());
    assert!(session.lookup(STATES, None, "ZZ").unwrap().is_some());
    assert!(public.lookup(STATES, None, "AL").unwrap().is_some());
    assert!(public.lookup(STATES, None, "ZZ").unwrap().is_none());
}

#[test]
fn finite_editions_and_generated_uri_share_direct_offset_and_supplement_view() {
    use fhirsmith_next::{engine::execute_release, release::Release};
    let vs = json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[
        {"system":CURRENCY},{"system":STATES},{"system":"urn:ietf:rfc:3986","concept":[{"code":"urn:example:end"}]}
    ]}}});
    let supplement = json!({"resourceType":"CodeSystem","url":"urn:example:finance-lang","status":"active","content":"supplement","supplements":CURRENCY,
        "concept":[{"code":"ZWL","designation":[{"language":"fr","value":"Devise témoin"}]}]});
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    for release in [Release::R4, Release::R5] {
        let run = |offset, count, private| {
            let mut p = json!({"resourceType":"Parameters","parameter":[vs,{"name":"offset","valueInteger":offset},
                {"name":"count","valueInteger":count},{"name":"displayLanguage","valueCode":"fr"}]});
            let extra = if private {
                p["parameter"].as_array_mut().unwrap().push(
                    json!({"name":"useSupplement","valueCanonical":"urn:example:finance-lang"}),
                );
                vec![supplement.clone()]
            } else {
                vec![]
            };
            let resp = execute_release(release, &catalog.view(extra, &p), "ValueSet", "expand", &p)
                .unwrap();
            // (185 currencies, 62 USPS codes, one URI)
            assert_eq!(resp["expansion"]["total"], 248);
            resp["expansion"]["contains"].clone()
        };
        let page = run(184, 2, true);
        assert_eq!(page[0]["code"], "ZWL");
        assert_eq!(page[0]["display"], "Devise témoin");
        assert_eq!(page[1]["code"], "AL");
        assert_ne!(run(184, 1, false)[0]["display"], "Devise témoin");
        assert_eq!(run(247, 1, false)[0]["code"], "urn:example:end");
        assert!(run(248, 5, false).as_array().is_none_or(Vec::is_empty));
    }
}

#[test]
fn bundled_tables_are_listed_and_read_as_code_system_factories() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let p = json!({});
    let public = catalog.view(vec![], &p);
    for (id, system, content) in [
        ("x-countries", "urn:iso:std:iso:3166", "not-present"),
        (
            "x-areas",
            "http://unstats.un.org/unsd/methods/m49/m49.htm",
            "not-present",
        ),
        ("x-currencies", "urn:iso:std:iso:4217", "not-present"),
        ("x-us-states", "https://www.usps.com/", "complete"),
    ] {
        let (total, rows) = public.rest_page("CodeSystem", Some(id), 0, 1, |_| true);
        assert_eq!(total, 1, "{id}");
        assert_eq!(rows[0]["url"], system);
        assert_eq!(rows[0]["id"], id);
        assert_eq!(rows[0]["content"], content);
        // A search lists every factory as a placeholder; only a read of US states,
        // the factory FHIRsmith can iterate, has its codes (tx/workers/search.js,
        // read.js).
        let (total, rows) = public.rest_page("CodeSystem", None, 0, 2, |r| r["url"] == system);
        assert_eq!(total, 1, "{id}");
        assert_eq!(rows[0]["id"], id);
        assert_eq!(rows[0]["content"], "not-present", "{id}");
        assert!(rows[0]["concept"].is_null(), "{id}");
    }
    let read = public
        .rest_page("CodeSystem", Some("x-us-states"), 0, 1, |_| true)
        .1;
    assert_eq!(read[0]["concept"].as_array().map(Vec::len), Some(62));
    let (_, languages) = public.rest_page("CodeSystem", Some("x-languages"), 0, 1, |_| true);
    assert_eq!(languages[0]["name"], "IETF Lang (BCP 47)");
    assert_eq!(
        public
            .rest_page("CodeSystem", Some("x-hgvs"), 0, 1, |_| true)
            .0,
        1
    );
    for raw in ["countries", "areas", "currencies", "usps", "hgvs"] {
        assert_eq!(
            public.rest_page("CodeSystem", Some(raw), 0, 1, |_| true).0,
            0
        );
    }
}

fn lookup_name(catalog: &Arc<Catalog>, extra: Vec<Value>, system: &str, code: &str) -> String {
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"system","valueUri":system},{"name":"code","valueCode":code}]});
    let answer = execute(&catalog.view(extra, &p), "CodeSystem", "lookup", &p).unwrap();
    answer["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["name"] == "name")
        .unwrap()["valueString"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// `$lookup` reports the name of FHIRsmith's provider: the factory's `name()` for the
/// bundled tables, also when a loaded code system resource has the same url and version
/// (FHIRsmith asks its factories first), but not over one supplied with the request.
#[test]
fn lookup_reports_the_provider_name_fhirsmith_reports() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    for (system, code, name) in [
        (
            "http://unitsofmeasure.org",
            "mg",
            "Unified Code for Units of Measure (UCUM)",
        ),
        ("urn:ietf:bcp:47", "en-US", "IETF Lang (BCP 47)"),
        ("urn:iso:std:iso:3166", "US", "Country Codes"),
        (
            "http://unstats.un.org/unsd/methods/m49/m49.htm",
            "001",
            "Region Codes",
        ),
        (CURRENCY, "USD", "Currencies"),
        (STATES, "CA", "US State Codes"),
    ] {
        assert_eq!(
            lookup_name(&catalog, vec![], system, code),
            name,
            "{system}"
        );
    }
    let states = |name: &str| {
        json!({"resourceType":"CodeSystem","id":"usps","url":STATES,"name":name,
               "status":"active","content":"complete","concept":[{"code":"CA","display":"California"}]})
    };
    let loaded = Arc::new(Catalog::load(vec![], vec![states("USStateCodes")]).unwrap());
    assert_eq!(lookup_name(&loaded, vec![], STATES, "CA"), "US State Codes");
    assert_eq!(
        lookup_name(&catalog, vec![states("Supplied")], STATES, "CA"),
        "Supplied"
    );
}

/// ISO 4217 as FHIRsmith 5ae37b26 serves it (#451): the codes of the current list (SLE, UYW,
/// VES ...), no GGP/IMP/JEP/TVD, and the withdrawn codes (list three: ANG, BGN, CUC, HRK, SLL,
/// VEF, ZWL) kept but inactive with status `retired` (cs-currency.js isInactive, getStatus).
#[test]
fn withdrawn_currencies_are_retired_and_current_codes_served() {
    let lookup = call(
        "CodeSystem",
        "lookup",
        vec![
            json!({"name":"system","valueUri":CURRENCY}),
            json!({"name":"code","valueCode":"ANG"}),
        ],
    );
    assert!(
        lookup["parameter"]
            .as_array()
            .unwrap()
            .contains(&json!({"name":"property","part":[
                {"name":"code","valueCode":"inactive"},{"name":"value","valueBoolean":true}]})),
        "{lookup}"
    );
    let validate = |code: &str| {
        call(
            "CodeSystem",
            "validate-code",
            vec![
                json!({"name":"url","valueUri":CURRENCY}),
                json!({"name":"code","valueCode":code}),
            ],
        )
    };
    let named = |answer: &Value, name: &str| {
        answer["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .cloned()
    };
    let ang = validate("ANG");
    assert_eq!(named(&ang, "result").unwrap()["valueBoolean"], true);
    assert_eq!(named(&ang, "inactive").unwrap()["valueBoolean"], true);
    assert_eq!(named(&ang, "status").unwrap()["valueCode"], "retired");
    assert_eq!(
        named(&ang, "message").unwrap()["valueString"],
        "The concept 'ANG' has a status of retired and inactive and its use should be reviewed"
    );
    for (code, known) in [("SLE", true), ("UYW", true), ("GGP", false), ("TVD", false)] {
        let answer = validate(code);
        assert_eq!(
            named(&answer, "result").unwrap()["valueBoolean"],
            known,
            "{code}"
        );
        assert!(named(&answer, "inactive").is_none(), "{code}");
    }
    let listed = call(
        "ValueSet",
        "expand",
        vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"system":CURRENCY,"concept":[{"code":"ANG"},{"code":"USD"}]}]}}}),
        ],
    );
    let contains = listed["expansion"]["contains"].as_array().unwrap();
    assert_eq!(contains[0]["code"], "ANG");
    assert_eq!(contains[0]["inactive"], true);
    assert!(contains[1].get("inactive").is_none());
    let cve = expand(
        CURRENCY,
        0,
        200,
        vec![json!({"property":"decimals","op":"=","value":"2"})],
    );
    let codes: Vec<_> = cve["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    // (CVE, MGA and MRU have two minor units in the current list)
    for code in ["CVE", "MGA", "MRU"] {
        assert!(codes.contains(&code), "{code}");
    }
    assert!(!codes.contains(&"ANG"));
}
