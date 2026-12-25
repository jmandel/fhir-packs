//! Offline deterministic regression tests for Task 261 Track 1 (Tier-2 National/Multilingual
//! 13-IG Sweep across all 34 editions).
//!
//! Covers the 3 genuine Rust display-validation bugs surfaced by live HL7 `validator_cli.jar`
//! runs against real-world multilingual IGs (`hl7.fhir.eu.hdr`, `hl7.fhir.dk.core`,
//! `hl7.fhir.fr.core`, `hl7.fhir.cl.clcore`, `hl7.fhir.kr.core`):
//!   1. Native edition `NO_KNOWN_DISPLAY` (`hl7.fhir.eu.hdr` `http://loinc.org#LP72467-1` under
//!      `displayLanguage=cs`): when a native SQLite edition has no display-role designations in
//!      the requested language (`displayCount(..., true) == 0`) but does have non-display
//!      designations matching that language (e.g. LOINC `PartName` `'propouštěcí zpráva'` in
//!      `cs-CZ`), emit `NO_KNOWN_DISPLAY` listing those designations rather than
//!      `NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_ERR` (`tx/workers/validate.js:1706-1721`).
//!   2. UCUM ValueSet `compose.include.concept.display` fallback under non-English
//!      `displayLanguage` (`cs`, `da`, `es`, `fr-FR`, `ko` across 5 IGs): UCUM's own code
//!      display is in `'en'` (`tx/cs/cs-ucum.js:189`), so under a non-English `displayLanguage`,
//!      `preferredDesignation` selects a matching ValueSet designation (e.g. `zh`) or falls back
//!      to the language-less ValueSet `compose.include.concept.display` (e.g. `"millimeter of
//!      mercury"`, `"day"`) before falling back to UCUM's English code display.
//!   3. ValueSet `compose.include.concept.display` trimming (`hl7.fhir.fr.core` R4 core
//!      `ValueSet/consent-category` `http://loinc.org#59284-0` `"Patient Consent "`): trim
//!      leading/trailing whitespace on `compose.include.concept.display` during `$validate-code`,
//!      matching `tx/workers/worker.js:323` (`c.display.trim()`).

use crate::common::fhir::{issue_ids, issue_severities, param, param_bool, param_str};
use fhirsmith_next::{Catalog, engine::execute_release, release::Release};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use tempfile::tempdir;

const LOINC: &str = "http://loinc.org";
const UCUM: &str = "http://unitsofmeasure.org";

const EDITION_DDL: &str = "
PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA user_version=1;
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
CREATE VIRTUAL TABLE ix_text_item USING fts5(text, tokenize='trigram');
";

fn build_synthetic_loinc_part(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(EDITION_DDL).unwrap();
    let res = json!({
        "resourceType": "CodeSystem",
        "id": "loinc",
        "url": LOINC,
        "version": "2.83",
        "name": "LOINC",
        "status": "active",
        "content": "complete"
    })
    .to_string();
    db.execute(
        "INSERT INTO code_system VALUES(1,?,'2.83','LOINC','LOINC',NULL,NULL,'complete',0,NULL,'en-US',0,1,1,1,?)",
        params![LOINC, res],
    )
    .unwrap();
    for (k, v) in [
        ("format", "tx-terminology/1"),
        ("complete", "true"),
        ("requires", r#"["identifier-text","fhir-reading"]"#),
        ("order", r#"{"expansion":["stored"]}"#),
        ("compatibility", r#"{"displayDesignation":"always"}"#),
    ] {
        db.execute("INSERT INTO meta VALUES(?,?)", [k, v]).unwrap();
    }
    db.execute(
        "INSERT INTO concept VALUES(1,1,'LP72467-1',1,'Discharge summary note')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item_use VALUES(1,?,'LONG_COMMON_NAME','LONG_COMMON_NAME','display',NULL,1)",
        params![LOINC],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item_use VALUES(4,?,'DisplayName','DisplayName',NULL,NULL,3)",
        params![LOINC],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item_use VALUES(7,?,'PartName','PartName',NULL,NULL,NULL)",
        params![LOINC],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item VALUES(10,1,0,NULL,1,'en-US',4,'Discharge summary note',1,0,NULL)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item VALUES(11,1,0,NULL,1,'cs-CZ',7,'propouštěcí zpráva',1,0,NULL)",
        [],
    )
    .unwrap();
}

fn eval_r4(cat: &Arc<Catalog>, kind: &str, op: &str, params: Vec<Value>) -> Value {
    let body = json!({"resourceType": "Parameters", "parameter": params});
    let view = cat.view(vec![], &body);
    execute_release(Release::R4, &view, kind, op, &body)
        .unwrap_or_else(|e| panic!("R4 {kind}/${op} failed ({}): {}", e.status, e.outcome()))
}

#[test]
fn edition_non_display_designation_emits_no_known_display() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("loinc-part.db");
    build_synthetic_loinc_part(&db_path);
    let cat = Arc::new(Catalog::load(vec![db_path], vec![]).unwrap());

    // Lenient mode (hl7.fhir.eu.hdr Bundle-DischargeBundle-Novak-Petr-Subsections)
    let out_lenient = eval_r4(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [{
                        "system": LOINC,
                        "code": "LP72467-1",
                        "display": "Discharge summary note"
                    }]
                }
            }),
            json!({"name": "displayLanguage", "valueCode": "cs"}),
            json!({"name": "lenient-display-validation", "valueBoolean": true}),
        ],
    );
    assert_eq!(param_bool(&out_lenient, "result"), Some(true));
    assert_eq!(
        param_str(&out_lenient, "display"),
        Some("propouštěcí zpráva")
    );
    assert_eq!(
        param_str(&out_lenient, "message"),
        Some(
            "Wrong Display Name 'Discharge summary note' for http://loinc.org#LP72467-1. There is no known display for this code (for the language(s) 'cs'), only the designation 'propouštěcí zpráva' (cs-CZ)"
        )
    );
    assert_eq!(issue_ids(&out_lenient), vec!["NO_KNOWN_DISPLAY"]);
    assert_eq!(issue_severities(&out_lenient), vec!["warning"]);

    // Strict mode: NO_KNOWN_DISPLAY must be an error (result=false), matching validate.js:1716-1720
    let out_strict = eval_r4(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![
            json!({
                "name": "coding",
                "valueCoding": {
                    "system": LOINC,
                    "code": "LP72467-1",
                    "display": "Discharge summary note"
                }
            }),
            json!({"name": "displayLanguage", "valueCode": "cs"}),
        ],
    );
    assert_eq!(param_bool(&out_strict, "result"), Some(false));
    assert_eq!(issue_ids(&out_strict), vec!["NO_KNOWN_DISPLAY"]);
    assert_eq!(issue_severities(&out_strict), vec!["error"]);

    // Language with zero designations at all still emits NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_ERR
    let out_none = eval_r4(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![
            json!({
                "name": "coding",
                "valueCoding": {
                    "system": LOINC,
                    "code": "LP72467-1",
                    "display": "Wrong Name"
                }
            }),
            json!({"name": "displayLanguage", "valueCode": "ja"}),
            json!({"name": "lenient-display-validation", "valueBoolean": true}),
        ],
    );
    assert_eq!(param_bool(&out_none, "result"), Some(true));
    assert_eq!(
        issue_ids(&out_none),
        vec!["NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_ERR"]
    );
}

#[test]
fn ucum_valueset_display_fallback_under_non_english_display_language() {
    let vs_vitals = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/ValueSet/ucum-vitals",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": UCUM,
                "concept": [
                    {"code": "mm[Hg]", "display": "millimeter of mercury"},
                    {"code": "Cel", "display": "degree Celsius"}
                ]
            }]
        }
    });
    let vs_time = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/ValueSet/units-of-time",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": UCUM,
                "concept": [{
                    "code": "d",
                    "display": "day",
                    "designation": [{"language": "zh", "value": "天"}]
                }]
            }]
        }
    });
    let cat = Arc::new(Catalog::load(vec![], vec![vs_vitals, vs_time]).unwrap());

    // Non-English displayLanguage falls back to language-less ValueSet concept.display
    for lang in ["cs", "da", "es", "fr-FR", "ko"] {
        let out = eval_r4(
            &cat,
            "ValueSet",
            "validate-code",
            vec![
                json!({"name": "url", "valueUri": "http://example.org/ValueSet/ucum-vitals"}),
                json!({"name": "coding", "valueCoding": {"system": UCUM, "code": "mm[Hg]"}}),
                json!({"name": "displayLanguage", "valueCode": lang}),
            ],
        );
        assert_eq!(param_bool(&out, "result"), Some(true), "lang={lang}");
        assert_eq!(
            param_str(&out, "display"),
            Some("millimeter of mercury"),
            "lang={lang}"
        );
    }

    // Matching ValueSet concept.designation language (zh) wins over untagged display
    let out_zh = eval_r4(
        &cat,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "http://example.org/ValueSet/units-of-time"}),
            json!({"name": "inferSystem", "valueBoolean": true}),
            json!({"name": "code", "valueCode": "d"}),
            json!({"name": "displayLanguage", "valueCode": "zh"}),
        ],
    );
    assert_eq!(param_bool(&out_zh, "result"), Some(true));
    assert_eq!(param_str(&out_zh, "display"), Some("天"));

    // English or omitted displayLanguage continues returning UCUM's own English display
    for lang_opt in [None, Some("en"), Some("en-US")] {
        let mut params = vec![
            json!({"name": "url", "valueUri": "http://example.org/ValueSet/ucum-vitals"}),
            json!({"name": "coding", "valueCoding": {"system": UCUM, "code": "mm[Hg]"}}),
        ];
        if let Some(l) = lang_opt {
            params.push(json!({"name": "displayLanguage", "valueCode": l}));
        }
        let out = eval_r4(&cat, "ValueSet", "validate-code", params);
        assert_eq!(param_bool(&out, "result"), Some(true));
        assert_eq!(param_str(&out, "display"), Some("mm[Hg]"));
    }

    // Bare CodeSystem/$validate-code without a ValueSet falls back to UCUM code display
    let out_cs = eval_r4(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name": "coding", "valueCoding": {"system": UCUM, "code": "mm[Hg]"}}),
            json!({"name": "displayLanguage", "valueCode": "cs"}),
        ],
    );
    assert_eq!(param_bool(&out_cs, "result"), Some(true));
    assert_eq!(param_str(&out_cs, "display"), Some("mm[Hg]"));
}

#[test]
fn valueset_include_concept_display_is_trimmed_during_validate_code() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/consent",
        "version": "1.0.0",
        "status": "active",
        "language": "en",
        "content": "complete",
        "concept": [
            {"code": "59284-0", "display": "Consent Document"}
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/ValueSet/consent-category",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://example.org/cs/consent",
                "concept": [
                    {"code": "59284-0", "display": "  Patient Consent "}
                ]
            }]
        }
    });
    let cat = Arc::new(Catalog::load(vec![], vec![cs, vs]).unwrap());

    // Wrong display reports trimmed 'Patient Consent' (no leading/trailing whitespace)
    let out_wrong = eval_r4(
        &cat,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "http://example.org/ValueSet/consent-category"}),
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [{
                        "system": "http://example.org/cs/consent",
                        "code": "59284-0",
                        "display": "Consent Document"
                    }]
                }
            }),
            json!({"name": "displayLanguage", "valueCode": "fr-FR"}),
            json!({"name": "lenient-display-validation", "valueBoolean": true}),
        ],
    );
    assert_eq!(param_bool(&out_wrong, "result"), Some(true));
    assert_eq!(param_str(&out_wrong, "display"), Some("Patient Consent"));
    assert_eq!(
        param_str(&out_wrong, "message"),
        Some(
            "Wrong Display Name 'Consent Document' for http://example.org/cs/consent#59284-0. Valid display is 'Patient Consent' (for the language(s) 'fr-FR')"
        )
    );

    // Trimmed display is accepted cleanly
    let out_ok = eval_r4(
        &cat,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "http://example.org/ValueSet/consent-category"}),
            json!({
                "name": "coding",
                "valueCoding": {
                    "system": "http://example.org/cs/consent",
                    "code": "59284-0",
                    "display": "Patient Consent"
                }
            }),
            json!({"name": "displayLanguage", "valueCode": "fr-FR"}),
        ],
    );
    assert_eq!(param_bool(&out_ok, "result"), Some(true));
    assert_eq!(param_str(&out_ok, "display"), Some("Patient Consent"));
    assert!(param(&out_ok, "message").is_none());
}
