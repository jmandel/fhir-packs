//! Verified hydration. Only the immutable SQLite path and projection survive opening.
use pack_compose::meta::Projection;
use pack_trust::{
    LeafDescriptor,
    sqz::{self, Index},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Clone)]
pub struct DiskStore {
    root: PathBuf,
    verify_db: bool,
}

fn digest(file: &mut File, bytes: u64, expected: &str) -> io::Result<()> {
    file.rewind()?;
    let mut hash = Sha256::new();
    let len = io::copy(file, &mut hash)?;
    let actual = format!("{:x}", hash.finalize());
    if actual != expected || len != bytes {
        return Err(io::Error::other(format!(
            "SHA-256 mismatch: expected {expected} ({bytes} bytes), actual {actual} ({len} bytes)"
        )));
    }
    Ok(())
}
fn read_at(file: &mut File, off: u64, n: usize) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(off))?;
    let mut b = vec![0; n];
    file.read_exact(&mut b)?;
    Ok(b)
}

impl DiskStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            verify_db: true,
        }
    }
    /// Skip full-file SHA-256 re-hashing of already-hydrated `.sqlite` files on open
    /// (length and signed `.meta` projection are still checked).
    pub fn verify_db(mut self, yes: bool) -> Self {
        self.verify_db = yes;
        self
    }
    fn paths(&self, d: &LeafDescriptor) -> io::Result<(PathBuf, PathBuf)> {
        let info = d
            .sqz
            .as_ref()
            .ok_or_else(|| io::Error::other("missing SQZ descriptor"))?;
        for sha in [&d.file_sha, &info.sha256] {
            if sha.len() != 64 || !sha.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err(io::Error::other("invalid digest"));
            }
        }
        if d.bytes != info.raw_bytes
            || info.meta_bytes > info.prefix_bytes
            || info.prefix_bytes as usize > sqz::MAX_PREFIX
        {
            return Err(io::Error::other("invalid SQZ geometry"));
        }
        Ok((
            self.root.join(format!("{}.sqlite", d.file_sha)),
            self.root.join(format!("{}.meta", info.sha256)),
        ))
    }
    /// The descriptor comes from the signed snapshot. Reuse requires the same signed
    /// digests at open, even if another process pre-populated this cache.
    pub fn hydrate(&self, d: &LeafDescriptor, encoded: &Path) -> io::Result<()> {
        let (path, meta) = self.paths(d)?;
        let info = d.sqz.as_ref().unwrap();
        let mut file = File::open(encoded)?;
        digest(&mut file, info.sqz_bytes, &info.sha256)?;
        let first = read_at(&mut file, 0, info.meta_bytes as usize)?;
        let (h, b) = sqz::metadata(info, &first)?;
        Projection::decode(&b).map_err(io::Error::other)?;
        let index = Index::parse_index(
            info,
            &h,
            &read_at(
                &mut file,
                info.meta_bytes as u64,
                (info.prefix_bytes - info.meta_bytes) as usize,
            )?,
        )?;
        fs::create_dir_all(&self.root)?;
        let mut db = NamedTempFile::new_in(&self.root)?;
        let mut hash = Sha256::new();
        let mut size = 0u64;
        for i in 0..d.bytes.div_ceil(sqz::FRAME as u64) {
            let raw = index.decode_with(i as usize, |off, n, proof| {
                let block = proof.map(|p| read_at(&mut file, p, 4096)).transpose()?;
                Ok((read_at(&mut file, off, n)?, block))
            })?;
            db.write_all(&raw)?;
            hash.update(&raw);
            size += raw.len() as u64;
        }
        if size != d.bytes || format!("{:x}", hash.finalize()) != d.file_sha {
            return Err(io::Error::other("decoded file mismatch"));
        }
        let mut projection = NamedTempFile::new_in(&self.root)?;
        projection.write_all(&first)?;
        // Publish the database last. Readers require both independently verified files.
        for (tmp, dest) in [(projection, meta), (db, path)] {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                tmp.as_file()
                    .set_permissions(fs::Permissions::from_mode(0o644))?;
            }
            tmp.as_file().sync_all()?;
            tmp.persist(dest)?;
        }
        #[cfg(unix)]
        File::open(&self.root)?.sync_all()?;
        Ok(())
    }
    /// A generation will still authenticate both objects before publication.
    pub fn installed(&self, d: &LeafDescriptor) -> bool {
        self.paths(d).is_ok_and(|(db, meta)| {
            db.metadata().is_ok_and(|m| m.len() == d.bytes)
                && meta
                    .metadata()
                    .is_ok_and(|m| m.len() == u64::from(d.sqz.as_ref().unwrap().meta_bytes))
        })
    }
    pub(crate) fn open(&self, d: &LeafDescriptor) -> io::Result<(PathBuf, Projection)> {
        let (path, meta) = self.paths(d)?;
        let info = d.sqz.as_ref().unwrap();
        let context = |p: &Path, e: io::Error| {
            io::Error::new(
                e.kind(),
                format!("{} at {}: {e}", d.identity.join("#"), p.display()),
            )
        };
        let projection = (|| {
            let mut f = File::open(&meta)?;
            if f.metadata()?.len() != info.meta_bytes as u64 {
                return Err(io::Error::other("bad projection length"));
            }
            let (_, b) = sqz::metadata(info, &read_at(&mut f, 0, info.meta_bytes as usize)?)?;
            Projection::decode(&b).map_err(io::Error::other)
        })()
        .map_err(|e| context(&meta, e))?;
        File::open(&path)
            .and_then(|mut f| {
                if self.verify_db {
                    digest(&mut f, d.bytes, &d.file_sha)
                } else {
                    let len = f.metadata()?.len();
                    if len != d.bytes {
                        Err(io::Error::other(format!(
                            "length mismatch: expected {} bytes, actual {len} bytes",
                            d.bytes
                        )))
                    } else {
                        Ok(())
                    }
                }
            })
            .map_err(|e| context(&path, e))?;
        Ok((path, projection))
    }
}
