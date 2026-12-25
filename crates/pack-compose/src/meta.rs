//! SQZ2 section 1. Field order is the postcard wire schema. Rows are in RID
//! order. Edges share the canonical, kind and path string pool.
use crate::{GraphEdgeRow, GraphEntryRow, LeafGraphInput};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub enum Projection {
    Package(LeafMeta),
    Edition([String; 2], Vec<u8>),
}
impl Projection {
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        postcard::to_allocvec(self).map_err(|e| e.to_string())
    }
    pub fn decode(data: &[u8]) -> Result<Self, String> {
        let (meta, tail) = postcard::take_from_bytes(data).map_err(|e| e.to_string())?;
        if !tail.is_empty() {
            return Err("trailing projection bytes".into());
        }
        Ok(meta)
    }
}
#[derive(Serialize, Deserialize)]
pub struct LeafMeta {
    pub package_json: String,
    pub cs_rev: u32,
    pub vs_rev: u32,
    pub deps: Vec<[String; 2]>,
    pub examples: bool,
    pub entries: Vec<Row>,
    pub strings: Vec<String>,
    pub edges: Vec<[u32; 6]>,
}
#[derive(Serialize, Deserialize)]
pub struct Row {
    pub rid: u32,
    pub file: String,
    pub kind: String,
    pub id: Option<String>,
    pub url: Option<String>,
    pub version: Option<String>,
    pub supplements: Option<String>,
    pub content: Option<String>,
    pub derivation: Option<String>,
    pub identifiers: Option<String>,
    pub other: bool,
    pub len: u32,
    pub cs: Option<i64>,
    pub vs: Option<i64>,
    pub clean: bool,
    pub first: u32,
    pub count: u32,
    pub outline: Vec<u8>,
    pub base: Option<String>,
}
impl LeafMeta {
    pub fn row(&self, rid: u32) -> Option<&Row> {
        self.entries
            .binary_search_by_key(&rid, |e| e.rid)
            .ok()
            .map(|i| &self.entries[i])
    }
    pub fn graph(&self) -> Result<LeafGraphInput, String> {
        if self.cs_rev != 11
            || self.vs_rev != 4
            || !self.entries.windows(2).all(|p| p[0].rid < p[1].rid)
        {
            return Err("invalid package projection".into());
        }
        let entries = self
            .entries
            .iter()
            .map(|e| GraphEntryRow {
                rid: e.rid,
                kind: e.kind.clone(),
                url: e.url.clone(),
                version: e.version.clone(),
                supplements: e.supplements.clone(),
                content: e.content.clone(),
            })
            .collect();
        let string = |i: u32| {
            self.strings
                .get(i as usize)
                .cloned()
                .ok_or("invalid edge symbol")
        };
        let mut edges = Vec::with_capacity(self.edges.len());
        for &[rid, seq, k, t, p, flags] in &self.edges {
            edges.push(GraphEdgeRow {
                rid,
                seq,
                kind: string(k)?,
                target: string(t)?,
                path: string(p)?,
                flags,
            });
        }
        Ok(LeafGraphInput {
            entries,
            edges,
            deps: Some(self.deps.clone()),
            is_examples: self.examples,
        })
    }
}
