//! Loaded resources are served in the id space of their source, as FHIRsmith serves
//! them (tx/library/resource-ids.js, tx/library.js assignIds).
use fhirsmith_next::{Catalog, IdSpace, Indexed};
use serde_json::{Value, json};
use std::sync::Arc;

fn bound(resources: Vec<(Value, &str, usize)>) -> Arc<Catalog> {
    Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .bind_resources_in_id_spaces(
                resources
                    .into_iter()
                    .map(|(resource, space, position)| {
                        (
                            Arc::new(Indexed::new(resource)),
                            Some(IdSpace {
                                space: space.into(),
                                position,
                                vsac: false,
                            }),
                        )
                    })
                    .collect(),
            ),
    )
}

fn ids(catalog: &Arc<Catalog>, kind: &str, url: &str) -> Vec<String> {
    let p = json!({});
    let (total, rows) = catalog
        .view(vec![], &p)
        .rest_page(kind, None, 0, 10, |r| r["url"] == url);
    assert_eq!(total, rows.len());
    rows.iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn an_id_is_the_source_space_then_the_authored_id() {
    let cs = |id: Option<&str>, url: &str, version: &str| {
        let mut r = json!({"resourceType":"CodeSystem","url":url,"version":version,
            "status":"active","content":"complete","concept":[{"code":"a"}]});
        if let Some(id) = id {
            r["id"] = id.into();
        }
        r
    };
    let vs = |id: &str, url: &str| json!({"resourceType":"ValueSet","id":id,"url":url,"version":"1","status":"active"});
    let catalog = bound(vec![
        (cs(Some("marital"), "urn:test:marital", "1"), "core", 1),
        (cs(Some("marital"), "urn:test:marital", "2"), "tho", 1),
        // a code system with no id is named by its position in its source
        (cs(None, "urn:test:anonymous", "1"), "7", 1),
        // each source's copy of a value set is listed
        (vs("common", "urn:test:common"), "core", 1),
        (vs("common", "urn:test:common"), "9", 1),
        // one code system answers for a url and version: the one loaded last
        (cs(Some("first"), "urn:test:twice", "1"), "3", 1),
        (cs(Some("second"), "urn:test:twice", "1"), "4", 1),
    ]);
    assert_eq!(
        ids(&catalog, "CodeSystem", "urn:test:marital"),
        ["core-marital", "tho-marital"]
    );
    assert_eq!(ids(&catalog, "CodeSystem", "urn:test:anonymous"), ["7-1"]);
    assert_eq!(
        ids(&catalog, "ValueSet", "urn:test:common"),
        ["9-common", "core-common"]
    );
    assert_eq!(ids(&catalog, "CodeSystem", "urn:test:twice"), ["4-second"]);
    let p = json!({});
    let view = catalog.view(vec![], &p);
    let read = |kind: &str, id: &str| view.rest_page(kind, Some(id), 0, 1, |_| true);
    let (total, rows) = read("CodeSystem", "tho-marital");
    assert_eq!((total, &rows[0]["version"]), (1, &json!("2")));
    assert_eq!(rows[0]["id"], "tho-marital");
    assert_eq!(read("ValueSet", "9-common").0, 1);
    // no resource is served under the id it has in its source
    for (kind, raw) in [("CodeSystem", "marital"), ("ValueSet", "common")] {
        assert_eq!(read(kind, raw).0, 0);
    }
}

// A search lists resources by id, compared as FHIRsmith's default `_sort=id` does
// (tx/workers/search.js sortResults, String.localeCompare): numbered sources before
// `core-`, upper and lower case together, whatever order the sources were loaded in.
// A resource the request supplies takes its place among them.
#[test]
fn search_lists_resources_in_id_collation_order() {
    let vs = |id: &str| json!({"resourceType":"ValueSet","id":id,"url":format!("urn:test:{id}"),"version":"1","status":"active"});
    let catalog = bound(vec![
        (vs("FHIR-version"), "core", 1),
        (vs("abstract-types"), "core", 1),
        (vs("Zeta"), "core", 1),
        (vs("v3-ActCode"), "1", 1),
        (vs("accepting-patients"), "1", 1),
        (vs("b"), "10", 1),
        (vs("a"), "2", 1),
    ]);
    let p = json!({});
    let page = |view: &fhirsmith_next::View, offset, count| -> Vec<String> {
        view.rest_page("ValueSet", None, offset, count, |_| true)
            .1
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let expected = [
        "1-accepting-patients",
        "1-v3-ActCode",
        "10-b",
        "2-a",
        "core-abstract-types",
        "core-FHIR-version",
        "core-Zeta",
    ];
    let view = catalog.view(vec![], &p);
    assert_eq!(page(&view, 0, 10), expected);
    assert_eq!(page(&view, 2, 3), expected[2..5]);
    let own = json!({"resourceType":"ValueSet","id":"1-zz","url":"urn:test:own","status":"active"});
    let view = catalog.view(vec![own], &p);
    let mut with_own = expected.to_vec();
    with_own.insert(2, "1-zz");
    assert_eq!(page(&view, 0, 10), with_own);
}
