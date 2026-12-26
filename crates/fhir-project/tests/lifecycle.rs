use fhir_project::{Project, intent::Intent};
use serde_json::{Value, json};
use std::{fs, path::Path};
const CONFIG: &str = "format=1\nrelease='R4'\nroots=['example.root#1.0.0']\nclock=1750000000\n";
fn project(root: &Path) -> Project {
    Project::read(root, None, vec![], true, false).unwrap()
}
fn package(dir: &Path, id: &str, deps: Value) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("package.json"),
        json!({"name":id,"version":"1.0.0","fhirVersions":["4.0.1"],"dependencies":deps})
            .to_string(),
    )
    .unwrap();
    fs::write(dir.join("cs.json"),json!({"resourceType":"CodeSystem","id":"code","url":format!("http://example.org/{id}"),"status":"active","content":"complete","concept":[{"code":"alpha","display":"Alpha"}]}).to_string()).unwrap();
}
#[test]
fn strict_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("fhir.toml");
    for bad in [
        "typo=1",
        "[serve]\nworkers=0",
        "[packages.'p#1']\narchive='a'\npath='b'",
        "[editions.sct]\nsource='https://example.org/ed'",
        "[sources]\ndefault='auto'",
    ] {
        fs::write(&f, format!("{CONFIG}{bad}")).unwrap();
        assert!(Intent::read(&f).is_err(), "{bad}");
    }
}
#[test]
fn local_dependencies_archive_restore_and_drift() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    package(
        &root.join("ig"),
        "example.root",
        json!({"example.dep":"1.0.0"}),
    );
    package(&root.join("dep"), "example.dep", json!({}));
    let file = fs::File::create(root.join("dep.tgz")).unwrap();
    let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(file, Default::default()));
    archive.append_dir_all("package", root.join("dep")).unwrap();
    archive.into_inner().unwrap().finish().unwrap();
    let cfg = format!(
        "{CONFIG}[packages.'example.root#1.0.0']\npath='ig'\n[packages.'example.dep#1.0.0']\narchive='dep.tgz'\n"
    );
    fs::write(root.join("fhir.toml"), &cfg).unwrap();
    let p = project(root);
    let hash = p.resolve(false).unwrap();
    assert!(p.open(false).is_err());
    let session = p.open(true).unwrap();
    assert_eq!(session.lock_sha(), hash);
    assert_eq!(session.lock().slots.len(), 2);
    fs::write(root.join("ig/extra.txt"), "changed").unwrap();
    assert!(p.open(true).is_err());
    assert_eq!(p.open(false).unwrap().lock_sha(), hash);
    let dest = root.join("bundle");
    p.export(&dest).unwrap();
    fs::remove_dir_all(root.join(".fhir")).unwrap();
    fs::remove_dir_all(root.join("ig")).unwrap();
    fs::remove_file(root.join("dep.tgz")).unwrap();
    let moved = root.join("restored");
    fs::rename(dest, &moved).unwrap();
    let restored = project(&moved);
    assert_eq!(restored.open(false).unwrap().lock_sha(), hash);
    let path = moved.join("fhir.lock");
    let mut lock: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(lock["composition"]["kind"], "local");
    lock["composition"]["graph"]["routes"] = json!([]);
    fs::write(path, lock.to_string()).unwrap();
    assert!(restored.open(false).is_err());
}
#[test]
fn compiled_sqlite_and_legacy_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    package(&root.join("package"), "example.root", json!({}));
    let manifest = root.join("manifest.json");
    fs::write(&manifest, r#"{"resources":["package"],"workers":3}"#).unwrap();
    let file = root.join("fhir.toml");
    fs::write(
        &file,
        fhir_project::intent::import(&manifest, "R4").unwrap(),
    )
    .unwrap();
    assert_eq!(Intent::read(&file).unwrap().serve.workers, 3);
    let built =
        pack_builder::leaf::build_package_leaf(root, &root.join("built"), None, "local").unwrap();
    fs::copy(built.cas_path, root.join("leaf.sqlite")).unwrap();
    fs::write(
        &file,
        format!("{CONFIG}[packages.'example.root#1.0.0']\npath='leaf.sqlite'\n"),
    )
    .unwrap();
    let p = project(root);
    p.resolve(true).unwrap();
    let s = p.open(false).unwrap();
    assert_eq!(
        s.validate_code(None, "http://example.org/example.root", "alpha", None, None)
            .unwrap()["result"],
        true
    );
    fs::write(&file, format!("{CONFIG}language='de'\n")).unwrap();
    assert!(project(root).open(false).is_err());
}
