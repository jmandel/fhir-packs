//! Concept fact lookups, batch hydration, expansion row projections, and probing.
use super::{
    LISTED_INDEX_MAX_ORDINALS, ListedKey, ListedOrdinals, Source, UnknownCode, VIEW_FACTS_KEPT,
    View, explicit_preference, nonempty, procedural, split_url,
};
use crate::TxError;
use crate::edition::SCT;
use crate::fact::{Designation, Fact, Text};
use crate::hgvs::HGVS;
use crate::indexed::Indexed;
use crate::procedural::{ICF, MIME, UCUM, qualified_icf};
use crate::{field, list};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

impl View {
    pub(crate) fn snomed_normal_forms(
        &self,
        version: Option<&str>,
        codes: &[String],
        need_full: bool,
        need_terse: bool,
    ) -> Result<crate::fact::NormalForms, TxError> {
        let ver = self.version(SCT, version)?;
        self.specialized(SCT, nonempty(&ver))
            .map(|source| {
                self.edition(source)?
                    .batch_normal_forms(codes, need_full, need_terse)
                    .map_err(TxError::from)
            })
            .unwrap_or_else(|| Ok(HashMap::new()))
    }

    /// `fact` as JSON, for the tests and the readers that read JSON.
    pub fn lookup(&self, sys: &str, v: Option<&str>, code: &str) -> Result<Option<Value>, TxError> {
        Ok(self.fact(sys, v, code)?.map(|f| f.to_value()))
    }
    /// `facts` as JSON, for the tests.
    pub fn bulk(
        &self,
        sys: &str,
        v: Option<&str>,
        codes: &[String],
    ) -> Result<HashMap<String, Value>, TxError> {
        Ok(json_facts(self.facts(sys, v, codes)?))
    }
    /// The facts of a code, as the view lays them out (its supplements, display languages).
    pub(crate) fn fact(
        &self,
        sys: &str,
        v: Option<&str>,
        code: &str,
    ) -> Result<Option<Fact>, TxError> {
        self.lookup_kept(sys, v, code, true)
    }
    /// `lookup` of a code this request reads once (`$lookup`'s own code): an edition's facts
    /// are not also copied into the view's fact cache.
    pub(crate) fn fact_once(
        &self,
        sys: &str,
        v: Option<&str>,
        code: &str,
    ) -> Result<Option<Fact>, TxError> {
        self.lookup_kept(sys, v, code, false)
    }
    fn lookup_kept(
        &self,
        sys: &str,
        v: Option<&str>,
        code: &str,
        keep: bool,
    ) -> Result<Option<Fact>, TxError> {
        self.check()?;
        let ver = self.version(sys, v)?;
        let v = nonempty(&ver);
        let f = match self.specialized(sys, v) {
            Some(s) if !keep => self.edition_fact(s, code)?,
            _ => self.raw_lookup(sys, v, code)?,
        };
        let layers = self.layers(sys, &ver);
        if let Some(e) = f.as_ref().and_then(|f| f.code_error.as_ref()) {
            // The code resolves but says something that is not true (an expression with a
            // value on no axis): "not found" would hide the reason.
            return Err(
                TxError::new(400, "code-invalid", e["text"].as_str().unwrap_or(code))
                    .with_terminology("invalid-code", e["id"].as_str().unwrap_or("")),
            );
        }
        if let Some(mut fact) = f {
            if let Some(names) = self
                .specialized(sys, v)
                .and_then(|s| s.config.lookup_name.as_ref())
            {
                let languages: Vec<String> =
                    self.langs.iter().filter(|l| *l != "*").cloned().collect();
                fact.lookup_name = Some(Text::copy(names.pick(&languages)));
            }
            if self.snomed_grammar(sys)
                && let Some(source) = self.specialized(sys, v)
            {
                for key in self
                    .props
                    .iter()
                    .filter(|k| matches!(k.as_str(), "normalForm" | "normalFormTerse"))
                {
                    if let Some(form) = self
                        .edition(source)?
                        .named_normal_form(code, key == "normalForm")
                        .map_err(TxError::from)?
                        && let Some(props) = &mut fact.properties
                    {
                        props.push(
                            crate::fact::Property::new(
                                Text::copy(key),
                                crate::fact::PropValue::String(form.into()),
                            )
                            .named(),
                        );
                    }
                }
            }
            let rows = self.layer_rows(&layers, &[fact.code().unwrap_or("").to_owned()])?;
            Ok(Some(self.apply_facts(sys, fact, &layers, &rows)))
        } else {
            Ok(None)
        }
    }

    pub(super) fn edition_fact(
        &self,
        source: &Source,
        code: &str,
    ) -> Result<Option<Fact>, TxError> {
        Ok(self
            .edition_facts(&*self.edition(source)?, &[code.to_owned()])?
            .remove(code))
    }
    pub(super) fn raw_lookup(
        &self,
        sys: &str,
        v: Option<&str>,
        code: &str,
    ) -> Result<Option<Fact>, TxError> {
        if let Some(p) = self.point(sys, v) {
            return Ok(p.lookup(sys, v, code)?.as_ref().map(Fact::from_value));
        }
        Ok(if let Some(s) = self.specialized(sys, v) {
            let key = (s.path.clone(), code.to_owned());
            let cached = self.fact_cache.borrow().get(&key).cloned();
            match cached {
                Some(f) => f,
                None => {
                    let fact = self.edition_fact(s, code)?;
                    // (a validation looks the same code up in several steps: the facts read
                    // are kept for this view's request alone, as `prefetch` keeps them)
                    let mut cache = self.fact_cache.borrow_mut();
                    if cache.len() < VIEW_FACTS_KEPT {
                        cache.insert(key, fact.clone());
                    }
                    fact
                }
            }
        } else if let Some(vp) = self.virtual_provider(sys, v) {
            self.virtual_lookup(&vp, code)?
        } else if let Some(handle) = self.ocl_remote_cs(sys, v) {
            self.ocl_remote_lookup(&handle, code)?
        } else {
            self.unspecialized_lookup(sys, code, &Unspecialized::new(self, sys, v)?)?
        })
    }
    /// `raw_lookup` of a code of a system no edition serves here (`specialized`), with what
    /// it reads resolved once for the codes of a request (`Unspecialized`).
    fn unspecialized_lookup(
        &self,
        sys: &str,
        code: &str,
        resolved: &Unspecialized,
    ) -> Result<Option<Fact>, TxError> {
        Ok(if sys == HGVS {
            self.hgvs_lookup(code)?
        } else if procedural(sys) {
            let mut fact = self.catalog.registries.fact(sys, code);
            if sys == UCUM
                && let Some(f) = fact.as_mut()
            {
                let common = resolved
                    .ucum_common
                    .as_deref()
                    .and_then(|i| i.listed_displays(code));
                let common_designations = common
                    .into_iter()
                    .flatten()
                    .filter(|display| display.as_str() != code)
                    .map(|display| {
                        let mut d = Designation::empty();
                        d.set_language("en");
                        d.set_value(Text::copy(display));
                        d.set_use(ucum_common_use());
                        d
                    })
                    .collect::<Vec<_>>();
                let own = f.designations().len();
                if self.all_designations {
                    // (an expansion lists the analysis before the code)
                    let mut expansion: Vec<Designation> =
                        f.designations().iter().rev().cloned().collect();
                    if let Some(analysis) = expansion.first_mut()
                        && let Some(display) = analysis.value()
                    {
                        let value = crate::procedural::ucum_expansion_analysis(code, display);
                        analysis.set_value(value);
                    }
                    for d in &mut expansion {
                        let usage = d.use_().cloned().unwrap_or_default();
                        d.set_use(Arc::new(usage.with_display("Preferred For Language")));
                    }
                    expansion.extend(common_designations.iter().cloned());
                    let native_count = own + common_designations.len();
                    f.expansion_designations = Some(expansion);
                    f.native_designation_count = Some(native_count);
                }
                if let Some(display) = common.and_then(|labels| labels.first())
                    && self.langs.first().is_none_or(|l| l.starts_with("en"))
                {
                    f.display = Some(Text::copy(display));
                }
                if !common_designations.is_empty() {
                    f.designations
                        .as_mut()
                        .expect("UCUM designations")
                        .extend(common_designations);
                }
            }
            fact
        } else {
            resolved.base.as_deref().and_then(|i| {
                i.fact(code)
                    .map(|f| {
                        let mut f = Fact::from_value(&f);
                        f.base_language = Some(i.resource["language"].as_str().map(Text::copy));
                        if sys == "urn:iso:std:iso:3166"
                            && f.properties().iter().any(|p| {
                                p.code() == Some("user-assigned") && p.value_boolean() == Some(true)
                            })
                        {
                            f.extension_display = Some("placeholder".into())
                        }
                        f
                    })
                    .or_else(|| {
                        (sys == ICF)
                            .then(|| qualified_icf(i, code))
                            .flatten()
                            .map(|f| Fact::from_value(&f))
                    })
                    .or_else(|| i.reserved_fact(code).map(|f| Fact::from_value(&f)))
            })
        })
    }
    pub fn invalid_code_reason(&self, sys: &str, v: Option<&str>, code: &str) -> Option<String> {
        // a code that is not a media type: where it stops being one (cs-mimetypes.js locate)
        if sys == MIME && !code.is_empty() {
            return crate::procedural::media_type_problem(code);
        }
        if sys == HGVS {
            return self
                .remote
                .hgvs_results
                .borrow()
                .get(code)
                .and_then(|decision| decision.reason())
                .map(str::to_owned);
        }
        // An expression of the CPT grammar that breaks its rules: the rules it breaks.
        if code.contains(':')
            && let Some(source) = self.specialized(sys, v)
            && source.config.cpt_grammar
        {
            return self.edition(source).ok()?.cpt_reason(code).ok().flatten();
        }
        // A code that is not a concept id is parsed as an expression (cs-snomed.js `locate`):
        // where FHIRsmith's parser rejects it, its parse error is the reason.
        if self.snomed_grammar(sys)
            && !code.bytes().all(|b| b.is_ascii_digit())
            && self.specialized(sys, v).is_some()
            && let Some(reason) = crate::edition::fhirsmith_grammar_error(code)
        {
            Some(format!("Not a valid expression: {reason}"))
        } else if self.snomed_grammar(sys) && crate::edition::expression_syntax(code) {
            self.edition(self.specialized(sys, v)?)
                .ok()?
                .invalid_expression_reason(code)
                .ok()
                .flatten()
        } else if sys == ICF {
            crate::procedural::invalid_icf_reason(self.base(sys, v).ok().flatten()?.as_ref(), code)
        } else if let Some(message) =
            self.edition_message(sys, v, |c| c.unknown_code_message_id.as_ref(), code)
        {
            // compatibility.unknownCodeMessageId: the provider's reason (UNII, cs-unii.js locate)
            Some(message)
        } else {
            self.catalog.registries.invalid_reason(sys, code)
        }
    }
    /// What this server does because FHIRsmith does it (`crate::parity`).
    pub fn parity(&self) -> crate::parity::Parity {
        self.catalog.parity()
    }
    /// How `$expand` answers a code that a value set include lists, or that a concept
    /// filter of an include names, and that the code system does not have: the one place
    /// that reads the manifest's `errors_for_invalid_codes` (FHIRsmith
    /// `modules.tx.errorsForInvalidCodes`, tx/workers/expand.js `#unknownCode`). A code
    /// missing from a fragment or example code system may be in another part of it, so it
    /// is only ever a warning. `None`: the code system cannot say (not present, or not
    /// found), which the selection reports as before.
    pub(crate) fn unknown_code(&self, sys: &str, version: Option<&str>) -> Option<UnknownCode> {
        if self.can_decide_code_absence(sys, version) {
            Some(
                if self
                    .catalog
                    .readers
                    .errors_for_invalid_codes
                    .load(std::sync::atomic::Ordering::Relaxed)
                {
                    UnknownCode::Error
                } else {
                    UnknownCode::Warning
                },
            )
        } else {
            self.base(sys, version)
                .ok()
                .flatten()
                .filter(|base| {
                    matches!(
                        base.resource["content"].as_str(),
                        Some("fragment" | "example")
                    )
                })
                .map(|_| UnknownCode::Warning)
        }
    }
    pub fn can_decide_code_absence(&self, sys: &str, version: Option<&str>) -> bool {
        procedural(sys)
            || self.specialized(sys, version).is_some()
            || self.virtual_provider(sys, version).is_some()
            || self.ocl_remote_cs(sys, version).is_some()
            || self
                .base(sys, version)
                .ok()
                .flatten()
                .is_some_and(|base| base.resource["content"] == "complete")
    }

    pub(crate) fn listed_ordinals(
        &self,
        resource: Option<&Arc<Indexed>>,
        system: &str,
        version: &str,
        concepts: &[Value],
        clause: (&'static str, usize),
    ) -> Result<Option<Arc<ListedOrdinals>>, TxError> {
        // Existence here depends only on the bound immutable native edition.
        // A session CodeSystem replacement makes specialized return None.
        // An include with no concept list selects the whole system, not nothing.
        if concepts.is_empty() {
            return Ok(None);
        }
        // (an edition whose codes are its concept codes as written; a SNOMED CT expression is
        // left to the ordinary read below)
        let Some(source) = self
            .specialized(system, nonempty(version))
            .filter(|s| s.config.codes_are_concept_codes())
        else {
            return Ok(None);
        };
        // An installed resource, or one a client supplied (the same content is the same
        // resource while the upload index holds it: `Catalog::index_resource`), keyed by its
        // address; the entry's weak reference makes the address its own. A list of no kept
        // resource is keyed by its codes.
        let layer = &self.catalog.readers.reuse.listed_ordinals;
        // (an entry by content is the list's whatever the resource)
        let same = |key: &ListedKey, weak: &Option<std::sync::Weak<Indexed>>| match (key, weak) {
            (ListedKey::Content(..), _) => true,
            (ListedKey::Resource(..), Some(weak)) => resource.is_some_and(|r| {
                std::ptr::eq(weak.as_ptr(), Arc::as_ptr(r)) && weak.strong_count() > 0
            }),
            (ListedKey::Resource(..), None) => false,
        };
        let lookup = |key: &ListedKey| {
            let mut cache = self.catalog.listed_index.lock().unwrap();
            let hit = match cache.get(key) {
                Some((weak, ordinals)) if same(key, weak) => Some(ordinals.clone()),
                Some(_) => {
                    cache.remove(key);
                    None
                }
                None => None,
            };
            drop(cache);
            if hit.is_some() {
                layer.hit();
            } else {
                layer.miss();
            }
            hit
        };
        // (a resource the request or its session supplies is keyed by its codes too: its
        // index is made again once the upload index lets it go, at another address)
        let supplied = resource.is_some_and(|r| self.is_extra(r));
        let mut key = resource.filter(|_| layer.enabled() && !supplied).map(|r| {
            ListedKey::Resource(
                Arc::as_ptr(r) as usize,
                source.path.clone(),
                clause.0,
                clause.1,
            )
        });
        if let Some(key) = &key
            && let Some(hit) = lookup(key)
        {
            return Ok(Some(hit));
        }
        let mut seen = HashSet::with_capacity(concepts.len());
        let mut codes = Vec::with_capacity(concepts.len());
        for (i, concept) in concepts.iter().enumerate() {
            if i % 512 == 0 {
                self.check()?;
            }
            let Some(code) = concept["code"].as_str() else {
                return Ok(None);
            };
            if code.is_empty()
                || self.snomed_grammar(system) && crate::edition::expression_syntax(code)
                || !seen.insert(code)
            {
                // Duplicate annotations may match differently during text search.
                return Ok(None);
            }
            codes.push(code.to_owned());
        }
        drop(seen);
        if (resource.is_none() || supplied) && layer.enabled() {
            use sha2::Digest;
            let mut hash = sha2::Sha256::new();
            for code in &codes {
                hash.update((code.len() as u64).to_le_bytes());
                hash.update(code.as_bytes());
            }
            let content = ListedKey::Content(source.path.clone(), hash.finalize().into());
            if let Some(hit) = lookup(&content) {
                return Ok(Some(hit));
            }
            key = Some(content);
        }
        let reader = self.edition(source)?;
        let mut index = ListedOrdinals {
            present: Vec::new(),
            missing: Vec::new(),
        };
        // (one statement for the list, which names the codes the edition lacks)
        self.check()?;
        let absent = reader.absent_codes(&codes).map_err(TxError::from)?;
        for (ordinal, code) in codes.iter().enumerate() {
            if absent.contains(code) {
                index.missing.push(ordinal);
            } else {
                index.present.push(ordinal);
            }
        }
        index.present.shrink_to_fit();
        index.missing.shrink_to_fit();
        let index = Arc::new(index);
        let Some(key) = key else {
            return Ok(Some(index));
        };
        let mut cache = self.catalog.listed_index.lock().unwrap();
        if let Some((weak, existing)) = cache.peek(&key)
            && same(&key, weak)
        {
            return Ok(Some(existing.clone()));
        }
        // Bound both ordinal storage (8 MiB on a 64-bit host) and the number
        // of per-definition text caches (each retains up to 1 MiB).
        let entry_size = index.present.len() + index.missing.len();
        if entry_size > LISTED_INDEX_MAX_ORDINALS {
            // Larger than the whole cache: use it for this request, keep nothing.
            return Ok(Some(index));
        }
        // (an entry whose resource is gone is dropped first)
        cache.retain(|_, (weak, _)| weak.as_ref().is_none_or(|weak| weak.strong_count() > 0));
        let weak = match key {
            ListedKey::Resource(..) => resource.map(Arc::downgrade),
            ListedKey::Content(..) => None,
        };
        let mut evicted = Vec::new();
        if cache.insert_evicting(key, (weak, index.clone()), entry_size, &mut evicted) {
            if !evicted.is_empty() {
                layer.evict(evicted.len());
            }
            layer.store();
        }
        Ok(Some(index))
    }
    /// The stored displays of codes of an edition (empty for a code system that is not one).
    pub(crate) fn stored_displays(
        &self,
        sys: &str,
        v: Option<&str>,
        codes: &[String],
    ) -> Result<HashMap<String, String>, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        match self.specialized(sys, nonempty(&version)) {
            Some(s) => self
                .edition(s)?
                .stored_displays(codes)
                .map_err(TxError::from),
            None => Ok(HashMap::new()),
        }
    }
    /// Whether `probe_codes` finds every code `lookup` finds in a native edition (a code
    /// it does not find has no concept): not for an edition with postcoordination, whose
    /// lookup also answers an expression it does not hold, if only with an error.
    pub(crate) fn probe_decides(&self, sys: &str, v: Option<&str>) -> Result<bool, TxError> {
        let version = self.version(sys, v)?;
        Ok(self
            .specialized(sys, nonempty(&version))
            .is_some_and(|s| !s.config.postcoordination))
    }
    pub fn probe_codes(
        &self,
        sys: &str,
        v: Option<&str>,
        codes: &[String],
    ) -> Result<HashMap<String, String>, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        if let Some(p) = self.point(sys, v) {
            let mut found = HashMap::new();
            for code in codes {
                if p.lookup(sys, v, code)?.is_some() { found.insert(code.clone(), code.clone()); }
            }
            return Ok(found);
        }
        if let Some(s) = self.specialized(sys, v) {
            return self.edition(s)?.probe_codes(codes).map_err(TxError::from);
        }
        if let Some(vp) = self.virtual_provider(sys, v) {
            let mut out = HashMap::new();
            for c in codes {
                if self.virtual_lookup(&vp, c)?.is_some() {
                    out.insert(c.clone(), c.clone());
                }
            }
            return Ok(out);
        }
        if let Some(handle) = self.ocl_remote_cs(sys, v) {
            let mut out = HashMap::new();
            for c in codes {
                if self.ocl_remote_lookup(&handle, c)?.is_some() {
                    out.insert(c.clone(), c.clone());
                }
            }
            return Ok(out);
        }
        let mut out = HashMap::new();
        // (the code system resource found once for all the codes)
        let base = (sys != HGVS && !procedural(sys))
            .then(|| self.base(sys, v))
            .transpose()?
            .flatten();
        for c in codes {
            let canonical = if sys == HGVS {
                self.hgvs_lookup(c)?.map(|_| c.clone())
            } else if procedural(sys) {
                self.catalog.registries.canonical_code(sys, c)
            } else {
                base.as_deref().and_then(|b| {
                    b.code_as_written(c)
                        .map(str::to_owned)
                        .or_else(|| b.reserved_fact(c).map(|_| c.clone()))
                        .or_else(|| {
                            (sys == ICF)
                                .then(|| qualified_icf(b, c))
                                .flatten()
                                .map(|_| c.clone())
                        })
                })
            };
            if let Some(canon) = canonical {
                out.insert(c.clone(), canon);
            }
        }
        Ok(out)
    }
    /// A required supplement that does not apply to any of the code systems in use is
    /// reported, with every other such one, as not found (validate.js, expand.js:
    /// VALUESET_SUPPLEMENT_MISSING of the unused supplements).
    pub fn check_required_for(&self, systems: &[(String, String)]) -> Result<(), TxError> {
        self.check_supplements_for(systems, &self.requested)
    }

    pub(crate) fn check_supplements_for(
        &self,
        systems: &[(String, String)],
        supplements: &[String],
    ) -> Result<(), TxError> {
        let mut unused = vec![];
        for required in supplements {
            let (url, version) = split_url(required, None);
            if !systems.iter().any(|(sys, ver)| {
                self.layers(sys, ver).iter().any(|l| {
                    l.resource["url"] == url
                        && version.is_none_or(|v| field(&l.resource, "version") == v)
                })
            }) {
                unused.push(required.as_str());
            }
        }
        if unused.is_empty() {
            return Ok(());
        }
        let label = if unused.len() == 1 {
            "supplement"
        } else {
            "supplements"
        };
        Err(TxError::new(
            422,
            "not-found",
            format!("Required {label} not found: {}", unused.join(",")),
        )
        .with_terminology("not-found", "VALUESET_SUPPLEMENT_MISSING"))
    }
    pub fn prefetch(&self, sys: &str, v: Option<&str>, codes: &[String]) -> Result<(), TxError> {
        self.check()?;
        let ver = self.version(sys, v)?;
        for layer in self.layers(sys, &ver) {
            if let Some(db) = &layer.disk {
                let mut cache = self.layer_cache.borrow_mut();
                let entries = cache.entry(std::ptr::from_ref(layer).addr()).or_default();
                let missing = codes
                    .iter()
                    .filter(|c| !entries.contains_key(*c))
                    .cloned()
                    .collect::<Vec<_>>();
                if !missing.is_empty() {
                    let mut rows = db.facts(&missing)?;
                    for code in missing {
                        let fact = rows.remove(&code);
                        entries.insert(code, fact);
                    }
                }
            }
        }
        if let Some(s) = self.specialized(sys, nonempty(&ver)) {
            let need: Vec<_> = codes
                .iter()
                .filter(|c| {
                    !self
                        .fact_cache
                        .borrow()
                        .contains_key(&(s.path.clone(), (*c).clone()))
                })
                .cloned()
                .collect();
            let edition = self.edition(s)?;
            let mut raw = self.edition_facts(&edition, &need)?;
            let mut cache = self.fact_cache.borrow_mut();
            for c in need {
                let val = raw.remove(&c);
                cache.insert((s.path.clone(), c), val);
            }
        }
        Ok(())
    }

    /// Plain native displays in page order, without constructing JSON facts or a code map.
    /// Localized and supplemented rows still use the normal provider projection.
    pub(crate) fn mapped_expansion_displays<'a>(
        &self,
        sys: &str,
        v: Option<&str>,
        codes: impl ExactSizeIterator<Item = &'a str>,
    ) -> Result<Option<crate::edition::MappedDisplays>, TxError> {
        if !self.langs.is_empty() {
            return Ok(None);
        }
        self.check()?;
        // (an edition whose flat rows are its concept rows; any other source, or a version
        // that does not resolve, is left to the ordinary read)
        let Ok(version) = self.version(sys, v) else {
            return Ok(None);
        };
        let Some(source) = self
            .specialized(sys, nonempty(&version))
            .filter(|s| s.config.flat_rows_from_concepts)
        else {
            return Ok(None);
        };
        let source_version = field(&source.meta, "version");
        if !self.layers(sys, source_version).is_empty()
            || (source_version != version && !self.layers(sys, &version).is_empty())
        {
            return Ok(None);
        }
        self.edition(source)?
            .mapped_expansion_displays(codes)
            .map_err(TxError::from)
    }

    /// SNOMED CT, LOINC and RxNorm rows of code, display and status only (`expansion_facts`
    /// with `flat`), the supplements in force applied; None where the edition cannot give
    /// them (`Edition::bulk_flat_expansion`) or the system is another.
    pub(super) fn flat_rows(
        &self,
        sys: &str,
        v: Option<&str>,
        codes: &[String],
    ) -> Result<Option<HashMap<String, Fact>>, TxError> {
        self.check()?;
        // (an edition whose flat rows are its concept rows; any other source, or a version
        // that does not resolve, is left to the ordinary read)
        let Ok(version) = self.version(sys, v) else {
            return Ok(None);
        };
        let Some(s) = self
            .specialized(sys, nonempty(&version))
            .filter(|s| s.config.flat_rows_from_concepts)
        else {
            return Ok(None);
        };
        let Some(rows) = self
            .edition(s)?
            .bulk_flat_expansion(codes)
            .map_err(TxError::from)?
        else {
            return Ok(None);
        };
        // A supplement in force (a global one, or one the request names) can still
        // change a flat row's display or report itself used; it reads only the
        // row's code, display and the request (no display language, designations
        // or properties are asked for here), so it is applied to the flat facts.
        let l = self.layers(sys, field(&s.meta, "version"));
        if l.is_empty() {
            return Ok(Some(rows));
        }
        let layer_rows = self.layer_rows(&l, codes)?;
        Ok(Some(
            rows.into_iter()
                .map(|(k, f)| (k, self.apply_facts(sys, f, &l, &layer_rows)))
                .collect(),
        ))
    }
    /// Facts that give each code's status (`inactive`) as `expansion_facts` gives it, read
    /// as cheaply as the edition allows: the flat rows whatever the display languages (a
    /// display is not what is asked), else the rows without properties.
    pub(crate) fn status_facts(
        &self,
        sys: &str,
        v: Option<&str>,
        codes: &[String],
    ) -> Result<HashMap<String, Fact>, TxError> {
        if let Some(rows) = self.flat_rows(sys, v, codes)? {
            return self.with_unreported_status(sys, v, rows);
        }
        // A code system resource's code: its stored fact's `inactive`, read in place (the
        // lookup and the supplements and display languages `bulk` applies leave it as is)
        if !matches!(sys, SCT | crate::edition::LOINC | crate::edition::RXN) {
            self.check()?;
            let ver = self.version(sys, v)?;
            let v = nonempty(&ver);
            if self.specialized(sys, v).is_none() {
                let resolved = Unspecialized::new(self, sys, v)?;
                if let Some(ref base) = resolved.base {
                    let mut out = HashMap::with_capacity(codes.len());
                    for code in codes {
                        let fact = match base.fact(code) {
                            Some(f) => Fact {
                                inactive: f["inactive"].as_bool(),
                                ..Fact::default()
                            },
                            None => match self.unspecialized_lookup(sys, code, &resolved)? {
                                Some(f) => f,
                                None => continue,
                            },
                        };
                        out.insert(code.clone(), fact);
                    }
                    return Ok(out);
                }
            }
        }
        self.expansion_facts(sys, v, codes, true, false)
    }
    /// RxNorm: the status of an inactive row as an expansion lists it (`expansion_facts`).
    pub(super) fn with_unreported_status(
        &self,
        sys: &str,
        v: Option<&str>,
        mut facts: HashMap<String, Fact>,
    ) -> Result<HashMap<String, Fact>, TxError> {
        // (an inactive concept's status, where the file states it: `unreported_status`)
        if facts.values().any(Fact::is_inactive) {
            let version = self.version(sys, v)?;
            if let Some(source) = self.specialized(sys, nonempty(&version)) {
                self.edition(source)?
                    .unreported_status(&mut facts)
                    .map_err(TxError::from)?;
            }
        }
        Ok(facts)
    }
    pub(crate) fn expansion_facts(
        &self,
        sys: &str,
        v: Option<&str>,
        codes: &[String],
        flat: bool,
        properties: bool,
    ) -> Result<HashMap<String, Fact>, TxError> {
        let star = ["*".to_owned()];
        self.expansion_facts_masked(
            sys,
            v,
            codes,
            !flat && !properties,
            &[],
            if properties { &star[..] } else { &[] },
            false,
            properties,
        )
    }
    /// The fact mask of expansion rows (task 185): the designations and properties they list.
    /// `no_layers`: no supplement is in force.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn expansion_mask<'a>(
        &self,
        sys: &str,
        no_layers: bool,
        show_des: bool,
        selectors: &'a [&'a str],
        props: &'a [String],
        has_uri_selector: bool,
        nested: bool,
    ) -> crate::fact::FactMask<'a> {
        use crate::fact::{DesignationMask, FactMask, PropertyMask};
        let default_en_dialects = self.snomed_grammar(sys)
            && no_layers
            && self.langs_default
            && self
                .langs
                .first()
                .is_some_and(|lang| crate::indexed::language_matches(lang, "en"));
        let designations = if !show_des {
            if self.langs.is_empty() {
                DesignationMask::None
            } else if default_en_dialects {
                DesignationMask::DialectsOnly
            } else {
                DesignationMask::All
            }
        } else if self.langs.is_empty() {
            if self.snomed_grammar(sys) && no_layers {
                DesignationMask::Significant { dialects: false }
            } else if !selectors.is_empty() && no_layers {
                DesignationMask::Selected(selectors)
            } else {
                DesignationMask::All
            }
        } else if default_en_dialects {
            DesignationMask::Significant { dialects: true }
        } else {
            DesignationMask::All
        };
        let has_star = props.iter().any(|p| p == "*");
        let properties = if props.is_empty() {
            PropertyMask::ExpansionBase {
                need_parent: nested,
            }
        } else if has_star || has_uri_selector {
            PropertyMask::All {
                links: true,
                postcoordination: false,
            }
        } else {
            PropertyMask::Named {
                codes: props,
                need_parent: nested,
            }
        };
        let definition = props
            .iter()
            .any(|p| p == "definition" || p == "http://hl7.org/fhir/concept-properties#definition");
        FactMask {
            definition,
            designations,
            properties,
            property_parts: false,
        }
    }
    /// Whether the edition serving `sys` at `v` gives a display-only row's display from its
    /// items in the display languages (`Config::display_rows_from_language_items`); false for
    /// any other source, or a version that does not resolve.
    pub(crate) fn display_rows_from_language_items(&self, sys: &str, v: Option<&str>) -> bool {
        self.version(sys, v).is_ok_and(|version| {
            self.specialized(sys, nonempty(&version))
                .is_some_and(|s| s.config.display_rows_from_language_items)
        })
    }
    /// Projected facts for `$expand` rows: pushes designation selectors, property lists,
    /// hierarchy nesting (`nested`), and `definition` requirements down into native editions
    /// via `FactMask` while preserving supplement layering and display-language semantics.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn expansion_facts_masked(
        &self,
        sys: &str,
        v: Option<&str>,
        codes: &[String],
        show_des: bool,
        selectors: &[&str],
        props: &[String],
        has_uri_selector: bool,
        nested: bool,
    ) -> Result<HashMap<String, Fact>, TxError> {
        let with_native_status = |facts| self.with_unreported_status(sys, v, facts);
        let flat = !nested && !show_des && props.is_empty();
        if flat
            && self.langs.is_empty()
            && let Some(rows) = self.flat_rows(sys, v, codes)?
        {
            return with_native_status(rows);
        }
        if flat && self.display_rows_from_language_items(sys, v) {
            // rows that show a display only, in a display language: of the designations only
            // those the display can be chosen from (`Edition::expansion_displays`); a code a
            // supplement in force has facts for has them all, as below
            self.check()?;
            let version = self.version(sys, v)?;
            if let Some(s) = self.specialized(sys, nonempty(&version)) {
                let edition = self.edition(s)?;
                if let Some(mut facts) = edition
                    .expansion_displays(codes, &self.langs)
                    .map_err(TxError::from)?
                {
                    let l = self.layers(sys, field(&s.meta, "version"));
                    let rows = self.layer_rows(&l, codes)?;
                    let supplemented: Vec<String> = codes
                        .iter()
                        .filter(|code| {
                            l.iter().enumerate().any(|(n, layer)| {
                                rows.get(&n).is_some_and(|r| r.contains_key(*code))
                                    || layer.fact(code).is_some()
                            })
                        })
                        .cloned()
                        .collect();
                    let whole = if supplemented.is_empty() {
                        Some(HashMap::new())
                    } else {
                        edition
                            .bulk_without_properties(&supplemented, crate::edition::Names::All)
                            .map_err(TxError::from)?
                    };
                    if let Some(whole) = whole {
                        facts.extend(whole);
                        return Ok(facts
                            .into_iter()
                            .map(|(k, f)| (k, self.apply_facts(sys, f, &l, &rows)))
                            .collect());
                    }
                }
            }
        }
        self.check()?;
        let version = self.version(sys, v)?;
        if let Some(s) = self.specialized(sys, nonempty(&version)) {
            let l = self.layers(sys, field(&s.meta, "version"));
            let mask = self.expansion_mask(
                sys,
                l.is_empty(),
                show_des,
                selectors,
                props,
                has_uri_selector,
                nested,
            );
            let facts = self
                .edition(s)?
                .facts_masked(codes, &mask)
                .map_err(TxError::from)?;
            let facts = if l.is_empty() && self.langs.is_empty() {
                facts
            } else {
                let rows = self.layer_rows(&l, codes)?;
                facts
                    .into_iter()
                    .map(|(k, f)| (k, self.apply_facts(sys, f, &l, &rows)))
                    .collect()
            };
            return with_native_status(facts);
        }
        if flat && let Some(facts) = self.lean_resource_rows(sys, v, codes)? {
            return Ok(facts);
        }
        with_native_status(self.facts(sys, v, codes)?)
    }
    /// Flat expansion rows (no designations or properties listed) of a code system
    /// resource's codes with no supplement in force: each fact as `bulk` makes it, but its
    /// designations read where they are kept, not copied (a flat row reads them only to
    /// choose the display and to see whether one is the display's preferred designation,
    /// which is noted as `_explicitPreference`). None: another kind of system.
    fn lean_resource_rows(
        &self,
        sys: &str,
        v: Option<&str>,
        codes: &[String],
    ) -> Result<Option<HashMap<String, Fact>>, TxError> {
        if matches!(sys, SCT | crate::edition::LOINC | crate::edition::RXN) {
            return Ok(None);
        }
        self.check()?;
        let ver = self.version(sys, v)?;
        let v = nonempty(&ver);
        if self.specialized(sys, v).is_some() || !self.layers(sys, &ver).is_empty() {
            return Ok(None);
        }
        let resolved = Unspecialized::new(self, sys, v)?;
        let Some(ref base) = resolved.base else {
            return Ok(None);
        };
        let base_language = base.resource["language"].as_str().map(Text::copy);
        let language = base_language.as_deref().filter(|l| !l.is_empty());
        let mut out = HashMap::with_capacity(codes.len());
        for code in codes {
            let Some(stored) = base.fact(code) else {
                // (not a concept as written: as `bulk`)
                if let Some(fact) = self.unspecialized_lookup(sys, code, &resolved)? {
                    let fact = if self.langs.is_empty() {
                        fact
                    } else {
                        self.apply_facts(sys, fact, &[], &HashMap::new())
                    };
                    out.insert(code.clone(), fact);
                }
                continue;
            };
            let Some(fields) = stored.as_object() else {
                return Ok(None);
            };
            let mut fact =
                Fact::from_members(fields.iter().filter(|(key, _)| *key != "designation"));
            // (what `unspecialized_lookup` adds)
            fact.base_language = Some(base_language.clone());
            if sys == "urn:iso:std:iso:3166"
                && fact
                    .properties()
                    .iter()
                    .any(|p| p.code() == Some("user-assigned") && p.value_boolean() == Some(true))
            {
                fact.extension_display = Some("placeholder".into())
            }
            let designations = list(&stored, "designation");
            // (what `apply_facts` does with no supplement: the display in the languages)
            if !self.langs.is_empty()
                && let Some(selected) =
                    self.resource_display(fact.display.is_some(), language, designations)
            {
                let selected = Designation::from_value(&designations[selected]);
                fact.base_display = fact.display.take();
                fact.display = selected.value_text().cloned();
                fact.localized_designation = Some(selected);
            }
            let explicit = designations
                .iter()
                .any(|d| explicit_preference(d, fact.display()));
            fact.explicit_preference = Some(explicit);
            out.insert(code.clone(), fact);
        }
        Ok(Some(out))
    }
    pub(crate) fn facts(
        &self,
        sys: &str,
        v: Option<&str>,
        codes: &[String],
    ) -> Result<HashMap<String, Fact>, TxError> {
        self.check()?;
        let ver = self.version(sys, v)?;
        let v = nonempty(&ver);
        if let Some(s) = self.specialized(sys, v) {
            let l = self.layers(sys, field(&s.meta, "version"));
            let rows = self.layer_rows(&l, codes)?;
            return Ok(self
                .edition(s)?
                .facts(codes)
                .map_err(TxError::from)?
                .into_iter()
                .map(|(k, f)| (k, self.apply_facts(sys, f, &l, &rows)))
                .collect());
        }
        let mut out = HashMap::new();
        if let Some(vp) = self.virtual_provider(sys, v) {
            for code in codes {
                if let Some(fact) = self.virtual_lookup(&vp, code)? {
                    out.insert(code.clone(), fact);
                }
            }
        } else if let Some(handle) = self.ocl_remote_cs(sys, v) {
            for code in codes {
                if let Some(fact) = self.ocl_remote_lookup(&handle, code)? {
                    out.insert(code.clone(), fact);
                }
            }
        } else {
            let resolved = Unspecialized::new(self, sys, v)?;
            for code in codes {
                if let Some(fact) = self.unspecialized_lookup(sys, code, &resolved)? {
                    out.insert(code.clone(), fact);
                }
            }
        }
        let layers = self.layers(sys, &ver);
        if !layers.is_empty() || !self.langs.is_empty() {
            let canonical = out
                .values()
                .map(|f| f.code().unwrap_or("").to_owned())
                .collect::<Vec<_>>();
            let rows = self.layer_rows(&layers, &canonical)?;
            for fact in out.values_mut() {
                *fact = self.apply_facts(sys, std::mem::take(fact), &layers, &rows);
            }
        }
        Ok(out)
    }
    /// Whether the code system resource declares a property of this code (with or without
    /// a uri).
    pub fn property_declared(&self, sys: &str, v: Option<&str>, code: &str) -> bool {
        let Ok(version) = self.version(sys, v) else {
            return false;
        };
        self.base(sys, nonempty(&version))
            .ok()
            .flatten()
            .is_some_and(|b| {
                list(&b.resource, "property")
                    .iter()
                    .any(|d| field(d, "code") == code)
            })
    }
    pub fn property_uri(&self, sys: &str, v: Option<&str>, code: &str) -> Option<String> {
        if let Some(source) = self.specialized(sys, v)
            && source.config.expansion_properties.iter().any(|p| p == code)
        {
            return source.config.property_uris.get(code).cloned();
        }
        let version = self.version(sys, v).ok()?;
        // Supplemental values carry their own declaration during expansion.
        // A declaration in an unrelated layer cannot identify a base value.
        list(
            &self.base(sys, nonempty(&version)).ok().flatten()?.resource,
            "property",
        )
        .iter()
        .find(|d| field(d, "code") == code)?
        .get("uri")?
        .as_str()
        .map(str::to_string)
    }
}

fn ucum_common_use() -> Arc<crate::fact::Coding> {
    static USE: std::sync::LazyLock<Arc<crate::fact::Coding>> = std::sync::LazyLock::new(|| {
        Arc::new(
            crate::fact::Coding::new()
                .with_system("http://snomed.info/sct")
                .with_code("900000000000013009"),
        )
    });
    USE.clone()
}
/// Typed facts as JSON (for the readers that read JSON).
fn json_facts(facts: HashMap<String, Fact>) -> HashMap<String, Value> {
    facts
        .into_iter()
        .map(|(code, fact)| (code, fact.to_value()))
        .collect()
}
struct Unspecialized {
    base: Option<Arc<Indexed>>,
    ucum_common: Option<Arc<Indexed>>,
}
impl Unspecialized {
    fn new(view: &View, sys: &str, v: Option<&str>) -> Result<Self, TxError> {
        Ok(Unspecialized {
            base: (sys != HGVS && !procedural(sys))
                .then(|| view.base(sys, v))
                .transpose()?
                .flatten(),
            ucum_common: (sys == UCUM)
                .then(|| {
                    view.resource("ValueSet", "http://hl7.org/fhir/ValueSet/ucum-common", None)
                })
                .transpose()?
                .flatten(),
        })
    }
}

#[cfg(test)]
mod t266_supplement_order_tests {
    use crate::Catalog;
    use crate::engine::execute;
    use serde_json::{Value, json};
    use std::sync::Arc;

    fn params(parts: Vec<Value>) -> Value {
        json!({"resourceType": "Parameters", "parameter": parts})
    }

    #[test]
    fn expand_reports_unknown_codesystem_before_missing_valueset_supplement() {
        // Task 266 Bug P1 (hl7dk/dk-core dk-core-diagnosis-codes & dk-core-icpc2-codes):
        // ValueSet declares an uninstalled `valueset-supplement` AND includes an uninstalled
        // CodeSystem. FHIRsmith (tx/workers/expand.js:2596-2606) walks compose first and
        // returns 422 UNKNOWN_CODESYSTEM_EXP rather than failing eagerly with
        // VALUESET_SUPPLEMENT_MISSING.
        let vs_unknown_cs = json!({
            "resourceType": "ValueSet",
            "url": "urn:test:dk-diagnosis",
            "version": "1.0.0",
            "status": "active",
            "extension": [{
                "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
                "valueCanonical": "urn:test:supp:icd10-da"
            }],
            "compose": {
                "include": [{"system": "urn:test:uninstalled:icd-10"}]
            }
        });
        let cs_known = json!({
            "resourceType": "CodeSystem",
            "url": "urn:test:known",
            "version": "1.0",
            "status": "active",
            "content": "complete",
            "concept": [
                {"code": "a", "display": "Alpha"},
                {"code": "b", "display": "Beta"}
            ]
        });
        let vs_two_missing_supps = json!({
            "resourceType": "ValueSet",
            "url": "urn:test:two-missing-supps",
            "status": "active",
            "extension": [
                {
                    "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
                    "valueCanonical": "urn:test:supp:missing-1"
                },
                {
                    "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
                    "valueCanonical": "urn:test:supp:missing-2"
                }
            ],
            "compose": {
                "include": [{"system": "urn:test:known"}]
            }
        });
        let catalog = Arc::new(
            Catalog::load(vec![], vec![vs_unknown_cs, cs_known, vs_two_missing_supps]).unwrap(),
        );

        // 1. Unknown CodeSystem wins over missing supplement on $expand (both paged and unpaged).
        for extra in [vec![], vec![json!({"name": "count", "valueInteger": 1000})]] {
            let mut ps = vec![json!({"name": "url", "valueUri": "urn:test:dk-diagnosis"})];
            ps.extend(extra);
            let p = params(ps);
            let view = catalog.view(vec![], &p).for_expansion();
            let err = execute(&view, "ValueSet", "expand", &p).unwrap_err();
            assert_eq!(err.status, 422);
            assert_eq!(
                err.outcome()["issue"][0]["extension"][0]["valueString"],
                "UNKNOWN_CODESYSTEM_EXP",
                "expected UNKNOWN_CODESYSTEM_EXP, got: {}",
                err.outcome()
            );
        }

        // 2. Full page (count=1) stops before checking required supplements (expand.js).
        let p_page = params(vec![
            json!({"name": "url", "valueUri": "urn:test:two-missing-supps"}),
            json!({"name": "count", "valueInteger": 1}),
        ]);
        let page = execute(
            &catalog.view(vec![], &p_page).for_expansion(),
            "ValueSet",
            "expand",
            &p_page,
        )
        .unwrap();
        assert_eq!(page["expansion"]["contains"].as_array().unwrap().len(), 1);

        // 3. Unpaged $expand collects ALL missing supplements into a plural error message.
        let p_all = params(vec![
            json!({"name": "url", "valueUri": "urn:test:two-missing-supps"}),
        ]);
        let err = execute(
            &catalog.view(vec![], &p_all).for_expansion(),
            "ValueSet",
            "expand",
            &p_all,
        )
        .unwrap_err();
        assert_eq!(err.status, 422);
        assert_eq!(
            err.outcome()["issue"][0]["extension"][0]["valueString"],
            "VALUESET_SUPPLEMENT_MISSING"
        );
        assert_eq!(
            err.message,
            "Required supplements not found: urn:test:supp:missing-1,urn:test:supp:missing-2"
        );

        // 4. ValueSet/$validate-code still reports 422 VALUESET_SUPPLEMENT_MISSING.
        let p_val = params(vec![
            json!({"name": "url", "valueUri": "urn:test:dk-diagnosis"}),
            json!({"name": "system", "valueUri": "urn:test:uninstalled:icd-10"}),
            json!({"name": "code", "valueCode": "A00"}),
        ]);
        let err = execute(
            &catalog.view(vec![], &p_val),
            "ValueSet",
            "validate-code",
            &p_val,
        )
        .unwrap_err();
        assert_eq!(err.status, 422);
        assert_eq!(
            err.outcome()["issue"][0]["extension"][0]["valueString"],
            "VALUESET_SUPPLEMENT_MISSING"
        );
    }
}
