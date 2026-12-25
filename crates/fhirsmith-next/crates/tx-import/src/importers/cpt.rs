//! FHIRsmith classic CPT database -> `tx-terminology/1` edition importer
//! (aligned with upstream `tx/importers/cpt-v2-common.js` and `import-cpt-v2-classic.module.js`,
//! following "Using CPT with HL7 Standards" https://terminology.hl7.org/CPT.html).

use super::sql_util::{sql_to_opt_string, sql_to_required_string};
use crate::writer::{
    PropertySpec, Result, Writer, check_dest_overwrite, open_readonly, source_info,
};
use rusqlite::{
    Connection, OptionalExtension, params,
    types::{Value as SqlValue, ValueRef},
};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

pub const SYSTEM: &str = "http://www.ama-assn.org/go/cpt";
pub const USE_SYSTEM: &str = "http://terminology.hl7.org/CodeSystem/cpt-descriptor-type";
const CONCEPT_PROPERTIES: &str = "http://hl7.org/fhir/concept-properties";

/// Fallback notice when a release year cannot be parsed from the version.
pub const NOTICE: &str = "This response content from CPT, which is copyright © 2002+ American Medical Association, and distributed by agreement between AMA and HL7.";

const CODE_KINDS: &[&str] = &["cat-I", "cat-II", "cat-III", "pla", "amaaa"];
const MODIFIER_KINDS: &[&str] = &["mod", "mod-hcpcs"];

const MODIFIER_FLAGS: &[(&str, &str)] = &[
    (
        "mod-cat-I-and-III",
        "True if the code is a 2-character CPT modifier code for use with Category I and Category III CPT codes (does not include HCPCS Level II modifiers)",
    ),
    (
        "mod-cat-II",
        "True if the code is a 2-character CPT modifier code for use with Category II CPT codes",
    ),
    (
        "mod-aps",
        "True if the code is a 2-character CPT Anesthesia Physical Status modifier code for use with CPT anesthesia codes",
    ),
    (
        "mod-hou",
        "True if the code is a 2-character CPT modifier code approved for hospital outpatient use",
    ),
];

const USES: &[(&str, &str)] = &[
    ("medium", "Medium descriptor"),
    ("short", "Short descriptor"),
    ("consumer", "Consumer friendly descriptor"),
    ("clinician", "Clinician descriptor"),
];

fn e(err: rusqlite::Error) -> String {
    err.to_string()
}

fn is_code(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 5
        && b[..4].iter().all(u8::is_ascii_digit)
        && (b[4].is_ascii_digit() || b[4].is_ascii_uppercase())
}

fn is_modifier_code(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 2
        && b.iter()
            .all(|ch| ch.is_ascii_digit() || ch.is_ascii_uppercase())
}

fn kind_of_code(code: &str) -> Option<&'static str> {
    let last = *code.as_bytes().get(4)?;
    if last.is_ascii_digit() {
        return Some("cat-I");
    }
    match last {
        b'F' => Some("cat-II"),
        b'T' => Some("cat-III"),
        b'U' => Some("pla"),
        b'M' => Some("amaaa"),
        b'A' => Some("cat-I"),
        _ => None,
    }
}

fn classic_modifier_flag(old: &str) -> Option<&'static str> {
    match old {
        "general" => Some("mod-cat-I-and-III"),
        "cat-1" => Some("mod-hou"),
        "physical-status" => Some("mod-aps"),
        "cat-2" => Some("mod-cat-II"),
        _ => None,
    }
}

fn classic_use(old: &str) -> Option<&'static str> {
    match old {
        "med" => Some("medium"),
        "short" => Some("short"),
        "consumer" => Some("consumer"),
        "clinician" => Some("clinician"),
        _ => None,
    }
}

/// Validate a CPT version (`YYYY` or `YYYY-N`) and return the release year.
pub fn check_version(version: &str) -> Result<u32> {
    let b = version.as_bytes();
    let ok = b.len() >= 4
        && b[..4].iter().all(u8::is_ascii_digit)
        && (b.len() == 4 || (b.len() == 6 && b[4] == b'-' && (b'1'..=b'9').contains(&b[5])));
    if !ok {
        return Err(format!(
            "\"{version}\" is not a CPT version: YYYY for the annual release (2027), YYYY-N for an update of it (2027-1)"
        ));
    }
    version[..4]
        .parse::<u32>()
        .map_err(|_| format!("invalid CPT year in '{version}'"))
}

/// AMA copyright notice for release year `release_year` (`copyrightOf` in `cpt-v2-common.js`).
pub fn copyright_of(release_year: u32) -> String {
    format!(
        "This material contains content from CPT® Copyright {} American Medical Association. All rights reserved. AMA and CPT are registered trademarks of the American Medical Association.",
        release_year.saturating_sub(1)
    )
}

/// `cs-cpt.js #loadVersion`: `Information` row `version` (empty when absent).
fn version_of(src: &Connection) -> Result<String> {
    let raw: Option<SqlValue> = src
        .query_row(
            "SELECT value FROM Information WHERE name='version'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(e)?;
    let parsed = match raw {
        Some(v) => sql_to_opt_string(ValueRef::from(&v))?,
        None => None,
    };
    Ok(parsed.unwrap_or_default())
}

/// Whether `src` has the tables of FHIRsmith's classic CPT database.
pub fn is_cpt_database(src: &Connection) -> bool {
    src.query_row(
        "SELECT count(*)=4 FROM sqlite_master WHERE type='table' AND name IN ('Information','Concepts','Designations','Properties')",
        [],
        |r| r.get::<_, bool>(0),
    )
    .unwrap_or(false)
}

struct CptConcept {
    code: String,
    kind: &'static str,
    is_modifier: bool,
    display: String,
    definition: Option<String>,
    flags: Vec<&'static str>,
    designations: Vec<(&'static str, String)>,
}

/// Convert a classic FHIRsmith CPT database into a `tx-terminology/1` edition file following
/// HL7 CPT v2 (`cpt-v2-common.js` / `import-cpt-v2-classic.module.js`).
pub fn convert(
    source: &Path,
    dest_dir_or_file: &Path,
    name_override: Option<&str>,
) -> Result<Value> {
    let t0 = Instant::now();
    let src_info = source_info(source)?;
    let src = open_readonly(source)?;
    if !is_cpt_database(&src) {
        return Err(format!(
            "{}: not a FHIRsmith CPT database (tables Information, Concepts, Designations, Properties)",
            source.display()
        ));
    }
    let version = version_of(&src)?;
    if version.is_empty() {
        return Err(format!(
            "{}: the CPT database has no Information version",
            source.display()
        ));
    }
    let copyright = match check_version(&version) {
        Ok(year) => copyright_of(year),
        Err(_) => NOTICE.to_owned(),
    };

    let dest = if dest_dir_or_file.extension().and_then(|x| x.to_str()) == Some("db") {
        dest_dir_or_file.to_path_buf()
    } else {
        std::fs::create_dir_all(dest_dir_or_file)
            .map_err(|x| format!("{}: {x}", dest_dir_or_file.display()))?;
        let fname = name_override
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("cpt-{version}-t1.db"));
        dest_dir_or_file.join(fname)
    };
    check_dest_overwrite(&dest)?;

    let mut kinds_by_code: HashMap<String, Vec<String>> = HashMap::new();
    {
        let mut q = src
            .prepare("SELECT code, value FROM Properties WHERE name='kind' ORDER BY rowid")
            .map_err(e)?;
        let mut rows = q.query([]).map_err(e)?;
        while let Some(r) = rows.next().map_err(e)? {
            let code: String = r.get(0).map_err(e)?;
            let val: String = r.get(1).map_err(e)?;
            kinds_by_code.entry(code).or_default().push(val);
        }
    }

    let mut desigs_by_code: HashMap<String, Vec<(String, String)>> = HashMap::new();
    {
        let mut q = src
            .prepare("SELECT code, type, value FROM Designations ORDER BY rowid")
            .map_err(e)?;
        let mut rows = q.query([]).map_err(e)?;
        while let Some(r) = rows.next().map_err(e)? {
            let code: String = r.get(0).map_err(e)?;
            let dtype: String = r.get(1).map_err(e)?;
            let text: String = r.get(2).map_err(e)?;
            desigs_by_code.entry(code).or_default().push((dtype, text));
        }
    }

    let mut concepts: Vec<CptConcept> = Vec::new();
    let mut seen_codes: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut left_out = 0usize;
    {
        let mut q = src
            .prepare("SELECT code, coalesce(modifier,0) FROM Concepts ORDER BY rowid")
            .map_err(e)?;
        let mut rows = q.query([]).map_err(e)?;
        while let Some(r) = rows.next().map_err(e)? {
            let code = sql_to_required_string(r.get_ref(0).map_err(e)?, "Concepts.code")?;
            if !seen_codes.insert(code.clone()) {
                return Err(format!("duplicate CPT code '{code}' in Concepts"));
            }
            let is_mod = r.get::<_, i64>(1).map_err(e)? == 1;
            let old = kinds_by_code.get(&code).map(Vec::as_slice).unwrap_or(&[]);
            let texts = desigs_by_code.get(&code).map(Vec::as_slice).unwrap_or(&[]);
            let text = texts
                .iter()
                .find(|(t, _)| t == "display")
                .or_else(|| texts.first())
                .map(|(_, v)| v.as_str())
                .unwrap_or("");
            if old.iter().any(|k| k == "metadata") || text.is_empty() {
                left_out += 1;
                continue;
            }
            let designations: Vec<(&'static str, String)> = texts
                .iter()
                .filter_map(|(t, v)| classic_use(t).map(|u| (u, v.clone())))
                .collect();
            if is_mod {
                if !is_modifier_code(&code) {
                    return Err(format!("{code} is not a CPT modifier"));
                }
                let is_hcpcs = old.iter().any(|k| k == "hcpcs");
                let is_phys = old.iter().any(|k| k == "physical-status");
                let split_at = if is_hcpcs || is_phys {
                    None
                } else {
                    text.find(": ").filter(|&i| i > 0)
                };
                let (display, definition) = match split_at {
                    Some(at) => (
                        text[..at].to_owned(),
                        Some(text[at + 2..].trim().to_owned()).filter(|s| !s.is_empty()),
                    ),
                    None => (text.to_owned(), None),
                };
                let mut flags = Vec::new();
                for k in old {
                    if let Some(f) = classic_modifier_flag(k)
                        && !flags.contains(&f)
                    {
                        flags.push(f);
                    }
                }
                concepts.push(CptConcept {
                    code,
                    kind: if is_hcpcs { "mod-hcpcs" } else { "mod" },
                    is_modifier: true,
                    display,
                    definition,
                    flags,
                    designations,
                });
            } else {
                if !is_code(&code) {
                    return Err(format!("{code} is not a CPT code"));
                }
                let kind = kind_of_code(&code).ok_or_else(|| {
                    format!("{code} ends with a letter this importer has no kind for")
                })?;
                concepts.push(CptConcept {
                    code,
                    kind,
                    is_modifier: false,
                    display: text.to_owned(),
                    definition: None,
                    flags: Vec::new(),
                    designations,
                });
            }
        }
    }

    let n = concepts.len();
    let mut w = Writer::create(&dest)?;
    let resource = json!({
        "resourceType": "CodeSystem",
        "id": format!("x-cpt{version}"),
        "url": SYSTEM,
        "version": version,
        "name": "CPT",
        "title": "Current Procedural Terminology (CPT®)",
        "status": "active",
        "publisher": "American Medical Association",
        "content": "complete",
        "copyright": copyright,
    });
    w.db.execute(
        "INSERT INTO code_system (cs_id,uri,version,name,title,description,release_date,content,\
         case_sensitive,default_language,compositional,served,concept_count,active_count,resource) \
         VALUES (1,?1,?2,'CPT','Current Procedural Terminology (CPT®)',NULL,NULL,'complete',1,'en',1,1,?3,?3,?4)",
        params![SYSTEM, &version, n as i64, resource.to_string()],
    )
    .map_err(e)?;

    for (key, value) in meta() {
        w.set_meta(key, value);
    }

    // Properties matching `cpt-v2-common.js`
    let kind_pid = w.add_property(
        PropertySpec::new("kind", "literal")
            .fhir_type("code")
            .display("The type or category the code belongs to")
            .filterable(true)
            .filter_ops(&["=", "in", "not-in"]),
    );
    let mut flag_pids: HashMap<&'static str, i64> = HashMap::new();
    for &(code, display) in MODIFIER_FLAGS {
        let pid = w.add_property(
            PropertySpec::new(code, "literal")
                .fhir_type("boolean")
                .display(display)
                .filterable(false),
        );
        flag_pids.insert(code, pid);
    }
    let _inactive_pid = w.add_property(
        PropertySpec::new("inactive", "reading")
            .fhir_type("boolean")
            .uri(&format!("{CONCEPT_PROPERTIES}#inactive"))
            .display("True if the code has been identified by the CPT Editorial Panel as no longer intended for use")
            .filterable(false),
    );
    let modifier_pid = w.add_property(
        PropertySpec::new("modifier", "literal")
            .fhir_type("string")
            .filterable(true)
            .filter_ops(&["="]),
    );

    // Item uses for CPT descriptor types
    let mut use_ids: HashMap<&'static str, i64> = HashMap::new();
    for (idx, &(code, display)) in USES.iter().enumerate() {
        let uid = (idx + 1) as i64;
        w.db.execute(
            "INSERT INTO item_use (use_id, system, code, display) VALUES (?1, ?2, ?3, ?4)",
            params![uid, USE_SYSTEM, code, display],
        )
        .map_err(e)?;
        use_ids.insert(code, uid);
    }

    let mut desig_count = 0usize;
    let mut mod_count = 0usize;
    {
        let mut ins_concept =
            w.db.prepare("INSERT INTO concept VALUES (?1, 1, ?2, 1, ?3)")
                .map_err(e)?;
        let mut ins_item = w
            .db
            .prepare(
                "INSERT INTO item (id,concept_id,kind,external_id,cs_id,language,use_id,text,active,preferred,rank) \
                 VALUES (?1,?2,?3,NULL,1,'en',?4,?5,1,?6,NULL)",
            )
            .map_err(e)?;
        let mut ins_lit = w
            .db
            .prepare(
                "INSERT INTO literal (subject_id, property_id, group_id, value, active) \
                 VALUES (?1, ?2, 0, ?3, 1)",
            )
            .map_err(e)?;
        let mut next_item = n as i64;
        for (i, c) in concepts.iter().enumerate() {
            let cid = (i + 1) as i64;
            if c.is_modifier {
                mod_count += 1;
            }
            ins_concept
                .execute(params![cid, &c.code, &c.display])
                .map_err(e)?;
            ins_lit.execute(params![cid, kind_pid, c.kind]).map_err(e)?;
            ins_lit
                .execute(params![
                    cid,
                    modifier_pid,
                    if c.is_modifier { "true" } else { "false" }
                ])
                .map_err(e)?;
            for &flag in &c.flags {
                let fpid = flag_pids[flag];
                ins_lit.execute(params![cid, fpid, "true"]).map_err(e)?;
            }
            if let Some(ref def) = c.definition {
                next_item += 1;
                ins_item
                    .execute(params![next_item, cid, 1, Option::<i64>::None, def, 1])
                    .map_err(e)?;
            }
            for (use_code, text) in &c.designations {
                next_item += 1;
                let uid = use_ids[use_code];
                ins_item
                    .execute(params![next_item, cid, 0, Some(uid), text, 0])
                    .map_err(e)?;
                desig_count += 1;
            }
        }
    }

    let walk: Vec<u32> = (1..=n as u32).collect();
    w.write_order("walk", &walk, Some(n))?;

    let summary = json!({
        "concepts": n,
        "codes": n - mod_count,
        "modifiers": mod_count,
        "designations": desig_count,
        "conceptsLeftOut": left_out,
    });
    w.set_rules(catalog_rule);
    let done = w.finish("fhirsmith-next tx-import cpt", &[src_info], &summary)?;

    let mut out = Map::new();
    out.insert("path".into(), json!(dest.display().to_string()));
    out.insert("version".into(), json!(version));
    for obj in [summary.as_object(), done.as_object()]
        .into_iter()
        .flatten()
    {
        for (k, v) in obj {
            out.insert(k.clone(), v.clone());
        }
    }
    let elapsed = (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    out.insert("seconds".into(), json!(elapsed));
    Ok(Value::Object(out))
}

/// CPT's FHIR reading (`cpt-v2-common.js`).
pub fn reading() -> crate::reading::SystemReading {
    use crate::reading::{Filters, Sel, SystemReading, filter, never, ranked};
    let mut rows = vec![ranked(Sel::Code("kind"), 0)];
    for (idx, &(flag, _)) in MODIFIER_FLAGS.iter().enumerate() {
        rows.push(ranked(Sel::Code(flag), (idx + 1) as i64));
    }
    rows.push(ranked(Sel::Code("inactive"), (MODIFIER_FLAGS.len() + 1) as i64));
    rows.push(never(Sel::Code("modifier")));

    let all_kinds: Vec<&str> = CODE_KINDS
        .iter()
        .chain(MODIFIER_KINDS.iter())
        .copied()
        .chain(std::iter::once("expression"))
        .collect();
    let mut filters = vec![
        filter("kind", &["=", "in", "not-in"], "kind")
            .reads_many(&["kind", "grammar"])
            .exact()
            .allowed(&all_kinds),
    ];
    for &(flag, _) in MODIFIER_FLAGS {
        filters.push(filter(flag, &["="], "grammar").allowed(&["true", "false"]));
    }
    filters.push(filter("code", &["in"], "grammar"));
    filters.push(filter("modifier", &["="], "modifier").allowed(&["true", "false"]));
    filters.push(filter("modified", &["="], "grammar").allowed(&["true", "false"]));

    SystemReading {
        rows,
        filters: filters.into_iter().map(Filters::Row).collect(),
        meta: vec![
            ("order", json!({"literals": ["stored"]})),
            ("expansionLimits", json!({"maxCodes": 1000})),
            ("version", json!({"match": "prefix"})),
            ("grammar", json!("cpt")),
            ("compatibility", json!({"lookupListsCopyright": true})),
        ],
        ..Default::default()
    }
}

/// The meta keys every CPT file gets before `fhir-reading` applies.
pub fn meta() -> Vec<(&'static str, String)> {
    vec![
        ("behaviour.grammar", json!("cpt").to_string()),
        ("behaviour.expansionLimit", json!(1000).to_string()),
        ("behaviour.lookupCopyright", json!(true).to_string()),
    ]
}

fn report_of(code: &str, _shape: &str) -> Option<&'static str> {
    (code == "modifier").then_some("never")
}

pub fn catalog_rule(code: &str, shape: &str) -> crate::writer::CatalogRule {
    crate::writer::CatalogRule {
        report: report_of(code, shape),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synthetic classic CPT database using valid 5-char codes and 2-char modifiers.
    pub(crate) fn synthetic(path: &Path) {
        let db = Connection::open(path).unwrap();
        db.execute_batch(
            "CREATE TABLE Information(name TEXT PRIMARY KEY,value TEXT);
             CREATE TABLE Concepts(code TEXT PRIMARY KEY,modifier INTEGER);
             CREATE TABLE Designations(code TEXT,type TEXT,sequence INTEGER,value TEXT,PRIMARY KEY(code,type,sequence));
             CREATE TABLE Properties(code TEXT,name TEXT,sequence INTEGER,value TEXT,PRIMARY KEY(code,name,sequence));
             INSERT INTO Information VALUES('version','2027-1'),('source','made up');
             INSERT INTO Concepts VALUES('23040',0),('0001F',0),('25',1),('1P',1),('LT',1),('META',0);
             INSERT INTO Designations VALUES
               ('23040','display',0,'Opening a joint'),
               ('23040','med',1,'OPEN JOINT'),
               ('23040','clinician',2,'Arthrotomy'),
               ('0001F','display',0,'A measure'),
               ('25','display',0,'Separate Service: It may be necessary.'),
               ('1P','display',0,'Exclusion: Medical reasons.'),
               ('LT','display',0,'Left side'),
               ('META','display',0,'Metadata');
             INSERT INTO Properties VALUES
               ('23040','kind',0,'code'),
               ('0001F','kind',0,'cat-2'),
               ('25','kind',0,'general'),('25','kind',1,'cat-1'),
               ('1P','kind',0,'cat-2'),
               ('LT','kind',0,'hcpcs'),
               ('META','kind',0,'metadata');",
        )
        .unwrap();
    }

    #[test]
    fn converts_classic_cpt_db_to_hl7_v2_schema() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("cpt.db");
        synthetic(&src);
        let dest = dir.path().join("cpt-t1.db");
        let summary = convert(&src, &dest, None).unwrap();
        assert_eq!(summary["concepts"], 5);
        assert_eq!(summary["modifiers"], 3);
        assert_eq!(summary["conceptsLeftOut"], 1);
        assert_eq!(summary["version"], "2027-1");

        let db = Connection::open(&dest).unwrap();
        let q = |sql: &str| -> Vec<String> {
            db.prepare(sql)
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .map(std::result::Result::unwrap)
                .collect()
        };
        assert_eq!(
            q("SELECT c.code||'='||l.value FROM concept c JOIN literal l ON l.subject_id=c.id JOIN property p ON p.id=l.property_id WHERE p.code='kind' ORDER BY c.id"),
            ["23040=cat-I", "0001F=cat-II", "25=mod", "1P=mod", "LT=mod-hcpcs"]
        );
        assert_eq!(
            q("SELECT c.code||':'||p.code FROM concept c JOIN literal l ON l.subject_id=c.id JOIN property p ON p.id=l.property_id WHERE p.code LIKE 'mod-%' ORDER BY c.id, p.id"),
            ["25:mod-cat-I-and-III", "25:mod-hou", "1P:mod-cat-II"]
        );
        assert_eq!(
            q("SELECT display FROM concept WHERE code='25'"),
            ["Separate Service"]
        );
        assert_eq!(
            q("SELECT i.text FROM item i JOIN concept c ON c.id=i.concept_id WHERE c.code='25' AND i.kind=1"),
            ["It may be necessary."]
        );
        assert_eq!(q("SELECT value FROM meta WHERE key='grammar'"), ["\"cpt\""]);
        assert_eq!(
            q("SELECT value FROM meta WHERE key='version'"),
            ["{\"match\":\"prefix\"}"]
        );

        let not_cpt = dir.path().join("other.db");
        Connection::open(&not_cpt)
            .unwrap()
            .execute("CREATE TABLE x(a)", [])
            .unwrap();
        assert!(
            convert(&not_cpt, &dir.path().join("x.db"), None)
                .unwrap_err()
                .contains("not a FHIRsmith CPT database")
        );
    }
}
