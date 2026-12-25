//! Port of the 3 terminology changes from upstream FHIRsmith `origin/main` `585781b4` (PR #490):
//! 1. `e5d675fe` (`report SCT editions correctly`): `heldReleaseVersion` emits
//!    `http://snomed.info/sct/{module}/version/{date}` only when the catalog holds a loaded
//!    SNOMED CT edition matching `(module, date)` (accepting `/sct/` or `/xsct/`); otherwise
//!    edition-only `http://snomed.info/sct/{module}`.
//! 2. `e92d64c0` (`fix issue in VCL parser`): 49-level and 99-level nested VCL expressions
//!    (with and without a default system) compile cleanly in linear time.
//! 3. `05a916c9` (`protect server from uploads of LOINC etc`): `TX_SPECIAL_CODE_SYSTEM_SENT`
//!    (HTTP 403, `forbidden`) refuses inline `CodeSystem` uploads (`tx-resource`, `codeSystem`,
//!    `valueSet`) for built-in/loaded providers and (not `fhir.tx.support`'s since `147b8e56`)
//!    configured `special_code_systems`, while allowing supplements and ordinary CodeSystems.
use fhirsmith_next::{Catalog, Indexed, engine::execute, is_tx_support_package, vcl};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use tempfile::tempdir;

const SCT: &str = "http://snomed.info/sct";
const LOINC: &str = "http://loinc.org";
const UCUM: &str = "http://unitsofmeasure.org";
const INTL_MODULE: &str = "900000000000207008";
const TEST_MODULE: &str = "31000003106";

fn params_of(parts: Vec<Value>) -> Value {
    json!({"resourceType": "Parameters", "parameter": parts})
}

fn run_ok(catalog: &Arc<Catalog>, resource: &str, op: &str, parts: Vec<Value>) -> Value {
    let body = params_of(parts);
    execute(&catalog.view(vec![], &body), resource, op, &body).unwrap()
}

fn run_err(catalog: &Arc<Catalog>, resource: &str, op: &str, parts: Vec<Value>) -> (u16, Value) {
    let body = params_of(parts);
    let err = execute(&catalog.view(vec![], &body), resource, op, &body).unwrap_err();
    (err.status, err.outcome())
}

fn create_edition_schema(db: &Connection) {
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
}

/// Build a minimal synthetic SNOMED CT edition DB. If `dep_target_date` is `Some(date)`, records
/// a module dependency from `module` to `INTL_MODULE` at `date`.
fn build_snomed_edition(path: &Path, version: &str, module: &str, dep_target_date: Option<&str>) {
    let db = Connection::open(path).unwrap();
    create_edition_schema(&db);

    let resource = json!({
        "resourceType": "CodeSystem",
        "id": format!("sct-{module}"),
        "url": SCT,
        "version": version,
        "name": "SNOMED_CT",
        "title": "SNOMED CT",
        "status": "active",
        "content": "complete",
        "compositional": true,
        "hierarchyMeaning": "is-a"
    })
    .to_string();

    let concepts: Vec<(u32, &str, i32, &str)> = vec![
        (1, "138875005", 1, "SNOMED CT Concept"),
        (2, INTL_MODULE, 1, "SNOMED CT core module"),
        (3, TEST_MODULE, 1, "Test Edition module"),
        (4, "86259008", 1, "Biopsy of liver"),
    ];
    let total = concepts.len() as i64;
    db.execute(
        "INSERT INTO code_system VALUES(1,?,?,'SNOMED_CT','SNOMED CT',NULL,'2025-09-09','complete',1,'is-a','en',1,1,?,?,?)",
        params![SCT, version, total, total, resource],
    )
    .unwrap();

    for (k, v) in [
        ("format", "tx-terminology/1"),
        ("complete", "true"),
        ("requires", r#"["identifier-text","fhir-reading"]"#),
        ("grammar", r#""snomed""#),
        ("languages", r#"["en"]"#),
        ("version", r#"{"match":"prefix","partial":"/version/"}"#),
        (
            "order",
            r#"{"expansion":["stored"],"searchTies":["code-number"],"links":["stored","property-id","group","code"],"literals":["property","value"]}"#,
        ),
    ] {
        db.execute("INSERT INTO meta VALUES(?,?)", params![k, v])
            .unwrap();
    }
    if let Some(date) = dep_target_date {
        let deps = json!([[module, INTL_MODULE, "20250909", date]]).to_string();
        db.execute(
            "INSERT INTO meta VALUES('moduleDependencies',?)",
            params![deps],
        )
        .unwrap();
    }

    for &(id, code, act, disp) in &concepts {
        db.execute(
            "INSERT INTO concept VALUES(?,1,?,?,?)",
            params![id, code, act, disp],
        )
        .unwrap();
    }
    db.execute(
        "INSERT INTO property(id,cs_id,code,shape,subsumption,refinable,by_target) VALUES(1,1,'116680003','link',1,1,1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO property(id,cs_id,code,shape,subsumption,refinable,by_target) VALUES(2,1,'moduleId','link',0,0,0)",
        [],
    )
    .unwrap();
    // Mark concept 4 (86259008) as belonging to the International Edition module (concept 2)
    db.execute("INSERT INTO link VALUES(4,2,0,2,1,0)", [])
        .unwrap();
    db.execute("INSERT INTO link VALUES(4,1,0,1,1,0)", [])
        .unwrap();
}

/// Build a minimal synthetic LOINC edition DB.
fn build_loinc_edition(path: &Path, version: &str) {
    let db = Connection::open(path).unwrap();
    create_edition_schema(&db);

    let resource = json!({
        "resourceType": "CodeSystem",
        "id": "loinc",
        "url": LOINC,
        "version": version,
        "name": "LOINC",
        "title": "LOINC",
        "status": "active",
        "content": "complete"
    })
    .to_string();
    db.execute(
        "INSERT INTO code_system VALUES(1,?,?,'LOINC','LOINC',NULL,'2026-01-01','complete',1,NULL,'en',0,1,1,1,?)",
        params![LOINC, version, resource],
    )
    .unwrap();
    for (k, v) in [
        ("format", "tx-terminology/1"),
        ("complete", "true"),
        ("requires", r#"["identifier-text","fhir-reading"]"#),
        ("languages", r#"["en"]"#),
    ] {
        db.execute("INSERT INTO meta VALUES(?,?)", params![k, v])
            .unwrap();
    }
    db.execute(
        "INSERT INTO concept VALUES(1,1,'8480-6',1,'Systolic blood pressure')",
        [],
    )
    .unwrap();
}

fn translate_target_version(catalog: &Arc<Catalog>, source_version: &str) -> String {
    let out = run_ok(
        catalog,
        "ConceptMap",
        "translate",
        vec![
            json!({
                "name": "coding",
                "valueCoding": {
                    "system": SCT,
                    "version": source_version,
                    "code": "86259008"
                }
            }),
            json!({
                "name": "targetSystem",
                "valueUri": format!("{SCT}|http://snomed.info/sct/{INTL_MODULE}")
            }),
        ],
    );
    let m = out["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "match")
        .expect("translation match");
    let concept = m["part"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "concept")
        .expect("match concept");
    concept["valueCoding"]["version"]
        .as_str()
        .expect("match concept version")
        .to_owned()
}

/// Upstream `e5d675fe` (`report SCT editions correctly`):
/// `$translate` into a SNOMED CT edition reports `http://snomed.info/sct/{module}/version/{date}`
/// ONLY when the catalog holds a loaded SNOMED edition matching `(module, date)` (accepting both
/// `/sct/` and `/xsct/`); otherwise it reports edition-only `http://snomed.info/sct/{module}`.
#[test]
fn sct_cross_edition_translate_reports_version_only_when_held() {
    let dir = tempdir().unwrap();
    let src_version = format!("http://snomed.info/xsct/{TEST_MODULE}/version/20250909");
    let src_path = dir.path().join("sct-test-20250909.db");
    build_snomed_edition(&src_path, &src_version, TEST_MODULE, Some("20250801"));

    // 1. Target International release NOT loaded -> edition-only URI
    let cat_unheld = Arc::new(Catalog::load(vec![src_path.clone()], vec![]).unwrap());
    assert_eq!(
        translate_target_version(&cat_unheld, &src_version),
        format!("http://snomed.info/sct/{INTL_MODULE}")
    );

    // 2. Different release (20250201) of International module loaded -> still edition-only URI
    let other_intl_path = dir.path().join("sct-intl-20250201.db");
    build_snomed_edition(
        &other_intl_path,
        &format!("http://snomed.info/sct/{INTL_MODULE}/version/20250201"),
        INTL_MODULE,
        None,
    );
    let cat_other =
        Arc::new(Catalog::load(vec![src_path.clone(), other_intl_path], vec![]).unwrap());
    assert_eq!(
        translate_target_version(&cat_other, &src_version),
        format!("http://snomed.info/sct/{INTL_MODULE}")
    );

    // 3. Exact target release (20250801) loaded under `/sct/` -> full release URI
    let held_intl_path = dir.path().join("sct-intl-20250801.db");
    build_snomed_edition(
        &held_intl_path,
        &format!("http://snomed.info/sct/{INTL_MODULE}/version/20250801"),
        INTL_MODULE,
        None,
    );
    let cat_held = Arc::new(Catalog::load(vec![src_path.clone(), held_intl_path], vec![]).unwrap());
    assert_eq!(
        translate_target_version(&cat_held, &src_version),
        format!("http://snomed.info/sct/{INTL_MODULE}/version/20250801")
    );

    // 4. Exact target release (20250801) loaded under `/xsct/` -> still recognised and reported as `/sct/`
    let held_xsct_path = dir.path().join("xsct-intl-20250801.db");
    build_snomed_edition(
        &held_xsct_path,
        &format!("http://snomed.info/xsct/{INTL_MODULE}/version/20250801"),
        INTL_MODULE,
        None,
    );
    let cat_held_xsct = Arc::new(Catalog::load(vec![src_path, held_xsct_path], vec![]).unwrap());
    assert_eq!(
        translate_target_version(&cat_held_xsct, &src_version),
        format!("http://snomed.info/sct/{INTL_MODULE}/version/20250801")
    );
}

/// Upstream `e92d64c0` (`fix issue in VCL parser`):
/// 49-level and 99-level nested VCL expressions (with and without default system) parse cleanly
/// and promptly without quadratic/exponential blowup.
#[test]
fn vcl_49_and_99_level_nested_expressions_parse_fast() {
    let big: String = (0..1000)
        .map(|i| format!("p=c{i}"))
        .collect::<Vec<_>>()
        .join(";");
    let big_scoped = format!("(http://b)({big})");

    let mut nested49 = big_scoped.clone();
    for i in 0..49 {
        nested49 = format!("(({nested49}),(http://q)q{i}=x);({big_scoped})");
    }
    let t0 = std::time::Instant::now();
    let vs49 = vcl::parse(&nested49).expect("49-level no-default VCL parses");
    assert!(!vs49.compose.include.is_empty());
    assert!(
        t0.elapsed().as_secs() < 5,
        "49-level took {:?}",
        t0.elapsed()
    );

    let mut nested99 = "(http://x)a".to_owned();
    for i in 0..99 {
        nested99 = format!("(http://s{i})a{i},({nested99}),({big_scoped})");
    }
    let t1 = std::time::Instant::now();
    let vs99 = vcl::parse(&nested99).expect("99-level no-default VCL parses");
    assert!(!vs99.compose.include.is_empty());
    assert!(
        t1.elapsed().as_secs() < 5,
        "99-level took {:?}",
        t1.elapsed()
    );
}

fn assert_special_refused(status: u16, oo: &Value, expected_what: &str, expected_admin: &str) {
    assert_eq!(status, 403, "{oo}");
    assert_eq!(oo["resourceType"], "OperationOutcome", "{oo}");
    let issue = &oo["issue"][0];
    assert_eq!(issue["severity"], "error");
    assert_eq!(issue["code"], "forbidden");
    assert_eq!(
        issue["details"]["coding"],
        json!([{
            "system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type",
            "code": "invalid-data"
        }])
    );
    assert!(issue.get("diagnostics").is_none(), "{oo}");
    assert_eq!(
        issue["extension"],
        json!([{
            "url": "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id",
            "valueString": "TX_SPECIAL_CODE_SYSTEM_SENT"
        }])
    );
    assert_eq!(
        issue["details"]["text"],
        format!(
            "This server supports the code system {expected_what} itself, so it is not to be sent (as a tx-resource): leave it out, and the server uses its own. Only a user who is logged in, with the role 'upload-special-code-systems', may send it. If you believe you really need to, consult the server's administrator ({expected_admin})"
        )
    );
}

/// Upstream `05a916c9` (`protect server from uploads of LOINC etc`):
/// Refuses inline uploads of LOINC, SNOMED CT, UCUM, built-in providers, configured
/// and configured `special_code_systems` (not `fhir.tx.support`'s CodeSystems: 147b8e56) with 403
/// `TX_SPECIAL_CODE_SYSTEM_SENT`, while allowing supplements and ordinary CodeSystems.
#[test]
fn special_code_system_sent_returns_403_and_allows_supplements_and_ordinary() {
    let dir = tempdir().unwrap();
    let loinc_db = dir.path().join("loinc-2.83.db");
    let sct_db = dir.path().join("sct-intl-20250801.db");
    build_loinc_edition(&loinc_db, "2.83");
    build_snomed_edition(
        &sct_db,
        &format!("http://snomed.info/sct/{INTL_MODULE}/version/20250801"),
        INTL_MODULE,
        None,
    );

    // Installed resources from fhir.tx.support, fhir.tx.support.r4, fhir.tx.support.tests, and THO
    let mk_pkg_cs = |url: &str, pkg: &str| {
        Arc::new(
            Indexed::new(json!({
                "resourceType": "CodeSystem",
                "url": url,
                "version": "1",
                "status": "active",
                "content": "complete",
                "concept": [{"code": "a", "display": "A"}]
            }))
            .from_package(Some(pkg)),
        )
    };
    let installed = vec![
        mk_pkg_cs("urn:iso:std:iso:11073:10101", "fhir.tx.support#1.0.5"),
        mk_pkg_cs("http://example.org/r4-support", "fhir.tx.support.r4"),
        mk_pkg_cs(
            "http://example.org/tests-pkg",
            "fhir.tx.support.tests#0.1.0",
        ),
        mk_pkg_cs(
            "http://terminology.hl7.org/CodeSystem/x",
            "hl7.terminology.r4#6.0.0",
        ),
    ];

    let base = Catalog::load(vec![loinc_db, sct_db], vec![]).unwrap();
    let catalog = Arc::new(
        base.bind_resources(installed)
            .with_special_code_systems(&[" http://example.org/listed|1 ".to_owned()])
            .unwrap()
            .with_administrator_email(Some("admin@example.org".to_owned())),
    );

    // Package matcher checks
    assert!(is_tx_support_package("fhir.tx.support"));
    assert!(is_tx_support_package("fhir.tx.support#1.0.5"));
    assert!(is_tx_support_package("fhir.tx.support.r4"));
    assert!(is_tx_support_package("fhir.tx.support.r4#0.1.0"));
    assert!(is_tx_support_package("fhir.tx.support.r5#0.1.0"));
    assert!(!is_tx_support_package("fhir.tx.support.tests"));
    assert!(!is_tx_support_package("fhir.tx.support.tests#0.1.0"));
    assert!(!is_tx_support_package("hl7.terminology.r4#6.0.0"));

    // Catalog::special_code_system classification
    assert_eq!(
        catalog.special_code_system("http://loinc.org|2.83"),
        Some("provider")
    );
    assert_eq!(catalog.special_code_system(SCT), Some("provider"));
    assert_eq!(catalog.special_code_system(UCUM), Some("provider"));
    assert_eq!(
        catalog.special_code_system("urn:ietf:bcp:47"),
        Some("provider")
    );
    assert_eq!(
        catalog.special_code_system("urn:ietf:bcp:13"),
        Some("provider")
    );
    assert_eq!(
        catalog.special_code_system("urn:ietf:rfc:3986"),
        Some("provider")
    );
    assert_eq!(
        catalog.special_code_system("urn:iso:std:iso:3166"),
        Some("provider")
    );
    assert_eq!(
        catalog.special_code_system("urn:iso:std:iso:4217"),
        Some("provider")
    );
    // (FHIRsmith 147b8e56: fhir.tx.support's CodeSystem resources are not special)
    assert_eq!(
        catalog.special_code_system("urn:iso:std:iso:11073:10101"),
        None
    );
    assert_eq!(
        catalog.special_code_system("http://example.org/r4-support"),
        None
    );
    assert_eq!(
        catalog.special_code_system("http://example.org/listed"),
        Some("configuration")
    );
    assert_eq!(
        catalog.special_code_system("http://example.org/tests-pkg"),
        None
    );
    assert_eq!(
        catalog.special_code_system("http://terminology.hl7.org/CodeSystem/x"),
        None
    );
    assert_eq!(catalog.special_code_system(""), None);

    // Invalid special_code_systems config is rejected
    assert!(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_special_code_systems(&["".to_owned()])
            .is_err()
    );

    let validate_with = |cs: Value, param_name: &str| {
        run_err(
            &catalog,
            "CodeSystem",
            "validate-code",
            vec![
                json!({"name": "url", "valueUri": cs["url"]}),
                json!({"name": "code", "valueCode": cs["concept"][0]["code"]}),
                json!({"name": param_name, "resource": cs}),
            ],
        )
    };

    // 1. LOINC via tx-resource and via primary codeSystem
    let loinc_cs = json!({
        "resourceType": "CodeSystem",
        "url": LOINC,
        "version": "2.83",
        "status": "active",
        "content": "fragment",
        "concept": [{"code": "8480-6", "display": "Systolic blood pressure"}]
    });
    let (st, oo) = validate_with(loinc_cs.clone(), "tx-resource");
    assert_special_refused(st, &oo, "http://loinc.org|2.83", "admin@example.org");
    let (st, oo) = validate_with(loinc_cs, "codeSystem");
    assert_special_refused(st, &oo, "http://loinc.org|2.83", "admin@example.org");

    // 2. SNOMED CT (no version -> no |version in message)
    let sct_cs = json!({
        "resourceType": "CodeSystem",
        "url": SCT,
        "status": "active",
        "content": "fragment",
        "concept": [{"code": "86259008", "display": "Biopsy of liver"}]
    });
    let (st, oo) = validate_with(sct_cs, "tx-resource");
    assert_special_refused(st, &oo, SCT, "admin@example.org");

    // 3. UCUM
    let ucum_cs = json!({
        "resourceType": "CodeSystem",
        "url": UCUM,
        "version": "2.2",
        "status": "active",
        "content": "fragment",
        "concept": [{"code": "mg", "display": "milligram"}]
    });
    let (st, oo) = validate_with(ucum_cs, "tx-resource");
    assert_special_refused(
        st,
        &oo,
        "http://unitsofmeasure.org|2.2",
        "admin@example.org",
    );

    // 4. Configured special_code_systems (any version refused)
    let listed_cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/listed",
        "version": "2",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "a", "display": "A"}]
    });
    let (st, oo) = validate_with(listed_cs, "tx-resource");
    assert_special_refused(st, &oo, "http://example.org/listed|2", "admin@example.org");

    // 6. Default administrator fallback text when administrator_email is unset
    let default_admin_cat = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let (st, oo) = run_err(
        &default_admin_cat,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": UCUM}),
            json!({"name": "code", "valueCode": "mg"}),
            json!({"name": "tx-resource", "resource": {
                "resourceType": "CodeSystem",
                "url": UCUM,
                "status": "active",
                "content": "fragment",
                "concept": [{"code": "mg", "display": "milligram"}]
            }}),
        ],
    );
    assert_special_refused(st, &oo, UCUM, "the administrator of this server");

    // 7. Supplements targeting SNOMED CT / LOINC / UCUM are ALLOWED (they have their own URL)
    let sct_supp = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/snomed-fr-supplement",
        "version": "1",
        "status": "active",
        "content": "supplement",
        "supplements": SCT,
        "concept": [{"code": "86259008", "display": "Biopsie du foie"}]
    });
    let out = run_ok(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": SCT}),
            json!({"name": "code", "valueCode": "86259008"}),
            json!({"name": "tx-resource", "resource": sct_supp}),
        ],
    );
    assert!(
        out["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "result" && p["valueBoolean"] == true),
        "{out}"
    );

    // 8. Ordinary CodeSystems, fhir.tx.support's (FHIRsmith 147b8e56), fhir.tx.support.tests,
    // and THO CodeSystems are ALLOWED
    for url in [
        "urn:iso:std:iso:11073:10101",
        "http://example.org/r4-support",
        "http://example.org/ordinary",
        "http://example.org/tests-pkg",
        "http://terminology.hl7.org/CodeSystem/x",
    ] {
        let cs = json!({
            "resourceType": "CodeSystem",
            "url": url,
            "version": "1",
            "status": "active",
            "content": "complete",
            "concept": [{"code": "a", "display": "A"}]
        });
        let out = run_ok(
            &catalog,
            "CodeSystem",
            "validate-code",
            vec![
                json!({"name": "url", "valueUri": url}),
                json!({"name": "code", "valueCode": "a"}),
                json!({"name": "tx-resource", "resource": cs}),
            ],
        );
        assert!(
            out["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["name"] == "result" && p["valueBoolean"] == true),
            "{out}"
        );
    }
}
