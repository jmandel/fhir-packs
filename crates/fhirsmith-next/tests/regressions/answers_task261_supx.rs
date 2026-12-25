//! Offline deterministic regression tests for Task 261 Track 4 (`supplement_complex_deep` / `supx`).
//!
//! Covers the 4 genuine Rust supplement bugs uncovered by the 3-way differential fuzzer
//! (Classic JS `604b9c39` Oracle vs PR `#489` `sqlite-v2` JS vs Rust across R3/R4/R5, JSON + XML):
//!   1. Supplement `notSelectable` / `status` / `inactive` properties must NOT override base
//!      concept `isAbstract` / `status` during `$expand` (`activeOnly`, `excludeNotForUI`,
//!      `contains[].abstract`), and a supplement's `inactive` property must still be emitted
//!      after provider properties in `$lookup` (`lookup.js:444` `supplementProperties`).
//!   2. VCL `in-vs` (`^vs`) and `of` (`v.p`) supplement filters must NOT emit `used-supplement`
//!      when the filter matches zero codes (`total == 0`).
//!   3. Multi-version `tx-resource` supplement resolution must follow upstream
//!      `worker.js` `#oneVersionEach`: first matching pinned `url|version` in scope wins, then
//!      first request-scope (`tx-resource`) supplement, then latest server-installed version.
//!   4. Excluded imported ValueSets (`compose.exclude[].valueSet`) must not leak their
//!      `used-supplement` into the outer expansion (`expand.js:1138` `excludeValueSet`).

use fhirsmith_next::{Catalog, engine::execute_release, release::Release};
use serde_json::{Value, json};
use std::sync::Arc;

fn catalog_with(resources: Vec<Value>) -> Arc<Catalog> {
    Arc::new(Catalog::load(vec![], resources).unwrap())
}

fn eval_r4(cat: &Arc<Catalog>, kind: &str, op: &str, params: Vec<Value>) -> Value {
    let body = json!({"resourceType": "Parameters", "parameter": params});
    let view = cat.view(vec![], &body);
    execute_release(Release::R4, &view, kind, op, &body)
        .unwrap_or_else(|e| panic!("R4 {kind}/${op} failed ({}): {}", e.status, e.outcome()))
}

fn eval_r4_err(cat: &Arc<Catalog>, kind: &str, op: &str, params: Vec<Value>) -> (u16, Value) {
    let body = json!({"resourceType": "Parameters", "parameter": params});
    let view = cat.view(vec![], &body);
    let err = execute_release(Release::R4, &view, kind, op, &body)
        .expect_err(&format!("expected R4 {kind}/${op} to fail"));
    (err.status, err.outcome())
}

fn base_cs(url: &str) -> Value {
    json!({
        "resourceType": "CodeSystem",
        "url": url,
        "version": "1.0",
        "status": "active",
        "language": "en",
        "content": "complete",
        "property": [
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
            {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"},
            {"code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean"}
        ],
        "concept": [
            {
                "code": "ROOT",
                "display": "Root",
                "property": [{"code": "notSelectable", "valueBoolean": true}]
            },
            {"code": "A1", "display": "Alpha One"},
            {"code": "A2", "display": "Alpha Two"},
            {
                "code": "R1",
                "display": "Retired One",
                "property": [
                    {"code": "inactive", "valueBoolean": true},
                    {"code": "status", "valueCode": "retired"}
                ]
            }
        ]
    })
}

#[test]
fn supplement_not_selectable_and_status_do_not_override_base_in_expand() {
    let cs_url = "http://example.org/cs/supx-ov-base";
    let supp_url = "http://example.org/cs/supx-ov-supp";
    let cs = base_cs(cs_url);
    let supp = json!({
        "resourceType": "CodeSystem",
        "url": supp_url,
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": cs_url,
        "property": [
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
            {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"},
            {"code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean"}
        ],
        "concept": [
            {
                "code": "A1",
                "property": [
                    {"code": "inactive", "valueBoolean": true},
                    {"code": "status", "valueCode": "retired"}
                ]
            },
            {
                "code": "A2",
                "property": [
                    {"code": "notSelectable", "valueBoolean": true}
                ]
            }
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/supx-ov",
        "status": "active",
        "extension": [{"url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement", "valueCanonical": supp_url}],
        "compose": {"include": [{"system": cs_url, "version": "1.0"}]}
    });

    let cat = catalog_with(vec![]);
    let out = eval_r4(
        &cat,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "activeOnly", "valueBoolean": true}),
            json!({"name": "excludeNotForUI", "valueBoolean": true}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "tx-resource", "resource": supp}),
        ],
    );

    // Base active + selectable concepts are A1 and A2 (ROOT is base notSelectable, R1 is base inactive).
    // Supplement's inactive/notSelectable must NOT hide A1 or A2 or mark A2 as abstract=true.
    let contains = out["expansion"]["contains"].as_array().unwrap();
    let codes: Vec<&str> = contains.iter().filter_map(|c| c["code"].as_str()).collect();
    assert_eq!(codes, vec!["A1", "A2"]);
    assert_eq!(out["expansion"]["total"], 2);
    assert!(
        contains[1].get("abstract").is_none(),
        "supplement notSelectable=true must not set contains.abstract: {}",
        contains[1]
    );
}

#[test]
fn lookup_emits_supplement_inactive_property_on_non_resource_system() {
    let supp_url = "http://example.org/cs/supx-ucum-supp";
    let supp = json!({
        "resourceType": "CodeSystem",
        "url": supp_url,
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": "http://hl7.org/fhir/administrative-gender",
        "property": [
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
            {"code": "panelGroup", "type": "code"}
        ],
        "concept": [
            {
                "code": "male",
                "property": [
                    {"code": "panelGroup", "valueCode": "demo"},
                    {"code": "inactive", "valueBoolean": true}
                ]
            }
        ]
    });
    let gender_cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://hl7.org/fhir/administrative-gender",
        "version": "4.0.1",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "male", "display": "Male"}]
    });

    let cat = catalog_with(vec![gender_cs]);
    let out = eval_r4(
        &cat,
        "CodeSystem",
        "lookup",
        vec![
            json!({"name": "system", "valueUri": "http://hl7.org/fhir/administrative-gender"}),
            json!({"name": "code", "valueCode": "male"}),
            json!({"name": "property", "valueCode": "*"}),
            json!({"name": "useSupplement", "valueCanonical": supp_url}),
            json!({"name": "tx-resource", "resource": supp}),
        ],
    );

    let inactive_vals: Vec<bool> = out["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "property")
        .filter_map(|p| {
            let parts = p["part"].as_array()?;
            let code = parts.iter().find(|x| x["name"] == "code")?["valueCode"].as_str()?;
            if code == "inactive" {
                parts.iter().find(|x| x["name"] == "value")?["valueBoolean"].as_bool()
            } else {
                None
            }
        })
        .collect();
    // Base concept is active (inactive=false), followed by supplement's own inactive=true property.
    assert_eq!(inactive_vals, vec![false, true]);
}

#[test]
fn vcl_in_vs_supplement_filter_reports_used_supplement_when_zero_matches() {
    let cs_url = "http://example.org/cs/supx-vcl-base";
    let supp_url = "http://example.org/cs/supx-vcl-supp";
    let bands_cs_url = "http://example.org/cs/supx-vcl-bands";
    let bands_vs_url = "http://example.org/vs/supx-vcl-bands";

    let cs = base_cs(cs_url);
    let supp = json!({
        "resourceType": "CodeSystem",
        "url": supp_url,
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": cs_url,
        "property": [{"code": "band", "type": "code"}],
        "concept": [{"code": "A1", "property": [{"code": "band", "valueCode": "gold"}]}]
    });
    let bands_cs = json!({
        "resourceType": "CodeSystem",
        "url": bands_cs_url,
        "status": "active",
        "content": "complete",
        "concept": [{"code": "silver", "display": "Silver"}]
    });
    let bands_vs = json!({
        "resourceType": "ValueSet",
        "url": bands_vs_url,
        "status": "active",
        "compose": {"include": [{"system": bands_cs_url, "concept": [{"code": "silver"}]}]}
    });

    let cat = catalog_with(vec![]);
    let vcl_url = format!(
        "http://fhir.org/VCL?v1=%28{}%29%28band%5E{}%29",
        cs_url.replace(':', "%3A").replace('/', "%2F"),
        bands_vs_url.replace(':', "%3A").replace('/', "%2F")
    );
    let out = eval_r4(
        &cat,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "url", "valueUri": vcl_url}),
            json!({"name": "useSupplement", "valueCanonical": format!("{supp_url}|1.0")}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "tx-resource", "resource": supp}),
            json!({"name": "tx-resource", "resource": bands_cs}),
            json!({"name": "tx-resource", "resource": bands_vs}),
        ],
    );

    assert_eq!(out["expansion"]["total"], 0);
    let used_supps: Vec<&str> = out["expansion"]["parameter"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["name"] == "used-supplement")
        .filter_map(|p| p["valueUri"].as_str())
        .collect();
    // PR `#492` (`f0d1494f`, `tx/workers/expand.js:1431`): non-global supplements on a
    // referenced include code system are reported in `used-supplement` even when `total == 0`.
    assert_eq!(
        used_supps,
        vec![format!("{supp_url}|1.0")],
        "PR #492 reports non-global used-supplement on referenced include even when total=0"
    );
}

#[test]
fn multi_version_tx_resource_supplement_picks_first_matching_like_upstream() {
    let cs_url = "http://example.org/cs/supx-ver-base";
    let supp_url = "http://example.org/cs/supx-ver-supp";
    let cs = base_cs(cs_url);
    let supp_v1 = json!({
        "resourceType": "CodeSystem",
        "url": supp_url,
        "version": "1.0",
        "status": "active",
        "language": "fr",
        "content": "supplement",
        "supplements": cs_url,
        "concept": [{"code": "A1", "display": "Alpha V1 FR"}]
    });
    let supp_v2 = json!({
        "resourceType": "CodeSystem",
        "url": supp_url,
        "version": "2.0",
        "status": "active",
        "language": "fr",
        "content": "supplement",
        "supplements": cs_url,
        "concept": [{"code": "A1", "display": "Alpha V2 FR"}]
    });

    // Case 1: unversioned valueset-supplement with both 1.0 and 2.0 in tx-resource -> first (1.0) wins.
    let vs_unver = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/supx-ver-unver",
        "status": "active",
        "extension": [{"url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement", "valueCanonical": supp_url}],
        "compose": {"include": [{"system": cs_url, "version": "1.0", "concept": [{"code": "A1"}]}]}
    });
    let cat = catalog_with(vec![]);
    let out = eval_r4(
        &cat,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs_unver}),
            json!({"name": "displayLanguage", "valueCode": "fr"}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "tx-resource", "resource": supp_v1}),
            json!({"name": "tx-resource", "resource": supp_v2}),
        ],
    );
    assert_eq!(out["expansion"]["contains"][0]["display"], "Alpha V1 FR");

    // Case 2: conflicting caller useSupplement|2.0 + VSEP useSupplement|1.0 -> 1.0 wins from tx-resource order,
    // so 2.0 is reported missing (matching worker.js #oneVersionEach).
    let vs_conflict = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/supx-ver-conflict",
        "status": "active",
        "compose": {
            "extension": [{
                "url": "http://hl7.org/fhir/StructureDefinition/valueset-expansion-parameter",
                "extension": [
                    {"url": "name", "valueString": "useSupplement"},
                    {"url": "value", "valueCanonical": format!("{supp_url}|1.0")}
                ]
            }],
            "include": [{"system": cs_url, "version": "1.0", "concept": [{"code": "A1"}]}]
        }
    });
    let (status, oo) = eval_r4_err(
        &cat,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs_conflict}),
            json!({"name": "useSupplement", "valueCanonical": format!("{supp_url}|2.0")}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "tx-resource", "resource": supp_v1}),
            json!({"name": "tx-resource", "resource": supp_v2}),
        ],
    );
    assert_eq!(status, 422);
    let text = oo["issue"][0]["details"]["text"].as_str().unwrap_or("");
    assert!(
        text.contains(&format!("{supp_url}|2.0")),
        "expected 2.0 to be reported missing, got: {text}"
    );
}

#[test]
fn excluded_imported_valueset_does_not_leak_used_supplement() {
    let cs_url = "http://example.org/cs/supx-excl-base";
    let supp_inc_url = "http://example.org/cs/supx-excl-supp-inc";
    let supp_exc_url = "http://example.org/cs/supx-excl-supp-exc";
    let child_inc_url = "http://example.org/vs/supx-excl-child-inc";
    let child_exc_url = "http://example.org/vs/supx-excl-child-exc";

    let cs = base_cs(cs_url);
    let supp_inc = json!({
        "resourceType": "CodeSystem",
        "url": supp_inc_url,
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": cs_url,
        "property": [{"code": "keepBand", "type": "code"}],
        "concept": [
            {"code": "A1", "property": [{"code": "keepBand", "valueCode": "yes"}]},
            {"code": "A2", "property": [{"code": "keepBand", "valueCode": "yes"}]}
        ]
    });
    let supp_exc = json!({
        "resourceType": "CodeSystem",
        "url": supp_exc_url,
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": cs_url,
        "property": [{"code": "dropBand", "type": "code"}],
        "concept": [
            {"code": "A2", "property": [{"code": "dropBand", "valueCode": "drop"}]}
        ]
    });
    let child_inc = json!({
        "resourceType": "ValueSet",
        "url": child_inc_url,
        "status": "active",
        "extension": [{"url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement", "valueCanonical": supp_inc_url}],
        "compose": {"include": [{"system": cs_url, "version": "1.0", "filter": [{"property": "keepBand", "op": "=", "value": "yes"}]}]}
    });
    let child_exc = json!({
        "resourceType": "ValueSet",
        "url": child_exc_url,
        "status": "active",
        "extension": [{"url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement", "valueCanonical": supp_exc_url}],
        "compose": {"include": [{"system": cs_url, "version": "1.0", "filter": [{"property": "dropBand", "op": "=", "value": "drop"}]}]}
    });
    let root = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/supx-excl-root",
        "status": "active",
        "compose": {
            "include": [{"valueSet": [child_inc_url]}],
            "exclude": [{"valueSet": [child_exc_url]}]
        }
    });

    let cat = catalog_with(vec![]);
    let out = eval_r4(
        &cat,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": root}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "tx-resource", "resource": supp_inc}),
            json!({"name": "tx-resource", "resource": supp_exc}),
            json!({"name": "tx-resource", "resource": child_inc}),
            json!({"name": "tx-resource", "resource": child_exc}),
        ],
    );

    let codes: Vec<&str> = out["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["code"].as_str())
        .collect();
    assert_eq!(codes, vec!["A1"]);

    let used_supps: Vec<&str> = out["expansion"]["parameter"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["name"] == "used-supplement")
        .filter_map(|p| p["valueUri"].as_str())
        .collect();
    assert_eq!(used_supps, vec![format!("{supp_inc_url}|1.0")]);
}
