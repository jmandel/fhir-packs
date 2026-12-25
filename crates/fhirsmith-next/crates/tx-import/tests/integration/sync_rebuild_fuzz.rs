//! Deterministic fuzz & regression tests for:
//! - `tx_import::sync` parsing, planning, URL/path hardening, receipt containment, and tar-slip defense
//! - `tx_import::upgrade` & `tx_import::rebuild` idempotency, status-edit renumbering, and error paths
//! - RxNorm `--atom-relationships` (`AUI:` internal properties + `value_prefix = "AUI:"` filters + empty schemes)

use fhirsmith_next::{Catalog, engine::execute};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use tx_import::compare::compare_editions;
use tx_import::importers::rxnorm;
use tx_import::sync::{
    BinaryKind, ConvertedEdition, FeedEntry, SyncConfig, SyncPlan, SyncSource, build_manifest_json,
    deduplicate_entries, is_valid_id_space, normalize_feed_url, parse_atom_page,
    parse_fhirsmith_config_str, parse_library_source, parse_library_yml_str,
    parse_terminology_capabilities, run_sync, terminology_capabilities_url, validate_remote_url,
    validate_safe_segment,
};
use tx_import::upgrade::{rebuild, upgrade};
use tx_import::verify::verify;
use tx_import::writer::{PropertySpec, Writer};
use url::Url;

fn p_code(name: &str, v: &str) -> Value {
    json!({"name": name, "valueCode": v})
}
fn p_uri(name: &str, v: &str) -> Value {
    json!({"name": name, "valueUri": v})
}
fn p_res(name: &str, r: Value) -> Value {
    json!({"name": name, "resource": r})
}

fn call(cat: &Arc<Catalog>, kind: &str, op: &str, params: Vec<Value>) -> Value {
    let body = json!({"resourceType": "Parameters", "parameter": params});
    execute(&cat.view(vec![], &body), kind, op, &body)
        .unwrap_or_else(|e| panic!("{kind}/${op} failed ({}): {}", e.status, e.message))
}

fn expand_codes(out: &Value) -> Vec<String> {
    out["expansion"]["contains"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["code"].as_str().map(ToOwned::to_owned))
        .collect()
}

fn lookup_prop_codes(out: &Value) -> Vec<String> {
    out["parameter"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["name"] == "property")
        .filter_map(|p| {
            p["part"]
                .as_array()?
                .iter()
                .find(|x| x["name"] == "code")?
                .get("valueCode")?
                .as_str()
                .map(ToOwned::to_owned)
        })
        .collect()
}

/// Simple deterministic xorshift64 PRNG so fuzzing is 100% reproducible.
struct Rng(u64);
impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn range(&mut self, max: usize) -> usize {
        (self.next_u64() as usize) % max
    }
}

fn build_synthetic_rxnorm_src(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TABLE RXNCONSO (
            RXCUI TEXT, LAT TEXT, TS TEXT, LUI TEXT, STT TEXT, SUI TEXT, ISPREF TEXT,
            RXAUI TEXT, SAUI TEXT, SCUI TEXT, SDUI TEXT, SAB TEXT, TTY TEXT, CODE TEXT,
            STR TEXT, SRL TEXT, SUPPRESS TEXT, CVF TEXT
         );
         CREATE TABLE RXNREL (
            RXCUI1 TEXT, RXAUI1 TEXT, STYPE1 TEXT, REL TEXT,
            RXCUI2 TEXT, RXAUI2 TEXT, STYPE2 TEXT, RELA TEXT,
            RUI TEXT, SRUI TEXT, SAB TEXT, SL TEXT, RG TEXT, DIR TEXT, SUPPRESS TEXT, CVF TEXT
         );
         CREATE TABLE RXNSTY (RXCUI TEXT, TUI TEXT, STN TEXT, STY TEXT, ATUI TEXT, CVF TEXT);
         CREATE TABLE RXNATOMARCHIVE (
            RXAUI TEXT, AUI TEXT, STR TEXT, ARCHIVE_TIMESTAMP TEXT, CREATED_TIMESTAMP TEXT,
            UPDATED_TIMESTAMP TEXT, CODE TEXT, IS_BRAND TEXT, LAT TEXT, LAST_RELEASED TEXT,
            SAUI TEXT, VSAB TEXT, RXCUI TEXT, SAB TEXT, TTY TEXT, MERGED_TO_RXCUI TEXT
         );
         CREATE TABLE RXNSAB (RSAB TEXT, VSAB TEXT, SON TEXT);
         INSERT INTO RXNSAB VALUES ('RXNORM', 'RXNORM_20AA_260302F', 'RxNorm');

         -- Live active ingredient 161, brand 202433, clinical drug 198440, obsolete 900001
         INSERT INTO RXNCONSO VALUES
           ('161','ENG','P','L1','PF','S1','Y','A1001','','','','RXNORM','IN','161','acetaminophen','','N',''),
           ('161','ENG','S','L2','VO','S2','N','A1002','','','','GS','IN','161','APAP','','N',''),
           ('202433','ENG','P','L3','PF','S3','Y','A2001','','','','RXNORM','BN','202433','Tylenol','','N',''),
           ('198440','ENG','P','L4','PF','S4','Y','A3001','','','','RXNORM','SCD','198440','acetaminophen 500 MG Oral Tablet','','N',''),
           ('900001','ENG','P','L5','PF','S5','Y','A9001','','','','RXNORM','SCD','900001','Obsolete Drug 10 MG','','O','');

         -- Archived-only concept 900002
         INSERT INTO RXNATOMARCHIVE VALUES
           ('A9002','A9002','Archived Drug','','','','900002','','ENG','','','RXNORM_OLD','900002','RXNORM','SCD','');

         INSERT INTO RXNSTY VALUES
           ('161','T109','A1','Organic Chemical','AT1',''),
           ('198440','T200','A2','Clinical Drug','AT2','');

         -- Concept-level relationships (SAB='RXNORM', blank RXAUI1/RXAUI2):
         -- Note RXNREL convention: subject = RXCUI2, target = RXCUI1
         INSERT INTO RXNREL VALUES
           ('161','','CUI','RO','198440','','CUI','has_ingredient','R1','','RXNORM','','','','',''),
           ('198440','','CUI','RO','161','','CUI','ingredient_of','R2','','RXNORM','','','','',''),
           ('161','','CUI','RN','202433','','CUI','tradename_of','R3','','RXNORM','','','','',''),
           ('202433','','CUI','RB','161','','CUI','has_tradename','R4','','RXNORM','','','','',''),
           -- Relationship with NO atom-level rows at all (tests empty AUI:<name> scheme)
           ('198440','','CUI','AQ','202433','','CUI','brand_pair_only','R5','','RXNORM','','','','','');

         -- Atom-level relationships (non-empty RXAUI1/RXAUI2, any SAB):
         -- RXAUI1='A1002' -> RXAUI2='A3001' (owned by concept 198440) under RO / has_ingredient
         -- RXAUI1='A2001' -> RXAUI2='A1001' (owned by concept 161) under SY / ''
         INSERT INTO RXNREL VALUES
           ('161','A1002','AUI','RO','198440','A3001','AUI','has_ingredient','R10','','GS','','','','',''),
           ('202433','A2001','AUI','SY','161','A1001','AUI','','R11','','MTHSPL','','','','','');
        ",
    )
    .unwrap();
}

// ---------------------------------------------------------------------------
// 1. RxNorm --atom-relationships regression + rebuild idempotency
// ---------------------------------------------------------------------------
#[test]
fn rxnorm_atom_relationships_internal_and_aui_prefix_filters_and_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("rxnorm_03022026.db");
    let db_atoms = dir.path().join("rxnorm-atoms.db");
    let db_noatoms = dir.path().join("rxnorm-noatoms.db");
    let db_rebuilt = dir.path().join("rxnorm-atoms-rebuilt.db");
    build_synthetic_rxnorm_src(&src);

    rxnorm::convert(&src, &db_atoms, Some("03022026"), None, true).unwrap();
    verify(&db_atoms).unwrap();

    rxnorm::convert(&src, &db_noatoms, Some("03022026"), None, false).unwrap();
    verify(&db_noatoms).unwrap();

    // Verify ALL AUI:* properties in atoms DB are internal=1, lookup='never', expansion='never'
    {
        let con = Connection::open(&db_atoms).unwrap();
        let bad_aui: i64 = con
            .query_row(
                "SELECT count(*) FROM property WHERE code LIKE 'AUI:%' \
                 AND (internal != 1 OR lookup != 'never' OR expansion != 'never')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            bad_aui, 0,
            "every AUI:* property must be internal=1, lookup=never, expansion=never"
        );

        // Empty AUI:<name> scheme must exist for REL/RELA without atom-level rows
        let empty_scheme: String = con
            .query_row(
                "SELECT shape FROM property WHERE code = 'AUI:brand_pair_only'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(empty_scheme, "identifier");

        // Filter table must have both CUI: and AUI: value_prefix rows for relationship filters
        let aui_filters: i64 = con
            .query_row(
                "SELECT count(*) FROM filter WHERE value_prefix = 'AUI:'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let cui_filters: i64 = con
            .query_row(
                "SELECT count(*) FROM filter WHERE value_prefix = 'CUI:'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(aui_filters > 0 && aui_filters == cui_filters);
    }

    // Verify --no-atoms DB has NO AUI: filter rows
    {
        let con = Connection::open(&db_noatoms).unwrap();
        let aui_filters: i64 = con
            .query_row(
                "SELECT count(*) FROM filter WHERE value_prefix = 'AUI:'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(aui_filters, 0);
    }

    // Serve atoms DB and verify $lookup never leaks AUI:* and $expand supports AUI: + CUI: filters
    let cat = Arc::new(
        Catalog::load(vec![db_atoms.clone()], vec![])
            .unwrap()
            .with_fhirsmith_expansion_order(true),
    );
    let rx = "http://www.nlm.nih.gov/research/umls/rxnorm";

    for extra in [vec![], vec![p_code("property", "*")]] {
        let mut params = vec![p_uri("system", rx), p_code("code", "198440")];
        params.extend(extra);
        let out = call(&cat, "CodeSystem", "lookup", params);
        let props = lookup_prop_codes(&out);
        assert!(
            !props.iter().any(|c| c.starts_with("AUI:")),
            "AUI:* must never appear in $lookup properties: {props:?}"
        );
    }

    // Filter by CUI:161 and bare 161 on has_ingredient
    let vs_cui = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/cui",
        "status": "active",
        "compose": {"include": [{"system": rx, "filter": [
            {"property": "has_ingredient", "op": "=", "value": "CUI:161"}
        ]}]}
    });
    assert_eq!(
        expand_codes(&call(
            &cat,
            "ValueSet",
            "expand",
            vec![p_res("valueSet", vs_cui)]
        )),
        vec!["198440"]
    );

    // Filter by AUI:A1002 on has_ingredient AND on REL=RO
    for prop in ["has_ingredient", "RO"] {
        let vs_aui = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/vs/aui-{prop}"),
            "status": "active",
            "compose": {"include": [{"system": rx, "filter": [
                {"property": prop, "op": "=", "value": "AUI:A1002"}
            ]}]}
        });
        assert_eq!(
            expand_codes(&call(
                &cat,
                "ValueSet",
                "expand",
                vec![p_res("valueSet", vs_aui)]
            )),
            vec!["198440"],
            "{prop} = AUI:A1002 must select 198440"
        );
    }

    // Filter by AUI:A2001 on SY (no RELA)
    let vs_sy = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/aui-sy",
        "status": "active",
        "compose": {"include": [{"system": rx, "filter": [
            {"property": "SY", "op": "=", "value": "AUI:A2001"}
        ]}]}
    });
    assert_eq!(
        expand_codes(&call(
            &cat,
            "ValueSet",
            "expand",
            vec![p_res("valueSet", vs_sy)]
        )),
        vec!["161"]
    );

    // Filter with `in` combining CUI: and AUI: values
    let vs_mixed = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/mixed",
        "status": "active",
        "compose": {"include": [{"system": rx, "filter": [
            {"property": "RO", "op": "in", "value": "CUI:198440,AUI:A1002"}
        ]}]}
    });
    let mut mixed_codes = expand_codes(&call(
        &cat,
        "ValueSet",
        "expand",
        vec![p_res("valueSet", vs_mixed)],
    ));
    mixed_codes.sort();
    assert_eq!(mixed_codes, vec!["161", "198440"]);

    // Filter on empty AUI:<name> scheme succeeds and selects nothing
    let vs_empty_aui = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/empty-aui",
        "status": "active",
        "compose": {"include": [{"system": rx, "filter": [
            {"property": "brand_pair_only", "op": "=", "value": "AUI:A1002"}
        ]}]}
    });
    assert!(
        expand_codes(&call(
            &cat,
            "ValueSet",
            "expand",
            vec![p_res("valueSet", vs_empty_aui)]
        ))
        .is_empty()
    );

    // Rebuild idempotency on RxNorm atoms DB
    rebuild(&db_atoms, &db_rebuilt).unwrap();
    verify(&db_rebuilt).unwrap();
    let cmp = compare_editions(&db_atoms, &db_rebuilt).unwrap();
    assert!(cmp.content_equivalent, "{cmp:?}");
}

// ---------------------------------------------------------------------------
// 2. upgrade & rebuild: status edit renumbering + error paths
// ---------------------------------------------------------------------------
#[test]
fn upgrade_and_rebuild_status_edit_and_error_paths() {
    let dir = tempfile::tempdir().unwrap();

    // Missing src + missing dest must NOT report "writes a new file: give another destination"
    let missing_src = dir.path().join("does-not-exist.db");
    let missing_dst = dir.path().join("out.db");
    let err_up = upgrade(&missing_src, &missing_dst).unwrap_err();
    assert!(
        !err_up.contains("give another destination"),
        "unexpected same-path error for missing src: {err_up}"
    );
    let err_rb = rebuild(&missing_src, &missing_dst).unwrap_err();
    assert!(
        !err_rb.contains("give another destination"),
        "unexpected same-path error for missing src: {err_rb}"
    );
    assert!(!dir.path().join("out.db.rebuild.tmp").exists());

    // Build a synthetic fhir-reading file with conceptStatus where editing conceptStatus forces renumbering
    let src_rx = dir.path().join("rx_src.db");
    let db1 = dir.path().join("rx1.db");
    let db_edited = dir.path().join("rx1_edited.db");
    let db_rebuilt = dir.path().join("rx1_rebuilt.db");
    build_synthetic_rxnorm_src(&src_rx);
    rxnorm::convert(&src_rx, &db1, Some("03022026"), None, true).unwrap();

    // Same existing src and dest must be refused
    let same_err = rebuild(&db1, &db1).unwrap_err();
    assert!(same_err.contains("give another destination"), "{same_err}");

    // Non-SQLite file refused cleanly by rebuild before copying
    let garbage = dir.path().join("garbage.db");
    fs::write(&garbage, b"not a sqlite file").unwrap();
    assert!(rebuild(&garbage, &dir.path().join("garbage_out.db")).is_err());
    assert!(!dir.path().join("garbage_out.db.rebuild.tmp").exists());

    // Edit conceptStatus so `obsolete` is NO LONGER inactive (ignored via compatibility.statusReadingsIgnored)
    fs::copy(&db1, &db_edited).unwrap();
    {
        let con = Connection::open(&db_edited).unwrap();
        let compat: String = con
            .query_row(
                "SELECT value FROM meta WHERE key='compatibility'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let mut v: Value = serde_json::from_str(&compat).unwrap();
        v["statusReadingsIgnored"] = json!([
            {"property": "status", "values": {"obsolete": ["inactive"]}}
        ]);
        con.execute(
            "UPDATE meta SET value = ?1 WHERE key = 'compatibility'",
            [v.to_string()],
        )
        .unwrap();
    }
    let rb_res = rebuild(&db_edited, &db_rebuilt).unwrap();
    assert_eq!(rb_res["statusDisagreed"], json!(1), "{rb_res}");
    verify(&db_rebuilt).unwrap();

    // Now obsolete concept 900001 must be active=1 and included in activeOnly=true expansion
    let cat = Arc::new(Catalog::load(vec![db_rebuilt.clone()], vec![]).unwrap());
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/all",
        "status": "active",
        "compose": {"include": [{"system": "http://www.nlm.nih.gov/research/umls/rxnorm"}]}
    });
    let active_codes = expand_codes(&call(
        &cat,
        "ValueSet",
        "expand",
        vec![
            p_res("valueSet", vs),
            json!({"name": "activeOnly", "valueBoolean": true}),
        ],
    ));
    assert!(
        active_codes.contains(&"900001".to_string()),
        "rebuilt DB must treat 900001 as active: {active_codes:?}"
    );
    assert!(
        !active_codes.contains(&"900002".to_string()),
        "archived 900002 must stay inactive: {active_codes:?}"
    );

    // Finished fhir-reading file -> upgrade refuses cleanly, rebuild is idempotent
    let r4 = dir.path().join("r4.db");
    let r4_rb = dir.path().join("r4_rb.db");
    {
        let mut w = Writer::create(&r4).unwrap();
        w.db.execute(
            "INSERT INTO code_system (cs_id,uri,version,name,content,default_language,served,concept_count,active_count) \
             VALUES (1,'http://example.org/rt','1.0','RT','complete','en',1,2,1)",
            [],
        )
        .unwrap();
        let st = w.add_property(PropertySpec::new("STATUS", "literal").filterable(true));
        w.db.execute_batch(&format!(
            "INSERT INTO concept VALUES (1,1,'c1',1,'Alpha'),(2,1,'c2',0,'Beta');
             INSERT INTO item VALUES (3,1,0,NULL,1,'en',NULL,'Alpha',1,1,NULL),(4,2,0,NULL,1,'en',NULL,'Beta',1,1,NULL);
             INSERT INTO literal VALUES (1,{st},0,'ACTIVE',1,NULL),(2,{st},0,'RETIRED',1,NULL);"
        ))
        .unwrap();
        w.write_order("walk", &[1, 2], Some(2)).unwrap();
        w.finish("test", &[], &json!({})).unwrap();
    }
    assert!(upgrade(&r4, &dir.path().join("r4_up.db")).is_err());
    verify(&r4).unwrap();
    rebuild(&r4, &r4_rb).unwrap();
    verify(&r4_rb).unwrap();
    let cmp = compare_editions(&r4, &r4_rb).unwrap();
    assert!(cmp.content_equivalent, "{cmp:?}");
}

// ---------------------------------------------------------------------------
// 3. sync.rs security, URL, tar-slip, receipt containment, and parsing tests
// ---------------------------------------------------------------------------
#[test]
fn sync_hardening_urls_sources_and_config() {
    // BinaryKind recognizes sqlite-v2 and cpt-v2 (PR #489 parity)
    assert_eq!(
        BinaryKind::from_source_type("sqlite-v2"),
        Some(BinaryKind::TxTerminology)
    );
    assert_eq!(
        BinaryKind::from_source_type("cpt-v2"),
        Some(BinaryKind::TxTerminology)
    );
    let src = parse_library_source("sqlite-v2!:my-edition.db").unwrap();
    assert!(src.is_default);
    let cpt_src = parse_library_source("cpt-v2:cpt-2023.db").unwrap();
    assert_eq!(cpt_src.source_type, "cpt-v2");

    // terminology_capabilities_url strips query/fragment cleanly
    assert_eq!(
        terminology_capabilities_url("https://tx.fhir.org/r4/syndication?foo=1#frag")
            .unwrap()
            .as_str(),
        "https://tx.fhir.org/r4/metadata?mode=terminology"
    );
    assert_eq!(
        terminology_capabilities_url("https://tx.fhir.org/r4/?x=1")
            .unwrap()
            .as_str(),
        "https://tx.fhir.org/r4/metadata?mode=terminology"
    );
    assert!(terminology_capabilities_url("").is_err());

    // Empty librarySource rejected
    let cfg_path = Path::new("/tmp/config.json");
    let base_dir = Path::new("/tmp");
    assert!(
        parse_fhirsmith_config_str(
            r#"{"modules":{"tx":{"librarySource":"   "}}}"#,
            cfg_path,
            base_dir
        )
        .is_err()
    );

    // closure.enabled: false propagated through build_manifest_json
    let cfg = SyncConfig::new(
        SyncSource::LibraryYml(PathBuf::from("/tmp/lib.yml")),
        PathBuf::from("/tmp/out"),
    );
    let plan = SyncPlan {
        closure_enabled: Some(false),
        ..Default::default()
    };
    let manifest = build_manifest_json(&cfg, &plan, &[]).unwrap();
    assert_eq!(manifest["closure"]["enabled"], json!(false));

    // Path traversal & remote URL checks
    for bad in [
        "", ".", "..", ".hidden", "a..b", "a/b", "a\\b", "pkg name", "pkg;rm",
    ] {
        assert!(
            validate_safe_segment("test", bad).is_err(),
            "should reject {bad:?}"
        );
    }
    for bad_space in ["", "core", "x", "bad-space", "a_b", &"a".repeat(33)] {
        assert!(!is_valid_id_space(bad_space), "should reject {bad_space:?}");
    }
    assert!(validate_remote_url(&Url::parse("http://example.com/feed").unwrap(), false).is_err());
    assert!(validate_remote_url(&Url::parse("http://127.0.0.1:8080/feed").unwrap(), false).is_ok());
    assert!(validate_remote_url(&Url::parse("file:///etc/passwd").unwrap(), true).is_err());
}

#[tokio::test]
async fn sync_rejects_tar_slip_and_symlink_and_tampered_receipt() {
    let tmp = tempfile::tempdir().unwrap();
    let out_dir = tmp.path().join("out");
    let cache_dir = tmp.path().join("cache");
    fs::create_dir_all(&cache_dir).unwrap();
    fs::create_dir_all(out_dir.join("editions")).unwrap();
    fs::create_dir_all(out_dir.join("sources")).unwrap();

    // 1. Tampered receipt pointing outside out_dir must NOT be reused!
    let outside = tmp.path().join("outside.db");
    fs::write(&outside, b"outside-secret").unwrap();
    let src_bin = cache_dir.join("unii_test.db");
    fs::write(&src_bin, b"raw-unii-payload").unwrap();
    let src_sha = tx_import::sync::sha256_file(&src_bin).unwrap();
    let receipt = json!({
        "format": "tx-import-sync-receipt/1",
        "source_filename": "unii_test.db",
        "source_sha256": src_sha,
        "kind": "unii",
        "upstream_order": false,
        "editions": [{
            "path": "../outside.db",
            "sha256": "deadbeef",
            "system": "http://fdasis.nlm.nih.gov",
            "version": "1"
        }]
    });
    fs::write(
        out_dir.join("editions/unii_test.receipt.json"),
        receipt.to_string(),
    )
    .unwrap();

    let lib_yml = tmp.path().join("library.yml");
    fs::write(&lib_yml, "sources:\n  - unii:unii_test.db\n").unwrap();
    let mut cfg = SyncConfig::new(SyncSource::LibraryYml(lib_yml), out_dir.clone());
    cfg.cache_dir = Some(cache_dir.clone());
    cfg.skip_packages = true;

    let report = run_sync(&cfg, |_asset, editions_dir, _up| {
        let p = editions_dir.join("fresh.db");
        fs::write(&p, b"fresh-edition").unwrap();
        Ok(vec![ConvertedEdition {
            path: p,
            sha256: String::new(),
            system: "http://fdasis.nlm.nih.gov".into(),
            version: "1".into(),
            id: None,
            name: None,
            lookup_name: None,
        }])
    })
    .await
    .unwrap();
    // Tampered receipt was ignored and converter ran fresh!
    assert_eq!(report.converted_binaries, vec!["unii_test.db"]);
    assert!(report.cached_conversions.is_empty());

    // 2. Malicious package tarball containing a symlink must be rejected by sync unpack_tgz!
    let pkg_staging = tmp.path().join("evil_pkg");
    fs::create_dir_all(pkg_staging.join("package")).unwrap();
    fs::write(
        pkg_staging.join("package/package.json"),
        r#"{"name":"evil.pkg","version":"1.0.0"}"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc/passwd", pkg_staging.join("package/leak.json")).unwrap();
        let evil_tgz = cache_dir.join("evil.pkg-1.0.0.tgz");
        let st = Command::new("tar")
            .args(["-czf"])
            .arg(&evil_tgz)
            .args(["-C"])
            .arg(&pkg_staging)
            .arg("package")
            .status()
            .unwrap();
        assert!(st.success());

        let lib_pkg = tmp.path().join("library_pkg.yml");
        fs::write(&lib_pkg, "sources:\n  - npm:evil.pkg#1.0.0\n").unwrap();
        let mut pkg_cfg =
            SyncConfig::new(SyncSource::LibraryYml(lib_pkg), tmp.path().join("out_pkg"));
        pkg_cfg.cache_dir = Some(cache_dir.clone());
        let err = run_sync(&pkg_cfg, |_, _, _| Ok(vec![])).await.unwrap_err();
        assert!(
            err.contains("symlink") || err.contains("unsafe"),
            "expected symlink rejection, got: {err}"
        );
    }
}

// ---------------------------------------------------------------------------
// 4. Deterministic fuzzing of sync.rs parsers (no panics on adversarial inputs)
// ---------------------------------------------------------------------------
#[test]
fn sync_parsers_fuzz_no_panics() {
    let mut rng = Rng(0x2540_594E_C0DE_BEEFu64);
    let alphabet: &[&str] = &[
        "",
        " ",
        "\t",
        "\n",
        "\r\n",
        "#",
        ":",
        "!",
        "=",
        "|",
        "-",
        ".",
        "..",
        "/",
        "\\",
        "'",
        "\"",
        "''",
        "\\\"",
        "<feed>",
        "</feed>",
        "<entry>",
        "<link href=\"",
        "\"/>",
        "{",
        "}",
        "[",
        "]",
        "null",
        "true",
        "false",
        "123456789012345678901234567890",
        "http://",
        "https://tx.fhir.org/r4/syndication?a=1#b",
        "npm:",
        "url:",
        "loinc:",
        "sqlite-v2:",
        "ocl:",
        "base:",
        "sources:",
        "ignored:",
        "é",
        "💊",
        "\u{0000}",
    ];
    let page_url = Url::parse("https://tx.fhir.org/r4/syndication").unwrap();

    for _ in 0..250 {
        let len = 1 + rng.range(14);
        let mut s = String::new();
        for _ in 0..len {
            s.push_str(alphabet[rng.range(alphabet.len())]);
        }
        let _ = normalize_feed_url(&s);
        let _ = terminology_capabilities_url(&s);
        let _ = parse_atom_page(&s, &page_url);
        let _ = parse_library_source(&s);
        let _ = parse_library_yml_str(&s);
        let _ = parse_fhirsmith_config_str(&s, Path::new("/tmp/c.json"), Path::new("/tmp"));
        let _ = validate_safe_segment("fuzz", &s);
        let _ = is_valid_id_space(&s);
        if let Ok(v) = serde_json::from_str::<Value>(&s) {
            let _ = parse_terminology_capabilities(&v);
        }
    }

    // Also fuzz deduplicate_entries with malformed timestamps & missing fields
    let mut entries = Vec::new();
    for i in 0..40 {
        entries.push(FeedEntry {
            id: format!("id-{}", i % 5),
            title: match i % 4 {
                0 => "Pkg (hl7.terminology#7.5.0)".into(),
                1 => "hl7.terminology#7.5.0".into(),
                2 => "Broken (unclosed".into(),
                _ => "..".into(),
            },
            updated: if i % 3 == 0 {
                format!("2026-01-{:02}T00:00:00Z", 1 + (i % 28))
            } else {
                format!("not-a-date-{i}")
            },
            published: None,
            summary: None,
            rights: None,
            category_scheme: None,
            category_term: if i % 2 == 0 {
                "FHIR_Package".into()
            } else {
                "LOINC_DB".into()
            },
            category_label: None,
            href: format!("https://example.org/files/pkg-{}.tgz?x=1#y", i % 7),
            content_type: None,
            length: Some(u64::MAX),
            sha256: None,
            identifier: if i % 3 == 0 {
                Some("http://loinc.org".into())
            } else {
                None
            },
            version: Some("2.83".into()),
            fhir_version: None,
        });
    }
    let deduped = deduplicate_entries(entries);
    assert!(!deduped.is_empty());
}
