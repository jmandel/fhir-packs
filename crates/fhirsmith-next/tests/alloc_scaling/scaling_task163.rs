//! Task 163: the expansions that were still slower than cold JS do bounded work per row. Counted, not timed: SQLite rows a traced request reads
//! (`sqlRows` of the trace's root span, every statement on the edition connections) and
//! allocations made on the request's thread.
//!
//! - An RxNorm filter page reads the flat rows (code, display, status) of its codes, not every
//!   designation, relation and literal of each (it was nested by parent, which RxNorm has
//!   none of): at most a few rows per code, the same at n and 4n codes.
//! - An ECL refinement on the SQL path reads only the relations of the attributes it names,
//!   keyed by (concept, attribute), not every relation of every candidate. The first
//!   refinement with enough candidates reads the edition's refinable links once to build the
//!   in-memory link index (task 184); later ones read almost nothing.
//! - A plain SNOMED CT page streams its rows from the display and status
//!   read with its codes: allocations grow linearly, a handful per row, and the bytes are those
//!   of the JSON answer.
//!
//! On the pinned fixture editions (`fixtures/` in FHIRSMITH_EDITIONS, tests/common/editions.rs):
//! cargo test --release --test scaling_task163 -- --include-ignored
use crate::common::editions as edition_files;
use fhirsmith_next::{Catalog, edition::typed::RequestScope, engine, trace};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

const SCT: &str = "http://snomed.info/sct";
const RXN: &str = "http://www.nlm.nih.gov/research/umls/rxnorm";

fn edition(file: &str) -> PathBuf {
    edition_files::fixtures_dir().join(format!("{file}.db"))
}
fn catalog() -> &'static Arc<Catalog> {
    static C: OnceLock<Arc<Catalog>> = OnceLock::new();
    C.get_or_init(|| {
        Arc::new(
            Catalog::load(
                vec![
                    edition("sct-intl-20260701-lo"),
                    edition("rxnorm-03022026-disp"),
                ],
                vec![],
            )
            .unwrap(),
        )
    })
}
fn expand(include: Value, count: usize) -> Value {
    json!({"resourceType":"Parameters","parameter":[
        {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "url":"http://example.org/fhir/ValueSet/t163","compose":{"include":[include]}}},
        {"name":"count","valueInteger":count}]})
}

/// A catalog of SNOMED CT International alone that no other test reads: its edition has not
/// built the refinement link index (`LinkCsr`) until a request of the test does.
fn fresh_catalog() -> Arc<Catalog> {
    Arc::new(Catalog::load(vec![edition("sct-intl-20260701-lo")], vec![]).unwrap())
}

/// The answer and the SQLite rows the request read (a cold trace: no answer reuse).
fn rows_read(params: &Value) -> (Value, u64) {
    rows_read_on(catalog(), params)
}
fn rows_read_on(catalog: &Arc<Catalog>, params: &Value) -> (Value, u64) {
    let _scope = trace::scope();
    let _request = RequestScope::start(false);
    trace::begin(
        trace::Mode::parse("cold").unwrap(),
        Instant::now(),
        "POST",
        "/ValueSet/$expand",
        "/r4/ValueSet/$expand",
    );
    let answer = {
        let view = catalog.view(vec![], params);
        engine::execute(&view, "ValueSet", "expand", params).unwrap()
    };
    let t = trace::finish(trace::summarise(&answer, 200)).expect("a trace");
    let rows = t["spans"]
        .as_array()
        .and_then(|spans| spans.iter().find(|s| s["parent"].is_null()))
        .and_then(|root| root["sqlRows"].as_u64())
        .expect("the root span's sqlRows");
    (answer, rows)
}
fn contains(answer: &Value) -> usize {
    answer["expansion"]["contains"]
        .as_array()
        .map_or(0, Vec::len)
}

#[test]
#[ignore = "requires the pinned RxNorm fixture"]
fn an_rxnorm_filter_page_reads_flat_rows() {
    let include =
        json!({"system":RXN,"filter":[{"property":"has_ingredient","op":"=","value":"CUI:161"}]});
    // (the whole selection fits on the page, so the page has a total and could nest)
    let (small, few) = rows_read(&expand(include.clone(), 2000));
    let n = contains(&small);
    assert!(n > 500, "{n} rows");
    assert!(
        small["expansion"]["contains"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row.get("contains").is_none()),
        "RxNorm rows are not nested"
    );
    eprintln!("RxNorm has_ingredient page: {n} rows, {few} SQLite rows read");
    // flat rows: the selection, the codes, one row per code and the status rows of the
    // inactive ones (each concept's designations, links and literals were 19,331 rows here)
    assert!(few as usize <= 4 * n, "{few} rows read for {n} codes");
}

/// The active links of `attributes` from the descendants of `focus` (`count`), and every
/// active link of those descendants (`all`).
fn descendant_links(db: &rusqlite::Connection, focus: &str, attributes: &[&str]) -> (u64, u64) {
    let named = attributes
        .iter()
        .map(|a| format!("'{a}'"))
        .collect::<Vec<_>>()
        .join(",");
    db.query_row(
        &format!(
            "WITH RECURSIVE d(id) AS (SELECT l.subject_id FROM ix_in l JOIN concept c ON c.id=l.target_id \
             WHERE c.code=?1 AND l.property_id=(SELECT id FROM property WHERE code='116680003') AND l.active=1 \
             UNION SELECT l.subject_id FROM d JOIN ix_in l ON l.target_id=d.id \
             AND l.property_id=(SELECT id FROM property WHERE code='116680003') AND l.active=1) \
             SELECT (SELECT count(*) FROM link l WHERE l.subject_id IN (SELECT id FROM d) AND l.active=1 \
             AND l.property_id IN (SELECT id FROM property WHERE code IN ({named}))), \
             (SELECT count(*) FROM link l WHERE l.subject_id IN (SELECT id FROM d) AND l.active=1)"
        ),
        [focus],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap()
}
fn grouped_wildcard(focus: &str) -> Value {
    // two attributes in one group, every value
    json!({"system":SCT,"filter":[{"property":"constraint","op":"=",
        "value":format!("< {focus} : {{ 363698007 = *, 116676008 = * }}")}]})
}
fn sct_db() -> rusqlite::Connection {
    rusqlite::Connection::open_with_flags(
        edition("sct-intl-20260701-lo"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap()
}

#[test]
#[ignore = "requires the pinned SNOMED CT International fixture"]
fn a_refinement_reads_only_its_attributes_relations() {
    // On the SQL path (an edition whose link index is not built, and fewer candidates than
    // build it): each candidate's links of the two attributes are read, by (concept,
    // attribute), not every relation of every candidate.
    let catalog = fresh_catalog();
    let db = sct_db();
    // (what the edition reads once, for any request, is not counted against a refinement)
    let is_a =
        json!({"system":SCT,"filter":[{"property":"concept","op":"is-a","value":"22298006"}]});
    rows_read_on(&catalog, &expand(is_a, 1));
    for focus in ["22298006", "73211009", "38341003"] {
        let (answer, rows) = rows_read_on(&catalog, &expand(grouped_wildcard(focus), 10));
        let (links, all) = descendant_links(&db, focus, &["363698007", "116676008"]);
        eprintln!(
            "< {focus} grouped wildcard refinement (SQL path): {rows} SQLite rows read, \
             {links} links of the two attributes, {all} links in all"
        );
        assert!(contains(&answer) > 0);
        // (reading every relation of the candidates would be `all` rows and more)
        assert!(rows <= links + 100, "{rows} rows read, {links} links");
    }
}

#[test]
#[ignore = "requires the pinned SNOMED CT International fixture"]
fn the_first_large_refinement_builds_the_link_index_once() {
    // The first refinement with enough candidates reads the edition's active refinable links
    // once to build the link index (SQLite steps through every row of `link` for it; the
    // trace counts the rows returned); later refinements read almost nothing.
    let catalog = fresh_catalog();
    let db = sct_db();
    let edition_links: u64 = db
        .query_row(
            "SELECT count(*) FROM link WHERE active=1 AND property_id IN \
             (SELECT id FROM property WHERE shape='link' AND refinable=1 AND subsumption=0)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let edition_literals: u64 = db
        .query_row(
            "SELECT count(*) FROM literal WHERE active=1 AND property_id IN \
             (SELECT id FROM property WHERE shape='literal' AND refinable=1)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let edition_csr_rows = edition_links + edition_literals;
    for (i, focus) in ["64572001", "404684003", "64572001"]
        .into_iter()
        .enumerate()
    {
        let (answer, rows) = rows_read_on(&catalog, &expand(grouped_wildcard(focus), 10));
        let (links, _) = descendant_links(&db, focus, &["363698007", "116676008"]);
        eprintln!(
            "request {i}, < {focus} grouped wildcard refinement: {rows} SQLite rows read, \
             {links} links of the two attributes, {edition_links} active refinable links + \
             {edition_literals} active refinable literals in the edition"
        );
        assert_eq!(contains(&answer), 10);
        if i == 0 {
            // (747,922 rows in International 20260701: links + refinable concrete literals once)
            assert!(
                rows <= edition_csr_rows + 10_000,
                "{rows} rows read, {edition_csr_rows} active refinable CSR rows"
            );
        } else {
            assert!(rows <= links + 10_000, "{rows} rows read, {links} links");
        }
    }
}

/// The serialized wire answer and the allocations made producing it (outside a trace, so the
/// flat page streams).
fn wire(params: &Value) -> (Vec<u8>, u64) {
    let _request = RequestScope::start(false);
    let view = catalog().view(vec![], params);
    let before = crate::allocation_count();
    let out = engine::execute_release_wire(
        fhirsmith_next::release::Release::R4,
        &view,
        "ValueSet",
        "expand",
        params,
        true,
    )
    .unwrap();
    let bytes = serde_json::to_vec(&out).unwrap();
    let made = crate::allocation_count() - before;
    (bytes, made)
}
fn masked(mut v: Value) -> Value {
    v["expansion"]["identifier"] = Value::Null;
    v["expansion"]["timestamp"] = Value::Null;
    v
}

#[test]
#[ignore = "requires the pinned SNOMED CT International fixture"]
fn a_plain_page_streams_its_rows() {
    let include =
        json!({"system":SCT,"filter":[{"property":"concept","op":"is-a","value":"64572001"}]});
    let (small, large) = (expand(include.clone(), 1000), expand(include, 4000));
    wire(&small);
    let (bytes_small, a) = wire(&small);
    let (bytes_large, b) = wire(&large);
    // the same answer as the JSON value the engine builds
    for (bytes, params) in [(&bytes_small, &small), (&bytes_large, &large)] {
        let _request = RequestScope::start(false);
        let view = catalog().view(vec![], params);
        let value = engine::execute(&view, "ValueSet", "expand", params).unwrap();
        assert_eq!(
            masked(serde_json::from_slice(bytes).unwrap()),
            masked(value)
        );
    }
    eprintln!(
        "is-a page: {a} allocations at 1,000 rows, {b} at 4,000 ({:.2}x)",
        b as f64 / a as f64
    );
    assert!(b as f64 / a as f64 <= 4.4, "{a} at 1,000, {b} at 4,000");
    // (a JSON value per row and the facts read by code were about 40 allocations a row)
    assert!(b <= 4000 * 12, "{b} allocations for 4,000 rows");
}

#[test]
#[ignore = "requires the pinned SNOMED CT International fixture"]
fn a_group_with_a_zero_cardinality_attribute_reads_only_bounded_candidates() {
    // `[0..0] a = x` bounds nothing, but `b = << y` (more than 256 values) does: the candidates
    // are those with a `b` link to one of y's descendants (their postings, one statement per
    // attribute), not every finding (about 129,000, whose relations were all read)
    // Warm the one-time lazy CSR link index (Task 184) before measuring per-request SQLite rows
    // (a group of two attributes: a group of one is read as the condition alone).
    let _ = rows_read(&expand(
        json!({"system":SCT,"filter":[{"property":"constraint","op":"=","value":"< 404684003 : { 363698007 = *, 116676008 = * }"}]}),
        1,
    ));
    for (ecl, most) in [
        // (no finding has both: 0 codes)
        (
            "< 404684003 : { [0..0] 260686004 = 257885003, 405813007 = << 118634008 }",
            1_000,
        ),
        // (2,086 codes in International 20260701)
        (
            "< 404684003 : { [0..0] 363698007 = 20837000, 116676008 = << 3898006 }",
            30_000,
        ),
    ] {
        let include =
            json!({"system":SCT,"filter":[{"property":"constraint","op":"=","value":ecl}]});
        let (answer, rows) = rows_read(&expand(include, 3000));
        eprintln!(
            "{ecl}: {} codes, {rows} SQLite rows read",
            contains(&answer)
        );
        assert!(rows < most, "{ecl}: {rows} rows read");
    }
}
