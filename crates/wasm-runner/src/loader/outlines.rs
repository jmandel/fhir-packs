//! Prepared outlines for standard releases. The FHIRPath model enumerates
//! specializations, including base links and abstract flags, before evaluation.
//! The cache is keyed by exact manifest and entry digests, never by a URL.
//! No match (including any changed resource) takes the normal full reader.
use super::*;
use std::collections::BTreeMap;

type Cache = BTreeMap<[u8; 32], &'static [u8]>;

pub(super) fn key(manifest: &[u8; 32], source: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(manifest)
        .chain_update(source)
        .finalize()
        .into()
}

pub(super) fn lookup(key: &[u8; 32]) -> Option<&'static [u8]> {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let mut bytes: &[u8] = include_bytes!("outlines.bin");
            let mut map = Cache::new();
            while !bytes.is_empty() {
                let (header, rest) = bytes.split_at(34);
                let len = u16::from_le_bytes(header[32..].try_into().unwrap()) as usize;
                map.insert(header[..32].try_into().unwrap(), &rest[..len]);
                bytes = &rest[len..];
            }
            map
        })
        .get(key)
        .copied()
}

// Stored CodeSystems must be checked for modifiers even when the requested
// code belongs to another include. Reuse only exact, pre-scanned sources.
pub(super) fn modifier_free(hash: &[u8; 32]) -> bool {
    include_bytes!("modifier-free.bin")
        .as_chunks::<32>()
        .0
        .binary_search(hash)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{Connection, OpenFlags};

    #[test]
    fn prepared_entries_require_exact_keys() {
        let outline = &include_bytes!("outlines.bin")[..32];
        let mut digest: [u8; 32] = outline.try_into().unwrap();
        assert!(lookup(&digest).is_some());
        digest[0] ^= 1;
        assert!(lookup(&digest).is_none());

        let (hashes, tail) = include_bytes!("modifier-free.bin").as_chunks::<32>();
        assert!(tail.is_empty() && hashes.windows(2).all(|w| w[0] < w[1]));
        let mut source = hashes[0];
        assert!(modifier_free(&source));
        source[0] ^= 1;
        assert!(!modifier_free(&source));
    }

    struct Bodies(HashMap<String, Vec<u8>>);
    impl LazyBacking for Bodies {
        fn read(&self, file: &str) -> Option<Vec<u8>> {
            self.0.get(file).cloned()
        }
    }

    // Set OUTLINE_CATALOG to a builder catalog to check every cached field.
    // Add UPDATE_OUTLINES=1 to regenerate after changing the converter/codec.
    #[test]
    fn compare_with_full_definitions() {
        let Some(root) = std::env::var_os("OUTLINE_CATALOG") else {
            return;
        };
        let root = Path::new(&root).join(".build");
        let open = |file: &str| {
            Connection::open_with_flags(root.join(file), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
        };
        let db = open("inventory.sqlite");
        let mut q = db
            .prepare("SELECT id,json_extract(metadata,'$.fileSha') FROM artifact WHERE json_extract(metadata,'$.format')='fhir-pkg-leaf/v1'")
            .unwrap();
        let mut cache = BTreeMap::new();
        let mut clean = std::collections::BTreeSet::new();
        for row in q
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .unwrap()
        {
            let (id, sha) = row.unwrap();
            let leaf = open(&sha);
            // p_source is the normalized JSON scanned by Indexed::unknown_modifier.
            // Small systems are cheaper to check inline than to ship every digest.
            let mut scan=leaf.prepare(r#"SELECT source_sha, instr(json, '"modifierExtension"') FROM entry JOIN p_source USING(cs_idx) WHERE plain_len >= 32768"#).unwrap();
            for row in scan
                .query_map([], |r| Ok((r.get::<_, [u8; 32]>(0)?, r.get::<_, i64>(1)?)))
                .unwrap()
            {
                let (digest, found) = row.unwrap();
                if found == 0 {
                    clean.insert(digest);
                }
            }
            if !fhir_validator::version::is_core_package(&id) {
                continue;
            }
            let pkg: String = leaf
                .query_row("SELECT package_json FROM manifest", [], |r| r.get(0))
                .unwrap();
            let manifest = Sha256::digest(pkg.as_bytes()).into();
            let info = PackageInfo::read(pkg.as_bytes()).unwrap();
            let mut entries = vec![];
            let mut sizes = HashMap::new();
            let mut bodies = HashMap::new();
            let mut query=leaf.prepare("SELECT rid,file,kind,id,url,version,supplements,content,derivation,identifiers FROM entry WHERE kind='StructureDefinition' AND other=0 ORDER BY rid").unwrap();
            for r in query
                .query_map([], |r| Ok((r.get::<_, u32>(0)?, entry(r)?)))
                .unwrap()
            {
                let (rid, e) = r.unwrap();
                if e.derivation.as_deref() != Some("constraint") {
                    let raw: Vec<u8> = leaf
                        .query_row("SELECT raw FROM body WHERE rid=?", [rid], |r| r.get(0))
                        .unwrap();
                    sizes.insert(e.file.clone(), raw.len());
                    bodies.insert(e.file.clone(), raw);
                }
                entries.push(e);
            }
            let data = Arc::new(Bodies(bodies));
            let make = |entries| {
                Package::from_lazy(info.clone(), entries, vec![], sizes.clone(), data.clone())
            };
            let unpinned = make(vec![]);
            let full = make(entries.clone());
            let mut fast = make(entries);
            for (file, raw) in &data.0 {
                let hash = key(&manifest, &Sha256::digest(raw));
                let encoded = unpinned.prepare_outline(file).unwrap();
                fast.install_outline(file, &encoded).unwrap();
                cache.insert(hash, encoded);
            }
            let info = Arc::new(info);
            for file in data.0.keys() {
                assert_eq!(
                    fast.outline(file, &info),
                    full.outline(file, &info),
                    "{file}"
                );
            }
        }
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/loader/modifier-free.bin");
        let bytes: Vec<u8> = clean.into_iter().flatten().collect();
        if std::env::var("UPDATE_OUTLINES").as_deref() == Ok("1") {
            std::fs::write(&path, &bytes).unwrap()
        }
        assert!(
            std::fs::read(path).unwrap() == bytes,
            "stale modifier scans"
        );
        assert!(!cache.is_empty());
        let mut out = vec![];
        for (key, bytes) in cache {
            out.extend(key);
            out.extend(u16::try_from(bytes.len()).unwrap().to_le_bytes());
            out.extend(bytes);
        }
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/loader/outlines.bin");
        if std::env::var("UPDATE_OUTLINES").as_deref() == Ok("1") {
            std::fs::write(&path, &out).unwrap()
        }
        assert!(
            std::fs::read(path).unwrap() == out,
            "stale prepared outlines"
        );
    }
}
