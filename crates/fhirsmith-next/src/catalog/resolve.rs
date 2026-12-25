//! Resource/CodeSystem/ValueSet resolution, version selection, and metadata discovery.
use super::readers::ReaderLease;
use super::{
    BUILTINS, CanonicalKey, CodeSystemSource, ResourceRef, Source, View, factory, id_order,
    is_tho_package, load, procedural, split_url, version_is_more_recent,
};
use crate::TxError;
use crate::edition::RXN;
use crate::field;
use crate::hgvs::HGVS;
use crate::indexed::Indexed;
use crate::procedural::{LANG, MIME, UCUM, URI};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
};

impl View {
    pub(crate) fn value_set_with_id(&self, id: &str) -> bool {
        self.catalog.installed_value_set_ids().contains(id)
            || self
                .extra
                .iter()
                .any(|i| i.resource["resourceType"] == "ValueSet" && field(&i.resource, "id") == id)
            || self
                .lazy_layers
                .iter()
                .any(|layer| layer.value_set_ids.contains(id))
    }
    pub(super) fn of_type<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a Arc<Indexed>> {
        self.catalog
            .by_type
            .get(kind)
            .into_iter()
            .flatten()
            .map(|&i| &self.catalog.installed[i])
            .chain(
                self.extra
                    .iter()
                    .filter(move |i| i.ident().kind.as_deref() == Some(kind)),
            )
            .chain(self.lazy_layers.iter().flat_map(move |layer| {
                layer
                    .entries
                    .iter()
                    .filter(move |e| e.meta.kind_str(&layer.body) == Some(kind))
                    .map(move |e| e.get(&self.catalog, &layer.body))
            }))
    }
    fn installed_candidates<'a>(
        &'a self,
        kind: &str,
        url: &str,
    ) -> impl Iterator<Item = &'a Arc<Indexed>> {
        self.catalog
            .by_canonical
            .get(&CanonicalKey(kind, url))
            .into_iter()
            .flatten()
            .filter_map(|&i| self.catalog.installed[i].hydrated())
    }
    fn candidates_tagged<'a, 'b>(
        &'a self,
        kind: &'b str,
        url: &'b str,
    ) -> impl Iterator<Item = (bool, &'a Arc<Indexed>)> + use<'a, 'b> {
        self.installed_candidates(kind, url)
            .map(|r| (false, r))
            .chain(
                self.extra
                    .iter()
                    .filter(move |i| {
                        let id = i.ident();
                        id.kind.as_deref() == Some(kind) && id.url.as_deref() == Some(url)
                    })
                    .map(|r| (true, r)),
            )
            .chain(self.lazy_layers.iter().flat_map(move |layer| {
                layer
                    .canonical_chain(kind, url)
                    .map(move |idx| (true, layer.entries[idx].get(&self.catalog, &layer.body)))
            }))
    }
    pub(super) fn candidates<'a, 'b>(
        &'a self,
        kind: &'b str,
        url: &'b str,
    ) -> impl Iterator<Item = &'a Arc<Indexed>> + use<'a, 'b> {
        self.candidates_tagged(kind, url).map(|(_, r)| r)
    }
    pub(super) fn system_default(&self, system: &str) -> Option<&str> {
        self.catalog
            .code_system_defaults
            .get(system)
            .map(String::as_str)
    }

    pub(crate) fn check_release_comparison(
        &self,
        kind: &str,
        url: &str,
        criteria: Option<&str>,
    ) -> Result<(), TxError> {
        if self.release.is_legacy() || criteria.is_some_and(|v| !v.contains(['x', 'X', '*'])) {
            return Ok(());
        }
        let mut candidates = self
            .candidates(kind, url)
            .filter(|i| i.resource["supplements"].is_null());
        let Some(first) = candidates.next() else {
            return Ok(());
        };
        // An exact binding, or a lone resource chosen without a version
        // criterion, requires no custom ordering or FHIRPath evaluation.
        let next = candidates.next();
        if next.is_none() && criteria.is_none() {
            return Ok(());
        }
        for entry in std::iter::once(first).chain(next).chain(candidates) {
            if let Some(algorithm) = entry
                .resource
                .get("versionAlgorithmCoding")
                .or_else(|| entry.resource.get("versionAlgorithmString"))
            {
                if semver_algorithm(&entry.resource) {
                    semver::Version::parse(field(&entry.resource, "version")).map_err(|_| {
                        TxError::new(
                            422,
                            "invalid",
                            format!("Invalid SemVer version on {kind} '{url}'"),
                        )
                    })?;
                    continue;
                }
                return Err(TxError::unsupported(format!(
                    "Version comparison for {kind} '{url}' with versionAlgorithm {algorithm} is unsupported; supply an exact version"
                )));
            }
        }
        Ok(())
    }
    /// Whether a local/installed/request-supplied ValueSet exists for `url` (without hitting OCL).
    pub(crate) fn has_local_value_set(&self, url: &str) -> bool {
        let (url, _) = split_url(url, None);
        self.candidates_tagged("ValueSet", url).next().is_some()
            || self.catalog.stored_valuesets.contains_key(url)
            || self.catalog.fallback.is_some() && self.find_local_resource_arc("ValueSet", url, None, false).is_some()
    }
    pub(super) fn find_local_resource_arc(
        &self,
        kind: &str,
        url: &str,
        ver: Option<&str>,
        base_only: bool,
    ) -> Option<&Arc<Indexed>> {
        if let Some(routes) = &self.catalog.pack_routes {
            let mut key = (
                self.pack_scope,
                kind.to_owned(),
                url.to_owned(),
                ver.map(str::to_owned),
            );
            if let Some(target) = routes.get(&key).or_else(|| {
                key.0 = 0;
                routes.get(&key)
            }) {
                let routed = target.as_ref()?.hydrated()?;
                // The factory precedence from install_finite_providers still applies
                // to routed packages. A metadata stub cannot supply concepts. Never
                // substitute a different release for a pin or bypass a negative route.
                if kind == "CodeSystem"
                    && (crate::finite::provider_wins(url) || routed.resource["content"] == "not-present")
                    && let Some(provider) = BUILTINS.iter().find(|b| {
                        b.resource["url"] == url && ver.is_none_or(|v| b.resource["version"] == v)
                    })
                {
                    return Some(provider);
                }
                // A guide's declaration can coexist with an executable ambient
                // CodeSystem. Preserve the requested version and negative routes.
                if kind == "CodeSystem" && routed.resource["content"] == "not-present"
                    && let Some(cs) = self.catalog.fallback.as_ref().and_then(|f| f.get(kind,url,ver))
                    && cs.resource["content"] == "complete" {
                    return Some(cs);
                }
                // Keep metadata discoverable, without treating a declaration as
                // a code provider (same policy as request-supplied resources).
                if base_only && kind == "CodeSystem"
                    && matches!(routed.resource["content"].as_str(), Some("not-present" | "example"))
                {
                    return None;
                }
                return (!base_only || routed.resource["supplements"].is_null()).then_some(routed);
            }
        }
        let mut chosen: Option<&Arc<Indexed>> = None;
        let mut chosen_installed: Option<&Arc<Indexed>> = None;
        let mut winner_inline = false;
        let address = |r: &Arc<Indexed>| Arc::as_ptr(r) as usize;
        // See `IdSpace::vsac`: when a VSAC snapshot has the canonical (at the version
        // asked for), the other installed sources but the core package are not asked.
        let vsac_first = !self.catalog.vsac.is_empty()
            && self.installed_candidates(kind, url).any(|r| {
                self.catalog.vsac.contains(&address(r))
                    && ver.is_none_or(|v| resource_version_matches(&r.resource, v))
            });
        for (inline, r) in self.candidates_tagged(kind, url) {
            if base_only && r.resource["supplements"].is_string() {
                continue;
            }
            // an installed code system answers its exact version only (FHIRsmith's provider
            // keys them by url|version: provider.js getCodeSystemProvider); a supplied one
            // takes a version pattern too (worker.js findInAdditionalResources)
            if ver.is_some_and(|v| {
                if kind == "CodeSystem" && !inline {
                    field(&r.resource, "version") != v
                } else {
                    !resource_version_matches(&r.resource, v)
                }
            }) {
                continue;
            }
            if vsac_first
                && !self.catalog.vsac.contains(&address(r))
                && !self.catalog.core.contains(&address(r))
                && !inline
            {
                continue;
            }
            // THO precedence: see `yields_to_tho`.
            if !inline
                && self
                    .catalog
                    .yields_to_tho
                    .contains(&(Arc::as_ptr(r) as usize))
                && ver.is_none_or(|v| {
                    self.installed_candidates(kind, url).any(|other| {
                        is_tho_package(other) && resource_version_matches(&other.resource, v)
                    })
                })
            {
                continue;
            }
            // A supplied code system that is not complete (a fragment, an example, a
            // supplement with the url) is used only where no installed one answers the url
            // and version (worker.js findCodeSystem: a complete supplied one, else the
            // provider's, else the supplied one)
            if kind == "CodeSystem"
                && inline
                && r.resource["content"] != "complete"
                && self.installed_candidates(kind, url).any(|other| {
                    other.resource["supplements"].is_null()
                        && ver.is_none_or(|v| field(&other.resource, "version") == v)
                })
            {
                continue;
            }
            // A value set or concept map comes from the first provider that has it, the
            // most recent version of those it has (tx/provider.js findValueSet,
            // findConceptMap; vs-package.js keeps the newer of two versions)
            if matches!(kind, "ValueSet" | "ConceptMap")
                && !inline
                && !winner_inline
                && let Some(last) = chosen
            {
                let rank = |x: &Arc<Indexed>| self.catalog.provider_rank.get(&address(x)).copied();
                match (rank(r), rank(last)) {
                    (Some(a), Some(b)) if a > b => continue,
                    (Some(a), Some(b)) if a < b => {
                        chosen = Some(r);
                        continue;
                    }
                    _ => {}
                }
            }
            // The most recent version wins whether or not the request carries
            // default-to-latest-version: FHIRsmith keeps the most recent resource as the
            // unversioned default when it loads (tx/provider.js addCodeSystem) and no
            // worker reads the parameter.
            if chosen.is_none()
                || (inline && !winner_inline)
                || (inline == winner_inline
                    && chosen.is_some_and(|last| {
                        // Among resources supplied with the request FHIRsmith keeps the
                        // first unless both versions are semver and the later one is as
                        // recent or more (tx/workers/worker.js findInAdditionalResources).
                        if inline {
                            return supplied_version_replaces(
                                field(&last.resource, "version"),
                                field(&r.resource, "version"),
                            );
                        }
                        if !self.release.is_legacy()
                            && (semver_algorithm(&r.resource) || semver_algorithm(&last.resource))
                            && let (Ok(a), Ok(b)) = (
                                semver::Version::parse(field(&r.resource, "version")),
                                semver::Version::parse(field(&last.resource, "version")),
                            )
                        {
                            !a.cmp_precedence(&b).is_lt()
                        } else {
                            version_key(field(&r.resource, "version"))
                                >= version_key(field(&last.resource, "version"))
                        }
                    }))
            {
                chosen = Some(r);
                winner_inline = inline;
                if !inline {
                    chosen_installed = Some(r);
                }
            }
        }
        // worker.js `findInAdditionalResources` considers all supplied `tx-resource`
        // CodeSystems (including `example` / `not-present`) when picking the latest SemVer
        // version. If a newer unindexed (`example` / `not-present`) `tx-resource` CodeSystem
        // beats the chosen inline one, `findCodeSystem` falls back to installed providers
        // (and returns null -> UNKNOWN_CODESYSTEM_EXP if none is installed).
        if kind == "CodeSystem"
            && base_only
            && winner_inline
            && let Some(winner) = chosen
        {
            let winner_ver = field(&winner.resource, "version");
            let shadowed = self
                .unindexed_cs
                .iter()
                .chain(self.lazy_layers.iter().flat_map(|l| l.unindexed_cs.iter()))
                .any(|(u, unindexed_ver, _)| {
                    u == url
                        && ver.is_none_or(|wanted| version_string_matches(unindexed_ver, wanted))
                        && unindexed_ver != winner_ver
                        && supplied_version_replaces(winner_ver, unindexed_ver)
                });
            if shadowed {
                return chosen_installed;
            }
        }
        // Explicit routes (including negative routes) returned above.
        chosen.or_else(|| self.catalog.fallback.as_ref()?.get(kind, url, ver))
    }
    pub(super) fn find_resource_arc(
        &self,
        kind: &str,
        url: &str,
        ver: Option<&str>,
        base_only: bool,
    ) -> Result<Option<Arc<Indexed>>, TxError> {
        if let Some(chosen) = self.find_local_resource_arc(kind, url, ver, base_only) {
            return Ok(Some(chosen.clone()));
        }
        if self.catalog.ocl.is_some() && matches!(kind, "CodeSystem" | "ValueSet") {
            return self.resolve_ocl_resource(kind, url, ver);
        }
        Ok(None)
    }
    /// Only a pack can carry listed evidence. Never ask a remote provider or
    /// deserialize a definition to decide whether the index is available.
    pub fn listed_value_set(&self, url: &str, version: Option<&str>) -> Option<&crate::Indexed> {
        self.catalog.pack_routes.as_ref()?;
        let (url, v) = split_url(url, version);
        self.find_local_resource_arc("ValueSet", url, v, false)
            .filter(|r| r.listed.is_some())
            .map(AsRef::as_ref)
    }
    // Select the same generation, version and request override as resolve().
    pub(crate) fn value_set_handle(
        &self,
        url: &str,
        version: Option<&str>,
    ) -> Result<Option<Arc<Indexed>>, TxError> {
        let (url, version) = split_url(url, version);
        self.find_resource_arc("ValueSet", url, version, false)
    }
    pub(super) fn resource(
        &self,
        kind: &str,
        url: &str,
        version: Option<&str>,
    ) -> Result<Option<Arc<Indexed>>, TxError> {
        let (url, v) = split_url(url, version);
        self.find_resource_arc(kind, url, v, false)
    }
    pub(super) fn base(&self, sys: &str, v: Option<&str>) -> Result<Option<Arc<Indexed>>, TxError> {
        self.find_resource_arc(
            "CodeSystem",
            sys,
            v.or_else(|| self.system_default(sys)),
            true,
        )
    }
    /// Select an installed edition the way FHIRsmith's library registers providers
    /// (tx/library.js registerProvider): an unversioned request gets the configured
    /// default, otherwise the first edition listed; an exact version gets that edition;
    /// a SNOMED CT edition named without a release gets the one listed last for that
    /// module. `default-to-latest-version` takes no part in the choice.
    pub(super) fn source(&self, sys: &str, ver: Option<&str>) -> Option<&Source> {
        let of_url = self
            .catalog
            .editions_by_url
            .get(sys)
            .map_or(&[][..], Vec::as_slice);
        let installed = || of_url.iter().map(|&i| &self.catalog.editions[i]);
        let Some(v) = ver else {
            return self
                .system_default(sys)
                .and_then(|default| {
                    installed().find(|e| !e.named_only && field(&e.meta, "version") == default)
                })
                .or_else(|| installed().find(|e| !e.named_only));
        };
        installed()
            .rfind(|e| field(&e.meta, "version") == v)
            .or_else(|| {
                // a partial version (`version.partial`: an edition URI without its date): the
                // file loaded last of it. Non-`named_only` editions take precedence; a
                // `named_only` edition answers the partial version only when no regular edition
                // does (tx/library.js registerProvider).
                let matches_partial = |e: &&Source| {
                    e.config
                        .reading
                        .version
                        .partial
                        .as_deref()
                        .is_some_and(|sep| {
                            !v.contains(sep)
                                && field(&e.meta, "version")
                                    .strip_prefix(v)
                                    .is_some_and(|suffix| suffix.starts_with(sep))
                        })
                };
                installed()
                    .rfind(|e| !e.named_only && matches_partial(e))
                    .or_else(|| installed().rfind(matches_partial))
            })
    }
    pub(super) fn edition(&self, s: &Source) -> Result<Rc<ReaderLease>, TxError> {
        if let Some(e) = self.connections.borrow().get(&s.path) {
            return Ok(e.clone());
        }
        self.check()?;
        let label = || {
            let name = [field(&s.meta, "title"), field(&s.meta, "name")]
                .into_iter()
                .find(|n| !n.is_empty())
                .unwrap_or(field(&s.meta, "url"));
            format!("{name} {}", field(&s.meta, "version"))
        };
        let traced =
            crate::trace::span(crate::trace::Kind::Sql, Some(field(&s.meta, "url")), || {
                format!("check out a reader of {}", label())
            });
        let ed = Rc::new(
            crate::timing::measure(|t| &mut t.checkout, || self.catalog.readers.take(s))
                .map_err(TxError::from)?,
        );
        if traced.is_on() {
            crate::trace::version(field(&s.meta, "url"), field(&s.meta, "version"));
            ed.trace_hook(label);
        }
        drop(traced);
        self.check()?;
        let ecl_ms = self
            .catalog
            .readers
            .ecl_time_limit_ms
            .load(std::sync::atomic::Ordering::Relaxed);
        ed.set_ecl_time_limit((ecl_ms > 0).then(|| std::time::Duration::from_millis(ecl_ms)));
        if let Some((deadline, c)) = &self.control {
            ed.set_control(*deadline, c.clone());
        }
        self.connections
            .borrow_mut()
            .insert(s.path.clone(), ed.clone());
        Ok(ed)
    }
    pub(super) fn specialized(&self, sys: &str, ver: Option<&str>) -> Option<&Source> {
        // An inline complete definition overrides an installed edition; package metadata
        // with content=not-present can still describe the executable edition.
        let overridden = self.extra.iter().rev().any(|i| {
            let id = i.ident();
            id.url.as_deref() == Some(sys)
                && id.kind.as_deref() == Some("CodeSystem")
                && matches!(id.content.as_deref(), Some("complete" | "fragment"))
                && ver.is_none_or(|v| id.version.as_deref().unwrap_or("") == v)
        }) || self.lazy_layers.iter().any(|layer| {
            layer.canonical_chain("CodeSystem", sys).any(|idx| {
                let m = &layer.entries[idx].meta;
                matches!(m.content_str(&layer.body), Some("complete" | "fragment"))
                    && ver.is_none_or(|v| m.version_str(&layer.body).unwrap_or("") == v)
            })
        });
        if overridden {
            None
        } else {
            self.source(sys, ver)
        }
    }
    pub(crate) fn release_metadata(
        &self,
        kind: &str,
        url: &str,
        version: Option<&str>,
    ) -> Option<ResourceRef<'_>> {
        debug_assert_ne!(kind, "ValueSet", "value_set_metadata reads a value set's");
        if kind == "CodeSystem"
            && let Some(source) = self.specialized(url, version)
        {
            return Some(ResourceRef::Borrowed(&source.meta));
        }
        self.resource(kind, url, version)
            .ok()
            .flatten()
            .map(ResourceRef::Indexed)
    }

    /// Resolve the active provider source for a CodeSystem using the exact same precedence as
    /// `selection`/`facts` (`specialized` native edition first, then `base` with `base_only=true`).
    pub(crate) fn code_system_source(
        &self,
        sys: &str,
        version: Option<&str>,
    ) -> Result<CodeSystemSource, TxError> {
        if let Some(source) = self.specialized(sys, version) {
            return Ok(CodeSystemSource::Edition(
                std::ptr::from_ref(source) as usize
            ));
        }
        match self.base(sys, version)? {
            Some(arc) => Ok(CodeSystemSource::Indexed(arc)),
            None => Ok(CodeSystemSource::None),
        }
    }

    /// Whether `target` is an immutable installed catalog resource (neither client-supplied nor
    /// dynamically fetched from a remote OCL server).
    pub(crate) fn is_installed_resource(&self, target: &Arc<Indexed>) -> bool {
        if self.is_extra(target) {
            return false;
        }
        if self.catalog.ocl.is_none() {
            return true;
        }
        let id = target.ident();
        if let (Some(kind), Some(url)) = (id.kind.as_deref(), id.url.as_deref()) {
            self.installed_candidates(kind, url)
                .any(|r| Arc::ptr_eq(r, target))
        } else {
            self.catalog
                .installed
                .iter()
                .any(|r| Arc::ptr_eq(r, target))
        }
    }
    /// Version of an installed (non-request-supplied) supplement CodeSystem matching `url` /
    /// `version`, mirroring `tx/workers/validate.js:3006` (`handlePrepareError` calls
    /// `findCodeSystem(system, null, txp)` which returns installed supplements via
    /// `getCodeSystemProvider` but skips request-supplied non-complete resources).
    pub(crate) fn installed_supplement_version(
        &self,
        url: &str,
        version: Option<&str>,
    ) -> Option<&str> {
        let (url, ver) = split_url(url, version);
        self.installed_candidates("CodeSystem", url)
            .filter(|r| {
                r.resource["content"] == "supplement"
                    && ver.is_none_or(|v| field(&r.resource, "version") == v)
            })
            .max_by(|a, b| {
                version_key(field(&a.resource, "version"))
                    .cmp(&version_key(field(&b.resource, "version")))
            })
            .and_then(|r| r.resource.get("version").and_then(Value::as_str))
    }
    /// `release_metadata` of a value set: its whole metadata (read from its store when
    /// the catalog holds a summary: `Indexed::metadata`).
    pub(crate) fn value_set_metadata(
        &self,
        url: &str,
        version: Option<&str>,
    ) -> Option<std::borrow::Cow<'_, Value>> {
        self.resource("ValueSet", url, version)
            .ok()
            .flatten()
            .map(|r| std::borrow::Cow::Owned(r.metadata().into_owned()))
    }
    /// The name `$lookup` reports for a code of `system|version` when FHIRsmith answers
    /// it with the factory behind a bundled table: the factory's name. FHIRsmith asks
    /// its factories before any loaded code system resource, though after a complete
    /// one supplied with the request (tx/workers/worker.js findCodeSystem, tx/provider.js
    /// getCodeSystemProvider), and its `lookupName` is `name()` (tx/cs/cs-api.js).
    pub(crate) fn factory_lookup_name(&self, system: &str, version: &str) -> Option<&'static str> {
        let same = |r: &Value| field(r, "url") == system && field(r, "version") == version;
        let supplied = self.extra.iter().any(|r| {
            r.resource["resourceType"] == "CodeSystem"
                && same(&r.resource)
                && r.resource["supplements"].is_null()
        }) || self.lazy_layers.iter().any(|layer| {
            // (`supplements` read from the resource: the metadata holds a string only)
            layer.canonical_chain("CodeSystem", system).any(|idx| {
                let entry = &layer.entries[idx];
                entry.meta.version_str(&layer.body).unwrap_or("") == version
                    && entry.get(&self.catalog, &layer.body).resource["supplements"].is_null()
            })
        });
        (!supplied && BUILTINS.iter().any(|b| same(&b.resource))).then(|| factory(system).1)
    }
    pub(super) fn resolved_provider_metadata(
        &self,
        system: &str,
        version: Option<&str>,
    ) -> Option<std::borrow::Cow<'_, Value>> {
        self.specialized(system, version)
            .map(|source| std::borrow::Cow::Borrowed(&source.meta))
            .or_else(|| {
                (procedural(system) && self.version(system, version).is_ok())
                    .then(|| std::borrow::Cow::Owned(proc_meta(system)))
            })
    }
    pub fn resolve(&self, kind: &str, url: &str, version: Option<&str>) -> Option<Value> {
        self.resolve_parts(kind, url, version, Indexed::resource_with_concepts)
            .ok()
            .flatten()
            .map(std::borrow::Cow::into_owned)
    }

    pub(crate) fn resolve_fallible(
        &self,
        kind: &str,
        url: &str,
        version: Option<&str>,
    ) -> Result<Option<Value>, TxError> {
        Ok(self
            .resolve_parts(kind, url, version, Indexed::resource_with_concepts)?
            .map(std::borrow::Cow::into_owned))
    }

    /// `resolve_fallible` for a caller that reads only the resource's own elements: a code
    /// system in a package store gives its metadata, without reading its concepts back.
    pub(crate) fn resolve_metadata(
        &self,
        kind: &str,
        url: &str,
        version: Option<&str>,
    ) -> Option<std::borrow::Cow<'_, Value>> {
        self.resolve_parts(kind, url, version, |r| {
            if r.stored.is_some() || r.is_packed() {
                std::borrow::Cow::Borrowed(&r.resource)
            } else {
                r.resource_with_concepts()
            }
        }).ok().flatten()
    }

    /// Expose the server's declaration without materializing a database-backed
    /// concept tree. In-memory definitions retain their original concepts.
    pub fn code_system_for_validation(&self, url: &str, version: Option<&str>) -> Option<Value> {
        self.resolve_parts("CodeSystem", url, version, |r| {
            if r.stored.is_none() || r.resource["content"] == "supplement" {
                return r.resource_with_concepts();
            }
            let mut header = r.resource.clone();
            header["content"] = Value::from("not-present");
            std::borrow::Cow::Owned(header)
        }).ok().flatten().map(std::borrow::Cow::into_owned)
    }
    fn resolve_parts(
        &self,
        kind: &str,
        url: &str,
        version: Option<&str>,
        project: fn(&Indexed) -> std::borrow::Cow<'_, Value>,
    ) -> Result<Option<std::borrow::Cow<'_, Value>>, TxError> {
        let (url, mut version) = split_url(url, version);
        if kind == "CodeSystem" {
            let (sys, v) = split_url(url, version);
            version = v.or_else(|| self.system_default(sys));
            if let Some(meta) = self.resolved_provider_metadata(sys, version) {
                return Ok(Some(meta));
            }
        }
        if let Some(r) = self.find_local_resource_arc(kind, url, version, false) {
            return Ok(Some(project(r)));
        }
        if self.catalog.ocl.is_some()
            && matches!(kind, "CodeSystem" | "ValueSet")
            && let Some(r) = self.resolve_ocl_resource(kind, url, version)?
        {
            return Ok(Some(std::borrow::Cow::Owned(project(&r).into_owned())));
        }
        if kind == "ValueSet" {
            for index in self.catalog.stored_valuesets.get(url).into_iter().flatten() {
                if let Ok(e) = self.edition(&self.catalog.editions[*index])
                    && let Ok(Some(r)) = e.stored_value_set(url, version)
                {
                    return Ok(Some(std::borrow::Cow::Owned(r)));
                }
            }
        }
        Ok(None)
    }
    pub fn resources(&self, kind: &str) -> Vec<Value> {
        self.resources_matching(kind, |_| true)
    }

    /// The versions of a code system an unknown-version message lists, as FHIRsmith's
    /// `worker.listVersions`: code system resources (not supplements) count only when they
    /// state a version (`provider.js` listCodeSystemVersions, `cs.version &&`); a provider
    /// (an edition or an executable system) always counts, one with no version as
    /// `(no version)` (`presentVersionList`). Sorted as JS sorts strings, `null` included.
    pub fn listed_versions(&self, system: &str) -> Vec<String> {
        self.listed_versions_with_content(system)
            .into_iter()
            .map(|(v, _)| v)
            .collect()
    }

    /// `listed_versions` as a message presents them: a version that is known but cannot be
    /// used for codes (its content is `example` or `not-present`) says so
    /// (worker.js presentVersionList, CODESYSTEM_VERSION_NOT_USABLE).
    pub fn presented_versions(&self, system: &str) -> Vec<String> {
        self.listed_versions_with_content(system)
            .into_iter()
            .map(|(v, unusable)| match unusable {
                Some(content) => {
                    format!("{v} (known, but its content is {content}, so it can't be used)")
                }
                None => v,
            })
            .collect()
    }

    /// `listed_versions`, each with the content that makes it unusable (`example`,
    /// `not-present`; worker.js listVersions `unusable`): the installed code systems' (provider.js
    /// unusableCodeSystemVersions), then the request's, where a usable one of the version
    /// clears it.
    fn listed_versions_with_content(&self, system: &str) -> Vec<(String, Option<String>)> {
        let unusable_content = |r: &Value| {
            matches!(r["content"].as_str(), Some("example" | "not-present"))
                .then(|| field(r, "content").to_owned())
        };
        let mut unusable: HashMap<&str, String> = HashMap::new();
        let mut supplied_usable: HashSet<&str> = HashSet::new();
        // (the code systems of that url by the catalog's index, not a scan of them all)
        let mut versions: Vec<&str> = vec![];
        for (supplied, i) in self.candidates_tagged("CodeSystem", system) {
            let r = &i.resource;
            let v = field(r, "version");
            if r["content"] == "supplement" || v.is_empty() {
                continue;
            }
            versions.push(v);
            match unusable_content(r) {
                Some(content) => {
                    unusable.insert(v, content);
                }
                None if supplied => {
                    supplied_usable.insert(v);
                }
                None => {}
            }
        }
        for (u, v, content) in self
            .unindexed_cs
            .iter()
            .chain(self.lazy_layers.iter().flat_map(|l| l.unindexed_cs.iter()))
        {
            if u == system && !v.is_empty() {
                versions.push(v);
                unusable.insert(v, content.clone());
            }
        }
        for v in supplied_usable {
            unusable.remove(v);
        }
        let editions = self
            .catalog
            .editions
            .iter()
            .filter(|e| e.meta["url"] == system)
            .map(|e| field(&e.meta, "version"));
        let providers = [UCUM, MIME, LANG, URI, HGVS]
            .into_iter()
            .filter(|s| *s == system)
            .map(proc_version);
        versions.extend(editions.chain(providers));
        versions.sort_by_key(|v| if v.is_empty() { "null" } else { v });
        versions.dedup();
        versions
            .into_iter()
            .map(|v| {
                if v.is_empty() {
                    ("(no version)".to_owned(), None)
                } else {
                    (v.to_owned(), unusable.get(v).cloned())
                }
            })
            .collect()
    }

    /// Whether an inline or session-supplied `tx-resource` CodeSystem with
    /// `content: example | not-present` was recorded for `(system, version)`.
    /// Used by `CodeSystem/$validate-code` because upstream JS `resolveCodeSystem`
    /// accepts these resources via `findInAdditionalResources` (falling through to
    /// normal parameter order rather than `handlePrepareError`).
    pub(crate) fn has_unindexed_cs(&self, system: &str, version: Option<&str>) -> bool {
        let want = version.filter(|v| !v.is_empty());
        self.unindexed_cs
            .iter()
            .chain(self.lazy_layers.iter().flat_map(|l| l.unindexed_cs.iter()))
            .any(|(u, v, _)| u == system && want.is_none_or(|w| !v.is_empty() && v == w))
    }

    /// The most recent non-empty version among unusable (`example`/`not-present`) CodeSystems
    /// for `system` (matching `validate.js` `resolveCodeSystem` + `makeVsForCS`).
    pub(crate) fn unindexed_cs_version(&self, system: &str) -> Option<&str> {
        let mut best: Option<&str> = None;
        for (u, v, _) in self
            .unindexed_cs
            .iter()
            .chain(self.lazy_layers.iter().flat_map(|l| l.unindexed_cs.iter()))
        {
            if u == system && !v.is_empty() && best.is_none_or(|b| version_is_more_recent(v, b)) {
                best = Some(v.as_str());
            }
        }
        best
    }

    /// Whether a concept of an executable code system (UCUM, BCP 47, MIME types) passes
    /// one filter; `None` when the filter is not one that system evaluates.
    pub(crate) fn registry_matches(
        &self,
        system: &str,
        fact: &Value,
        filter: &Value,
    ) -> Option<bool> {
        self.catalog.registries.matches(system, fact, filter).ok()
    }

    pub fn resources_matching(
        &self,
        kind: &str,
        mut matches: impl FnMut(&Value) -> bool,
    ) -> Vec<Value> {
        let mut result: Vec<Value> = self
            .of_type(kind)
            .filter(|r| matches(&r.resource))
            .map(|r| r.resource_with_concepts().into_owned())
            .collect();
        if kind == "CodeSystem" {
            result.extend(
                self.catalog
                    .editions
                    .iter()
                    .map(|e| &e.meta)
                    .filter(|r| matches(r))
                    .cloned(),
            );
            result.extend(
                [UCUM, MIME, LANG, URI, HGVS]
                    .into_iter()
                    .map(proc_meta)
                    .filter(&mut matches),
            );
        }
        if self.catalog.ocl.is_some() && matches!(kind, "CodeSystem" | "ValueSet") {
            let existing: HashSet<(String, String)> = result
                .iter()
                .map(|r| (field(r, "url").to_owned(), field(r, "version").to_owned()))
                .collect();
            for idx in self.ocl_discovered_resources(kind) {
                let key = (
                    field(&idx.resource, "url").to_owned(),
                    field(&idx.resource, "version").to_owned(),
                );
                if !existing.contains(&key) && matches(&idx.resource) {
                    result.push(idx.resource_with_concepts().into_owned());
                }
            }
        }
        result
    }

    pub fn systems(&self) -> Vec<Value> {
        enum Key {
            // a resource map's url key: the code system it holds when all are loaded
            Holder,
            // a factory map's url key: the default
            Default,
            Version(String),
        }
        #[derive(Default)]
        struct Entry {
            keys: Vec<Key>,
            content: String,
            // the url key's code system: whether a core package's, and its version
            holder: Option<(bool, bool, String)>,
        }
        let content_rank = |content: &str| match content {
            "complete" => 2u8,
            "fragment" => 1,
            _ => 0,
        };
        let mut systems: HashMap<String, Entry> = HashMap::new();
        let push_version = |entry: &mut Entry, version: &str| {
            if !entry
                .keys
                .iter()
                .any(|k| matches!(k, Key::Version(v) if v == version))
            {
                entry.keys.push(Key::Version(version.to_owned()));
            }
        };
        for i in self
            .of_type("CodeSystem")
            // A core package code system with no version that hl7.terminology replaces
            // cannot be reached by any reference (see `yields_to_tho`).
            .filter(|i| {
                i.ident().version.is_some()
                    || !self
                        .catalog
                        .yields_to_tho
                        .contains(&(Arc::as_ptr(i) as usize))
            })
        {
            // (what each is, read once per resource: `Indexed::ident`)
            let ident = i.ident();
            let url = ident.url.as_deref().unwrap_or_default();
            let version = ident.version.as_deref().unwrap_or_default();
            let content = ident.content.as_deref().unwrap_or_default();
            // Listing a code system (version) in TerminologyCapabilities says this server
            // supports it: only CodeSystem resources with content `complete` or `fragment`
            // are listed; `not-present` stubs, `example`s and `supplement`s aren't
            // (tx/workers/metadata.js buildCodeSystemEntries, 4be18cdf).
            if url.is_empty() || content_rank(content) == 0 {
                continue;
            }
            let entry = systems.entry(url.to_owned()).or_insert_with(|| Entry {
                content: content.to_owned(),
                ..Entry::default()
            });
            if content_rank(content) > content_rank(&entry.content) {
                entry.content = content.to_owned();
            }
            let (core, tho) = (load::is_core_package(i), is_tho_package(i));
            if tho && entry.holder.as_ref().is_some_and(|(core, _, _)| *core) {
                entry.keys.retain(|k| !matches!(k, Key::Holder));
                entry.holder = None;
            }
            match &entry.holder {
                None => {
                    entry.keys.push(Key::Holder);
                    entry.holder = Some((core, tho, version.to_owned()));
                }
                // a core one never displaces a THO one; else the more recent holds the url
                Some((_, held_tho, held))
                    if !(*held_tho && core) && version_is_more_recent(version, held) =>
                {
                    entry.holder = Some((core, tho, version.to_owned()));
                }
                Some(_) => {}
            }
            if !version.is_empty() {
                push_version(entry, version);
            }
        }
        let mut factories: Vec<(&str, &str, &str)> = self
            .catalog
            .editions
            .iter()
            .map(|e| (field(&e.meta, "url"), field(&e.meta, "version"), "complete"))
            .collect();
        for s in [UCUM, MIME, LANG, URI, HGVS] {
            factories.push((s, proc_version(s), "complete"));
        }
        let ocl_cs: Vec<Arc<Indexed>> = if self.catalog.ocl.is_some() {
            let discovered = self.ocl_discovered_resources("CodeSystem");
            if !discovered.is_empty() {
                discovered.to_vec()
            } else {
                self.catalog
                    .ocl
                    .as_ref()
                    .map(|p| p.cached_code_systems())
                    .unwrap_or_default()
            }
        } else {
            Vec::new()
        };
        for idx in &ocl_cs {
            let url = field(&idx.resource, "url");
            if url.is_empty() {
                continue;
            }
            let ver = field(&idx.resource, "version");
            let content = match field(&idx.resource, "content") {
                "fragment" => "fragment",
                _ => "complete",
            };
            factories.push((url, ver, content));
        }
        // a SNOMED CT edition's partial version: its edition without the release
        // (sqlite-v2/snomed.js getPartialVersion); any other's is its version
        let partial = |version: &str| {
            version
                .find("/version")
                .map_or(version, |at| &version[..at])
                .to_owned()
        };
        let mut seen_url = HashSet::new();
        let mut seen_partial = HashSet::new();
        for (n, &(url, version, content)) in factories.iter().enumerate() {
            let entry = systems.entry(url.to_owned()).or_insert_with(|| Entry {
                content: content.to_owned(),
                ..Entry::default()
            });
            if content_rank(content) > content_rank(&entry.content) {
                entry.content = content.to_owned();
            }
            if version.is_empty() {
                continue;
            }
            if seen_url.insert(url) {
                entry.keys.push(Key::Default);
            }
            push_version(entry, version);
            let part = partial(version);
            if seen_partial.insert((url, part.clone())) {
                // the edition of this partial version loaded last
                let last = factories[n..]
                    .iter()
                    .rev()
                    .find(|(u, v, _)| *u == url && partial(v) == part)
                    .map_or(version, |(_, v, _)| v);
                push_version(entry, last);
            }
        }
        let order = id_order();
        let mut systems: Vec<_> = systems.into_iter().collect();
        // (first by their bytes, which is near the collation's order for urls: the stable
        // sort then finds long runs and compares far fewer; urls the collation holds equal
        // keep their byte order, as before they kept the map's)
        systems.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        systems.sort_by(|a, b| order(&a.0, &b.0));
        systems
            .into_iter()
            .map(|(uri, entry)| {
                let mut versions: Vec<String> = Vec::new();
                let declared: Vec<&str> = entry
                    .keys
                    .iter()
                    .filter_map(|k| match k {
                        Key::Version(v) => Some(v.as_str()),
                        Key::Default | Key::Holder => None,
                    })
                    .collect();
                // (the default of one declared version is that one, and of none there is
                // none, whatever the url resolves to: it is resolved only for more)
                let default = match declared.len() {
                    0 => None,
                    1 => Some(declared[0].to_owned()),
                    _ => self
                        .version(&uri, None)
                        .ok()
                        .filter(|v| declared.contains(&v.as_str())),
                };
                for key in &entry.keys {
                    let version = match key {
                        Key::Version(v) => Some(v.as_str()),
                        Key::Default => default.as_deref(),
                        Key::Holder => entry
                            .holder
                            .as_ref()
                            .map(|(_, _, v)| v.as_str())
                            .filter(|v| !v.is_empty()),
                    };
                    if let Some(version) = version
                        && !versions.iter().any(|v| v == version)
                    {
                        versions.push(version.to_owned());
                    }
                }
                // (each object made with its members in place: no member looked up to set it)
                let mut entry_json = serde_json::Map::with_capacity(3);
                entry_json.insert("uri".into(), uri.into());
                if !versions.is_empty() {
                    let versions = versions
                        .into_iter()
                        .map(|version| {
                            let default = default.as_ref() == Some(&version);
                            let mut declared = serde_json::Map::with_capacity(1 + default as usize);
                            declared.insert("code".into(), version.into());
                            if default {
                                declared.insert("isDefault".into(), true.into());
                            }
                            Value::Object(declared)
                        })
                        .collect();
                    entry_json.insert("version".into(), Value::Array(versions));
                }
                if !entry.content.is_empty() {
                    entry_json.insert("content".into(), entry.content.into());
                }
                Value::Object(entry_json)
            })
            .collect()
    }
    pub(crate) fn hint(&self, name: &str, url: &str) -> Option<&str> {
        self.named_hint(name, url).map(|(_, version)| version)
    }
    /// The version rule of `name`'s kind for `url`, with the parameter name it was given
    /// under. FHIRsmith keeps the -system-version and -valueset-version forms of a rule in
    /// one list and looks a canonical up by URL alone (tx/params.js rulesForSystem), so
    /// either form applies to a code system and to a value set.
    pub(crate) fn named_hint(&self, name: &str, url: &str) -> Option<(&'static str, &str)> {
        if self.versions.is_empty() {
            return None;
        }
        const RULES: [[&str; 2]; 3] = [
            ["force-system-version", "force-valueset-version"],
            ["system-version", "default-valueset-version"],
            ["check-system-version", "check-valueset-version"],
        ];
        let names = match RULES.iter().find(|pair| pair.contains(&name)) {
            Some(pair) if pair[0] == name => [pair[0], pair[1]],
            Some(pair) => [pair[1], pair[0]],
            None => return None,
        };
        names.into_iter().find_map(|name| {
            self.versions
                .get(&(name.into(), url.into()))
                .map(|version| (name, version.as_str()))
        })
    }
    /// The rule FHIRsmith applies to a canonical that states no version: an override, else
    /// a default, else a check-valueset-version (tx/workers/worker.js determineVersionBase;
    /// check-system-version does not choose a version: `version_rules`).
    pub(crate) fn unversioned_rule(&self, url: &str) -> Option<(&'static str, &str)> {
        ["force-system-version", "system-version"]
            .into_iter()
            .find_map(|name| self.named_hint(name, url))
            .or_else(|| {
                self.choosing_check(url)
                    .map(|version| ("check-valueset-version", version))
            })
    }
    /// A code system resource's first parent of a concept (tx/cs/cs-cs.js `parent`).
    pub(crate) fn resource_parent(&self, s: &str, v: Option<&str>, code: &str) -> Option<String> {
        self.base(s, v)
            .ok()
            .flatten()?
            .first_parent(code)
            .map(str::to_owned)
    }
    /// See `Indexed::walk_parent`; the outer None when the code system resource's concept
    /// tree is its hierarchy.
    pub(crate) fn resource_walk_parent(
        &self,
        s: &str,
        v: Option<&str>,
        code: &str,
    ) -> Option<Option<String>> {
        self.base(s, v)
            .ok()
            .flatten()?
            .walk_parent(code)
            .map(|p| p.map(str::to_owned))
    }
    pub fn case_sensitive(&self, s: &str, v: Option<&str>) -> bool {
        !matches!(s, LANG | MIME)
            && self
                .base(s, v)
                .ok()
                .flatten()
                .is_none_or(|b| !crate::indexed::case_insensitive(&b.resource))
    }
    pub(crate) fn code_system_version_needed(&self, system: &str, version: Option<&str>) -> bool {
        self.specialized(system, version).is_none()
            && self
                .base(system, version)
                .ok()
                .flatten()
                .is_some_and(|base| base.resource["versionNeeded"] == true)
    }

    /// The stated default language of the edition serving a system (code_system.default_language).
    pub(crate) fn edition_default_language(
        &self,
        system: &str,
        version: Option<&str>,
    ) -> Result<Option<String>, TxError> {
        match self.specialized(system, version) {
            Some(source) => self
                .edition(source)?
                .default_language()
                .map_err(TxError::from),
            None => Ok(None),
        }
    }

    pub(crate) fn code_system_language(&self, system: &str, version: Option<&str>) -> String {
        self.base(system, version)
            .ok()
            .flatten()
            .and_then(|base| base.resource["language"].as_str().map(str::to_owned))
            .unwrap_or_else(|| "en".to_owned())
    }

    pub(super) fn text_language(
        &self,
        system: &str,
        version: Option<&str>,
        layers: &[&Indexed],
    ) -> Result<String, TxError> {
        let default = self.code_system_language(system, version);
        let native = self.specialized(system, version);
        let base = self.base(system, version)?;
        for language in self.langs.iter().filter(|lang| lang.as_str() != "*") {
            let primary = language.split('-').next().unwrap_or(language);
            if crate::indexed::language_matches(&default, primary)
                || layers
                    .iter()
                    .any(|layer| layer.text_languages().contains(primary))
                || base
                    .as_deref()
                    .is_some_and(|base| base.text_languages().contains(primary))
            {
                return Ok(primary.to_owned());
            }
            if let Some(source) = native
                && self.native_text_languages(source)?.contains(primary)
            {
                return Ok(primary.to_owned());
            }
        }
        // SNOMED CT: the edition's default language when it has descriptions in it, or none at
        // all (sqlite-v2 provider.js _sctFilterLanguage, code_system.default_language; the
        // Spanish edition's is es)
        if self.snomed_grammar(system)
            && let Some(source) = native
        {
            if source.shared.search_default.get().is_none() {
                let present = self.native_text_languages(source)?;
                let stated = self
                    .edition(source)?
                    .default_language()
                    .map_err(TxError::from)?
                    .map(|l| l.split('-').next().unwrap_or(&l).to_ascii_lowercase())
                    .filter(|l| present.is_empty() || present.contains(l));
                let _ = source
                    .shared
                    .search_default
                    .set(stated.unwrap_or_else(|| default.clone()));
            }
            return Ok(source.shared.search_default.get().unwrap().clone());
        }
        Ok(default)
    }

    fn native_text_languages<'a>(
        &self,
        source: &'a Source,
    ) -> Result<&'a HashSet<String>, TxError> {
        Ok(&source.text_languages)
    }

    /// The languages a text filter is matched in: first for the names of the code system
    /// itself, second for the designations of its applied supplements. As FHIRsmith
    /// (CodeSystemProvider.searchLanguage, FHIRsmith #335), both are one language: the
    /// first requested one the code system or an applied supplement has, so a supplement
    /// in a requested language narrows the search to that language. For SNOMED CT it is
    /// the first one the edition has (cs-snomed.js #filterLanguage), so a supplement in
    /// another language adds no matches. RxNorm's names are searched in English whatever
    /// the language and its supplements' in their own (FHIRsmith main's cs-rxnorm.js has
    /// no search language).
    pub(super) fn text_search_languages(
        &self,
        system: &str,
        version: Option<&str>,
        layers: &[&Indexed],
    ) -> Result<(String, String), TxError> {
        if system == RXN {
            return Ok((
                self.text_language(system, version, &[])?,
                self.text_language(system, version, layers)?,
            ));
        }
        let language = if self.snomed_grammar(system) {
            self.text_language(system, version, &[])?
        } else {
            self.text_language(system, version, layers)?
        };
        Ok((language.clone(), language))
    }

    /// The supplements supplied with the request that carry the url of the code system they
    /// supplement (`url|version` of each). Such a supplement claims to be a version of that
    /// code system; FHIRsmith uses it as a supplement and warns about it
    /// (tx/workers/worker.js noteSupplementsWithCodeSystemUrl).
    pub(crate) fn has_same_url_supplements(&self) -> bool {
        self.extra.iter().any(|i| {
            let r = &i.resource;
            r["resourceType"] == "CodeSystem"
                && field(r, "content") == "supplement"
                && field(r, "supplements").split('|').next() == Some(field(r, "url"))
        }) || self
            .lazy_layers
            .iter()
            .any(|layer| !layer.same_url_supplements.is_empty())
    }
    pub(crate) fn same_url_supplements(&self, system: &str) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for r in self.extra.iter().map(|i| &i.resource) {
            if r["resourceType"] == "CodeSystem"
                && field(r, "url") == system
                && field(r, "content") == "supplement"
                && field(r, "supplements").split('|').next() == Some(system)
            {
                let vurl = match field(r, "version") {
                    "" => system.to_owned(),
                    v => format!("{system}|{v}"),
                };
                if !out.contains(&vurl) {
                    out.push(vurl);
                }
            }
        }
        for layer in &self.lazy_layers {
            for &idx in &layer.same_url_supplements {
                let m = &layer.entries[idx as usize].meta;
                if m.url_str(&layer.body) == Some(system) {
                    let vurl = match m.version_str(&layer.body).unwrap_or("") {
                        "" => system.to_owned(),
                        v => format!("{system}|{v}"),
                    };
                    if !out.contains(&vurl) {
                        out.push(vurl);
                    }
                }
            }
        }
        out
    }
    /// Why a `displayLanguage` value is not a usable language: a tag that does not parse,
    /// or (with the language registry installed) a subtag the registry does not know.
    pub(crate) fn display_language_problem(&self, code: &str) -> Option<String> {
        self.catalog.registries.display_language_problem(code)
    }
    pub fn version(&self, sys: &str, v: Option<&str>) -> Result<String, TxError> {
        // (overrides that differ are refused whatever else is asked; defaults that differ
        // where a version is decided without one: `version_rule_conflict`)
        self.override_conflict(sys)?;
        let chosen = match (self.hint("force-system-version", sys), v) {
            (Some(force), Some(given)) if self.version_matches(sys, force, given) => Some(given),
            (Some(force), _) => Some(force),
            (None, Some(given)) => Some(given),
            (None, None) => self.hint("system-version", sys),
        };
        // with no version decided, a check-valueset-version rule chooses one before the
        // server's default; check-system-version does not (`version_rules`)
        let checked = chosen
            .is_none()
            .then(|| self.choosing_check(sys))
            .flatten()
            .and_then(|check| self.pick_version(sys, Some(check)).ok());
        let version = match checked {
            Some(version) => version,
            None => self.pick_version(sys, chosen.or_else(|| self.system_default(sys)))?,
        };
        if let Some(check) = self.system_check(sys)
            && !self.defer_version_check
            && !self.version_matches(sys, check, &version)
        {
            return Err(TxError::new(
                422,
                "conflict",
                format!("Resolved {sys}|{version} conflicts with required version {check}"),
            ));
        }
        Ok(version)
    }
    /// `version`, without the check a `check-system-version` rule makes of the result.
    pub(crate) fn version_unchecked(&self, sys: &str, v: Option<&str>) -> Result<String, TxError> {
        let mut bound = self.clone();
        bound.defer_version_check = true;
        bound.version(sys, v)
    }
    pub(crate) fn unhinted_version(
        &self,
        system: &str,
        requested: Option<&str>,
    ) -> Result<String, TxError> {
        self.pick_version(system, requested.or_else(|| self.system_default(system)))
    }
    fn pick_version(&self, sys: &str, v: Option<&str>) -> Result<String, TxError> {
        let (version, base) =
            crate::timing::measure(|t| &mut t.resolve, || self.pick_version_inner(sys, v))?;
        self.check_no_unknown_modifiers(sys, base.as_deref(), &version)?;
        Ok(version)
    }
    /// What the hierarchy of the CodeSystem resource serving `sys|v` means
    /// (CodeSystem.hierarchyMeaning), when it says. Only a code system served from its
    /// resource has one: an edition or a procedural system says nothing (FHIRsmith's
    /// providers other than cs-cs.js answer null: `hierarchyMeaning`).
    pub(crate) fn hierarchy_meaning(&self, sys: &str, v: Option<&str>) -> Option<String> {
        if self.specialized(sys, v).is_some()
            || (procedural(sys) && v.is_none_or(|x| x == proc_version(sys)))
        {
            return None;
        }
        self.base(sys, v).ok().flatten()?.resource["hierarchyMeaning"]
            .as_str()
            .filter(|m| !m.is_empty())
            .map(str::to_owned)
    }
    /// A code system resource, or a supplement in use for it, with a modifier extension the
    /// server does not understand cannot be used (tx/cs/cs-cs.js constructor, cs-api.js
    /// `_validateSupplements`: `checkNoModifiersAnywhere`).
    fn check_no_unknown_modifiers(
        &self,
        sys: &str,
        base: Option<&Indexed>,
        version: &str,
    ) -> Result<(), TxError> {
        for resource in base.into_iter().chain(self.layers(sys, version)) {
            // (implicit rules first: cs-cs.js constructor, cs-api.js, FHIRsmith d7681bf9)
            if let Some(refusal) = crate::modifiers::implicit_rules_refusal(&resource.resource) {
                return Err(refusal);
            }
            if let Some(finding) = resource.unknown_modifier() {
                return Err(crate::modifiers::refusal(
                    "CodeSystem",
                    &crate::modifiers::vurl(&resource.resource),
                    finding,
                ));
            }
        }
        Ok(())
    }

    // Return the selected resource for modifier checks. Looking it up again would
    // repeat the same provider selection and catalog search for each coding.
    fn pick_version_inner(
        &self,
        sys: &str,
        v: Option<&str>,
    ) -> Result<(String, Option<Arc<Indexed>>), TxError> {
        self.check_release_comparison("CodeSystem", sys, v)?;
        if let Some(s) = self.specialized(sys, v) {
            return Ok((field(&s.meta, "version").into(), None));
        }
        let base = self.base(sys, v)?;
        // Procedural systems supply their own version but still check any base resource.
        if procedural(sys) && v.is_none_or(|x| x == proc_version(sys)) {
            return Ok((proc_version(sys).into(), base));
        }
        if let Some(b) = base {
            return Ok((field(&b.resource, "version").into(), Some(b)));
        }
        if let Some(vp) = self.resolve_virtual(sys, v)? {
            return Ok((vp.version.unwrap_or_default(), None));
        }
        Err(TxError::new(
            404,
            "not-found",
            format!(
                "Unknown code system or edition {sys}{}",
                v.map(|x| format!("|{x}")).unwrap_or_default()
            ),
        ))
    }
}

pub(super) fn versioned_url(resource: &Value) -> String {
    let url = field(resource, "url");
    match field(resource, "version") {
        "" => url.to_owned(),
        version => format!("{url}|{version}"),
    }
}
pub(super) fn nonempty(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}
pub(super) fn proc_version(sys: &str) -> &str {
    match sys {
        UCUM => "2.2",
        HGVS => "2.0",
        _ => "",
    }
}
pub(super) fn provider_metadata(id: &str, system: &str, version: &str, name: &str) -> Value {
    let mut resource = json!({
        "resourceType":"CodeSystem","id":id,"url":system,"name":name,"status":"active",
        "description":"This is a place holder for the code system which is fully supported through internal means (not by this code system)",
        "content":"not-present"
    });
    if !version.is_empty() {
        resource["version"] = version.into();
    }
    resource
}

pub(super) fn proc_meta(s: &str) -> Value {
    let (id, name) = match s {
        HGVS => ("x-hgvs", "HGVS validator"),
        URI => ("x-urls", "URI services"),
        UCUM => ("x-ucum", "UCUM"),
        LANG => ("x-languages", "IETF Lang (BCP 47)"),
        MIME => ("x-mimetypes", "Mime Types"),
        _ => unreachable!("only executable providers have synthetic metadata"),
    };
    provider_metadata(id, s, proc_version(s), name)
}

/// Whether a later resource supplied with the request replaces the one kept so far:
/// FHIRsmith's `VersionUtilities.isSemVer` on both versions (`major.minor[.patch]` in
/// integers without leading zeros, optional `-label` and `+build`) and `isThisOrLater`.
pub(super) fn supplied_version_replaces(kept: &str, later: &str) -> bool {
    fn parse(version: &str) -> Option<(Vec<u64>, Option<&str>, Option<&str>)> {
        let (rest, build) = match version.split_once('+') {
            Some((rest, build)) => (rest, Some(build)),
            None => (version, None),
        };
        let (core, label) = match rest.split_once('-') {
            Some((core, label)) => (core, Some(label)),
            None => (rest, None),
        };
        let parts: Vec<&str> = core.split('.').collect();
        if !matches!(parts.len(), 2 | 3)
            || build.is_some_and(str::is_empty)
            || label.is_some_and(str::is_empty)
        {
            return None;
        }
        let numbers = parts
            .iter()
            .map(|part| {
                (!part.is_empty()
                    && (*part == "0" || !part.starts_with('0'))
                    && part.bytes().all(|b| b.is_ascii_digit()))
                .then(|| part.parse().ok())
                .flatten()
            })
            .collect::<Option<Vec<u64>>>()?;
        Some((numbers, label, build))
    }
    fn text(kept: Option<&str>, later: Option<&str>) -> std::cmp::Ordering {
        use std::cmp::Ordering::*;
        match (kept, later) {
            (None, None) => Equal,
            // a version without the label is the more recent one
            (None, Some(_)) => Greater,
            (Some(_), None) => Less,
            (Some(a), Some(b)) => match (a.parse::<u64>(), b.parse::<u64>()) {
                (Ok(a), Ok(b)) => a.cmp(&b),
                _ => a.cmp(b),
            },
        }
    }
    let (Some(kept), Some(later)) = (parse(kept), parse(later)) else {
        return false;
    };
    // a missing patch sorts before any patch
    kept.0
        .cmp(&later.0)
        .then_with(|| text(kept.1, later.1))
        .then_with(|| text(kept.2, later.2))
        .is_le()
}

fn semver_algorithm(resource: &Value) -> bool {
    (resource["versionAlgorithmCoding"]["code"] == "semver"
        && resource["versionAlgorithmCoding"]["system"]
            .as_str()
            .is_none_or(|s| s == "http://hl7.org/fhir/version-algorithm"))
        || resource["versionAlgorithmString"] == "semver"
}

pub(super) fn resource_version_matches(resource: &Value, criteria: &str) -> bool {
    let candidate = field(resource, "version");
    if candidate == criteria {
        return true;
    }
    let algorithm = resource["versionAlgorithmCoding"]["code"]
        .as_str()
        .or(resource["versionAlgorithmString"].as_str());
    if algorithm.is_some_and(|alg| alg != "semver") {
        return false;
    }
    version_string_matches(candidate, criteria)
}

pub(super) fn version_string_matches(candidate: &str, criteria: &str) -> bool {
    if candidate == criteria {
        return true;
    }
    if !criteria.contains(['x', 'X', '*']) {
        return false;
    }
    // SemVer component wildcards apply to complete components. Prerelease
    // and build labels remain significant even when a numeric part is wild.
    let split = |s: &str| s.find(['-', '+']).unwrap_or(s.len());
    let (pattern, label) = criteria.split_at(split(criteria));
    let (numbers, actual_label) = candidate.split_at(split(candidate));
    let mut parts = numbers.split('.');
    let wanted: Vec<_> = pattern.split('.').collect();
    if !(2..=3).contains(&wanted.len()) || label != actual_label {
        return false;
    }
    for (index, part) in wanted.into_iter().enumerate() {
        let Some(actual) = parts.next() else {
            return false;
        };
        if actual.is_empty()
            || !actual.bytes().all(|b| b.is_ascii_digit())
            || (part != actual && (index == 0 || !matches!(part, "x" | "X" | "*")))
        {
            return false;
        }
    }
    parts.next().is_none()
}

/// A version's sort key: numeric parts in order.
pub(crate) fn version_key(version: &str) -> Vec<String> {
    version
        .split(|c: char| !c.is_alphanumeric())
        .map(|s| {
            s.parse::<u64>()
                .map(|n| format!("{n:020}"))
                .unwrap_or_else(|_| s.to_owned())
        })
        .collect()
}

/// What `View::unspecialized_lookup` reads besides the code: the code system resource and, for
/// UCUM, the common-unit value set, found once.
/// Whether designation `d` is the preferred one for its language with the value `display`
/// (an expansion row then takes the display as the provider's).
pub(crate) fn explicit_preference(
    d: &impl crate::fact::DesignationView,
    display: Option<&str>,
) -> bool {
    d.use_system() == Some("http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra")
        && d.use_code() == Some("preferredForLanguage")
        && d.value() == display
}
