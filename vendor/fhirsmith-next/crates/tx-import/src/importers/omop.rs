//! Pure-Rust OMOP -> `tx-terminology/1` edition importer.
//!
//! Direct port of `tools/convert_omop_edition.py`, converting FHIRsmith's OMOP SQLite
//! database (`omop_vYYYYMMDD.db`) into a standalone `tx-terminology/1` edition file.

use super::sql_util::{sql_to_opt_string, sql_to_truthy_string};
use crate::writer::{
    PropertySpec, Result, Writer, check_dest_overwrite, open_readonly, source_info,
};
use fhirsmith_next::edition::reading::FILTER_CODE_NOT_IN_VALUE_SET;
use rusqlite::{
    Connection, OptionalExtension, params,
    types::{Value as SqlValue, ValueRef},
};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Instant;

pub const SYSTEM: &str = "https://fhir-terminology.ohdsi.org";

/// `cs-omop.js getUri`: the FHIR system of an OMOP vocabulary concept.
fn vocabulary_uri(vocab_concept_id: i64) -> Option<&'static str> {
    match vocab_concept_id {
        5046 => Some("http://hl7.org/fhir/sid/icd-9-cm"),
        44819097 => Some("http://snomed.info/sct"),
        44819098 => Some("http://hl7.org/fhir/sid/icd-10-cm"),
        44819099 => Some("http://hl7.org/fhir/sid/icd-9-proc"),
        44819100 => Some("http://www.ama-assn.org/go/cpt"),
        44819101 => Some("http://terminology.hl7.org/CodeSystem/HCPCS-all-codes"),
        44819102 => Some("http://loinc.org"),
        44819104 => Some("http://www.nlm.nih.gov/research/umls/rxnorm"),
        44819105 => Some("http://hl7.org/fhir/sid/ndc"),
        44819107 => Some("http://unitsofmeasure.org"),
        44819117 => Some("http://www.whocc.no/atc"),
        44819137 => Some("http://nucc.org/provider-taxonomy"),
        _ => None,
    }
}

/// Literal properties in the order `extendLookup` reports them.
const LITERALS: &[(&str, &str)] = &[
    ("domain-id", "code"),
    ("concept-class-id", "code"),
    ("standard-concept", "code"),
    ("vocabulary-id", "string"),
    ("concept-class-concept-id", "code"),
    ("domain-concept-id", "code"),
    ("valid-start-date", "date"),
    ("valid-end-date", "date"),
    ("vocabulary-concept-id", "code"),
    ("invalid-reason", "string"),
];

const FILTERED: &[&str] = &["domain-id", "standard-concept"];

struct OmopConcept {
    concept_id: i64,
    name: Option<String>,
    standard: Option<String>,
    domain: Option<String>,
    concept_class: Option<String>,
    vocabulary: Option<String>,
    class_key: i64,
    domain_key: i64,
    valid_start: Option<String>,
    valid_end: Option<String>,
    source_code: Option<String>,
    vocabulary_key: i64,
    invalid_reason: Option<String>,
    rowid: i64,
}

/// `cs-omop.js getLang`
fn lang_of(name: &str) -> &'static str {
    if name == "Spanish language" {
        "es"
    } else {
        "en"
    }
}

/// `cs-omop.js #addDateProperty`: `YYYYMMDD` as `YYYY-MM-DD`.
fn format_date(value: &str) -> String {
    if value.is_ascii() && value.len() == 8 && !value.contains('-') {
        format!("{}-{}-{}", &value[0..4], &value[4..6], &value[6..8])
    } else {
        value.to_owned()
    }
}

/// `cs-omop.js #loadVersion`: the last word of the OMOP Extension vocabulary's version.
fn version_of(src: &Connection) -> Result<String> {
    let raw: Option<SqlValue> = src
        .query_row(
            "SELECT vocabulary_version FROM Vocabularies WHERE vocabulary_id = 'OMOP Extension'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let parsed = match raw {
        Some(v) => sql_to_opt_string(ValueRef::from(&v))?,
        None => None,
    };
    let Some(v) = parsed else {
        return Ok("unknown".to_owned());
    };
    Ok(v.rsplit_once(' ')
        .map(|(_, last)| last)
        .unwrap_or(&v)
        .to_owned())
}

/// Convert FHIRsmith's OMOP SQLite database into a `tx-terminology/1` edition file.
///
/// If `dest_dir_or_file` ends with `.db`, writes directly to that path; otherwise writes
/// `dest_dir_or_file / (name_override or "omop-<version>.db")`.
pub fn convert(
    source: &Path,
    dest_dir_or_file: &Path,
    name_override: Option<&str>,
) -> Result<Value> {
    let t0 = Instant::now();
    let src_info = source_info(source)?;
    let src = open_readonly(source)?;

    let version = version_of(&src)?;
    let dest = if dest_dir_or_file.extension().and_then(|e| e.to_str()) == Some("db") {
        dest_dir_or_file.to_path_buf()
    } else {
        std::fs::create_dir_all(dest_dir_or_file)
            .map_err(|e| format!("{}: {e}", dest_dir_or_file.display()))?;
        let fname = name_override
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("omop-{version}.db"));
        dest_dir_or_file.join(fname)
    };
    check_dest_overwrite(&dest)?;

    let mut concepts: Vec<OmopConcept> = {
        let mut stmt = src
            .prepare(
                "SELECT c.concept_id, c.concept_name, c.standard_concept, d.domain_id, \
                 cc.concept_class_id, v.vocabulary_id, c.concept_class_id, c.domain_id, \
                 c.valid_start_date, c.valid_end_date, c.concept_code, c.vocabulary_id, \
                 c.invalid_reason, c.rowid \
                 FROM Concepts c, Domains d, ConceptClasses cc, Vocabularies v \
                 WHERE c.domain_id = d.domain_concept_id \
                   AND cc.concept_class_concept_id = c.concept_class_id \
                   AND c.vocabulary_id = v.vocabulary_concept_id \
                 ORDER BY c.concept_id",
            )
            .map_err(|e| e.to_string())?;
        let mut q = stmt.query([]).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            out.push(OmopConcept {
                concept_id: r.get(0).map_err(|e| e.to_string())?,
                name: sql_to_opt_string(r.get_ref(1).map_err(|e| e.to_string())?)?,
                standard: sql_to_opt_string(r.get_ref(2).map_err(|e| e.to_string())?)?,
                domain: sql_to_opt_string(r.get_ref(3).map_err(|e| e.to_string())?)?,
                concept_class: sql_to_opt_string(r.get_ref(4).map_err(|e| e.to_string())?)?,
                vocabulary: sql_to_opt_string(r.get_ref(5).map_err(|e| e.to_string())?)?,
                class_key: r.get(6).map_err(|e| e.to_string())?,
                domain_key: r.get(7).map_err(|e| e.to_string())?,
                valid_start: sql_to_truthy_string(r.get_ref(8).map_err(|e| e.to_string())?)?,
                valid_end: sql_to_truthy_string(r.get_ref(9).map_err(|e| e.to_string())?)?,
                source_code: sql_to_opt_string(r.get_ref(10).map_err(|e| e.to_string())?)?,
                vocabulary_key: r.get(11).map_err(|e| e.to_string())?,
                invalid_reason: sql_to_opt_string(r.get_ref(12).map_err(|e| e.to_string())?)?,
                rowid: r.get(13).map_err(|e| e.to_string())?,
            });
        }
        out
    };
    // D (deleted) and U (replaced by an update) are inactive (cs-omop.js, #475 / cddc3483);
    // tx-terminology/1 numbers active concepts first, keeping concept_id order within each group.
    let is_active = |c: &OmopConcept| !matches!(c.invalid_reason.as_deref(), Some("D" | "U"));
    concepts.sort_by_key(|c| (!is_active(c), c.concept_id));
    let active_count = concepts.iter().filter(|c| is_active(c)).count();

    let n = concepts.len();
    let cid_map: HashMap<i64, u32> = concepts
        .iter()
        .enumerate()
        .map(|(i, c)| (c.concept_id, (i + 1) as u32))
        .collect();
    let total_concepts: usize = src
        .query_row("SELECT count(DISTINCT concept_id) FROM Concepts", [], |r| {
            r.get::<_, i64>(0)
        })
        .map_err(|e| e.to_string())? as usize;

    let mut w = Writer::create(&dest)?;
    let resource = json!({
        "resourceType": "CodeSystem",
        "id": "x-omop",
        "url": SYSTEM,
        "version": version,
        "name": "OMOP_Concepts",
        "title": "OMOP Unified Vocabularies",
        "status": "active",
        "content": "complete",
    });
    w.db.execute(
        "INSERT INTO code_system (cs_id,uri,version,name,title,description,release_date,content,\
         case_sensitive,default_language,served,concept_count,active_count,resource) \
         VALUES (1,?1,?2,?3,?4,?5,NULL,'complete',1,'en',1,?6,?7,?8)",
        params![
            SYSTEM,
            &version,
            "OMOP_Concepts",
            "OMOP Unified Vocabularies",
            format!("OMOP Concepts, release {version}"),
            n as i64,
            active_count as i64,
            resource.to_string(),
        ],
    )
    .map_err(|e| e.to_string())?;

    for (key, value) in meta() {
        w.set_meta(key, value);
    }

    let mut pid: HashMap<&'static str, i64> = HashMap::new();
    for &(code, fhir_type) in LITERALS {
        let id = w.add_property(
            PropertySpec::new(code, "literal")
                .fhir_type(fhir_type)
                .filterable(FILTERED.contains(&code)),
        );
        pid.insert(code, id);
    }
    let source_code_pid = w.add_property(
        PropertySpec::new("source-concept-code", "literal")
            .fhir_type("Coding")
            .filterable(false),
    );

    let mut synonyms: HashMap<i64, Vec<(String, &'static str)>> = HashMap::new();
    {
        let mut stmt = src
            .prepare(
                "SELECT s.concept_id, s.concept_synonym_name, l.concept_name \
                 FROM ConceptSynonyms s, Concepts l \
                 WHERE s.language_concept_id = l.concept_id ORDER BY s.rowid",
            )
            .map_err(|e| e.to_string())?;
        let mut q = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            let concept_id: i64 = r.get(0).map_err(|e| e.to_string())?;
            if !cid_map.contains_key(&concept_id) {
                continue;
            }
            let Some(text) = sql_to_opt_string(r.get_ref(1).map_err(|e| e.to_string())?)? else {
                continue;
            };
            if text.is_empty() {
                continue;
            }
            let lang_name =
                sql_to_opt_string(r.get_ref(2).map_err(|e| e.to_string())?)?.unwrap_or_default();
            synonyms
                .entry(concept_id)
                .or_default()
                .push((text, lang_of(&lang_name)));
        }
    }

    // Stream concept, item, literal, and mapping rows in c = 1..=n order.
    let mut designation_count = 0usize;
    let mut literal_count = 0usize;
    let mut mapping_count = 0usize;
    {
        let mut ins_concept =
            w.db.prepare("INSERT INTO concept VALUES (?1, 1, ?2, ?3, ?4)")
                .map_err(|e| e.to_string())?;
        let mut ins_item = w
            .db
            .prepare(
                "INSERT INTO item (id,concept_id,kind,external_id,cs_id,language,use_id,text,active,preferred,rank) \
                 VALUES (?1,?2,0,NULL,1,?3,NULL,?4,1,?5,NULL)",
            )
            .map_err(|e| e.to_string())?;
        let mut ins_lit =
            w.db.prepare("INSERT OR IGNORE INTO literal (subject_id, property_id, group_id, value, active) VALUES (?1, ?2, 0, ?3, 1)")
                .map_err(|e| e.to_string())?;
        let mut ins_map =
            w.db.prepare(
                "INSERT OR IGNORE INTO mapping VALUES (?1, ?2, ?3, NULL, ?4, NULL, 'equivalent')",
            )
            .map_err(|e| e.to_string())?;

        let pid_domain = pid["domain-id"];
        let pid_class = pid["concept-class-id"];
        let pid_standard = pid["standard-concept"];
        let pid_vocab = pid["vocabulary-id"];
        let pid_class_key = pid["concept-class-concept-id"];
        let pid_domain_key = pid["domain-concept-id"];
        let pid_start = pid["valid-start-date"];
        let pid_end = pid["valid-end-date"];
        let pid_vocab_key = pid["vocabulary-concept-id"];
        let pid_invalid = pid["invalid-reason"];

        let mut next_item_id = n as i64;
        for (i, row) in concepts.iter().enumerate() {
            let c = (i + 1) as i64;
            let disp = row.name.as_deref().unwrap_or("");
            ins_concept
                .execute(params![
                    c,
                    row.concept_id.to_string(),
                    i64::from(is_active(row)),
                    disp
                ])
                .map_err(|e| e.to_string())?;

            if !disp.is_empty() {
                next_item_id += 1;
                ins_item
                    .execute(params![next_item_id, c, "en", disp, 1i64])
                    .map_err(|e| e.to_string())?;
                designation_count += 1;
            }
            if let Some(syns) = synonyms.get(&row.concept_id) {
                for (text, language) in syns {
                    next_item_id += 1;
                    ins_item
                        .execute(params![next_item_id, c, *language, text, 0i64])
                        .map_err(|e| e.to_string())?;
                    designation_count += 1;
                }
            }

            let mut emit_lit = |p: i64, val: &str| -> Result<()> {
                ins_lit
                    .execute(params![c, p, val])
                    .map_err(|e| e.to_string())?;
                literal_count += 1;
                Ok(())
            };

            if let Some(ref v) = row.domain {
                emit_lit(pid_domain, v)?;
            }
            if let Some(ref v) = row.concept_class {
                emit_lit(pid_class, v)?;
            }
            let std_val = row
                .standard
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("NS");
            emit_lit(pid_standard, std_val)?;
            if let Some(ref v) = row.vocabulary {
                emit_lit(pid_vocab, v)?;
            }
            emit_lit(pid_class_key, &row.class_key.to_string())?;
            emit_lit(pid_domain_key, &row.domain_key.to_string())?;
            if let Some(ref v) = row.valid_start {
                let d = format_date(v);
                emit_lit(pid_start, &d)?;
            }
            if let Some(ref v) = row.valid_end {
                let d = format_date(v);
                emit_lit(pid_end, &d)?;
            }
            emit_lit(pid_vocab_key, &row.vocabulary_key.to_string())?;
            if let Some(v) = row.invalid_reason.as_deref().filter(|s| !s.is_empty()) {
                emit_lit(pid_invalid, v)?;
            }

            if let Some(sc) = row.source_code.as_deref().filter(|s| !s.is_empty())
                && let Some(uri) = vocabulary_uri(row.vocabulary_key)
            {
                ins_map
                    .execute(params![c, source_code_pid, uri, sc])
                    .map_err(|e| e.to_string())?;
                mapping_count += 1;
            }
        }
    }
    drop(synonyms);

    // Relationships (cs-omop.js #addRelationships): forward by relationship_id, then reverse by
    // reverse_relationship_id where the other concept was not already a forward target.
    let mut rel_code_intern: HashMap<String, u32> = HashMap::new();
    let mut rel_codes: Vec<String> = Vec::new();
    let mut intern_rel = |s: Option<String>| -> Option<u32> {
        let s = s.filter(|x| !x.is_empty())?;
        if let Some(&idx) = rel_code_intern.get(&s) {
            Some(idx)
        } else {
            let idx = rel_codes.len() as u32;
            rel_codes.push(s.clone());
            rel_code_intern.insert(s, idx);
            Some(idx)
        }
    };

    let mut rel_names: HashMap<i64, (Option<u32>, Option<u32>)> = HashMap::new();
    {
        let mut stmt = src
            .prepare(
                "SELECT relationship_concept_id, relationship_id, reverse_relationship_id \
                 FROM Relationships",
            )
            .map_err(|e| e.to_string())?;
        let mut q = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            let key: i64 = r.get(0).map_err(|e| e.to_string())?;
            let fwd = intern_rel(sql_to_opt_string(r.get_ref(1).map_err(|e| e.to_string())?)?);
            let rev = intern_rel(sql_to_opt_string(r.get_ref(2).map_err(|e| e.to_string())?)?);
            rel_names.insert(key, (fwd, rev));
        }
    }

    let mut links: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
    let mut forward_targets: HashMap<u32, HashSet<u32>> = HashMap::new();
    // (b_raw, a_raw, rel_key, rowid, a, b, rev_code)
    let mut reverse_rels: Vec<(i64, i64, i64, i64, u32, u32, u32)> = Vec::new();
    {
        // Classic `cs-omop.js` `#addRelationships` scans `ConceptRelationships` via covering
        // index `Forward(concept_id_1, concept_id_2, relationship_id)` for forward links and
        // `Reverse(concept_id_2, concept_id_1, relationship_id)` for reverse links.
        let mut stmt = src
            .prepare(
                "SELECT concept_id_1, concept_id_2, relationship_id, rowid \
                 FROM ConceptRelationships \
                 ORDER BY concept_id_1, concept_id_2, relationship_id, rowid",
            )
            .map_err(|e| e.to_string())?;
        let mut q = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            let a_raw: i64 = r.get(0).map_err(|e| e.to_string())?;
            let b_raw: i64 = r.get(1).map_err(|e| e.to_string())?;
            let key: i64 = r.get(2).map_err(|e| e.to_string())?;
            let rowid: i64 = r.get(3).map_err(|e| e.to_string())?;
            if let (Some(&a), Some(&b), Some(&(fwd, rev))) = (
                cid_map.get(&a_raw),
                cid_map.get(&b_raw),
                rel_names.get(&key),
            ) {
                if let Some(f) = fwd {
                    links.entry(a).or_default().push((f, b));
                    forward_targets.entry(a).or_default().insert(b);
                }
                if let Some(r_code) = rev {
                    reverse_rels.push((b_raw, a_raw, key, rowid, a, b, r_code));
                }
            }
        }
    }

    reverse_rels.sort_unstable_by(|x, y| {
        x.0.cmp(&y.0)
            .then_with(|| x.1.cmp(&y.1))
            .then_with(|| x.2.cmp(&y.2))
            .then_with(|| x.3.cmp(&y.3))
    });
    for (_, _, _, _, a, b, r_code) in reverse_rels {
        if !forward_targets.get(&b).is_some_and(|s| s.contains(&a)) {
            links.entry(b).or_default().push((r_code, a));
        }
    }
    drop(forward_targets);

    let mut used_rel_codes: Vec<u32> = {
        let mut seen = vec![false; rel_codes.len()];
        for targets in links.values() {
            for &(code_idx, _) in targets {
                seen[code_idx as usize] = true;
            }
        }
        seen.into_iter()
            .enumerate()
            .filter_map(|(i, used)| used.then_some(i as u32))
            .collect()
    };
    used_rel_codes.sort_by(|&a, &b| rel_codes[a as usize].cmp(&rel_codes[b as usize]));

    let mut link_pid_by_idx: Vec<i64> = vec![0; rel_codes.len()];
    let rel_count = used_rel_codes.len();
    for code_idx in used_rel_codes {
        let code = &rel_codes[code_idx as usize];
        link_pid_by_idx[code_idx as usize] =
            w.add_property(PropertySpec::new(code, "link").filterable(false));
    }

    let mut subjects: Vec<u32> = links.keys().copied().collect();
    subjects.sort_unstable();

    let mut link_count = 0usize;
    {
        let mut ins_link =
            w.db.prepare("INSERT OR IGNORE INTO link VALUES (?1, ?2, 0, ?3, 1, ?4)")
                .map_err(|e| e.to_string())?;
        let mut seen: HashSet<(u32, u32)> = HashSet::new();
        let mut subj_rows: Vec<(i64, u32, i64)> = Vec::new();
        for subject in subjects {
            let Some(targets) = links.remove(&subject) else {
                continue;
            };
            seen.clear();
            subj_rows.clear();
            for (seq, (code_idx, target)) in targets.into_iter().enumerate() {
                if seen.insert((code_idx, target)) {
                    subj_rows.push((link_pid_by_idx[code_idx as usize], target, seq as i64));
                }
            }
            subj_rows.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            for (prop_id, target, seq) in &subj_rows {
                ins_link
                    .execute(params![subject as i64, prop_id, *target as i64, seq])
                    .map_err(|e| e.to_string())?;
                link_count += 1;
            }
        }
    }

    let walk: Vec<u32> = (1..=n as u32).collect();
    w.write_order("walk", &walk, Some(n))?;
    {
        // The stored order (`order.expansion` `stored`): cs-omop.js lists a `domain` selection
        // from `Concepts` with no ORDER BY, so in source `Concepts.rowid` order.
        let mut by_rowid: Vec<(i64, u32)> = concepts
            .iter()
            .enumerate()
            .map(|(i, c)| (c.rowid, (i + 1) as u32))
            .collect();
        by_rowid.sort_unstable_by_key(|&(rowid, _)| rowid);
        let rowid_order: Vec<u32> = by_rowid.into_iter().map(|(_, c)| c).collect();
        let mut rank = vec![0u32; n + 1];
        for (pos, &c) in rowid_order.iter().enumerate() {
            rank[c as usize] = pos as u32;
        }
        let mut ids = Vec::with_capacity(n + 1);
        ids.extend_from_slice(&rowid_order);
        ids.push(0);
        w.write_order("ids", &ids, None)?;
        w.write_order("rank", &rank, None)?;
    }

    let summary = json!({
        "concepts": n,
        "designations": designation_count,
        "literals": literal_count,
        "mappings": mapping_count,
        "links": link_count,
        "relationships": rel_count,
        "skippedConcepts": total_concepts.saturating_sub(n),
    });
    w.set_rules(catalog_rule);
    let done = w.finish("fhirsmith-next tx-import omop", &[src_info], &summary)?;

    let mut out = Map::new();
    out.insert("path".into(), json!(dest.display().to_string()));
    out.insert("version".into(), json!(version));
    if let Some(obj) = summary.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), v.clone());
        }
    }
    if let Some(obj) = done.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), v.clone());
        }
    }
    let elapsed = (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    out.insert("seconds".into(), json!(elapsed));
    Ok(Value::Object(out))
}

/// The meta keys every OMOP file gets.
/// cs-omop.js maps: target system, key.
pub const IMPLICIT_MAPS: &[(&str, &str)] = &[
    ("http://hl7.org/fhir/sid/icd-9-cm", "5046"),
    ("http://snomed.info/sct", "44819097"),
    ("http://hl7.org/fhir/sid/icd-10-cm", "44819098"),
    ("http://www.ama-assn.org/go/cpt", "44819100"),
    (
        "http://terminology.hl7.org/CodeSystem/HCPCS-all-codes",
        "44819101",
    ),
    ("http://loinc.org", "44819102"),
    ("http://www.nlm.nih.gov/research/umls/rxnorm", "44819104"),
    ("http://hl7.org/fhir/sid/ndc", "44819105"),
    ("http://unitsofmeasure.org", "44819107"),
    ("http://nucc.org/provider-taxonomy", "44819137"),
    ("http://www.whocc.no/atc", "44819117"),
];

/// The importer's catalog rule for a property: a link's value is
/// reported as a Coding with the target's display (cs-omop.js).
pub fn catalog_rule(_code: &str, shape: &str) -> crate::writer::CatalogRule {
    crate::writer::CatalogRule {
        presentation: (shape == "link").then_some(r#"{"value":"coding"}"#),
        ..Default::default()
    }
}

/// OMOP's FHIR reading (docs/format-round4-spec.md 7.7).
pub fn reading() -> crate::reading::SystemReading {
    use crate::reading::{Filters, Row, Sel, SystemReading, filter, ranked};
    const ORDER: &[&str] = &[
        "domain-id",
        "concept-class-id",
        "standard-concept",
        "vocabulary-id",
        "concept-class-concept-id",
        "domain-concept-id",
        "valid-start-date",
        "valid-end-date",
        "source-concept-code",
        "vocabulary-concept-id",
        "invalid-reason",
    ];
    let mut rows: Vec<Row> = vec![Row {
        shape: Some("mapping"),
        ..ranked(Sel::Code("source-concept-code"), 8)
    }];
    rows.extend(
        ORDER
            .iter()
            .enumerate()
            .map(|(i, code)| ranked(Sel::Code(code), i as i64)),
    );
    SystemReading {
        rows,
        filters: vec![Filters::Row(
            filter("domain", &["="], "domain-id")
                .where_literal(json!({"standard-concept": "S"}))
                .exact(),
        )],
        meta: vec![
            (
                "conceptStatus",
                json!([{"property": "invalid-reason", "values": {"D": ["inactive"], "U": ["inactive"]}}]),
            ),
            ("expansionLimits", json!({"wholeSystem": "refuse"})),
            (
                "order",
                json!({"expansion": ["stored"], "links": ["stored", "property-id", "code"]}),
            ),
            ("version", json!({"match": "prefix"})),
            (
                "implicitValueSets",
                json!([
                    {"url": "https://fhir-terminology.ohdsi.org/ValueSet", "name": "OMOPDomain",
                     "include": {"filter": [{"property": "domain", "op": "=", "value": ""}]}},
                    {"url": "https://fhir-terminology.ohdsi.org/ValueSet/{v}", "name": "OMOPDomain{v}",
                     "include": {"filter": [{"property": "domain", "op": "=", "value": "{v}"}]}}
                ]),
            ),
            (
                "implicitMaps",
                // (cs-omop.js translates OMOP concepts only, never into OMOP)
                json!({"base": format!("{SYSTEM}/ConceptMap/"), "maps": IMPLICIT_MAPS, "used": "to-",
                    "forwardOnly": true}),
            ),
            (
                "compatibility",
                json!({"lookupNameIsTitle": true,
                    // (cs-omop.js filterLocate and filterCheck; a whole-system include is the
                    // typed CODESYSTEM_TOO_LARGE_TO_ITERATE refusal, `expansionLimits`)
                    "filterUnknownCodeMessageId": {"id": FILTER_CODE_NOT_IN_VALUE_SET, "params": ["code"]},
                    "filterRejectMessageId": {"id": FILTER_CODE_NOT_IN_VALUE_SET, "params": ["code"]},
                    "translationDisplayIsSourceDisplay": true}),
            ),
        ],
        ..Default::default()
    }
}

pub fn meta() -> Vec<(&'static str, String)> {
    vec![
        ("behaviour.displayLanguage", json!("en-US").to_string()),
        ("behaviour.implicitValueSets", json!("omop").to_string()),
        // the one filter cs-omop.js takes: `domain = X`, the standard concepts of domain X
        (
            "behaviour.filters",
            json!([{"code": "domain", "operator": ["="], "property": "domain-id",
                "where": {"standard-concept": "S"}}])
            .to_string(),
        ),
        ("behaviour.wholeSystem", json!("refuse").to_string()),
        (
            "behaviour.filterLocateMessage",
            json!("Code '{code}' is not in the value set").to_string(),
        ),
        (
            "behaviour.filterCheckMessage",
            json!("Code '{code}' is not in the value set").to_string(),
        ),
        // the order $lookup lists properties in (cs-omop.js)
        (
            "behaviour.lookupOrder",
            json!({"ranks": {"domain-id": 0, "concept-class-id": 1, "standard-concept": 2, "vocabulary-id": 3, "concept-class-concept-id": 4, "domain-concept-id": 5, "valid-start-date": 6, "valid-end-date": 7, "source-concept-code": 8, "vocabulary-concept-id": 9, "invalid-reason": 10}, "other": 11}).to_string(),
        ),
        // the implicit concept maps, one per vocabulary cs-omop.js maps to, rows or not
        (
            "behaviour.implicitMaps",
            json!({"base": format!("{SYSTEM}/ConceptMap/"), "maps": IMPLICIT_MAPS, "used": "to-"})
                .to_string(),
        ),
        // the names text search reads: the designations
        (
            "ix.ix_word.names",
            r#"{"items":{"designations":true}}"#.to_owned(),
        ),
        ("searchTieBreak", "code".to_owned()),
        ("behaviour.preferredForLanguage", json!(true).to_string()),
        ("behaviour.lookupName", json!("title").to_string()),
        ("behaviour.versionAlgorithm", json!("date").to_string()),
        ("linkOrder", "target-int".to_owned()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A FHIRsmith OMOP source whose `Concepts` rows are stored out of concept_id order.
    fn source(path: &Path) {
        let db = Connection::open(path).unwrap();
        db.execute_batch(
            "CREATE TABLE Relationships (relationship_concept_id bigint NOT NULL PRIMARY KEY,
               relationship_id varchar(20), relationship_name varchar(116), is_hierarchical int,
               defines_ancestry int, reverse_relationship_id varchar(45));
             CREATE TABLE Vocabularies (vocabulary_concept_id bigint NOT NULL PRIMARY KEY,
               vocabulary_id varchar(20), vocabulary_name varchar(102), vocabulary_reference varchar(142),
               vocabulary_version varchar(108));
             CREATE TABLE Domains (domain_concept_id bigint NOT NULL PRIMARY KEY, domain_id varchar(19),
               domain_name varchar(101));
             CREATE TABLE ConceptClasses (concept_class_concept_id bigint NOT NULL PRIMARY KEY,
               concept_class_id varchar(20), concept_class_name varchar(99));
             CREATE TABLE Concepts (concept_id bigint NOT NULL, concept_name varchar(255), domain_id bigint,
               vocabulary_id bigint, concept_class_id bigint, standard_concept varchar(1),
               concept_code varchar(37), valid_start_date date, valid_end_date date,
               invalid_reason varchar(1), PRIMARY KEY (concept_id));
             CREATE TABLE ConceptSynonyms (concept_id bigint NOT NULL, concept_synonym_name varchar(1000),
               language_concept_id bigint);
             CREATE TABLE ConceptRelationships (concept_id_1 bigint NOT NULL, concept_id_2 bigint NOT NULL,
               relationship_id bigint NOT NULL, valid_start_date date, valid_end_date date,
               invalid_reason varchar(0));
             INSERT INTO Vocabularies VALUES (1, 'OMOP Extension', 'OMOP Extension', '', 'OMOP Extension 20240716'),
               (2, 'LOINC', 'LOINC', '', '2.77');
             INSERT INTO Domains VALUES (21, 'Measurement', 'Measurement');
             INSERT INTO ConceptClasses VALUES (31, 'Lab Test', 'Lab Test');
             INSERT INTO Concepts VALUES (3003181, 'c', 21, 2, 31, 'S', '1-1', '1970-01-01', '2099-12-31', NULL),
               (3000483, 'a', 21, 2, 31, 'S', '2-2', '1970-01-01', '2099-12-31', NULL),
               (4043089, 'd', 21, 2, 31, 'S', '3-3', '1970-01-01', '2099-12-31', NULL),
               (3000001, 'b', 21, 2, 31, 'S', '4-4', '1970-01-01', '2099-12-31', NULL);",
        )
        .unwrap();
    }

    fn order_array(db: &Connection, name: &str) -> Vec<u32> {
        let mut s = db
            .prepare("SELECT data FROM ix_order WHERE name=? ORDER BY block")
            .unwrap();
        let blocks: Vec<Vec<u8>> = s
            .query_map([name], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        blocks
            .concat()
            .chunks(4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .collect()
    }

    #[test]
    fn stored_order_is_the_source_row_order() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("omop_src.db");
        source(&src);
        let dest = dir.path().join("omop.db");
        convert(&src, &dest, None).unwrap();
        let db = open_readonly(&dest).unwrap();
        let order: Value = serde_json::from_str(
            &db.query_row("SELECT value FROM meta WHERE key='order'", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(order["expansion"], json!(["stored"]));
        let code_of = |id: u32| -> String {
            db.query_row("SELECT code FROM concept WHERE id=?", [id], |r| r.get(0))
                .unwrap()
        };
        // ids: the concepts in Concepts.rowid order, then 0
        let ids = order_array(&db, "ids");
        let listed: Vec<String> = ids[..4].iter().map(|&id| code_of(id)).collect();
        assert_eq!(listed, ["3003181", "3000483", "4043089", "3000001"]);
        assert_eq!(ids[4], 0);
        // rank[id] = place in that order
        let rank = order_array(&db, "rank");
        for (place, &id) in ids[..4].iter().enumerate() {
            assert_eq!(rank[id as usize], place as u32);
        }
        crate::verify::verify(&dest).unwrap();
    }

    /// Upstream `cddc3483` (`omop status fixes`, #475): concepts with `invalid_reason`
    /// `D` (deleted) or `U` (replaced by an update) are stored inactive (`active = 0`),
    /// numbered after active concepts, with no `statusReadingsIgnored` override.
    #[test]
    fn invalid_reason_d_and_u_mark_concepts_inactive() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("omop_src.db");
        source(&src);
        {
            let sdb = Connection::open(&src).unwrap();
            sdb.execute_batch(
                "INSERT INTO Concepts VALUES
                   (40485492, 'Deleted concept', 21, 2, 31, 'S', '5-5', '1970-01-01', '2020-01-01', 'D'),
                   (44790758, 'Updated concept', 21, 2, 31, 'S', '6-6', '1970-01-01', '2021-01-01', 'U');",
            )
            .unwrap();
        }
        let dest = dir.path().join("omop.db");
        convert(&src, &dest, None).unwrap();
        let db = open_readonly(&dest).unwrap();
        let (total, active): (i64, i64) = db
            .query_row(
                "SELECT concept_count, active_count FROM code_system WHERE cs_id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((total, active), (6, 4));
        let active_of = |code: &str| -> i64 {
            db.query_row("SELECT active FROM concept WHERE code=?", [code], |r| {
                r.get(0)
            })
            .unwrap()
        };
        assert_eq!(active_of("3000483"), 1);
        assert_eq!(active_of("40485492"), 0);
        assert_eq!(active_of("44790758"), 0);
        let compat: Value = serde_json::from_str(
            &db.query_row(
                "SELECT value FROM meta WHERE key='compatibility'",
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(compat.get("statusReadingsIgnored"), None);
        crate::verify::verify(&dest).unwrap();
    }
}
