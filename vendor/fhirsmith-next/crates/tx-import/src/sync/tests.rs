use super::atom::parse_package_id_version_from_entry;
use super::io::ensure_strict_child;
use super::plan::add_feed_entries_to_plan;
use super::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;

const SAMPLE_CURRENT_FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom"
      xmlns:ncts="http://ns.electronichealth.net.au/ncts/syndication/asf/extensions/1.0.0"
      xmlns:fh="http://purl.org/syndication/history/1.0">
  <id>urn:uuid:11111111-2222-5333-8444-555555555555</id>
  <title>FHIRsmith Syndication Feed (FHIR 4.0)</title>
  <updated>2026-07-02T10:00:00.000Z</updated>
  <link rel="self" type="application/atom+xml" href="https://tx.fhir.org/r4/syndication"/>
  <link rel="current" type="application/atom+xml" href="https://tx.fhir.org/r4/syndication"/>
  <link rel="prev-archive" type="application/atom+xml" href="https://tx.fhir.org/r4/syndication/archive/1"/>
  <ncts:atomSyndicationFormatProfile>http://ns.electronichealth.net.au/ncts/syndication/asf/profile/1.0.0</ncts:atomSyndicationFormatProfile>
  <entry>
    <id>urn:uuid:aaaa0001-0000-0000-0000-000000000001</id>
    <title>LOINC 2.83 (Loinc_2.83f.db)</title>
    <updated>2026-07-02T10:00:00.000Z</updated>
    <published>2026-07-02T10:00:00.000Z</published>
    <category scheme="http://healthintersections.com.au/syndication/fhirsmith/1.0.0" term="LOINC_DB" label="LOINC_DB"/>
    <link rel="alternate" href="https://storage.googleapis.com/tx-fhir-org/Loinc_2.83f.db" type="application/octet-stream" length="123456" ncts:sha256Hash="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"/>
    <ncts:contentItemIdentifier>http://loinc.org</ncts:contentItemIdentifier>
    <ncts:contentItemVersion>http://loinc.org|2.83</ncts:contentItemVersion>
  </entry>
  <entry>
    <id>urn:uuid:aaaa0002-0000-0000-0000-000000000002</id>
    <title>HL7 Terminology (hl7.terminology#7.5.0)</title>
    <updated>2026-07-01T12:00:00.000Z</updated>
    <category scheme="http://ns.electronichealth.net.au/ncts/syndication/asf/scheme/1.0.0" term="FHIR_Package" label="FHIR Package"/>
    <link rel="alternate" href="https://npm.fhir.org/web/hl7.terminology-7.5.0.tgz" type="application/gzip" length="98765" ncts:sha256Hash="bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"/>
    <ncts:contentItemIdentifier>http://terminology.hl7.org</ncts:contentItemIdentifier>
    <ncts:contentItemVersion>http://terminology.hl7.org|7.5.0</ncts:contentItemVersion>
    <ncts:fhirVersion>4.0</ncts:fhirVersion>
  </entry>
</feed>
"#;

const SAMPLE_ARCHIVE_1_FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom"
      xmlns:ncts="http://ns.electronichealth.net.au/ncts/syndication/asf/extensions/1.0.0"
      xmlns:fh="http://purl.org/syndication/history/1.0">
  <id>urn:uuid:11111111-2222-5333-8444-555555555555</id>
  <title>FHIRsmith Syndication Feed (FHIR 4.0)</title>
  <updated>2026-06-01T08:00:00.000Z</updated>
  <link rel="self" type="application/atom+xml" href="https://tx.fhir.org/r4/syndication/archive/1"/>
  <link rel="current" type="application/atom+xml" href="https://tx.fhir.org/r4/syndication"/>
  <fh:archive/>
  <entry>
    <id>urn:uuid:bbbb0001-0000-0000-0000-000000000001</id>
    <title>LOINC 2.83 (Loinc_2.83.db)</title>
    <updated>2026-06-01T08:00:00.000Z</updated>
    <category scheme="http://healthintersections.com.au/syndication/fhirsmith/1.0.0" term="LOINC_DB" label="LOINC_DB"/>
    <link rel="alternate" href="https://storage.googleapis.com/tx-fhir-org/Loinc_2.83.db" type="application/octet-stream" length="120000" ncts:sha256Hash="1111111111111111111111111111111111111111111111111111111111111111"/>
    <ncts:contentItemIdentifier>http://loinc.org</ncts:contentItemIdentifier>
    <ncts:contentItemVersion>http://loinc.org|2.83</ncts:contentItemVersion>
  </entry>
  <entry>
    <id>urn:uuid:bbbb0002-0000-0000-0000-000000000002</id>
    <title>SNOMED CT International 20260701 (sct_intl_20260701-21.cache)</title>
    <updated>2026-05-15T00:00:00.000Z</updated>
    <category scheme="http://healthintersections.com.au/syndication/fhirsmith/1.0.0" term="SNOMED_CACHE" label="SNOMED_CACHE"/>
    <link rel="alternate" href="https://storage.googleapis.com/tx-fhir-org/sct_intl_20260701-21.cache" type="application/octet-stream" length="500000000" ncts:sha256Hash="cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"/>
    <ncts:contentItemIdentifier>http://snomed.info/sct/900000000000207008</ncts:contentItemIdentifier>
    <ncts:contentItemVersion>http://snomed.info/sct/900000000000207008/version/20260701</ncts:contentItemVersion>
  </entry>
  <entry>
    <id>urn:uuid:bbbb0003-0000-0000-0000-000000000003</id>
    <title>Custom CS</title>
    <updated>2026-05-10T00:00:00.000Z</updated>
    <category scheme="http://ns.electronichealth.net.au/ncts/syndication/asf/scheme/1.0.0" term="FHIR_CodeSystem" label="FHIR CodeSystem"/>
    <link rel="alternate" href="/r4/syndication/files/12345678-1234-1234-1234-1234567890ab.json" type="application/fhir+json" length="420" ncts:sha256Hash="dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"/>
    <ncts:contentItemIdentifier>http://example.org/CodeSystem/custom</ncts:contentItemIdentifier>
    <ncts:contentItemVersion>http://example.org/CodeSystem/custom|1.0.0</ncts:contentItemVersion>
    <ncts:fhirVersion>4.0</ncts:fhirVersion>
  </entry>
</feed>
"#;

const TX_FHIR_ORG_YML: &str = r#"base:
  url: https://storage.googleapis.com/tx-fhir-org

# Each source is type[!]:details[=prefix] - see tx/README.md.
sources:
  - internal:lang
  - internal:country
  - internal:currency
  - internal:areacode
  - internal:mimetypes
  - internal:usstates
  - internal:urls
  - internal:hgvs
  - ucum:tx/data/ucum-essence.xml
  - loinc:loinc-2.77-c.db
  - loinc!:Loinc_2.83f.db
  - rxnorm:rxnorm-11022026.db
  - ndc:ndc-20261117.db
  - unii:unii_20240622.db
  - snomed:sct_intl_20250201-21.cache
  - snomed!:sct_intl_20260701-21.cache
  - snomed:sct_nl_20260930-21.cache
  - snomed:sct_uk_20261021-21.cache
  - snomed:sct_us_20240301-21.cache
  - snomed:sct_us_20250901-21.cache
  - snomed:sct_us_20260901-21.cache
  - snomed:sct_loinc_20261021-21.cache
  - snomed:sct_test_20250909-21.cache
  - cpt:CodeSystem-cpt.db|cpt-2023-fragment-0.1.db
  - omop:omop_v20250227.db
  - npm:hl7.terminology=tho
  - npm:fhir.tx.support=tx
  - npm:fhir.tx.support.tests
  - npm:ihe.formatcode.fhir=ihe
  - npm:fhir.dicom=dicom
  - npm:hl7.fhir.us.core=us
  - npm:us.cdc.phinvads=cdc
  - npm:hl7.fhir.uv.sdc=sdc
  - npm:hl7.fhir.uv.ips=ips
  - internal:vsac=vsac
  - icd11:icd11-2026-01-c.db

ignored:
  - urn:iso:std:iso:3166#20210120
"#;

#[test]
fn test_normalize_feed_url() {
    assert_eq!(
        normalize_feed_url("https://tx.fhir.org/r4")
            .unwrap()
            .as_str(),
        "https://tx.fhir.org/r4/syndication"
    );
    assert_eq!(
        normalize_feed_url("https://tx.fhir.org/r4/")
            .unwrap()
            .as_str(),
        "https://tx.fhir.org/r4/syndication"
    );
    assert_eq!(
        normalize_feed_url("https://tx.fhir.org/r4/syndication")
            .unwrap()
            .as_str(),
        "https://tx.fhir.org/r4/syndication"
    );
    assert_eq!(
        normalize_feed_url("http://127.0.0.1:8080/r4/syndication/")
            .unwrap()
            .as_str(),
        "http://127.0.0.1:8080/r4/syndication"
    );
}

#[test]
fn test_parse_multipage_atom_feed_and_dedup() {
    let cur_url = Url::parse("https://tx.fhir.org/r4/syndication").unwrap();
    let arch_url = Url::parse("https://tx.fhir.org/r4/syndication/archive/1").unwrap();

    let cur = parse_atom_page(SAMPLE_CURRENT_FEED, &cur_url).unwrap();
    assert!(!cur.is_archive);
    assert_eq!(
        cur.prev_archive.as_deref(),
        Some("https://tx.fhir.org/r4/syndication/archive/1")
    );
    assert_eq!(cur.entries.len(), 2);

    let arch = parse_atom_page(SAMPLE_ARCHIVE_1_FEED, &arch_url).unwrap();
    assert!(arch.is_archive);
    assert!(arch.prev_archive.is_none());
    assert_eq!(arch.entries.len(), 3);
    // Relative href on archive entry resolves against feed origin
    assert_eq!(
        arch.entries[2].href,
        "https://tx.fhir.org/r4/syndication/files/12345678-1234-1234-1234-1234567890ab.json"
    );

    let mut combined = cur.entries;
    combined.extend(arch.entries);
    let deduped = deduplicate_entries(combined);

    // LOINC 2.83 appeared in both current (2026-07-02, Loinc_2.83f.db) and archive/1 (2026-06-01, Loinc_2.83.db).
    // Dedup must keep only the newer Loinc_2.83f.db entry.
    assert_eq!(deduped.len(), 4);
    let loinc = deduped
        .iter()
        .find(|e| e.category_term == "LOINC_DB")
        .unwrap();
    assert_eq!(loinc.filename(), Some("Loinc_2.83f.db"));
    assert_eq!(
        loinc.sha256.as_deref(),
        Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    );
    assert_eq!(loinc.length, Some(123456));

    let sct = deduped
        .iter()
        .find(|e| e.category_term == "SNOMED_CACHE")
        .unwrap();
    assert_eq!(sct.binary_kind(), Some(BinaryKind::Snomed));
    assert_eq!(
        sct.identifier.as_deref(),
        Some("http://snomed.info/sct/900000000000207008")
    );
    assert_eq!(
        sct.version.as_deref(),
        Some("http://snomed.info/sct/900000000000207008/version/20260701")
    );

    let pkg = deduped
        .iter()
        .find(|e| e.category_term == "FHIR_Package")
        .unwrap();
    assert_eq!(pkg.fhir_version.as_deref(), Some("4.0"));
    assert_eq!(
        parse_package_id_version_from_entry(pkg),
        Some(("hl7.terminology".to_string(), Some("7.5.0".to_string())))
    );
}

#[test]
fn test_parse_tx_fhir_org_yml() {
    let cfg = parse_library_yml_str(TX_FHIR_ORG_YML).unwrap();
    assert_eq!(
        cfg.base_url.as_deref(),
        Some("https://storage.googleapis.com/tx-fhir-org")
    );
    assert_eq!(cfg.sources.len(), 36);
    assert_eq!(cfg.ignored, vec!["urn:iso:std:iso:3166#20210120"]);

    // Check default markers `!`
    let loinc_default = cfg
        .sources
        .iter()
        .find(|s| s.details == "Loinc_2.83f.db")
        .unwrap();
    assert!(loinc_default.is_default);
    assert_eq!(
        loinc_default.kind,
        LibrarySourceKind::Binary {
            kind: BinaryKind::Loinc,
            candidates: vec!["Loinc_2.83f.db".to_string()],
        }
    );

    let sct_default = cfg
        .sources
        .iter()
        .find(|s| s.details == "sct_intl_20260701-21.cache")
        .unwrap();
    assert!(sct_default.is_default);

    // Check CPT `full|fragment` fallback syntax
    let cpt = cfg.sources.iter().find(|s| s.source_type == "cpt").unwrap();
    assert_eq!(
        cpt.kind,
        LibrarySourceKind::Binary {
            kind: BinaryKind::Cpt,
            candidates: vec![
                "CodeSystem-cpt.db".to_string(),
                "cpt-2023-fragment-0.1.db".to_string(),
            ],
        }
    );

    // Check `=prefix` id spaces
    let tho = cfg
        .sources
        .iter()
        .find(|s| matches!(&s.kind, LibrarySourceKind::Npm { package_id, .. } if package_id == "hl7.terminology"))
        .unwrap();
    assert_eq!(tho.prefix.as_deref(), Some("tho"));

    let vsac = cfg
        .sources
        .iter()
        .find(|s| matches!(&s.kind, LibrarySourceKind::Internal { name } if name == "vsac"))
        .unwrap();
    assert_eq!(vsac.prefix.as_deref(), Some("vsac"));

    // Check ucum
    let ucum = cfg
        .sources
        .iter()
        .find(|s| matches!(&s.kind, LibrarySourceKind::Ucum { .. }))
        .unwrap();
    assert_eq!(
        ucum.kind,
        LibrarySourceKind::Ucum {
            path: "tx/data/ucum-essence.xml".to_string()
        }
    );

    // Check pinned npm version with `#` and `=prefix`
    let pinned = parse_library_source("npm:hl7.terminology.r4#6.0.2=tho").unwrap();
    assert_eq!(pinned.prefix.as_deref(), Some("tho"));
    assert_eq!(
        pinned.kind,
        LibrarySourceKind::Npm {
            package_id: "hl7.terminology.r4".to_string(),
            version: Some("6.0.2".to_string()),
            cs_only: false,
        }
    );

    // Check file: and folder:
    let file_src = parse_library_source("file:tx/data/custom.json=local").unwrap();
    assert_eq!(file_src.prefix.as_deref(), Some("local"));
    assert_eq!(
        file_src.kind,
        LibrarySourceKind::File {
            path: "tx/data/custom.json".to_string()
        }
    );
    let folder_src = parse_library_source("folder:/var/tx/extra").unwrap();
    assert_eq!(
        folder_src.kind,
        LibrarySourceKind::Folder {
            path: "/var/tx/extra".to_string()
        }
    );
}

#[test]
fn test_parse_fhirsmith_config() {
    let dir = TempDir::new().unwrap();
    let cache = dir.path().join("terminology-cache");
    fs::create_dir_all(&cache).unwrap();
    let cfg_path = dir.path().join("config.json");
    let json_str = r#"{
          "server": { "port": 8080 },
          "modules": {
            "tx": {
              "enabled": true,
              "librarySource": "library.yml",
              "errorsForInvalidCodes": true,
              "closure": { "enabled": true },
              "endpoints": [
                { "path": "/tx/r4", "fhirVersion": "4.0", "context": null },
                { "path": "/tx/r5", "fhirVersion": "5.0", "context": null }
              ]
            }
          }
        }"#;
    fs::write(&cfg_path, json_str).unwrap();

    let parsed = parse_fhirsmith_config(&cfg_path).unwrap();
    assert_eq!(parsed.library_source, dir.path().join("library.yml"));
    assert_eq!(parsed.terminology_cache, Some(cache));
    assert_eq!(parsed.port, Some(8080));
    assert_eq!(parsed.closure_enabled, Some(true));
    assert_eq!(parsed.errors_for_invalid_codes, Some(true));
    assert_eq!(parsed.endpoints.len(), 2);
    assert_eq!(parsed.endpoints[0].fhir_version, "4.0");
    assert_eq!(parsed.endpoints[1].fhir_version, "5.0");
}

async fn start_mock_server<F>(build_routes: F) -> (String, tokio::task::JoinHandle<()>)
where
    F: FnOnce(&str) -> HashMap<String, (String, Vec<u8>)>,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let routes = Arc::new(build_routes(&base));
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let routes = Arc::clone(&routes);
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let Ok(n) = stream.read(&mut buf).await else {
                    return;
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                if let Some((ct, body)) = routes.get(path) {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(body).await;
                } else {
                    let head =
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(head.as_bytes()).await;
                }
            });
        }
    });
    (base, handle)
}

fn make_test_package_tgz(dir: &Path, pkg_id: &str, version: &str) -> Vec<u8> {
    let staging = dir.join(format!("stage-{pkg_id}-{version}"));
    let pkg_sub = staging.join("package");
    fs::create_dir_all(&pkg_sub).unwrap();
    fs::write(
        pkg_sub.join("package.json"),
        format!(r#"{{"name":"{pkg_id}","version":"{version}"}}"#),
    )
    .unwrap();
    fs::write(
        pkg_sub.join("CodeSystem-demo.json"),
        r#"{"resourceType":"CodeSystem","id":"demo","url":"http://example.org/cs","status":"active","content":"complete"}"#,
    )
    .unwrap();
    let tgz_path = dir.join(format!("{pkg_id}-{version}.tgz"));
    let status = Command::new("tar")
        .arg("-czf")
        .arg(&tgz_path)
        .arg("-C")
        .arg(&staging)
        .arg("package")
        .status()
        .unwrap();
    assert!(status.success());
    fs::read(&tgz_path).unwrap()
}

#[tokio::test]
async fn test_fetch_feed_cycle_protection() {
    let (base, server) = start_mock_server(|base| {
        let p1 = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="{ATOM_NS}" xmlns:ncts="{NCTS_NS}" xmlns:fh="{FH_NS}">
  <id>urn:uuid:cycle</id>
  <title>Cyclic Feed</title>
  <updated>2026-07-02T00:00:00Z</updated>
  <link rel="prev-archive" href="{base}/r4/syndication/archive/1"/>
  <entry>
    <id>urn:uuid:c1</id>
    <title>LOINC 2.83</title>
    <updated>2026-07-02T00:00:00Z</updated>
    <category scheme="{FHIRSMITH_SCHEME}" term="LOINC_DB"/>
    <link rel="alternate" href="{base}/files/Loinc_2.83f.db"/>
    <ncts:contentItemIdentifier>http://loinc.org</ncts:contentItemIdentifier>
    <ncts:contentItemVersion>http://loinc.org|2.83</ncts:contentItemVersion>
  </entry>
</feed>"#
        );
        // Points back to /r4/syndication creating a cycle
        let arch1 = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="{ATOM_NS}" xmlns:ncts="{NCTS_NS}" xmlns:fh="{FH_NS}">
  <id>urn:uuid:cycle</id>
  <title>Cyclic Archive</title>
  <updated>2026-06-01T00:00:00Z</updated>
  <fh:archive/>
  <link rel="prev-archive" href="{base}/r4/syndication"/>
</feed>"#
        );
        HashMap::from([
            (
                "/r4/syndication".to_string(),
                ("application/atom+xml".to_string(), p1.into_bytes()),
            ),
            (
                "/r4/syndication/archive/1".to_string(),
                ("application/atom+xml".to_string(), arch1.into_bytes()),
            ),
        ])
    })
    .await;

    let entries = fetch_feed(&format!("{base}/r4")).await.unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].filename(), Some("Loinc_2.83f.db"));
    server.abort();
}

#[tokio::test]
async fn test_sha256_mismatch_removes_tmp_and_fails() {
    let tmp = TempDir::new().unwrap();
    let (base, server) = start_mock_server(|base| {
        let feed = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="{ATOM_NS}" xmlns:ncts="{NCTS_NS}" xmlns:fh="{FH_NS}">
  <id>urn:uuid:badhash</id>
  <title>Bad Hash Feed</title>
  <updated>2026-07-02T00:00:00Z</updated>
  <entry>
    <id>urn:uuid:e1</id>
    <title>LOINC 2.83</title>
    <updated>2026-07-02T00:00:00Z</updated>
    <category scheme="{FHIRSMITH_SCHEME}" term="LOINC_DB"/>
    <link rel="alternate" href="{base}/files/Loinc_2.83f.db" length="5" ncts:sha256Hash="0000000000000000000000000000000000000000000000000000000000000000"/>
    <ncts:contentItemIdentifier>http://loinc.org</ncts:contentItemIdentifier>
    <ncts:contentItemVersion>http://loinc.org|2.83</ncts:contentItemVersion>
  </entry>
</feed>"#
        );
        let tc = json!({
            "resourceType": "TerminologyCapabilities",
            "codeSystem": [{
                "uri": "http://loinc.org",
                "version": [{ "code": "2.83", "isDefault": true }]
            }]
        });
        HashMap::from([
            (
                "/r4/syndication".to_string(),
                ("application/atom+xml".to_string(), feed.into_bytes()),
            ),
            (
                "/r4/metadata?mode=terminology".to_string(),
                (
                    "application/fhir+json".to_string(),
                    tc.to_string().into_bytes(),
                ),
            ),
            (
                "/files/Loinc_2.83f.db".to_string(),
                ("application/octet-stream".to_string(), b"hello".to_vec()),
            ),
        ])
    })
    .await;

    let out_dir = tmp.path().join("out");
    let cfg = SyncConfig::new(SyncSource::Feed(format!("{base}/r4")), out_dir.clone());
    let err = run_sync(&cfg, |_, _, _| Ok(vec![])).await.unwrap_err();
    assert!(err.contains("SHA-256 mismatch"), "unexpected error: {err}");
    assert!(!out_dir.join("sources/Loinc_2.83f.db").exists());
    assert!(!out_dir.join("sources/Loinc_2.83f.db.tmp").exists());
    server.abort();
}

#[tokio::test]
async fn test_library_yml_cache_reuse_cpt_fallback_and_filters() {
    let tmp = TempDir::new().unwrap();
    let cache_dir = tmp.path().join("cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let cached_loinc = cache_dir.join("Loinc_2.83f.db");
    fs::write(&cached_loinc, b"cached-loinc-data").unwrap();

    let (base, server) = start_mock_server(|_base| {
        // CodeSystem-cpt.db intentionally 404s; fragment succeeds
        HashMap::from([(
            "/cpt-2023-fragment-0.1.db".to_string(),
            (
                "application/octet-stream".to_string(),
                b"cpt-fragment-bytes".to_vec(),
            ),
        )])
    })
    .await;

    let yml_path = tmp.path().join("library.yml");
    fs::write(
        &yml_path,
        format!(
            "base:\n  url: {base}\nsources:\n  - loinc!:Loinc_2.83f.db\n  - cpt:CodeSystem-cpt.db|cpt-2023-fragment-0.1.db\n  - snomed:sct_intl_20260701-21.cache\n  - npm:hl7.terminology=tho\n"
        ),
    )
    .unwrap();

    let out_dir = tmp.path().join("out");
    let mut cfg = SyncConfig::new(SyncSource::LibraryYml(yml_path), out_dir.clone());
    cfg.cache_dir = Some(cache_dir.clone());
    cfg.skip_packages = true;
    cfg.only_systems = Some(vec!["loinc".to_string(), "cpt".to_string()]);

    let report = run_sync(&cfg, |asset, editions_dir, _| {
        let db_path = editions_dir.join(format!("{}.db", asset.kind.as_str()));
        fs::write(&db_path, b"converted").unwrap();
        let sha = sha256_file(&db_path)?;
        let (sys, ver) = match asset.kind {
            BinaryKind::Loinc => ("http://loinc.org", "2.83"),
            BinaryKind::Cpt => ("http://www.ama-assn.org/go/cpt", "2023"),
            _ => unreachable!(),
        };
        Ok(vec![ConvertedEdition {
            path: db_path,
            sha256: sha,
            system: sys.to_string(),
            version: ver.to_string(),
            id: None,
            name: None,
            lookup_name: None,
        }])
    })
    .await
    .unwrap();

    // LOINC reused from cache_dir (no download); CPT fell back to fragment download; SNOMED filtered out
    assert_eq!(report.plan.binaries.len(), 2);
    assert!(report.plan.packages.is_empty());
    assert_eq!(report.reused_files, vec![cached_loinc]);
    assert_eq!(
        report.downloaded_files,
        vec![out_dir.join("sources/cpt-2023-fragment-0.1.db")]
    );
    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(report.manifest_path.unwrap()).unwrap()).unwrap();
    assert_eq!(
        manifest["default_code_system_versions"]["http://loinc.org"],
        "2.83"
    );
    server.abort();
}

#[tokio::test]
async fn test_run_sync_end_to_end_idempotent_and_manifest() {
    let tmp = TempDir::new().unwrap();
    let loinc_bytes = b"fake-loinc-sqlite-binary-payload".to_vec();
    let loinc_sha = format!("{:x}", Sha256::digest(&loinc_bytes));
    let pkg_bytes = make_test_package_tgz(tmp.path(), "hl7.terminology", "7.5.0");
    let pkg_sha = format!("{:x}", Sha256::digest(&pkg_bytes));
    let r5_core_bytes = make_test_package_tgz(tmp.path(), "hl7.fhir.r5.core", "5.0.0");
    let r5_core_sha = format!("{:x}", Sha256::digest(&r5_core_bytes));

    let (base, server) = start_mock_server(|base| {
        let feed_cur = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="{ATOM_NS}" xmlns:ncts="{NCTS_NS}" xmlns:fh="{FH_NS}">
  <id>urn:uuid:11111111-1111-1111-1111-111111111111</id>
  <title>Mock R4 Feed</title>
  <updated>2026-07-02T00:00:00Z</updated>
  <link rel="prev-archive" type="application/atom+xml" href="{base}/r4/syndication/archive/1"/>
  <entry>
    <id>urn:uuid:e1</id>
    <title>LOINC 2.83 (Loinc_2.83f.db)</title>
    <updated>2026-07-02T00:00:00Z</updated>
    <category scheme="{FHIRSMITH_SCHEME}" term="LOINC_DB"/>
    <link rel="alternate" href="{base}/files/Loinc_2.83f.db" type="application/octet-stream" length="{}" ncts:sha256Hash="{loinc_sha}"/>
    <ncts:contentItemIdentifier>http://loinc.org</ncts:contentItemIdentifier>
    <ncts:contentItemVersion>http://loinc.org|2.83</ncts:contentItemVersion>
  </entry>
</feed>"#,
            loinc_bytes.len()
        );

        let feed_arch1 = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="{ATOM_NS}" xmlns:ncts="{NCTS_NS}" xmlns:fh="{FH_NS}">
  <id>urn:uuid:11111111-1111-1111-1111-111111111111</id>
  <title>Mock R4 Feed Archive 1</title>
  <updated>2026-06-01T00:00:00Z</updated>
  <fh:archive/>
  <entry>
    <id>urn:uuid:e2</id>
    <title>HL7 Terminology (hl7.terminology#7.5.0)</title>
    <updated>2026-06-01T00:00:00Z</updated>
    <category scheme="{NCTS_SCHEME}" term="FHIR_Package"/>
    <link rel="alternate" href="{base}/files/hl7.terminology-7.5.0.tgz" type="application/gzip" length="{}" ncts:sha256Hash="{pkg_sha}"/>
    <ncts:contentItemIdentifier>http://terminology.hl7.org</ncts:contentItemIdentifier>
    <ncts:contentItemVersion>http://terminology.hl7.org|7.5.0</ncts:contentItemVersion>
  </entry>
</feed>"#,
            pkg_bytes.len()
        );

        let r5_feed = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="{ATOM_NS}" xmlns:ncts="{NCTS_NS}" xmlns:fh="{FH_NS}">
  <id>urn:uuid:22222222-2222-2222-2222-222222222222</id>
  <title>Mock R5 Feed</title>
  <updated>2026-07-02T00:00:00Z</updated>
  <entry>
    <id>urn:uuid:e3</id>
    <title>FHIR R5 Core (hl7.fhir.r5.core#5.0.0)</title>
    <updated>2026-07-02T00:00:00Z</updated>
    <category scheme="{NCTS_SCHEME}" term="FHIR_Package"/>
    <link rel="alternate" href="{base}/files/hl7.fhir.r5.core-5.0.0.tgz" type="application/gzip" length="{}" ncts:sha256Hash="{r5_core_sha}"/>
    <ncts:contentItemIdentifier>http://hl7.org/fhir</ncts:contentItemIdentifier>
    <ncts:contentItemVersion>http://hl7.org/fhir|5.0.0</ncts:contentItemVersion>
    <ncts:fhirVersion>5.0</ncts:fhirVersion>
  </entry>
</feed>"#,
            r5_core_bytes.len()
        );

        let tc = json!({
            "resourceType": "TerminologyCapabilities",
            "codeSystem": [{
                "uri": "http://loinc.org",
                "version": [{ "code": "2.83", "isDefault": true }]
            }]
        });

        HashMap::from([
            (
                "/r4/syndication".to_string(),
                ("application/atom+xml".to_string(), feed_cur.into_bytes()),
            ),
            (
                "/r4/metadata?mode=terminology".to_string(),
                (
                    "application/fhir+json".to_string(),
                    tc.to_string().into_bytes(),
                ),
            ),
            (
                "/r4/syndication/archive/1".to_string(),
                ("application/atom+xml".to_string(), feed_arch1.into_bytes()),
            ),
            (
                "/r5/syndication".to_string(),
                ("application/atom+xml".to_string(), r5_feed.into_bytes()),
            ),
            (
                "/files/Loinc_2.83f.db".to_string(),
                ("application/octet-stream".to_string(), loinc_bytes),
            ),
            (
                "/files/hl7.terminology-7.5.0.tgz".to_string(),
                ("application/gzip".to_string(), pkg_bytes),
            ),
            (
                "/files/hl7.fhir.r5.core-5.0.0.tgz".to_string(),
                ("application/gzip".to_string(), r5_core_bytes),
            ),
        ])
    })
    .await;

    let out_dir = tmp.path().join("out");
    let mut cfg = SyncConfig::new(SyncSource::Feed(format!("{base}/r4")), out_dir.clone());
    cfg.r5_feed = Some(format!("{base}/r5"));
    cfg.upstream_order = true;

    // Dry run should not create out_dir
    let mut dry_cfg = cfg.clone();
    dry_cfg.dry_run = true;
    let dry_report = run_sync(&dry_cfg, |_, _, _| {
        panic!("converter must not run in dry_run")
    })
    .await
    .unwrap();
    assert!(dry_report.dry_run);
    assert_eq!(dry_report.plan.binaries.len(), 1);
    assert_eq!(dry_report.plan.packages.len(), 2);
    assert!(!out_dir.exists());

    // Real run #1: downloads & converts
    let convert_calls = Arc::new(AtomicUsize::new(0));
    let calls_ref = Arc::clone(&convert_calls);
    let converter = move |asset: &BinaryAsset, editions_dir: &Path, upstream_order: bool| {
        calls_ref.fetch_add(1, Ordering::SeqCst);
        assert!(asset.local_path.as_ref().unwrap().is_file());
        let db_path = editions_dir.join(format!(
            "loinc-2.83-{}.db",
            if upstream_order { "up" } else { "std" }
        ));
        fs::write(&db_path, b"sqlite-edition-bytes").unwrap();
        let sha = sha256_file(&db_path)?;
        Ok(vec![ConvertedEdition {
            path: db_path,
            sha256: sha,
            system: "http://loinc.org".to_string(),
            version: "2.83".to_string(),
            id: None,
            name: None,
            lookup_name: None,
        }])
    };

    let report1 = run_sync(&cfg, &converter).await.unwrap();
    assert_eq!(convert_calls.load(Ordering::SeqCst), 1);
    assert_eq!(report1.downloaded_files.len(), 3);
    assert_eq!(report1.converted_binaries, vec!["Loinc_2.83f.db"]);
    assert!(report1.cached_conversions.is_empty());
    assert_eq!(report1.unpacked_packages.len(), 2);
    assert!(out_dir.join("editions/Loinc_2.83f.receipt.json").is_file());
    assert!(
        out_dir
            .join("packages/hl7.terminology-7.5.0/package/package.json")
            .is_file()
    );
    assert!(
        out_dir
            .join("packages/hl7.fhir.r5.core-5.0.0/package/package.json")
            .is_file()
    );

    // Validate emitted manifest.json structure
    let manifest_text = fs::read_to_string(report1.manifest_path.as_ref().unwrap()).unwrap();
    let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
    assert_eq!(manifest["listen"], "127.0.0.1:19730");
    assert_eq!(manifest["fhirsmith_expansion_order"], true);
    assert_eq!(manifest["package_store_dir"], "package-store");
    assert_eq!(manifest["closure"]["enabled"], true);
    assert_eq!(manifest["editions"].as_array().unwrap().len(), 1);
    assert_eq!(manifest["editions"][0]["path"], "editions/loinc-2.83-up.db");
    // R4 resources has hl7.terminology with space="tho"
    assert_eq!(
        manifest["resources"][0]["source"],
        "packages/hl7.terminology-7.5.0"
    );
    assert_eq!(manifest["resources"][0]["space"], "tho");
    // R5 resources has both hl7.fhir.r5.core (unprefixed -> auto "core") and shared hl7.terminology ("tho")
    assert_eq!(manifest["r5_resources"].as_array().unwrap().len(), 2);

    // Real run #2: completely idempotent (0 downloads, 0 conversions)
    let report2 = run_sync(&cfg, &converter).await.unwrap();
    assert_eq!(convert_calls.load(Ordering::SeqCst), 1);
    assert!(report2.downloaded_files.is_empty());
    assert!(report2.converted_binaries.is_empty());
    assert_eq!(report2.cached_conversions, vec!["Loinc_2.83f.db"]);

    // Real run #3: flipping upstream_order invalidates receipt and re-converts.
    // Because `sources/Loinc_2.83f.db` was pre-existing (not downloaded in run #3),
    // `--delete-sources` MUST NOT delete it!
    cfg.upstream_order = false;
    cfg.delete_sources = true;
    let report3 = run_sync(&cfg, &converter).await.unwrap();
    assert_eq!(convert_calls.load(Ordering::SeqCst), 2);
    assert!(report3.downloaded_files.is_empty());
    assert_eq!(report3.converted_binaries, vec!["Loinc_2.83f.db"]);
    assert!(
        out_dir.join("sources/Loinc_2.83f.db").exists(),
        "pre-existing source file must not be removed by --delete-sources"
    );

    // Real run #4: manually remove source; receipt matches feed SHA-256 and skips download completely
    fs::remove_file(out_dir.join("sources/Loinc_2.83f.db")).unwrap();
    let report4 = run_sync(&cfg, &converter).await.unwrap();
    assert_eq!(convert_calls.load(Ordering::SeqCst), 2);
    assert!(report4.downloaded_files.is_empty());
    assert!(report4.converted_binaries.is_empty());
    assert_eq!(report4.cached_conversions, vec!["Loinc_2.83f.db"]);
    assert!(!out_dir.join("sources/Loinc_2.83f.db").exists());

    server.abort();
}

#[test]
fn terminology_capabilities_filters_archived_binaries_and_sets_defaults() {
    assert_eq!(
        terminology_capabilities_url("https://tx.fhir.org/r4/syndication")
            .unwrap()
            .as_str(),
        "https://tx.fhir.org/r4/metadata?mode=terminology"
    );
    assert_eq!(
        terminology_capabilities_url("https://tx.fhir.org/r4/")
            .unwrap()
            .as_str(),
        "https://tx.fhir.org/r4/metadata?mode=terminology"
    );

    let tc_json = json!({
        "resourceType": "TerminologyCapabilities",
        "codeSystem": [
            {
                "uri": "http://snomed.info/sct",
                "version": [
                    { "code": "http://snomed.info/sct/900000000000207008/version/20260701", "isDefault": true },
                    { "code": "http://snomed.info/xsct/31000003106/version/20250909" }
                ]
            },
            {
                "uri": "http://loinc.org",
                "version": [
                    { "code": "2.83", "isDefault": true },
                    { "code": "2.77" }
                ]
            },
            {
                "uri": "http://www.nlm.nih.gov/research/umls/rxnorm",
                "version": [
                    { "code": "RXNORM-2026-11-24", "isDefault": true }
                ]
            }
        ]
    });
    let tc = parse_terminology_capabilities(&tc_json);
    let mk = |kind: BinaryKind, filename: &str, id: &str, ver: &str| BinaryAsset {
        kind,
        filename: filename.to_string(),
        fallback_filename: None,
        url: None,
        fallback_url: None,
        expected_sha256: None,
        expected_length: None,
        is_default: false,
        named_only: false,
        identifier: Some(id.to_string()),
        version: Some(ver.to_string()),
        local_path: None,
        sha256: None,
    };

    let mut plan = SyncPlan {
        binaries: vec![
            mk(
                BinaryKind::Snomed,
                "sct_intl_20260701-21.cache",
                "http://snomed.info/sct/900000000000207008",
                "http://snomed.info/sct/900000000000207008/version/20260701",
            ),
            mk(
                BinaryKind::Snomed,
                "sct_intl_20240201.cache",
                "http://snomed.info/sct/900000000000207008",
                "http://snomed.info/sct/900000000000207008/version/20240201",
            ),
            mk(
                BinaryKind::Snomed,
                "sct_test_20250909-21.cache",
                "http://snomed.info/xsct/31000003106",
                "http://snomed.info/xsct/31000003106/version/20250909",
            ),
            mk(
                BinaryKind::RxNorm,
                "rxnorm-11022026.db",
                "http://www.nlm.nih.gov/research/umls/rxnorm",
                "http://www.nlm.nih.gov/research/umls/rxnorm|RXNORM-2026-11-24",
            ),
            mk(
                BinaryKind::RxNorm,
                "rxnorm_20261005-a.cache",
                "http://www.nlm.nih.gov/research/umls/rxnorm",
                "http://www.nlm.nih.gov/research/umls/rxnorm|??",
            ),
            mk(
                BinaryKind::Loinc,
                "Loinc_2.83f.db",
                "http://loinc.org",
                "http://loinc.org|2.83",
            ),
            mk(
                BinaryKind::Loinc,
                "loinc-2.77-c.db",
                "http://loinc.org",
                "http://loinc.org|2.77",
            ),
        ],
        ..SyncPlan::default()
    };

    apply_terminology_capabilities(&mut plan, &tc);
    let kept: Vec<(&str, bool)> = plan
        .binaries
        .iter()
        .map(|b| (b.filename.as_str(), b.is_default))
        .collect();
    assert_eq!(
        kept,
        vec![
            ("sct_intl_20260701-21.cache", true),
            ("sct_test_20250909-21.cache", false),
            ("rxnorm-11022026.db", true),
            ("Loinc_2.83f.db", true),
            ("loinc-2.77-c.db", false),
        ]
    );
}

#[test]
fn active_package_dedup_supersedes_older_versions_and_supports_tx_terminology_db() {
    assert_eq!(
        BinaryKind::from_category_term("TX_TERMINOLOGY_DB"),
        Some(BinaryKind::TxTerminology)
    );
    assert_eq!(
        BinaryKind::from_source_type("snomed-v2"),
        Some(BinaryKind::TxTerminology)
    );
    assert_eq!(
        BinaryKind::from_source_type("loinc-v2"),
        Some(BinaryKind::TxTerminology)
    );

    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom"
      xmlns:ncts="http://ns.electronichealth.net.au/ncts/syndication/asf/extensions/1.0.0">
  <id>urn:uuid:feed-pkg-dedup</id>
  <title>Feed</title>
  <updated>2026-11-29T09:14:39.387Z</updated>
  <entry>
    <id>urn:uuid:us-core-10</id>
    <title>US Core (hl7.fhir.us.core#10.0.0-ballot)</title>
    <updated>2026-11-29T09:14:39.387Z</updated>
    <category scheme="http://ns.electronichealth.net.au/ncts/syndication/asf/scheme/1.0.0" term="FHIR_Package"/>
    <link rel="alternate" href="https://npm.fhir.org/web/hl7.fhir.us.core-10.0.0-ballot.tgz" type="application/gzip"/>
    <ncts:contentItemIdentifier>http://hl7.org/fhir/us/core</ncts:contentItemIdentifier>
    <ncts:contentItemVersion>http://hl7.org/fhir/us/core|10.0.0-ballot</ncts:contentItemVersion>
    <ncts:fhirVersion>4.0</ncts:fhirVersion>
  </entry>
  <entry>
    <id>urn:uuid:us-core-9</id>
    <title>US Core (hl7.fhir.us.core#9.0.0)</title>
    <updated>2026-11-11T19:28:11.000Z</updated>
    <category scheme="http://ns.electronichealth.net.au/ncts/syndication/asf/scheme/1.0.0" term="FHIR_Package"/>
    <link rel="alternate" href="https://npm.fhir.org/web/hl7.fhir.us.core-9.0.0.tgz" type="application/gzip"/>
    <ncts:contentItemIdentifier>http://hl7.org/fhir/us/core</ncts:contentItemIdentifier>
    <ncts:contentItemVersion>http://hl7.org/fhir/us/core|9.0.0</ncts:contentItemVersion>
    <ncts:fhirVersion>4.0</ncts:fhirVersion>
  </entry>
  <entry>
    <id>urn:uuid:sct-v2</id>
    <title>SCT Intl (sct_intl_20260701.v2.db)</title>
    <updated>2026-12-01T10:00:00.000Z</updated>
    <category scheme="http://healthintersections.com.au/syndication/fhirsmith/1.0.0" term="TX_TERMINOLOGY_DB"/>
    <link rel="alternate" href="https://storage.googleapis.com/tx-fhir-org/sct_intl_20260701.v2.db" type="application/octet-stream"/>
    <ncts:contentItemIdentifier>http://snomed.info/sct/900000000000207008</ncts:contentItemIdentifier>
    <ncts:contentItemVersion>http://snomed.info/sct/900000000000207008/version/20260701</ncts:contentItemVersion>
  </entry>
</feed>"#;
    let base = Url::parse("https://tx.fhir.org/r4/syndication").unwrap();
    let entries = parse_atom_page(xml, &base).unwrap().entries;

    let mut active_plan = SyncPlan::default();
    add_feed_entries_to_plan(
        entries.clone(),
        &mut active_plan,
        &None,
        false,
        false,
        false,
    )
    .unwrap();
    assert_eq!(active_plan.packages.len(), 1);
    assert_eq!(
        active_plan.packages[0].version.as_deref(),
        Some("10.0.0-ballot")
    );
    assert_eq!(active_plan.binaries.len(), 1);
    assert_eq!(active_plan.binaries[0].kind, BinaryKind::TxTerminology);

    let mut archived_plan = SyncPlan::default();
    add_feed_entries_to_plan(entries, &mut archived_plan, &None, false, false, true).unwrap();
    assert_eq!(archived_plan.packages.len(), 2);

    let mut cfg = SyncConfig::new(
        SyncSource::Feed("https://tx.fhir.org/r4/syndication".to_string()),
        PathBuf::from("/tmp/out"),
    );
    cfg.public_base_url = Some("https://fhirsmith-next.exe.xyz/r4".to_string());
    let manifest = build_manifest_json(&cfg, &active_plan, &[]).unwrap();
    assert_eq!(
        manifest["public_base_url"],
        "https://fhirsmith-next.exe.xyz/r4"
    );
}

#[test]
fn validates_package_segments_path_containment_and_https() {
    for good in [
        "hl7.terminology",
        "hl7.fhir.r4.core",
        "10.0.0-ballot",
        "7.5.0_rc1",
    ] {
        validate_safe_segment("package id", good).unwrap();
    }
    for bad in [
        "", ".", "..", ".hidden", "../evil", "a/b", "a\\b", "foo..bar", "pkg id",
    ] {
        assert!(
            validate_safe_segment("package id", bad).is_err(),
            "must reject {bad:?}"
        );
    }

    let dir = TempDir::new().unwrap();
    assert!(ensure_strict_child(dir.path(), "hl7.terminology-7.5.0", true).is_ok());
    assert!(ensure_strict_child(dir.path(), "../escape", true).is_err());
    assert!(ensure_strict_child(dir.path(), ".dotfile", true).is_err());

    // HTTPS enforcement
    let https = Url::parse("https://tx.fhir.org/r4/syndication").unwrap();
    let plain = Url::parse("http://tx.fhir.org/r4/syndication").unwrap();
    let loopback_v4 = Url::parse("http://127.0.0.1:8080/r4/syndication").unwrap();
    let loopback_name = Url::parse("http://localhost:8080/r4/syndication").unwrap();
    let loopback_v6 = Url::parse("http://[::1]:8080/r4/syndication").unwrap();
    let ftp = Url::parse("ftp://tx.fhir.org/r4").unwrap();

    assert!(validate_remote_url(&https, false).is_ok());
    assert!(validate_remote_url(&loopback_v4, false).is_ok());
    assert!(validate_remote_url(&loopback_name, false).is_ok());
    assert!(validate_remote_url(&loopback_v6, false).is_ok());
    let err = validate_remote_url(&plain, false).unwrap_err();
    assert!(err.contains("--allow-http"), "{err}");
    assert!(validate_remote_url(&plain, true).is_ok());
    assert!(validate_remote_url(&ftp, true).is_err());

    // Feed entry with path traversal in package title is rejected
    let bad_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom"
      xmlns:ncts="http://ns.electronichealth.net.au/ncts/syndication/asf/extensions/1.0.0">
  <id>urn:uuid:bad-pkg</id>
  <title>Feed</title>
  <updated>2026-11-29T09:14:39.387Z</updated>
  <entry>
    <id>urn:uuid:evil</id>
    <title>Evil (../../etc#1.0.0)</title>
    <updated>2026-11-29T09:14:39.387Z</updated>
    <category scheme="http://ns.electronichealth.net.au/ncts/syndication/asf/scheme/1.0.0" term="FHIR_Package"/>
    <link rel="alternate" href="https://npm.fhir.org/web/evil-1.0.0.tgz" type="application/gzip"/>
  </entry>
</feed>"#;
    let entries = parse_atom_page(bad_xml, &https).unwrap().entries;
    let mut plan = SyncPlan::default();
    assert!(add_feed_entries_to_plan(entries, &mut plan, &None, false, false, true).is_err());
}

#[tokio::test]
async fn delete_sources_removes_only_newly_downloaded_files_and_missing_tc_requires_all_archived() {
    let tmp = TempDir::new().unwrap();
    let loinc_bytes = b"fresh-loinc-bytes".to_vec();
    let loinc_sha = format!("{:x}", Sha256::digest(&loinc_bytes));
    let pre_bytes = b"preexisting-rxnorm-bytes".to_vec();
    let pre_sha = format!("{:x}", Sha256::digest(&pre_bytes));
    let pkg_new_bytes = make_test_package_tgz(tmp.path(), "hl7.terminology", "7.5.0");
    let pkg_new_sha = format!("{:x}", Sha256::digest(&pkg_new_bytes));
    let pkg_pre_bytes = make_test_package_tgz(tmp.path(), "fhir.tx.support", "1.0.0");
    let pkg_pre_sha = format!("{:x}", Sha256::digest(&pkg_pre_bytes));

    let (base, server) = start_mock_server(|base| {
        // Note: NO /r4/metadata?mode=terminology route (returns 404)
        let feed = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="{ATOM_NS}" xmlns:ncts="{NCTS_NS}">
  <id>urn:uuid:del-test</id>
  <title>Delete Sources Feed</title>
  <updated>2026-07-02T00:00:00Z</updated>
  <entry>
    <id>urn:uuid:e1</id>
    <title>LOINC 2.83 (Loinc_2.83f.db)</title>
    <updated>2026-07-02T00:00:00Z</updated>
    <category scheme="{FHIRSMITH_SCHEME}" term="LOINC_DB"/>
    <link rel="alternate" href="{base}/files/Loinc_2.83f.db" length="{}" ncts:sha256Hash="{loinc_sha}"/>
    <ncts:contentItemIdentifier>http://loinc.org</ncts:contentItemIdentifier>
    <ncts:contentItemVersion>http://loinc.org|2.83</ncts:contentItemVersion>
  </entry>
  <entry>
    <id>urn:uuid:e2</id>
    <title>RxNorm (rxnorm-1.db)</title>
    <updated>2026-07-02T00:00:00Z</updated>
    <category scheme="{FHIRSMITH_SCHEME}" term="RXNORM_DB"/>
    <link rel="alternate" href="{base}/files/rxnorm-1.db" length="{}" ncts:sha256Hash="{pre_sha}"/>
    <ncts:contentItemIdentifier>http://www.nlm.nih.gov/research/umls/rxnorm</ncts:contentItemIdentifier>
    <ncts:contentItemVersion>http://www.nlm.nih.gov/research/umls/rxnorm|1</ncts:contentItemVersion>
  </entry>
  <entry>
    <id>urn:uuid:e3</id>
    <title>THO (hl7.terminology#7.5.0)</title>
    <updated>2026-07-02T00:00:00Z</updated>
    <category scheme="{NCTS_SCHEME}" term="FHIR_Package"/>
    <link rel="alternate" href="{base}/files/hl7.terminology-7.5.0.tgz" length="{}" ncts:sha256Hash="{pkg_new_sha}"/>
    <ncts:fhirVersion>4.0</ncts:fhirVersion>
  </entry>
  <entry>
    <id>urn:uuid:e4</id>
    <title>Support (fhir.tx.support#1.0.0)</title>
    <updated>2026-07-02T00:00:00Z</updated>
    <category scheme="{NCTS_SCHEME}" term="FHIR_Package"/>
    <link rel="alternate" href="{base}/files/fhir.tx.support-1.0.0.tgz" length="{}" ncts:sha256Hash="{pkg_pre_sha}"/>
    <ncts:fhirVersion>4.0</ncts:fhirVersion>
  </entry>
</feed>"#,
            loinc_bytes.len(),
            pre_bytes.len(),
            pkg_new_bytes.len(),
            pkg_pre_bytes.len()
        );
        HashMap::from([
            (
                "/r4/syndication".to_string(),
                ("application/atom+xml".to_string(), feed.into_bytes()),
            ),
            (
                "/files/Loinc_2.83f.db".to_string(),
                ("application/octet-stream".to_string(), loinc_bytes),
            ),
            (
                "/files/rxnorm-1.db".to_string(),
                ("application/octet-stream".to_string(), pre_bytes.clone()),
            ),
            (
                "/files/hl7.terminology-7.5.0.tgz".to_string(),
                ("application/gzip".to_string(), pkg_new_bytes),
            ),
            (
                "/files/fhir.tx.support-1.0.0.tgz".to_string(),
                ("application/gzip".to_string(), pkg_pre_bytes.clone()),
            ),
        ])
    })
    .await;

    let out_dir = tmp.path().join("out");
    fs::create_dir_all(out_dir.join("sources")).unwrap();
    fs::create_dir_all(out_dir.join("packages")).unwrap();
    // Pre-populate one binary and one package tarball before sync
    let pre_bin_path = out_dir.join("sources/rxnorm-1.db");
    fs::write(&pre_bin_path, &pre_bytes).unwrap();
    let pre_tgz_path = out_dir.join("packages/fhir.tx.support-1.0.0.tgz");
    fs::write(&pre_tgz_path, &pkg_pre_bytes).unwrap();

    let converter = |asset: &BinaryAsset, editions_dir: &Path, _: bool| {
        let db_path = editions_dir.join(format!("{}.db", asset.kind.as_str()));
        fs::write(&db_path, b"converted").unwrap();
        let sha = sha256_file(&db_path)?;
        Ok(vec![ConvertedEdition {
            path: db_path,
            sha256: sha,
            system: asset.kind.default_system_uri().to_string(),
            version: "1".to_string(),
            id: None,
            name: None,
            lookup_name: None,
        }])
    };

    // Without --all-archived, missing TerminologyCapabilities must fail clearly
    let mut cfg = SyncConfig::new(SyncSource::Feed(format!("{base}/r4")), out_dir.clone());
    cfg.delete_sources = true;
    let err = run_sync(&cfg, &converter).await.unwrap_err();
    assert!(err.contains("--all-archived"), "unexpected error: {err}");

    // With --all-archived, sync succeeds:
    // - newly downloaded Loinc_2.83f.db and hl7.terminology-7.5.0.tgz ARE deleted
    // - pre-existing rxnorm-1.db and fhir.tx.support-1.0.0.tgz are PRESERVED
    cfg.all_archived = true;
    let report = run_sync(&cfg, &converter).await.unwrap();
    assert_eq!(report.downloaded_files.len(), 2);
    assert!(!out_dir.join("sources/Loinc_2.83f.db").exists());
    assert!(!out_dir.join("packages/hl7.terminology-7.5.0.tgz").exists());
    assert!(
        pre_bin_path.exists(),
        "pre-existing binary must be preserved"
    );
    assert!(
        pre_tgz_path.exists(),
        "pre-existing package tgz must be preserved"
    );
    assert!(
        out_dir
            .join("packages/hl7.terminology-7.5.0/package/package.json")
            .is_file()
    );
    assert!(
        out_dir
            .join("packages/fhir.tx.support-1.0.0/package/package.json")
            .is_file()
    );

    server.abort();
}

#[test]
fn library_source_named_only_suffix_and_validation() {
    let parsed = parse_library_source("omop-v2?:omop-cut.db").unwrap();
    assert!(parsed.named_only);
    assert!(!parsed.is_default);
    assert_eq!(parsed.source_type, "omop-v2");
    assert_eq!(parsed.details, "omop-cut.db");

    let err_both = parse_library_source("omop-v2!?:omop-cut.db").unwrap_err();
    assert!(
        err_both.contains("either the default (!) or used only when named (?), not both"),
        "unexpected error: {err_both}"
    );
    let err_both2 = parse_library_source("omop-v2?!:omop-cut.db").unwrap_err();
    assert!(
        err_both2.contains("either the default (!) or used only when named (?), not both"),
        "unexpected error: {err_both2}"
    );
    let err_internal = parse_library_source("internal?:lang").unwrap_err();
    assert!(
        err_internal.contains("doesn't apply to the internal code systems"),
        "unexpected error: {err_internal}"
    );

    // Manifest builder excludes named_only editions from default_code_system_versions and
    // sets named_only: true on their edition entry.
    let tmp = tempfile::tempdir().unwrap();
    let cfg = SyncConfig::new(
        SyncSource::LibraryYml(tmp.path().join("library.yml")),
        tmp.path().to_path_buf(),
    );
    let plan = SyncPlan::default();
    let full = ConvertedEdition {
        path: tmp.path().join("editions/omop-full.db"),
        sha256: "aaa".into(),
        system: "https://fhir-terminology.ohdsi.org".into(),
        version: "20260829".into(),
        id: None,
        name: None,
        lookup_name: None,
    };
    let cut = ConvertedEdition {
        path: tmp.path().join("editions/omop-cut.db"),
        sha256: "bbb".into(),
        system: "https://fhir-terminology.ohdsi.org".into(),
        version: "20260829-test".into(),
        id: None,
        name: None,
        lookup_name: None,
    };
    let manifest = build_manifest_json(&cfg, &plan, &[(cut.clone(), false, true)]).unwrap();
    assert!(manifest.get("default_code_system_versions").is_none());
    assert_eq!(manifest["editions"][0]["named_only"], true);

    let manifest2 = build_manifest_json(
        &cfg,
        &plan,
        &[(cut, false, true), (full, false, false)],
    )
    .unwrap();
    assert!(manifest2.get("default_code_system_versions").is_none());
    assert_eq!(manifest2["editions"][0]["named_only"], true);
    assert!(manifest2["editions"][1].get("named_only").is_none());
}
