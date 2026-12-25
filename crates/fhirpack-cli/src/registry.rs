//! Registry head + snapshot loader and cryptographic verifier with rollback watermark enforcement.

use crate::{
    transport::SqzTransport,
    trust::{DEFAULT_CHANNEL, sha256_hex, trust_domain_id},
};
use fhir_wasm_sqlite_runner::native::{
    VerifiedRegistry, verify_registry_head, verify_registry_snapshot,
};
use std::{
    fs,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

pub struct LoadedRegistry {
    pub verified: Arc<VerifiedRegistry>,
    pub trust_bytes: Vec<u8>,
    pub head_bytes: Vec<u8>,
    pub snapshot_bytes: Vec<u8>,
    pub snapshot_sig_bytes: Vec<u8>,
}

fn now_utc_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Load & verify the live signed registry head + snapshot from either local shared folder (`--offline`)
/// or remote origin (caching verified head & snapshot locally).
pub fn load_verified_registry(
    transport: &SqzTransport,
    trust_bytes: Vec<u8>,
    channel: Option<&str>,
    persist_metadata: bool,
) -> Result<LoadedRegistry, String> {
    let channel = channel.unwrap_or(DEFAULT_CHANNEL);
    let store = transport.store();
    let offline = transport.is_offline();

    // 1. Obtain registry head bytes
    let head_bytes = if offline {
        fs::read(store.head_path()).map_err(|e| {
            format!(
                "OFFLINE_REGISTRY_MISSING: {} ({e}); run `fhirpack pull` first",
                store.head_path().display()
            )
        })?
    } else {
        match transport.fetch_metadata("releases/v1/registry.json", true) {
            Ok(b) => b,
            Err(net_err) => {
                // Only fall back to cached head if explicitly offline; online errors fail loudly.
                return Err(format!("failed to fetch registry head: {net_err}"));
            }
        }
    };

    // 2. Verify head signature, expiry, engine pin, channel, composer revision, and rollback watermark.
    let now = now_utc_epoch();
    let domain = trust_domain_id(&trust_bytes);
    let head_sha = sha256_hex(&head_bytes);
    let verified_head = verify_registry_head(&head_bytes, &trust_bytes, channel, 0, now)?;
    let payload = verified_head.payload();
    let min_seq = store.current_min_sequence(&domain, &payload.channel, &payload.trust_epoch);
    if min_seq > 0 {
        // Re-verify with enforced min_sequence + check equal-sequence fork under watermark store.
        let _ = verify_registry_head(&head_bytes, &trust_bytes, channel, min_seq, now)?;
    }
    store.check_and_record_sequence(
        &domain,
        &payload.channel,
        &payload.trust_epoch,
        payload.sequence,
        &head_sha,
        !offline || persist_metadata,
    )?;

    // 3. Fetch or read snapshot + detached signature addressed by verified snapshot_sha.
    let snap_sha = &payload.snapshot_sha;
    let snap_path = store.snapshot_path(snap_sha);
    let sig_path = store.snapshot_sig_path(snap_sha);

    let snapshot_bytes = if snap_path.is_file() {
        fs::read(&snap_path).map_err(|e| format!("read {}: {e}", snap_path.display()))?
    } else if offline {
        return Err(format!(
            "OFFLINE_SNAPSHOT_MISSING: {} not found; run `fhirpack pull` first",
            snap_path.display()
        ));
    } else {
        let b = transport.fetch_metadata(&format!("registry/{snap_sha}.json"), true)?;
        let _ = store.write_atomic(&snap_path, &b);
        b
    };

    let snapshot_sig_bytes = if sig_path.is_file() {
        fs::read(&sig_path).map_err(|e| format!("read {}: {e}", sig_path.display()))?
    } else if offline {
        return Err(format!(
            "OFFLINE_SNAPSHOT_SIG_MISSING: {} not found; run `fhirpack pull` first",
            sig_path.display()
        ));
    } else {
        let b = transport.fetch_metadata(&format!("registry/{snap_sha}.json.sig"), false)?;
        let _ = store.write_atomic(&sig_path, &b);
        b
    };

    // 4. Verify snapshot digest + hybrid signature + composer revision.
    let verified = Arc::new(verify_registry_snapshot(
        &verified_head,
        &snapshot_bytes,
        &snapshot_sig_bytes,
    )?);

    if persist_metadata && !offline {
        let _ = store.write_atomic(&store.head_path(), &head_bytes);
    }

    Ok(LoadedRegistry {
        verified,
        trust_bytes,
        head_bytes,
        snapshot_bytes,
        snapshot_sig_bytes,
    })
}
