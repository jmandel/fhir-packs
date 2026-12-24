//! ConceptMaps an edition implies over its `mapping` rows (`implicitMaps`: `maps`,
//! `within`, `through`), over its alternate identifiers (a SNOMED CT module's
//! `<edition version>?fhir_cm=<module>`), and the translation of a SNOMED CT edition to an
//! edition it depends on (`<edition version>?fhir_cm=edition/<module>`): found by the
//! systems they join or by URL, and evaluated by the edition itself (FHIRsmith
//! `findImplicitConceptMaps`, `findImplicitConceptMap`, `tx/sqlite-v2/implicit-resources.js`).
use super::*;

enum MapKind {
    External {
        other: String,
        offered_always: bool,
    },
    Within {
        property: String,
    },
    Through {
        from: String,
        to: String,
        property: String,
    },
    Identifier {
        other: String,
        schemes: Vec<String>,
    },
    EditionTranslation {
        target: crate::edition::EditionTarget,
    },
}

/// One implicit map served by an installed edition.
pub(crate) struct EditionMap<'a> {
    source: &'a Source,
    pub url: String,
    /// When true, `used_url()` appends `|{edition.version}` (OMOP `used`, `within`, `through`).
    versioned: bool,
    kind: MapKind,
}

impl EditionMap<'_> {
    /// `system|version` of the edition that answers, reported as `used-system`.
    pub(crate) fn used_system(&self) -> String {
        format!(
            "{}|{}",
            field(&self.source.meta, "url"),
            field(&self.source.meta, "version")
        )
    }

    /// A translation to an edition the source edition depends on: offered whether or not
    /// it has an answer for the code, and only forwards.
    pub(crate) fn is_edition_translation(&self) -> bool {
        matches!(self.kind, MapKind::EditionTranslation { .. })
    }

    /// A map of a code system that offers it whether or not it translates the code
    /// (OMOP `implicitMaps.used`: `findImplicitConceptMaps`).
    pub(crate) fn offered_always(&self) -> bool {
        matches!(
            self.kind,
            MapKind::External {
                offered_always: true,
                ..
            }
        )
    }

    /// The map as `used-conceptmap` reports it: `{url}|{version}` when versioned, else `{url}`.
    pub(crate) fn used_url(&self) -> String {
        if self.versioned {
            format!("{}|{}", self.url, field(&self.source.meta, "version"))
        } else {
            self.url.clone()
        }
    }
}

impl Catalog {
    /// Whether this catalog holds a loaded SNOMED CT edition release matching `(module, date)`
    /// (accepting both `/sct/` and `/xsct/` version URIs, matching FHIRsmith `noteLoadedRelease`
    /// / `heldReleaseVersion` in `tx/sct/editions.js`).
    pub(crate) fn holds_snomed_release(&self, module: &str, date: &str) -> bool {
        self.editions.iter().any(|source| {
            field(&source.meta, "url") == SCT
                && crate::edition::snomed_release_key(field(&source.meta, "version"))
                    == Some((module, date))
        })
    }
}

impl View {
    fn edition_map<'a>(&'a self, source: &'a Source, other: &str) -> Option<EditionMap<'a>> {
        let maps = source.config.implicit_maps.as_ref()?;
        let (_, key) = maps.maps.iter().find(|(s, _)| s == other)?;
        let used_prefix = maps.used.as_deref().unwrap_or("");
        let versioned = maps.used.is_some();
        Some(EditionMap {
            source,
            url: format!("{}{used_prefix}{key}", maps.base),
            versioned,
            kind: MapKind::External {
                other: other.to_owned(),
                offered_always: versioned,
            },
        })
    }

    fn within_map<'a>(&'a self, source: &'a Source, key: &str, property: &str) -> Option<EditionMap<'a>> {
        let maps = source.config.implicit_maps.as_ref()?;
        Some(EditionMap {
            source,
            url: format!("{}{key}", maps.base),
            versioned: true,
            kind: MapKind::Within {
                property: property.to_owned(),
            },
        })
    }

    fn through_map<'a>(
        &'a self,
        source: &'a Source,
        from_system: &str,
        from_key: &str,
        to_system: &str,
        to_key: &str,
    ) -> Option<EditionMap<'a>> {
        let maps = source.config.implicit_maps.as_ref()?;
        let through = maps.through.as_ref()?;
        Some(EditionMap {
            source,
            url: format!("{}{from_key}-{}-{to_key}", maps.base, through.key),
            versioned: true,
            kind: MapKind::Through {
                from: from_system.to_owned(),
                to: to_system.to_owned(),
                property: through.property.clone(),
            },
        })
    }

    /// The modules of a SNOMED CT edition with alternate identifiers in a known scheme.
    fn identifier_modules(&self, source: &Source) -> Vec<(String, Vec<String>)> {
        source
            .shared
            .identifier_modules
            .get_or_init(|| {
                self.edition(source)
                    .and_then(|e| e.identifier_modules().map_err(TxError::from))
                    .unwrap_or_default()
            })
            .clone()
    }

    fn identifier_map<'a>(
        &self,
        source: &'a Source,
        module: &str,
        schemes: Vec<String>,
        other: &str,
    ) -> EditionMap<'a> {
        EditionMap {
            source,
            url: format!("{}?fhir_cm={module}", field(&source.meta, "version")),
            versioned: false,
            kind: MapKind::Identifier {
                other: other.to_owned(),
                schemes,
            },
        }
    }

    /// Whether a version names this SNOMED CT edition: exactly, or its edition URI without
    /// the version (FHIRsmith `isMyEdition`)
    fn is_my_edition(source: &Source, version: &str) -> bool {
        let mine = field(&source.meta, "version");
        mine == version || mine.starts_with(&format!("{version}/version/"))
    }

    /// Identifier maps between a SNOMED CT edition the request names with its version and
    /// the system of an identifier scheme (FHIRsmith `#findIdentifierMaps`)
    fn identifier_maps<'a>(
        &'a self,
        from: &str,
        from_version: Option<&str>,
        to: &str,
        to_version: Option<&str>,
        out: &mut Vec<EditionMap<'a>>,
    ) {
        let (version, other) = match (from, to) {
            (SCT, _) if to != SCT => (from_version, to),
            (_, SCT) if from != SCT => (to_version, from),
            _ => return,
        };
        let Some(version) = version else {
            return;
        };
        let Some(source) = self
            .version(SCT, Some(version))
            .ok()
            .and_then(|v| self.specialized(SCT, Some(&v)))
            .filter(|source| Self::is_my_edition(source, version))
        else {
            return;
        };
        let Ok(edition) = self.edition(source) else {
            return;
        };
        for (module, schemes) in self.identifier_modules(source) {
            if schemes
                .iter()
                .any(|s| edition.scheme_system(s) == Some(other))
            {
                let map = self.identifier_map(source, &module, schemes, other);
                if !out.iter().any(|m| m.url == map.url) {
                    out.push(map);
                }
            }
        }
    }

    /// Discovery treats an unresolved version as absent. Give a transient remote
    /// failure another chance on the next coding, as an uncached lookup would.
    pub(crate) fn can_reuse_edition_maps(&self) -> bool {
        self.catalog.ocl.is_none() && (self.ecosystem_forwarded || self.catalog.ecosystem.is_none())
    }

    /// The implicit maps between `from` (the system of the code, at `from_version`) and
    /// `to` (a system, optionally `|version`): those of the edition of either system that
    /// has rows to the other, `within` maps when `from == to`, and `through` maps bridging
    /// two external systems via a third edition (PR #545).
    pub(crate) fn edition_maps(
        &self,
        from: &str,
        from_version: Option<&str>,
        to: &str,
    ) -> Vec<EditionMap<'_>> {
        let (to, to_version) = split_url(to, None);
        let mut out: Vec<EditionMap> = vec![];
        let resolve_edition = |system: &str, version: Option<&str>| {
            self.version(system, version)
                .ok()
                .and_then(|v| self.specialized(system, Some(&v)))
        };

        if from == to {
            // Within one system: source version decides if given, else target version, else default
            // (`tx/provider.js` `findConceptMapForTranslation`, PR #545).
            let chosen_ver = from_version.or(to_version);
            if let Some(source) = resolve_edition(from, chosen_ver)
                && let Some(maps) = source.config.implicit_maps.as_ref()
            {
                for w in &maps.within {
                    if let Some(map) = self.within_map(source, &w.key, &w.property)
                        && !out.iter().any(|m| m.url == map.url)
                    {
                        out.push(map);
                    }
                }
            }
        } else {
            // Between two different systems: source version picks source's edition, and
            // target version (`targetSystem = system|version`) picks target's edition (#545).
            for (system, version, other, into) in [
                (from, from_version, to, false),
                (to, to_version, from, true),
            ] {
                let Some(source) = resolve_edition(system, version) else {
                    continue;
                };
                if into
                    && source.config.reading.implicit_maps.forward_only
                    && source.config.implicit_maps.as_ref().is_none_or(|m| m.used.is_none())
                {
                    continue;
                }
                let Some(map) = self.edition_map(source, other) else {
                    continue;
                };
                if !out.iter().any(|m| m.url == map.url) {
                    out.push(map);
                }
            }

            // Cross-system `through` maps hosted by a third code system (e.g. OMOP bridging
            // ICD-10-CM -> SNOMED CT): ask the default (non-named-only) edition of each system
            // that declares `implicitMaps.through`.
            let mut seen_systems: HashSet<&str> = HashSet::new();
            for source in self.catalog.editions.iter() {
                if source.named_only {
                    continue;
                }
                let sys = field(&source.meta, "url");
                if sys == from || sys == to || !seen_systems.insert(sys) {
                    continue;
                }
                let Some(default_source) = self.source(sys, None) else {
                    continue;
                };
                let Some(maps) = default_source.config.implicit_maps.as_ref() else {
                    continue;
                };
                if maps.through.is_none() {
                    continue;
                }
                if let (Some((_, from_key)), Some((_, to_key))) = (
                    maps.maps.iter().find(|(s, _)| s == from),
                    maps.maps.iter().find(|(s, _)| s == to),
                ) && let Some(map) =
                    self.through_map(default_source, from, from_key, to, to_key)
                    && !out.iter().any(|m| m.url == map.url)
                {
                    out.push(map);
                }
            }
        }

        self.identifier_maps(from, from_version, to, to_version, &mut out);
        self.edition_translation_maps(from, from_version, to, to_version, &mut out);
        out
    }

    /// The map from a SNOMED CT edition the request names with its version to the edition
    /// the target names (`system|edition URI[/version/date]`), when the first depends on
    /// it (FHIRsmith `findImplicitConceptMaps`, `editionTranslationMap`). Its URL has the
    /// source edition's full version, whatever the request said.
    fn edition_translation_maps<'a>(
        &'a self,
        from: &str,
        from_version: Option<&str>,
        to: &str,
        to_version: Option<&str>,
        out: &mut Vec<EditionMap<'a>>,
    ) {
        if from != SCT || to != SCT {
            return;
        }
        let (Some(version), Some(target)) = (from_version, to_version) else {
            return;
        };
        let Some(source) = self
            .version(SCT, Some(version))
            .ok()
            .and_then(|v| self.specialized(SCT, Some(&v)))
            .filter(|source| Self::is_my_edition(source, version))
        else {
            return;
        };
        if let Some(map) = self.edition_translation_map(source, target)
            && !out.iter().any(|m| m.url == map.url)
        {
            out.push(map);
        }
    }

    fn edition_translation_map<'a>(
        &self,
        source: &'a Source,
        target: &str,
    ) -> Option<EditionMap<'a>> {
        let dependency = self
            .edition(source)
            .ok()?
            .edition_dependency(target, |module, date| {
                self.catalog.holds_snomed_release(module, date)
            })
            .ok()??;
        Some(EditionMap {
            source,
            url: format!(
                "{}?fhir_cm=edition/{}",
                field(&source.meta, "version"),
                dependency.module
            ),
            versioned: false,
            kind: MapKind::EditionTranslation { target: dependency },
        })
    }

    /// The implicit map with this URL (and optional version, the edition's): handles
    /// `maps` (`{base}{used?}{key}`), `within` (`{base}{key}`), `through`
    /// (`{base}{from}-{through}-{to}`), and SNOMED identifier/edition maps.
    pub(crate) fn edition_map_by_url(
        &self,
        url: &str,
        version: Option<&str>,
    ) -> Option<EditionMap<'_>> {
        if let Some(map) = self.identifier_map_by_url(url, version) {
            return Some(map);
        }
        let mut found = self.catalog.editions.iter().filter_map(|source| {
            if version.is_none() && source.named_only {
                return None;
            }
            if version.is_some_and(|v| field(&source.meta, "version") != v) {
                return None;
            }
            let maps = source.config.implicit_maps.as_ref()?;
            let tail = url.strip_prefix(maps.base.as_str())?;
            // 1. Direct `maps` (`{base}{used?}{key}`)
            let used_prefix = maps.used.as_deref().unwrap_or("");
            if let Some(key) = tail.strip_prefix(used_prefix)
                && let Some((other, _)) = maps.maps.iter().find(|(_, k)| k == key)
            {
                return self.edition_map(source, other);
            }
            // 2. `within` (`{base}{w.key}`)
            if let Some(w) = maps.within.iter().find(|w| w.key == tail) {
                return self.within_map(source, &w.key, &w.property);
            }
            // 3. `through` (`{base}{from_key}-{through.key}-{to_key}`)
            if let Some(through) = maps.through.as_ref() {
                let sep = format!("-{}-", through.key);
                for (from_sys, from_key) in &maps.maps {
                    let Some(after_from) = tail
                        .strip_prefix(from_key.as_str())
                        .and_then(|s| s.strip_prefix(&sep))
                    else {
                        continue;
                    };
                    if let Some((to_sys, to_key)) = maps
                        .maps
                        .iter()
                        .find(|(s, k)| s != from_sys && k == after_from)
                    {
                        return self.through_map(source, from_sys, from_key, to_sys, to_key);
                    }
                }
            }
            None
        });
        let first = found.next()?;
        let default = self.system_default(field(&first.source.meta, "url"));
        if default.is_none_or(|d| field(&first.source.meta, "version") == d) {
            return Some(first);
        }
        Some(
            found
                .find(|m| Some(field(&m.source.meta, "version")) == default)
                .unwrap_or(first),
        )
    }

    /// `<edition[/version/date]>?fhir_cm=<module>`: the map of a module's alternate
    /// identifiers, in the edition the URL names (the default edition's version first)
    fn identifier_map_by_url(&self, url: &str, version: Option<&str>) -> Option<EditionMap<'_>> {
        let (base, module) = url.split_once("?fhir_cm=")?;
        let edition = module.strip_prefix("edition/");
        let module = edition.unwrap_or(module);
        if base == SCT || module.is_empty() || !module.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let default = self.system_default(SCT);
        let mut candidates: Vec<&Source> = self
            .catalog
            .editions
            .iter()
            .filter(|s| !(version.is_none() && s.named_only))
            .filter(|s| field(&s.meta, "url") == SCT && Self::is_my_edition(s, base))
            .filter(|s| version.is_none_or(|v| field(&s.meta, "version") == v))
            .collect();
        candidates.sort_by_key(|s| Some(field(&s.meta, "version")) != default);
        candidates.into_iter().find_map(|source| {
            if edition.is_some() {
                return self
                    .edition_translation_map(source, &format!("http://snomed.info/sct/{module}"));
            }
            let (_, schemes) = self
                .identifier_modules(source)
                .into_iter()
                .find(|(m, _)| m == module)?;
            Some(self.identifier_map(source, module, schemes, ""))
        })
    }

    pub(crate) fn edition_map_translations(
        &self,
        map: &EditionMap,
        system: &str,
        code: &str,
        reverse: bool,
    ) -> Result<Vec<crate::edition::Translation>, TxError> {
        let edition = self.edition(map.source)?;
        match &map.kind {
            MapKind::EditionTranslation { target } => {
                if reverse || system != SCT {
                    return Ok(vec![]);
                }
                edition
                    .edition_translations(target, code)
                    .map_err(TxError::from)
            }
            MapKind::Identifier { other, schemes } => edition
                .identifier_translations(
                    schemes,
                    system,
                    code,
                    (!other.is_empty()).then_some(other.as_str()),
                )
                .map_err(TxError::from),
            MapKind::Within { property } => {
                if reverse || system != edition.system {
                    return Ok(vec![]);
                }
                edition
                    .within_translations(property, code)
                    .map_err(TxError::from)
            }
            MapKind::Through { from, to, property } => {
                if reverse || system != from {
                    return Ok(vec![]);
                }
                edition
                    .through_translations(from, code, property, to)
                    .map_err(TxError::from)
            }
            MapKind::External { other, .. } => edition
                .map_translations(other, system, code)
                .map_err(TxError::from),
        }
    }
}
