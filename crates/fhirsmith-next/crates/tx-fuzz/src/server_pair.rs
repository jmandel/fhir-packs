//! Matched Rust (`fhirsmith-next`) and upstream JS (`FHIRsmith`) server orchestration.
//!
//! Configures both servers against identical underlying terminology editions, FHIR packages,
//! and static registries (IANA media types, BCP-47 languages, UCUM essence, ICF 2001a,
//! UCUM common ValueSet), spawns them, polls their `/metadata` endpoints until healthy,
//! and guarantees clean child process shutdown on [`Drop`].

use crate::types::MatchedEdition;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs as unix_fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

// Precomputed directory SHA-256 digests matching `tools/upstream_fuzz/server_pair.py`.
const SHA256_R4_CORE_DIR: &str = "ea0ec3e0ca1a473a2184c50f393ce19dcaff94800bd63046f7f7651be7333ee9";
const SHA256_R4_THO_DIR: &str = "3c6b15d6fb56b320215388fcc9554c538abba4d17d7d65bfa214c131130e306e";
const SHA256_R5_CORE_DIR: &str = "489c7a7ceaea4afb4418a1be7039b756e6e5cb9fa2f18e1286a0e0303a5b9a12";
const SHA256_R5_THO_DIR: &str = "af7ad3b8040ae9e11449c01eee88260bc64ae8aaa6fa38378dadac929a6ac197";

/// Root of the `fhirsmith-next` worktree containing `crates/tx-fuzz`.
pub fn default_worktree_root() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if let Some(root) = manifest_dir.parent().and_then(Path::parent)
        && root.join("crates/tx-fuzz").is_dir()
    {
        return root.to_path_buf();
    }
    if let Ok(cwd) = std::env::current_dir() {
        for anc in cwd.ancestors() {
            if anc.join("crates/tx-fuzz").is_dir() {
                return anc.to_path_buf();
            }
        }
    }
    home_dir().join("hobby/fhirsmith-next")
}

fn hobby_root() -> PathBuf {
    let wt = default_worktree_root();
    for anc in wt.ancestors().skip(1) {
        let scratch = anc.join(".agent-scratch");
        if scratch.is_dir() && !scratch.is_symlink() {
            return anc.to_path_buf();
        }
    }
    home_dir().join("hobby")
}

fn env_nonempty_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn scratch_root() -> PathBuf {
    if let Some(p) = env_nonempty_path("FHIRSMITH_AGENT_SCRATCH") {
        return p;
    }
    if let Some(p) = env_nonempty_path("FHIRSMITH_SCRATCH")
        && let Some(parent) = p.parent()
    {
        return parent.to_path_buf();
    }
    hobby_root().join(".agent-scratch")
}

/// Root scratch directory for `fhirsmith-next` runs and artifacts.
///
/// Honors `FHIRSMITH_SCRATCH`, falling back to `$HOME/hobby/.agent-scratch/fhirsmith-next`.
pub fn fhirsmith_scratch_root() -> PathBuf {
    env_nonempty_path("FHIRSMITH_SCRATCH").unwrap_or_else(|| scratch_root().join("fhirsmith-next"))
}

/// Default output directory for `tx-fuzz` subcommands (`rust-fuzz-run`, `stress-run`, etc.).
pub fn default_fuzz_out_dir(sub: &str) -> PathBuf {
    fhirsmith_scratch_root().join("runs/tx-fuzz").join(sub)
}

fn home_dir() -> PathBuf {
    env_nonempty_path("HOME").unwrap_or_else(std::env::temp_dir)
}

fn fhir_packages_root() -> PathBuf {
    env_nonempty_path("FHIRSMITH_PKG_DIR").unwrap_or_else(|| home_dir().join(".fhir/packages"))
}

fn ssd_cas_root() -> PathBuf {
    env_nonempty_path("FHIRSMITH_SSD_CAS").unwrap_or_else(|| home_dir().join("hobby/.tx-cas"))
}

fn editions_t1_root() -> PathBuf {
    env_nonempty_path("FHIRSMITH_EDITIONS")
        .unwrap_or_else(|| ssd_cas_root().join("gate-editions"))
}

fn classic_cache_dir() -> Option<PathBuf> {
    env_nonempty_path("FHIRSMITH_CLASSIC_CACHE_DIR")
        .or_else(|| env_nonempty_path("FHIRSMITH_CLASSIC_DIR"))
}

fn classic_cache_file(filename: &str, scratch: &Path) -> PathBuf {
    let mut candidates = Vec::new();
    if let Some(dir) = classic_cache_dir() {
        candidates.push(dir.join(filename));
    }
    candidates.push(scratch.join("engine-pr-draft/tc").join(filename));
    first_existing_file(&candidates)
}

fn chaos_tc_root() -> PathBuf {
    scratch_root().join("chaos-data/tc")
}

fn chaos_src_root() -> PathBuf {
    scratch_root().join("chaos-data/src")
}

fn harness_common_root() -> PathBuf {
    if let Some(h) = env_nonempty_path("HARNESS")
        && let Some(parent) = h.parent()
    {
        return parent.join("common");
    }
    hobby_root().join("fhirsmith-harness/common")
}

fn parse_node_semver(name: &str) -> (u64, u64, u64) {
    let trimmed = name.strip_prefix('v').unwrap_or(name);
    let mut parts = trimmed.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn find_in_path(bin_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(bin_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn find_nvm_node(home: &Path) -> Option<PathBuf> {
    let nvm_root = home.join(".nvm/versions/node");
    let entries = fs::read_dir(&nvm_root).ok()?;
    let mut best: Option<((u64, u64, u64), PathBuf)> = None;
    for entry in entries.flatten() {
        let node_path = entry.path().join("bin/node");
        if node_path.is_file() {
            let ver = parse_node_semver(&entry.file_name().to_string_lossy());
            if best.as_ref().is_none_or(|(best_ver, _)| ver > *best_ver) {
                best = Some((ver, node_path));
            }
        }
    }
    best.map(|(_, path)| path)
}

fn node_bin_path() -> PathBuf {
    if let Some(env_bin) = env_nonempty_path("FHIRSMITH_NODE_BIN") {
        return env_bin;
    }
    if let Some(on_path) = find_in_path("node") {
        return on_path;
    }
    if let Some(nvm) = find_nvm_node(&home_dir()) {
        return nvm;
    }
    PathBuf::from("node")
}

/// Default release binary path for `fhirsmith-next`.
pub fn default_rust_bin() -> PathBuf {
    default_worktree_root().join("../../target/release/fhirsmith-next")
}

/// Default upstream JS `FHIRsmith` checkout path (`origin/main`).
pub fn default_js_root() -> PathBuf {
    env_nonempty_path("FHIRSMITH_JS_REPO")
        .unwrap_or_else(|| fhirsmith_scratch_root().join("js-main"))
}

/// Locate the on-disk `hl7.fhir.r3.core#3.0.2` package directory used by both Rust `/r3`
/// (`r3_resources`) and JS `/r3` (`hl7.fhir.r3.core`).
///
/// Checks workspace/scratch caches first and falls back to `~/.fhir/packages` (never writes there).
pub fn r3_core_package_path() -> Option<PathBuf> {
    let candidates = [
        hobby_root().join("fhirsmith-main-data/terminology-cache/hl7.fhir.r3.core#3.0.2"),
        scratch_root().join("fhirsmith-next/downloads/hl7.fhir.r3.core#3.0.2"),
        fhir_packages_root().join("hl7.fhir.r3.core#3.0.2"),
    ];
    candidates
        .into_iter()
        .find(|p| p.join("package/package.json").is_file())
}

/// Returns `(space, package_dir)` pairs for the given FHIR release (`"r3"`, `"r4"`, or `"r5"`),
/// matching `FHIR_PACKAGES` in `tools/upstream_fuzz/server_pair.py` plus STU3 (`"r3"`).
pub fn fhir_packages(release: &str) -> Vec<(String, PathBuf)> {
    let base = fhir_packages_root();
    match release {
        "r3" => {
            let mut pkgs = Vec::new();
            if let Some(r3_core) = r3_core_package_path() {
                pkgs.push(("core".to_string(), r3_core));
            }
            let tho = base.join("hl7.terminology#7.5.0");
            if tho.is_dir() {
                pkgs.push(("tho".to_string(), tho));
            }
            pkgs
        }
        "r4" => vec![
            ("core".to_string(), base.join("hl7.fhir.r4.core#4.0.1")),
            ("tho".to_string(), base.join("hl7.terminology#7.5.0")),
        ],
        "r5" => vec![
            ("core".to_string(), base.join("hl7.fhir.r5.core#5.0.0")),
            ("tho".to_string(), base.join("hl7.terminology.r5#7.5.0")),
        ],
        _ => Vec::new(),
    }
}

/// Pick an unused loopback TCP port (avoiding port 9095).
pub fn pick_free_port() -> Result<u16, String> {
    for _ in 0..64 {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("Failed binding ephemeral loopback port: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("Failed reading ephemeral port: {e}"))?
            .port();
        drop(listener);
        if port != 9095 {
            return Ok(port);
        }
    }
    Err("Failed to find an unused loopback port other than 9095".to_string())
}

/// Compute lowercase hex SHA-256 of a file.
pub fn file_sha256(path: &Path) -> Result<String, String> {
    let mut file = File::open(path)
        .map_err(|e| format!("Failed opening {} for sha256: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Failed reading {} for sha256: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

/// Return matched Rust/JS edition pairs for `profile` (`"full"`, `"core"`, or `"minimal"`).
///
/// Rust always reads the Round-4 `fhir-reading` `tx-terminology/1` editions in
/// `editions-r4dev-t269/` (which already carry `ix_order` stored upstream order;
/// `upstream_order_editions` enables `fhirsmith_expansion_order: true` in the manifest).
/// Upstream JS `origin/main` reads its classic providers plus `rxnorm-v2` (classic `rxnorm:`
/// was removed in PR #477); when `--js-root` points at a Round-4 `sqlite-v2` checkout,
/// `prepare_js_dir` automatically upgrades `rxnorm-v2` to the Round-4 file as well.
pub fn default_matched_editions(
    profile: &str,
    upstream_order_editions: bool,
) -> Vec<MatchedEdition> {
    matched_editions(profile, upstream_order_editions, false, false)
}

/// Return matched Rust/JS edition pairs for `profile` with optional `--js-sqlite-v2` and
/// `--non-english-editions` modes.
///
/// - When `js_sqlite_v2` is true, classic `id_override` (e.g. `x-ndc`) is omitted so Rust
///   and JS Round-4 `sqlite-v2` read identical native `id`s directly from the `.db` files.
/// - When `non_english_editions` is true, appends up to 3 non-English Round-4 SNOMED
///   editions (`sct-nl-20260930`, `sct-es-20250510`, `sct-uk-20261021`) whose required
///   files exist on disk (`rust_path`, plus classic `.cache` when `!js_sqlite_v2`).
pub fn matched_editions(
    profile: &str,
    _upstream_order_editions: bool,
    js_sqlite_v2: bool,
    non_english_editions: bool,
) -> Vec<MatchedEdition> {
    let scratch = scratch_root();
    let editions_t1 = editions_t1_root();
    let chaos_tc = chaos_tc_root();
    let chaos_src = chaos_src_root();

    let mut items = if profile == "minimal" {
        Vec::new()
    } else {
        vec![
            MatchedEdition {
                name: "cpt-2023".to_string(),
                system: "http://www.ama-assn.org/go/cpt".to_string(),
                version: Some("2023".to_string()),
                // (this server reads the tx-terminology/1 conversion: `tx-import convert cpt`)
                rust_path: editions_t1.join("cpt-2023-t1.db"),
                js_kind: "cpt".to_string(),
                js_path: chaos_src.join("CodeSystem-cpt-2023.db"),
                is_default: false,
                id_override: None,
                name_override: None,
                lookup_name_override: None,
            },
            MatchedEdition {
                name: "loinc-2.83".to_string(),
                system: "http://loinc.org".to_string(),
                version: Some("2.83".to_string()),
                rust_path: editions_t1.join("loinc-2.83.db"),
                js_kind: "loinc".to_string(),
                js_path: scratch
                    .join("engine-pr-fixes/display-count/data/terminology-cache/Loinc_2.83f.db"),
                is_default: true,
                id_override: None,
                name_override: None,
                lookup_name_override: None,
            },
            MatchedEdition {
                name: "rxnorm-03022026".to_string(),
                system: "http://www.nlm.nih.gov/research/umls/rxnorm".to_string(),
                version: Some("03022026".to_string()),
                rust_path: editions_t1.join("rxnorm-03022026.db"),
                js_kind: "rxnorm-v2".to_string(),
                js_path: scratch.join("roaring-wasm-eval/v4/editions/rxnorm-03022026.db"),
                is_default: true,
                id_override: None,
                name_override: None,
                lookup_name_override: None,
            },
            MatchedEdition {
                name: "sct-intl-20260701".to_string(),
                system: "http://snomed.info/sct".to_string(),
                version: Some(
                    "http://snomed.info/sct/900000000000207008/version/20260701".to_string(),
                ),
                rust_path: editions_t1.join("sct-intl-20260701.db"),
                js_kind: "snomed".to_string(),
                js_path: scratch.join("engine-pr-draft/tc/sct_intl_20260701-21.cache"),
                is_default: true,
                id_override: None,
                name_override: None,
                lookup_name_override: None,
            },
            MatchedEdition {
                name: "sct-test-20250909".to_string(),
                system: "http://snomed.info/sct".to_string(),
                version: Some(
                    "http://snomed.info/sct/900000000000207008/version/20250909".to_string(),
                ),
                rust_path: editions_t1.join("sct-test-20250909.db"),
                js_kind: "snomed".to_string(),
                js_path: scratch.join(
                    "engine-pr-fixes/display-count/data/terminology-cache/sct_test_20250909-21.cache",
                ),
                is_default: false,
                id_override: None,
                name_override: None,
                lookup_name_override: None,
            },
            MatchedEdition {
                name: "ndc-20261117".to_string(),
                system: "http://hl7.org/fhir/sid/ndc".to_string(),
                version: Some("20261117".to_string()),
                rust_path: editions_t1.join("ndc-20261117-t1.db"),
                js_kind: "ndc".to_string(),
                js_path: scratch
                    .join("engine-pr-fixes/display-count/data/terminology-cache/ndc-20261117.db"),
                is_default: false,
                id_override: if js_sqlite_v2 {
                    None
                } else {
                    Some("x-ndc".to_string())
                },
                name_override: None,
                lookup_name_override: None,
            },
            MatchedEdition {
                name: "icd11-mms-2026-01".to_string(),
                system: "http://id.who.int/icd/release/11/mms".to_string(),
                version: Some("2026-01".to_string()),
                rust_path: editions_t1.join("icd11-mms-2026-01-t1.db"),
                js_kind: "icd11".to_string(),
                js_path: scratch.join(
                    "engine-pr-fixes/display-count/data/terminology-cache/icd11-2026-01-c.db",
                ),
                is_default: false,
                id_override: None,
                name_override: None,
                lookup_name_override: None,
            },
            MatchedEdition {
                name: "icd11-icf-2026-01".to_string(),
                system: "http://id.who.int/icd/release/11/icf".to_string(),
                version: Some("2026-01".to_string()),
                rust_path: editions_t1.join("icd11-icf-2026-01-t1.db"),
                js_kind: "icd11".to_string(),
                js_path: scratch.join(
                    "engine-pr-fixes/display-count/data/terminology-cache/icd11-2026-01-c.db",
                ),
                is_default: false,
                id_override: None,
                name_override: None,
                lookup_name_override: None,
            },
            MatchedEdition {
                name: "icd11-foundation-2026-01".to_string(),
                system: "http://id.who.int/icd/entity".to_string(),
                version: Some("2026-01".to_string()),
                rust_path: editions_t1.join("icd11-foundation-2026-01-t1.db"),
                js_kind: "icd11".to_string(),
                js_path: scratch.join(
                    "engine-pr-fixes/display-count/data/terminology-cache/icd11-2026-01-c.db",
                ),
                is_default: false,
                id_override: None,
                name_override: None,
                lookup_name_override: None,
            },
            MatchedEdition {
                name: "omop-20240716".to_string(),
                system: "https://fhir-terminology.ohdsi.org".to_string(),
                version: Some("20240716".to_string()),
                rust_path: editions_t1.join("omop-20240716.db"),
                js_kind: "omop".to_string(),
                js_path: chaos_tc.join("omop_v20250227.db"),
                is_default: false,
                id_override: None,
                name_override: None,
                lookup_name_override: None,
            },
            MatchedEdition {
                name: "unii-2024-06-22".to_string(),
                system: "http://fdasis.nlm.nih.gov".to_string(),
                version: Some("2024-06-22".to_string()),
                rust_path: editions_t1.join("unii-2024-06-22.db"),
                js_kind: "unii".to_string(),
                js_path: chaos_tc.join("unii_20240622.db"),
                is_default: false,
                id_override: None,
                name_override: None,
                lookup_name_override: None,
            },
        ]
    };

    if profile == "full" || profile == "multiedition" || profile == "aligned16" {
        items.extend([
            MatchedEdition {
                name: "loinc-2.82".to_string(),
                system: "http://loinc.org".to_string(),
                version: Some("2.82".to_string()),
                rust_path: editions_t1.join("loinc-2.82.db"),
                js_kind: "loinc".to_string(),
                js_path: chaos_tc.join("Loinc_2.82.db"),
                is_default: false,
                id_override: None,
                name_override: None,
                lookup_name_override: None,
            },
            MatchedEdition {
                name: "sct-us-20250901".to_string(),
                system: "http://snomed.info/sct".to_string(),
                version: Some("http://snomed.info/sct/731000124108/version/20250901".to_string()),
                rust_path: editions_t1.join("sct-us-20250901.db"),
                js_kind: "snomed".to_string(),
                js_path: classic_cache_file("sct_us_20250901-21.cache", &scratch),
                is_default: false,
                id_override: None,
                name_override: None,
                lookup_name_override: None,
            },
        ]);
    }

    if profile == "aligned16" {
        append_aligned16_extra_editions(&mut items, &editions_t1, &scratch);
    } else if profile == "multiedition" {
        append_all_multiedition_dbs(&mut items, &editions_t1);
    } else if non_english_editions {
        append_non_english_editions(&mut items, &editions_t1, &scratch, &chaos_tc, js_sqlite_v2);
    }

    items
}

fn append_aligned16_extra_editions(
    items: &mut Vec<MatchedEdition>,
    editions_t1: &Path,
    scratch: &Path,
) {
    // Update sct-intl-20260701 js_path to prefer classic cache dir v21 cache if present
    if let Some(intl) = items.iter_mut().find(|e| e.name == "sct-intl-20260701") {
        intl.js_path = classic_cache_file("sct_intl_20260701-21.cache", scratch);
    }
    let extra = [
        MatchedEdition {
            name: "sct-intl-20250201".to_string(),
            system: "http://snomed.info/sct".to_string(),
            version: Some("http://snomed.info/sct/900000000000207008/version/20250201".to_string()),
            rust_path: editions_t1.join("sct-intl-20250201.db"),
            js_kind: "snomed".to_string(),
            js_path: classic_cache_file("sct_intl_20250201-21.cache", scratch),
            is_default: false,
            id_override: None,
            name_override: None,
            lookup_name_override: None,
        },
        MatchedEdition {
            name: "sct-nl-20260930".to_string(),
            system: "http://snomed.info/sct".to_string(),
            version: Some("http://snomed.info/sct/11000146104/version/20260930".to_string()),
            rust_path: editions_t1.join("sct-nl-20260930.db"),
            js_kind: "snomed".to_string(),
            js_path: classic_cache_file("sct_nl_20260930-21.cache", scratch),
            is_default: false,
            id_override: None,
            name_override: None,
            lookup_name_override: None,
        },
        MatchedEdition {
            name: "sct-uk-20261021".to_string(),
            system: "http://snomed.info/sct".to_string(),
            version: Some("http://snomed.info/sct/83821000000107/version/20261021".to_string()),
            rust_path: editions_t1.join("sct-uk-20261021.db"),
            js_kind: "snomed".to_string(),
            js_path: scratch.join("fhirsmith-next/downloads/uk-20261021/sct_uk_20261021-21.cache"),
            is_default: false,
            id_override: None,
            name_override: None,
            lookup_name_override: None,
        },
    ];
    for ed in extra {
        if ed.rust_path.is_file() && ed.js_path.is_file() {
            items.push(ed);
        }
    }
}

fn append_all_multiedition_dbs(items: &mut Vec<MatchedEdition>, editions_t1: &Path) {
    let extra: &[(&str, &str, &str, &str, &str)] = &[
        (
            "loinc-2.81",
            "http://loinc.org",
            "2.81",
            "loinc-2.81.db",
            "loinc",
        ),
        (
            "sct-intl-20240201",
            "http://snomed.info/sct",
            "http://snomed.info/sct/900000000000207008/version/20240201",
            "sct-intl-20240201.db",
            "snomed",
        ),
        (
            "sct-intl-20240801",
            "http://snomed.info/sct",
            "http://snomed.info/sct/900000000000207008/version/20240801",
            "sct-intl-20240801.db",
            "snomed",
        ),
        (
            "sct-intl-20250201",
            "http://snomed.info/sct",
            "http://snomed.info/sct/900000000000207008/version/20250201",
            "sct-intl-20250201.db",
            "snomed",
        ),
        (
            "sct-us-20230301",
            "http://snomed.info/sct",
            "http://snomed.info/sct/731000124108/version/20230301",
            "sct-us-20230301.db",
            "snomed",
        ),
        (
            "sct-us-20240301",
            "http://snomed.info/sct",
            "http://snomed.info/sct/731000124108/version/20240301",
            "sct-us-20240301.db",
            "snomed",
        ),
        (
            "sct-us-20250301",
            "http://snomed.info/sct",
            "http://snomed.info/sct/731000124108/version/20250301",
            "sct-us-20250301.db",
            "snomed",
        ),
        (
            "sct-us-20260901",
            "http://snomed.info/sct",
            "http://snomed.info/sct/731000124108/version/20260901",
            "sct-us-20260901.db",
            "snomed",
        ),
        (
            "sct-au-20230731",
            "http://snomed.info/sct",
            "http://snomed.info/sct/32506021000036107/version/20230731",
            "sct-au-20230731.db",
            "snomed",
        ),
        (
            "sct-be-20231115",
            "http://snomed.info/sct",
            "http://snomed.info/sct/11000172109/version/20231115",
            "sct-be-20231115.db",
            "snomed",
        ),
        (
            "sct-ch-20230607",
            "http://snomed.info/sct",
            "http://snomed.info/sct/2011000195101/version/20230607",
            "sct-ch-20230607.db",
            "snomed",
        ),
        (
            "sct-ch-20260607",
            "http://snomed.info/sct",
            "http://snomed.info/sct/2011000195101/version/20260607",
            "sct-ch-20260607.db",
            "snomed",
        ),
        (
            "sct-dk-20250930",
            "http://snomed.info/sct",
            "http://snomed.info/sct/554471000005108/version/20250930",
            "sct-dk-20250930.db",
            "snomed",
        ),
        (
            "sct-es-20250510",
            "http://snomed.info/sct",
            "http://snomed.info/sct/449081005/version/20250510",
            "sct-es-20250510.db",
            "snomed",
        ),
        (
            "sct-nl-20240930",
            "http://snomed.info/sct",
            "http://snomed.info/sct/11000146104/version/20240930",
            "sct-nl-20240930.db",
            "snomed",
        ),
        (
            "sct-nl-20260930",
            "http://snomed.info/sct",
            "http://snomed.info/sct/11000146104/version/20260930",
            "sct-nl-20260930.db",
            "snomed",
        ),
        (
            "sct-se-20231130",
            "http://snomed.info/sct",
            "http://snomed.info/sct/45991000052106/version/20231130",
            "sct-se-20231130.db",
            "snomed",
        ),
        (
            "sct-uk-20230412",
            "http://snomed.info/sct",
            "http://snomed.info/sct/83821000000107/version/20230412",
            "sct-uk-20230412.db",
            "snomed",
        ),
        (
            "sct-uk-20261021",
            "http://snomed.info/sct",
            "http://snomed.info/sct/83821000000107/version/20261021",
            "sct-uk-20261021.db",
            "snomed",
        ),
        (
            "sct-loinc-20261021",
            "http://snomed.info/sct",
            "http://snomed.info/sct/11010000107/version/20261021",
            "sct-loinc-20261021.db",
            "snomed",
        ),
        (
            "sct-ips-20241216",
            "http://snomed.info/sct",
            "http://snomed.info/sct/827022005/version/20241216",
            "sct-ips-20241216.db",
            "snomed",
        ),
    ];

    for &(name, system, version, fname, js_kind) in extra {
        let p = editions_t1.join(fname);
        if p.is_file() && fs::metadata(&p).map(|m| m.len() > 0).unwrap_or(false) {
            items.push(MatchedEdition {
                name: name.to_string(),
                system: system.to_string(),
                version: Some(version.to_string()),
                rust_path: p.clone(),
                js_kind: js_kind.to_string(),
                js_path: p,
                is_default: false,
                id_override: None,
                name_override: None,
                lookup_name_override: None,
            });
        }
    }
}

fn first_existing_file(candidates: &[PathBuf]) -> PathBuf {
    for p in candidates {
        if p.is_file() {
            return p.clone();
        }
    }
    candidates.last().cloned().unwrap_or_default()
}

fn append_non_english_editions(
    items: &mut Vec<MatchedEdition>,
    editions_t1: &Path,
    scratch: &Path,
    chaos_tc: &Path,
    js_sqlite_v2: bool,
) {
    let candidates = [
        MatchedEdition {
            name: "sct-nl-20260930".to_string(),
            system: "http://snomed.info/sct".to_string(),
            version: Some("http://snomed.info/sct/11000146104/version/20260930".to_string()),
            rust_path: editions_t1.join("sct-nl-20260930.db"),
            js_kind: "snomed".to_string(),
            js_path: first_existing_file(&[
                scratch.join("engine-pr-draft/tc/sct_nl_20260930-21.cache"),
                chaos_tc.join("snomed-nl-20260930.cache"),
            ]),
            is_default: false,
            id_override: None,
            name_override: None,
            lookup_name_override: None,
        },
        MatchedEdition {
            name: "sct-es-20250510".to_string(),
            system: "http://snomed.info/sct".to_string(),
            version: Some("http://snomed.info/sct/449081005/version/20250510".to_string()),
            rust_path: editions_t1.join("sct-es-20250510.db"),
            js_kind: "snomed".to_string(),
            js_path: first_existing_file(&[
                scratch.join("engine-pr-draft/tc/sct_es_20250510.cache"),
                scratch.join("tx-bucket-cache/sct_es_20250510.cache"),
            ]),
            is_default: false,
            id_override: None,
            name_override: None,
            lookup_name_override: None,
        },
        MatchedEdition {
            name: "sct-uk-20261021".to_string(),
            system: "http://snomed.info/sct".to_string(),
            version: Some("http://snomed.info/sct/83821000000107/version/20261021".to_string()),
            rust_path: editions_t1.join("sct-uk-20261021.db"),
            js_kind: "snomed".to_string(),
            js_path: scratch.join("fhirsmith-next/downloads/uk-20261021/sct_uk_20261021-21.cache"),
            is_default: false,
            id_override: None,
            name_override: None,
            lookup_name_override: None,
        },
    ];

    for ed in candidates {
        if ed.rust_path.is_file() && (js_sqlite_v2 || ed.js_path.is_file()) {
            items.push(ed);
        }
    }
}

/// Configuration for starting a matched Rust + JS server pair.
#[derive(Clone, Debug, serde::Serialize)]
pub struct ServerPairConfig {
    pub work_dir: PathBuf,
    pub rust_bin: PathBuf,
    pub js_root: PathBuf,
    pub releases: Vec<String>,
    pub include_r3: bool,
    pub profile: String,
    pub upstream_order_editions: bool,
    pub js_sqlite_v2: bool,
    pub non_english_editions: bool,
    /// Optional deterministic starting TCP port (`rust = port_base`, `js-0 = port_base + 1`, ...).
    pub port_base: Option<u16>,
    /// When true (auto-enabled for `profile == "multiedition"`), load `loinc-supplement-uz.json`
    /// into both Rust and JS when present on disk.
    pub include_loinc_supp_uz: bool,
    pub editions: Vec<MatchedEdition>,
}

impl ServerPairConfig {
    /// Construct a default configuration using the standard workspace paths and matched editions.
    pub fn new(work_dir: PathBuf, profile: &str, upstream_order_editions: bool) -> Self {
        Self::with_options(work_dir, profile, upstream_order_editions, false, false)
    }

    /// Construct a configuration with explicit `--js-sqlite-v2` and `--non-english-editions` flags.
    pub fn with_options(
        work_dir: PathBuf,
        profile: &str,
        upstream_order_editions: bool,
        js_sqlite_v2: bool,
        non_english_editions: bool,
    ) -> Self {
        let editions = matched_editions(
            profile,
            upstream_order_editions,
            js_sqlite_v2,
            non_english_editions,
        );
        Self {
            work_dir,
            rust_bin: default_rust_bin(),
            js_root: default_js_root(),
            releases: vec!["r4".to_string(), "r5".to_string()],
            include_r3: false,
            profile: profile.to_string(),
            upstream_order_editions,
            js_sqlite_v2,
            non_english_editions,
            port_base: None,
            include_loinc_supp_uz: profile == "multiedition",
            editions,
        }
    }

    /// Whether FHIR STU3 (`/r3`) should be configured on Rust and launched on JS.
    pub fn wants_r3(&self) -> bool {
        self.include_r3 || self.releases.iter().any(|r| r.eq_ignore_ascii_case("r3"))
    }

    /// Deduplicated list of releases to launch (appending `"r3"` when `include_r3` is set).
    pub fn effective_releases(&self) -> Vec<String> {
        let mut out = Vec::new();
        for rel in &self.releases {
            let norm = rel.trim().to_ascii_lowercase();
            if !norm.is_empty() && !out.contains(&norm) {
                out.push(norm);
            }
        }
        if self.include_r3 && !out.iter().any(|r| r == "r3") {
            out.push("r3".to_string());
        }
        out
    }
}

/// Live Rust + JS server processes. Dropping this handle terminates and reaps all child processes.
pub struct RunningServers {
    pub rust_base_url: String,
    pub js_urls: BTreeMap<String, String>,
    children: Vec<(String, Child)>,
}

impl RunningServers {
    /// Configure, spawn, and health-check the Rust server and one JS server per release.
    pub fn start(cfg: &ServerPairConfig) -> Result<Self, String> {
        Self::start_inner(cfg, true, true)
    }

    /// Configure, spawn, and health-check ONLY the Rust server (skipping JS server startup).
    pub fn start_rust_only(cfg: &ServerPairConfig) -> Result<Self, String> {
        Self::start_inner(cfg, true, false)
    }

    /// Configure, spawn, and health-check ONLY the JS servers (skipping Rust server startup).
    pub fn start_js_only(cfg: &ServerPairConfig) -> Result<Self, String> {
        Self::start_inner(cfg, false, true)
    }

    /// OS process ID of the running Rust server (`0` if shut down).
    pub fn rust_pid(&self) -> u32 {
        self.children
            .iter()
            .find(|(name, _)| name == "rust")
            .map(|(_, child)| child.id())
            .unwrap_or(0)
    }

    /// OS process ID of the first running JS server, if any.
    pub fn js_pid(&self) -> Option<u32> {
        self.children
            .iter()
            .find(|(name, _)| name.starts_with("js-"))
            .map(|(_, child)| child.id())
    }

    /// OS process IDs of all running JS servers keyed by FHIR release (e.g. `"r4"`, `"r5"`).
    pub fn js_pids(&self) -> BTreeMap<String, u32> {
        self.children
            .iter()
            .filter_map(|(name, child)| {
                name.strip_prefix("js-")
                    .map(|rel| (rel.to_string(), child.id()))
            })
            .collect()
    }

    fn start_inner(
        cfg: &ServerPairConfig,
        start_rust: bool,
        start_js: bool,
    ) -> Result<Self, String> {
        fs::create_dir_all(&cfg.work_dir)
            .map_err(|e| format!("Failed creating work_dir {}: {e}", cfg.work_dir.display()))?;

        let want_r3 = cfg.wants_r3();
        let effective_releases = cfg.effective_releases();

        let mut next_port = cfg.port_base;
        let mut alloc_port = || -> Result<u16, String> {
            if let Some(p) = next_port {
                next_port = Some(p.saturating_add(1));
                Ok(p)
            } else {
                pick_free_port()
            }
        };

        let mut running = Self {
            rust_base_url: String::new(),
            js_urls: BTreeMap::new(),
            children: Vec::new(),
        };

        let mut rust_check: Option<(u16, PathBuf, usize)> = None;
        if start_rust {
            let rust_port = alloc_port()?;
            running.rust_base_url = format!("http://127.0.0.1:{rust_port}");

            let manifest_path = build_rust_manifest(
                &cfg.work_dir,
                rust_port,
                &cfg.editions,
                cfg.upstream_order_editions,
                cfg.js_sqlite_v2,
                &cfg.js_root,
                want_r3,
                cfg.include_loinc_supp_uz,
            )?;

            // Spawn Rust server
            let rust_log_path = cfg.work_dir.join("rust-server.log");
            let rust_stdout = File::create(&rust_log_path)
                .map_err(|e| format!("Failed creating {}: {e}", rust_log_path.display()))?;
            let rust_stderr = rust_stdout
                .try_clone()
                .map_err(|e| format!("Failed cloning rust log handle: {e}"))?;

            let rust_child = Command::new(&cfg.rust_bin)
                .args(["--manifest", &manifest_path.to_string_lossy()])
                .current_dir(default_worktree_root())
                .stdout(Stdio::from(rust_stdout))
                .stderr(Stdio::from(rust_stderr))
                .spawn()
                .map_err(|e| {
                    format!(
                        "Failed spawning Rust server {}: {e}",
                        cfg.rust_bin.display()
                    )
                })?;
            let rust_idx = running.children.len();
            running.children.push(("rust".to_string(), rust_child));
            rust_check = Some((rust_port, rust_log_path, rust_idx));
        }

        // Spawn JS servers (one per release) concurrently with Rust startup
        let mut js_checks: Vec<(String, u16, PathBuf, usize)> = Vec::new();
        if start_js {
            for release in &effective_releases {
                let js_port = alloc_port()?;
                let js_dir = cfg.work_dir.join(format!("js-{release}"));
                let env_vars = prepare_js_dir(
                    &js_dir,
                    release,
                    js_port,
                    &cfg.editions,
                    &cfg.js_root,
                    cfg.js_sqlite_v2,
                    cfg.include_loinc_supp_uz,
                )?;
                let js_log_path = js_dir.join("server.log");
                let js_stdout = File::create(&js_log_path)
                    .map_err(|e| format!("Failed creating {}: {e}", js_log_path.display()))?;
                let js_stderr = js_stdout
                    .try_clone()
                    .map_err(|e| format!("Failed cloning js log handle: {e}"))?;

                let node_bin = node_bin_path();
                let mut cmd = Command::new("nice");
                cmd.arg(&node_bin)
                    .arg("--max-old-space-size=8192")
                    .arg("server.js")
                    .current_dir(&cfg.js_root)
                    .envs(&env_vars)
                    .stdout(Stdio::from(js_stdout))
                    .stderr(Stdio::from(js_stderr));

                let js_child = cmd.spawn().map_err(|e| {
                    format!(
                        "Failed spawning JS {release} server (node={}, cwd={}): {e}",
                        node_bin.display(),
                        cfg.js_root.display()
                    )
                })?;

                let child_idx = running.children.len();
                running.children.push((format!("js-{release}"), js_child));
                running.js_urls.insert(
                    release.clone(),
                    format!("http://127.0.0.1:{js_port}/{release}"),
                );
                js_checks.push((release.clone(), js_port, js_log_path, child_idx));
            }
        }

        // Wait for Rust /r4/metadata, /r5/metadata, and /r3/metadata (when R3 enabled)
        if let Some((rust_port, rust_log_path, rust_idx)) = rust_check {
            wait_ready(
                rust_port,
                "/r4/metadata",
                &mut running.children[rust_idx].1,
                &rust_log_path,
                Duration::from_secs(180),
            )?;
            wait_ready(
                rust_port,
                "/r5/metadata",
                &mut running.children[rust_idx].1,
                &rust_log_path,
                Duration::from_secs(60),
            )?;
            if want_r3 {
                wait_ready(
                    rust_port,
                    "/r3/metadata",
                    &mut running.children[rust_idx].1,
                    &rust_log_path,
                    Duration::from_secs(60),
                )?;
            }
        }

        // Wait for each JS /{release}/metadata
        for (release, js_port, js_log_path, child_idx) in js_checks {
            let path = format!("/{release}/metadata");
            wait_ready(
                js_port,
                &path,
                &mut running.children[child_idx].1,
                &js_log_path,
                Duration::from_secs(300),
            )?;
        }

        Ok(running)
    }

    /// Cleanly terminate and reap all managed server child processes.
    pub fn shutdown(&mut self) {
        if self.children.is_empty() {
            return;
        }
        // First ask processes politely with SIGTERM
        for (_, child) in &self.children {
            let pid = child.id().to_string();
            let _ = Command::new("kill")
                .args(["-TERM", &pid])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let mut all_done = true;
            for (_, child) in &mut self.children {
                match child.try_wait() {
                    Ok(Some(_)) => {}
                    _ => all_done = false,
                }
            }
            if all_done {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // Force kill any survivors and reap all children
        for (_, child) in &mut self.children {
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
        self.children.clear();
    }
}

impl Drop for RunningServers {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn canonical_string(path: &Path) -> String {
    fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn copy_for_js(ed: &MatchedEdition) -> bool {
    matches!(
        ed.js_kind.as_str(),
        "cpt" | "ndc" | "icd11" | "omop" | "unii"
    )
}

fn compute_edition_sha256s(editions: &[MatchedEdition]) -> Result<Vec<String>, String> {
    std::thread::scope(|s| {
        let handles: Vec<_> = editions
            .iter()
            .map(|ed| {
                let p = ed.rust_path.clone();
                s.spawn(move || file_sha256(&p))
            })
            .collect();
        let mut out = Vec::with_capacity(handles.len());
        for h in handles {
            let res = h
                .join()
                .map_err(|_| "SHA-256 worker thread panicked".to_string())??;
            out.push(res);
        }
        Ok(out)
    })
}

fn default_code_system_versions(editions: &[MatchedEdition]) -> Value {
    // ISO 3166 is provided by the package resources even in the minimal profile.
    let mut defaults = json!({"urn:iso:std:iso:3166": "2018"});
    for ed in editions {
        if ed.is_default
            && matches!(
                ed.system.as_str(),
                "http://loinc.org" | "http://snomed.info/sct"
            )
            && let Some(version) = &ed.version
        {
            defaults[&ed.system] = json!(version);
        }
    }
    defaults
}

fn rust_manifest_edition_entries(
    editions: &[MatchedEdition],
    shas: &[String],
    js_sqlite_v2: bool,
) -> Vec<Value> {
    let mut ed_entries = Vec::with_capacity(editions.len());
    for (ed, sha) in editions.iter().zip(shas) {
        let mut obj = Map::new();
        obj.insert("path".to_string(), json!(canonical_string(&ed.rust_path)));
        obj.insert("sha256".to_string(), json!(sha));
        if !js_sqlite_v2 && let Some(ref id) = ed.id_override {
            obj.insert("id".to_string(), json!(id));
        }
        if let Some(ref name) = ed.name_override {
            obj.insert("name".to_string(), json!(name));
        }
        if let Some(ref lookup_name) = ed.lookup_name_override {
            obj.insert("lookup_name".to_string(), json!(lookup_name));
        }
        ed_entries.push(Value::Object(obj));
    }
    ed_entries
}

fn loinc_supp_uz_path() -> Option<PathBuf> {
    let p = scratch_root().join("suppdisk/loinc-supplement-uz.json");
    if p.is_file() { Some(p) } else { None }
}

#[allow(clippy::too_many_arguments)]
fn build_rust_manifest(
    dest: &Path,
    port: u16,
    editions: &[MatchedEdition],
    upstream_order_editions: bool,
    js_sqlite_v2: bool,
    js_root: &Path,
    include_r3: bool,
    include_loinc_supp_uz: bool,
) -> Result<PathBuf, String> {
    let shas = compute_edition_sha256s(editions)?;
    let ed_entries = rust_manifest_edition_entries(editions, &shas, js_sqlite_v2);

    let pkgs_root = fhir_packages_root();
    let chaos_tc = chaos_tc_root();
    let chaos_src = chaos_src_root();

    let icf_path = chaos_tc.join("fhir.tx.support#1.0.4/package/CodeSystem-icf-2001a.json");
    let icf_sha = file_sha256(&icf_path)?;

    let r4_ucum_vs = pkgs_root.join("hl7.fhir.r4.core#4.0.1/package/ValueSet-ucum-common.json");
    let r4_ucum_sha = file_sha256(&r4_ucum_vs)?;

    let r5_ucum_vs = pkgs_root.join("hl7.fhir.r5.core#5.0.0/package/ValueSet-ucum-common.json");
    let r5_ucum_sha = file_sha256(&r5_ucum_vs)?;

    let uz_entry: Option<Value> =
        if include_loinc_supp_uz && let Some(uz_path) = loinc_supp_uz_path() {
            let uz_sha = file_sha256(&uz_path)?;
            Some(json!({
                "path": canonical_string(&uz_path),
                "sha256": uz_sha,
            }))
        } else {
            None
        };

    let lang_path = {
        let p = js_root.join("tx/data/lang.dat");
        if p.is_file() {
            p
        } else {
            default_js_root().join("tx/data/lang.dat")
        }
    };
    let lang_sha = file_sha256(&lang_path)?;

    let media_path = chaos_src.join("media-types.xml");
    let media_sha = file_sha256(&media_path)?;

    let ucum_path = {
        let p = js_root.join("tx/data/ucum-essence.xml");
        if p.is_file() {
            p
        } else {
            default_js_root().join("tx/data/ucum-essence.xml")
        }
    };
    let ucum_sha = file_sha256(&ucum_path)?;

    let mut r4_vec = vec![
        json!({
            "path": canonical_string(&pkgs_root.join("hl7.fhir.r4.core#4.0.1")),
            "sha256": SHA256_R4_CORE_DIR,
        }),
        json!({
            "source": {
                "path": canonical_string(&pkgs_root.join("hl7.terminology#7.5.0")),
                "sha256": SHA256_R4_THO_DIR,
            },
            "space": "tho",
        }),
        json!({
            "path": canonical_string(&icf_path),
            "sha256": icf_sha,
        }),
        json!({
            "path": canonical_string(&r4_ucum_vs),
            "sha256": r4_ucum_sha,
        }),
    ];
    if let Some(ref uz) = uz_entry {
        r4_vec.push(uz.clone());
    }
    let r4_resources = Value::Array(r4_vec);

    let mut r5_vec = vec![
        json!({
            "path": canonical_string(&pkgs_root.join("hl7.fhir.r5.core#5.0.0")),
            "sha256": SHA256_R5_CORE_DIR,
        }),
        json!({
            "source": {
                "path": canonical_string(&pkgs_root.join("hl7.terminology.r5#7.5.0")),
                "sha256": SHA256_R5_THO_DIR,
            },
            "space": "tho",
        }),
        json!({
            "path": canonical_string(&icf_path),
            "sha256": icf_sha,
        }),
        json!({
            "path": canonical_string(&r5_ucum_vs),
            "sha256": r5_ucum_sha,
        }),
    ];
    if let Some(ref uz) = uz_entry {
        r5_vec.push(uz.clone());
    }
    let r5_resources = Value::Array(r5_vec);

    let r3_resources: Option<Value> = if include_r3 {
        let r3_core = r3_core_package_path().ok_or_else(|| {
            "R3 enabled, but hl7.fhir.r3.core#3.0.2 package directory was not found on disk"
                .to_string()
        })?;
        let r3_ucum_vs = r3_core.join("package/ValueSet-ucum-common.json");
        let r3_ucum_sha = file_sha256(&r3_ucum_vs)?;
        let mut r3_vec = vec![
            json!(canonical_string(&r3_core)),
            json!({
                "source": {
                    "path": canonical_string(&pkgs_root.join("hl7.terminology#7.5.0")),
                    "sha256": SHA256_R4_THO_DIR,
                },
                "space": "tho",
            }),
            json!({
                "path": canonical_string(&icf_path),
                "sha256": icf_sha,
            }),
            json!({
                "path": canonical_string(&r3_ucum_vs),
                "sha256": r3_ucum_sha,
            }),
        ];
        if let Some(ref uz) = uz_entry {
            r3_vec.push(uz.clone());
        }
        Some(Value::Array(r3_vec))
    } else {
        None
    };

    let session_db = dest.join("rust-sessions.sqlite");
    let supplements_dir = dest.join("rust-supplements");

    let mut manifest = Map::new();
    manifest.insert("listen".to_string(), json!(format!("127.0.0.1:{port}")));
    manifest.insert(
        "administrator_email".to_string(),
        json!("admin@example.org"),
    );
    manifest.insert(
        "fhirsmith_expansion_order".to_string(),
        json!(upstream_order_editions),
    );
    manifest.insert(
        "session_db".to_string(),
        json!(canonical_string(&session_db)),
    );
    manifest.insert("editions".to_string(), Value::Array(ed_entries));
    manifest.insert("resources".to_string(), r4_resources);
    if let Some(r3_res) = r3_resources {
        manifest.insert("r3_resources".to_string(), r3_res);
    }
    manifest.insert("r5_resources".to_string(), r5_resources);
    manifest.insert(
        "language_registry".to_string(),
        json!({
            "path": canonical_string(&lang_path),
            "sha256": lang_sha,
        }),
    );
    manifest.insert(
        "media_type_registry".to_string(),
        json!({
            "path": canonical_string(&media_path),
            "sha256": media_sha,
        }),
    );
    manifest.insert(
        "ucum_essence".to_string(),
        json!({
            "path": canonical_string(&ucum_path),
            "sha256": ucum_sha,
        }),
    );
    manifest.insert(
        "supplement_index_dir".to_string(),
        json!(canonical_string(&supplements_dir)),
    );
    manifest.insert(
        "default_code_system_versions".to_string(),
        default_code_system_versions(editions),
    );
    manifest.insert("closure".to_string(), json!({ "enabled": true }));

    let manifest_path = dest.join("rust-manifest.json");
    let serialized = serde_json::to_string_pretty(&Value::Object(manifest))
        .map_err(|e| format!("Failed serializing rust manifest: {e}"))?;
    fs::write(&manifest_path, format!("{serialized}\n"))
        .map_err(|e| format!("Failed writing {}: {e}", manifest_path.display()))?;
    Ok(manifest_path)
}

fn symlink_into_cache(src: &Path, target: &Path) -> Result<(), String> {
    if target.exists() || target.symlink_metadata().is_ok() {
        return Ok(());
    }
    let resolved = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
    unix_fs::symlink(&resolved, target).map_err(|e| {
        format!(
            "Failed symlinking {} -> {}: {e}",
            resolved.display(),
            target.display()
        )
    })
}

fn copy_into_cache(src: &Path, target: &Path) -> Result<(), String> {
    if target.exists() {
        return Ok(());
    }
    let resolved = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
    let status = Command::new("cp")
        .arg("--reflink=auto")
        .arg("-a")
        .arg(&resolved)
        .arg(target)
        .status()
        .map_err(|e| {
            format!(
                "Failed invoking cp for {} -> {}: {e}",
                resolved.display(),
                target.display()
            )
        })?;
    if !status.success() {
        return Err(format!(
            "cp --reflink=auto -a {} {} exited with {status}",
            resolved.display(),
            target.display()
        ));
    }
    Ok(())
}

fn uses_rust_edition(ed: &MatchedEdition, reads_round4: bool, sqlite_v2: bool) -> bool {
    sqlite_v2 || (ed.js_kind == "rxnorm-v2" && reads_round4)
}

/// Capture source identities separately from the binary hash. A custom binary
/// need not have been built from the current checkout.
pub fn write_provenance(
    cfg: &ServerPairConfig,
    third: Option<&Path>,
    args: &[String],
) -> Result<(), String> {
    fn checkout(path: &Path) -> Value {
        let git = |args: &[&str]| {
            Command::new("git")
                .arg("-C")
                .arg(path)
                .args(args)
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        };
        json!({"path":canonical_string(path), "head":git(&["rev-parse","HEAD"]),
            "tracked_changes":git(&["status","--porcelain","--untracked-files=no"]).map(|s|!s.is_empty())})
    }
    let manifest: Value = serde_json::from_slice(
        &fs::read(cfg.work_dir.join("rust-manifest.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let reads_round4 = cfg.js_root.join("tx/sqlite-v2/meta.js").is_file();
    let mut hashes = BTreeMap::new();
    for (idx, ed) in cfg.editions.iter().enumerate() {
        hashes.insert(
            canonical_string(&ed.rust_path),
            manifest["editions"][idx]["sha256"].clone(),
        );
        if !uses_rust_edition(ed, reads_round4, cfg.js_sqlite_v2) {
            let path = canonical_string(&ed.js_path);
            if let std::collections::btree_map::Entry::Vacant(entry) = hashes.entry(path) {
                entry.insert(json!(file_sha256(&ed.js_path)?));
            }
        }
    }
    let root = default_worktree_root();
    let info = json!({
        "args":args,"configuration":cfg, "expansion_order_env":std::env::var("FHIRSMITH_EXPANSION_ORDER").ok(),
        "rust_checkout":checkout(&root), "rust_binary_sha256":file_sha256(&root.join(&cfg.rust_bin))?,
        "js":checkout(&cfg.js_root),"js_v2":third.map(checkout),"edition_sha256":hashes,
    });
    fs::write(
        cfg.work_dir.join("provenance.json"),
        serde_json::to_vec_pretty(&info).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}

fn stage_js_editions(
    cache: &Path,
    editions: &[MatchedEdition],
    js_reads_round4: bool,
    js_sqlite_v2: bool,
) -> Result<Vec<String>, String> {
    let mut sources = Vec::new();
    let mut seen_js_files: HashSet<PathBuf> = HashSet::new();
    for (i, ed) in editions.iter().enumerate() {
        let (chosen_js_path, chosen_kind, must_copy) = if js_sqlite_v2 {
            // Round-4 sqlite-v2 opens every edition read-only directly against ed.rust_path (zero copies).
            (&ed.rust_path, "sqlite-v2", false)
        } else if uses_rust_edition(ed, js_reads_round4, js_sqlite_v2) {
            (&ed.rust_path, ed.js_kind.as_str(), false)
        } else {
            (&ed.js_path, ed.js_kind.as_str(), copy_for_js(ed))
        };
        let src = fs::canonicalize(chosen_js_path).unwrap_or_else(|_| chosen_js_path.clone());
        if !seen_js_files.insert(src.clone()) {
            continue;
        }
        let fname = src
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("edition-{i}.db"));
        let name = format!("{i:02}-{fname}");
        let target = cache.join(&name);
        if must_copy {
            copy_into_cache(&src, &target)?;
        } else {
            symlink_into_cache(&src, &target)?;
        }
        let marker = if ed.is_default { "!" } else { "" };
        sources.push(format!("{chosen_kind}{marker}:{name}"));
    }
    Ok(sources)
}

fn prepare_js_dir(
    dest: &Path,
    release: &str,
    port: u16,
    editions: &[MatchedEdition],
    js_root: &Path,
    js_sqlite_v2: bool,
    include_loinc_supp_uz: bool,
) -> Result<BTreeMap<String, String>, String> {
    let cache = dest.join("terminology-cache");
    fs::create_dir_all(&cache).map_err(|e| format!("Failed creating {}: {e}", cache.display()))?;

    let chaos_src = chaos_src_root();
    let chaos_tc = chaos_tc_root();
    let pkgs_root = fhir_packages_root();
    let js_reads_round4 = js_root.join("tx/sqlite-v2/meta.js").is_file();

    symlink_into_cache(
        &chaos_src.join("media-types.xml"),
        &cache.join("media-types.xml"),
    )?;

    let (core_pkg_name, core_pkg_src, tho_pkg, fhir_version) = match release {
        "r3" => {
            let r3_core = r3_core_package_path().ok_or_else(|| {
                "R3 JS server requires hl7.fhir.r3.core#3.0.2 on disk (not found)".to_string()
            })?;
            (
                "hl7.fhir.r3.core#3.0.2",
                r3_core,
                "hl7.terminology#7.5.0",
                "3.0",
            )
        }
        "r4" => (
            "hl7.fhir.r4.core#4.0.1",
            pkgs_root.join("hl7.fhir.r4.core#4.0.1"),
            "hl7.terminology#7.5.0",
            "4.0",
        ),
        "r5" => (
            "hl7.fhir.r5.core#5.0.0",
            pkgs_root.join("hl7.fhir.r5.core#5.0.0"),
            "hl7.terminology.r5#7.5.0",
            "5.0",
        ),
        other => return Err(format!("Unsupported FHIR release for JS server: {other}")),
    };

    copy_into_cache(&core_pkg_src, &cache.join(core_pkg_name))?;
    copy_into_cache(&pkgs_root.join(tho_pkg), &cache.join(tho_pkg))?;

    let internal = [
        "lang",
        "country",
        "currency",
        "areacode",
        "mimetypes",
        "usstates",
        "urls",
        "hgvs",
    ];
    let mut sources: Vec<String> = internal.iter().map(|n| format!("internal:{n}")).collect();
    sources.push("ucum:tx/data/ucum-essence.xml".to_string());
    sources.extend(stage_js_editions(
        &cache,
        editions,
        js_reads_round4,
        js_sqlite_v2,
    )?);

    sources.push(format!("npm:{tho_pkg}=tho"));
    sources.push(format!(
        "file:{}",
        canonical_string(&chaos_tc.join("fhir.tx.support#1.0.4/package/CodeSystem-icf-2001a.json"))
    ));
    let ucum_vs = core_pkg_src.join("package/ValueSet-ucum-common.json");
    sources.push(format!("file:{}", canonical_string(&ucum_vs)));
    if include_loinc_supp_uz && let Some(uz_path) = loinc_supp_uz_path() {
        sources.push(format!("file:{}", canonical_string(&uz_path)));
    }

    let library_path = dest.join("library.yml");
    let mut library_yaml = String::from("base:\n  url: http://127.0.0.1:9\nsources:\n");
    for s in &sources {
        library_yaml.push_str("  - ");
        library_yaml.push_str(s);
        library_yaml.push('\n');
    }
    fs::write(&library_path, library_yaml)
        .map_err(|e| format!("Failed writing {}: {e}", library_path.display()))?;

    let config = json!({
        "server": { "port": port, "administratorEmail": "admin@example.org" },
        "stats": { "enabled": false },
        "npmAudit": { "enabled": false },
        "modules": {
            "vcl": {
                "enabled": true,
            },
            "tx": {
                "enabled": true,
                "conceptMapValueSetMatching": true,
                "librarySource": canonical_string(&library_path),
                "snomed": { "load": "mmap" },
                "closure": { "enabled": true },
                "endpoints": [
                    {
                        "path": format!("/{release}"),
                        "fhirVersion": fhir_version,
                        "context": null,
                    }
                ],
            },
        },
    });
    let config_path = dest.join("config.json");
    let config_str = serde_json::to_string_pretty(&config)
        .map_err(|e| format!("Failed serializing JS config.json: {e}"))?;
    fs::write(&config_path, format!("{config_str}\n"))
        .map_err(|e| format!("Failed writing {}: {e}", config_path.display()))?;

    let harness_common = harness_common_root();
    const OFFLINE_CORE_CJS: &str = "\
'use strict';
const fs = require('fs');
const path = require('path');
const candidates = [
  path.join(process.cwd(), 'library/fhir/package-manager.js'),
  path.join(process.cwd(), 'library/package-manager.js'),
];
const pmPath = candidates.find((p) => fs.existsSync(p));
if (pmPath) {
  const { PackageManager } = require(pmPath);
  const original = PackageManager.prototype.resolveVersion;
  PackageManager.prototype.resolveVersion = async function (id, version) {
    if (!version && id === 'hl7.fhir.r3.core') return '3.0.2';
    if (!version && id === 'hl7.fhir.r4.core') return '4.0.1';
    if (!version && id === 'hl7.fhir.r5.core') return '5.0.0';
    return original.call(this, id, version);
  };
}
";
    let offline_core = dest.join("offline-core.cjs");
    fs::write(&offline_core, OFFLINE_CORE_CJS)
        .map_err(|e| format!("Failed writing {}: {e}", offline_core.display()))?;

    let node_options = format!(
        "--require {} --require {} --require {}",
        harness_common.join("loopback-only.cjs").display(),
        offline_core.display(),
        harness_common.join("loopback-bind.cjs").display()
    );

    let mut env = BTreeMap::new();
    env.insert("FHIRSMITH_DATA_DIR".to_string(), canonical_string(dest));
    env.insert("NODE_ENV".to_string(), "production".to_string());
    env.insert("NODE_OPTIONS".to_string(), node_options);
    Ok(env)
}

fn probe_http_200(port: u16, path: &str) -> bool {
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_secs(3)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/fhir+json\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 64];
    let Ok(n) = stream.read(&mut buf) else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..n]);
    head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200")
}

fn tail_log(log_path: &Path, max_bytes: usize) -> String {
    let Ok(bytes) = fs::read(log_path) else {
        return String::new();
    };
    let start = bytes.len().saturating_sub(max_bytes);
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

fn wait_ready(
    port: u16,
    path: &str,
    child: &mut Child,
    log_path: &Path,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            let tail = tail_log(log_path, 2000);
            return Err(format!(
                "Server exited early ({status}); log {}:\n{tail}",
                log_path.display()
            ));
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "Server did not become ready at http://127.0.0.1:{port}{path} within {}s; see {}",
                timeout.as_secs(),
                log_path.display()
            ));
        }
        if probe_http_200(port, path) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, b"dummy").unwrap();
    }

    #[test]
    fn test_js_sqlite_v2_config_and_rust_manifest_id_omission() {
        let classic = matched_editions("full", true, false, false);
        let ndc_classic = classic.iter().find(|e| e.name == "ndc-20261117").unwrap();
        assert_eq!(ndc_classic.id_override.as_deref(), Some("x-ndc"));

        let v2 = matched_editions("full", true, true, false);
        let ndc_v2 = v2.iter().find(|e| e.name == "ndc-20261117").unwrap();
        assert_eq!(ndc_v2.id_override, None);

        // Even if a MatchedEdition carries id_override, rust_manifest_edition_entries omits it in js_sqlite_v2 mode.
        let tmp = TempDir::new().unwrap();
        let db1 = tmp.path().join("ndc-20261117-t1.db");
        let db2 = tmp.path().join("loinc-2.83.db");
        let db3 = tmp.path().join("icd11-mms.db");
        let db4 = tmp.path().join("icd11-icf.db");
        let classic_shared_icd = tmp.path().join("icd11-classic.db");
        let classic_cpt = tmp.path().join("cpt-classic.db");
        for p in [&db1, &db2, &db3, &db4, &classic_shared_icd, &classic_cpt] {
            touch(p);
        }

        let eds = vec![
            MatchedEdition {
                name: "ndc-20261117".into(),
                system: "http://hl7.org/fhir/sid/ndc".into(),
                version: Some("20261117".into()),
                rust_path: db1.clone(),
                js_kind: "ndc".into(),
                js_path: classic_cpt.clone(),
                is_default: false,
                id_override: Some("x-ndc".into()),
                name_override: None,
                lookup_name_override: None,
            },
            MatchedEdition {
                name: "loinc-2.83".into(),
                system: "http://loinc.org".into(),
                version: Some("2.83".into()),
                rust_path: db2.clone(),
                js_kind: "loinc".into(),
                js_path: classic_cpt.clone(),
                is_default: true,
                id_override: None,
                name_override: None,
                lookup_name_override: None,
            },
            MatchedEdition {
                name: "icd11-mms".into(),
                system: "http://id.who.int/icd/release/11/mms".into(),
                version: Some("2026-01".into()),
                rust_path: db3.clone(),
                js_kind: "icd11".into(),
                js_path: classic_shared_icd.clone(),
                is_default: false,
                id_override: None,
                name_override: None,
                lookup_name_override: None,
            },
            MatchedEdition {
                name: "icd11-icf".into(),
                system: "http://id.who.int/icd/release/11/icf".into(),
                version: Some("2026-01".into()),
                rust_path: db4.clone(),
                js_kind: "icd11".into(),
                js_path: classic_shared_icd,
                is_default: false,
                id_override: None,
                name_override: None,
                lookup_name_override: None,
            },
        ];

        let shas = vec!["a".into(), "b".into(), "c".into(), "d".into()];
        let classic_manifest = rust_manifest_edition_entries(&eds, &shas, false);
        assert_eq!(classic_manifest[0]["id"], "x-ndc");

        let v2_manifest = rust_manifest_edition_entries(&eds, &shas, true);
        assert!(v2_manifest[0].get("id").is_none());

        // Verify JS staging under --js-sqlite-v2 uses sqlite-v2: / sqlite-v2!: with zero-copy symlinks
        let cache_v2 = tmp.path().join("cache-v2");
        fs::create_dir_all(&cache_v2).unwrap();
        let sources = stage_js_editions(&cache_v2, &eds, false, true).unwrap();
        assert_eq!(
            sources,
            vec![
                "sqlite-v2:00-ndc-20261117-t1.db",
                "sqlite-v2!:01-loinc-2.83.db",
                "sqlite-v2:02-icd11-mms.db",
                "sqlite-v2:03-icd11-icf.db",
            ]
        );
        for fname in [
            "00-ndc-20261117-t1.db",
            "01-loinc-2.83.db",
            "02-icd11-mms.db",
            "03-icd11-icf.db",
        ] {
            let meta = fs::symlink_metadata(cache_v2.join(fname)).unwrap();
            assert!(
                meta.file_type().is_symlink(),
                "expected {fname} to be symlinked (zero copies)"
            );
        }
    }

    #[test]
    fn test_non_english_editions_appends_when_files_exist() {
        let tmp = TempDir::new().unwrap();
        let ed_dir = tmp.path().join("editions-r4dev-t269");
        let scratch = tmp.path().join("scratch");
        let chaos_tc = tmp.path().join("chaos-tc");

        // Create all 3 Round-4 .db files, but only NL + ES classic .cache files
        touch(&ed_dir.join("sct-nl-20260930.db"));
        touch(&ed_dir.join("sct-es-20250510.db"));
        touch(&ed_dir.join("sct-uk-20261021.db"));
        touch(&chaos_tc.join("snomed-nl-20260930.cache"));
        touch(&scratch.join("tx-bucket-cache/sct_es_20250510.cache"));

        // sqlite-v2 mode: all 3 appended (only requires .db)
        let mut v2_items = Vec::new();
        append_non_english_editions(&mut v2_items, &ed_dir, &scratch, &chaos_tc, true);
        let v2_names: Vec<&str> = v2_items.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            v2_names,
            vec!["sct-nl-20260930", "sct-es-20250510", "sct-uk-20261021"]
        );

        // classic mode: only NL + ES appended (UK classic .cache missing)
        let mut classic_items = Vec::new();
        append_non_english_editions(&mut classic_items, &ed_dir, &scratch, &chaos_tc, false);
        let classic_names: Vec<&str> = classic_items.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(classic_names, vec!["sct-nl-20260930", "sct-es-20250510"]);
    }

    #[test]
    fn manifest_only_pins_available_defaults() {
        let minimal = matched_editions("minimal", false, false, false);
        assert_eq!(
            default_code_system_versions(&minimal),
            json!({"urn:iso:std:iso:3166":"2018"})
        );
        let full = matched_editions("full", false, false, false);
        assert_eq!(
            default_code_system_versions(&full),
            json!({
                "urn:iso:std:iso:3166":"2018",
                "http://loinc.org":"2.83",
                "http://snomed.info/sct":"http://snomed.info/sct/900000000000207008/version/20260701"
            })
        );
    }

    #[test]
    fn test_server_pair_r3_config_helpers_and_manifest() {
        let tmp = TempDir::new().unwrap();
        let mut cfg = ServerPairConfig::new(tmp.path().to_path_buf(), "minimal", false);
        assert!(!cfg.wants_r3());
        assert_eq!(cfg.effective_releases(), vec!["r4", "r5"]);

        cfg.include_r3 = true;
        assert!(cfg.wants_r3());
        assert_eq!(cfg.effective_releases(), vec!["r4", "r5", "r3"]);

        // Explicit r3 in releases also enables wants_r3 without duplicates
        cfg.include_r3 = false;
        cfg.releases = vec!["r3".to_string(), "r4".to_string()];
        assert!(cfg.wants_r3());
        assert_eq!(cfg.effective_releases(), vec!["r3", "r4"]);

        // If on-disk FHIR packages and R3 core exist, verify Rust manifest & JS R3 config
        if r3_core_package_path().is_some()
            && fhir_packages_root().join("hl7.fhir.r4.core#4.0.1").is_dir()
        {
            fs::create_dir_all(tmp.path().join("no-r3")).unwrap();
            let p_no_r3 = build_rust_manifest(
                &tmp.path().join("no-r3"),
                19320,
                &[],
                false,
                false,
                &default_js_root(),
                false,
                false,
            )
            .unwrap();
            let doc_no_r3: Value =
                serde_json::from_str(&fs::read_to_string(&p_no_r3).unwrap()).unwrap();
            assert!(doc_no_r3.get("r3_resources").is_none());

            fs::create_dir_all(tmp.path().join("with-r3")).unwrap();
            let p_with_r3 = build_rust_manifest(
                &tmp.path().join("with-r3"),
                19321,
                &[],
                false,
                false,
                &default_js_root(),
                true,
                false,
            )
            .unwrap();
            let doc_with_r3: Value =
                serde_json::from_str(&fs::read_to_string(&p_with_r3).unwrap()).unwrap();
            let r3_arr = doc_with_r3["r3_resources"].as_array().unwrap();
            assert_eq!(r3_arr.len(), 4);
            assert!(
                r3_arr[0]
                    .as_str()
                    .unwrap()
                    .contains("hl7.fhir.r3.core#3.0.2")
            );
            assert_eq!(r3_arr[1]["space"], "tho");

            let js_r3_dir = tmp.path().join("js-r3");
            let env = prepare_js_dir(
                &js_r3_dir,
                "r3",
                19322,
                &[],
                &default_js_root(),
                false,
                false,
            )
            .unwrap();
            assert!(env.contains_key("FHIRSMITH_DATA_DIR"));
            let js_cfg: Value =
                serde_json::from_str(&fs::read_to_string(js_r3_dir.join("config.json")).unwrap())
                    .unwrap();
            assert_eq!(js_cfg["modules"]["tx"]["endpoints"][0]["path"], "/r3");
            assert_eq!(
                js_cfg["modules"]["tx"]["endpoints"][0]["fhirVersion"],
                "3.0"
            );
            let offline = fs::read_to_string(js_r3_dir.join("offline-core.cjs")).unwrap();
            assert!(offline.contains("hl7.fhir.r3.core"));
        }
    }

    #[test]
    fn test_portable_path_and_nvm_resolution_helpers() {
        assert_eq!(parse_node_semver("v24.16.0"), (24, 16, 0));
        assert_eq!(parse_node_semver("v18.15.0"), (18, 15, 0));
        assert!(parse_node_semver("v24.16.0") > parse_node_semver("v18.15.0"));

        let tmp = TempDir::new().unwrap();
        let fake_home = tmp.path().join("home");
        touch(&fake_home.join(".nvm/versions/node/v18.15.0/bin/node"));
        touch(&fake_home.join(".nvm/versions/node/v24.16.0/bin/node"));
        touch(&fake_home.join(".nvm/versions/node/v22.9.1/bin/node"));
        assert_eq!(
            find_nvm_node(&fake_home),
            Some(fake_home.join(".nvm/versions/node/v24.16.0/bin/node"))
        );

        let fake_scratch = tmp.path().join("scratch");
        touch(&fake_scratch.join("engine-pr-draft/tc/sct_us_20250901-21.cache"));
        assert_eq!(
            classic_cache_file("sct_us_20250901-21.cache", &fake_scratch),
            fake_scratch.join("engine-pr-draft/tc/sct_us_20250901-21.cache")
        );

        assert!(default_fuzz_out_dir("stress-run").ends_with("runs/tx-fuzz/stress-run"));
    }
}
