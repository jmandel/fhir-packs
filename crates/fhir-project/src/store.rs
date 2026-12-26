//! Local shared pack folder + separate transient Range block cache + interprocess rollback watermark.
//!
//! Shared folder layout (100% compatible with `packs.fhir.me` and `fhirpack.mjs`):
//!   <root>/releases/v1/registry.json
//!   <root>/releases/v1/trust.json
//!   <root>/registry/<snapshotSha>.json
//!   <root>/registry/<snapshotSha>.json.sig
//!   <root>/sqz/<sqzSha>.sqz
//!   <root>/packs/<lockSha>.lock.json
//!
//! Transient Range blocks are stored strictly under `<root>/.range-cache/blocks/<sqzSha>/<off>-<len>`
//! so they never collide with full `sqz/<sqzSha>.sqz` files.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
pub struct PackStore {
    /// Shared pack folder holding full `.sqz` files, `releases/v1/`, `registry/`, `packs/`.
    pub root: PathBuf,
    /// Separate root for transient online Range blocks & rollback watermark state.
    pub state_root: PathBuf,
}

impl PackStore {
    pub fn resolve(explicit: Option<&Path>) -> Result<Self, String> {
        let root = match explicit {
            Some(p) => p.to_path_buf(),
            None => default_cache_dir()?,
        };
        let state_root = root.join(".fhirpack-state");
        Ok(Self { root, state_root })
    }

    pub fn head_path(&self) -> PathBuf {
        self.root.join("releases/v1/registry.json")
    }
    pub fn trust_export_path(&self) -> PathBuf {
        self.root.join("releases/v1/trust.json")
    }
    pub fn snapshot_path(&self, sha: &str) -> PathBuf {
        self.root.join(format!("registry/{sha}.json"))
    }
    pub fn snapshot_sig_path(&self, sha: &str) -> PathBuf {
        self.root.join(format!("registry/{sha}.json.sig"))
    }
    pub fn sqz_path(&self, sqz_sha: &str) -> PathBuf {
        self.root.join(format!("sqz/{sqz_sha}.sqz"))
    }
    pub fn pack_manifest_path(&self, lock_sha: &str) -> PathBuf {
        self.root.join(format!("packs/{lock_sha}.lock.json"))
    }
    pub fn block_path(&self, sqz_sha: &str, offset: u64, len: usize) -> PathBuf {
        self.state_root
            .join(format!("blocks/{sqz_sha}/{offset}-{len}"))
    }
    pub fn has_full_sqz(&self, sqz_sha: &str, expected_bytes: u64) -> bool {
        fs::metadata(self.sqz_path(sqz_sha))
            .map(|m| m.is_file() && m.len() == expected_bytes)
            .unwrap_or(false)
    }

    pub fn write_atomic(&self, dest: &Path, data: &[u8]) -> io::Result<()> {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let file_name = dest
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("artifact");
        let tmp = dest.with_file_name(format!(".{file_name}.tmp.{pid}.{seq}"));
        {
            let mut f = File::create(&tmp)?;
            f.write_all(data)?;
            f.sync_all()?;
        }
        fs::rename(&tmp, dest)?;
        Ok(())
    }

    pub fn stage_stream_verified(
        &self,
        dest: &Path,
        expected_sha256: &str,
        expected_bytes: u64,
        mut reader: impl Read,
    ) -> Result<(), String> {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let tmp = dest.with_file_name(format!(".sqz.tmp.{pid}.{seq}"));
        let mut out = File::create(&tmp).map_err(|e| format!("create temp {}: {e}", tmp.display()))?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut total: u64 = 0;
        let result = (|| -> Result<(), String> {
            loop {
                let n = reader.read(&mut buf).map_err(|e| format!("stream read: {e}"))?;
                if n == 0 {
                    break;
                }
                total = total
                    .checked_add(n as u64)
                    .ok_or("download byte overflow")?;
                if total > expected_bytes {
                    return Err(format!(
                        "download exceeded expected length ({total} > {expected_bytes})"
                    ));
                }
                hasher.update(&buf[..n]);
                out.write_all(&buf[..n]).map_err(|e| format!("write temp: {e}"))?;
            }
            if total != expected_bytes {
                return Err(format!(
                    "truncated download ({total} != {expected_bytes})"
                ));
            }
            let got = format!("{:x}", hasher.finalize());
            if got != expected_sha256 {
                return Err(format!(
                    "SQZ sha256 mismatch: expected {expected_sha256}, got {got}"
                ));
            }
            out.sync_all().map_err(|e| format!("sync temp: {e}"))?;
            Ok(())
        })();
        drop(out);
        if let Err(e) = result {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        fs::rename(&tmp, dest).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("rename to {}: {e}", dest.display())
        })?;
        Ok(())
    }

    pub fn verify_file_sha256(path: &Path, expected_sha256: &str, expected_bytes: u64) -> Result<(), String> {
        let mut f = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
        let meta = f.metadata().map_err(|e| e.to_string())?;
        if meta.len() != expected_bytes {
            return Err(format!(
                "length mismatch for {}: expected {expected_bytes}, got {}",
                path.display(),
                meta.len()
            ));
        }
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = f.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let got = format!("{:x}", hasher.finalize());
        if got != expected_sha256 {
            return Err(format!(
                "sha256 mismatch for {}: expected {expected_sha256}, got {got}",
                path.display()
            ));
        }
        Ok(())
    }

    /// Check and atomically persist the per-(trust_domain, channel, trust_epoch) rollback watermark
    /// under an interprocess lockfile. Rejects rollbacks (`seq < prev`) and equal-sequence forks
    /// (`seq == prev && head_sha != prev_sha`).
    pub fn check_and_record_sequence(
        &self,
        trust_domain: &str,
        channel: &str,
        trust_epoch: &str,
        sequence: u64,
        head_sha: &str,
        persist: bool,
    ) -> Result<u64, String> {
        let key = format!("{trust_domain}:{channel}:{trust_epoch}");
        let state_file = self.state_root.join("sequence-watermarks.json");
        if !persist {
            // Read-only check when offline or when state dir doesn't exist yet.
            if let Ok(raw) = fs::read(&state_file)
                && let Ok(map) = serde_json::from_slice::<BTreeMap<String, Watermark>>(&raw)
                && let Some(prev) = map.get(&key)
            {
                check_watermark(prev, sequence, head_sha)?;
                return Ok(prev.sequence);
            }
            return Ok(0);
        }

        fs::create_dir_all(&self.state_root).map_err(|e| e.to_string())?;
        let _lock = LockFile::acquire(&self.state_root.join("sequence.lock"))?;
        let mut map: BTreeMap<String, Watermark> = match fs::read(&state_file) {
            Ok(raw) => serde_json::from_slice(&raw)
                .map_err(|e| format!("corrupt sequence watermark store: {e}"))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(format!("read watermark store: {e}")),
        };
        let min_seq = if let Some(prev) = map.get(&key) {
            check_watermark(prev, sequence, head_sha)?;
            prev.sequence
        } else {
            0
        };
        map.insert(
            key,
            Watermark {
                sequence,
                head_sha: head_sha.to_owned(),
            },
        );
        let bytes = serde_json::to_vec_pretty(&map).map_err(|e| e.to_string())?;
        self.write_atomic(&state_file, &bytes)
            .map_err(|e| format!("write watermark store: {e}"))?;
        Ok(min_seq)
    }

    pub fn current_min_sequence(
        &self,
        trust_domain: &str,
        channel: &str,
        trust_epoch: &str,
    ) -> u64 {
        let key = format!("{trust_domain}:{channel}:{trust_epoch}");
        let state_file = self.state_root.join("sequence-watermarks.json");
        fs::read(&state_file)
            .ok()
            .and_then(|raw| serde_json::from_slice::<BTreeMap<String, Watermark>>(&raw).ok())
            .and_then(|m| m.get(&key).map(|w| w.sequence))
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Watermark {
    sequence: u64,
    head_sha: String,
}

fn check_watermark(prev: &Watermark, sequence: u64, head_sha: &str) -> Result<(), String> {
    if sequence < prev.sequence {
        return Err(format!(
            "REGISTRY_ROLLBACK: received sequence {sequence} < high-water mark {}",
            prev.sequence
        ));
    }
    if sequence == prev.sequence && prev.head_sha != head_sha {
        return Err(format!(
            "REGISTRY_FORK: sequence {sequence} payload digest {head_sha} conflicts with previously accepted {}",
            prev.head_sha
        ));
    }
    Ok(())
}

struct LockFile(PathBuf);
impl LockFile {
    fn acquire(path: &Path) -> Result<Self, String> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match OpenOptions::new().write(true).create_new(true).open(path) {
                Ok(mut f) => {
                    let _ = writeln!(f, "{}", std::process::id());
                    return Ok(Self(path.to_path_buf()));
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    // Break stale lock older than 30s
                    if let Ok(m) = fs::metadata(path)
                        && let Ok(age) = m.modified().and_then(|t| t.elapsed().map_err(|_| io::Error::other("clock")))
                        && age > Duration::from_secs(30)
                    {
                        let _ = fs::remove_file(path);
                        continue;
                    }
                    if Instant::now() >= deadline {
                        return Err(format!("timed out waiting for lock {}", path.display()));
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => return Err(format!("lock {}: {e}", path.display())),
            }
        }
    }
}
impl Drop for LockFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn default_cache_dir() -> Result<PathBuf, String> {
    if let Ok(env_dir) = std::env::var("FHIRPACK_CACHE")
        && !env_dir.trim().is_empty()
    {
        return Ok(PathBuf::from(env_dir));
    }
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME")
        && !xdg.trim().is_empty()
    {
        return Ok(PathBuf::from(xdg).join("fhirpack"));
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        return Ok(PathBuf::from(home).join(".cache/fhirpack"));
    }
    Err("cannot determine default cache dir; specify --cache DIR".into())
}
