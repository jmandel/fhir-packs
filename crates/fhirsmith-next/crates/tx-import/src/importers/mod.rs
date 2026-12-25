pub mod cpt;
pub mod icd11;
pub mod loinc;
pub mod ndc;
pub mod omop;
pub mod rxnorm;
pub mod snomed;
pub(crate) mod sql_util;
pub mod unii;

/// The roles of a system's item uses (`item_use.role`: `fsn`, `synonym`, `name`), for the
/// importers.
pub fn system_use_roles(system: &str) -> &'static [(&'static str, &'static str)] {
    match system {
        "http://snomed.info/sct" => snomed::USE_ROLES,
        "http://loinc.org" => loinc::USE_ROLES,
        _ => &[],
    }
}

/// Write the roles of the system's item uses (`system_use_roles`).
pub fn write_use_roles(db: &rusqlite::Connection, system: &str) -> crate::writer::Result<()> {
    for (code, role) in system_use_roles(system) {
        db.execute(
            "UPDATE item_use SET role = ?2 WHERE code = ?1",
            rusqlite::params![code, role],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Fields a system's importer writes into `code_system.resource` for every release.
pub fn system_resource(system: &str, version: &str) -> Vec<(&'static str, serde_json::Value)> {
    match system {
        cpt::SYSTEM => vec![("copyright", cpt::NOTICE.into())],
        "http://snomed.info/sct" => snomed::resource_fields(version),
        // the catalog ids FHIRsmith's providers form (CodeSystem/x-<id>)
        "http://loinc.org" => vec![("id", format!("x-loinc{version}").into())],
        "http://www.nlm.nih.gov/research/umls/rxnorm" => {
            vec![("id", format!("x-RxNorm-{version}").into())]
        }
        _ => vec![],
    }
}

/// A system's FHIR reading (docs/format-round4-spec.md section 7), stated by its importer
/// (`<importer>::reading`), for the importers and `tx-import upgrade` (`reading::apply`).
/// None: a system no importer here writes (no per-system content).
pub fn system_reading(system: &str) -> Option<crate::reading::SystemReading> {
    match system {
        "http://snomed.info/sct" => Some(snomed::reading()),
        "http://loinc.org" => Some(loinc::reading()),
        "http://www.nlm.nih.gov/research/umls/rxnorm" => Some(rxnorm::reading()),
        "http://hl7.org/fhir/sid/ndc" => Some(ndc::reading()),
        omop::SYSTEM => Some(omop::reading()),
        "http://fdasis.nlm.nih.gov" => Some(unii::reading()),
        cpt::SYSTEM => Some(cpt::reading()),
        icd11::FOUNDATION => Some(icd11::reading(true)),
        s if s.starts_with("http://id.who.int/icd/") => Some(icd11::reading(false)),
        _ => None,
    }
}
