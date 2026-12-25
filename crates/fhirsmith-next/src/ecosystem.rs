//! Remote / Virtual Ecosystem Providers (`tx/ecosystem-resolver.js` and `tx/cs/cs-virtual.js`).
//!
//! When a code system (or version) is not held locally, `EcosystemResolver` asks an ecosystem
//! terminology registry (e.g. `https://tx.fhir.org/tx-reg` or `https://ecosystem.hl7.org/tx-reg`)
//! which remote terminology server provides it, checks the server's `TerminologyCapabilities`
//! (or searches its `CodeSystem` resources), and delegates `$validate-code` lookups and filter
//! checks via `VirtualProvider`.
//!
//! Disabled by default (`Manifest.ecosystem == None`) so offline/deterministic runs never hit
//! the network. Every outgoing request carries `X-FHIRsmith-Ecosystem-Forwarded: true`, and any
//! incoming request carrying that header skips ecosystem delegation to prevent forwarding loops.

use crate::TxError;
use crate::cache::{ByteBoundedTtlLru, LruCache, SingleFlight};
use crate::fact::{Coding, Designation, Fact, Text};
pub use crate::outbound::is_non_public_ip;
use crate::outbound::{self, GuardedDnsResolver, OutboundError, SendOptions, lock_unpoison};
use crate::release::Release;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
#[cfg(test)]
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Header attached to every outgoing ecosystem request; incoming requests carrying it are never
/// resolved through the ecosystem again (`tx/ecosystem-resolver.js` `FORWARDED_HEADER`).
pub const FORWARDED_HEADER: &str = "X-FHIRsmith-Ecosystem-Forwarded";

/// Default HL7 terminology ecosystem registry URL.
pub const DEFAULT_REGISTRY: &str = "https://ecosystem.hl7.org/tx-reg";

/// Environment variable that enables/overrides ecosystem resolution with a registry URL.
pub const REGISTRY_ENV: &str = "ECOSYSTEM_REGISTRY_URL";

/// Default maximum bytes accepted from a single remote HTTP response (10 MiB, matching JS).
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 10 * 1024 * 1024;

/// Hard upper bound for `Config.max_response_bytes` (64 MiB).
const MAX_CONFIGURED_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

/// Default total memory budget for cached `$lookup`/`$validate-code` answers (32 MiB).
const DEFAULT_MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;

/// Hard upper bound for `Config.max_cache_bytes` (256 MiB).
const MAX_CONFIGURED_CACHE_BYTES: usize = 256 * 1024 * 1024;

/// Largest individual response body pinned in the answers LRU cache (512 KiB).
const MAX_SINGLE_CACHED_ANSWER_BYTES: usize = 512 * 1024;

/// R4/R3 cross-version extension carrying `TerminologyCapabilities.codeSystem.content`.
const CAPS_CONTENT_EXT: &str = "http://hl7.org/fhir/5.0/StructureDefinition/extension-TerminologyCapabilities.codeSystem.content";

/// SNOMED CT Fully Specified Name use code (never accepted as a valid display by virtual providers).
const FSN_USE_CODE: &str = "900000000000003001";

const HTTPS_PROBE_MAX_MS: u64 = 10_000;
const CONNECT_TIMEOUT_MAX_MS: u64 = 10_000;

/// Defensive collection/string caps when parsing untrusted remote JSON.
const MAX_PARSED_SERVERS: usize = 256;
const MAX_PARSED_REGISTRY_LISTING: usize = 10_000;
const MAX_PARSED_CODE_SYSTEMS: usize = 50_000;
const MAX_PARSED_VERSIONS_PER_CS: usize = 10_000;
const MAX_PARSED_SEARCH_ENTRIES: usize = 10_000;
const MAX_PARSED_PARAMETERS: usize = 65_536;
const MAX_PARSED_DESIGNATIONS: usize = 4_096;
const MAX_OUTCOME_ISSUES: usize = 32;
const MAX_OUTCOME_TEXT_BYTES: usize = 4 * 1024;

/// Manifest configuration for remote / virtual ecosystem providers.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Whether ecosystem resolution is active. Defaults to `true` when an `ecosystem` block is
    /// present in the manifest; omit `ecosystem` (or set `enabled: false` / `use: false`) to keep
    /// ecosystem resolution disabled.
    #[serde(alias = "use")]
    pub enabled: bool,
    /// Base URL of the terminology ecosystem registry (e.g. `https://tx.fhir.org/tx-reg`).
    #[serde(alias = "registry")]
    pub registry_url: String,
    /// How long registry, capability, and `$lookup`/`$validate-code` answers stay cached (seconds).
    #[serde(alias = "cacheTtlSecs")]
    pub cache_ttl_secs: u64,
    /// How long a failed registry/server lookup is remembered before retrying (seconds).
    #[serde(alias = "retrySecs")]
    pub retry_secs: u64,
    /// Per-request timeout for remote HTTP calls (milliseconds, max 300_000).
    #[serde(alias = "timeoutMs")]
    pub timeout_ms: u64,
    /// Maximum cached `$lookup`/`$validate-code` answers (LRU eviction).
    #[serde(alias = "maxCacheEntries")]
    pub max_cache_entries: usize,
    /// Maximum cached entries per registry/capability/search map (LRU eviction).
    #[serde(alias = "maxKnownEntries")]
    pub max_known_entries: usize,
    /// Hard streaming byte cap per remote HTTP response (default 10 MiB, max 64 MiB).
    #[serde(alias = "maxResponseBytes")]
    pub max_response_bytes: usize,
    /// Total memory budget for cached `$lookup`/`$validate-code` answers (default 32 MiB).
    #[serde(alias = "maxCacheBytes")]
    pub max_cache_bytes: usize,
    /// Servers never delegated to (e.g. this server's own address). If an excluded server is
    /// authoritative for a code system, ecosystem resolution stops and returns none.
    #[serde(alias = "excludedServers")]
    pub excluded_servers: Vec<String>,
    /// Glob patterns (`*` wildcard) of code systems (or `system|version`) never queried remotely.
    #[serde(alias = "excludedPatterns")]
    pub excluded_patterns: Vec<String>,
    /// Allow connecting to private/loopback IP addresses (false in production; true for local tests).
    #[serde(alias = "allowPrivateAddresses")]
    pub allow_private_addresses: bool,
    /// Optional API keys keyed by registry `server-code`.
    #[serde(alias = "apiKeys")]
    pub api_keys: HashMap<String, String>,
    /// If true, only use `authoritative` servers from the registry (ignore `candidates`).
    pub authoritative_only: bool,
    /// Optional static overrides mapping `system|version` or `system` directly to a server base URL.
    pub servers: HashMap<String, String>,
    /// Optional own base URL (automatically treated as an excluded server for loop prevention).
    pub own_url: Option<String>,
    /// Optional informational server name.
    pub server_name: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            registry_url: DEFAULT_REGISTRY.to_owned(),
            cache_ttl_secs: 3600,
            retry_secs: 300,
            timeout_ms: 30_000,
            max_cache_entries: 10_000,
            max_known_entries: 1_000,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            max_cache_bytes: DEFAULT_MAX_CACHE_BYTES,
            excluded_servers: Vec::new(),
            excluded_patterns: Vec::new(),
            allow_private_addresses: false,
            api_keys: HashMap::new(),
            authoritative_only: false,
            servers: HashMap::new(),
            own_url: None,
            server_name: None,
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<(), TxError> {
        let fail = |why: &str| TxError::new(400, "invalid", format!("ecosystem: {why}"));
        if !is_valid_remote_base_url(&self.registry_url) {
            return Err(fail(&format!(
                "registry_url must be an http(s) URL without credentials, query, or fragment (e.g. {DEFAULT_REGISTRY})"
            )));
        }
        if self.timeout_ms == 0 || self.timeout_ms > 300_000 {
            return Err(fail("timeout_ms must be between 1 and 300000"));
        }
        if self.max_cache_entries == 0 || self.max_known_entries == 0 {
            return Err(fail(
                "max_cache_entries and max_known_entries must be positive",
            ));
        }
        if self.max_response_bytes == 0 || self.max_response_bytes > MAX_CONFIGURED_RESPONSE_BYTES {
            return Err(fail(&format!(
                "max_response_bytes must be between 1 and {MAX_CONFIGURED_RESPONSE_BYTES}"
            )));
        }
        if self.max_cache_bytes == 0 || self.max_cache_bytes > MAX_CONFIGURED_CACHE_BYTES {
            return Err(fail(&format!(
                "max_cache_bytes must be between 1 and {MAX_CONFIGURED_CACHE_BYTES}"
            )));
        }
        if self.excluded_servers.iter().any(|s| s.trim().is_empty()) {
            return Err(fail("excluded_servers entries must be non-empty"));
        }
        if self.excluded_patterns.iter().any(|p| p.trim().is_empty()) {
            return Err(fail("excluded_patterns entries must be non-empty"));
        }
        for (k, v) in &self.servers {
            if !is_valid_remote_base_url(v) {
                return Err(fail(&format!(
                    "servers['{k}'] must be an http(s) URL without credentials, query, or fragment"
                )));
            }
        }
        for (k, v) in &self.api_keys {
            if v.is_empty() || HeaderValue::from_str(v).is_err() {
                return Err(fail(&format!(
                    "api_keys['{k}'] must be a non-empty valid HTTP header value"
                )));
            }
        }
        Ok(())
    }
}

/// A resolved remote terminology server and code system/version pair (`VirtualCodeSystemProvider`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VirtualProvider {
    pub server: String,
    pub system: String,
    pub version: Option<String>,
}

impl VirtualProvider {
    pub fn vurl(&self) -> String {
        match &self.version {
            Some(v) if !v.is_empty() => format!("{}|{v}", self.system),
            _ => self.system.clone(),
        }
    }

    /// HTTP 422 `not-supported` OperationOutcome matching `cs-virtual.js` `#notSupported`.
    pub fn not_supported(&self, operation: &str) -> TxError {
        TxError::new(
            422,
            "not-supported",
            format!(
                "{} is not held on this server, and is provided by {}, but '{operation}' isn't supported for code systems on other servers",
                self.vurl(),
                self.server
            ),
        )
        .with_terminology("not-found", "")
    }
}

/// A designation returned by a remote `$lookup` response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VirtualDesignation {
    pub language: Option<String>,
    pub use_system: Option<String>,
    pub use_code: Option<String>,
    pub use_display: Option<String>,
    pub value: String,
}

/// Concept properties returned by `VirtualCodeSystemProvider.locate`.
#[derive(Clone, Debug)]
pub struct VirtualConcept {
    pub code: String,
    pub display: Option<String>,
    pub inactive: bool,
    pub abstract_: bool,
    pub status: Option<String>,
    pub designations: Vec<VirtualDesignation>,
}

impl VirtualConcept {
    /// Convert into `crate::fact::Fact` matching `cs-virtual.js` `designations()`, `isAbstract()`,
    /// `isInactive()`, `getStatus()`.
    pub fn to_fact(&self) -> Fact {
        let mut fact = Fact {
            code: Some(Text::copy(&self.code)),
            display: self.display.as_deref().map(Text::copy),
            inactive: Some(self.inactive),
            abstract_: Some(self.abstract_),
            status: Some(
                self.status
                    .as_deref()
                    .or(self.inactive.then_some("inactive"))
                    .map(Text::copy),
            ),
            ..Fact::default()
        };
        let mut designations = Vec::new();
        for d in &self.designations {
            if Some(d.value.as_str()) == self.display.as_deref() {
                continue;
            }
            // Any designation is a valid display, except a Fully Specified Name (cs-virtual.js:227).
            if d.use_code.as_deref() == Some(FSN_USE_CODE) {
                continue;
            }
            let mut des = Designation::new(Text::copy(&d.value));
            if let Some(lang) = d.language.as_deref().filter(|l| !l.is_empty()) {
                des.set_language(Text::copy(lang));
            }
            // Match `cs-virtual.js:228` + `designations.js:340`: every non-FSN designation is
            // added with `isDisplay = true`, which assigns `DesignationUse.DISPLAY`
            // (`preferredForLanguage`) so `validate-code` lists it among valid display choices.
            let coding = Coding::new()
                .with_system(Text::copy(
                    "http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra",
                ))
                .with_code(Text::copy("preferredForLanguage"))
                .with_display(Text::copy("Preferred For Language"));
            des.set_use(Arc::new(coding));
            designations.push(des);
        }
        fact.designations = Some(designations);
        fact
    }
}

/// Outcome of locating a concept on a remote terminology server.
#[derive(Clone, Debug)]
pub enum LocateOutcome {
    Found(VirtualConcept),
    NotFound(Option<String>),
}

/// Outcome of evaluating filters for a concept on a remote terminology server.
#[derive(Clone, Debug)]
pub enum FilterLocateOutcome {
    Matched(VirtualConcept),
    NotMatched,
    /// The remote server failed to evaluate the filter; carries the diagnostic text.
    Failed(String),
}

/// Result of resolving a code system through the ecosystem.
#[derive(Clone, Debug)]
pub struct ResolveOutcome {
    pub provider: Option<VirtualProvider>,
    /// Any `(vurl, why)` connectivity/availability problems encountered while searching.
    pub problems: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedServer {
    pub url: String,
    pub authoritative: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct VersionEntry {
    code: String,
    is_default: bool,
}

#[derive(Clone, Debug)]
struct CapsEntry {
    content: Option<String>,
    versions: Vec<VersionEntry>,
}

#[derive(Clone, Debug)]
struct FailureInfo {
    reason: String,
    no_answer: bool,
}

#[derive(Clone, Debug)]
struct KnownEntry<T> {
    expires_at: Instant,
    value: Option<T>,
    failure: Option<FailureInfo>,
}

#[derive(Clone, Debug)]
struct HttpAnswer {
    status: u16,
    json: Option<Value>,
    raw_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scheme {
    Https,
    Http,
}

#[derive(Clone, Debug)]
struct SchemeEntry {
    scheme: Scheme,
    expires_at: Instant,
}

#[derive(Clone, Debug)]
struct TransportError {
    message: String,
    no_answer: bool,
}

impl From<OutboundError> for TransportError {
    fn from(err: OutboundError) -> Self {
        match err {
            OutboundError::Ssrf(message)
            | OutboundError::TooLarge(message)
            | OutboundError::Redirect(message) => Self {
                message,
                no_answer: false,
            },
            OutboundError::Timeout(message) | OutboundError::Network(message) => Self {
                message,
                no_answer: true,
            },
        }
    }
}

struct SharedState {
    registry: String,
    cache_ttl: Duration,
    retry_ttl: Duration,
    timeout: Duration,
    https_probe: Duration,
    max_response_bytes: usize,
    excluded_servers: Vec<String>,
    excluded_patterns: Vec<regex::Regex>,
    allow_private_addresses: bool,
    #[cfg(test)]
    allowed_test_addr: Option<SocketAddr>,
    api_keys: HashMap<String, String>,
    authoritative_only: bool,
    static_servers: HashMap<String, String>,
    client: Client,
    cache_gen: AtomicU64,
    servers: Mutex<LruCache<String, KnownEntry<Vec<ResolvedServer>>>>,
    capabilities: Mutex<LruCache<String, KnownEntry<HashMap<String, CapsEntry>>>>,
    searched: Mutex<LruCache<String, KnownEntry<Vec<VersionEntry>>>>,
    server_codes: Mutex<LruCache<String, KnownEntry<HashMap<String, String>>>>,
    answers: Mutex<ByteBoundedTtlLru<String, HttpAnswer>>,
    schemes: Mutex<LruCache<String, SchemeEntry>>,
    unknown_hosts: Mutex<LruCache<String, Instant>>,
    sf_servers: SingleFlight<String, Option<Vec<ResolvedServer>>>,
    sf_capabilities: SingleFlight<String, Option<HashMap<String, CapsEntry>>>,
    sf_searched: SingleFlight<String, Option<Vec<VersionEntry>>>,
    sf_server_codes: SingleFlight<String, Option<HashMap<String, String>>>,
    sf_answers: SingleFlight<String, Result<HttpAnswer, TransportError>>,
    sf_schemes: SingleFlight<String, Option<Scheme>>,
}

/// Process-wide ecosystem resolver shared across R3/R4/R5 catalogs.
pub struct EcosystemResolver {
    state: Arc<SharedState>,
}

impl EcosystemResolver {
    pub fn new(config: Config) -> Result<Self, TxError> {
        Self::build(
            config,
            #[cfg(test)]
            None,
        )
    }

    fn build(
        config: Config,
        #[cfg(test)] allowed_test_addr: Option<SocketAddr>,
    ) -> Result<Self, TxError> {
        config.validate()?;
        let registry = config.registry_url.trim_end_matches('/').to_owned();
        let mut excluded_servers: Vec<String> = config
            .excluded_servers
            .iter()
            .map(|s| normalise_address(s))
            .collect();
        if let Some(own) = &config.own_url {
            let norm = normalise_address(own);
            if !norm.is_empty() && !excluded_servers.contains(&norm) {
                excluded_servers.push(norm);
            }
        }
        let excluded_patterns = config
            .excluded_patterns
            .iter()
            .map(|p| pattern_to_regex(p))
            .collect::<Result<Vec<_>, _>>()?;
        let static_servers = config
            .servers
            .into_iter()
            .map(|(k, v)| (k, v.trim_end_matches('/').to_owned()))
            .collect();

        let timeout = Duration::from_millis(config.timeout_ms);
        let connect_timeout = Duration::from_millis(config.timeout_ms.min(CONNECT_TIMEOUT_MAX_MS));
        let https_probe = Duration::from_millis(config.timeout_ms.min(HTTPS_PROBE_MAX_MS));

        let dns_resolver = Arc::new(GuardedDnsResolver {
            allow_private: config.allow_private_addresses,
            #[cfg(test)]
            allowed_test_ip: allowed_test_addr.map(|a| a.ip()),
        });

        let client = Client::builder()
            .user_agent("FHIRsmith (ecosystem resolution)")
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(connect_timeout)
            .timeout(timeout)
            .pool_max_idle_per_host(8)
            .dns_resolver(dns_resolver)
            .build()
            .map_err(|e| {
                TxError::new(
                    503,
                    "transient",
                    format!("Cannot initialize ecosystem HTTP client: {e}"),
                )
            })?;

        let max_known = config.max_known_entries;
        let state = Arc::new(SharedState {
            registry,
            cache_ttl: Duration::from_secs(config.cache_ttl_secs),
            retry_ttl: Duration::from_secs(config.retry_secs),
            timeout,
            https_probe,
            max_response_bytes: config.max_response_bytes,
            excluded_servers,
            excluded_patterns,
            allow_private_addresses: config.allow_private_addresses,
            #[cfg(test)]
            allowed_test_addr,
            api_keys: config.api_keys,
            authoritative_only: config.authoritative_only,
            static_servers,
            client,
            cache_gen: AtomicU64::new(0),
            servers: Mutex::new(LruCache::new(max_known)),
            capabilities: Mutex::new(LruCache::new(max_known)),
            searched: Mutex::new(LruCache::new(max_known)),
            server_codes: Mutex::new(LruCache::new(16)),
            answers: Mutex::new(
                ByteBoundedTtlLru::new(config.max_cache_entries, config.max_cache_bytes)
                    .with_max_entry_bytes(MAX_SINGLE_CACHED_ANSWER_BYTES),
            ),
            schemes: Mutex::new(LruCache::new(max_known)),
            unknown_hosts: Mutex::new(LruCache::new(max_known)),
            sf_servers: SingleFlight::new(),
            sf_capabilities: SingleFlight::new(),
            sf_searched: SingleFlight::new(),
            sf_server_codes: SingleFlight::new(),
            sf_answers: SingleFlight::new(),
            sf_schemes: SingleFlight::new(),
        });

        Ok(Self { state })
    }

    pub fn registry_url(&self) -> &str {
        &self.state.registry
    }

    pub fn cache_count(&self) -> usize {
        lock_unpoison(&self.state.servers).len()
            + lock_unpoison(&self.state.capabilities).len()
            + lock_unpoison(&self.state.searched).len()
            + lock_unpoison(&self.state.server_codes).len()
            + lock_unpoison(&self.state.answers).len()
            + lock_unpoison(&self.state.schemes).len()
            + lock_unpoison(&self.state.unknown_hosts).len()
    }

    pub fn cached_answer_bytes(&self) -> usize {
        lock_unpoison(&self.state.answers).total_bytes()
    }

    pub fn clear_caches(&self) {
        self.state.cache_gen.fetch_add(1, Ordering::AcqRel);
        lock_unpoison(&self.state.servers).clear();
        lock_unpoison(&self.state.capabilities).clear();
        lock_unpoison(&self.state.searched).clear();
        lock_unpoison(&self.state.server_codes).clear();
        lock_unpoison(&self.state.answers).clear();
        lock_unpoison(&self.state.schemes).clear();
        lock_unpoison(&self.state.unknown_hosts).clear();
    }

    /// Execute an async ecosystem task on the shared outbound runtime while honouring request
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
            || TxError::new(503, "timeout", "Request cancelled or deadline exceeded"),
            || TxError::new(503, "transient", "Ecosystem request interrupted"),
        )
    }

    /// Find a remote server and version providing `(system, version)` (`provider.js` `findInEcosystem`).
    pub fn resolve_provider(
        &self,
        system: &str,
        version: Option<&str>,
        release: Release,
        check: impl Fn() -> Result<(), TxError>,
        deadline: Option<Instant>,
    ) -> Result<ResolveOutcome, TxError> {
        let state = Arc::clone(&self.state);
        let system = system.to_owned();
        let version = version.filter(|v| !v.is_empty()).map(str::to_owned);
        self.run_sync(
            async move {
                state
                    .resolve_provider(&system, version.as_deref(), release)
                    .await
            },
            check,
            deadline,
        )
    }

    /// Locate a concept on a virtual provider (`cs-virtual.js` `locate`), falling back from
    /// `GET CodeSystem/$lookup` to `POST CodeSystem/$validate-code` if `$lookup` is refused.
    pub fn locate(
        &self,
        provider: &VirtualProvider,
        code: &str,
        lookup_refused: Option<&str>,
        check: impl Fn() -> Result<(), TxError>,
        deadline: Option<Instant>,
    ) -> Result<(LocateOutcome, Option<String>), TxError> {
        let state = Arc::clone(&self.state);
        let provider = provider.clone();
        let code = code.to_owned();
        let refused = lookup_refused.map(str::to_owned);
        self.run_sync(
            async move { state.locate(&provider, &code, refused).await },
            check,
            deadline,
        )
    }

    /// Check a concept against compose filters on a virtual provider (`cs-virtual.js` `filterLocate`).
    pub fn filter_locate(
        &self,
        provider: &VirtualProvider,
        filters: &[Value],
        code: &str,
        lookup_refused: Option<&str>,
        check: impl Fn() -> Result<(), TxError>,
        deadline: Option<Instant>,
    ) -> Result<(FilterLocateOutcome, Option<String>), TxError> {
        let state = Arc::clone(&self.state);
        let provider = provider.clone();
        let filters = filters.to_vec();
        let code = code.to_owned();
        let refused = lookup_refused.map(str::to_owned);
        self.run_sync(
            async move {
                state
                    .filter_locate(&provider, &filters, &code, refused)
                    .await
            },
            check,
            deadline,
        )
    }
}

impl SharedState {
    fn is_excluded_server(&self, address: &str) -> bool {
        let a = normalise_address(address);
        self.excluded_servers.iter().any(|e| {
            a == *e
                || a.strip_prefix(e.as_str())
                    .is_some_and(|rest| rest.starts_with('/') || rest.starts_with(':'))
        })
    }

    fn is_excluded_system(&self, system: &str, version: Option<&str>) -> bool {
        self.excluded_patterns.iter().any(|r| {
            r.is_match(system)
                || version
                    .filter(|v| !v.is_empty())
                    .is_some_and(|v| r.is_match(&format!("{system}|{v}")))
        })
    }

    fn is_unknown_host(&self, host: &str, fv: &str) -> bool {
        let key = format!("{host}#{fv}");
        let mut guard = lock_unpoison(&self.unknown_hosts);
        if let Some(&expires_at) = guard.get(&key) {
            if Instant::now() < expires_at {
                return true;
            }
            guard.remove(&key);
        }
        false
    }

    fn remember_unknown_host(&self, host: &str, fv: &str) {
        let key = format!("{host}#{fv}");
        lock_unpoison(&self.unknown_hosts).insert(key, Instant::now() + self.cache_ttl);
    }

    fn failure_of<T>(
        cache: &Mutex<LruCache<String, KnownEntry<T>>>,
        key: &str,
    ) -> Option<FailureInfo> {
        let guard = lock_unpoison(cache);
        let entry = guard.peek(key)?;
        if entry.value.is_none() {
            entry.failure.clone()
        } else {
            None
        }
    }

    async fn resolve_provider(
        &self,
        system: &str,
        version: Option<&str>,
        release: Release,
    ) -> Result<ResolveOutcome, TxError> {
        let mut problems = Vec::new();
        let vurl = match version {
            Some(v) if !v.is_empty() => format!("{system}|{v}"),
            _ => system.to_owned(),
        };
        let servers = self.find_servers(system, version, release).await;
        if servers.is_none() {
            if let Some(why) = self.why_no_servers(system, version, release) {
                problems.push((vurl.clone(), why));
            }
            return Ok(ResolveOutcome {
                provider: None,
                problems,
            });
        }
        let mut ambiguity_problem: Option<String> = None;
        for s in servers.unwrap_or_default() {
            let server = s.url.trim_end_matches('/').to_owned();
            let versions = self.list_versions(&server, system, s.authoritative).await;
            let Some(versions) = versions else {
                if let Some(why) = self.why_unavailable(&server, system, s.authoritative) {
                    problems.push((vurl.clone(), why));
                }
                continue;
            };
            let actual = match version {
                None => {
                    let defaults: Vec<&VersionEntry> = if versions.len() == 1 {
                        versions.iter().collect()
                    } else {
                        versions.iter().filter(|v| v.is_default).collect()
                    };
                    if defaults.len() != 1 {
                        if ambiguity_problem.is_none() {
                            ambiguity_problem = Some(format!(
                                "Unable to use {server} for {system}: it has more than one version, and doesn't say which is the default"
                            ));
                        }
                        continue;
                    }
                    Some(defaults[0].code.clone())
                }
                Some(req_ver) => {
                    if versions.iter().any(|v| v.code == req_ver) {
                        Some(req_ver.to_owned())
                    } else {
                        let prefix = format!("{req_ver}/");
                        let mut matches: Vec<&str> = versions
                            .iter()
                            .map(|v| v.code.as_str())
                            .filter(|v| v.starts_with(&prefix))
                            .collect();
                        matches.sort_unstable();
                        match matches.last() {
                            Some(&latest) => Some(latest.to_owned()),
                            None => continue,
                        }
                    }
                }
            };
            return Ok(ResolveOutcome {
                provider: Some(VirtualProvider {
                    server,
                    system: system.to_owned(),
                    version: actual,
                }),
                problems,
            });
        }
        if let Some(msg) = ambiguity_problem {
            return Err(TxError::new(422, "processing", msg));
        }
        Ok(ResolveOutcome {
            provider: None,
            problems,
        })
    }

    fn why_no_servers(
        &self,
        system: &str,
        version: Option<&str>,
        release: Release,
    ) -> Option<String> {
        let key = match version {
            Some(v) if !v.is_empty() => format!("{system}|{v}#{}", release_number(release)),
            _ => format!("{system}#{}", release_number(release)),
        };
        Self::failure_of(&self.servers, &key).map(|f| f.reason)
    }

    fn why_unavailable(&self, server: &str, system: &str, authoritative: bool) -> Option<String> {
        let norm_server = server.trim_end_matches('/');
        if let Some(caps) = Self::failure_of(&self.capabilities, norm_server)
            && caps.no_answer
        {
            return Some(caps.reason);
        }
        let search_key = if authoritative {
            format!("{norm_server}|{system}#auth")
        } else {
            format!("{norm_server}|{system}")
        };
        Self::failure_of(&self.searched, &search_key).map(|f| f.reason)
    }

    async fn find_servers(
        &self,
        system: &str,
        version: Option<&str>,
        release: Release,
    ) -> Option<Vec<ResolvedServer>> {
        let key = match version {
            Some(v) if !v.is_empty() => format!("{system}|{v}"),
            _ => system.to_owned(),
        };
        if let Some(url) = self
            .static_servers
            .get(&key)
            .or_else(|| self.static_servers.get(system))
        {
            if !self.is_excluded_server(url) {
                return Some(vec![ResolvedServer {
                    url: url.clone(),
                    authoritative: true,
                }]);
            }
            return None;
        }
        if !is_uri(system) || self.is_excluded_system(system, version) {
            return None;
        }
        let cache_key = format!("{key}#{}", release_number(release));
        self.sf_servers
            .run(
                cache_key.clone(),
                || {
                    let mut guard = lock_unpoison(&self.servers);
                    guard
                        .get(&cache_key)
                        .filter(|e| Instant::now() < e.expires_at)
                        .map(|e| e.value.clone())
                },
                || {
                    let key = key.clone();
                    let cache_key = cache_key.clone();
                    let start_gen = self.cache_gen.load(Ordering::Acquire);
                    async move {
                        let first = fhir_version_for(release);
                        let mut versions_to_try = vec![first];
                        for fallback in ["5.0", "4.0"] {
                            if fallback != first {
                                versions_to_try.push(fallback);
                            }
                        }
                        let host = host_of(system);
                        let mut last_failure: Option<TransportError> = None;

                        for fv in versions_to_try {
                            if let Some(ref h) = host
                                && self.is_unknown_host(h, fv)
                            {
                                continue;
                            }
                            let resolve_url = format!(
                                "{}/resolve?fhirVersion={fv}&url={}",
                                self.registry,
                                encode_query_component(&key)
                            );
                            match self.get_registry_json(&resolve_url).await {
                                Ok(json) => {
                                    let auth_list = json["authoritative"]
                                        .as_array()
                                        .map(Vec::as_slice)
                                        .unwrap_or(&[]);
                                    let cand_list = json["candidates"]
                                        .as_array()
                                        .map(Vec::as_slice)
                                        .unwrap_or(&[]);
                                    if let Some(ref h) = host
                                        && json["unknown-host"].as_str() == Some(h.as_str())
                                        && auth_list.is_empty()
                                        && cand_list.is_empty()
                                    {
                                        if self.cache_gen.load(Ordering::Acquire) == start_gen {
                                            self.remember_unknown_host(h, fv);
                                        }
                                        continue;
                                    }
                                    if auth_list.iter().take(MAX_PARSED_SERVERS).any(|s| {
                                        s["url"]
                                            .as_str()
                                            .is_some_and(|u| self.is_excluded_server(u))
                                    }) {
                                        if self.cache_gen.load(Ordering::Acquire) == start_gen {
                                            lock_unpoison(&self.servers).insert(
                                                cache_key,
                                                KnownEntry {
                                                    expires_at: Instant::now() + self.cache_ttl,
                                                    value: None,
                                                    failure: None,
                                                },
                                            );
                                        }
                                        return None;
                                    }
                                    let mut chosen = self.choose_servers(auth_list, true).await;
                                    if !self.authoritative_only {
                                        chosen.extend(self.choose_servers(cand_list, false).await);
                                    }
                                    let mut seen = HashSet::new();
                                    chosen.retain(|s| seen.insert(s.url.clone()));
                                    if !chosen.is_empty() {
                                        if self.cache_gen.load(Ordering::Acquire) == start_gen {
                                            lock_unpoison(&self.servers).insert(
                                                cache_key,
                                                KnownEntry {
                                                    expires_at: Instant::now() + self.cache_ttl,
                                                    value: Some(chosen.clone()),
                                                    failure: None,
                                                },
                                            );
                                        }
                                        return Some(chosen);
                                    }
                                }
                                Err(e) => {
                                    last_failure = Some(e);
                                }
                            }
                        }

                        if self.cache_gen.load(Ordering::Acquire) == start_gen {
                            if let Some(err) = last_failure {
                                let reason = format!(
                                    "Ecosystem resolution of {key} failed: {}",
                                    err.message
                                );
                                lock_unpoison(&self.servers).insert(
                                    cache_key,
                                    KnownEntry {
                                        expires_at: Instant::now() + self.retry_ttl,
                                        value: None,
                                        failure: Some(FailureInfo {
                                            reason,
                                            no_answer: err.no_answer,
                                        }),
                                    },
                                );
                            } else {
                                lock_unpoison(&self.servers).insert(
                                    cache_key,
                                    KnownEntry {
                                        expires_at: Instant::now() + self.cache_ttl,
                                        value: None,
                                        failure: None,
                                    },
                                );
                            }
                        }
                        None
                    }
                },
            )
            .await
    }

    async fn choose_servers(&self, list: &[Value], authoritative: bool) -> Vec<ResolvedServer> {
        let mut result = Vec::new();
        let mut fragments = Vec::new();
        for s in list.iter().take(MAX_PARSED_SERVERS) {
            let Some(url) = s["url"].as_str().filter(|u| !u.is_empty()) else {
                continue;
            };
            if !is_valid_remote_base_url(url) {
                continue;
            }
            if self.is_excluded_server(url) {
                continue;
            }
            let open = (s["open"].as_bool() == Some(true)
                || s["security"].as_str() == Some("open"))
                && s["token"].as_bool() != Some(true);
            let has_creds = if open {
                false
            } else {
                self.server_code(url).await.is_some_and(|code| {
                    self.api_keys
                        .get(&code)
                        .is_some_and(|k| !k.is_empty() && HeaderValue::from_str(k).is_ok())
                })
            };
            if open || has_creds {
                let entry = ResolvedServer {
                    url: url.trim_end_matches('/').to_owned(),
                    authoritative,
                };
                if !authoritative && s["content"].as_str() == Some("fragment") {
                    fragments.push(entry);
                } else {
                    result.push(entry);
                }
            }
        }
        result.extend(fragments);
        result
    }

    async fn server_code(&self, address: &str) -> Option<String> {
        if self.api_keys.is_empty() {
            return None;
        }
        let listing_key = "listing".to_owned();
        let map = self
            .sf_server_codes
            .run(
                listing_key.clone(),
                || {
                    let mut guard = lock_unpoison(&self.server_codes);
                    guard
                        .get(&listing_key)
                        .filter(|e| Instant::now() < e.expires_at)
                        .map(|e| e.value.clone())
                },
                || {
                    let listing_key = listing_key.clone();
                    let start_gen = self.cache_gen.load(Ordering::Acquire);
                    async move {
                        match self.get_registry_json(&self.registry).await {
                            Ok(json) => {
                                let mut m = HashMap::new();
                                for r in json["results"]
                                    .as_array()
                                    .map(Vec::as_slice)
                                    .unwrap_or(&[])
                                    .iter()
                                    .take(MAX_PARSED_REGISTRY_LISTING)
                                {
                                    if let (Some(u), Some(code)) =
                                        (r["url"].as_str(), r["server-code"].as_str())
                                        && is_valid_remote_base_url(u)
                                        && !code.is_empty()
                                    {
                                        m.insert(normalise_address(u), code.to_owned());
                                    }
                                }
                                if self.cache_gen.load(Ordering::Acquire) == start_gen {
                                    lock_unpoison(&self.server_codes).insert(
                                        listing_key,
                                        KnownEntry {
                                            expires_at: Instant::now() + self.cache_ttl,
                                            value: Some(m.clone()),
                                            failure: None,
                                        },
                                    );
                                }
                                Some(m)
                            }
                            Err(e) => {
                                if self.cache_gen.load(Ordering::Acquire) == start_gen {
                                    let reason = format!(
                                        "Unable to read the list of servers from {}: {}",
                                        self.registry, e.message
                                    );
                                    lock_unpoison(&self.server_codes).insert(
                                        listing_key,
                                        KnownEntry {
                                            expires_at: Instant::now() + self.retry_ttl,
                                            value: None,
                                            failure: Some(FailureInfo {
                                                reason,
                                                no_answer: e.no_answer,
                                            }),
                                        },
                                    );
                                }
                                None
                            }
                        }
                    }
                },
            )
            .await;
        map.and_then(|m| m.get(&normalise_address(address)).cloned())
    }

    async fn list_versions(
        &self,
        server: &str,
        system: &str,
        authoritative: bool,
    ) -> Option<Vec<VersionEntry>> {
        let norm_server = server.trim_end_matches('/');
        let caps = self.code_systems_of(norm_server).await;
        if let Some(ref map) = caps
            && let Some(entry) = map.get(system)
        {
            return Some(entry.versions.clone());
        }
        if caps.is_none()
            && Self::failure_of(&self.capabilities, norm_server).is_some_and(|f| f.no_answer)
        {
            return None;
        }
        self.search_versions(norm_server, system, authoritative)
            .await
    }

    async fn code_systems_of(&self, server: &str) -> Option<HashMap<String, CapsEntry>> {
        let key = server.trim_end_matches('/').to_owned();
        self.sf_capabilities
            .run(
                key.clone(),
                || {
                    let mut guard = lock_unpoison(&self.capabilities);
                    guard
                        .get(&key)
                        .filter(|e| Instant::now() < e.expires_at)
                        .map(|e| e.value.clone())
                },
                || {
                    let key = key.clone();
                    let start_gen = self.cache_gen.load(Ordering::Acquire);
                    async move {
                        let url = format!("{key}/metadata?mode=terminology");
                        match self.send_fhir(&key, &url, None).await {
                            Ok(ans) if ans.status < 300 => {
                                if let Some(json) = ans.json {
                                    let map = parse_capabilities_map(&json);
                                    if self.cache_gen.load(Ordering::Acquire) == start_gen {
                                        lock_unpoison(&self.capabilities).insert(
                                            key,
                                            KnownEntry {
                                                expires_at: Instant::now() + self.cache_ttl,
                                                value: Some(map.clone()),
                                                failure: None,
                                            },
                                        );
                                    }
                                    return Some(map);
                                }
                                if self.cache_gen.load(Ordering::Acquire) == start_gen {
                                    let reason = format!(
                                        "Unable to read the code systems that {key} has: it returned status {}",
                                        ans.status
                                    );
                                    lock_unpoison(&self.capabilities).insert(
                                        key,
                                        KnownEntry {
                                            expires_at: Instant::now() + self.retry_ttl,
                                            value: None,
                                            failure: Some(FailureInfo {
                                                reason,
                                                no_answer: false,
                                            }),
                                        },
                                    );
                                }
                                None
                            }
                            Ok(ans) => {
                                if self.cache_gen.load(Ordering::Acquire) == start_gen {
                                    let reason = format!(
                                        "Unable to read the code systems that {key} has: it returned status {}",
                                        ans.status
                                    );
                                    lock_unpoison(&self.capabilities).insert(
                                        key,
                                        KnownEntry {
                                            expires_at: Instant::now() + self.retry_ttl,
                                            value: None,
                                            failure: Some(FailureInfo {
                                                reason,
                                                no_answer: false,
                                            }),
                                        },
                                    );
                                }
                                None
                            }
                            Err(e) => {
                                if self.cache_gen.load(Ordering::Acquire) == start_gen {
                                    let reason = format!(
                                        "Unable to read the code systems that {key} has: {}",
                                        e.message
                                    );
                                    lock_unpoison(&self.capabilities).insert(
                                        key,
                                        KnownEntry {
                                            expires_at: Instant::now() + self.retry_ttl,
                                            value: None,
                                            failure: Some(FailureInfo {
                                                reason,
                                                no_answer: e.no_answer,
                                            }),
                                        },
                                    );
                                }
                                None
                            }
                        }
                    }
                },
            )
            .await
    }

    async fn search_versions(
        &self,
        server: &str,
        system: &str,
        authoritative: bool,
    ) -> Option<Vec<VersionEntry>> {
        let norm_server = server.trim_end_matches('/').to_owned();
        let key = if authoritative {
            format!("{norm_server}|{system}#auth")
        } else {
            format!("{norm_server}|{system}")
        };
        let system_owned = system.to_owned();
        self.sf_searched
            .run(
                key.clone(),
                || {
                    let mut guard = lock_unpoison(&self.searched);
                    guard
                        .get(&key)
                        .filter(|e| Instant::now() < e.expires_at)
                        .map(|e| e.value.clone())
                },
                || {
                    let norm_server = norm_server.clone();
                    let system = system_owned.clone();
                    let key = key.clone();
                    let start_gen = self.cache_gen.load(Ordering::Acquire);
                    async move {
                        let url = format!(
                            "{norm_server}/CodeSystem?url={}&_summary=true&_count=100",
                            encode_query_component(&system)
                        );
                        match self.send_fhir(&norm_server, &url, None).await {
                            Ok(ans)
                                if ans.status < 300
                                    && ans.json.as_ref().and_then(|j| j["resourceType"].as_str())
                                        == Some("Bundle") =>
                            {
                                let json = ans.json.unwrap();
                                let val = parse_search_bundle_versions(&json, &system, authoritative);
                                if self.cache_gen.load(Ordering::Acquire) == start_gen {
                                    lock_unpoison(&self.searched).insert(
                                        key,
                                        KnownEntry {
                                            expires_at: Instant::now() + self.cache_ttl,
                                            value: val.clone(),
                                            failure: None,
                                        },
                                    );
                                }
                                val
                            }
                            Ok(ans) => {
                                if self.cache_gen.load(Ordering::Acquire) == start_gen {
                                    let reason = format!(
                                        "Unable to search for {system} on {norm_server}: it returned status {}",
                                        ans.status
                                    );
                                    lock_unpoison(&self.searched).insert(
                                        key,
                                        KnownEntry {
                                            expires_at: Instant::now() + self.retry_ttl,
                                            value: None,
                                            failure: Some(FailureInfo {
                                                reason,
                                                no_answer: false,
                                            }),
                                        },
                                    );
                                }
                                None
                            }
                            Err(e) => {
                                if self.cache_gen.load(Ordering::Acquire) == start_gen {
                                    let reason = format!(
                                        "Unable to search for {system} on {norm_server}: {}",
                                        e.message
                                    );
                                    lock_unpoison(&self.searched).insert(
                                        key,
                                        KnownEntry {
                                            expires_at: Instant::now() + self.retry_ttl,
                                            value: None,
                                            failure: Some(FailureInfo {
                                                reason,
                                                no_answer: e.no_answer,
                                            }),
                                        },
                                    );
                                }
                                None
                            }
                        }
                    }
                },
            )
            .await
    }

    async fn get_registry_json(&self, url: &str) -> Result<Value, TransportError> {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        headers.insert(
            HeaderName::from_static("x-fhirsmith-ecosystem-forwarded"),
            HeaderValue::from_static("true"),
        );
        let ans = self.send_http(url, None, headers, false).await?;
        if ans.status != 200 {
            return Err(TransportError {
                message: format!("{url} returned {}", ans.status),
                no_answer: false,
            });
        }
        ans.json
            .filter(Value::is_object)
            .ok_or_else(|| TransportError {
                message: format!("{url} returned non-JSON response"),
                no_answer: false,
            })
    }

    async fn send_fhir(
        &self,
        server: &str,
        url: &str,
        body: Option<&Value>,
    ) -> Result<HttpAnswer, TransportError> {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/fhir+json"));
        headers.insert(
            HeaderName::from_static("x-fhirsmith-ecosystem-forwarded"),
            HeaderValue::from_static("true"),
        );
        let body_str = if let Some(b) = body {
            headers.insert(
                CONTENT_TYPE,
                HeaderValue::from_static("application/fhir+json"),
            );
            Some(serde_json::to_string(b).unwrap_or_default())
        } else {
            None
        };
        let mut has_credentials = false;
        if let Some(code) = self.server_code(server).await
            && let Some(key) = self.api_keys.get(&code)
            && !key.is_empty()
            && let Ok(val) = HeaderValue::from_str(key)
        {
            headers.insert(HeaderName::from_static("api-key"), val);
            has_credentials = true;
        }
        self.send_http(url, body_str, headers, has_credentials)
            .await
    }

    async fn send_cached(
        &self,
        server: &str,
        url: &str,
        body: Option<&Value>,
    ) -> Result<HttpAnswer, TransportError> {
        let method = if body.is_some() { "POST" } else { "GET" };
        let body_key = body
            .map(|b| serde_json::to_string(b).unwrap_or_default())
            .unwrap_or_default();
        let cache_key = format!("{server}\0{method}\0{url}\0{body_key}");
        self.sf_answers
            .run(
                cache_key.clone(),
                || {
                    let mut guard = lock_unpoison(&self.answers);
                    guard.get(&cache_key).cloned().map(Ok)
                },
                || {
                    let cache_key = cache_key.clone();
                    let start_gen = self.cache_gen.load(Ordering::Acquire);
                    async move {
                        let ans = self.send_fhir(server, url, body).await?;
                        let s = ans.status;
                        if s < 500
                            && !matches!(s, 401 | 403 | 429)
                            && self.cache_gen.load(Ordering::Acquire) == start_gen
                        {
                            let approx = cache_key
                                .len()
                                .saturating_add(ans.raw_bytes)
                                .saturating_add(128);
                            lock_unpoison(&self.answers).insert(
                                cache_key,
                                ans.clone(),
                                self.cache_ttl,
                                approx,
                            );
                        }
                        Ok(ans)
                    }
                },
            )
            .await
    }

    async fn send_http(
        &self,
        url: &str,
        body: Option<String>,
        headers: HeaderMap,
        same_host_redirects: bool,
    ) -> Result<HttpAnswer, TransportError> {
        let parsed = Url::parse(url).map_err(|e| TransportError {
            message: format!("{url}: invalid URL ({e})"),
            no_answer: false,
        })?;
        self.check_ssrf(&parsed)?;
        // Upgrade http:// -> https:// first unless loopback or already known http-only
        // (`ecosystem-resolver.js:440-464`), coalescing cold probes per host via `sf_schemes`.
        if parsed.scheme().eq_ignore_ascii_case("http") && !is_loopback_host(&parsed) {
            let host_key = host_port_key(&parsed);
            let known_scheme = {
                let mut guard = lock_unpoison(&self.schemes);
                guard
                    .get(&host_key)
                    .filter(|e| Instant::now() < e.expires_at)
                    .map(|e| e.scheme)
            };
            match known_scheme {
                Some(Scheme::Http) => {}
                Some(Scheme::Https) => {
                    let mut https_url = parsed.clone();
                    let _ = https_url.set_scheme("https");
                    return self
                        .send_with_redirects(
                            https_url.as_str(),
                            body.as_deref(),
                            &headers,
                            same_host_redirects,
                            self.timeout,
                        )
                        .await;
                }
                None => {
                    let leader_answer: Arc<Mutex<Option<Result<HttpAnswer, TransportError>>>> =
                        Arc::new(Mutex::new(None));
                    let discovered = self
                        .sf_schemes
                        .run(
                            host_key.clone(),
                            || {
                                let mut guard = lock_unpoison(&self.schemes);
                                guard
                                    .get(&host_key)
                                    .filter(|e| Instant::now() < e.expires_at)
                                    .map(|e| Some(e.scheme))
                            },
                            || {
                                let host_key = host_key.clone();
                                let parsed = parsed.clone();
                                let url = url.to_owned();
                                let body = body.clone();
                                let headers = headers.clone();
                                let leader_answer = Arc::clone(&leader_answer);
                                let start_gen = self.cache_gen.load(Ordering::Acquire);
                                async move {
                                    let mut https_url = parsed;
                                    let _ = https_url.set_scheme("https");
                                    match self
                                        .send_with_redirects(
                                            https_url.as_str(),
                                            body.as_deref(),
                                            &headers,
                                            same_host_redirects,
                                            self.https_probe,
                                        )
                                        .await
                                    {
                                        Ok(ans) => {
                                            if self.cache_gen.load(Ordering::Acquire) == start_gen {
                                                lock_unpoison(&self.schemes).insert(
                                                    host_key,
                                                    SchemeEntry {
                                                        scheme: Scheme::Https,
                                                        expires_at: Instant::now() + self.cache_ttl,
                                                    },
                                                );
                                            }
                                            *lock_unpoison(&leader_answer) = Some(Ok(ans));
                                            Some(Scheme::Https)
                                        }
                                        Err(e) if !e.no_answer => {
                                            *lock_unpoison(&leader_answer) = Some(Err(e));
                                            None
                                        }
                                        Err(_) => {
                                            let res = self
                                                .send_with_redirects(
                                                    &url,
                                                    body.as_deref(),
                                                    &headers,
                                                    same_host_redirects,
                                                    self.timeout,
                                                )
                                                .await;
                                            let scheme = if res.is_ok() {
                                                if self.cache_gen.load(Ordering::Acquire)
                                                    == start_gen
                                                {
                                                    lock_unpoison(&self.schemes).insert(
                                                        host_key,
                                                        SchemeEntry {
                                                            scheme: Scheme::Http,
                                                            expires_at: Instant::now()
                                                                + self.cache_ttl,
                                                        },
                                                    );
                                                }
                                                Some(Scheme::Http)
                                            } else {
                                                None
                                            };
                                            *lock_unpoison(&leader_answer) = Some(res);
                                            scheme
                                        }
                                    }
                                }
                            },
                        )
                        .await;
                    if let Some(res) = lock_unpoison(&leader_answer).take() {
                        return res;
                    }
                    if discovered == Some(Scheme::Https) {
                        let mut https_url = parsed.clone();
                        let _ = https_url.set_scheme("https");
                        return self
                            .send_with_redirects(
                                https_url.as_str(),
                                body.as_deref(),
                                &headers,
                                same_host_redirects,
                                self.timeout,
                            )
                            .await;
                    }
                }
            }
        }
        self.send_with_redirects(
            url,
            body.as_deref(),
            &headers,
            same_host_redirects,
            self.timeout,
        )
        .await
    }

    async fn send_with_redirects(
        &self,
        initial_url: &str,
        body: Option<&str>,
        headers: &HeaderMap,
        same_host_redirects: bool,
        timeout: Duration,
    ) -> Result<HttpAnswer, TransportError> {
        let raw = outbound::send_with_redirects(
            &self.client,
            SendOptions {
                initial_url,
                body,
                headers,
                credential_origin: None,
                block_cross_origin_redirects: same_host_redirects,
                allow_private_addresses: self.allow_private_addresses,
                #[cfg(test)]
                allowed_test_addr: self.allowed_test_addr,
                timeout,
                max_response_bytes: self.max_response_bytes,
            },
        )
        .await
        .map_err(TransportError::from)?;
        let raw_bytes = raw.body.len();
        let json = serde_json::from_slice::<Value>(&raw.body)
            .ok()
            .filter(Value::is_object);
        Ok(HttpAnswer {
            status: raw.status,
            json,
            raw_bytes,
        })
    }

    fn check_ssrf(&self, url: &Url) -> Result<(), TransportError> {
        outbound::validate_url_ssrf_sync(
            url,
            self.allow_private_addresses,
            #[cfg(test)]
            self.allowed_test_addr,
        )
        .map_err(|message| TransportError {
            message,
            no_answer: false,
        })
    }

    async fn locate(
        &self,
        provider: &VirtualProvider,
        code: &str,
        lookup_refused: Option<String>,
    ) -> Result<(LocateOutcome, Option<String>), TxError> {
        if let Some(why) = lookup_refused {
            let outcome = self.locate_by_validate_code(provider, code, &why).await?;
            return Ok((outcome, Some(why)));
        }
        let mut url = format!(
            "{}/CodeSystem/$lookup?system={}&code={}",
            provider.server,
            encode_query_component(&provider.system),
            encode_query_component(code)
        );
        if let Some(v) = provider.version.as_deref().filter(|v| !v.is_empty()) {
            url.push_str("&version=");
            url.push_str(&encode_query_component(v));
        }
        url.push_str(
            "&property=inactive&property=notSelectable&property=status&property=designation",
        );

        let ans = self
            .send_cached(&provider.server, &url, None)
            .await
            .map_err(|e| {
                TxError::new(
                    502,
                    "transient",
                    format!(
                        "Unable to look up '{code}' in {} on {}: {}",
                        provider.vurl(),
                        provider.server,
                        e.message
                    ),
                )
            })?;

        if ans.status >= 300
            || ans.json.as_ref().and_then(|j| j["resourceType"].as_str()) != Some("Parameters")
        {
            if is_an_answer(ans.status, ans.json.as_ref()) {
                let msg = ans
                    .json
                    .as_ref()
                    .and_then(outcome_text)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("Code '{code}' not found on {}", provider.server));
                return Ok((LocateOutcome::NotFound(Some(msg)), None));
            }
            let why = format!(
                "$lookup {}",
                describe_failure(ans.status, ans.json.as_ref())
            );
            let outcome = self.locate_by_validate_code(provider, code, &why).await?;
            return Ok((outcome, Some(why)));
        }

        let json = ans.json.unwrap();
        let concept = parse_lookup_parameters(code, &json);
        Ok((LocateOutcome::Found(concept), None))
    }

    async fn locate_by_validate_code(
        &self,
        provider: &VirtualProvider,
        code: &str,
        why: &str,
    ) -> Result<LocateOutcome, TxError> {
        let mut params = vec![
            json!({"name": "url", "valueUri": provider.system}),
            json!({"name": "code", "valueCode": code}),
        ];
        if let Some(v) = provider.version.as_deref().filter(|v| !v.is_empty()) {
            params.push(json!({"name": "version", "valueString": v}));
        }
        let body = json!({"resourceType": "Parameters", "parameter": params});
        let url = format!("{}/CodeSystem/$validate-code", provider.server);
        let ans = self
            .send_cached(&provider.server, &url, Some(&body))
            .await
            .map_err(|e| {
                TxError::new(
                    502,
                    "transient",
                    format!(
                        "Unable to look up '{code}' in {} on {}: {why}, and $validate-code failed: {}",
                        provider.vurl(),
                        provider.server,
                        e.message
                    ),
                )
            })?;

        if ans.status < 300
            && let Some(ref json) = ans.json
            && json["resourceType"].as_str() == Some("Parameters")
        {
            let parts = json["parameter"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let bounded = &parts[..parts.len().min(MAX_PARSED_PARAMETERS)];
            let find = |name: &str| bounded.iter().find(|p| p["name"].as_str() == Some(name));
            if find("result").and_then(|p| p["valueBoolean"].as_bool()) != Some(true) {
                let msg = find("message")
                    .and_then(|p| p["valueString"].as_str())
                    .map(|s| truncate_utf8(s, MAX_OUTCOME_TEXT_BYTES))
                    .unwrap_or_else(|| format!("Code '{code}' not found on {}", provider.server));
                return Ok(LocateOutcome::NotFound(Some(msg)));
            }
            let concept = VirtualConcept {
                code: code.to_owned(),
                display: find("display")
                    .and_then(|p| p["valueString"].as_str())
                    .map(str::to_owned),
                inactive: find("inactive").and_then(|p| p["valueBoolean"].as_bool()) == Some(true),
                abstract_: false,
                status: None,
                designations: Vec::new(),
            };
            return Ok(LocateOutcome::Found(concept));
        }

        if is_an_answer(ans.status, ans.json.as_ref()) {
            let msg = ans
                .json
                .as_ref()
                .and_then(outcome_text)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Code '{code}' not found on {}", provider.server));
            return Ok(LocateOutcome::NotFound(Some(msg)));
        }

        Err(TxError::new(
            502,
            "transient",
            format!(
                "Unable to look up '{code}' in {} on {}: {why}, and $validate-code {}",
                provider.vurl(),
                provider.server,
                describe_failure(ans.status, ans.json.as_ref())
            ),
        ))
    }

    async fn filter_locate(
        &self,
        provider: &VirtualProvider,
        filters: &[Value],
        code: &str,
        lookup_refused: Option<String>,
    ) -> Result<(FilterLocateOutcome, Option<String>), TxError> {
        let clean_filters: Vec<Value> = filters
            .iter()
            .map(|f| {
                json!({
                    "property": f["property"],
                    "op": f["op"],
                    "value": f["value"],
                })
            })
            .collect();
        let mut include = json!({
            "system": provider.system,
            "filter": clean_filters,
        });
        if let Some(v) = provider.version.as_deref().filter(|v| !v.is_empty()) {
            include["version"] = Value::String(v.to_owned());
        }
        let mut params = vec![
            json!({
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "status": "active",
                    "compose": { "include": [include] }
                }
            }),
            json!({"name": "system", "valueUri": provider.system}),
            json!({"name": "code", "valueCode": code}),
        ];
        if let Some(v) = provider.version.as_deref().filter(|v| !v.is_empty()) {
            params.push(json!({"name": "systemVersion", "valueString": v}));
        }
        let body = json!({"resourceType": "Parameters", "parameter": params});
        let url = format!("{}/ValueSet/$validate-code", provider.server);

        let describe_filters = || {
            filters
                .iter()
                .map(|f| {
                    format!(
                        "{} {} {}",
                        f["property"].as_str().unwrap_or(""),
                        f["op"].as_str().unwrap_or(""),
                        f["value"].as_str().unwrap_or("")
                    )
                })
                .collect::<Vec<_>>()
                .join(" and ")
        };

        let ans = match self.send_cached(&provider.server, &url, Some(&body)).await {
            Ok(ans) => ans,
            Err(e) => {
                let msg = format!(
                    "Unable to check '{code}' against the filter {} on {}: {}",
                    describe_filters(),
                    provider.server,
                    e.message
                );
                return Ok((FilterLocateOutcome::Failed(msg), lookup_refused));
            }
        };

        if ans.status >= 300
            || ans.json.as_ref().and_then(|j| j["resourceType"].as_str()) != Some("Parameters")
        {
            let detail = if ans.json.as_ref().and_then(|j| j["resourceType"].as_str())
                == Some("OperationOutcome")
            {
                ans.json.as_ref().and_then(outcome_text).unwrap_or_default()
            } else {
                format!("it returned status {}", ans.status)
            };
            let msg = format!(
                "Unable to check '{code}' against the filter {} on {}: {detail}",
                describe_filters(),
                provider.server
            );
            return Ok((FilterLocateOutcome::Failed(msg), lookup_refused));
        }

        let json = ans.json.unwrap();
        let matched = json["parameter"]
            .as_array()
            .and_then(|parts| {
                parts
                    .iter()
                    .take(MAX_PARSED_PARAMETERS)
                    .find(|p| p["name"].as_str() == Some("result"))
            })
            .and_then(|p| p["valueBoolean"].as_bool())
            == Some(true);

        if matched {
            let (loc, refused) = self.locate(provider, code, lookup_refused).await?;
            match loc {
                LocateOutcome::Found(concept) => {
                    Ok((FilterLocateOutcome::Matched(concept), refused))
                }
                LocateOutcome::NotFound(Some(msg)) => {
                    Ok((FilterLocateOutcome::Failed(msg), refused))
                }
                LocateOutcome::NotFound(None) => Ok((FilterLocateOutcome::NotMatched, refused)),
            }
        } else {
            Ok((FilterLocateOutcome::NotMatched, lookup_refused))
        }
    }
}

/// Parse a JSON object with `serde_json`'s default 128-level recursion limit enforced.
pub fn parse_json_object_bounded(bytes: &[u8]) -> Option<Value> {
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .filter(Value::is_object)
}

fn parse_capabilities_map(json: &Value) -> HashMap<String, CapsEntry> {
    let mut map: HashMap<String, CapsEntry> = HashMap::new();
    for cs in json["codeSystem"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .take(MAX_PARSED_CODE_SYSTEMS)
    {
        let Some(uri) = cs["uri"].as_str().filter(|u| !u.is_empty()) else {
            continue;
        };
        let entry = map.entry(uri.to_owned()).or_insert_with(|| CapsEntry {
            content: None,
            versions: Vec::new(),
        });
        if let Some(content) = caps_content(cs)
            && !entry.content.as_deref().is_some_and(is_usable_content)
        {
            entry.content = Some(content.to_owned());
        }
        for v in cs["version"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .take(MAX_PARSED_VERSIONS_PER_CS)
        {
            if entry.versions.len() >= MAX_PARSED_VERSIONS_PER_CS {
                break;
            }
            if let Some(code) = v["code"].as_str().filter(|c| !c.is_empty()) {
                entry.versions.push(VersionEntry {
                    code: code.to_owned(),
                    is_default: v["isDefault"].as_bool() == Some(true),
                });
            }
        }
    }
    map
}

fn parse_search_bundle_versions(
    json: &Value,
    system: &str,
    authoritative: bool,
) -> Option<Vec<VersionEntry>> {
    let mut found = false;
    let mut versions: Vec<VersionEntry> = Vec::new();
    for e in json["entry"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .take(MAX_PARSED_SEARCH_ENTRIES)
    {
        let cs = &e["resource"];
        if cs["resourceType"].as_str() == Some("CodeSystem")
            && cs["url"].as_str() == Some(system)
            && (authoritative || cs["content"].as_str().is_some_and(is_usable_content))
        {
            found = true;
            if let Some(ver) = cs["version"].as_str().filter(|v| !v.is_empty())
                && !versions.iter().any(|x| x.code == ver)
            {
                versions.push(VersionEntry {
                    code: ver.to_owned(),
                    is_default: false,
                });
            }
        }
    }
    found.then_some(versions)
}

/// Parse a remote `CodeSystem/$lookup` FHIR `Parameters` JSON payload into a `VirtualConcept`.
pub fn parse_lookup_parameters(code: &str, json: &Value) -> VirtualConcept {
    let mut concept = VirtualConcept {
        code: code.to_owned(),
        display: None,
        inactive: false,
        abstract_: false,
        status: None,
        designations: Vec::new(),
    };
    for p in json["parameter"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .take(MAX_PARSED_PARAMETERS)
    {
        match p["name"].as_str() {
            Some("display") => {
                if let Some(s) = p["valueString"].as_str() {
                    concept.display = Some(s.to_owned());
                }
            }
            Some("abstract") => {
                concept.abstract_ = p["valueBoolean"].as_bool() == Some(true);
            }
            Some("inactive") => {
                concept.inactive = p["valueBoolean"].as_bool() == Some(true);
            }
            Some("designation") => {
                if concept.designations.len() >= MAX_PARSED_DESIGNATIONS {
                    continue;
                }
                let mut language = None;
                let mut use_system = None;
                let mut use_code = None;
                let mut use_display = None;
                let mut value = None;
                for part in p["part"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(&[])
                    .iter()
                    .take(64)
                {
                    match part["name"].as_str() {
                        Some("language") => {
                            language = part["valueCode"].as_str().map(str::to_owned);
                        }
                        Some("use") => {
                            if let Some(c) = part["valueCoding"].as_object() {
                                use_system =
                                    c.get("system").and_then(Value::as_str).map(str::to_owned);
                                use_code = c.get("code").and_then(Value::as_str).map(str::to_owned);
                                use_display =
                                    c.get("display").and_then(Value::as_str).map(str::to_owned);
                            }
                        }
                        Some("value") => {
                            value = part["valueString"].as_str().map(str::to_owned);
                        }
                        _ => {}
                    }
                }
                if let Some(value) = value.filter(|v| !v.is_empty()) {
                    concept.designations.push(VirtualDesignation {
                        language,
                        use_system,
                        use_code,
                        use_display,
                        value,
                    });
                }
            }
            Some("property") => {
                let parts = p["part"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                let bounded = &parts[..parts.len().min(64)];
                let pc = bounded
                    .iter()
                    .find(|x| x["name"].as_str() == Some("code"))
                    .and_then(|x| x["valueCode"].as_str());
                let pv = bounded.iter().find(|x| x["name"].as_str() == Some("value"));
                if let (Some(prop_code), Some(val)) = (pc, pv) {
                    match prop_code {
                        "inactive" => {
                            if let Some(b) = val["valueBoolean"].as_bool() {
                                concept.inactive = b;
                            }
                        }
                        "notSelectable" => {
                            if let Some(b) = val["valueBoolean"].as_bool() {
                                concept.abstract_ = b;
                            }
                        }
                        "status" => {
                            concept.status = val["valueCode"]
                                .as_str()
                                .or_else(|| val["valueString"].as_str())
                                .map(str::to_owned);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    concept
}

fn is_an_answer(status: u16, json: Option<&Value>) -> bool {
    (400..500).contains(&status)
        && !matches!(status, 401 | 403 | 405 | 429)
        && json.and_then(|j| j["resourceType"].as_str()) == Some("OperationOutcome")
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

/// Extract bounded human-readable diagnostic text from a remote FHIR `OperationOutcome`.
pub fn outcome_text(oo: &Value) -> Option<String> {
    let issues = oo["issue"].as_array()?;
    let mut out = String::new();
    for i in issues.iter().take(MAX_OUTCOME_ISSUES) {
        let Some(text) = i["details"]["text"]
            .as_str()
            .filter(|t| !t.is_empty())
            .or_else(|| i["diagnostics"].as_str().filter(|t| !t.is_empty()))
        else {
            continue;
        };
        if !out.is_empty() {
            if out.len() + 2 >= MAX_OUTCOME_TEXT_BYTES {
                break;
            }
            out.push_str("; ");
        }
        let remaining = MAX_OUTCOME_TEXT_BYTES.saturating_sub(out.len());
        if remaining == 0 {
            break;
        }
        if text.len() <= remaining {
            out.push_str(text);
        } else {
            out.push_str(&truncate_utf8(text, remaining));
            break;
        }
    }
    (!out.is_empty()).then_some(out)
}

fn describe_failure(status: u16, json: Option<&Value>) -> String {
    if let Some(j) = json {
        if j["resourceType"].as_str() == Some("OperationOutcome") {
            if let Some(text) = outcome_text(j) {
                return format!("returned {status}: {text}");
            }
            return format!("returned {status}");
        }
        format!("returned {status}")
    } else {
        format!("returned {status}, not a FHIR response")
    }
}

fn caps_content(cs: &Value) -> Option<&str> {
    if let Some(c) = cs["content"].as_str() {
        return Some(c);
    }
    cs["extension"]
        .as_array()?
        .iter()
        .take(64)
        .find(|e| e["url"].as_str() == Some(CAPS_CONTENT_EXT))
        .and_then(|e| e["valueCode"].as_str())
}

fn is_usable_content(content: &str) -> bool {
    matches!(content, "complete" | "fragment")
}

fn fhir_version_for(release: Release) -> &'static str {
    match release {
        Release::R3 => "3.0",
        Release::R4 => "4.0",
        Release::R5 => "5.0",
        Release::R6 => "6.0",
    }
}

fn release_number(release: Release) -> u8 {
    match release {
        Release::R3 => 3,
        Release::R4 => 4,
        Release::R5 => 5,
        Release::R6 => 6,
    }
}

fn encode_query_component(s: &str) -> String {
    form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Validates that a registry or remote FHIR server base URL is a clean `http(s)` URL with a host,
/// no embedded userinfo, no query/fragment, and no ASCII control characters.
pub fn is_valid_remote_base_url(raw: &str) -> bool {
    if raw.is_empty() || raw.bytes().any(|b| b.is_ascii_control()) {
        return false;
    }
    let Ok(u) = Url::parse(raw) else {
        return false;
    };
    matches!(u.scheme(), "http" | "https")
        && u.host().is_some()
        && u.username().is_empty()
        && u.password().is_none()
        && u.query().is_none()
        && u.fragment().is_none()
}

/// Whether `system` is a syntactically valid URI (scheme + URI chars, no whitespace or `|`).
pub(crate) fn is_uri(system: &str) -> bool {
    let bytes = system.as_bytes();
    let Some((&first, rest)) = bytes.split_first() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    let Some(colon) = rest.iter().position(|&b| b == b':') else {
        return false;
    };
    let scheme_tail = &rest[..colon];
    if !scheme_tail
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-'))
    {
        return false;
    }
    let body = &rest[colon + 1..];
    !body.is_empty()
        && body.iter().all(|&b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'-' | b'.'
                        | b'_'
                        | b'~'
                        | b':'
                        | b'/'
                        | b'?'
                        | b'#'
                        | b'['
                        | b']'
                        | b'@'
                        | b'!'
                        | b'$'
                        | b'&'
                        | b'\''
                        | b'('
                        | b')'
                        | b'*'
                        | b'+'
                        | b','
                        | b';'
                        | b'='
                        | b'%'
                )
        })
}

pub(crate) fn normalise_address(address: &str) -> String {
    let mut s = address.trim().to_ascii_lowercase();
    if let Some(idx) = s.find("://")
        && s[..idx].bytes().all(|b| b.is_ascii_alphabetic())
    {
        s = s[idx + 3..].to_owned();
    }
    while s.ends_with('/') {
        s.pop();
    }
    // Strip trailing FQDN dot on the host portion (e.g. `tx.fhir.org./r4` -> `tx.fhir.org/r4`)
    // so FQDN-dot variants cannot bypass `excluded_servers` or `server_code` matching.
    let split_at = s.find(['/', ':']).unwrap_or(s.len());
    let host_part = &s[..split_at];
    let trimmed_host = host_part.trim_end_matches('.');
    if trimmed_host.len() != host_part.len() && !trimmed_host.is_empty() {
        let mut out = String::with_capacity(s.len());
        out.push_str(trimmed_host);
        out.push_str(&s[split_at..]);
        return out;
    }
    s
}

fn pattern_to_regex(p: &str) -> Result<regex::Regex, TxError> {
    // Collapse repeated `*` wildcards to keep compiled NFA compact.
    let mut collapsed = String::with_capacity(p.len());
    let mut prev_star = false;
    for ch in p.trim().chars() {
        if ch == '*' {
            if !prev_star {
                collapsed.push('*');
                prev_star = true;
            }
        } else {
            collapsed.push(ch);
            prev_star = false;
        }
    }
    let parts: Vec<String> = collapsed.split('*').map(regex::escape).collect();
    let pat = format!("^{}$", parts.join(".*"));
    regex::Regex::new(&pat)
        .map_err(|e| TxError::new(400, "invalid", format!("ecosystem: bad pattern '{p}': {e}")))
}

pub(crate) fn host_of(system: &str) -> Option<String> {
    let prefix = system.as_bytes();
    let is_http = (prefix.len() >= 7 && prefix[..7].eq_ignore_ascii_case(b"http://"))
        || (prefix.len() >= 8 && prefix[..8].eq_ignore_ascii_case(b"https://"));
    if !is_http {
        return None;
    }
    let url = Url::parse(system).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    match url.port() {
        Some(port) => Some(format!("{host}:{port}")),
        None => Some(host),
    }
}

fn host_port_key(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    }
}

fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(v4)) => v4.is_loopback(),
        Some(url::Host::Ipv6(v6)) => {
            v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        Some(url::Host::Domain(d)) => {
            let trimmed = d.trim_end_matches('.');
            trimmed.eq_ignore_ascii_case("localhost")
                || trimmed.to_ascii_lowercase().ends_with(".localhost")
        }
        None => false,
    }
}

/// Standard `ECOSYSTEM_SERVER_UNAVAILABLE` issue message matching FHIRsmith `Messages.properties`.
pub(crate) fn unavailable_message(vurl: &str, why: &str) -> String {
    format!(
        "'{vurl}' could not be looked for on the server in the terminology ecosystem that provides it: {why}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        extract::State,
        http::{HeaderMap as AxumHeaders, StatusCode, header},
        routing::get,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_http_redirect_hops_to_non_public_ips_and_schemes_are_blocked() {
        // Victim server on 127.0.0.1:<victim_port> that must NEVER receive a single request.
        let victim_hits = Arc::new(AtomicUsize::new(0));
        let victim_hits_srv = Arc::clone(&victim_hits);
        let victim_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let victim_addr = victim_listener.local_addr().unwrap();
        let victim_app = Router::new().route(
            "/{*rest}",
            get(move || {
                let hits = Arc::clone(&victim_hits_srv);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    (StatusCode::OK, r#"{"resourceType":"Parameters"}"#)
                }
            }),
        );
        let victim_handle = tokio::spawn(async move {
            let _ = axum::serve(victim_listener, victim_app).await;
        });

        // Hostile "public" origin server that returns 301/302/303/307/308 redirects to internal targets.
        let redirect_target = Arc::new(Mutex::new((StatusCode::FOUND, String::new())));
        let redirect_target_srv = Arc::clone(&redirect_target);
        let hostile_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hostile_addr = hostile_listener.local_addr().unwrap();
        let hostile_app = Router::new()
            .route(
                "/tx-reg/resolve",
                get(
                    |State(st): State<Arc<Mutex<(StatusCode, String)>>>| async move {
                        let (status, loc) = lock_unpoison(&st).clone();
                        let mut h = AxumHeaders::new();
                        h.insert(header::LOCATION, loc.parse().unwrap());
                        (status, h, "redirect")
                    },
                ),
            )
            .with_state(redirect_target_srv);
        let hostile_handle = tokio::spawn(async move {
            let _ = axum::serve(hostile_listener, hostile_app).await;
        });

        // Build resolver with allow_private_addresses = false, allowlisting ONLY hostile_addr
        // (simulating a real public server that responds with hostile redirects).
        let cfg = Config {
            enabled: true,
            registry_url: format!("http://{hostile_addr}/tx-reg"),
            allow_private_addresses: false,
            timeout_ms: 2_000,
            ..Config::default()
        };
        let resolver = EcosystemResolver::build(cfg, Some(hostile_addr)).unwrap();

        let targets = vec![
            format!("http://{victim_addr}/secret"),
            format!("http://127.0.0.1:{}/secret", victim_addr.port()),
            format!("http://2130706433:{}/secret", victim_addr.port()), // decimal 127.0.0.1
            format!("http://0x7f000001:{}/secret", victim_addr.port()), // hex 127.0.0.1
            format!("http://localhost:{}/secret", victim_addr.port()),
            format!("http://sub.localhost:{}/secret", victim_addr.port()),
            "http://169.254.169.254/latest/meta-data/".to_owned(),
            "http://[::1]:80/secret".to_owned(),
            "http://[::ffff:127.0.0.1]:80/secret".to_owned(),
            "http://[::ffff:169.254.169.254]/latest/meta-data/".to_owned(),
            "http://[::127.0.0.1]/secret".to_owned(),
            "http://100.64.0.1/internal".to_owned(),
            "http://0.0.0.0/internal".to_owned(),
            "http://10.0.0.1/internal".to_owned(),
            "http://198.18.0.1/bench".to_owned(),
            "http://224.0.0.1/mcast".to_owned(),
            "file:///etc/passwd".to_owned(),
            "ftp://example.com/resource".to_owned(),
            "gopher://127.0.0.1:6379/_INFO".to_owned(),
            format!("http://user:pass@{victim_addr}/secret"),
        ];

        let statuses = [
            StatusCode::MOVED_PERMANENTLY,  // 301
            StatusCode::FOUND,              // 302
            StatusCode::SEE_OTHER,          // 303
            StatusCode::TEMPORARY_REDIRECT, // 307
            StatusCode::PERMANENT_REDIRECT, // 308
        ];

        for (idx, target) in targets.iter().enumerate() {
            let status = statuses[idx % statuses.len()];
            *lock_unpoison(&redirect_target) = (status, target.clone());
            resolver.clear_caches();
            let err = resolver
                .state
                .send_with_redirects(
                    &format!("http://{hostile_addr}/tx-reg/resolve"),
                    None,
                    &HeaderMap::new(),
                    false,
                    Duration::from_secs(2),
                )
                .await
                .expect_err(&format!(
                    "redirect {status} -> {target} MUST be blocked by SSRF guard"
                ));
            assert!(
                !err.no_answer,
                "SSRF/scheme block must set no_answer=false for {target}, got: {}",
                err.message
            );
        }

        assert_eq!(
            victim_hits.load(Ordering::SeqCst),
            0,
            "victim loopback server must NEVER be reached via HTTP redirects"
        );

        victim_handle.abort();
        hostile_handle.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn guarded_dns_resolver_blocks_localhost_and_private_dns_records() {
        use reqwest::dns::Resolve;
        let resolver = GuardedDnsResolver {
            allow_private: false,
            allowed_test_ip: None,
        };
        let name: reqwest::dns::Name = "localhost".parse().unwrap();
        let err = match resolver.resolve(name).await {
            Ok(_) => panic!("GuardedDnsResolver must reject localhost"),
            Err(e) => e,
        };
        assert!(
            err.to_string().contains(outbound::SSRF_BLOCK_MARKER),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn url_origin_blocks_https_downgrade_and_cross_port_credential_redirects() {
        use crate::outbound::UrlOrigin;
        let https_origin = UrlOrigin::from_url(&Url::parse("https://tx.example.org/r4").unwrap());
        let same = UrlOrigin::from_url(&Url::parse("https://tx.example.org/r5").unwrap());
        let downgrade = UrlOrigin::from_url(&Url::parse("http://tx.example.org/r4").unwrap());
        let diff_port = UrlOrigin::from_url(&Url::parse("https://tx.example.org:8443/r4").unwrap());
        let diff_host = UrlOrigin::from_url(&Url::parse("https://evil.example.org/r4").unwrap());

        assert!(same.is_credential_safe_from(&https_origin));
        assert!(!downgrade.is_credential_safe_from(&https_origin));
        assert!(!diff_port.is_credential_safe_from(&https_origin));
        assert!(!diff_host.is_credential_safe_from(&https_origin));

        let http80 = UrlOrigin::from_url(&Url::parse("http://tx.example.org/r4").unwrap());
        let https443 = UrlOrigin::from_url(&Url::parse("https://tx.example.org/r4").unwrap());
        assert!(https443.is_credential_safe_from(&http80));

        let http8080 = UrlOrigin::from_url(&Url::parse("http://tx.example.org:8080/r4").unwrap());
        let https8443 = UrlOrigin::from_url(&Url::parse("https://tx.example.org:8443/r4").unwrap());
        assert!(!https8443.is_credential_safe_from(&http8080));

        // Trailing FQDN dot normalisation prevents excluded_servers bypass.
        assert_eq!(
            normalise_address("https://TX.FHIR.ORG./r4/"),
            "tx.fhir.org/r4"
        );
    }
}
