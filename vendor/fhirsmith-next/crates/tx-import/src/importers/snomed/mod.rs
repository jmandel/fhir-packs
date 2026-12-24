//! Pure-Rust FHIRsmith SNOMED CT binary `.cache` importer (formats v16–v21) into `tx-terminology/1`.
//!
//! Decodes `.cache` files directly (matching `tx/sct/structures.js`, `tx/importers/import-sct-v2-cache.module.js`,
//! and `tx/importers/sct-v2-common.js`), assigns active-first topological concept numbering, writes all
//! fact tables including description-level `descModuleId` and `descEffectiveTime` (`ecl-00341`),
//! computes derived `ix_order` `"walk"` and `ix_key` `"normalForm"` indexes, and finalizes via `Writer`.

mod cache;
mod convert;
mod normal_form;

pub use convert::convert;
pub(crate) use convert::fuzz_snomed_cache;

use crate::writer::{PropertySpec, Result};
use rusqlite::params;
use serde_json::json;

pub(super) const SCT: &str = "http://snomed.info/sct";
pub(super) const IS_A_U64: u64 = 116_680_003;
pub(super) const IS_A: &str = "116680003";
pub(super) const FSN_U64: u64 = 900_000_000_000_003_001;
pub(super) const SYNONYM_U64: u64 = 900_000_000_000_013_009;
pub(super) const SYNONYM: &str = "900000000000013009";
pub(super) const DEFINITION_U64: u64 = 900_000_000_000_550_004;
pub(super) const PREFERRED_U64: u64 = 900_000_000_000_548_007;
pub(super) const PREFERRED: &str = "900000000000548007";
pub(super) const LANGUAGE_TYPE_REFSET_U64: u64 = 900_000_000_000_506_000;
pub(super) const MODULE_DEPENDENCY_U64: u64 = 900_000_000_000_534_007;
pub(super) const PRIMITIVE_U64: u64 = 900_000_000_000_074_008;
pub(super) const DEFINED_U64: u64 = 900_000_000_000_073_002;
const US_ENGLISH: &str = "900000000000509007";
const GB_ENGLISH: &str = "900000000000508004";

/// meta `ix.ix_word.names`: the names the word index of this system holds.
pub const WORD_NAMES: &str = r#"{"items":{"active":true,"designations":true},"counts":true}"#;

/// Options controlling SNOMED CT `.cache` import.
#[derive(Clone, Debug)]
pub struct SnomedOptions {
    /// When true, compute and store SNOMED minimal normal forms in `ix_key` `"normalForm"`.
    pub normal_forms: bool,
    /// When true, proceed even if older-vintage cache defect checks report fatal defects.
    pub force: bool,
}

impl Default for SnomedOptions {
    fn default() -> Self {
        Self {
            normal_forms: true,
            force: false,
        }
    }
}

/// The name (and title) a SNOMED CT file shows for its edition (module): FHIRsmith's
/// (cs-snomed.js getEditionName), "SNOMED CT Unknown Edition" for a module it does not name.
/// The reader shows it as stored.
pub fn edition_name(edition: &str) -> String {
    match edition_info(edition) {
        Some((ename, _)) => format!("SNOMED CT {ename}"),
        None => "SNOMED CT Unknown Edition".to_owned(),
    }
}

pub(super) fn edition_info(edition: &str) -> Option<(&'static str, &'static str)> {
    Some(match edition {
        "900000000000207008" => ("International Edition", "Intl"),
        "31000003106" => ("Test Edition", "Test"),
        "449081005" => ("International Spanish Edition", "es"),
        "11000221109" => ("Argentinian Edition", "AR-es"),
        "32506021000036107" => ("Australian Edition (with drug extension)", "AU+"),
        "11000234105" => ("Austrian Edition", "AT"),
        "11000172109" => ("Belgian Edition", "BE"),
        "20621000087109" => ("Canadian English Edition", "CA-en"),
        "20611000087101" => ("Canadian Canadian French Edition", "CA-fr"),
        "554471000005108" => ("Danish Edition", "DK"),
        "11000279109" => ("Czech Edition", "CZ"),
        "11000181102" => ("Estonian Edition", "ET"),
        "11000229106" => ("Finnish Edition", "FI"),
        "11000274103" => ("German Edition", "DE"),
        "1121000189102" => ("Indian Edition", "IN"),
        "827022005" => ("IPS Terminology", "IPS"),
        "11000220105" => ("Irish Edition", "IE"),
        "11000146104" => ("Netherlands Edition", "NL"),
        "21000210109" => ("New Zealand Edition", "NZ"),
        "51000202101" => ("Norwegian Edition", "NO"),
        "11000267109" => ("Republic of Korea Edition (South Korea)", "KR"),
        "900000001000122104" => ("Spanish National Edition", "ES-es"),
        "45991000052106" => ("Swedish Edition", "SE"),
        "2011000195101" => ("Swiss Edition", "CH"),
        "83821000000107" => ("UK Edition", "UK"),
        "999000021000000109" => ("UK Clinical Edition", "UK-Clinical"),
        "5631000179106" => ("Uruguay Edition", "UY"),
        "731000124108" => ("US Edition", "US"),
        "11000339101" => ("Uzbekistan Edition", "UZ"),
        "21000325107" => ("Chilean Edition", "CL"),
        "5991000124107" => ("US Edition (with ICD-10-CM maps)", "US+"),
        "11010000107" => ("LOINC Module", "LOINC"),
        _ => return None,
    })
}

pub(super) fn explicit_display_refsets(edition: &str) -> Option<&'static [&'static str]> {
    Some(match edition {
        "900000000000207008" => &[US_ENGLISH],
        "31000003106" => &[US_ENGLISH],
        "731000124108" => &[US_ENGLISH],
        "5991000124107" => &[US_ENGLISH],
        "83821000000107" => &[GB_ENGLISH],
        "999000021000000109" => &[GB_ENGLISH],
        "32506021000036107" => &["32570271000036106", GB_ENGLISH, US_ENGLISH],
        "20621000087109" => &["19491000087109", US_ENGLISH, GB_ENGLISH],
        "21000210109" => &["271000210107", GB_ENGLISH, US_ENGLISH],
        "11000220105" => &["21000220103", GB_ENGLISH, US_ENGLISH],
        _ => return None,
    })
}

pub(super) fn display_refsets_for(edition: &str) -> &'static [&'static str] {
    explicit_display_refsets(edition).unwrap_or(&[US_ENGLISH, GB_ENGLISH])
}

/// The roles of SNOMED CT's description types (`item_use.role`).
pub const USE_ROLES: &[(&str, &str)] = &[
    ("900000000000003001", "fsn"),
    ("900000000000013009", "synonym"),
];

/// The meta keys every SNOMED CT file gets, whatever the release.
pub fn meta() -> Vec<(&'static str, String)> {
    vec![
        ("behaviour.displayLanguage", json!("en-US").to_string()),
        ("behaviour.declaresProperties", "false".to_owned()),
        ("behaviour.implicitValueSets", json!("snomed").to_string()),
        // plain answer facts (R3-8)
        ("behaviour.displayRegex", json!("designations").to_string()),
        ("behaviour.generalizesExcludesSelf", "true".to_owned()),
        ("behaviour.wholeActiveOnly", "true".to_owned()),
        ("behaviour.lookupDefinition", "false".to_owned()),
        (
            "behaviour.inactiveDesignations",
            json!("status").to_string(),
        ),
        ("behaviour.displayDesignation", json!("none").to_string()),
        // the order $lookup lists properties in (cs-snomed.js extendLookup)
        (
            "behaviour.lookupOrder",
            json!({"ranks": {"effectiveTime": 0, "parent": 1, "child": 2, "moduleId": 3,
                "sufficientlyDefined": 4, "semanticTag": 5}, "other": 6})
            .to_string(),
        ),
        ("behaviour.textSearch", json!("snomed").to_string()),
        // ties by code length, then code (numeric order of identifiers)
        ("searchTieBreak", "code-length".to_owned()),
        ("behaviour.grammar", json!("snomed").to_string()),
        (
            "behaviour.expansionOrder",
            json!("stored-self-first").to_string(),
        ),
        // a version is an edition URI: a criterion matches the versions it begins
        ("behaviour.versionAlgorithm", json!("url").to_string()),
        // the word index: active designations in their own language, with per-concept counts
        ("ix.ix_word.names", WORD_NAMES.to_owned()),
    ]
}

/// SNOMED CT's FHIR reading (docs/format-round4-spec.md 7.1): every file the same, the four
/// association maps written for the relations the file has.
pub fn reading() -> crate::reading::SystemReading {
    use crate::reading::{
        Filters, Row, Sel, SystemReading, UseRow, filter, filter_pattern, ranked, row,
    };
    const EIGHT: &[&str] = &[
        "=",
        "is-a",
        "descendent-of",
        "child-of",
        "generalizes",
        "in",
        "is-not-a",
        "descendent-leaf",
    ];
    const LITERAL_OPS: &[&str] = &["=", "in", "not-in", "exists", "regex"];
    SystemReading {
        rows: vec![
            ranked(Sel::Code("effectiveTime"), 0),
            Row {
                fhir_code: Some("parent"),
                ..ranked(Sel::Code("116680003"), 1)
            },
            // (cs-snomed.js extendLookup: child and moduleId values with the target's display
            // only, no code-display part)
            Row {
                presentation: Some(r#"{"parts":["description"]}"#),
                ..ranked(Sel::Code("child"), 2)
            },
            Row {
                also_asked_as: Some(&["module"]),
                presentation: Some(r#"{"parts":["description"]}"#),
                ..ranked(Sel::Code("moduleId"), 3)
            },
            Row {
                fhir_code: Some("sufficientlyDefined"),
                true_value: Some("900000000000073002"),
                lookup: Some("named"),
                ..ranked(Sel::Code("definitionStatusId"), 4)
            },
            Row {
                lookup: Some("named"),
                ..ranked(Sel::Code("semanticTag"), 5)
            },
            Row {
                fhir_code: Some("loinc"),
                ..row(Sel::ValueSystem("http://loinc.org"))
            },
        ],
        uses: vec![
            UseRow {
                code: "900000000000013009",
                role: Some("synonym"),
                ..Default::default()
            },
            UseRow {
                code: "900000000000003001",
                role: Some("fsn"),
                ..Default::default()
            },
            UseRow {
                code: "900000000000550004",
                ..Default::default()
            },
        ],
        filters: [
            filter("concept", EIGHT, "concept"),
            filter("code", EIGHT, "concept"),
            filter("inactive", &["="], "inactive").allowed(&["true", "false"]),
            filter("display", &["regex"], "designations"),
            filter("moduleId", &["=", "of"], "moduleId"),
            filter("definitionStatusId", LITERAL_OPS, "definitionStatusId"),
            filter("effectiveTime", LITERAL_OPS, "effectiveTime"),
            filter("constraint", &["="], "grammar"),
            filter("expressions", &["="], "grammar"),
            filter_pattern("^([0-9]{6,18})$", &["=", "of"], "{1}"),
            filter_pattern("^mapped:([0-9]{6,18})$", &["exists"], "{1}"),
            // (VCL `of` and set-valued `in` on the hierarchy by its FHIR names, 5.5.5)
            filter("parent", &["of"], "116680003"),
            filter("child", &["of"], "child"),
        ]
        .into_iter()
        .map(Filters::Row)
        .collect(),
        meta: vec![
            (
                "order",
                json!({"expansion": ["stored"], "searchTies": ["code-number"],
                    "links": ["stored", "property-id", "group", "code"], "literals": ["property", "value"]}),
            ),
            (
                "search",
                json!({"names": {"items": {"active": true, "designations": true}}, "candidates": {"active": true},
                    "codeMatch": "number-prefix", "codeHits": "first", "nameScore": "as-written",
                    "shortlist": 200, "supplementsChooseLanguage": false}),
            ),
            (
                "version",
                json!({"match": "prefix", "partial": "/version/"}),
            ),
            ("implicitValueSets", json!([{"grammar": "fhir_vs"}])),
            ("grammar", json!("snomed")),
            (
                "compatibility",
                json!({"generalizesLeavesOutFocus": true, "wholeSystemIncludeActiveOnly": true,
                    "isAListsFocusFirst": true, "lookupOmitsTextDefinitions": true,
                    "expansionDeclaresProperties": false, "expansionNeverNests": true}),
            ),
        ],
        associations: vec![
            json!({"relation": "900000000000523009", "equivalence": "inexact", "relationship": "related-to"}),
            json!({"relation": "900000000000526001", "equivalence": "equivalent", "relationship": "equivalent"}),
            json!({"relation": "900000000000527005", "equivalence": "equal", "relationship": "equivalent"}),
            json!({"relation": "900000000000530003", "equivalence": "inexact", "relationship": "related-to"}),
        ],
        ..Default::default()
    }
}

/// The catalog id and resource name a SNOMED CT edition is listed under (FHIRsmith's
/// sqlite-v2/snomed.js `id()` and `name`): `x-SCT-<edition>-<date>` (`x-xSCT-...` for an xsct
/// edition), no id for an undated version; `SCT <edition code>`, `SNOMED CT Test Set` for an
/// xsct edition.
pub fn resource_fields(version: &str) -> Vec<(&'static str, serde_json::Value)> {
    let mut out = vec![];
    if let Some((family, date)) = version.rsplit_once("/version/") {
        let prefix = if family.starts_with("http://snomed.info/xsct/") {
            "xSCT"
        } else {
            "SCT"
        };
        let module = family.rsplit('/').next().unwrap_or(family);
        out.push(("id", format!("x-{prefix}-{module}-{date}").into()));
    }
    let name = if version.contains("xsct") {
        "SNOMED CT Test Set".to_owned()
    } else {
        let module = version
            .strip_prefix("http://snomed.info/sct/")
            .and_then(|rest| rest.split('/').next())
            .unwrap_or_default();
        format!(
            "SCT {}",
            edition_info(module).map_or("Unknown Edition", |(_, code)| code)
        )
    };
    out.push(("name", name.into()));
    out.push((
        "extension",
        serde_json::json!([{"url": "http://hl7.org/fhir/StructureDefinition/web-source",
            "valueUrl": version}]),
    ));
    out
}

/// The catalog row of `semanticTag`: a string literal, not filterable, listed only when
/// asked for.
pub fn semantic_tag_property() -> PropertySpec {
    PropertySpec::new("semanticTag", "literal")
        .fhir_type("string")
        .filterable(false)
        .refinable(false)
        .wildcard(false)
        .report("named")
}

/// Write each concept's semantic tag as a literal of property `pid`: among its active items
/// with the FSN use (900000000000003001), any language, by rank (items without one last)
/// then item id, the first
/// whose text ends with `)` and contains `(`; the tag is the text between the last `(` and
/// that `)`. Returns the number of concepts tagged.
pub fn write_semantic_tags(db: &rusqlite::Connection, pid: i64) -> Result<usize> {
    let e = |e: rusqlite::Error| e.to_string();
    let mut tags: Vec<(i64, String)> = Vec::new();
    {
        let mut stmt = db
            .prepare(
                "SELECT i.concept_id, i.text FROM item i JOIN item_use u ON u.use_id = i.use_id \
                 WHERE u.code = '900000000000003001' AND i.active = 1 \
                 AND i.cs_id = (SELECT cs_id FROM code_system WHERE served = 1) \
                 ORDER BY i.concept_id, i.rank IS NULL, i.rank, i.id",
            )
            .map_err(e)?;
        let mut rows = stmt.query([]).map_err(e)?;
        while let Some(r) = rows.next().map_err(e)? {
            let cid: i64 = r.get(0).map_err(e)?;
            if tags.last().is_some_and(|(c, _)| *c == cid) {
                continue;
            }
            let text: String = r.get(1).map_err(e)?;
            if let Some((_, tag)) = text.strip_suffix(')').and_then(|s| s.rsplit_once('(')) {
                tags.push((cid, tag.to_owned()));
            }
        }
    }
    let mut ins = db
        .prepare("INSERT OR IGNORE INTO literal (subject_id, property_id, group_id, value, active) VALUES (?1, ?2, 0, ?3, 1)")
        .map_err(e)?;
    for (cid, tag) in &tags {
        ins.execute(params![cid, pid, tag]).map_err(e)?;
    }
    Ok(tags.len())
}

/// The catalog rule for a SNOMED CT property: the names and
/// values cs-snomed.js extendLookup reports them under: the is-a links as `parent`,
/// `moduleId` also asked for as `module`, `definitionStatusId` as the boolean
/// `sufficientlyDefined` (true for "defined"), listed only when asked for.
pub fn catalog_rule(code: &str, shape: &str) -> crate::writer::CatalogRule {
    // literal values match in any case; how values are presented (cs-snomed.js extendLookup:
    // a link's target display as its description; an attribute (an SCTID other than is-a) and
    // a concrete value also with the attribute's display as code-display; `parent`, `child`,
    // `moduleId` without it); the LOINC
    // scheme's values are LOINC codes
    let sctid = !code.is_empty() && code.bytes().all(|b| b.is_ascii_digit());
    crate::writer::CatalogRule {
        value_any_case: matches!(shape, "literal" | "both"),
        presentation: match (shape, code) {
            ("link", "116680003") => Some(r#"{"parts":["description"]}"#),
            ("link", "definitionStatusId") => Some(r#"{"parts":["description","code-display"]}"#),
            ("link", _) if sctid => Some(r#"{"parts":["description","code-display"]}"#),
            ("link", _) => Some(r#"{"parts":["description"]}"#),
            ("literal" | "both", _) if sctid => Some(r#"{"parts":["code-display"]}"#),
            _ => None,
        },
        value_system: (shape == "identifier" && code == "30051010000102")
            .then_some("http://loinc.org"),
        ..rule_by_code(code, shape)
    }
}

fn rule_by_code(code: &str, shape: &str) -> crate::writer::CatalogRule {
    use crate::writer::CatalogRule;
    // an attribute with links and literals: its links read only where it is named
    // (cs-snomed.js keeps one value kind per attribute)
    if shape == "both" {
        return CatalogRule {
            named_links: true,
            ..Default::default()
        };
    }
    match code {
        "116680003" => CatalogRule {
            reported_as: Some("parent"),
            ..Default::default()
        },
        "moduleId" => CatalogRule {
            also_asked_as: &["module"],
            ..Default::default()
        },
        "definitionStatusId" => CatalogRule {
            reported_as: Some("sufficientlyDefined"),
            true_value: Some("900000000000073002"),
            report: Some("named"),
            ..Default::default()
        },
        _ => CatalogRule::default(),
    }
}

#[cfg(test)]
mod semantic_tag_tests {
    use super::*;

    #[test]
    fn resource_id_and_name_by_version() {
        let fields = |v: &str| {
            resource_fields(v)
                .into_iter()
                .filter(|(k, _)| *k != "extension")
                .map(|(k, v)| format!("{k}={}", v.as_str().unwrap()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            fields("http://snomed.info/sct/900000000000207008/version/20250201"),
            ["id=x-SCT-900000000000207008-20250201", "name=SCT Intl"]
        );
        assert_eq!(
            fields("http://snomed.info/xsct/900000000000207008/version/20250201"),
            [
                "id=x-xSCT-900000000000207008-20250201",
                "name=SNOMED CT Test Set"
            ]
        );
        assert_eq!(
            fields("http://snomed.info/sct/1/version/20250201"),
            ["id=x-SCT-1-20250201", "name=SCT Unknown Edition"]
        );
        assert_eq!(
            fields("http://snomed.info/sct/900000000000207008"),
            ["name=SCT Intl"]
        );
    }

    /// The tag of the first active FSN (by rank, then id) that has one; any language.
    #[test]
    fn semantic_tags_from_the_first_tagged_active_fsn() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE code_system(cs_id, served);
             INSERT INTO code_system VALUES(1,1);
             CREATE TABLE item_use(use_id, system, code, display, reported_as);
             INSERT INTO item_use VALUES(1,'http://snomed.info/sct','900000000000003001',NULL,NULL),
               (2,'http://snomed.info/sct','900000000000013009',NULL,NULL);
             CREATE TABLE item(id, concept_id, kind, external_id, cs_id, language, use_id, text,
               active, preferred, rank);
             INSERT INTO item VALUES
               (10,1,0,NULL,1,'en',1,'Heart (body structure)',1,0,2),
               (11,1,0,NULL,1,'en',2,'Heart (synonym)',1,0,1),
               (12,2,0,NULL,1,'en',1,'Retired (disorder)',0,0,2),
               (13,2,0,NULL,1,'es',1,'Sin etiqueta',1,0,2),
               (14,2,0,NULL,1,'en',1,'Second (finding)',1,0,2),
               (15,3,0,NULL,1,'en',1,'Nested (a (b))',1,0,2);
             CREATE TABLE literal(subject_id, property_id, group_id, value, active,
               PRIMARY KEY(subject_id, property_id, group_id, value, active));",
        )
        .unwrap();
        assert_eq!(write_semantic_tags(&db, 9).unwrap(), 3);
        let tags: Vec<(i64, String)> = db
            .prepare("SELECT subject_id, value FROM literal ORDER BY 1")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            tags,
            [
                (1, "body structure".to_owned()),
                (2, "finding".to_owned()),
                (3, "b)".to_owned())
            ]
        );
    }
}
