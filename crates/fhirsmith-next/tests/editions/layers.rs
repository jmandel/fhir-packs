//! Persistence, query semantics and visibility of FHIR supplement indexes.
use crate::common::editions as edition_files;
use fhirsmith_next::{Catalog, View};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Barrier},
};

const BASE: &str = "urn:test:base";
const PACK: &str = "urn:test:translations";
const V: &str = "1";
const N: usize = 1073;

fn code(n: usize) -> String {
    format!("C{n:04}")
}
fn base() -> Value {
    let rows = (0..=N)
        .map(|i| json!({"code":code(i),"display":format!("English baseline {i}")}))
        .collect::<Vec<_>>();
    json!({"resourceType":"CodeSystem","url":BASE,"version":V,"status":"active","content":"complete","language":"en","concept":rows})
}
fn pack(label: &str) -> Value {
    let rows=(0..N).map(|i|{
        let mut r=json!({"code":code(i),"designation":[
            {"language":"uz-Latn","value":format!("{label} {} son",i),"use":{"system":"urn:use","code":"preferredForLanguage"}},
            {"language":"en","value":format!("english kidney {i}")}]});
        if i%5==0{r["property"]=json!([
            {"code":"group","valueCode":"renal"},{"code":"group","valueCode":"clinic"},
            {"code":"count","valueInteger":17},{"code":"present","valueBoolean":true},
            {"code":"category","valueCoding":{"system":"urn:cat","code":"B","display":"Beta"}}
        ]);}
        r
    }).collect::<Vec<_>>();
    json!({"resourceType":"CodeSystem","url":PACK,"version":"2026","status":"active","content":"supplement","supplements":format!("{BASE}|{V}"),"language":"en",
        "property":[{"code":"group","type":"code"},{"code":"count","type":"integer"},{"code":"present","type":"boolean"},{"code":"category","type":"Coding"}],"concept":rows})
}
fn params(lang: &str) -> Value {
    json!({"resourceType":"Parameters","parameter":[{"name":"useSupplement","valueCanonical":format!("{PACK}|2026")},{"name":"displayLanguage","valueCode":lang}]})
}
fn f(k: &str, op: &str, v: &str) -> Value {
    json!({"property":k,"op":op,"value":v})
}
fn page(
    v: &View,
    filters: &[Value],
    q: Option<&str>,
    offset: usize,
    count: usize,
) -> (usize, Vec<String>) {
    let p = v
        .page(BASE, Some(V), filters, false, q, offset, count)
        .unwrap();
    (p.total, p.codes)
}
fn store(dir: &Path, resources: Vec<Value>) -> Arc<Catalog> {
    Arc::new(Catalog::load_with_indexes(vec![], resources, Some(dir)).unwrap())
}
fn files(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "sqlite"))
        .collect()
}

fn verify(v: &View, label: &str) {
    let row = v.lookup(BASE, Some(V), "C0000").unwrap().unwrap();
    assert_eq!(row["display"], format!("{label} 0 son"));
    assert_eq!(row["_usedSupplements"], json!([format!("{PACK}|2026")]));
    assert_eq!(
        row["property"],
        json!([
            {"code":"group","valueCode":"renal"},{"code":"group","valueCode":"clinic"},
            {"code":"count","valueInteger":17},{"code":"present","valueBoolean":true},
            {"code":"category","valueCoding":{"system":"urn:cat","code":"B","display":"Beta"}}
        ])
    );
    let expected = (0..N).filter(|i| i % 5 == 0).map(code).collect::<Vec<_>>();
    for predicate in [
        f("group", "=", "renal"),
        f("group", "in", "clinic,renal"),
        f("count", "=", "17"),
        f("present", "=", "true"),
        f("category", "=", "B"),
        f("group", "regex", "r.*"),
    ] {
        assert_eq!(
            page(v, &[predicate], None, 40, 11),
            (expected.len(), expected[40..51].to_vec())
        );
    }
    let negative = (0..=N)
        .filter(|i| i % 5 != 0 || *i == N)
        .map(code)
        .collect::<Vec<_>>();
    // A negative filter alone on a supplement property lists nothing (FHIRsmith refuses
    // the expansion, tx/workers/expand.js #supplementFilterConcepts); membership of one
    // code is still decided.
    for predicate in [f("group", "exists", "false"), f("group", "not-in", "renal")] {
        let refused = v.page(
            BASE,
            Some(V),
            std::slice::from_ref(&predicate),
            false,
            None,
            0,
            10,
        );
        assert_eq!(refused.err().map(|e| e.status), Some(422));
        for c in [code(0), code(1), negative[negative.len() - 1].clone()] {
            assert_eq!(
                v.matches(BASE, Some(V), &c, std::slice::from_ref(&predicate))
                    .unwrap(),
                negative.contains(&c),
                "{predicate} {c}"
            );
        }
    }
    for (offset, count) in [(0, 3), (11, 7), (N - 2, 7), (N, 1), (9, 0)] {
        assert_eq!(
            page(v, &[], Some(label), offset, count),
            (N, (offset..(offset + count).min(N)).map(code).collect())
        );
    }
    assert_eq!(page(v, &[], Some("kidney"), 0, 5), (0, vec![]));
    assert_eq!(
        page(v, &[f("group", "=", "renal")], Some("kidney"), 0, 5),
        (0, vec![])
    );
    // A text filter searches one language, as FHIRsmith (cs-api.js searchLanguage): the
    // requested one the supplement has, so the base code system's English names are not
    // searched.
    assert_eq!(page(v, &[], Some("English baseline"), 0, 3), (0, vec![]));
    assert_eq!(
        page(v, &[f("group", "=", "renal")], Some(label), 1, 3),
        (expected.len(), expected[1..4].to_vec())
    );
}

#[test]
fn immutable_installed_layer_reopens_and_preserves_typed_search_semantics() {
    let dir = tempfile::tempdir().unwrap();
    let base = base();
    let a = pack("buyrak");
    let catalog = store(dir.path(), vec![base.clone(), a.clone()]);
    let old = catalog.view(vec![], &params("uz"));
    verify(&old, "buyrak");
    let path = files(dir.path()).pop().unwrap();
    let old_time = std::fs::metadata(&path).unwrap().modified().unwrap();
    let old_bytes = std::fs::read(&path).unwrap();
    let reopened = store(dir.path(), vec![base.clone(), a]);
    verify(&reopened.view(vec![], &params("uz-Latn")), "buyrak");
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        old_time
    );
    assert_eq!(std::fs::read(&path).unwrap(), old_bytes);
    let b = pack("yangi");
    let changed = store(dir.path(), vec![base, b]);
    verify(&changed.view(vec![], &params("uz")), "yangi");
    assert_eq!(files(dir.path()).len(), 2);
    assert_eq!(std::fs::read(&path).unwrap(), old_bytes);
    assert_eq!(page(&old, &[], Some("yangi"), 0, 1), (0, vec![]));
}

#[test]
fn client_upload_reuse_preserves_private_snapshots_and_replacements() {
    let dir = tempfile::tempdir().unwrap();
    let b = base();
    let public_pack = pack("ommaviy");
    let private_pack = pack("maxfiy");
    let catalog = store(dir.path(), vec![b, public_pack]);

    let threads = std::thread::scope(|s| {
        let barrier = Arc::new(Barrier::new(6));
        let jobs = (0..6)
            .map(|_| {
                let c = catalog.clone();
                let barrier = barrier.clone();
                let input = &private_pack;
                s.spawn(move || {
                    barrier.wait();
                    c.index(input)
                })
            })
            .collect::<Vec<_>>();
        jobs.into_iter()
            .map(|j| j.join().unwrap())
            .collect::<Vec<_>>()
    });
    let idx = threads[0].clone();
    assert!(threads.iter().all(|a| Arc::ptr_eq(a, &idx)));
    let client = catalog.view_indexed(vec![idx.clone()], &params("uz"));
    verify(&client, "maxfiy");
    let public = catalog.view(vec![], &params("uz"));
    verify(&public, "ommaviy");
    assert_eq!(page(&public, &[], Some("maxfiy"), 0, 5), (0, vec![]));
    let replaced = catalog.view(vec![pack("almashtir")], &params("uz"));
    assert_eq!(page(&replaced, &[], Some("maxfiy"), 0, 5), (0, vec![]));
    assert_eq!(page(&client, &[], Some("maxfiy"), 0, 1), (N, vec![code(0)]));
    assert_eq!(files(dir.path()).len(), 1);
    let mut wrong = private_pack;
    wrong["supplements"] = json!(format!("{BASE}|2"));
    let other = catalog.view(vec![wrong], &params("uz"));
    assert_eq!(page(&other, &[], Some("maxfiy"), 0, 1), (0, vec![]));
}

#[test]
fn concurrent_first_install_publishes_one_complete_immutable_file() {
    let dir = tempfile::tempdir().unwrap();
    let r = pack("izlanish");
    std::thread::scope(|s| {
        let barrier = Arc::new(Barrier::new(4));
        let jobs = (0..4)
            .map(|_| {
                let path = dir.path().to_path_buf();
                let input = r.clone();
                let gate = barrier.clone();
                s.spawn(move || {
                    gate.wait();
                    store(&path, vec![input])
                })
            })
            .collect::<Vec<_>>();
        for job in jobs {
            drop(job.join().unwrap())
        }
    });
    let paths = files(dir.path());
    assert_eq!(paths.len(), 1);
    let db = rusqlite::Connection::open_with_flags(
        &paths[0],
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM facts", [], |r| r.get::<_, usize>(0))
            .unwrap(),
        N
    );
    assert_eq!(
        db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
    assert!(std::fs::read_dir(dir.path()).unwrap().all(|e| {
        !e.unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".building")
    }));
}

#[test]
fn shared_property_is_the_base_codes_own_when_the_base_declares_it() {
    // FHIRsmith evaluates a filter from the supplements only when the code system does not
    // do it itself (tx/workers/supplement-filters.js supplementFilter): a code system
    // resource does =, in, not-in, regex and exists on a property it declares (cs-cs.js
    // doesFilter; exists since FHIRsmith 4c4faac0), so the supplement's values of that
    // property are ignored.
    let dir = tempfile::tempdir().unwrap();
    let mut b = base();
    b["property"] = json!([{"code":"group","type":"code"}]);
    b["concept"][1]["property"] = json!([{"code":"group","valueCode":"renal"}]);
    b["concept"][2]["property"] = json!([{"code":"group","valueCode":"different"}]);
    b["concept"][5]["property"] = json!([{"code":"group","valueCode":"renal"}]);
    let catalog = store(dir.path(), vec![b, pack("buyrak")]);
    let v = catalog.view(vec![], &params("uz"));
    let (_, found) = page(&v, &[f("group", "=", "renal")], None, 0, N + 1);
    assert_eq!(found, [code(1), code(5)]);
    let (_, negative) = page(&v, &[f("group", "not-in", "renal")], None, 0, N + 1);
    assert!(negative.contains(&code(2)));
    // (cs-cs.js since 4c4faac0: a concept without any property passes not-in)
    assert!(negative.contains(&code(10)));
    assert!(!negative.contains(&code(1)) && !negative.contains(&code(5)));
    assert_eq!(negative.len(), N + 1 - 2);
    let (_, present) = page(&v, &[f("group", "exists", "true")], None, 0, N + 1);
    assert_eq!(present, [code(1), code(2), code(5)]);
    for i in [0, 1, 2, 5, 10, N] {
        assert_eq!(
            v.matches(BASE, Some(V), &code(i), &[f("group", "=", "renal")])
                .unwrap(),
            i == 1 || i == 5
        );
        assert_eq!(
            v.matches(BASE, Some(V), &code(i), &[f("group", "exists", "false")])
                .unwrap(),
            !matches!(i, 1 | 2 | 5)
        );
    }
}

#[test]
#[ignore = "requires the local pinned LOINC edition, Uzbek supplement and main379 oracle recording"]
fn installed_and_private_uzbek_pack_match_recorded_pages() {
    let root = edition_files::scratch_dir();
    let src: Value = serde_json::from_reader(
        std::fs::File::open(root.join("suppdisk/loinc-supplement-uz.json")).unwrap(),
    )
    .unwrap();
    let reference: Value = serde_json::from_reader(
        std::fs::File::open(root.join("engine-1116b/ts/main379.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(src["concept"].as_array().unwrap().len(), 24650);
    let ed = edition_files::fixtures_dir().join("loinc-2.83-ko.db");
    let dir = tempfile::tempdir().unwrap();
    let global = format!(
        "{}|{}",
        src["url"].as_str().unwrap(),
        src["version"].as_str().unwrap()
    );
    for installed in [true, false] {
        let resources = if installed { vec![src.clone()] } else { vec![] };
        let raw =
            Catalog::load_with_indexes(vec![ed.clone()], resources, Some(dir.path())).unwrap();
        let catalog = Arc::new(if installed {
            raw.with_global_supplements(std::slice::from_ref(&global))
                .unwrap()
        } else {
            raw
        });
        let mut p = json!({"resourceType":"Parameters","parameter":[{"name":"displayLanguage","valueCode":"uz"}]});
        if !installed {
            p["parameter"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name":"useSupplement","valueCanonical":global}));
        }
        let addition = if installed { vec![] } else { vec![src.clone()] };
        let view = catalog.view(addition, &p);
        for term in ["glucose", "glyukoza", "qon"] {
            let exp = &reference[format!("loinc {term} [uz]")]["main"]["codes"];
            let recorded: Vec<String> = exp
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i[0].as_str().unwrap().to_owned())
                .collect();
            // The recording has no match for a word of LOINC's own names once the Uzbek
            // names are applied: the search is in Uzbek only (cs-api.js searchLanguage).
            let expected = recorded;
            let page = view
                .page(
                    "http://loinc.org",
                    Some("2.83"),
                    &[],
                    false,
                    Some(term),
                    0,
                    10,
                )
                .unwrap();
            assert_eq!(page.codes, expected, "{term}, installed={installed}");
            let split = view
                .page(
                    "http://loinc.org",
                    Some("2.83"),
                    &[],
                    false,
                    Some(term),
                    3,
                    4,
                )
                .unwrap();
            assert_eq!(split.total, page.total);
            assert_eq!(
                split.codes,
                &expected[3.min(expected.len())..7.min(expected.len())]
            );
            for (fact, r) in view
                .bulk("http://loinc.org", Some("2.83"), &page.codes)
                .unwrap()
                .into_iter()
                .filter_map(|(k, f)| {
                    let recorded = exp.as_array().unwrap().iter().find(|i| i[0] == k);
                    assert!(recorded.is_some() || exp.as_array().unwrap().is_empty());
                    Some((f, recorded?))
                })
            {
                assert_eq!(fact["display"], r[1]);
            }
        }
        if !installed {
            let isolated = catalog.view(vec![], &p);
            assert_eq!(
                isolated
                    .page(
                        "http://loinc.org",
                        Some("2.83"),
                        &[],
                        false,
                        Some("glyukoza"),
                        0,
                        10
                    )
                    .unwrap()
                    .total,
                0
            );
        }
    }
}

struct Server {
    inner: crate::common::server::TestServer,
    /// What the server wrote before it listened.
    log: String,
}
impl Server {
    fn start(manifest: &Path) -> Self {
        let inner = crate::common::server::TestServer::builder(manifest)
            .inherit_package_store()
            .ready_needle("http://")
            .start();
        let log = inner.boot_log().to_owned();
        Self { inner, log }
    }
    fn get(&self, path: &str) -> Value {
        let (status, _, bytes) =
            self.inner
                .send_headers_and_body("GET", &format!("/r4/{path}"), &[], None);
        assert_eq!(status, 200);
        serde_json::from_slice(&bytes).unwrap()
    }
    fn post(&self, path: &str, session: Option<&str>, body: &Value) -> Value {
        let bytes = serde_json::to_vec(body).unwrap();
        let mut headers = Vec::new();
        if let Some(id) = session {
            headers.push(("X-Cache-Id", id));
        }
        let (status, _, resp) = self.inner.send_raw(
            "POST",
            &format!("/r4/{path}"),
            &headers,
            Some(("application/fhir+json", &bytes)),
        );
        let payload: Value = serde_json::from_slice(&resp).unwrap();
        assert_eq!(status, 200, "{payload}");
        payload
    }
}

#[test]
fn sealed_overlay_is_request_scoped_and_mutable_revision_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    for (name, r) in [("base.json", base()), ("pack.json", pack("public"))] {
        std::fs::write(dir.path().join(name), serde_json::to_vec(&r).unwrap()).unwrap();
    }
    let manifest = dir.path().join("manifest.json");
    std::fs::write(&manifest,serde_json::to_vec(&json!({"listen":"127.0.0.1:0","session_db":"sessions.sqlite","resources":["base.json","pack.json"],"supplement_index_dir":"supplements"})).unwrap()).unwrap();
    let server = Server::start(&manifest);
    let empty = json!({"resourceType":"Parameters","parameter":[]});
    let open = |sealed| {
        server.post(
            &format!("$cache-control?mode=start&sealed={sealed}"),
            None,
            &empty,
        )["parameter"][0]["valueId"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let first = open(false);
    let second = open(false);
    let sealed = open(true);
    let make = |upload: Option<&str>| {
        let mut p = params("uz");
        let entries = p["parameter"].as_array_mut().unwrap();
        entries.extend([
            json!({"name":"system","valueUri":BASE}),
            json!({"name":"code","valueCode":"C0000"}),
        ]);
        if let Some(label) = upload {
            entries.push(json!({"name":"tx-resource","resource":pack(label)}));
        }
        p
    };
    let check = |s: &Server, id: &str, upload: Option<&str>, want: &str| {
        let r = s.post("CodeSystem/$lookup", Some(id), &make(upload));
        let display = r["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "display")
            .unwrap();
        assert_eq!(display["valueString"], format!("{want} 0 son"));
    };
    check(&server, &first, Some("private"), "private");
    check(&server, &first, None, "private");
    check(&server, &second, None, "public");
    check(&server, &sealed, Some("inline"), "inline");
    check(&server, &sealed, None, "public");
    check(&server, &first, Some("revised"), "revised");
    drop(server);
    let restarted = Server::start(&manifest);
    check(&restarted, &first, None, "revised");
    check(&restarted, &second, None, "public");
    check(&restarted, &sealed, None, "public");
    assert_eq!(files(&dir.path().join("supplements")).len(), 1);
}

#[test]
fn extension_codes_display_is_scoped_to_reserved_members_and_private_layers() {
    let dir = tempfile::tempdir().unwrap();
    let mut system = base();
    system["extension"] = json!([{"url":"http://hl7.org/fhir/StructureDefinition/codesystem-reservedCodeSpace","extension":[{"url":"reservedCodeSpace","valueString":"X[0-9]+"},{"url":"default-display","valueString":"Reserved"}]}]);
    let mut supplement = pack("unused");
    supplement["extension"] = json!([{"url":"http://hl7.org/fhir/StructureDefinition/codesystem-supplement-type","valueCode":"extension-codes"}]);
    supplement["concept"] = json!([{"code":"X1","display":"Private display","property":[{"code":"count","valueInteger":17},{"code":"count","valueInteger":19}]},{"code":"Y1","display":"Outside reserved space"},{"code":"C0000","display":"Supplement designation"}]);
    let catalog = store(dir.path(), vec![system]);
    let requested = json!({"resourceType":"Parameters","parameter":[{"name":"useSupplement","valueCanonical":format!("{PACK}|2026")}]});
    let visible = catalog.view(vec![supplement.clone()], &requested);
    let unrequested = catalog.view(vec![supplement], &json!({}));
    let public = catalog.view(vec![], &requested);
    let row = visible.lookup(BASE, Some(V), "X1").unwrap().unwrap();
    assert_eq!(row["display"], "Private display");
    assert_eq!(row["property"].as_array().unwrap().len(), 2);
    assert_eq!(row["_usedSupplements"], json!([format!("{PACK}|2026")]));
    for view in [&visible, &unrequested, &public] {
        assert!(view.lookup(BASE, Some(V), "Y1").unwrap().is_none());
        assert_eq!(
            view.lookup(BASE, Some(V), "C0000").unwrap().unwrap()["display"],
            "English baseline 0"
        );
        assert_eq!(
            page(view, &[], None, N - 1, 20),
            (N + 1, vec![code(N - 1), code(N)])
        );
        assert!(view.matches(BASE, Some(V), "X1", &[]).unwrap());
        assert!(
            !view
                .matches(BASE, Some(V), "X1", &[f("concept", "in", "X1")])
                .unwrap()
        );
    }
    for view in [&unrequested, &public] {
        let fact = view.lookup(BASE, Some(V), "X1").unwrap().unwrap();
        assert_eq!(fact["display"], "Reserved");
        assert!(fact.get("_usedSupplements").is_none());
    }
}

#[test]
fn reserved_code_space_pattern_is_compiled_with_the_regex_defaults() {
    // (over 1 MiB compiled: the regex crate's default limit of 10 MiB takes it)
    let dir = tempfile::tempdir().unwrap();
    let mut system = base();
    system["extension"] = json!([{"url":"http://hl7.org/fhir/StructureDefinition/codesystem-reservedCodeSpace","extension":[{"url":"reservedCodeSpace","valueString":"X[0-9]+|[a-z]{50000}"},{"url":"default-display","valueString":"Reserved"}]}]);
    let catalog = store(dir.path(), vec![system]);
    let view = catalog.view(vec![], &json!({}));
    let fact = view.lookup(BASE, Some(V), "X1").unwrap().unwrap();
    assert_eq!(fact["display"], "Reserved");
}

#[test]
fn constrained_search_preserves_relevance_and_matches_installed_and_inline_supplements() {
    let dir = tempfile::tempdir().unwrap();
    let mut cs = base();
    cs["concept"][0]["display"] = json!("History of infected wound");
    cs["concept"][5]["display"] = json!("Infected wound");
    let mut overlay = pack("buyrak");
    for (i, name) in [
        (10, "Café noir with infected wound"),
        (15, "Infected wound"),
    ] {
        overlay["concept"][i]["designation"] = json!([{"language":"en","value":name}]);
    }
    // Source order of the supplement differs from the base. Both overlay-only
    // hits still follow the base's ordinals after its higher-ranked names.
    overlay["concept"].as_array_mut().unwrap().swap(10, 15);
    let installed = store(dir.path(), vec![cs.clone(), overlay.clone()]);
    let inline = store(dir.path(), vec![cs]);
    for view in [
        installed.view(vec![], &params("en")),
        inline.view(vec![overlay], &params("en")),
    ] {
        let group = [f("group", "=", "renal")];
        assert_eq!(
            page(&view, &group, Some("infections wound"), 0, 10),
            (4, vec![code(5), code(0), code(10), code(15)])
        );
        assert_eq!(
            page(&view, &group, Some("infections wound"), 1, 2),
            (4, vec![code(0), code(10)])
        );
        assert_eq!(
            page(&view, &[], Some("cafe noir"), 0, 3),
            (1, vec![code(10)])
        );
        assert_eq!(page(&view, &[], Some("cafe n"), 0, 3), (0, vec![]));
    }
}

#[test]
fn nested_supplement_names_resolve_to_the_last_occurrence_of_each_code() {
    let dir = tempfile::tempdir().unwrap();
    let mut supplement = pack("buyrak");
    // Earlier nested occurrence of C0010 is overridden by the later flat copy;
    // a later nested occurrence of C0011 overrides its earlier flat copy.
    supplement["concept"][0]["concept"] = json!([{
        "code":code(10),"designation":[{"language":"uz","value":"ilgarigi nom"}]
    }]);
    supplement["concept"][20]["concept"] = json!([{
        "code":code(11),"designation":[{"language":"uz","value":"yashirin nom"}]
    }]);
    let installed = store(dir.path(), vec![base(), supplement.clone()]);
    let private = store(dir.path(), vec![base()]);
    for view in [
        installed.view(vec![], &params("uz")),
        private.view(vec![supplement], &params("uz")),
    ] {
        assert_eq!(page(&view, &[], Some("ilgarigi"), 0, 10), (0, vec![]));
        assert_eq!(
            page(&view, &[], Some("yashirin"), 0, 10),
            (1, vec![code(11)])
        );
    }
}

#[test]
fn a_restart_finds_the_store_by_the_file_bytes_without_parsing_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut supplement = pack("katta");
    // Large enough (over 1 MiB) for the server to hash the file to find its store.
    supplement["description"] = json!("x".repeat(1 << 20));
    let write = |r: &Value| {
        std::fs::write(dir.path().join("pack.json"), serde_json::to_vec(r).unwrap()).unwrap()
    };
    std::fs::write(
        dir.path().join("base.json"),
        serde_json::to_vec(&base()).unwrap(),
    )
    .unwrap();
    write(&supplement);
    let manifest = dir.path().join("manifest.json");
    std::fs::write(&manifest,serde_json::to_vec(&json!({"listen":"127.0.0.1:0","session_db":":memory:","resources":["base.json","pack.json"],"supplement_index_dir":"supplements"})).unwrap()).unwrap();
    let lookup = json!({"resourceType":"Parameters","parameter":[
        {"name":"useSupplement","valueCanonical":format!("{PACK}|2026")},{"name":"displayLanguage","valueCode":"uz"},
        {"name":"system","valueUri":BASE},{"name":"code","valueCode":"C0005"}]});
    let expand = json!({"resourceType":"Parameters","parameter":[
        {"name":"useSupplement","valueCanonical":format!("{PACK}|2026")},{"name":"displayLanguage","valueCode":"uz"},
        {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[{"system":BASE,
            "filter":[{"property":"group","op":"=","value":"renal"}]}]}}},
        {"name":"filter","valueString":"son"},{"name":"count","valueInteger":3}]});
    let display = |r: &Value| {
        r["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "display")
            .unwrap()["valueString"]
            .clone()
    };
    let found = "found by the file digest";
    let first = Server::start(&manifest);
    assert!(!first.log.contains(found), "{}", first.log);
    let answers = |s: &Server| {
        (
            display(&s.post("CodeSystem/$lookup", None, &lookup)),
            s.post("ValueSet/$expand", None, &expand)["expansion"]["contains"].clone(),
            s.get(&format!("CodeSystem?url={PACK}"))["entry"][0]["resource"]["concept"].clone(),
        )
    };
    let before = answers(&first);
    assert_eq!(before.0, "katta 5 son");
    assert_eq!(before.1.as_array().unwrap().len(), 3);
    assert_eq!(before.2, supplement["concept"]);
    drop(first);
    let second = Server::start(&manifest);
    assert!(second.log.contains(found), "{}", second.log);
    assert_eq!(answers(&second), before);
    drop(second);
    // Other bytes are another file: parsed again, with their own store.
    supplement["concept"][5]["designation"][0]["value"] = json!("yangi 5 son");
    write(&supplement);
    let third = Server::start(&manifest);
    assert!(!third.log.contains(found), "{}", third.log);
    assert_eq!(answers(&third).0, "yangi 5 son");
    assert_eq!(files(&dir.path().join("supplements")).len(), 2);
}
