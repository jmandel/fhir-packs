//! The wording of an `$expand` refused for size, with no text filter. The cases are
//! FHIRsmith's (c44c6593, `tx/workers/expand.js` `checkSource`, `#checkLimit`,
//! `importValueSetItem`) answers for the same shapes on LOINC, RxNorm, SNOMED CT and
//! v3-ActCode at the 10,000 limit:
//!
//! - an include of a whole code system larger than the limit is refused before any code is
//!   read. The message names the value set with its version, and states the size only when
//!   that include is the whole expansion;
//! - otherwise the include whose codes reach the limit decides: an import names the value set
//!   with its version, any other include without.
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

const BIG: &str = "urn:test:big";
const SMALL: &str = "urn:test:small";

fn refusal(value_set: Value, extra: Vec<Value>) -> String {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let concepts = |n: usize| -> Vec<Value> {
        (0..n)
            .map(|i| {
                json!({"code":format!("c{i}"),"display":format!("Concept {i}"),
                "property":[{"code":"kind","valueCode":"x"}]})
            })
            .collect()
    };
    let system = |url: &str, n: usize| {
        json!({"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":url,
            "version":"1","status":"active","content":"complete",
            "property":[{"code":"kind","type":"code"}],"concept":concepts(n)}})
    };
    let mut parameter = vec![
        system(BIG, 5),
        system(SMALL, 2),
        json!({"name":"tx-resource","resource":{"resourceType":"ValueSet",
            "url":"urn:test:imported","version":"7","status":"active",
            "compose":{"include":[{"system":BIG,"filter":[kind()]}]}}}),
        json!({"name":"valueSet","resource":value_set}),
        json!({"name":"__Too-Costly-Threshold","valueInteger":3}),
    ];
    parameter.extend(extra);
    let p = json!({"resourceType":"Parameters","parameter":parameter});
    execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p)
        .unwrap_err()
        .to_string()
}

fn kind() -> Value {
    json!({"property":"kind","op":"=","value":"x"})
}

fn named(include: Value, exclude: Value) -> Value {
    json!({"resourceType":"ValueSet","url":"urn:test:vs","version":"2","status":"active",
        "compose":{"include":include,"exclude":exclude}})
}

fn produce(name: &str) -> String {
    format!("The value set '{name}' expansion has too many codes to produce (>3)")
}

#[test]
fn a_whole_system_include_states_the_size_only_when_it_is_the_whole_expansion() {
    assert_eq!(
        refusal(named(json!([{"system":BIG}]), json!([])), vec![]),
        "The value set 'urn:test:vs|2' expansion has 5 codes, which is too many to display (3)"
    );
    let versioned = produce("urn:test:vs|2");
    let flag = |name: &str| json!({"name":name,"valueBoolean":true});
    assert_eq!(
        refusal(
            named(json!([{"system":BIG}]), json!([])),
            vec![flag("activeOnly")]
        ),
        versioned
    );
    assert_eq!(
        refusal(
            named(json!([{"system":BIG}]), json!([])),
            vec![flag("excludeNotForUI")]
        ),
        versioned
    );
    let mut inactive = named(json!([{"system":BIG}]), json!([]));
    inactive["compose"]["inactive"] = false.into();
    assert_eq!(refusal(inactive, vec![]), versioned);
    assert_eq!(
        refusal(
            named(
                json!([{"system":BIG}]),
                json!([{"system":BIG,"concept":[{"code":"c0"}]}])
            ),
            vec![]
        ),
        versioned
    );
    // wherever the whole system stands among the includes
    for include in [
        json!([{"system":BIG},{"system":SMALL}]),
        json!([{"system":SMALL},{"system":BIG}]),
        json!([{"system":SMALL,"concept":[{"code":"c0"}]},{"system":BIG}]),
    ] {
        assert_eq!(refusal(named(include, json!([])), vec![]), versioned);
    }
}

#[test]
fn the_include_that_reaches_the_limit_decides_the_name() {
    let plain = produce("urn:test:vs");
    let versioned = produce("urn:test:vs|2");
    let filtered = || json!({"system":BIG,"filter":[kind()]});
    let listed = || json!({"system":BIG,"concept":[{"code":"c0"},{"code":"c1"},{"code":"c2"},{"code":"c3"}]});
    let import = || json!({"valueSet":["urn:test:imported"]});
    let small = || json!({"system":SMALL});
    for (include, exclude, expected) in [
        (json!([filtered()]), json!([]), &plain),
        (json!([listed()]), json!([]), &plain),
        (json!([small(), filtered()]), json!([]), &plain),
        (json!([small(), small(), listed()]), json!([]), &plain),
        (json!([import()]), json!([]), &versioned),
        (json!([filtered(), import()]), json!([]), &plain),
        (json!([small(), import()]), json!([]), &versioned),
        (
            json!([import()]),
            json!([{"system":SMALL,"concept":[{"code":"c0"}]}]),
            &versioned,
        ),
        (
            json!([filtered()]),
            json!([{"system":BIG,"concept":[{"code":"c0"}]}]),
            &plain,
        ),
    ] {
        let what = format!("{include} minus {exclude}");
        assert_eq!(
            &refusal(named(include, exclude), vec![]),
            expected,
            "{what}"
        );
    }
}

#[test]
fn a_value_set_with_no_url_is_named_by_its_id_or_as_the_request() {
    let mut vs = json!({"resourceType":"ValueSet","id":"abc","status":"active",
        "compose":{"include":[{"system":BIG}]}});
    assert_eq!(
        refusal(vs.clone(), vec![]),
        "The value set 'abc' expansion has 5 codes, which is too many to display (3)"
    );
    let mut filtered = vs.clone();
    filtered["compose"]["include"][0]["filter"] = json!([kind()]);
    assert_eq!(
        refusal(filtered, vec![]),
        "The value set 'abc' expansion has too many codes to produce (>3)"
    );
    vs.as_object_mut().unwrap().remove("id");
    assert_eq!(
        refusal(vs, vec![]),
        "The expansion of the value set in the request has too many codes to produce (>3)"
    );
}
