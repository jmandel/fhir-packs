//! Bundled pinned trust store (identical to `cli/src/trust.mjs`) plus explicit local override.
//! Never bootstraps trust from a downloaded or cache-local `trust.json`.

use sha2::{Digest, Sha256};
use std::{fs, path::Path};

pub const DEFAULT_BASE_URL: &str = "https://packs.fhir.me";
pub const DEFAULT_CHANNEL: &str = "stable";

pub const DEFAULT_TRUST_STORE_BYTES: &[u8] = include_bytes!("../trust.json");

pub fn load_trust_bytes(explicit_path: Option<&Path>) -> Result<Vec<u8>, String> {
    match explicit_path {
        Some(p) => fs::read(p).map_err(|e| format!("read trust store {}: {e}", p.display())),
        None => Ok(DEFAULT_TRUST_STORE_BYTES.to_vec()),
    }
}

pub fn trust_domain_id(trust_bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(trust_bytes);
    format!("{:x}", h.finalize())[..16].to_string()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn bundled_trust_matches_js_trust_store() {
        let bundled: serde_json::Value =
            serde_json::from_slice(DEFAULT_TRUST_STORE_BYTES).expect("valid bundled trust.json");
        let js_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../cli/src/trust.mjs");
        if let Ok(src) = fs::read_to_string(&js_path) {
            let start = src
                .find("export const DEFAULT_TRUST_STORE = Object.freeze(")
                .expect("DEFAULT_TRUST_STORE marker");
            let rest = &src[start + "export const DEFAULT_TRUST_STORE = Object.freeze(".len()..];
            let end = rest.find(");").expect("end of DEFAULT_TRUST_STORE");
            let js_val: serde_json::Value =
                serde_json::from_str(&rest[..end]).expect("valid JSON in trust.mjs");
            assert_eq!(bundled, js_val, "trust.json drifted from cli/src/trust.mjs");
        }
    }
}
