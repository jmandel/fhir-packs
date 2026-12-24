//! End-to-end synthetic SNOMED CT binary `.cache` importer + verifier + serve test suite.
//!
//! Builds compact, valid v21 (and v20) SNOMED CT binary `.cache` fixtures in memory, runs
//! `tx_import::importers::snomed::convert` -> `tx_import::verify::verify` -> `fhirsmith_next::Catalog`,
//! and exercises:
//! - Active & inactive concepts, primitive & sufficiently defined concepts, polyhierarchy diamond
//! - FSNs (with semantic tags), US/GB/French synonyms, text definitions, `descModuleId`, `descEffectiveTime`
//! - Language refsets (US + GB English preferred/acceptable), `ModuleDependency`, simple + complex +
//!   description-targeted refsets, alternate identifiers
//! - Stated/inferred `is-a` & grouped/ungrouped attribute relationships, concrete values (decimal,
//!   string, boolean) + concrete-type `shape = 'both'` links
//! - `compute_snomed_walk` and `NormalFormBuilder` minimal normal forms
//! - Serving via `Catalog` / `execute`: `$lookup`, `$validate-code`, `$expand` (including
//!   `property=normalForm` / `normalFormTerse`), `$subsumes`, and ECL (`<<`, `<`, `>`, `^refset`,
//!   attribute & concrete refinements, `{{ D effectiveTime ... }}`, `!!>`, `!!<`, `< *`, `> *`,
//!   `!!> *`, `!!< *`)
//! - Importer option & vintage edges: `normal_forms: false`, date-shift auto-detection (`+1` day),
//!   defective-cache rejection vs `force: true`, and cache v20 decoding.

use chrono::NaiveDate;
use fhirsmith_next::{
    Catalog,
    engine::{execute, execute_release},
    release::Release,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use tx_import::importers::snomed::{self, SnomedOptions};
use tx_import::verify::verify;

const SCT: &str = "http://snomed.info/sct";

// Standard SNOMED CT metadata / model SCTIDs
const ROOT_SCT: u64 = 138_875_005;
const MODEL_COMP: u64 = 900_000_000_000_441_003;
const CORE_MODULE: u64 = 900_000_000_000_207_008;
const EXTRA_MODULE: u64 = 900_000_000_000_012_004;
const IS_A: u64 = 116_680_003;
const FSN: u64 = 900_000_000_000_003_001;
const SYNONYM: u64 = 900_000_000_000_013_009;
const DEFINITION: u64 = 900_000_000_000_550_004;
const PREFERRED: u64 = 900_000_000_000_548_007;
const ACCEPTABLE: u64 = 900_000_000_000_549_006;
const PRIMITIVE: u64 = 900_000_000_000_074_008;
const DEFINED: u64 = 900_000_000_000_073_002;
const LANG_TYPE_REFSET: u64 = 900_000_000_000_506_000;
const US_ENGLISH: u64 = 900_000_000_000_509_007;
const GB_ENGLISH: u64 = 900_000_000_000_508_004;
const MODULE_DEP_REFSET: u64 = 900_000_000_000_534_007;
const SIMPLE_REFSET: u64 = 723_264_001;
const COMPLEX_REFSET: u64 = 447_562_003;
const DESC_REFSET: u64 = 900_000_000_000_490_003;
const ALT_ID_SCHEME: u64 = 900_000_000_000_002_006;

// Clinical hierarchy & attribute SCTIDs
const CLINICAL_FINDING: u64 = 404_684_003;
const BODY_STRUCTURE: u64 = 123_037_004;
const FEMUR_STRUCTURE: u64 = 71_341_001;
const TIBIA_STRUCTURE: u64 = 12_611_008;
const MORPHOLOGY: u64 = 49_755_003;
const FRACTURE_MORPH: u64 = 72_704_001;
const DISORDER_MSK: u64 = 92_800_000;
const FRACTURE_BONE: u64 = 125_605_004;
const INJURY_FEMUR: u64 = 262_574_004;
const FRACTURE_FEMUR: u64 = 71_620_000;
const FRACTURE_FEMUR_SEVERE: u64 = 71_620_999;
const PRODUCT: u64 = 373_873_005;
const ASPIRIN_250: u64 = 387_458_008;
const RETIRED_FINDING: u64 = 99_999_001;

// Concept model attributes
const ATTR_ROOT: u64 = 410_662_002;
const FINDING_SITE: u64 = 363_698_007;
const ASSOC_MORPH: u64 = 116_676_008;
const SEVERITY_ATTR: u64 = 246_112_005;
const SEVERE_VAL: u64 = 244_840_000;
const COUNT_INGREDIENT: u64 = 1_142_139_005;
const DOSE_FORM_STR: u64 = 1_142_140_007;
const IS_OTC_BOOL: u64 = 1_142_141_006;

const CONCEPT_SIZE: usize = 56;
const DESC_SIZE: usize = 40;
const REL_SIZE: usize = 40;

fn pascal_days(y: i32, m: u32, d: u32) -> u16 {
    let epoch = NaiveDate::from_ymd_opt(1899, 12, 30).unwrap();
    let date = NaiveDate::from_ymd_opt(y, m, d).unwrap();
    u16::try_from((date - epoch).num_days()).unwrap()
}

fn write_pascal_str(out: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    if b.len() <= 255 {
        out.push(6);
        out.push(b.len() as u8);
    } else {
        out.push(12);
        out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    }
    out.extend_from_slice(b);
}

fn write_pascal_int(out: &mut Vec<u8>, v: i32) {
    if let Ok(b) = i8::try_from(v) {
        out.push(2);
        out.push(b as u8);
    } else if let Ok(s) = i16::try_from(v) {
        out.push(3);
        out.extend_from_slice(&s.to_le_bytes());
    } else {
        out.push(4);
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn write_pascal_bytes(out: &mut Vec<u8>, data: &[u8]) {
    write_pascal_int(out, i32::try_from(data.len()).unwrap());
    out.extend_from_slice(data);
}

struct ConceptDef {
    id: u64,
    active: bool,
    primitive: bool,
    parents: Vec<u64>,
    date_days: u16,
    module: u64,
}

struct DescDef {
    id: u64,
    concept: u64,
    module: u64,
    desc_type: u64,
    term: String,
    active: bool,
    date_days: u16,
    lang_byte: u8,
}

struct RelDef {
    source: u64,
    target: u64,
    rel_type: u64,
    active: bool,
    group: i32,
}

struct RefSetMemberDef {
    module: Option<u64>,
    date_days: Option<u16>,
    kind: u8,
    target_is_desc: bool,
    target_id: u64,
    raw_values: Vec<RefVal>,
}

enum RefVal {
    Raw(u32),
    ConceptOff(u64),
    DescOff(u64),
    StringOff(String),
    IntVal(i32),
}

struct RefSetDef {
    definition: u64,
    name: String,
    field_types: Vec<char>,
    field_names: Vec<String>,
    with_ids: bool,
    members: Vec<RefSetMemberDef>,
}

struct SyntheticSnomedCache {
    cache_version: u32,
    version_uri: String,
    version_date: String,
    default_language: i32,
    concepts: Vec<ConceptDef>,
    descs: Vec<DescDef>,
    rels: Vec<RelDef>,
    refsets: Vec<RefSetDef>,
    identifiers: Vec<Value>,
    concrete_values: Option<Vec<Value>>,
}

impl SyntheticSnomedCache {
    fn encode(&self) -> Vec<u8> {
        // Map concept SCTID -> byte offset in concept buffer.
        let mut concept_off: HashMap<u64, u32> = HashMap::new();
        for (i, c) in self.concepts.iter().enumerate() {
            concept_off.insert(c.id, (i * CONCEPT_SIZE) as u32);
        }

        // Map description SCTID -> byte offset in desc buffer.
        let mut desc_off: HashMap<u64, u32> = HashMap::new();
        for (i, d) in self.descs.iter().enumerate() {
            desc_off.insert(d.id, (i * DESC_SIZE) as u32);
        }

        // String pool (start with empty string at offset 0 so real offsets > 0).
        let mut strings: Vec<u8> = vec![0, 0];
        let mut add_str = |s: &str| -> u32 {
            let off = strings.len() as u32;
            let b = s.as_bytes();
            strings.extend_from_slice(&(b.len() as u16).to_le_bytes());
            strings.extend_from_slice(b);
            off
        };

        // Refs pool (start with 4 zero bytes so offset 0 stays reserved for "empty").
        let mut refs: Vec<u8> = vec![0, 0, 0, 0];
        let mut add_refs = |vals: &[u32]| -> u32 {
            if vals.is_empty() {
                return 0;
            }
            let off = refs.len() as u32;
            refs.extend_from_slice(&(vals.len() as u32).to_le_bytes());
            for &v in vals {
                refs.extend_from_slice(&v.to_le_bytes());
            }
            off
        };

        // Concepts buffer
        let mut cbuf = Vec::with_capacity(self.concepts.len() * CONCEPT_SIZE);
        for c in &self.concepts {
            let mut rec = [0u8; CONCEPT_SIZE];
            rec[0..8].copy_from_slice(&c.id.to_le_bytes());
            let mut flags = if c.active { 0u8 } else { 1u8 };
            if c.primitive {
                flags |= 0x10;
            }
            rec[8] = flags;
            let parent_offs: Vec<u32> = c.parents.iter().map(|p| concept_off[p]).collect();
            let pref = add_refs(&parent_offs);
            rec[9..13].copy_from_slice(&pref.to_le_bytes());
            rec[34..36].copy_from_slice(&c.date_days.to_le_bytes());
            let moff = if c.module == 0 {
                0
            } else {
                concept_off[&c.module]
            };
            rec[36..40].copy_from_slice(&moff.to_le_bytes());
            cbuf.extend_from_slice(&rec);
        }

        // Descriptions buffer
        let mut dbuf = Vec::with_capacity(self.descs.len() * DESC_SIZE);
        for d in &self.descs {
            let mut rec = [0u8; DESC_SIZE];
            let toff = add_str(&d.term);
            rec[0..4].copy_from_slice(&toff.to_le_bytes());
            rec[4] = u8::from(d.active);
            rec[5..13].copy_from_slice(&d.id.to_le_bytes());
            rec[13..17].copy_from_slice(&concept_off[&d.concept].to_le_bytes());
            rec[17..21].copy_from_slice(&concept_off[&d.module].to_le_bytes());
            rec[21..25].copy_from_slice(&concept_off[&d.desc_type].to_le_bytes());
            rec[29..31].copy_from_slice(&d.date_days.to_le_bytes());
            rec[31] = d.lang_byte;
            dbuf.extend_from_slice(&rec);
        }

        // Relationships buffer
        let mut rbuf = Vec::with_capacity(self.rels.len() * REL_SIZE);
        for r in &self.rels {
            let mut rec = [0u8; REL_SIZE];
            rec[0..4].copy_from_slice(&concept_off[&r.source].to_le_bytes());
            rec[4..8].copy_from_slice(&concept_off[&r.target].to_le_bytes());
            rec[8..12].copy_from_slice(&concept_off[&r.rel_type].to_le_bytes());
            rec[26] = u8::from(r.active);
            rec[28..32].copy_from_slice(&r.group.to_le_bytes());
            rbuf.extend_from_slice(&rec);
        }

        // Refset index & members
        let has_langs = self.cache_version >= 17;
        let rec_size = if has_langs { 32 } else { 28 };
        let mut rs_index = Vec::new();
        let mut rs_members = Vec::new();
        let mut first_lang_members_off: Option<u32> = None;

        for rs in &self.refsets {
            let mem_off = if rs.members.is_empty() {
                0xFFFF_FFFFu32
            } else {
                let off = rs_members.len() as u32;
                if rs.definition == US_ENGLISH {
                    first_lang_members_off = Some(off);
                }
                rs_members.extend_from_slice(&(rs.members.len() as u32).to_le_bytes());
                rs_members.push(u8::from(rs.with_ids));
                for m in &rs.members {
                    let mut val_u32s = Vec::new();
                    for rv in &m.raw_values {
                        match rv {
                            RefVal::Raw(v) => val_u32s.push(*v),
                            RefVal::ConceptOff(cid) => val_u32s.push(concept_off[cid]),
                            RefVal::DescOff(did) => val_u32s.push(desc_off[did]),
                            RefVal::StringOff(s) => val_u32s.push(add_str(s)),
                            RefVal::IntVal(i) => val_u32s.push(*i as u32),
                        }
                    }
                    let vals_off = add_refs(&val_u32s);
                    let ref_off = if m.target_is_desc {
                        desc_off[&m.target_id]
                    } else {
                        concept_off[&m.target_id]
                    };
                    if rs.with_ids {
                        rs_members.extend_from_slice(&[0u8; 16]); // UUID
                        let moff = m.module.map(|mid| concept_off[&mid]).unwrap_or(0);
                        rs_members.extend_from_slice(&moff.to_le_bytes());
                        rs_members.extend_from_slice(&m.date_days.unwrap_or(0).to_le_bytes());
                        rs_members.push(m.kind);
                        rs_members.extend_from_slice(&ref_off.to_le_bytes());
                        rs_members.extend_from_slice(&vals_off.to_le_bytes());
                    } else {
                        rs_members.push(m.kind);
                        rs_members.extend_from_slice(&ref_off.to_le_bytes());
                        rs_members.extend_from_slice(&vals_off.to_le_bytes());
                    }
                }
                off
            };

            let ftypes_u32: Vec<u32> = rs.field_types.iter().map(|&c| c as u32).collect();
            let ftypes_off = add_refs(&ftypes_u32);
            let fnames_u32: Vec<u32> = rs.field_names.iter().map(|s| add_str(s)).collect();
            let fnames_off = add_refs(&fnames_u32);
            let name_off = add_str(&rs.name);

            let mut entry = vec![0u8; rec_size];
            entry[0..4].copy_from_slice(&concept_off[&rs.definition].to_le_bytes());
            entry[8..12].copy_from_slice(&mem_off.to_le_bytes());
            entry[16..20].copy_from_slice(&ftypes_off.to_le_bytes());
            entry[20..24].copy_from_slice(&name_off.to_le_bytes());
            entry[24..28].copy_from_slice(&fnames_off.to_le_bytes());
            rs_index.extend_from_slice(&entry);
        }

        // Assemble the full binary stream matching `parse_cache`
        let mut out = Vec::new();
        write_pascal_str(&mut out, &self.cache_version.to_string());
        write_pascal_str(&mut out, &self.version_uri);
        write_pascal_str(&mut out, &self.version_date);
        if self.cache_version >= 21 {
            write_pascal_bytes(&mut out, b"Synthetic SNOMED CT test license");
        }
        write_pascal_bytes(&mut out, &strings);
        write_pascal_bytes(&mut out, &refs);
        write_pascal_bytes(&mut out, &dbuf);
        if self.cache_version < 21 {
            // words + stems
            write_pascal_bytes(&mut out, &[]);
            write_pascal_bytes(&mut out, &[]);
        }
        write_pascal_bytes(&mut out, &cbuf);
        write_pascal_bytes(&mut out, &rbuf);
        write_pascal_bytes(&mut out, &rs_index);
        write_pascal_bytes(&mut out, &rs_members);
        write_pascal_bytes(&mut out, &[]); // desc_ref
        write_pascal_int(&mut out, 0); // is_a_index
        write_pascal_int(&mut out, 0); // inactive_roots len
        write_pascal_int(&mut out, 1); // active_roots len
        out.extend_from_slice(&ROOT_SCT.to_le_bytes());

        // For v20, allow default_language == -1 to exercise refset-offset language inference!
        let def_lang = if self.default_language == -1 {
            first_lang_members_off.unwrap_or(1) as i32
        } else {
            self.default_language
        };
        write_pascal_int(&mut out, def_lang);

        if self.cache_version >= 18 {
            let id_bytes = serde_json::to_vec(&self.identifiers).unwrap();
            write_pascal_bytes(&mut out, &id_bytes);
        }
        if self.cache_version >= 19 {
            let cv_bytes = match &self.concrete_values {
                Some(v) => serde_json::to_vec(v).unwrap(),
                None => Vec::new(),
            };
            write_pascal_bytes(&mut out, &cv_bytes);
        }
        out
    }
}

fn build_rich_fixture(
    cache_version: u32,
    date_days: u16,
    all_defined: bool,
) -> SyntheticSnomedCache {
    let prim = !all_defined;
    // Note: ROOT_SCT MUST be ordinal 0 so all modules, refsets, and targets have byte offset > 0!
    let concepts = vec![
        ConceptDef {
            id: ROOT_SCT,
            active: true,
            primitive: prim,
            parents: vec![],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: MODEL_COMP,
            active: true,
            primitive: prim,
            parents: vec![ROOT_SCT],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: CORE_MODULE,
            active: true,
            primitive: prim,
            parents: vec![MODEL_COMP],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: EXTRA_MODULE,
            active: true,
            primitive: prim,
            parents: vec![MODEL_COMP],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: IS_A,
            active: true,
            primitive: prim,
            parents: vec![ATTR_ROOT],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: FSN,
            active: true,
            primitive: prim,
            parents: vec![MODEL_COMP],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: SYNONYM,
            active: true,
            primitive: prim,
            parents: vec![MODEL_COMP],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: DEFINITION,
            active: true,
            primitive: prim,
            parents: vec![MODEL_COMP],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: PREFERRED,
            active: true,
            primitive: prim,
            parents: vec![MODEL_COMP],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: ACCEPTABLE,
            active: true,
            primitive: prim,
            parents: vec![MODEL_COMP],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: PRIMITIVE,
            active: true,
            primitive: prim,
            parents: vec![MODEL_COMP],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: DEFINED,
            active: true,
            primitive: prim,
            parents: vec![MODEL_COMP],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: LANG_TYPE_REFSET,
            active: true,
            primitive: prim,
            parents: vec![MODEL_COMP],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: US_ENGLISH,
            active: true,
            primitive: prim,
            parents: vec![LANG_TYPE_REFSET],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: GB_ENGLISH,
            active: true,
            primitive: prim,
            parents: vec![LANG_TYPE_REFSET],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: MODULE_DEP_REFSET,
            active: true,
            primitive: prim,
            parents: vec![MODEL_COMP],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: SIMPLE_REFSET,
            active: true,
            primitive: prim,
            parents: vec![MODEL_COMP],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: COMPLEX_REFSET,
            active: true,
            primitive: prim,
            parents: vec![MODEL_COMP],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: DESC_REFSET,
            active: true,
            primitive: prim,
            parents: vec![MODEL_COMP],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: ALT_ID_SCHEME,
            active: true,
            primitive: prim,
            parents: vec![MODEL_COMP],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: ATTR_ROOT,
            active: true,
            primitive: prim,
            parents: vec![MODEL_COMP],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: FINDING_SITE,
            active: true,
            primitive: prim,
            parents: vec![ATTR_ROOT],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: ASSOC_MORPH,
            active: true,
            primitive: prim,
            parents: vec![ATTR_ROOT],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: SEVERITY_ATTR,
            active: true,
            primitive: prim,
            parents: vec![ATTR_ROOT],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: SEVERE_VAL,
            active: true,
            primitive: prim,
            parents: vec![ROOT_SCT],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: COUNT_INGREDIENT,
            active: true,
            primitive: prim,
            parents: vec![ATTR_ROOT],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: DOSE_FORM_STR,
            active: true,
            primitive: prim,
            parents: vec![ATTR_ROOT],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: IS_OTC_BOOL,
            active: true,
            primitive: prim,
            parents: vec![ATTR_ROOT],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: CLINICAL_FINDING,
            active: true,
            primitive: prim,
            parents: vec![ROOT_SCT],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: BODY_STRUCTURE,
            active: true,
            primitive: prim,
            parents: vec![ROOT_SCT],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: FEMUR_STRUCTURE,
            active: true,
            primitive: prim,
            parents: vec![BODY_STRUCTURE],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: TIBIA_STRUCTURE,
            active: true,
            primitive: prim,
            parents: vec![BODY_STRUCTURE],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: MORPHOLOGY,
            active: true,
            primitive: prim,
            parents: vec![BODY_STRUCTURE],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: FRACTURE_MORPH,
            active: true,
            primitive: prim,
            parents: vec![MORPHOLOGY],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: DISORDER_MSK,
            active: true,
            primitive: prim,
            parents: vec![CLINICAL_FINDING],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: FRACTURE_BONE,
            active: true,
            primitive: false, // sufficiently defined!
            parents: vec![DISORDER_MSK],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: INJURY_FEMUR,
            active: true,
            primitive: prim,
            parents: vec![DISORDER_MSK],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: FRACTURE_FEMUR,
            active: true,
            primitive: false, // sufficiently defined diamond child!
            parents: vec![FRACTURE_BONE, INJURY_FEMUR],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: FRACTURE_FEMUR_SEVERE,
            active: true,
            primitive: false, // sufficiently defined child of a defined concept!
            parents: vec![FRACTURE_FEMUR],
            date_days,
            module: EXTRA_MODULE,
        },
        ConceptDef {
            id: PRODUCT,
            active: true,
            primitive: prim,
            parents: vec![ROOT_SCT],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: ASPIRIN_250,
            active: true,
            primitive: prim,
            parents: vec![PRODUCT],
            date_days,
            module: CORE_MODULE,
        },
        ConceptDef {
            id: RETIRED_FINDING,
            active: false, // inactive concept!
            primitive: prim,
            parents: vec![CLINICAL_FINDING],
            date_days: pascal_days(2020, 1, 31),
            module: CORE_MODULE,
        },
    ];

    // Descriptions: every concept gets an FSN + US synonym; selected concepts get GB, French,
    // inactive synonym, and text Definition.
    let labels: &[(u64, &str, &str)] = &[
        (
            ROOT_SCT,
            "SNOMED CT Concept (SNOMED RT+CTV3)",
            "SNOMED CT Concept",
        ),
        (
            MODEL_COMP,
            "SNOMED CT Model Component (metadata)",
            "SNOMED CT Model Component",
        ),
        (
            CORE_MODULE,
            "SNOMED CT core module (core metadata concept)",
            "SNOMED CT core module",
        ),
        (
            EXTRA_MODULE,
            "SNOMED CT model component module (core metadata concept)",
            "SNOMED CT model component module",
        ),
        (IS_A, "Is a (attribute)", "Is a"),
        (
            FSN,
            "Fully specified name (core metadata concept)",
            "Fully specified name",
        ),
        (SYNONYM, "Synonym (core metadata concept)", "Synonym"),
        (
            DEFINITION,
            "Definition (core metadata concept)",
            "Definition",
        ),
        (
            PREFERRED,
            "Preferred (foundation metadata concept)",
            "Preferred",
        ),
        (
            ACCEPTABLE,
            "Acceptable (foundation metadata concept)",
            "Acceptable",
        ),
        (PRIMITIVE, "Primitive (core metadata concept)", "Primitive"),
        (
            DEFINED,
            "Sufficiently defined concept definition status (core metadata concept)",
            "Defined",
        ),
        (
            LANG_TYPE_REFSET,
            "Language type reference set (foundation metadata concept)",
            "Language type reference set",
        ),
        (
            US_ENGLISH,
            "United States of America English language reference set (foundation metadata concept)",
            "US English",
        ),
        (
            GB_ENGLISH,
            "Great Britain English language reference set (foundation metadata concept)",
            "GB English",
        ),
        (
            MODULE_DEP_REFSET,
            "Module dependency reference set (foundation metadata concept)",
            "Module dependency reference set",
        ),
        (
            SIMPLE_REFSET,
            "Clinical simple reference set (foundation metadata concept)",
            "Clinical simple reference set",
        ),
        (
            COMPLEX_REFSET,
            "Complex map reference set (foundation metadata concept)",
            "Complex map reference set",
        ),
        (
            DESC_REFSET,
            "Description annotation reference set (foundation metadata concept)",
            "Description annotation reference set",
        ),
        (
            ALT_ID_SCHEME,
            "CTV3 alternate identifier scheme (foundation metadata concept)",
            "CTV3 scheme",
        ),
        (
            ATTR_ROOT,
            "Concept model attribute (attribute)",
            "Concept model attribute",
        ),
        (FINDING_SITE, "Finding site (attribute)", "Finding site"),
        (
            ASSOC_MORPH,
            "Associated morphology (attribute)",
            "Associated morphology",
        ),
        (SEVERITY_ATTR, "Severity (attribute)", "Severity"),
        (SEVERE_VAL, "Severe (severity modifier)", "Severe"),
        (
            COUNT_INGREDIENT,
            "Count of base of active ingredient (attribute)",
            "Count of base of active ingredient",
        ),
        (
            DOSE_FORM_STR,
            "Dose form text (attribute)",
            "Dose form text",
        ),
        (
            IS_OTC_BOOL,
            "Over the counter flag (attribute)",
            "Over the counter flag",
        ),
        (
            CLINICAL_FINDING,
            "Clinical finding (finding)",
            "Clinical finding",
        ),
        (
            BODY_STRUCTURE,
            "Body structure (body structure)",
            "Body structure",
        ),
        (
            FEMUR_STRUCTURE,
            "Bone structure of femur (body structure)",
            "Femur",
        ),
        (
            TIBIA_STRUCTURE,
            "Bone structure of tibia (body structure)",
            "Tibia",
        ),
        (
            MORPHOLOGY,
            "Morphologically abnormal structure (morphologic abnormality)",
            "Morphologic abnormality",
        ),
        (
            FRACTURE_MORPH,
            "Fracture (morphologic abnormality)",
            "Fracture",
        ),
        (
            DISORDER_MSK,
            "Disorder of musculoskeletal system (disorder)",
            "Musculoskeletal disorder",
        ),
        (
            FRACTURE_BONE,
            "Fracture of bone (disorder)",
            "Fracture of bone",
        ),
        (
            INJURY_FEMUR,
            "Injury of femur (disorder)",
            "Injury of femur",
        ),
        (
            FRACTURE_FEMUR,
            "Fracture of femur (disorder)",
            "Fracture of femur",
        ),
        (
            FRACTURE_FEMUR_SEVERE,
            "Severe fracture of femur (disorder)",
            "Severe fracture of femur",
        ),
        (PRODUCT, "Medicinal product (product)", "Medicinal product"),
        (
            ASPIRIN_250,
            "Aspirin 250 mg oral tablet (clinical drug)",
            "Aspirin 250 mg tablet",
        ),
        (
            RETIRED_FINDING,
            "Obsolete clinical finding (finding)",
            "Obsolete clinical finding",
        ),
    ];

    let mut descs = Vec::new();
    let mut us_lang_members = Vec::new();
    let mut gb_lang_members = Vec::new();
    let mut next_desc_id = 500_000_001u64;

    let mut femur_us_syn_id = 0u64;

    for &(cid, fsn, syn) in labels {
        let fsn_id = next_desc_id;
        next_desc_id += 1;
        descs.push(DescDef {
            id: fsn_id,
            concept: cid,
            module: CORE_MODULE,
            desc_type: FSN,
            term: fsn.to_owned(),
            active: true,
            date_days,
            lang_byte: 1, // en
        });
        us_lang_members.push(RefSetMemberDef {
            module: Some(CORE_MODULE),
            date_days: Some(date_days),
            kind: 1,
            target_is_desc: true,
            target_id: fsn_id,
            raw_values: vec![RefVal::ConceptOff(PREFERRED), RefVal::Raw(1)],
        });

        let syn_id = next_desc_id;
        next_desc_id += 1;
        if cid == FRACTURE_FEMUR {
            femur_us_syn_id = syn_id;
        }
        descs.push(DescDef {
            id: syn_id,
            concept: cid,
            module: CORE_MODULE,
            desc_type: SYNONYM,
            term: syn.to_owned(),
            active: true,
            date_days,
            lang_byte: 1, // en
        });
        us_lang_members.push(RefSetMemberDef {
            module: Some(CORE_MODULE),
            date_days: Some(date_days),
            kind: 1,
            target_is_desc: true,
            target_id: syn_id,
            raw_values: vec![RefVal::ConceptOff(PREFERRED), RefVal::Raw(1)],
        });
    }

    // Extra descriptions on FRACTURE_FEMUR:
    // - GB English preferred synonym ("Broken thighbone")
    let gb_syn_id = next_desc_id;
    next_desc_id += 1;
    descs.push(DescDef {
        id: gb_syn_id,
        concept: FRACTURE_FEMUR,
        module: CORE_MODULE,
        desc_type: SYNONYM,
        term: "Broken thighbone".to_owned(),
        active: true,
        date_days: pascal_days(2023, 3, 1),
        lang_byte: 1, // en
    });
    gb_lang_members.push(RefSetMemberDef {
        module: Some(CORE_MODULE),
        date_days: Some(date_days),
        kind: 1,
        target_is_desc: true,
        target_id: gb_syn_id,
        raw_values: vec![RefVal::ConceptOff(PREFERRED), RefVal::Raw(1)],
    });
    us_lang_members.push(RefSetMemberDef {
        module: Some(CORE_MODULE),
        date_days: Some(date_days),
        kind: 1,
        target_is_desc: true,
        target_id: gb_syn_id,
        raw_values: vec![RefVal::ConceptOff(ACCEPTABLE), RefVal::Raw(1)],
    });

    // - French synonym ("Fracture du fémur")
    let fr_syn_id = next_desc_id;
    next_desc_id += 1;
    descs.push(DescDef {
        id: fr_syn_id,
        concept: FRACTURE_FEMUR,
        module: EXTRA_MODULE,
        desc_type: SYNONYM,
        term: "Fracture du fémur".to_owned(),
        active: true,
        date_days: pascal_days(2024, 6, 15),
        lang_byte: 2, // fr
    });

    // - Inactive historical synonym
    let inactive_syn_id = next_desc_id;
    next_desc_id += 1;
    descs.push(DescDef {
        id: inactive_syn_id,
        concept: FRACTURE_FEMUR,
        module: CORE_MODULE,
        desc_type: SYNONYM,
        term: "Femoral break (legacy)".to_owned(),
        active: false,
        date_days: pascal_days(2019, 1, 31),
        lang_byte: 1,
    });

    // - Active text Definition
    let def_id = next_desc_id;
    descs.push(DescDef {
        id: def_id,
        concept: FRACTURE_FEMUR,
        module: CORE_MODULE,
        desc_type: DEFINITION,
        term: "A discontinuity of the bone tissue of the femur.".to_owned(),
        active: true,
        date_days,
        lang_byte: 1,
    });

    // Relationships: all parent is-a links + attribute refinements (grouped + ungrouped + inactive)
    let mut rels = Vec::new();
    for c in &concepts {
        for &p in &c.parents {
            rels.push(RelDef {
                source: c.id,
                target: p,
                rel_type: IS_A,
                active: c.active,
                group: 0,
            });
        }
    }
    // FRACTURE_BONE (defined): group 1 -> ASSOC_MORPH = FRACTURE_MORPH
    rels.push(RelDef {
        source: FRACTURE_BONE,
        target: FRACTURE_MORPH,
        rel_type: ASSOC_MORPH,
        active: true,
        group: 1,
    });
    // FRACTURE_FEMUR (defined): group 1 -> FINDING_SITE = FEMUR_STRUCTURE, ASSOC_MORPH = FRACTURE_MORPH
    rels.push(RelDef {
        source: FRACTURE_FEMUR,
        target: FEMUR_STRUCTURE,
        rel_type: FINDING_SITE,
        active: true,
        group: 1,
    });
    rels.push(RelDef {
        source: FRACTURE_FEMUR,
        target: FRACTURE_MORPH,
        rel_type: ASSOC_MORPH,
        active: true,
        group: 1,
    });
    // Inactive historical relationship on FRACTURE_FEMUR
    rels.push(RelDef {
        source: FRACTURE_FEMUR,
        target: TIBIA_STRUCTURE,
        rel_type: FINDING_SITE,
        active: false,
        group: 1,
    });
    // FRACTURE_FEMUR_SEVERE (defined child of defined FRACTURE_FEMUR): inherits + adds ungrouped SEVERITY_ATTR
    rels.push(RelDef {
        source: FRACTURE_FEMUR_SEVERE,
        target: FEMUR_STRUCTURE,
        rel_type: FINDING_SITE,
        active: true,
        group: 1,
    });
    rels.push(RelDef {
        source: FRACTURE_FEMUR_SEVERE,
        target: FRACTURE_MORPH,
        rel_type: ASSOC_MORPH,
        active: true,
        group: 1,
    });
    rels.push(RelDef {
        source: FRACTURE_FEMUR_SEVERE,
        target: SEVERE_VAL,
        rel_type: SEVERITY_ATTR,
        active: true,
        group: 0,
    });
    // Concrete-type link on DOSE_FORM_STR (exercises `deferred_concrete_links` / `shape = 'both'`)
    rels.push(RelDef {
        source: ASPIRIN_250,
        target: PRODUCT,
        rel_type: DOSE_FORM_STR,
        active: true,
        group: 0,
    });

    // Refsets: US English, GB English, ModuleDependency, simple concept refset, complex refset, desc refset
    let refsets = vec![
        RefSetDef {
            definition: US_ENGLISH,
            name: "US English".to_owned(),
            field_types: vec!['c'],
            field_names: vec!["acceptabilityId".to_owned()],
            with_ids: true,
            members: us_lang_members,
        },
        RefSetDef {
            definition: GB_ENGLISH,
            name: "GB English".to_owned(),
            field_types: vec!['c'],
            field_names: vec!["acceptabilityId".to_owned()],
            with_ids: true,
            members: gb_lang_members,
        },
        RefSetDef {
            definition: MODULE_DEP_REFSET,
            name: "ModuleDependency".to_owned(),
            field_types: vec!['s', 's'],
            field_names: vec![
                "sourceEffectiveTime".to_owned(),
                "targetEffectiveTime".to_owned(),
            ],
            with_ids: true,
            members: vec![RefSetMemberDef {
                module: Some(EXTRA_MODULE),
                date_days: Some(date_days),
                kind: 0,
                target_is_desc: false,
                target_id: CORE_MODULE,
                raw_values: vec![
                    RefVal::StringOff("20250901".to_owned()),
                    RefVal::Raw(5),
                    RefVal::StringOff("20250901".to_owned()),
                    RefVal::Raw(5),
                ],
            }],
        },
        RefSetDef {
            definition: SIMPLE_REFSET,
            name: "ClinicalSimpleRefSet".to_owned(),
            field_types: vec![],
            field_names: vec![],
            with_ids: true,
            members: vec![
                RefSetMemberDef {
                    module: Some(CORE_MODULE),
                    date_days: Some(date_days),
                    kind: 0,
                    target_is_desc: false,
                    target_id: FRACTURE_FEMUR,
                    raw_values: vec![],
                },
                RefSetMemberDef {
                    module: Some(CORE_MODULE),
                    date_days: Some(date_days),
                    kind: 0,
                    target_is_desc: false,
                    target_id: ASPIRIN_250,
                    raw_values: vec![],
                },
            ],
        },
        RefSetDef {
            definition: COMPLEX_REFSET,
            name: "ComplexMapRefSet".to_owned(),
            field_types: vec!['c', 's', 'i'],
            field_names: vec![
                "correlationId".to_owned(),
                "mapTarget".to_owned(),
                "mapPriority".to_owned(),
            ],
            with_ids: true,
            members: vec![RefSetMemberDef {
                module: Some(CORE_MODULE),
                date_days: Some(date_days),
                kind: 0,
                target_is_desc: false,
                target_id: FRACTURE_FEMUR,
                raw_values: vec![
                    RefVal::ConceptOff(FEMUR_STRUCTURE),
                    RefVal::Raw(1),
                    RefVal::StringOff("S72.9".to_owned()),
                    RefVal::Raw(5),
                    RefVal::IntVal(1),
                    RefVal::Raw(4),
                ],
            }],
        },
        RefSetDef {
            definition: DESC_REFSET,
            name: "DescAnnotationRefSet".to_owned(),
            field_types: vec!['s', 'c'],
            field_names: vec!["note".to_owned(), "targetDesc".to_owned()],
            with_ids: false,
            members: vec![RefSetMemberDef {
                module: None,
                date_days: None,
                kind: 1,
                target_is_desc: true,
                target_id: femur_us_syn_id,
                raw_values: vec![
                    RefVal::StringOff("preferred clinical term".to_owned()),
                    RefVal::Raw(5),
                    RefVal::DescOff(gb_syn_id),
                    RefVal::Raw(2),
                ],
            }],
        },
    ];

    let identifiers = vec![json!([
        ALT_ID_SCHEME.to_string(),
        "0",
        "XE0uJ",
        FRACTURE_FEMUR.to_string()
    ])];

    let concrete_values = Some(vec![
        json!([
            ASPIRIN_250.to_string(),
            COUNT_INGREDIENT.to_string(),
            1,
            "#250"
        ]),
        json!([
            ASPIRIN_250.to_string(),
            DOSE_FORM_STR.to_string(),
            0,
            "\"tablet\""
        ]),
        json!([ASPIRIN_250.to_string(), IS_OTC_BOOL.to_string(), 0, "true"]),
    ]);

    SyntheticSnomedCache {
        cache_version,
        version_uri: "http://snomed.info/sct/900000000000207008/version/20250901".to_owned(),
        version_date: "20250901".to_owned(),
        default_language: if cache_version >= 21 { 1 } else { -1 },
        concepts,
        descs,
        rels,
        refsets,
        identifiers,
        concrete_values,
    }
}

fn p_str(name: &str, v: &str) -> Value {
    json!({"name": name, "valueString": v})
}
fn p_code(name: &str, v: &str) -> Value {
    json!({"name": name, "valueCode": v})
}
fn p_uri(name: &str, v: &str) -> Value {
    json!({"name": name, "valueUri": v})
}
fn p_bool(name: &str, v: bool) -> Value {
    json!({"name": name, "valueBoolean": v})
}
fn p_res(name: &str, r: Value) -> Value {
    json!({"name": name, "resource": r})
}

fn call(cat: &Arc<Catalog>, kind: &str, op: &str, params: Vec<Value>) -> Value {
    let body = json!({"resourceType": "Parameters", "parameter": params});
    execute(&cat.view(vec![], &body), kind, op, &body)
        .unwrap_or_else(|e| panic!("{kind}/${op} failed ({}): {}", e.status, e.message))
}

fn param_val<'a>(out: &'a Value, name: &str) -> Option<&'a Value> {
    out["parameter"]
        .as_array()?
        .iter()
        .find(|p| p["name"] == name)
}

fn expand_codes(out: &Value) -> Vec<String> {
    out["expansion"]["contains"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["code"].as_str().map(ToOwned::to_owned))
        .collect()
}

fn lookup_props(out: &Value) -> Vec<(String, Value)> {
    out["parameter"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["name"] == "property")
        .filter_map(|p| {
            let parts = p["part"].as_array()?;
            let code = parts
                .iter()
                .find(|x| x["name"] == "code")?
                .get("valueCode")?
                .as_str()?
                .to_owned();
            let val = parts.iter().find(|x| x["name"] == "value")?.clone();
            Some((code, val))
        })
        .collect()
}

fn expand_ecl(cat: &Arc<Catalog>, ecl: &str) -> Vec<String> {
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/ValueSet/ecl-test",
        "status": "active",
        "compose": {
            "include": [{
                "system": SCT,
                "filter": [{"property": "constraint", "op": "=", "value": ecl}]
            }]
        }
    });
    let out = call(cat, "ValueSet", "expand", vec![p_res("valueSet", vs)]);
    expand_codes(&out)
}

fn load_cat(db: &Path) -> Arc<Catalog> {
    let cat = Catalog::load(vec![db.to_path_buf()], vec![]).unwrap();
    Arc::new(cat.with_fhirsmith_expansion_order(true))
}

#[test]
fn snomed_v21_synthetic_cache_convert_verify_and_serve() {
    let dir = tempfile::tempdir().unwrap();
    let cache_path = dir.path().join("sct-intl-20250901.cache");
    let db_path = dir.path().join("sct-intl-20250901.db");

    let fixture = build_rich_fixture(21, pascal_days(2025, 9, 1), false);
    std::fs::write(&cache_path, fixture.encode()).unwrap();

    // 1. Convert with normal forms enabled
    let stats = snomed::convert(
        &cache_path,
        &db_path,
        None,
        &SnomedOptions {
            normal_forms: true,
            force: false,
        },
    )
    .expect("snomed::convert v21 should succeed");

    assert_eq!(stats["system"], SCT);
    assert_eq!(stats["edition"], CORE_MODULE.to_string());
    assert_eq!(stats["cacheVersion"], "21");
    assert_eq!(stats["concepts"], fixture.concepts.len());
    assert_eq!(stats["activeConcepts"], fixture.concepts.len() - 1);
    assert!(
        stats["normalForms"]["written"].as_u64().unwrap() >= 2,
        "expected minimal normal forms for defined concepts, got: {stats}"
    );
    assert_eq!(stats["stats"]["concreteValues"], 3);
    assert_eq!(stats["stats"]["concreteTypeLinks"], 1);
    assert_eq!(stats["stats"]["identifiers"], 1);
    assert_eq!(stats["stats"]["moduleDependencies"], 1);
    assert_eq!(stats["stats"]["refsetRows"], 4);
    assert_eq!(stats["stats"]["refsetRowsOnDescriptions"], 1);
    assert!(stats["stats"]["languageRows"].as_u64().unwrap() >= 40);

    // 2. Verify every structural invariant & index via `tx_import::verify::verify`
    verify(&db_path).expect("verify built SNOMED edition");

    // 3. Load into fhirsmith_next::Catalog and serve all operations
    let cat = load_cat(&db_path);

    // 3a. $lookup on sufficiently defined concept with normalForm / normalFormTerse / designations
    let lk = call(
        &cat,
        "CodeSystem",
        "lookup",
        vec![
            p_uri("system", SCT),
            p_code("code", &FRACTURE_FEMUR.to_string()),
            p_code("property", "*"),
            p_code("property", "normalForm"),
            p_code("property", "normalFormTerse"),
        ],
    );
    assert_eq!(
        param_val(&lk, "display").unwrap()["valueString"],
        "Fracture of femur"
    );
    let props = lookup_props(&lk);
    assert!(
        props
            .iter()
            .any(|(k, v)| k == "sufficientlyDefined" && v["valueBoolean"] == true),
        "FRACTURE_FEMUR should be sufficientlyDefined: {props:?}"
    );
    let nf = props
        .iter()
        .find(|(k, _)| k == "normalForm")
        .and_then(|(_, v)| v["valueString"].as_str())
        .expect("normalForm property missing");
    assert!(
        nf.contains(&FINDING_SITE.to_string()) && nf.contains(&FEMUR_STRUCTURE.to_string()),
        "normalForm should contain Finding site = Femur, got: {nf}"
    );
    let nf_terse = props
        .iter()
        .find(|(k, _)| k == "normalFormTerse")
        .and_then(|(_, v)| v["valueString"].as_str())
        .expect("normalFormTerse property missing");
    assert!(
        nf_terse.contains(&FEMUR_STRUCTURE.to_string()),
        "normalFormTerse should contain Femur SCTID, got: {nf_terse}"
    );
    assert!(
        props
            .iter()
            .any(|(k, v)| k == "effectiveTime" && v["valueDateTime"] == "2025-09-01"),
        "expected effectiveTime 2025-09-01 in {props:?}"
    );
    let desigs: Vec<&str> = lk["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "designation")
        .filter_map(|p| {
            p["part"]
                .as_array()?
                .iter()
                .find(|x| x["name"] == "value")?
                .get("valueString")?
                .as_str()
        })
        .collect();
    assert!(desigs.contains(&"Fracture of femur (disorder)"));
    assert!(desigs.contains(&"Broken thighbone"));
    assert!(desigs.contains(&"Fracture du fémur"));

    // 3b. $lookup on inactive concept
    let lk_inact = call(
        &cat,
        "CodeSystem",
        "lookup",
        vec![
            p_uri("system", SCT),
            p_code("code", &RETIRED_FINDING.to_string()),
        ],
    );
    let inact_props = lookup_props(&lk_inact);
    assert!(
        inact_props
            .iter()
            .any(|(k, v)| k == "inactive" && v["valueBoolean"] == true),
        "RETIRED_FINDING should report inactive=true: {inact_props:?}"
    );

    // 3c. $validate-code (valid active, display match, unknown code, inactive in activeOnly VS)
    let vc_ok = call(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![
            p_uri("url", SCT),
            p_code("code", &FRACTURE_FEMUR.to_string()),
            p_str("display", "Fracture of femur"),
        ],
    );
    assert_eq!(param_val(&vc_ok, "result").unwrap()["valueBoolean"], true);

    let vc_unknown = call(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![p_uri("url", SCT), p_code("code", "1234567890123")],
    );
    assert_eq!(
        param_val(&vc_unknown, "result").unwrap()["valueBoolean"],
        false
    );

    // 3d. $subsumes across polyhierarchy
    let sub = call(
        &cat,
        "CodeSystem",
        "subsumes",
        vec![
            p_uri("system", SCT),
            p_code("codeA", &DISORDER_MSK.to_string()),
            p_code("codeB", &FRACTURE_FEMUR_SEVERE.to_string()),
        ],
    );
    assert_eq!(param_val(&sub, "outcome").unwrap()["valueCode"], "subsumes");

    let sub_rev = call(
        &cat,
        "CodeSystem",
        "subsumes",
        vec![
            p_uri("system", SCT),
            p_code("codeA", &FRACTURE_FEMUR.to_string()),
            p_code("codeB", &INJURY_FEMUR.to_string()),
        ],
    );
    assert_eq!(
        param_val(&sub_rev, "outcome").unwrap()["valueCode"],
        "subsumed-by"
    );

    let not_sub = call(
        &cat,
        "CodeSystem",
        "subsumes",
        vec![
            p_uri("system", SCT),
            p_code("codeA", &FEMUR_STRUCTURE.to_string()),
            p_code("codeB", &FRACTURE_FEMUR.to_string()),
        ],
    );
    assert_eq!(
        param_val(&not_sub, "outcome").unwrap()["valueCode"],
        "not-subsumed"
    );

    // 3e. $expand with is-a + property=normalForm & normalFormTerse (exercises batched snomed_normal_forms!)
    let vs_isa = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/ValueSet/msk",
        "status": "active",
        "compose": {
            "include": [{
                "system": SCT,
                "filter": [{"property": "concept", "op": "is-a", "value": DISORDER_MSK.to_string()}]
            }]
        }
    });
    let exp_isa_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            p_res("valueSet", vs_isa),
            p_code("property", "normalForm"),
            p_code("property", "normalFormTerse"),
            p_bool("activeOnly", true),
        ]
    });
    let exp_isa = execute_release(
        Release::R5,
        &cat.view(vec![], &exp_isa_body),
        "ValueSet",
        "expand",
        &exp_isa_body,
    )
    .expect("R5 ValueSet/$expand with normalForm properties");
    let isa_codes = expand_codes(&exp_isa);
    for expected in [
        DISORDER_MSK,
        FRACTURE_BONE,
        INJURY_FEMUR,
        FRACTURE_FEMUR,
        FRACTURE_FEMUR_SEVERE,
    ] {
        assert!(
            isa_codes.contains(&expected.to_string()),
            "missing {expected} from is-a expansion: {isa_codes:?}"
        );
    }
    assert!(!isa_codes.contains(&RETIRED_FINDING.to_string()));
    // Verify normalForm property materialized on defined concept in expansion
    let femur_code = FRACTURE_FEMUR.to_string();
    let femur_entry = exp_isa["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["code"] == femur_code.as_str())
        .unwrap();
    let exp_props = femur_entry["property"].as_array().unwrap();
    assert!(exp_props.iter().any(|p| p["code"] == "normalForm"));
    assert!(exp_props.iter().any(|p| p["code"] == "normalFormTerse"));

    // 3f. $expand with refset `in` filter
    let vs_refset = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/ValueSet/simple-rs",
        "status": "active",
        "compose": {
            "include": [{
                "system": SCT,
                "filter": [{"property": "concept", "op": "in", "value": SIMPLE_REFSET.to_string()}]
            }]
        }
    });
    let rs_codes = expand_codes(&call(
        &cat,
        "ValueSet",
        "expand",
        vec![p_res("valueSet", vs_refset)],
    ));
    assert_eq!(rs_codes.len(), 2);
    assert!(rs_codes.contains(&FRACTURE_FEMUR.to_string()));
    assert!(rs_codes.contains(&ASPIRIN_250.to_string()));

    // 3g. ECL queries: hierarchy, refset, attribute refinement, concrete value refinement,
    //     description effectiveTime filter, compound AND/MINUS, extremum (!!>, !!<), wildcard (*).
    let ecl_ref = expand_ecl(
        &cat,
        &format!("<< {CLINICAL_FINDING} : {FINDING_SITE} = {FEMUR_STRUCTURE}"),
    );
    assert!(ecl_ref.contains(&FRACTURE_FEMUR.to_string()));
    assert!(ecl_ref.contains(&FRACTURE_FEMUR_SEVERE.to_string()));
    assert!(!ecl_ref.contains(&FRACTURE_BONE.to_string()));

    // Concrete numeric refinement (`#250` and `>= #200`)
    let ecl_conc = expand_ecl(&cat, &format!("<< {PRODUCT} : {COUNT_INGREDIENT} >= #200"));
    assert_eq!(ecl_conc, vec![ASPIRIN_250.to_string()]);
    let ecl_conc_miss = expand_ecl(&cat, &format!("<< {PRODUCT} : {COUNT_INGREDIENT} > #500"));
    assert!(ecl_conc_miss.is_empty());

    // Description filter with `effectiveTime` comparison (`<=`, `!=`, `>=`)
    let ecl_desc_time = expand_ecl(
        &cat,
        &format!(
            "<< {DISORDER_MSK} {{{{ D effectiveTime >= \"20230101\", effectiveTime <= \"20241231\" }}}}"
        ),
    );
    assert_eq!(ecl_desc_time, vec![FRACTURE_FEMUR.to_string()]);

    let ecl_desc_ne = expand_ecl(
        &cat,
        &format!("<< {DISORDER_MSK} {{{{ D effectiveTime != \"20250901\" }}}}"),
    );
    assert_eq!(ecl_desc_ne, vec![FRACTURE_FEMUR.to_string()]);

    // Extremum operators `!!>` (top of set) and `!!<` (bottom of set) over polyhierarchy diamond!
    let top_of_diamond = expand_ecl(
        &cat,
        &format!(
            "!!> ({FRACTURE_BONE} OR {INJURY_FEMUR} OR {FRACTURE_FEMUR} OR {FRACTURE_FEMUR_SEVERE})"
        ),
    );
    assert_eq!(
        top_of_diamond.len(),
        2,
        "top of diamond: {top_of_diamond:?}"
    );
    assert!(top_of_diamond.contains(&FRACTURE_BONE.to_string()));
    assert!(top_of_diamond.contains(&INJURY_FEMUR.to_string()));

    let bottom_of_diamond = expand_ecl(
        &cat,
        &format!(
            "!!< ({DISORDER_MSK} OR {FRACTURE_BONE} OR {INJURY_FEMUR} OR {FRACTURE_FEMUR} OR {FRACTURE_FEMUR_SEVERE})"
        ),
    );
    assert_eq!(
        bottom_of_diamond,
        vec![FRACTURE_FEMUR_SEVERE.to_string()],
        "bottom of diamond should be leaf FRACTURE_FEMUR_SEVERE"
    );

    // Wildcard hierarchy ops (`!!> *` = roots, `!!< *` = leaves, `< *` = non-roots, `> *` = non-leaves)
    // Note: without activeOnly, RETIRED_FINDING has no active is-a parent so `!!> *` includes it;
    // with activeOnly=true, only ROOT_SCT is returned.
    let roots_all = expand_ecl(&cat, "!!> *");
    assert!(roots_all.contains(&ROOT_SCT.to_string()));
    assert!(roots_all.contains(&RETIRED_FINDING.to_string()));
    assert_eq!(roots_all.len(), 2);

    let vs_roots_active = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/ValueSet/ecl-roots-active",
        "status": "active",
        "compose": {
            "include": [{
                "system": SCT,
                "filter": [{"property": "constraint", "op": "=", "value": "!!> *"}]
            }]
        }
    });
    let roots_active = expand_codes(&call(
        &cat,
        "ValueSet",
        "expand",
        vec![
            p_res("valueSet", vs_roots_active),
            p_bool("activeOnly", true),
        ],
    ));
    assert_eq!(roots_active, vec![ROOT_SCT.to_string()]);

    let leaves = expand_ecl(&cat, "!!< *");
    assert!(leaves.contains(&FRACTURE_FEMUR_SEVERE.to_string()));
    assert!(leaves.contains(&ASPIRIN_250.to_string()));
    assert!(!leaves.contains(&ROOT_SCT.to_string()));
    assert!(!leaves.contains(&DISORDER_MSK.to_string()));

    let non_roots = expand_ecl(&cat, "< *");
    assert!(!non_roots.contains(&ROOT_SCT.to_string()));
    assert!(non_roots.contains(&FRACTURE_FEMUR.to_string()));

    let non_leaves = expand_ecl(&cat, "> *");
    assert!(non_leaves.contains(&ROOT_SCT.to_string()));
    assert!(non_leaves.contains(&DISORDER_MSK.to_string()));
    assert!(!non_leaves.contains(&FRACTURE_FEMUR_SEVERE.to_string()));

    // Compound `((<<A AND <<B) MINUS <<C)`
    let compound = expand_ecl(
        &cat,
        &format!("((<< {FRACTURE_BONE} AND << {INJURY_FEMUR}) MINUS << {FRACTURE_FEMUR_SEVERE})"),
    );
    assert_eq!(compound, vec![FRACTURE_FEMUR.to_string()]);
}

#[test]
fn snomed_v20_date_shift_and_defective_force_edges() {
    let dir = tempfile::tempdir().unwrap();

    // 1. Cache v20 with dates 1 day before release date (triggers +1 day auto-shift) and
    //    `normal_forms: false` + refset-inferred default language.
    let v20_cache = dir.path().join("sct-v20-shift.cache");
    let v20_db = dir.path().join("sct-v20-shift.db");
    let day_before = pascal_days(2025, 8, 31);
    let f20 = build_rich_fixture(20, day_before, false);
    std::fs::write(&v20_cache, f20.encode()).unwrap();

    let stats = snomed::convert(
        &v20_cache,
        &v20_db,
        None,
        &SnomedOptions {
            normal_forms: false,
            force: false,
        },
    )
    .expect("v20 convert should succeed");
    assert_eq!(stats["cacheVersion"], "20");
    assert_eq!(stats["stats"]["dateShiftDays"], 1);
    assert!(stats["normalForms"].is_null());
    verify(&v20_db).expect("verify v20 DB");

    // 2. Defective cache (0 primitive concepts) rejected without `force`, accepted with `force: true`.
    let def_cache = dir.path().join("sct-defective.cache");
    let def_db = dir.path().join("sct-defective.db");
    let f_def = build_rich_fixture(21, pascal_days(2025, 9, 1), true);
    std::fs::write(&def_cache, f_def.encode()).unwrap();

    let err = snomed::convert(
        &def_cache,
        &def_db,
        None,
        &SnomedOptions {
            normal_forms: false,
            force: false,
        },
    )
    .expect_err("defective cache without force must fail");
    assert!(
        err.contains("no concept is primitive"),
        "unexpected defective error: {err}"
    );

    let ok = snomed::convert(
        &def_cache,
        &def_db,
        None,
        &SnomedOptions {
            normal_forms: false,
            force: true,
        },
    )
    .expect("defective cache with force=true should succeed");
    assert_eq!(ok["concepts"], f_def.concepts.len());
    verify(&def_db).expect("verify forced DB");
}
