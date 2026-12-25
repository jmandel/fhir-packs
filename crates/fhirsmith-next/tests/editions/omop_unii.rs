//! OMOP and UNII as FHIRsmith's providers answer (tx/cs/cs-omop.js, tx/cs/cs-unii.js), over
//! small invented `tx-terminology/1` files shaped as tools/convert_omop_edition.py and
//! tools/convert_unii_edition.py write them.
use fhirsmith_next::{Catalog, engine::execute};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

use crate::common::synthetic_snomed as synthetic;
use synthetic::roaring;

const OMOP: &str = "https://fhir-terminology.ohdsi.org";
const UNII: &str = "http://fdasis.nlm.nih.gov";
const SCT: &str = "http://snomed.info/sct";
const LOINC: &str = "http://loinc.org";

const DDL: &str = "PRAGMA user_version=1;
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
    CREATE INDEX identifier_code ON identifier(value) WHERE resolves>0;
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
    CREATE VIRTUAL TABLE ix_text_item USING fts5(text,tokenize='trigram',content='');";

/// A file of `concepts` (code, display), all active, in id order, with the identity walk and
/// the all/active sets; `meta`: (key, JSON value) of the FHIR reading.
fn file(
    path: &Path,
    uri: &str,
    version: &str,
    name: &str,
    title: Option<&str>,
    concepts: &[(&str, &str)],
    meta: &[(&str, &str)],
) -> Connection {
    let db = Connection::open(path).unwrap();
    db.execute_batch(DDL).unwrap();
    db.execute_batch("BEGIN").unwrap();
    let n = concepts.len() as u32;
    db.execute(
        "INSERT INTO code_system VALUES(1,?,?,?,?,NULL,NULL,'complete',1,NULL,'en',NULL,1,?,?,?)",
        params![
            uri,
            version,
            name,
            title,
            n,
            n,
            json!({"resourceType":"CodeSystem","url":uri,"version":version}).to_string()
        ],
    )
    .unwrap();
    db.execute("INSERT INTO meta VALUES('format','tx-terminology/1')", [])
        .unwrap();
    db.execute(
        "INSERT INTO meta VALUES('complete','true'),('requires','[\"identifier-text\",\"fhir-reading\"]')",
        [],
    )
    .unwrap();
    for (k, v) in meta {
        db.execute("INSERT INTO meta VALUES(?,?)", [k, v]).unwrap();
    }
    for (i, (code, display)) in concepts.iter().enumerate() {
        let id = i as u32 + 1;
        db.execute(
            "INSERT INTO concept VALUES(?,1,?,1,?)",
            params![id, code, display],
        )
        .unwrap();
        db.execute(
            "INSERT INTO item(id,concept_id,kind,cs_id,language,text,active,preferred) VALUES(?,?,0,1,'en',?,1,?)",
            params![n + id, id, display, uri == OMOP],
        )
        .unwrap();
    }
    let walk: Vec<u8> = (1..=n).flat_map(u32::to_le_bytes).collect();
    db.execute("INSERT INTO ix_order VALUES('walk',0,?)", [walk])
        .unwrap();
    for kind in [1, 2, 3] {
        db.execute(
            "INSERT INTO ix_set VALUES(?,0,0,0,?,?)",
            params![kind, n, roaring(1..=n)],
        )
        .unwrap();
    }
    db.execute(
        "INSERT INTO ix_text_display(rowid,text) SELECT id,display FROM concept",
        [],
    )
    .unwrap();
    db.execute_batch("COMMIT").unwrap();
    db
}

/// An OMOP release in the converter's shape: concept 3 is a standard SNOMED CT observation
/// whose source code is 704198001 and which `Is a` concept 5; concept 4 a non-standard LOINC
/// measurement; 1 and 2 standard drugs.
fn omop_file(path: &Path) {
    let concepts = [
        ("1367571", "heparin"),
        ("36274733", "Furosemide Injection [Lasix]"),
        ("45772705", "Denies alcohol use"),
        (
            "3033733",
            "Sodium [Mass or Moles/volume] in Serum or Plasma",
        ),
        ("4042860", "Finding relating to alcohol drinking behavior"),
    ];
    let db = file(
        path,
        OMOP,
        "20240716",
        "OMOP_Concepts",
        Some("OMOP Unified Vocabularies"),
        &concepts,
        &[
            // (what the OMOP importer writes: spec 7.7)
            ("expansionLimits", r#"{"wholeSystem":"refuse"}"#),
            ("version", r#"{"match":"prefix"}"#),
            (
                "implicitValueSets",
                r#"[{"url":"https://fhir-terminology.ohdsi.org/ValueSet","name":"OMOPDomain","include":{"filter":[{"property":"domain","op":"=","value":""}]}},{"url":"https://fhir-terminology.ohdsi.org/ValueSet/{v}","name":"OMOPDomain{v}","include":{"filter":[{"property":"domain","op":"=","value":"{v}"}]}}]"#,
            ),
            (
                "implicitMaps",
                r#"{"base":"https://fhir-terminology.ohdsi.org/ConceptMap/","used":"to-","forwardOnly":true,"maps":[["http://hl7.org/fhir/sid/icd-9-cm","5046"],["http://snomed.info/sct","44819097"],["http://hl7.org/fhir/sid/icd-10-cm","44819098"],["http://www.ama-assn.org/go/cpt","44819100"],["http://terminology.hl7.org/CodeSystem/HCPCS-all-codes","44819101"],["http://loinc.org","44819102"],["http://www.nlm.nih.gov/research/umls/rxnorm","44819104"],["http://hl7.org/fhir/sid/ndc","44819105"],["http://unitsofmeasure.org","44819107"],["http://nucc.org/provider-taxonomy","44819137"],["http://www.whocc.no/atc","44819117"]]}"#,
            ),
            (
                "compatibility",
                r#"{"lookupNameIsTitle":true,"filterUnknownCodeMessageId":{"id":"FILTER_CODE_NOT_IN_VALUE_SET","params":["code"]},"filterRejectMessageId":{"id":"FILTER_CODE_NOT_IN_VALUE_SET","params":["code"]},"translationDisplayIsSourceDisplay":true}"#,
            ),
        ],
    );
    db.execute(
        r#"INSERT INTO filter(code,operators,reads,where_literal,value_case) VALUES('domain','["="]','"domain-id"','{"standard-concept":"S"}','exact')"#,
        [],
    )
    .unwrap();
    let domains = ["Drug", "Drug", "Observation", "Measurement", "Observation"];
    let standard = ["S", "S", "S", "NS", "S"];
    for (pid, code, values, fhir_type) in [
        (1, "domain-id", domains, "code"),
        (2, "standard-concept", standard, "code"),
    ] {
        db.execute("INSERT INTO property(id,cs_id,code,shape,fhir_type,subject_kind,lookup_rank) VALUES(?,1,?,'literal',?,'concept',?)",
                   params![pid, code, fhir_type, pid - 1]).unwrap();
        for (i, v) in values.iter().enumerate() {
            db.execute(
                "INSERT INTO literal(subject_id,property_id,group_id,value,active) VALUES(?,?,0,?,1)",
                params![i + 1, pid, v],
            )
            .unwrap();
        }
        let mut distinct: Vec<&str> = values.to_vec();
        distinct.sort();
        distinct.dedup();
        for v in distinct {
            let ids: Vec<u32> = (1..=5).filter(|i| values[*i as usize - 1] == v).collect();
            db.execute(
                "INSERT INTO ix_set VALUES(5,?,2,?,?,?)",
                params![pid, v, ids.len(), roaring(ids)],
            )
            .unwrap();
        }
    }
    // a date literal (what the OMOP importer writes for valid_start_date)
    db.execute("INSERT INTO property(id,cs_id,code,shape,fhir_type,subject_kind,lookup_rank) VALUES(5,1,'valid-start-date','literal','date','concept',6)", []).unwrap();
    db.execute(
        "INSERT INTO literal(subject_id,property_id,group_id,value,active) VALUES(3,5,0,'2002-01-31',1)",
        [],
    )
    .unwrap();
    db.execute("INSERT INTO property(id,cs_id,code,shape,fhir_type,subject_kind,lookup_rank) VALUES(3,1,'source-concept-code','mapping','Coding',NULL,8)", []).unwrap();
    db.execute("INSERT INTO mapping VALUES(3,3,?,NULL,'704198001',NULL,'equivalent'),(4,3,?,NULL,'42570-2',NULL,'equivalent')",
               [SCT, LOINC]).unwrap();
    db.execute("INSERT INTO property(id,cs_id,code,shape,subject_kind,presentation) VALUES(4,1,'Is a','link','concept','{\"value\":\"coding\"}')", []).unwrap();
    db.execute("INSERT INTO link VALUES(3,4,0,5,1,0)", [])
        .unwrap();
}

fn unii_file(path: &Path) {
    let db = file(
        path,
        UNII,
        "2024-06-22",
        "UNII Codes",
        None,
        &[
            ("R16CO5Y76E", "2-(ACETYLOXY)BENZOIC ACID"),
            ("362O9ITL9D", "ACETAMINOPHEN"),
        ],
        &[
            // (what the UNII importer writes: spec 7.9; `displayDesignation` `none`)
            ("version", r#"{"match":"prefix"}"#),
            (
                "compatibility",
                r#"{"wholeSystemIncludeEmpty":true,"unknownCodeMessageId":{"id":"UNII_CODE_NOT_FOUND","params":["code"]}}"#,
            ),
        ],
    );
    // (every name an item, the first the display: upstream's UniiDesc rows)
    db.execute(
        "INSERT INTO item(id,concept_id,kind,cs_id,language,text,active,preferred) VALUES(5,1,0,1,'en','ASPIRIN',1,0)",
        [],
    )
    .unwrap();
}

struct Server {
    catalog: Arc<Catalog>,
    _dir: tempfile::TempDir,
}

fn server() -> Server {
    let dir = tempfile::tempdir().unwrap();
    let (omop, unii) = (dir.path().join("omop.db"), dir.path().join("unii.db"));
    omop_file(&omop);
    unii_file(&unii);
    Server {
        catalog: Arc::new(Catalog::load(vec![omop, unii], vec![]).unwrap()),
        _dir: dir,
    }
}

impl Server {
    fn run(
        &self,
        kind: &str,
        operation: &str,
        parameters: Vec<Value>,
    ) -> Result<Value, (u16, String)> {
        let p = json!({"resourceType":"Parameters","parameter":parameters});
        execute(&self.catalog.view(vec![], &p), kind, operation, &p)
            .map_err(|e| (e.status, e.message))
    }
}

fn vs(include: Value) -> Value {
    json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","url":"urn:test:vs","compose":{"include":[include]}}})
}
use crate::common::fhir::{code_strs as codes, params_named as param};
fn domain(value: &str) -> Value {
    json!({"system":OMOP,"filter":[{"property":"domain","op":"=","value":value}]})
}

#[test]
fn omop_domain_filter_selects_the_standard_concepts_of_the_domain() {
    let s = server();
    let drugs = s
        .run("ValueSet", "expand", vec![vs(domain("Drug"))])
        .unwrap();
    assert_eq!(codes(&drugs), ["1367571", "36274733"]);
    // concept 4 is a measurement but not a standard concept
    let measurements = s
        .run("ValueSet", "expand", vec![vs(domain("Measurement"))])
        .unwrap();
    assert!(codes(&measurements).is_empty(), "{measurements}");
    // cs-omop.js understands `domain =` only
    for (property, op) in [("domain-id", "="), ("domain", "in"), ("concept", "=")] {
        let include =
            json!({"system":OMOP,"filter":[{"property":property,"op":op,"value":"4042860"}]});
        let (status, message) = s.run("ValueSet", "expand", vec![vs(include)]).unwrap_err();
        assert_eq!(status, 422, "{property} {op}: {message}");
    }
    // membership: the filter's reason is in the message (cs-omop.js filterLocate)
    let r = s
        .run(
            "ValueSet",
            "validate-code",
            vec![
                vs(domain("Drug")),
                json!({"name":"system","valueUri":OMOP}),
                json!({"name":"code","valueCode":"45772705"}),
            ],
        )
        .unwrap();
    let message = param(&r, "message")[0]["valueString"].as_str().unwrap();
    assert!(
        message.starts_with("Code '45772705' is not in the value set; "),
        "{message}"
    );
}

#[test]
fn omop_refuses_whole_system_listing_and_text_search() {
    let s = server();
    let (status, message) = s
        .run("ValueSet", "expand", vec![vs(json!({"system":OMOP}))])
        .unwrap_err();
    // PR `#492` (`a2fcfb4b`): OMOP whole-system `$expand` returns typed 422 `too-costly`
    // (`CODESYSTEM_TOO_LARGE_TO_ITERATE`) instead of legacy HTTP 500.
    assert_eq!(status, 422);
    assert_eq!(
        message,
        format!("The code system '{OMOP}' is too large to iterate")
    );
    let (status, message) = s
        .run(
            "ValueSet",
            "expand",
            vec![
                vs(domain("Drug")),
                json!({"name":"filter","valueString":"heparin"}),
            ],
        )
        .unwrap_err();
    assert_eq!(status, 422);
    assert_eq!(
        message,
        format!("Text search is not supported for the code system '{OMOP}'")
    );
    // a list of codes is not a listing of the system, and a validation looks the code up
    let listed = s
        .run(
            "ValueSet",
            "expand",
            vec![vs(json!({"system":OMOP,"concept":[{"code":"45772705"}]}))],
        )
        .unwrap();
    assert_eq!(codes(&listed), ["45772705"]);
    let r = s
        .run(
            "ValueSet",
            "validate-code",
            vec![
                vs(json!({"system":OMOP})),
                json!({"name":"system","valueUri":OMOP}),
                json!({"name":"code","valueCode":"45772705"}),
            ],
        )
        .unwrap();
    assert_eq!(param(&r, "result")[0]["valueBoolean"], true);
}

#[test]
fn omop_implicit_value_sets_are_the_domain_filters() {
    let s = server();
    let url = format!("{OMOP}/ValueSet/Drug");
    let r = s
        .run(
            "ValueSet",
            "expand",
            vec![json!({"name":"url","valueUri":url})],
        )
        .unwrap();
    assert_eq!(codes(&r), ["1367571", "36274733"]);
    assert_eq!(r["name"], "OMOPDomainDrug");
    assert_eq!(r["version"], "20240716");
    // dated when it is made (sqlite-v2/provider.js _templateValueSet: the current time, as
    // JavaScript's toISOString writes it)
    let date = r["date"].as_str().unwrap_or_default();
    assert!(
        date.len() == 24 && date.as_bytes()[10] == b'T' && date.ends_with('Z'),
        "{r}"
    );
    let other = s.run(
        "ValueSet",
        "expand",
        vec![
            json!({"name":"url","valueUri":url}),
            json!({"name":"valueSetVersion","valueString":"1"}),
        ],
    );
    assert!(other.is_err());
}

#[test]
fn omop_lookup_reports_relationships_as_codings_and_the_source_code() {
    let s = server();
    let r = s
        .run(
            "CodeSystem",
            "lookup",
            vec![
                json!({"name":"system","valueUri":OMOP}),
                json!({"name":"code","valueCode":"45772705"}),
            ],
        )
        .unwrap();
    assert_eq!(
        param(&r, "name")[0]["valueString"],
        "OMOP Unified Vocabularies"
    );
    let properties: Vec<String> = param(&r, "property")
        .iter()
        .map(|p| p["part"].to_string())
        .collect();
    assert!(properties.iter().any(|p| p.contains(r#""valueCode":"Is a""#)
        && p.contains(&json!({"system":OMOP,"code":"4042860","display":"Finding relating to alcohol drinking behavior"}).to_string())), "{r}");
    assert!(
        properties
            .iter()
            .any(|p| p.contains(&json!({"system":SCT,"code":"704198001"}).to_string())),
        "{r}"
    );
    // the literals before the relationships (cs-omop.js extendLookup)
    let order: Vec<&str> = param(&r, "property")
        .iter()
        .map(|p| p["part"][0]["valueCode"].as_str().unwrap())
        .filter(|c| *c != "inactive")
        .collect();
    assert_eq!(
        order,
        [
            "domain-id",
            "standard-concept",
            "valid-start-date",
            "source-concept-code",
            "Is a"
        ]
    );
    // a `date` literal is a dateTime: a $lookup property value has no date type (cs-omop.js
    // #addDateProperty; the sqlite-v2 reader's _literalValue)
    assert!(
        properties
            .iter()
            .any(|p| p.contains(r#""valueDateTime":"2002-01-31""#)),
        "{r}"
    );
    assert!(!r.to_string().contains("valueDate\""), "{r}");
    let designation = param(&r, "designation")[0].to_string();
    assert!(
        designation.contains("preferredForLanguage") && designation.contains(r#""valueCode":"en""#),
        "{designation}"
    );
}

#[test]
fn omop_expansion_reports_a_date_literal_as_a_datetime() {
    let s = server();
    let r = s
        .run(
            "ValueSet",
            "expand",
            vec![
                vs(domain("Observation")),
                json!({"name":"property","valueString":"valid-start-date"}),
            ],
        )
        .unwrap();
    let text = r.to_string();
    assert!(text.contains(r#""valueDateTime":"2002-01-31""#), "{r}");
    assert!(!text.contains("valueDate\""), "{r}");
}

#[test]
fn coding_diagnostics_use_the_edition_map_for_each_code_and_version() {
    let s = server();
    // An unavailable release has no map. In the installed release the first code
    // has no SNOMED mapping, while the next one maps to 704198001.
    let response = s
        .run(
            "ValueSet",
            "validate-code",
            vec![
                vs(json!({"system":OMOP})),
                json!({"name":"codeableConcept","valueCodeableConcept":{"coding":[
                    {"system":OMOP,"version":"19990101","code":"45772705"},
                    {"system":OMOP,"version":"20240716","code":"1367571"},
                    {"system":OMOP,"version":"20240716","code":"45772705"},
                    {"system":SCT,"code":"123456"}
                ]}}),
            ],
        )
        .unwrap();
    let issues = &param(&response, "issues")[0]["resource"]["issue"];
    let messages: Vec<_> = issues
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["details"]["text"].as_str())
        .filter(|msg| msg.contains("704198001"))
        .collect();
    assert_eq!(messages.len(), 1, "{response}");
    assert!(messages[0].contains("20240716#45772705"), "{messages:?}");
}

#[test]
fn omop_translates_its_concepts_to_their_vocabulary_and_nothing_back() {
    let s = server();
    let translate = |code: &str, from: &str, to: &str| {
        s.run(
            "ConceptMap",
            "translate",
            vec![
                json!({"name":"system","valueUri":from}),
                json!({"name":"code","valueCode":code}),
                json!({"name":"targetSystem","valueUri":to}),
            ],
        )
        .unwrap()
    };
    let r = translate("45772705", OMOP, SCT);
    assert_eq!(param(&r, "result")[0]["valueBoolean"], true, "{r}");
    assert_eq!(
        param(&r, "used-conceptmap")[0]["valueUri"],
        format!("{OMOP}/ConceptMap/to-44819097|20240716")
    );
    let m = param(&r, "match")[0].to_string();
    assert!(
        m.contains(
            &json!({"system":SCT,"code":"704198001","display":"Denies alcohol use"}).to_string()
        ),
        "{m}"
    );
    assert!(m.contains(&format!("{OMOP}/ConceptMap/to-44819097")), "{m}");
    // a concept of another vocabulary: the map is offered, and has nothing
    for (code, from, to) in [("4042860", OMOP, LOINC), ("704198001", SCT, OMOP)] {
        let r = translate(code, from, to);
        assert_eq!(param(&r, "result")[0]["valueBoolean"], false, "{r}");
        assert_eq!(
            param(&r, "message")[0]["valueString"],
            "No translations found",
            "{r}"
        );
        assert_eq!(
            param(&r, "used-system")[0]["valueUri"],
            format!("{OMOP}|20240716"),
            "{r}"
        );
    }
    // the maps are not found by URL (cs-omop.js findImplicitConceptMap): a map that is not
    // known, which is no translation and an issue saying so (tx/workers/translate.js
    // TRANSLATE_CONCEPTMAP_UNKNOWN, FHIRsmith 89e6b5bd)
    let by_url = s.run(
        "ConceptMap",
        "translate",
        vec![
            json!({"name":"url","valueUri":format!("{OMOP}/ConceptMap/44819097")}),
            json!({"name":"system","valueUri":OMOP}),
            json!({"name":"code","valueCode":"45772705"}),
        ],
    );
    let by_url = by_url.unwrap();
    assert_eq!(
        param(&by_url, "result")[0]["valueBoolean"],
        false,
        "{by_url}"
    );
    assert_eq!(
        param(&by_url, "issues")[0]["resource"]["issue"][0]["extension"][0]["valueString"],
        "TRANSLATE_CONCEPTMAP_UNKNOWN",
        "{by_url}"
    );
}

#[test]
fn unii_lists_nothing_whole_understands_no_filter_and_says_why_a_code_is_unknown() {
    let s = server();
    let whole = s
        .run("ValueSet", "expand", vec![vs(json!({"system":UNII}))])
        .unwrap();
    assert_eq!(whole["expansion"]["total"], 0, "{whole}");
    let listed = s
        .run(
            "ValueSet",
            "expand",
            vec![vs(json!({"system":UNII,"concept":[{"code":"R16CO5Y76E"}]}))],
        )
        .unwrap();
    assert_eq!(codes(&listed), ["R16CO5Y76E"]);
    let (status, _) = s
        .run(
            "ValueSet",
            "expand",
            vec![
                vs(json!({"system":UNII})),
                json!({"name":"filter","valueString":"acid"}),
            ],
        )
        .unwrap_err();
    assert_eq!(status, 422);
    let (status, message) = s
        .run(
            "ValueSet",
            "expand",
            vec![vs(
                json!({"system":UNII,"filter":[{"property":"code","op":"regex","value":"R.*"}]}),
            )],
        )
        .unwrap_err();
    assert_eq!(status, 422, "{message}");
    let r = s
        .run(
            "ValueSet",
            "validate-code",
            vec![
                vs(json!({"system":UNII})),
                json!({"name":"system","valueUri":UNII}),
                json!({"name":"code","valueCode":"R16CO5Y76E"}),
            ],
        )
        .unwrap();
    assert_eq!(param(&r, "result")[0]["valueBoolean"], true);
    let r = s
        .run(
            "CodeSystem",
            "validate-code",
            vec![
                json!({"name":"url","valueUri":UNII}),
                json!({"name":"code","valueCode":"NOTACODE00"}),
            ],
        )
        .unwrap();
    assert!(
        r.to_string().contains("UNII Code 'NOTACODE00' not found"),
        "{r}"
    );
    // PR #520 (`tx/sqlite-v2/provider.js:1000`): non-SNOMED sqlite-v2 editions prepend the
    // non-empty display as a `preferredForLanguage` designation before the stored items.
    let r = s
        .run(
            "CodeSystem",
            "lookup",
            vec![
                json!({"name":"system","valueUri":UNII}),
                json!({"name":"code","valueCode":"R16CO5Y76E"}),
            ],
        )
        .unwrap();
    assert_eq!(
        param(&r, "display")[0]["valueString"],
        "2-(ACETYLOXY)BENZOIC ACID"
    );
    let designations: Vec<&Value> = param(&r, "designation")
        .into_iter()
        .map(|d| &d["part"])
        .collect();
    assert_eq!(
        designations,
        [
            &json!([{"name":"language","valueCode":"en"},{"name":"use","valueCoding":{"system":"http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra","code":"preferredForLanguage","display":"Preferred For Language"}},{"name":"value","valueString":"2-(ACETYLOXY)BENZOIC ACID"}]),
            &json!([{"name":"language","valueCode":"en"},{"name":"value","valueString":"2-(ACETYLOXY)BENZOIC ACID"}]),
            &json!([{"name":"language","valueCode":"en"},{"name":"value","valueString":"ASPIRIN"}]),
        ]
    );
    // an expansion row leaves out the preferredForLanguage display designation, keeping the
    // stored UNII synonym items (PR #520 `tx/sqlite-v2/provider.js:1005` + `expand.js: t !== pref`)
    let r = s
        .run(
            "ValueSet",
            "expand",
            vec![
                vs(json!({"system":UNII,"concept":[{"code":"R16CO5Y76E"}]})),
                json!({"name":"includeDesignations","valueBoolean":true}),
            ],
        )
        .unwrap();
    assert_eq!(
        r["expansion"]["contains"][0]["designation"],
        json!([
            {"language":"en","value":"2-(ACETYLOXY)BENZOIC ACID"},
            {"language":"en","value":"ASPIRIN"}
        ]),
        "{r}"
    );
    // a later name is a valid display
    let r = s
        .run(
            "CodeSystem",
            "validate-code",
            vec![
                json!({"name":"url","valueUri":UNII}),
                json!({"name":"code","valueCode":"R16CO5Y76E"}),
                json!({"name":"display","valueString":"aspirin"}),
            ],
        )
        .unwrap();
    assert_eq!(param(&r, "result")[0]["valueBoolean"], true, "{r}");
}

/// A compose of a value set of one edition and a whole code system of another edition with
/// more than 600,000 codes pages, as the per-include path pages an include no other include
/// can repeat codes of; the same-edition composition path once listed the large include in
/// full before finding the two editions differ, and refused it as too costly (task 188).
#[test]
fn compose_of_an_import_and_a_large_system_of_another_edition_pages() {
    let dir = tempfile::tempdir().unwrap();
    let (big, unii) = (dir.path().join("big.db"), dir.path().join("unii.db"));
    let size = 600_001;
    let names: Vec<(String, String)> = (1..=size)
        .map(|i| (format!("B{i}"), format!("big {i}")))
        .collect();
    let concepts: Vec<(&str, &str)> = names
        .iter()
        .map(|(c, d)| (c.as_str(), d.as_str()))
        .collect();
    file(&big, "urn:test:big", "1", "Big", None, &concepts, &[]);
    unii_file(&unii);
    let imported = json!({"resourceType":"ValueSet","url":"urn:test:unii-all","status":"active",
        "compose":{"include":[{"system":UNII}]}});
    let catalog = Arc::new(Catalog::load(vec![big, unii], vec![imported]).unwrap());
    for include in [
        json!([{"valueSet":["urn:test:unii-all"]},{"system":"urn:test:big"}]),
        json!([{"system":"urn:test:big"},{"valueSet":["urn:test:unii-all"]}]),
        // (an include of a system and a value set: where its codes come from is not known
        // before it is listed)
        json!([{"system":"urn:test:big"},{"system":UNII,"valueSet":["urn:test:unii-all"]}]),
    ] {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":include}}},
            {"name":"count","valueInteger":10}]});
        let out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p)
            .unwrap_or_else(|e| panic!("{include}: {} {}", e.status, e.message));
        assert_eq!(codes(&out).len(), 10, "{include}");
    }
}

/// An edition with no designation behaviour (neither preferredForLanguage nor distinct texts):
/// its rows leave out the first designation equal to the display, whatever its language or
/// use. With `designation` selectors pushed into the read (task 190) the one left out must be
/// the one the whole read leaves out: here the French term, read before the English one.
#[test]
fn designation_selectors_leave_out_the_designation_the_whole_read_leaves_out() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plain.db");
    let db = file(
        &path,
        "urn:test:plain",
        "1",
        "Plain",
        None,
        &[("A", "Aspirin")],
        &[],
    );
    // (items are read in id order: the French copy of the display comes first)
    db.execute("UPDATE item SET id=10 WHERE id=2", []).unwrap();
    db.execute_batch(
        "INSERT INTO item(id,concept_id,kind,cs_id,language,text,active) VALUES
           (3,1,0,1,'fr','Aspirin',1),(11,1,0,1,'en','acetylsalicylic acid',1)",
    )
    .unwrap();
    drop(db);
    let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());
    let expand = |selectors: &[&str]| {
        let mut parameter = vec![
            vs(json!({"system":"urn:test:plain","concept":[{"code":"A"}]})),
            json!({"name":"includeDesignations","valueBoolean":true}),
        ];
        for s in selectors {
            parameter.push(json!({"name":"designation","valueString":s}));
        }
        let p = json!({"resourceType":"Parameters","parameter":parameter});
        let out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
        out["expansion"]["contains"][0]["designation"].clone()
    };
    // (a selector naming a use system and no code matches nothing and keeps the read whole)
    let whole = expand(&["en", "urn:test:all|"]);
    assert_eq!(
        whole,
        json!([{"language":"en","value":"Aspirin"},{"language":"en","value":"acetylsalicylic acid"}])
    );
    assert_eq!(expand(&["en"]), whole);
}

/// Two stored copies of the display in different languages, the French one first: the row
/// leaves out the first (an edition with no designation behaviour drops it from the read; one
/// with preferredForLanguage designations leaves it out of the expansion row). With
/// `designation` selectors pushed into the read (task 190) a selector that reads only the
/// later, English, copy must still list it.
#[test]
fn designation_selectors_reading_only_the_later_copy_of_the_display_list_it() {
    for preferred in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plain.db");
        let behaviour: &[(&str, &str)] = if preferred {
            &[("preferredForLanguage", "true")]
        } else {
            &[]
        };
        let db = file(
            &path,
            "urn:test:plain",
            "1",
            "Plain",
            None,
            &[("A", "Aspirin")],
            behaviour,
        );
        // (items are read in id order: the French copy of the display comes first)
        db.execute("UPDATE item SET id=10, preferred=? WHERE id=2", [preferred])
            .unwrap();
        db.execute(
            "INSERT INTO item(id,concept_id,kind,cs_id,language,text,active,preferred) VALUES
               (3,1,0,1,'fr','Aspirin',1,?1),(11,1,0,1,'en','acetylsalicylic acid',1,0)",
            [preferred],
        )
        .unwrap();
        drop(db);
        let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());
        let expand = |selectors: &[&str]| {
            let mut parameter = vec![
                vs(json!({"system":"urn:test:plain","concept":[{"code":"A"}]})),
                json!({"name":"includeDesignations","valueBoolean":true}),
            ];
            for s in selectors {
                parameter.push(json!({"name":"designation","valueString":s}));
            }
            let p = json!({"resourceType":"Parameters","parameter":parameter});
            let out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
            out["expansion"]["contains"][0]["designation"].clone()
        };
        for selectors in [
            &["en"][..],
            &["fr"],
            &["preferredForLanguage"],
            &["en", "fr"],
        ] {
            // (a selector naming a use system and no code matches nothing and keeps the read
            // whole)
            let mut whole_read = selectors.to_vec();
            whole_read.push("urn:test:all|");
            let whole = expand(&whole_read);
            assert_eq!(
                expand(selectors),
                whole,
                "{selectors:?} preferred={preferred}"
            );
            if !preferred && selectors == ["en"] {
                assert!(
                    whole
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|d| d["language"] == "en" && d["value"] == "Aspirin"),
                    "{whole}"
                );
            }
            if preferred && selectors == ["fr"] {
                assert!(
                    whole
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|d| d["language"] == "fr" && d["value"] == "Aspirin"),
                    "{whole}"
                );
            }
        }
    }
}

/// PR #545: OMOP sqlite-v2 `implicitMaps.within` (`maps-to`), `implicitMaps.through`
/// (`<from>-maps-to-<to>`), `implicitMaps.used` URL resolution, `named_only` (`?`) editions,
/// and `$translate` with `targetSystem = system|version`.
#[test]
fn omop_v2_within_through_used_urls_and_named_only_target_version() {
    let dir = tempfile::tempdir().unwrap();
    let icd10 = "http://hl7.org/fhir/sid/icd-10-cm";

    let build_omop_v2 = |path: &Path, version: &str, mapped_sct: &str, mapped_sct_disp: &str| {
        let concepts = [
            ("100", "Z82.4 source concept"),
            ("200", mapped_sct_disp),
        ];
        let db = file(
            path,
            OMOP,
            version,
            "OMOP_Concepts",
            Some("OMOP Unified Vocabularies"),
            &concepts,
            &[
                ("expansionLimits", r#"{"wholeSystem":"refuse"}"#),
                ("version", r#"{"match":"prefix"}"#),
                (
                    "implicitMaps",
                    r#"{"base":"https://fhir-terminology.ohdsi.org/ConceptMap/","used":"to-","forwardOnly":true,"maps":[["http://snomed.info/sct","44819097"],["http://hl7.org/fhir/sid/icd-10-cm","44819098"]],"within":[{"key":"maps-to","property":"maps-to"}],"through":{"key":"maps-to","property":"maps-to"}}"#,
                ),
                (
                    "compatibility",
                    r#"{"lookupNameIsTitle":true,"translationDisplayIsSourceDisplay":true}"#,
                ),
            ],
        );
        db.execute(
            "INSERT INTO property(id,cs_id,code,shape,fhir_type,internal) VALUES
                (1,1,'source-concept-code','mapping','Coding',0),
                (2,1,'maps-to','mapping','Coding',1)",
            [],
        )
        .unwrap();
        // concept 100 is ICD-10-CM Z82.4; concept 200 is SNOMED mapped_sct; 100 maps-to 200
        db.execute(
            "INSERT INTO mapping VALUES
                (1,1,?1,NULL,'Z82.4',NULL,'equivalent'),
                (2,1,?2,NULL,?3,NULL,'equivalent'),
                (1,2,?4,NULL,'200',?5,'equivalent')",
            params![icd10, SCT, mapped_sct, OMOP, mapped_sct_disp],
        )
        .unwrap();
    };

    let full_path = dir.path().join("omop-full.db");
    let cut_path = dir.path().join("omop-cut.db");
    build_omop_v2(&full_path, "20260829", "428251008", "History of heart disease");
    build_omop_v2(&cut_path, "20260829-test", "999999999", "Cut target concept");

    let catalog = Arc::new(
        Catalog::load_editions(
            vec![
                (
                    cut_path.clone(),
                    fhirsmith_next::EditionOverrides {
                        named_only: true,
                        ..Default::default()
                    },
                ),
                (full_path, fhirsmith_next::EditionOverrides::default()),
            ],
            vec![],
            None,
        )
        .unwrap(),
    );

    let translate = |params: Vec<Value>| {
        let p = json!({"resourceType": "Parameters", "parameter": params});
        execute(&catalog.view(vec![], &p), "ConceptMap", "translate", &p)
    };
    let result_bool = |v: &Value| {
        param(v, "result")
            .first()
            .and_then(|p| p["valueBoolean"].as_bool())
    };
    let used_cm = |v: &Value| {
        param(v, "used-conceptmap")
            .first()
            .and_then(|p| p["valueUri"].as_str().or_else(|| p["valueCanonical"].as_str()))
            .map(str::to_owned)
    };

    // 1. Unversioned OMOP -> OMOP uses default (20260829), NOT named-only cut (even though cut was listed first)
    let r = translate(vec![
        json!({"name": "system", "valueUri": OMOP}),
        json!({"name": "code", "valueCode": "100"}),
        json!({"name": "targetsystem", "valueUri": OMOP}),
    ])
    .unwrap();
    assert_eq!(result_bool(&r), Some(true), "{r}");
    assert_eq!(
        used_cm(&r).as_deref(),
        Some("https://fhir-terminology.ohdsi.org/ConceptMap/maps-to|20260829"),
        "{r}"
    );
    assert!(r["parameter"].to_string().contains("History of heart disease"));

    // 2. targetsystem with explicit cut version selects the named-only edition
    let r_cut = translate(vec![
        json!({"name": "system", "valueUri": OMOP}),
        json!({"name": "code", "valueCode": "100"}),
        json!({"name": "targetsystem", "valueUri": format!("{OMOP}|20260829-test")}),
    ])
    .unwrap();
    assert_eq!(result_bool(&r_cut), Some(true), "{r_cut}");
    assert_eq!(
        used_cm(&r_cut).as_deref(),
        Some("https://fhir-terminology.ohdsi.org/ConceptMap/maps-to|20260829-test"),
        "{r_cut}"
    );
    assert!(r_cut.to_string().contains("Cut target concept"), "{r_cut}");

    // 3. Explicit ConceptMap URL for `used` (`to-44819097`)
    let r_used = translate(vec![
        json!({"name": "url", "valueUri": "https://fhir-terminology.ohdsi.org/ConceptMap/to-44819097"}),
        json!({"name": "system", "valueUri": OMOP}),
        json!({"name": "code", "valueCode": "200"}),
    ])
    .unwrap();
    assert_eq!(result_bool(&r_used), Some(true), "{r_used}");
    assert!(r_used.to_string().contains("428251008"), "{r_used}");

    // 4. Explicit ConceptMap URL with named-only version selects the cut
    let r_used_cut = translate(vec![
        json!({"name": "url", "valueUri": "https://fhir-terminology.ohdsi.org/ConceptMap/to-44819097"}),
        json!({"name": "conceptMapVersion", "valueString": "20260829-test"}),
        json!({"name": "system", "valueUri": OMOP}),
        json!({"name": "code", "valueCode": "200"}),
    ])
    .unwrap();
    assert_eq!(result_bool(&r_used_cut), Some(true), "{r_used_cut}");
    assert!(r_used_cut.to_string().contains("999999999"), "{r_used_cut}");

    // 5. `through`: ICD-10-CM -> SNOMED CT bridged via OMOP `maps-to`
    let r_through = translate(vec![
        json!({"name": "system", "valueUri": icd10}),
        json!({"name": "code", "valueCode": "Z82.4"}),
        json!({"name": "targetsystem", "valueUri": SCT}),
    ])
    .unwrap();
    assert_eq!(result_bool(&r_through), Some(true), "{r_through}");
    assert_eq!(
        used_cm(&r_through).as_deref(),
        Some("https://fhir-terminology.ohdsi.org/ConceptMap/44819098-maps-to-44819097|20260829"),
        "{r_through}"
    );
    assert!(r_through.to_string().contains("428251008"), "{r_through}");

    // 6. `through` by explicit URL
    let r_through_url = translate(vec![
        json!({"name": "url", "valueUri": "https://fhir-terminology.ohdsi.org/ConceptMap/44819098-maps-to-44819097"}),
        json!({"name": "system", "valueUri": icd10}),
        json!({"name": "code", "valueCode": "Z82.4"}),
    ])
    .unwrap();
    assert_eq!(result_bool(&r_through_url), Some(true), "{r_through_url}");
    assert!(r_through_url.to_string().contains("428251008"), "{r_through_url}");

    // 7. Alone, a named-only edition has NO unversioned default
    let alone = Arc::new(
        Catalog::load_editions(
            vec![(
                cut_path,
                fhirsmith_next::EditionOverrides {
                    named_only: true,
                    ..Default::default()
                },
            )],
            vec![],
            None,
        )
        .unwrap(),
    );
    let p_unver = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "https://fhir-terminology.ohdsi.org/ConceptMap/maps-to"},
            {"name": "system", "valueUri": OMOP},
            {"name": "code", "valueCode": "100"}
        ]
    });
    let r_unver =
        execute(&alone.view(vec![], &p_unver), "ConceptMap", "translate", &p_unver).unwrap();
    assert_eq!(
        result_bool(&r_unver),
        Some(false),
        "named-only edition must not answer unversioned ConceptMap URL: {r_unver}"
    );
    assert_eq!(
        param(&r_unver, "issues")[0]["resource"]["issue"][0]["extension"][0]["valueString"],
        "TRANSLATE_CONCEPTMAP_UNKNOWN",
        "{r_unver}"
    );
    let p_ver = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "https://fhir-terminology.ohdsi.org/ConceptMap/maps-to"},
            {"name": "conceptMapVersion", "valueString": "20260829-test"},
            {"name": "system", "valueUri": OMOP},
            {"name": "code", "valueCode": "100"}
        ]
    });
    let r_ver = execute(&alone.view(vec![], &p_ver), "ConceptMap", "translate", &p_ver).unwrap();
    assert_eq!(result_bool(&r_ver), Some(true), "{r_ver}");
}
