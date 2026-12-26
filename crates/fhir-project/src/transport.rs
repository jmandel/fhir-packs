//! Verified positional I/O transport implementing `NativeHost` for both strict offline
//! local `.sqz` files (`pread`) and online HTTP Range-GET streaming (`?edge=1`) with
//! nearby-span coalescing, parallel distant `read_pair`, singleflight dedup, and disk block caching.

use crate::store::PackStore;
use fhir_engine::native::{LeafDescriptor, NativeHost};
use flate2::read::GzDecoder;
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read},
    sync::{
        Arc, Condvar, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

#[cfg(unix)]
use std::os::unix::fs::FileExt;

const MAX_META_BYTES: u64 = 64 << 20;
const EDGE_CACHE_LIMIT: u64 = 450 * 1024 * 1024;
const COALESCE_GAP_MAX: u64 = 16 * 1024;
const COALESCE_TOTAL_MAX: u64 = 96 * 1024;

fn sqz_url(base: &str, sqz_sha: &str, total_len: u64) -> String {
    if total_len < EDGE_CACHE_LIMIT {
        format!("{base}/sqz/{sqz_sha}.sqz?edge=1")
    } else {
        format!("{base}/sqz/{sqz_sha}.sqz")
    }
}

#[derive(Debug, Default)]
pub struct IoStats {
    pub http_206_count: AtomicU64,
    pub http_bytes: AtomicU64,
    pub disk_block_hits: AtomicU64,
    pub local_file_reads: AtomicU64,
}

impl IoStats {
    pub fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({
            "http206Count": self.http_206_count.load(Ordering::Relaxed),
            "httpBytes": self.http_bytes.load(Ordering::Relaxed),
            "diskBlockHits": self.disk_block_hits.load(Ordering::Relaxed),
            "localFileReads": self.local_file_reads.load(Ordering::Relaxed),
        })
    }
}

enum HandleSource {
    LocalFile { file: Arc<File>, total_len: u64 },
    OnlineRange { sqz_sha: String, total_len: u64 },
}

struct InFlight {
    done: Mutex<Option<Result<Vec<u8>, String>>>,
    cv: Condvar,
}

pub struct SqzTransport {
    store: PackStore,
    base_url: Option<String>,
    agent: Option<ureq::Agent>,
    handles: RwLock<HashMap<u32, Arc<HandleSource>>>,
    inflight: Mutex<HashMap<(String, u64, usize), Arc<InFlight>>>,
    pub stats: IoStats,
}

impl SqzTransport {
    pub fn offline(store: PackStore) -> Self {
        Self {
            store,
            base_url: None,
            agent: None,
            handles: RwLock::default(),
            inflight: Mutex::default(),
            stats: IoStats::default(),
        }
    }

    pub fn online(store: PackStore, base_url: &str) -> Self {
        let cfg = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_recv_body(Some(Duration::from_secs(120)))
            .max_redirects(0)
            .http_status_as_error(false)
            .build();
        Self {
            store,
            base_url: Some(base_url.trim_end_matches('/').to_owned()),
            agent: Some(cfg.into()),
            handles: RwLock::default(),
            inflight: Mutex::default(),
            stats: IoStats::default(),
        }
    }

    pub fn is_offline(&self) -> bool {
        self.agent.is_none()
    }

    pub fn store(&self) -> &PackStore {
        &self.store
    }

    /// Bind a handle allocated by `Session` to either its local `.sqz` file or online Range source.
    pub fn bind(&self, handle: u32, desc: &LeafDescriptor) -> Result<(), String> {
        let info = desc
            .sqz
            .as_ref()
            .ok_or_else(|| format!("descriptor {} missing SQZ metadata", desc.file_sha))?;
        let local_path = self.store.sqz_path(&info.sha256);
        let src = if self.store.has_full_sqz(&info.sha256, info.sqz_bytes) {
            let file = File::open(&local_path)
                .map_err(|e| format!("open {}: {e}", local_path.display()))?;
            Arc::new(HandleSource::LocalFile {
                file: Arc::new(file),
                total_len: info.sqz_bytes,
            })
        } else if self.is_offline() {
            return Err(format!(
                "OFFLINE_ARTIFACT_MISSING: {} (sqz/{}.sqz) not found in {}; run `fhirpack pull` first",
                desc.identity.join("#"),
                info.sha256,
                self.store.root.display()
            ));
        } else {
            Arc::new(HandleSource::OnlineRange {
                sqz_sha: info.sha256.clone(),
                total_len: info.sqz_bytes,
            })
        };
        let mut map = self.handles.write().unwrap();
        if map.insert(handle, src).is_some() {
            return Err(format!("duplicate transport handle {handle}"));
        }
        Ok(())
    }

    /// Fetch a metadata artifact (registry head, snapshot JSON, `.sig`) with strict size cap
    /// and gzip decoding (`Accept-Encoding: gzip` for JSON, `identity` for binary `.sig`).
    pub fn fetch_metadata(&self, rel_path: &str, accept_gzip: bool) -> Result<Vec<u8>, String> {
        let agent = self
            .agent
            .as_ref()
            .ok_or_else(|| format!("OFFLINE_METADATA_MISSING: {rel_path}"))?;
        let base = self.base_url.as_deref().unwrap();
        let url = format!("{base}/{rel_path}");
        let mut req = agent.get(&url);
        if accept_gzip {
            req = req.header("Accept-Encoding", "gzip");
        } else {
            req = req.header("Accept-Encoding", "identity");
        }
        let resp = req.call().map_err(|e| format!("GET {url}: {e}"))?;
        let status = resp.status().as_u16();
        if status != 200 {
            return Err(format!("HTTP {status} fetching {url}"));
        }
        let enc = resp
            .headers()
            .get("content-encoding")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_ascii_lowercase());
        let reader = resp.into_body().into_reader();
        let mut out = Vec::new();
        match enc.as_deref() {
            None | Some("") | Some("identity") => {
                reader
                    .take(MAX_META_BYTES + 1)
                    .read_to_end(&mut out)
                    .map_err(|e| format!("read {url}: {e}"))?;
            }
            Some("gzip") => {
                GzDecoder::new(reader)
                    .take(MAX_META_BYTES + 1)
                    .read_to_end(&mut out)
                    .map_err(|e| format!("gunzip {url}: {e}"))?;
            }
            Some(other) => {
                return Err(format!("unsupported Content-Encoding '{other}' for {url}"));
            }
        }
        if out.len() as u64 > MAX_META_BYTES {
            return Err(format!("metadata {url} exceeded {MAX_META_BYTES} byte cap"));
        }
        Ok(out)
    }

    /// Stream-download a full `.sqz` object into the shared folder with SHA-256 + length verification.
    pub fn download_full_sqz(&self, sqz_sha: &str, expected_bytes: u64) -> Result<(), String> {
        let dest = self.store.sqz_path(sqz_sha);
        if self.store.has_full_sqz(sqz_sha, expected_bytes) {
            if PackStore::verify_file_sha256(&dest, sqz_sha, expected_bytes).is_ok() {
                return Ok(());
            }
            let _ = fs::remove_file(&dest);
        }
        let agent = self
            .agent
            .as_ref()
            .ok_or_else(|| format!("OFFLINE_ARTIFACT_MISSING: sqz/{sqz_sha}.sqz"))?;
        let base = self.base_url.as_deref().unwrap();
        let url = sqz_url(base, sqz_sha, expected_bytes);
        let resp = agent
            .get(&url)
            .header("Accept-Encoding", "identity")
            .call()
            .map_err(|e| format!("GET {url}: {e}"))?;
        let status = resp.status().as_u16();
        if status != 200 {
            return Err(format!("HTTP {status} downloading {url}"));
        }
        if let Some(enc) = resp
            .headers()
            .get("content-encoding")
            .and_then(|v| v.to_str().ok())
            && !enc.trim().is_empty()
            && !enc.eq_ignore_ascii_case("identity")
        {
            return Err(format!("unexpected Content-Encoding '{enc}' on SQZ {url}"));
        }
        let reader = resp.into_body().into_reader();
        self.store
            .stage_stream_verified(&dest, sqz_sha, expected_bytes, reader)
    }

    // Pin the exact authenticated Section 1 prefix, including the SQZ header.
    pub(crate) fn projection_sha(&self, desc: &LeafDescriptor) -> Result<String, String> {
        let info = desc.sqz.as_ref().ok_or("missing SQZ")?;
        let n = info.meta_bytes as usize;
        if n > pack_trust::sqz::MAX_PREFIX {
            return Err("oversized SQZ metadata".into());
        }
        let bytes = if self.store.has_full_sqz(&info.sha256, info.sqz_bytes) {
            let mut b = vec![0; n];
            File::open(self.store.sqz_path(&info.sha256))
                .and_then(|mut f| f.read_exact(&mut b))
                .map_err(|e| e.to_string())?;
            b
        } else {
            self.fetch_range_cached(&info.sha256, info.sqz_bytes, 0, n)
                .map_err(|e| e.to_string())?
        };
        pack_trust::sqz::authenticate(info, &bytes).map_err(|e| e.to_string())?;
        Ok(pack_trust::sha256_hex(&bytes))
    }

    fn fetch_range_cached(
        &self,
        sqz_sha: &str,
        total_len: u64,
        offset: u64,
        len: usize,
    ) -> io::Result<Vec<u8>> {
        if len == 0 {
            return Ok(vec![]);
        }
        let end = offset
            .checked_add(len as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "range overflow"))?;
        if end > total_len {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "range past end of SQZ",
            ));
        }

        let block_file = self.store.block_path(sqz_sha, offset, len);
        if let Ok(bytes) = fs::read(&block_file)
            && bytes.len() == len
        {
            self.stats.disk_block_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(bytes);
        }

        // Singleflight dedup across concurrent worker threads (never hold map lock across network I/O).
        let key = (sqz_sha.to_owned(), offset, len);
        let (flight, is_leader) = {
            let mut map = self.inflight.lock().unwrap();
            if let Some(existing) = map.get(&key) {
                (existing.clone(), false)
            } else {
                let f = Arc::new(InFlight {
                    done: Mutex::new(None),
                    cv: Condvar::new(),
                });
                map.insert(key.clone(), f.clone());
                (f, true)
            }
        };

        if !is_leader {
            let mut guard = flight.done.lock().unwrap();
            while guard.is_none() {
                guard = flight.cv.wait(guard).unwrap();
            }
            return match guard.as_ref().unwrap() {
                Ok(b) => Ok(b.clone()),
                Err(e) => Err(io::Error::other(e.clone())),
            };
        }

        let fetched = self.fetch_range_http(sqz_sha, total_len, offset, len);
        if let Ok(ref bytes) = fetched {
            let _ = self.store.write_atomic(&block_file, bytes);
        }
        {
            let mut map = self.inflight.lock().unwrap();
            map.remove(&key);
        }
        {
            let mut guard = flight.done.lock().unwrap();
            *guard = Some(fetched.as_ref().cloned().map_err(|e| e.to_string()));
            flight.cv.notify_all();
        }
        fetched
    }

    fn fetch_range_http(
        &self,
        sqz_sha: &str,
        total_len: u64,
        offset: u64,
        len: usize,
    ) -> io::Result<Vec<u8>> {
        let agent = self
            .agent
            .as_ref()
            .ok_or_else(|| io::Error::other("offline transport cannot fetch HTTP range"))?;
        let base = self.base_url.as_deref().unwrap();
        let end_inclusive = offset + len as u64 - 1;
        let url = sqz_url(base, sqz_sha, total_len);
        let resp = agent
            .get(&url)
            .header("Range", &format!("bytes={offset}-{end_inclusive}"))
            .header("Accept-Encoding", "identity")
            .call()
            .map_err(|e| io::Error::other(format!("Range GET {url}: {e}")))?;
        let status = resp.status().as_u16();
        if status != 206 {
            return Err(io::Error::other(format!(
                "expected HTTP 206 for Range GET {url}, got {status}"
            )));
        }
        if let Some(enc) = resp
            .headers()
            .get("content-encoding")
            .and_then(|v| v.to_str().ok())
            && !enc.trim().is_empty()
            && !enc.eq_ignore_ascii_case("identity")
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected Content-Encoding '{enc}' on Range GET"),
            ));
        }
        let cr = resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing Content-Range"))?;
        let expected_cr = format!("bytes {offset}-{end_inclusive}/{total_len}");
        if cr.trim() != expected_cr {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Content-Range mismatch: expected '{expected_cr}', got '{cr}'"),
            ));
        }
        let mut buf = Vec::with_capacity(len);
        resp.into_body()
            .into_reader()
            .take(len as u64 + 1)
            .read_to_end(&mut buf)?;
        if buf.len() != len {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "Range body length mismatch: expected {len}, got {}",
                    buf.len()
                ),
            ));
        }
        self.stats.http_206_count.fetch_add(1, Ordering::Relaxed);
        self.stats
            .http_bytes
            .fetch_add(len as u64, Ordering::Relaxed);
        Ok(buf)
    }

    fn read_exact_local(
        file: &File,
        total_len: u64,
        offset: u64,
        dst: &mut [u8],
    ) -> io::Result<()> {
        let end = offset
            .checked_add(dst.len() as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "offset overflow"))?;
        if end > total_len {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "read past EOF",
            ));
        }
        #[cfg(unix)]
        {
            let mut done = 0usize;
            while done < dst.len() {
                let n = file.read_at(&mut dst[done..], offset + done as u64)?;
                if n == 0 {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "short pread"));
                }
                done += n;
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            use std::io::Seek;
            let mut f = file.try_clone()?;
            f.seek(io::SeekFrom::Start(offset))?;
            f.read_exact(dst)
        }
    }
}

impl NativeHost for SqzTransport {
    fn unbind(&self, handle: u32) {
        self.handles.write().unwrap().remove(&handle);
    }

    fn read_at(&self, handle: u32, offset: u64, dst: &mut [u8]) -> io::Result<()> {
        let src = self
            .handles
            .read()
            .unwrap()
            .get(&handle)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unknown handle"))?;
        match src.as_ref() {
            HandleSource::LocalFile { file, total_len } => {
                self.stats.local_file_reads.fetch_add(1, Ordering::Relaxed);
                Self::read_exact_local(file, *total_len, offset, dst)
            }
            HandleSource::OnlineRange { sqz_sha, total_len } => {
                let bytes = self.fetch_range_cached(sqz_sha, *total_len, offset, dst.len())?;
                dst.copy_from_slice(&bytes);
                Ok(())
            }
        }
    }

    fn read_pair(
        &self,
        handle: u32,
        off1: u64,
        dst1: &mut [u8],
        off2: u64,
        dst2: &mut [u8],
    ) -> io::Result<()> {
        let src = self
            .handles
            .read()
            .unwrap()
            .get(&handle)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unknown handle"))?;
        match src.as_ref() {
            HandleSource::LocalFile { file, total_len } => {
                self.stats.local_file_reads.fetch_add(2, Ordering::Relaxed);
                Self::read_exact_local(file, *total_len, off1, dst1)?;
                Self::read_exact_local(file, *total_len, off2, dst2)
            }
            HandleSource::OnlineRange { sqz_sha, total_len } => {
                // Coalesce nearby spans under the cap into one HTTP 206.
                let end1 = off1.saturating_add(dst1.len() as u64);
                let end2 = off2.saturating_add(dst2.len() as u64);
                let lo = off1.min(off2);
                let hi = end1.max(end2);
                let gap = if end1 <= off2 {
                    off2 - end1
                } else if end2 <= off1 {
                    off1 - end2
                } else {
                    0
                };
                if gap <= COALESCE_GAP_MAX && (hi - lo) <= COALESCE_TOTAL_MAX && hi <= *total_len {
                    let combined =
                        self.fetch_range_cached(sqz_sha, *total_len, lo, (hi - lo) as usize)?;
                    let s1 = (off1 - lo) as usize;
                    let s2 = (off2 - lo) as usize;
                    dst1.copy_from_slice(&combined[s1..s1 + dst1.len()]);
                    dst2.copy_from_slice(&combined[s2..s2 + dst2.len()]);
                    return Ok(());
                }
                // Distant proof + frame: fetch in parallel with one bounded helper thread.
                let (r1, r2) = std::thread::scope(|s| {
                    let h1 =
                        s.spawn(|| self.fetch_range_cached(sqz_sha, *total_len, off1, dst1.len()));
                    let r2 = self.fetch_range_cached(sqz_sha, *total_len, off2, dst2.len());
                    let r1 = h1
                        .join()
                        .unwrap_or_else(|_| Err(io::Error::other("range worker panicked")));
                    (r1, r2)
                });
                dst1.copy_from_slice(&r1?);
                dst2.copy_from_slice(&r2?);
                Ok(())
            }
        }
    }
}
