//! `$closure` (task 151), as FHIRsmith answers it with `modules.tx.closure` on
//! (tx/workers/closure.js): a table made, added to, resynchronised, disposed of and reset;
//! its entries those `$subsumes` gives, for an installed edition and for a code system
//! resource; every limit; the per-table queue; retention; and over HTTP, the switch, the
//! capability statements, GET, the tables surviving a restart and concurrent adds.
use crate::common::synthetic_snomed as synthetic;
use fhirsmith_next::{
    Catalog, EditionOverrides,
    closure::{Closure, Settings},
    engine::execute,
    release::Release,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use synthetic::{ROOTS, SCT, TOP, build, code};

const NARROWER: &str = "source-is-narrower-than-target";

/// The invented SNOMED CT edition, with links that give each concept of a root's range
/// that root as a parent (the stored sets are the closure of the links, as in a real
/// edition), and every root sitting under the top concept.
fn edition(dir: &Path) -> PathBuf {
    let path = dir.join("sct.db");
    build(&path);
    let mut db = rusqlite::Connection::open(&path).unwrap();
    let tx = db.transaction().unwrap();
    let mut seq = 1_000_000;
    let mut link = tx
        .prepare("INSERT OR IGNORE INTO link VALUES(?,1,0,?,1,?)")
        .unwrap();
    for (root, range) in ROOTS {
        for id in range {
            link.execute(rusqlite::params![id, root, seq]).unwrap();
            seq += 1;
        }
    }
    drop(link);
    tx.commit().unwrap();
    path
}

fn catalog(edition: &Path) -> Arc<Catalog> {
    Arc::new(
        Catalog::load_editions(
            vec![(edition.to_path_buf(), EditionOverrides::default())],
            vec![],
            None,
        )
        .unwrap(),
    )
}

/// A code system resource with two parents for some concepts, case-insensitive codes.
fn tree() -> Value {
    json!({"resourceType":"CodeSystem","url":"urn:test:tree","version":"1","status":"active",
        "content":"complete","hierarchyMeaning":"is-a","caseSensitive":false,
        "property":[{"code":"parent","uri":"http://hl7.org/fhir/concept-properties#parent","type":"code"}],
        "concept":[
            {"code":"root","display":"Root","concept":[
                {"code":"a","display":"A","concept":[{"code":"a1","display":"A one"},{"code":"ab","display":"A and B"}]},
                {"code":"b","display":"B"},{"code":"plain"}]},
            {"code":"x","display":"X","property":[{"code":"parent","valueCode":"b"}]},
            {"code":"ab2","display":"Under ab","property":[{"code":"parent","valueCode":"ab"}]}]})
}

fn name(n: &str) -> Value {
    json!({"name":"name","valueString":n})
}
fn sct(id: u32) -> Value {
    json!({"name":"concept","valueCoding":{"system":SCT,"code":code(id)}})
}
fn coding(system: &str, code: &str) -> Value {
    json!({"name":"concept","valueCoding":{"system":system,"code":code}})
}
fn version(v: &str) -> Value {
    json!({"name":"version","valueString":v})
}
fn flag(n: &str) -> Value {
    json!({"name":n,"valueBoolean":true})
}

fn open(dir: &Path, settings: Settings) -> Closure {
    Closure::open(settings, &dir.join("closure.db")).unwrap()
}

fn run(
    closure: &Closure,
    catalog: &Arc<Catalog>,
    release: Release,
    parameter: Vec<Value>,
) -> Result<Value, (u16, String, String)> {
    let payload = json!({"resourceType":"Parameters","parameter":parameter});
    closure
        .read(&payload)
        .and_then(|call| closure.run(catalog, call, release, None))
        .map_err(|e| {
            let outcome = e.outcome();
            let id = outcome["issue"][0]["extension"][0]["valueString"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            (e.status, id, e.message)
        })
}

/// The entries of a ConceptMap as (source, target, relationship or equivalence), in order.
fn entries(cm: &Value) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for g in cm["group"].as_array().into_iter().flatten() {
        for e in g["element"].as_array().unwrap() {
            for t in e["target"].as_array().unwrap() {
                let r = t.get("relationship").or(t.get("equivalence")).unwrap();
                out.push((
                    e["code"].as_str().unwrap().to_owned(),
                    t["code"].as_str().unwrap().to_owned(),
                    r.as_str().unwrap().to_owned(),
                ));
            }
        }
    }
    out
}

fn e(s: u32, t: u32) -> (String, String, String) {
    (code(s), code(t), NARROWER.to_owned())
}

#[test]
fn a_table_is_made_added_to_resynchronised_and_disposed() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = catalog(&edition(dir.path()));
    let closure = open(dir.path(), Settings::default());
    let r5 = |p| run(&closure, &catalog, Release::R5, p);
    let made = r5(vec![name("t")]).unwrap();
    assert_eq!(made["version"], "0");
    assert_eq!(made["title"], "Closure table t");
    assert!(made.get("group").is_none());
    assert_eq!(r5(vec![name("t")]).unwrap_err().1, "CLOSURE_TABLE_EXISTS");
    assert_eq!(r5(vec![name("t")]).unwrap_err().0, 409);
    // one concept: nothing to relate it to
    let one = r5(vec![name("t"), sct(101)]).unwrap();
    assert_eq!(
        (one["version"].clone(), one.get("group")),
        (json!("1"), None)
    );
    // a child of it, one that is not, and one in another root
    let more = r5(vec![name("t"), sct(10_005), sct(19_000), sct(50_002)]).unwrap();
    assert_eq!(more["version"], "2");
    assert_eq!(entries(&more), vec![e(10_005, 101)]);
    // an ancestor of all of them: each is narrower than it
    let top = r5(vec![name("t"), sct(TOP)]).unwrap();
    let mut want = vec![e(101, TOP), e(10_005, TOP), e(19_000, TOP), e(50_002, TOP)];
    want.sort();
    let mut got = entries(&top);
    got.sort();
    assert_eq!(got, want);
    // a concept already there: the version does not move
    let again = r5(vec![name("t"), sct(10_005)]).unwrap();
    assert_eq!(
        (again["version"].clone(), again.get("group")),
        (json!("3"), None)
    );
    // resync: everything after the version named, at the table's version
    for (from, count) in [("0", 5), ("1", 5), ("2", 4), ("3", 0)] {
        let r = r5(vec![name("t"), version(from)]).unwrap();
        assert_eq!(r["version"], "3");
        assert_eq!(entries(&r).len(), count, "resync from {from}");
    }
    for bad in ["4", "-1", "x", "1111111111111111"] {
        let error = r5(vec![name("t"), version(bad)]).unwrap_err();
        assert_eq!(
            (error.0, error.1.as_str()),
            (400, "CLOSURE_VERSION_INVALID"),
            "{bad}"
        );
    }
    // R4: the equivalence the R4 operation names, and no relationship
    let r4 = run(
        &closure,
        &catalog,
        Release::R4,
        vec![name("t"), version("2")],
    )
    .unwrap();
    let target = &r4["group"][0]["element"][0]["target"][0];
    assert_eq!(target["equivalence"], "subsumes");
    assert!(target.get("relationship").is_none());
    // the response's order: elements by code, targets by code
    let full = r5(vec![name("t"), version("0")]).unwrap();
    let codes: Vec<String> = entries(&full)
        .into_iter()
        .map(|(s, t, _)| format!("{s}>{t}"))
        .collect();
    let mut sorted = codes.clone();
    sorted.sort();
    assert_eq!(codes, sorted);
    // an unknown code fails the whole call: nothing added
    let unknown = r5(vec![name("t"), sct(TOP + 7), coding(SCT, "123")]).unwrap_err();
    assert_eq!(
        (unknown.0, unknown.1.as_str()),
        (404, "Unknown_Code_in_Version_SCT")
    );
    let none = r5(vec![name("t"), coding("urn:test:none", "a")]).unwrap_err();
    assert_eq!((none.0, none.1.as_str()), (422, "UNKNOWN_CODESYSTEM_EXP"));
    assert_eq!(r5(vec![name("t"), version("0")]).unwrap()["version"], "3");
    // bad combinations
    for (p, id) in [
        (
            vec![name("t"), sct(101), version("0")],
            "CLOSURE_CONCEPT_AND_VERSION",
        ),
        (
            vec![name("t"), flag("reset"), version("0")],
            "CLOSURE_RESET_AND_VERSION",
        ),
        (
            vec![name("t"), flag("dispose"), sct(101)],
            "CLOSURE_DISPOSE_NOT_ALONE",
        ),
        (
            vec![
                name("t"),
                json!({"name":"tx-resource","resource":tree()}),
                sct(101),
            ],
            "CLOSURE_CONFIG_NOT_ALLOWED",
        ),
        (vec![name("u"), sct(101)], "CLOSURE_TABLE_UNKNOWN"),
        (vec![sct(101)], "CLOSURE_NAME_REQUIRED"),
        (vec![name("a b")], "CLOSURE_NAME_INVALID"),
        (vec![name(&"n".repeat(65))], "CLOSURE_NAME_INVALID"),
        (
            vec![
                name("t"),
                json!({"name":"concept","valueCoding":{"code":"a"}}),
            ],
            "CLOSURE_CONCEPT_INVALID",
        ),
    ] {
        assert_eq!(r5(p).unwrap_err().1, id);
    }
    assert!(r5(vec![name(&"n".repeat(64))]).is_ok());
    // dispose: the table is gone, and disposing of it again is fine
    assert_eq!(
        r5(vec![name("t"), flag("dispose")]).unwrap()["version"],
        "0"
    );
    assert_eq!(
        r5(vec![name("t"), version("0")]).unwrap_err().1,
        "CLOSURE_TABLE_UNKNOWN"
    );
    assert!(r5(vec![name("t"), flag("dispose")]).is_ok());
    // reset with concepts: a new table with them in it
    let reset = r5(vec![name("t"), flag("reset"), sct(101), sct(10_005)]).unwrap();
    assert_eq!(
        (reset["version"].clone(), entries(&reset)),
        (json!("1"), vec![e(10_005, 101)])
    );
}

/// Every pair of concepts in a table is related exactly as `$subsumes` relates it, however
/// the concepts are added, for an installed edition and a code system resource.
#[test]
fn entries_are_what_subsumes_gives() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = catalog(&edition(dir.path()));
    let closure = open(dir.path(), Settings::default());
    let ids = [
        TOP, 101, 102, 104, 105, 10_001, 14_094, 14_095, 14_096, 18_000, 19_001, 50_002, 58_191,
        60_999, 61_100,
    ];
    let tree_codes = ["root", "a", "a1", "ab", "b", "plain", "x", "ab2"];
    let subsumes = |system: &str, a: &str, b: &str, resources: Vec<Value>| {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"system","valueUri":system},{"name":"codeA","valueCode":a},{"name":"codeB","valueCode":b}]});
        execute(&catalog.view(resources, &p), "CodeSystem", "subsumes", &p).unwrap()["parameter"][0]
            ["valueCode"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let mut expected = Vec::new();
    for (i, a) in ids.iter().enumerate() {
        for b in &ids[..i] {
            match subsumes(SCT, &code(*a), &code(*b), vec![]).as_str() {
                "subsumes" => expected.push(e(*b, *a)),
                "subsumed-by" => expected.push(e(*a, *b)),
                _ => {}
            }
        }
    }
    for (i, a) in tree_codes.iter().enumerate() {
        for b in &tree_codes[..i] {
            let narrower = |s: &str, t: &str| (s.to_owned(), t.to_owned(), NARROWER.to_owned());
            match subsumes("urn:test:tree", a, b, vec![tree()]).as_str() {
                "subsumes" => expected.push(narrower(b, a)),
                "subsumed-by" => expected.push(narrower(a, b)),
                _ => {}
            }
        }
    }
    expected.sort();
    assert!(expected.len() > 20, "{expected:?}");
    // in order, in reverse, one at a time and all at once
    let orders: Vec<Vec<usize>> = vec![
        (0..ids.len()).collect(),
        (0..ids.len()).rev().collect(),
        vec![7, 0, 12, 3, 9, 1, 14, 5, 11, 2, 8, 13, 4, 10, 6],
    ];
    for (n, order) in orders.iter().enumerate() {
        for batch in [1, 4, ids.len()] {
            let table = format!("t{n}-{batch}");
            let tree_resource = json!({"name":"tx-resource","resource":tree()});
            run(
                &closure,
                &catalog,
                Release::R5,
                vec![name(&table), tree_resource],
            )
            .unwrap();
            let mut all: Vec<Value> = order.iter().map(|&i| sct(ids[i])).collect();
            let mut tree: Vec<Value> = tree_codes
                .iter()
                .map(|c| coding("urn:test:tree", c))
                .collect();
            if n == 1 {
                tree.reverse();
            }
            all.extend(tree);
            for chunk in all.chunks(batch) {
                let mut p = vec![name(&table)];
                p.extend(chunk.iter().cloned());
                run(&closure, &catalog, Release::R5, p).unwrap();
            }
            let mut got = entries(
                &run(
                    &closure,
                    &catalog,
                    Release::R5,
                    vec![name(&table), version("0")],
                )
                .unwrap(),
            );
            got.sort();
            assert_eq!(got, expected, "order {n}, batches of {batch}");
        }
    }
}

#[test]
fn every_limit_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = catalog(&edition(dir.path()));
    let closure = open(
        dir.path(),
        Settings {
            max_tables: 2,
            max_concepts_per_table: 6,
            max_concepts_per_request: 3,
            max_entries_per_table: 4,
            max_entries_per_request: 3,
            max_config_size: 2000,
            ..Settings::default()
        },
    );
    let go = |p| run(&closure, &catalog, Release::R4, p);
    let fails = |p, status, id: &str| {
        let error = go(p).unwrap_err();
        assert_eq!((error.0, error.1.as_str()), (status, id), "{}", error.2);
    };
    go(vec![name("a")]).unwrap();
    go(vec![name("b")]).unwrap();
    fails(vec![name("c")], 422, "CLOSURE_TOO_MANY_TABLES");
    // (a table that is there may be reset)
    go(vec![name("b"), flag("reset")]).unwrap();
    fails(
        vec![name("a"), sct(1), sct(101), sct(10_001), sct(10_002)],
        422,
        "CLOSURE_TOO_MANY_REQUEST_CONCEPTS",
    );
    go(vec![name("a"), sct(TOP), sct(101)]).unwrap();
    go(vec![name("a"), sct(102)]).unwrap();
    go(vec![name("a"), sct(103)]).unwrap();
    // under all four: more entries than a request may add
    fails(
        vec![name("a"), sct(10_001)],
        422,
        "CLOSURE_TOO_MANY_ENTRIES",
    );
    go(vec![name("a"), sct(104)]).unwrap();
    // four entries now, the most the table holds
    fails(vec![name("a"), sct(105)], 422, "CLOSURE_TOO_MANY_ENTRIES");
    assert_eq!(
        entries(&go(vec![name("a"), version("0")]).unwrap()).len(),
        4
    );
    go(vec![name("b"), sct(50_002), sct(61_100), sct(61_101)]).unwrap();
    go(vec![name("b"), sct(61_102), sct(61_103), sct(61_104)]).unwrap();
    fails(
        vec![name("b"), sct(61_105)],
        422,
        "CLOSURE_TOO_MANY_CONCEPTS",
    );
    // a concept already there is not one more
    go(vec![name("b"), sct(61_100)]).unwrap();
    let big = json!({"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"urn:big",
        "content":"complete","status":"active","description":"x".repeat(2000)}});
    fails(
        vec![name("b"), flag("reset"), big],
        422,
        "CLOSURE_CONFIG_TOO_LARGE",
    );
    go(vec![
        name("b"),
        flag("reset"),
        json!({"name":"tx-resource","resource":tree()}),
    ])
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_call_at_a_time_on_a_table_with_a_bounded_queue_and_wait() {
    let dir = tempfile::tempdir().unwrap();
    let closure = Arc::new(open(
        dir.path(),
        Settings {
            max_queue: 2,
            lock_timeout: 1,
            ..Settings::default()
        },
    ));
    let held = closure.lock("t").await.unwrap();
    // another table is not held up
    drop(closure.lock("other").await.unwrap());
    let waiting = {
        let closure = closure.clone();
        tokio::spawn(async move {
            let at = std::time::Instant::now();
            let got = closure.lock("t").await.map(drop);
            (got.map_err(|e| e.status), at.elapsed())
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    // the holder and one waiter: the queue is full
    let full = closure.lock("t").await.err().unwrap();
    assert_eq!(full.status, 429);
    assert!(full.outcome().to_string().contains("CLOSURE_TABLE_BUSY"));
    let (got, waited) = waiting.await.unwrap();
    assert_eq!(got, Err(429), "the wait is bounded");
    assert!(
        waited >= std::time::Duration::from_millis(900),
        "{waited:?}"
    );
    // the waiter that gave up left the queue; once released the table is free
    drop(held);
    let next = closure.lock("t").await.unwrap();
    let after = {
        let closure = closure.clone();
        tokio::spawn(async move { closure.lock("t").await.map(drop).map_err(|e| e.status) })
    };
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    drop(next);
    assert_eq!(after.await.unwrap(), Ok(()));
}

#[test]
fn tables_unused_for_the_retention_days_are_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = catalog(&edition(dir.path()));
    let keep = Settings {
        retention_days: 3,
        ..Settings::default()
    };
    let closure = open(dir.path(), keep);
    for t in ["old", "used", "new"] {
        run(&closure, &catalog, Release::R4, vec![name(t)]).unwrap();
        run(
            &closure,
            &catalog,
            Release::R4,
            vec![name(t), sct(101), sct(10_001)],
        )
        .unwrap();
    }
    let db = rusqlite::Connection::open(dir.path().join("closure.db")).unwrap();
    let days_ago = |d: i64| chrono::Utc::now().timestamp_millis() - d * 86_400_000;
    db.execute(
        "UPDATE closure_table SET last_used = ? WHERE name IN ('old', 'used')",
        [days_ago(4)],
    )
    .unwrap();
    // a resync is a use
    run(
        &closure,
        &catalog,
        Release::R4,
        vec![name("used"), version("0")],
    )
    .unwrap();
    assert_eq!(closure.prune().unwrap(), vec!["old".to_owned()]);
    assert_eq!(
        run(
            &closure,
            &catalog,
            Release::R4,
            vec![name("old"), version("0")]
        )
        .unwrap_err()
        .1,
        "CLOSURE_TABLE_UNKNOWN"
    );
    let totals = closure.totals().unwrap();
    assert_eq!(
        (
            totals["tables"].clone(),
            totals["concepts"].clone(),
            totals["entries"].clone()
        ),
        (json!(2), json!(4), json!(2))
    );
    assert_eq!(totals["retentionDays"], 3);
    // no retention: nothing is ever dropped
    db.execute("UPDATE closure_table SET last_used = 0", [])
        .unwrap();
    let forever = open(dir.path(), Settings::default());
    assert!(forever.prune().unwrap().is_empty());
}

struct Server(crate::common::server::TestServer);
impl Server {
    fn start(manifest: &Path) -> Self {
        Self(crate::common::server::TestServer::start(manifest))
    }
    fn send(&self, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
        let payload = body.map(|b| serde_json::to_vec(b).unwrap());
        let body_arg = if method == "POST" {
            Some(("application/fhir+json", payload.as_deref().unwrap_or(&[])))
        } else {
            None
        };
        let (status, _, bytes) =
            self.0
                .send_raw(method, path, &[("X-Cache-Id", "not-a-cache")], body_arg);
        (status, serde_json::from_slice(&bytes).unwrap())
    }
    fn closure(&self, release: &str, parameter: Vec<Value>) -> (u16, Value) {
        let body = json!({"resourceType":"Parameters","parameter":parameter});
        self.send("POST", &format!("/{release}/$closure"), Some(&body))
    }
}

fn manifest(dir: &Path, edition: &Path, closure: Value) -> PathBuf {
    let path = dir.join("manifest.json");
    std::fs::write(
        &path,
        serde_json::to_vec(
            &json!({"listen":"127.0.0.1:0","session_db":"state/sessions.sqlite",
            "editions":[edition],"closure":closure}),
        )
        .unwrap(),
    )
    .unwrap();
    path
}

#[test]
fn over_http_the_switch_the_statements_get_and_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let edition = edition(dir.path());
    // off: 501, and the statements do not list it
    {
        let server = Server::start(&manifest(dir.path(), &edition, json!({})));
        let (status, outcome) = server.closure("r4", vec![name("t")]);
        assert_eq!(status, 501, "{outcome}");
        let (_, metadata) = server.send("GET", "/r4/metadata", None);
        assert!(!metadata.to_string().contains("ConceptMap-closure"));
        let (_, tc) = server.send("GET", "/r5/metadata?mode=terminology", None);
        assert!(tc.get("closure").is_none());
    }
    assert!(!dir.path().join("state/closure.db").exists());
    let on = manifest(dir.path(), &edition, json!({"enabled": true}));
    let resynced = {
        let server = Server::start(&on);
        let (_, metadata) = server.send("GET", "/r4/metadata", None);
        let operations = &metadata["rest"][0]["operation"];
        assert_eq!(
            operations[0],
            json!({"name":"closure","definition":"http://hl7.org/fhir/OperationDefinition/ConceptMap-closure"})
        );
        let (_, tc) = server.send("GET", "/r5/metadata?mode=terminology", None);
        assert_eq!(tc["closure"], json!({"translation": false}));
        let (status, outcome) = server.send("GET", "/r4/$closure?name=t", None);
        assert_eq!(status, 405);
        assert_eq!(
            outcome["issue"][0]["extension"][0]["valueString"],
            "CLOSURE_POST_ONLY"
        );
        // (the cache-id header names no cache: it is not read)
        assert_eq!(server.closure("r4", vec![name("t")]).0, 200);
        let (status, added) =
            server.closure("r4", vec![name("t"), sct(101), sct(10_001), sct(TOP)]);
        assert_eq!(status, 200, "{added}");
        // the same table from R5
        let (_, r5) = server.closure("r5", vec![name("t"), version("0")]);
        assert_eq!(
            r5["group"][0]["element"][0]["target"][0]["relationship"],
            NARROWER
        );
        let (_, totals) = server.send("GET", "/metrics/closure", None);
        assert_eq!(
            (totals["tables"].clone(), totals["entries"].clone()),
            (json!(1), json!(3))
        );
        r5
    };
    assert!(dir.path().join("state/closure.db").exists());
    let server = Server::start(&on);
    let (status, again) = server.closure("r5", vec![name("t"), version("0")]);
    assert_eq!(status, 200);
    let strip = |mut v: Value| {
        v.as_object_mut().unwrap().remove("date");
        v
    };
    assert_eq!(strip(again), strip(resynced));
    assert_eq!(server.closure("r4", vec![name("t")]).0, 409);
    let (_, more) = server.closure("r4", vec![name("t"), sct(10_002)]);
    assert_eq!(more["version"], "2");
}

/// Adds sent at once to one table: each waits its turn, none is lost, and the table is the
/// one the same adds make one after the other.
#[test]
fn concurrent_adds_to_one_table() {
    let dir = tempfile::tempdir().unwrap();
    let edition = edition(dir.path());
    let server = Arc::new(Server::start(&manifest(
        dir.path(),
        &edition,
        json!({"enabled": true, "max_queue": 0}),
    )));
    let ids: Vec<u32> = vec![
        TOP, 101, 102, 103, 104, 10_001, 10_002, 14_095, 14_096, 18_000, 50_002, 58_191, 105, 107,
        109, 60_000,
    ];
    for t in ["serial", "parallel"] {
        assert_eq!(server.closure("r4", vec![name(t)]).0, 200);
    }
    for id in &ids {
        assert_eq!(server.closure("r4", vec![name("serial"), sct(*id)]).0, 200);
    }
    let threads: Vec<_> = ids
        .iter()
        .map(|&id| {
            let server = server.clone();
            std::thread::spawn(move || server.closure("r5", vec![name("parallel"), sct(id)]).0)
        })
        .collect();
    for t in threads {
        assert_eq!(t.join().unwrap(), 200);
    }
    let (_, serial) = server.closure("r4", vec![name("serial"), version("0")]);
    let (_, parallel) = server.closure("r4", vec![name("parallel"), version("0")]);
    assert_eq!(parallel["version"], ids.len().to_string());
    assert_eq!(entries(&parallel), entries(&serial));
    assert!(entries(&serial).len() > 20);
}

/// A code system resource whose hierarchy is not is-a relates none of its concepts: nothing
/// subsumes anything in it (FHIRsmith main cs-cs.js `ancestorsOf`, 66b25c2e).
#[test]
fn a_hierarchy_that_is_not_is_a_relates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let closure = open(dir.path(), Settings::default());
    for (n, meaning) in ["is-a", "part-of", "grouped-by", "classified-with"]
        .into_iter()
        .enumerate()
    {
        let mut cs = tree();
        cs["hierarchyMeaning"] = meaning.into();
        let table = format!("t{n}");
        run(
            &closure,
            &catalog,
            Release::R5,
            vec![name(&table), json!({"name":"tx-resource","resource":cs})],
        )
        .unwrap();
        let added = run(
            &closure,
            &catalog,
            Release::R5,
            vec![
                name(&table),
                coding("urn:test:tree", "root"),
                coding("urn:test:tree", "a"),
                coding("urn:test:tree", "a1"),
            ],
        )
        .unwrap();
        assert_eq!(entries(&added).is_empty(), meaning != "is-a", "{meaning}");
    }
}

/// The displays of the concepts added are in the add's `displayLanguage`, from the code
/// system's designations (closure.js languageParams, upstream 3eccc57e); version rules that
/// conflict are refused when a concept is added (worker.js determineVersionBase).
#[test]
fn closure_displays_in_the_display_language_and_conflicting_versions() {
    let dir = tempfile::tempdir().unwrap();
    let edition = edition(dir.path());
    let server = Server::start(&manifest(dir.path(), &edition, json!({"enabled": true})));
    let cs = json!({"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"urn:cl",
        "version":"1","status":"active","content":"complete","language":"en",
        "hierarchyMeaning":"is-a","concept":[{"code":"a","display":"Apple",
            "designation":[{"language":"fr","value":"Pomme"}],
            "concept":[{"code":"b","display":"Braeburn",
                "designation":[{"language":"fr","value":"Braeburn (fr)"}]}]}]}});
    assert_eq!(server.closure("r4", vec![name("fr"), cs.clone()]).0, 200);
    let (status, map) = server.closure(
        "r4",
        vec![
            name("fr"),
            coding("urn:cl", "a"),
            coding("urn:cl", "b"),
            json!({"name":"displayLanguage","valueCode":"fr"}),
        ],
    );
    assert_eq!(status, 200, "{map}");
    let element = &map["group"][0]["element"][0];
    assert_eq!(element["display"], "Braeburn (fr)");
    assert_eq!(element["target"][0]["display"], "Pomme");
    let rule = |v: &str| json!({"name":"system-version","valueUri":format!("urn:cl|{v}")});
    assert_eq!(
        server
            .closure("r4", vec![name("conflict"), rule("1"), rule("2"), cs])
            .0,
        200
    );
    let (status, outcome) = server.closure("r4", vec![name("conflict"), coding("urn:cl", "a")]);
    assert_eq!(status, 400, "{outcome}");
    assert_eq!(
        outcome["issue"][0]["extension"][0]["valueString"],
        "SYSTEM_VERSION_MULTIPLE_DEFAULT"
    );
}
