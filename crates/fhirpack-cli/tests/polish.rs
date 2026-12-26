//! Public CLI and HTTP contracts, using a small local package with no external dependencies.
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
};

fn cli(root: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_fhirpack"));
    c.current_dir(root).env_remove("FHIRPACK_CACHE");
    c
}
fn run(root: &Path, args: &[&str]) -> String {
    let out = cli(root).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}
fn error(root: &Path, args: &[&str]) -> String {
    let out = cli(root).args(args).output().unwrap();
    assert_eq!(out.status.code(), Some(3), "{args:?}");
    serde_json::from_slice::<Value>(&out.stderr).unwrap()["error"]
        .as_str()
        .unwrap()
        .to_owned()
}
fn project(root: &Path) {
    fs::create_dir_all(root.join("ig/package")).unwrap();
    fs::write(
        root.join("ig/package/package.json"),
        r#"{"name":"example.polish","version":"1.0.0","fhirVersions":["4.0.1"]}"#,
    )
    .unwrap();
    fs::write(root.join("ig/package/CodeSystem-test.json"),r#"{"resourceType":"CodeSystem","id":"original","status":"active","url":"http://example.org/alpha","content":"complete","concept":[{"code":"alpha"}]}"#).unwrap();
    fs::write(root.join("fhir.toml"),"format=1\nrelease='R4'\nroots=['example.polish#1.0.0']\n[packages.'example.polish#1.0.0']\npath='ig'\n").unwrap();
}
#[test]
fn missing_inputs_are_actionable() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("patient.json"), "{}").unwrap();
    let msg = error(root, &["validate", "patient.json"]);
    assert!(
        msg.contains("no fhir.toml")
            && msg.contains("pass a target")
            && msg.contains(root.to_str().unwrap()),
        "{msg}"
    );
    assert!(error(root, &["import", "bad-manifest.json"]).contains("bad-manifest.json"));
    project(root);
    for args in [
        &["serve", "--offline"][..],
        &["sync", "--locked"],
        &["sync", "--frozen"],
        &["validate", "--frozen", "patient.json"],
    ] {
        let msg = error(root, args);
        assert!(
            msg.contains("fhir.lock not found")
                && msg.contains("fhirpack sync")
                && msg.contains(root.to_str().unwrap()),
            "{msg}"
        );
    }
    for name in ["absent.json", "absent.xml", "some/path", "missing"] {
        assert_eq!(
            error(root, &["validate", name]),
            format!("file not found: {name}")
        );
    }
}
#[test]
fn lifecycle_help_and_both_package_layouts() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    project(root);
    for name in ["sync", "hydrate", "resolve", "export"] {
        let help = run(root, &[name, "--help"]);
        for flag in ["--release", "--editions", "--lang", "--clock", "--allow-ci"] {
            assert!(!help.contains(flag), "{help}");
        }
    }
    let help = run(root, &["serve", "--help"]);
    for item in [
        "--listen",
        "--queue",
        "127.0.0.1:8080",
        "default 1",
        "default 64",
        "id#version",
    ] {
        assert!(help.contains(item), "{help}");
    }
    for path in ["ig", "ig/package"] {
        let _: Value =
            serde_json::from_str(&run(root, &["pack-build", path, "--output", "build"])).unwrap();
        assert!(
            fs::read_dir(root.join("build")).unwrap().all(|e| !e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".tmp"))
        );
    }
}
#[test]
fn project_export_permissions_and_digest_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    project(root);
    let sync: Value = serde_json::from_str(&run(root, &["sync", "--offline"])).unwrap();
    let lock: Value = serde_json::from_slice(&fs::read(root.join("fhir.lock")).unwrap()).unwrap();
    assert_eq!(lock["slots"][0]["package"], "example.polish#1.0.0");
    assert_eq!(
        lock["slots"][0]["descriptorSha"],
        lock["composition"]["graph"]["slots"][0]["descriptorSha"]
    );
    let export: Value = serde_json::from_str(&run(root, &["export", "bundle"])).unwrap();
    let mut size = 0;
    for file in ["fhir.lock", "fhir.toml"] {
        size += root.join("bundle").join(file).metadata().unwrap().len();
    }
    for entry in fs::read_dir(root.join("bundle/.fhir/db")).unwrap() {
        let path = entry.unwrap().path();
        let original = fs::read(&path).unwrap();
        size += original.len() as u64;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for dir in [".fhir/db", "bundle/.fhir/db"] {
                let perms = root
                    .join(dir)
                    .join(path.file_name().unwrap())
                    .metadata()
                    .unwrap()
                    .permissions();
                assert_eq!(perms.mode() & 0o444, 0o444);
            }
        }
        let mut bad = original.clone();
        bad[0] ^= 1;
        fs::write(&path, &bad).unwrap();
        let msg = error(root, &["sync", "--from", "bundle", "--frozen"]);
        for s in [
            "example.polish#1.0.0",
            path.file_name().unwrap().to_str().unwrap(),
            "expected",
            "actual",
            &pack_trust::sha256_hex(&original),
            &pack_trust::sha256_hex(&bad),
        ] {
            assert!(msg.contains(s), "{msg}");
        }
        fs::write(path, original).unwrap();
    }
    assert_eq!(
        export,
        json!({"ok":true,"files":4,"dir":"bundle","lockSha":sync["lockSha"],"bytes":size})
    );
}
#[test]
fn local_server_contract() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    project(root);
    run(root, &["sync", "--offline"]);
    struct Server(std::process::Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut server = Server(
        cli(root)
            .args(["serve", "--listen", "127.0.0.1:0", "--queue", "4"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let line = BufReader::new(server.0.stderr.take().unwrap())
        .lines()
        .next()
        .unwrap()
        .unwrap();
    let base = format!(
        "http://{}",
        line.strip_prefix("listening on ").expect(&line)
    );
    let client = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .build()
        .new_agent();
    let get = |path: &str| {
        serde_json::from_str::<Value>(
            &client
                .get(format!("{base}{path}"))
                .call()
                .unwrap()
                .body_mut()
                .read_to_string()
                .unwrap(),
        )
        .unwrap()
    };
    let ready = get("/readyz");
    assert_eq!(ready["releases"], json!(["r4"]));
    assert_eq!(ready["endpoints"], json!(["/r4", "/tx", "/tx/r4"]));
    let search = get("/r4/CodeSystem?url=http%3A%2F%2Fexample.org%2Falpha");
    let cs = &search["entry"][0]["resource"];
    assert_eq!(cs["id"], "original", "{search}");
    assert_eq!(cs["content"], "complete");
    assert_eq!(cs["status"], "active");
    assert_eq!(cs["concept"][0]["code"], "alpha");
    assert!(!cs.to_string().contains(":null"));
    for path in [
        "/$validate",
        "/Patient/$validate",
        "/r4/$validate",
        "/r4/Patient/$validate",
    ] {
        let r = client
            .options(format!("{base}{path}"))
            .header("Access-Control-Request-Headers", "Content-Type")
            .call()
            .unwrap();
        assert_eq!(r.status(), 204);
        assert_eq!(r.headers()["access-control-allow-origin"], "*");
        assert_eq!(r.headers()["access-control-allow-headers"], "Content-Type");
    }
    for tag in ["Parameters", "f:Parameters"] {
        let mut res=client.post(format!("{base}/r4/$validate")).header("Content-Type","application/fhir+xml").header("Accept","application/fhir+xml")
 .send(format!(r#"<{tag} xmlns="http://hl7.org/fhir" xmlns:f="http://hl7.org/fhir"><parameter><name value="resource"/><resource><Patient/></resource></parameter><parameter><name value="profile"/><valueCanonical value="urn:bad"/></parameter></{tag}>"#)).unwrap();
        assert_eq!(res.status(), 400);
        assert!(res.headers().get("x-fhir-valid").is_none());
        assert_eq!(res.headers()["access-control-allow-origin"], "*");
        let body = res.body_mut().read_to_string().unwrap();
        assert!(
            body.contains("<OperationOutcome") && body.contains("XML Parameters"),
            "{body}"
        );
    }

    // Thin-client `fhirpack validate --server` talks to the resident server with zero local DB mount.
    let patient = root.join("patient.json");
    fs::write(&patient, r#"{"resourceType":"Patient","id":"p1"}"#).unwrap();
    let out = cli(root)
        .args(["validate", "--server", &base, patient.to_str().unwrap()])
        .output()
        .unwrap();
    // This synthetic package has no R4 core Patient SD, so exit code is 1 (invalid OperationOutcome).
    assert_eq!(
        out.status.code(),
        Some(1),
        "unexpected remote validate exit: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let oo: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(oo["resourceType"], "OperationOutcome");

    // Direct `$validate-code` over `--server`: valid code -> exit 0, unknown code -> exit 1.
    let code_out = cli(root)
        .args([
            "validate",
            "--server",
            &base,
            "--system",
            "http://example.org/alpha",
            "--code",
            "alpha",
        ])
        .output()
        .unwrap();
    assert!(
        code_out.status.success(),
        "remote validate-code failed: {:?} {}",
        code_out.status.code(),
        String::from_utf8_lossy(&code_out.stderr)
    );
    let params: Value = serde_json::from_slice(&code_out.stdout).unwrap();
    assert_eq!(params["resourceType"], "Parameters");

    let bad_code = cli(root)
        .args([
            "validate",
            "--server",
            &base,
            "--system",
            "http://example.org/alpha",
            "--code",
            "nope",
        ])
        .output()
        .unwrap();
    assert_eq!(bad_code.status.code(), Some(1));

    // Local `validate` skips full `.sqlite` re-hash by default; `--verify` enforces it.
    let sqlite = fs::read_dir(root.join(".fhir/db"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().and_then(|s| s.to_str()) == Some("sqlite"))
        .unwrap();
    let original = fs::read(&sqlite).unwrap();
    let mut flipped = original.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 1;
    fs::write(&sqlite, &flipped).unwrap();
    let err_msg = error(
        root,
        &[
            "validate",
            "--verify",
            "--system",
            "http://example.org/alpha",
            "--code",
            "alpha",
        ],
    );
    assert!(err_msg.contains("SHA-256 mismatch"), "{err_msg}");
    // Without --verify, open checks size + signed .meta without re-hashing the whole .sqlite file.
    let fast_out = cli(root)
        .args([
            "validate",
            "--system",
            "http://example.org/alpha",
            "--code",
            "alpha",
        ])
        .output()
        .unwrap();
    assert!(
        fast_out.status.success(),
        "fast local validate failed: {}",
        String::from_utf8_lossy(&fast_out.stderr)
    );
    fs::write(&sqlite, original).unwrap();
}
