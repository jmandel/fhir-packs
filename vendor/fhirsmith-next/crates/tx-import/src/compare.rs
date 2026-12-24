//! Row-level table-by-table parity comparison between two `tx-terminology/1` SQLite editions
//! (for example, an existing JS/Python-built file vs. a pure-Rust `tx-import` build).

use crate::writer::{Result, open_readonly};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Order-independent multiset fingerprint: `(count, xor_hash, wrapping_sum_hash)` of SHA-256 row digests.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct MultisetHash {
    count: u64,
    xor: [u8; 32],
    sum: [u64; 4],
}

impl MultisetHash {
    fn push(&mut self, bytes: &[u8]) {
        let digest = Sha256::digest(bytes);
        self.count += 1;
        for i in 0..32 {
            self.xor[i] ^= digest[i];
        }
        for i in 0..4 {
            let limb = u64::from_le_bytes(digest[i * 8..(i + 1) * 8].try_into().unwrap());
            self.sum[i] = self.sum[i].wrapping_add(limb);
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TableComparison {
    pub old_rows: u64,
    pub new_rows: u64,
    pub multiset_equal: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id_order_equal: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PropertySummary {
    pub old_count: usize,
    pub new_count: usize,
    pub shared_count: usize,
    pub extra_in_new: Vec<String>,
    pub missing_in_new: Vec<String>,
    pub id_shifts_on_shared: Vec<String>,
    pub attr_diffs_on_shared: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MetaSummary {
    pub extra_in_new: Vec<String>,
    pub missing_in_new: Vec<String>,
    pub changed_non_provenance: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EditionComparisonReport {
    pub old_path: String,
    pub new_path: String,
    pub system: String,
    pub version: String,
    pub old_bytes: u64,
    pub new_bytes: u64,
    pub code_system_equal: bool,
    pub concept: TableComparison,
    pub property: PropertySummary,
    pub item: TableComparison,
    pub link_shared_props: TableComparison,
    pub literal_shared_props: TableComparison,
    pub identifier: TableComparison,
    pub mapping: TableComparison,
    pub record: TableComparison,
    pub ix_orders_old: Vec<String>,
    pub ix_orders_new: Vec<String>,
    pub meta: MetaSummary,
    pub content_equivalent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PropRow {
    id: i64,
    code: String,
    shape: String,
    role: Option<String>,
    subject_kind: Option<String>,
    filterable: i64,
    ordered: i64,
    report: Option<String>,
}

fn load_props(db: &Connection) -> Result<BTreeMap<String, PropRow>> {
    // (a file of the fhir-reading revision has no filterable / report: its lookup column
    // stands for report, and filterable reads as 0)
    let has = |c: &str| -> Result<bool> {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('property') WHERE name=?)",
            [c],
            |r| r.get(0),
        )
        .map_err(|e| format!("read property: {e}"))
    };
    let filterable = if has("filterable")? {
        "filterable"
    } else {
        "0"
    };
    let report = if has("report")? {
        "report"
    } else {
        "nullif(lookup, 'default')"
    };
    let mut stmt = db
        .prepare(&format!(
            "SELECT id, code, shape, role, subject_kind, {filterable}, ordered, {report} \
             FROM property ORDER BY id"
        ))
        .map_err(|e| format!("read property: {e}"))?;
    let mut out = BTreeMap::new();
    let rows = stmt
        .query_map([], |r| {
            Ok(PropRow {
                id: r.get(0)?,
                code: r.get(1)?,
                shape: r.get(2)?,
                role: r.get(3)?,
                subject_kind: r.get(4)?,
                filterable: r.get(5)?,
                ordered: r.get(6)?,
                report: r.get(7)?,
            })
        })
        .map_err(|e| format!("query property: {e}"))?;
    for row in rows {
        let p = row.map_err(|e| format!("row property: {e}"))?;
        out.insert(p.code.clone(), p);
    }
    Ok(out)
}

fn hash_concepts(db: &Connection) -> Result<(MultisetHash, MultisetHash)> {
    let mut stmt = db
        .prepare("SELECT id, code, active, coalesce(display,'') FROM concept ORDER BY id")
        .map_err(|e| format!("read concept: {e}"))?;
    let mut by_code = MultisetHash::default();
    let mut with_id = MultisetHash::default();
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let mut buf = String::with_capacity(128);
    while let Some(r) = rows.next().map_err(|e| e.to_string())? {
        let id: i64 = r.get(0).map_err(|e| e.to_string())?;
        let code: String = r.get(1).map_err(|e| e.to_string())?;
        let active: i64 = r.get(2).map_err(|e| e.to_string())?;
        let display: String = r.get(3).map_err(|e| e.to_string())?;
        buf.clear();
        use std::fmt::Write;
        let _ = write!(&mut buf, "{code}\x1f{active}\x1f{display}");
        by_code.push(buf.as_bytes());
        buf.clear();
        let _ = write!(&mut buf, "{id}\x1f{code}\x1f{active}\x1f{display}");
        with_id.push(buf.as_bytes());
    }
    Ok((by_code, with_id))
}

fn hash_items(db: &Connection) -> Result<(MultisetHash, MultisetHash)> {
    let mut stmt = db
        .prepare(
            "SELECT i.id, c.code, i.kind, coalesce(i.language,''), i.text, i.preferred, i.active, \
                    coalesce(u.code,'') \
             FROM item i \
             JOIN concept c ON c.id = i.concept_id \
             LEFT JOIN item_use u ON u.use_id = i.use_id \
             ORDER BY i.id",
        )
        .map_err(|e| format!("read item: {e}"))?;
    let mut semantic = MultisetHash::default();
    let mut with_id = MultisetHash::default();
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let mut buf = String::with_capacity(256);
    while let Some(r) = rows.next().map_err(|e| e.to_string())? {
        let id: i64 = r.get(0).map_err(|e| e.to_string())?;
        let code: String = r.get(1).map_err(|e| e.to_string())?;
        let kind: i64 = r.get(2).map_err(|e| e.to_string())?;
        let lang: String = r.get(3).map_err(|e| e.to_string())?;
        let text: String = r.get(4).map_err(|e| e.to_string())?;
        let pref: i64 = r.get(5).map_err(|e| e.to_string())?;
        let active: i64 = r.get(6).map_err(|e| e.to_string())?;
        let use_code: String = r.get(7).map_err(|e| e.to_string())?;
        buf.clear();
        use std::fmt::Write;
        let _ = write!(
            &mut buf,
            "{code}\x1f{kind}\x1f{lang}\x1f{text}\x1f{pref}\x1f{active}\x1f{use_code}"
        );
        semantic.push(buf.as_bytes());
        buf.clear();
        let _ = write!(
            &mut buf,
            "{id}\x1f{code}\x1f{kind}\x1f{lang}\x1f{text}\x1f{pref}\x1f{active}\x1f{use_code}"
        );
        with_id.push(buf.as_bytes());
    }
    Ok((semantic, with_id))
}

fn hash_links(db: &Connection, shared_props: &BTreeSet<String>) -> Result<MultisetHash> {
    let mut stmt = db
        .prepare(
            "SELECT sc.code, p.code, tc.code, coalesce(l.group_id,0), l.active \
             FROM link l \
             JOIN property p ON p.id = l.property_id \
             JOIN concept sc ON sc.id = l.subject_id \
             JOIN concept tc ON tc.id = l.target_id",
        )
        .map_err(|e| format!("read link: {e}"))?;
    let mut h = MultisetHash::default();
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let mut buf = String::with_capacity(128);
    while let Some(r) = rows.next().map_err(|e| e.to_string())? {
        let pcode: String = r.get(1).map_err(|e| e.to_string())?;
        if !shared_props.contains(&pcode) {
            continue;
        }
        let scode: String = r.get(0).map_err(|e| e.to_string())?;
        let tcode: String = r.get(2).map_err(|e| e.to_string())?;
        let grp: i64 = r.get(3).map_err(|e| e.to_string())?;
        let active: i64 = r.get(4).map_err(|e| e.to_string())?;
        buf.clear();
        use std::fmt::Write;
        let _ = write!(
            &mut buf,
            "{scode}\x1f{pcode}\x1f{tcode}\x1f{grp}\x1f{active}"
        );
        h.push(buf.as_bytes());
    }
    Ok(h)
}

fn hash_literals(db: &Connection, shared_props: &BTreeSet<String>) -> Result<MultisetHash> {
    let mut stmt = db
        .prepare(
            "SELECT sc.code, p.code, t.group_id, t.value, t.active \
             FROM literal t \
             JOIN property p ON p.id = t.property_id \
             JOIN concept sc ON sc.id = t.subject_id",
        )
        .map_err(|e| format!("read literal: {e}"))?;
    let mut h = MultisetHash::default();
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let mut buf = String::with_capacity(128);
    while let Some(r) = rows.next().map_err(|e| e.to_string())? {
        let pcode: String = r.get(1).map_err(|e| e.to_string())?;
        if !shared_props.contains(&pcode) {
            continue;
        }
        let scode: String = r.get(0).map_err(|e| e.to_string())?;
        let grp: i64 = r.get(2).map_err(|e| e.to_string())?;
        // Normalize integer-valued REALs (e.g. `node:sqlite` writes JS booleans/integers `0`/`1`
        // as SQLite REAL `0.0`/`1.0`, while `rusqlite` writes SQLite INTEGER `0`/`1`).
        let val: String = match r.get_ref(3).map_err(|e| e.to_string())? {
            rusqlite::types::ValueRef::Null => String::new(),
            rusqlite::types::ValueRef::Integer(i) => i.to_string(),
            rusqlite::types::ValueRef::Real(f) => {
                if f.is_finite() && f.fract() == 0.0 && f >= i64::MIN as f64 && f <= i64::MAX as f64
                {
                    (f as i64).to_string()
                } else {
                    f.to_string()
                }
            }
            rusqlite::types::ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
            rusqlite::types::ValueRef::Blob(bytes) => format!("blob:{}", bytes.len()),
        };
        let active: i64 = r.get(4).map_err(|e| e.to_string())?;
        buf.clear();
        use std::fmt::Write;
        let _ = write!(&mut buf, "{scode}\x1f{pcode}\x1f{grp}\x1f{val}\x1f{active}");
        h.push(buf.as_bytes());
    }
    Ok(h)
}

fn hash_identifiers(db: &Connection) -> Result<MultisetHash> {
    let mut stmt = db
        .prepare(
            "SELECT c.code, p.code, cast(i.value as text), i.resolves \
             FROM identifier i \
             JOIN concept c ON c.id = i.subject_id \
             JOIN property p ON p.id = i.property_id",
        )
        .map_err(|e| format!("read identifier: {e}"))?;
    let mut h = MultisetHash::default();
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let mut buf = String::with_capacity(128);
    while let Some(r) = rows.next().map_err(|e| e.to_string())? {
        let c: String = r.get(0).map_err(|e| e.to_string())?;
        let p: String = r.get(1).map_err(|e| e.to_string())?;
        let v: String = r.get(2).map_err(|e| e.to_string())?;
        let res: i64 = r.get(3).map_err(|e| e.to_string())?;
        buf.clear();
        use std::fmt::Write;
        let _ = write!(&mut buf, "{c}\x1f{p}\x1f{v}\x1f{res}");
        h.push(buf.as_bytes());
    }
    Ok(h)
}

fn hash_mappings(db: &Connection) -> Result<MultisetHash> {
    let mut stmt = db
        .prepare(
            "SELECT c.code, coalesce(p.code,''), m.system, m.code, m.relationship \
             FROM mapping m \
             JOIN concept c ON c.id = m.concept_id \
             LEFT JOIN property p ON p.id = m.property_id",
        )
        .map_err(|e| format!("read mapping: {e}"))?;
    let mut h = MultisetHash::default();
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let mut buf = String::with_capacity(128);
    while let Some(r) = rows.next().map_err(|e| e.to_string())? {
        let c: String = r.get(0).map_err(|e| e.to_string())?;
        let p: String = r.get(1).map_err(|e| e.to_string())?;
        let ts: String = r.get(2).map_err(|e| e.to_string())?;
        let tc: String = r.get(3).map_err(|e| e.to_string())?;
        let rel: String = r.get(4).map_err(|e| e.to_string())?;
        buf.clear();
        use std::fmt::Write;
        let _ = write!(&mut buf, "{c}\x1f{p}\x1f{ts}\x1f{tc}\x1f{rel}");
        h.push(buf.as_bytes());
    }
    Ok(h)
}

fn hash_records(db: &Connection) -> Result<MultisetHash> {
    let mut stmt = db
        .prepare(
            "SELECT p.code, coalesce(sc.code, 'item:' || cast(r.subject_id as text)), \
                    coalesce(tc.code,''), r.active, coalesce(r.fields,'') \
             FROM record r \
             JOIN property p ON p.id = r.relation_id \
             LEFT JOIN concept sc ON sc.id = r.subject_id \
             LEFT JOIN concept tc ON tc.id = r.target_id",
        )
        .map_err(|e| format!("read record: {e}"))?;
    let mut h = MultisetHash::default();
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let mut buf = String::with_capacity(256);
    while let Some(r) = rows.next().map_err(|e| e.to_string())? {
        let p: String = r.get(0).map_err(|e| e.to_string())?;
        let s: String = r.get(1).map_err(|e| e.to_string())?;
        let t: String = r.get(2).map_err(|e| e.to_string())?;
        let act: i64 = r.get(3).map_err(|e| e.to_string())?;
        let f: String = r.get(4).map_err(|e| e.to_string())?;
        // Normalize JSON spacing in fields when valid JSON
        let norm_f = serde_json::from_str::<Value>(&f)
            .ok()
            .and_then(|v| serde_json::to_string(&v).ok())
            .unwrap_or(f);
        buf.clear();
        use std::fmt::Write;
        let _ = write!(&mut buf, "{p}\x1f{s}\x1f{t}\x1f{act}\x1f{norm_f}");
        h.push(buf.as_bytes());
    }
    Ok(h)
}

fn load_meta(db: &Connection) -> Result<BTreeMap<String, String>> {
    let mut stmt = db
        .prepare("SELECT key, value FROM meta")
        .map_err(|e| format!("read meta: {e}"))?;
    let mut out = BTreeMap::new();
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (k, v) = row.map_err(|e| e.to_string())?;
        out.insert(k, v);
    }
    Ok(out)
}

fn load_ix_orders(db: &Connection) -> Result<Vec<String>> {
    let mut stmt = db
        .prepare("SELECT DISTINCT name FROM ix_order ORDER BY name")
        .map_err(|e| format!("read ix_order: {e}"))?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

fn is_provenance_meta_key(k: &str) -> bool {
    matches!(k, "builtAt" | "builtBy" | "importer" | "sources" | "stats")
        || k.starts_with("ix.")
        || k.starts_with("importer.")
        || k.starts_with("provenance.")
}

/// Performs a full row-level comparison between two `tx-terminology/1` edition databases.
pub fn compare_editions(old_path: &Path, new_path: &Path) -> Result<EditionComparisonReport> {
    let old_db = open_readonly(old_path)?;
    let new_db = open_readonly(new_path)?;
    let old_bytes = std::fs::metadata(old_path)
        .map_err(|e| format!("stat {}: {e}", old_path.display()))?
        .len();
    let new_bytes = std::fs::metadata(new_path)
        .map_err(|e| format!("stat {}: {e}", new_path.display()))?
        .len();

    let read_cs = |db: &Connection| -> Result<(String, String, String)> {
        db.query_row(
            "SELECT uri, version, coalesce(content,'') FROM code_system WHERE served=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|e| format!("read code_system: {e}"))
    };
    let old_cs = read_cs(&old_db)?;
    let new_cs = read_cs(&new_db)?;
    let code_system_equal = old_cs == new_cs;

    let (old_c_code, old_c_id) = hash_concepts(&old_db)?;
    let (new_c_code, new_c_id) = hash_concepts(&new_db)?;
    let concept = TableComparison {
        old_rows: old_c_code.count,
        new_rows: new_c_code.count,
        multiset_equal: old_c_code == new_c_code,
        id_order_equal: Some(old_c_id == new_c_id),
        note: None,
    };

    let old_props = load_props(&old_db)?;
    let new_props = load_props(&new_db)?;
    let mut shared_props = BTreeSet::new();
    let mut extra_in_new = Vec::new();
    let mut missing_in_new = Vec::new();
    let mut id_shifts_on_shared = Vec::new();
    let mut attr_diffs_on_shared = Vec::new();

    for (code, op) in &old_props {
        match new_props.get(code) {
            None => missing_in_new.push(code.clone()),
            Some(np) => {
                shared_props.insert(code.clone());
                if op.id != np.id {
                    id_shifts_on_shared.push(format!("{code}: {} -> {}", op.id, np.id));
                }
                if op.shape != np.shape
                    || op.role != np.role
                    || op.subject_kind != np.subject_kind
                    || op.filterable != np.filterable
                    || op.ordered != np.ordered
                    || op.report != np.report
                {
                    attr_diffs_on_shared.push(format!(
                        "{code}: old=(shape={} role={:?} ordered={}) new=(shape={} role={:?} ordered={})",
                        op.shape, op.role, op.ordered, np.shape, np.role, np.ordered
                    ));
                }
            }
        }
    }
    for code in new_props.keys() {
        if !old_props.contains_key(code) {
            extra_in_new.push(code.clone());
        }
    }
    let property = PropertySummary {
        old_count: old_props.len(),
        new_count: new_props.len(),
        shared_count: shared_props.len(),
        extra_in_new,
        missing_in_new,
        id_shifts_on_shared,
        attr_diffs_on_shared,
    };

    let (old_item_sem, old_item_id) = hash_items(&old_db)?;
    let (new_item_sem, new_item_id) = hash_items(&new_db)?;
    let item = TableComparison {
        old_rows: old_item_sem.count,
        new_rows: new_item_sem.count,
        multiset_equal: old_item_sem == new_item_sem,
        id_order_equal: Some(old_item_id == new_item_id),
        note: (old_item_sem == new_item_sem && old_item_id != new_item_id)
            .then(|| "identical designations; item.id numbering order differs".to_string()),
    };

    let old_links = hash_links(&old_db, &shared_props)?;
    let new_links = hash_links(&new_db, &shared_props)?;
    let link_shared_props = TableComparison {
        old_rows: old_links.count,
        new_rows: new_links.count,
        multiset_equal: old_links == new_links,
        id_order_equal: None,
        note: None,
    };

    let old_lits = hash_literals(&old_db, &shared_props)?;
    let new_lits = hash_literals(&new_db, &shared_props)?;
    let literal_shared_props = TableComparison {
        old_rows: old_lits.count,
        new_rows: new_lits.count,
        multiset_equal: old_lits == new_lits,
        id_order_equal: None,
        note: None,
    };

    let old_ids = hash_identifiers(&old_db)?;
    let new_ids = hash_identifiers(&new_db)?;
    let identifier = TableComparison {
        old_rows: old_ids.count,
        new_rows: new_ids.count,
        multiset_equal: old_ids == new_ids,
        id_order_equal: None,
        note: None,
    };

    let old_maps = hash_mappings(&old_db)?;
    let new_maps = hash_mappings(&new_db)?;
    let mapping = TableComparison {
        old_rows: old_maps.count,
        new_rows: new_maps.count,
        multiset_equal: old_maps == new_maps,
        id_order_equal: None,
        note: None,
    };

    let old_recs = hash_records(&old_db)?;
    let new_recs = hash_records(&new_db)?;
    let record = TableComparison {
        old_rows: old_recs.count,
        new_rows: new_recs.count,
        multiset_equal: old_recs == new_recs,
        id_order_equal: None,
        note: None,
    };

    let ix_orders_old = load_ix_orders(&old_db)?;
    let ix_orders_new = load_ix_orders(&new_db)?;

    let old_meta = load_meta(&old_db)?;
    let new_meta = load_meta(&new_db)?;
    let mut meta_extra = Vec::new();
    let mut meta_missing = Vec::new();
    let mut meta_changed = Vec::new();
    for (k, ov) in &old_meta {
        if is_provenance_meta_key(k) {
            continue;
        }
        match new_meta.get(k) {
            None => meta_missing.push(k.clone()),
            Some(nv) => {
                let eq = if ov == nv {
                    true
                } else {
                    match (
                        serde_json::from_str::<Value>(ov),
                        serde_json::from_str::<Value>(nv),
                    ) {
                        (Ok(a), Ok(b)) => a == b,
                        _ => false,
                    }
                };
                if !eq {
                    meta_changed.push(k.clone());
                }
            }
        }
    }
    for k in new_meta.keys() {
        if !is_provenance_meta_key(k) && !old_meta.contains_key(k) {
            meta_extra.push(k.clone());
        }
    }
    let meta = MetaSummary {
        extra_in_new: meta_extra,
        missing_in_new: meta_missing,
        changed_non_provenance: meta_changed,
    };

    let content_equivalent = code_system_equal
        && concept.multiset_equal
        && property.missing_in_new.is_empty()
        && property.attr_diffs_on_shared.is_empty()
        && item.multiset_equal
        && link_shared_props.multiset_equal
        && literal_shared_props.multiset_equal
        && identifier.multiset_equal
        && mapping.multiset_equal
        && record.multiset_equal;

    Ok(EditionComparisonReport {
        old_path: old_path.to_string_lossy().into_owned(),
        new_path: new_path.to_string_lossy().into_owned(),
        system: new_cs.0,
        version: new_cs.1,
        old_bytes,
        new_bytes,
        code_system_equal,
        concept,
        property,
        item,
        link_shared_props,
        literal_shared_props,
        identifier,
        mapping,
        record,
        ix_orders_old,
        ix_orders_new,
        meta,
        content_equivalent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::writer::{PropertySpec, Writer};
    use serde_json::json;

    #[test]
    fn compare_editions_detects_equivalence_and_extra_properties() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("old.db");
        let b = dir.path().join("new.db");

        let build = |path: &Path, extra_prop: bool| {
            let mut w = Writer::create(path).unwrap();
            w.db.execute(
                "INSERT INTO code_system (cs_id,uri,version,name,title,description,content,case_sensitive,hierarchy_meaning,default_language,served,concept_count,active_count) \
                 VALUES (1,'urn:example:cmp','1.0','Cmp','Cmp','Cmp','complete',1,'is-a','en',1,1,1)",
                [],
            )
            .unwrap();
            let p1 = w.add_property(PropertySpec::new("status", "literal"));
            w.db.execute("INSERT INTO concept VALUES (1,1,'A',1,'Alpha')", [])
                .unwrap();
            w.db.execute(
                "INSERT INTO item VALUES (2,1,0,NULL,1,'en',NULL,'Alpha',1,1,NULL)",
                [],
            )
            .unwrap();
            w.db.execute("INSERT INTO literal (subject_id, property_id, group_id, value, active) VALUES (1,?1,0,'active',1)", [p1])
                .unwrap();
            if extra_prop {
                let pe = w.add_property(
                    PropertySpec::new("descEffectiveTime", "literal").filterable(false),
                );
                w.db.execute("INSERT INTO literal (subject_id, property_id, group_id, value, active) VALUES (2,?1,0,'20260701',1)", [pe])
                    .unwrap();
                w.set_meta("order", r#"{"expansion":["id"]}"#);
            }
            w.write_order("walk", &[1], Some(1)).unwrap();
            w.finish("test", &[], &json!({})).unwrap();
        };

        build(&a, false);
        build(&b, true);

        let rep = compare_editions(&a, &b).unwrap();
        assert!(rep.content_equivalent, "{rep:#?}");
        assert_eq!(rep.property.extra_in_new, vec!["descEffectiveTime"]);
        assert!(rep.property.id_shifts_on_shared.is_empty());
        assert_eq!(rep.meta.extra_in_new, vec!["order"]);
    }
}
