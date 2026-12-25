//! Project the sealed SQLite file. Only the builder walks the body B-tree.
use fhir_validator::package::{LazyBacking, Package, PackageInfo};
use pack_compose::meta::{LeafMeta, Projection, Row};
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::Arc,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Shape {
    resource_type: String,
    kind: String,
    derivation: String,
    r#type: String,
    url: String,
    base_definition: Option<String>,
}
pub fn tier(path: &Path) -> (u8, bool, String, String) {
    let d: Shape = File::open(path)
        .ok()
        .and_then(|f| serde_json::from_reader(std::io::BufReader::new(f)).ok())
        .unwrap_or_default();
    let constraint = d.derivation == "constraint";
    let t = match d.resource_type.as_str() {
        "StructureDefinition"
            if !constraint
                && (matches!(d.kind.as_str(), "primitive-type" | "complex-type")
                    || matches!(
                        d.r#type.as_str(),
                        "Resource"
                            | "DomainResource"
                            | "Element"
                            | "BackboneElement"
                            | "Extension"
                            | "Meta"
                            | "Narrative"
                    )) =>
        {
            0
        }
        "StructureDefinition" => 1,
        "ValueSet" => 2,
        "CodeSystem" => 3,
        _ => 4,
    };
    (t, constraint, d.r#type, d.url)
}
struct Bodies(HashMap<String, Vec<u8>>);
impl LazyBacking for Bodies {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        self.0.get(file).cloned()
    }
}
pub fn prepare(path: &Path, edition: bool) -> Result<(Vec<u8>, Vec<u32>)> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut roots = vec![];
    let mut body = 0;
    for r in db
        .prepare(
            "SELECT rootpage,tbl_name,name FROM sqlite_schema WHERE rootpage>1 ORDER BY rootpage",
        )?
        .query_map([], |r| {
            Ok((
                r.get::<_, u32>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
    {
        let (p, t, n) = r?;
        // Exclude indexes as well as tables. Section 1 supplies the directory and graph.
        if !edition
            && matches!(
                t.as_str(),
                "manifest"
                    | "compose_graph"
                    | "meta"
                    | "route"
                    | "entry"
                    | "entry_url"
                    | "edge"
                    | "p_source"
                    | "p_word"
                    | "p_word_stem"
            )
        {
            continue;
        }
        if n == "body" {
            body = p
        }
        let priority = if n.starts_with("ix_text_") || matches!(t.as_str(), "p_source" | "p_word") {
            2
        } else if matches!(
            t.as_str(),
            "concept"
                | "link"
                | "literal"
                | "ix_set"
                | "item"
                | "body"
                | "entry"
                | "p_code"
                | "p_node"
                | "p_value"
                | "p_header"
                | "value_set"
                | "listed"
        ) {
            0
        } else {
            1
        };
        roots.push((priority, p));
    }
    roots.sort();
    let meta = if edition {
        use fhirsmith_next::edition::Edition;
        let e = Edition::open(path)?;
        Projection::Edition(
            [e.system.clone(), e.version.clone()],
            Edition::prepare_open(path)?,
        )
    } else {
        if db.query_row("PRAGMA page_size", [], |r| r.get::<_, u32>(0))? != 4096 {
            return Err("package page size".into());
        }
        let (package_json, cs_rev, vs_rev): (String, _, _) = db.query_row(
            "SELECT package_json,cs_rev,vs_rev FROM manifest WHERE singleton=1 AND complete=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let val: serde_json::Value = serde_json::from_str(&package_json)?;
        let mut deps = vec![];
        if let Some(d) = val["dependencies"].as_object() {
            for (k, v) in d {
                deps.push([
                    k.clone(),
                    v.as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| v.to_string()),
                ]);
            }
        }
        deps.sort();
        let clean = db
            .prepare(r#"SELECT cs_idx FROM p_source WHERE instr(json,'"modifierExtension"')=0"#)?
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        let spans = frames(File::open(path)?, body)?;
        let mut entries = vec![];
        let mut bodies = HashMap::new();
        let mut sizes = HashMap::new();
        let mut stmt=db.prepare("SELECT rid,file,kind,id,url,version,supplements,content,derivation,identifiers,other,plain_len,cs_idx,vs_row FROM entry ORDER BY rid")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let rid = r.get(0)?;
            let cs = r.get(12)?;
            let &(first, count) = spans.get(&rid).ok_or("missing body extent")?;
            let mut row = Row {
                rid,
                file: r.get(1)?,
                kind: r.get(2)?,
                id: r.get(3)?,
                url: r.get(4)?,
                version: r.get(5)?,
                supplements: r.get(6)?,
                content: r.get(7)?,
                derivation: r.get(8)?,
                identifiers: r.get(9)?,
                other: r.get(10)?,
                len: r.get(11)?,
                cs,
                vs: r.get(13)?,
                clean: cs.is_some_and(|c| clean.contains(&c)),
                first,
                count,
                outline: vec![],
                base: None,
            };
            if row.kind == "StructureDefinition" {
                let raw: Vec<u8> =
                    db.query_row("SELECT raw FROM body WHERE rid=?", [rid], |r| r.get(0))?;
                row.base = serde_json::from_slice::<Shape>(&raw)?.base_definition;
                if row.derivation.as_deref() != Some("constraint") {
                    sizes.insert(row.file.clone(), raw.len());
                    bodies.insert(row.file.clone(), raw);
                }
            }
            entries.push(row);
        }
        if !bodies.is_empty() {
            let pkg = Package::from_lazy(
                PackageInfo::read(package_json.as_bytes())?,
                vec![],
                vec![],
                sizes,
                Arc::new(Bodies(bodies)),
            );
            for e in &mut entries {
                if e.kind == "StructureDefinition" && e.derivation.as_deref() != Some("constraint")
                {
                    e.outline = pkg.prepare_outline(&e.file)?;
                }
            }
        }
        let mut strings = vec![];
        let mut ids = HashMap::new();
        let mut intern = |s: String| {
            *ids.entry(s.clone()).or_insert_with(|| {
                strings.push(s);
                strings.len() as u32 - 1
            })
        };
        let edges = db
            .prepare("SELECT rid,seq,kind,target,path,flags FROM edge ORDER BY rid,seq")?
            .query_map([], |r| {
                Ok([
                    r.get(0)?,
                    r.get(1)?,
                    intern(r.get(2)?),
                    intern(r.get(3)?),
                    intern(r.get(4)?),
                    r.get(5)?,
                ])
            })?
            .collect::<rusqlite::Result<_>>()?;
        Projection::Package(LeafMeta {
            package_json,
            cs_rev,
            vs_rev,
            deps,
            examples: val["type"] == "fhir.examples",
            entries,
            strings,
            edges,
        })
    };
    Ok((meta.encode()?, roots.into_iter().map(|(_, p)| p).collect()))
}

// SQLite rowid table with 4096 usable bytes, no reserved bytes. Include the
// cell page as well as every overflow page, even when VACUUM reorders them.
fn frames(mut f: File, root: u32) -> Result<HashMap<u32, (u32, u32)>> {
    let mut pages = vec![root];
    let mut out = HashMap::new();
    let mut read = |p: u32, b: &mut [u8]| -> Result<()> {
        f.seek(SeekFrom::Start(
            u64::from(p.checked_sub(1).ok_or("zero page")?) * 4096,
        ))?;
        f.read_exact(b)?;
        Ok(())
    };
    let be = |b: &[u8]| u32::from_be_bytes(b[..4].try_into().unwrap());
    while let Some(p) = pages.pop() {
        let mut b = [0; 4096];
        read(p, &mut b)?;
        let start = match b[0] {
            5 => {
                pages.push(be(&b[8..]));
                12
            }
            13 => 8,
            _ => return Err("body btree".into()),
        };
        for i in 0..u16::from_be_bytes([b[3], b[4]]) as usize {
            let j = start + i * 2;
            let mut x = u16::from_be_bytes([b[j], b[j + 1]]) as usize;
            if start == 12 {
                pages.push(be(&b[x..]));
                continue;
            }
            let mut varint = || {
                let mut n = 0;
                loop {
                    let c = b[x];
                    x += 1;
                    n = n * 128 + usize::from(c & 127);
                    if c < 128 {
                        return n;
                    }
                }
            };
            let size = varint();
            let rid = varint() as u32;
            let (mut lo, mut hi) = (p, p);
            if size > 4061 {
                let min = 4084 * 32 / 255 - 23;
                let k = min + (size - min) % 4092;
                let local = if k > 4061 { min } else { k };
                let mut next = be(&b[x + local..]);
                for _ in 0..(size - local).div_ceil(4092) {
                    lo = lo.min(next);
                    hi = hi.max(next);
                    let mut link = [0; 4];
                    read(next, &mut link)?;
                    next = be(&link)
                }
                if next != 0 {
                    return Err("broken overflow chain".into());
                }
            }
            let first = (lo - 1) / 8;
            out.insert(rid, (first, (hi - 1) / 8 - first + 1));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hints_cover_cell_and_overflow_after_vacuum() -> Result<()> {
        let path = std::env::temp_dir().join(format!("sqz2-spans-{}.sqlite", std::process::id()));
        let db = Connection::open(&path)?;
        db.execute_batch(
            "PRAGMA page_size=4096; CREATE TABLE body(rid INTEGER PRIMARY KEY,raw BLOB NOT NULL);",
        )?;
        let mut expected = vec![];
        for rid in 1..=180u32 {
            let len = if rid % 9 == 0 { 100003 } else { 3900 };
            let marker: Vec<_> = (0..len).map(|i| (i % 241) as u8).collect();
            db.execute(
                "INSERT INTO body VALUES(?,?)",
                rusqlite::params![rid, &marker],
            )?;
            expected.push(marker);
        }
        db.execute_batch("VACUUM;")?;
        let root = db.query_row(
            "SELECT rootpage FROM sqlite_schema WHERE name='body'",
            [],
            |r| r.get(0),
        )?;
        let spans = frames(File::open(&path)?, root)?;
        assert_eq!(spans.len(), expected.len());
        // dbstat reports every overflow page with a path ending in +NNNNNN.
        // Check the envelope against independently enumerated SQLite pages.
        let mut pages =
            db.prepare("SELECT pageno FROM dbstat WHERE name='body' AND pagetype!='internal'")?;
        for page in pages.query_map([], |r| r.get::<_, u32>(0))? {
            let frame = (page? - 1) / 8;
            assert!(spans.values().any(|&(a, n)| frame >= a && frame < a + n));
        }
        for (i, b) in expected.iter().enumerate() {
            let (_, n) = spans[&(i as u32 + 1)];
            assert!(n as usize * 32768 >= b.len());
        }
        std::fs::remove_file(path)?;
        Ok(())
    }
}
