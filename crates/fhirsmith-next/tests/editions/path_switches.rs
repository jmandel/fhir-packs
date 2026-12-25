//! The server answers some requests by a different code path once a size is passed:
//! a text search's page is cut from the score tiers around it, while a list from the start
//! ranks every match; a filter selection of more than 4,096 concepts is paged without the
//! rank sort. These tests ask the same question both ways (or on both sides of each size)
//! and compare the answers.
//!
//! An explicit code list for SNOMED CT, LOINC or RxNorm is paged from a list index
//! (`View::listed_ordinals`, `direct_list`) at every size. The index used to be built
//! only for 1,024 to 60,000 entries; the list tests still compare neighbouring sizes
//! around those two numbers and check that each size builds an index.
//!
//! The tests that are not ignored run on an invented SNOMED CT edition
//! (`common/synthetic_snomed.rs`). The ignored ones repeat the list and text comparisons
//! on the pinned LOINC, RxNorm and SNOMED CT edition files.
//!
//! The last test covers the check made on each read of a stored descendant closure.
use crate::common::editions as edition_files;
use crate::common::synthetic_snomed as synthetic;
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use synthetic::*;

fn invented() -> &'static Path {
    static FILE: OnceLock<PathBuf> = OnceLock::new();
    FILE.get_or_init(cached_edition)
}

fn named(name: &str, key: &str, value: Value) -> Value {
    let mut p = json!({ "name": name });
    p[key] = value;
    p
}
fn text(query: &str) -> Value {
    named("filter", "valueString", json!(query))
}
fn page(offset: usize, count: usize) -> [Value; 2] {
    [
        named("offset", "valueInteger", json!(offset)),
        named("count", "valueInteger", json!(count)),
    ]
}
fn inline(value_set: &Value) -> Value {
    named("valueSet", "resource", value_set.clone())
}
fn by_url(url: &str) -> Value {
    named("url", "valueUri", json!(url))
}
fn definition(url: &str, include: Value) -> Value {
    json!({"resourceType":"ValueSet","url":url,"version":"1","status":"active",
        "compose":{"include":[include]}})
}

/// One `$expand`, with the two fields that differ on every call removed.
fn expand(catalog: &Arc<Catalog>, parameter: impl IntoIterator<Item = Value>) -> Value {
    let p =
        json!({"resourceType":"Parameters","parameter":parameter.into_iter().collect::<Vec<_>>()});
    let mut out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p)
        .unwrap_or_else(|e| panic!("{e:?}"));
    let expansion = out["expansion"].as_object_mut().unwrap();
    expansion.remove("identifier");
    expansion.remove("timestamp");
    out
}
fn rows(answer: &Value) -> &[Value] {
    answer["expansion"]["contains"]
        .as_array()
        .map_or(&[], Vec::as_slice)
}
fn codes(answer: &Value) -> Vec<&str> {
    rows(answer)
        .iter()
        .map(|r| r["code"].as_str().unwrap())
        .collect()
}
/// Everything in the answer except the rows, their count and the echoed paging parameters.
fn frame(answer: &Value) -> Value {
    let mut v = serde_json::Map::new();
    for (key, value) in answer.as_object().unwrap() {
        if matches!(key.as_str(), "url" | "id" | "version") {
            continue;
        }
        let mut value = if key == "expansion" {
            let kept = value.as_object().unwrap().iter();
            Value::Object(
                kept.filter(|(k, _)| !matches!(k.as_str(), "contains" | "total" | "offset"))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            )
        } else {
            value.clone()
        };
        if let Some(parameters) = value.get_mut("parameter").and_then(Value::as_array_mut) {
            parameters.retain(|p| !matches!(p["name"].as_str(), Some("offset" | "count")));
        }
        v.insert(key.clone(), value);
    }
    Value::Object(v)
}

/// `frame` without the declarations of the properties that the rows of one page carry
/// (a page with an inactive concept declares `status`; a page without one does not).
fn page_frame(answer: &Value) -> Value {
    let mut v = frame(answer);
    if let Some(extensions) = v["expansion"]["extension"].as_array_mut() {
        extensions.retain(|e| {
            e["url"] != "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.property"
        });
        if extensions.is_empty() {
            v["expansion"].as_object_mut().unwrap().remove("extension");
        }
    }
    v
}

/// The requests asked of every list: the whole answer, pages from the start and from later
/// offsets, with and without a text filter.
struct Ask {
    label: String,
    extra: Vec<Value>,
    /// (offset, count) pages that must equal the same span of the whole answer.
    pages: Vec<(usize, usize)>,
}
fn asks(boundary: usize, queries: &[&str]) -> Vec<Ask> {
    let mut asks = vec![Ask {
        label: "no filter".into(),
        extra: vec![],
        pages: vec![(0, 100), (boundary - 150, 200)],
    }];
    for query in queries {
        asks.push(Ask {
            label: format!("text '{query}'"),
            extra: vec![text(query)],
            pages: vec![(0, 20), (37, 20)],
        });
    }
    // `activeOnly` does not use the list index, and each such request for a 60,000-entry list
    // takes a second in an optimised build, so it is asked for the small lists only.
    if boundary < LARGEST_PAGE {
        asks.push(Ask {
            label: "active only".into(),
            extra: vec![named("activeOnly", "valueBoolean", json!(true))],
            pages: vec![(0, 100), (boundary - 400, 200)],
        });
    }
    asks
}

/// A count above the limit of 10,000 rows does not ask for a page, so a whole answer is read
/// in pages of that size. Returns the first page with every row and the total put into it.
const LARGEST_PAGE: usize = 10_000;
const WHOLE_LIMIT: usize = 100_000;
fn read_all(run: impl Fn(usize, usize) -> Value) -> Value {
    let mut first = run(0, LARGEST_PAGE);
    let mut all = rows(&first).to_vec();
    let mut last = first.clone();
    while rows(&last).len() == LARGEST_PAGE {
        last = run(all.len(), LARGEST_PAGE);
        assert_eq!(page_frame(&last), page_frame(&first));
        all.extend_from_slice(rows(&last));
    }
    // A page that is not full always says how many rows the whole answer has.
    assert_eq!(last["expansion"]["total"], all.len());
    first["expansion"]["total"] = json!(all.len());
    first["expansion"]["contains"] = Value::Array(all);
    first
}
/// A page gives the total unless it is full and the total is 10,000 or more, the rule
/// taken from FHIRsmith (`expand`, "reports a total for a paged expansion only while...").
fn assert_page_total(part: &Value, count: usize, total: usize, what: &str) {
    if rows(part).len() == count && total >= LARGEST_PAGE {
        assert!(part["expansion"].get("total").is_none(), "{what}: no total");
    } else {
        assert_eq!(part["expansion"]["total"], total, "{what}: total");
    }
}

/// Compares the answers for lists of `boundary - 1`, `boundary` and `boundary + 1` entries,
/// each list being the start of `entries`. Every list is asked for as a value set the
/// server holds and as a value set sent with the request, with answer reuse off and on.
/// Returns, per size, the whole answer to each ask (in `asks` order) for further checks.
fn compare_list_sizes(
    edition: &Path,
    system: &str,
    entries: &[Value],
    boundary: usize,
    queries: &[&str],
) -> Vec<(usize, Vec<Value>)> {
    let sizes = [boundary - 1, boundary, boundary + 1];
    assert!(entries.len() > boundary);
    let list = |n: usize| {
        definition(
            &format!("urn:test:list-{n}"),
            json!({"system":system,"concept":entries[..n]}),
        )
    };
    let catalog =
        Arc::new(Catalog::load(vec![edition.to_path_buf()], sizes.map(list).to_vec()).unwrap());
    let asks = asks(boundary, queries);
    let mut answers: Vec<(usize, Vec<Value>)> = Vec::new();
    for n in sizes {
        let inline_list = list(n);
        let url = format!("urn:test:list-{n}");
        let mut whole = Vec::new();
        for ask in &asks {
            let ask_for = |source: Value, offset: usize, count: usize, limit: Option<usize>| {
                let mut p = vec![source];
                p.extend(ask.extra.iter().cloned());
                p.extend(page(offset, count));
                p.extend(limit.map(|n| named("__Too-Costly-Threshold", "valueInteger", json!(n))));
                expand(&catalog, p)
            };
            let run =
                |source: Value, offset: usize, count: usize| ask_for(source, offset, count, None);
            // With a text filter a page must end within the limit, so the whole answer is read
            // with the limit the X-Too-Costly-Threshold header can ask for.
            let run_whole = |source: Value, offset: usize, count: usize| {
                ask_for(source, offset, count, Some(WHOLE_LIMIT))
            };
            catalog.reuse().configure("on").unwrap();
            let all = read_all(|offset, count| run_whole(by_url(&url), offset, count));
            let total = rows(&all).len();
            let what = format!("{system} list of {n}, {}", ask.label);
            let pages_agree = |source: &Value, what: &str| {
                for (offset, count) in &ask.pages {
                    let part = run(source.clone(), *offset, *count);
                    let what = format!("{what}: page at {offset}");
                    let expected = rows(&all).get(*offset..(offset + count).min(total));
                    assert_eq!(rows(&part), expected.unwrap_or(&[]), "{what}");
                    assert_page_total(&part, *count, total, &what);
                    assert_eq!(
                        page_frame(&part),
                        page_frame(&all),
                        "{what}: rest of the page"
                    );
                }
            };
            let whole_agrees = |source: &Value, what: &str| {
                let again = read_all(|offset, count| run_whole(source.clone(), offset, count));
                assert_eq!(rows(&again), rows(&all), "{what}: whole answer");
                assert_eq!(frame(&again), frame(&all), "{what}: rest of the answer");
            };
            let (held, sent) = (by_url(&url), inline(&inline_list));
            // The whole answer above filled the reuse layers; these pages read from them.
            pages_agree(&held, &format!("{what}, held by the server, reuse on"));
            pages_agree(&sent, &format!("{what}, sent with the request, reuse on"));
            whole_agrees(
                &held,
                &format!("{what}, held by the server, reuse on again"),
            );
            whole_agrees(&sent, &format!("{what}, sent with the request, reuse on"));
            catalog.reuse().configure("off").unwrap();
            pages_agree(&held, &format!("{what}, held by the server, reuse off"));
            pages_agree(&sent, &format!("{what}, sent with the request, reuse off"));
            whole_agrees(&held, &format!("{what}, held by the server, reuse off"));
            whole_agrees(&sent, &format!("{what}, sent with the request, reuse off"));
            whole.push(all);
        }
        answers.push((n, whole));
    }
    // The smaller list's answer is the larger list's answer without the added entries.
    for pair in answers.windows(2) {
        let ((small, a), (large, b)) = (&pair[0], &pair[1]);
        let added: HashSet<&str> = entries[*small..*large]
            .iter()
            .map(|e| e["code"].as_str().unwrap())
            .collect();
        for ((ask, a), b) in asks.iter().zip(a).zip(b) {
            let what = format!("{system} lists of {small} and {large}, {}", ask.label);
            let shared: Vec<&Value> = rows(b)
                .iter()
                .filter(|r| !added.contains(r["code"].as_str().unwrap()))
                .collect();
            assert_eq!(
                rows(a).iter().collect::<Vec<_>>(),
                shared,
                "{what}: rows for the shared entries, in order"
            );
            assert_eq!(frame(a), frame(b), "{what}: rest of the answer");
        }
    }
    // Every size is paged from a list index: the list held by the server and the list sent
    // with the request (compiled from the index the request's view made of it) each build one.
    let layer = &catalog.reuse().listed_ordinals;
    assert_eq!(
        layer.stores(),
        2 * sizes.len() as u64,
        "lists that built a list index"
    );
    answers
}

/// Entry `k` of the invented list: an active concept, except that some entries are
/// inactive concepts, some are codes the edition does not have, and some carry a display
/// of their own.
fn invented_entry(k: usize) -> (Value, Option<u32>) {
    if k % 501 == 250 {
        return (json!({"code": format!("99{k}")}), None);
    }
    let id = if k % 211 == 7 && k / 211 < 150 {
        ACTIVE + 1 + (k / 211) as u32
    } else {
        1 + ((k as u64 * 37) % u64::from(ACTIVE)) as u32
    };
    let mut entry = json!({"code": code(id)});
    if k % 97 == 5 {
        entry["display"] = json!(format!("Zulu entry {k}"));
    }
    (entry, Some(id))
}

fn invented_lists_agree_around(boundary: usize) {
    let listed: Vec<(Value, Option<u32>)> = (0..=boundary).map(invented_entry).collect();
    let entries: Vec<Value> = listed.iter().map(|(e, _)| e.clone()).collect();
    for (entry, id) in &listed[boundary - 1..] {
        assert!(id.is_some() && entry.get("display").is_none());
    }
    let queries: &[&str] = if boundary < LARGEST_PAGE {
        &[
            "alpha",
            "alpha beta",
            "gamm",
            "zulu",
            "minor minor minor",
            "kappa",
        ]
    } else {
        &["alpha beta", "gamm", "zulu"]
    };
    let answers = compare_list_sizes(invented(), SCT, &entries, boundary, queries);
    // What the answers must be, worked out from how the edition was made.
    for (n, whole) in &answers {
        let known: Vec<(&Value, u32)> = listed[..*n]
            .iter()
            .filter_map(|(e, id)| Some((e, (*id)?)))
            .collect();
        // A row has the edition's display, whatever display the list gave the entry.
        let expected: Vec<(String, String, bool)> = known
            .iter()
            .map(|(_, id)| (code(*id), display(*id), *id > ACTIVE))
            .collect();
        let got = |answer: &Value| -> Vec<(String, String, bool)> {
            rows(answer)
                .iter()
                .map(|r| {
                    assert_eq!(r["system"], SCT);
                    (
                        r["code"].as_str().unwrap().to_owned(),
                        r["display"].as_str().unwrap().to_owned(),
                        r["inactive"] == true,
                    )
                })
                .collect()
        };
        assert_eq!(got(&whole[0]), expected, "list of {n}: rows in list order");
        let active: Vec<_> = expected.iter().filter(|r| !r.2).cloned().collect();
        if let Some(answer) = whole.get(queries.len() + 1) {
            assert_eq!(
                got(answer),
                active,
                "list of {n}: active rows in list order"
            );
        }
        let unknown = listed[..*n].iter().filter(|(_, id)| id.is_none()).count();
        let warning = whole[0]["contained"].to_string();
        for (entry, id) in &listed[..*n] {
            if id.is_none() {
                assert!(
                    warning.contains(entry["code"].as_str().unwrap()),
                    "list of {n}"
                );
            }
        }
        assert!(unknown > 0);
        // A text filter keeps the entries whose own display or edition names have every
        // word of the query, a query word matching the start of a name word.
        for (query, answer) in queries.iter().zip(&whole[1..]) {
            let wanted: Vec<&str> = query.split(' ').collect();
            let expected: HashSet<String> = known
                .iter()
                .filter(|(entry, id)| {
                    let mut names = words(*id);
                    names.push("finding");
                    let own = entry["display"].as_str().unwrap_or("").to_lowercase();
                    wanted
                        .iter()
                        .all(|q| names.iter().any(|w| w.starts_with(q)))
                        || wanted
                            .iter()
                            .all(|q| own.split(' ').any(|w| w.starts_with(q)))
                })
                .map(|(_, id)| code(*id))
                .collect();
            let got: HashSet<String> = codes(answer).into_iter().map(str::to_owned).collect();
            assert_eq!(
                got.len(),
                rows(answer).len(),
                "list of {n}, '{query}': no row twice"
            );
            assert_eq!(got, expected, "list of {n}, text '{query}'");
        }
    }
}

#[test]
fn lists_of_1023_1024_and_1025_entries_give_the_same_rows_for_shared_entries() {
    invented_lists_agree_around(1024);
}

// Each request for a 60,000-entry list takes a second or two in an unoptimised build and
// this test makes several hundred of them, so it runs only under `cargo test --release`.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "several minutes unoptimised; run with --release"
)]
fn lists_of_59999_60000_and_60001_entries_give_the_same_rows_for_shared_entries() {
    invented_lists_agree_around(60_000);
}

fn invented_catalog() -> Arc<Catalog> {
    Arc::new(Catalog::load(vec![invented().to_path_buf()], vec![]).unwrap())
}
fn filtered(system: &str, property: &str, op: &str, value: &str) -> Value {
    inline(&definition(
        "urn:test:selection",
        json!({"system":system,"filter":[{"property":property,"op":op,"value":value}]}),
    ))
}
fn all_of(system: &str) -> Value {
    inline(&definition("urn:test:all", json!({"system":system})))
}

/// Asks every page request and compares its rows with the same span of a longer page from
/// the start (10,000 rows: the whole answer when it has fewer, else a page whose last rank
/// tier is cut elsewhere), and the rest of the answer with that page's. A text search pages
/// its ranked list by cutting the score tiers around the page, a list from the start by
/// ranking it all, so each page is checked against an order computed another way.
fn compare_text_pages_with_longer_page(
    catalog: &Arc<Catalog>,
    requests: &[(String, Vec<Value>, usize, usize)],
) {
    let mut rows_compared = 0;
    let mut longer: std::collections::HashMap<String, Value> = Default::default();
    for (label, base, offset, count) in requests {
        let key = serde_json::to_string(base).unwrap();
        let reference = longer.entry(key).or_insert_with(|| {
            let mut p = base.clone();
            p.extend(page(0, LARGEST_PAGE));
            expand(catalog, p)
        });
        let mut p = base.clone();
        p.extend(page(*offset, *count));
        let answer = expand(catalog, p);
        let all = rows(reference);
        let span = &all[(*offset).min(all.len())..(offset + count).min(all.len())];
        if offset + count <= LARGEST_PAGE {
            assert_eq!(rows(&answer), span, "{label}: rows against the longer page");
        }
        // (`page_frame` leaves a null `extension` where the answer had none)
        let around = |a: &Value| {
            let mut v = page_frame(a);
            let expansion = v["expansion"].as_object_mut().unwrap();
            if expansion.get("extension").is_some_and(Value::is_null) {
                expansion.remove("extension");
            }
            v
        };
        assert_eq!(
            around(&answer),
            around(reference),
            "{label}: the answer around the rows"
        );
        if let (Some(a), Some(b)) = (
            answer["expansion"].get("total"),
            reference["expansion"].get("total"),
        ) {
            assert_eq!(a, b, "{label}: total");
        }
        rows_compared += rows(&answer).len();
    }
    assert!(rows_compared > 0);
}

fn text_requests(
    system: &str,
    queries: &[&str],
    scopes: &[(&str, Value)],
    later_offset: usize,
) -> Vec<(String, Vec<Value>, usize, usize)> {
    let mut requests = Vec::new();
    let sources = std::iter::once(("whole system", all_of(system))).chain(scopes.iter().cloned());
    for (scope, source) in sources {
        for query in queries {
            for (offset, count) in [(0, 10), (10, 10), (later_offset, 25), (0, 0)] {
                for active_only in [false, true] {
                    let mut p = vec![source.clone(), text(query)];
                    if active_only {
                        p.push(named("activeOnly", "valueBoolean", json!(true)));
                    }
                    requests.push((
                        format!("{scope}, '{query}', offset {offset}, count {count}, active only {active_only}"),
                        p,
                        offset,
                        count,
                    ));
                }
            }
        }
    }
    requests
}

#[test]
fn text_search_pages_equal_the_same_span_of_a_longer_page() {
    let scopes = [
        (
            "is-a of 9,001",
            filtered(SCT, "concept", "is-a", &code(ROOTS[3].0)),
        ),
        (
            "attribute of 4,097",
            filtered(SCT, ATTRIBUTE, "=", &code(TARGETS[2].0)),
        ),
    ];
    let queries = [
        "kappa",
        "alpha",
        "ALPHA",
        "alpha beta",
        "beta gammaray minor",
        "gamm",
        "min gam",
        "50",
    ];
    compare_text_pages_with_longer_page(
        &invented_catalog(),
        &text_requests(SCT, &queries, &scopes, 4090),
    );
}

fn by_code(ids: impl IntoIterator<Item = u32>) -> Vec<String> {
    let mut codes: Vec<String> = ids.into_iter().map(code).collect();
    codes.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
    codes
}

/// Text matches are ranked by score, then by code (shorter first). The rule is the same
/// with 4,095, 4,096 and 4,097 matches: `Edition::sql_page_ids` has no size switch on the
/// text path. (The 4,096 switch is on selections without text; see the next test.)
#[test]
fn text_matches_keep_one_order_below_at_and_above_4096_matches() {
    let catalog = invented_catalog();
    for reuse in ["off", "on"] {
        catalog.reuse().configure(reuse).unwrap();
        // Whole-system search. Every match has the same name, so the same score, and the
        // order is the code order. The answer has no total, so a page larger than the
        // matches shows them all.
        for (word, ids) in SAME_NAME {
            let what = format!("'{word}', reuse {reuse}");
            let all = expand(
                &catalog,
                [vec![all_of(SCT), text(word)], page(0, 5000).to_vec()].concat(),
            );
            let expected = by_code(ids.clone());
            assert!((4095..=4097).contains(&expected.len()));
            assert_eq!(codes(&all), expected, "{what}: every match in code order");
            for (offset, count) in [(0, 10), (4090, 10), (4000, 200)] {
                let part = expand(
                    &catalog,
                    [vec![all_of(SCT), text(word)], page(offset, count).to_vec()].concat(),
                );
                let end = (offset + count).min(expected.len());
                assert_eq!(
                    codes(&part),
                    expected[offset..end],
                    "{what}: page at {offset}"
                );
            }
        }
        // Search inside a hierarchy. The three hierarchies are nested and hold 4,095, 4,096
        // and 4,097 concepts with "alpha" in names of different lengths, so scores differ.
        let mut answers: Vec<(u32, Value)> = Vec::new();
        for (expected, (root, ids)) in (4095..).zip(&ROOTS[4..]) {
            let source = filtered(SCT, "concept", "is-a", &code(*root));
            let what = format!("'alpha' under {root}, reuse {reuse}");
            let all = expand(
                &catalog,
                [vec![source.clone(), text("alpha")], page(0, 5000).to_vec()].concat(),
            );
            assert_eq!(all["expansion"]["total"], expected, "{what}");
            let matching: HashSet<String> =
                ids.clone().filter(|id| id % 2 == 0).map(code).collect();
            assert_eq!(
                codes(&all)
                    .into_iter()
                    .map(str::to_owned)
                    .collect::<HashSet<_>>(),
                matching,
                "{what}"
            );
            // Equal names have equal scores, so among them the order is the code order.
            let mut last = std::collections::HashMap::<&str, &str>::new();
            for row in rows(&all) {
                let (name, code) = (
                    row["display"].as_str().unwrap(),
                    row["code"].as_str().unwrap(),
                );
                if let Some(before) = last.insert(name, code) {
                    assert!(
                        (before.len(), before) < (code.len(), code),
                        "{what}: {before} before {code}"
                    );
                }
            }
            for (offset, count) in [(0, 10), (4090, 10), (2000, 300)] {
                let part = expand(
                    &catalog,
                    [
                        vec![source.clone(), text("alpha")],
                        page(offset, count).to_vec(),
                    ]
                    .concat(),
                );
                let end = (offset + count).min(expected);
                assert_eq!(
                    rows(&part),
                    &rows(&all)[offset..end],
                    "{what}: page at {offset}"
                );
                assert_eq!(
                    part["expansion"]["total"], expected,
                    "{what}: page at {offset}"
                );
            }
            answers.push((*root, all));
        }
        for pair in answers.windows(2) {
            let ((small, a), (large, b)) = (&pair[0], &pair[1]);
            let in_small: HashSet<&str> = codes(a).into_iter().collect();
            let shared: Vec<&Value> = rows(b)
                .iter()
                .filter(|r| in_small.contains(r["code"].as_str().unwrap()))
                .collect();
            assert_eq!(
                rows(a).iter().collect::<Vec<_>>(),
                shared,
                "'alpha' under {small} and under {large}, reuse {reuse}: shared rows in order"
            );
            assert_eq!(shared.len() + 1, rows(b).len());
        }
    }
}

/// A selection made by a filter, with no text, is put in a different order once it has more
/// than 4,096 concepts (`Edition::sql_page_ids`, `broad_hierarchy_page`):
///
/// - up to 4,096 concepts: ascending code (the edition's stored rank), an is-a root first;
/// - more than 4,096: ascending concept id (the order of the edition file), root first.
///
/// With `fhirsmith_expansion_order` on, every filter selection is in ascending code order at
/// every size, an is-a root first. That is FHIRsmith's order for a hierarchy and for an
/// attribute filter alike (tx/cs/cs-snomed.js `filterIsA`, `#ensurePopulated`), so two nested
/// selections either side of 4,096 list their shared concepts in the same order. With the
/// setting off the cheaper stored order above 4,096 stays.
#[test]
fn filter_selections_change_order_above_4096_concepts() {
    let rank = rank();
    let by_rank = |ids: std::ops::RangeInclusive<u32>| -> Vec<String> {
        let mut ids: Vec<u32> = ids.collect();
        ids.sort_by_key(|id| rank[*id as usize]);
        ids.into_iter().map(code).collect()
    };
    let by_id = |ids: std::ops::RangeInclusive<u32>| -> Vec<String> { ids.map(code).collect() };
    for fhirsmith_order in [false, true] {
        let catalog = Arc::new(
            Catalog::load(vec![invented().to_path_buf()], vec![])
                .unwrap()
                .with_fhirsmith_expansion_order(fhirsmith_order),
        );
        let check = |source: Value, expected: Vec<String>, what: String| {
            let all = expand(
                &catalog,
                [vec![source.clone()], page(0, 10_000).to_vec()].concat(),
            );
            assert_eq!(all["expansion"]["total"], expected.len(), "{what}");
            assert_eq!(codes(&all), expected, "{what}");
            for (offset, count) in [(0, 10), (4090, 10), (1000, 500), (expected.len(), 10)] {
                let part = expand(
                    &catalog,
                    [vec![source.clone()], page(offset, count).to_vec()].concat(),
                );
                let end = (offset + count).min(expected.len());
                assert_eq!(
                    codes(&part),
                    expected[offset..end],
                    "{what}: page at {offset}"
                );
            }
        };
        for (root, ids) in &ROOTS[..4] {
            let size = ids.clone().count() + 1;
            let mut expected = vec![code(*root)];
            expected.extend(if size <= 4096 || fhirsmith_order {
                by_rank(ids.clone())
            } else {
                by_id(ids.clone())
            });
            check(
                filtered(SCT, "concept", "is-a", &code(*root)),
                expected,
                format!("is-a selection of {size}, FHIRsmith order {fhirsmith_order}"),
            );
        }
        for (target, ids) in &TARGETS {
            let size = ids.clone().count();
            let expected = if size <= 4096 || fhirsmith_order {
                by_rank(ids.clone())
            } else {
                by_id(ids.clone())
            };
            check(
                filtered(SCT, ATTRIBUTE, "=", &code(*target)),
                expected,
                format!("attribute selection of {size}, FHIRsmith order {fhirsmith_order}"),
            );
        }
    }
    // The two orders really differ on this edition, so the assertions above tell them apart.
    assert_ne!(by_rank(ROOTS[0].1.clone()), by_id(ROOTS[0].1.clone()));
}

fn pinned_edition(file: &str) -> PathBuf {
    let dir = edition_files::fixtures_dir();
    dir.join(format!("{file}.db"))
}
const LOINC: &str = "http://loinc.org";
const RXNORM: &str = "http://www.nlm.nih.gov/research/umls/rxnorm";
const PINNED: [(&str, &str, [&str; 3]); 3] = [
    (
        "sct-intl-20250201-lo",
        SCT,
        ["heart", "acute pain", "fract"],
    ),
    (
        "loinc-2.83-ko",
        LOINC,
        ["glucose", "blood pressure", "hemo"],
    ),
    (
        "rxnorm-03022026-disp",
        RXNORM,
        ["aspirin", "oral tablet", "amox"],
    ),
];

/// 60,001 codes spread evenly over an edition file and listed out of file order, inactive
/// concepts included, with a code the edition does not have near the start.
fn spread_codes(edition: &Path) -> Vec<Value> {
    let db =
        rusqlite::Connection::open_with_flags(edition, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let total: usize = db
        .query_row("SELECT count(*) FROM concept", [], |r| r.get(0))
        .unwrap();
    let step = total / 60_001;
    assert!(step >= 1, "edition has fewer than 60,001 concepts");
    let mut entries: Vec<Value> = db
        .prepare(
            "SELECT code FROM concept WHERE id % ?1 = 0 ORDER BY id % 1009, id DESC LIMIT 60001",
        )
        .unwrap()
        .query_map([step], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|code| json!({"code": code.unwrap()}))
        .collect();
    assert_eq!(entries.len(), 60_001);
    entries[17] = json!({"code":"no-such-code-17"});
    entries
}

fn check_pinned_edition_list_boundary(file: &str, system: &str, queries: &[&str], boundary: usize) {
    let edition = pinned_edition(file);
    let entries = spread_codes(&edition);
    let answers = compare_list_sizes(&edition, system, &entries, boundary, queries);
    for (n, whole) in &answers {
        let sizes: Vec<usize> = whole.iter().map(|a| rows(a).len()).collect();
        eprintln!("{file}: list of {n}: rows per question {sizes:?}");
        assert!(sizes[0] > 0, "{file}: empty list answer");
        assert!(
            whole[0]["contained"]
                .to_string()
                .contains("no-such-code-17")
        );
    }
}

#[test]
#[ignore = "requires pinned edition databases"]
fn pinned_edition_lists_sct_around_1024_entries() {
    let (file, system, queries) = PINNED[0];
    check_pinned_edition_list_boundary(file, system, &queries, 1024);
}

#[test]
#[ignore = "requires pinned edition databases"]
fn pinned_edition_lists_sct_around_60000_entries() {
    let (file, system, queries) = PINNED[0];
    check_pinned_edition_list_boundary(file, system, &queries, 60_000);
}

#[test]
#[ignore = "requires pinned edition databases"]
fn pinned_edition_lists_loinc_around_1024_entries() {
    let (file, system, queries) = PINNED[1];
    check_pinned_edition_list_boundary(file, system, &queries, 1024);
}

#[test]
#[ignore = "requires pinned edition databases"]
fn pinned_edition_lists_loinc_around_60000_entries() {
    let (file, system, queries) = PINNED[1];
    check_pinned_edition_list_boundary(file, system, &queries, 60_000);
}

#[test]
#[ignore = "requires pinned edition databases"]
fn pinned_edition_lists_rxnorm_around_1024_entries() {
    let (file, system, queries) = PINNED[2];
    check_pinned_edition_list_boundary(file, system, &queries, 1024);
}

#[test]
#[ignore = "requires pinned edition databases"]
fn pinned_edition_lists_rxnorm_around_60000_entries() {
    let (file, system, queries) = PINNED[2];
    check_pinned_edition_list_boundary(file, system, &queries, 60_000);
}

#[test]
#[ignore = "requires pinned edition databases"]
fn pinned_edition_text_search_pages_equal_the_same_span_of_a_longer_page() {
    let scopes = [
        vec![
            (
                "is-a clinical finding",
                filtered(SCT, "concept", "is-a", "404684003"),
            ),
            ("ECL", filtered(SCT, "constraint", "=", "<<71388002")),
        ],
        vec![("COMPONENT", filtered(LOINC, "ORDER_OBS", "=", "Both"))],
        vec![("TTY", filtered(RXNORM, "TTY", "=", "SCD"))],
    ];
    for ((file, system, queries), scopes) in PINNED.into_iter().zip(scopes) {
        let catalog = edition_files::shared_catalog([pinned_edition(file)]);
        let mut queries = queries.to_vec();
        queries.extend(["a", "of the", "zzzqqq"]);
        compare_text_pages_with_longer_page(
            &catalog,
            &text_requests(system, &queries, &scopes, 300),
        );
    }
}

/// A stored descendant closure is checked each time it is read, so a damaged one is
/// refused by the first request, by later requests through the same reader, and with
/// answer reuse on or off; the other closures in the file are still served.
#[test]
fn a_damaged_closure_is_refused_on_every_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("damaged-sct.db");
    std::fs::copy(invented(), &path).unwrap();
    let (damaged, sound) = (ROOTS[0].0, ROOTS[1].0);
    // Swap two members of the closure, so that its values are no longer ascending.
    let db = rusqlite::Connection::open(&path).unwrap();
    // the descendant sets: v5 concept_set, tx-terminology/1 ix_set (node-valued)
    let format1: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='ix_set')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let table = if format1 { "ix_set" } else { "concept_set" };
    let key = if format1 { " AND value_kind=1" } else { "" };
    let find = format!("SELECT data FROM {table} WHERE kind=4 AND property_id=0 AND value=?1{key}");
    let mut blob: Vec<u8> = db.query_row(&find, [damaged], |r| r.get(0)).unwrap();
    let end = blob.len();
    blob.swap(end - 4, end - 2);
    blob.swap(end - 3, end - 1);
    let changed = db
        .execute(
            &format!("UPDATE {table} SET data=?2 WHERE kind=4 AND property_id=0 AND value=?1{key}"),
            rusqlite::params![damaged, blob],
        )
        .unwrap();
    assert_eq!(changed, 1);
    drop(db);
    let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());
    let ask = |root: u32, extra: Vec<Value>| {
        let mut parameter = vec![filtered(SCT, "concept", "is-a", &code(root))];
        parameter.extend(extra);
        parameter.extend(page(0, 10));
        let p = json!({"resourceType":"Parameters","parameter":parameter});
        execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p)
    };
    for reuse in ["off", "on"] {
        catalog.reuse().configure(reuse).unwrap();
        for attempt in 1..=3 {
            for extra in [vec![], vec![text("alpha")]] {
                let what = format!("reuse {reuse}, attempt {attempt}, {extra:?}");
                let refused = ask(damaged, extra.clone());
                assert!(
                    format!("{refused:?}").contains("unsorted roaring array"),
                    "{what}: {refused:?}"
                );
                let served = ask(sound, extra).unwrap_or_else(|e| panic!("{what}: {e:?}"));
                assert_eq!(rows(&served).len(), 10, "{what}");
            }
        }
    }
}
