//! Verify signed registry metadata and whole SQZ objects offline. Runtime
//! lock replay and per-frame validation belong to the pinned composer.
use clap::Parser;
use pack_trust::*;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::PathBuf,
};
#[derive(Parser)]
struct Args {
    #[arg(long)]
    trust_store: PathBuf,
    #[arg(long, conflicts_with = "zip", required_unless_present = "zip")]
    dir: Option<PathBuf>,
    #[arg(long)]
    zip: Option<PathBuf>,
    #[arg(long)]
    now: Option<u64>,
}
enum Source {
    Dir(PathBuf),
    Zip(zip::ZipArchive<File>),
}
impl Source {
    fn open(&mut self, name: &str) -> Result<Box<dyn Read + '_>, Box<dyn std::error::Error>> {
        match self {
            Self::Dir(d) => Ok(Box::new(File::open(d.join(name))?)),
            Self::Zip(z) => {
                let file = z.by_name(name)?;
                if file.compression() != zip::CompressionMethod::Stored {
                    return Err("expected STORE zip".into());
                }
                Ok(Box::new(file))
            }
        }
    }
    fn bytes(&mut self, name: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut buf = Vec::new();
        self.open(name)?
            .take(MAX_REGISTRY_SNAPSHOT_BYTES as u64 + 1)
            .read_to_end(&mut buf)?;
        if buf.len() > MAX_REGISTRY_SNAPSHOT_BYTES {
            return Err("oversized metadata".into());
        }
        Ok(buf)
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let trust = serde_json::from_slice(&fs::read(args.trust_store)?)?;
    let mut source = if let Some(dir) = args.dir {
        Source::Dir(dir)
    } else {
        Source::Zip(zip::ZipArchive::new(File::open(args.zip.unwrap())?)?)
    };
    let now = args.now.unwrap_or(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs(),
    );
    let head = verify_registry_head_bytes(
        &source.bytes("releases/v1/registry.json")?,
        &trust,
        &RegistryHeadVerifyOptions {
            now_epoch: Some(now),
            check_engine_sha: true,
            ..Default::default()
        },
    )?;
    let key = format!("registry/{}.json", head.snapshot_sha);
    let snap = verify_registry_snapshot_bytes(
        &source.bytes(&key)?,
        &source.bytes(&(key + ".sig"))?,
        &head.snapshot_sha,
        &trust,
    )?;
    let keys = if matches!(source, Source::Zip(_)) {
        // An export selects artifacts only. Never treat unsigned routes as authoritative.
        let lock = parse_strict_lock(&source.bytes("pack.lock")?)?;
        lock.slots
            .into_iter()
            .map(|s| s.descriptor_sha)
            .collect::<Vec<_>>()
    } else {
        snap.artifacts.keys().cloned().collect()
    };
    if keys.is_empty() {
        return Err("no artifacts".into());
    }
    for id in &keys {
        let d = snap.artifacts.get(id).ok_or("unknown artifact")?;
        if sha256_hex(&serde_json::to_vec(d)?) != *id {
            return Err("descriptor digest mismatch".into());
        }
        let info = d.sqz.as_ref().ok_or("missing SQZ")?;
        if !is_lowercase_hex(&info.sha256, 32) {
            return Err("invalid address".into());
        }
        let mut sha = Sha256::new();
        if info.prefix_bytes as usize > sqz::MAX_PREFIX
            || info.meta_bytes <= 128
            || info.raw_bytes != d.bytes
        {
            return Err("invalid SQZ2 geometry".into());
        }
        let mut file = source.open(&format!("sqz/{}.sqz", info.sha256))?;
        let mut prefix = vec![0; info.prefix_bytes as usize];
        file.read_exact(&mut prefix)?;
        sqz::Index::parse(info, &prefix)?;
        sha.update(&prefix);
        let n = prefix.len() as u64 + io::copy(&mut file, &mut sha)?;
        if n != info.sqz_bytes || hex_encode(&sha.finalize()) != info.sha256 {
            return Err("SQZ integrity failure".into());
        }
    }
    println!(
        "{}",
        serde_json::json!({"verifiedObjects":keys.len(),"registrySha":head.snapshot_sha,"lockReplayed":false})
    );
    Ok(())
}
