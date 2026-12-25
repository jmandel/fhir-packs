//! Per-request remote provider state (HGVS, ecosystem federation, OCL) bundled behind one `Rc`.
use super::{CanonicalKey, View, procedural};
use crate::TxError;
use crate::ecosystem::{self, VirtualProvider};
use crate::fact::Fact;
use crate::field;
use crate::hgvs;
use crate::indexed::Indexed;
use crate::ocl::{OclCodeSystem, OclRemoteCs};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    sync::Arc,
};

type EcosystemProviderMemo = HashMap<(String, Option<String>), Option<VirtualProvider>>;
type EcosystemFilterErrors = HashMap<(String, String, String), String>;
type OclRemoteCsMemo = HashMap<(String, Option<String>), OclRemoteCs>;
type OclResourceCache = HashMap<(String, String, Option<String>), Option<Arc<Indexed>>>;

/// Per-request OCL cache holding dynamically fetched `Arc<Indexed>` resources directly
/// (with no fixed slot cap) and lazily discovered resource lists.
#[derive(Default)]
pub(super) struct OclRequestCache {
    pub(super) resources: RefCell<OclResourceCache>,
    discovered_cs: std::cell::OnceCell<Vec<Arc<Indexed>>>,
    discovered_vs: std::cell::OnceCell<Vec<Arc<Indexed>>>,
}

/// All per-request remote provider caches (HGVS, ecosystem federation, OCL) bundled into a
/// single `Rc<RemoteState>` so `View::clone()` increments one refcount instead of ten.
#[derive(Default)]
pub(super) struct RemoteState {
    pub(super) hgvs_results: RefCell<HashMap<String, hgvs::Decision>>,
    /// Codes this request has sent to the HGVS validator (`hgvs::Limits`).
    pub(super) hgvs_remote_calls: Cell<usize>,
    /// Per-request memo of `(system, requested_version) -> Option<VirtualProvider>`.
    pub(super) ecosystem_providers: RefCell<EcosystemProviderMemo>,
    /// Per-request lookup of `(system, actual_version) -> VirtualProvider`.
    pub(super) ecosystem_by_actual: RefCell<HashMap<(String, String), VirtualProvider>>,
    /// Connectivity/availability problems encountered during ecosystem resolution `(vurl, why)`.
    pub(super) ecosystem_problems: RefCell<Vec<(String, String)>>,
    /// Per-request memo of remote servers that refused `$lookup` (`server -> why`).
    pub(super) ecosystem_lookup_refused: RefCell<HashMap<String, String>>,
    /// Per-request filter evaluation error messages from remote servers (`(sys, ver, code) -> msg`).
    pub(super) ecosystem_filter_errors: RefCell<EcosystemFilterErrors>,
    /// Per-request `NotFound` diagnostic messages from remote virtual `$lookup`/`$validate-code`.
    pub(super) ecosystem_not_found_reasons: RefCell<EcosystemFilterErrors>,
    /// Per-request OCL resource cache (`None` when OCL is disabled).
    pub(super) ocl_cache: Option<OclRequestCache>,
    /// Per-request map of metadata-only OCL CodeSystems backed by remote `$lookup`/`$validate-code`.
    pub(super) ocl_remote_cs: RefCell<OclRemoteCsMemo>,
}

impl RemoteState {
    pub(super) fn new(ocl_enabled: bool) -> Self {
        Self {
            ocl_cache: ocl_enabled.then(OclRequestCache::default),
            ..Self::default()
        }
    }
}

impl View {
    pub fn with_ecosystem_forwarded(mut self, forwarded: bool) -> Self {
        self.ecosystem_forwarded = forwarded;
        self
    }
    pub(crate) fn ecosystem_problems(&self) -> Vec<(String, String)> {
        self.remote.ecosystem_problems.borrow().clone()
    }
    /// Whether this request has resolved or consulted any remote provider (HGVS, ecosystem
    /// federation, or OCL).
    pub(crate) fn used_remote(&self) -> bool {
        self.remote.hgvs_remote_calls.get() > 0
            || !self.remote.ecosystem_by_actual.borrow().is_empty()
            || self
                .remote
                .ecosystem_providers
                .borrow()
                .values()
                .any(Option::is_some)
            || !self.remote.ocl_remote_cs.borrow().is_empty()
            || self
                .remote
                .ocl_cache
                .as_ref()
                .is_some_and(|c| c.resources.borrow().values().any(Option::is_some))
    }
    pub(crate) fn virtual_filter_error(
        &self,
        sys: &str,
        version: Option<&str>,
        code: &str,
    ) -> Option<String> {
        self.remote
            .ecosystem_filter_errors
            .borrow()
            .get(&(
                sys.to_owned(),
                version.unwrap_or_default().to_owned(),
                code.to_owned(),
            ))
            .cloned()
    }
    pub(crate) fn virtual_not_found_reason(
        &self,
        sys: &str,
        version: Option<&str>,
        code: &str,
    ) -> Option<String> {
        self.remote
            .ecosystem_not_found_reasons
            .borrow()
            .get(&(
                sys.to_owned(),
                version.unwrap_or_default().to_owned(),
                code.to_owned(),
            ))
            .cloned()
    }
    pub(crate) fn virtual_provider(&self, sys: &str, v: Option<&str>) -> Option<VirtualProvider> {
        if self.ecosystem_forwarded || self.catalog.ecosystem.is_none() {
            return None;
        }
        let norm_v = v.filter(|s| !s.is_empty());
        if let Some(ver) = norm_v
            && let Some(vp) = self
                .remote
                .ecosystem_by_actual
                .borrow()
                .get(&(sys.to_owned(), ver.to_owned()))
        {
            return Some(vp.clone());
        }
        if let Some(Some(vp)) = self
            .remote
            .ecosystem_providers
            .borrow()
            .get(&(sys.to_owned(), norm_v.map(str::to_owned)))
        {
            return Some(vp.clone());
        }
        if norm_v.is_none()
            && let Some(vp) = self
                .remote
                .ecosystem_by_actual
                .borrow()
                .get(&(sys.to_owned(), String::new()))
        {
            return Some(vp.clone());
        }
        None
    }
    pub(crate) fn virtual_not_supported(
        &self,
        sys: &str,
        v: Option<&str>,
        operation: &str,
    ) -> Option<TxError> {
        self.virtual_provider(sys, v)
            .map(|vp| vp.not_supported(operation))
    }
    pub(super) fn resolve_virtual(
        &self,
        sys: &str,
        v: Option<&str>,
    ) -> Result<Option<VirtualProvider>, TxError> {
        if self.ecosystem_forwarded {
            return Ok(None);
        }
        let Some(resolver) = self.catalog.ecosystem.as_ref() else {
            return Ok(None);
        };
        let norm_v = v.filter(|s| !s.is_empty());
        if let Some(ver) = norm_v
            && let Some(vp) = self
                .remote
                .ecosystem_by_actual
                .borrow()
                .get(&(sys.to_owned(), ver.to_owned()))
        {
            return Ok(Some(vp.clone()));
        }
        let key = (sys.to_owned(), norm_v.map(str::to_owned));
        if let Some(cached) = self.remote.ecosystem_providers.borrow().get(&key) {
            return Ok(cached.clone());
        }
        let outcome = resolver.resolve_provider(
            sys,
            norm_v,
            self.release,
            || self.check(),
            self.control.as_ref().map(|(d, _)| *d),
        )?;
        if !outcome.problems.is_empty() {
            let mut probs = self.remote.ecosystem_problems.borrow_mut();
            for p in outcome.problems {
                if !probs.contains(&p) {
                    probs.push(p);
                }
            }
        }
        if let Some(ref vp) = outcome.provider {
            self.remote.ecosystem_by_actual.borrow_mut().insert(
                (sys.to_owned(), vp.version.clone().unwrap_or_default()),
                vp.clone(),
            );
        }
        self.remote
            .ecosystem_providers
            .borrow_mut()
            .insert(key, outcome.provider.clone());
        Ok(outcome.provider)
    }
    pub(super) fn virtual_lookup(
        &self,
        vp: &VirtualProvider,
        code: &str,
    ) -> Result<Option<Fact>, TxError> {
        self.check()?;
        let Some(resolver) = self.catalog.ecosystem.as_ref() else {
            return Ok(None);
        };
        let refused = self
            .remote
            .ecosystem_lookup_refused
            .borrow()
            .get(&vp.server)
            .cloned();
        let (outcome, new_refused) = resolver.locate(
            vp,
            code,
            refused.as_deref(),
            || self.check(),
            self.control.as_ref().map(|(d, _)| *d),
        )?;
        if let Some(why) = new_refused {
            self.remote
                .ecosystem_lookup_refused
                .borrow_mut()
                .insert(vp.server.clone(), why);
        }
        Ok(match outcome {
            ecosystem::LocateOutcome::Found(concept) => Some(concept.to_fact()),
            ecosystem::LocateOutcome::NotFound(msg) => {
                if let Some(msg) = msg.filter(|m| !m.is_empty()) {
                    self.remote.ecosystem_not_found_reasons.borrow_mut().insert(
                        (
                            vp.system.clone(),
                            vp.version.clone().unwrap_or_default(),
                            code.to_owned(),
                        ),
                        msg,
                    );
                }
                None
            }
        })
    }
    pub(super) fn virtual_filter_matches(
        &self,
        vp: &VirtualProvider,
        code: &str,
        filters: &[Value],
    ) -> Result<bool, TxError> {
        self.check()?;
        if filters.is_empty() {
            return Ok(self.virtual_lookup(vp, code)?.is_some());
        }
        let Some(resolver) = self.catalog.ecosystem.as_ref() else {
            return Ok(false);
        };
        let refused = self
            .remote
            .ecosystem_lookup_refused
            .borrow()
            .get(&vp.server)
            .cloned();
        let (outcome, new_refused) = resolver.filter_locate(
            vp,
            filters,
            code,
            refused.as_deref(),
            || self.check(),
            self.control.as_ref().map(|(d, _)| *d),
        )?;
        if let Some(why) = new_refused {
            self.remote
                .ecosystem_lookup_refused
                .borrow_mut()
                .insert(vp.server.clone(), why);
        }
        match outcome {
            ecosystem::FilterLocateOutcome::Matched(_) => Ok(true),
            ecosystem::FilterLocateOutcome::NotMatched => Ok(false),
            ecosystem::FilterLocateOutcome::Failed(msg) => {
                self.remote.ecosystem_filter_errors.borrow_mut().insert(
                    (
                        vp.system.clone(),
                        vp.version.clone().unwrap_or_default(),
                        code.to_owned(),
                    ),
                    msg,
                );
                Ok(false)
            }
        }
    }
    pub(crate) fn ocl_remote_cs(&self, sys: &str, v: Option<&str>) -> Option<OclRemoteCs> {
        self.catalog.ocl.as_ref()?;
        let norm_v = v.filter(|s| !s.is_empty()).map(str::to_owned);
        let map = self.remote.ocl_remote_cs.borrow();
        if let Some(h) = map.get(&(sys.to_owned(), norm_v.clone())) {
            return Some(h.clone());
        }
        if norm_v.is_some()
            && let Some(h) = map.get(&(sys.to_owned(), None))
            && h.version.as_deref() == norm_v.as_deref()
        {
            return Some(h.clone());
        }
        None
    }
    pub(super) fn resolve_ocl_resource(
        &self,
        kind: &str,
        url: &str,
        ver: Option<&str>,
    ) -> Result<Option<Arc<Indexed>>, TxError> {
        let Some(provider) = self.catalog.ocl.as_ref() else {
            return Ok(None);
        };
        let Some(cache) = self.remote.ocl_cache.as_ref() else {
            return Ok(None);
        };
        if !matches!(kind, "CodeSystem" | "ValueSet") {
            return Ok(None);
        }
        let norm_v = ver.filter(|s| !s.is_empty()).map(str::to_owned);
        // Avoid spurious OCL ValueSet network queries for URLs already known to be CodeSystems
        // (e.g. during Coding.system validation checks), unless positively cached as a ValueSet.
        if kind == "ValueSet"
            && !provider.has_cached_value_set(url)
            && (procedural(url)
                || self.catalog.editions_by_url.contains_key(url)
                || self
                    .catalog
                    .by_canonical
                    .contains_key(&CanonicalKey("CodeSystem", url))
                || provider.has_cached_code_system(url))
        {
            return Ok(None);
        }
        let key = (kind.to_owned(), url.to_owned(), norm_v.clone());
        if let Some(entry) = cache.resources.borrow().get(&key) {
            return Ok(entry.clone());
        }

        let deadline = self.control.as_ref().map(|(d, _)| *d);
        let fetched: Option<Arc<Indexed>> = match kind {
            "CodeSystem" => match provider.resolve_code_system(
                url,
                norm_v.as_deref(),
                || self.check(),
                deadline,
            )? {
                Some(OclCodeSystem::Indexed(idx)) => Some(idx),
                Some(OclCodeSystem::Remote { meta, handle }) => {
                    let actual_v = handle.version.clone().filter(|s| !s.is_empty());
                    let mut rmap = self.remote.ocl_remote_cs.borrow_mut();
                    rmap.insert((url.to_owned(), norm_v.clone()), handle.clone());
                    if actual_v != norm_v {
                        rmap.insert((url.to_owned(), actual_v), handle);
                    }
                    Some(meta)
                }
                None => None,
            },
            "ValueSet" => {
                provider.resolve_value_set(url, norm_v.as_deref(), || self.check(), deadline)?
            }
            _ => None,
        };

        let mut map = cache.resources.borrow_mut();
        if let Some(idx) = &fetched {
            let actual_v = field(&idx.resource, "version");
            let actual_opt = (!actual_v.is_empty()).then(|| actual_v.to_owned());
            if actual_opt != norm_v {
                map.insert(
                    (kind.to_owned(), url.to_owned(), actual_opt),
                    Some(idx.clone()),
                );
            }
        }
        map.insert(key, fetched.clone());
        Ok(fetched)
    }
    pub(super) fn ocl_discovered_resources(&self, kind: &str) -> &[Arc<Indexed>] {
        let Some(provider) = self.catalog.ocl.as_ref() else {
            return &[];
        };
        let Some(cache) = self.remote.ocl_cache.as_ref() else {
            return &[];
        };
        let cell = match kind {
            "CodeSystem" => &cache.discovered_cs,
            "ValueSet" => &cache.discovered_vs,
            _ => return &[],
        };
        cell.get_or_init(|| {
            let deadline = self.control.as_ref().map(|(d, _)| *d);
            match kind {
                "CodeSystem" => provider.discover_code_systems(|| self.check(), deadline),
                "ValueSet" => provider.discover_value_sets(|| self.check(), deadline),
                _ => Ok(Vec::new()),
            }
            .unwrap_or_default()
        })
        .as_slice()
    }
    pub(super) fn ocl_remote_lookup(
        &self,
        handle: &OclRemoteCs,
        code: &str,
    ) -> Result<Option<Fact>, TxError> {
        self.check()?;
        let Some(provider) = self.catalog.ocl.as_ref() else {
            return Ok(None);
        };
        provider.lookup_remote_code(
            handle,
            code,
            || self.check(),
            self.control.as_ref().map(|(d, _)| *d),
        )
    }

    pub(super) fn hgvs_lookup(&self, code: &str) -> Result<Option<Fact>, TxError> {
        self.check()?;
        if let Some(decision) = self.remote.hgvs_results.borrow().get(code) {
            return Ok(decision.fact(code).map(|f| Fact::from_value(&f)));
        }
        let decision = if code.is_empty() {
            hgvs::Decision::Invalid("Empty code".into())
        } else {
            let service = self.catalog.hgvs.as_ref().ok_or_else(|| {
                TxError::new(
                    503,
                    "transient",
                    "HGVS reference validation is unavailable: no validation endpoint configured",
                )
            })?;
            let budget = service.limits().remote_calls_per_request;
            if budget > 0 {
                let calls = self.remote.hgvs_remote_calls.get();
                if calls >= budget {
                    return Err(TxError::new(
                        429,
                        "too-costly",
                        format!("Request exceeded the limit of {budget} remote HGVS validations"),
                    ));
                }
                self.remote.hgvs_remote_calls.set(calls + 1);
            }
            service.validate(
                code,
                || self.check(),
                self.control.as_ref().map(|(d, _)| *d),
            )?
        };
        let fact = decision.fact(code).map(|f| Fact::from_value(&f));
        let mut cache = self.remote.hgvs_results.borrow_mut();
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(code.into(), decision);
        Ok(fact)
    }
}
