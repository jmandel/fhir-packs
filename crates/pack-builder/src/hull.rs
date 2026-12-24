//! Streaming closed-hull StructureDefinition + ValueSet + CodeSystem resolver and classifier.
//!
//! Reads ONE resource file at a time into compact typed structs (never holding the whole
//! package closure in RAM), computes exact reachability and terminology classification,
//! and drops every parsed file immediately.

use crate::catalog::{PackageCatalog, ResourceRef};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::BufReader;
use std::sync::OnceLock;

const FHIR_SD_PREFIX: &str = "http://hl7.org/fhir/StructureDefinition/";
const ADDITIONAL_BINDING_EXT: &str = "http://hl7.org/fhir/tools/StructureDefinition/additional-binding";
const IMPOSE_PROFILE_EXT: &str = "http://hl7.org/fhir/StructureDefinition/structuredefinition-imposeProfile";
const DEFAULT_TYPE_EXT: &str = "http://hl7.org/fhir/StructureDefinition/elementdefinition-defaulttype";
const FHIR_TYPE_EXT: &str = "http://hl7.org/fhir/StructureDefinition/structuredefinition-fhir-type";

pub fn grammar_system_label(sys_url: &str) -> Option<&'static str> {
    match sys_url {
        "http://unitsofmeasure.org" => Some("UCUM"),
        "urn:ietf:bcp:47" => Some("BCP-47"),
        "urn:ietf:bcp:13" => Some("MIME (BCP-13)"),
        "urn:iso:std:iso:3166" => Some("ISO-3166"),
        "urn:iso:std:iso:3166:-2" => Some("ISO-3166-2"),
        "urn:iso:std:iso:4217" => Some("ISO-4217"),
        "urn:iso:std:iso:639-1" => Some("ISO-639-1"),
        "urn:iso:std:iso:639-2" => Some("ISO-639-2"),
        "urn:iso:std:iso:639-3" => Some("ISO-639-3"),
        "https://www.iana.org/time-zones" | "http://www.iana.org/time-zones" => Some("IANA-TZ"),
        "urn:ietf:rfc:3986" => Some("RFC-3986 URI"),
        "http://varnomen.hgvs.org" => Some("HGVS"),
        "http://unstats.un.org/unsd/methods/m49/m49.htm" => Some("UN-M49"),
        "https://www.usps.com/" => Some("USPS-States"),
        "http://hl7.org/fhir/sid/us-ssn" => Some("US-SSN"),
        "http://hl7.org/fhir/sid/us-npi" => Some("US-NPI"),
        _ => None,
    }
}

pub fn label_system(sys_url: &str) -> String {
    if let Some(g) = grammar_system_label(sys_url) {
        return g.to_string();
    }
    let ext = match sys_url {
        "http://snomed.info/sct" => Some("SNOMED CT"),
        "http://loinc.org" => Some("LOINC"),
        "http://www.nlm.nih.gov/research/umls/rxnorm" => Some("RxNorm"),
        "http://hl7.org/fhir/sid/icd-10-cm" => Some("ICD-10-CM"),
        "http://hl7.org/fhir/sid/icd-10" => Some("ICD-10"),
        "http://hl7.org/fhir/sid/icd-9-cm" => Some("ICD-9-CM"),
        "http://www.cms.gov/Medicare/Coding/ICD10" => Some("ICD-10-PCS"),
        "http://www.ama-assn.org/go/cpt" => Some("CPT"),
        "http://www.cms.gov/Medicare/Coding/HCPCSReleaseCodeSets"
        | "https://www.cms.gov/Medicare/Coding/HCPCSReleaseCodeSets" => Some("HCPCS"),
        "http://hl7.org/fhir/sid/ndc" => Some("NDC"),
        "http://hl7.org/fhir/sid/cvx" => Some("CVX"),
        "http://nucc.org/provider-taxonomy" => Some("NUCC"),
        "http://www.whocc.no/atc" => Some("ATC"),
        "http://standardterms.edqm.eu" => Some("EDQM"),
        "http://ncicb.nci.nih.gov/xml/owl/EVS/Thesaurus.owl" => Some("NCIt"),
        "http://www.genenames.org" | "http://www.genenames.org/geneId" => Some("HGNC"),
        "http://www.ncbi.nlm.nih.gov/clinvar"
        | "http://www.ncbi.nlm.nih.gov/clinvar/variation" => Some("ClinVar"),
        "http://www.ada.org/cdt" => Some("CDT"),
        "http://www.radlex.org" => Some("RadLex"),
        "http://dicom.nema.org/resources/ontology/DCM" => Some("DICOM"),
        "http://fdasis.nlm.nih.gov" => Some("UNII"),
        "https://www.nahdo.org/sopt" => Some("SOPT"),
        "https://x12.org/codes/claim-adjustment-reason-codes" => Some("X12-CARC"),
        "https://x12.org/codes/remittance-advice-remark-codes" => Some("X12-RARC"),
        "https://x12.org/codes/service-type-codes" => Some("X12-STC"),
        "https://www.nubc.org/CodeSystem/TypeOfBill" => Some("NUBC-TOB"),
        "https://www.nubc.org/CodeSystem/RevenueCodes" => Some("NUBC-Rev"),
        "https://www.nubc.org/CodeSystem/PointOfOrigin" => Some("NUBC-PoO"),
        "https://www.nubc.org/CodeSystem/PatientDischargeStatus" => Some("NUBC-PDS"),
        "https://www.nubc.org/CodeSystem/PriorityTypeOfAdmitOrVisit" => Some("NUBC-Admit"),
        "http://terminology.hl7.org/CodeSystem/v3-ndfrt" => Some("NDF-RT"),
        "http://terminology.hl7.org/CodeSystem/MDDF" => Some("MDDF"),
        "http://terminology.hl7.org/CodeSystem/umls" => Some("UMLS"),
        "urn:oid:1.2.36.1.2001.1004.100" => Some("AMT (SNOMED AU)"),
        "http://hl7.org/fhir/sid/icpc-2" => Some("ICPC-2"),
        "http://id.who.int/icd/release/11/mms" => Some("ICD-11"),
        "http://hl7.org/fhir/sid/ca-hc-din" => Some("HealthCanada-DIN"),
        "https://www.cms.gov/Medicare/Medicare-Fee-for-Service-Payment/AcuteInpatientPPS/MS-DRG-Classifications-and-Software"
        | "http://www.cms.gov/Medicare/Medicare-Fee-for-Service-Payment/AcuteInpatientPPS/MS-DRG-Classifications-and-Software" => {
            Some("MS-DRG")
        }
        _ => None,
    };
    if let Some(lbl) = ext {
        return lbl.to_string();
    }
    let trimmed = sys_url.trim_end_matches('/');
    trimmed
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(sys_url)
        .to_string()
}

pub fn is_fhirpath_system_type(url: &str) -> bool {
    url.starts_with("http://hl7.org/fhirpath/System.")
}

pub fn strip_version(canonical: &str) -> &str {
    canonical.split('|').next().unwrap_or(canonical).trim()
}

fn member_of_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"memberOf\s*\(\s*['"]([^'"]+)['"]\s*\)"#).unwrap())
}

// --- Lightweight typed structs for streaming ValueSet hull discovery ---
// Uses `serde::de::IgnoredAny` for `display` etc. during Pass 2 to minimize memory!

#[derive(Debug, Deserialize)]
struct LightVs {
    id: Option<String>,
    name: Option<String>,
    compose: Option<LightCompose>,
    expansion: Option<LightExpansion>,
}

#[derive(Debug, Deserialize)]
struct LightCompose {
    include: Option<Vec<LightComposeClause>>,
    exclude: Option<Vec<LightComposeClause>>,
}

#[derive(Debug, Deserialize)]
struct LightComposeClause {
    system: Option<String>,
    #[serde(rename = "valueSet")]
    value_set: Option<Vec<String>>,
    concept: Option<Vec<LightConceptPresence>>,
    filter: Option<Vec<LightFilter>>,
}

#[derive(Debug, Deserialize)]
struct LightConceptPresence {
    #[allow(dead_code)]
    code: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LightFilter {
    property: Option<String>,
    op: Option<String>,
    value: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LightExpansion {
    contains: Option<Vec<LightContains>>,
}

#[derive(Debug, Deserialize)]
struct LightContains {
    system: Option<String>,
    code: Option<String>,
    contains: Option<Vec<LightContains>>,
}

fn count_light_contains(items: &[LightContains], systems: &mut HashSet<String>) -> usize {
    let mut total = 0usize;
    let mut stack: Vec<&LightContains> = items.iter().collect();
    while let Some(c) = stack.pop() {
        if c.code.is_some() {
            total += 1;
        }
        if let Some(s) = &c.system {
            systems.insert(s.clone());
        }
        if let Some(children) = &c.contains {
            stack.extend(children.iter());
        }
    }
    total
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SampleFilter {
    pub vs: String,
    pub filters: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalSystemSummary {
    pub system: String,
    pub label: String,
    pub reasons: Vec<String>,
    pub bounded_slice_count: usize,
    pub open_world_vs_count: usize,
    pub sample_filters: Vec<SampleFilter>,
}

pub struct HullResult {
    pub hull_sd_urls: BTreeSet<String>,
    pub unresolved_sd_urls: BTreeSet<String>,
    pub all_vs_urls: BTreeSet<String>,
    pub unresolved_vs_urls: BTreeSet<String>,
    pub hull_cs_urls: BTreeSet<String>,
    /// ValueSet URL -> primary category (`finite_local`, `grammar`, `bounded_slice`, `open_world`, `unresolved`)
    pub vs_primary_category: BTreeMap<String, String>,
    pub grammar_systems: BTreeSet<String>,
    pub external_systems: Vec<ExternalSystemSummary>,
}

pub fn compute_hull(catalog: &PackageCatalog) -> Result<HullResult, String> {
    // Pass 1: StructureDefinition reachability hull + terminology reference extraction.
    // Loads ONE SD JSON file at a time and drops it immediately.
    let mut root_sd_urls: Vec<String> = catalog
        .sds
        .iter()
        .filter(|(_, rec)| rec.is_root)
        .map(|(u, _)| u.clone())
        .collect();
    root_sd_urls.sort();

    let mut hull_sd_urls: BTreeSet<String> = BTreeSet::new();
    let mut unresolved_sd_urls: BTreeSet<String> = BTreeSet::new();
    let mut direct_vs_urls: BTreeSet<String> = BTreeSet::new();
    let mut referenced_cs: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = root_sd_urls.into_iter().collect();

    while let Some(url) = queue.pop_front() {
        if hull_sd_urls.contains(&url) || unresolved_sd_urls.contains(&url) {
            continue;
        }
        let Some(rec) = catalog.sds.get(&url) else {
            unresolved_sd_urls.insert(url);
            continue;
        };
        hull_sd_urls.insert(url);

        let file = File::open(&rec.path)
            .map_err(|e| format!("Failed opening SD {}: {e}", rec.path.display()))?;
        let sd: Value = serde_json::from_reader(BufReader::new(file))
            .map_err(|e| format!("Failed parsing SD {}: {e}", rec.path.display()))?;

        // Extract SD deps + terminology refs in one pass over this SD, then `sd` drops!
        let deps = extract_sd_deps(&sd);
        for d in deps {
            if !hull_sd_urls.contains(&d) && !unresolved_sd_urls.contains(&d) {
                queue.push_back(d);
            }
        }
        extract_sd_terminology_refs(&sd, &mut direct_vs_urls, &mut referenced_cs);
    }

    // Pass 2: Transitive ValueSet closure + classification.
    // Loads ONE ValueSet file at a time into `LightVs` and drops it immediately!
    let mut all_vs_urls: BTreeSet<String> = BTreeSet::new();
    let mut unresolved_vs_urls: BTreeSet<String> = BTreeSet::new();
    let mut vs_queue: VecDeque<String> = direct_vs_urls.iter().cloned().collect();

    struct VsRawInfo {
        name: String,
        own_cats: BTreeSet<&'static str>,
        child_vs: Vec<String>,
        exp_count: usize,
        filters: Vec<(Option<String>, Vec<String>)>,
        open_systems: Vec<String>,
    }
    let mut vs_infos: BTreeMap<String, VsRawInfo> = BTreeMap::new();

    // Helper: check if CodeSystem is complete in catalog (caching peeks if needed)
    let mut cs_complete_cache: HashMap<String, bool> = HashMap::new();
    let mut is_cs_complete = |sys_url: &str| -> bool {
        if let Some(&cached) = cs_complete_cache.get(sys_url) {
            return cached;
        }
        let complete = match catalog.css.get(sys_url) {
            None => false,
            Some(rec) => match rec.content.as_deref() {
                Some("complete") => true,
                Some(_) => false,
                None => check_cs_complete_on_disk(rec),
            },
        };
        cs_complete_cache.insert(sys_url.to_string(), complete);
        complete
    };

    while let Some(vs_url) = vs_queue.pop_front() {
        if all_vs_urls.contains(&vs_url) || unresolved_vs_urls.contains(&vs_url) {
            continue;
        }
        let Some(rec) = catalog.vss.get(&vs_url) else {
            unresolved_vs_urls.insert(vs_url);
            continue;
        };
        all_vs_urls.insert(vs_url.clone());

        let file = File::open(&rec.path)
            .map_err(|e| format!("Failed opening VS {}: {e}", rec.path.display()))?;
        let vs: LightVs = serde_json::from_reader(BufReader::new(file))
            .map_err(|e| format!("Failed parsing VS {}: {e}", rec.path.display()))?;

        let name = vs
            .name
            .or(vs.id)
            .unwrap_or_else(|| vs_url.rsplit('/').next().unwrap_or(&vs_url).to_string());

        let mut exp_systems: HashSet<String> = HashSet::new();
        let exp_count = vs
            .expansion
            .as_ref()
            .and_then(|e| e.contains.as_deref())
            .map(|c| count_light_contains(c, &mut exp_systems))
            .unwrap_or(0);
        referenced_cs.extend(exp_systems);

        let mut child_vs: Vec<String> = Vec::new();
        let mut own_cats: BTreeSet<&'static str> = BTreeSet::new();
        let mut filters_out: Vec<(Option<String>, Vec<String>)> = Vec::new();
        let mut open_systems: Vec<String> = Vec::new();

        let includes = vs
            .compose
            .as_ref()
            .and_then(|c| c.include.as_deref())
            .unwrap_or(&[]);
        let excludes = vs
            .compose
            .as_ref()
            .and_then(|c| c.exclude.as_deref())
            .unwrap_or(&[]);

        if includes.is_empty() && exp_count > 0 {
            own_cats.insert("finite_local");
        }

        for clause in includes {
            if let Some(cvs_list) = &clause.value_set {
                for child in cvs_list {
                    let c_url = strip_version(child).to_string();
                    if !all_vs_urls.contains(&c_url) && !unresolved_vs_urls.contains(&c_url) {
                        vs_queue.push_back(c_url.clone());
                    }
                    child_vs.push(c_url);
                }
            }
            let sys_url = clause.system.as_deref();
            if let Some(s) = sys_url {
                referenced_cs.insert(s.to_string());
            }
            let has_concepts = clause.concept.as_ref().is_some_and(|c| !c.is_empty());
            let has_filters = clause.filter.as_ref().is_some_and(|f| !f.is_empty());

            if has_concepts {
                own_cats.insert("finite_local");
                continue;
            }

            if has_filters {
                if let Some(s) = sys_url {
                    if grammar_system_label(s).is_some() {
                        own_cats.insert("grammar");
                    } else if is_cs_complete(s) {
                        own_cats.insert("finite_local");
                    } else if exp_count > 0 {
                        own_cats.insert("finite_local");
                    } else {
                        own_cats.insert("bounded_slice");
                        let fdesc: Vec<String> = clause
                            .filter
                            .as_deref()
                            .unwrap_or(&[])
                            .iter()
                            .map(|f| {
                                format!(
                                    "{} {} {}",
                                    f.property.as_deref().unwrap_or(""),
                                    f.op.as_deref().unwrap_or(""),
                                    f.value.as_deref().unwrap_or("")
                                )
                            })
                            .collect();
                        filters_out.push((Some(s.to_string()), fdesc));
                    }
                } else if exp_count > 0 {
                    own_cats.insert("finite_local");
                } else {
                    own_cats.insert("bounded_slice");
                    let fdesc: Vec<String> = clause
                        .filter
                        .as_deref()
                        .unwrap_or(&[])
                        .iter()
                        .map(|f| {
                            format!(
                                "{} {} {}",
                                f.property.as_deref().unwrap_or(""),
                                f.op.as_deref().unwrap_or(""),
                                f.value.as_deref().unwrap_or("")
                            )
                        })
                        .collect();
                    filters_out.push((None, fdesc));
                }
                continue;
            }

            if let Some(s) = sys_url {
                if grammar_system_label(s).is_some() {
                    own_cats.insert("grammar");
                } else if is_cs_complete(s) {
                    own_cats.insert("finite_local");
                } else if exp_count > 0 {
                    own_cats.insert("finite_local");
                } else {
                    own_cats.insert("open_world");
                    open_systems.push(s.to_string());
                }
            }
        }

        for clause in excludes {
            if let Some(cvs_list) = &clause.value_set {
                for child in cvs_list {
                    let c_url = strip_version(child).to_string();
                    if !all_vs_urls.contains(&c_url) && !unresolved_vs_urls.contains(&c_url) {
                        vs_queue.push_back(c_url);
                    }
                }
            }
            if let Some(s) = &clause.system {
                referenced_cs.insert(s.clone());
            }
        }

        vs_infos.insert(
            vs_url,
            VsRawInfo {
                name,
                own_cats,
                child_vs,
                exp_count,
                filters: filters_out,
                open_systems,
            },
        );
    }

    // Handle composite ValueSets whose children are all unresolved but have an expansion
    for info in vs_infos.values_mut() {
        if info.exp_count > 0
            && !info.child_vs.is_empty()
            && info
                .child_vs
                .iter()
                .all(|c| unresolved_vs_urls.contains(c))
        {
            info.own_cats.insert("finite_local");
        }
    }

    // Propagate child ValueSet categories up to composite ValueSets (fixed point)
    let mut changed = true;
    while changed {
        changed = false;
        let keys: Vec<String> = vs_infos.keys().cloned().collect();
        for url in keys {
            let (children, exp_count) = {
                let info = &vs_infos[&url];
                (info.child_vs.clone(), info.exp_count)
            };
            let mut add: Vec<&'static str> = Vec::new();
            for c_url in &children {
                if let Some(c_info) = vs_infos.get(c_url) {
                    add.extend(c_info.own_cats.iter().copied());
                } else if unresolved_vs_urls.contains(c_url) && exp_count == 0 {
                    add.push("unresolved");
                }
            }
            let info = vs_infos.get_mut(&url).unwrap();
            let before = info.own_cats.len();
            info.own_cats.extend(add);
            if info.own_cats.len() != before {
                changed = true;
            }
        }
    }

    // Finalize ValueSet primary category + external system ledger
    let cat_rank = |c: &str| -> u8 {
        match c {
            "finite_local" => 0,
            "grammar" => 1,
            "bounded_slice" => 2,
            "open_world" => 3,
            "unresolved" => 4,
            _ => 0,
        }
    };

    let mut vs_primary_category: BTreeMap<String, String> = BTreeMap::new();
    struct ExtAcc {
        reasons: BTreeSet<String>,
        bounded_slice_count: usize,
        open_world_vs_count: usize,
        sample_filters: Vec<SampleFilter>,
    }
    let mut ext_map: BTreeMap<String, ExtAcc> = BTreeMap::new();

    for (vs_url, info) in &vs_infos {
        let primary = info
            .own_cats
            .iter()
            .copied()
            .max_by_key(|c| cat_rank(c))
            .unwrap_or("finite_local");
        vs_primary_category.insert(vs_url.clone(), primary.to_string());

        for (sys_opt, flts) in &info.filters {
            let sys_u = sys_opt.clone().unwrap_or_else(|| "unknown".to_string());
            let acc = ext_map.entry(sys_u).or_insert_with(|| ExtAcc {
                reasons: BTreeSet::new(),
                bounded_slice_count: 0,
                open_world_vs_count: 0,
                sample_filters: Vec::new(),
            });
            acc.reasons.insert("bounded-slice".to_string());
            acc.bounded_slice_count += 1;
            if acc.sample_filters.len() < 5 {
                acc.sample_filters.push(SampleFilter {
                    vs: info.name.clone(),
                    filters: flts.clone(),
                });
            }
        }
        for osys in &info.open_systems {
            let acc = ext_map.entry(osys.clone()).or_insert_with(|| ExtAcc {
                reasons: BTreeSet::new(),
                bounded_slice_count: 0,
                open_world_vs_count: 0,
                sample_filters: Vec::new(),
            });
            acc.reasons.insert("open-world".to_string());
            acc.open_world_vs_count += 1;
        }
    }

    let external_systems: Vec<ExternalSystemSummary> = ext_map
        .into_iter()
        .map(|(sys_u, acc)| ExternalSystemSummary {
            label: label_system(&sys_u),
            system: sys_u,
            reasons: acc.reasons.into_iter().collect(),
            bounded_slice_count: acc.bounded_slice_count,
            open_world_vs_count: acc.open_world_vs_count,
            sample_filters: acc.sample_filters,
        })
        .collect();

    // Classify referenced CodeSystems: complete local CS go into hull_cs_urls
    let mut hull_cs_urls: BTreeSet<String> = BTreeSet::new();
    let mut grammar_systems: BTreeSet<String> = BTreeSet::new();

    let mut sorted_cs: Vec<String> = referenced_cs.into_iter().collect();
    sorted_cs.sort();
    for sys_url in sorted_cs {
        if let Some(g) = grammar_system_label(&sys_url) {
            grammar_systems.insert(g.to_string());
        } else if is_cs_complete(&sys_url) {
            hull_cs_urls.insert(sys_url);
        }
    }

    Ok(HullResult {
        hull_sd_urls,
        unresolved_sd_urls,
        all_vs_urls,
        unresolved_vs_urls,
        hull_cs_urls,
        vs_primary_category,
        grammar_systems,
        external_systems,
    })
}

fn check_cs_complete_on_disk(rec: &ResourceRef) -> bool {
    #[derive(Deserialize)]
    struct CsContentOnly {
        content: Option<String>,
    }
    let Ok(file) = File::open(&rec.path) else {
        return false;
    };
    serde_json::from_reader::<_, CsContentOnly>(BufReader::new(file))
        .ok()
        .and_then(|c| c.content)
        .as_deref()
        == Some("complete")
}

fn extract_sd_deps(sd: &Value) -> HashSet<String> {
    let mut deps = HashSet::new();
    if let Some(base) = sd.get("baseDefinition").and_then(Value::as_str) {
        deps.insert(strip_version(base).to_string());
    }
    if let Some(exts) = sd.get("extension").and_then(Value::as_array) {
        for ext in exts {
            if ext.get("url").and_then(Value::as_str) == Some(IMPOSE_PROFILE_EXT) {
                if let Some(v) = ext
                    .get("valueCanonical")
                    .or_else(|| ext.get("valueUri"))
                    .and_then(Value::as_str)
                {
                    deps.insert(strip_version(v).to_string());
                }
            }
        }
    }

    for section in ["snapshot", "differential"] {
        let Some(elems) = sd
            .get(section)
            .and_then(|s| s.get("element"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for el in elems {
            if let Some(types) = el.get("type").and_then(Value::as_array) {
                for t in types {
                    if let Some(code) = t.get("code").and_then(Value::as_str) {
                        if is_fhirpath_system_type(code) {
                            // Built-in FHIRPath primitive type, never an external StructureDefinition
                        } else if code.contains("://") {
                            deps.insert(strip_version(code).to_string());
                        } else {
                            deps.insert(format!("{FHIR_SD_PREFIX}{code}"));
                        }
                    }
                    if let Some(profiles) = t.get("profile").and_then(Value::as_array) {
                        for p in profiles.iter().filter_map(Value::as_str) {
                            deps.insert(strip_version(p).to_string());
                        }
                    }
                    if let Some(tprofiles) = t.get("targetProfile").and_then(Value::as_array) {
                        for tp in tprofiles.iter().filter_map(Value::as_str) {
                            deps.insert(strip_version(tp).to_string());
                        }
                    }
                    if let Some(exts) = t.get("extension").and_then(Value::as_array) {
                        for ext in exts {
                            if ext.get("url").and_then(Value::as_str) == Some(FHIR_TYPE_EXT) {
                                if let Some(v) = ext
                                    .get("valueUrl")
                                    .or_else(|| ext.get("valueUri"))
                                    .or_else(|| ext.get("valueCode"))
                                    .and_then(Value::as_str)
                                {
                                    if is_fhirpath_system_type(v) {
                                        // Built-in FHIRPath primitive type
                                    } else if v.contains("://") {
                                        deps.insert(v.to_string());
                                    } else {
                                        deps.insert(format!("{FHIR_SD_PREFIX}{v}"));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(exts) = el.get("extension").and_then(Value::as_array) {
                for ext in exts {
                    if ext.get("url").and_then(Value::as_str) == Some(DEFAULT_TYPE_EXT) {
                        if let Some(v) = ext
                            .get("valueCanonical")
                            .or_else(|| ext.get("valueUri"))
                            .and_then(Value::as_str)
                        {
                            deps.insert(strip_version(v).to_string());
                        }
                    }
                }
            }
            if let Some(cref) = el.get("contentReference").and_then(Value::as_str) {
                if cref.contains("://") {
                    let base = cref.split('#').next().unwrap_or(cref);
                    deps.insert(strip_version(base).to_string());
                }
            }
        }
    }

    deps
}

fn extract_sd_terminology_refs(
    sd: &Value,
    direct_vs_urls: &mut BTreeSet<String>,
    referenced_cs: &mut HashSet<String>,
) {
    let re = member_of_regex();
    for section in ["snapshot", "differential"] {
        let Some(elems) = sd
            .get(section)
            .and_then(|s| s.get("element"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for el in elems {
            let eid = el
                .get("id")
                .or_else(|| el.get("path"))
                .and_then(Value::as_str)
                .unwrap_or("");

            // 1. Primary + additional bindings
            if let Some(b) = el.get("binding").and_then(Value::as_object) {
                if let Some(vs_raw) = b.get("valueSet").and_then(Value::as_str) {
                    direct_vs_urls.insert(strip_version(vs_raw).to_string());
                }
                if let Some(adds) = b.get("additional").and_then(Value::as_array) {
                    for add in adds {
                        if let Some(avs) = add.get("valueSet").and_then(Value::as_str) {
                            direct_vs_urls.insert(strip_version(avs).to_string());
                        }
                    }
                }
                if let Some(exts) = b.get("extension").and_then(Value::as_array) {
                    for ext in exts {
                        if ext.get("url").and_then(Value::as_str) == Some(ADDITIONAL_BINDING_EXT) {
                            if let Some(subs) = ext.get("extension").and_then(Value::as_array) {
                                for sub in subs {
                                    if sub.get("url").and_then(Value::as_str) == Some("valueSet") {
                                        if let Some(svs) = sub
                                            .get("valueCanonical")
                                            .or_else(|| sub.get("valueUri"))
                                            .and_then(Value::as_str)
                                        {
                                            direct_vs_urls.insert(strip_version(svs).to_string());
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // 2. Fixed / pattern codings
            if let Some(obj) = el.as_object() {
                for (k, v) in obj {
                    if k.starts_with("fixed") || k.starts_with("pattern") {
                        if matches!(
                            k.as_str(),
                            "fixedCoding"
                                | "patternCoding"
                                | "fixedCodeableConcept"
                                | "patternCodeableConcept"
                                | "fixedQuantity"
                                | "patternQuantity"
                        ) || v.is_object()
                        {
                            extract_codings_systems(v, referenced_cs);
                        } else if matches!(k.as_str(), "fixedUri" | "patternUri")
                            && eid.ends_with(".system")
                        {
                            if let Some(s) = v.as_str() {
                                referenced_cs.insert(s.to_string());
                            }
                        }
                    }
                }
            }

            // 3. FHIRPath memberOf('...') invariants
            if let Some(cons) = el.get("constraint").and_then(Value::as_array) {
                for con in cons {
                    if let Some(expr) = con.get("expression").and_then(Value::as_str) {
                        if expr.contains("memberOf") {
                            for cap in re.captures_iter(expr) {
                                if let Some(m) = cap.get(1) {
                                    direct_vs_urls.insert(strip_version(m.as_str()).to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn extract_codings_systems(val: &Value, systems: &mut HashSet<String>) {
    match val {
        Value::Object(map) => {
            if let Some(Value::Array(codings)) = map.get("coding") {
                for c in codings {
                    if let Some(s) = c.get("system").and_then(Value::as_str) {
                        systems.insert(s.to_string());
                    }
                }
            } else if (map.contains_key("system") || map.contains_key("code"))
                && !map.contains_key("resourceType")
                && !map.contains_key("element")
                && !map.contains_key("compose")
            {
                if let Some(s) = map.get("system").and_then(Value::as_str) {
                    systems.insert(s.to_string());
                }
            }
            for (k, v) in map {
                if k != "coding" && (v.is_object() || v.is_array()) {
                    extract_codings_systems(v, systems);
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                if item.is_object() || item.is_array() {
                    extract_codings_systems(item, systems);
                }
            }
        }
        _ => {}
    }
}
