//! Offline replay of the locally published signed registry. No network fallback.
#![cfg(not(target_arch = "wasm32"))]
use fhir_engine::native::*;
use serde_json::json;
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read, Seek},
    path::PathBuf,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Duration,
};

struct Files {
    root: PathBuf,
    files: Mutex<HashMap<u32, File>>,
}
impl Files {
    fn bind(&self, h: u32, d: &LeafDescriptor) -> Result<(), String> {
        let p = self
            .root
            .join(format!("sqz/{}.sqz", d.sqz.as_ref().unwrap().sha256));
        let file = File::open(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        assert!(self.files.lock().unwrap().insert(h, file).is_none());
        Ok(())
    }
}
impl NativeHost for Files {
    fn unbind(&self, h: u32) {
        self.files.lock().unwrap().remove(&h);
    }
    fn read_at(&self, h: u32, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut files = self.files.lock().unwrap();
        let file = files.get_mut(&h).ok_or(io::ErrorKind::NotFound)?;
        file.seek(io::SeekFrom::Start(offset))?;
        file.read_exact(buf)
    }
}

#[test]
fn signed_local_replay() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../cli/.sqz-v2");
    if !root.is_dir() {
        eprintln!("signed catalog absent");
        return;
    }
    let read = |s: &str| fs::read(root.join(s)).unwrap();
    let trust = read("releases/v1/trust.json");
    let bytes = read("releases/v1/registry.json");
    // Replay at the signed fixture's publication time, independent of today's date.
    let published = pack_trust::verify_registry_head_bytes(
        &bytes,
        &serde_json::from_slice(&trust).unwrap(),
        &pack_trust::RegistryHeadVerifyOptions {
            expected_channel: Some("stable".into()),
            min_sequence: None,
            now_epoch: None,
            check_engine_sha: true,
        },
    )
    .unwrap();
    let h = verify_registry_head(&bytes, &trust, "stable", 0, published.issued_at).unwrap();
    assert!(
        verify_registry_head(
            &bytes,
            &trust,
            "stable",
            published.sequence + 1,
            published.issued_at
        )
        .is_err()
    );
    assert!(verify_registry_head(&bytes, &trust, "stable", 0, published.expires_at + 1).is_err());
    fn shared<T: Send + Sync>() {}
    shared::<VerifiedRegistry>();
    let path = format!("registry/{}.json", h.payload().snapshot_sha);
    let sig = read(&(path.clone() + ".sig"));
    let mut snapshot = read(&path);
    let registry = verify_registry_snapshot(&h, &snapshot, &sig).unwrap();
    snapshot[0] ^= 1;
    assert!(verify_registry_snapshot(&h, &snapshot, &sig).is_err());
    assert!(set_clock(0).is_err());
    let host = Arc::new(Files {
        root,
        files: Mutex::default(),
    });
    let req:ComposeRequest=serde_json::from_value(json!({"release":"R4","roots":["hl7.fhir.r4.core#4.0.1"],"editions":{"mode":"explicit","use":["loinc"]}})).unwrap();
    let bind = |h, d: &LeafDescriptor| host.bind(h, d);
    assert!(
        Session::open(host.clone(), &registry, req.clone(), |_, _| Err(
            "fail open".into()
        ))
        .is_err()
    );
    let plan = Session::plan(host.clone(), &registry, req.clone(), bind).unwrap();
    let mut session = Session::open(host.clone(), &registry, req.clone(), bind).unwrap();
    assert_eq!(session.lock_sha(), plan.lock_sha);
    assert!(set_clock(1).is_err());
    assert_eq!(session.release(), "R4");
    assert_eq!(session.lock_json(), plan.lock_json);
    assert!(Session::open(host.clone(), &registry, req.clone(), bind).is_err());
    let result = session
        .validate(br#"{"resourceType":"Patient","id":"a","active":true}"#, &[])
        .unwrap();
    assert!(
        result.valid && result.complete,
        "{} {}",
        result.outcome_json,
        result.coverage
    );
    let code = session
        .validate_code(None, "http://loinc.org", "718-7", None, None)
        .unwrap();
    assert_eq!(code["result"], true, "{code}");
    let missing = session
        .validate_code(None, "http://snomed.info/sct", "22298006", None, None)
        .unwrap();
    assert_eq!(missing["coverage"], "Uncovered");
    assert_eq!(session.coverage()["complete"], false);
    let params = json!({"resourceType":"Parameters","parameter":[{"name":"system","valueUri":"http://loinc.org"},{"name":"code","valueCode":"718-7"}]});
    let lookup = |cancel, timeout| {
        session.execute_tx(
            "CodeSystem",
            "$lookup",
            params.clone(),
            Arc::new(AtomicBool::new(cancel)),
            timeout,
        )
    };
    assert!(lookup(true, Duration::from_secs(5)).is_err());
    assert!(lookup(false, Duration::ZERO).is_err());
    let answer = lookup(false, Duration::from_secs(5)).unwrap();
    assert_eq!(answer["resourceType"], "Parameters");
    assert_eq!(session.coverage()["complete"], true);
    assert!(answer.to_string().contains("Hemoglobin"), "{answer}");
    assert!(session.stats()["metrics"]["vfsReadCalls"].as_u64().unwrap() > 0);
    session.close();
    assert!(host.files.lock().unwrap().is_empty());
    let mut reopened = Session::open(host.clone(), &registry, req.clone(), bind).unwrap();
    assert!(
        reopened
            .validate(
                br#"<Patient xmlns="http://hl7.org/fhir"><id value="a"/></Patient>"#,
                &[]
            )
            .unwrap()
            .valid
    );
    reopened.close();
    let mut req = req;
    req.editions.r#use = vec!["sct-test".into()];
    let mut seek = Session::open(host.clone(), &registry, req.clone(), bind).unwrap();
    let expected = clinical(&mut seek);
    let dir = tempfile::tempdir().unwrap();
    let disk = DiskStore::new(dir.path());
    for slot in &seek.lock().slots {
        let d = &registry.snapshot().artifacts[&slot.descriptor_sha];
        let path = host
            .root
            .join(format!("sqz/{}.sqz", d.sqz.as_ref().unwrap().sha256));
        if d.format == "tx-terminology/1" {
            let mut wrong = d.clone();
            wrong.sqz.as_mut().unwrap().sha256 = "0".repeat(64);
            assert!(disk.hydrate(&wrong, &path).is_err());
            assert!(!dir.path().join(format!("{}.sqlite", d.file_sha)).exists());
            let mut wrong = d.clone();
            wrong.file_sha = "0".repeat(64);
            assert!(disk.hydrate(&wrong, &path).is_err());
            assert!(
                !dir.path()
                    .join(format!("{}.sqlite", wrong.file_sha))
                    .exists()
            );
        }
        disk.hydrate(d, &path).unwrap();
    }
    seek.close();
    assert!(host.files.lock().unwrap().is_empty());
    drop(host);
    let mut local = Session::open_disk(&disk, &registry, req.clone()).unwrap();
    assert_eq!(clinical(&mut local), expected);
    let stats = local.stats();
    assert_eq!(stats["handles"], json!([]));
    assert_eq!(stats["metrics"]["vfsReadCalls"], 0);
    assert_eq!(stats["metrics"]["vfsReadBytes"], 0);
    let d = &registry.snapshot().artifacts[&local.lock().slots[0].descriptor_sha];
    local.close();
    let meta = dir
        .path()
        .join(format!("{}.meta", d.sqz.as_ref().unwrap().sha256));
    let mut bytes = fs::read(&meta).unwrap();
    bytes[0] ^= 1;
    fs::write(&meta, &bytes).unwrap();
    assert!(Session::open_disk(&disk, &registry, req.clone()).is_err());
    bytes[0] ^= 1;
    fs::write(meta, bytes).unwrap();
    fs::write(
        dir.path().join(format!("{}.sqlite", d.file_sha)),
        b"truncated",
    )
    .unwrap();
    assert!(Session::open_disk(&disk, &registry, req).is_err());
}

fn clinical(session: &mut Session) -> serde_json::Value {
    let a = session
        .validate(br#"{"resourceType":"Patient","id":"a","active":true}"#, &[])
        .unwrap();
    let b = session
        .validate(br#"{"resourceType":"Patient","gender":"bogus"}"#, &[])
        .unwrap();
    assert!(a.valid && !b.valid);
    let root = session
        .validate_code(None, "http://snomed.info/sct", "138875005", None, None)
        .unwrap();
    assert_eq!(root["result"], true, "{root}");
    let ecl = session
        .validate_code(
            Some("http://snomed.info/sct?fhir_vs=ecl/%3C%3C138875005"),
            "http://snomed.info/sct",
            "138875005",
            None,
            None,
        )
        .unwrap();
    assert_eq!(ecl["result"], true, "{ecl}");
    let missing = session
        .validate_code(None, "http://loinc.org", "718-7", None, None)
        .unwrap();
    assert_eq!(missing["coverage"], "Uncovered");
    json!([
        session.lock_sha(),
        a.outcome_json,
        a.coverage,
        b.outcome_json,
        b.coverage,
        root,
        ecl,
        missing,
        session.coverage()
    ])
}
