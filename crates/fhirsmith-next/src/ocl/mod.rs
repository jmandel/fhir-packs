//! Open Concept Lab (OCL) terminology provider (`tx/ocl/`).
//!
//! Integrates [Open Concept Lab (OCL)](https://openconceptlab.org/) as an opt-in remote
//! terminology provider alongside local packages and editions.
//!
//! Disabled by default (`Manifest.ocl == None`) so offline, replay, and official gate runs
//! produce zero network traffic.
//!
//! Supports both:
//! - **OCL FHIR API** (`/CodeSystem`, `/ValueSet`, `/CodeSystem/$lookup`,
//!   `/CodeSystem/$validate-code`, `/ValueSet/$expand`)
//! - **OCL v2 REST API** (matching upstream FHIRsmith `tx/ocl/`: `/sources/`,
//!   `/orgs/{org}/sources/`, `/collections/`, `/orgs/{org}/collections/`,
//!   `POST /$resolveReference/`, org-only + fail-closed `public_access` gating,
//!   paginated `{concepts_url}` fetching, and OCL concept/designation/extras mapping)
//!
//! All outbound HTTP uses manual redirect handling (`Policy::none()`), strict SSRF
//! validation on every hop (blocking loopback/private/link-local/CGNAT/IPv6-mapped IPs
//! unless `allow_private_addresses = true`), cross-origin `Authorization` stripping,
//! streaming response-size caps (`max_response_bytes`, default 16 MiB), and bounded
//! LRU+TTL caches.

mod cold_cache;
mod fhir_api;
mod mapping;
mod rest_api;

#[cfg(test)]
mod tests;

pub use crate::outbound::{check_ssrf_url, is_non_public_ip};
pub use mapping::{
    format_auth_header, is_ocl_org_repo_path, is_org_owned, is_public_access,
    is_safe_relative_ocl_path, ocl_collection_to_valueset, ocl_concept_to_fhir_concept,
    ocl_source_to_codesystem,
};

use crate::TxError;
use crate::cache::{ByteBoundedTtlLru, SingleFlight};
use crate::fact::Fact;
use crate::indexed::Indexed;
use crate::outbound::{
    self, GuardedDnsResolver, OutboundError, SendOptions, UrlOrigin, lock_unpoison,
};
use cold_cache::ColdCacheDb;
use mapping::extract_error_detail;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;
use std::hash::Hash;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Extension URL placed on CodeSystem resources materialized from OCL sources
/// (matches upstream `tx/ocl/shared/constants.cjs`).
pub const OCL_CODESYSTEM_MARKER_EXTENSION: &str =
    "http://fhir.org/FHIRsmith/StructureDefinition/ocl-codesystem";

/// Default maximum HTTP response body size (16 MiB).
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
/// Default memory budget per large-resource OCL LRU cache (`code_systems`, `value_sets`, `expansions`).
pub const DEFAULT_MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;
const HARD_MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const MIN_RESPONSE_BYTES: usize = 1024;

/// Which OCL HTTP API protocol to use when talking to an OCL server.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ApiMode {
    /// Try OCL's FHIR API first (`/CodeSystem`, `/ValueSet`, `$lookup`, `$expand`,
    /// `$validate-code`) and fall back seamlessly to OCL's v2 REST API (`/sources/`,
    /// `/collections/`, `/orgs/{org}/...`) when FHIR endpoints are absent.
    #[default]
    Auto,
    /// Use OCL's FHIR API endpoints only.
    Fhir,
    /// Use OCL's v2 REST API endpoints only (matching upstream `tx/ocl/`).
    Rest,
}

/// Configuration for a single OCL server instance.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    /// Base URL of the OCL server (e.g. `https://api.openconceptlab.org` or
    /// `https://fhir.openconceptlab.org`).
    #[serde(alias = "baseUrl")]
    pub base_url: String,
    /// Optional single organization ID filter (e.g. `"CIEL"`).
    pub org: Option<String>,
    /// Optional list of organization IDs to include.
    pub orgs: Vec<String>,
    /// Optional list of source IDs / short_codes / canonical URLs to include.
    pub sources: Vec<String>,
    /// Optional list of collection IDs / short_codes / canonical URLs to include.
    pub collections: Vec<String>,
    /// Optional OCL API token (sent as `Authorization: Token <value>` unless already
    /// prefixed with `Token ` or `Bearer `).
    #[serde(alias = "apiToken", alias = "token")]
    pub api_token: Option<String>,
    /// Optional environment variable name holding the OCL API token.
    #[serde(alias = "apiTokenEnv", alias = "tokenEnv")]
    pub api_token_env: Option<String>,
    /// Optional per-server API mode override (`auto`, `fhir`, or `rest`).
    #[serde(alias = "apiMode")]
    pub api_mode: Option<ApiMode>,
    /// Optional per-server request timeout override (milliseconds).
    #[serde(alias = "timeoutMs")]
    pub timeout_ms: Option<u64>,
}

/// Manifest configuration for the Open Concept Lab (OCL) terminology provider.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Whether OCL integration is enabled. Defaults to `true` when an `ocl` block is
    /// present in the manifest; omit `ocl` (or set `enabled: false`) to keep it off.
    #[serde(alias = "use")]
    pub enabled: bool,
    /// Convenience single-server base URL (used when `servers` is empty or in addition to it).
    #[serde(alias = "baseUrl")]
    pub base_url: Option<String>,
    /// Optional single organization ID filter for `base_url`.
    pub org: Option<String>,
    /// Optional organization ID filters for `base_url`.
    pub orgs: Vec<String>,
    /// Optional source filters (id, short_code, name, or canonical URL) for `base_url`.
    pub sources: Vec<String>,
    /// Optional collection filters (id, short_code, name, or canonical URL) for `base_url`.
    pub collections: Vec<String>,
    /// Optional OCL API token for `base_url`.
    #[serde(alias = "apiToken", alias = "token")]
    pub api_token: Option<String>,
    /// Optional environment variable name holding the OCL API token for `base_url`.
    #[serde(alias = "apiTokenEnv", alias = "tokenEnv")]
    pub api_token_env: Option<String>,
    /// Additional OCL server definitions.
    pub servers: Vec<ServerConfig>,
    /// Default API mode (`auto`, `fhir`, or `rest`).
    #[serde(alias = "apiMode")]
    pub api_mode: ApiMode,
    /// Enforce org-only policy on OCL REST repos (`/orgs/<org>/...`, excluding `/users/...`).
    #[serde(alias = "orgOnly")]
    pub org_only: bool,
    /// Enforce public-only policy on OCL REST repos (`public_access` in `View | Edit`,
    /// fail-closed so private repos accessible to the token are never surfaced).
    #[serde(alias = "publicOnly")]
    pub public_only: bool,
    /// Cache TTL in seconds for fetched CodeSystems, ValueSets, concepts, and operations.
    #[serde(alias = "cacheTtlSecs")]
    pub cache_ttl_secs: u64,
    /// Negative-cache / retry TTL in seconds for not-found responses.
    #[serde(alias = "retrySecs")]
    pub retry_secs: u64,
    /// Default per-request HTTP timeout in milliseconds (`1..=300_000`).
    #[serde(alias = "timeoutMs")]
    pub timeout_ms: u64,
    /// Maximum entries per bounded in-memory LRU cache.
    #[serde(alias = "maxCacheEntries")]
    pub max_cache_entries: usize,
    /// Hard streaming cap on HTTP response body size in bytes (default 16 MiB).
    #[serde(alias = "maxResponseBytes")]
    pub max_response_bytes: usize,
    /// Maximum pages fetched during paginated discovery or concept sync.
    #[serde(alias = "maxPages")]
    pub max_pages: usize,
    /// Page size for paginated OCL requests (`1..=1000`).
    #[serde(alias = "pageSize")]
    pub page_size: usize,
    /// Allow connecting to private/loopback IP addresses (`false` by default; `true` for
    /// local integration tests or private intranet OCL deployments).
    #[serde(alias = "allowPrivateAddresses")]
    pub allow_private_addresses: bool,
    /// Optional SQLite cold-cache file path for persisting fetched OCL resources across restarts.
    #[serde(alias = "cacheDb")]
    pub cache_db: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            base_url: None,
            org: None,
            orgs: Vec::new(),
            sources: Vec::new(),
            collections: Vec::new(),
            api_token: None,
            api_token_env: None,
            servers: Vec::new(),
            api_mode: ApiMode::Auto,
            org_only: true,
            public_only: true,
            cache_ttl_secs: 3600,
            retry_secs: 300,
            timeout_ms: 30_000,
            max_cache_entries: 2_000,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            max_pages: 100,
            page_size: 100,
            allow_private_addresses: false,
            cache_db: None,
        }
    }
}

impl Config {
    /// Collect all configured servers (combining top-level `base_url` shorthand with `servers`).
    pub fn effective_servers(&self) -> Vec<ServerConfig> {
        let mut out = Vec::new();
        if let Some(base_url) = self.base_url.as_deref().filter(|s| !s.trim().is_empty()) {
            out.push(ServerConfig {
                base_url: base_url.trim().to_owned(),
                org: self.org.clone(),
                orgs: self.orgs.clone(),
                sources: self.sources.clone(),
                collections: self.collections.clone(),
                api_token: self.api_token.clone(),
                api_token_env: self.api_token_env.clone(),
                api_mode: Some(self.api_mode),
                timeout_ms: Some(self.timeout_ms),
            });
        }
        out.extend(self.servers.iter().cloned());
        out
    }

    /// Validate manifest configuration before constructing an [`OclProvider`].
    pub fn validate(&self) -> Result<(), TxError> {
        let fail = |why: &str| TxError::new(400, "invalid", format!("ocl: {why}"));
        if !self.enabled {
            return Ok(());
        }
        let servers = self.effective_servers();
        if servers.is_empty() {
            return Err(fail(
                "at least one OCL server must be configured via base_url or servers",
            ));
        }
        if self.timeout_ms == 0 || self.timeout_ms > 300_000 {
            return Err(fail("timeout_ms must be between 1 and 300000"));
        }
        if self.max_cache_entries == 0 {
            return Err(fail("max_cache_entries must be positive"));
        }
        if self.max_response_bytes < MIN_RESPONSE_BYTES
            || self.max_response_bytes > HARD_MAX_RESPONSE_BYTES
        {
            return Err(fail(&format!(
                "max_response_bytes must be between {MIN_RESPONSE_BYTES} and {HARD_MAX_RESPONSE_BYTES}"
            )));
        }
        if self.page_size == 0 || self.page_size > 1000 {
            return Err(fail("page_size must be between 1 and 1000"));
        }
        if self.max_pages == 0 || self.max_pages > 10_000 {
            return Err(fail("max_pages must be between 1 and 10000"));
        }
        for (idx, srv) in servers.iter().enumerate() {
            let u = Url::parse(&srv.base_url).map_err(|_| {
                fail(&format!(
                    "servers[{idx}].base_url must be a valid http(s) URL"
                ))
            })?;
            if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() {
                return Err(fail(&format!(
                    "servers[{idx}].base_url must be an http(s) URL with a host"
                )));
            }
            if !u.username().is_empty() || u.password().is_some() {
                return Err(fail(&format!(
                    "servers[{idx}].base_url must not contain embedded credentials; use api_token or api_token_env"
                )));
            }
            if let Some(t) = srv.timeout_ms
                && (t == 0 || t > 300_000)
            {
                return Err(fail(&format!(
                    "servers[{idx}].timeout_ms must be between 1 and 300000"
                )));
            }
            if srv.orgs.iter().any(|o| o.trim().is_empty())
                || srv.sources.iter().any(|s| s.trim().is_empty())
                || srv.collections.iter().any(|c| c.trim().is_empty())
            {
                return Err(fail(&format!(
                    "servers[{idx}] orgs/sources/collections filters must not contain empty values"
                )));
            }
            if let Some(env_name) = srv.api_token_env.as_deref()
                && env_name.trim().is_empty()
            {
                return Err(fail(&format!(
                    "servers[{idx}].api_token_env must not be empty"
                )));
            }
        }
        Ok(())
    }
}

/// Handle for an OCL CodeSystem that is served via remote `$lookup`/`$validate-code`
/// (e.g., an OCL FHIR server exposing `content: "not-present"` CodeSystems).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OclRemoteCs {
    pub server_idx: usize,
    pub system: String,
    pub version: Option<String>,
    pub concepts_url: Option<String>,
}

/// Resolution result for an OCL CodeSystem.
#[derive(Clone)]
pub enum OclCodeSystem {
    /// Fully materialized (or fragment) FHIR `CodeSystem` indexed in memory.
    Indexed(Arc<Indexed>),
    /// Metadata-only CodeSystem backed by remote OCL `$lookup`/`$validate-code` (or OCL REST
    /// single-concept endpoint).
    Remote {
        meta: Arc<Indexed>,
        handle: OclRemoteCs,
    },
}

/// Result of remote OCL `$validate-code`.
#[derive(Clone, Debug)]
pub struct OclValidateOutcome {
    pub result: bool,
    pub display: Option<String>,
    pub message: Option<String>,
    pub inactive: bool,
}

/// Snapshot of in-memory cache sizes for observability and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub code_systems: usize,
    pub value_sets: usize,
    pub concepts: usize,
    pub validates: usize,
    pub expansions: usize,
    pub public_access: usize,
    pub resolved_refs: usize,
}

/// Runtime server configuration after validation and token resolution.
struct ResolvedServer {
    base_url: String,
    origin: UrlOrigin,
    orgs: Vec<String>,
    sources: Vec<String>,
    collections: Vec<String>,
    auth_header: Option<HeaderValue>,
    api_mode: ApiMode,
    timeout: Duration,
}

#[derive(Clone)]
struct DiscoveredSource {
    server_idx: usize,
    canonical_url: String,
    version: Option<String>,
    concepts_url: Option<String>,
    cs_json: Value,
}

#[derive(Clone)]
struct DiscoveredCollection {
    server_idx: usize,
    canonical_url: String,
    version: Option<String>,
    concepts_url: Option<String>,
    expansion_url: Option<String>,
    preferred_source: Option<String>,
    owner: Option<String>,
    vs_json: Value,
}

#[derive(Clone, Debug)]
struct ResolvedRef {
    version: Option<String>,
}

struct HttpAnswer {
    status: u16,
    json: Option<Value>,
}

fn outbound_err_to_tx(err: OutboundError) -> TxError {
    match err {
        OutboundError::Ssrf(msg) => {
            TxError::new(502, "forbidden", format!("OCL SSRF blocked: {msg}"))
        }
        OutboundError::Timeout(msg) => {
            TxError::new(504, "timeout", format!("OCL request timed out: {msg}"))
        }
        OutboundError::TooLarge(msg) => {
            TxError::new(502, "too-costly", format!("OCL response too large: {msg}"))
        }
        OutboundError::Redirect(msg) | OutboundError::Network(msg) => {
            TxError::new(502, "transient", format!("OCL transport error: {msg}"))
        }
    }
}

fn cs_approx_bytes(cs: &Option<OclCodeSystem>) -> usize {
    match cs {
        Some(OclCodeSystem::Indexed(idx)) => {
            crate::packed::value_bytes(&idx.resource).saturating_add(128)
        }
        Some(OclCodeSystem::Remote { meta, .. }) => {
            crate::packed::value_bytes(&meta.resource).saturating_add(256)
        }
        None => 64,
    }
}

fn vs_approx_bytes(vs: &Option<Arc<Indexed>>) -> usize {
    match vs {
        Some(idx) => crate::packed::value_bytes(&idx.resource).saturating_add(128),
        None => 64,
    }
}

type ResourceKey = (String, Option<String>);
type ConceptKey = (usize, String, Option<String>, String);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ValidateKey {
    server_idx: usize,
    system: String,
    version: Option<String>,
    code: String,
    display: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ExpandKey {
    url: String,
    version: Option<String>,
    filter: Option<String>,
    offset: Option<usize>,
    count: Option<usize>,
}

/// Parameters for a direct OCL FHIR `/ValueSet/$expand` call.
#[derive(Clone, Debug, Default)]
pub struct ExpandParams<'a> {
    pub url: &'a str,
    pub version: Option<&'a str>,
    pub filter: Option<&'a str>,
    pub offset: Option<usize>,
    pub count: Option<usize>,
}

struct SharedState {
    servers: Vec<ResolvedServer>,
    org_only: bool,
    public_only: bool,
    cache_ttl: Duration,
    retry_ttl: Duration,
    max_response_bytes: usize,
    max_pages: usize,
    page_size: usize,
    allow_private_addresses: bool,
    client: Client,
    cold_db: Option<Arc<ColdCacheDb>>,
    cache_gen: AtomicU64,

    // Bounded O(1) LRU+TTL caches (32 MiB byte budget on large resource caches)
    code_systems: Mutex<ByteBoundedTtlLru<ResourceKey, Option<OclCodeSystem>>>,
    value_sets: Mutex<ByteBoundedTtlLru<ResourceKey, Option<Arc<Indexed>>>>,
    concepts: Mutex<ByteBoundedTtlLru<ConceptKey, Option<Fact>>>,
    validates: Mutex<ByteBoundedTtlLru<ValidateKey, Option<OclValidateOutcome>>>,
    expansions: Mutex<ByteBoundedTtlLru<ExpandKey, Option<Value>>>,
    discovered_cs: Mutex<Option<(Vec<Arc<Indexed>>, Instant)>>,
    discovered_vs: Mutex<Option<(Vec<Arc<Indexed>>, Instant)>>,
    discover_cs_flight: tokio::sync::Mutex<()>,
    discover_vs_flight: tokio::sync::Mutex<()>,
    rest_sources: Mutex<Option<(Vec<DiscoveredSource>, Instant)>>,
    rest_collections: Mutex<Option<(Vec<DiscoveredCollection>, Instant)>>,
    rest_sources_flight: tokio::sync::Mutex<()>,
    rest_collections_flight: tokio::sync::Mutex<()>,
    public_access: Mutex<ByteBoundedTtlLru<(usize, String), bool>>,
    resolved_refs: Mutex<ByteBoundedTtlLru<(usize, String), Option<ResolvedRef>>>,
    source_canonicals: Mutex<ByteBoundedTtlLru<(usize, String, String), Option<String>>>,

    // Cancel-safe SingleFlight coalescers on cold fetches
    sf_code_systems: SingleFlight<ResourceKey, Result<Option<OclCodeSystem>, TxError>>,
    sf_value_sets: SingleFlight<ResourceKey, Result<Option<Arc<Indexed>>, TxError>>,
    sf_concepts: SingleFlight<ConceptKey, Result<Option<Fact>, TxError>>,
    sf_validates: SingleFlight<ValidateKey, Result<Option<OclValidateOutcome>, TxError>>,
    sf_expansions: SingleFlight<ExpandKey, Result<Option<Value>, TxError>>,
}

/// Open Concept Lab (OCL) terminology provider with bounded O(1) LRU+TTL caching, SSRF protection,
/// streaming response-size caps, and shared lazy async I/O runtime.
pub struct OclProvider {
    state: Arc<SharedState>,
}

impl OclProvider {
    /// Construct a new [`OclProvider`] from validated manifest [`Config`].
    pub fn new(config: Config) -> Result<Self, TxError> {
        config.validate()?;
        let effective = config.effective_servers();
        let mut servers = Vec::with_capacity(effective.len());
        for srv in effective {
            let base_url = srv.base_url.trim().trim_end_matches('/').to_owned();
            let parsed = Url::parse(&base_url)
                .map_err(|e| TxError::new(400, "invalid", format!("ocl: invalid base_url: {e}")))?;
            let origin = UrlOrigin::try_from_url(&parsed).ok_or_else(|| {
                TxError::new(400, "invalid", "ocl: base_url must have valid origin")
            })?;

            let mut orgs: Vec<String> = srv
                .orgs
                .into_iter()
                .map(|o| o.trim().to_owned())
                .filter(|o| !o.is_empty())
                .collect();
            if let Some(org) = srv.org.as_deref().map(str::trim).filter(|o| !o.is_empty())
                && !orgs.iter().any(|o| o.eq_ignore_ascii_case(org))
            {
                orgs.insert(0, org.to_owned());
            }

            let raw_token = srv.api_token.clone().or_else(|| {
                srv.api_token_env
                    .as_deref()
                    .and_then(|env_name| std::env::var(env_name).ok())
            });
            let auth_header = match raw_token.as_deref().and_then(format_auth_header) {
                Some(h) => Some(HeaderValue::from_str(&h).map_err(|_| {
                    TxError::new(
                        400,
                        "invalid",
                        "ocl: api_token contains invalid HTTP header characters",
                    )
                })?),
                None => None,
            };

            servers.push(ResolvedServer {
                base_url,
                origin,
                orgs,
                sources: srv
                    .sources
                    .into_iter()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect(),
                collections: srv
                    .collections
                    .into_iter()
                    .map(|c| c.trim().to_owned())
                    .filter(|c| !c.is_empty())
                    .collect(),
                auth_header,
                api_mode: srv.api_mode.unwrap_or(config.api_mode),
                timeout: Duration::from_millis(srv.timeout_ms.unwrap_or(config.timeout_ms)),
            });
        }

        let client = Client::builder()
            .user_agent("FHIRsmith-OCL-Provider/1.0")
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .dns_resolver(Arc::new(GuardedDnsResolver::new(
                config.allow_private_addresses,
            )))
            .pool_max_idle_per_host(8)
            .build()
            .map_err(|e| {
                TxError::new(
                    503,
                    "transient",
                    format!("Cannot initialize OCL HTTP client: {e}"),
                )
            })?;

        let cold_db = config
            .cache_db
            .as_deref()
            .and_then(|p| ColdCacheDb::open(p, config.cache_ttl_secs))
            .map(Arc::new);

        let cap = config.max_cache_entries;
        let state = Arc::new(SharedState {
            servers,
            org_only: config.org_only,
            public_only: config.public_only,
            cache_ttl: Duration::from_secs(config.cache_ttl_secs),
            retry_ttl: Duration::from_secs(config.retry_secs),
            max_response_bytes: config.max_response_bytes,
            max_pages: config.max_pages,
            page_size: config.page_size,
            allow_private_addresses: config.allow_private_addresses,
            client,
            cold_db,
            cache_gen: AtomicU64::new(0),
            code_systems: Mutex::new(ByteBoundedTtlLru::new(cap, DEFAULT_MAX_CACHE_BYTES)),
            value_sets: Mutex::new(ByteBoundedTtlLru::new(cap, DEFAULT_MAX_CACHE_BYTES)),
            concepts: Mutex::new(ByteBoundedTtlLru::entry_bounded(cap)),
            validates: Mutex::new(ByteBoundedTtlLru::entry_bounded(cap)),
            expansions: Mutex::new(ByteBoundedTtlLru::new(cap, DEFAULT_MAX_CACHE_BYTES)),
            discovered_cs: Mutex::new(None),
            discovered_vs: Mutex::new(None),
            discover_cs_flight: tokio::sync::Mutex::new(()),
            discover_vs_flight: tokio::sync::Mutex::new(()),
            rest_sources: Mutex::new(None),
            rest_collections: Mutex::new(None),
            rest_sources_flight: tokio::sync::Mutex::new(()),
            rest_collections_flight: tokio::sync::Mutex::new(()),
            public_access: Mutex::new(ByteBoundedTtlLru::entry_bounded(cap.max(512))),
            resolved_refs: Mutex::new(ByteBoundedTtlLru::entry_bounded(cap.max(512))),
            source_canonicals: Mutex::new(ByteBoundedTtlLru::entry_bounded(cap.max(512))),
            sf_code_systems: SingleFlight::new(),
            sf_value_sets: SingleFlight::new(),
            sf_concepts: SingleFlight::new(),
            sf_validates: SingleFlight::new(),
            sf_expansions: SingleFlight::new(),
        });

        Ok(Self { state })
    }

    /// Configured OCL server base URLs.
    pub fn server_urls(&self) -> Vec<&str> {
        self.state
            .servers
            .iter()
            .map(|s| s.base_url.as_str())
            .collect()
    }

    /// Snapshot of current cache entry counts.
    pub fn cache_stats(&self) -> CacheStats {
        CacheStats {
            code_systems: lock_unpoison(&self.state.code_systems).len(),
            value_sets: lock_unpoison(&self.state.value_sets).len(),
            concepts: lock_unpoison(&self.state.concepts).len(),
            validates: lock_unpoison(&self.state.validates).len(),
            expansions: lock_unpoison(&self.state.expansions).len(),
            public_access: lock_unpoison(&self.state.public_access).len(),
            resolved_refs: lock_unpoison(&self.state.resolved_refs).len(),
        }
    }

    /// Whether `url` is positively cached as a CodeSystem in this provider.
    pub fn has_cached_code_system(&self, url: &str) -> bool {
        let now = Instant::now();
        let guard = lock_unpoison(&self.state.code_systems);
        guard
            .iter_live(now)
            .any(|((u, _), val)| u == url && val.is_some())
    }

    /// Whether `url` is positively cached as a ValueSet in this provider.
    pub fn has_cached_value_set(&self, url: &str) -> bool {
        let now = Instant::now();
        let guard = lock_unpoison(&self.state.value_sets);
        guard
            .iter_live(now)
            .any(|((u, _), val)| u == url && val.is_some())
    }

    /// Clear all in-memory OCL caches.
    pub fn clear_caches(&self) {
        self.state.cache_gen.fetch_add(1, Ordering::AcqRel);
        lock_unpoison(&self.state.code_systems).clear();
        lock_unpoison(&self.state.value_sets).clear();
        lock_unpoison(&self.state.concepts).clear();
        lock_unpoison(&self.state.validates).clear();
        lock_unpoison(&self.state.expansions).clear();
        *lock_unpoison(&self.state.discovered_cs) = None;
        *lock_unpoison(&self.state.discovered_vs) = None;
        *lock_unpoison(&self.state.rest_sources) = None;
        *lock_unpoison(&self.state.rest_collections) = None;
        lock_unpoison(&self.state.public_access).clear();
        lock_unpoison(&self.state.resolved_refs).clear();
        lock_unpoison(&self.state.source_canonicals).clear();
    }

    /// Run an async OCL operation on the shared outbound runtime while honouring request
    /// cancellation and deadlines.
    fn run_sync<T, F>(
        &self,
        fut: F,
        check: impl Fn() -> Result<(), TxError>,
        deadline: Option<Instant>,
    ) -> Result<T, TxError>
    where
        T: Send + 'static,
        F: std::future::Future<Output = Result<T, TxError>> + Send + 'static,
    {
        outbound::run_sync_cancellable(
            fut,
            check,
            deadline,
            || TxError::new(504, "timeout", "OCL request cancelled or deadline exceeded"),
            || TxError::new(503, "transient", "OCL background request interrupted"),
        )
    }

    /// Discover all accessible OCL CodeSystems (cached with TTL).
    pub fn discover_code_systems(
        &self,
        check: impl Fn() -> Result<(), TxError>,
        deadline: Option<Instant>,
    ) -> Result<Vec<Arc<Indexed>>, TxError> {
        let state = Arc::clone(&self.state);
        self.run_sync(
            async move { state.discover_code_systems().await },
            check,
            deadline,
        )
    }

    /// Discover all accessible OCL ValueSets (cached with TTL).
    pub fn discover_value_sets(
        &self,
        check: impl Fn() -> Result<(), TxError>,
        deadline: Option<Instant>,
    ) -> Result<Vec<Arc<Indexed>>, TxError> {
        let state = Arc::clone(&self.state);
        self.run_sync(
            async move { state.discover_value_sets().await },
            check,
            deadline,
        )
    }

    /// Return already-cached discovered CodeSystems without hitting the network.
    pub fn cached_code_systems(&self) -> Vec<Arc<Indexed>> {
        let now = Instant::now();
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        if let Some((list, exp)) = lock_unpoison(&self.state.discovered_cs).as_ref()
            && now < *exp
        {
            for idx in list {
                let key = (
                    idx.resource["url"].as_str().unwrap_or("").to_owned(),
                    idx.resource["version"].as_str().unwrap_or("").to_owned(),
                );
                if seen.insert(key) {
                    out.push(Arc::clone(idx));
                }
            }
        }
        let guard = lock_unpoison(&self.state.code_systems);
        for (_, val) in guard.iter_live(now) {
            let Some(cs) = val else {
                continue;
            };
            let idx = match cs {
                OclCodeSystem::Indexed(i) => i,
                OclCodeSystem::Remote { meta, .. } => meta,
            };
            let key = (
                idx.resource["url"].as_str().unwrap_or("").to_owned(),
                idx.resource["version"].as_str().unwrap_or("").to_owned(),
            );
            if seen.insert(key) {
                out.push(Arc::clone(idx));
            }
        }
        out
    }

    /// Resolve a CodeSystem by canonical URL and optional version (cached with LRU+TTL).
    pub fn resolve_code_system(
        &self,
        url: &str,
        version: Option<&str>,
        check: impl Fn() -> Result<(), TxError>,
        deadline: Option<Instant>,
    ) -> Result<Option<OclCodeSystem>, TxError> {
        let state = Arc::clone(&self.state);
        let url = url.to_owned();
        let version = version.filter(|v| !v.is_empty()).map(str::to_owned);
        self.run_sync(
            async move { state.resolve_code_system(&url, version.as_deref()).await },
            check,
            deadline,
        )
    }

    /// Resolve a ValueSet by canonical URL and optional version (cached with LRU+TTL).
    pub fn resolve_value_set(
        &self,
        url: &str,
        version: Option<&str>,
        check: impl Fn() -> Result<(), TxError>,
        deadline: Option<Instant>,
    ) -> Result<Option<Arc<Indexed>>, TxError> {
        let state = Arc::clone(&self.state);
        let url = url.to_owned();
        let version = version.filter(|v| !v.is_empty()).map(str::to_owned);
        self.run_sync(
            async move { state.resolve_value_set(&url, version.as_deref()).await },
            check,
            deadline,
        )
    }

    /// Look up a single code on a remote-op OCL CodeSystem (`$lookup` with `$validate-code`
    /// fallback, or OCL REST `{concepts_url}{code}/`), cached with LRU+TTL.
    pub fn lookup_remote_code(
        &self,
        handle: &OclRemoteCs,
        code: &str,
        check: impl Fn() -> Result<(), TxError>,
        deadline: Option<Instant>,
    ) -> Result<Option<Fact>, TxError> {
        let state = Arc::clone(&self.state);
        let handle = handle.clone();
        let code = code.to_owned();
        self.run_sync(
            async move { state.lookup_remote_code(&handle, &code).await },
            check,
            deadline,
        )
    }

    /// Directly call OCL FHIR `$validate-code` for `(system, version, code, display)`, cached.
    pub fn remote_validate_code(
        &self,
        handle: &OclRemoteCs,
        code: &str,
        display: Option<&str>,
        check: impl Fn() -> Result<(), TxError>,
        deadline: Option<Instant>,
    ) -> Result<Option<OclValidateOutcome>, TxError> {
        let state = Arc::clone(&self.state);
        let handle = handle.clone();
        let code = code.to_owned();
        let display = display.map(str::to_owned);
        self.run_sync(
            async move {
                state
                    .remote_validate_code(&handle, &code, display.as_deref())
                    .await
            },
            check,
            deadline,
        )
    }

    /// Directly expand a ValueSet via OCL FHIR `/ValueSet/$expand`, cached.
    pub fn remote_expand_value_set(
        &self,
        params: &ExpandParams<'_>,
        check: impl Fn() -> Result<(), TxError>,
        deadline: Option<Instant>,
    ) -> Result<Option<Value>, TxError> {
        let state = Arc::clone(&self.state);
        let url = params.url.to_owned();
        let version = params.version.filter(|v| !v.is_empty()).map(str::to_owned);
        let filter = params.filter.filter(|f| !f.is_empty()).map(str::to_owned);
        let offset = params.offset;
        let count = params.count;
        self.run_sync(
            async move {
                state
                    .remote_expand_value_set(
                        &url,
                        version.as_deref(),
                        filter.as_deref(),
                        offset,
                        count,
                    )
                    .await
            },
            check,
            deadline,
        )
    }
}

enum FhirFetch<T> {
    Found(T),
    /// Server responded with valid FHIR (`Bundle`) containing no matching resource.
    EmptyFhir,
    /// Endpoint returned 404/405/501 or non-FHIR JSON (eligible for OCL REST fallback).
    NotFhir,
}

#[derive(Clone, Copy)]
enum DiscoverKind {
    CodeSystem,
    ValueSet,
}

impl SharedState {
    // ── HTTP transport with SSRF protection, cross-origin auth isolation & size caps ──

    async fn send_request(
        &self,
        server_idx: usize,
        url_str: &str,
        body: Option<&Value>,
        accept_fhir: bool,
    ) -> Result<HttpAnswer, OutboundError> {
        let srv = &self.servers[server_idx];
        let body_str = body.map(|b| b.to_string());
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static(if accept_fhir {
                "application/fhir+json, application/json"
            } else {
                "application/json"
            }),
        );
        if body_str.is_some() {
            headers.insert(
                CONTENT_TYPE,
                HeaderValue::from_static(if accept_fhir {
                    "application/fhir+json"
                } else {
                    "application/json"
                }),
            );
        }
        if let Some(auth) = &srv.auth_header {
            headers.insert(AUTHORIZATION, auth.clone());
        }

        let raw = outbound::send_with_redirects(
            &self.client,
            SendOptions {
                initial_url: url_str,
                body: body_str.as_deref(),
                headers: &headers,
                credential_origin: Some(srv.origin.clone()),
                block_cross_origin_redirects: false,
                allow_private_addresses: self.allow_private_addresses,
                #[cfg(test)]
                allowed_test_addr: None,
                timeout: srv.timeout,
                max_response_bytes: self.max_response_bytes,
            },
        )
        .await?;
        let json = serde_json::from_slice::<Value>(&raw.body).ok();
        Ok(HttpAnswer {
            status: raw.status,
            json,
        })
    }

    fn map_http_error(server_url: &str, status: u16, json: Option<&Value>) -> TxError {
        let detail = extract_error_detail(json);
        match status {
            401 | 403 => TxError::new(
                502,
                "security",
                format!(
                    "OCL server {server_url} rejected request with HTTP {status}{}",
                    detail.map(|d| format!(": {d}")).unwrap_or_default()
                ),
            ),
            429 => TxError::new(
                503,
                "throttled",
                format!(
                    "OCL server {server_url} rate-limited request (HTTP 429){}",
                    detail.map(|d| format!(": {d}")).unwrap_or_default()
                ),
            ),
            504 => TxError::new(
                504,
                "timeout",
                format!(
                    "OCL server {server_url} timed out (HTTP 504){}",
                    detail.map(|d| format!(": {d}")).unwrap_or_default()
                ),
            ),
            500..=599 => TxError::new(
                502,
                "transient",
                format!(
                    "OCL server {server_url} returned HTTP {status}{}",
                    detail.map(|d| format!(": {d}")).unwrap_or_default()
                ),
            ),
            _ => TxError::new(
                502,
                "exception",
                format!(
                    "OCL server {server_url} returned unexpected HTTP {status}{}",
                    detail.map(|d| format!(": {d}")).unwrap_or_default()
                ),
            ),
        }
    }

    fn resolve_same_origin_path(&self, server_idx: usize, raw: &str) -> Option<String> {
        let srv = &self.servers[server_idx];
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if is_safe_relative_ocl_path(trimmed) {
            return Some(format!("{}{trimmed}", srv.base_url));
        }
        let parsed = Url::parse(trimmed).ok()?;
        if UrlOrigin::try_from_url(&parsed).as_ref() == Some(&srv.origin) {
            Some(parsed.into())
        } else {
            None
        }
    }

    // ── Shared filter & cache helpers ──

    fn resource_matches_filter(srv: &ResolvedServer, allowed: &[String], resource: &Value) -> bool {
        if !srv.orgs.is_empty() {
            let pub_str = resource["publisher"].as_str().unwrap_or("");
            let url_str = resource["url"].as_str().unwrap_or("");
            if !pub_str.is_empty()
                && !srv.orgs.iter().any(|o| {
                    pub_str.eq_ignore_ascii_case(o) || url_str.contains(&format!("/orgs/{o}/"))
                })
            {
                // If publisher is explicitly set to another org, filter it out.
                return false;
            }
        }
        if allowed.is_empty() {
            return true;
        }
        let id = resource["id"].as_str().unwrap_or("");
        let name = resource["name"].as_str().unwrap_or("");
        let url = resource["url"].as_str().unwrap_or("");
        allowed
            .iter()
            .any(|f| f.eq_ignore_ascii_case(id) || f.eq_ignore_ascii_case(name) || f == url)
    }

    fn source_matches_filter(srv: &ResolvedServer, cs: &Value) -> bool {
        Self::resource_matches_filter(srv, &srv.sources, cs)
    }

    fn collection_matches_filter(srv: &ResolvedServer, vs: &Value) -> bool {
        Self::resource_matches_filter(srv, &srv.collections, vs)
    }

    fn cache_insert_if_current<K, V>(
        &self,
        cache: &Mutex<ByteBoundedTtlLru<K, V>>,
        start_gen: u64,
        key: K,
        value: V,
        ttl: Duration,
        approx_bytes: usize,
    ) where
        K: Clone + Eq + Hash,
    {
        if self.cache_gen.load(Ordering::Acquire) == start_gen {
            lock_unpoison(cache).insert(key, value, ttl, approx_bytes);
        }
    }

    async fn get_cold(
        &self,
        kind: &'static str,
        url: &str,
        version: Option<&str>,
    ) -> Option<Value> {
        let db = self.cold_db.as_ref()?;
        db.get_async(kind, url.to_owned(), version.unwrap_or("").to_owned())
            .await
    }

    async fn persist_cold(
        &self,
        kind: &'static str,
        url: &str,
        version: Option<&str>,
        value: &Value,
    ) {
        if let Some(db) = &self.cold_db {
            db.put_async(
                kind,
                url.to_owned(),
                version.unwrap_or("").to_owned(),
                value.clone(),
            )
            .await;
        }
    }

    async fn cached_list_or_fetch<T, F, Fut>(
        &self,
        slot: &Mutex<Option<(Vec<T>, Instant)>>,
        flight: &tokio::sync::Mutex<()>,
        fetch: F,
    ) -> Result<Vec<T>, TxError>
    where
        T: Clone,
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Vec<T>, TxError>>,
    {
        if let Some((cached, exp)) = lock_unpoison(slot).as_ref()
            && Instant::now() < *exp
        {
            return Ok(cached.clone());
        }
        let _flight = flight.lock().await;
        if let Some((cached, exp)) = lock_unpoison(slot).as_ref()
            && Instant::now() < *exp
        {
            return Ok(cached.clone());
        }
        let start_gen = self.cache_gen.load(Ordering::Acquire);
        let results = fetch().await?;
        if self.cache_gen.load(Ordering::Acquire) == start_gen {
            *lock_unpoison(slot) = Some((results.clone(), Instant::now() + self.cache_ttl));
        }
        Ok(results)
    }

    async fn store_code_system(
        &self,
        start_gen: u64,
        cache_key: ResourceKey,
        url: &str,
        version: Option<&str>,
        found: OclCodeSystem,
    ) -> OclCodeSystem {
        if let OclCodeSystem::Indexed(ref indexed) = found {
            self.persist_cold("CodeSystem", url, version, &indexed.resource)
                .await;
        }
        let entry = Some(found.clone());
        let bytes = cs_approx_bytes(&entry);
        self.cache_insert_if_current(
            &self.code_systems,
            start_gen,
            cache_key,
            entry,
            self.cache_ttl,
            bytes,
        );
        found
    }

    async fn store_value_set(
        &self,
        start_gen: u64,
        cache_key: ResourceKey,
        url: &str,
        version: Option<&str>,
        vs: Value,
    ) -> Arc<Indexed> {
        self.persist_cold("ValueSet", url, version, &vs).await;
        let indexed = Arc::new(Indexed::new(vs));
        let entry = Some(Arc::clone(&indexed));
        let bytes = vs_approx_bytes(&entry);
        self.cache_insert_if_current(
            &self.value_sets,
            start_gen,
            cache_key,
            entry,
            self.cache_ttl,
            bytes,
        );
        indexed
    }

    // ── Discovery ──

    async fn discover_code_systems(&self) -> Result<Vec<Arc<Indexed>>, TxError> {
        self.cached_list_or_fetch(&self.discovered_cs, &self.discover_cs_flight, || {
            self.discover_resources(DiscoverKind::CodeSystem)
        })
        .await
    }

    async fn discover_value_sets(&self) -> Result<Vec<Arc<Indexed>>, TxError> {
        self.cached_list_or_fetch(&self.discovered_vs, &self.discover_vs_flight, || {
            self.discover_resources(DiscoverKind::ValueSet)
        })
        .await
    }

    async fn discover_resources(&self, kind: DiscoverKind) -> Result<Vec<Arc<Indexed>>, TxError> {
        let fhir_kind = match kind {
            DiscoverKind::CodeSystem => "CodeSystem",
            DiscoverKind::ValueSet => "ValueSet",
        };
        let mut results = Vec::new();
        let mut seen = HashSet::new();

        for idx in 0..self.servers.len() {
            let srv = &self.servers[idx];
            let mode = srv.api_mode;
            let mut found_fhir = false;

            if matches!(mode, ApiMode::Auto | ApiMode::Fhir) {
                match self.discover_fhir_resources(idx, fhir_kind).await? {
                    Some(resources) => {
                        found_fhir = true;
                        let allowed = match kind {
                            DiscoverKind::CodeSystem => &srv.sources,
                            DiscoverKind::ValueSet => &srv.collections,
                        };
                        for res in resources {
                            if !Self::resource_matches_filter(srv, allowed, &res) {
                                continue;
                            }
                            let url = res["url"].as_str().unwrap_or("").to_owned();
                            let ver = res["version"].as_str().unwrap_or("").to_owned();
                            if url.is_empty() || !seen.insert((url, ver)) {
                                continue;
                            }
                            results.push(Arc::new(Indexed::new(res)));
                        }
                    }
                    None => {
                        if mode == ApiMode::Fhir {
                            continue;
                        }
                    }
                }
            }

            if matches!(mode, ApiMode::Rest) || (mode == ApiMode::Auto && !found_fhir) {
                let rest_items: Vec<(String, Option<String>, Value)> = match kind {
                    DiscoverKind::CodeSystem => self
                        .discover_rest_sources_for_server(idx)
                        .await?
                        .into_iter()
                        .map(|s| (s.canonical_url, s.version, s.cs_json))
                        .collect(),
                    DiscoverKind::ValueSet => self
                        .discover_rest_collections_for_server(idx)
                        .await?
                        .into_iter()
                        .map(|c| (c.canonical_url, c.version, c.vs_json))
                        .collect(),
                };
                for (canonical_url, version, json) in rest_items {
                    let key = (canonical_url, version.unwrap_or_default());
                    if !seen.insert(key) {
                        continue;
                    }
                    results.push(Arc::new(Indexed::new(json)));
                }
            }
        }

        Ok(results)
    }

    // ── CodeSystem & ValueSet resolution ──

    async fn resolve_code_system(
        &self,
        url: &str,
        version: Option<&str>,
    ) -> Result<Option<OclCodeSystem>, TxError> {
        let cache_key = (url.to_owned(), version.map(str::to_owned));
        self.sf_code_systems
            .run(
                cache_key.clone(),
                || {
                    lock_unpoison(&self.code_systems)
                        .get(&cache_key)
                        .cloned()
                        .map(Ok)
                },
                || {
                    let cache_key = cache_key.clone();
                    let url_owned = url.to_owned();
                    let ver_owned = version.map(str::to_owned);
                    let start_gen = self.cache_gen.load(Ordering::Acquire);
                    async move {
                        let url = url_owned.as_str();
                        let version = ver_owned.as_deref();
                        // Check SQLite cold cache off async worker threads via spawn_blocking.
                        if let Some(val) = self.get_cold("CodeSystem", url, version).await {
                            let idx = Arc::new(Indexed::new(val));
                            let res = Some(OclCodeSystem::Indexed(idx));
                            let bytes = cs_approx_bytes(&res);
                            self.cache_insert_if_current(
                                &self.code_systems,
                                start_gen,
                                cache_key,
                                res.clone(),
                                self.cache_ttl,
                                bytes,
                            );
                            return Ok(res);
                        }

                        for idx in 0..self.servers.len() {
                            let mode = self.servers[idx].api_mode;
                            let mut try_rest = matches!(mode, ApiMode::Rest);

                            // 1. OCL FHIR API: GET /CodeSystem?url=...[&version=...]
                            if matches!(mode, ApiMode::Auto | ApiMode::Fhir) {
                                match self.fetch_fhir_code_system(idx, url, version).await? {
                                    FhirFetch::Found(found) => {
                                        return Ok(Some(
                                            self.store_code_system(
                                                start_gen, cache_key, url, version, found,
                                            )
                                            .await,
                                        ));
                                    }
                                    FhirFetch::EmptyFhir => {}
                                    FhirFetch::NotFhir => {
                                        if mode == ApiMode::Auto {
                                            try_rest = true;
                                        }
                                    }
                                }
                            }

                            // 2. OCL REST API: /sources/ + {concepts_url}
                            if try_rest
                                && let Some(found) =
                                    self.fetch_rest_code_system(idx, url, version).await?
                            {
                                return Ok(Some(
                                    self.store_code_system(
                                        start_gen, cache_key, url, version, found,
                                    )
                                    .await,
                                ));
                            }
                        }

                        self.cache_insert_if_current(
                            &self.code_systems,
                            start_gen,
                            cache_key,
                            None,
                            self.retry_ttl,
                            cs_approx_bytes(&None),
                        );
                        Ok(None)
                    }
                },
            )
            .await
    }

    async fn resolve_value_set(
        &self,
        url: &str,
        version: Option<&str>,
    ) -> Result<Option<Arc<Indexed>>, TxError> {
        let cache_key = (url.to_owned(), version.map(str::to_owned));
        self.sf_value_sets
            .run(
                cache_key.clone(),
                || {
                    lock_unpoison(&self.value_sets)
                        .get(&cache_key)
                        .cloned()
                        .map(Ok)
                },
                || {
                    let cache_key = cache_key.clone();
                    let url_owned = url.to_owned();
                    let ver_owned = version.map(str::to_owned);
                    let start_gen = self.cache_gen.load(Ordering::Acquire);
                    async move {
                        let url = url_owned.as_str();
                        let version = ver_owned.as_deref();
                        if let Some(val) = self.get_cold("ValueSet", url, version).await {
                            let idx = Arc::new(Indexed::new(val));
                            let entry = Some(Arc::clone(&idx));
                            let bytes = vs_approx_bytes(&entry);
                            self.cache_insert_if_current(
                                &self.value_sets,
                                start_gen,
                                cache_key,
                                entry,
                                self.cache_ttl,
                                bytes,
                            );
                            return Ok(Some(idx));
                        }

                        for idx in 0..self.servers.len() {
                            let mode = self.servers[idx].api_mode;
                            let mut try_rest = matches!(mode, ApiMode::Rest);

                            // 1. OCL FHIR API: GET /ValueSet?url=... (+ /ValueSet/$expand if metadata-only)
                            if matches!(mode, ApiMode::Auto | ApiMode::Fhir) {
                                match self.fetch_fhir_value_set(idx, url, version).await? {
                                    FhirFetch::Found(vs) => {
                                        return Ok(Some(
                                            self.store_value_set(
                                                start_gen, cache_key, url, version, vs,
                                            )
                                            .await,
                                        ));
                                    }
                                    FhirFetch::EmptyFhir => {}
                                    FhirFetch::NotFhir => {
                                        if mode == ApiMode::Auto {
                                            try_rest = true;
                                        }
                                    }
                                }
                            }

                            // 2. OCL REST API: /collections/ + {concepts_url}
                            if try_rest
                                && let Some(vs) =
                                    self.fetch_rest_value_set(idx, url, version).await?
                            {
                                return Ok(Some(
                                    self.store_value_set(start_gen, cache_key, url, version, vs)
                                        .await,
                                ));
                            }
                        }

                        self.cache_insert_if_current(
                            &self.value_sets,
                            start_gen,
                            cache_key,
                            None,
                            self.retry_ttl,
                            vs_approx_bytes(&None),
                        );
                        Ok(None)
                    }
                },
            )
            .await
    }
}
