//! The association ConceptMaps an edition declares (`implicitMaps.associations`, 4.7: SNOMED
//! CT's historical associations): `<system>?fhir_cm=<relation>`, over the active `record`
//! rows of the relation, forward only, into the file's own system. The effective edition
//! determines the rows, including replacements for inactive concepts. Returns the edition
//! version that answered with the rows.
use super::*;

impl View {
    pub(crate) fn implicit_translate(
        &self,
        map_url: &str,
        map_version: Option<&str>,
        reverse: bool,
        coding: &Value,
        target_system: Option<&str>,
    ) -> Result<Option<(String, Vec<Value>)>, TxError> {
        let Some((base, refset)) = map_url.split_once("?fhir_cm=") else {
            return Ok(None);
        };
        // (the systems whose editions declare associations: the url is the system's, or an
        // edition URI of it, which restricts the version)
        let Some(system) = self.catalog.editions.iter().find_map(|e| {
            let system = field(&e.meta, "url");
            (!e.config.reading.implicit_maps.associations.is_empty()
                && (base == system
                    || base
                        .strip_prefix(system)
                        .is_some_and(|s| s.starts_with('/'))))
            .then_some(system)
        }) else {
            return Ok(None);
        };
        if coding["system"].as_str().is_some_and(|s| s != system)
            || target_system.is_some_and(|s| s != system)
        {
            return Ok(Some((String::new(), Vec::new())));
        }
        // The map is the edition's its url and version name (findImplicitConceptMap: the
        // default edition for the bare url), whatever version the coding gives
        let restrictions = [(base != system).then_some(base), map_version];
        // A full version is more specific than its edition URI. Verify all
        // supplied restrictions against the actual binding before querying.
        let specified = restrictions
            .iter()
            .flatten()
            .max_by_key(|s| s.len())
            .copied();
        let version = self.version(system, specified)?;
        for required in restrictions.into_iter().flatten() {
            if !self.version_matches(system, required, &version) {
                return Err(TxError::new(
                    422,
                    "conflict",
                    format!("SNOMED map requires {required} but resolved {version}"),
                ));
            }
        }
        let source = self.specialized(system, Some(&version)).ok_or_else(|| {
            TxError::unsupported("An association translation requires an installed native edition")
        })?;
        // (the relation as the answering edition declares it: R4 equivalence, R5 relationship)
        let Some(association) = source
            .config
            .reading
            .implicit_maps
            .associations
            .iter()
            .find(|a| a.relation == refset)
        else {
            return Ok(None);
        };
        let (equivalence, relationship) = (
            association.equivalence.clone(),
            association.relationship.clone(),
        );
        // (an association map does not translate backwards: snomed.js getTranslations)
        if reverse {
            return Ok(Some((version, Vec::new())));
        }
        let codes =
            self.edition(source)?
                .association_codes(refset, field(coding, "code"), reverse)?;
        // FHIRsmith's map (findImplicitConceptMap) is `http://snomed.info/sct?fhir_cm=<refset>`
        // in the version of the edition that answers.
        let origin = format!("{system}?fhir_cm={refset}|{version}");
        let rows = codes
            .into_iter()
            .map(|(code, display)| {
                let mut concept = json!({"system":system,"version":version,"code":code});
                if let Some(display) = display.filter(|d| !d.is_empty()) {
                    concept["display"] = display.into();
                }
                json!({
                    "concept":concept,
                    "equivalence":equivalence,"relationship":relationship,"originMap":origin
                })
            })
            .collect();
        Ok(Some((version, rows)))
    }
}
