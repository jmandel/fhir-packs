//! Selecting concepts of a code system: which filters the edition, the code system
//! resource or a registry evaluates and which a supplement does, whether one concept
//! matches, and a page of the concepts a selection gives.
use super::*;
mod excluding;

/// How an enumerable intersection acquires its ordering from this provider.
/// An open enumeration can decide membership outside the examples it lists.
pub(crate) enum CandidateOrder {
    Open,
    Traversal(Arc<Indexed>),
}

/// Result of evaluating an extended VCL filter (`of` or set-valued property `in`/`not-in`).
pub(crate) enum ExtEvalResult {
    Edition {
        path: std::path::PathBuf,
        ids: crate::edition::Set,
    },
    Codes {
        set: HashSet<String>,
        /// When true, matches every valid concept in `(system, version)` NOT in `set`.
        negated: bool,
    },
}

fn hierarchy_operand(filters: &[Value]) -> Option<(&str, bool)> {
    let [f] = filters else { return None };
    if !matches!(field(f, "property"), "code" | "concept") {
        return None;
    }
    let inclusive = match field(f, "op") {
        "is-a" => true,
        "descendent-of" => false,
        _ => return None,
    };
    Some((f["value"].as_str()?, inclusive))
}

impl View {
    /// The `FILTER_NOT_UNDERSTOOD` error for a filter the code system's edition does not
    /// understand (its `filter` rows), else None. A
    /// filter a supplement evaluates, and any other problem, is left to the evaluation.
    /// Operational failures (cancellation, storage, etc.) are propagated as `Err`.
    pub(crate) fn filter_not_understood(
        &self,
        sys: &str,
        v: Option<&str>,
        filter: &Value,
    ) -> Result<Option<TxError>, TxError> {
        if let Some(p) = self.point(sys, v) {
            p.matches(sys, v, None, std::slice::from_ref(filter))?;
            return Ok(None);
        }
        if matches!(
            sys,
            crate::procedural::UCUM | crate::procedural::LANG | crate::procedural::MIME
        ) {
            let (key, op, value) = (
                field(filter, "property"),
                field(filter, "op"),
                field(filter, "value"),
            );
            return Ok((!crate::procedural::filter_understood(sys, key, op, value))
                .then(|| crate::procedural::filter_not_understood(key, op, value)));
        }
        let version = match self.version(sys, v) {
            Ok(version) => version,
            Err(e) if e.status == 404 => return Ok(None),
            Err(e) => return Err(e),
        };
        let v = nonempty(&version);
        if self.virtual_provider(sys, v).is_some() {
            // `cs-virtual.js` `doesFilter() { return true; }`
            return Ok(None);
        }
        if sys == crate::finite::CURRENCIES
            && let Some(base) = self.base(sys, v)?
        {
            return Ok(self
                .currency_filter(&base, &Value::Null, filter)
                .and_then(Result::err));
        }
        let layers = self.layers(sys, &version);
        let Some(source) = self.specialized(sys, v) else {
            // A code system resource: what cs-cs.js `doesFilter` refuses (a property the
            // resource does not declare, an operator its property does not take) is refused
            // before any code is looked at, which `Indexed::matches` decides by the filter
            // alone. A filter a supplement evaluates is not the provider's.
            let Some(b) = self.base(sys, v)? else {
                return Ok(None);
            };
            let (native, _) = self.split_filters(sys, v, std::slice::from_ref(filter), &layers)?;
            let Some(f) = native.first() else {
                return Ok(None);
            };
            return Ok(match self.resource_match(sys, &b, &json!({}), f) {
                Err(e) if e.has_message_id("FILTER_NOT_UNDERSTOOD") => Some(e),
                _ => None,
            });
        };
        let (native, _) = self.split_filters(sys, v, std::slice::from_ref(filter), &layers)?;
        if native.is_empty() {
            return Ok(None);
        }
        match self.edition(source)?.check_filters(&native) {
            Err(e @ crate::edition::EditionError::InvalidFilter(..)) => Err(e.into()),
            Err(e @ crate::edition::EditionError::UnsupportedFilter(_)) => Ok(Some(e.into())),
            Err(
                e @ (crate::edition::EditionError::Timeout(_)
                | crate::edition::EditionError::EclInterrupted(_)
                | crate::edition::EditionError::OutOfMemory(_)
                | crate::edition::EditionError::Storage(_)
                | crate::edition::EditionError::TooCostly(_)),
            ) => Err(e.into()),
            _ => Ok(None),
        }
    }
    fn split_filters(
        &self,
        sys: &str,
        version: Option<&str>,
        filters: &[Value],
        layers: &[&Indexed],
    ) -> Result<(Vec<Value>, Vec<Value>), TxError> {
        let regex_designations = self
            .edition_config(sys, version.unwrap_or_default())
            .is_some_and(|c| c.display_regex_designations());
        let regex_language = if regex_designations
            && filters
                .iter()
                .any(|f| f["property"] == "display" && f["op"] == "regex")
        {
            Some(self.text_language(sys, version, layers)?)
        } else {
            None
        };
        // FHIRsmith evaluates a filter from the supplements only when the code system does
        // not do it itself (tx/workers/supplement-filters.js `supplementFilter`, `doesFilter`):
        // a property the edition has, or one a code system resource declares (cs-cs.js
        // `doesFilter`: `=`, `in`, `not-in`, `regex` and, since FHIRsmith 4c4faac0, `exists`
        // on a property it defines), ignores the supplements' values.
        let edition = self
            .specialized(sys, version)
            .map(|s| self.edition(s))
            .transpose()?;
        let base = self.base(sys, version)?;
        let is_virtual = self.virtual_provider(sys, version).is_some();
        let provider_does = |f: &Value| {
            if is_virtual {
                return true;
            }
            let k = field(f, "property");
            match &edition {
                Some(e) => e.owns_filter(k),
                None => base.as_deref().is_some_and(|b| {
                    b.declared().contains(k)
                        && (f["op"] != "exists"
                            || b.resource["property"]
                                .as_array()
                                .is_some_and(|ds| ds.iter().any(|d| d["code"] == k)))
                }),
            }
        };
        let (native, layered): (Vec<_>, Vec<_>) = filters
            .iter()
            .cloned()
            .map(|mut f| {
                if f["property"] == "display"
                    && f["op"] == "regex"
                    && let Some(lang) = regex_language.as_deref()
                {
                    f["_language"] = lang.split('-').next().unwrap_or(lang).into();
                }
                f
            })
            .partition(|f| {
                let k = field(f, "property");
                !layers.iter().any(|l| l.declared().contains(k))
                    || !matches!(field(f, "op"), "=" | "in" | "not-in" | "exists" | "regex")
                    || provider_does(f)
                    || matches!(k, "concept" | "code" | "parent" | "child")
                    || (sys == UCUM && k == "canonical")
                    || (sys == MIME && matches!(k, "registered" | "base"))
                    || (sys == crate::procedural::M49
                        && matches!(k, "type" | "class")
                        && f["op"] == "=")
                    || (sys == LANG
                        && matches!(
                            k,
                            "language" | "script" | "region" | "variant" | "extension"
                        ))
            });
        if sys == HGVS && !native.is_empty() {
            return Err(TxError::unsupported("Filters are not supported for HGVS"));
        }
        Ok((native, layered))
    }
    fn record_filter_layers(&self, layers: &[&Indexed], extra: &[Value]) {
        if self.selection_sources.is_none() || extra.is_empty() {
            return;
        }
        for layer in layers {
            if extra
                .iter()
                .any(|f| layer.declared().contains(field(f, "property")))
            {
                self.record_selection_layer(layer);
            }
        }
    }
    pub(crate) fn probe_candidates(
        &self,
        sys: &str,
        v: Option<&str>,
        filters: &[Value],
        codes: &[&str],
    ) -> Result<HashSet<String>, TxError> {
        self.check()?;
        if self.snomed_grammar(sys)
            && let Some(source) = self.specialized(sys, v)
            && let Some((parent, inclusive)) = hierarchy_operand(filters)
            && codes.iter().all(|c| !crate::edition::expression_syntax(c))
        {
            return self
                .edition(source)?
                .hierarchy_candidates(parent, inclusive, codes)
                .map_err(TxError::from);
        }
        let mut hits = HashSet::new();
        for &code in codes {
            if self.matches(sys, v, code, filters)? {
                hits.insert(code.to_owned());
            }
        }
        Ok(hits)
    }

    /// Advertise only selections whose enumeration and point semantics are known.
    /// Other provider/parameter combinations retain the ordinary selection plan.
    pub(crate) fn candidate_order(
        &self,
        sys: &str,
        version: &str,
        filters: &[Value],
    ) -> Option<CandidateOrder> {
        let [f] = filters else { return None };
        if sys == UCUM && f["property"] == "canonical" && f["op"] == "=" {
            return Some(CandidateOrder::Open);
        }
        hierarchy_operand(filters)?;
        let v = nonempty(version);
        if self.specialized(sys, v).is_some() {
            return self.snomed_grammar(sys).then_some(CandidateOrder::Open);
        }
        let base = self.base(sys, v).ok().flatten()?;
        (!procedural(sys)
            && sys != ICF
            && !self.snomed_grammar(sys)
            && base.resource["content"] == "complete")
            .then_some(CandidateOrder::Traversal(base))
    }

    pub fn matches(
        &self,
        sys: &str,
        v: Option<&str>,
        code: &str,
        filters: &[Value],
    ) -> Result<bool, TxError> {
        self.check()?;
        if let Some(p) = self.point(sys, v) {
            return p.matches(sys, v, Some(code), filters);
        }
        let ver = self.version(sys, v)?;
        let v = nonempty(&ver);
        let layers = self.layers(sys, &ver);
        let (native, extra) = self.split_filters(sys, v, filters, &layers)?;
        for filter in &extra {
            // A property can occur on any number of supplements. Negative operators
            // complement the union of positive hits.
            let (positive, inverted) = positive_filter(filter)?;
            if self.layer_matches(&layers, code, &positive)? == inverted {
                return Ok(false);
            }
        }
        if let Some(s) = self.specialized(sys, v) {
            return self
                .edition(s)?
                .matches_native(code, &native, self.is_validation())
                .map_err(TxError::from);
        }
        if let Some(vp) = self.virtual_provider(sys, v) {
            return self.virtual_filter_matches(&vp, code, &native);
        }
        let Some(fact) = self.lookup(sys, v, code)? else {
            return Ok(false);
        };
        if !filters.is_empty()
            && self
                .base(sys, v)?
                .is_some_and(|b| b.fact(code).is_none() && b.reserved_fact(code).is_some())
        {
            return Ok(false);
        }
        // The code system's own filters see its own values, not a supplement's.
        let own = if layers.is_empty() || native.is_empty() || procedural(sys) {
            None
        } else {
            self.raw_lookup(sys, v, code)?.map(|f| f.to_value())
        };
        self.native_filters_match(sys, v, own.as_ref().unwrap_or(&fact), &native)
    }
    /// `matches` for each of `codes`, in bulk where an edition evaluates every filter.
    pub(crate) fn matches_many(
        &self,
        sys: &str,
        v: Option<&str>,
        codes: &[String],
        filters: &[Value],
    ) -> Result<Vec<bool>, TxError> {
        if codes.is_empty() {
            return Ok(vec![]);
        }
        self.check()?;
        if let Some(p) = self.point(sys, v) {
            return codes.iter().map(|code| p.matches(sys, v, Some(code), filters)).collect();
        }
        let ver = self.version(sys, v)?;
        let layers = self.layers(sys, &ver);
        let (native, extra) = self.split_filters(sys, nonempty(&ver), filters, &layers)?;
        match self.specialized(sys, nonempty(&ver)) {
            Some(s) if extra.is_empty() => self
                .edition(s)?
                .matches_native_many(codes, &native, self.is_validation())
                .map_err(TxError::from),
            _ => codes
                .iter()
                .map(|code| self.matches(sys, v, code, filters))
                .collect(),
        }
    }
    /// Whether a concept of a registry or of a code system resource passes every filter
    /// that its provider evaluates itself.
    fn native_filters_match(
        &self,
        sys: &str,
        v: Option<&str>,
        fact: &Value,
        filters: &[Value],
    ) -> Result<bool, TxError> {
        for f in filters {
            let ok = if procedural(sys) {
                self.catalog.registries.matches(sys, fact, f)?
            } else {
                let base = self
                    .base(sys, v)?
                    .ok_or_else(|| TxError::unsupported(sys))?;
                self.resource_match(sys, &base, fact, f)?
            };
            if !ok {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn layer_matches(&self, layers: &[&Indexed], code: &str, f: &Value) -> Result<bool, TxError> {
        let key = field(f, "property");
        let rows = self.layer_rows(layers, &[code.to_owned()])?;
        let vals = layers
            .iter()
            .enumerate()
            .filter_map(|(i, l)| {
                rows.get(&i)
                    .and_then(|r| r.get(code))
                    .map(crate::indexed::FactRef::Borrowed)
                    .or_else(|| l.fact(code).map(crate::indexed::FactRef::Shared))
            })
            .flat_map(|fact| values(&fact, key).map(str_value).collect::<Vec<_>>());
        literal(vals, field(f, "op"), field(f, "value"))
    }
    /// cs-currency.js: the bundled ISO 4217 table understands `decimals = <n>` and no
    /// other filter. None for any other code system resource.
    fn currency_filter(
        &self,
        b: &Indexed,
        fact: &Value,
        f: &Value,
    ) -> Option<Result<bool, TxError>> {
        if field(&b.resource, "url") != crate::finite::CURRENCIES
            || !BUILTINS.iter().any(|t| std::ptr::eq(t.as_ref(), b))
        {
            return None;
        }
        if field(f, "property") == "decimals" && field(f, "op") == "=" {
            return Some(Ok(values(fact, "decimals")
                .map(str_value)
                .any(|v| v == field(f, "value"))));
        }
        Some(Err(TxError::unsupported(format!(
            "The filter \"{} {} {}\" is not understood or supported",
            field(f, "property"),
            field(f, "op"),
            field(f, "value")
        ))
        .with_terminology("vs-invalid", "FILTER_NOT_UNDERSTOOD")))
    }
    fn resource_match(
        &self,
        sys: &str,
        b: &Indexed,
        fact: &Value,
        f: &Value,
    ) -> Result<bool, TxError> {
        if let Some(answer) = self.currency_filter(b, fact, f) {
            return answer;
        }
        if sys == crate::procedural::M49
            && matches!(field(f, "property"), "type" | "class")
            && f["op"] == "="
        {
            return Ok(b.fact(field(fact, "code")).is_some_and(|base| {
                values(&base, "class").any(|category| category == &f["value"])
            }));
        }
        if sys == ICF {
            let (k, op, w) = (field(f, "property"), field(f, "op"), field(f, "value"));
            let code = field(fact, "code");
            let stem = code.split(['.', '+']).next().unwrap_or(code);
            if k == "qualified" && op == "=" {
                if !matches!(w, "true" | "false") {
                    return Err(crate::procedural::filter_not_understood(k, op, w));
                }
                return Ok((stem != code) == (w == "true"));
            }
            if matches!(
                k,
                "performance"
                    | "capacity"
                    | "extent"
                    | "barrier"
                    | "facilitator"
                    | "nature"
                    | "localization"
                    | "capacity-with-assistance"
                    | "performance-without-assistance"
            ) && op == "exists"
            {
                if !matches!(w, "true" | "false") {
                    return Err(crate::procedural::filter_not_understood(k, op, w));
                }
                return Ok(
                    values(fact, k).any(|v| !v.as_str().unwrap_or("").ends_with("-8"))
                        == (w == "true"),
                );
            }
            if stem != code
                && k == "concept"
                && let Some(base) = b.fact(stem)
            {
                return b.matches(&base, f, self.is_validation());
            }
        }
        b.matches(fact, f, self.is_validation())
    }
    pub(crate) fn listed_annotation_matcher<'a>(
        &'a self,
        sys: &str,
        v: Option<&str>,
        query: &str,
        default: Option<&'a str>,
    ) -> Result<impl Fn(&Value) -> bool + 'a, TxError> {
        let fallback = default
            .map(str::to_owned)
            .unwrap_or_else(|| self.code_system_language(sys, v));
        let language = self.text_language(sys, v, &self.layers(sys, v.unwrap_or("")))?;
        let test =
            crate::text_search::NameTest::new(crate::text_search::Query::new(query, &language));
        Ok(move |annotation: &Value| {
            crate::indexed::name_matches(annotation, &test, Some(language.as_str()), &fallback)
        })
    }

    /// Test listed concepts with their provider’s expansion designations and supplemental names.
    /// Procedural codes can be outside the provider’s enumerator.
    pub(crate) fn listed_text_hits(
        &self,
        sys: &str,
        v: Option<&str>,
        codes: &[String],
        query: &str,
    ) -> Result<HashSet<String>, TxError> {
        self.check()?;
        let version = match self.version(sys, v) {
            Ok(v) => v,
            Err(e) if e.status == 404 => return Ok(HashSet::new()),
            Err(e) => return Err(e),
        };
        let v = nonempty(&version);
        let layers = self.layers(sys, &version);
        let (language, layer_language) = self.text_search_languages(sys, v, &layers)?;
        let (language, layer_language) = (Some(language.as_str()), Some(layer_language.as_str()));
        let wanted: HashSet<&str> = codes.iter().map(String::as_str).collect();
        let mut hits = HashSet::new();
        if let Some(source) = self.specialized(sys, v) {
            hits = self
                .edition(source)?
                .listed_text_hits(codes, query, language)
                .map_err(TxError::from)?;
        } else {
            let base = self.base(sys, v)?;
            for code in codes {
                self.check()?;
                if procedural(sys) {
                    if self.raw_lookup(sys, v, code)?.is_some_and(|f| {
                        crate::indexed::text_matches_language(&f.to_value(), query, language, "en")
                    }) {
                        hits.insert(code.clone());
                    }
                } else if let Some(base) = base.as_deref()
                    && base.fact(code).is_some_and(|f| {
                        crate::indexed::text_matches_language(
                            &f,
                            query,
                            language,
                            base.resource["language"].as_str().unwrap_or("en"),
                        )
                    })
                {
                    hits.insert(code.clone());
                }
            }
        }
        for layer in layers {
            let matches = layer.supplement_search(query, layer_language);
            let mut contributes = false;
            for code in matches {
                if wanted.contains(code.as_str()) {
                    contributes |= hits.insert(code);
                }
            }
            if contributes {
                self.record_selection_layer(layer);
            }
        }
        Ok(hits)
    }
    /// A page of the ordered, de-duplicated union of several filter-only selections of one
    /// native edition, in the order `page` gives each selection. None when a selection
    /// needs more than the edition itself; the caller then combines complete selections.
    pub(crate) fn page_union(
        &self,
        sys: &str,
        v: Option<&str>,
        clauses: &[&[Value]],
        active_only: bool,
        offset: usize,
        count: usize,
    ) -> Result<Option<Page>, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        let Some(source) = self.specialized(sys, v) else {
            return Ok(None);
        };
        let layers = self.layers(sys, &version);
        let mut native = Vec::with_capacity(clauses.len());
        let mut closed = true;
        for filters in clauses {
            let (own, extra) = self.split_filters(sys, v, filters, &layers)?;
            if !extra.is_empty() {
                return Ok(None);
            }
            // A union is the whole answer when each of its selections is, as `page` says of it.
            closed &= edition_selection_closed(Some(source), filters, (&own, &[]), None);
            native.push(own);
        }
        let native: Vec<&[Value]> = native.iter().map(Vec::as_slice).collect();
        let Some((total, codes)) = self
            .edition(source)?
            .union_page(&native, active_only, offset, count)
            .map_err(TxError::from)?
        else {
            return Ok(None);
        };
        Ok(Some(Page {
            total,
            codes,
            closed,
        }))
    }
    /// `page` over a native edition that a supplement takes part in, by a filter on a
    /// property it declares or by text. The same selection as the general path in `page`,
    /// with every set held as the edition's local IDs: only codes a supplement names are
    /// looked up, and only the returned page is read back as codes. None where the edition
    /// lists a selection without IDs (alias listings) or decides codes that are not
    /// concepts (expressions of a whole code system, CPT expressions); `page` then combines
    /// codes.
    #[allow(clippy::too_many_arguments)]
    fn edition_overlay_page(
        &self,
        (e, file): (&Edition, &std::path::Path),
        (native, extra): (&[Value], &[Value]),
        layers: &[&Indexed],
        active_only: bool,
        text: Option<(&str, Option<&str>)>,
        (overlay_hits, text_sources): (&[String], &HashMap<String, usize>),
        offset: usize,
        count: usize,
    ) -> Result<Option<(usize, Vec<String>)>, TxError> {
        let lang = text.and_then(|(_, lang)| lang);
        let text = text.map(|(q, _)| q);
        let (finite, checks) = supplement_filters(extra, layers, |l, k, op, w| {
            let ordinals = l.positive_ordinals(k, op, w)?;
            if ordinals.is_empty() {
                return Ok(vec![]);
            }
            let members = l.edition_members(file, &ordinals, |codes| {
                e.concept_ids(codes).map_err(TxError::from)
            })?;
            Ok(members
                .into_iter()
                .map(|m| m.map_or_else(Member::Code, Member::Id))
                .collect())
        })?;
        let mut named: Vec<String> = overlay_hits.to_vec();
        named.sort_unstable();
        named.dedup();
        let ids = e.concept_ids(&named).map_err(TxError::from)?;
        let member = |code: &String| {
            ids.get(code)
                .map_or_else(|| Member::Code(code.clone()), |id| Member::Id(*id))
        };
        let has_driver = finite.is_some() && native.is_empty();
        let mut sources: HashMap<String, usize> = text_sources.clone();
        let text_keys = if let Some(q) = text {
            let mut hits = Members::default();
            for code in overlay_hits {
                hits.insert(&member(code));
            }
            if has_driver {
                let Some(native_hits) = e
                    .selection_ids(native, active_only, Some(q), lang, 0)
                    .map_err(TxError::from)?
                else {
                    return Ok(None);
                };
                let mut own = Members::default();
                for id in native_hits {
                    own.insert(&Member::Id(id));
                    hits.insert(&Member::Id(id));
                }
                sources.retain(|code, _| !own.contains(&member(code)));
            }
            Some(hits)
        } else {
            None
        };
        // The codes a supplement filter selects drive the walk only when the include has no
        // filter of the code system's own: FHIRsmith walks that filter's selection, in its
        // order, and tests each code against the supplement filters (tx/workers/expand.js
        // includeCodes: `baseFilters`, then #supplementFilterConcepts for none).
        let (candidates, prefiltered) = if let Some(keys) = finite.filter(|_| native.is_empty()) {
            (keys, 0)
        } else {
            // With no supplement filter, the listing's own concepts are never skipped: the
            // page reads only the first offset + count of them in order (the rest are
            // counted and keep the appended supplement matches unique).
            let ordered = if extra.is_empty() {
                offset.saturating_add(count)
            } else {
                usize::MAX
            };
            let Some(found) = e
                .selection_ids(native, active_only, text, lang, ordered)
                .map_err(TxError::from)?
            else {
                return Ok(None);
            };
            let n = found.len();
            let mut all: Vec<Member> = found.into_iter().map(Member::Id).collect();
            all.extend(overlay_hits.iter().map(member));
            (all, n)
        };
        let rest = &candidates[prefiltered..];
        let (id_filter, eligible_codes) = if rest.is_empty() {
            (None, HashSet::new())
        } else {
            // FHIRsmith lists a supplement filter's codes whether active or not
            // (tx/workers/expand.js #supplementFilterConcepts): only a whole SNOMED CT is
            // limited to active concepts.
            let whole = native.is_empty() && extra.is_empty();
            let Some(f) = e
                .id_filter(native, active_only, whole)
                .map_err(TxError::from)?
            else {
                return Ok(None);
            };
            let written: Vec<String> = rest
                .iter()
                .filter_map(|m| match m {
                    Member::Code(c) => Some(c.clone()),
                    Member::Id(_) => None,
                })
                .collect();
            let codes = if written.is_empty() {
                HashSet::new()
            } else {
                e.filter_codes_of(&written, native, active_only, whole)
                    .map_err(TxError::from)?
            };
            (Some(f), codes)
        };
        let source_by_id: HashMap<crate::edition::Id, usize> = sources
            .iter()
            .filter_map(|(code, idx)| ids.get(code).map(|id| (*id, *idx)))
            .collect();
        let mut used_text_layers = HashSet::new();
        let mut seen = Members::default();
        let mut total = 0usize;
        let mut page = vec![];
        for (i, m) in candidates.into_iter().enumerate() {
            if i % 1024 == 0 {
                self.check()?;
            }
            if !seen.insert(&m) || checks.iter().any(|(set, inv)| set.contains(&m) == *inv) {
                continue;
            }
            if i >= prefiltered {
                let eligible = match &m {
                    Member::Id(id) => id_filter.as_ref().is_some_and(|f| f.accepts(*id)),
                    Member::Code(c) => eligible_codes.contains(c),
                };
                if !eligible || (has_driver && text_keys.as_ref().is_some_and(|k| !k.contains(&m)))
                {
                    continue;
                }
                let source = match &m {
                    Member::Id(id) => source_by_id.get(id).copied(),
                    Member::Code(c) => sources.get(c).copied(),
                };
                if let Some(idx) = source
                    && used_text_layers.insert(idx)
                {
                    self.record_selection_layer(layers[idx]);
                }
            }
            if total >= offset && page.len() < count {
                page.push(m);
            }
            total += 1;
        }
        if total > 0 {
            self.record_filter_layers(layers, extra);
        }
        let page_ids: Vec<crate::edition::Id> = page
            .iter()
            .filter_map(|m| match m {
                Member::Id(id) => Some(*id),
                Member::Code(_) => None,
            })
            .collect();
        let mut read = e.codes_of(&page_ids).map_err(TxError::from)?.into_iter();
        let codes = page
            .into_iter()
            .filter_map(|m| match m {
                Member::Id(_) => read.next(),
                Member::Code(c) => Some(c),
            })
            .collect();
        Ok(Some((total, codes)))
    }
    /// Whether an exclude with these filters leaves the expansion closed, as `page` says of
    /// the same selection of an edition (FHIRsmith `excludeCodes`: an exclude whose filters
    /// are open, `filtersNotClosed`, makes the expansion open). An exclude of a whole system,
    /// or of a system with no edition, does not open it.
    pub(crate) fn exclusion_closed(
        &self,
        sys: &str,
        v: Option<&str>,
        filters: &[Value],
    ) -> Result<bool, TxError> {
        if filters.is_empty() {
            return Ok(true);
        }
        // (an exclude the walk cannot resolve is reported there, not here)
        let Ok(version) = self.version(sys, v) else {
            return Ok(true);
        };
        let v = nonempty(&version);
        let Some(source) = self.specialized(sys, v) else {
            return Ok(true);
        };
        let layers = self.layers(sys, &version);
        let Ok((native, extra)) = self.split_filters(sys, v, filters, &layers) else {
            return Ok(true);
        };
        let ed = self.edition(source)?;
        Ok(edition_selection_closed(
            Some(source),
            filters,
            (&native, &extra),
            Some(&**ed),
        ))
    }
    #[allow(clippy::too_many_arguments)] // Keep the provider paging options explicit at the composition boundary.
    pub fn page(
        &self,
        sys: &str,
        v: Option<&str>,
        filters: &[Value],
        active_only: bool,
        text: Option<&str>,
        offset: usize,
        count: usize,
    ) -> Result<Page, TxError> {
        let traced = crate::trace::span(crate::trace::Kind::Set, Some(sys), || {
            let mut what: Vec<String> = filters
                .iter()
                .map(|f| {
                    format!(
                        "{} {} {}",
                        field(f, "property"),
                        field(f, "op"),
                        field(f, "value")
                    )
                })
                .collect();
            if let Some(q) = text {
                what.push(format!("text '{q}'"));
            }
            if active_only {
                what.push("active".into());
            }
            format!(
                "select {}{}",
                if what.is_empty() {
                    "every code".to_owned()
                } else {
                    what.join(", ")
                },
                if count > 100_000 {
                    String::new()
                } else {
                    format!(" [{offset}, +{count}]")
                }
            )
        });
        let out = self.page_untraced(sys, v, filters, active_only, text, offset, count);
        if let Ok(p) = &out {
            traced.card(p.total);
            traced.note("codesReturned", p.codes.len());
        }
        out
    }
    /// A whole include of an installed SNOMED CT or LOINC edition walked as FHIRsmith walks
    /// it outside the provider's own selection (Edition::usual_whole_page); None where that
    /// does not apply.
    pub(crate) fn usual_whole_page(
        &self,
        sys: &str,
        v: Option<&str>,
        active_only: bool,
        offset: usize,
        count: usize,
    ) -> Result<Option<Page>, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        let Some(source) = self.specialized(sys, v) else {
            return Ok(None);
        };
        let e = self.edition(source)?;
        let Some((total, codes)) = e
            .usual_whole_page(active_only, offset, count)
            .map_err(TxError::from)?
        else {
            return Ok(None);
        };
        let closed = edition_selection_closed(Some(source), &[], (&[], &[]), Some(&e));
        Ok(Some(Page {
            total,
            codes,
            closed,
        }))
    }
    #[allow(clippy::too_many_arguments)]
    fn page_untraced(
        &self,
        sys: &str,
        v: Option<&str>,
        filters: &[Value],
        active_only: bool,
        text: Option<&str>,
        offset: usize,
        count: usize,
    ) -> Result<Page, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        if let Some(vp) = self.virtual_provider(sys, v) {
            return Err(vp.not_supported("iterator"));
        }
        let layers = self.layers(sys, &version);
        let (native, extra) = self.split_filters(sys, v, filters, &layers)?;
        // Filters that are all on supplement properties select the codes a supplement
        // lists; not-in and exists = false list none, so FHIRsmith refuses them
        // (tx/workers/expand.js #supplementFilterConcepts). Its sqlite-v2 engine (#405)
        // answers them for SNOMED CT, and so does this server.
        if native.is_empty()
            && (!self.snomed_grammar(sys) || self.selection_sources.is_some())
            && let Some(first) = extra.first()
            && extra
                .iter()
                .all(|f| f["op"] == "not-in" || (f["op"] == "exists" && f["value"] == "false"))
        {
            return Err(TxError::unsupported(format!(
                "The filter \"{} {} {}\" is not understood or supported",
                field(first, "property"),
                field(first, "op"),
                field(first, "value")
            ))
            .with_terminology("vs-invalid", "FILTER_NOT_UNDERSTOOD")
            .with_expression(crate::CLAUSE_FILTER.into()));
        }
        let text = text.filter(|q| !q.trim().is_empty());
        let ed = self
            .specialized(sys, v)
            .map(|s| self.edition(s))
            .transpose()?;
        let edition_closed = edition_selection_closed(
            self.specialized(sys, v),
            filters,
            (&native, &extra),
            ed.as_deref().map(|e| &**e),
        );
        let languages = text.map(|_| {
            crate::trace::span(crate::trace::Kind::Sql, Some(sys), || {
                "choose the languages of the text search".into()
            })
        });
        let (lang_owned, layer_lang_owned) = text
            .map(|_| self.text_search_languages(sys, v, &layers))
            .transpose()?
            .unzip();
        let lang = lang_owned.as_deref();
        let layer_lang = layer_lang_owned.as_deref();
        drop(languages);
        let mut overlay_hits = vec![];
        let mut text_sources = HashMap::new();
        if let Some(q) = text {
            for (index, layer) in layers.iter().enumerate() {
                let matches = layer.supplement_search(q, layer_lang);
                if self.selection_sources.is_some() {
                    for code in &matches {
                        text_sources.entry(code.clone()).or_insert(index);
                    }
                }
                overlay_hits.extend(matches);
            }
        }
        if let Some(e) = ed.as_ref()
            && extra.is_empty()
            && overlay_hits.is_empty()
        {
            let (total, codes) = e
                .page_in_language(&native, active_only, text, offset, count, lang)
                .map_err(TxError::from)?;
            return Ok(Page {
                total,
                codes,
                closed: edition_closed,
            });
        }
        if let Some(e) = ed.as_ref()
            && let Some(source) = self.specialized(sys, v)
            && let Some((total, codes)) = self.edition_overlay_page(
                (e, &source.path),
                (&native, &extra),
                &layers,
                active_only,
                text.map(|q| (q, lang)),
                (&overlay_hits, &text_sources),
                offset,
                count,
            )?
        {
            return Ok(Page {
                total,
                codes,
                closed: edition_closed,
            });
        }
        let (finite, checks) = supplement_filters(&extra, &layers, |l, k, op, w| {
            Ok(layer_positive(l, k, op, w)?
                .into_iter()
                .map(Member::Code)
                .collect())
        })?;
        let finite = finite.map(|keys| {
            keys.into_iter()
                .filter_map(|m| match m {
                    Member::Code(c) => Some(c),
                    Member::Id(_) => None,
                })
                .collect::<Vec<_>>()
        });
        let has_driver = finite.is_some() && (ed.is_none() || native.is_empty());
        // Match candidates against the language-specific index once, including both the
        // native and overlaid terms. Projection only needs facts for the returned page.
        let generic_base = self.base(sys, v)?;
        let generic_hits = if ed.is_none() {
            text.and_then(|q| generic_base.as_deref().map(|b| b.search_language(q, lang)))
        } else {
            None
        };
        let text_keys = if let Some(q) = text {
            let mut hits = overlay_hits.iter().cloned().collect::<HashSet<_>>();
            if let Some(base_hits) = &generic_hits {
                for code in base_hits {
                    text_sources.remove(code);
                }
                hits.extend(base_hits.iter().cloned());
            } else if let Some(e) = ed.as_ref()
                && has_driver
                && let Some(keys) = finite.as_deref()
            {
                for code in e.listed_text_hits(keys, q, lang).map_err(TxError::from)? {
                    text_sources.remove(&code);
                    hits.insert(code);
                }
            }
            Some(hits)
        } else {
            None
        };
        // A code system in a package store whose filters need no fact (each read from the
        // hierarchy or the stored values of the known properties, `inactive` from the active
        // flags): the selection below reads none.
        let fact_free =
            !procedural(sys) && sys != HGVS && sys != ICF && sys != crate::procedural::M49;
        let fact_free_base = generic_base.as_deref().filter(|b| {
            fact_free
                && ed.is_none()
                && field(&b.resource, "url") != crate::finite::CURRENCIES
                && b.decides_without_facts(&native)
        });
        let mut candidates;
        let mut prefiltered = 0;
        // A selective property predicate may drive enumeration, except when a
        // generic name search already supplies the ranked candidates. Its
        // property predicates are still applied by the checks below.
        if let Some(keys) = finite.filter(|_| {
            (generic_hits.is_none() || procedural(sys)) && (ed.is_none() || native.is_empty())
        }) {
            candidates = keys;
        } else if let Some(e) = ed.as_ref() {
            const EDITION_FALLBACK_WALK_LIMIT: usize = 600_000;
            // Fast bounded path when there are no supplement property filters (only text overlay hits)
            // or only negative supplement property filters: avoid materializing `0..usize::MAX`.
            if checks.is_empty() {
                let (native_total, mut codes) = e
                    .page_in_language(&native, active_only, text, offset, count, lang)
                    .map_err(TxError::from)?;
                let mut total = native_total;
                if !overlay_hits.is_empty() {
                    let mut overlay_seen = HashSet::with_capacity(overlay_hits.len());
                    let overlay_unique: Vec<String> = overlay_hits
                        .into_iter()
                        .filter(|c| overlay_seen.insert(c.clone()))
                        .collect();
                    let eligible_set = e
                        .filter_codes_of(
                            &overlay_unique,
                            &native,
                            active_only,
                            native.is_empty() && extra.is_empty(),
                        )
                        .map_err(TxError::from)?;
                    let eligible_overlay: Vec<String> = overlay_unique
                        .into_iter()
                        .filter(|c| eligible_set.contains(c))
                        .collect();
                    let native_text_hits = if let Some(q) = text {
                        e.listed_text_hits(&eligible_overlay, q, lang)
                            .map_err(TxError::from)?
                    } else {
                        HashSet::new()
                    };
                    let mut used_text_layers = HashSet::new();
                    for c in eligible_overlay {
                        if native_text_hits.contains(&c) {
                            continue;
                        }
                        if let Some(&idx) = text_sources.get(&c)
                            && used_text_layers.insert(idx)
                        {
                            self.record_selection_layer(layers[idx]);
                        }
                        if total >= offset && codes.len() < count {
                            codes.push(c);
                        }
                        total += 1;
                    }
                }
                return Ok(Page {
                    codes,
                    total,
                    closed: edition_closed,
                });
            }
            if checks.iter().all(|(_, inv)| *inv) {
                let mut rejected_set = HashSet::new();
                for (set, _) in &checks {
                    rejected_set.extend(set.codes.iter().cloned());
                }
                let window = offset
                    .saturating_add(count)
                    .saturating_add(rejected_set.len());
                if window <= EDITION_FALLBACK_WALK_LIMIT {
                    let (native_total, native_slice) = e
                        .page_in_language(&native, active_only, text, 0, window, lang)
                        .map_err(TxError::from)?;
                    let mut codes = Vec::new();
                    let mut kept_in_slice = 0usize;
                    let mut seen_native = HashSet::with_capacity(native_slice.len());
                    for c in native_slice {
                        if !seen_native.insert(c.clone()) || rejected_set.contains(&c) {
                            continue;
                        }
                        if kept_in_slice >= offset && codes.len() < count {
                            codes.push(c);
                        }
                        kept_in_slice += 1;
                    }
                    let mut total = if native_total <= window {
                        kept_in_slice
                    } else {
                        let rejected_vec: Vec<String> = rejected_set.iter().cloned().collect();
                        let rej_eligible = e
                            .filter_codes_of(&rejected_vec, &native, active_only, false)
                            .map_err(TxError::from)?;
                        let rej_in_native = if let Some(q) = text {
                            let eligible_vec: Vec<String> = rej_eligible.into_iter().collect();
                            e.listed_text_hits(&eligible_vec, q, lang)
                                .map_err(TxError::from)?
                                .len()
                        } else {
                            rej_eligible.len()
                        };
                        native_total.saturating_sub(rej_in_native)
                    };
                    if !overlay_hits.is_empty() {
                        let mut overlay_seen = HashSet::with_capacity(overlay_hits.len());
                        let overlay_unique: Vec<String> = overlay_hits
                            .into_iter()
                            .filter(|c| !rejected_set.contains(c) && overlay_seen.insert(c.clone()))
                            .collect();
                        let eligible_set = e
                            .filter_codes_of(&overlay_unique, &native, active_only, false)
                            .map_err(TxError::from)?;
                        let eligible_overlay: Vec<String> = overlay_unique
                            .into_iter()
                            .filter(|c| eligible_set.contains(c))
                            .collect();
                        let native_text_hits = if let Some(q) = text {
                            e.listed_text_hits(&eligible_overlay, q, lang)
                                .map_err(TxError::from)?
                        } else {
                            HashSet::new()
                        };
                        let mut used_text_layers = HashSet::new();
                        for c in eligible_overlay {
                            if native_text_hits.contains(&c) {
                                continue;
                            }
                            if let Some(&idx) = text_sources.get(&c)
                                && used_text_layers.insert(idx)
                            {
                                self.record_selection_layer(layers[idx]);
                            }
                            if total >= offset && codes.len() < count {
                                codes.push(c);
                            }
                            total += 1;
                        }
                    }
                    if total > 0 {
                        self.record_filter_layers(&layers, &extra);
                    }
                    return Ok(Page {
                        codes,
                        total,
                        closed: edition_closed,
                    });
                }
            }
            let (native_total, native_codes) = e
                .page_in_language(
                    &native,
                    active_only,
                    text,
                    0,
                    EDITION_FALLBACK_WALK_LIMIT,
                    lang,
                )
                .map_err(TxError::from)?;
            if native_total > EDITION_FALLBACK_WALK_LIMIT {
                return Err(TxError::new(
                    422,
                    "too-costly",
                    format!(
                        "Expansion selection exceeds walk limit of {EDITION_FALLBACK_WALK_LIMIT} codes"
                    ),
                )
                .with_terminology("too-costly", "VALUESET_TOO_COSTLY"));
            }
            candidates = native_codes;
            prefiltered = candidates.len();
            candidates.extend(overlay_hits);
        } else if sys == UCUM
            && native
                .iter()
                .any(|filter| filter["property"] == "canonical" && filter["op"] == "=")
            && let Some(inventory) = &self.catalog.ucum_enumeration
        {
            // (only the codes whose canonical units each `canonical =` filter names: the
            // checks below still test every filter on them)
            let canonical = self.catalog.ucum_canonical.get_or_init(|| {
                inventory
                    .iter()
                    .map(|code| {
                        self.catalog
                            .registries
                            .lookup(sys, code)
                            .map(|fact| crate::procedural::ucum_canonical_units(&fact).to_owned())
                    })
                    .collect()
            });
            let wanted: Vec<&str> = native
                .iter()
                .filter(|f| f["property"] == "canonical" && f["op"] == "=")
                .map(|f| field(f, "value"))
                .collect();
            candidates = inventory
                .iter()
                .zip(canonical)
                .filter(|(_, units)| {
                    units
                        .as_deref()
                        .is_some_and(|units| wanted.iter().all(|w| *w == units))
                })
                .map(|(code, _)| code.clone())
                .collect();
        } else if procedural(sys) {
            let canonical = if sys == LANG {
                "http://terminology.hl7.org/ValueSet/Languages"
            } else {
                UCUM_COMMON
            };
            // The enumeration may be given as stored expansion rows. (Only UCUM and a whole
            // language listing read it: the stored resource is not parsed for another.)
            let registries = &self.catalog.registries;
            let reads_common = sys == UCUM || (sys == LANG && native.is_empty());
            candidates = match reads_common
                .then(|| self.resource("ValueSet", canonical, None))
                .transpose()?
                .flatten()
            {
                Some(common) => common
                    .with_whole_resource(|whole| registries.candidates(sys, &native, Some(whole))),
                None => registries.candidates(sys, &native, None),
            }?;
        } else {
            let b = self
                .base(sys, v)?
                .ok_or_else(|| TxError::unsupported(sys))?;
            if field(&b.resource, "content") == "not-present" {
                return Err(TxError::new(
                    422,
                    "business-rule",
                    format!(
                        "The code system definition for {sys} has no content, so this expansion cannot be performed"
                    ),
                )
                .with_terminology("invalid", ""));
            }
            // FHIRsmith lists a whole code system by walking its hierarchy; the stored order
            // is the same unless properties carry the hierarchy.
            let order: &[String] = if self.catalog.parity().expansion_order {
                b.fhirsmith_walk()
            } else {
                b.order()
            };
            if native.is_empty() && extra.is_empty() && !active_only && text.is_none() {
                return Ok(Page {
                    codes: order.iter().skip(offset).take(count).cloned().collect(),
                    total: order.len(),
                    closed: sys != ICF && lists_every_code(&b, filters),
                });
            }
            // The active concepts of a whole code system resource: the walk below, without a
            // copy of each code and of its fact (`inactive` reads the resource's own fact).
            if native.is_empty() && extra.is_empty() && active_only && text.is_none() && sys != HGVS
            {
                let mut total = 0usize;
                let mut codes = vec![];
                for (i, c) in order.iter().enumerate() {
                    if i % 1024 == 0 {
                        self.check()?;
                    }
                    let active = match b.active_as_written(c) {
                        Some(active) => active,
                        None => self
                            .raw_lookup(sys, v, c)?
                            .is_some_and(|f| !f.is_inactive()),
                    };
                    if !active {
                        continue;
                    }
                    if total >= offset && codes.len() < count {
                        codes.push(c.clone());
                    }
                    total += 1;
                }
                // (as the walk below decides it)
                return Ok(Page {
                    codes,
                    total,
                    closed: sys != ICF
                        && !self.snomed_grammar(sys)
                        && lists_every_code(&b, filters),
                });
            }
            candidates = if let Some(mut hits) = generic_hits {
                // Supplement-only matches tie on score, so their order follows the base.
                overlay_hits.sort_by_key(|code| b.traversal_position(code).unwrap_or(usize::MAX));
                hits.extend(overlay_hits);
                hits
            } else if let Some((anchor, inclusive)) = native
                .iter()
                .find_map(|f| {
                    // (descendent-leaf reads the descendants as is-a does, then keeps the
                    // leaves: cs-cs.js getDescendants)
                    hierarchy_operand(std::slice::from_ref(f)).or_else(|| {
                        (matches!(field(f, "property"), "code" | "concept")
                            && field(f, "op") == "descendent-leaf")
                            .then(|| f["value"].as_str().map(|v| (v, false)))
                            .flatten()
                    })
                })
                .filter(|_| sys != ICF && field(&b.resource, "url") != crate::finite::CURRENCIES)
            {
                // Only the concepts a hierarchy filter accepts are looked up; each is still
                // checked against every filter below.
                b.hierarchy_selection(
                    order,
                    anchor,
                    inclusive,
                    self.catalog.parity().expansion_order,
                )
            } else if let Some(first) = native.first().filter(|f| {
                sys != ICF
                    && field(&b.resource, "url") != crate::finite::CURRENCIES
                    && matches!(field(f, "property"), "code" | "concept")
                    && matches!(field(f, "op"), "=" | "in")
            }) {
                // tx/cs/cs-cs.js _handleConceptFilter (`=` / `in`): resolves operand codes in
                // written order rather than scanning the whole code system.
                let val = field(first, "value");
                let parts: Vec<&str> = if field(first, "op") == "in" {
                    val.split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .collect()
                } else {
                    vec![val]
                };
                let mut seen_c = HashSet::new();
                let mut picked = Vec::with_capacity(parts.len());
                for part in parts {
                    if let Some(code) = b.code_as_written(part)
                        && seen_c.insert(code.to_owned())
                    {
                        picked.push(code.to_owned());
                    }
                }
                picked
            } else if !native.is_empty() {
                // a filter of another kind reads the concepts in the order they are written
                // (tx/cs/cs-cs.js: codeSystem.getAllCodes()), not down the hierarchy; a
                // code system in a package store reads only the concepts that have a value
                // a property filter names (each is still tested against every filter below)
                match (sys != ICF && sys != crate::procedural::M49)
                    .then(|| b.with_filter_values(&native))
                    .flatten()
                {
                    Some(ords) => ords.into_iter().map(|o| b.order()[o].clone()).collect(),
                    None => b.order().to_vec(),
                }
            } else {
                order.to_vec()
            };
            if fact_free
                && field(&b.resource, "url") != crate::finite::CURRENCIES
                && !native.is_empty()
            {
                // Validate native filters even if the candidate list is empty (e.g. a text
                // filter matched nothing, so the candidate loop below never runs).
                for f in &native {
                    b.check_filter(f, false)?;
                }
            }
            // (the loop below reads no fact when the filters need none)
            if !(fact_free && b.decides_without_facts(&native)) {
                b.prefetch_codes(&candidates[prefiltered.min(candidates.len())..]);
            }
        }
        let eligible = if let Some(e) = ed.as_ref()
            && candidates.len() > prefiltered
        {
            Some(
                e.filter_codes_of(
                    &candidates[prefiltered..],
                    &native,
                    active_only,
                    native.is_empty() && extra.is_empty(),
                )
                .map_err(TxError::from)?,
            )
        } else {
            None
        };
        let mut used_text_layers = HashSet::new();
        let mut seen = HashSet::new();
        let mut total = 0usize;
        let mut codes = vec![];
        // A UCUM code's fact says it is active, and with no text and no filter of its own
        // nothing else of it is read below: whether it is a code (`canonical_code`, which
        // `lookup` checks the same way) is all that is asked.
        let ucum_codes_only = sys == crate::procedural::UCUM
            && text.is_none()
            && native.is_empty()
            && self.specialized(sys, v).is_none();
        for (i, c) in candidates.into_iter().enumerate() {
            self.check()?;
            if !seen.insert(c.clone()) {
                continue;
            }
            if checks
                .iter()
                .any(|(set, inv)| set.contains_code(&c) == *inv)
            {
                continue;
            }
            if i >= prefiltered {
                if ed.is_some() {
                    if !eligible.as_ref().is_some_and(|set| set.contains(&c)) {
                        continue;
                    }
                    if has_driver && text_keys.as_ref().is_some_and(|keys| !keys.contains(&c)) {
                        continue;
                    }
                } else {
                    if native.is_empty() && !active_only && generic_base.is_some() {
                        if generic_base.as_deref().and_then(|b| b.fact(&c)).is_none()
                            || text_keys.as_ref().is_some_and(|keys| !keys.contains(&c))
                        {
                            continue;
                        }
                    } else if let Some(b) = fact_free_base
                        && let Some(active) = b.active_as_written(&c)
                    {
                        if active_only && !active
                            || text_keys.as_ref().is_some_and(|keys| !keys.contains(&c))
                        {
                            continue;
                        }
                        let mut pass = true;
                        for f in &native {
                            if !b.matches_without_fact(&c, f, self.is_validation())? {
                                pass = false;
                                break;
                            }
                        }
                        if !pass {
                            continue;
                        }
                    } else {
                        // `raw_lookup` gives the resource's own fact with fields of the request
                        // that neither `inactive` nor a filter reads: it is not copied for
                        // each code
                        let own_fact = (!procedural(sys) && sys != HGVS)
                            .then(|| generic_base.as_deref().and_then(|b| b.fact(&c)))
                            .flatten();
                        let looked_up;
                        let fact: &Value = match &own_fact {
                            Some(fact) => fact,
                            // (a BCP-47 tag's parts decide its filters; its names are not read
                            // unless the text filter reads them)
                            None if sys == LANG && text.is_none() => {
                                let Some(fact) = self.catalog.registries.language_parts(&c) else {
                                    continue;
                                };
                                looked_up = fact;
                                &looked_up
                            }
                            None if ucum_codes_only => {
                                if self.catalog.registries.canonical_code(sys, &c).is_none() {
                                    continue;
                                }
                                &Value::Null
                            }
                            None => {
                                let Some(fact) = self.raw_lookup(sys, v, &c)? else {
                                    continue;
                                };
                                looked_up = fact.to_value();
                                &looked_up
                            }
                        };
                        if active_only && inactive(fact)
                            || text_keys.as_ref().is_some_and(|keys| {
                                !keys.contains(&c)
                                    && !(procedural(sys)
                                        && text.is_some_and(|q| {
                                            crate::indexed::text_matches_language(
                                                fact, q, lang, "en",
                                            )
                                        }))
                            })
                        {
                            continue;
                        }
                        if !self.native_filters_match(sys, v, fact, &native)? {
                            continue;
                        }
                    }
                }
            }
            if i >= prefiltered
                && let Some(&idx) = text_sources.get(&c)
                && used_text_layers.insert(idx)
            {
                self.record_selection_layer(layers[idx]);
            }
            if total >= offset && codes.len() < count {
                codes.push(c);
            }
            total += 1;
        }
        if total > 0 {
            self.record_filter_layers(&layers, &extra);
        }
        Ok(Page {
            codes,
            total,
            closed: if ed.is_some() {
                edition_closed
            } else {
                has_driver
                    || (!procedural(sys)
                        && sys != ICF
                        && (!self.snomed_grammar(sys) || !native.is_empty())
                        && self
                            .base(sys, v)?
                            .is_none_or(|b| lists_every_code(&b, filters)))
            },
        })
    }

    /// Identity and bounds of a native edition eligible for end-to-end `Id` set algebra:
    /// not validation, no aliases, and no active supplement layers.
    pub(crate) fn native_edition_identity(
        &self,
        sys: &str,
        v: Option<&str>,
    ) -> Result<Option<crate::edition::typed::EditionIdentity>, TxError> {
        if self.is_validation() {
            return Ok(None);
        }
        let Ok(version) = self.version(sys, v) else {
            return Ok(None);
        };
        let Some(source) = self.specialized(sys, nonempty(&version)) else {
            return Ok(None);
        };
        if source.config.has_aliases() {
            return Ok(None);
        }
        let source_version = field(&source.meta, "version");
        if !self.layers(sys, &version).is_empty()
            || (source_version != version && !self.layers(sys, source_version).is_empty())
        {
            return Ok(None);
        }
        let ed = self.edition(source)?;
        Ok(Some(crate::edition::typed::EditionIdentity {
            path: source.path.clone(),
            edition_total: ed.edition_total(),
            edition_active: ed.edition_active(),
            unlisted: !ed.config.unlisted.is_empty(),
        }))
    }

    /// Whether a native edition selection is closed (`edition_selection_closed`) without
    /// enumerating codes. Returns `Ok(None)` when supplements or non-edition providers apply.
    pub(crate) fn edition_selection_closed_fast(
        &self,
        sys: &str,
        v: Option<&str>,
        filters: &[Value],
    ) -> Result<Option<bool>, TxError> {
        let Ok(version) = self.version(sys, v) else {
            return Ok(None);
        };
        let v = nonempty(&version);
        let Some(source) = self.specialized(sys, v) else {
            return Ok(None);
        };
        let layers = self.layers(sys, &version);
        let (native, extra) = self.split_filters(sys, v, filters, &layers)?;
        if !extra.is_empty() {
            return Ok(None);
        }
        let ed = self.edition(source)?;
        Ok(Some(edition_selection_closed(
            Some(source),
            filters,
            (&native, &extra),
            Some(&**ed),
        )))
    }

    /// `page` returning edition-local IDs when the selection runs purely on a native edition
    /// (no supplement filters or text overlay hits, no alias listings).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn page_ids(
        &self,
        sys: &str,
        v: Option<&str>,
        filters: &[Value],
        active_only: bool,
        text: Option<&str>,
        offset: usize,
        count: usize,
    ) -> Result<Option<crate::edition::typed::EditionPage>, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        let Some(source) = self.specialized(sys, v) else {
            return Ok(None);
        };
        let layers = self.layers(sys, &version);
        let (native, extra) = self.split_filters(sys, v, filters, &layers)?;
        if !extra.is_empty() {
            return Ok(None);
        }
        let text = text.filter(|q| !q.trim().is_empty());
        let (lang_owned, layer_lang_owned) = text
            .map(|_| self.text_search_languages(sys, v, &layers))
            .transpose()?
            .unzip();
        let lang = lang_owned.as_deref();
        let layer_lang = layer_lang_owned.as_deref();
        if let Some(q) = text
            && layers
                .iter()
                .any(|layer| !layer.supplement_search(q, layer_lang).is_empty())
        {
            return Ok(None);
        }
        let ed = self.edition(source)?;
        let closed = edition_selection_closed(Some(source), filters, (&native, &[]), Some(&ed));
        let Some((total, ids)) = ed
            .page_ids_in_language(&native, active_only, text, offset, count, lang)
            .map_err(TxError::from)?
        else {
            return Ok(None);
        };
        Ok(Some(crate::edition::typed::EditionPage {
            total,
            ids,
            closed,
        }))
    }

    /// `usual_whole_page` returning edition-local IDs instead of converting to code strings.
    pub(crate) fn usual_whole_page_ids(
        &self,
        sys: &str,
        v: Option<&str>,
        active_only: bool,
        offset: usize,
        count: usize,
    ) -> Result<Option<crate::edition::typed::EditionPage>, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        let Some(source) = self.specialized(sys, v) else {
            return Ok(None);
        };
        let e = self.edition(source)?;
        let Some((total, ids)) = e
            .usual_whole_ids(active_only, offset, count)
            .map_err(TxError::from)?
        else {
            return Ok(None);
        };
        let closed = edition_selection_closed(Some(source), &[], (&[], &[]), Some(&e));
        Ok(Some(crate::edition::typed::EditionPage {
            total,
            ids,
            closed,
        }))
    }

    /// Whole-system `count=0` total for editions with `compatibility.wholeSystemIncludeActiveOnly`
    /// (counts every concept when `!active_only`, matching `provider.js` `countAllCodes`).
    pub(crate) fn whole_system_count_all(
        &self,
        sys: &str,
        v: Option<&str>,
        active_only: bool,
    ) -> Result<Option<usize>, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        let Some(source) = self.specialized(sys, v) else {
            return Ok(None);
        };
        let e = self.edition(source)?;
        e.whole_system_count_all(active_only).map_err(TxError::from)
    }

    /// `page_union` returning edition-local IDs instead of converting to code strings.
    pub(crate) fn page_union_ids(
        &self,
        sys: &str,
        v: Option<&str>,
        clauses: &[&[Value]],
        active_only: bool,
        offset: usize,
        count: usize,
    ) -> Result<Option<crate::edition::typed::EditionPage>, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        let Some(source) = self.specialized(sys, v) else {
            return Ok(None);
        };
        let layers = self.layers(sys, &version);
        let mut native = Vec::with_capacity(clauses.len());
        let mut closed = true;
        for filters in clauses {
            let (own, extra) = self.split_filters(sys, v, filters, &layers)?;
            if !extra.is_empty() {
                return Ok(None);
            }
            closed &= edition_selection_closed(Some(source), filters, (&own, &[]), None);
            native.push(own);
        }
        let native: Vec<&[Value]> = native.iter().map(Vec::as_slice).collect();
        let Some((total, ids)) = self
            .edition(source)?
            .union_page_ids(&native, active_only, offset, count)
            .map_err(TxError::from)?
        else {
            return Ok(None);
        };
        Ok(Some(crate::edition::typed::EditionPage {
            total,
            ids,
            closed,
        }))
    }

    /// Unordered membership predicate for a native edition filter list (no supplement filters).
    pub(crate) fn edition_filter_predicate(
        &self,
        sys: &str,
        v: Option<&str>,
        filters: &[Value],
        active_only: bool,
    ) -> Result<Option<crate::edition::typed::IdPredicate>, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        let Some(source) = self.specialized(sys, v) else {
            return Ok(None);
        };
        let layers = self.layers(sys, &version);
        let (native, extra) = self.split_filters(sys, v, filters, &layers)?;
        if !extra.is_empty() {
            return Ok(None);
        }
        self.edition(source)?
            .filter_predicate(&native, active_only)
            .map_err(TxError::from)
    }

    /// Unordered `IdBits` for a listed-code clause on a case-sensitive, alias-free edition.
    pub(crate) fn edition_listed_id_bits(
        &self,
        sys: &str,
        v: Option<&str>,
        codes: &[String],
        active_only: bool,
    ) -> Result<Option<crate::edition::typed::IdBits>, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        if !self.case_sensitive(sys, v) {
            return Ok(None);
        }
        let Some(source) = self.specialized(sys, v) else {
            return Ok(None);
        };
        self.edition(source)?
            .listed_id_bits(codes, active_only)
            .map_err(TxError::from)
    }

    /// Convert a page of edition-local IDs into canonical code strings in page order.
    pub(crate) fn edition_codes_of(
        &self,
        sys: &str,
        v: Option<&str>,
        ids: &[crate::edition::Id],
    ) -> Result<Vec<String>, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let source = self
            .specialized(sys, nonempty(&version))
            .ok_or_else(|| TxError::unsupported(sys))?;
        self.edition(source)?.codes_of(ids).map_err(TxError::from)
    }

    /// Plain native codes and displays in page order directly from edition-local IDs:
    /// single sorted B-tree scan on `concept`, no `KEPT_ROWS` ceiling.
    pub(crate) fn mapped_expansion_codes_and_displays(
        &self,
        sys: &str,
        v: Option<&str>,
        ids: &[crate::edition::Id],
    ) -> Result<Option<crate::edition::typed::MappedCodeDisplays>, TxError> {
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
            .mapped_expansion_codes_and_displays(ids)
            .map_err(TxError::from)
    }

    /// `expansion_facts_masked` using already-known edition-local concept IDs, eliminating
    /// secondary code-index probes on >16k non-flat single-edition pages.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn expansion_facts_masked_by_ids(
        &self,
        sys: &str,
        v: Option<&str>,
        codes: &[String],
        ids: &[crate::edition::Id],
        show_des: bool,
        selectors: &[&str],
        props: &[String],
        has_uri_selector: bool,
        nested: bool,
    ) -> Result<HashMap<String, Fact>, TxError> {
        if codes.len() != ids.len() {
            return self.expansion_facts_masked(
                sys,
                v,
                codes,
                show_des,
                selectors,
                props,
                has_uri_selector,
                nested,
            );
        }
        let flat = !nested && !show_des && props.is_empty();
        if flat && self.langs.is_empty() {
            self.check()?;
            if let Ok(version) = self.version(sys, v)
                && let Some(s) = self.specialized(sys, nonempty(&version))
                && s.config.flat_rows_from_concepts
                && let Some(rows) = self
                    .edition(s)?
                    .bulk_flat_expansion_by_ids(codes, ids)
                    .map_err(TxError::from)?
            {
                let l = self.layers(sys, field(&s.meta, "version"));
                let rows = if l.is_empty() {
                    rows
                } else {
                    let layer_rows = self.layer_rows(&l, codes)?;
                    rows.into_iter()
                        .map(|(k, f)| (k, self.apply_facts(sys, f, &l, &layer_rows)))
                        .collect()
                };
                return self.with_unreported_status(sys, v, rows);
            }
        }
        // (rows that show a display only: `expansion_facts_masked` reads them from the items
        // in the display languages where the edition allows it)
        if flat && self.display_rows_from_language_items(sys, v) {
            return self.expansion_facts_masked(
                sys,
                v,
                codes,
                show_des,
                selectors,
                props,
                has_uri_selector,
                nested,
            );
        }
        self.check()?;
        let version = self.version(sys, v)?;
        if let Some(s) = self.specialized(sys, nonempty(&version))
            && !s.config.has_aliases()
        {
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
                .facts_masked_by_ids(codes, ids, &mask)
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
            return self.with_unreported_status(sys, v, facts);
        }
        self.expansion_facts_masked(
            sys,
            v,
            codes,
            show_des,
            selectors,
            props,
            has_uri_selector,
            nested,
        )
    }

    /// Whether a generic `CodeSystem` resource declares `prop` with FHIR type `"uri"`.
    pub(crate) fn is_uri_property(&self, sys: &str, v: Option<&str>, prop: &str) -> bool {
        let Ok(version) = self.version(sys, v) else {
            return false;
        };
        let v = nonempty(&version);
        self.specialized(sys, v).is_none()
            && self
                .base(sys, v)
                .ok()
                .flatten()
                .is_some_and(|b| b.property_type(prop) == Some("uri"))
    }

    /// Return `FILTER_NOT_UNDERSTOOD` if `(sys, v)` (and its supplements) cannot evaluate
    /// property `prop` for an extended VCL filter (`of` or set-valued `in`/`not-in`).
    pub(crate) fn ext_filter_not_understood(
        &self,
        sys: &str,
        v: Option<&str>,
        prop: &str,
        op: &str,
        raw_value: &str,
        is_of: bool,
    ) -> Option<TxError> {
        let not_understood = || {
            TxError::unsupported(format!(
                "The filter \"{prop} {op} {raw_value}\" is not understood or supported"
            ))
            .with_terminology("vs-invalid", "FILTER_NOT_UNDERSTOOD")
        };
        if sys == HGVS {
            return Some(TxError::unsupported("Filters are not supported for HGVS"));
        }
        let version = self.version(sys, v).ok()?;
        let v = nonempty(&version);
        let layers = self.layers(sys, &version);
        if layers.iter().any(|l| l.declared().contains(prop)) {
            return None;
        }
        if let Some(source) = self.specialized(sys, v) {
            if !is_of && matches!(prop, "concept" | "code") {
                return None;
            }
            let ok = self.edition(source).ok().is_some_and(|e| {
                if is_of {
                    e.understands_of(prop)
                } else {
                    e.understands_set_in(prop)
                }
            });
            return (!ok).then(not_understood);
        }
        if procedural(sys) {
            return Some(not_understood());
        }
        let base = self.base(sys, v).ok().flatten()?;
        if !is_of && matches!(prop, "concept" | "code") {
            return None;
        }
        (!base.understands_ext_prop(prop)).then(not_understood)
    }

    /// Evaluate `of` (`v.prop`) directly on a native `tx-terminology/1` edition when the edition
    /// owns `prop`. Returns `Ok(None)` if not a native edition or if a supplement owns `prop`.
    pub(crate) fn eval_of_edition(
        &self,
        sys: &str,
        v: Option<&str>,
        prop: &str,
        raw_op: &str,
        raw_value: &str,
        source: crate::edition::EditionOfSource<'_>,
    ) -> Result<Option<(std::path::PathBuf, crate::edition::Set)>, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        let Some(ed_source) = self.specialized(sys, v) else {
            return Ok(None);
        };
        let ed = self.edition(ed_source)?;
        if !ed.understands_of(prop) {
            return Ok(None);
        }
        let ids = ed
            .of_targets(prop, source, raw_op, raw_value)
            .map_err(TxError::from)?;
        Ok(Some((ed_source.path.clone(), ids)))
    }

    /// Evaluate `of` (`v.prop`) from either `None` (`*`, all concepts in `(sys, v)`) or a
    /// list of source concept codes. Handles native editions, `Indexed` CodeSystems, and
    /// supplement layers.
    pub(crate) fn eval_of_codes(
        &self,
        sys: &str,
        v: Option<&str>,
        prop: &str,
        raw_op: &str,
        raw_value: &str,
        source: Option<&[String]>,
    ) -> Result<ExtEvalResult, TxError> {
        self.check()?;
        let not_understood = || {
            TxError::unsupported(format!(
                "The filter \"{prop} {raw_op} {raw_value}\" is not understood or supported"
            ))
            .with_terminology("vs-invalid", "FILTER_NOT_UNDERSTOOD")
        };
        if sys == HGVS {
            return Err(TxError::unsupported("Filters are not supported for HGVS"));
        }
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        let layers = self.layers(sys, &version);
        if let Some(ed_source) = self.specialized(sys, v) {
            let ed = self.edition(ed_source)?;
            if ed.understands_of(prop) {
                let ids = match source {
                    None => ed
                        .of_targets(
                            prop,
                            crate::edition::EditionOfSource::All,
                            raw_op,
                            raw_value,
                        )
                        .map_err(TxError::from)?,
                    Some(codes) => {
                        let mut src_ids = crate::edition::Set::new();
                        if ed_source.config.has_aliases() {
                            for (i, c) in codes.iter().enumerate() {
                                if i.is_multiple_of(256) {
                                    self.check()?;
                                }
                                if let Some(id) = ed.resolve_id(c).map_err(TxError::from)? {
                                    src_ids.insert(id);
                                }
                            }
                        } else {
                            let found = ed.concept_ids(codes).map_err(TxError::from)?;
                            src_ids.extend(found.into_values());
                        }
                        ed.of_targets(
                            prop,
                            crate::edition::EditionOfSource::Ids(&src_ids),
                            raw_op,
                            raw_value,
                        )
                        .map_err(TxError::from)?
                    }
                };
                return Ok(ExtEvalResult::Edition {
                    path: ed_source.path.clone(),
                    ids,
                });
            }
            if layers.iter().any(|l| l.declared().contains(prop)) {
                return self.eval_of_supplement(sys, v, prop, &layers, source, Some(ed_source));
            }
            return Err(not_understood());
        }
        if let Some(base) = self.base(sys, v)?
            && !procedural(sys)
        {
            if base.understands_ext_prop(prop) {
                if field(&base.resource, "content") == "not-present" {
                    return Err(TxError::new(
                        422,
                        "business-rule",
                        format!(
                            "The code system definition for {sys} has no content, so this expansion cannot be performed"
                        ),
                    )
                    .with_terminology("invalid", ""));
                }
                let mut out = HashSet::new();
                let mut add_target = |raw: &str| {
                    if let Some(canon) = base.code_as_written(raw) {
                        out.insert(canon.to_owned());
                    }
                };
                let mut collect_one = |code: &str| {
                    if prop == "parent" {
                        for p in base.parents_of(code).into_iter().flatten() {
                            add_target(p);
                        }
                        if let Some(fact) = base.fact(code) {
                            for val in values(&fact, "parent") {
                                if let Some(c) = ext_coding_code(val, sys) {
                                    add_target(&c);
                                }
                            }
                        }
                    } else if prop == "child" {
                        for ch in base.children_of(code).into_iter().flatten() {
                            add_target(ch);
                        }
                        if let Some(fact) = base.fact(code) {
                            for val in values(&fact, "child") {
                                if let Some(c) = ext_coding_code(val, sys) {
                                    add_target(&c);
                                }
                            }
                        }
                    } else if let Some(fact) = base.fact(code) {
                        for val in values(&fact, prop) {
                            if let Some(c) = ext_coding_code(val, sys) {
                                add_target(&c);
                            }
                        }
                    }
                };
                match source {
                    None => {
                        for (i, code) in base.order().iter().enumerate() {
                            if i.is_multiple_of(1024) {
                                self.check()?;
                            }
                            collect_one(code);
                        }
                    }
                    Some(codes) => {
                        for (i, raw) in codes.iter().enumerate() {
                            if i.is_multiple_of(1024) {
                                self.check()?;
                            }
                            if let Some(code) = base.code_as_written(raw) {
                                collect_one(code);
                            }
                        }
                    }
                }
                return Ok(ExtEvalResult::Codes {
                    set: out,
                    negated: false,
                });
            }
            if layers.iter().any(|l| l.declared().contains(prop)) {
                return self.eval_of_supplement(sys, v, prop, &layers, source, None);
            }
            return Err(not_understood());
        }
        if layers.iter().any(|l| l.declared().contains(prop)) {
            return self.eval_of_supplement(sys, v, prop, &layers, source, None);
        }
        Err(not_understood())
    }

    fn eval_of_supplement(
        &self,
        sys: &str,
        v: Option<&str>,
        prop: &str,
        layers: &[&Indexed],
        source: Option<&[String]>,
        ed_source: Option<&Source>,
    ) -> Result<ExtEvalResult, TxError> {
        let mut active_layers = Vec::new();
        for &l in layers {
            if l.declared().contains(prop) {
                active_layers.push(l);
            }
        }
        let mut candidates = HashSet::new();
        let src_codes: Vec<String> = match source {
            Some(codes) => {
                let mut valid = Vec::new();
                for chunk in codes.chunks(512) {
                    self.check()?;
                    let found = self.probe_codes(sys, v, chunk)?;
                    valid.extend(found.into_values());
                }
                valid
            }
            None => {
                let mut all = HashSet::new();
                for l in &active_layers {
                    for code in l.order() {
                        all.insert(code.clone());
                    }
                }
                let list: Vec<String> = all.into_iter().collect();
                let mut valid = Vec::new();
                for chunk in list.chunks(512) {
                    self.check()?;
                    let found = self.probe_codes(sys, v, chunk)?;
                    valid.extend(found.into_values());
                }
                valid
            }
        };
        let mut used_layers = HashSet::new();
        for chunk in src_codes.chunks(512) {
            self.check()?;
            let rows = self.layer_rows(&active_layers, chunk)?;
            for (i, l) in active_layers.iter().enumerate() {
                for code in chunk {
                    let fact = rows
                        .get(&i)
                        .and_then(|r| r.get(code))
                        .map(crate::indexed::FactRef::Borrowed)
                        .or_else(|| l.fact(code).map(crate::indexed::FactRef::Shared));
                    if let Some(fact) = fact {
                        for val in values(&fact, prop) {
                            if let Some(c) = ext_coding_code(val, sys) {
                                candidates.insert(c);
                                if used_layers.insert(i) {
                                    self.record_selection_layer(l);
                                }
                            }
                        }
                    }
                }
            }
        }
        let cand_vec: Vec<String> = candidates.into_iter().collect();
        let mut valid_targets = HashSet::new();
        for chunk in cand_vec.chunks(512) {
            self.check()?;
            let found = self.probe_codes(sys, v, chunk)?;
            valid_targets.extend(found.into_values());
        }
        if let Some(src) = ed_source {
            let ed = self.edition(src)?;
            let target_vec: Vec<String> = valid_targets.into_iter().collect();
            let ids: crate::edition::Set = ed
                .concept_ids(&target_vec)
                .map_err(TxError::from)?
                .into_values()
                .collect();
            return Ok(ExtEvalResult::Edition {
                path: src.path.clone(),
                ids,
            });
        }
        Ok(ExtEvalResult::Codes {
            set: valid_targets,
            negated: false,
        })
    }

    /// Evaluate set-valued property `in`/`not-in` directly on a native edition using `target_ids`.
    /// Returns `Ok(None)` if not a native edition or if the edition does not own `prop`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn eval_prop_in_edition(
        &self,
        sys: &str,
        v: Option<&str>,
        prop: &str,
        op: &str,
        raw_value: &str,
        target_ids: &crate::edition::Set,
        negated: bool,
    ) -> Result<Option<(std::path::PathBuf, crate::edition::Set)>, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        let Some(ed_source) = self.specialized(sys, v) else {
            return Ok(None);
        };
        let ed = self.edition(ed_source)?;
        if matches!(prop, "concept" | "code") {
            let ids = if negated {
                &ed.universe() - target_ids
            } else {
                target_ids.clone()
            };
            return Ok(Some((ed_source.path.clone(), ids)));
        }
        if !ed.understands_set_in(prop) {
            return Ok(None);
        }
        let ids = ed
            .prop_in_ids(prop, target_ids, negated, op, raw_value)
            .map_err(TxError::from)?;
        Ok(Some((ed_source.path.clone(), ids)))
    }

    /// Evaluate set-valued property `in`/`not-in` against an expanded target member list
    /// `(member_system, member_code)`. Handles native editions, `Indexed` CodeSystems, and
    /// supplement layers.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn eval_prop_in_members(
        &self,
        sys: &str,
        v: Option<&str>,
        prop: &str,
        op: &str,
        raw_value: &str,
        members: &[(String, String)],
        negated: bool,
    ) -> Result<ExtEvalResult, TxError> {
        self.check()?;
        let not_understood = || {
            TxError::unsupported(format!(
                "The filter \"{prop} {op} {raw_value}\" is not understood or supported"
            ))
            .with_terminology("vs-invalid", "FILTER_NOT_UNDERSTOOD")
        };
        if sys == HGVS {
            return Err(TxError::unsupported("Filters are not supported for HGVS"));
        }
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        let layers = self.layers(sys, &version);
        if let Some(ed_source) = self.specialized(sys, v) {
            let ed = self.edition(ed_source)?;
            if ed.understands_set_in(prop) {
                let is_lit = ed.prop_is_literal(prop);
                let values: HashSet<String> = members
                    .iter()
                    .filter(|(m_sys, _)| is_lit || m_sys.is_empty() || m_sys == sys)
                    .map(|(_, code)| code.clone())
                    .collect();
                let ids = ed
                    .prop_in_values(prop, &values, negated, op, raw_value)
                    .map_err(TxError::from)?;
                return Ok(ExtEvalResult::Edition {
                    path: ed_source.path.clone(),
                    ids,
                });
            }
            if layers.iter().any(|l| l.declared().contains(prop)) {
                return self.eval_prop_in_supplement(
                    sys,
                    prop,
                    &layers,
                    members,
                    negated,
                    Some(ed_source),
                );
            }
            return Err(not_understood());
        }
        let codes: HashSet<&str> = members.iter().map(|(_, c)| c.as_str()).collect();
        // (a code-typed value, a parent or a child is a code of this code system: only the
        // members of this system, or of none, can be it)
        let own = own_codes(sys, members);
        let typed_codings: HashSet<(&str, &str)> = members
            .iter()
            .map(|(s, c)| (s.as_str(), c.as_str()))
            .collect();
        let val_matches = |val: &Value, plain: &HashSet<&str>| -> bool {
            if val.is_object() {
                let c = field(val, "code");
                let s = field(val, "system");
                if !s.is_empty() {
                    typed_codings.contains(&(s, c))
                } else {
                    plain.contains(c)
                }
            } else {
                plain.contains(str_value(val).as_str())
            }
        };
        if let Some(base) = self.base(sys, v)?
            && !procedural(sys)
        {
            if base.understands_ext_prop(prop) {
                if field(&base.resource, "content") == "not-present" {
                    return Err(TxError::new(
                        422,
                        "business-rule",
                        format!(
                            "The code system definition for {sys} has no content, so this expansion cannot be performed"
                        ),
                    )
                    .with_terminology("invalid", ""));
                }
                let standard = format!("http://hl7.org/fhir/concept-properties#{prop}");
                let redefines = list(&base.resource, "property").iter().any(|p| {
                    field(p, "code") == prop
                        && !field(p, "uri").is_empty()
                        && field(p, "uri") != standard
                });
                let is_known =
                    matches!(prop, "notSelectable" | "status" | "inactive" | "deprecated")
                        && !redefines;
                let plain = if code_typed(&base.resource, prop) {
                    &own
                } else {
                    &codes
                };
                let mut hits = HashSet::new();
                if !codes.is_empty() {
                    for (i, code) in base.order().iter().enumerate() {
                        if i.is_multiple_of(1024) {
                            self.check()?;
                        }
                        let matched = if prop == "parent" {
                            base.parents_of(code)
                                .is_some_and(|ps| ps.iter().any(|p| own.contains(p.as_str())))
                                || base.fact(code).is_some_and(|f| {
                                    values(&f, "parent").any(|v| val_matches(v, &own))
                                })
                        } else if prop == "child" {
                            base.children_of(code)
                                .is_some_and(|cs| cs.iter().any(|c| own.contains(c.as_str())))
                                || base.fact(code).is_some_and(|f| {
                                    values(&f, "child").any(|v| val_matches(v, &own))
                                })
                        } else if is_known {
                            base.fact(code).is_some_and(|f| {
                                let k = base.known_values(&f);
                                let flag = |b: bool| Some(if b { "true" } else { "false" });
                                let v = match prop {
                                    "notSelectable" => k.not_selectable.as_deref(),
                                    "status" => k.status.as_deref(),
                                    "inactive" => flag(k.inactive),
                                    _ => flag(k.deprecated),
                                };
                                v.is_some_and(|v| codes.contains(v))
                            })
                        } else {
                            base.fact(code)
                                .is_some_and(|f| values(&f, prop).any(|v| val_matches(v, plain)))
                        };
                        if matched {
                            hits.insert(code.clone());
                        }
                    }
                }
                return Ok(ExtEvalResult::Codes { set: hits, negated });
            }
            if layers.iter().any(|l| l.declared().contains(prop)) {
                return self.eval_prop_in_supplement(sys, prop, &layers, members, negated, None);
            }
            return Err(not_understood());
        }
        if layers.iter().any(|l| l.declared().contains(prop)) {
            return self.eval_prop_in_supplement(sys, prop, &layers, members, negated, None);
        }
        Err(not_understood())
    }

    fn eval_prop_in_supplement(
        &self,
        sys: &str,
        prop: &str,
        layers: &[&Indexed],
        members: &[(String, String)],
        negated: bool,
        ed_source: Option<&Source>,
    ) -> Result<ExtEvalResult, TxError> {
        let codes: HashSet<&str> = members.iter().map(|(_, c)| c.as_str()).collect();
        let own = own_codes(sys, members);
        let typed_codings: HashSet<(&str, &str)> = members
            .iter()
            .map(|(s, c)| (s.as_str(), c.as_str()))
            .collect();
        let val_matches = |val: &Value, plain: &HashSet<&str>| -> bool {
            if val.is_object() {
                let c = field(val, "code");
                let s = field(val, "system");
                if !s.is_empty() {
                    typed_codings.contains(&(s, c))
                } else {
                    plain.contains(c)
                }
            } else {
                plain.contains(str_value(val).as_str())
            }
        };
        let mut hits = HashSet::new();
        for &l in layers {
            if !l.declared().contains(prop) {
                continue;
            }
            if codes.is_empty() {
                continue;
            }
            let plain = if code_typed(&l.resource, prop) {
                &own
            } else {
                &codes
            };
            let mut layer_matched = false;
            for (i, code) in l.order().iter().enumerate() {
                if i.is_multiple_of(1024) {
                    self.check()?;
                }
                if l.fact(code)
                    .is_some_and(|f| values(&f, prop).any(|v| val_matches(v, plain)))
                {
                    hits.insert(code.clone());
                    layer_matched = true;
                }
            }
            if layer_matched {
                self.record_selection_layer(l);
            }
        }
        if let Some(src) = ed_source {
            let ed = self.edition(src)?;
            let hit_vec: Vec<String> = hits.into_iter().collect();
            let pos: crate::edition::Set = ed
                .concept_ids(&hit_vec)
                .map_err(TxError::from)?
                .into_values()
                .collect();
            // (within the listed concepts: conceptStatus `unlisted`)
            let ids = ed
                .within_listed(if negated { &ed.universe() - &pos } else { pos })
                .map_err(TxError::from)?;
            return Ok(ExtEvalResult::Edition {
                path: src.path.clone(),
                ids,
            });
        }
        Ok(ExtEvalResult::Codes { set: hits, negated })
    }

    /// Page edition-local IDs within a pre-resolved seed `Set` (no supplement filters or
    /// supplement text overlay hits). Returns `Ok(None)` to fall back when supplements apply.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn page_ids_within(
        &self,
        sys: &str,
        v: Option<&str>,
        seed: &crate::edition::Set,
        filters: &[Value],
        active_only: bool,
        text: Option<&str>,
        offset: usize,
        count: usize,
    ) -> Result<Option<crate::edition::typed::EditionPage>, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        let Some(source) = self.specialized(sys, v) else {
            return Ok(None);
        };
        let layers = self.layers(sys, &version);
        let (native, extra) = self.split_filters(sys, v, filters, &layers)?;
        if !extra.is_empty() {
            return Ok(None);
        }
        let text = text.filter(|q| !q.trim().is_empty());
        let (lang_owned, layer_lang_owned) = text
            .map(|_| self.text_search_languages(sys, v, &layers))
            .transpose()?
            .unzip();
        let lang = lang_owned.as_deref();
        let layer_lang = layer_lang_owned.as_deref();
        if let Some(q) = text
            && layers
                .iter()
                .any(|layer| !layer.supplement_search(q, layer_lang).is_empty())
        {
            return Ok(None);
        }
        let ed = self.edition(source)?;
        let (total, ids) = ed
            .page_ids_within(seed, &native, active_only, text, offset, count, lang)
            .map_err(TxError::from)?;
        Ok(Some(crate::edition::typed::EditionPage {
            total,
            ids,
            closed: true,
        }))
    }

    /// Whether `code` resolves to a concept ID present in `set` on the native edition at `path`.
    pub(crate) fn edition_set_contains(
        &self,
        sys: &str,
        v: Option<&str>,
        path: &std::path::Path,
        set: &crate::edition::Set,
        code: &str,
    ) -> Result<bool, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        let Some(source) = self.specialized(sys, v) else {
            return Ok(false);
        };
        if source.path != path {
            return Ok(false);
        }
        let ed = self.edition(source)?;
        let Some(id) = ed.resolve_id(code).map_err(TxError::from)? else {
            return Ok(false);
        };
        Ok(set.contains(&id))
    }

    /// Normalize `code` to its canonical spelling in an `Indexed` CodeSystem, if any.
    pub(crate) fn canonical_indexed_code(
        &self,
        sys: &str,
        v: Option<&str>,
        code: &str,
    ) -> Option<String> {
        let version = self.version(sys, v).ok()?;
        let v = nonempty(&version);
        self.base(sys, v)
            .ok()
            .flatten()?
            .code_as_written(code)
            .map(str::to_owned)
    }
}

/// Extract a concept code from a FHIR property value for `of` within `sys`:
/// skips `valueCoding` entries whose explicit `system` differs from `sys`.
fn ext_coding_code(val: &Value, sys: &str) -> Option<String> {
    if val.is_object() {
        let s = field(val, "system");
        if !s.is_empty() && s != sys {
            return None;
        }
        let c = field(val, "code");
        (!c.is_empty()).then(|| c.to_owned())
    } else {
        let s = str_value(val);
        (!s.is_empty()).then_some(s)
    }
}
/// Whether `page` of an edition selection is the whole answer (`Page::closed`), for a single
/// selection, for each selection of a union (`page_union`: closed only when every one is,
/// as FHIRsmith decides it one include at a time) and for an exclude (`exclusion_closed`).
/// An open-grammar edition (ICD-11
/// MMS, ICF) is open as a whole system and closed once filtered (FHIRsmith `cs-icd11.js`:
/// `isNotClosed`, `filtersNotClosed`); a selection of an edition with the CPT grammar is
/// open as a whole system or with a `modified = true` filter among its filters (`cs-cpt.js`
/// `filtersNotClosed`: any open filter); SNOMED CT is open unless `expressions = false`, or the only filters are a
/// supplement's, which the edition does not evaluate.
fn edition_selection_closed(
    source: Option<&Source>,
    filters: &[Value],
    (native, extra): (&[Value], &[Value]),
    ed: Option<&crate::edition::Edition>,
) -> bool {
    if source.is_some_and(|s| s.config.open_grammar) {
        !filters.is_empty()
    } else if source.is_some_and(|s| s.config.cpt_grammar) {
        !filters.is_empty() && !crate::edition::cpt_grammar::expression_passes(filters)
    } else {
        without_expressions(source.is_some_and(|s| s.config.snomed_grammar), filters)
            || (!extra.is_empty()
                && native.is_empty()
                && ed.is_some_and(|e| extra.iter().all(|f| !e.owns_filter(field(f, "property")))))
    }
}
/// Whether a selection leaves out post-coordinated expressions, so that its page is the
/// whole answer: any selection of a system without the snomed grammar, or one with the
/// filter `expressions = false`.
fn without_expressions(snomed_grammar: bool, filters: &[Value]) -> bool {
    !snomed_grammar
        || filters
            .iter()
            .any(|f| f["property"] == "expressions" && f["op"] == "=" && f["value"] == "false")
}
/// Whether a listing of a code system resource's concepts can be the whole answer: the
/// resource is complete, and a listing of all of it would leave out no reserved code.
fn lists_every_code(b: &Indexed, filters: &[Value]) -> bool {
    (!b.has_reserved() || !filters.is_empty()) && field(&b.resource, "content") == "complete"
}
/// The codes of a code system resource or supplement with a value of property `k` that
/// passes the positive operator `op` (`=`, `in`, `exists`, `regex`), in its own order.
fn layer_positive(l: &Indexed, k: &str, op: &str, w: &str) -> Result<Vec<String>, TxError> {
    if let Some(db) = &l.disk {
        return db.positive(k, op, w);
    }
    if op == "regex" {
        let regex =
            crate::compile_filter_regex(w, false).map_err(|e| TxError::new(400, "invalid", e))?;
        return Ok(l
            .order()
            .iter()
            .filter(|code| {
                l.fact(code)
                    .is_some_and(|f| values(&f, k).any(|v| regex.is_match(&str_value(v))))
            })
            .cloned()
            .collect());
    }
    Ok(
        l.try_property_candidates(k, op, if op == "exists" { "true" } else { w })?
            .unwrap_or_default(),
    )
}
/// A concept of a selection over a native edition: its local ID, or the code as
/// written when it is not a concept code (an expression, an alias, an unknown code).
#[derive(Clone)]
enum Member {
    Id(crate::edition::Id),
    Code(String),
}
/// A set of members: edition IDs as bits, other codes by value.
#[derive(Default)]
struct Members {
    bits: Vec<u64>,
    codes: HashSet<String>,
}
impl Members {
    fn insert(&mut self, m: &Member) -> bool {
        match m {
            Member::Id(id) => {
                let (word, mask) = (*id as usize / 64, 1u64 << (id % 64));
                if word >= self.bits.len() {
                    self.bits.resize(word + 1, 0);
                }
                let fresh = self.bits[word] & mask == 0;
                self.bits[word] |= mask;
                fresh
            }
            Member::Code(c) => self.codes.insert(c.clone()),
        }
    }
    fn contains_code(&self, code: &str) -> bool {
        self.codes.contains(code)
    }
    fn contains(&self, m: &Member) -> bool {
        match m {
            Member::Id(id) => self
                .bits
                .get(*id as usize / 64)
                .is_some_and(|w| w & (1u64 << (id % 64)) != 0),
            Member::Code(c) => self.codes.contains(c),
        }
    }
}
/// The codes the layers give each supplement property filter (`given`: one layer's positive
/// hits for a property, operator and value), as the set that drives the enumeration, if
/// any, and one check per filter. Matches FHIRsmith's `SupplementPropertyFilter`
/// (`tx/workers/supplement-filters.js:25-51,95-97`, `expand.js:1844`):
/// - the first positive (enumerable) filter drives the enumeration;
/// - when multiple supplements declare property `k`, codes are ordered by their first
///   appearance across all declaring supplements having ANY value for `k` (JS Map key order
///   from `#scan`), then filtered to those matching `(op, value)`.
///
/// Every filter is then checked; a negative one complements its positive hits.
fn supplement_filters(
    extra: &[Value],
    layers: &[&Indexed],
    mut given: impl FnMut(&Indexed, &str, &str, &str) -> Result<Vec<Member>, TxError>,
) -> Result<(Option<Vec<Member>>, FilterChecks), TxError> {
    let mut finite: Option<Vec<Member>> = None;
    let mut checks = Vec::with_capacity(extra.len());
    for f in extra {
        let (positive, inverted) = positive_filter(f)?;
        let k = field(f, "property");
        let op = field(&positive, "op");
        let val = field(&positive, "value");
        let declaring: Vec<&Indexed> = layers
            .iter()
            .copied()
            .filter(|l| l.declared().contains(k))
            .collect();
        let active_layers: &[&Indexed] = if declaring.is_empty() {
            layers
        } else {
            &declaring
        };
        let mut seen = Members::default();
        let mut keys = vec![];
        for l in active_layers {
            for m in given(l, k, op, val)? {
                if seen.insert(&m) {
                    keys.push(m);
                }
            }
        }
        if !inverted && finite.is_none() {
            if active_layers.len() > 1 && op != "exists" {
                let mut order_seen = Members::default();
                let mut ordered = Vec::with_capacity(keys.len());
                for l in active_layers {
                    for m in given(l, k, "exists", "true")? {
                        if order_seen.insert(&m) && seen.contains(&m) {
                            ordered.push(m);
                        }
                    }
                }
                keys = ordered;
            }
            finite = Some(keys);
        }
        checks.push((seen, inverted));
    }
    Ok((finite, checks))
}
/// Per supplement filter: the members its positive form selects, and whether it is negative.
type FilterChecks = Vec<(Members, bool)>;
fn positive_filter(filter: &Value) -> Result<(Value, bool), TxError> {
    let mut f = filter.clone();
    let inverted = match (field(filter, "op"), field(filter, "value")) {
        ("not-in", _) => {
            f["op"] = "in".into();
            true
        }
        ("exists", "false") => {
            f["value"] = "true".into();
            true
        }
        ("exists", "true") | ("=" | "in" | "regex", _) => false,
        _ => {
            return Err(TxError::unsupported(format!(
                "Unsupported supplement filter {filter}"
            )));
        }
    };
    Ok((f, inverted))
}

/// The codes of `members` that can be codes of `sys`: those of that system or of none.
fn own_codes<'a>(sys: &str, members: &'a [(String, String)]) -> HashSet<&'a str> {
    members
        .iter()
        .filter(|(s, _)| s.is_empty() || s == sys)
        .map(|(_, c)| c.as_str())
        .collect()
}

/// Whether code system (or supplement) `resource` declares `prop` with type `code`.
fn code_typed(resource: &Value, prop: &str) -> bool {
    list(resource, "property")
        .iter()
        .any(|p| field(p, "code") == prop && field(p, "type") == "code")
}
