use super::*;

#[derive(Default)]
pub(super) struct MapIndex {
    all: Vec<usize>,
    source: HashMap<String, Vec<usize>>,
    target: HashMap<String, Vec<usize>>,
}

fn group_system<'a>(group: &'a Value, field_name: &str) -> &'a str {
    split_url(field(group, field_name), None).0
}

impl MapIndex {
    pub(super) fn new(installed: &Bindings) -> Self {
        let mut index = Self::default();
        for (i, item) in installed.iter().enumerate() {
            if item.resource["resourceType"] != "ConceptMap" {
                continue;
            }
            index.all.push(i);
            for group in list(&item.resource, "group") {
                for (field, table) in [("source", &mut index.source), ("target", &mut index.target)]
                {
                    let offsets = table
                        .entry(group_system(group, field).to_owned())
                        .or_default();
                    if offsets.last() != Some(&i) {
                        offsets.push(i);
                    }
                }
            }
        }
        index
    }
}

impl View {
    pub(crate) fn concept_map(
        &self,
        url: &str,
        version: Option<&str>,
    ) -> Result<Option<&Value>, TxError> {
        let (url, version) = split_url(url, version);
        self.check_release_comparison("ConceptMap", url, version)?;
        Ok(self
            .find_local_resource_arc("ConceptMap", url, version, false)
            .map(|i| &i.resource))
    }

    /// A url carrying its own version beside `conceptMapVersion`: FHIRsmith keeps the url
    /// whole (translate.js findConceptMapByUrl splits it only when no version is asked), so a
    /// supplied map is found by its url|version and must still match `conceptMapVersion`
    /// (worker.js findInAdditionalResources), and an installed one is found under its
    /// url|version key (cm-database.js loadAllConceptMaps); no other version is tried.
    pub(crate) fn concept_map_pinned(
        &self,
        url: &str,
        version: &str,
        asked: &str,
    ) -> Result<Option<&Value>, TxError> {
        self.check_release_comparison("ConceptMap", url, Some(version))?;
        // (an installed map is filed under its url|version and url|major.minor)
        let major_minor = |v: &str| {
            let parts: Vec<&str> = v.split('.').collect();
            (parts.len() >= 2 && parts.iter().all(|p| !p.is_empty()))
                .then(|| format!("{}.{}", parts[0], parts[1]))
        };
        let found = self
            .find_local_resource_arc("ConceptMap", url, Some(version), false)
            .or_else(|| {
                self.candidates("ConceptMap", url).find(|r| {
                    !self.is_extra(r)
                        && major_minor(field(&r.resource, "version")).as_deref() == Some(version)
                })
            });
        Ok(found
            .filter(|r| !self.is_extra(r) || resource_version_matches(&r.resource, asked))
            .map(|r| &r.resource))
    }

    /// An installed map at the url, whatever its version: what FHIRsmith's package provider
    /// falls back to when no map has the version asked for (cm-package.js fetchConceptMap
    /// tries url|version, url|major.minor, then the url). A map supplied with the request is
    /// matched by version only (translate.js findConceptMapByUrl).
    pub(crate) fn concept_map_any_version(&self, url: &str) -> Option<&Value> {
        let (url, _) = split_url(url, None);
        self.find_local_resource_arc("ConceptMap", url, None, false)
            .filter(|r| !self.is_extra(r))
            .map(|r| &r.resource)
    }

    /// Candidate map groups in their authored direction. The worker checks the
    /// operation's scopes, versions and code constraints against these borrowed bodies.
    pub(crate) fn applicable_concept_maps(
        &self,
        source: Option<&str>,
        target: Option<&str>,
    ) -> Result<Vec<&Value>, TxError> {
        let source = source.map(|s| split_url(s, None).0);
        let target = target.map(|s| split_url(s, None).0);
        let index = &self.catalog.concept_maps;
        let mut selected = Vec::new();
        let positions = match (source, target) {
            (Some(s), _) => Some((&index.source, s)),
            (None, Some(t)) => Some((&index.target, t)),
            _ => None,
        };
        let positions = if let Some((table, key)) = positions {
            selected.extend(table.get(key).into_iter().flatten().copied());
            selected.extend(table.get("").into_iter().flatten().copied());
            selected.sort_unstable();
            selected.dedup();
            &selected
        } else {
            &index.all
        };
        let supplied = self.extra_concept_maps();
        let first_installed = supplied.len();
        let candidates = supplied
            .into_iter()
            .chain(positions.iter().map(|i| &self.catalog.installed[*i]));
        let applicable = |resource: &Value| {
            source.is_none() && target.is_none()
                || list(resource, "group").iter().any(|group| {
                    let a = group_system(group, "source");
                    let b = group_system(group, "target");
                    // FHIRsmith finds a map by the systems its groups name
                    // (ConceptMap.providesTranslation): a group that names none is not found.
                    source.is_none_or(|s| s == a) && target.is_none_or(|s| s == b)
                })
        };
        let mut seen = HashSet::new();
        let mut maps = Vec::new();
        let mut from_request = 0;
        for (n, item) in candidates.enumerate() {
            let resource = &item.resource;
            // Canonical maps resolve by URL after candidate filtering. A URL-less map
            // shadows by local identity even when the replacement changes both systems.
            if !field(resource, "url").is_empty() && !applicable(resource) {
                continue;
            }
            let id = Indexed::binding_key(resource);
            if !seen.insert(id) {
                continue;
            }
            let effective = if let Some(url) = resource["url"].as_str().filter(|s| !s.is_empty()) {
                let Some(map) = self.concept_map(url, None)? else {
                    continue;
                };
                map
            } else {
                resource
            };
            if applicable(effective) {
                maps.push(effective);
                from_request += usize::from(n < first_installed);
            }
        }
        // Later request resources shadow earlier ones; the survivors keep request order.
        maps[..from_request].reverse();
        Ok(maps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(id: &str, url: Option<&str>, version: &str, source: &str, target: &str) -> Value {
        let mut r = json!({"resourceType":"ConceptMap","id":id,"version":version,"status":"active",
            "group":[{"source":source,"target":target}]});
        if let Some(url) = url {
            r["url"] = url.into();
        }
        r
    }

    #[test]
    fn map_discovery_follows_version_selection_and_scoped_replacement() {
        let canonical = "urn:test:map";
        let other = map("other", Some("urn:test:other"), "1", "urn:a", "urn:b");
        let first = map("old", Some(canonical), "1", "urn:old", "urn:b");
        let second = map("new", Some(canonical), "2", "urn:a|v", "urn:b");
        let private = map("private", Some(canonical), "2", "urn:replacement", "urn:c");
        let catalog = Arc::new(
            Catalog::load(vec![], vec![second.clone(), first.clone(), other.clone()]).unwrap(),
        );
        let v = catalog.view(vec![], &Value::Null);
        assert_eq!(v.concept_map(canonical, None).unwrap(), Some(&second));
        assert_eq!(
            v.concept_map(&format!("{canonical}|1"), None).unwrap(),
            Some(&first)
        );
        assert_eq!(
            v.applicable_concept_maps(Some("urn:a"), Some("urn:b"))
                .unwrap()
                .len(),
            2
        );
        assert!(
            v.applicable_concept_maps(Some("urn:old"), None)
                .unwrap()
                .is_empty()
        );
        let overlay =
            v.with_params(&json!({"parameter":[{"name":"tx-resource","resource":private}]}));
        assert_eq!(
            overlay
                .applicable_concept_maps(Some("urn:a"), None)
                .unwrap(),
            vec![&other]
        );
        assert_eq!(
            overlay
                .applicable_concept_maps(None, Some("urn:c"))
                .unwrap(),
            vec![&private]
        );
        assert_eq!(
            overlay.concept_map(canonical, None).unwrap(),
            Some(&private)
        );
        assert_eq!(v.concept_map(canonical, None).unwrap(), Some(&second));
    }

    #[test]
    fn discovery_checks_the_release_version_algorithm() {
        let mut a = map("a", Some("urn:custom"), "1", "urn:s", "urn:t");
        a["versionAlgorithmString"] = "%version1 < %version2".into();
        let mut b = a.clone();
        b["version"] = "2".into();
        let catalog = Arc::new(Catalog::load(vec![], vec![a, b]).unwrap());
        let mut view = catalog.view(vec![], &Value::Null);
        view.release = crate::release::Release::R5;
        let error = view
            .applicable_concept_maps(Some("urn:s"), None)
            .unwrap_err();
        assert_eq!(error.code, "not-supported");
        assert_eq!(
            view.concept_map("urn:custom", Some("2")).unwrap().unwrap()["version"],
            "2"
        );
    }

    #[test]
    fn url_less_maps_remain_distinct_on_rest_and_translation() {
        let left = map("left", None, "1", "urn:s", "urn:t");
        let mut right = left.clone();
        right["id"] = "right".into();
        let mut replacement = left.clone();
        replacement["group"][0]["target"] = "urn:new".into();
        let catalog = Arc::new(Catalog::load(vec![], vec![left.clone(), right.clone()]).unwrap());
        let v = catalog.view(vec![replacement.clone()], &Value::Null);
        assert_eq!(
            v.rest_page("ConceptMap", Some("left"), 0, 1, |_| true).1,
            [replacement.clone()]
        );
        assert_eq!(
            v.rest_page("ConceptMap", Some("right"), 0, 1, |_| true).1,
            [right.clone()]
        );
        assert_eq!(
            v.applicable_concept_maps(Some("urn:s"), Some("urn:t"))
                .unwrap(),
            vec![&right]
        );
        assert_eq!(
            v.applicable_concept_maps(Some("urn:s"), Some("urn:new"))
                .unwrap(),
            vec![&replacement]
        );
    }
}
