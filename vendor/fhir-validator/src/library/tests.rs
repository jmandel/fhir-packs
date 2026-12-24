use super::*;
use crate::package::Locked;
use std::path::PathBuf;

const SD: &str = "http://hl7.org/fhir/StructureDefinition/";

/// A store with these packages, and a lock that has them all.
struct Shelf {
    folder: PathBuf,
    store: Store,
    lock: Lock,
}

impl Drop for Shelf {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn tgz(manifest: &str, files: &[(String, String)]) -> Vec<u8> {
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for (name, text) in std::iter::once(&("package.json".to_string(), manifest.to_string())).chain(files) {
        let mut header = tar::Header::new_gnu();
        header.set_size(text.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, format!("package/{name}"), text.as_bytes()).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

impl Shelf {
    fn new(name: &str) -> Shelf {
        let folder = std::env::temp_dir().join(format!("fhir-validator-library-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let mut shelf = Shelf { store: Store::new(&folder), folder, lock: Lock::default() };
        for (fhir, release) in [("4.0.1", "r4"), ("5.0.0", "r5")] {
            shelf.add(&format!("hl7.fhir.{release}.core#{fhir}"), fhir, "http://hl7.org/fhir", &[], &[]);
        }
        shelf
    }

    /// Adds a guide with profiles of Basic, by name and version. Its URLs begin with `canonical`.
    fn add(&mut self, vid: &str, fhir: &str, canonical: &str, dependencies: &[&str], names: &[&str]) {
        let (id, version) = split(vid);
        let version = version.unwrap();
        let dependencies: Vec<String> = dependencies.iter().map(|d| split(d)).map(|(i, v)| format!("\"{i}\":\"{}\"", v.unwrap())).collect();
        let is_core = version::is_core_package(id);
        let kind = if is_core { "fhir.core" } else { "fhir.ig" };
        let manifest = format!(
            r#"{{"name":"{id}","version":"{version}","type":"{kind}","canonical":"{canonical}","fhirVersions":["{fhir}"],"dependencies":{{{}}}}}"#,
            dependencies.join(","),
        );
        let define = |url: String| format!(
            r#"{{"resourceType":"StructureDefinition","id":"x","url":"{url}","version":"{version}","name":"X","status":"active","kind":"resource","abstract":false,"type":"Basic","baseDefinition":"{SD}Basic","derivation":"constraint","snapshot":{{"element":[{{"id":"Basic","path":"Basic"}}]}}}}"#
        );
        let mut files: Vec<_> = names.iter().map(|n| (format!("{n}.json"), define(format!("{canonical}/StructureDefinition/{n}")))).collect();
        if is_core {
            files.push(("Basic.json".into(), define(format!("{SD}Basic")).replace("constraint", "specialization")));
        }
        let digest = self.store.put(&tgz(&manifest, &files)).unwrap();
        self.lock.packages.insert(vid.into(), Locked { digest, canonical: Some(canonical.into()), ..Locked::default() });
    }

    fn worlds(&self, limit: usize) -> Worlds {
        let library = Library::new(self.lock.clone(), self.store.clone(), None);
        Worlds::new(Arc::new(library), Always { load: Some(Vec::new()), ..Always::default() }, Room::new(limit, None))
    }
}

fn place(w: &Worlds) -> Place {
    w.room.enter(0, Arc::default()).unwrap()
}

fn choose(w: &Worlds, profiles: &[&str], extensions: &[&str], guides: &[&str]) -> Result<Choice, String> {
    let list = |all: &[&str]| all.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let wanted = Wanted { fhir: None, guides: list(guides), always: Vec::new(), profiles: list(profiles), extensions: list(extensions).into_iter().collect(), likely: None };
    let place = place(w);
    w.library.choose(&wanted, "4.0.1", &|fhir, url| w.has(fhir, url, &place))
}

fn standard() -> Shelf {
    let mut s = Shelf::new(&format!("{:?}", std::thread::current().id()).replace(['(', ')'], ""));
    s.add("a.guide#1.0.0", "4.0.1", "http://a.org", &["b.guide#1.0.0"], &["p", "old"]);
    s.add("a.guide#2.0.0", "4.0.1", "http://a.org", &["b.guide#2.0.0"], &["p", "new"]);
    s.add("a.guide#3.0.0-ballot", "4.0.1", "http://a.org", &[], &["p", "new", "newest"]);
    s.add("b.guide#1.0.0", "4.0.1", "http://b.org", &[], &["q", "e"]);
    s.add("b.guide#2.0.0", "4.0.1", "http://b.org", &[], &["q"]);
    s.add("b.guide#2.1.0", "4.0.1", "http://b.org", &[], &["q", "e", "f"]);
    s.add("five.guide#1.0.0", "5.0.0", "http://five.org", &[], &["p"]);
    s
}

#[test]
fn chooses_by_url_and_version() {
    let shelf = standard();
    let w = shelf.worlds(usize::MAX);
    let guides = |profiles: &[&str]| choose(&w, profiles, &[], &[]).unwrap().guides;
    let a = "http://a.org/StructureDefinition/";
    assert_eq!(guides(&[&format!("{a}p")]), ["a.guide#2.0.0"]);
    assert_eq!(guides(&[&format!("{a}p|1.0.0")]), ["a.guide#1.0.0"]);
    // A version with fewer parts stands for the latest that begins with it.
    assert_eq!(guides(&[&format!("{a}p|1.0")]), ["a.guide#1.0.0"]);
    // What no later release has comes from the one that has it, and a ballot counts if there is nothing else.
    assert_eq!(guides(&[&format!("{a}old"), &format!("{a}newest")]), ["a.guide#1.0.0", "a.guide#3.0.0-ballot"]);
    // Something that is always there needs no guide.
    assert!(guides(&[&format!("{SD}Basic"), &format!("{SD}Basic|4.0.1")]).is_empty());
    let c = choose(&w, &[&format!("{a}p|9.0.0"), &format!("{a}nothing")], &[], &[]).unwrap();
    assert!(c.guides.is_empty() && c.missing == [format!("{a}nothing"), format!("{a}p|9.0.0")]);
}

#[test]
fn takes_a_build_only_if_it_is_named_or_all_there_is() {
    let mut s = Shelf::new("builds");
    let (a, b) = ("http://a.org", "http://b.org");
    for v in ["1.0.0", "1.1.0", "1.2.0-ci-build", "current", "dev"] {
        s.add(&format!("a.guide#{v}"), "4.0.1", a, &[], &["p"]);
    }
    s.add("b.guide#current", "4.0.1", b, &["a.guide#current"], &["q"]);
    let w = s.worlds(usize::MAX);
    let guides = |profiles: &[&str], guides: &[&str]| choose(&w, profiles, &[], guides).unwrap().guides;
    let (p, q) = (format!("{a}/StructureDefinition/p"), format!("{b}/StructureDefinition/q"));
    assert_eq!(guides(&[&p], &[]), ["a.guide#1.1.0"]);
    assert_eq!(guides(&[], &["a.guide"]), ["a.guide#1.1.0"]);
    assert_eq!(guides(&[], &["a.guide#current"]), ["a.guide#current"]);
    assert_eq!(guides(&[&q], &[]), ["b.guide#current"]);
    // It has the build that it depends on, so the profile is there.
    assert_eq!(guides(&[&q, &p], &[]), ["b.guide#current"]);
}

#[test]
fn takes_the_version_of_fhir_from_the_guide() {
    let shelf = standard();
    let w = shelf.worlds(usize::MAX);
    let c = choose(&w, &["http://five.org/StructureDefinition/p"], &[], &[]).unwrap();
    assert_eq!((c.fhir.as_str(), c.guides), ("5.0.0", vec!["five.guide#1.0.0".to_string()]));
    // Something for the default version comes first.
    let c = choose(&w, &["http://five.org/StructureDefinition/p", "http://b.org/StructureDefinition/q"], &[], &[]).unwrap();
    assert_eq!((c.fhir.as_str(), c.guides, c.missing.len()), ("4.0.1", vec!["b.guide#2.1.0".to_string()], 1));
    assert_eq!(choose(&w, &[], &[], &["five.guide"]).unwrap().fhir, "5.0.0");
    let stated = Wanted { fhir: Some("4.0.1".into()), guides: vec!["five.guide".into()], ..Wanted::default() };
    assert!(w.library.choose(&stated, "4.0.1", &|f, u| w.has(f, u, &place(&w))).is_err());
}

#[test]
fn guides_that_are_asked_for_decide() {
    let shelf = standard();
    let w = shelf.worlds(usize::MAX);
    let p = "http://a.org/StructureDefinition/p";
    assert_eq!(choose(&w, &[p], &[], &["a.guide#1.0.0"]).unwrap().guides, ["a.guide#1.0.0"]);
    assert_eq!(choose(&w, &[], &[], &["a.guide"]).unwrap().guides, ["a.guide#2.0.0"]);
    assert_eq!(choose(&w, &[], &[], &["http://a.org#1.0.0"]).unwrap().guides, ["a.guide#1.0.0"]);
    // The version that a guide depends on is good enough for what has no version.
    let q = "http://b.org/StructureDefinition/q";
    assert_eq!(choose(&w, &[p, q], &[], &["a.guide#1.0.0"]).unwrap().guides, ["a.guide#1.0.0"]);
    assert!(choose(&w, &[], &[], &["c.guide"]).unwrap_err().contains("c.guide"));
}

#[test]
fn extensions_add_no_second_version_of_a_guide() {
    let shelf = standard();
    let w = shelf.worlds(usize::MAX);
    let (e, f) = ("http://b.org/StructureDefinition/e", "http://b.org/StructureDefinition/f");
    let p = "http://a.org/StructureDefinition/p";
    assert_eq!(choose(&w, &[], &[e, f], &[]).unwrap().guides, ["b.guide#2.1.0"]);
    // The profile's guide needs b.guide 2.0.0, which does not have the extension.
    let c = choose(&w, &[p], &[e], &[]).unwrap();
    assert_eq!((c.guides, c.missing), (vec!["a.guide#2.0.0".to_string()], vec![e.to_string()]));
    let c = choose(&w, &[&format!("{p}|1.0.0")], &[e, f], &[]).unwrap();
    assert_eq!((c.guides, c.missing), (vec!["a.guide#1.0.0".to_string()], vec![f.to_string()]));
    assert_eq!(choose(&w, &[], &["http://nowhere.org/x"], &[]).unwrap().missing, ["http://nowhere.org/x"]);
}

#[test]
fn makes_a_context_once_and_forgets_the_oldest() {
    let shelf = standard();
    let w = shelf.worlds(usize::MAX);
    let choice = choose(&w, &["http://a.org/StructureDefinition/p"], &[], &[]).unwrap();
    let all: Vec<Arc<World>> = std::thread::scope(|s| {
        let threads: Vec<_> = (0..8).map(|_| s.spawn(|| w.get(&choice, &place(&w)).unwrap())).collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert!(all.iter().all(|o| Arc::ptr_eq(o, &all[0])));
    let vids: Vec<String> = all[0].context.packages().map(|p| p.vid()).collect();
    assert_eq!(vids, ["hl7.fhir.r4.core#4.0.1", "b.guide#2.0.0", "a.guide#2.0.0"]);
    // Nothing else can be reached from it.
    assert!(all[0].packages.load("b.guide#1.0.0").is_err() && all[0].packages.load("b.guide#2.0.0").is_ok());
    // Without any room, only the last one and the base stay, and what is in use.
    let w = shelf.worlds(1);
    let first = w.get(&choice, &place(&w)).unwrap();
    let other = choose(&w, &["http://b.org/StructureDefinition/q"], &[], &[]).unwrap();
    drop(w.get(&other, &place(&w)).unwrap());
    assert_eq!(w.state().0, 3);
    assert!(Arc::ptr_eq(&first, &w.get(&choice, &place(&w)).unwrap()));
    assert_eq!(w.state().0, 2);
    let was = Arc::downgrade(&first);
    drop(first);
    drop(w.get(&other, &place(&w)).unwrap());
    assert_eq!((w.state().0, was.strong_count()), (2, 0));
    assert!(w.get(&choice, &place(&w)).unwrap().context.fetch_structure("http://a.org/StructureDefinition/p", None).is_some());
}

#[test]
fn says_what_is_missing_or_damaged() {
    let shelf = standard();
    let digest = shelf.lock.get("a.guide#1.0.0").unwrap().1.digest.clone();
    let file = shelf.folder.join("sha256").join(format!("{digest}.tgz"));
    let data = std::fs::read(&file).unwrap();
    // It has an index now, which does not stand in for the content.
    assert_eq!(shelf.worlds(1).library.prepare().unwrap(), 9);
    std::fs::remove_file(&file).unwrap();
    let e = shelf.worlds(1).library.prepare().unwrap_err();
    assert!(e.contains("a.guide#1.0.0 is not in the store") && !e.contains("b.guide"), "{e}");
    // A damaged one is noticed when it is used, and disturbs nobody else.
    std::fs::write(&file, &data[..data.len() / 2]).unwrap();
    let w = shelf.worlds(usize::MAX);
    let bad = choose(&w, &["http://a.org/StructureDefinition/p|1.0.0"], &[], &[]).unwrap();
    assert!(w.get(&bad, &place(&w)).err().unwrap().contains("is damaged"));
    let good = choose(&w, &["http://a.org/StructureDefinition/p"], &[], &[]).unwrap();
    assert!(w.get(&good, &place(&w)).is_ok());
    // Once it is repaired, it works.
    std::fs::write(&file, &data).unwrap();
    assert!(w.get(&bad, &place(&w)).is_ok());
}

#[test]
fn other_guides_change_nothing() {
    let mut shelf = standard();
    let content = (["http://a.org/StructureDefinition/p"], ["http://b.org/StructureDefinition/f"]);
    let before = choose(&shelf.worlds(1), &content.0, &content.1, &[]).unwrap();
    for i in 0..20 {
        shelf.add(&format!("other{i}.guide#1.0.0"), "4.0.1", &format!("http://other{i}.org"), &["a.guide#1.0.0"], &["p", "f"]);
    }
    assert_eq!(choose(&shelf.worlds(1), &content.0, &content.1, &[]).unwrap(), before);
}
