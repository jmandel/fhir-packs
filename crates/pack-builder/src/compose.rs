use pack_trust::LeafDescriptor;
use pack_compose::{GraphEntryRow, GraphEdgeRow, LeafGraphInput,decode_compose_graph_parts};
use std::path::{Path,PathBuf};
use serde_json::Value;
use rusqlite::{Connection,OpenFlags};
#[derive(Clone)]
pub struct LoadedDescriptor {
    pub descriptor_sha: String,
    pub desc: LeafDescriptor,
    pub cas_path: PathBuf,
}
pub fn load_leaf_graph_from_sqlite(
    db_path: &Path,
    prefer_compose_graph: bool,
) -> Result<LeafGraphInput, String> {
    let db = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open leaf {}: {e}", db_path.display()))?;

    if prefer_compose_graph {
        let has_cg: bool = db
            .query_row(
                "SELECT count(*) > 0 FROM sqlite_master WHERE type='table' AND name='compose_graph'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if has_cg {
            let mut parts: Vec<(u32, Vec<u8>)> = Vec::new();
            {
                let mut stmt = db
                    .prepare("SELECT part, raw_deflate FROM compose_graph ORDER BY part")
                    .map_err(|e| format!("prepare compose_graph scan: {e}"))?;
                let mut rows = stmt
                    .query([])
                    .map_err(|e| format!("query compose_graph scan: {e}"))?;
                while let Some(r) = rows.next().map_err(|e| format!("next compose_graph: {e}"))? {
                    let p = r.get::<_, i64>(0).map_err(|e| format!("part: {e}"))? as u32;
                    let blob: Vec<u8> = r.get(1).map_err(|e| format!("raw_deflate: {e}"))?;
                    parts.push((p, blob));
                }
            }
            if !parts.is_empty() {
                let slices: Vec<(u32, &[u8])> = parts
                    .iter()
                    .map(|(p, b)| (*p, b.as_slice()))
                    .collect();
                return decode_compose_graph_parts(&slices)
                    .map_err(|e| format!("decode compose_graph in {}: {e}", db_path.display()));
            }
        }
    }

    let (_, raw_deps, is_examples, _) = read_leaf_manifest_deps(db_path)?;
    let deps: Vec<[String; 2]> = raw_deps.into_iter().map(|(a, b)| [a, b]).collect();

    let mut entries = Vec::new();
    {
        let mut stmt = db
            .prepare("SELECT rid, kind, url, version, supplements, content FROM entry ORDER BY rid")
            .map_err(|e| format!("prepare entry scan: {e}"))?;
        let mut rows = stmt
            .query([])
            .map_err(|e| format!("query entry scan: {e}"))?;
        while let Some(r) = rows.next().map_err(|e| format!("next entry: {e}"))? {
            entries.push(GraphEntryRow {
                rid: r.get::<_, i64>(0).map_err(|e| format!("rid: {e}"))? as u32,
                kind: r.get(1).map_err(|e| format!("kind: {e}"))?,
                url: r.get(2).map_err(|e| format!("url: {e}"))?,
                version: r.get(3).map_err(|e| format!("version: {e}"))?,
                supplements: r.get(4).map_err(|e| format!("supplements: {e}"))?,
                content: r.get(5).map_err(|e| format!("content: {e}"))?,
            });
        }
    }

    let mut edges = Vec::new();
    {
        let mut stmt = db
            .prepare("SELECT rid, seq, kind, target, path, flags FROM edge ORDER BY rid, seq")
            .map_err(|e| format!("prepare edge scan: {e}"))?;
        let mut rows = stmt
            .query([])
            .map_err(|e| format!("query edge scan: {e}"))?;
        while let Some(r) = rows.next().map_err(|e| format!("next edge: {e}"))? {
            edges.push(GraphEdgeRow {
                rid: r.get::<_, i64>(0).map_err(|e| format!("edge rid: {e}"))? as u32,
                seq: r.get::<_, i64>(1).map_err(|e| format!("edge seq: {e}"))? as u32,
                kind: r.get(2).map_err(|e| format!("edge kind: {e}"))?,
                target: r.get(3).map_err(|e| format!("edge target: {e}"))?,
                path: r.get(4).map_err(|e| format!("edge path: {e}"))?,
                flags: r.get::<_, i64>(5).map_err(|e| format!("edge flags: {e}"))? as u32,
            });
        }
    }

    Ok(LeafGraphInput {
        entries,
        edges,
        deps: Some(deps),
        is_examples,
    })
}

pub fn read_leaf_manifest_deps(db_path: &Path) -> Result<(String, Vec<(String, String)>, bool, String), String> {
    let db = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open leaf {}: {e}", db_path.display()))?;
    let (pkg_json_str, build_id): (String, String) = db
        .query_row("SELECT package_json, lower(hex(substr(source_sha,1,8))) FROM manifest WHERE singleton=1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(|e| format!("read manifest.package_json in {}: {e}", db_path.display()))?;
    let val: Value = serde_json::from_str(&pkg_json_str)
        .map_err(|e| format!("parse package_json: {e}"))?;
    let is_examples = val.get("type").and_then(Value::as_str) == Some("fhir.examples");
    let mut deps = Vec::new();
    if let Some(obj) = val.get("dependencies").and_then(Value::as_object) {
        for (k, v) in obj {
            let ver = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            deps.push((k.clone(), ver));
        }
    }
    deps.sort();
    Ok((pkg_json_str, deps, is_examples, build_id))
}