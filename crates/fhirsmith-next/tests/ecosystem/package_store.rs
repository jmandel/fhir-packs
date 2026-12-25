//! Answers do not depend on the package store (docs/package-store.md): the same requests answered
//! with no store, from an empty store (built at that start), from a warm one, from one whose
//! files were truncated, overwritten or written by another importer version (rebuilt, never
//! read), and by two servers started at once on one empty store (each file built once).
use crate::common::server::TestServer;
use serde_json::{Value, json};
use std::path::Path;

fn concepts(n: usize) -> Vec<Value> {
    (0..n)
        .map(|i| json!({"code":format!("B{i:03}"),"display":format!("Big concept number {i}")}))
        .collect()
}

/// A package directory (`package/`), with a mixed Bundle, code systems of each size, a
/// supplement and value sets of each kind the store keeps; and a code system file of its own.
fn inputs(root: &Path) {
    let package = root.join("pkg/package");
    std::fs::create_dir_all(&package).unwrap();
    let small = json!({"resourceType":"CodeSystem","id":"small","url":"urn:t:small","version":"1",
    "name":"Small","status":"active","content":"complete","hierarchyMeaning":"is-a",
    "property":[{"code":"status","type":"code"},{"code":"deprecationDate","type":"dateTime"},
        {"code":"notSelectable","type":"boolean"}],
    "concept":[
        {"code":"root","display":"Root of all","property":[{"code":"notSelectable","valueBoolean":true}],
         "concept":[
            {"code":"child","display":"Child heart thing","designation":[{"language":"de","value":"Kind Herz"}]},
            {"code":"old","display":"Old heart thing","property":[{"code":"status","valueCode":"deprecated"}]},
            {"code":"gone","display":"Gone","property":[{"code":"deprecationDate","valueDateTime":"2001-01-01"}]},
            {"code":"later","display":"Later","property":[{"code":"deprecationDate","valueDateTime":"2999-01-01"}]}
         ]},
        {"code":"other","display":"Other heart"}
    ]});
    let big = json!({"resourceType":"CodeSystem","id":"big","url":"urn:t:big","version":"2",
        "name":"Big","status":"active","content":"complete","concept":concepts(300)});
    let a = json!({"resourceType":"CodeSystem","id":"a","url":"urn:t:a","version":"1","status":"active",
        "content":"complete","concept":[{"code":"x","display":"Ex"},{"code":"y","display":"Why"}]});
    let b = json!({"resourceType":"CodeSystem","id":"b","url":"urn:t:b","status":"active",
        "content":"complete","caseSensitive":false,"concept":[{"code":"Q","display":"Queue"}]});
    let map = json!({"resourceType":"ConceptMap","id":"map","url":"urn:t:map","status":"active",
        "group":[{"source":"urn:t:a","target":"urn:t:b","element":[{"code":"x","target":[{"code":"Q","equivalence":"equivalent"}]}]}]});
    let bundle = json!({"resourceType":"Bundle","type":"collection",
        "entry":[{"resource":a},{"resource":map},{"resource":b}]});
    let supplement = json!({"resourceType":"CodeSystem","id":"small-fr","url":"urn:t:small-fr",
        "version":"1","status":"active","content":"supplement","supplements":"urn:t:small|1",
        "concept":[{"code":"child","designation":[{"language":"fr","value":"Enfant coeur"}]}]});
    let isa = json!({"resourceType":"ValueSet","id":"isa","url":"urn:t:vs:isa","version":"1",
        "name":"HeartThings","title":"Heart things","status":"active","publisher":"Us","date":"2020",
        "identifier":[{"system":"urn:ids","value":"1"}],"extension":[{"url":"urn:e","valueString":"x"}],
        "compose":{"include":[{"system":"urn:t:small","filter":[{"property":"concept","op":"is-a","value":"root"}]}]}});
    let listed = json!({"resourceType":"ValueSet","id":"listed","url":"urn:t:vs:listed","version":"1",
        "name":"BigList","status":"active","compose":{"include":[{"system":"urn:t:big",
        "concept":[{"code":"B001"},{"code":"B250"},{"code":"B299"}]}]}});
    let imports = json!({"resourceType":"ValueSet","id":"imports","url":"urn:t:vs:imports","version":"1",
        "name":"Imports","status":"draft","compose":{"include":[{"valueSet":["urn:t:vs:listed"]},
        {"system":"urn:t:a"}]}});
    let expanded = json!({"resourceType":"ValueSet","id":"expanded","url":"urn:t:vs:expanded","version":"1",
        "name":"Expanded","status":"active","compose":{"include":[{"system":"urn:t:a"}]},
        "expansion":{"identifier":"urn:x","timestamp":"2020-01-01","total":2,
            "contains":[{"system":"urn:t:a","code":"x","display":"Ex"},{"system":"urn:t:a","code":"y","display":"Why"}]}});
    for (name, body) in [
        ("Bundle-mixed.json", &bundle),
        ("CodeSystem-small.json", &small),
        ("CodeSystem-big.json", &big),
        ("CodeSystem-small-fr.json", &supplement),
        ("ValueSet-isa.json", &isa),
        ("ValueSet-listed.json", &listed),
        ("ValueSet-imports.json", &imports),
        ("ValueSet-expanded.json", &expanded),
    ] {
        std::fs::write(package.join(name), body.to_string()).unwrap();
    }
    let alone = json!({"resourceType":"CodeSystem","id":"alone","url":"urn:t:alone","version":"1",
        "status":"active","content":"complete","concept":[{"code":"z","display":"Zed"}]});
    std::fs::write(root.join("alone.json"), alone.to_string()).unwrap();
    std::fs::write(
        root.join("manifest.json"),
        json!({"listen":"127.0.0.1:0","session_db":":memory:",
            "resources":["pkg","alone.json"],"r5_resources":["pkg"]})
        .to_string(),
    )
    .unwrap();
}

const REQUESTS: &[&str] = &[
    "r4/CodeSystem/$lookup?system=urn:t:small&code=child&displayLanguage=de",
    "r4/CodeSystem/$lookup?system=urn:t:small&code=old&property=*",
    "r4/CodeSystem/$lookup?system=urn:t:big&code=B250",
    "r4/CodeSystem/$lookup?system=urn:t:b&code=q",
    "r4/CodeSystem/$lookup?system=urn:t:alone&code=z",
    "r4/CodeSystem/$validate-code?url=urn:t:a&code=y",
    "r4/ValueSet/$validate-code?url=urn:t:vs:isa&system=urn:t:small&code=gone",
    "r4/ValueSet/$validate-code?url=urn:t:vs:isa&system=urn:t:small&code=root",
    "r4/ValueSet/$expand?url=urn:t:vs:isa",
    "r4/ValueSet/$expand?url=urn:t:vs:isa&activeOnly=true&includeDesignations=true",
    "r4/ValueSet/$expand?url=urn:t:vs:isa&filter=heart",
    "r4/ValueSet/$expand?url=urn:t:vs:isa&displayLanguage=fr",
    "r4/ValueSet/$expand?url=urn:t:vs:listed",
    "r4/ValueSet/$expand?url=urn:t:vs:imports&count=3&offset=1",
    "r4/ValueSet/$expand?url=urn:t:vs:expanded",
    "r4/ConceptMap/$translate?url=urn:t:map&system=urn:t:a&code=x",
    "r4/CodeSystem/$subsumes?system=urn:t:small&codeA=root&codeB=child",
    "read r4/ValueSet?url=urn:t:vs:isa",
    "read r4/ValueSet?url=urn:t:vs:expanded",
    "r4/ValueSet?url=urn:t:vs:imports",
    "r4/ValueSet?name:contains=heart",
    "r4/ValueSet?publisher=Us&_elements=url,identifier",
    "r4/ValueSet?_count=3",
    "read r4/CodeSystem?url=urn:t:small",
    "r4/CodeSystem?url=urn:t:big",
    "r4/CodeSystem?_count=4",
    "r5/ValueSet/$expand?url=urn:t:vs:isa",
    "r5/ValueSet?url=urn:t:vs:listed",
];

struct Server(TestServer);
impl Server {
    /// The server on `manifest` with package store `store` ("off": none), once it listens.
    fn start(manifest: &Path, store: &str) -> Self {
        Self(
            TestServer::builder(manifest)
                .package_store(store)
                .ready_needle("http://")
                .start(),
        )
    }
    fn log(&self) -> String {
        self.0.stderr_dump()
    }
    /// The answer, with what differs from one start to the next (a bundle's id and time, an
    /// expansion's identifier and timestamp, the server's address) left out.
    fn get(&self, path: &str) -> String {
        let (status, _, bytes) =
            self.0
                .send_headers_and_body("GET", &format!("/{path}"), &[], None);
        let body = String::from_utf8_lossy(&bytes).replace(&self.0.addr().to_string(), "HOST");
        let mut value: Value = serde_json::from_str(&body).unwrap_or(Value::String(body));
        if value["resourceType"] == "Bundle" {
            value.as_object_mut().unwrap().remove("id");
            value.as_object_mut().unwrap().remove("meta");
        }
        if let Some(expansion) = value.get_mut("expansion").and_then(Value::as_object_mut) {
            expansion.remove("identifier");
            expansion.remove("timestamp");
        }
        format!("{status} {value}")
    }
    /// The answers to `REQUESTS`; `read SEARCH`: a read by id of the first resource found.
    fn answers(&self) -> Vec<String> {
        REQUESTS
            .iter()
            .map(|path| match path.strip_prefix("read ") {
                None => self.get(path),
                Some(search) => {
                    let found = self.get(search);
                    let bundle: Value =
                        serde_json::from_str(found.split_once(' ').unwrap().1).unwrap();
                    let resource = &bundle["entry"][0]["resource"];
                    let (kind, id) = (resource["resourceType"].as_str(), resource["id"].as_str());
                    let (Some(kind), Some(id)) = (kind, id) else {
                        return found;
                    };
                    self.get(&format!("{}/{kind}/{id}", &search[..2]))
                }
            })
            .collect()
    }
}

/// The store's file names, sorted.
fn listing(store: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(store)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}
fn stores(store: &Path) -> Vec<std::path::PathBuf> {
    listing(store)
        .into_iter()
        .filter(|n| (n.starts_with("csp") || n.starts_with("vs")) && n.ends_with(".db"))
        .map(|n| store.join(n))
        .collect()
}
/// The code systems the processes behind `log` built (`--build-package-store`'s summary).
fn builds(log: &str) -> usize {
    log.lines()
        .filter_map(|l| {
            l.strip_prefix("Package store: ")?
                .split_once(" built (")?
                .0
                .rsplit(' ')
                .next()?
                .parse::<usize>()
                .ok()
        })
        .sum()
}
fn assert_same(expected: &[String], actual: &[String], label: &str) {
    for ((request, e), a) in REQUESTS.iter().zip(expected).zip(actual) {
        assert_eq!(e, a, "{label}: {request}");
    }
}

#[test]
fn answers_are_the_same_with_any_package_store_state() {
    let dir = tempfile::tempdir().unwrap();
    inputs(dir.path());
    let manifest = dir.path().join("manifest.json");
    let without = Server::start(&manifest, "off").answers();
    for (request, answer) in REQUESTS.iter().zip(&without) {
        assert!(answer.starts_with("200 "), "{request}: {answer}");
    }

    let store = dir.path().join("store");
    let cold = Server::start(&manifest, store.to_str().unwrap());
    assert_same(&without, &cold.answers(), "from an empty store");
    let cold_builds = builds(&cold.log());
    assert!(cold_builds > 0, "{}", cold.log());
    drop(cold);
    let built = stores(&store);
    let names: Vec<_> = built
        .iter()
        .map(|p| {
            p.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .split('-')
                .next()
                .unwrap()
                .to_owned()
        })
        .collect();
    // one code-system file per package directory and per file input, one value-set file
    use fhirsmith_next::package_store::{IMPORTER_VERSION, VALUE_SET_STORE_VERSION};
    let cs = format!("csp{IMPORTER_VERSION}");
    let vs = format!("vs{VALUE_SET_STORE_VERSION}");
    assert_eq!(
        names,
        [cs.as_str(), cs.as_str(), vs.as_str()],
        "{:?}",
        listing(&store)
    );

    let warm = Server::start(&manifest, store.to_str().unwrap());
    assert_same(&without, &warm.answers(), "from a warm store");
    let log = warm.log();
    assert!(
        log.contains("of them built now") && !log.contains("rebuilding"),
        "{log}"
    );
    drop(warm);

    // Truncated, overwritten with other bytes, or of another importer version: rebuilt.
    let [first, second, values] = built.as_slice() else {
        panic!()
    };
    let len = std::fs::metadata(first).unwrap().len();
    std::fs::OpenOptions::new()
        .write(true)
        .open(first)
        .unwrap()
        .set_len(len / 2)
        .unwrap();
    std::fs::write(second, b"not a database").unwrap();
    let db = rusqlite::Connection::open(values).unwrap();
    db.execute("UPDATE meta SET value='3' WHERE key='importer'", [])
        .unwrap();
    drop(db);
    let repaired = Server::start(&manifest, store.to_str().unwrap());
    assert_same(&without, &repaired.answers(), "from damaged files");
    let log = repaired.log();
    assert_eq!(log.matches("rebuilding it").count(), 3, "{log}");
    drop(repaired);
    assert_eq!(stores(&store), built);
    let again = Server::start(&manifest, store.to_str().unwrap());
    assert!(!again.log().contains("rebuilding"), "{}", again.log());
    drop(again);

    // Two servers started together on one empty store build each file once and leave no
    // `.building` temporary files (`.lock` sidecars stay on disk to avoid POSIX flock inode races
    // until cleaned up by `prune()`).
    let shared = dir.path().join("shared");
    let both = std::thread::scope(|scope| {
        let start = || scope.spawn(|| Server::start(&manifest, shared.to_str().unwrap()));
        let (a, b) = (start(), start());
        [a.join().unwrap(), b.join().unwrap()]
    });
    for server in &both {
        assert_same(&without, &server.answers(), "two servers on one store");
    }
    let logs = both.iter().map(Server::log).collect::<Vec<_>>().join("");
    assert_eq!(builds(&logs), cold_builds, "{logs}");
    drop(both);
    let left = listing(&shared);
    assert!(!left.iter().any(|n| n.ends_with(".building")), "{left:?}");
    assert_eq!(stores(&shared).len(), 3, "{left:?}");
}
