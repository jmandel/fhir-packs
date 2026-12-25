//! Task 242 core parity regressions:
//! 1. `$translate` `group.unmapped` omits fabricated `equivalence` when no relationship is stated
//! 2. `$translate` SNOMED `?fhir_cm=` rejects unknown refsets (e.g. `447562003`) with 404 before
//!    R5 `reverse` validation, even when the coding system is non-SNOMED (e.g. ICD-10)
//! 3. `$expand` inline-only `valueSet` cycles return 422 `VS_EXP_IMPORT_UNK` (matching JS
//!    `findValueSet`), while `tx-resource`/catalog cycles still return 400 `VALUESET_CIRCULAR_REFERENCE`
//! 4. `$expand` does not synthesize `child` properties on FHIR CodeSystems and matches `property`
//!    parameters by code only (not by property URI)
//! 5. REST `_search` unrecognized `_sort` (`None`) uses ASCII filename listed order (`FHIR-version`
//!    before `abstract-types`) and `_sort=version` ties follow JS internal provider registration order
use fhirsmith_next::{
    Catalog, IdSpace, Indexed, TxError, engine::execute_release, release::Release,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

fn tx(resource: Value) -> Value {
    json!({"name": "tx-resource", "resource": resource})
}

fn run_release(
    catalog: &Arc<Catalog>,
    release: Release,
    kind: &str,
    operation: &str,
    parameter: Vec<Value>,
) -> Result<Value, TxError> {
    let p = json!({"resourceType": "Parameters", "parameter": parameter});
    let view = catalog.view(vec![], &p);
    execute_release(release, &view, kind, operation, &p)
}

fn empty_catalog() -> Arc<Catalog> {
    Arc::new(Catalog::load(vec![], vec![]).unwrap())
}

#[test]
fn translate_unmapped_omits_fabricated_equivalence_on_r4_and_preserves_explicit_r5_relationship() {
    let catalog = empty_catalog();
    let src_cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:tr:src",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "A"}, {"code": "U"}]
    });
    let tgt_cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:tr:tgt",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "B"}, {"code": "U"}, {"code": "FALLBACK"}]
    });

    // R4 unmapped mode: provided (no relationship element exists in R4)
    let cm_provided = json!({
        "resourceType": "ConceptMap",
        "url": "urn:test:cm:provided",
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "urn:test:tr:src",
            "target": "urn:test:tr:tgt",
            "element": [{"code": "A", "target": [{"code": "B", "equivalence": "equivalent"}]}],
            "unmapped": {"mode": "provided"}
        }]
    });
    let r4_provided = run_release(
        &catalog,
        Release::R4,
        "ConceptMap",
        "translate",
        vec![
            json!({"name": "url", "valueUri": "urn:test:cm:provided"}),
            json!({"name": "system", "valueUri": "urn:test:tr:src"}),
            json!({"name": "code", "valueCode": "U"}),
            tx(cm_provided),
            tx(src_cs.clone()),
            tx(tgt_cs.clone()),
        ],
    )
    .unwrap();
    let match_parts: Vec<&str> = r4_provided["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "match")
        .unwrap()["part"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        match_parts,
        vec!["concept", "sourceConcept", "originMap", "source"],
        "R4 unmapped provided must not fabricate equivalence: {r4_provided}"
    );

    // R4 unmapped mode: fixed
    let cm_fixed = json!({
        "resourceType": "ConceptMap",
        "url": "urn:test:cm:fixed",
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "urn:test:tr:src",
            "target": "urn:test:tr:tgt",
            "element": [{"code": "A", "target": [{"code": "B", "equivalence": "equivalent"}]}],
            "unmapped": {"mode": "fixed", "code": "FALLBACK"}
        }]
    });
    let r4_fixed = run_release(
        &catalog,
        Release::R4,
        "ConceptMap",
        "translate",
        vec![
            json!({"name": "url", "valueUri": "urn:test:cm:fixed"}),
            json!({"name": "system", "valueUri": "urn:test:tr:src"}),
            json!({"name": "code", "valueCode": "U"}),
            tx(cm_fixed),
            tx(src_cs.clone()),
            tx(tgt_cs.clone()),
        ],
    )
    .unwrap();
    let fixed_parts: Vec<&str> = r4_fixed["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "match")
        .unwrap()["part"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert!(
        !fixed_parts.contains(&"equivalence"),
        "R4 unmapped fixed must not fabricate equivalence: {r4_fixed}"
    );

    // R4 unmapped fixed WITH R5->R4 cross-version relationship extension -> emits equivalence: relatedto
    let cm_fixed_ext = json!({
        "resourceType": "ConceptMap",
        "url": "urn:test:cm:fixed-ext",
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "urn:test:tr:src",
            "target": "urn:test:tr:tgt",
            "element": [{"code": "A", "target": [{"code": "B", "equivalence": "equivalent"}]}],
            "unmapped": {
                "mode": "fixed",
                "code": "FALLBACK",
                "extension": [{
                    "url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ConceptMap.group.unmapped.relationship",
                    "valueCode": "related-to"
                }]
            }
        }]
    });
    let r4_fixed_ext = run_release(
        &catalog,
        Release::R4,
        "ConceptMap",
        "translate",
        vec![
            json!({"name": "url", "valueUri": "urn:test:cm:fixed-ext"}),
            json!({"name": "system", "valueUri": "urn:test:tr:src"}),
            json!({"name": "code", "valueCode": "U"}),
            tx(cm_fixed_ext),
            tx(src_cs.clone()),
            tx(tgt_cs.clone()),
        ],
    )
    .unwrap();
    let ext_eq = r4_fixed_ext["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "match")
        .unwrap()["part"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "equivalence")
        .expect("R4 cross-version unmapped.relationship extension must emit equivalence");
    assert_eq!(ext_eq["valueCode"], "relatedto", "{r4_fixed_ext}");

    // R5 unmapped: omit relationship when absent, emit when explicitly stated
    let cm_r5_explicit = json!({
        "resourceType": "ConceptMap",
        "url": "urn:test:cm:r5-rel",
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "urn:test:tr:src",
            "target": "urn:test:tr:tgt",
            "element": [{"code": "A", "target": [{"code": "B", "relationship": "equivalent"}]}],
            "unmapped": {"mode": "use-source-code", "relationship": "related-to"}
        }]
    });
    let r5_rel = run_release(
        &catalog,
        Release::R5,
        "ConceptMap",
        "translate",
        vec![
            json!({"name": "url", "valueUri": "urn:test:cm:r5-rel"}),
            json!({"name": "system", "valueUri": "urn:test:tr:src"}),
            json!({"name": "code", "valueCode": "U"}),
            tx(cm_r5_explicit),
            tx(src_cs),
            tx(tgt_cs),
        ],
    )
    .unwrap();
    let rel_part = r5_rel["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "match")
        .unwrap()["part"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "relationship");
    assert_eq!(
        rel_part.and_then(|p| p["valueCode"].as_str()),
        Some("related-to")
    );
}

fn build_mini_snomed_edition(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "PRAGMA user_version=1;
        CREATE TABLE code_system(cs_id INTEGER PRIMARY KEY,uri TEXT NOT NULL,version TEXT NOT NULL,
          name,title,description,release_date,content TEXT NOT NULL,case_sensitive,hierarchy_meaning,
          default_language,compositional,served INTEGER NOT NULL,concept_count INTEGER NOT NULL,
          active_count INTEGER NOT NULL,resource);
        CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT NOT NULL) WITHOUT ROWID;
        CREATE TABLE concept(id INTEGER PRIMARY KEY,cs_id INTEGER NOT NULL,code TEXT NOT NULL,
          active INTEGER NOT NULL,display TEXT);
        CREATE UNIQUE INDEX concept_code ON concept(cs_id,code);
        CREATE TABLE item(id INTEGER PRIMARY KEY,concept_id INTEGER NOT NULL,kind INTEGER NOT NULL,
          external_id,cs_id INTEGER NOT NULL,language,use_id,text TEXT NOT NULL,active INTEGER NOT NULL,
          preferred INTEGER NOT NULL DEFAULT 0,rank INTEGER);
        CREATE TABLE item_use(use_id INTEGER PRIMARY KEY,system,code TEXT NOT NULL,display,role,
          as_property,language_display_rank);
        CREATE TABLE property(id INTEGER PRIMARY KEY,cs_id INTEGER NOT NULL,code TEXT NOT NULL,fhir_code,
          also_asked_as,uri,display,concept_id,shape TEXT NOT NULL,role,fhir_type,subject_kind,
          subsumption INTEGER NOT NULL DEFAULT 0,closure_from,refinable INTEGER NOT NULL DEFAULT 0,
          wildcard INTEGER NOT NULL DEFAULT 0,inverse_of,by_target INTEGER NOT NULL DEFAULT 0,
          by_subject INTEGER NOT NULL DEFAULT 0,ordered INTEGER NOT NULL DEFAULT 0,
          lookup TEXT NOT NULL DEFAULT 'default',expansion TEXT NOT NULL DEFAULT 'asked',lookup_rank,
          expansion_rank,true_value,presentation,value_system,internal INTEGER NOT NULL DEFAULT 0,
          alias_parameter,alias_extension,alias_literals,fields,UNIQUE(cs_id,code));
        CREATE TABLE filter(id INTEGER PRIMARY KEY,code,code_pattern,code_any_case INTEGER NOT NULL DEFAULT 0,
          description,operators TEXT NOT NULL,reads TEXT NOT NULL,allowed_values,value_prefix,
          value_case TEXT NOT NULL DEFAULT 'any',value_as_display INTEGER NOT NULL DEFAULT 0,where_literal,
          then_link);
        CREATE TABLE property_member(parent_id,child_id,PRIMARY KEY(parent_id,child_id)) WITHOUT ROWID;
        CREATE TABLE link(subject_id,property_id,group_id,target_id,active,seq,
          PRIMARY KEY(subject_id,property_id,group_id,target_id,active)) WITHOUT ROWID;
        CREATE TABLE literal(subject_id,property_id,group_id,value NOT NULL,active,seq,
          PRIMARY KEY(subject_id,property_id,group_id,value,active)) WITHOUT ROWID;
        CREATE TABLE identifier(property_id,value TEXT NOT NULL,subject_id,resolves INTEGER NOT NULL DEFAULT 0,
          PRIMARY KEY(property_id,value,subject_id)) WITHOUT ROWID;
        CREATE TABLE record(relation_id,subject_id,seq,target_id,active,fields,
          PRIMARY KEY(relation_id,subject_id,seq)) WITHOUT ROWID;
        CREATE TABLE value_label(property_id,value,display,PRIMARY KEY(property_id,value)) WITHOUT ROWID;
        CREATE TABLE mapping(concept_id,property_id,system,version,code,display,relationship,
          PRIMARY KEY(concept_id,system,code)) WITHOUT ROWID;
        CREATE TABLE resource(type,id,url,version,json,PRIMARY KEY(type,id)) WITHOUT ROWID;
        CREATE TABLE node_extra(id INTEGER PRIMARY KEY,json TEXT NOT NULL);
        CREATE TABLE ix_set(kind,property_id,value_kind,value,card,data BLOB,
          PRIMARY KEY(kind,property_id,value,value_kind)) WITHOUT ROWID;
        CREATE TABLE ix_in(target_id,property_id,active,group_id,seq,subject_id,
          PRIMARY KEY(target_id,property_id,active,group_id,seq,subject_id)) WITHOUT ROWID;
        CREATE TABLE ix_by_subject(subject_id,property_id,value,
          PRIMARY KEY(subject_id,property_id,value)) WITHOUT ROWID;
        CREATE TABLE ix_order(name,block,data BLOB,PRIMARY KEY(name,block)) WITHOUT ROWID;
        CREATE TABLE ix_key(name,key,id,PRIMARY KEY(name,key,id)) WITHOUT ROWID;
        CREATE TABLE ix_word(lang TEXT NOT NULL,word TEXT NOT NULL,stem TEXT NOT NULL,ids BLOB NOT NULL,
          PRIMARY KEY(lang,word)) WITHOUT ROWID;
        CREATE VIRTUAL TABLE ix_text_display USING fts5(text,tokenize='trigram',content='');
        CREATE VIRTUAL TABLE ix_text_item USING fts5(text,tokenize='trigram',content='');
        INSERT INTO code_system(cs_id,uri,version,name,content,case_sensitive,served,concept_count,active_count)
          VALUES(1,'http://snomed.info/sct','http://snomed.info/sct/900000000000207008/version/20250201','SNOMED_CT','complete',1,1,1,1);
        INSERT INTO concept(id,cs_id,code,active,display) VALUES(1,1,'138875005',1,'SNOMED CT Concept');
        INSERT INTO meta(key,value) VALUES('format','tx-terminology/1');
        INSERT INTO meta(key,value) VALUES('complete','true'),('requires','[\"identifier-text\",\"fhir-reading\"]');
        INSERT INTO meta(key,value) VALUES('implicitMaps','{\"associations\":[{\"relation\":\"900000000000526001\",\"equivalence\":\"equivalent\",\"relationship\":\"equivalent\"}]}');",
    )
    .unwrap();
}

#[test]
fn translate_snomed_unknown_fhir_cm_is_no_translation_before_r5_reverse_check() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("sct-mini.db");
    build_mini_snomed_edition(&db_path);
    let catalog = Arc::new(Catalog::load(vec![db_path], vec![]).unwrap());

    let unknown_params = || {
        vec![
            json!({"name": "url", "valueUri": "http://snomed.info/sct?fhir_cm=447562003"}),
            json!({"name": "system", "valueUri": "http://hl7.org/fhir/sid/icd-10"}),
            json!({"name": "code", "valueCode": "I21.9"}),
            json!({"name": "targetsystem", "valueUri": "http://snomed.info/sct"}),
            json!({"name": "reverse", "valueBoolean": true}),
        ]
    };

    // An unknown SNOMED refset (ICD-10 map 447562003) is no translation, with an issue saying
    // the map is not known, on both R4 and R5, before the R5 reverse check (tx/workers/
    // translate.js handleTypeLevelTranslate, TRANSLATE_CONCEPTMAP_UNKNOWN, FHIRsmith 89e6b5bd).
    for release in [Release::R4, Release::R5] {
        let v = run_release(
            &catalog,
            release,
            "ConceptMap",
            "translate",
            unknown_params(),
        )
        .unwrap();
        let text = "The ConceptMap http://snomed.info/sct?fhir_cm=447562003 is not known, so it can't translate http://hl7.org/fhir/sid/icd-10#I21.9";
        assert_eq!(
            v["parameter"],
            json!([
                {"name": "message", "valueString": text},
                {"name": "result", "valueBoolean": false},
                {"name": "issues", "resource": {"resourceType": "OperationOutcome", "issue": [{
                    "severity": "error", "code": "not-found",
                    "details": {"text": text, "coding": [{"system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type", "code": "not-found"}]},
                    "extension": [{"url": "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id", "valueString": "TRANSLATE_CONCEPTMAP_UNKNOWN"}]
                }]}}
            ]),
            "{release:?}"
        );
    }

    // Known association refset (900000000000526001) still succeeds with 200 on R4 and hits R5 reverse 400.
    let known_params = || {
        vec![
            json!({"name": "url", "valueUri": "http://snomed.info/sct?fhir_cm=900000000000526001"}),
            json!({"name": "system", "valueUri": "http://hl7.org/fhir/sid/icd-10"}),
            json!({"name": "code", "valueCode": "I21.9"}),
            json!({"name": "targetsystem", "valueUri": "http://snomed.info/sct"}),
            json!({"name": "reverse", "valueBoolean": true}),
        ]
    };
    let r4_ok = run_release(
        &catalog,
        Release::R4,
        "ConceptMap",
        "translate",
        known_params(),
    )
    .unwrap();
    assert_eq!(r4_ok["resourceType"], "Parameters");

    let r5_rev_err = run_release(
        &catalog,
        Release::R5,
        "ConceptMap",
        "translate",
        known_params(),
    )
    .unwrap_err();
    assert_eq!(r5_rev_err.status, 400);
    assert_eq!(r5_rev_err.code, "not-supported");
    assert!(r5_rev_err.message.contains("reverse"));
}

#[test]
fn expand_inline_only_valueset_cycle_and_tx_resource_cycle_both_return_400_circular_reference() {
    // PR `#492` (`3c62c2e5`, `tx/workers/worker.js`): sessionless `additionalResources` includes
    // primary inline resources (such as `valueSet`), so both inline-only and `tx-resource` cycles
    // return 400 `VALUESET_CIRCULAR_REFERENCE`.
    let catalog = empty_catalog();
    let cycle_a = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:cycle:a",
        "status": "active",
        "compose": {"include": [{"valueSet": ["urn:test:cycle:b"]}]}
    });
    let cycle_b = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:cycle:b",
        "status": "active",
        "compose": {"include": [{"valueSet": ["urn:test:cycle:a"]}]}
    });

    // Inline `valueSet` parameter + `tx-resource` cycle -> 400 VALUESET_CIRCULAR_REFERENCE
    for release in [Release::R4, Release::R5] {
        let err = run_release(
            &catalog,
            release,
            "ValueSet",
            "expand",
            vec![
                json!({"name": "valueSet", "resource": cycle_a.clone()}),
                tx(cycle_b.clone()),
            ],
        )
        .unwrap_err();
        assert_eq!(err.status, 400, "{release:?}: {err:?}");
        assert_eq!(err.code, "processing");
        assert!(err.message.contains("circularity"), "{err:?}");
        let oo = err.outcome();
        assert_eq!(oo["issue"][0]["details"]["coding"][0]["code"], "vs-invalid");
        assert_eq!(
            oo["issue"][0]["extension"][0]["valueString"],
            "VALUESET_CIRCULAR_REFERENCE"
        );
    }

    // Real cycle where both ValueSets are in `tx-resource` -> 400 VALUESET_CIRCULAR_REFERENCE
    let err = run_release(
        &catalog,
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "url", "valueUri": "urn:test:cycle:a"}),
            tx(cycle_a),
            tx(cycle_b),
        ],
    )
    .unwrap_err();
    assert_eq!(err.status, 400, "{err:?}");
    assert_eq!(err.code, "processing");
    assert!(err.message.contains("circularity"));
}

#[test]
fn expand_omits_synthesized_child_and_matches_property_by_code_only() {
    let catalog = empty_catalog();
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:flags:cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "property": [
            {"code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code"},
            {"code": "child", "uri": "http://hl7.org/fhir/concept-properties#child", "type": "code"},
            {"code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean"},
            {"code": "rank", "uri": "urn:test:prop:rank", "type": "integer"}
        ],
        "concept": [{
            "code": "A",
            "display": "Root",
            "definition": "Root definition",
            "property": [
                {"code": "rank", "valueInteger": 10},
                {"code": "notSelectable", "valueBoolean": true}
            ],
            "concept": [{
                "code": "B",
                "display": "Child"
            }]
        }]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:flags:vs",
        "version": "1.0",
        "status": "active",
        "compose": {"include": [{"system": "urn:test:flags:cs"}]}
    });

    for release in [Release::R4, Release::R5] {
        // 1. Requesting `parent` and `child` does NOT synthesize `child` (or `parent`) properties.
        let exp = run_release(
            &catalog,
            release,
            "ValueSet",
            "expand",
            vec![
                json!({"name": "valueSet", "resource": vs.clone()}),
                tx(cs.clone()),
                json!({"name": "excludeNested", "valueBoolean": true}),
                json!({"name": "property", "valueCode": "parent"}),
                json!({"name": "property", "valueCode": "child"}),
            ],
        )
        .unwrap();
        let root_row = &exp["expansion"]["contains"][0];
        assert_eq!(root_row["code"], "A");
        assert!(
            root_row.get("property").is_none() && root_row.get("extension").is_none(),
            "{release:?}: synthesized child/parent must not be emitted: {root_row}"
        );

        // 2. Requesting properties by URI (`urn:test:prop:rank`, `...#notSelectable`, `...#definition`)
        //    must NOT match.
        let exp_uri = run_release(
            &catalog,
            release,
            "ValueSet",
            "expand",
            vec![
                json!({"name": "valueSet", "resource": vs.clone()}),
                tx(cs.clone()),
                json!({"name": "excludeNested", "valueBoolean": true}),
                json!({"name": "property", "valueCode": "urn:test:prop:rank"}),
                json!({"name": "property", "valueCode": "http://hl7.org/fhir/concept-properties#notSelectable"}),
                json!({"name": "property", "valueCode": "http://hl7.org/fhir/concept-properties#definition"}),
            ],
        )
        .unwrap();
        let root_uri = &exp_uri["expansion"]["contains"][0];
        assert!(
            root_uri.get("property").is_none() && root_uri.get("extension").is_none(),
            "{release:?}: property URI selector must not match: {root_uri}"
        );

        // 3. Requesting by code (`rank`, `definition`) DOES emit them.
        let exp_code = run_release(
            &catalog,
            release,
            "ValueSet",
            "expand",
            vec![
                json!({"name": "valueSet", "resource": vs.clone()}),
                tx(cs.clone()),
                json!({"name": "excludeNested", "valueBoolean": true}),
                json!({"name": "property", "valueCode": "rank"}),
                json!({"name": "property", "valueCode": "definition"}),
            ],
        )
        .unwrap();
        let root_code = &exp_code["expansion"]["contains"][0];
        if release == Release::R5 {
            let prop_codes: Vec<&str> = root_code["property"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["code"].as_str().unwrap())
                .collect();
            assert_eq!(prop_codes, vec!["rank", "definition"]);
        } else {
            let prop_codes: Vec<&str> = root_code["extension"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["extension"][0]["valueCode"].as_str().unwrap())
                .collect();
            assert_eq!(prop_codes, vec!["rank", "definition"]);
        }
    }
}

#[test]
fn rest_sort_uses_ascii_filename_order_and_js_internal_provider_order() {
    let cs_upper = json!({
        "resourceType": "CodeSystem",
        "id": "FHIR-version",
        "url": "http://example.org/CodeSystem/FHIR-version",
        "version": "4.0.1",
        "status": "active",
        "content": "complete"
    });
    let cs_lower = json!({
        "resourceType": "CodeSystem",
        "id": "abstract-types",
        "url": "http://example.org/CodeSystem/abstract-types",
        "version": "4.0.1",
        "status": "active",
        "content": "complete"
    });
    let core_space = || {
        Some(IdSpace {
            space: "core".into(),
            position: 0,
            vsac: false,
        })
    };
    let catalog = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .bind_resources_in_id_spaces(vec![
                (Arc::new(Indexed::new(cs_lower)), core_space()),
                (Arc::new(Indexed::new(cs_upper)), core_space()),
            ]),
    );
    let view = catalog.view(vec![], &json!({"resourceType": "Parameters"}));

    // Unrecognized `_sort` (e.g. `_sort=-vurl`) passes `sort_field = None`:
    // ASCII filename order puts `core-FHIR-version` (`FHIR-version.json`) before
    // `core-abstract-types` (`abstract-types.json`).
    let total = view.rest_unfiltered_installed_count("CodeSystem", false);
    let mut rows: Vec<u32> = (0..total as u32).collect();
    view.rest_sort_installed("CodeSystem", None, false, None, &mut rows);
    let collect_ids = |rows: &[u32]| {
        let mut ctx: (Vec<u8>, Vec<String>) = (Vec::new(), Vec::new());
        view.rest_stream_installed_listed(
            "CodeSystem",
            rows,
            &mut ctx,
            |c| &mut c.0,
            |c, id| c.1.push(id.to_owned()),
            |c| c.0.clear(),
        );
        ctx.1
    };
    let ids = collect_ids(&rows);
    let pos_upper = ids.iter().position(|id| id == "core-FHIR-version").unwrap();
    let pos_lower = ids
        .iter()
        .position(|id| id == "core-abstract-types")
        .unwrap();
    assert!(
        pos_upper < pos_lower,
        "core-FHIR-version must precede core-abstract-types in ASCII listed order: {ids:?}"
    );

    // `_sort=version`: versionless internal providers follow JS `tx.fhir.org.yml` order
    // (`x-languages`, `x-currencies`, `x-areas`, `x-us-states`, `x-urls`, `x-hgvs`).
    let mut ver_rows: Vec<u32> = (0..total as u32).collect();
    view.rest_sort_installed("CodeSystem", Some("version"), false, None, &mut ver_rows);
    let ver_ids = collect_ids(&ver_rows);
    let pos_lang = ver_ids.iter().position(|id| id == "x-languages").unwrap();
    let pos_curr = ver_ids.iter().position(|id| id == "x-currencies").unwrap();
    let pos_area = ver_ids.iter().position(|id| id == "x-areas").unwrap();
    let pos_us = ver_ids.iter().position(|id| id == "x-us-states").unwrap();
    let pos_urls = ver_ids.iter().position(|id| id == "x-urls").unwrap();
    let pos_hgvs = ver_ids.iter().position(|id| id == "x-hgvs").unwrap();
    assert!(
        pos_lang < pos_curr
            && pos_curr < pos_area
            && pos_area < pos_us
            && pos_us < pos_urls
            && pos_urls < pos_hgvs,
        "expected JS internal provider order in _sort=version: {ver_ids:?}"
    );
}
