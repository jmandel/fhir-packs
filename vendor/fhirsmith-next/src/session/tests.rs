use super::state::DEFAULT_MAX_TOMBSTONES;
use super::*;
use rusqlite::Connection;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::time::Duration;

impl SessionStore {
    fn set_touched_for_test(&self, id: &str, touched: i64) {
        if let Some(session) = self.state.write().unwrap().sessions.get_mut(id) {
            session.touched.store(touched, Ordering::Relaxed);
            session
                .touched_ms
                .store(touched.saturating_mul(1000), Ordering::Relaxed);
            session.db_touched = touched;
        }
        if let Some(disk) = &self.disk {
            disk.conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE sessions SET touched = ?1 WHERE id = ?2",
                    params![touched, id],
                )
                .unwrap();
        }
    }

    /// Bytes of resource bodies the store keeps in memory.
    fn resident_body_bytes(&self) -> usize {
        self.state
            .read()
            .unwrap()
            .resources
            .values()
            .map(|stored| stored.body.as_ref().map_or(0, |body| body.len()))
            .sum()
    }

    /// Takes the group-commit leadership, so the operations submitted next wait in the
    /// queue; `release_leadership` lets one of them lead them all as one batch.
    fn hold_leadership(&self) {
        self.disk
            .as_ref()
            .unwrap()
            .queue
            .lock()
            .unwrap()
            .leader_active = true;
    }

    fn wait_for_pending(&self, n: usize) {
        let disk = self.disk.as_ref().unwrap();
        while disk.queue.lock().unwrap().pending.len() < n {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn release_leadership(&self) {
        let disk = self.disk.as_ref().unwrap();
        disk.queue.lock().unwrap().leader_active = false;
        disk.cv.notify_all();
    }

    fn raw_snapshot(&self, id: &str, uploads: &[Value]) -> Result<Snapshot<Value>, SessionError> {
        let mut owned = uploads.to_vec();
        let mut uploads: Vec<Upload> = owned
            .iter_mut()
            .map(|resource| Upload {
                resource,
                movable: false,
                known: None,
                slot: false,
                read: None,
            })
            .collect();
        self.snapshot(
            id,
            &mut uploads,
            |_| None,
            |digest, bytes, resource| {
                // Every cold read must hand the catalog the identity and byte
                // budget of *this* value, including after revision replacement.
                let raw = resource.to_string();
                assert_eq!(digest, <[u8; 32]>::from(Sha256::digest(raw.as_bytes())));
                assert_eq!(bytes, raw.len());
                resource
            },
        )
    }
}

fn resource(url: &str, display: &str) -> Value {
    json!({"resourceType":"CodeSystem","url":url,"version":"1","concept":[{"code":"x","display":display}]})
}

#[test]
fn url_less_concept_maps_persist_by_logical_id_and_release() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions.sqlite");
    let open = |scope: &str| SessionStore::open(&path, scope.into(), 1800, 8192).unwrap();
    let r4 = open("/r4");
    let left = json!({"resourceType":"ConceptMap","id":"left","status":"active"});
    let right = json!({"resourceType":"ConceptMap","id":"right","status":"draft"});
    let anon = json!({"resourceType":"ConceptMap","status":"draft"});
    let id = r4
        .start(false, &[left.clone(), right.clone(), anon.clone()])
        .unwrap();
    drop(r4);
    let reopened = open("/r4");
    let mut update = left.clone();
    update["status"] = "retired".into();
    assert_eq!(
        reopened
            .raw_snapshot(&id, &[update.clone(), anon.clone()])
            .unwrap()
            .resources,
        vec![update, right, anon]
    );
    assert!(matches!(
        open("/r5").raw_snapshot(&id, &[]),
        Err(SessionError::Unknown)
    ));
}

#[test]
fn durable_ordered_replacements_and_pinned_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.sqlite");
    let open = || SessionStore::open(&db, "/r4".into(), 1800, 1024).unwrap();
    let a = resource("urn:example:a", "First");
    let a2 = resource("urn:example:a", "Changed");
    let b = resource("urn:example:b", "Second");
    let store = open();
    let id = store.start(false, &[a.clone(), b.clone()]).unwrap();
    let original = store.raw_snapshot(&id, &[]).unwrap();
    let changed = store.raw_snapshot(&id, std::slice::from_ref(&a2)).unwrap();
    assert_eq!(original.resources, vec![a, b.clone()]);
    assert_eq!(changed.resources, vec![a2, b]);
    drop(store);
    let store = open();
    assert_eq!(store.check(&id).unwrap().resources, 2);
    assert_eq!(
        store.raw_snapshot(&id, &[]).unwrap().resources,
        changed.resources
    );
    store.end(&id).unwrap();
    store.end(&id).unwrap();
    assert!(matches!(store.check(&id), Err(SessionError::Closed)));
}

#[test]
fn sealed_and_failed_updates_preserve_contents() {
    let store = SessionStore::open(Path::new(":memory:"), "/r4".into(), 1800, 300).unwrap();
    let a = resource("urn:example:a", "First");
    let b = resource("urn:example:b", &"x".repeat(512));
    let sealed = store.start(true, std::slice::from_ref(&a)).unwrap();
    assert_eq!(
        store
            .raw_snapshot(&sealed, std::slice::from_ref(&b))
            .unwrap()
            .resources,
        vec![a.clone()]
    );
    let unsealed = store.start(false, std::slice::from_ref(&a)).unwrap();
    let replacement = resource("urn:example:a", "Proposed");
    assert!(matches!(
        store.raw_snapshot(&unsealed, &[replacement, b]),
        Err(SessionError::TooLarge)
    ));
    assert_eq!(
        store.raw_snapshot(&unsealed, &[]).unwrap().resources,
        vec![a]
    );
}

#[test]
fn cached_content_can_be_pinned_without_decoding_its_body() {
    let store = SessionStore::open(Path::new(":memory:"), "/r4".into(), 1800, 1024).unwrap();
    let uploaded = resource("urn:example:a", "First");
    let digest: [u8; 32] = Sha256::digest(uploaded.to_string().as_bytes()).into();
    let id = store.start(false, std::slice::from_ref(&uploaded)).unwrap();
    let snapshot = store
        .snapshot(
            &id,
            &mut [],
            |key| {
                assert_eq!(key, digest);
                Some(uploaded.clone())
            },
            |_, _, _| panic!("warm body decoded"),
        )
        .unwrap();
    assert_eq!(snapshot.resources, [uploaded]);
}

#[test]
fn expired_session_rejects_an_upload_before_maintenance() {
    let store = SessionStore::open(Path::new(":memory:"), "/r4".into(), 1800, 1024).unwrap();
    let id = store.start(false, &[]).unwrap();
    store.set_touched_for_test(&id, 0);
    assert!(matches!(
        store.raw_snapshot(&id, &[resource("urn:example:a", "Late")]),
        Err(SessionError::Expired)
    ));
    store.prune().unwrap();
    assert!(matches!(store.check(&id), Err(SessionError::Expired)));
}

#[test]
fn disk_backed_expiration_and_prune_persist_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.sqlite");
    let open = || SessionStore::open(&db, "/r4".into(), 1800, 4096).unwrap();
    let store = open();
    let live = store
        .start(false, &[resource("urn:example:live", "Live")])
        .unwrap();
    let stale = store
        .start(false, &[resource("urn:example:stale", "Stale")])
        .unwrap();
    store.set_touched_for_test(&stale, 0);
    assert!(matches!(
        store.raw_snapshot(&stale, &[resource("urn:example:late", "Late")]),
        Err(SessionError::Expired)
    ));
    store.prune().unwrap();
    assert!(matches!(store.check(&stale), Err(SessionError::Expired)));
    assert_eq!(store.check(&live).unwrap().resources, 1);
    drop(store);

    let reopened = open();
    assert!(matches!(reopened.check(&stale), Err(SessionError::Expired)));
    assert_eq!(
        reopened.raw_snapshot(&live, &[]).unwrap().resources,
        vec![resource("urn:example:live", "Live")]
    );
}

#[test]
fn concurrent_start_snapshot_check_end_memory_and_disk() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.sqlite");
    for disk_backed in [false, true] {
        let path = if disk_backed {
            db.as_path()
        } else {
            Path::new(":memory:")
        };
        let store = Arc::new(SessionStore::open(path, "/r4".into(), 1800, 16384).unwrap());
        let shared = resource("urn:example:shared", "Shared");
        let hot_id = store.start(false, std::slice::from_ref(&shared)).unwrap();

        let mut handles = Vec::new();
        for t in 0..16usize {
            let store = Arc::clone(&store);
            let hot_id = hot_id.clone();
            let shared = shared.clone();
            handles.push(std::thread::spawn(move || {
                // Concurrent read-only snapshots & checks on a shared hot session.
                for _ in 0..20 {
                    assert_eq!(store.check(&hot_id).unwrap().resources, 1);
                    let snap = store.raw_snapshot(&hot_id, &[]).unwrap();
                    assert_eq!(snap.resources, vec![shared.clone()]);
                    // Repeated identical upload hits the read-only fast path.
                    let repeat = store
                        .raw_snapshot(&hot_id, std::slice::from_ref(&shared))
                        .unwrap();
                    assert_eq!(repeat.resources, vec![shared.clone()]);
                }
                // Concurrent start + mutate + check + conditional end on per-thread sessions.
                let mut kept = Vec::new();
                let mut closed = Vec::new();
                for i in 0..8usize {
                    let initial = resource(&format!("urn:example:t{t}:s{i}"), "v1");
                    let updated = resource(&format!("urn:example:t{t}:s{i}"), "v2");
                    let id = store
                        .start(false, &[initial.clone(), shared.clone()])
                        .unwrap();
                    let snap = store
                        .raw_snapshot(&id, std::slice::from_ref(&updated))
                        .unwrap();
                    assert_eq!(snap.resources, vec![updated.clone(), shared.clone()]);
                    assert_eq!(store.check(&id).unwrap().resources, 2);
                    if i % 2 == 0 {
                        kept.push((id, updated));
                    } else {
                        store.end(&id).unwrap();
                        assert!(matches!(store.check(&id), Err(SessionError::Closed)));
                        closed.push(id);
                    }
                }
                (kept, closed)
            }));
        }

        let mut all_kept = Vec::new();
        let mut all_closed = Vec::new();
        for handle in handles {
            let (kept, closed) = handle.join().unwrap();
            all_kept.extend(kept);
            all_closed.extend(closed);
        }
        drop(store);

        if disk_backed {
            let reopened = SessionStore::open(&db, "/r4".into(), 1800, 16384).unwrap();
            assert_eq!(
                reopened.raw_snapshot(&hot_id, &[]).unwrap().resources,
                vec![shared.clone()]
            );
            for (id, updated) in all_kept {
                assert_eq!(
                    reopened.raw_snapshot(&id, &[]).unwrap().resources,
                    vec![updated, shared.clone()]
                );
            }
            for id in all_closed {
                assert!(matches!(reopened.check(&id), Err(SessionError::Closed)));
            }
        }
    }
}

#[test]
fn two_scopes_sharing_disk_db_concurrently() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.sqlite");
    let r4 = Arc::new(SessionStore::open(&db, "/r4".into(), 1800, 16384).unwrap());
    let r5 = Arc::new(SessionStore::open(&db, "/r5".into(), 1800, 16384).unwrap());
    let shared = resource("urn:example:shared", "Common");

    let mut handles = Vec::new();
    for t in 0..8usize {
        let store = if t % 2 == 0 {
            Arc::clone(&r4)
        } else {
            Arc::clone(&r5)
        };
        let other = if t % 2 == 0 {
            Arc::clone(&r5)
        } else {
            Arc::clone(&r4)
        };
        let shared = shared.clone();
        handles.push(std::thread::spawn(move || {
            let mut ids = Vec::new();
            for i in 0..10usize {
                let unique = resource(&format!("urn:example:t{t}:{i}"), "Body");
                let id = store
                    .start(false, &[shared.clone(), unique.clone()])
                    .unwrap();
                assert!(matches!(other.check(&id), Err(SessionError::Unknown)));
                assert_eq!(
                    store.raw_snapshot(&id, &[]).unwrap().resources,
                    vec![shared.clone(), unique]
                );
                ids.push(id);
            }
            ids
        }));
    }

    let mut r4_ids = Vec::new();
    let mut r5_ids = Vec::new();
    for (t, h) in handles.into_iter().enumerate() {
        let ids = h.join().unwrap();
        if t % 2 == 0 {
            r4_ids.extend(ids);
        } else {
            r5_ids.extend(ids);
        }
    }

    // End and prune all /r4 sessions; /r5's references to `shared` must remain intact.
    for id in &r4_ids {
        r4.end(id).unwrap();
    }
    r4.prune().unwrap();
    drop(r4);
    drop(r5);

    let reopened_r5 = SessionStore::open(&db, "/r5".into(), 1800, 16384).unwrap();
    for id in &r5_ids {
        let snap = reopened_r5.raw_snapshot(id, &[]).unwrap();
        assert_eq!(snap.resources[0], shared);
    }
}

#[test]
fn disk_store_keeps_resource_bodies_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.sqlite");
    let open = || SessionStore::open(&db, "/r4".into(), 1800, 1 << 20).unwrap();
    let big = resource("urn:example:big", &"x".repeat(100_000));
    let store = open();
    let id = store.start(false, std::slice::from_ref(&big)).unwrap();
    let changed = resource("urn:example:big", &"y".repeat(100_000));
    assert_eq!(
        store
            .raw_snapshot(&id, std::slice::from_ref(&changed))
            .unwrap()
            .resources,
        vec![changed.clone()]
    );
    assert_eq!(store.resident_body_bytes(), 0);
    assert_eq!(
        store.raw_snapshot(&id, &[]).unwrap().resources,
        vec![changed.clone()]
    );
    drop(store);
    // (a restart reads no body: they are read when a request needs one)
    let store = open();
    assert_eq!(store.resident_body_bytes(), 0);
    assert_eq!(store.check(&id).unwrap().resources, 1);
    assert_eq!(
        store.raw_snapshot(&id, &[]).unwrap().resources,
        vec![changed]
    );
}

#[test]
fn a_text_gone_from_the_database_fails_the_read_without_panicking() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.sqlite");
    let store = SessionStore::open(&db, "/r4".into(), 1800, 8192).unwrap();
    let id = store
        .start(false, &[resource("urn:example:a", "A")])
        .unwrap();
    // (as when another scope's prune removed it after this request pinned the binding)
    Connection::open(&db)
        .unwrap()
        .execute_batch("PRAGMA foreign_keys=OFF; DELETE FROM resources")
        .unwrap();
    assert!(matches!(
        store.raw_snapshot(&id, &[]),
        Err(SessionError::Storage(_))
    ));
}

type StoreOp = Box<dyn FnOnce(&SessionStore) -> Result<(), SessionError> + Send>;

/// Runs the operations, in order, on their own threads as one group-commit batch; the
/// outcome of each (`Err`: it panicked), or `None` when it did not return in time.
fn run_as_one_batch(
    store: &Arc<SessionStore>,
    ops: Vec<StoreOp>,
) -> Vec<Option<std::thread::Result<Result<(), SessionError>>>> {
    store.hold_leadership();
    let (sender, receiver) = std::sync::mpsc::channel();
    let count = ops.len();
    for (n, op) in ops.into_iter().enumerate() {
        let running = Arc::clone(store);
        let sender = sender.clone();
        std::thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| op(&running)));
            let _ = sender.send((n, outcome));
        });
        store.wait_for_pending(n + 1);
    }
    store.release_leadership();
    let mut outcomes: Vec<_> = (0..count).map(|_| None).collect();
    for _ in 0..count {
        match receiver.recv_timeout(Duration::from_secs(10)) {
            Ok((n, outcome)) => outcomes[n] = Some(outcome),
            Err(_) => break,
        }
    }
    outcomes
}

#[test]
fn a_panic_in_a_batch_fails_the_batch_without_hanging_or_panicking_others() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.sqlite");
    let store = Arc::new(SessionStore::open(&db, "/r4".into(), 1800, 8192).unwrap());
    let broken = store
        .start(false, &[resource("urn:example:a", "First")])
        .unwrap();
    // (an entry missing from the resource table makes planning the next merge panic)
    store.state.write().unwrap().resources.clear();
    let outcomes = run_as_one_batch(
        &store,
        vec![
            Box::new(|store| {
                store
                    .start(false, &[resource("urn:example:b", "B")])
                    .map(drop)
            }),
            Box::new(move |store| {
                store
                    .raw_snapshot(&broken, &[resource("urn:example:a", "Second")])
                    .map(drop)
            }),
        ],
    );
    for outcome in outcomes {
        assert!(matches!(outcome, Some(Ok(_))), "a request hung or panicked");
    }
    // (the store still serves other sessions)
    let id = store
        .start(false, &[resource("urn:example:c", "C")])
        .unwrap();
    assert_eq!(store.check(&id).unwrap().resources, 1);
}

#[test]
fn a_queue_poisoned_while_a_merge_waits_does_not_panic_it() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.sqlite");
    let store = Arc::new(SessionStore::open(&db, "/r4".into(), 1800, 8192).unwrap());
    let id = store.start(false, &[]).unwrap();
    store.hold_leadership();
    let (sender, receiver) = std::sync::mpsc::channel();
    let merging = Arc::clone(&store);
    std::thread::spawn(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            merging
                .raw_snapshot(&id, &[resource("urn:example:a", "A")])
                .map(drop)
        }));
        let _ = sender.send(outcome);
    });
    store.wait_for_pending(1);
    let poisoner = Arc::clone(&store);
    let _ = std::thread::spawn(move || {
        let disk = poisoner.disk.as_ref().unwrap();
        let mut queue = disk.queue.lock().unwrap();
        queue.leader_active = false;
        disk.cv.notify_all();
        panic!("poison the queue");
    })
    .join();
    let outcome = receiver.recv_timeout(Duration::from_secs(10));
    assert!(matches!(outcome, Ok(Ok(Ok(())))), "{outcome:?}");
}

#[test]
fn one_failing_operation_does_not_fail_the_rest_of_its_batch() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.sqlite");
    let store = Arc::new(SessionStore::open(&db, "/r4".into(), 1800, 8192).unwrap());
    Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON bindings WHEN NEW.url = 'urn:example:refused'
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();
    let outcomes = run_as_one_batch(
        &store,
        vec![
            Box::new(|store| {
                store
                    .start(false, &[resource("urn:example:good", "G")])
                    .map(drop)
            }),
            Box::new(|store| {
                store
                    .start(false, &[resource("urn:example:refused", "R")])
                    .map(drop)
            }),
        ],
    );
    let [good, bad] = <[_; 2]>::try_from(outcomes).unwrap();
    assert!(matches!(good, Some(Ok(Ok(())))), "{good:?}");
    assert!(
        matches!(bad, Some(Ok(Err(SessionError::Storage(_))))),
        "{bad:?}"
    );
}

#[test]
fn a_merge_reusing_a_text_pruned_during_its_batch_sends_the_text_again() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.sqlite");
    let store = Arc::new(SessionStore::open(&db, "/r4".into(), 1800, 8192).unwrap());
    let shared = resource("urn:example:shared", "Shared");
    let other = resource("urn:example:other", "Other");
    let holder = store.start(false, std::slice::from_ref(&shared)).unwrap();
    let reuser = store.start(false, std::slice::from_ref(&other)).unwrap();
    // (`prune`: another scope's prune, removing a text as soon as nothing binds it)
    Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON bindings WHEN NEW.url = 'urn:example:refused'
             BEGIN SELECT RAISE(ABORT, 'refused'); END;
             CREATE TRIGGER prune AFTER DELETE ON bindings BEGIN
               DELETE FROM resources WHERE digest = OLD.digest
                 AND NOT EXISTS (SELECT 1 FROM bindings WHERE digest = OLD.digest);
             END;",
        )
        .unwrap();
    let reused = shared.clone();
    let reusing = reuser.clone();
    let outcomes = run_as_one_batch(
        &store,
        vec![
            Box::new(move |store| store.end(&holder)),
            // (the session already holds the text: the merge is queued without it)
            Box::new(move |store| store.raw_snapshot(&reusing, &[reused]).map(drop)),
            Box::new(|store| {
                store
                    .start(false, &[resource("urn:example:refused", "R")])
                    .map(drop)
            }),
        ],
    );
    let [end, merge, refused] = <[_; 3]>::try_from(outcomes).unwrap();
    assert!(matches!(end, Some(Ok(Ok(())))), "{end:?}");
    assert!(matches!(merge, Some(Ok(Ok(())))), "{merge:?}");
    assert!(
        matches!(refused, Some(Ok(Err(SessionError::Storage(_))))),
        "{refused:?}"
    );
    assert_eq!(
        store.raw_snapshot(&reuser, &[]).unwrap().resources,
        vec![other, shared]
    );
}

#[test]
fn prune_does_not_hold_the_other_scope_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.sqlite");
    let r4 = Arc::new(SessionStore::open(&db, "/r4".into(), 1800, 8192).unwrap());
    let r5 = SessionStore::open(&db, "/r5".into(), 1800, 8192).unwrap();
    let id = r4.start(false, &[resource("urn:example:a", "A")]).unwrap();
    r4.end(&id).unwrap();
    // (a reader of an older snapshot of the file, as another scope's request may be)
    let reader = Connection::open(&db).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    let _: i64 = reader
        .query_row("SELECT count(*) FROM sessions", [], |row| row.get(0))
        .unwrap();
    let pruning = std::thread::spawn(move || r4.prune());
    std::thread::sleep(Duration::from_millis(300));
    let started = std::time::Instant::now();
    let result = r5.start(false, &[resource("urn:example:b", "B")]);
    let waited = started.elapsed();
    reader.execute_batch("COMMIT").unwrap();
    pruning.join().unwrap().unwrap();
    assert!(result.is_ok(), "{result:?}");
    assert!(waited < Duration::from_secs(2), "waited {waited:?}");
}

#[test]
fn commits_are_synced_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.sqlite");
    let store = SessionStore::open(&db, "/r4".into(), 1800, 8192).unwrap();
    let synchronous: i64 = store
        .disk
        .as_ref()
        .unwrap()
        .conn
        .lock()
        .unwrap()
        .query_row("PRAGMA synchronous", [], |row| row.get(0))
        .unwrap();
    // (2: FULL, SQLite's default, which the store used before group commit)
    assert_eq!(synchronous, 2);
}

#[test]
fn a_crash_loses_only_the_idle_time_since_the_last_flush() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.sqlite");
    let open = || SessionStore::open(&db, "/r4".into(), 1800, 8192).unwrap();
    let store = open();
    let a = resource("urn:example:a", "A");
    let kept = store.start(false, std::slice::from_ref(&a)).unwrap();
    let ended = store.start(false, std::slice::from_ref(&a)).unwrap();
    store.end(&ended).unwrap();
    // (the session was last persisted as used 100 s ago, and used since only in memory)
    store.set_touched_for_test(&kept, now_secs() - 100);
    store.state.read().unwrap().sessions[&kept]
        .touched
        .store(now_secs(), Ordering::Relaxed);
    // a kill: no flush on drop
    std::mem::forget(store);
    let store = open();
    let status = store.check(&kept).unwrap();
    assert!(status.idle >= 100, "{}", status.idle);
    assert_eq!(store.raw_snapshot(&kept, &[]).unwrap().resources, vec![a]);
    assert!(matches!(store.check(&ended), Err(SessionError::Closed)));
}

#[test]
fn default_store_has_no_session_count_limit() {
    // (4096 was the count limit the store applied by default; none applies now)
    let store = SessionStore::open(Path::new(":memory:"), "/r4".into(), 60, 1024).unwrap();
    for n in 0..4100 {
        assert!(store.start(false, &[]).is_ok(), "start {n} refused");
    }
}

#[test]
fn ended_sessions_stay_closed_when_the_session_count_is_unlimited() {
    for disk_backed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = if disk_backed {
            dir.path().join("sessions.sqlite")
        } else {
            std::path::PathBuf::from(":memory:")
        };
        let store = SessionStore::open(&path, "/r4".into(), 60, 1024)
            .unwrap()
            .with_global_limits(0, 0);
        let ids: Vec<String> = (0..4100)
            .map(|_| {
                let id = store.start(false, &[]).unwrap();
                store.end(&id).unwrap();
                id
            })
            .collect();
        store.prune().unwrap();
        for id in &ids {
            assert!(
                matches!(store.check(id), Err(SessionError::Closed)),
                "ended session forgotten (disk: {disk_backed})"
            );
        }
    }
}

#[test]
fn replacing_a_resource_counts_the_bytes_it_releases() {
    for disk_backed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = if disk_backed {
            dir.path().join("sessions.sqlite")
        } else {
            std::path::PathBuf::from(":memory:")
        };
        let a = resource("urn:example:a", &"A".repeat(100));
        let a2 = resource("urn:example:a", &"B".repeat(100));
        let bytes = a.to_string().len();
        // Room for one copy of the resource, not two.
        let store = SessionStore::open(&path, "/r4".into(), 60, 4096)
            .unwrap()
            .with_global_limits(0, bytes + bytes / 2);
        let id = store.start(false, std::slice::from_ref(&a)).unwrap();
        // The new version replaces the only copy of the old one: the store holds no more.
        assert!(
            store.raw_snapshot(&id, std::slice::from_ref(&a2)).is_ok(),
            "replacement refused (disk: {disk_backed})"
        );
        // A second resource beside it does not fit.
        let b = resource("urn:example:b", &"C".repeat(100));
        assert!(matches!(
            store.raw_snapshot(&id, std::slice::from_ref(&b)),
            Err(SessionError::StoreFull)
        ));
    }
}

#[test]
fn global_limits_count_sessions_and_bytes_read_back_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions.sqlite");
    let a = resource("urn:example:a", &"A".repeat(100));
    let b = resource("urn:example:b", &"B".repeat(100));
    let bytes = a.to_string().len();
    let (s1, s2) = {
        let store = SessionStore::open(&path, "/r4".into(), 600, 4096).unwrap();
        let s1 = store.start(false, std::slice::from_ref(&a)).unwrap();
        let s2 = store.start(false, std::slice::from_ref(&a)).unwrap();
        (s1, s2)
    };
    // Two open sessions and one stored copy of `a` are read back.
    let store = SessionStore::open(&path, "/r4".into(), 600, 4096)
        .unwrap()
        .with_global_limits(2, bytes + bytes / 2);
    assert!(matches!(
        store.start(false, &[]),
        Err(SessionError::StoreFull)
    ));
    assert!(matches!(
        store.raw_snapshot(&s1, std::slice::from_ref(&b)),
        Err(SessionError::StoreFull)
    ));
    store.end(&s2).unwrap();
    let s3 = store.start(false, std::slice::from_ref(&a)).unwrap();
    assert!(store.check(&s3).is_ok());
    assert!(matches!(
        store.start(false, &[]),
        Err(SessionError::StoreFull)
    ));
}

#[test]
fn global_session_count_and_total_bytes_limits_reject_and_reclaim_on_expire() {
    for disk_backed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = if disk_backed {
            dir.path().join("sessions.sqlite")
        } else {
            std::path::PathBuf::from(":memory:")
        };
        // Max 2 active sessions, max 320 total unique bytes across all active sessions.
        let store = SessionStore::open(&path, "/r4".into(), 60, 1024)
            .unwrap()
            .with_global_limits(2, 320);
        let a = resource("urn:example:a", "Alpha");
        let b = resource("urn:example:b", "Beta");
        let c = resource("urn:example:c", "Gamma");
        let s1 = store.start(false, std::slice::from_ref(&a)).unwrap();
        let s2 = store.start(false, std::slice::from_ref(&b)).unwrap();
        // 3rd active session refused by max_sessions.
        assert!(matches!(
            store.start(false, std::slice::from_ref(&c)),
            Err(SessionError::StoreFull)
        ));
        // Expiring s1 frees room automatically on the next start retry.
        store.set_touched_for_test(&s1, now_secs() - 120);
        let s3 = store.start(false, std::slice::from_ref(&c)).unwrap();
        assert!(matches!(store.check(&s1), Err(SessionError::Expired)));

        // Now test total unique byte cap: each small resource is ~109 bytes; s2+s3 hold ~217
        // bytes. Merging a brand-new ~186-byte resource into s3 pushes total to ~403 > 320 ->
        // StoreFull.
        let big = resource("urn:example:big", &"X".repeat(80));
        let err = store.raw_snapshot(&s3, std::slice::from_ref(&big));
        assert!(matches!(err, Err(SessionError::StoreFull)));
        // Ending s2 frees its unique bytes (~108 B), leaving ~295 <= 320 -> succeeds.
        store.end(&s2).unwrap();
        assert!(store.raw_snapshot(&s3, &[big]).is_ok());
        store.fuzz_assert_invariants();
    }
}

#[test]
fn revert_upload_in_same_batch_is_noop_and_preserves_revision() {
    for disk_backed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = if disk_backed {
            dir.path().join("sessions.sqlite")
        } else {
            std::path::PathBuf::from(":memory:")
        };
        let store = SessionStore::open(&path, "/r4".into(), 60, 4096).unwrap();
        let a1 = resource("urn:example:a", "Original");
        let a2 = resource("urn:example:a", "Temporary");
        let id = store.start(false, std::slice::from_ref(&a1)).unwrap();
        let rev_before = store.state.read().unwrap().sessions[&id].revision;
        // Upload a2 then revert to a1 in the same call -> net no-op.
        let snap = store.raw_snapshot(&id, &[a2, a1.clone()]).unwrap();
        assert_eq!(snap.resources, vec![a1]);
        let rev_after = store.state.read().unwrap().sessions[&id].revision;
        assert_eq!(
            rev_before, rev_after,
            "net no-op revert must not bump revision (disk: {disk_backed})"
        );
        store.fuzz_assert_invariants();
    }
}

#[test]
fn disk_prune_enforces_max_tombstones_including_newly_expired() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions.sqlite");
    let store = SessionStore::open(&path, "/r4".into(), 60, 4096)
        .unwrap()
        .with_global_limits(2, 0);
    // Create 2 sessions, backdate them so they expire, and verify prune keeps invariants.
    let r1 = resource("urn:example:r1", "One");
    let r2 = resource("urn:example:r2", "Two");
    let s1 = store.start(false, &[r1]).unwrap();
    let s2 = store.start(false, &[r2]).unwrap();
    store.fuzz_set_touched(&s1, 0);
    store.fuzz_set_touched(&s2, 0);
    store.prune().unwrap();
    store.fuzz_assert_invariants();
    assert!(matches!(store.check(&s1), Err(SessionError::Expired)));
    assert!(matches!(store.check(&s2), Err(SessionError::Expired)));
}

#[test]
fn default_config_caps_tombstones_in_memory_and_on_disk() {
    for disk_backed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = if disk_backed {
            dir.path().join("sessions.sqlite")
        } else {
            std::path::PathBuf::from(":memory:")
        };
        // Default config has `max_sessions == 0` (unlimited open sessions), yet
        // `max_tombstones()` must still be bounded.
        let mut store = SessionStore::open(&path, "/r4".into(), 60, 4096).unwrap();
        assert_eq!(store.limits.max_sessions, 0);
        assert_eq!(store.limits.max_tombstones(), DEFAULT_MAX_TOMBSTONES);
        // Override tombstone cap to a small value to test both `prune()` and high-churn `end()`.
        store.limits.max_tombstones_override = 8;

        let r = resource("urn:example:churn", "Churn");
        for _ in 0..25 {
            let id = store.start(false, std::slice::from_ref(&r)).unwrap();
            store.end(&id).unwrap();
        }
        // Amortized pruning inside `end()` already keeps tombstones bounded near the cap.
        let before_prune = store.state.read().unwrap().sessions.len();
        assert!(
            before_prune <= 12,
            "high-churn end() must cap tombstones even before explicit prune (got {before_prune}, disk={disk_backed})"
        );
        store.prune().unwrap();
        let after_prune = store.state.read().unwrap().sessions.len();
        assert!(
            after_prune <= 8,
            "prune() must enforce tombstone cap <= 8 (got {after_prune}, disk={disk_backed})"
        );
        store.fuzz_assert_invariants();
    }
}

#[test]
fn disk_reader_pool_is_query_only_and_serves_concurrent_readers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions.sqlite");
    let store = SessionStore::open(&path, "/r4".into(), 60, 4096).unwrap();
    let r = resource("urn:example:pool", "Pooled");
    let _id = store.start(false, &[r]).unwrap();
    let disk = store.disk.as_ref().expect("disk backend");

    // Hold two concurrent readers simultaneously to verify pool opens >1 connection.
    let r1 = disk.readers.take().unwrap();
    let r2 = disk.readers.take().unwrap();
    let query_only: i64 = r1
        .query_row("PRAGMA query_only;", [], |row| row.get(0))
        .unwrap();
    assert_eq!(query_only, 1, "reader connection must have query_only=ON");
    // Attempted write on reader connection must be rejected by SQLite.
    assert!(
        r2.execute("DELETE FROM sessions", []).is_err(),
        "read-only pooled reader must reject writes"
    );
    drop(r1);
    drop(r2);
}

#[test]
fn four_scopes_share_single_disk_backend_and_write_concurrently() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.sqlite");
    let scopes = ["/r3", "/r4", "/r5", "/r6"];
    let stores: Vec<Arc<SessionStore>> = scopes
        .iter()
        .map(|s| Arc::new(SessionStore::open(&db, (*s).into(), 1800, 1 << 20).unwrap()))
        .collect();

    // All four scopes on the same SQLite file must share one DiskBackend (one write queue + conn).
    let first_disk = stores[0].disk.as_ref().expect("disk backend");
    for store in &stores[1..] {
        assert!(
            Arc::ptr_eq(first_disk, store.disk.as_ref().expect("disk backend")),
            "all scopes on the same session_db must share a single DiskBackend"
        );
    }

    let shared = resource("urn:example:shared:4way", "SharedAcrossScopes");
    let mut handles = Vec::new();
    for (scope_idx, store) in stores.iter().enumerate() {
        for worker in 0..4usize {
            let store = Arc::clone(store);
            let other = Arc::clone(&stores[(scope_idx + 1) % stores.len()]);
            let shared = shared.clone();
            handles.push(std::thread::spawn(move || {
                let id = store.start(false, std::slice::from_ref(&shared)).unwrap();
                assert!(matches!(other.check(&id), Err(SessionError::Unknown)));
                let mut expected_count = 1usize;
                for i in 0..25usize {
                    let unique = resource(
                        &format!("urn:example:s{scope_idx}:w{worker}:{i}"),
                        &"v".repeat(256),
                    );
                    let snap = store.raw_snapshot(&id, &[unique]).unwrap();
                    expected_count += 1;
                    assert_eq!(snap.resources.len(), expected_count);
                    if i % 10 == 9 {
                        store.prune().unwrap();
                    }
                }
                (scope_idx, id, expected_count)
            }));
        }
    }

    let mut created = Vec::new();
    for h in handles {
        created.push(h.join().unwrap());
    }
    for store in &stores {
        store.fuzz_assert_invariants();
    }
    drop(stores);

    // Reopen all four scopes from disk and verify every session persisted in its own scope.
    let reopened: Vec<SessionStore> = scopes
        .iter()
        .map(|s| SessionStore::open(&db, (*s).into(), 1800, 1 << 20).unwrap())
        .collect();
    for (scope_idx, id, expected_count) in created {
        let snap = reopened[scope_idx].raw_snapshot(&id, &[]).unwrap();
        assert_eq!(snap.resources.len(), expected_count);
        assert_eq!(snap.resources[0], shared);
        let other = &reopened[(scope_idx + 1) % reopened.len()];
        assert!(matches!(other.check(&id), Err(SessionError::Unknown)));
    }
}

#[test]
fn external_write_lock_returns_busy_not_storage_error() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.sqlite");
    let store = SessionStore::open(&db, "/r4".into(), 60, 4096).unwrap();

    // Shorten busy_timeout on the test store's write connection so the test finishes quickly.
    {
        let disk = store.disk.as_ref().expect("disk backend");
        disk.conn
            .lock()
            .unwrap()
            .busy_timeout(std::time::Duration::from_millis(50))
            .unwrap();
    }

    let external = rusqlite::Connection::open(&db).unwrap();
    external.execute_batch("BEGIN IMMEDIATE;").unwrap();

    let r = resource("urn:example:locked", "Locked");
    let err = store.start(false, std::slice::from_ref(&r)).unwrap_err();
    assert!(
        matches!(err, SessionError::Busy(_)),
        "external SQLite lock must surface as retryable SessionError::Busy, got {err:?}"
    );

    external.execute_batch("ROLLBACK;").unwrap();
    let id = store.start(false, &[r]).unwrap();
    assert_eq!(store.check(&id).unwrap().resources, 1);
}
