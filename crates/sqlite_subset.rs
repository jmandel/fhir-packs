//! Shared SQL adapter for the builder and verifier (different rusqlite versions).
use pack_compose::sparse::{prove, prove_prefix, Result};
pub fn verify_pages(
    db: &rusqlite::Connection,
    size: usize,
    keys: &[u32],
    read: impl Fn(u32) -> Result<Vec<u8>> + Copy,
) -> Result<usize> {
    if read(1)?[20] != 0 {
        return Err("reserved bytes unsupported".into());
    }
    let row = |table: &str, k: u32| -> Result<()> {
        let root = db
            .query_row(
                "SELECT rootpage FROM sqlite_schema WHERE type='table' AND name=?",
                [table],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        prove(root, k, size, read).map_err(|e| format!("{table}({k}): {e}"))
    };
    let prefix = |name: &str, k: u32| -> Result<()> {
        let root = db
            .query_row(
                "SELECT rootpage FROM sqlite_schema WHERE name=?",
                [name],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        prove_prefix(root, k, size, read).map_err(|e| format!("{name}({k}): {e}"))
    };
    for &k in keys {
        row("entry", k)?;
        row("body", k)?;
        let (cs, vs, url): (Option<u32>, Option<u32>, Option<String>) = db
            .query_row(
                "SELECT cs_idx,vs_row,url FROM entry WHERE rid=?",
                [k],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| e.to_string())?;
        if url.is_some() {
            row("route", k)?
        }
        prefix("edge", k)?;
        if let Some(v) = vs {
            row("value_set", v)?;
            row("value_set_body", v)?;
            prefix("listed", v)?;
            prefix("listed_order", v)?
        }
        if let Some(c) = cs {
            row("p_header", c)?;
            row("p_source", c)?;
            for t in [
                "p_concept",
                "p_code",
                "p_node",
                "p_parent",
                "p_child",
                "p_known",
                "p_word",
            ] {
                prefix(t, c)?
            }
            prefix("p_value_name", c)?;
            prefix("p_word_stem", c)?;
            // Resolve the rowids only after proving the complete covering index span.
            for (table, sql) in [
                (
                    "p_value",
                    "SELECT rowid FROM p_value INDEXED BY p_value_name WHERE cs_idx=?",
                ),
                ("p_walk", "SELECT rowid FROM p_walk WHERE cs_idx=?"),
            ] {
                let mut stmt = db.prepare_cached(sql).map_err(|e| e.to_string())?;
                let ids = stmt
                    .query_map([c], |r| r.get(0))
                    .map_err(|e| e.to_string())?;
                for id in ids {
                    row(table, id.map_err(|e| e.to_string())?)?
                }
            }
        }
    }
    Ok(keys.len())
}
