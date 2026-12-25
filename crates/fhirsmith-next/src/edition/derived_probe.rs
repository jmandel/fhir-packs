//! Task 164: build time and size of each structure the server derives from an edition and keeps
//! outside the file (docs/derived-structures.md). A measurement, not a test of behaviour: it
//! runs only when `FHIRSMITH_DERIVED_PROBE` names edition files (`;`-separated), each opened
//! read-only.
//!
//!     FHIRSMITH_DERIVED_PROBE='a.db;b.db' \
//!       cargo test --release --lib derived_probe -- --ignored --nocapture
//!
//! Each build is timed once on a fresh reader (as the server builds it once), after one
//! untimed build on another reader to warm the page cache. Sizes are computed from what the
//! built structure holds (lengths times element sizes, strings by their bytes), not from RSS.
use super::{Edition, Id, LOINC, RXN, SCT};
use crate::clock::Instant;

fn timed<T>(f: impl FnOnce() -> T) -> (f64, T) {
    let t = Instant::now();
    let v = f();
    (t.elapsed().as_secs_f64() * 1e3, v)
}

fn row(edition: &str, what: &str, ms: f64, bytes: usize, note: String) {
    println!(
        "{edition}\t{what}\t{ms:.1} ms\t{:.2} MiB\t{note}",
        bytes as f64 / 1048576.0
    );
}

fn probe(path: &std::path::Path) {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let open = || {
        let mut e = Edition::open(path).unwrap();
        e.parity.expansion_order = true;
        e
    };
    // opening: catalog, settings, meta and the open-time scans (#20)
    let mut best = f64::MAX;
    for _ in 0..5 {
        best = best.min(timed(|| drop(open())).0);
    }
    row(&name, "open (#20)", best, 0, String::new());
    let e = open();
    let system = e.system.clone();
    // the decoded stored rank (#6; RxNorm's code rank, #3, is the same array now)
    let _ = open().order_slice("rank", 0, e.total + 1).unwrap();
    let (ms, rank) = timed(|| e.order_slice("rank", 0, e.total + 1).unwrap());
    row(
        &name,
        "decoded rank (#6)",
        ms,
        rank.len() * 4,
        format!("{} entries", rank.len()),
    );
    // removed in task 164, what each cost: the name-language scan (#4) and RxNorm's code sort (#3)
    {
        let sql = if system == SCT {
            "SELECT DISTINCT language FROM item WHERE cs_id={cs} AND (kind=0 OR use_id IS NOT NULL) AND language IS NOT NULL AND active=1"
        } else {
            "SELECT DISTINCT language FROM item WHERE cs_id={cs} AND (kind=0 OR use_id IS NOT NULL) AND language IS NOT NULL"
        };
        let mut stmt = e.db.prepare(e.sql(sql)).unwrap();
        let (ms, n) = timed(|| {
            stmt.query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .count()
        });
        row(
            &name,
            "name-language scan (#4, removed)",
            ms,
            0,
            format!("{n} tags"),
        );
    }
    if system == RXN {
        let mut stmt = e
            .db
            .prepare(e.sql("SELECT id FROM concept WHERE cs_id={cs} ORDER BY CAST(code AS BLOB)"))
            .unwrap();
        let (ms, n) = timed(|| stmt.query_map([], |r| r.get::<_, Id>(0)).unwrap().count());
        row(
            &name,
            "RxNorm code sort (#3, removed)",
            ms,
            (n + 1) * 4,
            format!("{n} codes"),
        );
    }
    // the whole-edition walk (#9)
    if (system == SCT || system == LOINC)
        && let Some(hierarchy) = e.catalog().hierarchy
    {
        let _ = open()
            .walk_from_roots(hierarchy, false, 0, usize::MAX)
            .unwrap();
        let (ms, walk) = timed(|| e.walk_from_roots(hierarchy, false, 0, usize::MAX).unwrap());
        row(
            &name,
            "whole walk (#9)",
            ms,
            walk.len() * 4,
            format!("{} concepts", walk.len()),
        );
    }
    if system == RXN {
        // RxNorm name postings (#2)
        let warm = open();
        warm.rxnorm_name_postings().unwrap();
        let (ms, held) = timed(|| e.rxnorm_name_postings().unwrap().held_bytes());
        row(
            &name,
            "RxNorm name postings (#2)",
            ms,
            held,
            "held_bytes".into(),
        );
        // RxNorm live and searchable concepts (#13, #14)
        let (ms, live) = timed(|| e.listed_ids().unwrap());
        row(
            &name,
            "RxNorm live concepts (#13)",
            ms,
            live.map_or(0, |live| live.0.len() * 8),
            String::new(),
        );
        let (ms, found) = timed(|| e.search_candidates().unwrap().unwrap());
        row(
            &name,
            "RxNorm searchable concepts (#14)",
            ms,
            found.0.len() * 8,
            String::new(),
        );
    }
    if system == LOINC {
        // LOINC search names, English (#5)
        let _ = open().search_names_in("en").unwrap();
        let (ms, names) = timed(|| e.search_names_in("en").unwrap());
        row(
            &name,
            "LOINC search names en (#5)",
            ms,
            names.len() * 8,
            format!("{} names", names.len()),
        );
        let (ms, names) = timed(|| e.search_names_in("de").unwrap());
        row(
            &name,
            "LOINC search names de (#5)",
            ms,
            names.len() * 8,
            format!("{} names", names.len()),
        );
    }
    // map targets (#11): what the first reverse translation reads
    {
        let mut stmt =
            e.db.prepare("SELECT system,code,concept_id,relationship FROM mapping")
                .unwrap();
        let (ms, (entries, bytes)) = timed(|| {
            let mut index: std::collections::HashMap<(String, String), Vec<(Id, String)>> =
                Default::default();
            let mut rows = stmt.query([]).unwrap();
            while let Some(r) = rows.next().unwrap() {
                index
                    .entry((r.get(0).unwrap(), r.get(1).unwrap()))
                    .or_default()
                    .push((r.get(2).unwrap(), r.get(3).unwrap()));
            }
            let bytes: usize = index
                .iter()
                .map(|((s, c), v)| {
                    // key strings + vec header + bucket word; each entry id, string header, text
                    s.len()
                        + c.len()
                        + 3 * 24
                        + 8
                        + v.iter().map(|(_, r)| 4 + 24 + r.len()).sum::<usize>()
                })
                .sum();
            (index.len(), bytes)
        });
        row(
            &name,
            "map targets (#11)",
            ms,
            bytes,
            format!("{entries} targets"),
        );
    }
    if system == SCT {
        // identifier-scheme modules (#12)
        let (ms, modules) = timed(|| e.identifier_modules().unwrap());
        row(
            &name,
            "identifier modules (#12)",
            ms,
            0,
            format!("{modules:?}"),
        );
        // non-ASCII folded names (#10): the statement `folded_candidates` reads, and the
        // bytes it counts against its 8 MiB bound
        let mut stmt = e
            .db
            .prepare(e.sql("SELECT id,text FROM item WHERE cs_id={cs} AND (kind=0 OR use_id IS NOT NULL) AND active=1 AND length(text)<>length(CAST(text AS BLOB))"))
            .unwrap();
        let (ms, (n, bytes)) = timed(|| {
            let mut rows = stmt.query([]).unwrap();
            let (mut n, mut bytes) = (0usize, 0usize);
            while let Some(r) = rows.next().unwrap() {
                let term: String = r.get(1).unwrap();
                bytes += crate::text_search::words(&term).join(" ").len()
                    + std::mem::size_of::<(i64, String)>() * 2;
                n += 1;
            }
            (n, bytes)
        });
        row(&name, "folded names (#10)", ms, bytes, format!("{n} names"));
    }
    // alias owners (#8): the statement `alias_owners` reads
    if e.config.aliases {
        let mut stmt = e.db.prepare(e.sql("SELECT a.subject_id FROM identifier a WHERE a.resolves>0 AND NOT EXISTS(SELECT 1 FROM concept k WHERE k.cs_id={cs} AND k.code=CAST(a.value AS TEXT)) ORDER BY a.subject_id")).unwrap();
        let (ms, n) = timed(|| stmt.query_map([], |r| r.get::<_, Id>(0)).unwrap().count());
        row(&name, "alias owners (#8)", ms, n * 4, format!("{n} owners"));
    }
}

#[test]
#[ignore = "a measurement: set FHIRSMITH_DERIVED_PROBE to edition files"]
fn derived_probe() {
    let Some(paths) = std::env::var_os("FHIRSMITH_DERIVED_PROBE") else {
        return;
    };
    for path in std::env::split_paths(&paths.to_string_lossy().replace(';', ":")) {
        probe(&path);
    }
}
