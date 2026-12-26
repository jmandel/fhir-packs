//! Building a catalog: opening editions and naming them, indexing the installed
//! resources, installing the bundled tables, THO precedence, binding a release's
//! resources to the shared editions, start-up settings, and the cache of indexes of
//! uploaded resources.
use super::*;

fn install_finite_providers(installed: &mut Bindings) {
    for builtin in BUILTINS.iter() {
        let matches_system = |r: &Indexed| {
            r.resource["resourceType"] == "CodeSystem"
                && r.resource["url"] == builtin.resource["url"]
                && r.resource["supplements"].is_null()
        };
        let executable = |r: &Indexed| {
            matches!(
                field(&r.resource, "content"),
                "complete" | "fragment" | "example"
            )
        };
        // A metadata-only declaration for this very release cannot supply its concepts.
        installed.retain(|r| {
            !(matches_system(r)
                && r.resource["version"] == builtin.resource["version"]
                && r.resource["content"] == "not-present")
        });
        // Where FHIRsmith's internal provider answers first (tx/provider.js
        // getCodeSystemProvider asks the factories before the code system resources), the
        // table is the last release supplied, so it is what a reference resolves to; the
        // package's copy stays listed by a search, as in FHIRsmith.
        if crate::finite::provider_wins(field(&builtin.resource, "url")) {
            installed.push(Arc::clone(builtin));
            continue;
        }
        if installed.iter().any(|r| {
            matches_system(r)
                && executable(r)
                && r.resource["version"] == builtin.resource["version"]
        }) {
            continue;
        }
        // Normal unpinned CodeSystem resolution prefers the last supplied release.
        // Keep explicit executable editions ahead in that preference order.
        if let Some(i) = installed
            .iter()
            .position(|r| matches_system(r) && executable(r))
        {
            installed.insert(i, Arc::clone(builtin));
        } else {
            installed.push(Arc::clone(builtin));
        }
    }
}

/// The least an upload index is counted as: an index of a small resource holds a few KB
/// (a bound in bytes would otherwise keep any number of small ones).
const UPLOAD_ENTRY_BYTES: usize = 8 * 1024;

/// What an upload index is counted as: what it holds (`Indexed::held_bytes`), which grows as
/// requests build its name index, its walk and its facts.
fn counted(index: &Indexed) -> usize {
    index.held_bytes().max(UPLOAD_ENTRY_BYTES)
}

impl Uploads {
    /// The index stored under `key`, made the most recently used, counted again.
    fn touch(&mut self, key: &DigestKey) -> Option<Arc<Indexed>> {
        let countings = &mut self.countings;
        self.entries
            .touch_and_recount(key, |idx| {
                *countings += 1;
                counted(idx)
            })
            .cloned()
    }
    /// `recount` once a quarter as many indexes as are kept have been stored since the last
    /// (an index is counted again when it is used, `touch`; this catches what grew after):
    /// a few countings per index stored, however many are kept.
    fn recount_now_and_then(&mut self) {
        self.since_recount += 1;
        if self.since_recount * 4 >= self.entries.len() {
            self.recount();
        }
    }
    /// Count every index again (each grows as requests use it).
    fn recount(&mut self) {
        self.since_recount = 0;
        let countings = &mut self.countings;
        self.entries.recount_all(|_, idx| {
            *countings += 1;
            counted(idx)
        });
    }
    /// The least recently used indexes taken out until no more than `limit` bytes are kept.
    fn fit(&mut self, limit: usize) -> Vec<Arc<Indexed>> {
        let mut evicted = Vec::new();
        self.entries.fit_evicting(limit, &mut evicted);
        evicted
    }
    fn insert(&mut self, key: DigestKey, size: usize, index: Arc<Indexed>) {
        let _ = self.entries.insert(key, index, size);
    }
}

pub(super) fn is_core_package(index: &Indexed) -> bool {
    matches!(
        index.source_package.as_deref(),
        Some(
            "hl7.fhir.core"
                | "hl7.fhir.r2.core"
                | "hl7.fhir.r2b.core"
                | "hl7.fhir.r3.core"
                | "hl7.fhir.r4.core"
                | "hl7.fhir.r4b.core"
                | "hl7.fhir.r5.core"
                | "hl7.fhir.r6.core"
        )
    )
}
/// THO precedence, as FHIRsmith applies it (tx/provider.js addCodeSystem and
/// applyTHOPrecedence, tx/library/tho-precedence.js): content that moved from the FHIR
/// core packages to terminology.hl7.org had its versions reset there (4.0.1 in
/// hl7.fhir.r4.core, 1.0.1 in hl7.terminology), so version order cannot choose between
/// the two copies. A core package resource whose URL an `hl7.terminology*` package also
/// provides is never what an unversioned reference gets. It stays available to a
/// reference that names its version, unless THO provides that version itself.
fn yields_to_tho(installed: &Bindings, by_canonical: &CanonicalIndex) -> HashSet<usize> {
    by_canonical
        .values()
        .filter(|indices| indices.iter().any(|&i| is_tho_package(&installed[i])))
        .flatten()
        .filter(|&&i| is_core_package(&installed[i]))
        .map(|&i| Arc::as_ptr(&installed[i]) as usize)
        .collect()
}

/// The urls of the installed ValueSets that need a costly set evaluation: their own
/// compose (`costly_compose`), or that of a value set they import, at any depth.
fn costly_value_sets(
    installed: &Bindings,
    by_type: &HashMap<String, Vec<usize>>,
) -> HashSet<String> {
    let mut costly = HashSet::new();
    let mut importers = vec![];
    for &i in by_type.get("ValueSet").into_iter().flatten() {
        let vs = &installed[i];
        let url = field(&vs.resource, "url");
        if url.is_empty() {
            continue;
        }
        if vs.costly_compose {
            costly.insert(url.to_owned());
            continue;
        }
        let imports: Vec<&str> = vs.compose_imports.iter().map(String::as_str).collect();
        if !imports.is_empty() {
            importers.push((url, imports));
        }
    }
    let mut grew = true;
    while grew {
        grew = false;
        for (url, imports) in &importers {
            if !costly.contains(*url) && imports.iter().any(|i| costly.contains(*i)) {
                costly.insert((*url).to_owned());
                grew = true;
            }
        }
    }
    costly
}

/// The calling thread at the lowest scheduling priority (Linux: nice applies per thread),
/// so that a warm-up started beside the server's requests yields to them.
pub(crate) fn lowest_priority() {
    #[cfg(target_os = "linux")]
    {
        let _ = rustix::process::setpriority_process(None, 19);
    }
}

impl Catalog {
    /// Read, on a thread of its own, what the code systems in package stores keep in memory
    /// (codes, hierarchy: `Indexed::warm`), so that the first request to each does not wait
    /// for it. Returns at once; a request that comes first reads it itself.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn warm_package_stores(catalogs: Vec<std::sync::Arc<Catalog>>) {
        // RxNorm's name postings (its text search), on a thread of their own: a reader
        // leased before they are made makes them itself
        if let Some(catalog) = catalogs.first() {
            for (n, source) in catalog.editions.iter().enumerate() {
                if !source
                    .config
                    .reading
                    .search
                    .as_ref()
                    .is_some_and(|s| s.candidates.has_literal.is_some())
                {
                    continue;
                }
                let editions = catalog.editions.clone();
                std::thread::spawn(move || {
                    let source = &editions[n];
                    let started = crate::clock::Instant::now();
                    let made = source.open_reader().and_then(|mut e| {
                        e.shared = source.shared.clone();
                        e.rxnorm_name_postings()?;
                        Ok(())
                    });
                    match made {
                        Ok(()) => eprintln!(
                            "RxNorm name postings ready in {:.2} s",
                            started.elapsed().as_secs_f64()
                        ),
                        Err(e) => eprintln!("{}: {e}", source.path.display()),
                    }
                });
            }
        }
        // On a thread of its own, at the lowest priority (every catalog shares the edition
        // sources of the first): each catalog's first reader of each edition is opened there
        // and left idle in its pool (opening one reads the edition's schema and settings: ~2.5 ms, which the
        // first request to each edition of each endpoint paid), with its common statements
        // prepared (`Edition::prepare_common`).
        if let Some(catalog) = catalogs.first()
            && !catalog.editions.is_empty()
        {
            let editions = catalog.editions.clone();
            let pools = catalogs.clone();
            std::thread::spawn(move || {
                lowest_priority();
                for catalog in &pools {
                    for source in catalog.editions.iter() {
                        // (a reader a request holds now is no reason to open another)
                        if catalog.readers.has_idle_or_used(&source.path) {
                            continue;
                        }
                        match catalog.readers.take(source) {
                            Ok(reader) => reader.prepare_common(),
                            Err(e) => eprintln!("{}: {e}", source.path.display()),
                        }
                    }
                }
                // LOINC's English names that a text search reads (`Edition::search_names_in`;
                // ~0.4 s and 3 MB an edition)
                let started = crate::clock::Instant::now();
                let mut made = 0;
                for source in editions.iter() {
                    match source.shared.language_names.make("en") {
                        Ok(here) => made += usize::from(here),
                        Err(e) => eprintln!("{}: {e}", source.path.display()),
                    }
                }
                if made > 0 {
                    eprintln!(
                        "LOINC English search names of {made} editions ready in {:.2} s",
                        started.elapsed().as_secs_f64()
                    );
                }
            });
        }
        // The ids of each catalog's installed value sets (a code validated against a system
        // that names one is told so) and its ValueSet REST table: on a thread of its own; a
        // request that comes first makes them itself.
        let id_sets = catalogs.clone();
        std::thread::spawn(move || {
            lowest_priority();
            for catalog in &id_sets {
                catalog.installed_value_set_ids();
                catalog.rest_table("ValueSet");
            }
        });
        let stored: Vec<Arc<Indexed>> = catalogs
            .iter()
            .flat_map(|c| c.installed.iter())
            .filter(|r| r.stored.as_ref().is_some_and(|s| s.worth_warming()))
            .cloned()
            .collect();
        if stored.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            lowest_priority();
            let started = crate::clock::Instant::now();
            let mut seen = HashSet::new();
            for r in &stored {
                if seen.insert(Arc::as_ptr(r) as usize) {
                    r.warm();
                }
            }
            eprintln!(
                "Package store: {} code systems ready in {:.2} s",
                seen.len(),
                started.elapsed().as_secs_f64()
            );
        });
    }
    /// The ids of the installed value sets, made on first use (`warm_package_stores` makes
    /// them on a thread of their own after start).
    pub(crate) fn installed_value_set_ids(&self) -> &HashSet<String> {
        self.value_set_ids.get_or_init(|| {
            let ids = self.by_type.get("ValueSet").into_iter().flatten();
            ids.map(|&i| crate::field(&self.installed[i].resource, "id").to_owned())
                .collect()
        })
    }
    /// A request's HTTP language header with the entries FHIRsmith cannot read left out, if
    /// it has any (see `Registries::readable_http_languages`).
    pub fn readable_http_languages(&self, header: &str) -> Option<String> {
        self.registries.readable_http_languages(header)
    }

    /// Whether the installed ValueSet at `url` (any version) needs a costly set evaluation,
    /// in its compose or an imported one's (`costly_compose`). Known at load, so a request
    /// can be classed by it before it takes a worker.
    pub fn costly_value_set(&self, url: &str) -> bool {
        self.costly_value_sets.contains(split_url(url, None).0)
    }
    pub fn load(paths: Vec<PathBuf>, resources: Vec<Value>) -> Result<Self, TxError> {
        Self::load_with_indexes(paths, resources, None)
    }
    pub fn load_with_indexes(
        paths: Vec<PathBuf>,
        resources: Vec<Value>,
        dir: Option<&Path>,
    ) -> Result<Self, TxError> {
        Self::load_editions(
            paths
                .into_iter()
                .map(|p| (p, EditionOverrides::default()))
                .collect(),
            resources,
            dir,
        )
    }

    /// Load editions, each with what the manifest assigns it, if anything
    /// ([`EditionOverrides`]). The id an edition is listed and read under is, in order:
    /// the manifest's, the edition's `catalogId`, the one FHIRsmith's provider for its
    /// kind uses, else a digest of its system and version.
    pub fn load_editions(
        paths: Vec<(PathBuf, EditionOverrides)>,
        resources: Vec<Value>,
        dir: Option<&Path>,
    ) -> Result<Self, TxError> {
        // Each file is opened on a thread of its own (what an open reads: the file's
        // catalog and orders), then taken in order. RxNorm's name postings are made after
        // start (`warm_package_stores`).
        #[cfg(target_arch = "wasm32")]
        let opened: Vec<Result<_, crate::edition::EditionError>> = paths
            .iter()
            .map(|(path, _)| {
                let e = Edition::open(path)?;
                let urls = e.stored_value_set_urls()?;
                Ok((e, urls))
            })
            .collect();
        #[cfg(not(target_arch = "wasm32"))]
        let opened: Vec<Result<(Edition, Vec<String>), crate::edition::EditionError>> =
            std::thread::scope(|scope| {
                let workers: Vec<_> = paths
                    .iter()
                    .map(|(path, _)| {
                        scope.spawn(move || {
                            let e = Edition::open(path)?;
                            let urls = e.stored_value_set_urls()?;
                            Ok((e, urls))
                        })
                    })
                    .collect();
                workers
                    .into_iter()
                    .map(|w| w.join().expect("an edition opening thread panicked"))
                    .collect()
            });
        let sources = paths
            .into_iter()
            .zip(opened)
            .map(|((path, overrides), result)| {
                let (edition, urls) = result.map_err(|e| err(e.to_string()))?;
                Ok((path, overrides, edition.into_template(), urls))
            });
        Self::from_templates(sources, resources, dir)
    }

    /// The pack runner binds only built-in preparations matching the entire
    /// signed descriptor. A new edition still uses the native open path.
    pub fn load_pack(paths: Vec<(PathBuf, Option<Vec<u8>>)>) -> Result<Self, TxError> {
        let sources = paths.into_iter().map(|(path, prepared)| {
            let (template, urls) = if let Some(bytes) = prepared {
                Edition::prepared_template(&bytes, &path).map_err(|e| err(e.to_string()))?
            } else {
                let edition = Edition::open(&path).map_err(|e| err(e.to_string()))?;
                let urls = edition
                    .stored_value_set_urls()
                    .map_err(|e| err(e.to_string()))?;
                (edition.into_template(), urls)
            };
            Ok((path, EditionOverrides::default(), template, urls))
        });
        Self::from_templates(sources, vec![], None)
    }

    fn from_templates(
        sources: impl Iterator<
            Item = Result<
                (
                    PathBuf,
                    EditionOverrides,
                    crate::edition::EditionTemplate,
                    Vec<String>,
                ),
                TxError,
            >,
        >,
        resources: Vec<Value>,
        dir: Option<&Path>,
    ) -> Result<Self, TxError> {
        let mut editions = vec![];
        let mut stored_valuesets: HashMap<String, Vec<usize>> = HashMap::new();
        let mut seen = HashSet::new();
        for source in sources {
            let (path, overrides, e, stored_urls) = source?;
            let EditionOverrides {
                id: assigned,
                name: assigned_name,
                lookup_name: assigned_lookup_name,
                named_only,
            } = overrides;

            if !seen.insert((e.system.clone(), e.version.clone())) {
                return Err(err(format!("Duplicate edition {}|{}", e.system, e.version)));
            }
            for url in stored_urls {
                stored_valuesets
                    .entry(url)
                    .or_default()
                    .push(editions.len());
            }
            let id = match assigned {
                Some(id) if !rest::valid_id(&id) => {
                    return Err(err(format!(
                        "{}: invalid edition id '{id}'",
                        path.display()
                    )));
                }
                Some(id) => id,
                None => e.config.catalog_id.clone().unwrap_or_default(),
            };
            let id = if !rest::valid_id(&id) {
                let hash = Sha256::digest(format!("{}|{}", e.system, e.version));
                format!("x-edition-{:.32}", format!("{hash:x}"))
            } else {
                id
            };
            let mut config = (*e.config).clone();
            if let Some(default) = assigned_lookup_name {
                config.lookup_name = Some(crate::edition::LookupName {
                    default,
                    by_language: vec![],
                });
            } else if assigned_name.is_some() && config.lookup_name.is_none() {
                // The resource is renamed; `$lookup` keeps the edition's name.
                config.lookup_name = Some(crate::edition::LookupName {
                    default: e.name.clone(),
                    by_language: vec![],
                });
            }
            let name = assigned_name
                .as_deref()
                .or(config.resource_name.as_deref())
                .unwrap_or(&e.name);
            let mut meta = provider_metadata(&id, &e.system, &e.version, name);
            if let Some(extension) = &config.resource_extension {
                meta["extension"] = extension.clone();
            } else if e.system == "http://snomed.info/sct" && !e.version.is_empty() {
                meta["extension"] = json!([{
                    "url": "http://hl7.org/fhir/StructureDefinition/web-source",
                    "valueUrl": e.version
                }]);
            }
            // (names kept per language, a speed path of a search whose names are displays
            // and items: `search.names.display`)
            let shared = crate::edition::EditionShared::new(
                config
                    .reading
                    .search
                    .as_ref()
                    .is_some_and(|s| s.names.display.is_some())
                    .then(|| path.clone()),
            );
            let text_languages = e.languages();
            let template = Arc::new(e);
            editions.push(Source {
                shared,
                template,
                path,
                text_languages,
                meta,
                config,
                named_only,
            });
        }
        let installed = resources
            .into_iter()
            .map(|r| Indexed::installed(r, dir).map(Arc::new))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self::from_bindings(
            installed,
            editions.into(),
            Arc::new(stored_valuesets),
            HashMap::new(),
        ))
    }

    /// Pin canonical-filter enumeration independently of the release resource bindings.
    pub fn with_ucum_common_enumeration(mut self, inventory: &Value) -> Result<Self, TxError> {
        if inventory["resourceType"] != "ValueSet" || inventory["url"] != UCUM_COMMON {
            return Err(err(format!(
                "UCUM filter inventory must be a ValueSet with URL {UCUM_COMMON}"
            )));
        }
        let codes = listed_codes(inventory, UCUM);
        if codes.is_empty() {
            return Err(err(format!(
                "UCUM filter inventory {UCUM_COMMON} has no codes"
            )));
        }
        self.ucum_enumeration = Some(codes.into());
        self.ucum_canonical = Arc::default();
        Ok(self)
    }

    /// Reuse immutable clinical editions and registries with a separate FHIR package view.
    pub fn bind_resources(&self, installed: Vec<Arc<Indexed>>) -> Self {
        self.bind_resources_in_id_spaces(installed.into_iter().map(|r| (r, None)).collect())
    }

    /// Bind resources, each with the id space of the source it was loaded from. A
    /// resource in a space is read and listed as `<space>-<id>`, as FHIRsmith does
    /// (tx/library.js assignIds); one without keeps its own id.
    pub fn bind_resources_in_id_spaces(
        &self,
        installed: Vec<(Arc<Indexed>, Option<IdSpace>)>,
    ) -> Self {
        let id_spaces = installed
            .iter()
            .filter_map(|(r, space)| Some((Arc::as_ptr(r) as usize, space.clone()?)))
            .collect();
        let mut catalog = Self::from_bindings(
            installed.into_iter().map(|(r, _)| r).collect(),
            self.editions.clone(),
            self.stored_valuesets.clone(),
            id_spaces,
        );
        catalog.readers = self.readers.clone();
        catalog.registries = self.registries.clone();
        catalog.ucum_enumeration = self.ucum_enumeration.clone();
        catalog.ucum_canonical = self.ucum_canonical.clone();
        catalog.hgvs = self.hgvs.clone();
        catalog.ecosystem = self.ecosystem.clone();
        catalog.ocl = self.ocl.clone();
        catalog.special_code_systems = self.special_code_systems.clone();
        catalog.administrator_email = self.administrator_email.clone();
        catalog
    }

    fn from_bindings(
        mut installed: Bindings,
        editions: Arc<[Source]>,
        stored_valuesets: Arc<HashMap<String, Vec<usize>>>,
        id_spaces: HashMap<usize, IdSpace>,
    ) -> Self {
        install_finite_providers(&mut installed);
        let mut by_canonical = CanonicalIndex::default();
        let mut by_target: HashMap<_, Vec<usize>> = HashMap::new();
        let mut by_type: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, x) in installed.iter().enumerate() {
            let kind = field(&x.resource, "resourceType");
            let url = field(&x.resource, "url");
            by_type.entry(kind.to_owned()).or_default().push(i);
            by_canonical
                .entry(CanonicalKey(kind.to_owned(), url.to_owned()))
                .or_default()
                .push(i);
            if let Some(target) = x.resource["supplements"].as_str() {
                by_target
                    .entry(
                        if split_url(target, None).0.starts_with(&format!("{SCT}/")) {
                            SCT.to_owned()
                        } else {
                            split_url(target, None).0.to_owned()
                        },
                    )
                    .or_default()
                    .push(i);
            }
        }
        let yields_to_tho = yields_to_tho(&installed, &by_canonical);
        let costly_value_sets = costly_value_sets(&installed, &by_type);
        let rest = rest::tables(&installed, &editions, &yields_to_tho, &id_spaces);
        let of_space = |wanted: fn(&IdSpace) -> bool| -> HashSet<usize> {
            id_spaces
                .iter()
                .filter(|(_, space)| wanted(space))
                .map(|(address, _)| *address)
                .collect()
        };
        let vsac = of_space(|space| space.vsac);
        let core = of_space(|space| &*space.space == "core");
        // tx/provider.js findValueSet / findConceptMap ask the providers in turn: the core
        // package, a VSAC snapshot, then the sources in the order they load
        let mut first_of_space: HashMap<&str, usize> = HashMap::new();
        let mut provider_rank = HashMap::new();
        for (i, r) in installed.iter().enumerate() {
            let address = Arc::as_ptr(r) as usize;
            if let Some(space) = id_spaces.get(&address) {
                let rank = if &*space.space == "core" {
                    0
                } else if space.vsac {
                    1
                } else {
                    2 + *first_of_space.entry(&space.space).or_insert(i)
                };
                provider_rank.insert(address, rank);
            }
        }
        let concept_maps = concept_maps::MapIndex::new(&installed);
        let mut editions_by_url: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, e) in editions.iter().enumerate() {
            if let Some(url) = e.meta["url"].as_str() {
                editions_by_url.entry(url.to_owned()).or_default().push(i);
            }
        }
        Self {
            readers: Arc::default(),
            rest,
            rest_value_sets: OnceLock::new(),
            rest_id_spaces: id_spaces,
            editions,
            editions_by_url,
            stored_valuesets,
            listed_index: Mutex::new(crate::cache::ByteBoundedLru::new(
                LISTED_INDEX_MAX_ENTRIES,
                LISTED_INDEX_MAX_ORDINALS,
            )),
            installed,
            by_canonical,
            yields_to_tho,
            vsac,
            core,
            provider_rank,
            by_type,
            value_set_ids: OnceLock::new(),
            costly_value_sets,
            concept_maps,
            by_target,
            global_supplements: HashSet::new(),
            code_system_defaults: HashMap::new(),
            pack_routes: None,
            fallback: None,
            registries: Arc::default(),
            ucum_enumeration: None,
            ucum_canonical: Arc::default(),
            hgvs: None,
            ecosystem: None,
            ocl: None,
            uploads: Mutex::default(),
            upload_cache_bytes: 256 * 1024 * 1024,
            special_code_systems: HashSet::new(),
            administrator_email: None,
        }
    }
    /// Configure additional special CodeSystem URLs that clients may not upload inline
    /// (FHIRsmith `modules.tx.specialCodeSystems`, `05a916c9`). Any `|version` suffix is stripped.
    pub fn with_special_code_systems(mut self, urls: &[String]) -> Result<Self, TxError> {
        let mut set = HashSet::with_capacity(urls.len());
        for raw in urls {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(err(
                    "special_code_systems entries must be non-empty code system URLs".into(),
                ));
            }
            let base = trimmed.split('|').next().unwrap_or("");
            if base.is_empty() {
                return Err(err(format!(
                    "special_code_systems entry {raw:?} has an empty URL before '|'"
                )));
            }
            set.insert(base.to_owned());
        }
        self.special_code_systems = set;
        Ok(self)
    }
    /// Configure the server administrator email reported in `TX_SPECIAL_CODE_SYSTEM_SENT`.
    pub fn with_administrator_email(mut self, email: Option<String>) -> Self {
        self.administrator_email = email.filter(|s| !s.trim().is_empty());
        self
    }
    fn default_is_installed(&self, system: &str, version: &str) -> bool {
        let loaded_resource = self
            .by_canonical
            .get(&CanonicalKey("CodeSystem", system))
            .is_some_and(|indices| {
                indices.iter().any(|i| {
                    let resource = &self.installed[*i].resource;
                    field(resource, "version") == version && !resource["supplements"].is_string()
                })
            });
        let loaded_edition = self.editions.iter().any(|edition| {
            field(&edition.meta, "url") == system && field(&edition.meta, "version") == version
        });
        loaded_resource
            || loaded_edition
            || self
                .fallback
                .as_ref()
                .is_some_and(|f| f.has_code_system(system, version))
            || (procedural(system) && proc_version(system) == version)
    }
    pub fn with_code_system_defaults(
        mut self,
        defaults: &HashMap<String, String>,
    ) -> Result<Self, TxError> {
        for (system, version) in defaults {
            if !self.default_is_installed(system, version) {
                return Err(err(format!(
                    "CodeSystem default {system}|{version} is not installed"
                )));
            }
        }
        self.code_system_defaults = defaults.clone();
        Ok(self)
    }
    /// Apply every entry of `defaults` that is installed in this catalog (editions, procedural
    /// systems, or resources). Used for releases whose own `*_resources` list is empty so shared
    /// editions (such as SNOMED CT or LOINC) still honor `default_code_system_versions`.
    pub fn with_installed_code_system_defaults(
        mut self,
        defaults: &HashMap<String, String>,
    ) -> Self {
        self.code_system_defaults = defaults
            .iter()
            .filter(|(system, version)| self.default_is_installed(system, version))
            .map(|(system, version)| (system.clone(), version.clone()))
            .collect();
        self
    }
    /// What this server does because FHIRsmith does it (`crate::parity`). The reader pool is
    /// shared by every catalog bound from the same editions, so this is a start-up setting.
    pub fn with_parity(self, parity: crate::parity::Parity) -> Self {
        *self.readers.parity.lock().unwrap() = parity;
        self
    }
    /// `with_parity` with only the profile's expansion order changed.
    pub fn with_fhirsmith_expansion_order(self, on: bool) -> Self {
        let parity = self.parity().with_expansion_order(on);
        self.with_parity(parity)
    }
    /// The parity profile (`with_parity`).
    pub fn parity(&self) -> crate::parity::Parity {
        *self.readers.parity.lock().unwrap()
    }
    /// What `$expand` does with a code a value set names that its code system does not
    /// have (see `View::unknown_code`). Like the expansion order, a start-up setting of
    /// the shared pool.
    pub fn with_errors_for_invalid_codes(self, on: bool) -> Self {
        self.readers
            .errors_for_invalid_codes
            .store(on, std::sync::atomic::Ordering::Relaxed);
        self
    }
    /// Per-ECL evaluation time limit in seconds (`0`: disabled).
    pub fn with_ecl_time_limit_seconds(self, seconds: u64) -> Self {
        self.readers.ecl_time_limit_ms.store(
            seconds.saturating_mul(1000),
            std::sync::atomic::Ordering::Relaxed,
        );
        self
    }
    /// Keep up to `count` idle readers of each edition: the number of requests that
    /// can run at once. Like the expansion order, a start-up setting of the shared pool.
    pub fn with_idle_readers(self, count: usize) -> Self {
        self.readers
            .idle_per_edition
            .store(count, std::sync::atomic::Ordering::Relaxed);
        self
    }
    pub fn with_upload_cache_bytes(mut self, bytes: usize) -> Self {
        self.upload_cache_bytes = bytes;
        self
    }
    pub fn with_global_supplements(mut self, canonicals: &[String]) -> Result<Self, TxError> {
        for canonical in canonicals {
            let (url, version) = split_url(canonical, None);
            if !self.installed.iter().any(|x| {
                x.resource["url"] == url
                    && x.resource["supplements"].is_string()
                    && version.is_none_or(|v| x.resource["version"] == v)
            }) {
                return Err(err(format!(
                    "Global supplement missing from installed resources: {canonical}"
                )));
            }
        }
        self.global_supplements = canonicals.iter().cloned().collect();
        Ok(self)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_hgvs_endpoint(self, url: Option<&str>) -> Result<Self, TxError> {
        self.with_hgvs_endpoint_limited(url, hgvs::Limits::default())
    }
    /// `with_hgvs_endpoint`, its calls held to `limits` (`hgvs::Limits`).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_hgvs_endpoint_limited(
        mut self,
        url: Option<&str>,
        limits: hgvs::Limits,
    ) -> Result<Self, TxError> {
        self.hgvs = url
            .map(|url| hgvs::Service::with_limits(url, limits))
            .transpose()?
            .map(Arc::new);
        Ok(self)
    }
    /// Configure remote / virtual ecosystem provider resolution (`crate::ecosystem`).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_ecosystem(mut self, config: Option<&ecosystem::Config>) -> Result<Self, TxError> {
        self.ecosystem = match config {
            Some(cfg) if cfg.enabled => Some(Arc::new(EcosystemResolver::new(cfg.clone())?)),
            _ => None,
        };
        Ok(self)
    }
    /// Attach a pre-constructed `EcosystemResolver` (useful for tests sharing one resolver).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_ecosystem_resolver(mut self, resolver: Option<Arc<EcosystemResolver>>) -> Self {
        self.ecosystem = resolver;
        self
    }
    /// Configure Open Concept Lab (OCL) provider integration (`crate::ocl`).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_ocl(mut self, config: Option<&ocl::Config>) -> Result<Self, TxError> {
        self.ocl = match config {
            Some(cfg) if cfg.enabled => Some(Arc::new(OclProvider::new(cfg.clone())?)),
            _ => None,
        };
        Ok(self)
    }
    /// Attach a pre-constructed `OclProvider` (useful for tests sharing one provider).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_ocl_provider(mut self, provider: Option<Arc<OclProvider>>) -> Self {
        self.ocl = provider;
        self
    }
    /// Makes this catalog's language registry the one language tags are matched by where no
    /// catalog is at hand (`procedural::language_tag`); the server's, once per process.
    pub fn register_language_registry(&self) {
        crate::procedural::set_language_registry(&self.registries);
    }
    pub fn with_registry_files(
        mut self,
        language: Option<&Path>,
        mime: Option<&Path>,
        ucum: Option<&Path>,
    ) -> Result<Self, TxError> {
        Arc::make_mut(&mut self.registries).load(language, mime, ucum)?;
        Ok(self)
    }
    /// Switches and counters for every stored-answer layer of this process.
    /// Catalogs bound from one native catalog share the same instance.
    pub fn reuse(&self) -> &Arc<crate::reuse::Reuse> {
        &self.readers.reuse
    }
    /// The index of a resource a session holds, by the digest the session recorded. A session's
    /// uploads are its state, as an edition's indexes are the catalog's: kept whatever the
    /// upload_index switch says (that switch is for resources recognised when sent again).
    pub fn session_index(&self, key: [u8; 32]) -> Option<Arc<Indexed>> {
        let mut uploads = self.uploads.lock().unwrap_or_else(|e| e.into_inner());
        let found = uploads.touch(&key);
        self.evict_over(uploads, self.upload_cache_bytes);
        found
    }
    pub fn cached_index(&self, key: [u8; 32]) -> Option<Arc<Indexed>> {
        let hit = self.uncounted_index(key)?;
        self.readers.reuse.upload_index.hit();
        Some(hit)
    }
    /// `cached_index`, not counted as a hit (`count_index_hits` counts it once it is used).
    pub fn uncounted_index(&self, key: [u8; 32]) -> Option<Arc<Indexed>> {
        if !self.readers.reuse.upload_index.is_enabled() || crate::trace::cold() {
            return None;
        }
        let mut uploads = self.uploads.lock().unwrap_or_else(|e| e.into_inner());
        let found = uploads.touch(&key);
        self.evict_over(uploads, self.upload_cache_bytes);
        found
    }
    /// Evict the least recently used upload indexes past `limit` bytes, freed off the request.
    fn evict_over(&self, mut uploads: std::sync::MutexGuard<'_, Uploads>, limit: usize) {
        let evicted = uploads.fit(limit);
        drop(uploads);
        if !evicted.is_empty() {
            self.readers.reuse.upload_index.evict(evicted.len());
            crate::reclaim::later(evicted);
        }
    }
    /// How many times an upload index has been counted (`Indexed::held_bytes`) by the store,
    /// for a test of the work per index stored.
    #[doc(hidden)]
    pub fn upload_index_countings(&self) -> u64 {
        self.uploads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .countings
    }
    /// The bytes the upload indexes kept hold (`Indexed::held_bytes`), and how many there are.
    pub fn upload_index_bytes(&self) -> (usize, usize) {
        let mut uploads = self.uploads.lock().unwrap_or_else(|e| e.into_inner());
        uploads.recount();
        (uploads.entries.total_bytes(), uploads.entries.len())
    }
    pub fn count_index_hits(&self, hits: usize) {
        for _ in 0..hits {
            self.readers.reuse.upload_index.hit();
        }
    }
    pub fn index(&self, resource: &Value) -> Arc<Indexed> {
        self.index_resource(std::borrow::Cow::Borrowed(resource), None, false)
    }
    /// `index` of a resource its caller gives up (a request's own, taken from its
    /// parameters): indexed as it is, not copied.
    pub fn index_owned(&self, resource: Value) -> Arc<Indexed> {
        self.index_resource(std::borrow::Cow::Owned(resource), None, false)
    }
    /// Bind an owned resource decoded from the exact persisted bytes whose
    /// digest and length were recorded when the session published its binding.
    pub fn index_stored(&self, digest: [u8; 32], bytes: usize, resource: Value) -> Arc<Indexed> {
        self.index_resource(
            std::borrow::Cow::Owned(resource),
            Some((digest, bytes)),
            false,
        )
    }
    /// `index_stored` for a resource a session holds: the index is kept with the upload_index
    /// switch off (`session_index` finds it).
    pub fn index_session(&self, digest: [u8; 32], bytes: usize, resource: Value) -> Arc<Indexed> {
        self.index_resource(
            std::borrow::Cow::Owned(resource),
            Some((digest, bytes)),
            true,
        )
    }
    fn index_resource(
        &self,
        resource: std::borrow::Cow<'_, Value>,
        stored: Option<(DigestKey, usize)>,
        session: bool,
    ) -> Arc<Indexed> {
        let layer = &self.readers.reuse.upload_index;
        if !session && !layer.enabled() {
            return Arc::new(Indexed::upload(resource.into_owned()));
        }
        let (key, _) = stored.unwrap_or_else(|| crate::indexed::json_digest(resource.as_ref()));
        self.build_upload(key, || Indexed::upload(resource.into_owned()))
    }

    pub(super) fn index_flat(&self, flat: crate::json_parse::FlatUpload<'_>) -> Arc<Indexed> {
        match flat.digest {
            Some(key) => self.build_upload(key, || Indexed::upload_flat(flat)),
            None => Arc::new(Indexed::upload_flat(flat)),
        }
    }

    fn build_upload(&self, key: DigestKey, make: impl FnOnce() -> Indexed) -> Arc<Indexed> {
        let layer = &self.readers.reuse.upload_index;
        let build = {
            let mut uploads = self.uploads.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(index) = uploads.touch(&key) {
                layer.hit();
                return index;
            }
            layer.miss();
            uploads.building.entry(key).or_default().clone()
        };
        let index = build
            .get_or_init(|| {
                let index = make();
                index.set_content_digest(key);
                Arc::new(index)
            })
            .clone();
        let mut uploads = self.uploads.lock().unwrap_or_else(|e| e.into_inner());
        if !uploads
            .building
            .get(&key)
            .is_some_and(|owner| Arc::ptr_eq(owner, &build))
        {
            return index;
        }
        uploads.building.remove(&key);
        let size = counted(&index);
        if size <= self.upload_cache_bytes {
            uploads.recount_now_and_then();
            let evicted = uploads.fit(self.upload_cache_bytes - size);
            uploads.insert(key, size, index.clone());
            layer.store();
            drop(uploads);
            // (a large index takes milliseconds to free: not on this request)
            if !evicted.is_empty() {
                layer.evict(evicted.len());
                crate::reclaim::later(evicted);
            }
        }
        index
    }
    pub fn view(self: &Arc<Self>, additional: Vec<Value>, params: &Value) -> View {
        let extra = additional.iter().map(|r| self.index(r)).collect();
        self.view_indexed(extra, params)
    }
    pub fn view_indexed(self: &Arc<Self>, extra: Vec<Arc<Indexed>>, params: &Value) -> View {
        self.view_supplied(extra, Vec::new(), params)
    }
    /// `view_indexed` for parameters with placeholders (`placeholder`): `supplied` the
    /// indexes they name, by number.
    pub fn view_supplied(
        self: &Arc<Self>,
        extra: Vec<Arc<Indexed>>,
        supplied: Vec<Arc<Indexed>>,
        params: &Value,
    ) -> View {
        self.view_supplied_lazy(extra, supplied, None, params, false)
    }

    /// `view_supplied` with an optional pre-built `LazyExtra` layer of deferred request
    /// resources (`params_already_in_lazy`: when true, `params` resource entries were
    /// already merged into `lazy` in exact original parameter order).
    pub fn view_supplied_lazy(
        self: &Arc<Self>,
        extra: Vec<Arc<Indexed>>,
        supplied: Vec<Arc<Indexed>>,
        lazy: Option<Rc<LazyExtra>>,
        params: &Value,
        params_already_in_lazy: bool,
    ) -> View {
        let index = if params_already_in_lazy {
            ParameterIndex::AlreadyIndexed
        } else {
            ParameterIndex::All
        };
        self.view_with_index_policy(extra, supplied, lazy, params, index)
    }

    /// Bind supplied resources while retaining the original parameters for execution.
    pub fn view_with_index_policy(
        self: &Arc<Self>,
        mut extra: Vec<Arc<Indexed>>,
        supplied: Vec<Arc<Indexed>>,
        lazy: Option<Rc<LazyExtra>>,
        params: &Value,
        index: ParameterIndex,
    ) -> View {
        // A code system supplied with the request that is an example or has no concepts is no
        // provider: FHIRsmith asks for complete or fragment content (worker.js findCodeSystem
        // kinds), so the system is as unknown as if it had not been sent.
        // Its version is still listed, as known but unusable (`listed_versions`).
        let mut unindexed_cs = Vec::new();
        extra.retain(|r| {
            let skip = r.resource["resourceType"] == "CodeSystem"
                && matches!(
                    r.resource["content"].as_str(),
                    Some("example" | "not-present")
                );
            if skip && let Some(url) = r.resource["url"].as_str() {
                let entry = (
                    url.to_owned(),
                    field(&r.resource, "version").to_owned(),
                    field(&r.resource, "content").to_owned(),
                );
                if !unindexed_cs.contains(&entry) {
                    unindexed_cs.push(entry);
                }
            }
            !skip
        });
        let lazy_layers = lazy.filter(|l| !l.is_empty()).into_iter().collect();
        View {
            pack_scope: 0,
            catalog: self.clone(),
            extra,
            lazy_layers,
            unindexed_cs,
            supplied: std::rc::Rc::new(supplied),
            requested: vec![],
            langs: vec![],
            langs_quality: vec![],
            implicit_wildcard: false,
            langs_default: false,
            http_languages: None,
            props: vec![],
            all_designations: false,
            designation_selectors: vec![],
            versions: Default::default(),
            version_rules: vec![],
            defer_version_check: false,
            selection_sources: None,
            release: crate::release::Release::R4,
            fact_projection: FactProjection::Full,
            ecosystem_forwarded: false,
            remote: Rc::new(RemoteState::new(self.ocl.is_some())),
            fact_cache: Default::default(),
            layer_cache: Default::default(),
            connections: Default::default(),
            control: None,
        }
        .with_params_inner(params, index)
    }
}

#[cfg(test)]
mod warm_tests {
    use super::*;

    /// The installed value sets' ids are made on a thread after start
    /// (`warm_package_stores`); a request that asks before they are made waits for the set
    /// (`OnceLock::get_or_init`) and is answered as one after: a system that is a value set's
    /// id is reported as one, whichever comes first.
    #[test]
    fn a_request_before_the_value_set_ids_are_made_reads_the_whole_set() {
        use serde_json::{Value, json};
        let value_sets: Vec<Value> = (0..20_000)
            .map(|n| {
                json!({"resourceType":"ValueSet","id":format!("vs-{n}"),
                    "url":format!("urn:test:vs-{n}"),"status":"active",
                    "compose":{"include":[{"system":"urn:test:none"}]}})
            })
            .collect();
        let mut before = 0;
        for round in 0..8 {
            let catalog = Arc::new(Catalog::load(vec![], value_sets.clone()).unwrap());
            assert!(catalog.value_set_ids.get().is_none());
            Catalog::warm_package_stores(vec![catalog.clone()]);
            // (the last value set's id, and one no value set has)
            let named = format!("vs-{}", 19_999 - round);
            let params = |system: &str| {
                json!({"resourceType":"Parameters","parameter":[
                    {"name":"system","valueUri":system},{"name":"code","valueCode":"a"}]})
            };
            before += usize::from(catalog.value_set_ids.get().is_none());
            let p = params(&named);
            let answer = crate::engine::execute(
                &catalog.view(vec![], &p),
                "CodeSystem",
                "validate-code",
                &p,
            )
            .unwrap();
            let text = answer.to_string();
            assert!(
                text.contains(&format!(
                    "The Coding references a value set, not a code system ('{named}')"
                )),
                "{text}"
            );
            let p = params("vs-unknown");
            let answer = crate::engine::execute(
                &catalog.view(vec![], &p),
                "CodeSystem",
                "validate-code",
                &p,
            )
            .unwrap();
            assert!(
                !answer.to_string().contains("references a value set"),
                "{answer}"
            );
            assert_eq!(catalog.installed_value_set_ids().len(), 20_000);
        }
        eprintln!("{before} of 8 requests came before the set was made");
    }

    /// An edition's name languages are its meta `languages`, known once it is loaded (no
    /// scan of its names); the warm-up opens a reader of each edition on its own thread.
    #[test]
    #[ignore = "requires the pinned SNOMED CT Netherlands edition"]
    fn warm_up_reads_each_editions_name_languages() {
        let path = crate::edition::test_fixtures_dir().join("sct-nl-20260930-lo.db");
        let catalog = Arc::new(Catalog::load(vec![path.clone()], vec![]).unwrap());
        let read = &catalog.editions[0].text_languages;
        assert_eq!(
            read,
            &["en", "nl"]
                .map(str::to_owned)
                .into_iter()
                .collect::<HashSet<_>>()
        );
        Catalog::warm_package_stores(vec![catalog.clone()]);
        let started = crate::clock::Instant::now();
        // then a reader of the edition is opened and left idle in the catalog's pool
        while !catalog.readers.has_idle_or_used(&path) {
            assert!(
                started.elapsed().as_secs() < 60,
                "no reader opened in a minute"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let idle = catalog.readers.idle.lock().unwrap()[&path].len();
        assert_eq!(idle, 1);
    }
}

#[cfg(test)]
mod upload_tests {
    use super::*;
    use serde_json::json;

    fn value_set(n: usize, codes: usize) -> Value {
        json!({"resourceType":"ValueSet","url":format!("urn:test:vs{n}"),"status":"active",
            "compose":{"include":[{"system":"urn:test:cs","concept":(0..codes)
                .map(|i| json!({"code":format!("c{i}")})).collect::<Vec<_>>()}]}})
    }

    /// The upload indexes are bounded by their bytes alone: more than 128 small ones are
    /// kept, the least recently used goes first, and one larger than the bound is not kept.
    #[test]
    fn a_sessions_index_is_kept_with_the_upload_index_switch_off() {
        let catalog = Catalog::load(vec![], vec![]).unwrap();
        catalog.reuse().configure("upload_index=off").unwrap();
        let (held, sent) = (value_set(1, 2), value_set(2, 2));
        let ((held_digest, held_bytes), (sent_digest, sent_bytes)) = (
            crate::indexed::json_digest(&held),
            crate::indexed::json_digest(&sent),
        );
        let first = catalog.index_session(held_digest, held_bytes, held.clone());
        let again = catalog.session_index(held_digest).unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        assert!(Arc::ptr_eq(
            &first,
            &catalog.index_session(held_digest, held_bytes, held)
        ));
        // a resource sent with a request is not kept, and the switch still hides what is
        catalog.index_stored(sent_digest, sent_bytes, sent.clone());
        catalog.index(&sent);
        assert!(catalog.session_index(sent_digest).is_none());
        assert!(catalog.cached_index(held_digest).is_none());
    }
    #[test]
    fn upload_indexes_are_bounded_by_bytes_alone() {
        let digest = |r: &Value| crate::indexed::json_digest(r).0;
        let catalog = Catalog::load(vec![], vec![])
            .unwrap()
            .with_upload_cache_bytes(4 << 20);
        let small: Vec<Value> = (0..200).map(|n| value_set(n, 2)).collect();
        for r in &small {
            catalog.index(r);
        }
        assert!(
            small
                .iter()
                .all(|r| catalog.cached_index(digest(r)).is_some())
        );
        // (each small one counts its text and UPLOAD_ENTRY_BYTES: this bound holds about 60)
        let catalog = Catalog::load(vec![], vec![])
            .unwrap()
            .with_upload_cache_bytes(64 * UPLOAD_ENTRY_BYTES);
        for r in &small[..40] {
            catalog.index(r);
        }
        let kept = |range: std::ops::Range<usize>| {
            small[range]
                .iter()
                .filter(|r| catalog.cached_index(digest(r)).is_some())
                .count()
        };
        // the first is used again (made the most recently used), then more come
        assert!(catalog.cached_index(digest(&small[0])).is_some());
        for r in &small[40..80] {
            catalog.index(r);
        }
        assert!(catalog.cached_index(digest(&small[0])).is_some());
        assert_eq!(kept(1..11), 0, "the least recently used go first");
        assert_eq!(kept(40..80), 40);
        let large = value_set(1000, 80_000);
        catalog.index(&large);
        assert!(catalog.cached_index(digest(&large)).is_none());
        assert!(catalog.cached_index(digest(&small[79])).is_some());
    }
}

impl Catalog {
    pub fn with_registry_texts(
        mut self,
        lang: Option<&str>,
        mime: Option<&str>,
        ucum: Option<&str>,
    ) -> Result<Self, TxError> {
        Arc::make_mut(&mut self.registries).from_texts(lang, mime, ucum)?;
        Ok(self)
    }
}
