//! A VSAC snapshot (`tools/vsac_snapshot.py`) named by `vsac_snapshot` in the manifest is
//! served as FHIRsmith serves the value sets of its VSAC provider (tx/vs/vs-vsac.js): ids in
//! the first value set id space, every version found by url and version, none listed by a
//! search without a criterion; a snapshot whose files do not match its record is refused.
use crate::common::server::TestServer;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

const A: &str = "http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.999.1";
const B: &str = "http://cts.nlm.nih.gov/fhir/ValueSet/2.16.840.1.999.2";

fn vs(url: &str, version: &str, codes: &[&str]) -> Value {
    let oid = url.rsplit('/').next().unwrap();
    json!({"resourceType":"ValueSet","id":format!("{oid}-{version}"),"url":url,"version":version,
        "name":"Test","status":"active","compose":{"include":[{"system":"urn:test:system",
        "concept":codes.iter().map(|c| json!({"code":c})).collect::<Vec<_>>()}]}})
}

/// A snapshot as the tool writes it: `package/` with one file per version, and
/// `snapshot.json` recording their count and digest; `latest` links to it.
fn snapshot(root: &Path, resources: &[Value]) -> std::path::PathBuf {
    let dir = root.join("snapshots/vsac-20261125T000000Z-0123456789abcdef");
    let package = dir.join("package");
    std::fs::create_dir_all(&package).unwrap();
    let mut files = Vec::new();
    for r in resources {
        let bytes = serde_json::to_vec(r).unwrap();
        let name = format!(
            "ValueSet-{:x}.json",
            Sha256::digest(format!("{}|{}", r["url"], r["version"]))
        );
        std::fs::write(package.join(&name), &bytes).unwrap();
        files.push((name, Sha256::digest(&bytes)));
    }
    std::fs::write(
        package.join("package.json"),
        json!({"name":"local.nlm.vsac","version":"0.0.0-vsac.test"}).to_string(),
    )
    .unwrap();
    files.sort();
    let mut digest = Sha256::new();
    for (name, file) in &files {
        digest.update(name.as_bytes());
        digest.update([0]);
        digest.update(file);
    }
    let receipt = json!({"format":"fhirsmith-next-vsac-snapshot/1","name":dir.file_name().unwrap().to_str(),
        "versions":files.len(),"canonicals":2,"package_sha256":format!("{:x}", digest.finalize()),
        "watermark":"2026-11-25T12:00:00.000-05:00"});
    std::fs::write(dir.join("snapshot.json"), receipt.to_string()).unwrap();
    std::os::unix::fs::symlink(
        "snapshots/vsac-20261125T000000Z-0123456789abcdef",
        root.join("latest"),
    )
    .unwrap();
    dir
}

fn manifest(root: &Path) -> std::path::PathBuf {
    let cs = json!({"resourceType":"CodeSystem","id":"system","url":"urn:test:system","version":"1",
        "status":"active","content":"complete","concept":[{"code":"a"},{"code":"b"},{"code":"c"}]});
    let other = json!({"resourceType":"ValueSet","id":"other","url":"urn:test:other","version":"1",
        "status":"active","compose":{"include":[{"system":"urn:test:system"}]}});
    // a file with a later version of a canonical the snapshot has
    let mut rank = vs(A, "20991231", &["c"]);
    rank["id"] = "rank".into();
    std::fs::write(root.join("cs.json"), cs.to_string()).unwrap();
    std::fs::write(root.join("other.json"), other.to_string()).unwrap();
    std::fs::write(root.join("rank.json"), rank.to_string()).unwrap();
    let path = root.join("manifest.json");
    std::fs::write(
        &path,
        json!({"listen":"127.0.0.1:0","session_db":":memory:",
            "resources":["cs.json","other.json","rank.json",{"vsac_snapshot":"latest"}]})
        .to_string(),
    )
    .unwrap();
    path
}

struct Server {
    inner: TestServer,
    log: String,
}
impl Server {
    /// The server, or what it wrote before it exited.
    fn start(manifest: &Path) -> Result<Self, String> {
        let inner = TestServer::builder(manifest)
            .inherit_package_store()
            .ready_needle("http://")
            .try_start()?;
        let log = inner.boot_log().to_owned();
        Ok(Self { inner, log })
    }
    fn get(&self, path: &str) -> (u16, Value) {
        let (status, _, bytes) =
            self.inner
                .send_headers_and_body("GET", &format!("/r4/{path}"), &[], None);
        (status, serde_json::from_slice(&bytes).unwrap())
    }
}

fn ids(bundle: &Value) -> Vec<&str> {
    bundle["entry"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|e| e["resource"]["id"].as_str().unwrap())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn snapshot_value_sets_are_served_as_the_js_vsac_provider_serves_them() {
    let dir = tempfile::tempdir().unwrap();
    snapshot(
        dir.path(),
        &[
            vs(A, "20240101", &["a"]),
            vs(A, "20250101", &["a", "b"]),
            vs(B, "20250601", &["c"]),
        ],
    );
    let server = Server::start(&manifest(dir.path())).unwrap();
    assert!(
        server.log.contains(
            "VSAC snapshot vsac-20261125T000000Z-0123456789abcdef: 2 value sets, 3 versions"
        ),
        "{}",
        server.log
    );
    let q = |url: &str| url.replace(':', "%3A").replace('/', "%2F");

    // Listed last, the snapshot still has the first value set id space, as the JS VSAC
    // provider registers before every file and package; the file's value set is the second.
    let (status, found) = server.get(&format!("ValueSet?url={}", q(A)));
    assert_eq!(status, 200);
    assert_eq!(
        ids(&found),
        [
            "1-2.16.840.1.999.1-20240101",
            "1-2.16.840.1.999.1-20250101",
            "4-rank"
        ]
    );
    let (_, other) = server.get("ValueSet?url=urn%3Atest%3Aother");
    assert_eq!(ids(&other), ["3-other"]);
    // and the code system keeps the number it has without the snapshot
    let (_, systems) = server.get("CodeSystem?url=urn%3Atest%3Asystem");
    assert_eq!(ids(&systems), ["1-system"]);
    let (status, read) = server.get("ValueSet/1-2.16.840.1.999.1-20240101");
    assert_eq!((status, read["version"].as_str()), (200, Some("20240101")));
    let (_, versioned) = server.get(&format!("ValueSet?url={}&version=20250101", q(A)));
    assert_eq!(ids(&versioned), ["1-2.16.840.1.999.1-20250101"]);

    // A search with no criterion lists no VSAC value set; neither does `_id` alone.
    let (_, all) = server.get("ValueSet");
    assert_eq!(ids(&all), ["3-other", "4-rank"]);
    let (_, count) = server.get("ValueSet?_summary=count");
    assert_eq!(count["total"], 2);
    let (_, by_id) = server.get("ValueSet?_id=1-2.16.840.1.999.1-20240101");
    assert_eq!(by_id["total"], 0);
    let (_, by_name) = server.get("ValueSet?name=Test");
    assert_eq!(by_name["total"], 4);

    // The url alone is the latest version; a version is that version or nothing.
    let codes = |expansion: &Value| -> Vec<String> {
        expansion["expansion"]["contains"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["code"].as_str().unwrap().to_owned())
            .collect()
    };
    let (_, latest) = server.get(&format!("ValueSet/$expand?url={}", q(A)));
    assert_eq!(
        (latest["version"].as_str(), codes(&latest)),
        (Some("20250101"), vec!["a".into(), "b".into()])
    );
    // The snapshot is asked before the other files, as JS asks its VSAC provider first:
    // the file's later version is had only by naming it.
    let (_, named) = server.get(&format!(
        "ValueSet/$expand?url={}&valueSetVersion=20991231",
        q(A)
    ));
    assert_eq!(codes(&named), ["c"]);
    let (_, older) = server.get(&format!(
        "ValueSet/$expand?url={}&valueSetVersion=20240101",
        q(A)
    ));
    assert_eq!(codes(&older), ["a"]);
    let (status, _) = server.get(&format!(
        "ValueSet/$expand?url={}&valueSetVersion=19000101",
        q(A)
    ));
    assert!(status >= 400);
    let (_, valid) = server.get(&format!(
        "ValueSet/$validate-code?url={}&system=urn%3Atest%3Asystem&code=c",
        q(B)
    ));
    assert_eq!(valid["parameter"][0]["valueBoolean"], true);
}

#[test]
fn a_snapshot_that_does_not_match_its_record_is_refused_at_start() {
    let dir = tempfile::tempdir().unwrap();
    let snapshot = snapshot(
        dir.path(),
        &[vs(A, "20250101", &["a"]), vs(B, "20250601", &["c"])],
    );
    let manifest = manifest(dir.path());
    let victim = std::fs::read_dir(snapshot.join("package"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("ValueSet-")
        })
        .unwrap();
    let original = std::fs::read(&victim).unwrap();
    std::fs::write(
        &victim,
        String::from_utf8_lossy(&original).replace("active", "retired"),
    )
    .unwrap();
    let log = Server::start(&manifest)
        .err()
        .expect("a damaged snapshot is refused");
    assert!(log.contains("SHA-256 mismatch"), "{log}");

    // A file missing (or one more) is a count mismatch.
    std::fs::remove_file(&victim).unwrap();
    let log = Server::start(&manifest).err().unwrap();
    assert!(
        log.contains("1 value set files, snapshot.json records 2"),
        "{log}"
    );

    // No snapshot at all (no first snapshot made yet): the server does not start.
    std::fs::remove_file(snapshot.join("snapshot.json")).unwrap();
    let log = Server::start(&manifest).err().unwrap();
    assert!(log.contains("snapshot.json"), "{log}");
}
