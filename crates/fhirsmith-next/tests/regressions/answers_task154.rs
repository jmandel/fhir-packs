//! Task 154: composes whose expansion used to fall off a cliff, answered by better set
//! algebra rather than by remembering answers. Many distinct excludes (filters or listed
//! codes) are decided as one set of concept IDs, a repeated exclude once, an exclude that
//! holds a whole include or a whole edition without listing it, an excluded value set by
//! the codes it expands to, several versions of one system page by page as the disjoint
//! selections they are, and a value set imported by several others is walked once for the
//! request.
//!
//! The tests that are not ignored run on invented SNOMED CT editions
//! (`common/synthetic_snomed.rs`); the ignored ones on the pinned edition files:
//! cargo test --release --test answers_task154 -- --include-ignored
use crate::common::editions as edition_files;
use crate::common::synthetic_snomed as synthetic;
use fhirsmith_next::{Catalog, TxError, engine::execute};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use synthetic::{ACTIVE, SCT, VERSION, cached_editions, cached_version, code};

const LOINC: &str = "http://loinc.org";

/// The invented edition, and nine more copies of it, each as another version.
fn invented() -> &'static [PathBuf] {
    static FILES: OnceLock<Vec<PathBuf>> = OnceLock::new();
    FILES.get_or_init(|| cached_editions(10))
}
fn version(k: usize) -> String {
    cached_version(k)
}
fn invented_catalog(editions: usize) -> Arc<Catalog> {
    Arc::new(Catalog::load(invented()[..editions].to_vec(), vec![]).unwrap())
}

fn edition(file: &str) -> PathBuf {
    edition_files::fixtures_dir().join(format!("{file}.db"))
}

fn named(name: &str, key: &str, value: Value) -> Value {
    let mut p = json!({ "name": name });
    p[key] = value;
    p
}
fn isa(system: &str, code: &str) -> Value {
    json!({"system":system,"filter":[{"property":"concept","op":"is-a","value":code}]})
}
fn versioned(mut clause: Value, version: &str) -> Value {
    clause["version"] = json!(version);
    clause
}
fn listed(system: &str, codes: &[String]) -> Value {
    json!({"system":system,"concept":codes.iter().map(|c| json!({"code":c})).collect::<Vec<_>>()})
}
fn imports(urls: &[&str]) -> Value {
    json!({ "valueSet": urls })
}
fn value_set(url: &str, include: Vec<Value>) -> Value {
    json!({"resourceType":"ValueSet","url":url,"version":"1","status":"active",
        "compose":{"include":include}})
}

/// One `$expand` of an inline value set, with the resources it may import.
fn expand(
    catalog: &Arc<Catalog>,
    resources: &[Value],
    include: Vec<Value>,
    exclude: Vec<Value>,
    offset: usize,
    count: usize,
) -> Result<Value, TxError> {
    let mut compose = json!({ "include": include });
    if !exclude.is_empty() {
        compose["exclude"] = json!(exclude);
    }
    let vs = json!({"resourceType":"ValueSet","status":"active","compose":compose});
    let p = json!({"resourceType":"Parameters","parameter":[
        named("valueSet", "resource", vs),
        named("offset", "valueInteger", json!(offset)),
        named("count", "valueInteger", json!(count)),
    ]});
    execute(
        &catalog.view(resources.to_vec(), &p),
        "ValueSet",
        "expand",
        &p,
    )
}
fn ok(answer: Result<Value, TxError>) -> Value {
    answer.unwrap_or_else(|e| panic!("{e:?}"))
}
fn total(answer: &Value) -> u64 {
    answer["expansion"]["total"]
        .as_u64()
        .unwrap_or_else(|| panic!("no total: {answer}"))
}
/// The page's codes, each with its version.
fn codes(answer: &Value) -> Vec<(String, String)> {
    answer["expansion"]["contains"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|r| {
                    (
                        r["version"].as_str().unwrap_or("").to_owned(),
                        r["code"].as_str().unwrap().to_owned(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}
/// Every code of an expansion, in order, read 10,000 at a time.
fn all_codes(catalog: &Arc<Catalog>, include: Vec<Value>, exclude: Vec<Value>) -> Vec<String> {
    let size = total(&ok(expand(
        catalog,
        &[],
        include.clone(),
        exclude.clone(),
        0,
        0,
    ))) as usize;
    let mut out = Vec::new();
    for offset in (0..size).step_by(10_000) {
        let page = ok(expand(
            catalog,
            &[],
            include.clone(),
            exclude.clone(),
            offset,
            10_000,
        ));
        out.extend(codes(&page).into_iter().map(|(_, c)| c));
    }
    assert_eq!(out.len(), size);
    out
}

/// Pages and the total of `include` less `exclude` are those of the whole selection with the
/// codes `gone` taken out.
fn assert_selection_less(
    catalog: &Arc<Catalog>,
    resources: &[Value],
    include: Vec<Value>,
    exclude: Vec<Value>,
    whole: &[String],
    gone: &std::collections::HashSet<String>,
    what: &str,
) {
    let expected: Vec<&String> = whole.iter().filter(|c| !gone.contains(*c)).collect();
    let answer = ok(expand(
        catalog,
        resources,
        include.clone(),
        exclude.clone(),
        0,
        0,
    ));
    // (no total where an exclude names value sets: FHIRsmith's noTotal, excludeCodes)
    if let Some(t) = answer["expansion"]["total"].as_u64() {
        assert_eq!(t as usize, expected.len(), "{what}: total");
    }
    let past = ok(expand(
        catalog,
        resources,
        include.clone(),
        exclude.clone(),
        expected.len(),
        10,
    ));
    assert!(codes(&past).is_empty(), "{what}: codes past the end");
    for offset in [0, 1_234, expected.len() / 2, expected.len() - 7] {
        let page = ok(expand(
            catalog,
            resources,
            include.clone(),
            exclude.clone(),
            offset,
            250,
        ));
        let got: Vec<String> = codes(&page).into_iter().map(|(_, c)| c).collect();
        let want: Vec<String> = expected
            .iter()
            .skip(offset)
            .take(250)
            .map(|c| (*c).clone())
            .collect();
        assert_eq!(got, want, "{what}: page at {offset}");
    }
}

/// Concepts of the invented edition with no descendants: `is-a` each selects itself alone.
fn leaves(n: usize) -> Vec<String> {
    (59_001..59_001 + n as u32).map(code).collect()
}

#[test]
fn many_distinct_excludes_answer_as_the_codes_they_exclude() {
    let catalog = invented_catalog(1);
    let top = code(synthetic::TOP);
    let whole = all_codes(&catalog, vec![isa(SCT, &top)], vec![]);
    assert_eq!(whole.len(), ACTIVE as usize);
    // on both sides of 128 distinct excludes (where the walk used to go code by code), and
    // well past it
    for n in [100, 128, 129, 300, 1_000] {
        let gone: Vec<String> = leaves(n);
        let set = gone.iter().cloned().collect();
        let started = Instant::now();
        assert_selection_less(
            &catalog,
            &[],
            vec![isa(SCT, &top)],
            gone.iter().map(|c| isa(SCT, c)).collect(),
            &whole,
            &set,
            &format!("{n} is-a excludes"),
        );
        assert_selection_less(
            &catalog,
            &[],
            vec![isa(SCT, &top)],
            gone.iter()
                .map(|c| listed(SCT, std::slice::from_ref(c)))
                .collect(),
            &whole,
            &set,
            &format!("{n} excludes of one listed code"),
        );
        assert_selection_less(
            &catalog,
            &[],
            vec![isa(SCT, &top)],
            vec![listed(SCT, &gone)],
            &whole,
            &set,
            &format!("one exclude of {n} listed codes"),
        );
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{n} excludes took {:?}",
            started.elapsed()
        );
    }
    // a whole system less listed codes, one not in the edition among them (a compose with
    // a list of codes is walked from the edition's roots, as FHIRsmith walks it, so the
    // whole system is read with an exclude of no code of it)
    let mut gone = leaves(250);
    gone.push("999999999".into());
    let whole_system = all_codes(
        &catalog,
        vec![json!({ "system": SCT })],
        vec![listed(SCT, &["999999999".to_owned()])],
    );
    assert_selection_less(
        &catalog,
        &[],
        vec![json!({ "system": SCT })],
        gone.iter()
            .map(|c| listed(SCT, std::slice::from_ref(c)))
            .collect(),
        &whole_system,
        &gone.iter().cloned().collect(),
        "the whole system less 251 listed codes",
    );
}

#[test]
fn a_repeated_exclude_excludes_what_it_does_once() {
    let catalog = invented_catalog(1);
    let top = code(synthetic::TOP);
    let once = |exclude: Vec<Value>| {
        (
            total(&ok(expand(
                &catalog,
                &[],
                vec![isa(SCT, &top)],
                exclude.clone(),
                0,
                0,
            ))),
            codes(&ok(expand(
                &catalog,
                &[],
                vec![isa(SCT, &top)],
                exclude,
                300,
                40,
            ))),
        )
    };
    let one = once(vec![isa(SCT, &code(104))]);
    assert_eq!(one.0, u64::from(ACTIVE) - 9_001);
    assert_eq!(once(vec![isa(SCT, &code(104)); 1_000]), one);
    // fifty excludes, each given twenty times
    let fifty: Vec<Value> = leaves(50).iter().map(|c| isa(SCT, c)).collect();
    let repeated: Vec<Value> = (0..20).flat_map(|_| fifty.clone()).collect();
    assert_eq!(once(repeated), once(fifty));
}

#[test]
fn a_system_or_subtree_excluded_from_itself_is_empty() {
    let catalog = invented_catalog(1);
    let whole = json!({ "system": SCT });
    let top = code(synthetic::TOP);
    let with_extra = json!({"system":SCT,"filter":[
        {"property":"concept","op":"is-a","value":code(104)},
        {"property":"concept","op":"is-a","value":code(101)}]});
    for (include, exclude, left) in [
        (whole.clone(), whole.clone(), 0),
        (isa(SCT, &top), whole.clone(), 0),
        (isa(SCT, &top), isa(SCT, &top), 0),
        (isa(SCT, &code(104)), isa(SCT, &code(104)), 0),
        // an include with more filters than the exclude holds no code the exclude lacks
        (with_extra.clone(), isa(SCT, &code(104)), 0),
        // 101 itself is not below 104, the rest of its subtree is
        (isa(SCT, &code(101)), isa(SCT, &code(104)), 1),
    ] {
        for count in [0, 10] {
            let answer = ok(expand(
                &catalog,
                &[],
                vec![include.clone()],
                vec![exclude.clone()],
                0,
                count,
            ));
            assert_eq!(total(&answer), left, "{include} less {exclude}");
            let page = codes(&answer);
            if count == 0 || left == 0 {
                assert!(page.is_empty(), "{answer}");
            } else {
                assert_eq!(page, vec![(String::new(), code(101))]);
            }
        }
    }
    // the exclude written out as the same filters is the same as excluding the include
    let left = ok(expand(
        &catalog,
        &[],
        vec![isa(SCT, &code(101))],
        vec![with_extra],
        0,
        10,
    ));
    assert_eq!(total(&left), 1);
}

/// The includes of several versions of one system are disjoint (each code is kept with its
/// version): paged and counted include by include, whatever the number of codes.
#[test]
fn versions_of_one_system_page_and_count_as_disjoint_selections() {
    let catalog = invented_catalog(10);
    let top = code(synthetic::TOP);
    let per = ACTIVE as usize;
    // each version alone, in the order the server walks them (newest version first)
    let alone: Vec<Vec<String>> = (0..10)
        .map(|k| {
            all_codes(
                &catalog,
                vec![versioned(isa(SCT, &top), &version(k))],
                vec![],
            )
        })
        .collect();
    for k in 1..10 {
        assert_eq!(alone[k], alone[0]);
    }
    for n in [2, 3, 6, 10] {
        let include: Vec<Value> = (0..n)
            .map(|k| versioned(isa(SCT, &top), &version(k)))
            .collect();
        let started = Instant::now();
        // 10 versions hold 610,000 codes: more than the 600,000 a walk may hold as keys,
        // and none needs to be held
        let counted = ok(expand(&catalog, &[], include.clone(), vec![], 0, 0));
        assert_eq!(total(&counted) as usize, n * per, "{n} versions");
        let first = ok(expand(&catalog, &[], include.clone(), vec![], 0, 10));
        let newest = &codes(&first)[0].0;
        assert_eq!(newest, VERSION, "the newest version is walked first");
        for offset in [per - 4, per * (n - 1) + 17, n * per - 3] {
            let page = ok(expand(&catalog, &[], include.clone(), vec![], offset, 8));
            let got = codes(&page);
            assert_eq!(
                got.len(),
                8.min(n * per - offset),
                "{n} versions at {offset}"
            );
            for (i, (v, c)) in got.iter().enumerate() {
                let at = offset + i;
                assert_eq!(c, &alone[0][at % per], "{n} versions at {at}");
                assert_eq!(v, &version(order(n)[at / per]), "{n} versions at {at}");
            }
        }
        // excludes of each version (an exclude naming no version is bound to the default
        // one, as an include is)
        let less = ok(expand(
            &catalog,
            &[],
            include.clone(),
            (0..n)
                .flat_map(|k| {
                    [
                        versioned(isa(SCT, &code(104)), &version(k)),
                        versioned(isa(SCT, &code(105)), &version(k)),
                    ]
                })
                .collect(),
            0,
            0,
        ));
        let excluded = 9_001 + 8_191;
        assert_eq!(
            total(&less) as usize,
            n * (per - excluded),
            "{n} versions less two"
        );
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{n} versions took {:?}",
            started.elapsed()
        );
    }
}
/// The order the first `n` versions are walked in: newest first.
fn order(n: usize) -> Vec<usize> {
    let mut ks: Vec<usize> = (0..n).collect();
    ks.sort_by_key(|&k| std::cmp::Reverse(version(k)));
    ks
}

#[test]
fn an_excluded_value_set_excludes_the_codes_it_expands_to() {
    let catalog = invented_catalog(1);
    let top = code(synthetic::TOP);
    let whole = all_codes(&catalog, vec![isa(SCT, &top)], vec![]);
    let a = value_set("http://example.org/vs/a", vec![isa(SCT, &code(104))]);
    let b = value_set("http://example.org/vs/b", vec![isa(SCT, &code(101))]);
    // an import of an import
    let c = value_set(
        "http://example.org/vs/c",
        vec![imports(&["http://example.org/vs/a"])],
    );
    let resources = [a, b, c];
    let below = |root: u32| -> std::collections::HashSet<String> {
        all_codes(&catalog, vec![isa(SCT, &code(root))], vec![])
            .into_iter()
            .collect()
    };
    let (in_104, in_101) = (below(104), below(101));
    for (exclude, gone, what) in [
        (
            imports(&["http://example.org/vs/a"]),
            in_104.clone(),
            "value set a",
        ),
        (
            imports(&["http://example.org/vs/c"]),
            in_104.clone(),
            "value set c, which imports a",
        ),
        // one exclude of two value sets excludes the codes both hold
        (
            imports(&["http://example.org/vs/a", "http://example.org/vs/b"]),
            in_104.intersection(&in_101).cloned().collect(),
            "value sets a and b",
        ),
    ] {
        assert_selection_less(
            &catalog,
            &resources,
            vec![isa(SCT, &top)],
            vec![exclude],
            &whole,
            &gone,
            what,
        );
    }
}

/// A value set imported by several others is walked once: a diamond of imports 24 levels
/// deep (each level two value sets importing both of the level below: 2^24 paths) answers at
/// once, and a chain of 40 imports whose last fails fails as the last does.
#[test]
fn import_diamonds_and_failing_chains_answer_promptly() {
    let catalog = invented_catalog(1);
    let url = |level: usize, i: usize| format!("http://example.org/vs/d{level}-{i}");
    let mut resources = vec![
        value_set(&url(0, 0), vec![isa(SCT, &code(101))]),
        value_set(&url(0, 1), vec![isa(SCT, &code(105))]),
    ];
    for level in 1..=24 {
        for i in 0..2 {
            let below = [url(level - 1, 0), url(level - 1, 1)];
            resources.push(value_set(
                &url(level, i),
                below.iter().map(|u| imports(&[u.as_str()])).collect(),
            ));
        }
    }
    let started = Instant::now();
    let top = [url(24, 0), url(24, 1)];
    let diamond = ok(expand(
        &catalog,
        &resources,
        top.iter().map(|u| imports(&[u.as_str()])).collect(),
        vec![],
        0,
        5_000,
    ));
    let direct = ok(expand(
        &catalog,
        &[],
        vec![isa(SCT, &code(101)), isa(SCT, &code(105))],
        vec![],
        0,
        5_000,
    ));
    let mut got = codes(&diamond);
    let mut want = codes(&direct);
    got.sort();
    want.sort();
    assert_eq!(got, want);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the diamond took {:?}",
        started.elapsed()
    );

    // a chain whose last value set has a filter the edition does not understand
    let chain = |depth: usize| {
        let mut resources = vec![value_set(
            "http://example.org/vs/chain0",
            vec![
                json!({"system":SCT,"filter":[{"property":"no-such-property","op":"=","value":"x"}]}),
            ],
        )];
        for d in 1..depth {
            resources.push(value_set(
                &format!("http://example.org/vs/chain{d}"),
                vec![imports(&[
                    format!("http://example.org/vs/chain{}", d - 1).as_str()
                ])],
            ));
        }
        let top = format!("http://example.org/vs/chain{}", depth - 1);
        expand(
            &catalog,
            &resources,
            vec![imports(&[top.as_str()])],
            vec![],
            0,
            10,
        )
    };
    let one = chain(1).expect_err("a missing code system");
    let started = Instant::now();
    let forty = chain(40).expect_err("a missing code system");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the chain took {:?}",
        started.elapsed()
    );
    assert_eq!((forty.status, &forty.code), (one.status, &one.code));
}

/// The SNOMED CT clinical finding subtree (some 129,000 codes) of six editions: the page and
/// the total, which add those of each edition (more than 600,000 codes in all, none needing
/// to be held).
#[test]
#[ignore = "requires the pinned SNOMED CT editions"]
fn six_snomed_editions_of_one_subtree_are_paged_and_counted() {
    let files = [
        "sct-intl-20260701-lo",
        "sct-intl-20250201-lo",
        "sct-us-20250901-lo",
        "sct-us-20240301-lo",
        "sct-us-20230301-lo",
        "sct-uk-20230412-lo",
    ];
    let catalog =
        Arc::new(Catalog::load(files.iter().map(|f| edition(f)).collect(), vec![]).unwrap());
    // each edition's version, from a page of it alone
    let versions: Vec<String> = files
        .iter()
        .map(|f| {
            let alone = edition_files::shared_catalog([edition(f)]);
            let answer = ok(expand(
                &alone,
                &[],
                vec![isa(SCT, "404684003")],
                vec![],
                0,
                1,
            ));
            answer["expansion"]["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["name"] == "used-codesystem")
                .and_then(|p| p["valueUri"].as_str())
                .and_then(|u| u.split_once('|'))
                .unwrap()
                .1
                .to_owned()
        })
        .collect();
    let each: Vec<u64> = versions
        .iter()
        .map(|v| {
            total(&ok(expand(
                &catalog,
                &[],
                vec![versioned(isa(SCT, "404684003"), v)],
                vec![],
                0,
                0,
            )))
        })
        .collect();
    let include: Vec<Value> = versions
        .iter()
        .map(|v| versioned(isa(SCT, "404684003"), v))
        .collect();
    let started = Instant::now();
    let counted = ok(expand(&catalog, &[], include.clone(), vec![], 0, 0));
    assert_eq!(total(&counted), each.iter().sum::<u64>());
    assert!(total(&counted) > 600_000);
    let page = ok(expand(&catalog, &[], include, vec![], 0, 10));
    assert_eq!(codes(&page).len(), 10);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
#[ignore = "requires the pinned LOINC editions"]
fn three_loinc_versions_are_counted() {
    let catalog = Arc::new(
        Catalog::load(
            vec![
                edition("loinc-2.81"),
                edition("loinc-2.82"),
                edition("loinc-2.83-ko"),
            ],
            vec![],
        )
        .unwrap(),
    );
    let each: Vec<u64> = ["2.81", "2.82", "2.83"]
        .iter()
        .map(|v| {
            total(&ok(expand(
                &catalog,
                &[],
                vec![json!({"system":LOINC,"version":v})],
                vec![],
                0,
                0,
            )))
        })
        .collect();
    let all = ok(expand(
        &catalog,
        &[],
        ["2.81", "2.82", "2.83"]
            .iter()
            .map(|v| json!({"system":LOINC,"version":v}))
            .collect(),
        vec![],
        0,
        0,
    ));
    assert_eq!(total(&all), each.iter().sum::<u64>());
}

/// An excluded value set of more than 100,000 codes is refused as too costly, as an imported
/// one is (FHIRsmith expands both up to that limit); a chain of 64 imports whose last is so
/// large is refused at once.
#[test]
#[ignore = "requires the pinned SNOMED CT International edition"]
fn too_costly_imports_are_refused_when_excluded_and_at_any_depth() {
    let catalog = edition_files::shared_catalog([edition("sct-intl-20260701-lo")]);
    let finding = value_set("http://example.org/vs/big0", vec![isa(SCT, "404684003")]);
    let refused = expand(
        &catalog,
        std::slice::from_ref(&finding),
        vec![isa(SCT, "138875005")],
        vec![imports(&["http://example.org/vs/big0"])],
        0,
        10,
    )
    .expect_err("too costly");
    assert_eq!((refused.status, refused.code.as_str()), (422, "too-costly"));
    // a smaller excluded value set is answered
    let disorder = value_set("http://example.org/vs/dis", vec![isa(SCT, "64572001")]);
    let by_filter = total(&ok(expand(
        &catalog,
        &[],
        vec![isa(SCT, "404684003")],
        vec![isa(SCT, "64572001")],
        0,
        0,
    ))) as usize;
    for offset in [0, by_filter / 2, by_filter - 5] {
        let answered = ok(expand(
            &catalog,
            std::slice::from_ref(&disorder),
            vec![isa(SCT, "404684003")],
            vec![imports(&["http://example.org/vs/dis"])],
            offset,
            50,
        ));
        let filtered = ok(expand(
            &catalog,
            &[],
            vec![isa(SCT, "404684003")],
            vec![isa(SCT, "64572001")],
            offset,
            50,
        ));
        assert_eq!(codes(&answered), codes(&filtered), "at {offset}");
    }
    let mut resources = vec![finding];
    for d in 1..64 {
        resources.push(value_set(
            &format!("http://example.org/vs/big{d}"),
            vec![imports(&[
                format!("http://example.org/vs/big{}", d - 1).as_str()
            ])],
        ));
    }
    let started = Instant::now();
    // Unoptimized debug builds have larger recursive frames across 64 nested ValueSet imports.
    let refused = std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            expand(
                &catalog,
                &resources,
                vec![imports(&["http://example.org/vs/big63"])],
                vec![],
                0,
                10,
            )
            .expect_err("too costly")
        })
        .unwrap()
        .join()
        .unwrap();
    assert_eq!((refused.status, refused.code.as_str()), (422, "too-costly"));
    assert!(started.elapsed() < Duration::from_secs(2));
}
