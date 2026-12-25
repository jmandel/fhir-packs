//! Offline deterministic regression tests for Task 265 Stage 2 (Exotic IG Sweep +
//! Deep `$translate` / ConceptMap & Multi-Client `$closure` Adversarial Fuzz Pass).
//!
//! Covers the 5 genuine Rust parity bugs uncovered against Classic JS `origin/main`
//! (`280b0906`) and PR `#489` `sqlite-v2` JS (`e8c35bc9`):
//!
//! 1. `$closure` (`src/catalog/mod.rs` `closure_displays`): fast-pathed `stored_displays`
//!    for all specialized editions other than LOINC even when a non-English `displayLanguage`
//!    or `Accept-Language` was supplied (e.g. `nl` on SNOMED NL), returning English displays
//!    instead of the requested language's preferred designation (`tx/workers/closure.js:480-483`).
//! 2. `$translate` (`src/engine/translate.rs` `check_targets`): rejected canonical
//!    `group.target = "system|version"` with `"Version inconsistent ...: <v> vs "` when the
//!    target coding carried no separate `version` (`tx/provider.js:205-213` splits
//!    `system|version` cleanly when `!version || v === version`).
//! 3. `$translate` (`src/engine/translate.rs` `map`): stripped `|version` from `group.source`
//!    when emitting forward `sourceConcept.system` (surfaced on real HL7 OMOP IG ConceptMap
//!    `EncounterAdmitSource|2.0.0`; `tx/workers/translate.js:587` preserves `g.source`).
//! 4. `$translate` (`src/engine/translate.rs` `map`): lifted R4 `equivalence = "disjoint"`
//!    with no `code` into `noMap: true` + `sourceComment`; per FHIR R4->R5 `ConceptMap40_50`
//!    and `tx/xversion/xv-conceptmap.js:141-149`, ONLY `equivalence = "unmatched"` without a
//!    code converts to `noMap: true`, while `disjoint` remains a regular match with
//!    `{ system }`, `equivalence = "disjoint"`, and `targetComment`.
//! 5. `$translate` (`src/engine/translate.rs` `fallback`): read non-existent R3/R4
//!    `group.unmapped.equivalence` instead of only R5 `relationship` or the R5->R4
//!    `extension-ConceptMap.group.unmapped.relationship` extension.

use fhirsmith_next::{
    Catalog,
    closure::{Closure, Settings},
    engine::execute_release,
    release::Release,
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use tempfile::tempdir;

const SCT: &str = "http://snomed.info/sct";
const SCT_NL_VERSION: &str = "http://snomed.info/sct/11000146104/version/20260930";

fn part<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    v["parameter"]
        .as_array()?
        .iter()
        .find(|p| p["name"] == name)
}

fn first_match(v: &Value) -> &Value {
    v["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "match")
        .expect("expected match parameter")
}

fn match_part<'a>(m: &'a Value, name: &str) -> Option<&'a Value> {
    m["part"].as_array()?.iter().find(|p| p["name"] == name)
}

fn build_multilingual_snomed_nl_edition(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA user_version=1;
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
         CREATE INDEX item_concept ON item(concept_id);
         CREATE TABLE item_use(use_id INTEGER PRIMARY KEY,system,code TEXT NOT NULL,display,role,
           as_property,language_display_rank);
         CREATE TABLE property(id INTEGER PRIMARY KEY,cs_id INTEGER NOT NULL,code TEXT NOT NULL,fhir_code,
           also_asked_as,uri,display,concept_id,shape TEXT NOT NULL,role,fhir_type,subject_kind,
           subsumption INTEGER NOT NULL DEFAULT 0,closure_from,refinable INTEGER NOT NULL DEFAULT 0,
           wildcard INTEGER NOT NULL DEFAULT 0,inverse_of,by_target INTEGER NOT NULL DEFAULT 0,
           by_subject INTEGER NOT NULL DEFAULT 0,ordered INTEGER NOT NULL DEFAULT 0,
           lookup TEXT NOT NULL DEFAULT 'default',expansion TEXT NOT NULL DEFAULT 'asked',lookup_rank,
           expansion_rank,true_value,presentation,value_system,internal INTEGER NOT NULL DEFAULT 0,
           alias_parameter,alias_extension,alias_literals,fields,
           UNIQUE(cs_id,code));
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
         CREATE INDEX ix_key_id ON ix_key(name,id);
         CREATE TABLE ix_word(lang TEXT NOT NULL,word TEXT NOT NULL,stem TEXT NOT NULL,ids BLOB NOT NULL,
           PRIMARY KEY(lang,word)) WITHOUT ROWID;
         CREATE INDEX ix_word_stem ON ix_word(lang,stem);
         CREATE VIRTUAL TABLE ix_text_display USING fts5(text,tokenize='trigram',content='');
         CREATE VIRTUAL TABLE ix_text_item USING fts5(text,tokenize='trigram',content='');",
    )
    .unwrap();

    let resource = json!({
        "resourceType": "CodeSystem",
        "id": "sct-nl-t265",
        "url": SCT,
        "version": SCT_NL_VERSION,
        "name": "SNOMEDCT",
        "title": "SNOMED CT NL",
        "status": "active",
        "content": "complete",
        "compositional": true,
        "hierarchyMeaning": "is-a"
    })
    .to_string();
    db.execute(
        "INSERT INTO code_system(cs_id,uri,version,name,title,description,release_date,content,case_sensitive,
           hierarchy_meaning,default_language,compositional,served,concept_count,active_count,resource)
         VALUES(1,?,?,'SNOMEDCT','SNOMED CT NL',NULL,'2026-09-30','complete',1,'is-a','en',1,1,2,2,?)",
        params![SCT, SCT_NL_VERSION, resource],
    )
    .unwrap();
    for (k, v) in [
        ("format", "tx-terminology/1"),
        ("complete", "true"),
        ("requires", r#"["identifier-text","fhir-reading"]"#),
        ("grammar", r#""snomed""#),
        ("languages", r#"["en","nl"]"#),
        ("version", r#"{"match":"prefix","partial":"/version/"}"#),
        (
            "order",
            r#"{"expansion":["stored"],"searchTies":["code-number"],"links":["stored","property-id","group","code"],"literals":["property","value"]}"#,
        ),
    ] {
        db.execute("INSERT INTO meta(key,value) VALUES(?,?)", params![k, v])
            .unwrap();
    }
    // 116680003 is-a property + 73211009 (Diabetes mellitus) > 44054006 (Type 2 diabetes mellitus)
    db.execute(
        "INSERT INTO concept(id,cs_id,code,active,display) VALUES
          (1,1,'73211009',1,'Diabetes mellitus'),
          (2,1,'44054006',1,'Type 2 diabetes mellitus')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item_use(use_id,system,code,display,role,language_display_rank) VALUES
          (1,'http://snomed.info/sct','900000000000013009','Synonym','synonym',1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item(id,concept_id,kind,cs_id,language,use_id,text,active,preferred,rank) VALUES
          (10,1,0,1,'en',1,'Diabetes mellitus',1,1,1),
          (11,1,0,1,'nl',1,'diabetes mellitus',1,1,1),
          (12,2,0,1,'en',1,'Type 2 diabetes mellitus',1,1,1),
          (13,2,0,1,'nl',1,'diabetes mellitus type 2',1,1,1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO property(id,cs_id,code,uri,shape,subject_kind,subsumption,refinable,by_target,fhir_code,lookup_rank)
         VALUES(1,1,'116680003','http://snomed.info/sct/116680003','link','concept',1,1,1,'parent',1)",
        [],
    )
    .unwrap();
    // 44054006 (id=2) is-a 73211009 (id=1)
    db.execute(
        "INSERT INTO link(subject_id,property_id,group_id,target_id,active,seq) VALUES(2,1,0,1,1,0)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO ix_in(target_id,property_id,active,group_id,seq,subject_id) VALUES(1,1,1,0,0,2)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO ix_set(kind,property_id,value_kind,value,card,data) VALUES(4,0,1,1,1,?)",
        params![super::common::synthetic_snomed::roaring([2u32])],
    )
    .unwrap();
}

#[test]
fn closure_honors_display_language_on_multilingual_snomed_edition() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("sct-nl-t265.db");
    build_multilingual_snomed_nl_edition(&db_path);

    let catalog = Arc::new(Catalog::load(vec![db_path], vec![]).unwrap());
    let closure = Closure::open(
        Settings {
            enabled: true,
            ..Settings::default()
        },
        Path::new(":memory:"),
    )
    .unwrap();

    // 1. Table with displayLanguage = nl -> Dutch preferred designations
    let init_nl = closure
        .read(&json!({
            "resourceType": "Parameters",
            "parameter": [{"name": "name", "valueString": "t-nl"}]
        }))
        .unwrap();
    closure.run(&catalog, init_nl, Release::R4, None).unwrap();

    let add_nl = closure
        .read(&json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "name", "valueString": "t-nl"},
                {"name": "displayLanguage", "valueCode": "nl"},
                {"name": "concept", "valueCoding": {"system": SCT, "code": "73211009"}},
                {"name": "concept", "valueCoding": {"system": SCT, "code": "44054006"}}
            ]
        }))
        .unwrap();
    let cm_nl = closure.run(&catalog, add_nl, Release::R4, None).unwrap();
    let elem = &cm_nl["group"][0]["element"][0];
    assert_eq!(elem["code"], "44054006", "{cm_nl}");
    assert_eq!(elem["display"], "diabetes mellitus type 2", "{cm_nl}");
    assert_eq!(elem["target"][0]["code"], "73211009", "{cm_nl}");
    assert_eq!(elem["target"][0]["display"], "diabetes mellitus", "{cm_nl}");

    // 2. Table with no displayLanguage -> default stored English displays
    let init_en = closure
        .read(&json!({
            "resourceType": "Parameters",
            "parameter": [{"name": "name", "valueString": "t-en"}]
        }))
        .unwrap();
    closure.run(&catalog, init_en, Release::R4, None).unwrap();

    let add_en = closure
        .read(&json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "name", "valueString": "t-en"},
                {"name": "concept", "valueCoding": {"system": SCT, "code": "73211009"}},
                {"name": "concept", "valueCoding": {"system": SCT, "code": "44054006"}}
            ]
        }))
        .unwrap();
    let cm_en = closure.run(&catalog, add_en, Release::R4, None).unwrap();
    let elem_en = &cm_en["group"][0]["element"][0];
    assert_eq!(elem_en["display"], "Type 2 diabetes mellitus", "{cm_en}");
    assert_eq!(
        elem_en["target"][0]["display"], "Diabetes mellitus",
        "{cm_en}"
    );
}

#[test]
fn translate_canonical_group_target_system_version_succeeds() {
    let cs_src = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/fhir/CodeSystem/t265-src",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "A", "display": "Alpha"}]
    });
    let cs_tgt = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/fhir/CodeSystem/t265-tgt",
        "version": "2.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "X", "display": "X-ray"}]
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![cs_src, cs_tgt]).unwrap());

    for release in [Release::R3, Release::R4, Release::R5] {
        let rel_key = if release == Release::R5 {
            "relationship"
        } else {
            "equivalence"
        };
        let cm = json!({
            "resourceType": "ConceptMap",
            "url": "http://example.org/fhir/ConceptMap/grp-tgt-ver",
            "version": "1.0",
            "status": "active",
            "group": [{
                "source": "http://example.org/fhir/CodeSystem/t265-src",
                "target": "http://example.org/fhir/CodeSystem/t265-tgt|2.0.0",
                "element": [{"code": "A", "target": [{"code": "X", rel_key: "equivalent"}]}]
            }]
        });
        let p = json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "tx-resource", "resource": cm},
                {"name": "url", "valueUri": "http://example.org/fhir/ConceptMap/grp-tgt-ver"},
                {"name": "system", "valueUri": "http://example.org/fhir/CodeSystem/t265-src"},
                {"name": "code", "valueCode": "A"}
            ]
        });
        let out = execute_release(
            release,
            &catalog.view(vec![], &p),
            "ConceptMap",
            "translate",
            &p,
        )
        .unwrap();
        assert_eq!(
            part(&out, "result").and_then(|x| x["valueBoolean"].as_bool()),
            Some(true),
            "{release:?}: {out}"
        );
        assert!(part(&out, "message").is_none(), "{release:?}: {out}");
        assert!(part(&out, "error").is_none(), "{release:?}: {out}");
        let m = first_match(&out);
        assert_eq!(
            match_part(m, "concept").unwrap()["valueCoding"],
            json!({"system": "http://example.org/fhir/CodeSystem/t265-tgt|2.0.0", "code": "X"})
        );
    }
}

#[test]
fn translate_forward_source_concept_preserves_group_source_version() {
    let cs_src = json!({
        "resourceType": "CodeSystem",
        "url": "http://terminology.hl7.org/CodeSystem/admit-source",
        "version": "2.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "hosp-trans", "display": "Transferred from other hospital"}]
    });
    let cs_tgt = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/fhir/CodeSystem/omop",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "38004515", "display": "Hospital Transfer"}]
    });
    let cm = json!({
        "resourceType": "ConceptMap",
        "url": "http://hl7.org/fhir/uv/omop/ConceptMap/EncounterAdmitSource",
        "version": "2.0.0",
        "status": "active",
        "group": [{
            "source": "http://terminology.hl7.org/CodeSystem/admit-source|2.0.0",
            "target": "http://example.org/fhir/CodeSystem/omop",
            "element": [{
                "code": "hosp-trans",
                "target": [{"code": "38004515", "relationship": "equivalent"}]
            }]
        }]
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![cs_src, cs_tgt, cm]).unwrap());
    let p = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "http://hl7.org/fhir/uv/omop/ConceptMap/EncounterAdmitSource"},
            {"name": "system", "valueUri": "http://terminology.hl7.org/CodeSystem/admit-source"},
            {"name": "version", "valueString": "2.0.0"},
            {"name": "code", "valueCode": "hosp-trans"}
        ]
    });
    for release in [Release::R3, Release::R4, Release::R5] {
        let out = execute_release(
            release,
            &catalog.view(vec![], &p),
            "ConceptMap",
            "translate",
            &p,
        )
        .unwrap();
        let m = first_match(&out);
        assert_eq!(
            match_part(m, "sourceConcept").unwrap()["valueCoding"],
            json!({
                "system": "http://terminology.hl7.org/CodeSystem/admit-source|2.0.0",
                "code": "hosp-trans"
            }),
            "{release:?}: {out}"
        );
    }
}

#[test]
fn translate_r4_disjoint_without_code_is_not_converted_to_nomap() {
    let cs_src = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/fhir/CodeSystem/src",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "A"}, {"code": "B"}]
    });
    let cm = json!({
        "resourceType": "ConceptMap",
        "url": "http://example.org/fhir/ConceptMap/disjoint-vs-unmatched",
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "http://example.org/fhir/CodeSystem/src",
            "target": "http://example.org/fhir/CodeSystem/tgt",
            "element": [
                {"code": "A", "target": [{"equivalence": "disjoint", "comment": "disjoint note"}]},
                {"code": "B", "target": [{"equivalence": "unmatched", "comment": "unmatched note"}]}
            ]
        }]
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![cs_src, cm]).unwrap());

    // A: disjoint without code -> regular match with {system}, equivalence=disjoint, targetComment, result=false
    let pa = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "http://example.org/fhir/ConceptMap/disjoint-vs-unmatched"},
            {"name": "system", "valueUri": "http://example.org/fhir/CodeSystem/src"},
            {"name": "code", "valueCode": "A"}
        ]
    });
    let out_a = execute_release(
        Release::R4,
        &catalog.view(vec![], &pa),
        "ConceptMap",
        "translate",
        &pa,
    )
    .unwrap();
    assert_eq!(part(&out_a, "result").unwrap()["valueBoolean"], false);
    let ma = first_match(&out_a);
    assert!(match_part(ma, "noMap").is_none(), "{out_a}");
    assert_eq!(
        match_part(ma, "concept").unwrap()["valueCoding"],
        json!({"system": "http://example.org/fhir/CodeSystem/tgt"})
    );
    assert_eq!(
        match_part(ma, "equivalence").unwrap()["valueCode"],
        "disjoint"
    );
    assert_eq!(
        match_part(ma, "targetComment").unwrap()["valueString"],
        "disjoint note"
    );

    // B: unmatched without code -> noMap=true + sourceComment, result=false
    let pb = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "http://example.org/fhir/ConceptMap/disjoint-vs-unmatched"},
            {"name": "system", "valueUri": "http://example.org/fhir/CodeSystem/src"},
            {"name": "code", "valueCode": "B"}
        ]
    });
    let out_b = execute_release(
        Release::R4,
        &catalog.view(vec![], &pb),
        "ConceptMap",
        "translate",
        &pb,
    )
    .unwrap();
    assert_eq!(part(&out_b, "result").unwrap()["valueBoolean"], false);
    let mb = first_match(&out_b);
    assert_eq!(match_part(mb, "noMap").unwrap()["valueBoolean"], true);
    assert_eq!(
        match_part(mb, "sourceComment").unwrap()["valueString"],
        "unmatched note"
    );
}

#[test]
fn translate_r4_unmapped_ignores_invalid_equivalence_field_but_reads_r5_extension() {
    let cs_src = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/fhir/CodeSystem/src",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "A"}]
    });
    let cs_tgt = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/fhir/CodeSystem/tgt",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "Z", "display": "Zulu"}]
    });
    let cm_invalid_eq = json!({
        "resourceType": "ConceptMap",
        "url": "http://example.org/fhir/ConceptMap/unmapped-invalid-eq",
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "http://example.org/fhir/CodeSystem/src",
            "target": "http://example.org/fhir/CodeSystem/tgt",
            "unmapped": {"mode": "fixed", "code": "Z", "display": "Zulu", "equivalence": "relatedto"}
        }]
    });
    let cm_ext_rel = json!({
        "resourceType": "ConceptMap",
        "url": "http://example.org/fhir/ConceptMap/unmapped-ext-rel",
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "http://example.org/fhir/CodeSystem/src",
            "target": "http://example.org/fhir/CodeSystem/tgt",
            "unmapped": {
                "mode": "fixed",
                "code": "Z",
                "extension": [{
                    "url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ConceptMap.group.unmapped.relationship",
                    "valueCode": "related-to"
                }]
            }
        }]
    });
    let catalog =
        Arc::new(Catalog::load(vec![], vec![cs_src, cs_tgt, cm_invalid_eq, cm_ext_rel]).unwrap());

    let p1 = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "http://example.org/fhir/ConceptMap/unmapped-invalid-eq"},
            {"name": "system", "valueUri": "http://example.org/fhir/CodeSystem/src"},
            {"name": "code", "valueCode": "A"}
        ]
    });
    let out1 = execute_release(
        Release::R4,
        &catalog.view(vec![], &p1),
        "ConceptMap",
        "translate",
        &p1,
    )
    .unwrap();
    let m1 = first_match(&out1);
    assert!(
        match_part(m1, "equivalence").is_none(),
        "R4 group.unmapped has no equivalence element; must omit: {out1}"
    );

    let p2 = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "http://example.org/fhir/ConceptMap/unmapped-ext-rel"},
            {"name": "system", "valueUri": "http://example.org/fhir/CodeSystem/src"},
            {"name": "code", "valueCode": "A"}
        ]
    });
    let out2 = execute_release(
        Release::R4,
        &catalog.view(vec![], &p2),
        "ConceptMap",
        "translate",
        &p2,
    )
    .unwrap();
    let m2 = first_match(&out2);
    assert_eq!(
        match_part(m2, "equivalence").unwrap()["valueCode"],
        "relatedto",
        "R4 extension-ConceptMap.group.unmapped.relationship must map to equivalence=relatedto: {out2}"
    );
}

#[test]
fn mime_valueset_validate_code_non_english_falls_back_to_valueset_concept_display() {
    // Surfaced live in `#9 hl7.fhir.cz.img-order -language de` (`cz-logo-mime-types`):
    // MIME (`urn:ietf:bcp:13`) tags its own display (`image/jpeg`) as `'en'` (`cs-mimetypes.js:451`),
    // while `ValueSet.compose.include.concept.display` (`JPEG image`) is language-less.
    // Under `displayLanguage = "de"`, `preferredDesignation` falls back to the language-less
    // ValueSet concept display (`"JPEG image"`), whereas under `"en"` it selects `"image/jpeg"`.
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let vs = json!({
        "resourceType": "ValueSet",
        "id": "cz-logo-mime-types",
        "language": "cs",
        "url": "https://hl7.cz/terminology/ValueSet/cz-logo-mime-types",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": "urn:ietf:bcp:13",
                "concept": [
                    {"code": "image/jpeg", "display": "JPEG image"},
                    {"code": "image/png", "display": "PNG image"}
                ]
            }]
        }
    });

    let run = |lang: &str| {
        let p = json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "inferSystem", "valueBoolean": true},
                {"name": "code", "valueCode": "image/jpeg"},
                {"name": "displayLanguage", "valueString": lang},
                {"name": "valueSet", "resource": vs}
            ]
        });
        execute_release(
            Release::R4,
            &catalog.view(vec![], &p),
            "ValueSet",
            "validate-code",
            &p,
        )
        .unwrap()
    };

    let de = run("de");
    assert_eq!(part(&de, "result").unwrap()["valueBoolean"], true, "{de}");
    assert_eq!(
        part(&de, "display").unwrap()["valueString"],
        "JPEG image",
        "{de}"
    );

    let en = run("en");
    assert_eq!(part(&en, "result").unwrap()["valueBoolean"], true, "{en}");
    assert_eq!(
        part(&en, "display").unwrap()["valueString"],
        "image/jpeg",
        "{en}"
    );
}
