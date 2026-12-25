use crate::{Catalog, EditionOverrides, FileStamp, IdSpace, Indexed, SourceFile};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::{
    error::Error,
    fs::{self, File},
    io::BufReader,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

pub type ReleaseCatalogs = [Arc<Catalog>; 4];
/// `on`, `off`, or a list such as `listed_ordinals=off,filter_sets=off`.
pub const ANSWER_REUSE_ENV: &str = "FHIRSMITH_ANSWER_REUSE";

/// `off` or `request`; overrides the manifest's `trace`.
pub const TRACE_ENV: &str = "FHIRSMITH_TRACE";

/// `on` or `off`; overrides the manifest's `fhirsmith_expansion_order`.
pub const EXPANSION_ORDER_ENV: &str = "FHIRSMITH_EXPANSION_ORDER";

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Manifest {
    pub listen: SocketAddr,
    pub public_base_url: Option<String>,
    /// Server administrator email reported in `TX_SPECIAL_CODE_SYSTEM_SENT` (`05a916c9`).
    pub administrator_email: Option<String>,
    /// Additional code system URLs that clients may not send inline (`05a916c9`).
    pub special_code_systems: Vec<String>,
    pub session_db: PathBuf,
    pub session_idle_seconds: i64,
    pub session_max_bytes: usize,
    /// Maximum active sessions kept per endpoint scope (`0`: unlimited).
    pub session_max_count: usize,
    /// Maximum total deduplicated resource bytes across all active sessions per scope (`0`: unlimited).
    pub session_max_total_bytes: usize,
    pub workers: usize,
    pub queue: usize,
    pub timeout_seconds: u64,
    /// Per-ECL-evaluation time limit in seconds (default 10; `0` disables the separate ECL limit).
    /// Over this bound an ECL expression fails with HTTP 422 `too-costly` (`ECL_TOO_COSTLY_TIME`).
    pub ecl_time_limit_seconds: u64,
    pub max_request_bytes: usize,
    /// The longest a request body may go without a byte, and the time it has before
    /// `body_min_bytes_per_second` counts. Bodies are read before a request is admitted;
    /// `timeout_seconds` starts once the body is in.
    pub body_timeout_seconds: u64,
    /// After `body_timeout_seconds`, the least average rate a body must keep (0: none).
    pub body_min_bytes_per_second: u64,
    /// How long a connection may go without sending a complete request head, from when it
    /// opens or its previous response has been written; then it is closed.
    pub connection_idle_seconds: u64,
    /// Maximum concurrent accepted TCP connections (`0`: unlimited).
    pub max_connections: usize,
    /// How many bytes the bodies of requests being read or run may hold together.
    pub max_body_memory_bytes: usize,
    pub max_batch_entries: usize,
    /// Upper bound on the expansion size limit of `$expand`, however it is asked for (the
    /// `X-Too-Costly-Threshold` header, the `__Too-Costly-Threshold` parameter or the default
    /// of 10,000); `0`: none beyond the engine's own 100,000.
    pub max_too_costly_threshold: usize,
    /// Maximum concurrent/queued costly requests per client (IPv4 address or IPv6 /64; `0`: disabled).
    pub max_costly_per_client: usize,
    /// Distinct HGVS codes one request may send to the reference validator (`0`: unlimited).
    pub hgvs_max_remote_calls_per_request: usize,
    /// Calls the server may have open to the HGVS reference validator at once (`0`: unlimited).
    pub hgvs_max_in_flight: usize,
    /// Whether per-client limits take the client from the last `X-Forwarded-For` entry (the
    /// address a reverse proxy in front appended) instead of the connection's peer.
    pub trust_proxy_headers: bool,
    pub supplement_index_dir: Option<PathBuf>,
    /// Where package code systems are kept as built files (`crate::package_store`),
    /// relative to the manifest; none: they stay in memory. `FHIRSMITH_PACKAGE_STORE_DIR`
    /// overrides (`off`: none).
    package_store_dir: Option<PathBuf>,
    /// The least number of concepts for a code system resource to be kept there
    /// (`FHIRSMITH_PACKAGE_STORE_MIN` overrides).
    package_store_min_concepts: Option<usize>,
    upload_cache_bytes: usize,
    /// Per-layer switches for stored answers, e.g. `{"filter_sets": false}`.
    /// Layers not named stay on. See `crate::reuse`.
    answer_reuse: HashMap<String, bool>,
    global_supplements: Vec<String>,
    default_code_system_versions: HashMap<String, String>,
    /// CodeSystems excluded from package/file resource loading, matching FHIRsmith's
    /// library `ignored:` entries (`<url>` or `<url>#<version>`).
    ignored: Vec<String>,
    editions: Vec<EditionInput>,
    r3_resources: Vec<ResourceInput>,
    resources: Vec<ResourceInput>,
    r5_resources: Vec<ResourceInput>,
    r6_resources: Vec<ResourceInput>,
    language_registry: Option<Input>,
    media_type_registry: Option<Input>,
    ucum_essence: Option<Input>,
    ucum_common_enumeration: Option<Input>,
    hgvs_validation_url: Option<String>,
    /// What this server does because FHIRsmith does it: a preset, `match-js` or `spec`
    /// (`crate::parity`). None: every reproduced FHIRsmith bug, expansion order
    /// off, as before the key existed.
    parity: Option<String>,
    /// List expansions in FHIRsmith's order (e.g. broad SNOMED CT selections: the concept
    /// itself, then ascending concept order) at the cost of a sort per request. Off by
    /// default: expansion order carries no meaning in FHIR. Overrides the `parity` preset;
    /// `FHIRSMITH_EXPANSION_ORDER` overrides both.
    fhirsmith_expansion_order: Option<bool>,
    /// `$expand` of a value set naming a code its code system does not have: false (as
    /// FHIRsmith's `errorsForInvalidCodes` and tx.fhir.org), the code is left out with an
    /// `expansion-issue` warning; true, 422. See `View::unknown_code`.
    errors_for_invalid_codes: bool,
    /// Request traces (docs/trace.md): `off` (the default; `_trace` is an ordinary unknown
    /// parameter) or `request` (a request with `_trace=true` or `_trace=cold` gets its trace
    /// with the response; `cold` also bypasses every answer-reuse layer for that request).
    /// `FHIRSMITH_TRACE` overrides.
    pub trace: String,
    /// `$closure` (`crate::closure`): off unless `enabled`; its `database` is
    /// resolved at load (relative to the manifest; none: `closure.db` beside `session_db`).
    pub closure: crate::closure::Settings,
    /// Remote / virtual ecosystem provider resolution (`crate::ecosystem`): disabled (`None`)
    /// by default so offline/deterministic runs never hit the network. `ECOSYSTEM_REGISTRY_URL`
    /// env var can enable/override the registry URL at startup.
    pub ecosystem: Option<crate::ecosystem::Config>,
    /// Open Concept Lab (OCL) remote terminology provider (`crate::ocl`): disabled (`None`)
    /// by default so offline/replay/official gate runs produce zero network traffic.
    pub ocl: Option<crate::ocl::Config>,
}

impl Default for Manifest {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 19730)),
            public_base_url: None,
            administrator_email: None,
            special_code_systems: Vec::new(),
            session_db: "sessions.sqlite".into(),
            session_idle_seconds: 1800,
            session_max_bytes: 64 * 1024 * 1024,
            session_max_count: 0,
            session_max_total_bytes: 0,
            // (one more thread than CPUs: costly work may take one fewer, so it keeps every
            // CPU busy while a quick request still has a thread)
            workers: std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 16)) + 1,
            queue: 4096,
            timeout_seconds: 30,
            ecl_time_limit_seconds: 10,
            max_request_bytes: 32 * 1024 * 1024,
            body_timeout_seconds: 10,
            body_min_bytes_per_second: 64 * 1024,
            connection_idle_seconds: 60,
            max_connections: 0,
            max_body_memory_bytes: 256 * 1024 * 1024,
            max_batch_entries: 1000,
            max_too_costly_threshold: 100_000,
            max_costly_per_client: 0,
            trust_proxy_headers: false,
            hgvs_max_remote_calls_per_request: 0,
            hgvs_max_in_flight: 0,
            supplement_index_dir: None,
            package_store_dir: None,
            package_store_min_concepts: None,
            upload_cache_bytes: 256 * 1024 * 1024,
            answer_reuse: HashMap::new(),
            global_supplements: vec![],
            default_code_system_versions: HashMap::new(),
            ignored: vec![],
            editions: Vec::new(),
            r3_resources: Vec::new(),
            resources: Vec::new(),
            r5_resources: Vec::new(),
            r6_resources: Vec::new(),
            language_registry: None,
            media_type_registry: None,
            ucum_essence: None,
            ucum_common_enumeration: None,
            hgvs_validation_url: Some(crate::HGVS_DEFAULT_ENDPOINT.to_owned()),
            parity: None,
            fhirsmith_expansion_order: None,
            errors_for_invalid_codes: false,
            trace: "off".into(),
            closure: Default::default(),
            ecosystem: None,
            ocl: None,
        }
    }
}

#[derive(Deserialize, Clone, PartialEq, Eq, Hash)]
#[serde(untagged)]
enum Input {
    Path(PathBuf),
    Imported {
        receipt: PathBuf,
        source_sha256: String,
    },
    Verified {
        path: PathBuf,
        sha256: String,
        words_sha256: Option<String>,
        ordinals_sha256: Option<String>,
    },
}

/// An edition, optionally with `id`, `name` and `lookup_name` beside its `path` and
/// digests, so that a deployment can list, read and name an edition as another server
/// does without rebuilding the file ([`EditionOverrides`]). `id` is the id its
/// CodeSystem is listed and read under, for an edition file that names none
/// (the `id` of the file's `code_system.resource`) or names another: FHIRsmith serves a
/// provider-backed code system as `x-<the provider's id>` (tx/workers/search.js, read.js),
/// e.g. `x-ndc`. `name` is the `CodeSystem.name` of that resource (over the `name` of
/// `code_system.resource`) and `lookup_name` the `name` `$lookup` reports (over the name
/// the file's `compatibility.lookupNameIsTitle` and meta `titles` select).
#[derive(Deserialize, Clone, PartialEq, Eq, Hash)]
#[serde(untagged)]
enum EditionInput {
    Assigned {
        #[serde(flatten)]
        overrides: Overrides,
        #[serde(flatten)]
        source: Input,
    },
    Original(Input),
}

#[derive(Deserialize, Clone, PartialEq, Eq, Hash)]
struct Overrides {
    id: Option<String>,
    name: Option<String>,
    lookup_name: Option<String>,
    #[serde(default)]
    named_only: bool,
}

impl EditionInput {
    fn resolve(&self, base: &Path) -> Result<(PathBuf, EditionOverrides), Box<dyn Error>> {
        Ok(match self {
            Self::Assigned { source, overrides } => {
                for (key, value) in [
                    ("name", &overrides.name),
                    ("lookup_name", &overrides.lookup_name),
                ] {
                    if value.as_deref().is_some_and(|v| v.trim().is_empty()) {
                        return Err(format!("edition {key} must not be empty").into());
                    }
                }
                (
                    source.resolve(base)?,
                    EditionOverrides {
                        id: overrides.id.clone(),
                        name: overrides.name.clone(),
                        lookup_name: overrides.lookup_name.clone(),
                        named_only: overrides.named_only,
                    },
                )
            }
            Self::Original(source) => (source.resolve(base)?, EditionOverrides::default()),
        })
    }
}

#[derive(Deserialize, Clone, PartialEq, Eq, Hash)]
#[serde(untagged)]
enum ResourceInput {
    /// `id` replaces the id of an individual resource. `space` names the id space of
    /// the source, as the prefix of a FHIRsmith library source does
    /// (`npm:hl7.terminology=tho`): its resources are served as `<space>-<id>`.
    Assigned {
        source: Input,
        id: Option<String>,
        space: Option<String>,
    },
    /// A snapshot of NLM VSAC made by `tools/vsac_snapshot.py`: the directory (or the
    /// `latest` link beside the snapshots) holding `snapshot.json` and `package/`. Its
    /// value sets are served as FHIRsmith serves those of its VSAC provider
    /// (tx/vs/vs-vsac.js): in the id space of its place in the list, read by id and
    /// found by a search with a criterion, never listed by a search without one.
    VsacSnapshot {
        vsac_snapshot: PathBuf,
        space: Option<String>,
    },
    Original(Input),
}

/// The format `tools/vsac_snapshot.py` writes in `snapshot.json`.
const VSAC_SNAPSHOT_FORMAT: &str = "fhirsmith-next-vsac-snapshot/1";

struct VerifiedPackage {
    digest: String,
    files: Vec<PathBuf>,
    stamps: Vec<FileStamp>,
}

/// The package directory of a VSAC snapshot, once its files match the digest and count
/// its `snapshot.json` records (as the snapshot tool checked them before publishing).
fn vsac_snapshot_package(
    base: &Path,
    snapshot: &Path,
) -> Result<(PathBuf, VerifiedPackage), Box<dyn Error>> {
    let given = base.join(snapshot);
    let directory =
        fs::canonicalize(&given).map_err(|e| format!("VSAC snapshot {}: {e}", given.display()))?;
    #[derive(Deserialize)]
    struct Receipt {
        format: String,
        name: String,
        versions: usize,
        canonicals: usize,
        package_sha256: String,
        watermark: Option<String>,
    }
    let path = directory.join("snapshot.json");
    let receipt: Receipt = serde_json::from_reader(BufReader::new(
        File::open(&path).map_err(|e| format!("VSAC snapshot {}: {e}", path.display()))?,
    ))
    .map_err(|e| format!("VSAC snapshot {}: {e}", path.display()))?;
    if receipt.format != VSAC_SNAPSHOT_FORMAT {
        return Err(format!(
            "VSAC snapshot {}: format {} is not {VSAC_SNAPSHOT_FORMAT}",
            path.display(),
            receipt.format
        )
        .into());
    }
    let package = directory.join("package");
    let files = package_files(&package)?;
    if files.len() != receipt.versions {
        return Err(format!(
            "VSAC snapshot {}: {} value set files, snapshot.json records {}",
            directory.display(),
            files.len(),
            receipt.versions
        )
        .into());
    }
    let stamps = verify_package_files(&package, &files, &receipt.package_sha256)?;
    eprintln!(
        "VSAC snapshot {}: {} value sets, {} versions, VSAC changes up to {}",
        receipt.name,
        receipt.canonicals,
        receipt.versions,
        receipt.watermark.as_deref().unwrap_or("(not recorded)")
    );
    Ok((
        package,
        VerifiedPackage {
            digest: receipt.package_sha256.to_ascii_lowercase(),
            files,
            stamps,
        },
    ))
}

impl ResourceInput {
    /// Loads the input's resources and returns the npm name of the package they came
    /// from when the input is a package directory. Individual files have no package,
    /// as with FHIRsmith's `file:` sources.
    fn load(
        &self,
        base: &Path,
        supplement_indexes: Option<&Path>,
        convert: &Convert<'_>,
        resources: &mut Vec<Indexed>,
    ) -> Result<Option<String>, Box<dyn Error>> {
        match self {
            Self::Original(input) => {
                let path = input.resolve(base)?;
                load_resources(&path, supplement_indexes, convert, resources)?;
                Ok(package_name(&path))
            }
            Self::Assigned {
                source, id: None, ..
            } => Self::Original(source.clone()).load(base, supplement_indexes, convert, resources),
            Self::VsacSnapshot { vsac_snapshot, .. } => {
                let (package, verified) = vsac_snapshot_package(base, vsac_snapshot)?;
                match crate::package_store::current() {
                    // (the snapshot's files were just checked against its digest)
                    Some(settings) => load_package_with_value_set_store(
                        &package,
                        Some(verified),
                        &settings.dir,
                        supplement_indexes,
                        convert,
                        resources,
                    )?,
                    None => load_resources(&package, supplement_indexes, convert, resources)?,
                }
                Ok(package_name(&package))
            }
            Self::Assigned {
                source,
                id: Some(id),
                ..
            } => {
                if id.is_empty()
                    || id.len() > 64
                    || !id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'.')
                {
                    return Err(format!("Invalid local FHIR resource id: {id}").into());
                }
                let path = source.resolve(base)?;
                let mut resource: Value =
                    serde_json::from_reader(BufReader::new(File::open(&path)?))?;
                if !matches!(
                    resource["resourceType"].as_str(),
                    Some("CodeSystem" | "ValueSet" | "ConceptMap")
                ) {
                    return Err(format!(
                        "{}: an assigned id needs an individual terminology resource",
                        path.display()
                    )
                    .into());
                }
                resource["id"] = Value::String(id.clone());
                resources.push(convert(Loaded::Parsed(resource, None, None))?);
                Ok(None)
            }
        }
    }
}

/// The id spaces of each input, as FHIRsmith's library assigns them (tx/library.js
/// assignIds, tx/provider.js loadNpm): the space the manifest gives; `core` for the FHIR
/// core package; otherwise a number, counting the inputs with no given space in order
/// and passing over a number the manifest uses as a space. FHIRsmith numbers each kind of
/// provider on its own, in the order it registers them: its VSAC provider registers its
/// value sets while the code systems load, before every package and file, and provides
/// nothing else. So a VSAC snapshot is counted first among the value sets and not at all
/// among the code systems and concept maps. Returns (code system and concept map space,
/// value set space) per input.
fn id_spaces(
    inputs: &[ResourceInput],
    base: &Path,
) -> Result<Vec<(String, String)>, Box<dyn Error>> {
    let given: Vec<Option<&str>> = inputs
        .iter()
        .map(|input| match input {
            ResourceInput::Assigned { space, .. } | ResourceInput::VsacSnapshot { space, .. } => {
                space.as_deref()
            }
            ResourceInput::Original(_) => None,
        })
        .collect();
    for space in given.iter().flatten() {
        // tx/library/resource-ids.js checkIdPrefix
        if space.is_empty()
            || space.len() > 32
            || !space
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'.')
            || matches!(*space, "core" | "x")
        {
            return Err(format!("Invalid id space: {space}").into());
        }
    }
    let vsac = |input: &ResourceInput| matches!(input, ResourceInput::VsacSnapshot { .. });
    let core: Vec<bool> = inputs
        .iter()
        .map(|input| {
            let path = match input {
                ResourceInput::Original(source) | ResourceInput::Assigned { source, .. } => {
                    match source {
                        Input::Path(path) | Input::Verified { path, .. } => Some(base.join(path)),
                        Input::Imported { .. } => None,
                    }
                }
                ResourceInput::VsacSnapshot { .. } => None,
            };
            path.as_deref()
                .and_then(package_name)
                .is_some_and(|name| is_core_package(&name))
        })
        .collect();
    // One numbering over the inputs in the order given.
    let given_set: HashSet<&str> = given.iter().flatten().copied().collect();
    let number = |order: &[usize]| {
        let mut n = 0u64;
        let mut spaces = vec![String::new(); inputs.len()];
        for &i in order {
            spaces[i] = if let Some(space) = given[i] {
                space.to_owned()
            } else if core[i] {
                "core".to_owned()
            } else {
                loop {
                    n += 1;
                    let candidate = n.to_string();
                    if !given_set.contains(candidate.as_str()) {
                        break candidate;
                    }
                }
            };
        }
        spaces
    };
    let all: Vec<usize> = (0..inputs.len()).collect();
    let others: Vec<usize> = all.iter().copied().filter(|&i| !vsac(&inputs[i])).collect();
    let value_sets: Vec<usize> = all
        .iter()
        .copied()
        .filter(|&i| vsac(&inputs[i]))
        .chain(others.iter().copied())
        .collect();
    let (spaces, value_set_spaces) = (number(&others), number(&value_sets));
    Ok(inputs
        .iter()
        .enumerate()
        .map(|(i, input)| {
            let space = if vsac(input) {
                value_set_spaces[i].clone()
            } else {
                spaces[i].clone()
            };
            (space, value_set_spaces[i].clone())
        })
        .collect())
}

/// `hl7.fhir.r4.core`, `hl7.fhir.r4b.core`, `hl7.fhir.r5.core`...
fn is_core_package(name: &str) -> bool {
    name.strip_prefix("hl7.fhir.r")
        .and_then(|rest| rest.strip_suffix(".core"))
        .is_some_and(|release| {
            !release.is_empty() && release.bytes().all(|c| c.is_ascii_alphanumeric())
        })
}

impl Input {
    fn resolve(&self, base: &Path) -> Result<PathBuf, Box<dyn Error>> {
        if let Self::Imported {
            receipt,
            source_sha256,
        } = self
        {
            #[derive(Deserialize)]
            struct Receipt {
                source_sha256: String,
                edition: Input,
            }
            let receipt = base.join(receipt);
            let input: Receipt = serde_json::from_reader(BufReader::new(
                File::open(&receipt).map_err(|e| format!("{}: {e}", receipt.display()))?,
            ))?;
            if !input.source_sha256.eq_ignore_ascii_case(source_sha256)
                || !matches!(&input.edition, Input::Verified { .. })
            {
                return Err(format!(
                    "{}: invalid edition or source digest in import receipt",
                    receipt.display()
                )
                .into());
            }
            return input.edition.resolve(receipt.parent().unwrap_or(base));
        }
        let path = base.join(match self {
            Self::Path(path) | Self::Verified { path, .. } => path,
            Self::Imported { .. } => unreachable!(),
        });
        if let Self::Verified {
            sha256,
            words_sha256,
            ordinals_sha256,
            ..
        } = self
        {
            // tx-terminology/1 files carry their word index and orders; sidecars are not read
            for (key, sha256) in [
                ("words_sha256", words_sha256),
                ("ordinals_sha256", ordinals_sha256),
            ] {
                if sha256.is_some() {
                    return Err(format!(
                        "{}: {key}: edition sidecars (.words, .ordinals) are not read; tx-terminology/1 files hold their indexes",
                        path.display()
                    )
                    .into());
                }
            }
            verify(&path, sha256)?;
        }
        Ok(path)
    }
}

/// The SHA-256 of a file's bytes (recorded in the package store directory, when there is
/// one, and taken from there while the file is unchanged: `digest_cache`).
fn file_digest(path: &Path) -> Result<[u8; 32], Box<dyn Error>> {
    crate::digest_cache::file_sha256(path).map_err(|e| format!("{}: {e}", path.display()).into())
}

fn package_name(path: &Path) -> Option<String> {
    if !path.is_dir() {
        return None;
    }
    let sub = path.join("package");
    let directory = if sub.is_dir() { sub } else { path.to_owned() };
    let descriptor: Value = serde_json::from_reader(BufReader::new(
        File::open(directory.join("package.json")).ok()?,
    ))
    .ok()?;
    descriptor["name"].as_str().map(str::to_owned)
}

fn package_is_r3(path: &Path) -> bool {
    if !path.is_dir() {
        return true;
    }
    let sub = path.join("package");
    let directory = if sub.is_dir() { sub } else { path.to_owned() };
    let Ok(file) = File::open(directory.join("package.json")) else {
        return true;
    };
    let Ok(descriptor): Result<Value, _> = serde_json::from_reader(BufReader::new(file)) else {
        return true;
    };
    if let Some(versions) = descriptor["fhirVersions"].as_array() {
        return versions
            .iter()
            .filter_map(Value::as_str)
            .any(|v| v.starts_with("3."));
    }
    descriptor["fhirVersion"]
        .as_str()
        .is_none_or(|v| v.starts_with("3."))
}

fn indexed_terminology_files(
    directory: &Path,
    dir_root: &Path,
) -> Result<HashSet<String>, Box<dyn Error>> {
    #[derive(Deserialize)]
    struct Index {
        #[serde(default)]
        files: Vec<Entry>,
    }
    #[derive(Deserialize)]
    struct Entry {
        #[serde(default)]
        filename: Option<String>,
        #[serde(rename = "resourceType", default)]
        resource_type: Option<String>,
    }

    let index_path = directory.join(".index.json");
    let meta = match fs::symlink_metadata(&index_path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
        Err(err) => return Err(format!("{}: {err}", index_path.display()).into()),
    };
    if meta.file_type().is_symlink() {
        let target = fs::canonicalize(&index_path)
            .map_err(|e| format!("{}: unreadable or cyclic symlink: {e}", index_path.display()))?;
        if !target.starts_with(dir_root) {
            return Err(format!(
                "{}: symlink escapes package directory",
                index_path.display()
            )
            .into());
        }
        if !target.is_file() {
            return Ok(HashSet::new());
        }
    } else if !meta.is_file() {
        return Ok(HashSet::new());
    }
    let file = match File::open(&index_path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
        Err(err) => return Err(format!("{}: {err}", index_path.display()).into()),
    };
    let Ok(index): Result<Index, _> = serde_json::from_reader(BufReader::new(file)) else {
        return Ok(HashSet::new());
    };
    Ok(index
        .files
        .into_iter()
        .filter_map(|entry| {
            let is_terminology = matches!(
                entry.resource_type.as_deref(),
                Some("CodeSystem" | "ValueSet" | "ConceptMap")
            );
            let filename = entry.filename?;
            if is_terminology
                && filename.ends_with(".json")
                && filename != "package.json"
                && filename != ".index.json"
            {
                Some(filename)
            } else {
                None
            }
        })
        .collect())
}

fn package_files(path: &Path) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let root = fs::canonicalize(path)?;
    let sub = path.join("package");
    let (directory, dir_root) = if sub.exists() {
        let sub_canonical = fs::canonicalize(&sub)?;
        if !sub_canonical.starts_with(&root) {
            return Err(format!(
                "{}: package directory symlink escapes package root",
                sub.display()
            )
            .into());
        }
        if sub_canonical.is_dir() {
            (sub.as_path(), sub_canonical)
        } else {
            (path, root)
        }
    } else {
        (path, root)
    };
    let indexed = indexed_terminology_files(directory, &dir_root)?;
    let mut files = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_str().is_some_and(|name| {
            name.ends_with(".json")
                && (["ValueSet-", "CodeSystem-", "ConceptMap-", "Bundle-"]
                    .iter()
                    .any(|prefix| name.starts_with(prefix))
                    || indexed.contains(name))
        }) {
            // (the entry's type as the directory lists it; symlinks are verified to stay
            // within the package directory)
            let kind = entry.file_type()?;
            let file = entry.path();
            if kind.is_file() {
                files.push((name, file));
            } else if kind.is_symlink() {
                let target = fs::canonicalize(&file).map_err(|e| {
                    format!("{}: unreadable or cyclic symlink: {e}", file.display())
                })?;
                if !target.starts_with(&dir_root) {
                    return Err(
                        format!("{}: symlink escapes package directory", file.display()).into(),
                    );
                }
                if target.is_file() {
                    files.push((name, file));
                }
            }
        }
    }
    // (the files of one directory: the order of their names, as `Path` orders them, without
    // comparing every path component by component)
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(files.into_iter().map(|(_, file)| file).collect())
}

fn verify(path: &Path, sha256: &str) -> Result<(), Box<dyn Error>> {
    if path.is_dir() {
        return verify_package_files(path, &package_files(path)?, sha256).map(drop);
    }
    verify_digest(path, sha256, file_digest(path)?)
}

/// Verify the listed files and retain their stamps for deferred expansion reads.
fn verify_package_files(
    path: &Path,
    files: &[PathBuf],
    sha256: &str,
) -> Result<Vec<FileStamp>, Box<dyn Error>> {
    let checked = in_parallel(files, |file| {
        let meta = fs::metadata(file)?;
        let digest = crate::digest_cache::file_sha256_with_metadata(file, &meta)?;
        Ok::<_, std::io::Error>((digest, FileStamp::from(&meta)))
    });
    let mut hasher = Sha256::new();
    let mut stamps = Vec::with_capacity(files.len());
    for (file, result) in files.iter().zip(checked) {
        let (digest, stamp) = result?;
        hasher.update(file_name(file).as_bytes());
        hasher.update([0]);
        hasher.update(digest);
        stamps.push(stamp);
    }
    verify_digest(path, sha256, hasher.finalize().into())?;
    Ok(stamps)
}

fn verify_digest(path: &Path, sha256: &str, digest: [u8; 32]) -> Result<(), Box<dyn Error>> {
    let actual = digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    if !actual.eq_ignore_ascii_case(sha256) {
        return Err(format!("{} SHA-256 mismatch (found {actual})", path.display()).into());
    }
    Ok(())
}

impl Manifest {
    /// The editions and registries the manifest names, opened (`Catalog::load_editions`).
    fn open_editions(manifest: &Self, base: &Path) -> Result<Catalog, Box<dyn Error>> {
        let editions = manifest
            .editions
            .iter()
            .map(|input| input.resolve(base))
            .collect::<Result<Vec<_>, _>>()?;
        let language = manifest
            .language_registry
            .as_ref()
            .map(|input| input.resolve(base))
            .transpose()?;
        let media = manifest
            .media_type_registry
            .as_ref()
            .map(|input| input.resolve(base))
            .transpose()?;
        let ucum = manifest
            .ucum_essence
            .as_ref()
            .map(|input| input.resolve(base))
            .transpose()?;
        let mut native = Catalog::load_editions(editions, vec![], None)?
            .with_registry_files(language.as_deref(), media.as_deref(), ucum.as_deref())?
            .with_hgvs_endpoint_limited(
                manifest.hgvs_validation_url.as_deref(),
                crate::HgvsLimits {
                    remote_calls_per_request: manifest.hgvs_max_remote_calls_per_request,
                    in_flight: manifest.hgvs_max_in_flight,
                },
            )?
            .with_ecosystem(manifest.ecosystem.as_ref())?
            .with_ocl(manifest.ocl.as_ref())?;
        native.register_language_registry();
        if let Some(input) = &manifest.ucum_common_enumeration {
            let path = input.resolve(base)?;
            let inventory = serde_json::from_reader(BufReader::new(File::open(&path)?))
                .map_err(|error| format!("{}: {error}", path.display()))?;
            native = native.with_ucum_common_enumeration(&inventory)?;
        }
        Ok(native)
    }
    pub fn load(path: &Path) -> Result<(Self, ReleaseCatalogs), Box<dyn Error>> {
        let mut manifest: Self = serde_json::from_reader(BufReader::new(File::open(path)?))?;
        if let Some(base) = &mut manifest.public_base_url {
            let url = url::Url::parse(base)?;
            if !matches!(url.scheme(), "http" | "https")
                || url.host().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
            {
                return Err("public_base_url must be an absolute HTTP(S) FHIR endpoint".into());
            }
            *base = url.as_str().trim_end_matches('/').to_owned();
        }
        if let Ok(value) = std::env::var(TRACE_ENV) {
            manifest.trace = value;
        }
        if let Ok(reg) = std::env::var(crate::ecosystem::REGISTRY_ENV) {
            let trimmed = reg.trim();
            if trimmed.eq_ignore_ascii_case("off") || trimmed.is_empty() {
                manifest.ecosystem = None;
            } else {
                let mut cfg = manifest.ecosystem.unwrap_or_default();
                cfg.enabled = true;
                cfg.registry_url = trimmed.to_owned();
                manifest.ecosystem = Some(cfg);
            }
        }
        if let Some(cfg) = &manifest.ecosystem
            && cfg.enabled
        {
            cfg.validate()?;
        }
        if let Some(cfg) = &manifest.ocl
            && cfg.enabled
        {
            cfg.validate()?;
        }
        if !matches!(manifest.trace.as_str(), "off" | "request") {
            return Err(format!("trace must be off or request, not {}", manifest.trace).into());
        }
        if manifest.workers < 2
            || manifest.queue == 0
            || manifest.timeout_seconds == 0
            || manifest.session_idle_seconds <= 0
            || manifest.session_max_bytes == 0
            || manifest.max_request_bytes == 0
            || manifest.body_timeout_seconds == 0
            || manifest.connection_idle_seconds == 0
            || manifest.max_batch_entries == 0
        {
            return Err("Set workers to at least two and all limits to positive values".into());
        }

        if manifest.workers > 1024
            || manifest
                .workers
                .checked_add(manifest.queue)
                .is_none_or(|total| total > tokio::sync::Semaphore::MAX_PERMITS)
            || std::time::Instant::now()
                .checked_add(std::time::Duration::from_secs(manifest.timeout_seconds))
                .is_none()
            || std::time::Instant::now()
                .checked_add(std::time::Duration::from_secs(
                    manifest.connection_idle_seconds,
                ))
                .is_none()
        {
            return Err("Worker, queue or timeout settings exceed representable limits".into());
        }
        if manifest.max_body_memory_bytes < manifest.max_request_bytes
            || manifest.max_body_memory_bytes > tokio::sync::Semaphore::MAX_PERMITS
            || u32::try_from(manifest.max_request_bytes).is_err()
            || std::time::Instant::now()
                .checked_add(std::time::Duration::from_secs(
                    manifest.body_timeout_seconds.saturating_mul(2),
                ))
                .is_none()
        {
            return Err("max_body_memory_bytes must hold one max_request_bytes body (at most 4 GiB), within representable limits".into());
        }

        let base = path.parent().unwrap_or_else(|| Path::new("."));
        if manifest.session_db != Path::new(":memory:") {
            manifest.session_db = base.join(&manifest.session_db);
        }
        let memory = Path::new(":memory:");
        manifest.closure.database = Some(match manifest.closure.database.take() {
            Some(path) if path == memory => path,
            Some(path) => base.join(path),
            None if manifest.session_db == memory => memory.into(),
            None => manifest
                .session_db
                .parent()
                .unwrap_or(Path::new("."))
                .join("closure.db"),
        });
        crate::package_store::configure(
            manifest
                .package_store_dir
                .as_ref()
                .map(|dir| base.join(dir)),
            manifest.package_store_min_concepts,
        );
        let supplement_indexes = manifest
            .supplement_index_dir
            .as_ref()
            .map(|dir| base.join(dir));
        let complete = complete_marker(path)?;
        if BUILD_IN_CHILD.load(std::sync::atomic::Ordering::Relaxed)
            && std::env::var_os(BUILD_CHILD_ENV).is_none()
            && let Some(marker) = &complete
            && !marker.is_file()
        {
            eprintln!(
                "Package store: no complete build recorded for this manifest; files it lacks are built by a child process first"
            );
            match std::process::Command::new(std::env::current_exe()?)
                .arg("--manifest")
                .arg(path)
                .arg("--build-package-store")
                .env(BUILD_CHILD_ENV, "1")
                .status()
            {
                Ok(status) if status.success() => {}
                // (the load below builds what is still missing, or reports the error)
                other => eprintln!("Package store: the building process ended with {other:?}"),
            }
        }
        let started = std::time::Instant::now();
        // The editions and registries are opened on a thread of their own while the
        // resource inputs load (neither reads the other); an edition's error is reported
        // first, as when they were opened first.
        let (native, indexes, (opened_seconds, loaded_seconds)) = std::thread::scope(|scope| {
            let opening = scope.spawn(|| {
                let opened = Self::open_editions(&manifest, base).map_err(|e| e.to_string());
                (opened, started.elapsed().as_secs_f64())
            });
            // each input on a thread of its own; the first error in the inputs' order
            let mut inputs: Vec<&ResourceInput> = vec![];
            let mut seen_inputs: HashSet<&ResourceInput> = HashSet::new();
            for input in manifest
                .r3_resources
                .iter()
                .chain(&manifest.resources)
                .chain(&manifest.r5_resources)
                .chain(&manifest.r6_resources)
            {
                if seen_inputs.insert(input) {
                    inputs.push(input);
                }
            }
            let load_all = || {
                // (a load that only builds takes the inputs one at a time: what building one
                // holds is not held beside another's)
                let only = BUILD_ONLY.load(std::sync::atomic::Ordering::Relaxed);
                let spawn = |i: usize| {
                    let input = inputs[i];
                    let dir = supplement_indexes.as_deref();
                    scope.spawn(move || load_input(input, base, dir).map_err(|e| e.to_string()))
                };
                let mut workers = vec![];
                let mut done = vec![];
                for i in 0..inputs.len() {
                    if only {
                        let result = spawn(i).join().expect("a loading thread panicked");
                        done.push(result.map(|_| vec![]));
                    } else {
                        workers.push(spawn(i));
                    }
                }
                let results = done.into_iter().chain(
                    workers
                        .into_iter()
                        .map(|w| w.join().expect("a loading thread panicked")),
                );
                let mut indexes = HashMap::<ResourceInput, Vec<Arc<Indexed>>>::new();
                let mut loaded: Result<(), String> = Ok(());
                for (input, batch) in inputs.iter().zip(results) {
                    match batch {
                        // (a load that only builds store files keeps none of the resources)
                        Ok(_) if BUILD_ONLY.load(std::sync::atomic::Ordering::Relaxed) => {
                            indexes.insert((*input).clone(), vec![]);
                        }
                        Ok(batch) => {
                            indexes.insert((*input).clone(), batch);
                        }
                        Err(e) if loaded.is_ok() => loaded = Err(e),
                        Err(_) => {}
                    }
                }
                (indexes, loaded)
            };
            let built = || {
                let (_, built, _) = crate::package_store::counts();
                let (_, _, vs_built) = crate::package_store::value_set_counts();
                built + vs_built
            };
            let before = built();
            let (mut indexes, mut loaded) = load_all();
            // A server start that built store files itself (inputs changed since the child's
            // build) loads again from them, as a later start does, once what building held is
            // released.
            if BUILD_IN_CHILD.load(std::sync::atomic::Ordering::Relaxed)
                && loaded.is_ok()
                && built() > before
            {
                drop(indexes);
                eprintln!("Package store: files built; the inputs are read again from them");
                crate::package_store::forget_opened();
                (indexes, loaded) = load_all();
            }
            let loaded_seconds = started.elapsed().as_secs_f64();
            let (native, opened_seconds) =
                opening.join().expect("the edition opening thread panicked");
            (
                native,
                loaded.map(|()| indexes),
                (opened_seconds, loaded_seconds),
            )
        });
        let mut native = native?;
        let indexes = indexes.map_err(|e| -> Box<dyn Error> { e.into() })?;
        let bound = std::time::Instant::now();
        // Manifest first, then FHIRSMITH_ANSWER_REUSE; the command line is applied by main.
        let mut switches: Vec<_> = manifest.answer_reuse.iter().collect();
        switches.sort();
        for (layer, on) in switches {
            native
                .reuse()
                .configure(&format!("{layer}={}", if *on { "on" } else { "off" }))?;
        }
        if let Ok(spec) = std::env::var(ANSWER_REUSE_ENV) {
            native.reuse().configure(&spec)?;
        }
        // The preset, then the manifest's expansion order, then FHIRSMITH_EXPANSION_ORDER.
        let order_env = std::env::var(EXPANSION_ORDER_ENV).ok();
        let parity = crate::parity::Parity::resolve(
            manifest.parity.as_deref(),
            manifest.fhirsmith_expansion_order,
            order_env.as_deref(),
        )?;
        native = native
            .with_parity(parity)
            .with_errors_for_invalid_codes(manifest.errors_for_invalid_codes)
            .with_ecl_time_limit_seconds(manifest.ecl_time_limit_seconds)
            .with_idle_readers(manifest.workers)
            .with_special_code_systems(&manifest.special_code_systems)?
            .with_administrator_email(manifest.administrator_email.clone());
        let ignored: HashSet<&str> = manifest.ignored.iter().map(String::as_str).collect();
        let is_ignored = |r: &Indexed| -> bool {
            if ignored.is_empty() || r.resource["resourceType"] != "CodeSystem" {
                return false;
            }
            let Some(url) = r.resource["url"].as_str() else {
                return false;
            };
            if ignored.contains(url) {
                return true;
            }
            r.resource["version"]
                .as_str()
                .is_some_and(|v| !v.is_empty() && ignored.contains(format!("{url}#{v}").as_str()))
        };
        let bind = |inputs: &[ResourceInput],
                    configure: bool,
                    normalize_r3: bool|
         -> Result<Arc<Catalog>, Box<dyn Error>> {
            let mut bindings = Vec::new();
            for (input, (space, value_set_space)) in inputs.iter().zip(id_spaces(inputs, base)?) {
                let space: Arc<str> = space.into();
                let value_set_space: Arc<str> = value_set_space.into();
                let before = bindings.len();
                let input_is_r3 = normalize_r3
                    && match input {
                        ResourceInput::Original(source)
                        | ResourceInput::Assigned { source, .. } => match source {
                            Input::Path(p) | Input::Verified { path: p, .. } => {
                                package_is_r3(&base.join(p))
                            }
                            Input::Imported { .. } => true,
                        },
                        ResourceInput::VsacSnapshot { .. } => false,
                    };
                bindings.extend(
                    indexes[input]
                        .iter()
                        .filter(|r| !is_ignored(r))
                        .map(|r| {
                    // Match upstream FHIRsmith: package/file ValueSets are stored raw (tx/vs/vs-package.js
                    // + vs-database.js do not run `valueSetToR5(..., '3.0')`), preserving `compose`,
                    // `listed_displays` (e.g. `ucum-common`), and STU3 `extensible`. R3 CodeSystems and
                    // ConceptMaps are normalized to internal R5 shape from the full resource (so concepts
                    // and `source_package` are never dropped).
                    let rt = r.resource["resourceType"].as_str().unwrap_or("");
                    let indexed = if input_is_r3 && matches!(rt, "CodeSystem" | "ConceptMap") {
                        let mut copy = r.resource_with_concepts().into_owned();
                        if crate::release::resource_to_r5(&mut copy, crate::release::Release::R3) {
                            Arc::new(
                                Indexed::new(copy)
                                    .with_facts()
                                    .from_shared_package(r.source_package()),
                            )
                        } else {
                            Arc::clone(r)
                        }
                    } else {
                        Arc::clone(r)
                    };
                    (indexed, None)
                }),
                );
                let mut positions = HashMap::<&str, usize>::new();
                for (resource, id_space) in &mut bindings[before..] {
                    let position = positions
                        .entry(resource.resource["resourceType"].as_str().unwrap_or(""))
                        .or_default();
                    *position += 1;
                    let in_space = if resource.resource["resourceType"] == "ValueSet" {
                        &value_set_space
                    } else {
                        &space
                    };
                    *id_space = Some(IdSpace {
                        space: in_space.clone(),
                        position: *position,
                        vsac: matches!(input, ResourceInput::VsacSnapshot { .. }),
                    });
                }
            }
            let catalog = native
                .bind_resources_in_id_spaces(bindings)
                .with_upload_cache_bytes(manifest.upload_cache_bytes);
            Ok(Arc::new(if configure {
                catalog
                    .with_global_supplements(&manifest.global_supplements)?
                    .with_code_system_defaults(&manifest.default_code_system_versions)?
            } else {
                catalog.with_installed_code_system_defaults(&manifest.default_code_system_versions)
            }))
        };
        // (the four releases' catalogs are made side by side)
        let only = BUILD_ONLY.load(std::sync::atomic::Ordering::Relaxed);
        let (r3, r4, r5, r6) = std::thread::scope(|scope| {
            let r3 = scope.spawn(|| {
                bind(
                    &manifest.r3_resources,
                    !manifest.r3_resources.is_empty() && !only,
                    true,
                )
                .map_err(|e| e.to_string())
            });
            let r5 = scope.spawn(|| {
                bind(
                    &manifest.r5_resources,
                    !manifest.r5_resources.is_empty() && !only,
                    false,
                )
                .map_err(|e| e.to_string())
            });
            let r6 = scope.spawn(|| {
                bind(
                    &manifest.r6_resources,
                    !manifest.r6_resources.is_empty() && !only,
                    false,
                )
                .map_err(|e| e.to_string())
            });
            let r4 = bind(&manifest.resources, !only, false).map_err(|e| e.to_string());
            (
                r3.join().expect("a catalog thread panicked"),
                r4,
                r5.join().expect("a catalog thread panicked"),
                r6.join().expect("a catalog thread panicked"),
            )
        });
        let catalogs = [r3?, r4?, r5?, r6?];
        if !BUILD_ONLY.load(std::sync::atomic::Ordering::Relaxed) {
            Catalog::warm_package_stores(catalogs.to_vec());
        }
        crate::digest_cache::save();
        // The complete build of this manifest: a server load records the store files it
        // uses (a load that only builds may not open them all, so it names none), and then
        // removes the store files no recorded complete build refers to
        // (package_store::prune).
        if let Some(marker) = &complete {
            use crate::package_store::{Marker, prune, used_files};
            let only = BUILD_ONLY.load(std::sync::atomic::Ordering::Relaxed);
            // (as the marker's name has it: canonical)
            let manifest_name = fs::canonicalize(path)
                .unwrap_or_else(|_| path.to_owned())
                .display()
                .to_string();
            let files = (!only).then(used_files);
            let text = Marker::text(&manifest_name, files.as_deref());
            let write = if only {
                !marker.is_file()
            } else {
                std::fs::read_to_string(marker).map_or(true, |old| old != text)
            };
            if write && let Err(e) = std::fs::write(marker, &text) {
                eprintln!("{}: {e}", marker.display());
            } else if !only && let Some(settings) = crate::package_store::current() {
                match prune(&settings.dir, marker, &manifest_name, PRUNE_GRACE) {
                    Ok((0, _)) => {}
                    Ok((n, bytes)) => eprintln!(
                        "Package store: removed {n} files ({:.1} MB) no recorded complete build refers to",
                        bytes as f64 / 1e6
                    ),
                    Err(e) => eprintln!("Package store: pruning: {e}"),
                }
            }
        }
        if let Some(settings) = crate::package_store::current() {
            let (opened, built, millis) = crate::package_store::counts();
            let (vs_opened, vs_rows, vs_built) = crate::package_store::value_set_counts();
            eprintln!(
                "Package store {}: {opened} code systems served from built files, {built} of them built now ({:.1} s building); {vs_rows} value sets from {vs_opened} value-set stores, {vs_built} of them built now; resources loaded in {:.1} s",
                settings.dir.display(),
                millis as f64 / 1000.0,
                loaded_seconds
            );
        }
        eprintln!(
            "Start: editions and registries opened in {opened_seconds:.2} s beside the resource inputs loaded in {loaded_seconds:.2} s; catalogs made in {:.2} s",
            bound.elapsed().as_secs_f64()
        );
        Ok((manifest, catalogs))
    }
}

/// The resources of one input, indexed as each file is read (the index holds less than
/// the parsed file does).
fn load_input(
    input: &ResourceInput,
    base: &Path,
    dir: Option<&Path>,
) -> Result<Vec<Arc<Indexed>>, Box<dyn Error>> {
    let mut loaded = Vec::new();
    let convert = |item| match item {
        Loaded::Parsed(body, file, source) => {
            Indexed::installed_from_file(body, dir, file.as_ref(), source.as_ref())
                .map_err(|e| e.message)
        }
        Loaded::Stored(index) => Ok(*index),
    };
    let package = input.load(base, dir, &convert, &mut loaded)?.map(Arc::from);
    Ok(loaded
        .into_iter()
        .filter(|index| !unusable_contained(&index.resource))
        .map(|index| Arc::new(index.from_shared_package(package.clone())))
        .collect())
}

/// A terminology resource of an input.
enum Loaded {
    /// The resource, with the SHA-256 of its file's bytes when it is the whole file and
    /// there is a supplement index directory, and the file when it is the whole file.
    Parsed(Value, Option<[u8; 32]>, Option<SourceFile>),
    /// A supplement found in the store linked to its file's bytes (`Indexed::linked_supplement`).
    Stored(Box<Indexed>),
}
/// Receives each terminology resource of an input.
type Sink<'a> = dyn FnMut(Loaded) -> Result<(), Box<dyn Error>> + 'a;
/// Indexes a terminology resource of an input (called from several threads at once).
type Convert<'a> = dyn Fn(Loaded) -> Result<Indexed, String> + Sync + 'a;

/// Set by the server's `main`: a load whose manifest has no complete build recorded in its
/// package store builds the missing files in a child process first (`--build-package-store`),
/// so that what building holds is released with that process. Tests load in process.
pub static BUILD_IN_CHILD: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
/// Set by `main` for `--build-package-store`: the load builds the store files it lacks and
/// keeps none of the resources (its catalogs are empty).
pub static BUILD_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Set for that child process.
const BUILD_CHILD_ENV: &str = "FHIRSMITH_PACKAGE_STORE_BUILDING";

/// How old a store file must be for pruning to remove it: a start of another manifest that
/// shares the store may be building it (it is recorded once that build is complete).
const PRUNE_GRACE: std::time::Duration = std::time::Duration::from_secs(600);

/// The file in the package store directory that records a load of this manifest (its path
/// and bytes, the importer versions, the threshold) that found or built every store file;
/// None without a package store. A start without it builds in a child process first. Inputs
/// changed since are still found by their digests and built in process.
fn complete_marker(path: &Path) -> Result<Option<PathBuf>, Box<dyn Error>> {
    let Some(settings) = crate::package_store::current() else {
        return Ok(None);
    };
    let mut key = Sha256::new();
    key.update(fs::canonicalize(path)?.to_string_lossy().as_bytes());
    key.update([0]);
    key.update(fs::read(path)?);
    key.update(
        format!(
            "\0{} {} {}",
            crate::package_store::IMPORTER_VERSION,
            crate::package_store::VALUE_SET_STORE_VERSION,
            settings.min_concepts
        )
        .as_bytes(),
    );
    Ok(Some(
        settings.dir.join(format!("complete-{:x}", key.finalize())),
    ))
}

/// The bytes of large files with no store being parsed and built at once, over every
/// input (`load_file`): at most `BUILD_BYTES`, or one file larger than that alone. Parsing a
/// file and indexing it to build its store take many times its size.
static BUILDING: (std::sync::Mutex<u64>, std::sync::Condvar) =
    (std::sync::Mutex::new(0), std::sync::Condvar::new());
const BUILD_BYTES: u64 = 32 << 20;
struct Building(u64);
impl Building {
    fn start(bytes: u64) -> Self {
        let (used, freed) = &BUILDING;
        let mut used = used.lock().unwrap_or_else(|e| e.into_inner());
        while *used > 0 && used.saturating_add(bytes) > BUILD_BYTES {
            used = freed.wait(used).unwrap_or_else(|e| e.into_inner());
        }
        *used = used.saturating_add(bytes);
        Self(bytes)
    }
}
impl Drop for Building {
    fn drop(&mut self) {
        let (used, freed) = &BUILDING;
        let mut used = used.lock().unwrap_or_else(|e| e.into_inner());
        *used = used.saturating_sub(self.0);
        freed.notify_all();
    }
}

/// Files at least this large are hashed, when there is a supplement index directory, to
/// find a store built from the same bytes; a smaller file parses faster than it hashes.
const LINKED_FILE_BYTES: u64 = 1 << 20;

/// `work` of each item, on up to eight threads; the results in the items' order.
fn in_parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, 8)
        .min(items.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut done: Vec<(usize, R)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(item) = items.get(i) else { break };
                        mine.push((i, work(item)));
                    }
                    mine
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("a loading thread panicked"))
            .collect()
    });
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, r)| r).collect()
}

/// The resources of a file, or of each file of a package directory (read and indexed on
/// several threads), in file order.
fn load_resources(
    path: &Path,
    supplement_indexes: Option<&Path>,
    convert: &Convert<'_>,
    resources: &mut Vec<Indexed>,
) -> Result<(), Box<dyn Error>> {
    if path.is_dir()
        && let Some(settings) = crate::package_store::current()
    {
        return load_package_with_value_set_store(
            path,
            None,
            &settings.dir,
            supplement_indexes,
            convert,
            resources,
        );
    }
    if path.is_dir() {
        let files = package_files(path)?;
        for loaded in in_parallel(&files, |file| {
            let mut loaded = Vec::new();
            load_file(file, supplement_indexes, convert, &mut loaded)
                .map(|()| loaded)
                .map_err(|e| e.to_string())
        }) {
            resources.extend(loaded?);
        }
        Ok(())
    } else {
        if let Some(settings) = crate::package_store::current() {
            for batch in
                load_code_system_collection(&[path], &settings.dir, supplement_indexes, convert)?
            {
                resources.extend(batch);
            }
            Ok(())
        } else {
            load_file(path, supplement_indexes, convert, resources)
        }
    }
}

fn file_name(path: &Path) -> &str {
    path.file_name().and_then(|n| n.to_str()).unwrap_or("")
}

/// Parse one source for the package importer. This deliberately uses the same
/// terminology member order and canonical normalization as regular loading.
fn import_code_systems(
    writer: &mut crate::package_store::CodeSystems<'_>,
    path: &Path,
) -> Result<(), Box<dyn Error>> {
    let meta = fs::metadata(path)?;
    let _building = (meta.len() >= LINKED_FILE_BYTES).then(|| Building::start(meta.len()));
    let bytes = fs::read(path)?;
    let value =
        parse_without_stored_rows(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    drop(bytes);
    let mut slot = 0;
    let mut stored = 0;
    let file = file_name(path);
    collect(value, None, None, &mut |loaded| {
        if let Loaded::Parsed(resource, ..) = loaded
            && crate::package_store::CodeSystems::contains(&resource)
        {
            writer.add(file, slot, resource)?;
            stored += 1;
        }
        slot += 1;
        Ok(())
    })?;
    if stored > 0 && stored == slot {
        writer.complete_file(file)?;
    }
    Ok(())
}

fn load_code_system_collection(
    files: &[&Path],
    dir: &Path,
    supplement_indexes: Option<&Path>,
    convert: &Convert<'_>,
) -> Result<Vec<Vec<Indexed>>, Box<dyn Error>> {
    use crate::package_store::{CodeSystems, value_set_files_digest};
    if files.is_empty() {
        return Ok(vec![]);
    }
    let digest = value_set_files_digest(files)?;
    let mut stored = CodeSystems::open_or_build(dir, &digest, |writer| {
        for file in files {
            import_code_systems(writer, file)
                .map_err(|e| crate::TxError::new(500, "exception", e.to_string()))?;
        }
        Ok(())
    })?;
    let mut remaining = Vec::new();
    let in_order: Vec<_> = files
        .iter()
        .map(|file| {
            let rows = stored.remove(file_name(file));
            if !rows.as_ref().is_some_and(|rows| rows.complete) {
                remaining.push(*file);
            }
            rows
        })
        .collect();
    let mut parsed = in_parallel(&remaining, |file| {
        let mut resources = Vec::new();
        // For mixed Bundles, leave ordinary CodeSystems unindexed here; their slots
        // are replaced by the package store below. Other resources keep their rules.
        let convert = |item| match item {
            Loaded::Parsed(body, ..) if CodeSystems::contains(&body) => Ok(None),
            other => convert(other).map(Some),
        };
        read_file(file, supplement_indexes, &mut |item| {
            resources.push(convert(item)?);
            Ok(())
        })
        .map(|()| resources)
        .map_err(|e| e.to_string())
    })
    .into_iter();
    in_order
        .into_iter()
        .map(|rows| {
            let rows = rows.unwrap_or_default();
            if rows.complete {
                return Ok(rows.indexes.into_iter().map(|(_, index)| index).collect());
            }
            let mut indexes = rows.indexes.into_iter().peekable();
            let mut out = Vec::new();
            for (slot, resource) in parsed
                .next()
                .expect("one result per mixed or unstored file")?
                .into_iter()
                .enumerate()
            {
                if let Some((_, index)) = indexes.next_if(|(stored, _)| *stored == slot) {
                    out.push(index);
                } else if let Some(resource) = resource {
                    out.push(resource);
                } else {
                    return Err("package CodeSystem source changed while loading".into());
                }
            }
            if indexes.next().is_some() {
                return Err("package CodeSystem source changed while loading".into());
            }
            Ok(out)
        })
        .collect()
}

/// `load_resources` of a package directory whose ValueSet files have a value-set store
/// (`crate::package_store::ValueSets`, named by their digest): those value sets
/// from the store, without parsing their files, and the other files as usual. Without a
/// store, every file as usual, and the store is built from the value sets read.
fn load_package_with_value_set_store(
    path: &Path,
    listed: Option<VerifiedPackage>,
    dir: &Path,
    supplement_indexes: Option<&Path>,
    convert: &Convert<'_>,
    resources: &mut Vec<Indexed>,
) -> Result<(), Box<dyn Error>> {
    use crate::package_store::{ValueSets, value_set_files_digest};
    let (files, known_digest, stamps) = match listed {
        Some(verified) => (verified.files, Some(verified.digest), Some(verified.stamps)),
        None => (package_files(path)?, None, None),
    };
    let value_set_files: Vec<&Path> = files
        .iter()
        .map(PathBuf::as_path)
        .filter(|f| file_name(f).starts_with("ValueSet-"))
        .collect();
    let load = |file: &&Path| {
        let mut loaded = Vec::new();
        read_file(file, supplement_indexes, &mut |item| {
            let value_set =
                matches!(&item, Loaded::Parsed(value, ..) if value["resourceType"] == "ValueSet");
            loaded.push(if value_set {
                Some(convert(item)?)
            } else {
                None
            });
            Ok(())
        })
        .map(|()| loaded)
        .map_err(|e| e.to_string())
    };
    let digest = match known_digest {
        Some(digest) => digest,
        None => value_set_files_digest(&value_set_files)?,
    };
    // Without a store, one is built from the package's ValueSet files a batch at a time
    // (each batch read, indexed, written and dropped), and then read as at any other
    // start: building holds one batch of value sets, not the package's.
    let mut batches = value_set_files.chunks(1024);
    let (store, rows) = ValueSets::open_or_build(dir, &digest, || {
        let Some(batch) = batches.next() else {
            return Ok(None);
        };
        let mut rows = vec![];
        for (file, indexes) in batch.iter().zip(in_parallel(batch, load)) {
            let indexes = indexes.map_err(|e| crate::TxError::new(500, "exception", e))?;
            if let [Some(index)] = indexes.as_slice()
                && let Some(row) = index.value_set_row()
            {
                rows.push((file_name(file).to_owned(), row));
            }
        }
        Ok(Some(rows))
    })?;
    // Both lists are in package filename order, so there is no per-file hash table.
    let mut names = rows.iter().map(|(_, name, _)| name.as_str()).peekable();
    let rest: Vec<&Path> = files
        .iter()
        .map(PathBuf::as_path)
        .filter(|f| names.next_if_eq(&file_name(f)).is_none())
        .collect();
    let mut others =
        load_code_system_collection(&rest, dir, supplement_indexes, convert)?.into_iter();
    resources.reserve(rows.len());
    let mut rows = rows.into_iter().peekable();
    for (i, file) in files.iter().enumerate() {
        match rows.next_if(|(_, name, _)| name == file_name(file)) {
            Some((id, _, row)) => {
                let checked = stamps.as_ref().map(|stamps| stamps[i]);
                resources.push(Indexed::stored_value_set_row(
                    row, &store, id, file, checked,
                )?);
            }
            None => resources.extend(others.next().expect("one result per file")),
        }
    }
    Ok(())
}

fn load_file(
    path: &Path,
    supplement_indexes: Option<&Path>,
    convert: &Convert<'_>,
    resources: &mut Vec<Indexed>,
) -> Result<(), Box<dyn Error>> {
    read_file(path, supplement_indexes, &mut |item| {
        resources.push(convert(item)?);
        Ok(())
    })
}

fn read_file(
    path: &Path,
    supplement_indexes: Option<&Path>,
    sink: &mut Sink<'_>,
) -> Result<(), Box<dyn Error>> {
    let stores = crate::package_store::current().is_some();
    let meta = std::fs::metadata(path)?;
    if (supplement_indexes.is_some() || stores) && meta.len() >= LINKED_FILE_BYTES {
        // a digest recorded for the file as it is now finds its store without reading it
        if let Some(digest) = crate::digest_cache::known_sha256(path, &meta) {
            if let Some(dir) = supplement_indexes {
                match Indexed::linked_supplement(dir, &digest) {
                    Ok(Some(index)) => {
                        eprintln!(
                            "Supplement {}: index found by the file digest; the file is not parsed",
                            path.display()
                        );
                        return sink(Loaded::Stored(Box::new(index)));
                    }
                    Ok(None) => {}
                    Err(e) => eprintln!(
                        "Supplement {}: ignoring corrupt linked index: {}",
                        path.display(),
                        e.message
                    ),
                }
            }
            match Indexed::linked_package_code_system(&digest) {
                Ok(Some(index)) => return sink(Loaded::Stored(Box::new(index))),
                Ok(None) => {}
                Err(e) => eprintln!(
                    "Package store {}: ignoring corrupt linked index: {}",
                    path.display(),
                    e.message
                ),
            }
        }
        let bytes = std::fs::read(path)?;
        let digest = crate::digest_cache::record_bytes(path, &meta, &bytes);
        if let Some(dir) = supplement_indexes {
            match Indexed::linked_supplement(dir, &digest) {
                Ok(Some(index)) => {
                    eprintln!(
                        "Supplement {}: index found by the file digest; the file is not parsed",
                        path.display()
                    );
                    return sink(Loaded::Stored(Box::new(index)));
                }
                Ok(None) => {}
                Err(e) => eprintln!(
                    "Supplement {}: ignoring corrupt linked index: {}",
                    path.display(),
                    e.message
                ),
            }
        }
        match Indexed::linked_package_code_system(&digest) {
            Ok(Some(index)) => return sink(Loaded::Stored(Box::new(index))),
            Ok(None) => {}
            Err(e) => eprintln!(
                "Package store {}: ignoring corrupt linked index: {}",
                path.display(),
                e.message
            ),
        }
        // A large file with no store yet is parsed and its store built within the bytes
        // `Building` allows over every input.
        let _building = Building::start(meta.len());
        let value = serde_json::from_slice(&bytes)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let source = source_file(path, bytes.len());
        drop(bytes);
        collect(value, Some(digest), source, sink)?;
    } else {
        let bytes = std::fs::read(path)?;
        let source = source_file(path, bytes.len());
        let value = if source.is_some() {
            parse_without_stored_rows(&bytes)
        } else {
            serde_json::from_slice(&bytes)
        }
        .map_err(|error| format!("{}: {error}", path.display()))?;
        drop(bytes);
        collect(value, None, source, sink)?;
    }
    Ok(())
}

/// The members of a JSON object as written, unparsed; a repeated name keeps its first
/// place and its last value, as `serde_json::Value` reads it.
struct Members<'a>(Vec<(String, &'a serde_json::value::RawValue)>);
impl<'de> Deserialize<'de> for Members<'de> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visit;
        impl<'de> serde::de::Visitor<'de> for Visit {
            type Value = Members<'de>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Members<'de>, A::Error> {
                let mut members: Vec<(String, &'de serde_json::value::RawValue)> = Vec::new();
                let mut seen: HashMap<String, usize> = HashMap::new();
                while let Some((name, value)) =
                    map.next_entry::<String, &'de serde_json::value::RawValue>()?
                {
                    if let Some(&idx) = seen.get(&name) {
                        members[idx].1 = value;
                    } else {
                        let idx = members.len();
                        seen.insert(name.clone(), idx);
                        members.push((name, value));
                    }
                }
                Ok(Members(members))
            }
        }
        deserializer.deserialize_map(Visit)
    }
}

/// A file's resource, as `serde_json::from_slice` reads it, except that a ValueSet with
/// a compose has `null` for its `expansion.contains`: those rows are most of such a file,
/// only a read of the whole resource needs them, and it reads them from the file again
/// (`Indexed::installed_from_file`). Parsing them only to drop them took most of the
/// start-up time and left the memory they took fragmented.
fn parse_without_stored_rows(bytes: &[u8]) -> serde_json::Result<Value> {
    let Ok(Members(members)) = serde_json::from_slice::<Members<'_>>(bytes) else {
        return serde_json::from_slice(bytes);
    };
    let has = |name: &str, first: u8| {
        members
            .iter()
            .any(|(n, v)| n == name && v.get().as_bytes().first() == Some(&first))
    };
    let value_set = members
        .iter()
        .any(|(n, v)| n == "resourceType" && v.get() == "\"ValueSet\"");
    if !(value_set && has("compose", b'{') && has("expansion", b'{')) {
        return serde_json::from_slice(bytes);
    }
    let mut resource = serde_json::Map::new();
    for (name, raw) in members {
        let value = if name == "expansion" {
            let Members(parts) = serde_json::from_str(raw.get())?;
            let mut expansion = serde_json::Map::new();
            for (part, raw) in parts {
                let value = if part == "contains" {
                    Value::Null
                } else {
                    serde_json::from_str(raw.get())?
                };
                expansion.insert(part, value);
            }
            Value::Object(expansion)
        } else {
            serde_json::from_str(raw.get())?
        };
        resource.insert(name, value);
    }
    Ok(Value::Object(resource))
}

/// The file just read, `len` bytes: unchanged since if it still has that length.
fn source_file(path: &Path, len: usize) -> Option<SourceFile> {
    SourceFile::of(path)
        .ok()
        .filter(|file| file.bytes() == len as u64)
}

/// `file`: the SHA-256 of the bytes `value` was parsed from, when they were one file;
/// `source`: that file.
fn collect(
    value: Value,
    file: Option<[u8; 32]>,
    source: Option<SourceFile>,
    resources: &mut Sink<'_>,
) -> Result<(), Box<dyn Error>> {
    let mut stack: Vec<(Value, Option<[u8; 32]>, Option<SourceFile>)> = vec![(value, file, source)];
    while let Some((mut value, file, source)) = stack.pop() {
        match value["resourceType"].as_str() {
            Some("ValueSet" | "CodeSystem" | "ConceptMap") => {
                split_versioned_canonicals(&mut value);
                resources(Loaded::Parsed(value, file, source))?;
            }
            Some("Bundle") => {
                if let Some(entries) = value["entry"].as_array_mut() {
                    for entry in entries.iter_mut().rev() {
                        stack.push((entry["resource"].take(), None, None));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// `hl7.fhir.r4.core` publishes the multi-version v2 tables (0006, 0360, 0391) with the
/// version inside the canonical (`.../v2-0360|2.7`, `version` "0360"). As FHIRsmith does when
/// it reads a package (library/package-manager.js normalizeVersionedCanonicals), read them as
/// one URL with several versions: the part after `|` becomes the version of a code system or
/// value set, and of a compose system that names none.
fn split_versioned_canonicals(resource: &mut Value) {
    fn split(value: &Value) -> Option<(String, String)> {
        let (url, version) = value.as_str()?.split_once('|')?;
        Some((url.to_owned(), version.to_owned()))
    }
    let kind = resource["resourceType"].as_str().unwrap_or("").to_owned();
    if !matches!(kind.as_str(), "CodeSystem" | "ValueSet") {
        return;
    }
    if let Some((url, version)) = split(&resource["url"]) {
        resource["url"] = url.into();
        resource["version"] = version.into();
    }
    if kind == "ValueSet"
        && let Some(compose) = resource.get_mut("compose")
    {
        for list in ["include", "exclude"] {
            for clause in compose
                .get_mut(list)
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                if let Some((system, version)) = split(&clause["system"]) {
                    clause["system"] = system.into();
                    if clause["version"].as_str().is_none_or(str::is_empty) {
                        clause["version"] = version.into();
                    }
                }
            }
        }
    }
}

/// A value set that contains a resource other than a value set (or one that itself contains
/// resources) is one FHIRsmith does not store: vs-package.js skips it at load
/// (canonical-resource.js checkContained), so it is neither read, searched nor expanded.
fn unusable_contained(resource: &serde_json::Value) -> bool {
    resource["resourceType"] == "ValueSet"
        && resource["contained"].as_array().is_some_and(|contained| {
            contained.iter().any(|c| {
                c["resourceType"] != "ValueSet"
                    || c["contained"]
                        .as_array()
                        .is_some_and(|inner| !inner.is_empty())
            })
        })
}

pub(crate) fn exercise_manifest(data: &[u8]) {
    if let Ok(mut manifest) = serde_json::from_slice::<Manifest>(data) {
        if let Some(base) = &mut manifest.public_base_url
            && let Ok(url) = url::Url::parse(base)
        {
            let _ = matches!(url.scheme(), "http" | "https")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none();
        }
        let _ = crate::parity::Parity::resolve(
            manifest.parity.as_deref(),
            manifest.fhirsmith_expansion_order,
            None,
        );
        let dummy = Path::new("/nonexistent-fuzz-base");
        let _ = id_spaces(&manifest.r3_resources, dummy);
        let _ = id_spaces(&manifest.resources, dummy);
        let _ = id_spaces(&manifest.r5_resources, dummy);
        let _ = id_spaces(&manifest.r6_resources, dummy);
    }
    if let Ok(value) = parse_without_stored_rows(data) {
        let _ = unusable_contained(&value);
        let mut count = 0usize;
        let _ = collect(value, None, None, &mut |_| {
            count += 1;
            if count > 4096 {
                return Err("fuzz sink limit".into());
            }
            Ok(())
        });
    }
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = is_core_package(text);
        let _ = serde_json::from_str::<EditionInput>(text);
        let _ = serde_json::from_str::<ResourceInput>(text);
        let _ = serde_json::from_str::<Input>(text);
    }
}

#[cfg(test)]
mod tests {
    /// FHIRsmith does not store a value set that contains a resource other than a value set
    /// (vs-package.js, canonical-resource.js checkContained).
    // The body settings need no configuration; a body budget that cannot hold one largest
    // body is refused at start.
    #[test]
    fn body_settings_default_and_are_checked() {
        use super::*;
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("manifest.json");
        fs::write(
            &manifest,
            json!({"session_db":":memory:","workers":3}).to_string(),
        )
        .unwrap();
        let (settings, _) = Manifest::load(&manifest).unwrap();
        assert_eq!(
            (
                settings.body_timeout_seconds,
                settings.body_min_bytes_per_second,
                settings.connection_idle_seconds,
                settings.max_body_memory_bytes,
            ),
            (10, 65_536, 60, 256 << 20)
        );
        for bad in [
            json!({"session_db":":memory:","max_body_memory_bytes":1000,"max_request_bytes":1001}),
            json!({"session_db":":memory:","body_timeout_seconds":0}),
            json!({"session_db":":memory:","connection_idle_seconds":0}),
            json!({"session_db":":memory:","max_body_reads":5}),
        ] {
            fs::write(&manifest, bad.to_string()).unwrap();
            assert!(Manifest::load(&manifest).is_err(), "{bad}");
        }
        fs::write(
            &manifest,
            json!({"session_db":":memory:","connection_idle_seconds":5,"body_min_bytes_per_second":0})
                .to_string(),
        )
        .unwrap();
        let (settings, _) = Manifest::load(&manifest).unwrap();
        assert_eq!(
            (
                settings.connection_idle_seconds,
                settings.body_min_bytes_per_second
            ),
            (5, 0)
        );
    }

    #[test]
    fn value_sets_with_unusable_contained_resources_are_skipped() {
        let vs = |contained: serde_json::Value| serde_json::json!({"resourceType":"ValueSet","contained":contained});
        assert!(unusable_contained(&vs(
            serde_json::json!([{"resourceType":"CodeSystem"}])
        )));
        assert!(unusable_contained(&vs(serde_json::json!([
            {"resourceType":"ValueSet","contained":[{"resourceType":"ValueSet"}]}]))));
        assert!(!unusable_contained(&vs(
            serde_json::json!([{"resourceType":"ValueSet"}])
        )));
        assert!(!unusable_contained(
            &serde_json::json!({"resourceType":"CodeSystem",
            "contained":[{"resourceType":"CodeSystem"}]})
        ));
    }
    use super::*;
    use serde_json::json;

    #[test]
    fn loading_a_package_value_set_preserves_absent_optional_clauses() {
        let definition = json!({"resourceType":"ValueSet","url":"urn:vs",
            "compose":{"include":[{"system":"urn:example"}]}});
        let expansion = json!({"resourceType":"ValueSet","url":"urn:expanded",
            "expansion":{"timestamp":"2026-11-19T00:00:00Z","total":0}});
        for source in [definition, expansion] {
            let mut resources = Vec::new();
            collect(source.clone(), None, None, &mut |r| {
                if let Loaded::Parsed(r, _, _) = r {
                    resources.push(r);
                }
                Ok(())
            })
            .unwrap();
            assert_eq!(resources, vec![source]);
        }
    }

    #[test]
    fn a_package_file_is_read_as_written_but_for_stored_expansion_rows() {
        let rows = json!({"resourceType":"ValueSet","url":"urn:vs","id":"x",
            "compose":{"include":[{"system":"urn:s"}]},
            "expansion":{"identifier":"i","contains":[{"code":"a","n":1.50}],"total":1},"name":"n"});
        let text = serde_json::to_vec_pretty(&rows).unwrap();
        let mut expected = rows.clone();
        expected["expansion"]["contains"] = Value::Null;
        let read = parse_without_stored_rows(&text).unwrap();
        assert_eq!(read, expected);
        assert_eq!(read.to_string(), expected.to_string());
        // anything else is read as it is
        for other in [
            json!({"resourceType":"ValueSet","url":"urn:vs","expansion":{"contains":[{"code":"a"}]}}),
            json!({"resourceType":"CodeSystem","compose":{},"expansion":{"contains":[]}}),
            json!({"resourceType":"ValueSet","compose":{"include":[]},"expansion":{"total":0}}),
            json!([1, 2]),
        ] {
            assert_eq!(
                parse_without_stored_rows(other.to_string().as_bytes()).unwrap(),
                other
            );
        }
        // a repeated member keeps its first place and its last value, as Value reads it
        let repeated =
            br#"{"resourceType":"ValueSet","a":1,"compose":{},"a":2,"expansion":{"contains":[]}}"#;
        let plain: Value = serde_json::from_slice(repeated).unwrap();
        let mut plain_rows = plain.clone();
        plain_rows["expansion"]["contains"] = Value::Null;
        assert_eq!(
            parse_without_stored_rows(repeated).unwrap().to_string(),
            plain_rows.to_string()
        );
    }

    #[test]
    fn a_version_inside_a_package_canonical_is_read_as_the_version() {
        let mut resources = vec![];
        for source in [
            json!({"resourceType":"CodeSystem","id":"v2-2.7-0360",
                "url":"http://terminology.hl7.org/CodeSystem/v2-0360|2.7","version":"0360"}),
            json!({"resourceType":"ValueSet","url":"urn:vs|3","version":"x","compose":{
                "include":[{"system":"urn:a|1"},{"system":"urn:b|1","version":"2"}],
                "exclude":[{"system":"urn:c|4"}]}}),
        ] {
            collect(source, None, None, &mut |r| {
                if let Loaded::Parsed(r, _, _) = r {
                    resources.push(r);
                }
                Ok(())
            })
            .unwrap();
        }
        assert_eq!(
            resources[0],
            json!({"resourceType":"CodeSystem","id":"v2-2.7-0360",
                "url":"http://terminology.hl7.org/CodeSystem/v2-0360","version":"2.7"})
        );
        assert_eq!(
            resources[1],
            json!({"resourceType":"ValueSet","url":"urn:vs","version":"3","compose":{
                "include":[{"system":"urn:a","version":"1"},{"system":"urn:b","version":"2"}],
                "exclude":[{"system":"urn:c","version":"4"}]}})
        );
    }

    #[test]
    fn ucum_filter_inventory_is_independent_of_release_value_set_binding() {
        use crate::{engine, release::Release};
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let system = "http://unitsofmeasure.org";
        let common = "http://hl7.org/fhir/ValueSet/ucum-common";
        let stu3 = ["ag/{cell}", "g{Hb}"];
        let older = ["g"];
        let newer = ["ag", "/100.g"];
        let inventory = |version, codes: &[&str]| {
            json!({
                "resourceType":"ValueSet","url":common,"version":version,"status":"active",
                "compose":{"include":[{
                    "system":system,"concept":codes.iter().map(|code| json!({"code":code})).collect::<Vec<_>>()
                }]}
            })
        };
        let pin = dir.path().join("stu3.json");
        let mut source = inventory("ignored", &stu3);
        source.as_object_mut().unwrap().remove("version");
        let source = source.to_string();
        fs::write(&pin, &source).unwrap();
        let sha256 = format!("{:x}", Sha256::digest(source.as_bytes()));
        let old = dir.path().join("r4.json");
        let new = dir.path().join("r5.json");
        fs::write(&old, inventory("4.0.1", &older).to_string()).unwrap();
        fs::write(&new, inventory("5.0.0", &newer).to_string()).unwrap();
        let manifest = dir.path().join("manifest.json");
        let filtered =
            json!({"system":system,"filter":[{"property":"canonical","op":"=","value":"g"}]});
        let expand = |catalog: &Arc<Catalog>, release, p: Value| {
            let params = json!({"resourceType":"Parameters","parameter":[p]});
            let view = catalog.view(vec![], &params);
            let result =
                engine::execute_release(release, &view, "ValueSet", "expand", &params).unwrap();
            result["expansion"]["contains"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row["code"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let inline = |include| {
            json!({"name":"valueSet","resource":{
                "resourceType":"ValueSet","status":"active","compose":{"include":[include]}
            }})
        };

        // Standalone R5-only manifests use their local inventory by default.
        fs::write(&manifest, json!({"r5_resources":[new]}).to_string()).unwrap();
        let (_, catalogs) = Manifest::load(&manifest).unwrap();
        assert_eq!(
            expand(&catalogs[2], Release::R5, inline(filtered.clone())),
            newer
        );

        // The separate STU3 file never enters either REST catalogue.
        let mut clinical = json!({
            "resources":[old],"r5_resources":[new],
            "ucum_common_enumeration":{"path":pin,"sha256":sha256}
        });
        fs::write(&manifest, clinical.to_string()).unwrap();
        let (_, catalogs) = Manifest::load(&manifest).unwrap();
        for (i, (release, version, expected)) in [
            (1, (Release::R4, "4.0.1", older.as_slice())),
            (2, (Release::R5, "5.0.0", newer.as_slice())),
        ] {
            assert_eq!(
                expand(&catalogs[i], release, inline(filtered.clone())),
                stu3
            );
            assert_eq!(
                expand(&catalogs[i], release, inline(json!({"system":system}))),
                expected
            );
            assert_eq!(
                expand(
                    &catalogs[i],
                    release,
                    json!({"name":"url","valueUri":common})
                ),
                expected
            );
            let view = catalogs[i].view(vec![], &Value::Null);
            let (total, rows) = view.rest_page("ValueSet", None, 0, 1, |r| r["url"] == common);
            assert_eq!(total, 1);
            assert_eq!(rows[0]["version"], version);
        }

        // A point test can recognize an explicitly submitted code outside the pin.
        for code in stu3.into_iter().chain(newer) {
            let p = json!({"resourceType":"Parameters","parameter":[
                inline(filtered.clone()),
                {"name":"system","valueUri":system},
                {"name":"code","valueCode":code}
            ]});
            let view = catalogs[2].view(vec![], &p);
            let response =
                engine::execute_release(Release::R5, &view, "ValueSet", "validate-code", &p)
                    .unwrap();
            assert!(
                response["parameter"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["name"] == "result" && entry["valueBoolean"] == true),
                "{code}: {response}"
            );
        }
        clinical["ucum_common_enumeration"]["sha256"] = "00".repeat(32).into();
        fs::write(&manifest, clinical.to_string()).unwrap();
        assert!(
            Manifest::load(&manifest)
                .err()
                .unwrap()
                .to_string()
                .contains("SHA-256 mismatch")
        );

        fs::write(&pin, inventory("ignored", &[]).to_string()).unwrap();
        clinical["ucum_common_enumeration"] = json!(pin);
        fs::write(&manifest, clinical.to_string()).unwrap();
        assert!(
            Manifest::load(&manifest)
                .err()
                .unwrap()
                .to_string()
                .contains("has no codes")
        );
    }

    #[test]
    fn package_digest_binds_exact_terminology_members_and_excludes_unloaded_files() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("package");
        fs::create_dir(&package).unwrap();
        let data = b"test resource";
        let name = "ValueSet-example.json";
        fs::write(package.join(name), data).unwrap();
        let mut expected = Sha256::new();
        expected.update(name);
        expected.update([0]);
        expected.update(Sha256::digest(data));
        let digest = format!("{:x}", expected.finalize());
        verify(dir.path(), &digest).unwrap();
        fs::write(package.join("StructureDefinition-example.json"), "unloaded").unwrap();
        fs::write(package.join("ConceptMap-example.json"), "map").unwrap();
        assert!(verify(dir.path(), &digest).is_err());
        fs::remove_file(package.join("ConceptMap-example.json")).unwrap();
        verify(dir.path(), &digest).unwrap();
        fs::write(package.join("CodeSystem-added.json"), data).unwrap();
        assert!(verify(dir.path(), &digest).is_err());
        fs::remove_file(package.join("CodeSystem-added.json")).unwrap();
        fs::write(package.join(name), "changed content").unwrap();
        assert!(verify(dir.path(), &digest).is_err());
    }

    #[test]
    fn imported_edition_receipt_checks_source_and_output() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("release.db");
        fs::write(&path, b"edition payload").unwrap();
        let source = format!("{:x}", Sha256::digest(b"cache"));
        let digest = format!("{:x}", Sha256::digest(b"edition payload"));
        let receipt =
            json!({"source_sha256": source, "edition": {"path":"release.db", "sha256":digest}});
        fs::write(dir.path().join("edition.json"), receipt.to_string()).unwrap();
        let entry = |digest: String| Input::Imported {
            receipt: "edition.json".into(),
            source_sha256: digest,
        };
        assert_eq!(entry(source.clone()).resolve(dir.path()).unwrap(), path);
        assert!(entry("wrong source".into()).resolve(dir.path()).is_err());
        fs::write(&path, b"changed").unwrap();
        assert!(entry(source).resolve(dir.path()).is_err());
    }

    #[test]
    fn edition_entry_may_assign_the_catalog_id_and_names_beside_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("release.db");
        fs::write(&path, b"edition payload").unwrap();
        let digest = format!("{:x}", Sha256::digest(b"edition payload"));
        let parse = |entry: Value| -> EditionInput { serde_json::from_value(entry).unwrap() };
        let assigned =
            |id: Option<&str>, name: Option<&str>, lookup_name: Option<&str>| EditionOverrides {
                id: id.map(str::to_owned),
                name: name.map(str::to_owned),
                lookup_name: lookup_name.map(str::to_owned),
                named_only: false,
            };
        for (entry, overrides) in [
            (json!("release.db"), assigned(None, None, None)),
            (
                json!({"path":"release.db","sha256":digest}),
                assigned(None, None, None),
            ),
            (
                json!({"path":"release.db","sha256":digest,"id":"x-ndc"}),
                assigned(Some("x-ndc"), None, None),
            ),
            (
                json!({"path":"release.db","sha256":digest,"name":"SCT Intl"}),
                assigned(None, Some("SCT Intl"), None),
            ),
            (
                json!({"path":"release.db","sha256":digest,"id":"x-a","name":"A",
                       "lookup_name":"Edition A"}),
                assigned(Some("x-a"), Some("A"), Some("Edition A")),
            ),
        ] {
            assert_eq!(
                parse(entry).resolve(dir.path()).unwrap(),
                (path.clone(), overrides)
            );
        }
        let wrong = json!({"path":"release.db","sha256":"00","id":"x-ndc"});
        assert!(parse(wrong).resolve(dir.path()).is_err());
        let empty = json!({"path":"release.db","sha256":digest,"name":" "});
        assert!(parse(empty).resolve(dir.path()).is_err());
    }

    #[test]
    fn assigned_logical_id_preserves_canonical_and_original_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("edqm.json");
        let original =
            json!({"resourceType":"CodeSystem","id":"origin","url":"urn:example","version":"1"});
        fs::write(&file, original.to_string()).unwrap();
        let input = ResourceInput::Assigned {
            source: Input::Path("edqm.json".into()),
            id: Some("local-id".into()),
            space: None,
        };
        let mut result = Vec::new();
        let convert = |r| match r {
            Loaded::Parsed(r, _, _) => Ok(Indexed::new(r)),
            Loaded::Stored(index) => Ok(*index),
        };
        input.load(dir.path(), None, &convert, &mut result).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].resource["id"], "local-id");
        assert_eq!(result[0].resource["url"], original["url"]);
        assert_eq!(fs::read_to_string(file).unwrap(), original.to_string());
    }

    #[test]
    fn id_spaces_follow_the_fhirsmith_library_rule() {
        let dir = tempfile::tempdir().unwrap();
        let core = dir.path().join("core/package");
        fs::create_dir_all(&core).unwrap();
        fs::write(
            core.join("package.json"),
            json!({"name":"hl7.fhir.r4.core","version":"4.0.1"}).to_string(),
        )
        .unwrap();
        let plain = |name: &str| ResourceInput::Original(Input::Path(name.into()));
        let spaced = |name: &str, space: &str| ResourceInput::Assigned {
            source: Input::Path(name.into()),
            id: None,
            space: Some(space.into()),
        };
        // a source with a given space takes no number, and a number given as a space
        // is passed over; the core package is always `core`
        let inputs = [
            plain("a.json"),
            plain("core"),
            spaced("b.json", "2"),
            spaced("tho", "tho"),
            plain("c.json"),
        ];
        let spaces = |inputs: &[ResourceInput]| -> Vec<(String, String)> {
            id_spaces(inputs, dir.path()).unwrap()
        };
        let same = |list: &[&str]| -> Vec<(String, String)> {
            list.iter()
                .map(|s| (s.to_string(), s.to_string()))
                .collect()
        };
        assert_eq!(spaces(&inputs), same(&["1", "core", "2", "tho", "3"]));
        // a VSAC snapshot is the first value set source wherever it is listed, and is no
        // code system source (FHIRsmith registers its VSAC provider while code systems load)
        let vsac = ResourceInput::VsacSnapshot {
            vsac_snapshot: "vsac/latest".into(),
            space: None,
        };
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(
            spaces(&[
                plain("a.json"),
                plain("core"),
                plain("c.json"),
                vsac.clone()
            ]),
            [
                pair("1", "2"),
                pair("core", "core"),
                pair("2", "3"),
                pair("1", "1")
            ]
        );
        for reserved in ["core", "x", "a-b", ""] {
            assert!(id_spaces(&[spaced("a.json", reserved)], dir.path()).is_err());
        }
    }

    #[test]
    fn package_store_reloads_mixed_sources_in_the_original_order() {
        use super::*;
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("package");
        fs::create_dir(&package).unwrap();
        let system = |id: &str, display: &str| {
            json!({"resourceType":"CodeSystem", "id":id,
            "url":format!("urn:cs:{id}"), "version":"1", "content":"complete",
            "concept":[{"code":"a", "display":display}]})
        };
        let (a, b, c) = (
            system("a", "Alpha"),
            system("b", "Beta"),
            system("c", "Gamma"),
        );
        let map = json!({"resourceType":"ConceptMap", "id":"map", "url":"urn:map"});
        let bundle = json!({"resourceType":"Bundle", "entry":[
            {"resource":a}, {"resource":map}, {"resource":b}
        ]});
        let value_set = |version: &str| {
            json!({"resourceType":"ValueSet", "id":"v.é",
            "url":"urn:vs", "version":version, "name":"A searchable name", "status":"active",
            "compose":{"include":[{"system":"urn:cs:a", "concept":[{"code":"a"}]}]}})
        };
        let (old, recent) = (value_set("1"), value_set("2"));
        for (name, body) in [
            ("Bundle-mixed.json", &bundle),
            ("CodeSystem-c.json", &c),
            ("ValueSet-old.json", &old),
            ("ValueSet-recent.json", &recent),
        ] {
            fs::write(package.join(name), body.to_string()).unwrap();
        }
        let store = dir.path().join("store");
        let convert = |item| match item {
            Loaded::Parsed(body, _, source) => {
                Indexed::installed_from_file(body, None, None, source.as_ref())
                    .map_err(|e| e.message)
            }
            Loaded::Stored(index) => Ok(*index),
        };
        for _ in 0..2 {
            let mut indexes = Vec::new();
            load_package_with_value_set_store(&package, None, &store, None, &convert, &mut indexes)
                .unwrap();
            assert_eq!(
                indexes
                    .iter()
                    .map(|i| i.resource["url"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                [
                    "urn:cs:a", "urn:map", "urn:cs:b", "urn:cs:c", "urn:vs", "urn:vs"
                ]
            );
            assert_eq!(indexes[0].order(), ["a"]);
            assert_eq!(indexes[2].fact("a").unwrap()["display"], "Beta");
            let bindings = indexes
                .into_iter()
                .enumerate()
                .map(|(i, index)| {
                    (
                        Arc::new(index),
                        Some(IdSpace {
                            space: Arc::from("2"),
                            position: i + 1,
                            vsac: true,
                        }),
                    )
                })
                .collect();
            let catalog = Catalog::load(vec![], vec![])
                .unwrap()
                .bind_resources_in_id_spaces(bindings);
            let catalog = Arc::new(catalog);
            let view = catalog.view(vec![], &Value::Null);
            assert!(view.rest_hits("ValueSet", false, None).is_empty());
            let hits = view.rest_hits("ValueSet", true, Some("urn:vs"));
            assert_eq!(hits.len(), 2);
            assert_eq!(hits[0].id, "2-v.é");
            assert_eq!(hits[0].resource["version"], "2");
            assert_eq!(hits[0].resource["name"], "A searchable name");
            assert!(hits[0].text().contains("urn:cs:a"));
            assert_eq!(
                view.rest_read_identity("ValueSet", "2-v.é").unwrap()["compose"],
                recent["compose"]
            );
        }
    }

    /// Language tags are matched with the registry the server loads (`language_registry`,
    /// `Catalog::register_language_registry`): the IANA registry FHIRsmith ships, so a
    /// grandfathered tag is a language of its own, displayLanguage is checked as written, and
    /// a quality below FHIRsmith's implicit `*` (0.01) is never reached on `$expand`.
    #[test]
    #[ignore = "needs FHIRsmith's lang.dat (FHIRSMITH_LANGUAGE_REGISTRY or the scratch copy)"]
    fn tags_match_with_the_servers_language_registry() {
        use super::*;
        use serde_json::{Value, json};
        use sha2::{Digest, Sha256};
        let registry = std::env::var_os("FHIRSMITH_LANGUAGE_REGISTRY")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap())
                    .join("hobby/.agent-scratch/engine-pr-fixes/cut/tx/data/lang.dat")
            });
        let digest = |path: &Path| format!("{:x}", Sha256::digest(fs::read(path).unwrap()));
        let dir = tempfile::tempdir().unwrap();
        let system = "urn:test:manifest-tags";
        let cs = dir.path().join("cs.json");
        fs::write(
            &cs,
            json!({"resourceType":"CodeSystem","url":system,"version":"1","status":"active",
                "content":"complete","language":"en","concept":[{"code":"a","display":"Alpha",
                "designation":[{"language":"i-klingon","value":"A klingon"},
                    {"language":"zh-Hant","value":"A zh"},{"language":"de-CH","value":"A de-CH"},
                    {"language":"fr","value":"A fr"}]}]})
            .to_string(),
        )
        .unwrap();
        let manifest = dir.path().join("manifest.json");
        fs::write(
            &manifest,
            json!({"session_db":":memory:",
                "language_registry":{"path":registry,"sha256":digest(&registry)},
                "resources":[{"path":cs,"sha256":digest(&cs)}]})
            .to_string(),
        )
        .unwrap();
        let (_, catalogs) = Manifest::load(&manifest).unwrap();
        let catalog = &catalogs[1];
        let expand = |language: &str| -> Result<Value, String> {
            let p = json!({"resourceType":"Parameters","parameter":[
                {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                    "compose":{"include":[{"system":system}]}}},
                {"name":"displayLanguage","valueCode":language}]});
            crate::engine::execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p)
                .map(|v| v["expansion"]["contains"][0]["display"].clone())
                .map_err(|e| e.message)
        };
        assert_eq!(expand("i-klingon").unwrap(), "A klingon");
        // i-default is a grandfathered tag of its own, not the language `i`
        assert_eq!(expand("i-default").unwrap(), "Alpha");
        // zh-min-nan is a grandfathered tag, not zh
        assert_eq!(expand("zh-min-nan").unwrap(), "Alpha");
        assert_eq!(expand("zh-TW").unwrap(), "A zh");
        assert_eq!(expand("de-CH").unwrap(), "A de-CH");
        assert_eq!(
            expand("de-ch").unwrap_err(),
            "Invalid displayLanguage: 'de-ch'"
        );
        // the implicit `*` at 0.01 comes before fr at 0.001: the code system's display
        assert_eq!(expand("de;q=0.000,fr;q=0.001").unwrap(), "Alpha");
        assert_eq!(expand("de;q=0.000,fr;q=0.02").unwrap(), "A fr");
        assert!(
            catalog
                .readable_http_languages("x-custom, i-klingon")
                .is_none()
        );
        // (an entry the parser refuses is left out; with none read, the system default)
        assert_eq!(
            catalog.readable_http_languages("en-a, de;q=0.5").unwrap(),
            "de;q=0.5"
        );
        assert_eq!(catalog.readable_http_languages("en-a").unwrap(), "en-US");
    }

    #[test]
    fn ignored_code_systems_are_excluded_from_binding() {
        use super::*;
        use serde_json::json;
        use sha2::{Digest, Sha256};

        let dir = tempfile::tempdir().unwrap();
        let write_cs = |name: &str, url: &str, version: &str| {
            let path = dir.path().join(name);
            fs::write(
                &path,
                json!({
                    "resourceType": "CodeSystem",
                    "id": name.trim_end_matches(".json"),
                    "url": url,
                    "version": version,
                    "status": "active",
                    "content": "complete",
                    "concept": [{"code": "a", "display": "Alpha"}]
                })
                .to_string(),
            )
            .unwrap();
            let digest = format!("{:x}", Sha256::digest(fs::read(&path).unwrap()));
            json!({"path": path, "sha256": digest})
        };
        let cs_keep = write_cs("keep.json", "urn:example:iso", "2018");
        let cs_drop_ver = write_cs("drop-ver.json", "urn:example:iso", "20210120");
        let cs_drop_all = write_cs("drop-all.json", "urn:example:gone", "1.0");
        let manifest = dir.path().join("manifest.json");
        fs::write(
            &manifest,
            json!({
                "session_db": ":memory:",
                "ignored": ["urn:example:iso#20210120", "urn:example:gone"],
                "resources": [cs_keep, cs_drop_ver, cs_drop_all]
            })
            .to_string(),
        )
        .unwrap();
        let (_, catalogs) = Manifest::load(&manifest).unwrap();
        let catalog = &catalogs[1];
        let view = catalog.view(vec![], &serde_json::Value::Null);
        let hits = view.rest_hits("CodeSystem", true, Some("urn:example:iso"));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].resource["version"], "2018");
        assert!(
            view.rest_hits("CodeSystem", true, Some("urn:example:gone"))
                .is_empty()
        );
    }

    #[test]
    fn package_files_discovers_non_prefixed_terminology_resources_from_index() {
        use super::*;
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let pkg = dir.path().join("fhir.tx.support#1.0.5");
        let sub = pkg.join("package");
        fs::create_dir_all(&sub).unwrap();
        fs::write(
            sub.join("package.json"),
            json!({"name": "fhir.tx.support", "version": "1.0.5"}).to_string(),
        )
        .unwrap();

        let tz = json!({
            "resourceType": "CodeSystem",
            "id": "time-zones",
            "url": "https://www.iana.org/time-zones",
            "version": "20210124",
            "status": "active",
            "content": "complete",
            "concept": [{"code": "Etc/UTC", "display": "Etc/UTC"}]
        });
        let prefixed = json!({
            "resourceType": "CodeSystem",
            "id": "prefixed",
            "url": "urn:example:prefixed",
            "version": "1",
            "status": "active",
            "content": "complete",
            "concept": [{"code": "a", "display": "Alpha"}]
        });
        let vs = json!({
            "resourceType": "ValueSet",
            "id": "custom-vs",
            "url": "urn:example:vs",
            "version": "1",
            "status": "active",
            "compose": {"include": [{"system": "https://www.iana.org/time-zones"}]}
        });
        let cm = json!({
            "resourceType": "ConceptMap",
            "id": "custom-cm",
            "url": "urn:example:cm",
            "version": "1",
            "status": "active"
        });
        let bundle = json!({"resourceType": "Bundle", "entry": []});
        let ig = json!({"resourceType": "ImplementationGuide", "id": "ig"});
        let unlisted = json!({"resourceType": "CodeSystem", "id": "unlisted", "url": "urn:example:unlisted"});

        for (name, body) in [
            ("time-zones.json", &tz),
            ("CodeSystem-prefixed.json", &prefixed),
            ("custom-vs.json", &vs),
            ("custom-cm.json", &cm),
            ("Bundle-mixed.json", &bundle),
            ("ImplementationGuide-ig.json", &ig),
            ("unlisted.json", &unlisted),
        ] {
            fs::write(sub.join(name), body.to_string()).unwrap();
        }
        fs::write(
            sub.join(".index.json"),
            json!({
                "index-version": 2,
                "files": [
                    {"filename": "time-zones.json", "resourceType": "CodeSystem"},
                    {"filename": "CodeSystem-prefixed.json", "resourceType": "CodeSystem"},
                    {"filename": "custom-vs.json", "resourceType": "ValueSet"},
                    {"filename": "custom-cm.json", "resourceType": "ConceptMap"},
                    {"filename": "ImplementationGuide-ig.json", "resourceType": "ImplementationGuide"},
                    {"filename": "missing-on-disk.json", "resourceType": "CodeSystem"},
                    {"filename": "../escape.json", "resourceType": "CodeSystem"}
                ]
            })
            .to_string(),
        )
        .unwrap();

        let names = |p: &Path| -> Vec<String> {
            package_files(p)
                .unwrap()
                .into_iter()
                .map(|f| file_name(&f).to_owned())
                .collect()
        };
        assert_eq!(
            names(&pkg),
            vec![
                "Bundle-mixed.json",
                "CodeSystem-prefixed.json",
                "custom-cm.json",
                "custom-vs.json",
                "time-zones.json",
            ]
        );

        let manifest = dir.path().join("manifest.json");
        fs::write(
            &manifest,
            json!({"session_db": ":memory:", "resources": [pkg]}).to_string(),
        )
        .unwrap();
        let (_, catalogs) = Manifest::load(&manifest).unwrap();
        let view = catalogs[1].view(vec![], &Value::Null);
        let tz_hits = view.rest_hits("CodeSystem", true, Some("https://www.iana.org/time-zones"));
        assert_eq!(tz_hits.len(), 1);
        assert_eq!(tz_hits[0].resource["version"], "20210124");
        assert_eq!(
            view.rest_hits("ValueSet", true, Some("urn:example:vs")).len(),
            1
        );
        assert_eq!(
            view.rest_hits("ConceptMap", true, Some("urn:example:cm")).len(),
            1
        );

        // Verify package_store cold build + warm reload also preserve non-prefixed resources.
        let store = dir.path().join("store");
        let convert = |item| match item {
            Loaded::Parsed(body, _, source) => {
                Indexed::installed_from_file(body, None, None, source.as_ref())
                    .map_err(|e| e.message)
            }
            Loaded::Stored(index) => Ok(*index),
        };
        for _ in 0..2 {
            let mut indexes = Vec::new();
            load_package_with_value_set_store(&pkg, None, &store, None, &convert, &mut indexes)
                .unwrap();
            assert_eq!(
                indexes
                    .iter()
                    .map(|i| i.resource["url"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                [
                    "urn:example:prefixed",
                    "urn:example:cm",
                    "urn:example:vs",
                    "https://www.iana.org/time-zones",
                ]
            );
        }

        // Without .index.json, package_files falls back cleanly to the filename-prefix scan.
        fs::remove_file(sub.join(".index.json")).unwrap();
        assert_eq!(
            names(&pkg),
            vec!["Bundle-mixed.json", "CodeSystem-prefixed.json"]
        );
    }

    #[test]
    fn empty_release_resources_still_apply_installed_edition_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let make_sct = |name: &str, version: &str, code: &str| {
            let path = dir.path().join(name);
            let db = crate::edition::test_file::create(
                &path,
                "http://snomed.info/sct",
                1,
                1,
                |_| code.to_owned(),
                |_| None,
                &[],
            );
            db.execute("UPDATE code_system SET version=?1 WHERE served=1", [version])
                .unwrap();
            drop(db);
            path
        };
        // List the test edition first so an unconfigured release would pick it by order.
        let test_ver = "http://snomed.info/xsct/31000003106/version/20250909";
        let intl_ver = "http://snomed.info/sct/900000000000207008/version/20260701";
        let test_ed = make_sct("sct-test.db", test_ver, "39607008");
        let intl_ed = make_sct("sct-intl.db", intl_ver, "254637007");

        let r4_cs = dir.path().join("CodeSystem-r4-only.json");
        fs::write(
            &r4_cs,
            json!({
                "resourceType": "CodeSystem",
                "id": "r4-only",
                "url": "urn:example:r4-only",
                "version": "2018",
                "status": "active",
                "content": "complete",
                "concept": [{"code": "a"}]
            })
            .to_string(),
        )
        .unwrap();

        let manifest = dir.path().join("manifest.json");
        fs::write(
            &manifest,
            json!({
                "session_db": ":memory:",
                "editions": [test_ed, intl_ed],
                "resources": [r4_cs],
                "default_code_system_versions": {
                    "http://snomed.info/sct": intl_ver,
                    "urn:example:r4-only": "2018"
                }
            })
            .to_string(),
        )
        .unwrap();

        let (_, catalogs) = Manifest::load(&manifest).unwrap();
        // R3 (0), R4 (1), R5 (2), R6 (3) must all resolve unversioned SNOMED to the configured
        // International edition even when r3_resources / r5_resources / r6_resources are empty.
        for (idx, label) in [(0, "r3"), (1, "r4"), (2, "r5"), (3, "r6")] {
            let view = catalogs[idx].view(vec![], &Value::Null);
            let chosen = view.version("http://snomed.info/sct", None).unwrap();
            assert_eq!(chosen, intl_ver, "release {label} picked wrong SNOMED default");
        }
    }
}
