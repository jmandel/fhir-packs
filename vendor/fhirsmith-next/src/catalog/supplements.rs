//! Supplements: which supplements apply to a code system release in this request, how
//! their properties, designations and displays are laid over a concept's own, and the
//! display a concept then has in the requested languages (`apply_facts`).
use super::*;
use crate::fact::{Designation, Fact, Property, Text};

/// The Uzbek LOINC language pack, which FHIRsmith applies as a global supplement whatever
/// its extensions say (tx/library/codesystem.js `isGlobalSupplement`, a work-around until
/// fhir.tx.support.r4 marks it global).
const UZBEK_LOINC_PACK: &str = "https://terminology.dhp.uz/fhir/CodeSystem/loinc-supplement-uz";

impl View {
    /// Whether a supplement applies without being named: listed as global in the manifest,
    /// a `lang-pack` or `extension-codes` supplement marked `codesystem-supplement-global`,
    /// or the Uzbek LOINC pack (FHIRsmith `isGlobalSupplement`).
    fn is_global_supplement(&self, r: &Value) -> bool {
        let url = field(r, "url");
        let is_pack = list(r, "extension").iter().any(|e| {
            field(e, "url").ends_with("/codesystem-supplement-type")
                && matches!(field(e, "valueCode"), "lang-pack" | "extension-codes")
        });
        url == UZBEK_LOINC_PACK
            || self.catalog.global_supplements.contains(url)
            || self
                .catalog
                .global_supplements
                .contains(&format!("{url}|{}", field(r, "version")))
            || is_pack
                && list(r, "extension").iter().any(|e| {
                    field(e, "url").ends_with("/codesystem-supplement-global")
                        && e["valueBoolean"] == true
                })
    }
    /// The supplements in use for a code system release that are not global (the ones a
    /// request or value set names), as `url|version`.
    pub(crate) fn referenced_supplements(&self, sys: &str, version: Option<&str>) -> Vec<String> {
        let Ok(version) = self.version(sys, version) else {
            return vec![];
        };
        self.layers(sys, &version)
            .into_iter()
            .filter(|l| !self.is_global_supplement(&l.resource))
            .map(|l| versioned_url(&l.resource))
            .collect()
    }
    pub(super) fn layers(&self, sys: &str, ver: &str) -> Vec<&Indexed> {
        self.select_layers(sys, ver)
            .into_iter()
            .map(Arc::as_ref)
            .collect()
    }
    /// Active supplement `Arc<Indexed>` handles for `(sys, ver)` in exact application order.
    pub(crate) fn layer_arcs(&self, sys: &str, ver: &str) -> Vec<Arc<Indexed>> {
        self.select_layers(sys, ver).into_iter().cloned().collect()
    }
    fn select_layers(&self, sys: &str, ver: &str) -> Vec<&Arc<Indexed>> {
        struct Candidate<'a> {
            layer: &'a Arc<Indexed>,
            pinned: bool,
            request_scope: bool,
        }
        let mut by_url: Vec<(&str, Vec<Candidate<'_>>)> = vec![];
        let lazy_supps = self.lazy_supplements_for(sys, ver);
        for i in self
            .catalog
            .by_target
            .get(sys)
            .into_iter()
            .flatten()
            .filter_map(|i| self.catalog.installed[*i].hydrated())
            .chain(self.extra.iter())
            .chain(lazy_supps)
        {
            let r = &i.resource;
            let Some(target) = r["supplements"].as_str() else {
                continue;
            };
            let (base, v) = split_url(target, None);
            if !(base == sys || self.version_family(sys, ver) == Some(base))
                || v.is_some_and(|v| v != ver)
            {
                continue;
            }
            let url = field(r, "url");
            let iv = field(r, "version");
            let is_pinned = !iv.is_empty()
                && self
                    .requested
                    .iter()
                    .any(|s| s.split_once('|') == Some((url, iv)));
            let is_unversioned_req = self.requested.iter().any(|s| s == url);
            let global = self.is_global_supplement(r);
            if !global && !is_pinned && !is_unversioned_req {
                continue;
            }
            let cand = Candidate {
                layer: i,
                pinned: is_pinned,
                request_scope: self.is_extra(i),
            };
            if let Some((_, group)) = by_url.iter_mut().find(|(u, _)| *u == url) {
                if cand.request_scope
                    && let Some(prev) = group
                        .iter_mut()
                        .find(|p| field(&p.layer.resource, "version") == iv)
                {
                    // A request/session overlay for the exact same (url, version)
                    // shadows any server-installed or earlier revision of that supplement.
                    *prev = cand;
                } else {
                    group.push(cand);
                }
            } else {
                by_url.push((url, vec![cand]));
            }
        }
        // Match FHIRsmith tx/workers/worker.js `#oneVersionEach`:
        // 1. First matching supplement in scope explicitly pinned by `url|version`.
        // 2. Failing that, first request-scope (`tx-resource`) supplement in scope.
        // 3. Failing that, highest version among server-installed supplements.
        by_url
            .into_iter()
            .filter_map(|(url, group)| {
                let any_pinned_requested = self
                    .requested
                    .iter()
                    .any(|s| s.split_once('|').is_some_and(|(u, _)| u == url));
                if let Some(c) = group.iter().find(|c| c.pinned) {
                    return Some(c.layer);
                }
                if any_pinned_requested
                    && !self.requested.iter().any(|s| s == url)
                    && !group
                        .iter()
                        .any(|c| self.is_global_supplement(&c.layer.resource))
                {
                    return None;
                }
                if let Some(c) = group.iter().find(|c| c.request_scope) {
                    return Some(c.layer);
                }
                group
                    .iter()
                    .fold(None, |best, item| match best {
                        None => Some(item),
                        Some(b)
                            if version_key(field(&item.layer.resource, "version"))
                                > version_key(field(&b.layer.resource, "version")) =>
                        {
                            Some(item)
                        }
                        Some(b) => Some(b),
                    })
                    .map(|c| c.layer)
            })
            .collect()
    }
    pub(super) fn layer_rows(
        &self,
        layers: &[&Indexed],
        codes: &[String],
    ) -> Result<HashMap<usize, HashMap<String, Value>>, TxError> {
        let mut rows = HashMap::new();
        for (n, l) in layers.iter().enumerate() {
            if let Some(db) = &l.disk {
                let mut found = HashMap::new();
                let mut missing = vec![];
                let cache = self.layer_cache.borrow();
                let cached = cache.get(&std::ptr::from_ref(*l).addr());
                for code in codes {
                    match cached.and_then(|entries| entries.get(code)) {
                        Some(Some(fact)) => {
                            found.insert(code.clone(), fact.clone());
                        }
                        Some(None) => {}
                        None => missing.push(code.clone()),
                    }
                }
                drop(cache);
                if !missing.is_empty() {
                    let mut read = db.facts(&missing)?;
                    // (kept for the rest of this view's request, as `View::prefetch` keeps them:
                    // a validation reads a code's layers in several steps)
                    let mut cache = self.layer_cache.borrow_mut();
                    let entries = cache.entry(std::ptr::from_ref(*l).addr()).or_default();
                    for code in missing {
                        let fact = read.remove(&code);
                        if entries.len() < super::VIEW_FACTS_KEPT {
                            entries.insert(code.clone(), fact.clone());
                        }
                        if let Some(fact) = fact {
                            found.insert(code, fact);
                        }
                    }
                }
                rows.insert(n, found);
            }
        }
        Ok(rows)
    }
    pub(super) fn apply_facts(
        &self,
        sys: &str,
        mut fact: Fact,
        layers: &[&Indexed],
        rows: &HashMap<usize, HashMap<String, Value>>,
    ) -> Fact {
        let code = fact.code().unwrap_or("").to_owned();
        let mut used: Vec<String> = vec![];
        let mut display_candidates: Vec<(Text, String)> = vec![];
        let mut sources: Vec<(Designation, Text)> = vec![];
        let mut neutral = vec![];
        for (n, l) in layers.iter().enumerate() {
            if let Some(f) = rows
                .get(&n)
                .and_then(|r| r.get(&code))
                .map(crate::indexed::FactRef::Borrowed)
                .or_else(|| l.fact(&code).map(crate::indexed::FactRef::Shared))
            {
                let f: &Value = &f;
                let mut url = field(&l.resource, "url").to_string();
                if let Some(v) = l.resource["version"].as_str() {
                    url.push('|');
                    url.push_str(v);
                }
                let source = Text::copy(&url);
                let requested = self
                    .requested
                    .iter()
                    .any(|s| split_url(s, None).0 == field(&l.resource, "url"));
                let layer_uri = |property: &Value| {
                    list(&l.resource, "property")
                        .iter()
                        .find(|d| field(d, "code") == field(property, "code"))
                        .and_then(|d| d["uri"].as_str())
                };
                let projected = list(f, "property").iter().any(|p| {
                    self.props.iter().any(|key| {
                        key == "*" || key == field(p, "code") || layer_uri(p) == Some(key.as_str())
                    })
                });
                // (a wildcard, Accept-Language `*`, asks for no language in particular: the
                // display stays the code system's and no supplement designation is chosen)
                let in_language = |d: &Designation| {
                    self.langs.iter().any(|lang| {
                        lang != "*"
                            && crate::indexed::language_matches(d.language().unwrap_or(""), lang)
                    })
                };
                // A designation the expansion lists (includeDesignations, narrowed by the
                // `designation` selectors as `$expand` lists them), or one in the display
                // language, makes its supplement used.
                let is_selected = |d: &Designation| {
                    in_language(d)
                        || (self.all_designations
                            && (self.designation_selectors.is_empty()
                                || self
                                    .designation_selectors
                                    .iter()
                                    .any(|key| crate::indexed::designation_matches(d, key))))
                };
                let supplement_display = f["display"].as_str();
                if l.resource["language"].is_null() {
                    if let Some(display) = supplement_display {
                        neutral.push(Designation::new(Text::copy(display)));
                    }
                    neutral.extend(
                        list(f, "designation")
                            .iter()
                            .filter(|d| d["language"].is_null())
                            .map(Designation::from_value),
                    );
                }
                // A supplement display that repeats a name the concept already has (any
                // language) is not listed again (FHIRsmith tx/cs/cs-api.js
                // _listSupplementDesignations, designations.js hasAnyDisplay).
                let display_seen = supplement_display.is_some_and(|value| {
                    fact.display() == Some(value)
                        || fact.designations().iter().any(|d| d.value() == Some(value))
                });
                let mut designation_used = false;
                // where this supplement's designations start: its display goes before them
                let designations_start = fact.designations().len();
                if !list(f, "property").is_empty() {
                    let dst = fact.properties_mut();
                    for value in list(f, "property") {
                        let mut property = Property::from_value(value);
                        property.set_from_supplement(true);
                        // A supplement can reuse a base property's short code with its
                        // own formal URI. Retain the declaring layer for expansion.
                        if self.selection_sources.is_some()
                            && let Some(uri) = layer_uri(value)
                        {
                            property.set_expansion_uri(Text::copy(uri));
                        }
                        if !dst.contains(&property) {
                            dst.push(property);
                        }
                    }
                }
                if !list(f, "designation").is_empty() {
                    let dst = fact.designations_mut();
                    for value in list(f, "designation") {
                        let d = Designation::from_value(value);
                        if !dst.contains(&d) {
                            designation_used |= is_selected(&d);
                            sources.push((d.clone(), source.clone()));
                            dst.push(d);
                        }
                    }
                }
                if !list(f, "extension").is_empty() {
                    let dst = fact.extensions.get_or_insert_with(Vec::new);
                    for value in list(f, "extension") {
                        if !dst.contains(value) {
                            dst.push(value.clone());
                        }
                    }
                }
                if fact.extension_display.is_some()
                    && !field(f, "display").is_empty()
                    && list(&l.resource, "extension").iter().any(|e| {
                        field(e, "url").ends_with("/codesystem-supplement-type")
                            && e["valueCode"] == "extension-codes"
                    })
                {
                    let global = self.is_global_supplement(&l.resource);
                    if fact.extension_display.as_deref() == Some("placeholder") {
                        let old = fact.display.clone();
                        if let Some(ds) = &mut fact.designations {
                            ds.retain(|d| d.value() != old.as_deref());
                        }
                    }
                    fact.extension_display =
                        Some(if global { "global" } else { "referenced" }.into());
                    fact.display = supplement_display.map(Text::copy);
                    designation_used = true;
                }
                if let Some(display) = supplement_display.filter(|d| !d.is_empty())
                    && let Some(language) =
                        l.resource["language"].as_str().filter(|l| !l.is_empty())
                {
                    // the supplement's display, as a display designation (FHIRsmith
                    // tx/cs/cs-api.js _listSupplementDesignations: addDesignation(true, ...),
                    // use preferredForLanguage), listed before the supplement's designations
                    let mut d = Designation::empty();
                    d.set_language(Text::copy(language));
                    d.set_use(crate::fact::preferred_for_language());
                    d.set_value(Text::copy(display));
                    if sys == URI
                        && fact.display.is_none()
                        && self.langs.is_empty()
                        && crate::indexed::language_matches(language, "en")
                    {
                        fact.display = Some(Text::copy(display));
                        designation_used = true;
                    }
                    let fact_display = fact.display.clone();
                    let is_extension = fact.extension_display.is_some();
                    let a = fact.designations_mut();
                    if !a.contains(&d) && !(display_seen && !is_extension) {
                        // The supplement's own display counts as used when it is asked
                        // for as a designation, or once it becomes the display below:
                        // matching the language is not enough while the base display stays.
                        if self.all_designations {
                            designation_used |= is_selected(&d);
                        } else if in_language(&d) {
                            display_candidates.push((Text::copy(display), url.clone()));
                        }
                        sources.push((d.clone(), source.clone()));
                        if fact_display.as_deref() == Some(display) && is_extension {
                            a.insert(0, d)
                        } else {
                            a.insert(designations_start.min(a.len()), d)
                        }
                    }
                }
                // (a global supplement counts only where something of it is used, even when
                // named: expand.js reports the others in scope with cs.listSupplements(false))
                if (requested && !self.is_global_supplement(&l.resource))
                    || projected
                    || designation_used
                {
                    used.push(url);
                }
            }
        }
        if !neutral.is_empty() {
            fact.neutral_designations = Some(neutral);
        }
        if !sources.is_empty() {
            fact.designation_sources = sources;
        }
        let display_before = fact.display.clone();
        if let Some(base) = &fact.base_language {
            let base = base.as_deref().filter(|l| !l.is_empty());
            if let Some(selected) =
                self.resource_display(fact.display.is_some(), base, fact.designations())
            {
                let selected = fact.designations()[selected].clone();
                fact.base_display = fact.display.take();
                fact.display = selected.value_text().cloned();
                fact.localized_designation = Some(selected);
            }
        } else {
            // a supplement's display is chosen for a language the request names, not
            // for a defaultDisplayLanguage, which FHIRsmith does not read
            let is_preferred = |d: &&Designation| {
                d.no_use()
                    || d.use_code().is_some_and(|c| {
                        c.to_lowercase().contains("preferred")
                            || (sys == crate::edition::SCT
                                && matches!(c, "900000000000548007" | "900000000000013009"))
                    })
            };
            for lang in &self.langs {
                let from_supplement =
                    |d: &&Designation| fact.designation_sources.iter().any(|(s, _)| s == *d);
                // SNOMED CT English: en-GB and en-US get the term their language reference
                // set prefers; plain en, and a dialect the edition has no reference set
                // for, get the edition's display — unless a supplement supplies an exact
                // dialect designation (e.g. en-GB on a UK drug concept whose base display
                // tag is en-US, matching designations.js preferredDesignation FULL match).
                if let Some(dialects) = &fact.dialect_display
                    && crate::indexed::language_matches(lang, "en")
                {
                    let display_lang_exact = fact
                        .other("_displayLanguage")
                        .and_then(Value::as_str)
                        .is_some_and(|l| l.eq_ignore_ascii_case(lang));
                    if display_lang_exact {
                        break;
                    }
                    if let Some((tag, term)) = dialects
                        .iter()
                        .find(|(tag, _)| tag.eq_ignore_ascii_case(lang))
                        && Some(term) != fact.display.as_ref()
                    {
                        let tag = tag.clone();
                        let term = term.clone();
                        let chosen = fact
                            .expansion_designations
                            .as_deref()
                            .unwrap_or(fact.designations())
                            .iter()
                            .find(|d| {
                                d.language()
                                    .is_some_and(|l| l.eq_ignore_ascii_case(tag.as_str()))
                                    && d.value() == Some(term.as_str())
                            })
                            .cloned();
                        fact.base_display = fact.display.replace(term);
                        if let Some(d) = chosen {
                            fact.localized_designation = Some(d);
                        }
                    } else if !self.langs_default
                        && crate::procedural::language_tag(lang, true)
                            .zip(crate::procedural::language_tag("en", true))
                            .is_some_and(|(asked, en)| {
                                asked.matches(&en, crate::procedural::MATCH_EXTENSION)
                            })
                        && let Some(synonym) = fact
                            .designations()
                            .iter()
                            .find(|d| {
                                d.language() == Some("en")
                                    && matches!(
                                        d.use_code(),
                                        Some("900000000000013009" | "900000000000548007")
                                    )
                                    && d.value() == fact.display()
                            })
                            .cloned()
                    {
                        // plain `en` (private use aside) is no dialect (a defaultDisplayLanguage,
                        // which FHIRsmith does not read, aside): the English synonym that is the display
                        // answers it, as a designation in a requested language does, which
                        // leaves the edition's display a designation (designations.js
                        // preferredDesignation, sqlite-v2 provider.js _designations)
                        fact.base_display = fact.display.clone();
                        fact.localized_designation = Some(synonym);
                    } else if !self.langs_default
                        && let Some(d) = fact
                            .designations()
                            .iter()
                            .filter(|d| {
                                from_supplement(d)
                                    && d.language().unwrap_or("").eq_ignore_ascii_case(lang)
                            })
                            .find(is_preferred)
                            .or_else(|| {
                                fact.designations().iter().find(|d| {
                                    from_supplement(d)
                                        && d.language().unwrap_or("").eq_ignore_ascii_case(lang)
                                })
                            })
                            .cloned()
                    {
                        fact.base_display = fact.display.take();
                        fact.display = d.value_text().cloned();
                        fact.lookup_display = None;
                        fact.localized_designation = Some(d);
                    }
                    break;
                }
                let matching =
                    |d: &&Designation| d.language().unwrap_or("").eq_ignore_ascii_case(lang);
                // For SNOMED CT expansions, `expansion_designations` holds the `significantOnly`
                // native designations (FSNs + preferred synonyms, excluding non-preferred synonyms)
                // while supplements sit after `native_designation_count` in `fact.designations()`.
                let sct_exp_pool = (sys == crate::edition::SCT)
                    .then(|| {
                        let exp = fact.expansion_designations.as_deref()?;
                        let base = fact.native_designation_count?;
                        let all = fact.designations();
                        let supps = &all[base.min(all.len())..];
                        Some((exp, supps))
                    })
                    .flatten();
                let pool = || -> Box<dyn Iterator<Item = &Designation> + '_> {
                    if let Some((exp, supps)) = sct_exp_pool {
                        Box::new(exp.iter().chain(supps.iter()))
                    } else {
                        Box::new(fact.designations().iter())
                    }
                };
                let preferred = pool()
                    .filter(matching)
                    .filter(|d| !(self.langs_default && from_supplement(d)))
                    .find(is_preferred)
                    .or_else(|| {
                        // A primary language request covers the native preferred display's
                        // regional tag (e.g. en-US). A plain en supplement designation is
                        // still available as an alternate, including when explicitly requested.
                        pool().filter(is_preferred).find(|d| {
                            d.value() == fact.display()
                                && d.language()
                                    .unwrap_or("")
                                    .split('-')
                                    .next()
                                    .is_some_and(|primary| primary.eq_ignore_ascii_case(lang))
                        })
                    });
                let designation = preferred.or_else(|| {
                    pool()
                        .find(matching)
                        .or_else(|| {
                            pool()
                                .filter(|d| !(self.langs_default && from_supplement(d)))
                                .filter(|d| {
                                    crate::indexed::language_matches(
                                        d.language().unwrap_or(""),
                                        lang,
                                    )
                                })
                                .find(is_preferred)
                        })
                        .or_else(|| {
                            pool().find(|d| {
                                crate::indexed::language_matches(d.language().unwrap_or(""), lang)
                            })
                        })
                });
                if let Some(d) = designation.cloned() {
                    if fact.display() != d.value() {
                        fact.base_display = fact.display.take();
                        fact.display = d.value_text().cloned();
                        fact.lookup_display = None;
                        // the designation that became the display is not listed again
                        // (tx/workers/expand.js #addDetails: `t !== pref`)
                        fact.localized_designation = Some(d);
                    } else if sys == crate::procedural::LANG {
                        fact.localized_designation = Some(d);
                    } else if !self.langs_default
                        && d.use_code() != Some("preferredForLanguage")
                        && !fact
                            .other("_displayLanguage")
                            .and_then(Value::as_str)
                            .is_some_and(|bl| {
                                d.language().is_some_and(|dl| dl.eq_ignore_ascii_case(bl))
                            })
                    {
                        // A requested non-base language designation matched whose text happens
                        // to equal the base display (e.g. SNOMED `de` "Diabetes mellitus" ==
                        // `en-US` "Diabetes mellitus", or LOINC `uz` "1+" == `en-US` "1+"):
                        // FHIRsmith omits the chosen localized designation (`t !== pref`) and
                        // keeps the base `preferredForLanguage` display designation.
                        if !fact
                            .designations()
                            .iter()
                            .any(|x| x.use_code() == Some("preferredForLanguage"))
                        {
                            fact.base_display = fact.display.clone();
                        }
                        fact.localized_designation = Some(d);
                    }
                    // FHIRsmith lists a BCP 47 tag's translations as designations, and an
                    // expansion in a requested language leaves out the one it displays and
                    // keeps the English preferred one (tx/cs/cs-lang.js, tx/workers/expand.js).
                    break;
                }
            }
        }
        for (value, url) in display_candidates {
            if fact.display.as_ref() == Some(&value)
                && display_before.as_ref() != Some(&value)
                && !used.contains(&url)
            {
                used.push(url);
            }
        }
        if !used.is_empty() {
            fact.used_supplements = used.into_iter().map(Text::from).collect();
        }
        fact
    }
    /// The designation of a code system resource's concept that becomes its display in the
    /// requested languages, if not its own display: its display (when `has_display`), then
    /// its designations, in FHIRsmith's order (tx/cs/cs-cs.js designations), the display in
    /// the code system's language `base`. The position of that designation.
    pub(super) fn resource_display(
        &self,
        has_display: bool,
        base: Option<&str>,
        designations: &[impl crate::fact::DesignationView],
    ) -> Option<usize> {
        let root = crate::fact::Designation::empty();
        let own = usize::from(has_display);
        let mut candidates = Vec::with_capacity(own + designations.len());
        if has_display {
            candidates.push(crate::indexed::Candidate::of(&root, base));
        }
        candidates.extend(
            designations
                .iter()
                .map(|d| crate::indexed::Candidate::of(d, base)),
        );
        let picked = if !has_display
            && self.implicit_wildcard
            && !self.langs.is_empty()
            && !self.langs.iter().any(|l| l == "*")
        {
            let mut langs: Vec<&str> = self.langs.iter().map(String::as_str).collect();
            langs.push("*");
            crate::indexed::preferred_designation(&candidates, &langs)
        } else {
            crate::indexed::preferred_designation(&candidates, &self.langs)
        };
        picked.filter(|&i| i >= own).map(|i| i - own)
    }
    pub(crate) fn lookup_supplements(&self, system: &str, version: &str) -> Vec<String> {
        self.layers(system, version)
            .into_iter()
            .filter(|layer| !field(&layer.resource, "url").is_empty())
            .map(|layer| versioned_url(&layer.resource))
            .collect()
    }
    /// The codes of the properties the supplements in use give `code` (lookup.js
    /// supplementProperties).
    pub(crate) fn supplement_property_codes(
        &self,
        system: &str,
        version: &str,
        code: &str,
    ) -> Result<Vec<String>, TxError> {
        let layers = self.layers(system, version);
        let codes = [code.to_owned()];
        let rows = self.layer_rows(&layers, &codes)?;
        let mut out = vec![];
        for (n, l) in layers.iter().enumerate() {
            let fact = rows
                .get(&n)
                .and_then(|r| r.get(code))
                .map(crate::indexed::FactRef::Borrowed)
                .or_else(|| l.fact(code).map(crate::indexed::FactRef::Shared));
            if let Some(fact) = fact {
                let fact: &Value = &fact;
                for p in list(fact, "property") {
                    let key = field(p, "code").to_owned();
                    if !out.contains(&key) {
                        out.push(key);
                    }
                }
            }
        }
        Ok(out)
    }
}
