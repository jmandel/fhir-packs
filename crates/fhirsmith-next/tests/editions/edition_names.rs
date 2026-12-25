//! The two names of an edition: `CodeSystem.name` of the resource the catalog lists and
//! reads for it, and the `name` `$lookup` reports. The SNOMED CT importer writes FHIRsmith's
//! provider name (`SCT <edition code>`, here `SCT Unknown Edition` for an invented module)
//! into `code_system.resource`; without `compatibility.lookupNameIsTitle` `$lookup` reports
//! `code_system.name`. A manifest's `name` and
//! `lookup_name` on the edition's entry take precedence over both.
use crate::common::synthetic_snomed as synthetic;
use fhirsmith_next::{Catalog, EditionOverrides, engine::execute};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use synthetic::{SCT, VERSION, build, code};

fn names(edition: &Path, languages: &[Option<&str>]) -> (String, Vec<String>) {
    named(edition, EditionOverrides::default(), languages)
}

fn named(
    edition: &Path,
    overrides: EditionOverrides,
    languages: &[Option<&str>],
) -> (String, Vec<String>) {
    let catalog = Arc::new(
        Catalog::load_editions(vec![(edition.to_path_buf(), overrides)], vec![], None).unwrap(),
    );
    let none = json!({"resourceType":"Parameters","parameter":[]});
    let resources = catalog.view(vec![], &none).resources("CodeSystem");
    let resource = resources
        .iter()
        .find(|r| r["url"] == SCT && r["version"] == VERSION)
        .expect("the edition's resource");
    let lookups = languages
        .iter()
        .map(|language| {
            let mut parameter = vec![
                json!({"name":"system","valueUri":SCT}),
                json!({"name":"code","valueCode":code(101)}),
            ];
            if let Some(language) = language {
                parameter.push(json!({"name":"displayLanguage","valueCode":language}));
            }
            let p = json!({"resourceType":"Parameters","parameter":parameter});
            let answer: Value =
                execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p).unwrap();
            answer["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .find(|x| x["name"] == "name")
                .unwrap()["valueString"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    (resource["name"].as_str().unwrap().to_owned(), lookups)
}

/// A copy of the edition with these settings: `resource.name` and `catalogId` (the name and
/// id of `code_system.resource`), `lookup.name` (`compatibility.lookupNameIsTitle`) and `titles` (meta).
fn with_config(base: &Path, path: &Path, rows: &[(&str, &str)]) {
    std::fs::copy(base, path).unwrap();
    let db = rusqlite::Connection::open(path).unwrap();
    let stored: String = db
        .query_row("SELECT resource FROM code_system WHERE served=1", [], |r| {
            r.get(0)
        })
        .unwrap();
    let mut resource: Value = serde_json::from_str(&stored).unwrap();
    for (key, value) in rows {
        match *key {
            "resource.name" => resource["name"] = json!(value),
            "catalogId" => resource["id"] = json!(value),
            "lookup.name" => {
                assert_eq!(*value, "title");
                db.execute(
                    "UPDATE meta SET value=json_set(value,'$.lookupNameIsTitle',json('true')) WHERE key='compatibility'",
                    [],
                )
                .unwrap();
            }
            "titles" => {
                db.execute("INSERT INTO meta VALUES('titles',?)", [value])
                    .unwrap();
            }
            other => panic!("no setting {other}"),
        }
    }
    db.execute(
        "UPDATE code_system SET resource=? WHERE served=1",
        [resource.to_string()],
    )
    .unwrap();
}

#[test]
fn resource_and_lookup_names_follow_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base.db");
    build(&base);
    let languages = [None, Some("fr-CA"), Some("de,fr"), Some("de")];
    let stored = "Invented SNOMED CT edition".to_owned();
    assert_eq!(
        names(&base, &languages),
        ("SCT Unknown Edition".to_owned(), vec![stored.clone(); 4])
    );

    let resource_only = dir.path().join("resource-only.db");
    with_config(&base, &resource_only, &[("resource.name", "SCT Invented")]);
    assert_eq!(
        names(&resource_only, &languages),
        ("SCT Invented".to_owned(), vec![stored.clone(); 4])
    );

    let both = dir.path().join("both.db");
    with_config(
        &base,
        &both,
        &[
            ("resource.name", "SCT Invented"),
            ("lookup.name", "title"),
            (
                "titles",
                r#"{"en":"Invented edition","fr":"Édition inventée"}"#,
            ),
        ],
    );
    assert_eq!(
        names(&both, &languages),
        (
            "SCT Invented".to_owned(),
            [
                "Invented edition",
                "Édition inventée",
                "Édition inventée",
                "Invented edition"
            ]
            .map(String::from)
            .to_vec()
        )
    );
}

/// The id the catalog lists an edition under: the one the manifest assigns, else the
/// id of the edition's `code_system.resource` (the importer writes `x-SCT-<module>-<date>`).
#[test]
fn edition_id_follows_the_manifest_then_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base.db");
    build(&base);
    let configured = dir.path().join("configured.db");
    with_config(&base, &configured, &[("catalogId", "x-configured")]);
    let id = |path: &Path, assigned: Option<&str>| {
        let catalog = Arc::new(
            Catalog::load_editions(
                vec![(
                    path.to_path_buf(),
                    EditionOverrides {
                        id: assigned.map(str::to_owned),
                        ..Default::default()
                    },
                )],
                vec![],
                None,
            )
            .unwrap(),
        );
        let none = json!({"resourceType":"Parameters","parameter":[]});
        let view = catalog.view(vec![], &none);
        let (total, rows) = view.rest_page("CodeSystem", None, 0, 5, |r| {
            r["url"] == SCT && r["version"] == VERSION
        });
        assert_eq!(total, 1);
        let id = rows[0]["id"].as_str().unwrap().to_owned();
        assert_eq!(view.rest_page("CodeSystem", Some(&id), 0, 1, |_| true).0, 1);
        id
    };
    let module = VERSION.split('/').nth(4).unwrap();
    let date = VERSION.rsplit('/').next().unwrap();
    assert_eq!(id(&base, None), format!("x-SCT-{module}-{date}"));
    assert_eq!(id(&configured, None), "x-configured");
    assert_eq!(id(&configured, Some("x-assigned")), "x-assigned");
    assert_eq!(id(&base, Some("x-assigned")), "x-assigned");
    assert!(
        Catalog::load_editions(
            vec![(
                base.clone(),
                EditionOverrides {
                    id: Some("not an id".into()),
                    ..Default::default()
                }
            )],
            vec![],
            None
        )
        .is_err()
    );
}

/// The manifest's `name` renames the resource and `lookup_name` the `$lookup` name, each
/// over the file's resource name and lookup name; either alone leaves the other as the
/// file has it.
#[test]
fn manifest_names_take_precedence_over_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base.db");
    build(&base);
    let both = dir.path().join("both.db");
    with_config(
        &base,
        &both,
        &[
            ("resource.name", "SCT Invented"),
            ("lookup.name", "title"),
            (
                "titles",
                r#"{"en":"Invented edition","fr":"Édition inventée"}"#,
            ),
        ],
    );
    let languages = [None, Some("fr")];
    let stored = "Invented SNOMED CT edition";
    let set = |name: Option<&str>, lookup_name: Option<&str>| EditionOverrides {
        name: name.map(str::to_owned),
        lookup_name: lookup_name.map(str::to_owned),
        ..Default::default()
    };
    let expect =
        |name: &str, lookups: [&str; 2]| (name.to_owned(), lookups.map(String::from).to_vec());
    for (edition, overrides, expected) in [
        (
            &base,
            set(Some("SCT X"), None),
            expect("SCT X", [stored, stored]),
        ),
        (
            &base,
            set(None, Some("SNOMED CT X")),
            expect("SCT Unknown Edition", ["SNOMED CT X", "SNOMED CT X"]),
        ),
        (
            &both,
            set(Some("SCT X"), None),
            expect("SCT X", ["Invented edition", "Édition inventée"]),
        ),
        (
            &both,
            set(None, Some("SNOMED CT X")),
            expect("SCT Invented", ["SNOMED CT X", "SNOMED CT X"]),
        ),
        (
            &both,
            set(Some("SCT X"), Some("SNOMED CT X")),
            expect("SCT X", ["SNOMED CT X", "SNOMED CT X"]),
        ),
    ] {
        assert_eq!(named(edition, overrides, &languages), expected);
    }
}
