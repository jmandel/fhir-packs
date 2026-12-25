//! Pure-Rust UNII -> `tx-terminology/1` edition importer.
//!
//! Direct port of `tools/convert_unii_edition.py`, converting FHIRsmith's UNII SQLite
//! database (`unii_YYYYMMDD.db`) into a standalone `tx-terminology/1` edition file.

use super::sql_util::{sql_to_opt_string, sql_to_required_string};
use crate::writer::{Result, Writer, check_dest_overwrite, open_readonly, source_info};
use fhirsmith_next::edition::reading::UNII_CODE_NOT_FOUND;
use rusqlite::{
    Connection, OptionalExtension, params,
    types::{Value as SqlValue, ValueRef},
};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

const SYSTEM: &str = "http://fdasis.nlm.nih.gov";

/// `cs-unii.js load`: `UniiVersion.Version`.
fn version_of(src: &Connection) -> Result<String> {
    let raw: Option<SqlValue> = src
        .query_row("SELECT Version FROM UniiVersion", [], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    let parsed = match raw {
        Some(v) => sql_to_opt_string(ValueRef::from(&v))?,
        None => None,
    };
    Ok(parsed
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_owned()))
}

/// Convert FHIRsmith's UNII SQLite database into a `tx-terminology/1` edition file.
///
/// If `dest_dir_or_file` ends with `.db`, writes directly to that path; otherwise writes
/// `dest_dir_or_file / (name_override or "unii-<version>.db")`.
pub fn convert(
    source: &Path,
    dest_dir_or_file: &Path,
    name_override: Option<&str>,
) -> Result<Value> {
    let t0 = Instant::now();
    let src_info = source_info(source)?;
    let src = open_readonly(source)?;

    let version = version_of(&src)?;
    let dest = if dest_dir_or_file.extension().and_then(|e| e.to_str()) == Some("db") {
        dest_dir_or_file.to_path_buf()
    } else {
        std::fs::create_dir_all(dest_dir_or_file)
            .map_err(|e| format!("{}: {e}", dest_dir_or_file.display()))?;
        let fname = name_override
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("unii-{version}.db"));
        dest_dir_or_file.join(fname)
    };
    check_dest_overwrite(&dest)?;

    let codes: Vec<(i64, String, Option<String>)> = {
        let mut stmt = src
            // (cs-unii.js reads the concepts in UniiKey order)
            .prepare("SELECT UniiKey, Code, Display FROM Unii ORDER BY UniiKey")
            .map_err(|e| e.to_string())?;
        let mut q = stmt.query([]).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            out.push((
                r.get(0).map_err(|e| e.to_string())?,
                sql_to_required_string(r.get_ref(1).map_err(|e| e.to_string())?, "Unii.Code")?,
                sql_to_opt_string(r.get_ref(2).map_err(|e| e.to_string())?)?,
            ));
        }
        out
    };

    let mut names: HashMap<i64, Vec<String>> = HashMap::new();
    {
        let mut stmt = src
            .prepare("SELECT UniiKey, Display FROM UniiDesc ORDER BY UniiKey, UniiDescKey")
            .map_err(|e| e.to_string())?;
        let mut q = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            let key: i64 = r.get(0).map_err(|e| e.to_string())?;
            let text =
                sql_to_opt_string(r.get_ref(1).map_err(|e| e.to_string())?)?.unwrap_or_default();
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                let seen = names.entry(key).or_default();
                if !seen.iter().any(|existing| existing == trimmed) {
                    seen.push(trimmed.to_owned());
                }
            }
        }
    }

    let n = codes.len();
    let mut w = Writer::create(&dest)?;
    let resource = json!({
        "resourceType": "CodeSystem",
        "id": "x-unii",
        "url": SYSTEM,
        "version": version,
        "name": "UNII Codes",
        "status": "active",
        "content": "complete",
    });
    w.db.execute(
        "INSERT INTO code_system (cs_id,uri,version,name,title,description,release_date,content,\
         case_sensitive,default_language,served,concept_count,active_count,resource) \
         VALUES (1,?1,?2,?3,NULL,?4,?5,'complete',1,'en',1,?6,?7,?8)",
        params![
            SYSTEM,
            &version,
            "UNII Codes",
            "UNII Codes",
            &version,
            n as i64,
            n as i64,
            resource.to_string(),
        ],
    )
    .map_err(|e| e.to_string())?;

    for (key, value) in meta() {
        w.set_meta(key, value);
    }

    let mut item_count = 0usize;
    {
        let mut ins_concept =
            w.db.prepare("INSERT INTO concept VALUES (?1, 1, ?2, 1, ?3)")
                .map_err(|e| e.to_string())?;
        let mut ins_item = w
            .db
            .prepare(
                "INSERT INTO item (id,concept_id,kind,external_id,cs_id,language,use_id,text,active,preferred,rank) \
                 VALUES (?1,?2,0,NULL,1,'en',NULL,?3,1,0,NULL)",
            )
            .map_err(|e| e.to_string())?;

        let mut next_item_id = n as i64;
        for (i, (key, code, display)) in codes.iter().enumerate() {
            let c = (i + 1) as i64;
            let own = display.as_deref().unwrap_or("").trim();
            let mut texts: Vec<&str> = Vec::new();
            if !own.is_empty() {
                texts.push(own);
            }
            if let Some(extra) = names.get(key) {
                for t in extra {
                    if t.as_str() != own {
                        texts.push(t.as_str());
                    }
                }
            }
            let concept_display = texts.first().copied();
            ins_concept
                .execute(params![c, code.trim(), concept_display])
                .map_err(|e| e.to_string())?;
            for t in texts {
                next_item_id += 1;
                ins_item
                    .execute(params![next_item_id, c, t])
                    .map_err(|e| e.to_string())?;
                item_count += 1;
            }
        }
    }

    let walk: Vec<u32> = (1..=n as u32).collect();
    w.write_order("walk", &walk, Some(n))?;

    let summary = json!({
        "concepts": n,
        "designations": item_count,
    });
    let done = w.finish("fhirsmith-next tx-import unii", &[src_info], &summary)?;

    let mut out = Map::new();
    out.insert("path".into(), json!(dest.display().to_string()));
    out.insert("version".into(), json!(version));
    if let Some(obj) = summary.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), v.clone());
        }
    }
    if let Some(obj) = done.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), v.clone());
        }
    }
    let elapsed = (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    out.insert("seconds".into(), json!(elapsed));
    Ok(Value::Object(out))
}

/// UNII's FHIR reading (docs/format-round4-spec.md 7.9): every name stays an item, the first
/// of them the display, and no display designation is added (`displayDesignation` `none`):
/// upstream's `Unii.Display` is NULL on every row, so cs-unii.js lists the names only.
pub fn reading() -> crate::reading::SystemReading {
    use crate::reading::SystemReading;
    SystemReading {
        meta: vec![
            ("version", json!({"match": "prefix"})),
            (
                "compatibility",
                json!({"unknownCodeMessageId": {"id": UNII_CODE_NOT_FOUND, "params": ["code"]}}),
            ),
        ],
        ..Default::default()
    }
}

/// The meta keys every UNII file gets.
pub fn meta() -> Vec<(&'static str, String)> {
    vec![
        ("behaviour.displayLanguage", json!("en-US").to_string()),
        // cs-unii.js takes no filter
        ("behaviour.filters", json!([]).to_string()),
        ("behaviour.plainDesignationIsDisplay", "true".to_owned()),
        ("behaviour.locateMessage", json!("UNII Code '{code}' not found").to_string()),
        // the order $lookup lists properties in (the order the reader applied before the key)
        (
            "behaviour.lookupOrder",
            json!({"ranks": {"CLASS": 0, "COMPONENT": 1, "PROPERTY": 2, "TIME_ASPCT": 3, "SYSTEM": 4,
                "SCALE_TYP": 5, "METHOD_TYP": 6, "AnswerList": 8, "parent": 9, "child": 9,
                "STATUS": 11, "RELATEDNAMES2": 12}, "concept": 8, "other": 10})
            .to_string(),
        ),
        // the names text search reads: the designations
        (
            "ix.ix_word.names",
            r#"{"items":{"designations":true}}"#.to_owned(),
        ),
        ("searchTieBreak", "code".to_owned()),
        ("behaviour.versionAlgorithm", json!("date").to_string()),
        // Designations as stored: English, no use (none is preferred).
        ("behaviour.preferredForLanguage", json!(true).to_string()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synthetic database in FHIRsmith's UNII schema (invented codes and names): as in
    /// unii_20240622.db, `Unii.Display` is NULL and every name is a `UniiDesc` row.
    fn synthetic(path: &Path) {
        let db = Connection::open(path).unwrap();
        db.execute_batch(
            "CREATE TABLE UniiVersion(Version TEXT);
             CREATE TABLE Unii(UniiKey INTEGER PRIMARY KEY,Code TEXT,Display TEXT);
             CREATE TABLE UniiDesc(UniiDescKey INTEGER PRIMARY KEY,UniiKey INTEGER,Type TEXT,Display TEXT);
             INSERT INTO UniiVersion VALUES('2024-06-22');
             INSERT INTO Unii VALUES(1,'B000000001',NULL),(2,'A000000002',NULL);
             INSERT INTO UniiDesc VALUES(10,1,'cn','BETA ACID'),(11,1,'sys','beta acid'),(12,1,'cn','BETA ACID'),
               (13,2,'cn','ALPHA');",
        )
        .unwrap();
    }

    /// Every name stays an item, the first of them the display (no item dropped), and no
    /// display designation is asked for: cs-unii.js lists the names only.
    #[test]
    fn keeps_every_name_and_adds_no_display_designation() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("unii.db");
        synthetic(&src);
        let dest = dir.path().join("unii-t1.db");
        let out = convert(&src, &dest, None).unwrap();
        assert_eq!(out["concepts"], 2);
        let db = Connection::open(&dest).unwrap();
        let q = |sql: &str| -> Vec<String> {
            db.prepare(sql)
                .unwrap()
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        assert_eq!(
            q("SELECT code||'|'||display FROM concept ORDER BY id"),
            // (UniiKey order, as cs-unii.js iterates, not code order)
            ["B000000001|BETA ACID", "A000000002|ALPHA"]
        );
        assert_eq!(
            q(
                "SELECT c.code||'|'||i.text||'|'||coalesce(i.use_id,'-')||'|'||i.preferred FROM item i JOIN concept c ON c.id=i.concept_id ORDER BY i.id"
            ),
            [
                "B000000001|BETA ACID|-|0",
                "B000000001|beta acid|-|0",
                "A000000002|ALPHA|-|0"
            ]
        );
        let compatibility: Value =
            serde_json::from_str(&q("SELECT value FROM meta WHERE key='compatibility'")[0])
                .unwrap();
        assert_eq!(compatibility.get("displayDesignation"), None);
        assert_eq!(
            compatibility["unknownCodeMessageId"],
            json!({"id": "UNII_CODE_NOT_FOUND", "params": ["code"]})
        );
        assert_eq!(compatibility.get("wholeSystemIncludeEmpty"), None);
    }
}
