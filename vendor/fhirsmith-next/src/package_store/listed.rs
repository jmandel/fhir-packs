//! Point-read directory. Retain only clause metadata and the existing value-set reader.
use super::{ValueSets, error};
use crate::TxError;
use serde_json::Value;
use std::sync::Arc;

#[derive(serde::Deserialize)]
pub(crate) struct Clause {
    pub origin: u8,
    pub clause: u32,
    pub count: u64,
    pub skeleton: Value,
}
pub(crate) struct Listed {
    pub clauses: Vec<Clause>,
    pub domains: Vec<(String, String)>,
    pub paths: Vec<String>,
    pub expansion: Value,
    store: Arc<ValueSets>,
    row: i64,
}
pub(crate) struct Hit {
    pub display: Option<String>,
    pub flags: u32,
    pub detail: Option<String>,
}
impl Listed {
    pub(super) fn load(
        store: &Arc<ValueSets>,
        row: i64,
        rid: u32,
    ) -> Result<Option<Box<Self>>, TxError> {
        let mut clauses = vec![];
        let mut domains = vec![];
        let mut paths = vec![];
        {
            let db = store.db.take()?;
            let mut stmt = db
                .prepare_cached("SELECT kind,target,path FROM edge WHERE rid=? ORDER BY seq")
                .map_err(error)?;
            let mut edges = stmt.query([rid]).map_err(error)?;
            while let Some(r) = edges.next().map_err(error)? {
                let kind: String = r.get(0).map_err(error)?;
                let target: String = r.get(1).map_err(error)?;
                let path: String = r.get(2).map_err(error)?;
                if kind == "listedClause" {
                    clauses.push(serde_json::from_str::<Clause>(&target).map_err(error)?);
                } else if kind == "system" && path.starts_with("expansion.contains") {
                    let (s, v) = target.split_once('|').unwrap_or((&target, ""));
                    domains.push((s.to_owned(), v.to_owned()));
                } else if path.starts_with("compose.") {
                    paths.push(path)
                }
            }
        }
        if clauses.is_empty() {
            return Ok(None);
        }
        let mut meta = store.metadata(row)?;
        Ok(Some(Box::new(Self {
            clauses,
            domains,
            paths,
            expansion: meta["expansion"].take(),
            store: store.clone(),
            row,
        })))
    }
    pub fn probe(&self, c: &Clause, sys: &str, ver: &str, code: &str) -> Result<Vec<Hit>, TxError> {
        let db = self.store.db.take()?;
        let mut stmt = db
            .prepare_cached(
                "SELECT display,flags,detail FROM listed
          WHERE vs_row=? AND origin=? AND clause=? AND system=? AND version=? AND code=?
          ORDER BY ordinal LIMIT 65",
            )
            .map_err(error)?;
        let hits = stmt
            .query_map((self.row, c.origin, c.clause, sys, ver, code), |r| {
                Ok(Hit {
                    display: r.get(0)?,
                    flags: r.get(1)?,
                    detail: r.get(2)?,
                })
            })
            .map_err(error)?;
        hits.collect::<rusqlite::Result<_>>().map_err(error)
    }
}
