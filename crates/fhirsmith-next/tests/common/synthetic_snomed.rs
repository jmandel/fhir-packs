//! A SNOMED CT edition file made of invented concepts, large enough to reach every size at
//! which the server changes code path. Nothing in it comes from a licensed release.
//!
//! Concept ids run 1..=TOTAL with the first ACTIVE active. Codes are numeric and unrelated
//! to id order, so "ascending code", "stored rank" and "ascending concept id" are three
//! different orders. Names are built from a small vocabulary by rules on the id, so a test
//! can say which concepts a text query must match without asking the server.
#![allow(dead_code)]
use rusqlite::{Connection, params};
use std::path::Path;

pub const SCT: &str = "http://snomed.info/sct";
pub const VERSION: &str = "http://snomed.info/sct/999000001000001/version/20260101";
pub const ACTIVE: u32 = 61_000;
pub const TOTAL: u32 = 61_200;

/// Hierarchy roots and the id range of their descendants (the root is not in its range).
pub const TOP: u32 = 1;
pub const ROOTS: [(u32, std::ops::RangeInclusive<u32>); 7] = [
    (101, 10_001..=14_094), // 4,095 with the root
    (102, 10_001..=14_095), // 4,096 with the root
    (103, 10_001..=14_096), // 4,097 with the root
    (104, 10_001..=19_000), // 9,001 with the root
    // The next three hold 4,095, 4,096 and 4,097 concepts named with "alpha" (the even ids).
    (105, 50_001..=58_190),
    (107, 50_001..=58_192),
    (109, 50_001..=58_194),
];
/// Words that are the whole name of 4,095, 4,096 and 4,097 concepts.
pub const SAME_NAME: [(&str, std::ops::RangeInclusive<u32>); 3] = [
    ("kappa", 30_001..=34_095),
    ("sigma", 35_001..=39_096),
    ("omega", 40_001..=44_097),
];
/// Targets of the attribute `ATTRIBUTE`, and the id range of the concepts that point at them.
pub const ATTRIBUTE: &str = "246075003";
pub const TARGETS: [(u32, std::ops::RangeInclusive<u32>); 3] = [
    (201, 20_001..=24_095), // 4,095
    (202, 20_001..=24_096), // 4,096
    (203, 20_001..=24_097), // 4,097
];

pub fn code(id: u32) -> String {
    // The attribute is a concept in its own right. Reserve an id outside the
    // roots and targets and a code outside the generated range.
    if id == 205 {
        return ATTRIBUTE.to_owned();
    }
    // 1,000,003 is prime, so this is one-to-one, and consecutive ids get scattered codes
    // of six or seven digits.
    (500_000 + (u64::from(id) * 7919) % 1_000_003).to_string()
}

/// The words of a concept's name, in order.
pub fn words(id: u32) -> Vec<&'static str> {
    for (word, range) in SAME_NAME {
        if range.contains(&id) {
            return vec![word];
        }
    }
    let mut w = Vec::new();
    if id.is_multiple_of(2) {
        w.push("alpha");
    }
    if id.is_multiple_of(3) {
        w.push("beta");
    }
    match id % 7 {
        0 => w.push("gammaray"),
        1 => w.push("gammatron"),
        _ => {}
    }
    w.extend(std::iter::repeat_n("minor", (id % 4) as usize));
    if w.is_empty() {
        w.push("plain");
    }
    w
}
pub fn display(id: u32) -> String {
    let mut s = words(id).join(" ");
    s[..1].make_ascii_uppercase();
    s
}

/// Portable Roaring without run containers: arrays up to 4,096 values, bitmaps above.
pub fn roaring(ids: impl IntoIterator<Item = u32>) -> Vec<u8> {
    let mut groups: Vec<(u16, Vec<u16>)> = Vec::new();
    for id in ids {
        let (key, low) = ((id >> 16) as u16, id as u16);
        match groups.last_mut() {
            Some((k, values)) if *k == key => values.push(low),
            _ => groups.push((key, vec![low])),
        }
    }
    let mut out = Vec::new();
    out.extend(12346u32.to_le_bytes());
    out.extend((groups.len() as u32).to_le_bytes());
    for (key, values) in &groups {
        out.extend(key.to_le_bytes());
        out.extend(((values.len() - 1) as u16).to_le_bytes());
    }
    let mut offset = out.len() + 4 * groups.len();
    for (_, values) in &groups {
        out.extend((offset as u32).to_le_bytes());
        offset += if values.len() > 4096 {
            8192
        } else {
            2 * values.len()
        };
    }
    for (_, values) in &groups {
        if values.len() > 4096 {
            let mut bits = [0u8; 8192];
            for v in values {
                bits[usize::from(*v) / 8] |= 1 << (v % 8);
            }
            out.extend(bits);
        } else {
            for v in values {
                out.extend(v.to_le_bytes());
            }
        }
    }
    out
}

fn u32s(values: impl IntoIterator<Item = u32>) -> Vec<u8> {
    values.into_iter().flat_map(u32::to_le_bytes).collect()
}

/// Positions in ascending code order (shorter codes first), as the importer stores `rank`.
pub fn rank() -> Vec<u32> {
    let mut by_code: Vec<u32> = (1..=TOTAL).collect();
    by_code.sort_by_key(|id| {
        let c = code(*id);
        (c.len(), c)
    });
    let mut rank = vec![0; TOTAL as usize + 1];
    for (position, id) in by_code.iter().enumerate() {
        rank[*id as usize] = position as u32 + 1;
    }
    rank
}

/// The stored walk: active concepts from the highest id down, then the inactive ones.
pub fn walk() -> Vec<u32> {
    (1..=ACTIVE).rev().chain(ACTIVE + 1..=TOTAL).collect()
}

/// The edition file, in `tx-terminology/1`.
pub fn build(path: &Path) {
    let mut db = Connection::open(path).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA user_version=1;
         CREATE TABLE code_system(cs_id INTEGER PRIMARY KEY,uri TEXT NOT NULL,version TEXT NOT NULL,
           name,title,description,release_date,content TEXT NOT NULL,case_sensitive,hierarchy_meaning,
           default_language,compositional,served INTEGER NOT NULL,concept_count INTEGER NOT NULL,
           active_count INTEGER NOT NULL,resource);
         CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT NOT NULL) WITHOUT ROWID;
         CREATE TABLE concept(id INTEGER PRIMARY KEY,cs_id INTEGER NOT NULL,code TEXT NOT NULL,
           active INTEGER NOT NULL,display TEXT);
         CREATE TABLE item(id INTEGER PRIMARY KEY,concept_id INTEGER NOT NULL,kind INTEGER NOT NULL,
           external_id,cs_id INTEGER NOT NULL,language,use_id,text TEXT NOT NULL,active INTEGER NOT NULL,
           preferred INTEGER NOT NULL DEFAULT 0,rank INTEGER);
         CREATE TABLE item_use(use_id INTEGER PRIMARY KEY,system,code TEXT NOT NULL,display,role,
           as_property,language_display_rank);
         CREATE TABLE property(id INTEGER PRIMARY KEY,cs_id INTEGER NOT NULL,code TEXT NOT NULL,fhir_code,
           also_asked_as,uri,display,concept_id,shape TEXT NOT NULL,role,fhir_type,subject_kind,
           subsumption INTEGER NOT NULL DEFAULT 0,closure_from,refinable INTEGER NOT NULL DEFAULT 0,
           wildcard INTEGER NOT NULL DEFAULT 0,inverse_of,by_target INTEGER NOT NULL DEFAULT 0,
           by_subject INTEGER NOT NULL DEFAULT 0,ordered INTEGER NOT NULL DEFAULT 0,
           lookup TEXT NOT NULL DEFAULT 'default',expansion TEXT NOT NULL DEFAULT 'asked',lookup_rank,
           expansion_rank,true_value,presentation,value_system,internal INTEGER NOT NULL DEFAULT 0,
           alias_parameter,alias_extension,alias_literals,fields,
           UNIQUE(cs_id,code));
         CREATE TABLE filter(id INTEGER PRIMARY KEY,code,code_pattern,code_any_case INTEGER NOT NULL DEFAULT 0,
           description,operators TEXT NOT NULL,reads TEXT NOT NULL,allowed_values,value_prefix,
           value_case TEXT NOT NULL DEFAULT 'any',value_as_display INTEGER NOT NULL DEFAULT 0,where_literal,
           then_link);
         CREATE TABLE property_member(parent_id,child_id,PRIMARY KEY(parent_id,child_id)) WITHOUT ROWID;
         CREATE TABLE link(subject_id,property_id,group_id,target_id,active,seq,
           PRIMARY KEY(subject_id,property_id,group_id,target_id,active)) WITHOUT ROWID;
         CREATE TABLE literal(subject_id,property_id,group_id,value NOT NULL,active,seq,
           PRIMARY KEY(subject_id,property_id,group_id,value,active)) WITHOUT ROWID;
         CREATE TABLE identifier(property_id,value TEXT NOT NULL,subject_id,resolves INTEGER NOT NULL DEFAULT 0,
           PRIMARY KEY(property_id,value,subject_id)) WITHOUT ROWID;
         CREATE TABLE record(relation_id,subject_id,seq,target_id,active,fields,
           PRIMARY KEY(relation_id,subject_id,seq)) WITHOUT ROWID;
         CREATE TABLE value_label(property_id,value,display,PRIMARY KEY(property_id,value)) WITHOUT ROWID;
         CREATE TABLE mapping(concept_id,property_id,system,version,code,display,relationship,
           PRIMARY KEY(concept_id,system,code)) WITHOUT ROWID;
         CREATE TABLE resource(type,id,url,version,json,PRIMARY KEY(type,id)) WITHOUT ROWID;
         CREATE TABLE node_extra(id INTEGER PRIMARY KEY,json TEXT NOT NULL);
         CREATE TABLE ix_set(kind,property_id,value_kind,value,card,data BLOB,
           PRIMARY KEY(kind,property_id,value,value_kind)) WITHOUT ROWID;
         CREATE TABLE ix_in(target_id,property_id,active,group_id,seq,subject_id,
           PRIMARY KEY(target_id,property_id,active,group_id,seq,subject_id)) WITHOUT ROWID;
         CREATE TABLE ix_by_subject(subject_id,property_id,value,
           PRIMARY KEY(subject_id,property_id,value)) WITHOUT ROWID;
         CREATE TABLE ix_order(name,block,data BLOB,PRIMARY KEY(name,block)) WITHOUT ROWID;
         CREATE TABLE ix_key(name,key,id,PRIMARY KEY(name,key,id)) WITHOUT ROWID;
         CREATE INDEX ix_key_id ON ix_key(name,id);
         CREATE TABLE ix_word(lang TEXT NOT NULL,word TEXT NOT NULL,stem TEXT NOT NULL,ids BLOB NOT NULL,
           PRIMARY KEY(lang,word)) WITHOUT ROWID;
         CREATE INDEX ix_word_stem ON ix_word(lang,stem);
         CREATE VIRTUAL TABLE ix_text_display USING fts5(text,tokenize='trigram',content='');
         CREATE VIRTUAL TABLE ix_text_item USING fts5(text,tokenize='trigram',content='');
         INSERT INTO item_use(use_id,system,code,display,role) VALUES(1,'http://snomed.info/sct','900000000000013009','Synonym','synonym'),
           (2,'http://snomed.info/sct','900000000000003001','Fully specified name','fsn');
         INSERT INTO property(id,cs_id,code,uri,shape,subject_kind,subsumption,refinable,by_target,
             fhir_code,lookup_rank) VALUES
           (1,1,'116680003','http://snomed.info/sct/116680003','link','concept',1,1,1,'parent',1),
           (2,1,'246075003','http://snomed.info/sct/246075003','link','concept',0,1,1,NULL,NULL);
         INSERT INTO property(id,cs_id,code,shape,inverse_of,lookup_rank) VALUES
           (3,1,'child','link',1,2);
         INSERT INTO filter(code,code_pattern,operators,reads,allowed_values) VALUES
           ('concept',NULL,'[\"=\",\"is-a\",\"descendent-of\",\"child-of\",\"generalizes\",\"in\",\"is-not-a\",\"descendent-leaf\"]','\"concept\"',NULL),
           ('code',NULL,'[\"=\",\"is-a\",\"descendent-of\",\"child-of\",\"generalizes\",\"in\",\"is-not-a\",\"descendent-leaf\"]','\"concept\"',NULL),
           ('inactive',NULL,'[\"=\"]','\"inactive\"','[\"true\",\"false\"]'),
           ('display',NULL,'[\"regex\"]','\"designations\"',NULL),
           ('constraint',NULL,'[\"=\"]','\"grammar\"',NULL),
           ('expressions',NULL,'[\"=\"]','\"grammar\"',NULL),
           (NULL,'^([0-9]{6,18})$','[\"=\",\"of\"]','\"{1}\"',NULL),
           (NULL,'^mapped:([0-9]{6,18})$','[\"exists\"]','\"{1}\"',NULL),
           ('parent',NULL,'[\"of\"]','\"116680003\"',NULL),
           ('child',NULL,'[\"of\"]','\"child\"',NULL);
         INSERT INTO meta VALUES('format','tx-terminology/1'),('grammar','\"snomed\"'),
           ('complete','true'),('requires','[\"identifier-text\",\"fhir-reading\"]'),
           ('order','{\"expansion\":[\"stored\"],\"searchTies\":[\"code-number\"],\"links\":[\"stored\",\"property-id\",\"group\",\"code\"],\"literals\":[\"property\",\"value\"]}'),
           ('search','{\"names\":{\"items\":{\"active\":true,\"designations\":true}},\"candidates\":{\"active\":true},\"codeMatch\":\"number-prefix\",\"codeHits\":\"first\",\"nameScore\":\"as-written\",\"shortlist\":200,\"supplementsChooseLanguage\":false}'),
           ('version','{\"match\":\"prefix\",\"partial\":\"/version/\"}'),
           ('implicitValueSets','[{\"grammar\":\"fhir_vs\"}]'),
           ('compatibility','{\"generalizesLeavesOutFocus\":true,\"wholeSystemIncludeActiveOnly\":true,\"isAListsFocusFirst\":true,\"lookupOmitsTextDefinitions\":true,\"expansionDeclaresProperties\":false,\"expansionNeverNests\":true}'),
           ('ix.ix_word.format','text-match/1'),
           ('ix.ix_word.stemmers','{\"en\":\"natural:PorterStemmer\"}'),('languages','[\"en\"]'),
           ('provenance.builtAt','2026-01-01T00:00:00.000Z');",
    )
    .unwrap();
    db.execute(
        "INSERT INTO code_system VALUES(1,?,?,'Invented SNOMED CT edition','Invented edition',
           NULL,'2026-01-01','complete',1,'is-a','en-US',1,1,?,?,?)",
        params![SCT, VERSION, TOTAL, ACTIVE, resource()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO meta VALUES('ix.ix_order.walk.reached',?)",
        [ACTIVE.to_string()],
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    let mut postings = std::collections::BTreeMap::<&str, Vec<u32>>::new();
    let mut counts = vec![0u8; 2];
    {
        let mut concept = tx.prepare("INSERT INTO concept VALUES(?,1,?,?,?)").unwrap();
        let mut name = tx
            .prepare("INSERT INTO item VALUES(?,?,0,NULL,1,'en',?,?,1,1,?)")
            .unwrap();
        let mut fts = tx
            .prepare("INSERT INTO ix_text_item(rowid,text) VALUES(?,?)")
            .unwrap();
        for id in 1..=TOTAL {
            let display = display(id);
            concept
                .execute(params![id, code(id), id <= ACTIVE, display])
                .unwrap();
            let full = format!("{display} (finding)");
            for (n, (term, use_id, rank)) in [(&display, 1, 0), (&full, 2, 2)].iter().enumerate() {
                let row = TOTAL + 2 * id - 1 + n as u32;
                name.execute(params![row, id, use_id, term, rank]).unwrap();
                fts.execute(params![row, term]).unwrap();
            }
            let mut distinct = words(id);
            distinct.push("finding");
            distinct.sort_unstable();
            distinct.dedup();
            counts.extend((distinct.len() as u16).to_le_bytes());
            for word in distinct {
                postings.entry(word).or_default().push(id);
            }
        }
        let mut word = tx
            .prepare("INSERT INTO ix_word VALUES('en',?,?,?)")
            .unwrap();
        for (w, ids) in postings {
            word.execute(params![w, w, roaring(ids)]).unwrap();
        }
        tx.execute("INSERT INTO ix_word VALUES('en','','',?)", [counts])
            .unwrap();
        let mut set = tx
            .prepare("INSERT INTO ix_set VALUES(?,?,1,?,?,?)")
            .unwrap();
        let mut link = tx.prepare("INSERT INTO link VALUES(?,?,0,?,1,?)").unwrap();
        let mut by_target = tx.prepare("INSERT INTO ix_in VALUES(?,?,1,0,?,?)").unwrap();
        set.execute(params![4, 0, TOP, ACTIVE - 1, roaring(2..=ACTIVE)])
            .unwrap();
        for (root, range) in ROOTS {
            let ids = range.clone();
            set.execute(params![4, 0, root, ids.clone().count(), roaring(ids)])
                .unwrap();
        }
        for (target, range) in TARGETS {
            let ids = range.clone();
            set.execute(params![5, 2, target, ids.clone().count(), roaring(ids)])
                .unwrap();
        }
        let mut seq = 0u32;
        for id in 2..=ACTIVE {
            link.execute(params![id, 1, TOP, seq]).unwrap();
            by_target.execute(params![TOP, 1, seq, id]).unwrap();
            seq += 1;
        }
        for id in TARGETS[2].1.clone() {
            for (target, range) in &TARGETS {
                if range.contains(&id) {
                    link.execute(params![id, 2, target, seq]).unwrap();
                    by_target.execute(params![target, 2, seq, id]).unwrap();
                    seq += 1;
                }
            }
        }
        let mut block = tx.prepare("INSERT INTO ix_order VALUES(?,?,?)").unwrap();
        for (name, values) in [("rank", rank()), ("walk", walk())] {
            for (n, chunk) in values.chunks(1024).enumerate() {
                block
                    .execute(params![name, n, u32s(chunk.iter().copied())])
                    .unwrap();
            }
        }
    }
    tx.commit().unwrap();
    db.execute_batch(
        "CREATE UNIQUE INDEX concept_code ON concept(cs_id,code);
         CREATE INDEX item_concept ON item(concept_id);
         CREATE INDEX item_definition ON item(concept_id) WHERE kind=1 AND preferred=1;
         CREATE INDEX identifier_code ON identifier(value) WHERE resolves>0;",
    )
    .unwrap();
}

/// The `code_system.resource` the importer writes for this edition: its catalog id and
/// FHIRsmith's provider name (`SCT Unknown Edition` for an invented module).
fn resource() -> String {
    let module = VERSION.split('/').nth(4).unwrap();
    let date = VERSION.rsplit('/').next().unwrap();
    serde_json::json!({"id": format!("x-SCT-{module}-{date}"), "name": "SCT Unknown Edition",
        "extension": [{"url": "http://hl7.org/fhir/StructureDefinition/web-source", "valueUrl": VERSION}]})
        .to_string()
}

/// Reusable on-disk fixture cache directory under Cargo's target directory (never `/tmp` tmpfs).
fn cached_fixture_dir() -> std::path::PathBuf {
    if let Some(target) = std::env::var_os("CARGO_TARGET_DIR").filter(|v| !v.is_empty()) {
        return std::path::PathBuf::from(target)
            .join("test-fixtures")
            .join("synthetic-snomed-v2");
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(deps) = exe.parent()
        && deps.file_name().and_then(|n| n.to_str()) == Some("deps")
        && let Some(profile) = deps.parent()
        && let Some(target) = profile.parent()
    {
        return target.join("test-fixtures").join("synthetic-snomed-v2");
    }
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("test-fixtures")
        .join("synthetic-snomed-v2")
}

fn ensure_cached_file(final_path: &Path, populate: impl FnOnce(&Path)) {
    if final_path.is_file() {
        return;
    }
    if let Some(parent) = final_path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    static NONCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = final_path.with_extension(format!("db.tmp-{}-{n}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    populate(&tmp);
    if std::fs::rename(&tmp, final_path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        assert!(
            final_path.is_file(),
            "failed to publish cached fixture {}",
            final_path.display()
        );
    }
}

/// Deterministic version URI for cached edition index `k` (`0` is `VERSION`, `1..10` are
/// `20250101`..`20250901`).
pub fn cached_version(k: usize) -> String {
    if k == 0 {
        VERSION.to_owned()
    } else {
        VERSION.replace("20260101", &format!("2025{k:02}01"))
    }
}

/// Return a single reusable invented SNOMED CT edition DB cached under `target/test-fixtures/`
/// (avoids leaking `OnceLock<TempDir>` files into `/tmp` tmpfs on every `cargo test` run).
pub fn cached_edition() -> std::path::PathBuf {
    let path = cached_fixture_dir().join("invented-sct-0.db");
    ensure_cached_file(&path, build);
    path
}

/// Return `count` (`1..=10`) reusable invented SNOMED CT edition DBs cached under
/// `target/test-fixtures/`, each with its own `cached_version(k)`.
pub fn cached_editions(count: usize) -> Vec<std::path::PathBuf> {
    assert!((1..=10).contains(&count));
    let dir = cached_fixture_dir();
    let first = cached_edition();
    let mut paths = vec![first.clone()];
    for k in 1..count {
        let path = dir.join(format!("invented-sct-{k}.db"));
        ensure_cached_file(&path, |tmp| {
            std::fs::copy(&first, tmp).unwrap();
            let db = Connection::open(tmp).unwrap();
            db.execute(
                "UPDATE code_system SET version=?, release_date=?",
                [cached_version(k), format!("2025-0{k}-01")],
            )
            .unwrap();
        });
        paths.push(path);
    }
    paths
}
