//! Property names read through each edition's one table (task 191,
//! docs/design/property-names.md): what `$expand` and `$lookup` list for a requested name.
//!
//! cargo test --release --test property_names -- --include-ignored
use crate::common::editions as edition_files;
use crate::common::fhir::run;
use fhirsmith_next::Catalog;
use serde_json::json;
use std::sync::Arc;

const SCT: &str = "http://snomed.info/sct";

/// The property codes `$lookup` lists for `code` with these `property` parameters.
fn lookup(catalog: &Arc<Catalog>, system: &str, code: &str, names: &[&str]) -> Vec<String> {
    let mut parameter = vec![
        json!({"name":"system","valueUri":system}),
        json!({"name":"code","valueCode":code}),
    ];
    parameter.extend(
        names
            .iter()
            .map(|n| json!({"name":"property","valueCode":n})),
    );
    let out = run(catalog, "CodeSystem", "lookup", parameter);
    let params = out["parameter"].as_array().cloned().unwrap_or_default();
    (params.iter().filter(|p| p["name"] == "property"))
        .filter_map(|p| p["part"][0]["valueCode"].as_str().map(str::to_owned))
        .collect()
}

/// The property codes the rows of an `$expand` of a whole system list.
fn expand(catalog: &Arc<Catalog>, system: &str, names: &[&str]) -> Vec<String> {
    let mut parameter = vec![
        json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"system":system}]}}}),
        json!({"name":"count","valueInteger":200}),
    ];
    parameter.extend(
        names
            .iter()
            .map(|n| json!({"name":"property","valueString":n})),
    );
    let out = run(catalog, "ValueSet", "expand", parameter);
    // (R4: each property is an extension of the row, its code a sub-extension)
    let mut codes: Vec<String> = (out["expansion"]["contains"].as_array().into_iter())
        .flatten()
        .flat_map(|row| row["extension"].as_array().cloned().unwrap_or_default())
        .filter(|e| {
            e["url"]
                .as_str()
                .is_some_and(|u| u.ends_with("contains.property"))
        })
        .flat_map(|e| e["extension"].as_array().cloned().unwrap_or_default())
        .filter(|e| e["url"] == "code")
        .filter_map(|e| e["valueCode"].as_str().map(str::to_owned))
        .collect();
    codes.sort();
    codes.dedup();
    codes
}

/// FHIRsmith's resource provider lists a property by its own code only (cs-cs.js
/// extendLookup); `module` for `moduleId` is the SNOMED CT provider's (cs-snomed.js).
#[test]
fn module_is_understood_by_a_snomed_edition_only() {
    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![
                json!({"resourceType":"CodeSystem","url":SCT,"version":"test",
                "status":"active","content":"fragment",
                "property":[{"code":"moduleId","type":"code"}],
                "concept":[{"code":"22298006","display":"Myocardial infarction",
                    "property":[{"code":"moduleId","valueCode":"900000000000207008"}]}]}),
            ],
        )
        .unwrap(),
    );
    assert_eq!(
        lookup(&catalog, SCT, "22298006", &["moduleId"]),
        ["moduleId"]
    );
    assert!(lookup(&catalog, SCT, "22298006", &["module"]).is_empty());
}

#[test]
#[ignore = "requires the SNOMED CT fixtures"]
fn module_lists_module_id_in_lookup_of_a_snomed_edition() {
    let path = edition_files::fixtures_dir().join("sct-intl-20260701-lo.db");
    let catalog = edition_files::shared_catalog([path]);
    assert_eq!(lookup(&catalog, SCT, "22298006", &["module"]), ["moduleId"]);
    // `$expand` matches the reported name only (FHIRsmith expand.js)
    assert!(expand(&catalog, SCT, &["module"]).is_empty());
    assert_eq!(expand(&catalog, SCT, &["moduleId"]), ["moduleId"]);
}

/// NDC `kind` and ICD-11 `residual` are filters: FHIRsmith's NDC expansion properties are
/// its `extendLookup`'s (cs-ndc.js `_propertiesFromLookup`), which never adds `kind`, and
/// ICD-11's `properties()` (cs-icd11.js) has no `residual`. No row or lookup lists them.
#[test]
#[ignore = "requires the NDC and ICD-11 editions"]
fn ndc_kind_and_icd11_residual_are_listed_nowhere() {
    for (path, system, code, name) in [
        (
            edition_files::edition_dir().join("ndc-20261117-t1.db"),
            "http://hl7.org/fhir/sid/ndc",
            "0002-0800",
            "kind",
        ),
        (
            edition_files::edition_dir().join("icd11-mms-2026-01-t1.db"),
            "http://id.who.int/icd/release/11/mms",
            "1A00",
            "residual",
        ),
    ] {
        let catalog = edition_files::shared_catalog([path]);
        assert!(!expand(&catalog, system, &[name]).iter().any(|c| c == name));
        let all = expand(&catalog, system, &["*"]);
        assert!(all.len() > 3 && !all.iter().any(|c| c == name), "{all:?}");
        for names in [&[name][..], &["*"], &[]] {
            assert!(
                !lookup(&catalog, system, code, names)
                    .iter()
                    .any(|c| c == name)
            );
        }
    }
}
