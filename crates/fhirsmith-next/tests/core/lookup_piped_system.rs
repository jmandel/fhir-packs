//! `$lookup` with `system=<url>|<version>`. FHIRsmith (2e898cf8, tx/provider.js
//! getCodeSystemProvider) reads the part after the bar as the version. Its answers:
//! `system=http://terminology.hl7.org/CodeSystem/v2-0006|2.4&code=FUL&version=2.4` is the same
//! 200 as `system=…/v2-0006&version=2.4`, with `system` reported without the version;
//! `…v2-0006|2.4&code=FUL&version=0006` is 422, issue code `processing`,
//! "Version inconsistent in http://terminology.hl7.org/CodeSystem/v2-0006|2.4: 2.4 vs 0006".
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

fn lookup(system: &str, version: Option<&str>) -> Result<Value, fhirsmith_next::TxError> {
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![
                json!({"resourceType":"CodeSystem","url":"urn:test:piped","version":"2.4",
                "status":"active","content":"complete",
                "concept":[{"code":"FUL","display":"Christian: Full Gospel"}]}),
            ],
        )
        .unwrap(),
    );
    let mut parameter = vec![
        json!({"name":"system","valueUri":system}),
        json!({"name":"code","valueCode":"FUL"}),
    ];
    if let Some(v) = version {
        parameter.push(json!({"name":"version","valueString":v}));
    }
    let p = json!({"resourceType":"Parameters","parameter":parameter});
    execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p)
}

fn value<'a>(out: &'a Value, name: &str) -> &'a Value {
    out["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .map(|p| p.get("valueUri").or(p.get("valueString")).unwrap())
        .unwrap()
}

#[test]
fn a_version_inside_the_system_is_the_version() {
    let plain = lookup("urn:test:piped", Some("2.4")).unwrap();
    for piped in [
        lookup("urn:test:piped|2.4", Some("2.4")).unwrap(),
        lookup("urn:test:piped|2.4", None).unwrap(),
    ] {
        assert_eq!(piped, plain);
        assert_eq!(value(&piped, "system"), "urn:test:piped");
        assert_eq!(value(&piped, "version"), "2.4");
    }
}

#[test]
fn a_different_stated_version_is_refused() {
    let e = lookup("urn:test:piped|2.4", Some("0006")).unwrap_err();
    assert_eq!(e.status, 422);
    assert_eq!(e.code, "processing");
    assert_eq!(
        e.message,
        "Version inconsistent in urn:test:piped|2.4: 2.4 vs 0006"
    );
}
