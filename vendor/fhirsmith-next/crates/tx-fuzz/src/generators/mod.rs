//! Pure-Rust deterministic stateless differential fuzz generators for `tx-fuzz`.
//!
//! Organizes all stateless fuzz families across seven cohesive modules:
//! - [`core`]: Core terminology operation families (17 families)
//! - [`deep`]: Deep provider, supplement, blindspot, inline CS, and compose-tree families (11 families)
//! - [`v2`]: Fuzz Suite v2 high-ROI parity families (5 families)
//! - [`v3`]: Fuzz Suite v3 high-yield parity families (3 families)
//! - [`v4`]: Fuzz Suite v4 rich-edition, multilingual/stacked-supplement, and cross-version/protocol families (3 families)
//! - [`v5`]: Fuzz Suite v5 procedural/REST-search/ECL-v2 and deep `$closure`/`X-Cache-Id` session families (2 families)
//! - [`v6`]: Fuzz Suite v6 XML content negotiation, deep `$translate`, SNOMED `{{ M ... }}` + LOINC multi-axis, multi-coding `$validate-code`, and deep `$expand` combos (1 family)

pub mod adv_compare_matrix;
pub mod adv_editions3way;
pub mod adv_grammar_matrix;
pub mod adv_grammars;
pub mod adv_i18n_proc;
pub mod adv_json_text_pc;
pub mod adv_multiedition;
pub mod adv_protocol;
pub mod adv_session_closure;
pub mod adv_stu3;
pub mod adv_supplement_complex;
pub mod adv_validator_envelope;
pub mod adv_xml;
pub mod adv_xml_xop;
pub mod core;
pub mod deep;
pub mod v2;
pub mod v3;
pub mod v4;
pub mod v5;
pub mod v6;

use std::collections::{BTreeMap, HashSet};

use serde_json::{Value, json};

use crate::types::{EditionSample, FuzzCase, FuzzCorpus, Rng};

// ---------------------------------------------------------------------------
// Well-known terminology URIs & constants
// ---------------------------------------------------------------------------

pub(crate) const SCT: &str = "http://snomed.info/sct";
pub(crate) const LOINC: &str = "http://loinc.org";
pub(crate) const RXNORM: &str = "http://www.nlm.nih.gov/research/umls/rxnorm";
pub(crate) const UCUM: &str = "http://unitsofmeasure.org";
pub(crate) const BCP47: &str = "urn:ietf:bcp:47";
pub(crate) const MIME: &str = "urn:ietf:bcp:13";
pub(crate) const ISO3166: &str = "urn:iso:std:iso:3166";
pub(crate) const ISO4217: &str = "urn:iso:std:iso:4217";
pub(crate) const M49: &str = "http://unstats.un.org/unsd/methods/m49/m49.htm";
pub(crate) const USPS: &str = "https://www.usps.com/";
pub(crate) const URI_SYS: &str = "urn:ietf:rfc:3986";
pub(crate) const NDC: &str = "http://hl7.org/fhir/sid/ndc";
pub(crate) const OMOP: &str = "https://fhir-terminology.ohdsi.org";
pub(crate) const UNII: &str = "http://fdasis.nlm.nih.gov";
pub(crate) const CPT: &str = "http://www.ama-assn.org/go/cpt";
pub(crate) const ICD11_MMS: &str = "http://id.who.int/icd/release/11/mms";
pub(crate) const ICD11_ICF: &str = "http://id.who.int/icd/release/11/icf";
pub(crate) const ICD11_FND: &str = "http://id.who.int/icd/entity";
pub(crate) const ICF_HL7: &str = "http://hl7.org/fhir/sid/icf";
pub(crate) const HGVS: &str = "http://varnomen.hgvs.org";
pub(crate) const ICD10CM: &str = "http://hl7.org/fhir/sid/icd-10-cm";
pub(crate) const ADMIN_GENDER: &str = "http://hl7.org/fhir/administrative-gender";
pub(crate) const ADMIN_GENDER_VS: &str = "http://hl7.org/fhir/ValueSet/administrative-gender";
pub(crate) const LANGUAGES_VS: &str = "http://terminology.hl7.org/ValueSet/Languages";
pub(crate) const ICD11_CLASS_CODE_EXT: &str =
    "http://id.who.int/icd/schema/extension/classificationCode";

pub(crate) const EXT_SUPP_TYPE: &str =
    "http://hl7.org/fhir/StructureDefinition/codesystem-supplement-type";
pub(crate) const EXT_SUPP_GLOBAL: &str =
    "http://hl7.org/fhir/StructureDefinition/codesystem-supplement-global";
pub(crate) const EXT_RESERVED_SPACE: &str =
    "http://hl7.org/fhir/StructureDefinition/codesystem-reservedCodeSpace";
pub(crate) const EXT_VS_SUPP: &str = "http://hl7.org/fhir/StructureDefinition/valueset-supplement";
pub(crate) const EXT_VS_UNCLOSED: &str =
    "http://hl7.org/fhir/StructureDefinition/valueset-unclosed";
pub(crate) const EXT_EXP_PARAM_HL7: &str =
    "http://hl7.org/fhir/StructureDefinition/valueset-expansion-parameter";
pub(crate) const EXT_EXP_PARAM_TOOLS: &str =
    "http://hl7.org/fhir/tools/StructureDefinition/valueset-expansion-parameter";
pub(crate) const EXT_COMPOSE_PROP_R5: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.property";
pub(crate) const EXT_FILTER_OP_R5: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.include.filter.op";
pub(crate) const IMPLICIT_OMITTED_OP: &str =
    "https://hl7.org/fhir/implicit-rules/omitted-mandatory-interversion-code";

pub(crate) const PLACEHOLDER_CS_IDS: &[&str] = &[
    // Real placeholder IDs across Rust & JS
    "x-ucum",
    "x-languages",
    "x-countries",
    "x-currencies",
    "x-mimetypes",
    "x-us-states",
    "x-areas",
    "x-urls",
    "x-hgvs",
    "x-ndc",
    "x-omop",
    "x-unii",
    "x-cpt2023",
    "x-loinc2.83",
    "x-RxNorm-03022026",
    "x-SCT-900000000000207008-20260701",
    // Alias / negative placeholder probes
    "x-lang",
    "x-country",
    "x-currency",
    "x-usstates",
    "x-areacode",
    "x-rxnorm",
    "x-cpt",
];

// ---------------------------------------------------------------------------
// Public registry & entry point
// ---------------------------------------------------------------------------

/// Specification for one stateless differential fuzz generator family.
#[derive(Clone, Copy)]
pub struct GeneratorSpec {
    pub family: &'static str,
    pub generate: fn(&FuzzCorpus, &mut Rng, usize, &str) -> Vec<FuzzCase>,
}

/// All stateless differential fuzz families in deterministic registration order.
pub fn all_stateless_families() -> Vec<GeneratorSpec> {
    vec![
        // Core 17 families (core.rs)
        GeneratorSpec {
            family: "expand_inline_cs",
            generate: core::gen_expand_inline_cs,
        },
        GeneratorSpec {
            family: "expand_inline_compose",
            generate: core::gen_expand_inline_compose,
        },
        GeneratorSpec {
            family: "expand_snomed_ecl",
            generate: core::gen_expand_snomed_ecl,
        },
        GeneratorSpec {
            family: "expand_loinc_filters",
            generate: core::gen_expand_loinc_filters,
        },
        GeneratorSpec {
            family: "expand_rxnorm_filters",
            generate: core::gen_expand_rxnorm_filters,
        },
        GeneratorSpec {
            family: "expand_other_editions",
            generate: core::gen_expand_other_editions,
        },
        GeneratorSpec {
            family: "expand_grammar_finite",
            generate: core::gen_expand_grammar_finite,
        },
        GeneratorSpec {
            family: "expand_stored_packages",
            generate: core::gen_expand_stored_packages,
        },
        GeneratorSpec {
            family: "expand_vcl",
            generate: core::gen_expand_vcl,
        },
        GeneratorSpec {
            family: "validate_cs",
            generate: core::gen_validate_cs,
        },
        GeneratorSpec {
            family: "validate_vs",
            generate: core::gen_validate_vs,
        },
        GeneratorSpec {
            family: "lookup",
            generate: core::gen_lookup,
        },
        GeneratorSpec {
            family: "subsumes",
            generate: core::gen_subsumes,
        },
        GeneratorSpec {
            family: "translate",
            generate: core::gen_translate,
        },
        GeneratorSpec {
            family: "batch_validate",
            generate: core::gen_batch_validate,
        },
        GeneratorSpec {
            family: "search_read",
            generate: core::gen_search_read,
        },
        GeneratorSpec {
            family: "adversarial_http",
            generate: core::gen_adversarial_http,
        },
        // Deep & blindspots families (deep.rs)
        GeneratorSpec {
            family: "providers_deep",
            generate: deep::gen_providers_deep,
        },
        GeneratorSpec {
            family: "supplements_deep",
            generate: deep::gen_supplements_deep,
        },
        GeneratorSpec {
            family: "compare_deep",
            generate: deep::gen_compare_deep,
        },
        GeneratorSpec {
            family: "http_forms_deep",
            generate: deep::gen_http_forms_deep,
        },
        GeneratorSpec {
            family: "expand_flags_deep",
            generate: deep::gen_expand_flags_deep,
        },
        GeneratorSpec {
            family: "nesting_extensions_deep",
            generate: deep::gen_nesting_extensions_deep,
        },
        GeneratorSpec {
            family: "validate_combos_deep",
            generate: deep::gen_validate_combos_deep,
        },
        GeneratorSpec {
            family: "translate_deep",
            generate: deep::gen_translate_deep,
        },
        GeneratorSpec {
            family: "editions_advanced_deep",
            generate: deep::gen_editions_advanced_deep,
        },
        GeneratorSpec {
            family: "inline_cs_deep",
            generate: deep::gen_inline_cs_deep,
        },
        GeneratorSpec {
            family: "compose_trees_deep",
            generate: deep::gen_compose_trees_deep,
        },
        // V2 high-ROI parity families (v2.rs)
        GeneratorSpec {
            family: "supplement_filters_deep",
            generate: v2::gen_supplement_filters_deep,
        },
        GeneratorSpec {
            family: "profile_params_deep",
            generate: v2::gen_profile_params_deep,
        },
        GeneratorSpec {
            family: "translate_r5_and_codings_deep",
            generate: v2::gen_translate_r5_and_codings_deep,
        },
        GeneratorSpec {
            family: "editions_v2_deep",
            generate: v2::gen_editions_v2_deep,
        },
        GeneratorSpec {
            family: "mutation_http_deep",
            generate: v2::gen_mutation_http_deep,
        },
        // V3 high-yield parity families (v3.rs)
        GeneratorSpec {
            family: "stored_expansion_deep",
            generate: v3::gen_stored_expansion_deep,
        },
        GeneratorSpec {
            family: "vcl_v2_deep",
            generate: v3::gen_vcl_v2_deep,
        },
        GeneratorSpec {
            family: "param_types_modifiers_batch_deep",
            generate: v3::gen_param_types_modifiers_batch_deep,
        },
        // V4 rich-edition, multilingual/stacked-supplement, and cross-version/protocol families (v4.rs)
        GeneratorSpec {
            family: "editions_rich_deep",
            generate: v4::gen_editions_rich_deep,
        },
        GeneratorSpec {
            family: "multilingual_supplements_deep",
            generate: v4::gen_multilingual_supplements_deep,
        },
        GeneratorSpec {
            family: "xversion_protocol_deep",
            generate: v4::gen_xversion_protocol_deep,
        },
        // V5 procedural/REST-search/SNOMED ECL v2 torture family (v5.rs)
        GeneratorSpec {
            family: "procedural_search_and_ecl_deep",
            generate: v5::gen_procedural_search_and_ecl_deep,
        },
        // V6 XML, deep $translate, SNOMED {{ M ... }} + LOINC multi-axis, multi-coding $validate-code, and deep $expand combos (v6.rs)
        GeneratorSpec {
            family: "xml_translate_and_deep_edge_cases",
            generate: v6::gen_xml_translate_and_deep_edge_cases,
        },
        // Seeded adversarial & grammar-mutated generator (adv_grammars.rs)
        GeneratorSpec {
            family: "adversarial_grammars",
            generate: adv_grammars::gen_adversarial_grammars,
        },
        // Seeded adversarial compose-graph, protocol & HTTP mutator (adv_protocol.rs)
        GeneratorSpec {
            family: "adversarial_protocol",
            generate: adv_protocol::gen_adversarial_protocol,
        },
        // Seeded FHIR XML wire-format, content-negotiation & adversarial XML generator (adv_xml.rs, alias "xml")
        GeneratorSpec {
            family: "xml_wire_deep",
            generate: adv_xml::gen_xml_wire_deep,
        },
        // Seeded FHIR STU3 (/r3) differential generator (adv_stu3.rs, alias "stu3")
        GeneratorSpec {
            family: "stu3_r3_deep",
            generate: adv_stu3::gen_stu3_r3_deep,
        },
        // Seeded 3-way clinical editions differential generator (adv_editions3way.rs, alias "ed3")
        GeneratorSpec {
            family: "editions_deep_3way",
            generate: adv_editions3way::gen_editions_deep_3way,
        },
        // Seeded XML x All-Operations x R3/R4/R5 cross-product generator (adv_xml_xop.rs, alias "xmlx")
        GeneratorSpec {
            family: "xml_xop_stu3_deep",
            generate: adv_xml_xop::gen_xml_xop_stu3_deep,
        },
        // Seeded Multilingual i18n & Deep Procedural Providers generator (adv_i18n_proc.rs, alias "i18np")
        GeneratorSpec {
            family: "i18n_procedural_deep",
            generate: adv_i18n_proc::gen_i18n_procedural_deep,
        },
        // Seeded Raw JSON, Text Search & ICD-11 Post-Coordination generator (adv_json_text_pc.rs, alias "jtp")
        GeneratorSpec {
            family: "json_text_postcoord_deep",
            generate: adv_json_text_pc::gen_json_text_postcoord_deep,
        },
        // Seeded Non-English SNOMED, ECL 2.2 refine/meta, Concrete Domains & Multi-Version Pinning generator (adv_multiedition.rs, alias "mev")
        GeneratorSpec {
            family: "multiedition_ecl_version_deep",
            generate: adv_multiedition::gen_multiedition_ecl_version_deep,
        },
        // Seeded Validator-Envelope Cross-Product mutator (adv_validator_envelope.rs, alias "venv")
        GeneratorSpec {
            family: "validator_envelope_deep",
            generate: adv_validator_envelope::gen_validator_envelope_deep,
        },
        // Seeded Complex Supplement $lookup / $expand / Grouping-VS mutator (adv_supplement_complex.rs, alias "supx")
        GeneratorSpec {
            family: "supplement_complex_deep",
            generate: adv_supplement_complex::gen_supplement_complex_deep,
        },
        // Deterministic ValueSet/$compare cross-product matrix (adv_compare_matrix.rs, alias "cmpx")
        GeneratorSpec {
            family: "compare_matrix_deep",
            generate: adv_compare_matrix::gen_compare_matrix_deep,
        },
        // Deterministic VCL/ECL/SCG/ICD-11/CPT expression & grammar matrix (adv_grammar_matrix.rs, alias "gmx")
        GeneratorSpec {
            family: "grammar_matrix_deep",
            generate: adv_grammar_matrix::gen_grammar_matrix_deep,
        },
    ]
}

/// Resolve short CLI/filter family aliases (e.g. `"xml"` -> `"xml_wire_deep"`, `"stu3"` -> `"stu3_r3_deep"`,
/// `"ed3"` -> `"editions_deep_3way"`, `"xmlx"` -> `"xml_xop_stu3_deep"`, `"i18np"` -> `"i18n_procedural_deep"`,
/// `"jtp"` -> `"json_text_postcoord_deep"`, `"mev"` -> `"multiedition_ecl_version_deep"`,
/// `"venv"` -> `"validator_envelope_deep"`, `"supx"` -> `"supplement_complex_deep"`,
/// `"scx"` -> `"session_closure_xrel_deep"`, `"cmpx"` -> `"compare_matrix_deep"`,
/// `"gmx"` -> `"grammar_matrix_deep"`).
pub fn resolve_family_alias(name: &str) -> &str {
    match name {
        "xml" => "xml_wire_deep",
        "stu3" => "stu3_r3_deep",
        "ed3" => "editions_deep_3way",
        "xmlx" => "xml_xop_stu3_deep",
        "i18np" => "i18n_procedural_deep",
        "jtp" => "json_text_postcoord_deep",
        "mev" => "multiedition_ecl_version_deep",
        "venv" => "validator_envelope_deep",
        "supx" => "supplement_complex_deep",
        "scx" => "session_closure_xrel_deep",
        "cmpx" => "compare_matrix_deep",
        "gmx" => "grammar_matrix_deep",
        other => other,
    }
}

/// Generate all stateless fuzz cases deterministically for the requested releases and families.
///
/// Each `(family, release)` pair gets a deterministically derived sub-seed from `seed`,
/// so filtering via `only_families` produces the exact same cases for each selected family
/// as a full run.
pub fn generate_all(
    corpus: &FuzzCorpus,
    seed: u64,
    scale: usize,
    releases: &[String],
    only_families: Option<&[String]>,
) -> Vec<FuzzCase> {
    let eff_scale = scale.max(1);
    let specs = all_stateless_families();
    let filter_set: Option<HashSet<&str>> = only_families.map(|fs| {
        fs.iter()
            .map(|s| resolve_family_alias(s.as_str()))
            .collect()
    });
    let has_r3_release = releases.iter().any(|r| r.eq_ignore_ascii_case("r3"));

    let mut out = Vec::new();
    for spec in specs {
        if let Some(ref wanted) = filter_set
            && !wanted.contains(spec.family)
        {
            continue;
        }
        if spec.family == "stu3_r3_deep" {
            let explicitly_wanted = filter_set
                .as_ref()
                .is_some_and(|wanted| wanted.contains("stu3_r3_deep"));
            if has_r3_release || explicitly_wanted {
                let sub_seed = derive_seed(seed, spec.family, "r3");
                let mut rng = Rng::seed(sub_seed);
                let mut cases = (spec.generate)(corpus, &mut rng, eff_scale, "r3");
                out.append(&mut cases);
            }
            continue;
        }
        for release in releases {
            // R4/R5 stateless generators emit R4/R5 wire formats (e.g. valueCanonical/sourceCode);
            // skip /r3 unless the family is R3-aware or the caller explicitly filtered for it.
            if release.eq_ignore_ascii_case("r3")
                && filter_set.is_none()
                && !matches!(
                    spec.family,
                    "xml_xop_stu3_deep"
                        | "i18n_procedural_deep"
                        | "json_text_postcoord_deep"
                        | "multiedition_ecl_version_deep"
                        | "validator_envelope_deep"
                        | "supplement_complex_deep"
                        | "compare_matrix_deep"
                        | "grammar_matrix_deep"
                )
            {
                continue;
            }
            let sub_seed = derive_seed(seed, spec.family, release);
            let mut rng = Rng::seed(sub_seed);
            let mut cases = (spec.generate)(corpus, &mut rng, eff_scale, release);
            out.append(&mut cases);
        }
    }
    out
}

/// Deterministic FNV-1a mix of `(seed, family, release)` into a sub-seed.
pub(crate) fn derive_seed(seed: u64, family: &str, release: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ seed;
    for b in family.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h ^= 0xff;
    h = h.wrapping_mul(0x0000_0100_0000_01b3);
    for b in release.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

// ---------------------------------------------------------------------------
// FHIR Parameters & HTTP FuzzCase helpers
// ---------------------------------------------------------------------------

pub(crate) use crate::fhir_params::{
    is_r3, is_r5, p_bool, p_canon, p_canon_rel, p_cc, p_code, p_coding, p_int, p_res, p_str, p_uri,
    params,
};

/// RFC 3986 unreserved percent-encoding (`A-Z a-z 0-9 - _ . ~`).
pub(crate) fn rfc3986_encode(input: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// RFC 3986 percent-encoded implicit VCL ValueSet URL (`http://fhir.org/VCL?v1=...`).
pub(crate) fn vcl_implicit_url(expr: &str) -> String {
    format!("http://fhir.org/VCL?v1={}", rfc3986_encode(expr))
}

/// Keep `ecl/` literal and RFC-3986 percent-encode the expression so classic JS, sqlite-v2 JS,
/// and Rust all match `?fhir_vs=ecl/`.
pub(crate) fn ecl_implicit_url(ecl: &str) -> String {
    format!("{SCT}?fhir_vs=ecl/{}", rfc3986_encode(ecl))
}

/// Build an inline SNOMED CT ECL `ValueSet` using `constraint = <ecl>`.
pub(crate) fn ecl_vs(url: &str, ecl: &str) -> Value {
    json!({
        "resourceType": "ValueSet",
        "url": url,
        "status": "active",
        "compose": {
            "include": [{
                "system": SCT,
                "filter": [{
                    "property": "constraint",
                    "op": "=",
                    "value": ecl,
                }]
            }]
        }
    })
}

/// Serialize a generated FHIR JSON resource to FHIR XML for `rel` (`"r3"` / `"r4"` / `"r5"`).
pub(crate) fn serialize_xml(val: &Value, rel: &str) -> String {
    let release = crate::xml_cmp::release_from_str(rel);
    fhirsmith_next::xml::to_xml(val, release).unwrap_or_else(|e| {
        panic!("tx-fuzz failed to serialize {rel} FHIR JSON to XML: {e}\n{val}")
    })
}

pub(crate) fn qs<K, V, I>(path: &str, query: I) -> String
where
    K: AsRef<str>,
    V: AsRef<str>,
    I: IntoIterator<Item = (K, V)>,
{
    let mut ser = form_urlencoded::Serializer::new(String::new());
    for (k, v) in query {
        ser.append_pair(k.as_ref(), v.as_ref());
    }
    let encoded = ser.finish();
    if encoded.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{encoded}")
    }
}

pub(crate) fn form_encode<K, V, I>(query: I) -> String
where
    K: AsRef<str>,
    V: AsRef<str>,
    I: IntoIterator<Item = (K, V)>,
{
    let mut ser = form_urlencoded::Serializer::new(String::new());
    for (k, v) in query {
        ser.append_pair(k.as_ref(), v.as_ref());
    }
    ser.finish()
}

pub(crate) fn case_method(
    case_id: impl Into<String>,
    family: impl Into<String>,
    subkind: impl Into<String>,
    release: impl Into<String>,
    method: impl Into<String>,
    path: impl Into<String>,
) -> FuzzCase {
    FuzzCase {
        case_id: case_id.into(),
        family: family.into(),
        subkind: subkind.into(),
        release: release.into(),
        method: method.into(),
        path: path.into(),
        body: None,
        raw_body: None,
        headers: BTreeMap::new(),
        root_relative: false,
    }
}

pub(crate) fn case_raw(
    case_id: impl Into<String>,
    family: impl Into<String>,
    subkind: impl Into<String>,
    release: impl Into<String>,
    method: impl Into<String>,
    path: impl Into<String>,
    raw_body: impl Into<String>,
) -> FuzzCase {
    FuzzCase {
        case_id: case_id.into(),
        family: family.into(),
        subkind: subkind.into(),
        release: release.into(),
        method: method.into(),
        path: path.into(),
        body: None,
        raw_body: Some(raw_body.into()),
        headers: BTreeMap::new(),
        root_relative: false,
    }
}

// ---------------------------------------------------------------------------
// RNG helpers
// ---------------------------------------------------------------------------

pub(crate) fn pick<'a, T>(rng: &mut Rng, items: &'a [T]) -> &'a T {
    &items[rng.gen_range(items.len())]
}

pub(crate) fn choose_weighted<'a, T>(rng: &mut Rng, items: &'a [(T, u64)]) -> &'a T {
    let total: u64 = items.iter().map(|(_, w)| *w).sum();
    if total == 0 {
        return &items[0].0;
    }
    let mut roll = rng.next_u64() % total;
    for (item, w) in items {
        if roll < *w {
            return item;
        }
        roll -= *w;
    }
    &items[items.len() - 1].0
}

pub(crate) fn gen_inclusive(rng: &mut Rng, lo: usize, hi: usize) -> usize {
    if hi <= lo {
        lo
    } else {
        lo + rng.gen_range(hi - lo + 1)
    }
}

pub(crate) fn rand_tok(rng: &mut Rng) -> String {
    format!("{:06x}", rng.next_u64() & 0xff_ffff)
}

pub(crate) fn shuffled_schedule(rng: &mut Rng, num_kinds: usize, total: usize) -> Vec<usize> {
    let mut out = Vec::with_capacity(total);
    let mut bucket: Vec<usize> = (0..num_kinds).collect();
    while out.len() < total {
        rng.shuffle(&mut bucket);
        for &k in &bucket {
            if out.len() >= total {
                break;
            }
            out.push(k);
        }
    }
    out
}

pub(crate) fn rand_lang(rng: &mut Rng, edition_langs: Option<&[String]>) -> String {
    if let Some(langs) = edition_langs
        && !langs.is_empty()
        && rng.gen_bool(55, 100)
    {
        return pick(rng, langs).clone();
    }
    const FALLBACK: &[&str] = &[
        "en",
        "en-US",
        "en-GB",
        "en-AU",
        "de",
        "de-DE",
        "fr",
        "fr-CA",
        "fr-FR",
        "es",
        "nl",
        "ja",
        "zh-CN",
        "pt-BR",
        "da",
        "sv",
        "it",
        "en-US,de;q=0.5",
        "fr;q=0.8, en;q=0.4",
        "zz-ZZ",
        "x-custom",
    ];
    (*pick(rng, FALLBACK)).to_string()
}

// ---------------------------------------------------------------------------
// Corpus & PackageSample helpers
// ---------------------------------------------------------------------------

pub(crate) fn corpus_languages(corpus: &FuzzCorpus) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for ed in corpus.editions.values() {
        for l in &ed.languages {
            if seen.insert(l.clone()) {
                out.push(l.clone());
            }
        }
    }
    out
}

pub(crate) fn pick_edition<'a>(
    corpus: &'a FuzzCorpus,
    rng: &mut Rng,
    system: &str,
) -> Option<&'a EditionSample> {
    let eds = corpus.by_system.get(system)?;
    rng.choose(eds)
}

pub(crate) fn first_edition<'a>(corpus: &'a FuzzCorpus, system: &str) -> Option<&'a EditionSample> {
    corpus.by_system.get(system).and_then(|v| v.first())
}

pub(crate) fn all_editions(corpus: &FuzzCorpus) -> Vec<&EditionSample> {
    corpus
        .editions
        .values()
        .filter(|e| !e.active_codes.is_empty())
        .collect()
}

pub(crate) fn pick_lang_for(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    ed: Option<&EditionSample>,
) -> String {
    if let Some(e) = ed
        && !e.languages.is_empty()
    {
        return rand_lang(rng, Some(&e.languages));
    }
    let all = corpus_languages(corpus);
    if all.is_empty() {
        rand_lang(rng, None)
    } else {
        rand_lang(rng, Some(&all))
    }
}

/// Stratified pick across active, inactive, null-display, special-char, notSelectable, and multi-parent cohorts.
pub(crate) fn pick_edition_code(ed: &EditionSample, rng: &mut Rng) -> (String, String) {
    let roll = rng.gen_range(100);
    if roll < 14 && !ed.inactive_codes.is_empty() {
        return pick(rng, &ed.inactive_codes).clone();
    }
    if roll < 22 && !ed.null_display_codes.is_empty() {
        return (pick(rng, &ed.null_display_codes).clone(), String::new());
    }
    if roll < 30 && !ed.special_char_codes.is_empty() {
        return (pick(rng, &ed.special_char_codes).clone(), String::new());
    }
    if roll < 37 && !ed.not_selectable_codes.is_empty() {
        return (pick(rng, &ed.not_selectable_codes).clone(), String::new());
    }
    if roll < 42 && !ed.multi_parent_codes.is_empty() {
        return (pick(rng, &ed.multi_parent_codes).clone(), String::new());
    }
    if !ed.active_codes.is_empty() {
        pick(rng, &ed.active_codes).clone()
    } else {
        ("UNKNOWN".to_string(), String::new())
    }
}

pub(crate) fn val_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

pub(crate) fn pkg_cs_codes(v: &Value) -> Vec<(String, String)> {
    v.get("codes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let pair = item.as_array()?;
                    let c = pair.first()?.as_str()?.to_string();
                    let d = pair
                        .get(1)
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    Some((c, d))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn pkg_vs_members(v: &Value) -> Vec<(String, String, String)> {
    v.get("members")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let triple = item.as_array()?;
                    let s = triple.first()?.as_str()?.to_string();
                    let c = triple.get(1)?.as_str()?.to_string();
                    let d = triple
                        .get(2)
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    Some((s, c, d))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn pkg_cm_triples(v: &Value, key: &str) -> Vec<(String, String, String)> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let triple = item.as_array()?;
                    let a = triple.first()?.as_str()?.to_string();
                    let b = triple.get(1)?.as_str()?.to_string();
                    let c = triple
                        .get(2)
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    Some((a, b, c))
                })
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Shared synthetic CodeSystem, Supplement, and Expand parameter builders
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) struct ConceptMeta {
    pub code: String,
    pub display: String,
    pub children: Vec<String>,
}

/// Generate a rich synthetic FHIR CodeSystem with depth 2-4 hierarchies, multi-parent DAGs,
/// missing displays, special-char/Unicode codes, notSelectable intermediates, inactive parents
/// with active children, and decimal/coding/dateTime/deprecated properties.
pub(crate) fn synth_inline_cs(rng: &mut Rng, tag: &str) -> (Value, Vec<ConceptMeta>) {
    let url = format!("urn:fuzz:cs:{tag}");
    let ver: Option<&str> = *pick(rng, &[Some("1.0"), Some("2.0.1"), Some("2026-01"), None]);
    let content = *choose_weighted(
        rng,
        &[
            ("complete", 72),
            ("fragment", 14),
            ("example", 7),
            ("not-present", 7),
        ],
    );
    let case_sensitive: Option<bool> = *pick(rng, &[Some(true), Some(false), None]);
    let hier_meaning: Option<&str> = *pick(
        rng,
        &[Some("is-a"), Some("grouped-by"), Some("part-of"), None],
    );
    let compositional: Option<bool> = *pick(rng, &[Some(true), Some(false), None]);

    let prop_defs = json!([
        {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"},
        {"code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean"},
        {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
        {"code": "deprecated", "uri": "http://hl7.org/fhir/concept-properties#deprecated", "type": "boolean"},
        {"code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code"},
        {"code": "child", "uri": "http://hl7.org/fhir/concept-properties#child", "type": "code"},
        {"code": "category", "uri": "urn:fuzz:prop:category", "type": "code"},
        {"code": "weight", "uri": "urn:fuzz:prop:weight", "type": "integer"},
        {"code": "score", "uri": "urn:fuzz:prop:score", "type": "decimal"},
        {"code": "refCoding", "uri": "urn:fuzz:prop:refCoding", "type": "Coding"},
        {"code": "effectiveDate", "uri": "urn:fuzz:prop:effectiveDate", "type": "dateTime"},
        {"code": "note", "uri": "urn:fuzz:prop:note", "type": "string"},
        {"code": "flagged", "uri": "urn:fuzz:prop:flagged", "type": "boolean"},
    ]);

    let max_depth = *pick(rng, &[2usize, 3, 4]);
    let mut special_pool: Vec<&str> = vec!["A/B:1", "code space", "café-1", "α-node", "x:y/z"];
    let mut used_codes: HashSet<String> = HashSet::new();
    let mut flat_meta: Vec<ConceptMeta> = Vec::new();

    #[allow(clippy::too_many_arguments)]
    fn make_concept(
        rng: &mut Rng,
        idx: usize,
        depth: usize,
        max_depth: usize,
        prefix: &str,
        force_inactive: Option<bool>,
        force_abstract: Option<bool>,
        force_special: bool,
        special_pool: &mut Vec<&str>,
        used_codes: &mut HashSet<String>,
        flat_meta: &mut Vec<ConceptMeta>,
    ) -> Value {
        const WORDS: &[&str] = &[
            "alpha", "beta", "gamma", "delta", "cardiac", "renal", "acute", "chronic", "mild",
            "severe", "glucose", "serum",
        ];
        const CATS: &[&str] = &["catA", "catB", "catC"];

        let code = if force_special && !special_pool.is_empty() {
            let cand = special_pool.remove(0);
            if !used_codes.contains(cand) {
                cand.to_string()
            } else {
                format!("{prefix}C{idx}")
            }
        } else {
            format!("{prefix}C{idx}")
        };
        used_codes.insert(code.clone());

        let wpair = rng.sample(WORDS, 2);
        let w1 = *wpair[0];
        let w2 = *wpair[1];
        let mut w1_title = w1.to_string();
        if let Some(first) = w1_title.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        let omit_display = rng.gen_bool(14, 100);
        let display = if omit_display {
            String::new()
        } else {
            format!("{w1_title} {w2} {code}")
        };

        let mut c = serde_json::Map::new();
        c.insert("code".into(), json!(code));
        if !omit_display {
            c.insert("display".into(), json!(display));
        }
        if rng.gen_bool(35, 100) {
            let def_label = if display.is_empty() { &code } else { &display };
            c.insert(
                "definition".into(),
                json!(format!("Definition for {def_label}.")),
            );
        }

        let mut desigs = Vec::new();
        if rng.gen_bool(60, 100) {
            desigs.push(json!({
                "language": "de",
                "use": {"system": SCT, "code": "900000000000013009", "display": "Synonym"},
                "value": format!("Deutsch {w1} {code}"),
            }));
        }
        if rng.gen_bool(50, 100) {
            desigs.push(json!({
                "language": "fr",
                "value": format!("Francais {w2} {code}"),
            }));
        }
        if rng.gen_bool(40, 100) {
            desigs.push(json!({
                "language": "en",
                "use": {"system": "http://terminology.hl7.org/CodeSystem/designation-usage", "code": "display"},
                "value": format!("Alt {w1} {code}"),
            }));
        }
        if !desigs.is_empty() {
            c.insert("designation".into(), Value::Array(desigs));
        }

        let mut cprops = Vec::new();
        let is_inactive = force_inactive.unwrap_or_else(|| rng.gen_bool(22, 100));
        let is_abstract = force_abstract.unwrap_or_else(|| rng.gen_bool(18, 100));
        let is_deprecated = rng.gen_bool(15, 100);
        if is_inactive {
            match *pick(
                rng,
                &[
                    "inactive_bool",
                    "status_retired",
                    "status_deprecated",
                    "status_inactive",
                ],
            ) {
                "inactive_bool" => cprops.push(json!({"code": "inactive", "valueBoolean": true})),
                "status_retired" => cprops.push(json!({"code": "status", "valueCode": "retired"})),
                "status_deprecated" => {
                    cprops.push(json!({"code": "status", "valueCode": "deprecated"}))
                }
                _ => cprops.push(json!({"code": "status", "valueCode": "inactive"})),
            }
        } else if rng.gen_bool(30, 100) {
            cprops.push(json!({"code": "status", "valueCode": "active"}));
        }
        if is_deprecated {
            cprops.push(json!({"code": "deprecated", "valueBoolean": true}));
        }
        if is_abstract {
            cprops.push(json!({"code": "notSelectable", "valueBoolean": true}));
        }
        let cat = *pick(rng, CATS);
        cprops.push(json!({"code": "category", "valueCode": cat}));
        if rng.gen_bool(55, 100) {
            cprops.push(json!({"code": "weight", "valueInteger": gen_inclusive(rng, 1, 5)}));
        }
        if rng.gen_bool(35, 100) {
            let tenths = gen_inclusive(rng, 5, 95);
            let score = (tenths as f64) / 10.0;
            cprops.push(json!({"code": "score", "valueDecimal": score}));
        }
        if rng.gen_bool(30, 100) {
            let g = *pick(rng, &["male", "female", "other"]);
            cprops.push(json!({
                "code": "refCoding",
                "valueCoding": {"system": ADMIN_GENDER, "code": g},
            }));
        }
        if rng.gen_bool(30, 100) {
            let dt = *pick(rng, &["2020-01-01", "2023-06-15", "2026-01-01"]);
            cprops.push(json!({"code": "effectiveDate", "valueDateTime": dt}));
        }
        if rng.gen_bool(45, 100) {
            cprops.push(json!({"code": "note", "valueString": format!("note-{w1}")}));
        }
        if rng.gen_bool(40, 100) {
            cprops.push(json!({"code": "flagged", "valueBoolean": rng.gen_bool(1, 2)}));
        }
        c.insert("property".into(), Value::Array(cprops));

        let meta_idx = flat_meta.len();
        flat_meta.push(ConceptMeta {
            code: code.clone(),
            display,
            children: Vec::new(),
        });

        let should_expand = depth < max_depth && (idx == 1 || rng.gen_bool(45, 100));
        if should_expand && flat_meta.len() < 22 {
            let n_ch = if depth >= 2 {
                gen_inclusive(rng, 1, 2)
            } else {
                gen_inclusive(rng, 1, 3)
            };
            let mut children = Vec::with_capacity(n_ch);
            for j in 0..n_ch {
                let (ch_inact, ch_abs) = if depth == 0 && idx == 1 && j == 0 {
                    (Some(true), None)
                } else if depth == 1 && idx == 1 && j == 0 {
                    (Some(false), Some(true))
                } else if depth >= 2 && j == 0 {
                    (Some(false), Some(false))
                } else {
                    (None, None)
                };
                let ch_special = depth == 1 && j == 1 && rng.gen_bool(45, 100);
                let ch = make_concept(
                    rng,
                    j + 1,
                    depth + 1,
                    max_depth,
                    &format!("D{}_{}_", depth + 1, idx),
                    ch_inact,
                    ch_abs,
                    ch_special,
                    special_pool,
                    used_codes,
                    flat_meta,
                );
                if let Some(ch_code) = ch.get("code").and_then(Value::as_str) {
                    flat_meta[meta_idx].children.push(ch_code.to_string());
                }
                children.push(ch);
            }
            c.insert("concept".into(), Value::Array(children));
        }

        Value::Object(c)
    }

    let n_roots = gen_inclusive(rng, 2, 4);
    let mut concepts: Vec<Value> = if content != "not-present" {
        (0..n_roots)
            .map(|i| {
                let force_special = i == n_roots - 1 && rng.gen_bool(35, 100);
                make_concept(
                    rng,
                    i + 1,
                    0,
                    max_depth,
                    "",
                    None,
                    None,
                    force_special,
                    &mut special_pool,
                    &mut used_codes,
                    &mut flat_meta,
                )
            })
            .collect()
    } else {
        Vec::new()
    };

    // Add a multi-parent DAG node via explicit parent & child properties
    if !concepts.is_empty() && flat_meta.len() >= 3 && rng.gen_bool(65, 100) {
        let p1 = flat_meta[0].code.clone();
        let p2 = flat_meta[1].code.clone();
        let dag_code = "DAG_SHARED";
        if !used_codes.contains(dag_code) {
            used_codes.insert(dag_code.to_string());
            let dag_node = json!({
                "code": dag_code,
                "display": format!("Shared DAG Child {dag_code}"),
                "property": [
                    {"code": "parent", "valueCode": p1},
                    {"code": "parent", "valueCode": p2},
                    {"code": "category", "valueCode": "catA"},
                    {"code": "status", "valueCode": "active"},
                ],
            });
            concepts.push(dag_node);
            if rng.gen_bool(1, 2)
                && let Some(root_p2) = concepts
                    .iter_mut()
                    .find(|n| n.get("code").and_then(Value::as_str) == Some(p2.as_str()))
                && let Some(arr) = root_p2.get_mut("property").and_then(Value::as_array_mut)
            {
                arr.push(json!({"code": "child", "valueCode": dag_code}));
            }
            flat_meta.push(ConceptMeta {
                code: dag_code.to_string(),
                display: format!("Shared DAG Child {dag_code}"),
                children: Vec::new(),
            });
        }
    }

    let status = *pick(rng, &["active", "draft", "retired"]);
    let mut cs = serde_json::Map::new();
    cs.insert("resourceType".into(), json!("CodeSystem"));
    cs.insert("url".into(), json!(url));
    cs.insert("status".into(), json!(status));
    cs.insert("content".into(), json!(content));
    cs.insert("property".into(), prop_defs);
    if let Some(v) = ver {
        cs.insert("version".into(), json!(v));
    }
    if let Some(b) = case_sensitive {
        cs.insert("caseSensitive".into(), json!(b));
    }
    if let Some(hm) = hier_meaning {
        cs.insert("hierarchyMeaning".into(), json!(hm));
    }
    if let Some(comp) = compositional {
        cs.insert("compositional".into(), json!(comp));
    }
    if !concepts.is_empty() {
        cs.insert("concept".into(), Value::Array(concepts));
    }

    (Value::Object(cs), flat_meta)
}

pub(crate) fn synth_supplement(
    rng: &mut Rng,
    cs: &Value,
    flat_meta: &[ConceptMeta],
    tag: &str,
) -> Value {
    let url = format!("urn:fuzz:supp:{tag}");
    let cs_url = cs
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("urn:fuzz:cs");
    let sup_target = match cs.get("version").and_then(Value::as_str) {
        Some(v) if rng.gen_bool(1, 2) => format!("{cs_url}|{v}"),
        _ => cs_url.to_string(),
    };
    let k = flat_meta.len().min(gen_inclusive(rng, 1, 4));
    let picked = rng.sample(flat_meta, k);
    let concepts: Vec<Value> = picked
        .into_iter()
        .map(|m| {
            json!({
                "code": m.code,
                "designation": [
                    {"language": "es", "value": format!("Espanol {}", m.code)},
                    {
                        "language": "en",
                        "use": {"system": SCT, "code": "900000000000013009"},
                        "value": format!("SuppSyn {}", m.code),
                    },
                ],
                "property": [
                    {"code": "suppTag", "valueString": format!("tag-{}", m.code)},
                ],
            })
        })
        .collect();
    json!({
        "resourceType": "CodeSystem",
        "url": url,
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": sup_target,
        "property": [{"code": "suppTag", "uri": "urn:fuzz:prop:suppTag", "type": "string"}],
        "concept": concepts,
    })
}

pub(crate) fn random_expand_params(
    rng: &mut Rng,
    allow_text: bool,
    words: Option<&[&str]>,
    edition_langs: Option<&[String]>,
) -> Vec<Value> {
    let mut ps = Vec::new();
    let count_choice: Option<i64> = *choose_weighted(
        rng,
        &[
            (Some(0), 10),
            (Some(1), 12),
            (Some(2), 15),
            (Some(5), 25),
            (Some(10), 20),
            (Some(20), 10),
            (None, 8),
        ],
    );
    if let Some(c) = count_choice {
        ps.push(p_int("count", c));
    }
    if rng.gen_bool(45, 100) {
        ps.push(p_int("offset", *pick(rng, &[0, 1, 2, 5, 50])));
    }
    if allow_text && rng.gen_bool(30, 100) {
        let mut pool: Vec<&str> = words.map(|w| w.to_vec()).unwrap_or_default();
        pool.extend_from_slice(&[
            "acid",
            "blood",
            "acute",
            "mg",
            "united",
            "a",
            "zzznomatch",
            "  ",
        ]);
        ps.push(p_str("filter", *pick(rng, &pool)));
    }
    if rng.gen_bool(35, 100) {
        ps.push(p_bool("activeOnly", rng.gen_bool(1, 2)));
    }
    if rng.gen_bool(25, 100) {
        ps.push(p_bool("excludeNested", rng.gen_bool(1, 2)));
    }
    if rng.gen_bool(20, 100) {
        ps.push(p_bool("includeDesignations", rng.gen_bool(1, 2)));
    }
    if rng.gen_bool(15, 100) {
        ps.push(p_bool("includeDefinition", rng.gen_bool(1, 2)));
    }
    if rng.gen_bool(20, 100) {
        ps.push(p_code("displayLanguage", rand_lang(rng, edition_langs)));
    }
    if rng.gen_bool(20, 100) {
        const PROPS: &[&str] = &[
            "status",
            "inactive",
            "notSelectable",
            "deprecated",
            "category",
            "weight",
            "score",
            "*",
            "unknownProp",
        ];
        let k = gen_inclusive(rng, 1, 2);
        for p in rng.sample(PROPS, k) {
            ps.push(p_code("property", *p));
        }
    }
    if rng.gen_bool(12, 100) {
        let desig = *pick(
            rng,
            &[
                "urn:ietf:bcp:47|de",
                "urn:ietf:bcp:47|en",
                "http://snomed.info/sct|900000000000013009",
            ],
        );
        ps.push(p_str("designation", desig));
    }
    ps
}

/// Rich hierarchical CodeSystem used by deep & blindspot generators (depth 5, abstract bridge,
/// inactive parent with active children, multi-parent DAG node, German/French designations, weights).
#[allow(clippy::too_many_arguments)]
pub(crate) fn rich_cs(
    url: &str,
    version: &str,
    status: &str,
    experimental: bool,
    standards_status: Option<&str>,
    hier: Option<&str>,
    include_dag: bool,
    version_needed: bool,
) -> Value {
    #[allow(clippy::too_many_arguments)]
    fn make_node(
        code: &str,
        disp: &str,
        rank: i64,
        grp: &str,
        is_abstract: bool,
        is_inactive: bool,
        de: Option<&str>,
        fr: Option<&str>,
        weight: Option<f64>,
        comment: Option<&str>,
        children: Vec<Value>,
        extra_parents: &[&str],
    ) -> Value {
        let mut props = vec![
            json!({"code": "rank", "valueInteger": rank}),
            json!({"code": "group", "valueCode": grp}),
            json!({"code": "tag", "valueString": format!("tag-{code}")}),
        ];
        if is_abstract {
            props.push(json!({"code": "notSelectable", "valueBoolean": true}));
        }
        if is_inactive {
            props.push(json!({"code": "inactive", "valueBoolean": true}));
            props.push(json!({"code": "status", "valueCode": "retired"}));
        }
        for p in extra_parents {
            props.push(json!({"code": "parent", "valueCode": p}));
        }
        let mut node = serde_json::Map::new();
        node.insert("code".into(), json!(code));
        node.insert("display".into(), json!(disp));
        node.insert("property".into(), Value::Array(props));

        let mut desigs = Vec::new();
        if let Some(d) = de {
            desigs.push(json!({"language": "de", "value": d}));
        }
        if let Some(f) = fr {
            desigs.push(json!({"language": "fr", "value": f}));
        }
        if !desigs.is_empty() {
            node.insert("designation".into(), Value::Array(desigs));
        }

        let mut exts = Vec::new();
        if let Some(w) = weight {
            exts.push(json!({
                "url": "http://hl7.org/fhir/StructureDefinition/itemWeight",
                "valueDecimal": w,
            }));
        }
        if let Some(cm) = comment {
            exts.push(json!({
                "url": "http://hl7.org/fhir/StructureDefinition/codesystem-concept-comments",
                "valueString": cm,
            }));
        }
        if !exts.is_empty() {
            node.insert("extension".into(), Value::Array(exts));
        }
        if !children.is_empty() {
            node.insert("concept".into(), Value::Array(children));
        }
        Value::Object(node)
    }

    let leaf_d5 = make_node(
        "L5",
        "Deepest Leaf",
        50,
        "g1",
        false,
        false,
        Some("Tiefstes Blatt"),
        Some("Feuille profonde"),
        Some(1.5),
        None,
        vec![],
        &[],
    );
    let node_d4 = make_node(
        "L4",
        "Level Four",
        40,
        "g1",
        false,
        false,
        Some("Ebene Vier"),
        None,
        None,
        None,
        vec![leaf_d5],
        &[],
    );
    let node_d3 = make_node(
        "L3",
        "Abstract Bridge",
        30,
        "g1",
        true,
        false,
        Some("Abstrakte Bruecke"),
        None,
        None,
        None,
        vec![node_d4],
        &[],
    );
    let node_d2 = make_node(
        "L2",
        "Inactive Parent",
        20,
        "g1",
        false,
        true,
        Some("Inaktiver Vater"),
        None,
        None,
        None,
        vec![node_d3],
        &[],
    );
    let a1 = make_node(
        "A1",
        "Alpha Active Leaf",
        15,
        "g1",
        false,
        false,
        Some("Alpha Aktiv"),
        Some("Alpha Actif"),
        Some(2.0),
        None,
        vec![],
        &[],
    );
    let a2 = make_node(
        "A2",
        "Alpha Retired Leaf",
        25,
        "g2",
        false,
        true,
        Some("Alpha Inaktiv"),
        None,
        None,
        None,
        vec![],
        &[],
    );
    let root_a = make_node(
        "A",
        "Alpha Root",
        10,
        "g1",
        false,
        false,
        Some("Alpha Wurzel"),
        Some("Racine Alpha"),
        Some(0.5),
        Some("Root alpha comment"),
        vec![node_d2, a1, a2],
        &[],
    );
    let b1 = make_node(
        "B1",
        "Beta Zebra",
        35,
        "g2",
        false,
        false,
        Some("Beta Zebra"),
        Some("Zebre Beta"),
        Some(3.0),
        None,
        vec![],
        &[],
    );
    let b2 = make_node(
        "B2",
        "Beta Apple",
        12,
        "g1",
        false,
        false,
        Some("Beta Apfel"),
        Some("Pomme Beta"),
        Some(1.0),
        None,
        vec![],
        &[],
    );
    let root_b = make_node(
        "B",
        "Beta Abstract Root",
        5,
        "g2",
        true,
        false,
        Some("Beta Abstrakt"),
        None,
        None,
        None,
        vec![b1, b2],
        &[],
    );

    let mut concepts = vec![root_a, root_b];
    if include_dag {
        let dag_child = make_node(
            "DAG1",
            "Shared Multi-Parent Child",
            45,
            "g2",
            false,
            false,
            Some("Geteiltes Kind"),
            None,
            Some(2.5),
            None,
            vec![],
            &["A1", "B1"],
        );
        concepts.push(dag_child);
    }

    let suffix = url.rsplit(':').next().unwrap_or("cs").replace('/', "-");
    let mut cs = serde_json::Map::new();
    cs.insert("resourceType".into(), json!("CodeSystem"));
    cs.insert("id".into(), json!(suffix));
    cs.insert("url".into(), json!(url));
    cs.insert("version".into(), json!(version));
    cs.insert("name".into(), json!(format!("CS_{suffix}")));
    cs.insert("status".into(), json!(status));
    cs.insert("content".into(), json!("complete"));
    cs.insert("caseSensitive".into(), json!(true));
    cs.insert(
        "property".into(),
        json!([
            {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"},
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
            {"code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean"},
            {"code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code"},
            {"code": "rank", "uri": "urn:fuzz:prop:rank", "type": "integer"},
            {"code": "group", "uri": "urn:fuzz:prop:group", "type": "code"},
            {"code": "tag", "uri": "urn:fuzz:prop:tag", "type": "string"},
        ]),
    );
    if version_needed {
        cs.insert("versionNeeded".into(), json!(true));
    }
    if experimental {
        cs.insert("experimental".into(), json!(true));
    }
    if let Some(hm) = hier {
        cs.insert("hierarchyMeaning".into(), json!(hm));
    }
    if let Some(ss) = standards_status {
        cs.insert(
            "extension".into(),
            json!([{
                "url": "http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status",
                "valueCode": ss,
            }]),
        );
    }
    cs.insert("concept".into(), Value::Array(concepts));
    Value::Object(cs)
}

/// Compact hierarchical CodeSystem used by v2 generators.
pub(crate) fn simple_cs(url: &str, version: &str) -> Value {
    let id = url.rsplit(':').next().unwrap_or("cs").replace('/', "-");
    json!({
        "resourceType": "CodeSystem",
        "id": id,
        "url": url,
        "version": version,
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "hierarchyMeaning": "is-a",
        "property": [
            {"code": "group", "uri": "urn:v2:prop:group", "type": "code"},
            {"code": "rank", "uri": "urn:v2:prop:rank", "type": "integer"},
        ],
        "concept": [
            {
                "code": "P1", "display": "Parent One",
                "property": [{"code": "group", "valueCode": "g1"}, {"code": "rank", "valueInteger": 10}],
                "designation": [{"language": "de", "value": "Elternteil Eins"}],
                "concept": [
                    {
                        "code": "C1", "display": "Child One",
                        "property": [{"code": "group", "valueCode": "g1"}, {"code": "rank", "valueInteger": 20}],
                        "designation": [{"language": "de", "value": "Kind Eins"}],
                        "concept": [
                            {
                                "code": "G1", "display": "Grandchild One",
                                "property": [{"code": "group", "valueCode": "g1"}, {"code": "rank", "valueInteger": 30}],
                            }
                        ],
                    },
                    {
                        "code": "C2", "display": "Child Two",
                        "property": [{"code": "group", "valueCode": "g2"}, {"code": "rank", "valueInteger": 25}],
                        "designation": [{"language": "fr", "value": "Enfant Deux"}],
                    },
                ],
            },
            {
                "code": "P2", "display": "Parent Two",
                "property": [{"code": "group", "valueCode": "g2"}, {"code": "rank", "valueInteger": 5}],
                "designation": [{"language": "de", "value": "Elternteil Zwei"}],
            },
        ],
    })
}
