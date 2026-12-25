//! Task 159: concept ID sets (`IdSet`, sorted IDs or packed words) and lists bound to SQLite
//! as typed arrays (`rarray`) in place of ordered trees and JSON text. The answers do not
//! change. The tests that are not ignored run on the invented SNOMED CT edition
//! (`common/synthetic_snomed.rs`) and say what each answer must be; the ignored ones run on
//! the pinned edition files and compare a digest of each answer with the one the server gave
//! before the change (main `7576877`, the same test run there):
//! cargo test --release --test answers_task159 -- --include-ignored
use crate::common::editions as edition_files;
use crate::common::synthetic_snomed as synthetic;
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use synthetic::{ACTIVE, ROOTS, SCT, TOP, cached_edition, code};

const LOINC: &str = "http://loinc.org";

fn invented() -> Arc<Catalog> {
    static FILE: OnceLock<PathBuf> = OnceLock::new();
    let path = FILE.get_or_init(cached_edition);
    Arc::new(Catalog::load(vec![path.clone()], vec![]).unwrap())
}

fn edition(file: &str) -> PathBuf {
    edition_files::fixtures_dir().join(format!("{file}.db"))
}

fn named(name: &str, key: &str, value: Value) -> Value {
    let mut p = json!({ "name": name });
    p[key] = value;
    p
}

fn expand(catalog: &Arc<Catalog>, compose: Value, offset: usize, count: usize) -> Value {
    let vs = json!({"resourceType":"ValueSet","status":"active","compose":compose});
    let p = json!({"resourceType":"Parameters","parameter":[
        named("valueSet", "resource", vs),
        named("offset", "valueInteger", json!(offset)),
        named("count", "valueInteger", json!(count)),
    ]});
    execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap_or_else(|e| panic!("{e:?}"))
}

fn ecl(catalog: &Arc<Catalog>, expression: &str, count: usize) -> Value {
    expand(
        catalog,
        json!({"include":[{"system":SCT,"filter":[{"property":"constraint","op":"=","value":expression}]}]}),
        0,
        count,
    )
}

fn total(answer: &Value) -> u64 {
    answer["expansion"]["total"]
        .as_u64()
        .unwrap_or_else(|| panic!("no total: {answer}"))
}

use crate::common::fhir::codes;

/// More operands than are read one posting each (256): the hierarchy is read once, seeded
/// with the operand IDs as a typed array.
#[test]
fn a_hierarchy_of_many_operands_is_read_in_one_traversal() {
    let catalog = invented();
    let operands: Vec<u32> = (20_001..20_301).collect();
    let listed = operands
        .iter()
        .map(|id| code(*id))
        .collect::<Vec<_>>()
        .join(" OR ");
    // every invented active concept is a child of the top concept alone
    let parents = ecl(&catalog, &format!("> ({listed})"), 10);
    assert_eq!(codes(&parents), [code(TOP)]);
    let with_self = ecl(&catalog, &format!(">> ({listed})"), 1000);
    assert_eq!(total(&with_self), operands.len() as u64 + 1);
    let mut got = codes(&with_self);
    got.sort();
    let mut want: Vec<String> = operands.iter().chain([&TOP]).map(|id| code(*id)).collect();
    want.sort();
    assert_eq!(got, want);
    assert_eq!(total(&ecl(&catalog, &format!("< ({listed})"), 10)), 0);
}

/// Set algebra over dense and sparse selections, by ECL and by include and exclude filters.
#[test]
fn set_algebra_of_large_selections() {
    let catalog = invented();
    let size = |root: u32| {
        let (_, range) = ROOTS.iter().find(|(r, _)| *r == root).unwrap();
        range.clone().count() as u64 + 1
    };
    let (a, b) = (code(104), code(101));
    // << 104 holds << 101's range and more; neither root is under the other
    let minus = ecl(&catalog, &format!("<< {a} MINUS << {b}"), 0);
    assert_eq!(total(&minus), size(104) - (size(101) - 1));
    let and = ecl(&catalog, &format!("<< {a} AND << {b}"), 0);
    assert_eq!(total(&and), size(101) - 1);
    let or = ecl(&catalog, &format!("<< {a} OR << {b}"), 0);
    assert_eq!(total(&or), size(104) + 1);
    let star = ecl(&catalog, &format!("* MINUS << {a}"), 0);
    assert_eq!(total(&star), total(&ecl(&catalog, "*", 0)) - size(104));
    let isa =
        |c: &str| json!({"system":SCT,"filter":[{"property":"concept","op":"is-a","value":c}]});
    let excluded = expand(
        &catalog,
        json!({"include":[isa(&a)],"exclude":[isa(&b)]}),
        0,
        0,
    );
    assert_eq!(total(&excluded), total(&minus));
    // the same members by either route, and the ones the invented edition says
    let mut by_ecl = codes(&ecl(&catalog, &format!("<< {a} MINUS << {b}"), 5000));
    let mut by_exclude = codes(&expand(
        &catalog,
        json!({"include":[isa(&a)],"exclude":[isa(&b)]}),
        0,
        5000,
    ));
    let mut want: Vec<String> = [104].into_iter().chain(14_095..=19_000).map(code).collect();
    by_ecl.sort();
    by_exclude.sort();
    want.sort();
    assert_eq!(by_ecl, want);
    assert_eq!(by_exclude, want);
}

fn ecl_page(catalog: &Arc<Catalog>, expression: &str, offset: usize) -> Value {
    expand(
        catalog,
        json!({"include":[{"system":SCT,"filter":[{"property":"constraint","op":"=","value":expression}]}]}),
        offset,
        50,
    )
}

/// A listed include of more codes than one statement reads (1,024), with repeats and codes
/// that look like numbers: the expansion lists each known code once, in the listed order.
#[test]
fn a_long_code_list_is_read_in_chunks_and_listed_in_order() {
    let catalog = invented();
    let ids: Vec<u32> = (0..3000u32).map(|k| 1 + (k * 37) % (ACTIVE - 1)).collect();
    let mut concepts: Vec<Value> = ids.iter().map(|id| json!({"code": code(*id)})).collect();
    concepts.push(json!({"code": format!("0{}", code(ids[0]))}));
    let answer = expand(
        &catalog,
        json!({"include":[{"system":SCT,"concept":concepts}]}),
        0,
        5000,
    );
    let want: Vec<String> = ids.iter().map(|id| code(*id)).collect();
    assert_eq!(codes(&answer), want);
}

/// A digest of an answer without what differs between runs (identifier, timestamp).
fn digest(mut answer: Value) -> String {
    if answer.get("expansion").is_some() {
        assert!(!codes(&answer).is_empty(), "an empty expansion: {answer}");
    }
    if let Some(e) = answer.get_mut("expansion").and_then(Value::as_object_mut) {
        e.remove("identifier");
        e.remove("timestamp");
    }
    if let Some(o) = answer.as_object_mut() {
        o.remove("id");
        o.remove("meta");
    }
    let mut h = Sha256::new();
    h.update(serde_json::to_vec(&answer).unwrap());
    h.finalize()
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn lookup(catalog: &Arc<Catalog>, system: &str, code: &str) -> Value {
    let p = json!({"resourceType":"Parameters","parameter":[
        named("system", "valueUri", json!(system)),
        named("code", "valueCode", json!(code)),
        named("property", "valueCode", json!("*")),
    ]});
    execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p)
        .unwrap_or_else(|e| panic!("{e:?}"))
}

/// The answers on the pinned files, as digests of what main gave for the same requests.
#[test]
#[ignore = "requires the pinned SNOMED CT International and LOINC editions"]
fn pinned_answers_are_unchanged() {
    let catalog =
        edition_files::shared_catalog([edition("sct-intl-20250201-lo"), edition("loinc-2.81")]);
    let mut got = vec![];
    // a hierarchy of many operands: the parents of 400 clinical findings
    let findings = codes(&ecl(&catalog, "< 404684003", 400));
    assert_eq!(findings.len(), 400);
    let listed = findings.join(" OR ");
    got.push((
        "parents of 400",
        digest(ecl(&catalog, &format!("> ({listed})"), 1000)),
    ));
    got.push((
        "ancestors of 400",
        digest(ecl(&catalog, &format!(">> ({listed})"), 1000)),
    ));
    got.push((
        "children of 400",
        digest(ecl(&catalog, &format!("<! ({listed})"), 1000)),
    ));
    // dense set algebra, with pages
    for (name, expression) in [
        ("finding minus disorder", "<< 404684003 MINUS << 64572001"),
        (
            "finding or procedure, less disorder",
            "(<< 404684003 OR << 71388002) MINUS << 64572001",
        ),
        ("disorder with a site", "<< 64572001 : 363698007 = *"),
        ("star minus finding", "* MINUS << 404684003"),
    ] {
        got.push((name, digest(ecl_page(&catalog, expression, 2000))));
    }
    let isa =
        |c: &str| json!({"system":SCT,"filter":[{"property":"concept","op":"is-a","value":c}]});
    got.push((
        "finding excluding disorder",
        digest(expand(
            &catalog,
            json!({"include":[isa("404684003")],"exclude":[isa("64572001")]}),
            1000,
            50,
        )),
    ));
    // a long listed include, in a scattered order
    let mut many = codes(&ecl(&catalog, "<< 404684003", 3000));
    many.reverse();
    let concepts: Vec<Value> = many.iter().map(|c| json!({ "code": c })).collect();
    got.push((
        "3000 listed",
        digest(expand(
            &catalog,
            json!({"include":[{"system":SCT,"concept":concepts}]}),
            0,
            3000,
        )),
    ));
    // LOINC filters and lookups
    got.push((
        "loinc component",
        digest(expand(
            &catalog,
            json!({"include":[{"system":LOINC,"filter":[{"property":"COMPONENT","op":"=","value":"LP14559-6"}]}]}),
            0,
            100,
        )),
    ));
    got.push(("lookup sct", digest(lookup(&catalog, SCT, "22298006"))));
    got.push(("lookup loinc", digest(lookup(&catalog, LOINC, "2345-7"))));
    let printed: Vec<String> = got.iter().map(|(n, d)| format!("{n}: {d}")).collect();
    println!("{}", printed.join("\n"));
    // SNOMED ECL (>4,096) queries use numeric-SCTID stored_rank order (Task 244, c3537b9),
    // matching both classic cs-snomed.js and sqlite-v2 PR #489; non-ECL hashes are unchanged.
    let want = [
        ("parents of 400", "ce6c0c7727342afc"),
        ("ancestors of 400", "a2b4274cff3892ef"),
        ("children of 400", "d30af27cc547e51f"),
        ("finding minus disorder", "3f3680dd2bb9b74c"),
        ("finding or procedure, less disorder", "3f3680dd2bb9b74c"),
        ("disorder with a site", "bf9a3d6f593438ec"),
        ("star minus finding", "fc57aa6da3f75a76"),
        ("finding excluding disorder", "12a2dc76ad0cb36d"),
        ("3000 listed", "aab288fa52fd1ba9"),
        ("loinc component", "db15d9891442469c"),
        ("lookup sct", "457b44a023c0c855"),
        ("lookup loinc", "af7b4b713705081f"),
    ];
    for ((name, d), (wname, w)) in got.iter().zip(want) {
        assert_eq!((*name, d.as_str()), (wname, w));
    }
}

/// Negated unknowns follow the same warning policy as positive filters.
#[test]
fn snomed_is_not_a_unknown_concept_warns() {
    let catalog = invented();
    let vs = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {"include": [{"system": SCT, "filter": [
            {"property": "concept", "op": "is-not-a", "value": "99999999"}
        ]}]}
    });
    let p = json!({"resourceType": "Parameters", "parameter": [named("valueSet", "resource", vs)]});
    let answer = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
    assert!(
        answer["expansion"]["contains"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    assert!(
        answer
            .to_string()
            .contains("VALUESET_EXPANSION_FILTER_UNKNOWN_CODE")
    );
}
