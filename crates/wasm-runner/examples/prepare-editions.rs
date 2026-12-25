//! Build a reproducible, descriptor-bound cache from an authenticated registry
//! snapshot and its uncompressed CAS directory. No clinical rows are copied.
use flate2::{Compression, write::DeflateEncoder};
use pack_trust::{FORMAT_TX_EDITION, RegistrySnapshot};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let registry: RegistrySnapshot =
        serde_json::from_slice(&fs::read(args.next().ok_or("missing snapshot")?)?)?;
    let cas = PathBuf::from(args.next().ok_or("missing raw CAS")?);
    let mut out = vec![];
    for (key, d) in registry
        .artifacts
        .iter()
        .filter(|(_, d)| d.format == FORMAT_TX_EDITION)
    {
        let hash = Sha256::digest(serde_json::to_vec(d)?);
        assert_eq!(format!("{hash:x}"), *key);
        let path = cas.join(&d.file_sha);
        let mut digest = Sha256::new();
        assert_eq!(io::copy(&mut fs::File::open(&path)?, &mut digest)?, d.bytes);
        assert_eq!(format!("{:x}", digest.finalize()), d.file_sha);
        let db = rusqlite::Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        assert_eq!(
            db.query_row("PRAGMA page_size", [], |r| r.get::<_, u32>(0))?,
            d.page_bytes
        );
        let e = fhirsmith_next::edition::Edition::open(&path)?;
        assert_eq!([e.system, e.version], d.identity);
        let data = fhirsmith_next::edition::Edition::prepare_open(&path)?;
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(&data)?;
        let payload = encoder.finish()?;
        eprintln!(
            "{} {} -> {}",
            d.identity.join("|"),
            data.len(),
            payload.len()
        );
        out.extend(hash);
        out.extend(u32::try_from(payload.len())?.to_le_bytes());
        out.extend(payload);
    }
    io::stdout().write_all(&out)?;
    Ok(())
}
