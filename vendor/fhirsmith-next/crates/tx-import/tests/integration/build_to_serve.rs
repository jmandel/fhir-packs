//! End-to-end build-to-serve integration & adversarial edge-case test suite for `tx-import`.
//!
//! For each classic SQLite source format (**UNII, OMOP, NDC [with and without `NDCProperties`],
//! CPT, ICD-11 [MMS + Foundation], LOINC, RxNorm**), this suite:
//! 1. Synthesizes an adversarial classic source SQLite DB with tricky edge cases:
//!    - Unicode combining marks, diacritics, CJK, emoji, quotes, backslashes, XML chars (`<>&"'`)
//!    - `invalid_reason` `'D'`, `'U'`, `''`, `NULL`, retired/discouraged/deprecated/active mix
//!    - Missing/empty displays, duplicate designations, multi-language designations
//!    - 10-digit & 11-digit NDC formatting, shared 11-digit preference, multi-package products
//!    - CPT modifiers, invalid modifier expressions, `metadata` (`notSelectable`), `modified=` filter
//!    - Hierarchical diamonds, multi-parent DAGs, self-edges / cycles, Foundation `--upstream-order`
//!    - OMOP multi-relationship covering-index ordering (`Forward`/`Reverse`)
//! 2. Runs `tx_import::importers::<sys>::convert`
//! 3. Verifies the output with `tx_import::verify::verify`
//! 4. Loads the built edition directly into `fhirsmith_next::Catalog` and exercises `$lookup`,
//!    `$validate-code`, `$expand`, `$subsumes`, and `$translate`.

use fhirsmith_next::{Catalog, engine::execute};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use tx_import::importers::{cpt, icd11, loinc, ndc, omop, rxnorm, unii};
use tx_import::verify::verify;

fn p_str(name: &str, v: &str) -> Value {
    json!({"name": name, "valueString": v})
}
fn p_code(name: &str, v: &str) -> Value {
    json!({"name": name, "valueCode": v})
}
fn p_uri(name: &str, v: &str) -> Value {
    json!({"name": name, "valueUri": v})
}
fn p_bool(name: &str, v: bool) -> Value {
    json!({"name": name, "valueBoolean": v})
}
fn p_int(name: &str, v: i64) -> Value {
    json!({"name": name, "valueInteger": v})
}
fn p_res(name: &str, r: Value) -> Value {
    json!({"name": name, "resource": r})
}

fn call(cat: &Arc<Catalog>, kind: &str, op: &str, params: Vec<Value>) -> Value {
    let body = json!({"resourceType": "Parameters", "parameter": params});
    execute(&cat.view(vec![], &body), kind, op, &body)
        .unwrap_or_else(|e| panic!("{kind}/${op} failed ({}): {}", e.status, e.message))
}

fn call_err(cat: &Arc<Catalog>, kind: &str, op: &str, params: Vec<Value>) -> (u16, String) {
    let body = json!({"resourceType": "Parameters", "parameter": params});
    let err = execute(&cat.view(vec![], &body), kind, op, &body)
        .expect_err(&format!("{kind}/${op} unexpectedly succeeded"));
    (err.status, err.message)
}

fn param_val<'a>(out: &'a Value, name: &str) -> Option<&'a Value> {
    out["parameter"]
        .as_array()?
        .iter()
        .find(|p| p["name"] == name)
}

fn lookup_props(out: &Value) -> Vec<(String, Value)> {
    out["parameter"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["name"] == "property")
        .filter_map(|p| {
            let parts = p["part"].as_array()?;
            let code = parts
                .iter()
                .find(|x| x["name"] == "code")?
                .get("valueCode")?
                .as_str()?
                .to_owned();
            let val = parts.iter().find(|x| x["name"] == "value")?.clone();
            Some((code, val))
        })
        .collect()
}

fn expand_codes(out: &Value) -> Vec<String> {
    out["expansion"]["contains"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["code"].as_str().map(ToOwned::to_owned))
        .collect()
}

fn load_cat(db: &Path, upstream_order: bool) -> Arc<Catalog> {
    let cat = Catalog::load(vec![db.to_path_buf()], vec![]).unwrap();
    Arc::new(cat.with_fhirsmith_expansion_order(upstream_order))
}

// ---------------------------------------------------------------------------
// 1. UNII: Unicode, combining marks, XML chars, duplicates, empty display, #487
// ---------------------------------------------------------------------------
#[test]
fn unii_adversarial_build_verify_serve() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("unii_src.db");
    let dest = dir.path().join("unii.db");
    {
        let db = Connection::open(&src).unwrap();
        db.execute_batch(
            "CREATE TABLE UniiVersion(Version TEXT);
             CREATE TABLE Unii(UniiKey INTEGER PRIMARY KEY, Code TEXT, Display TEXT);
             CREATE TABLE UniiDesc(UniiDescKey INTEGER PRIMARY KEY, UniiKey INTEGER, Type TEXT, Display TEXT);
             INSERT INTO UniiVersion VALUES('2025-01-15');
             INSERT INTO Unii VALUES
               (1, 'U000000001', NULL),
               (2, 'U000000002', ''),
               (3, 'U000000003', '  XML <drug>&\"''\\  '),
               (4, 'U000000004', NULL);
             INSERT INTO UniiDesc VALUES
               (1, 1, 'cn', 'Café \u{0301} 日本語 💊'),
               (2, 1, 'sys', 'Café \u{0301} 日本語 💊'),
               (3, 1, 'sys', 'Naïve O''Brien \"acid\"'),
               (4, 1, 'sys', '   '),
               (5, 2, 'cn', 'ALPHA COMPOUND'),
               (6, 3, 'sys', 'XML <drug>&\"''\\'),
               (7, 3, 'sys', 'SECONDARY NAME');",
        )
        .unwrap();
    }

    let stats = unii::convert(&src, &dest, None).unwrap();
    assert_eq!(stats["concepts"], 4);
    verify(&dest).unwrap();

    let cat = load_cat(&dest, true);
    let sys = "http://fdasis.nlm.nih.gov";

    // Lookup preserves Unicode/CJK/emoji and deduplicates identical names
    let lk = call(
        &cat,
        "CodeSystem",
        "lookup",
        vec![p_uri("system", sys), p_code("code", "U000000001")],
    );
    assert_eq!(
        param_val(&lk, "display").unwrap()["valueString"],
        "Café \u{0301} 日本語 💊"
    );
    let desigs: Vec<&str> = lk["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "designation")
        .filter_map(|p| {
            p["part"]
                .as_array()?
                .iter()
                .find(|x| x["name"] == "value")?
                .get("valueString")?
                .as_str()
        })
        .collect();
    // PR #520: non-SNOMED sqlite-v2 editions prepend the display as a `preferredForLanguage`
    // designation before the stored UNII synonym items.
    assert_eq!(
        desigs,
        vec![
            "Café \u{0301} 日本語 💊",
            "Café \u{0301} 日本語 💊",
            "Naïve O'Brien \"acid\""
        ]
    );

    // XML-special & backslash chars survive round-trip
    let vc_xml = call(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![
            p_uri("url", sys),
            p_code("code", "U000000003"),
            p_str("display", "XML <drug>&\"'\\"),
        ],
    );
    assert_eq!(param_val(&vc_xml, "result").unwrap()["valueBoolean"], true);

    // Concept with no display/desc still validates by code
    let vc_empty = call(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![p_uri("url", sys), p_code("code", "U000000004")],
    );
    assert_eq!(
        param_val(&vc_empty, "result").unwrap()["valueBoolean"],
        true
    );

    // #487: whole-system UNII expansion & count=0 return all 4 codes
    let vs = json!({"resourceType": "ValueSet", "url": "urn:vs:unii", "status": "active",
        "compose": {"include": [{"system": sys}]}});
    let exp0 = call(
        &cat,
        "ValueSet",
        "expand",
        vec![p_res("valueSet", vs.clone()), p_int("count", 0)],
    );
    assert_eq!(exp0["expansion"]["total"], 4);
    let exp = call(
        &cat,
        "ValueSet",
        "expand",
        vec![p_res("valueSet", vs), p_int("count", 10)],
    );
    assert_eq!(
        expand_codes(&exp),
        vec!["U000000001", "U000000002", "U000000003", "U000000004"]
    );
}

// ---------------------------------------------------------------------------
// 2. OMOP: invalid_reason D/U/''/NULL, multilingual synonyms, multi-rel order, $translate
// ---------------------------------------------------------------------------
#[test]
fn omop_adversarial_build_verify_serve() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("omop_src.db");
    let dest = dir.path().join("omop.db");
    {
        let db = Connection::open(&src).unwrap();
        db.execute_batch(
            "CREATE TABLE Relationships (relationship_concept_id bigint PRIMARY KEY,
               relationship_id TEXT, relationship_name TEXT, is_hierarchical int,
               defines_ancestry int, reverse_relationship_id TEXT);
             CREATE TABLE Vocabularies (vocabulary_concept_id bigint PRIMARY KEY,
               vocabulary_id TEXT, vocabulary_name TEXT, vocabulary_reference TEXT,
               vocabulary_version TEXT);
             CREATE TABLE Domains (domain_concept_id bigint PRIMARY KEY, domain_id TEXT, domain_name TEXT);
             CREATE TABLE ConceptClasses (concept_class_concept_id bigint PRIMARY KEY,
               concept_class_id TEXT, concept_class_name TEXT);
             CREATE TABLE Concepts (concept_id bigint PRIMARY KEY, concept_name TEXT, domain_id bigint,
               vocabulary_id bigint, concept_class_id bigint, standard_concept TEXT,
               concept_code TEXT, valid_start_date TEXT, valid_end_date TEXT, invalid_reason TEXT);
             CREATE TABLE ConceptSynonyms (concept_id bigint, concept_synonym_name TEXT, language_concept_id bigint);
             CREATE TABLE ConceptRelationships (concept_id_1 bigint, concept_id_2 bigint,
               relationship_id bigint, valid_start_date TEXT, valid_end_date TEXT, invalid_reason TEXT);
             INSERT INTO Vocabularies VALUES
               (1, 'OMOP Extension', 'OMOP Extension', '', 'OMOP Extension 20250227'),
               (44819097, 'SNOMED', 'SNOMED', '', '2025');
             INSERT INTO Domains VALUES (21, 'Device', 'Device'), (22, 'Language', 'Language');
             INSERT INTO ConceptClasses VALUES (31, 'Physical Object', 'Physical Object');
             INSERT INTO Relationships VALUES
               (44818723, 'Subsumes', 'Subsumes', 1, 1, 'Is a'),
               (44818963, 'Concept poss_eq from', 'Poss eq', 0, 0, 'Concept poss_eq to'),
               (44818976, 'Mapped from', 'Mapped from', 0, 0, 'Maps to'),
               (44818977, 'Maps to', 'Maps to', 0, 0, 'Mapped from');
             INSERT INTO Concepts VALUES
               (4180186, 'English language', 22, 1, 31, 'S', 'en', '19700101', '20991231', NULL),
               (4182511, 'Spanish language', 22, 1, 31, 'S', 'es', '19700101', '20991231', NULL),
               (100, 'Active <probe> \"α\"', 21, 44819097, 31, 'S', 'SCT-100', '20200101', '20991231', NULL),
               (101, 'Empty-reason active', 21, 44819097, 31, 'S', 'SCT-101', '20200101', '20991231', ''),
               (102, 'Deleted probe', 21, 44819097, 31, 'S', 'SCT-102', '20200101', '20220101', 'D'),
               (103, 'Updated probe', 21, 44819097, 31, 'S', 'SCT-103', '20200101', '20230101', 'U'),
               (104, 'Non-standard', 21, 44819097, 31, '', 'SCT-104', '20200101', '20991231', NULL);
             INSERT INTO ConceptSynonyms VALUES
               (100, 'Sonda cardíaca 💊', 4182511),
               (100, 'Heart probe', 4180186);
             -- Insert higher relationship_id BEFORE lower relationship_id in rowid order
             -- to verify covering-index ordering (Subsumes 44818723 before Concept poss_eq from 44818963)
             INSERT INTO ConceptRelationships VALUES
               (100, 101, 44818963, '20200101', '20991231', NULL),
               (100, 101, 44818723, '20200101', '20991231', NULL),
               (100, 100, 44818977, '20200101', '20991231', NULL),
               (100, 100, 44818976, '20200101', '20991231', NULL);",
        )
        .unwrap();
    }

    let stats = omop::convert(&src, &dest, None).unwrap();
    assert_eq!(stats["concepts"], 7);
    verify(&dest).unwrap();

    let cat = load_cat(&dest, true);
    let sys = "https://fhir-terminology.ohdsi.org";

    // Active vs D/U inactive checks
    for (code, want_inactive) in [("100", false), ("101", false), ("102", true), ("103", true)] {
        let vc = call(
            &cat,
            "CodeSystem",
            "validate-code",
            vec![
                p_uri("url", sys),
                p_code("code", code),
                p_bool("activeOnly", true),
            ],
        );
        assert_eq!(
            param_val(&vc, "result").unwrap()["valueBoolean"],
            !want_inactive,
            "code={code}"
        );
    }

    // Regression test for Bug #3: multi-relationship order matches classic Forward covering index
    let lk = call(
        &cat,
        "CodeSystem",
        "lookup",
        vec![p_uri("system", sys), p_code("code", "100")],
    );
    let rels: Vec<(String, String)> = lookup_props(&lk)
        .into_iter()
        .filter(|(k, _)| {
            matches!(
                k.as_str(),
                "Subsumes" | "Concept poss_eq from" | "Mapped from" | "Maps to"
            )
        })
        .map(|(k, v)| (k, v["valueCoding"]["code"].as_str().unwrap().to_owned()))
        .collect();
    assert_eq!(
        rels,
        vec![
            ("Mapped from".into(), "100".into()),
            ("Maps to".into(), "100".into()),
            ("Subsumes".into(), "101".into()),
            ("Concept poss_eq from".into(), "101".into()),
        ]
    );

    // Whole-system expand is refused; domain=Device expand returns standard Device codes only
    let vs_whole = json!({"resourceType": "ValueSet", "url": "urn:vs:omop-all", "status": "active",
        "compose": {"include": [{"system": sys}]}});
    let (status, _) = call_err(
        &cat,
        "ValueSet",
        "expand",
        vec![p_res("valueSet", vs_whole), p_int("count", 10)],
    );
    assert!(status >= 400);

    let vs_dom = json!({"resourceType": "ValueSet", "url": "urn:vs:omop-dev", "status": "active",
        "compose": {"include": [{"system": sys, "filter": [{"property": "domain", "op": "=", "value": "Device"}]}]}});
    let exp_act = call(
        &cat,
        "ValueSet",
        "expand",
        vec![
            p_res("valueSet", vs_dom),
            p_bool("activeOnly", true),
            p_int("count", 10),
        ],
    );
    assert_eq!(expand_codes(&exp_act), vec!["100", "101"]);

    // Implicit ConceptMap $translate OMOP -> SNOMED
    let tr = call(
        &cat,
        "ConceptMap",
        "translate",
        vec![
            p_uri("system", sys),
            p_code("code", "100"),
            p_uri("targetsystem", "http://snomed.info/sct"),
        ],
    );
    assert_eq!(param_val(&tr, "result").unwrap()["valueBoolean"], true);
}

// ---------------------------------------------------------------------------
// 3. NDC: BOTH with AND without NDCProperties, 10- vs 11-digit, shared 11-digit
// ---------------------------------------------------------------------------
fn write_ndc_source(path: &Path, with_properties_table: bool) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TABLE NDCProducts (NDCKey INTEGER PRIMARY KEY, Code TEXT, LastSeen TEXT,
           Active INTEGER, Type INTEGER, TradeName TEXT, Suffix TEXT, DoseForm INTEGER,
           Route INTEGER, StartDate TEXT, EndDate TEXT, Category TEXT, Company INTEGER, Generics TEXT);
         CREATE TABLE NDCPackages (NDCKey INTEGER PRIMARY KEY, ProductKey INTEGER, Code TEXT,
           Code11 TEXT, LastSeen TEXT, Active INTEGER, Description TEXT);
         CREATE TABLE NDCProductTypes (NDCKey INTEGER PRIMARY KEY, Name TEXT);
         CREATE TABLE NDCOrganizations (NDCKey INTEGER PRIMARY KEY, Name TEXT);
         CREATE TABLE NDCDoseForms (NDCKey INTEGER PRIMARY KEY, Name TEXT);
         CREATE TABLE NDCRoutes (NDCKey INTEGER PRIMARY KEY, Name TEXT);
         CREATE TABLE NDCVersion (Version TEXT);
         INSERT INTO NDCVersion VALUES ('2025-03-01');
         INSERT INTO NDCProductTypes VALUES (1, 'HUMAN PRESCRIPTION DRUG');
         INSERT INTO NDCOrganizations VALUES (1, 'Acme <Labs> & \"Co\"');
         INSERT INTO NDCDoseForms VALUES (1, 'TABLET');
         INSERT INTO NDCRoutes VALUES (1, 'ORAL');
         INSERT INTO NDCProducts VALUES
           (10, '49799-001', '2025-03-01', 1, 1, 'CaféTab 💊', 'XR', 1, 1, '20200101', NULL, 'NDA', 1, 'caffeine'),
           (20, '49799-002', '2021-01-01', 0, 1, 'OldDrug', '', 1, 1, '20150101', '20210101', 'ANDA', 1, 'old');
         -- Shared 11-digit code '49799000101': package 102 is active & newer so it owns the 11-digit code
         INSERT INTO NDCPackages VALUES
           (101, 20, '49799-0001-1', '49799000101', '2021-01-01', 0, '10 TABLET in 1 BOX'),
           (102, 10, '49799-001-01', '49799000101', '2025-03-01', 1, '30 TABLET in 1 BOTTLE'),
           (103, 10, '49799-001-02', '49799000102', '2025-03-01', 1, '90 TABLET in 1 BOTTLE');",
    )
    .unwrap();
    if with_properties_table {
        db.execute_batch(
            "CREATE TABLE NDCProperties (NDCKey INTEGER, IsPackage INTEGER, Name TEXT, Value TEXT);
             INSERT INTO NDCProperties VALUES
               (10, 0, 'upc', '0002'),
               (10, 0, 'upc', '0001'),
               (102, 1, 'ndc_exclude_flag', 'N');",
        )
        .unwrap();
    }
}

#[test]
fn ndc_adversarial_with_and_without_properties_table() {
    let dir = tempfile::tempdir().unwrap();
    let sys = "http://hl7.org/fhir/sid/ndc";

    for with_props in [false, true] {
        let src = dir.path().join(format!("ndc_src_{with_props}.db"));
        let dest = dir.path().join(format!("ndc_{with_props}.db"));
        write_ndc_source(&src, with_props);

        let stats = ndc::convert(&src, &dest, None).unwrap();
        assert_eq!(stats["concepts"], 5);
        assert_eq!(stats["activeConcepts"], 3);
        verify(&dest).unwrap();

        let cat = load_cat(&dest, true);

        // 11-digit lookup resolves to active owning package (102) with synonym = 49799-001-01
        // and synonym comes BEFORE description
        let lk11 = call(
            &cat,
            "CodeSystem",
            "lookup",
            vec![p_uri("system", sys), p_code("code", "49799000101")],
        );
        let props11 = lookup_props(&lk11);
        let names11: Vec<&str> = props11.iter().map(|(k, _)| k.as_str()).collect();
        let ct_idx = names11.iter().position(|&k| k == "code-type").unwrap();
        let syn_idx = names11.iter().position(|&k| k == "synonym").unwrap();
        let desc_idx = names11.iter().position(|&k| k == "description").unwrap();
        assert!(
            ct_idx < syn_idx && syn_idx < desc_idx,
            "code-type < synonym < description: {names11:?}"
        );
        assert_eq!(props11[ct_idx].1["valueString"], "11-digit");
        assert_eq!(props11[syn_idx].1["valueString"], "49799-001-01");

        // Non-owning package (101) has NO synonym property
        let lk10_non = call(
            &cat,
            "CodeSystem",
            "lookup",
            vec![p_uri("system", sys), p_code("code", "49799-0001-1")],
        );
        assert!(
            !lookup_props(&lk10_non).iter().any(|(k, _)| k == "synonym"),
            "non-owning shared-11 package must not list synonym"
        );

        // Filters: kind=product, inactive=true
        let vs_prod = json!({"resourceType": "ValueSet", "url": "urn:vs:ndc-prod", "status": "active",
            "compose": {"include": [{"system": sys, "filter": [{"property": "kind", "op": "=", "value": "product"}]}]}});
        let exp_prod = call(
            &cat,
            "ValueSet",
            "expand",
            vec![p_res("valueSet", vs_prod), p_int("count", 10)],
        );
        assert_eq!(expand_codes(&exp_prod), vec!["49799-001", "49799-002"]);

        // Validate inactive product with activeOnly=true -> false
        let vc_inact = call(
            &cat,
            "CodeSystem",
            "validate-code",
            vec![
                p_uri("url", sys),
                p_code("code", "49799-002"),
                p_bool("activeOnly", true),
            ],
        );
        assert_eq!(
            param_val(&vc_inact, "result").unwrap()["valueBoolean"],
            false
        );
    }
}

// ---------------------------------------------------------------------------
// 4. CPT: modifiers, invalid combinations, metadata (notSelectable), modified=
// ---------------------------------------------------------------------------
#[test]
fn cpt_adversarial_build_verify_serve() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("cpt_src.db");
    let dest = dir.path().join("cpt.db");
    {
        let db = Connection::open(&src).unwrap();
        db.execute_batch(
            "CREATE TABLE Information(name TEXT PRIMARY KEY, value TEXT);
             CREATE TABLE Concepts(code TEXT PRIMARY KEY, modifier INTEGER);
             CREATE TABLE Designations(code TEXT, type TEXT, sequence INTEGER, value TEXT,
               PRIMARY KEY(code, type, sequence));
             CREATE TABLE Properties(code TEXT, name TEXT, sequence INTEGER, value TEXT,
               PRIMARY KEY(code, name, sequence));
             INSERT INTO Information VALUES('version', '2025');
             INSERT INTO Concepts VALUES ('99213', 0), ('META1', 0), ('25', 1), ('26', 1), ('59', 1);
             INSERT INTO Designations VALUES
               ('99213', 'display', 0, 'Office visit <est> & \"pt\"'),
               ('99213', 'clinician', 1, 'Established patient visit'),
               ('META1', 'display', 0, 'Metadata header'),
               ('25', 'display', 0, 'Significant E/M'),
               ('26', 'display', 0, 'Professional component'),
               ('59', 'display', 0, 'Distinct procedural service');
             INSERT INTO Properties VALUES
               ('99213', 'kind', 0, 'code'),
               ('99213', 'telemedicine', 1, 'true'),
               ('META1', 'kind', 0, 'metadata'),
               ('25', 'kind', 0, 'general'),
               ('26', 'kind', 0, 'general'),
               ('59', 'kind', 0, 'general');",
        )
        .unwrap();
    }

    let stats = cpt::convert(&src, &dest, None).unwrap();
    // META1 has kind='metadata' and is skipped by HL7 CPT v2 (import-cpt-v2-classic.module.js).
    assert_eq!(stats["concepts"], 4);
    verify(&dest).unwrap();

    let cat = load_cat(&dest, true);
    let sys = "http://www.ama-assn.org/go/cpt";

    // Valid modified expressions (including multi-code expressions per HL7 CPT v2)
    for expr in ["99213:25", "99213:25:26", "99213:99213"] {
        let vc = call(
            &cat,
            "CodeSystem",
            "validate-code",
            vec![p_uri("url", sys), p_code("code", expr)],
        );
        assert_eq!(
            param_val(&vc, "result").unwrap()["valueBoolean"],
            true,
            "expr={expr}"
        );
    }
    // Invalid modifier expressions (including mutually-exclusive 25 + 59)
    for bad in ["99213:ZZ", "99213::25", "99213:25:25", "99213:25:59"] {
        let vc = call(
            &cat,
            "CodeSystem",
            "validate-code",
            vec![p_uri("url", sys), p_code("code", bad)],
        );
        assert_eq!(
            param_val(&vc, "result").unwrap()["valueBoolean"],
            false,
            "bad={bad}"
        );
    }
    // META1 (kind='metadata') is excluded from HL7 CPT v2
    let vc_meta = call(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![p_uri("url", sys), p_code("code", "META1")],
    );
    assert_eq!(
        param_val(&vc_meta, "result").unwrap()["valueBoolean"],
        false
    );

    // modified=false filter accepts plain 99213 and rejects 99213:25 (#486)
    let vs_unmod = json!({"resourceType": "ValueSet", "url": "urn:vs:cpt-unmod", "status": "active",
        "compose": {"include": [{"system": sys, "filter": [{"property": "modified", "op": "=", "value": "false"}]}]}});
    let vc_plain = call(
        &cat,
        "ValueSet",
        "validate-code",
        vec![
            p_res("valueSet", vs_unmod.clone()),
            p_uri("system", sys),
            p_code("code", "99213"),
        ],
    );
    assert_eq!(
        param_val(&vc_plain, "result").unwrap()["valueBoolean"],
        true
    );
    let vc_mod = call(
        &cat,
        "ValueSet",
        "validate-code",
        vec![
            p_res("valueSet", vs_unmod),
            p_uri("system", sys),
            p_code("code", "99213:25"),
        ],
    );
    assert_eq!(param_val(&vc_mod, "result").unwrap()["valueBoolean"], false);
}

// ---------------------------------------------------------------------------
// 5. ICD-11 (MMS + Foundation): multi-parent diamond, cycle resistance,
//    multilingual titles, short-code aliases, Foundation --upstream-order & child order
// ---------------------------------------------------------------------------
#[test]
fn icd11_adversarial_build_verify_serve() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("icd11_src.db");
    let out_dir = dir.path().join("out");
    {
        let db = Connection::open(&src).unwrap();
        db.execute_batch(
            "CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT);
             CREATE TABLE system(id INTEGER PRIMARY KEY, code TEXT, url TEXT, version TEXT, title TEXT, is_tree INTEGER);
             CREATE TABLE system_title(system INTEGER, lang TEXT, title TEXT);
             CREATE TABLE concept(id INTEGER PRIMARY KEY, system INTEGER, entity_id TEXT, uri TEXT,
               code TEXT, class_kind TEXT, selectable INTEGER, residual TEXT, block_id TEXT,
               code_range TEXT, source_uri TEXT, browser_url TEXT, lft INTEGER);
             CREATE TABLE concept_parent(child INTEGER, parent INTEGER, seq INTEGER);
             CREATE TABLE designation(concept INTEGER, lang TEXT, kind TEXT, value TEXT, seq INTEGER);
             CREATE TABLE pc_scale(id INTEGER PRIMARY KEY, concept INTEGER, seq INTEGER, axis TEXT,
               axis_name TEXT, required INTEGER, allow_multiple TEXT, value_set_uri TEXT);
             CREATE TABLE pc_scale_entity(scale INTEGER, target INTEGER, target_uri TEXT, seq INTEGER);
             INSERT INTO meta VALUES ('release', '2026-01');
             INSERT INTO system VALUES
               (1, 'mms', 'http://id.who.int/icd/release/11/mms', '2026-01', 'ICD-11 MMS', 1),
               (3, 'foundation', 'http://id.who.int/icd/entity', '2026-01', 'ICD-11 Foundation', 0);
             INSERT INTO system_title VALUES
               (1, 'en', 'ICD-11 MMS'), (1, 'fr', 'CIM-11 MMS'),
               (3, 'en', 'ICD-11 Foundation');
             -- MMS tree (chapter -> stem)
             INSERT INTO concept VALUES
               (1, 1, '100', 'http://id.who.int/icd/release/11/2026-01/mms/100', '01', 'chapter', 0, NULL, NULL, NULL, 'http://id.who.int/icd/entity/100', NULL, 1),
               (2, 1, '200', 'http://id.who.int/icd/release/11/2026-01/mms/200', '1A00', 'category', 1, NULL, NULL, NULL, 'http://id.who.int/icd/entity/200', NULL, 2);
             INSERT INTO concept_parent VALUES (2, 1, 0);
             INSERT INTO designation VALUES
               (1, 'en', 'title', 'Infectious diseases', 0),
               (1, 'fr', 'title', 'Maladies infectieuses', 0),
               (2, 'en', 'title', 'Cholera <acute>', 0),
               (2, 'fr', 'title', 'Choléra', 0);
             -- Foundation DAG with diamond + out-of-DAG source IDs (301 < 302 < 303 < 304)
             -- Root 300 has children 301 (multi-parent via 302) and 302, both with cp.seq=0.
             -- Because 301 also has parent 302, DAG numbering puts 302 before 301,
             -- while source ID order puts 301 before 302!
             INSERT INTO concept VALUES
               (300, 3, '300', 'http://id.who.int/icd/entity/300', NULL, NULL, 0, NULL, NULL, NULL, NULL, NULL, NULL),
               (301, 3, '301', 'http://id.who.int/icd/entity/301', NULL, NULL, 0, NULL, NULL, NULL, NULL, NULL, NULL),
               (302, 3, '302', 'http://id.who.int/icd/entity/302', NULL, NULL, 0, NULL, NULL, NULL, NULL, NULL, NULL),
               (303, 3, '303', 'http://id.who.int/icd/entity/303', NULL, NULL, 0, NULL, NULL, NULL, NULL, NULL, NULL);
             INSERT INTO concept_parent VALUES
               (301, 300, 0),
               (302, 300, 0),
               (301, 302, 1),
               (303, 301, 0);
             INSERT INTO designation VALUES
               (300, 'en', 'title', 'Root Entity', 0),
               (301, 'en', 'title', 'Diamond Child (src 301)', 0),
               (302, 'en', 'title', 'Branch B (src 302)', 0),
               (303, 'en', 'title', 'Leaf (src 303)', 0);",
        )
        .unwrap();
    }

    let outs = icd11::convert_all(&src, &out_dir, &["mms", "foundation"], "-t1", true).unwrap();
    assert_eq!(outs.len(), 2);
    let mms_db = out_dir.join("icd11-mms-2026-01-t1.db");
    let fnd_db = out_dir.join("icd11-foundation-2026-01-t1.db");
    verify(&mms_db).unwrap();
    verify(&fnd_db).unwrap();

    // MMS: short-code alias, French displayLanguage, subsumes
    let cat_mms = load_cat(&mms_db, true);
    let mms_sys = "http://id.who.int/icd/release/11/mms";
    let lk_short = call(
        &cat_mms,
        "CodeSystem",
        "lookup",
        vec![
            p_uri("system", mms_sys),
            p_code("code", "1A00"),
            p_code("displayLanguage", "fr"),
        ],
    );
    assert_eq!(
        param_val(&lk_short, "display").unwrap()["valueString"],
        "Choléra"
    );
    let sub = call(
        &cat_mms,
        "CodeSystem",
        "subsumes",
        vec![
            p_uri("system", mms_sys),
            p_code("codeA", "100"),
            p_code("codeB", "200"),
        ],
    );
    assert_eq!(param_val(&sub, "outcome").unwrap()["valueCode"], "subsumes");

    // Foundation regression tests for Bugs #4 & #5:
    // 1. meta.order preserves expansion=["stored"] and searchTies=["stored"]
    // 2. $expand concept is-a lists concepts in source c.id order (300, 301, 302, 303)
    // 3. $lookup property=* lists child properties in (cp.seq, cp.child) order (301 before 302)
    let fnd_con = Connection::open(&fnd_db).unwrap();
    let order_meta: Value = serde_json::from_str(
        &fnd_con
            .query_row("SELECT value FROM meta WHERE key='order'", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
    )
    .unwrap();
    assert_eq!(order_meta["expansion"], json!(["stored"]));
    assert_eq!(order_meta["searchTies"], json!(["stored"]));

    let cat_fnd = load_cat(&fnd_db, true);
    let fnd_sys = "http://id.who.int/icd/entity";
    let vs_isa = json!({"resourceType": "ValueSet", "url": "urn:vs:fnd-isa", "status": "active",
        "compose": {"include": [{"system": fnd_sys, "filter": [{"property": "concept", "op": "is-a", "value": "http://id.who.int/icd/entity/300"}]}]}});
    let exp = call(
        &cat_fnd,
        "ValueSet",
        "expand",
        vec![
            p_res("valueSet", vs_isa),
            p_bool("excludeNested", true),
            p_int("count", 10),
        ],
    );
    assert_eq!(
        expand_codes(&exp),
        vec![
            "http://id.who.int/icd/entity/300",
            "http://id.who.int/icd/entity/301",
            "http://id.who.int/icd/entity/302",
            "http://id.who.int/icd/entity/303",
        ]
    );
    let lk_root = call(
        &cat_fnd,
        "CodeSystem",
        "lookup",
        vec![
            p_uri("system", fnd_sys),
            p_code("code", "http://id.who.int/icd/entity/300"),
            p_code("property", "*"),
        ],
    );
    let children: Vec<String> = lookup_props(&lk_root)
        .into_iter()
        .filter(|(k, _)| k == "child")
        .map(|(_, v)| v["valueCode"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        children,
        vec![
            "http://id.who.int/icd/entity/301",
            "http://id.who.int/icd/entity/302",
        ]
    );
}

// ---------------------------------------------------------------------------
// 6. LOINC: active/deprecated/discouraged, multi-language, hierarchy diamond
// ---------------------------------------------------------------------------
#[test]
fn loinc_adversarial_build_verify_serve() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("loinc_src.db");
    let dest = dir.path().join("loinc.db");
    {
        let db = Connection::open(&src).unwrap();
        db.execute_batch(
            "CREATE TABLE Codes(CodeKey INTEGER PRIMARY KEY, Code TEXT, Type INTEGER, RelationshipKey INTEGER, StatusKey INTEGER, Description TEXT);
             CREATE TABLE Relationships(RelationshipKey INTEGER PRIMARY KEY, RelationshipTypeKey INTEGER, SourceKey INTEGER, TargetKey INTEGER);
             CREATE TABLE RelationshipTypes(RelationshipTypeKey INTEGER PRIMARY KEY, Description TEXT);
             CREATE TABLE Properties(PropertyKey INTEGER PRIMARY KEY, CodeKey INTEGER, PropertyTypeKey INTEGER, PropertyValueKey INTEGER);
             CREATE TABLE PropertyTypes(PropertyTypeKey INTEGER PRIMARY KEY, Description TEXT);
             CREATE TABLE PropertyValues(PropertyValueKey INTEGER PRIMARY KEY, Value TEXT);
             CREATE TABLE Descriptions(DescriptionKey INTEGER PRIMARY KEY, CodeKey INTEGER, LanguageKey INTEGER, DescriptionTypeKey INTEGER, Value TEXT);
             CREATE TABLE DescriptionTypes(DescriptionTypeKey INTEGER PRIMARY KEY, Description TEXT);
             CREATE TABLE Languages(LanguageKey INTEGER PRIMARY KEY, Code TEXT);
             CREATE TABLE StatusCodes(StatusKey INTEGER PRIMARY KEY, Description TEXT);
             CREATE TABLE Closure(AncestorKey INTEGER, DescendentKey INTEGER);
             CREATE TABLE Config(ConfigKey INTEGER PRIMARY KEY, Value TEXT);
             INSERT INTO Config VALUES (2, '2.83');
             INSERT INTO Languages VALUES (1, 'en-US'), (2, 'de-DE');
             INSERT INTO StatusCodes VALUES (1, 'ACTIVE'), (2, 'DEPRECATED'), (3, 'DISCOURAGED');
             INSERT INTO DescriptionTypes VALUES (1, 'LONG_COMMON_NAME'), (2, 'SHORTNAME');
             INSERT INTO RelationshipTypes VALUES (1, 'parent'), (2, 'COMPONENT');
             INSERT INTO PropertyTypes VALUES (1, 'CLASSTYPE');
             INSERT INTO PropertyValues VALUES (1, '1');
             -- Types: 1=term, 2=part
             INSERT INTO Codes VALUES
               (1, '1000-1', 1, 0, 1, 'Glucose <serum> \"test\"'),
               (2, '1000-2', 1, 0, 2, 'Old retired lab'),
               (3, '1000-3', 1, 0, 3, 'Discouraged lab'),
               (10, 'LP100-1', 2, 0, 1, 'Root Part'),
               (11, 'LP100-2', 2, 0, 1, 'Child Part');
             INSERT INTO Descriptions VALUES
               (1, 1, 1, 1, 'Glucose <serum> \"test\"'),
               (2, 1, 2, 1, 'Glukose im Serum'),
               (3, 2, 1, 1, 'Old retired lab'),
               (4, 3, 1, 1, 'Discouraged lab'),
               (5, 10, 1, 1, 'Root Part'),
               (6, 11, 1, 1, 'Child Part');
             INSERT INTO Properties VALUES (1, 1, 1, 1);
             INSERT INTO Relationships VALUES
               (1, 1, 11, 10),
               (2, 2, 1, 11);
             INSERT INTO Closure VALUES (10, 11), (10, 1), (11, 1);",
        )
        .unwrap();
    }

    let stats = loinc::convert(&src, &dest, Some("2.83"), None, false).unwrap();
    assert_eq!(stats["concepts"], 5);
    verify(&dest).unwrap();

    let cat = load_cat(&dest, true);
    let sys = "http://loinc.org";

    let lk_de = call(
        &cat,
        "CodeSystem",
        "lookup",
        vec![
            p_uri("system", sys),
            p_code("code", "1000-1"),
            p_code("displayLanguage", "de"),
        ],
    );
    assert_eq!(
        param_val(&lk_de, "display").unwrap()["valueString"],
        "Glukose im Serum"
    );

    // DISCOURAGED code is inactive when activeOnly=true (whereas DEPRECATED is active per
    // cs-loinc.js compatibility.statusReadingsIgnored)
    let vc_disc = call(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![
            p_uri("url", sys),
            p_code("code", "1000-3"),
            p_bool("activeOnly", true),
        ],
    );
    assert_eq!(
        param_val(&vc_disc, "result").unwrap()["valueBoolean"],
        false
    );
    let vc_dep = call(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![
            p_uri("url", sys),
            p_code("code", "1000-2"),
            p_bool("activeOnly", true),
        ],
    );
    assert_eq!(param_val(&vc_dep, "result").unwrap()["valueBoolean"], true);

    // Subsumption across Part hierarchy
    let sub = call(
        &cat,
        "CodeSystem",
        "subsumes",
        vec![
            p_uri("system", sys),
            p_code("codeA", "LP100-1"),
            p_code("codeB", "LP100-2"),
        ],
    );
    assert_eq!(param_val(&sub, "outcome").unwrap()["valueCode"], "subsumes");
}

// ---------------------------------------------------------------------------
// 7. RxNorm: TTY ranking, retired/obsolete atoms, STY & RELA filters
// ---------------------------------------------------------------------------
#[test]
fn rxnorm_adversarial_build_verify_serve() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("rxnorm_src.db");
    let dest = dir.path().join("rxnorm.db");
    {
        let db = Connection::open(&src).unwrap();
        db.execute_batch(
            "CREATE TABLE RXNVer(version TEXT);
             CREATE TABLE RXNSAB(RSAB TEXT, SVER TEXT, SCIT TEXT);
             CREATE TABLE RXNCONSO(RXCUI TEXT, LAT TEXT, TS TEXT, LUI TEXT, STT TEXT, SUI TEXT,
               ISPREF TEXT, RXAUI TEXT, SAUI TEXT, SCUI TEXT, SDUI TEXT, SAB TEXT, TTY TEXT,
               CODE TEXT, STR TEXT, SRL TEXT, SUPPRESS TEXT, CVF TEXT);
             CREATE TABLE RXNREL(RXCUI1 TEXT, RXAUI1 TEXT, STYPE1 TEXT, REL TEXT, RXCUI2 TEXT,
               RXAUI2 TEXT, STYPE2 TEXT, RELA TEXT, RUI TEXT, SRUI TEXT, SAB TEXT, SL TEXT,
               DIR TEXT, RG TEXT, SUPPRESS TEXT, CVF TEXT);
             CREATE TABLE RXNSTY(RXCUI TEXT, TUI TEXT, STN TEXT, STY TEXT, ATUI TEXT, CVF TEXT);
             CREATE TABLE RXNATOMARCHIVE(RXAUI TEXT, AUI TEXT, STR TEXT, ARCHIVE_TIMESTAMP TEXT,
               CREATED_TIMESTAMP TEXT, UPDATED_TIMESTAMP TEXT, CODE TEXT, IS_BRAND TEXT, LAT TEXT,
               LAST_RELEASED TEXT, SAUI TEXT, VSAB TEXT, RXCUI TEXT, SAB TEXT, TTY TEXT, MERGED_TO_RXCUI TEXT);
             INSERT INTO RXNVer VALUES ('03022026');
             INSERT INTO RXNCONSO(RXCUI, RXAUI, SAB, TTY, STR, SUPPRESS) VALUES
               ('100', 'A1', 'RXNORM', 'IN', 'Aspirin <pure> 💊', 'N'),
               ('100', 'A2', 'RXNORM', 'SY', 'Acetylsalicylic acid', 'N'),
               ('200', 'A3', 'RXNORM', 'SCD', 'Aspirin 81 MG Oral Tablet', 'N'),
               ('300', 'A4', 'RXNORM', 'BN', 'RetiredBrand', 'O');
             INSERT INTO RXNSTY(RXCUI, TUI, STY) VALUES
               ('100', 'T109', 'Organic Chemical'),
               ('200', 'T200', 'Clinical Drug');
             INSERT INTO RXNREL(RXCUI1, RXAUI1, REL, RXCUI2, RXAUI2, RELA, SAB) VALUES
               ('100', NULL, 'RO', '200', NULL, 'has_ingredient', 'RXNORM'),
               ('200', NULL, 'RO', '100', NULL, 'ingredient_of', 'RXNORM'),
               ('200', 'A3', 'RO', '100', 'A1', 'has_ingredient', 'RXNORM');
             INSERT INTO RXNATOMARCHIVE(RXAUI, STR, RXCUI, SAB, TTY) VALUES
               ('A9', 'Archived Drug', '999', 'RXNORM', 'IN');",
        )
        .unwrap();
    }

    let stats = rxnorm::convert(&src, &dest, None, None, true).unwrap();
    assert!(stats["concepts"].as_u64().unwrap() >= 3);
    verify(&dest).unwrap();

    let cat = load_cat(&dest, true);
    let sys = "http://www.nlm.nih.gov/research/umls/rxnorm";

    let lk = call(
        &cat,
        "CodeSystem",
        "lookup",
        vec![p_uri("system", sys), p_code("code", "100")],
    );
    assert_eq!(
        param_val(&lk, "display").unwrap()["valueString"],
        "Aspirin <pure> 💊"
    );

    // Filter by TTY=IN
    let vs_tty = json!({"resourceType": "ValueSet", "url": "urn:vs:rx-in", "status": "active",
        "compose": {"include": [{"system": sys, "filter": [{"property": "TTY", "op": "=", "value": "IN"}]}]}});
    let exp = call(
        &cat,
        "ValueSet",
        "expand",
        vec![p_res("valueSet", vs_tty), p_int("count", 10)],
    );
    assert_eq!(expand_codes(&exp), vec!["100"]);

    // Filter by has_ingredient = CUI:100 -> 200
    let vs_rel = json!({"resourceType": "ValueSet", "url": "urn:vs:rx-rel", "status": "active",
        "compose": {"include": [{"system": sys, "filter": [{"property": "has_ingredient", "op": "=", "value": "CUI:100"}]}]}});
    let exp_rel = call(
        &cat,
        "ValueSet",
        "expand",
        vec![p_res("valueSet", vs_rel), p_int("count", 10)],
    );
    assert_eq!(expand_codes(&exp_rel), vec!["200"]);
}

// ---------------------------------------------------------------------------
// 8. Regression test for Bug #2: wholeSystemIncludeActiveOnly count=0 reports
//    concept_count (not walk/active_count) when activeOnly=false, and active_count
//    when activeOnly=true or count > 0.
// ---------------------------------------------------------------------------
#[test]
fn whole_system_include_active_only_count0_reports_total_concepts() {
    use tx_import::writer::{PropertySpec, Writer};

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("sct_like.db");
    {
        let mut w = Writer::create(&dest).unwrap();
        let sys = "http://example.org/sct-like";
        w.db.execute(
            "INSERT INTO code_system (cs_id,uri,version,name,content,default_language,served,concept_count,active_count,resource) \
             VALUES (1,?1,'1','SctLike','complete','en',1,3,2,?2)",
            rusqlite::params![
                sys,
                json!({"resourceType": "CodeSystem", "url": sys, "version": "1", "status": "active", "content": "complete"}).to_string()
            ],
        )
        .unwrap();
        let parent = w.add_property(
            PropertySpec::new("parent", "link")
                .subsumption(true)
                .by_target(true),
        );
        // Active concepts 1, 2 (in walk) and inactive concept 3 (not reached by walk)
        w.db.execute_batch(&format!(
            "INSERT INTO concept VALUES (1,1,'100',1,'Root'),(2,1,'200',1,'Child'),(3,1,'300',0,'Retired');
             INSERT INTO item(id,concept_id,kind,cs_id,language,text,active,preferred) VALUES
               (4,1,0,1,'en','Root',1,1),(5,2,0,1,'en','Child',1,1),(6,3,0,1,'en','Retired',1,1);
             INSERT INTO link VALUES (2,{parent},0,1,1,0);"
        ))
        .unwrap();
        w.write_order("walk", &[1, 2, 3], Some(2)).unwrap();
        w.finish("test", &[], &json!({})).unwrap();
        // Set compatibility.wholeSystemIncludeActiveOnly = true (like SNOMED CT)
        Connection::open(&dest)
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO meta VALUES ('compatibility', '{\"wholeSystemIncludeActiveOnly\":true}')",
                [],
            )
            .unwrap();
    }

    let cat = load_cat(&dest, true);
    let vs = json!({"resourceType": "ValueSet", "url": "urn:vs:sct-like-whole", "status": "active",
        "compose": {"include": [{"system": "http://example.org/sct-like"}]}});

    // count=0 without activeOnly -> total = 3 (all concepts, matching cs-snomed.js & sqlite-v2 provider.js)
    let exp0 = call(
        &cat,
        "ValueSet",
        "expand",
        vec![p_res("valueSet", vs.clone()), p_int("count", 0)],
    );
    assert_eq!(exp0["expansion"]["total"], 3);

    // count=0 with activeOnly=true -> total = 2 (active concepts only)
    let exp0_act = call(
        &cat,
        "ValueSet",
        "expand",
        vec![
            p_res("valueSet", vs.clone()),
            p_int("count", 0),
            p_bool("activeOnly", true),
        ],
    );
    assert_eq!(exp0_act["expansion"]["total"], 2);

    // count=10 without activeOnly -> walk lists active concepts only (total = 2)
    let exp10 = call(
        &cat,
        "ValueSet",
        "expand",
        vec![
            p_res("valueSet", vs),
            p_bool("excludeNested", true),
            p_int("count", 10),
        ],
    );
    assert_eq!(exp10["expansion"]["total"], 2);
    assert_eq!(expand_codes(&exp10), vec!["100", "200"]);
}
