//! Projection-only SQL. A present but malformed graph must never trigger fallback.
use pack_compose::{
    GraphEdgeRow, GraphEntryRow, LeafGraphInput, MAX_COMPOSE_EDGES, MAX_COMPOSE_ENTRIES_PER_LEAF,
    MAX_COMPOSE_GRAPH_BYTES, decode_compose_graph_parts,
};
use rusqlite::Connection;
use std::error::Error;

pub(crate) fn read(db: &Connection) -> Result<LeafGraphInput, Box<dyn Error>> {
    let object: Option<String> = db.query_row(
        "SELECT (SELECT type FROM sqlite_schema WHERE name='compose_graph' COLLATE NOCASE)",
        [],
        |r| r.get(0),
    )?;
    match object.as_deref() {
        None => return legacy(db),
        Some("table") => (),
        _ => return Err("invalid compose_graph object".into()),
    }
    let mut stmt = db.prepare("SELECT part,raw_deflate FROM compose_graph ORDER BY part")?;
    let mut rows = stmt.query([])?;
    let mut parts = Vec::new();
    let mut total = 0usize;
    while let Some(r) = rows.next()? {
        let data = r.get_ref(1)?.as_blob()?;
        total = total.saturating_add(data.len());
        if total > MAX_COMPOSE_GRAPH_BYTES || parts.len() >= 65536 {
            return Err("graph input limit".into());
        }
        parts.push((r.get::<_, u32>(0)?, data.to_vec()));
    }
    let slices: Vec<_> = parts.iter().map(|(p, b)| (*p, b.as_slice())).collect();
    let graph = decode_compose_graph_parts(&slices)?;
    if graph.deps.is_none() {
        return Err("missing graph dependency evidence".into());
    }
    Ok(graph)
}
fn legacy(db: &Connection) -> Result<LeafGraphInput, Box<dyn Error>> {
    let raw: String = db.query_row(
        "SELECT package_json FROM manifest WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    let manifest: serde_json::Value = serde_json::from_str(&raw)?;
    let mut deps = Vec::new();
    if let Some(map) = manifest["dependencies"].as_object() {
        for (id, v) in map {
            deps.push([
                id.clone(),
                v.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string()),
            ]);
        }
    }
    deps.sort();
    let mut entries = Vec::new();
    let mut stmt =
        db.prepare("SELECT rid,kind,url,version,supplements,content FROM entry ORDER BY rid")?;
    for row in stmt.query_map([], |r| {
        Ok(GraphEntryRow {
            rid: r.get(0)?,
            kind: r.get(1)?,
            url: r.get(2)?,
            version: r.get(3)?,
            supplements: r.get(4)?,
            content: r.get(5)?,
        })
    })? {
        if entries.len() >= MAX_COMPOSE_ENTRIES_PER_LEAF {
            return Err("entry limit".into());
        }
        entries.push(row?);
    }
    let mut edges = Vec::new();
    let mut stmt =
        db.prepare("SELECT rid,seq,kind,target,path,flags FROM edge ORDER BY rid,seq")?;
    for row in stmt.query_map([], |r| {
        Ok(GraphEdgeRow {
            rid: r.get(0)?,
            seq: r.get(1)?,
            kind: r.get(2)?,
            target: r.get(3)?,
            path: r.get(4)?,
            flags: r.get(5)?,
        })
    })? {
        if edges.len() >= MAX_COMPOSE_EDGES {
            return Err("edge limit".into());
        }
        edges.push(row?);
    }
    Ok(LeafGraphInput {
        entries,
        edges,
        deps: Some(deps),
        is_examples: manifest["type"] == "fhir.examples",
    })
}
