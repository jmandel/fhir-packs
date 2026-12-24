//! Deep differential fuzzing generator for non-English & specialized SNOMED editions,
//! ECL 2.2 refinements (`refine.rs` / `meta.rs`), concrete domains, and multi-version
//! pinning matrices (`multiedition_ecl_version_deep`, short alias `mev`).
//!
//! Covers three deep pillars across FHIR R3 (`/r3`), R4 (`/r4`), and R5 (`/r5`):
//! 1. **All Non-English & Specialized SNOMED Editions**:
//!    `$lookup` (`property=normalForm`, `normalFormTerse`, `*`, `parent`, `child`,
//!    `sufficientlyDefined`, `effectiveTime`, `moduleId`, `inactive`, concrete numeric
//!    attributes via MRCM `valueInteger` vs `valueDecimal`) across `sct-nl` (2024/2026),
//!    `sct-es`, `sct-uk` (2023/2026), `sct-au`, `sct-dk`, `sct-ch` (2023/2026), `sct-be`,
//!    `sct-se`, `sct-loinc`, `sct-ips`, `sct-us` (2023..2026), and `sct-intl` (2024..2026),
//!    exercising matching & non-matching `displayLanguage` and `Accept-Language` headers.
//! 2. **Deep ECL 2.2 `refine.rs` & `meta.rs` Torture**:
//!    Nested refinements, multi-group `{ ... , ... }`, cardinalities `[0..0]`/`[1..*]`/
//!    `[2..3]`/`[0..1]`, reverse attributes `R`, dotted attributes `.`, attribute-set
//!    `AND`/`OR`/`MINUS`, `!=`, concrete value comparisons (`=`, `!=`, `<`, `<=`, `>`, `>=`
//!    on `#int`, `#decimal`, `"string"`), `{{ + HISTORY-MIN / HISTORY-MOD / HISTORY-MAX }}`,
//!    `{{ C effectiveTime / active / moduleId / definitionStatus }}`,
//!    `{{ D term / type / language / dialect (preferred/acceptable) }}`, and
//!    `{{ M ... }}` member filters across both English AND non-English SNOMED editions.
//! 3. **Multi-Version Pinning & Cross-Operation Matrices**:
//!    LOINC `2.81`/`2.82`/`2.83` and multi-version SNOMED Intl/US/NL/UK/CH with
//!    `system-version`, `force-system-version`, `check-system-version`, `default-version`,
//!    edition-only vs exact vs unversioned vs missing/conflicting version pins, combined
//!    with installed (`loinc-supplement-uz`) & inline supplements, `$expand` (incl. stored
//!    expansions, `excludeNotForUI`, `activeOnly`, `includeDesignations`, `property=*`),
//!    `$validate-code` (active/inactive/`CodeableConcept`/SCG/`<<< X`), `$batch-validate-code`,
//!    `$translate`, `$subsumes` (incl. SCG), and `$closure`.

use serde_json::{Value, json};

use crate::types::{EditionSample, FuzzCase, FuzzCorpus, Rng};

use super::{
    EXT_VS_SUPP, LOINC, SCT, p_bool, p_canon_rel, p_code, p_int, p_res, p_str, p_uri, params, pick,
    qs, rand_tok,
};

pub const FAM: &str = "multiedition_ecl_version_deep";
pub const ALIAS: &str = "mev";

const LOINC_SUPP_UZ_URL: &str = "https://terminology.dhp.uz/fhir/CodeSystem/loinc-supplement-uz";
const LOINC_SUPP_UZ_CODES: &[(&str, &str)] = &[
    (
        "100150-2",
        "Plazmada 6(R+S)-okso-propilpiperidin-2-karboksilat miqdori",
    ),
    (
        "100151-0",
        "Plazmada 6-okso-piperidin-2-karboksilat miqdori",
    ),
    (
        "100359-9",
        "Najasda gliadin 33-mer peptidi miqdori (immunoanaliz)",
    ),
    ("LA4720-4", "Qo'llanilmaydi"),
    ("LA11841-6", "1+"),
    ("LA11884-6", "Noaniq"),
    ("LA32800-7", "Yakuniy tashxis (chiqarilganda)"),
];

/// Fallback well-known SNOMED concept codes (clinical findings, body structures, drugs, concrete).
const FALLBACK_SCT_ACTIVE: &[&str] = &[
    "73211009",  // Diabetes mellitus
    "38341003",  // Hypertensive disorder
    "233604007", // Pneumonia
    "195967001", // Asthma
    "64572001",  // Disease
    "404684003", // Clinical finding
    "373873005", // Pharmaceutical / biologic product
    "322236009", // Paracetamol 500 mg oral tablet (concrete domain)
    "376988009", // Levothyroxine sodium 25 microgram oral tablet (concrete domain)
    "22298006",  // Myocardial infarction
    "128462008", // Secondary malignant neoplastic disease
];

const FALLBACK_LOINC_CODES: &[(&str, &str)] = &[
    ("2339-0", "Glucose [Mass/volume] in Blood"),
    ("2345-7", "Glucose [Mass/volume] in Serum or Plasma"),
    ("4548-4", "Hemoglobin A1c/Hemoglobin.total in Blood"),
    ("2951-2", "Sodium [Moles/volume] in Serum or Plasma"),
    ("2823-3", "Potassium [Moles/volume] in Serum or Plasma"),
    ("718-7", "Hemoglobin [Mass/volume] in Blood"),
    ("8480-6", "Systolic blood pressure"),
    ("8462-4", "Diastolic blood pressure"),
    (
        "100150-2",
        "6(R+S)-oxo-propylpiperidine-2-carboxylate [Moles/volume] in Plasma",
    ),
    ("LA4720-4", "Not applicable"),
];

const ALL_ACCEPT_LANGUAGES: &[&str] = &[
    "nl",
    "nl-NL",
    "nl-BE",
    "es",
    "es-ES",
    "es-AR",
    "en-GB",
    "en-AU",
    "en-US",
    "da",
    "de-CH",
    "fr-CH",
    "it-CH",
    "sv",
    "fr-BE",
    "de-CH,fr-CH;q=0.8,it-CH;q=0.6,en;q=0.4",
    "nl-BE,fr-BE;q=0.9,en-GB;q=0.5",
    "es-AR,es;q=0.8,en;q=0.3",
    "da,sv;q=0.7,en;q=0.4",
    "*",
];

/// Extract edition-only URI from a full SNOMED version URI:
/// `"http://snomed.info/sct/11000146104/version/20260930"` -> `"http://snomed.info/sct/11000146104"`.
fn edition_only_uri(version_uri: &str) -> String {
    if let Some((prefix, _)) = version_uri.split_once("/version/") {
        prefix.to_string()
    } else {
        version_uri.to_string()
    }
}

/// Preferred + non-matching language tags tailored to each SNOMED edition name.
fn edition_lang_matrix(ed_name: &str) -> (&'static [&'static str], &'static [&'static str]) {
    if ed_name.starts_with("sct-nl") {
        (
            &["nl", "nl-NL", "nl-BE", "en"],
            &["es", "de-CH", "da", "sv"],
        )
    } else if ed_name.starts_with("sct-es") {
        (
            &["es", "es-ES", "es-AR", "en"],
            &["nl", "fr-CH", "da", "sv"],
        )
    } else if ed_name.starts_with("sct-uk") {
        (&["en-GB", "en", "en-US"], &["nl", "es", "de-CH", "sv"])
    } else if ed_name.starts_with("sct-au") {
        (&["en-AU", "en", "en-GB"], &["nl", "es", "fr-BE", "da"])
    } else if ed_name.starts_with("sct-dk") {
        (&["da", "da-DK", "en"], &["sv", "nl", "es", "fr-CH"])
    } else if ed_name.starts_with("sct-ch") {
        (
            &["de-CH", "fr-CH", "it-CH", "de", "fr", "it", "en"],
            &["nl", "es", "da", "sv"],
        )
    } else if ed_name.starts_with("sct-be") {
        (
            &["nl-BE", "fr-BE", "nl", "fr", "en"],
            &["es", "da", "it-CH", "sv"],
        )
    } else if ed_name.starts_with("sct-se") {
        (&["sv", "sv-SE", "en"], &["da", "nl", "es", "de-CH"])
    } else if ed_name.starts_with("sct-us") {
        (&["en-US", "en", "en-GB"], &["nl", "es", "de-CH"])
    } else if ed_name.starts_with("sct-loinc") || ed_name.starts_with("sct-ips") {
        (&["en", "en-US", "en-GB"], &["nl", "es", "de-CH"])
    } else {
        (&["en", "en-US", "en-GB"], &["nl", "es", "fr-CH", "sv"])
    }
}

/// Return all SNOMED editions in the corpus sorted deterministically by name.
fn all_sct_editions(corpus: &FuzzCorpus) -> Vec<&EditionSample> {
    let mut eds: Vec<&EditionSample> = corpus
        .editions
        .values()
        .filter(|e| e.system == SCT && e.version.is_some())
        .collect();
    eds.sort_by(|a, b| a.name.cmp(&b.name));
    eds
}

/// Return all LOINC editions in the corpus sorted deterministically by version.
fn all_loinc_editions(corpus: &FuzzCorpus) -> Vec<&EditionSample> {
    let mut eds: Vec<&EditionSample> = corpus
        .editions
        .values()
        .filter(|e| e.system == LOINC && e.version.is_some())
        .collect();
    eds.sort_by(|a, b| a.version.cmp(&b.version));
    eds
}

fn pick_active_code<'a>(ed: Option<&'a EditionSample>, rng: &mut Rng) -> &'a str {
    if let Some(e) = ed
        && !e.active_codes.is_empty()
    {
        return pick(rng, &e.active_codes).0.as_str();
    }
    pick(rng, FALLBACK_SCT_ACTIVE)
}

fn pick_loinc_code<'a>(ed: Option<&'a EditionSample>, rng: &mut Rng) -> (&'a str, &'a str) {
    if let Some(e) = ed
        && !e.active_codes.is_empty()
    {
        let (c, d) = pick(rng, &e.active_codes);
        return (c.as_str(), d.as_str());
    }
    *pick(rng, FALLBACK_LOINC_CODES)
}

fn sanitize_ecl_term(raw: &str) -> Option<String> {
    for tok in raw.split(|c: char| !c.is_alphanumeric()) {
        if tok.chars().count() >= 4
            && tok.chars().count() <= 16
            && tok.chars().all(char::is_alphabetic)
        {
            return Some(tok.to_lowercase());
        }
    }
    None
}

fn make_ecl_vs(ecl: &str, version: Option<&str>, tok: &str) -> Value {
    let mut inc = json!({
        "system": SCT,
        "filter": [{
            "property": "constraint",
            "op": "=",
            "value": ecl
        }]
    });
    if let Some(ver) = version {
        inc["version"] = json!(ver);
    }
    json!({
        "resourceType": "ValueSet",
        "url": format!("http://example.org/fhir/ValueSet/mev-ecl-{tok}"),
        "version": "1.0.0",
        "status": "active",
        "compose": { "include": [inc] }
    })
}

/// Entry point for the `multiedition_ecl_version_deep` (`mev`) stateless fuzz family.
pub fn gen_multiedition_ecl_version_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let s = scale.max(1);

    gen_non_english_lookup_and_concrete(&mut cases, corpus, rng, s, rel);
    gen_deep_ecl_refine_and_meta(&mut cases, corpus, rng, s, rel);
    gen_multiversion_pinning_matrix(&mut cases, corpus, rng, s, rel);

    cases
}

// ===========================================================================
// Pillar 1: All Non-English & Specialized SNOMED Editions ($lookup + Concrete)
// ===========================================================================

fn gen_non_english_lookup_and_concrete(
    cases: &mut Vec<FuzzCase>,
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) {
    let sct_eds = all_sct_editions(corpus);

    // Fallback synthetic edition descriptors when corpus is empty (unit tests)
    let fallback_versions: &[(&str, &str)] = &[
        (
            "sct-nl-20260930",
            "http://snomed.info/sct/11000146104/version/20260930",
        ),
        (
            "sct-es-20250510",
            "http://snomed.info/sct/449081005/version/20250510",
        ),
        (
            "sct-uk-20261021",
            "http://snomed.info/sct/83821000000107/version/20261021",
        ),
        (
            "sct-au-20230731",
            "http://snomed.info/sct/32506021000036107/version/20230731",
        ),
        (
            "sct-dk-20250930",
            "http://snomed.info/sct/554471000005108/version/20250930",
        ),
        (
            "sct-ch-20260607",
            "http://snomed.info/sct/2011000195101/version/20260607",
        ),
        (
            "sct-be-20231115",
            "http://snomed.info/sct/11000172109/version/20231115",
        ),
        (
            "sct-se-20231130",
            "http://snomed.info/sct/45991000052106/version/20231130",
        ),
        (
            "sct-loinc-20261021",
            "http://snomed.info/sct/11010000107/version/20261021",
        ),
        (
            "sct-ips-20241216",
            "http://snomed.info/sct/827022005/version/20241216",
        ),
        (
            "sct-us-20260901",
            "http://snomed.info/sct/731000124108/version/20260901",
        ),
        (
            "sct-intl-20260701",
            "http://snomed.info/sct/900000000000207008/version/20260701",
        ),
    ];

    let ed_list: Vec<(&str, &str, Option<&EditionSample>)> = if !sct_eds.is_empty() {
        sct_eds
            .iter()
            .filter_map(|e| {
                let ver = e.version.as_deref()?;
                // Skip test edition for main clinical non-English sweep (covered in pinning)
                if e.name.contains("test") {
                    return None;
                }
                Some((e.name.as_str(), ver, Some(*e)))
            })
            .collect()
    } else {
        fallback_versions
            .iter()
            .map(|&(n, v)| (n, v, None))
            .collect()
    };

    let mut idx = 0usize;
    let prop_bundles: &[&[&str]] = &[
        &["normalForm"],
        &["normalFormTerse"],
        &["*"],
        &["parent", "child", "sufficientlyDefined"],
        &["effectiveTime", "moduleId", "inactive"],
        &[
            "normalForm",
            "normalFormTerse",
            "sufficientlyDefined",
            "parent",
        ],
    ];

    for &(ed_name, ver_uri, ed_opt) in &ed_list {
        let (match_langs, mismatch_langs) = edition_lang_matrix(ed_name);
        let ed_only = edition_only_uri(ver_uri);

        // 1A: Primitive concepts with defining attributes -> normalForm / normalFormTerse / *
        let prim_reps = scale.clamp(1, 3);
        for r in 0..prim_reps {
            let code = ed_opt
                .and_then(|e| {
                    if !e.primitive_with_defining_attrs.is_empty() {
                        Some(pick(rng, &e.primitive_with_defining_attrs).as_str())
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| pick_active_code(ed_opt, rng));
            let dl = if r % 2 == 0 {
                *pick(rng, match_langs)
            } else {
                *pick(rng, mismatch_langs)
            };
            let props = *pick(rng, prop_bundles);
            let mut ps = vec![p_uri("system", SCT), p_code("code", code)];
            // Mix exact version vs edition-only version
            if r % 3 == 2 {
                ps.push(p_str("version", &ed_only));
            } else {
                ps.push(p_str("version", ver_uri));
            }
            if r % 2 == 0 {
                ps.push(p_code("displayLanguage", dl));
            }
            for &prop in props {
                ps.push(p_code("property", prop));
            }
            let mut c = FuzzCase::post(
                format!("{ALIAS}-{rel}-lk-prim-{idx}"),
                FAM,
                format!("lookup_prim_def_{ed_name}"),
                rel,
                "/CodeSystem/$lookup",
                params(ps),
            );
            if r % 2 == 1 {
                c = c.with_header("Accept-Language", dl);
            }
            cases.push(c);
            idx += 1;
        }

        // 1B: Sufficiently-defined concepts -> normalForm, normalFormTerse, parent, child, effectiveTime, moduleId
        let sd_reps = (scale / 2).max(1);
        for r in 0..sd_reps {
            let code = ed_opt
                .and_then(|e| {
                    if !e.sufficiently_defined_codes.is_empty() {
                        Some(pick(rng, &e.sufficiently_defined_codes).as_str())
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| pick_active_code(ed_opt, rng));
            let dl = *pick(rng, match_langs);
            let al = *pick(rng, ALL_ACCEPT_LANGUAGES);
            let props = prop_bundles[(idx + r) % prop_bundles.len()];
            let mut ps = vec![
                p_uri("system", SCT),
                p_str("version", ver_uri),
                p_code("code", code),
                p_code("displayLanguage", dl),
            ];
            for &prop in props {
                ps.push(p_code("property", prop));
            }
            let mut c = FuzzCase::post(
                format!("{ALIAS}-{rel}-lk-sd-{idx}"),
                FAM,
                format!("lookup_suff_def_{ed_name}"),
                rel,
                "/CodeSystem/$lookup",
                params(ps),
            );
            if r % 2 == 0 {
                c = c.with_header("Accept-Language", al);
            }
            cases.push(c);
            idx += 1;
        }

        // 1C: Concrete-domain concepts (valueInteger vs valueDecimal via MRCM!)
        let concrete_list: Vec<(&str, &str)> = ed_opt
            .map(|e| {
                e.concrete_domain_codes
                    .iter()
                    .map(|(c, a, _, _)| (c.as_str(), a.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        if !concrete_list.is_empty() {
            for r in 0..scale.clamp(1, 4) {
                let &(code, attr) = pick(rng, &concrete_list);
                let dl = *pick(rng, match_langs);
                let mut ps = vec![
                    p_uri("system", SCT),
                    p_str("version", ver_uri),
                    p_code("code", code),
                    p_code("displayLanguage", dl),
                ];
                if r % 2 == 0 {
                    ps.push(p_code("property", "*"));
                    ps.push(p_code("property", "normalForm"));
                    ps.push(p_code("property", "normalFormTerse"));
                } else {
                    ps.push(p_code("property", attr));
                    ps.push(p_code("property", "1142139005")); // count (integer via MRCM)
                    ps.push(p_code("property", "1142135004")); // strength numerator (decimal via MRCM)
                    ps.push(p_code("property", "sufficientlyDefined"));
                }
                cases.push(FuzzCase::post(
                    format!("{ALIAS}-{rel}-lk-conc-{idx}"),
                    FAM,
                    format!("lookup_concrete_mrcm_{ed_name}"),
                    rel,
                    "/CodeSystem/$lookup",
                    params(ps),
                ));
                idx += 1;
            }
        }

        // 1D: Non-English designations & dialect lookup (GET & POST with Accept-Language + displayLanguage)
        let ne_code = ed_opt
            .and_then(|e| {
                if !e.non_english_concepts.is_empty() {
                    Some(pick(rng, &e.non_english_concepts).0.as_str())
                } else {
                    None
                }
            })
            .unwrap_or_else(|| pick_active_code(ed_opt, rng));
        let dl_match = *pick(rng, match_langs);
        let dl_miss = *pick(rng, mismatch_langs);
        // GET with matching Accept-Language & property=*
        cases.push(
            FuzzCase::get(
                format!("{ALIAS}-{rel}-lk-get-ne-{idx}"),
                FAM,
                format!("lookup_get_non_en_{ed_name}"),
                rel,
                qs(
                    "/CodeSystem/$lookup",
                    [
                        ("system", SCT),
                        ("version", ver_uri),
                        ("code", ne_code),
                        ("property", "*"),
                        ("property", "normalForm"),
                    ],
                ),
            )
            .with_header("Accept-Language", dl_match),
        );
        idx += 1;

        // POST with conflicting displayLanguage vs Accept-Language (displayLanguage must win!)
        cases.push(
            FuzzCase::post(
                format!("{ALIAS}-{rel}-lk-lang-prio-{idx}"),
                FAM,
                format!("lookup_lang_priority_{ed_name}"),
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", SCT),
                    p_str("version", ver_uri),
                    p_code("code", ne_code),
                    p_code("displayLanguage", dl_miss),
                    p_code("property", "normalForm"),
                    p_code("property", "effectiveTime"),
                    p_code("property", "moduleId"),
                ]),
            )
            .with_header("Accept-Language", dl_match),
        );
        idx += 1;

        // 1E: Inactive/retired concepts across editions
        let inact_code = ed_opt
            .and_then(|e| {
                if !e.inactive_with_hist.is_empty() {
                    Some(pick(rng, &e.inactive_with_hist).as_str())
                } else if !e.inactive_codes.is_empty() {
                    Some(pick(rng, &e.inactive_codes).0.as_str())
                } else {
                    None
                }
            })
            .unwrap_or("126877002");
        cases.push(FuzzCase::post(
            format!("{ALIAS}-{rel}-lk-inact-{idx}"),
            FAM,
            format!("lookup_inactive_{ed_name}"),
            rel,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", SCT),
                p_str("version", ver_uri),
                p_code("code", inact_code),
                p_code("displayLanguage", dl_match),
                p_code("property", "*"),
                p_code("property", "inactive"),
                p_code("property", "effectiveTime"),
                p_code("property", "moduleId"),
            ]),
        ));
        idx += 1;
    }
}

// ===========================================================================
// Pillar 2: Deep ECL 2.2 refine.rs & meta.rs Torture (English & Non-English)
// ===========================================================================

fn gen_deep_ecl_refine_and_meta(
    cases: &mut Vec<FuzzCase>,
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) {
    let sct_eds = all_sct_editions(corpus);

    // Target a diverse set of editions: Intl, US, NL, UK, ES, CH, BE, DK, SE, AU, LOINC-SCT
    let target_prefixes = [
        "sct-intl-20260701",
        "sct-us-20260901",
        "sct-nl-20260930",
        "sct-uk-20261021",
        "sct-es-20250510",
        "sct-ch-20260607",
        "sct-be-20231115",
        "sct-dk-20250930",
        "sct-se-20231130",
        "sct-au-20230731",
        "sct-loinc-20261021",
    ];
    let mut picked_eds: Vec<(&str, &str, Option<&EditionSample>)> = Vec::new();
    for pref in target_prefixes {
        if let Some(e) = sct_eds.iter().find(|e| e.name == pref)
            && let Some(v) = e.version.as_deref()
        {
            picked_eds.push((e.name.as_str(), v, Some(*e)));
        }
    }
    if picked_eds.is_empty() {
        picked_eds.push((
            "sct-intl-20260701",
            "http://snomed.info/sct/900000000000207008/version/20260701",
            None,
        ));
        picked_eds.push((
            "sct-nl-20260930",
            "http://snomed.info/sct/11000146104/version/20260930",
            None,
        ));
    }

    let mut idx = 0usize;

    // -----------------------------------------------------------------------
    // 2A: Deep refine.rs Torture (nested, multi-group, cardinalities, R, dot,
    //     attribute-set AND/OR/MINUS, !=, concrete #int/#decimal/"string", CSR vs SQL)
    // -----------------------------------------------------------------------
    let refine_templates: &[(&str, &str)] = &[
        // Nested 2-level & 3-level refinements
        (
            "nested_2lvl",
            "<< 404684003 : 363698007 = (<< 123037004 : 272741003 = 7771000)",
        ),
        (
            "nested_3lvl",
            "<< 64572001 : { 363698007 = (<< 442083009 : 272741003 = (<< 272741003 OR 24028007)), 116676008 = << 49755003 }",
        ),
        // Multi-group refinements (two distinct role groups)
        (
            "multigroup_and",
            "<< 404684003 : { 363698007 = << 39057004 , 116676008 = << 49755003 } , { 363698007 = << 39607008 }",
        ),
        (
            "multigroup_or",
            "<< 64572001 : { 363698007 = << 39607008 , 116676008 = << 409774005 } OR { 363698007 = << 80891009 , 246454002 = << 255399007 }",
        ),
        // Group cardinalities + attribute cardinalities
        (
            "card_attr_0_0",
            "<< 73211009 : [0..0] 363698007 = << 80891009",
        ),
        (
            "card_attr_1_star",
            "<< 233604007 : [1..*] 116676008 = << 409774005",
        ),
        (
            "card_attr_2_3",
            "<< 404684003 : [2..3] 363698007 = << 123037004",
        ),
        ("card_attr_0_1", "<< 195967001 : [0..1] 246454002 = *"),
        (
            "card_group_0_0",
            "<< 73211009 : [0..0] { 363698007 = << 123037004 , 116676008 = << 49755003 }",
        ),
        (
            "card_group_2_3",
            "<< 404684003 : [2..3] { 363698007 = << 123037004 }",
        ),
        (
            "card_group_1_1",
            "<< 233604007 : [1..1] { 363698007 = << 39607008 , [1..*] 116676008 = << 409774005 }",
        ),
        // Reverse attributes (R) with cardinalities, groups, and nesting
        ("reverse_basic", "<< 123037004 : R 363698007 = << 233604007"),
        (
            "reverse_card_1_star",
            "<< 49755003 : [1..*] R 116676008 = << 64572001",
        ),
        (
            "reverse_card_0_0",
            "<< 39607008 : [0..0] R 363698007 = << 73211009",
        ),
        (
            "reverse_nested",
            "<< 123037004 : R 363698007 = (<< 64572001 : 246075003 = << 409822003)",
        ),
        // Dotted attributes (single, chained, boolean combined)
        ("dot_single", "(<< 233604007).363698007"),
        (
            "dot_chained",
            "(<< 404684003 : 363698007 = << 39607008).116676008",
        ),
        (
            "dot_minus",
            "((<< 233604007).363698007) MINUS ((<< 195967001).363698007)",
        ),
        (
            "dot_and_refine",
            "((<< 64572001).363698007) : 272741003 = 7771000",
        ),
        // Attribute-set AND / OR / MINUS + attribute name disjunction/exclusion + !=
        (
            "attr_name_or",
            "<< 64572001 : (363698007 OR 116676008) = << 39607008",
        ),
        (
            "attr_name_minus",
            "<< 233604007 : (<< 410662002 MINUS 116680003) = << 409774005",
        ),
        ("attr_val_neq", "<< 233604007 : 363698007 != 39607008"),
        (
            "attr_set_and_or",
            "<< 64572001 : (363698007 = << 39607008 AND 116676008 = << 409774005) OR (363698007 = << 80891009 AND 246075003 = *)",
        ),
        ("attr_wildcard_name", "<< 73211009 : * = << 123037004"),
        // Large focus set (*) to trigger CSR fast-path in refine.rs
        (
            "csr_star_group",
            "* : { 363698007 = << 39607008 , 116676008 = << 409774005 }",
        ),
        (
            "csr_star_concrete_int",
            "* : 1142139005 >= #2 AND 1142139005 <= #4",
        ),
        // Concrete value comparisons: =, !=, <, <=, >, >= on #int, #decimal, "string"
        ("concrete_eq_int", "<< 373873005 : 1142139005 = #1"),
        ("concrete_neq_int", "<< 373873005 : 1142139005 != #1"),
        (
            "concrete_gt_lt_dec",
            "<< 373873005 : { 1142135004 >= #2.5 , 1142135004 <= #500.0 }",
        ),
        ("concrete_lt_dec", "<< 373873005 : 1142135004 < #1.5"),
        (
            "concrete_gt_dec",
            "<< 373873005 : [1..*] 1142135004 > #100.5",
        ),
        ("concrete_card_0_0", "<< 763158003 : [0..0] 1142139005 > #1"),
        ("concrete_string_eq", "<< 373873005 : 1142135004 = \"500\""),
        ("concrete_string_neq", "<< 373873005 : 1142139005 != \"1\""),
    ];

    // Emit every refine template across scale-weighted rotating English & non-English editions
    for (ti, &(tag, ecl)) in refine_templates.iter().enumerate() {
        let reps = if ti < 18 { scale.clamp(1, 2) } else { 1 };
        for r in 0..reps {
            let &(ed_name, ver_uri, _) = &picked_eds[(ti + r * 3) % picked_eds.len()];
            let (match_langs, _) = edition_lang_matrix(ed_name);
            let dl = *pick(rng, match_langs);
            let tok = rand_tok(rng);
            let vs = make_ecl_vs(ecl, Some(ver_uri), &tok);
            let mut ps = vec![
                p_res("valueSet", vs),
                p_int("count", 15),
                p_code("displayLanguage", dl),
            ];
            if r % 2 == 1 {
                ps.push(p_bool("includeDesignations", true));
            }
            cases.push(FuzzCase::post(
                format!("{ALIAS}-{rel}-ecl-ref-{tag}-{idx}"),
                FAM,
                format!("ecl_refine_{tag}"),
                rel,
                "/ValueSet/$expand",
                params(ps),
            ));
            idx += 1;
        }
    }

    // Dynamic sampled concrete-domain ECL queries from each concrete-capable edition (Intl, NL, UK, LOINC-SCT)
    for &(ed_name, ver_uri, ed_opt) in &picked_eds {
        let Some(ed) = ed_opt else { continue };
        if ed.concrete_domain_codes.is_empty() {
            continue;
        }
        let ops = ["=", "!=", "<", "<=", ">", ">="];
        for r in 0..scale.clamp(1, 3) {
            let (_, attr_code, _, raw_val) = pick(rng, &ed.concrete_domain_codes);
            let op = ops[(idx + r) % ops.len()];
            let ecl = format!("<< 373873005 : {attr_code} {op} #{raw_val}");
            let tok = rand_tok(rng);
            cases.push(FuzzCase::post(
                format!("{ALIAS}-{rel}-ecl-conc-dyn-{idx}"),
                FAM,
                format!("ecl_concrete_dyn_{ed_name}"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", make_ecl_vs(&ecl, Some(ver_uri), &tok)),
                    p_int("count", 12),
                ]),
            ));
            idx += 1;
        }
    }

    // -----------------------------------------------------------------------
    // 2B: Deep meta.rs Torture (HISTORY-MIN/MOD/MAX, {{ C ... }}, {{ D ... }}, {{ M ... }})
    //     across English AND Non-English SNOMED editions!
    // -----------------------------------------------------------------------
    let history_templates: &[(&str, &str)] = &[
        ("hist_min", "<< 73211009 {{ + HISTORY-MIN }}"),
        ("hist_mod", "<< 233604007 {{ + HISTORY-MOD }}"),
        ("hist_max", "<< 195967001 {{ + HISTORY-MAX }}"),
        (
            "hist_explicit_sameas",
            "<< 73211009 {{ + HISTORY(900000000000527005) }}",
        ),
        (
            "hist_explicit_multi",
            "<< 64572001 : 363698007 = << 39607008 {{ + HISTORY(900000000000526001 OR 900000000000528000) }}",
        ),
        (
            "hist_with_c_inactive",
            "(<< 73211009 {{ + HISTORY-MAX }}) {{ C active = 0 }}",
        ),
    ];
    for (hi, &(htag, ecl)) in history_templates.iter().enumerate() {
        for r in 0..scale.clamp(1, 2) {
            let &(ed_name, ver_uri, _) = &picked_eds[(hi + r * 2) % picked_eds.len()];
            let tok = rand_tok(rng);
            cases.push(FuzzCase::post(
                format!("{ALIAS}-{rel}-ecl-hist-{htag}-{idx}"),
                FAM,
                format!("ecl_meta_{htag}"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", make_ecl_vs(ecl, Some(ver_uri), &tok)),
                    p_int("count", 15),
                    p_bool("activeOnly", r % 2 == 1),
                    p_code("property", "inactive"),
                ]),
            ));
            idx += 1;
            let _ = ed_name;
        }
    }

    // Per-edition {{ C ... }}, {{ D ... }}, {{ M ... }} filters using REAL modules, effectiveTimes,
    // language refsets, non-English terms, and record refsets!
    for &(ed_name, ver_uri, ed_opt) in &picked_eds {
        let (match_langs, _) = edition_lang_matrix(ed_name);
        let dl = match_langs[0];

        // {{ C ... }} concept filter (effectiveTime, active, moduleId, definitionStatus)
        let mod_code = ed_opt
            .and_then(|e| e.modules.first().map(String::as_str))
            .unwrap_or("900000000000207008");
        let eff_time_raw = ed_opt
            .and_then(|e| e.effective_times.first().map(String::as_str))
            .unwrap_or("20200131");
        let eff_time: String = eff_time_raw
            .chars()
            .filter(|c| c.is_ascii_digit())
            .collect();
        let eff_time = if eff_time.len() == 8 {
            eff_time
        } else {
            "20200131".to_string()
        };

        let c_ecls = [
            "<< 73211009 {{ C active = 1 , definitionStatus = defined }}".to_string(),
            "<< 73211009 {{ C active = 1 , definitionStatus = primitive }}".to_string(),
            format!(
                "<< 64572001 {{{{ C effectiveTime >= \"{eff_time}\" , moduleId = {mod_code} }}}}"
            ),
            "<< 404684003 {{ C active = 0 , definitionStatusId = 900000000000074008 }}".to_string(),
            format!(
                "<< 233604007 {{{{ C effectiveTime <= \"{eff_time}\" , moduleId != 900000000000012004 }}}}"
            ),
        ];
        for (ci, ecl) in c_ecls.iter().take(scale.clamp(2, 5)).enumerate() {
            let tok = rand_tok(rng);
            cases.push(FuzzCase::post(
                format!("{ALIAS}-{rel}-ecl-c-{ed_name}-{ci}-{idx}"),
                FAM,
                format!("ecl_meta_concept_{ed_name}"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", make_ecl_vs(ecl, Some(ver_uri), &tok)),
                    p_int("count", 15),
                    p_bool("activeOnly", ci != 3),
                    p_code("displayLanguage", dl),
                ]),
            ));
            idx += 1;
        }

        // {{ D ... }} description filter (term, type=FSN/syn, language, dialect preferred/acceptable)
        let lang_refset = ed_opt
            .and_then(|e| e.language_refsets.first().map(String::as_str))
            .unwrap_or("900000000000509007");
        let lang_code = ed_opt
            .and_then(|e| {
                e.languages
                    .iter()
                    .find(|l| l.as_str() != "en")
                    .or_else(|| e.languages.first())
                    .map(String::as_str)
            })
            .unwrap_or("en");
        let sample_term = ed_opt
            .and_then(|e| {
                e.non_english_concepts
                    .first()
                    .and_then(|(_, _, t)| sanitize_ecl_term(t))
                    .or_else(|| e.words.first().cloned())
            })
            .unwrap_or_else(|| "diab".to_string());

        let d_ecls = [
            format!("<< 404684003 {{{{ D term = \"{sample_term}\" , language = {lang_code} }}}}"),
            format!("<< 73211009 {{{{ D type = FSN , dialectId = {lang_refset} (preferred) }}}}"),
            format!("<< 73211009 {{{{ D type = syn , dialectId = {lang_refset} (acceptable) }}}}"),
            format!(
                "<< 233604007 {{{{ D term != \"viral\" , typeId = 900000000000013009 , language = {lang_code} , dialectId = {lang_refset} }}}}"
            ),
            "<< 195967001 {{ D term = wild:\"*asthma*\" , active = 1 }}".to_string(),
        ];
        for (di, ecl) in d_ecls.iter().take(scale.clamp(2, 5)).enumerate() {
            let tok = rand_tok(rng);
            cases.push(FuzzCase::post(
                format!("{ALIAS}-{rel}-ecl-d-{ed_name}-{di}-{idx}"),
                FAM,
                format!("ecl_meta_desc_{ed_name}"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", make_ecl_vs(ecl, Some(ver_uri), &tok)),
                    p_int("count", 15),
                    p_code("displayLanguage", dl),
                    p_bool("includeDesignations", di % 2 == 0),
                ]),
            ));
            idx += 1;
        }

        // {{ M ... }} member filters on real record refsets
        let rec_refset = ed_opt.and_then(|e| {
            // Prefer refsets with more than 2 fields when available, else any record refset
            e.record_refsets
                .iter()
                .find(|(_, fs)| fs.len() > 2)
                .or_else(|| e.record_refsets.first())
                .or(None)
        });
        let (rs_code, rs_fields): (&str, &[String]) = match rec_refset {
            Some((c, fs)) => (c.as_str(), fs.as_slice()),
            None => ("700043003", &[]),
        };
        let m_ecls = [
            format!("^ {rs_code} {{{{ M active = 1 }}}}"),
            format!("^ {rs_code} {{{{ M active = 1 , moduleId = {mod_code} }}}}"),
            format!(
                "(^ {rs_code} {{{{ M effectiveTime >= \"{eff_time}\" }}}}) {{{{ C active = 1 }}}}"
            ),
        ];
        for (mi, ecl) in m_ecls.iter().take(scale.clamp(1, 3)).enumerate() {
            let tok = rand_tok(rng);
            cases.push(FuzzCase::post(
                format!("{ALIAS}-{rel}-ecl-m-{ed_name}-{mi}-{idx}"),
                FAM,
                format!("ecl_meta_member_{ed_name}"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", make_ecl_vs(ecl, Some(ver_uri), &tok)),
                    p_int("count", 15),
                    p_code("displayLanguage", dl),
                ]),
            ));
            idx += 1;
        }
        // If refset has an extra field like mapTarget or correlationId, test member filter on it too
        if let Some(extra_f) = rs_fields
            .iter()
            .find(|f| !matches!(f.as_str(), "effectiveTime" | "moduleId"))
        {
            let ecl = format!("^ {rs_code} {{{{ M active = 1 , {extra_f} != \"\" }}}}");
            let tok = rand_tok(rng);
            cases.push(FuzzCase::post(
                format!("{ALIAS}-{rel}-ecl-mfield-{ed_name}-{idx}"),
                FAM,
                format!("ecl_meta_member_field_{ed_name}"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", make_ecl_vs(&ecl, Some(ver_uri), &tok)),
                    p_int("count", 10),
                ]),
            ));
            idx += 1;
        }
    }
}

// ===========================================================================
// Pillar 3: Multi-Version Pinning & Cross-Operation Matrices (R3 / R4 / R5)
// ===========================================================================

fn gen_multiversion_pinning_matrix(
    cases: &mut Vec<FuzzCase>,
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) {
    let loinc_eds = all_loinc_editions(corpus);
    let sct_eds = all_sct_editions(corpus);
    let mut idx = 0usize;

    let loinc_versions: Vec<&str> = if !loinc_eds.is_empty() {
        loinc_eds
            .iter()
            .filter_map(|e| e.version.as_deref())
            .collect()
    } else {
        vec!["2.81", "2.82", "2.83"]
    };

    // Multi-version SNOMED pairs (older vs newer of Intl, US, NL, UK, CH)
    let mv_sct_versions: &[(&str, &str, &str)] = &[
        (
            "intl",
            "http://snomed.info/sct/900000000000207008/version/20240201",
            "http://snomed.info/sct/900000000000207008/version/20260701",
        ),
        (
            "intl_mid",
            "http://snomed.info/sct/900000000000207008/version/20240801",
            "http://snomed.info/sct/900000000000207008/version/20250201",
        ),
        (
            "us",
            "http://snomed.info/sct/731000124108/version/20230301",
            "http://snomed.info/sct/731000124108/version/20260901",
        ),
        (
            "us_mid",
            "http://snomed.info/sct/731000124108/version/20240301",
            "http://snomed.info/sct/731000124108/version/20250301",
        ),
        (
            "nl",
            "http://snomed.info/sct/11000146104/version/20240930",
            "http://snomed.info/sct/11000146104/version/20260930",
        ),
        (
            "uk",
            "http://snomed.info/sct/83821000000107/version/20230412",
            "http://snomed.info/sct/83821000000107/version/20261021",
        ),
        (
            "ch",
            "http://snomed.info/sct/2011000195101/version/20230607",
            "http://snomed.info/sct/2011000195101/version/20260607",
        ),
    ];

    let version_rule_params = [
        "system-version",
        "force-system-version",
        "check-system-version",
        "default-version",
    ];

    // -----------------------------------------------------------------------
    // 3A: LOINC 2.81 / 2.82 / 2.83 + Installed `loinc-supplement-uz` + Inline Supplement
    // -----------------------------------------------------------------------
    for &lver in &loinc_versions {
        let ed_opt = loinc_eds
            .iter()
            .find(|e| e.version.as_deref() == Some(lver))
            .copied();
        let (lcode, ldisp) = pick_loinc_code(ed_opt, rng);
        let &(uz_code, uz_disp) = pick(rng, LOINC_SUPP_UZ_CODES);

        // 3A.1: $lookup with installed loinc-supplement-uz across 2.81 / 2.82 / 2.83
        for dl in ["uz", "en", "uz,en;q=0.5"] {
            cases.push(FuzzCase::post(
                format!("{ALIAS}-{rel}-loinc-uz-lk-{lver}-{idx}"),
                FAM,
                "mv_loinc_uz_lookup",
                rel,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", LOINC),
                    p_str("version", lver),
                    p_code("code", uz_code),
                    p_code("displayLanguage", dl),
                    p_code("property", "*"),
                ]),
            ));
            idx += 1;
        }

        // 3A.2: $expand with version pinning rules (system-version, force-system-version,
        //       check-system-version, default-version) + excludeNotForUI + activeOnly + property=*
        for (ri, &rule_param) in version_rule_params.iter().enumerate() {
            let tok = rand_tok(rng);
            let other_ver = loinc_versions[(ri + 1) % loinc_versions.len()];
            let mut inc = json!({
                "system": LOINC,
                "concept": [
                    { "code": lcode },
                    { "code": uz_code },
                    { "code": "2339-0" }
                ]
            });
            // For check-system-version & force-system-version, put a compose version (sometimes conflicting!)
            if rule_param == "force-system-version"
                || (rule_param == "check-system-version" && ri % 2 == 0)
            {
                inc["version"] = json!(other_ver);
            }
            let supp_ext_key = if rel.eq_ignore_ascii_case("r3") {
                "valueUri"
            } else {
                "valueCanonical"
            };
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("http://example.org/fhir/ValueSet/mev-loinc-pin-{tok}"),
                "status": "active",
                "extension": [{ "url": EXT_VS_SUPP, supp_ext_key: LOINC_SUPP_UZ_URL }],
                "compose": { "include": [inc] }
            });
            cases.push(FuzzCase::post(
                format!("{ALIAS}-{rel}-loinc-exp-{rule_param}-{lver}-{idx}"),
                FAM,
                format!("mv_loinc_expand_{rule_param}"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", vs),
                    p_canon_rel(rel, rule_param, format!("{LOINC}|{lver}")),
                    p_bool("includeDesignations", true),
                    p_bool("activeOnly", ri % 2 == 0),
                    p_bool("excludeNotForUI", ri % 2 == 1),
                    p_code("displayLanguage", if ri % 2 == 0 { "uz" } else { "en" }),
                    p_code("property", "*"),
                ]),
            ));
            idx += 1;
        }

        // 3A.3: $validate-code with LOINC version pins + Uzbek supplement display
        cases.push(FuzzCase::post(
            format!("{ALIAS}-{rel}-loinc-vc-uz-{lver}-{idx}"),
            FAM,
            "mv_loinc_validate_uz",
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", LOINC),
                p_str("version", lver),
                p_code("code", uz_code),
                p_str("display", uz_disp),
                p_code("displayLanguage", "uz"),
                p_canon_rel(rel, "useSupplement", LOINC_SUPP_UZ_URL),
            ]),
        ));
        idx += 1;

        // 3A.4: $expand with stored expansion + version pin (matching vs conflicting)
        let tok = rand_tok(rng);
        let stored_vs = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/ValueSet/mev-stored-loinc-{tok}"),
            "status": "active",
            "expansion": {
                "identifier": format!("urn:uuid:00000000-0000-4000-8000-000000{tok}"),
                "timestamp": "2026-01-01T00:00:00Z",
                "total": 2,
                "contains": [
                    { "system": LOINC, "version": lver, "code": lcode, "display": ldisp },
                    { "system": LOINC, "version": lver, "code": uz_code, "display": uz_disp }
                ]
            }
        });
        cases.push(FuzzCase::post(
            format!("{ALIAS}-{rel}-loinc-stored-exp-{lver}-{idx}"),
            FAM,
            "mv_stored_expansion",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", stored_vs),
                p_canon_rel(rel, "system-version", format!("{LOINC}|{lver}")),
                p_bool("includeDesignations", true),
                p_bool("excludeNotForUI", true),
            ]),
        ));
        idx += 1;
    }

    // -----------------------------------------------------------------------
    // 3B: Multi-Version SNOMED Pinning (Exact vs Edition-Only vs Unversioned vs
    //     Conflicting vs Missing) + Inline Supplements
    // -----------------------------------------------------------------------
    for &(family_tag, old_ver, new_ver) in mv_sct_versions {
        let ed_only = edition_only_uri(new_ver);
        let ed_opt = sct_eds
            .iter()
            .find(|e| e.version.as_deref() == Some(new_ver))
            .copied();
        let code = pick_active_code(ed_opt, rng);
        let (match_langs, _) = edition_lang_matrix(&format!("sct-{family_tag}"));
        let dl = match_langs[0];

        // 3B.1: All 4 version rules across old_ver, new_ver, and edition-only URI on $expand
        for (ri, &rule_param) in version_rule_params.iter().enumerate() {
            let tok = rand_tok(rng);
            let pin_ver = match ri % 3 {
                0 => old_ver,
                1 => new_ver,
                _ => ed_only.as_str(),
            };
            let mut inc = json!({
                "system": SCT,
                "filter": [{
                    "property": "concept",
                    "op": "is-a",
                    "value": "73211009"
                }]
            });
            if rule_param == "force-system-version" || rule_param == "check-system-version" {
                inc["version"] = json!(old_ver);
            }
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("http://example.org/fhir/ValueSet/mev-sct-pin-{tok}"),
                "status": "active",
                "compose": { "include": [inc] }
            });
            cases.push(FuzzCase::post(
                format!("{ALIAS}-{rel}-sct-exp-{family_tag}-{rule_param}-{idx}"),
                FAM,
                format!("mv_sct_expand_{rule_param}"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", vs),
                    p_canon_rel(rel, rule_param, format!("{SCT}|{pin_ver}")),
                    p_int("count", 10),
                    p_bool("activeOnly", ri % 2 == 0),
                    p_bool("includeDesignations", ri % 2 == 1),
                    p_code("displayLanguage", dl),
                    p_code("property", "*"),
                ]),
            ));
            idx += 1;
        }

        // 3B.2: Inline tx-resource SNOMED supplement + version pinning
        let tok = rand_tok(rng);
        let supp_url = format!("http://example.org/fhir/CodeSystem/mev-sct-supp-{tok}");
        let supp_cs = json!({
            "resourceType": "CodeSystem",
            "url": supp_url,
            "version": "1.0.0",
            "status": "active",
            "content": "supplement",
            "supplements": format!("{SCT}|{new_ver}"),
            "concept": [{
                "code": code,
                "designation": [{
                    "language": "x-mev",
                    "value": format!("Custom {family_tag} label {tok}")
                }]
            }]
        });
        let supp_ext_key = if rel.eq_ignore_ascii_case("r3") {
            "valueUri"
        } else {
            "valueCanonical"
        };
        let supp_vs = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/ValueSet/mev-sct-supp-vs-{tok}"),
            "status": "active",
            "extension": [{ "url": EXT_VS_SUPP, supp_ext_key: supp_url }],
            "compose": {
                "include": [{
                    "system": SCT,
                    "concept": [{ "code": code }, { "code": "73211009" }]
                }]
            }
        });
        cases.push(FuzzCase::post(
            format!("{ALIAS}-{rel}-sct-inline-supp-{family_tag}-{idx}"),
            FAM,
            "mv_sct_inline_supplement",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", supp_vs),
                p_res("tx-resource", supp_cs),
                p_canon_rel(rel, "system-version", format!("{SCT}|{new_ver}")),
                p_code("displayLanguage", "x-mev"),
                p_bool("includeDesignations", true),
            ]),
        ));
        idx += 1;
    }

    // 3B.3: Missing / uninstalled & conflicting version pin error handling
    let bad_pins: &[(&str, &str, &str)] = &[
        ("missing_loinc", LOINC, "http://loinc.org|2.70"),
        (
            "missing_sct_intl",
            SCT,
            "http://snomed.info/sct|http://snomed.info/sct/900000000000207008/version/20180131",
        ),
        (
            "missing_sct_ed",
            SCT,
            "http://snomed.info/sct|http://snomed.info/sct/999999999999999/version/20250101",
        ),
    ];
    for &(btag, sys, pin) in bad_pins {
        let code = if sys == LOINC { "2339-0" } else { "73211009" };
        for rule_param in [
            "system-version",
            "force-system-version",
            "check-system-version",
        ] {
            let tok = rand_tok(rng);
            let vs = json!({
                "resourceType": "ValueSet",
                "url": format!("http://example.org/fhir/ValueSet/mev-badpin-{tok}"),
                "status": "active",
                "compose": { "include": [{ "system": sys, "concept": [{ "code": code }] }] }
            });
            cases.push(FuzzCase::post(
                format!("{ALIAS}-{rel}-badpin-{btag}-{rule_param}-{idx}"),
                FAM,
                format!("mv_badpin_{btag}"),
                rel,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", vs),
                    p_canon_rel(rel, rule_param, pin),
                ]),
            ));
            idx += 1;
        }
    }

    // Conflicting check-system-version + force-system-version together
    {
        let tok = rand_tok(rng);
        let vs = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/ValueSet/mev-conflict-{tok}"),
            "status": "active",
            "compose": {
                "include": [{
                    "system": LOINC,
                    "version": "2.81",
                    "concept": [{ "code": "2339-0" }]
                }]
            }
        });
        cases.push(FuzzCase::post(
            format!("{ALIAS}-{rel}-conflict-rules-{idx}"),
            FAM,
            "mv_conflicting_version_rules",
            rel,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs),
                p_canon_rel(rel, "check-system-version", "http://loinc.org|2.83"),
                p_canon_rel(rel, "force-system-version", "http://loinc.org|2.82"),
            ]),
        ));
        idx += 1;
    }

    // -----------------------------------------------------------------------
    // 3C: $validate-code (Active, Inactive, CodeableConcept, SCG, <<< X)
    // -----------------------------------------------------------------------
    let scg_exprs = [
        "64572001:363698007=39057004",
        "=== 64572001:363698007=39607008",
        "<<< 73211009",
        "73211009+38341003",
        "64572001:{363698007=39607008,116676008=409774005}",
        "373873005:1142139005=#1",
    ];
    for r in 0..(scale * 3).max(4) {
        let &(_, old_ver, new_ver) = &mv_sct_versions[r % mv_sct_versions.len()];
        let ed_only = edition_only_uri(new_ver);
        let scg = scg_exprs[r % scg_exprs.len()];

        // CodeSystem/$validate-code on SCG expression with version pin
        cases.push(FuzzCase::post(
            format!("{ALIAS}-{rel}-vc-scg-cs-{idx}"),
            FAM,
            "mv_validate_scg_cs",
            rel,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", SCT),
                p_str("version", if r % 2 == 0 { new_ver } else { &ed_only }),
                p_code("code", scg),
            ]),
        ));
        idx += 1;

        // ValueSet/$validate-code with CodeableConcept mixing LOINC + multi-edition SNOMED
        let tok = rand_tok(rng);
        let vs = make_ecl_vs("<< 404684003", Some(new_ver), &tok);
        let cc = json!({
            "coding": [
                { "system": LOINC, "version": "2.81", "code": "2339-0" },
                { "system": SCT, "version": old_ver, "code": "73211009" },
                { "system": SCT, "version": new_ver, "code": scg }
            ],
            "text": "Multi-version clinical concept"
        });
        cases.push(FuzzCase::post(
            format!("{ALIAS}-{rel}-vc-cc-{idx}"),
            FAM,
            "mv_validate_codeable_concept",
            rel,
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", vs),
                json!({ "name": "codeableConcept", "valueCodeableConcept": cc }),
                p_canon_rel(rel, "system-version", format!("{SCT}|{new_ver}")),
                p_bool("activeOnly", r % 2 == 0),
            ]),
        ));
        idx += 1;
    }

    // -----------------------------------------------------------------------
    // 3D: $batch-validate-code (Mixed Per-Entry Version Overrides & Editions)
    // -----------------------------------------------------------------------
    for r in 0..scale.clamp(1, 3) {
        let &(_, old_sct, new_sct) = &mv_sct_versions[r % mv_sct_versions.len()];
        let ed_only_nl = "http://snomed.info/sct/11000146104";
        let batch = params(vec![
            json!({
                "name": "validation",
                "resource": params(vec![
                    p_uri("url", "http://loinc.org/vs"),
                    p_uri("system", LOINC),
                    p_code("code", "2339-0"),
                    p_canon_rel(rel, "system-version", "http://loinc.org|2.81"),
                ])
            }),
            json!({
                "name": "validation",
                "resource": params(vec![
                    p_uri("url", "http://loinc.org/vs"),
                    p_uri("system", LOINC),
                    p_code("code", "100150-2"),
                    p_canon_rel(rel, "system-version", "http://loinc.org|2.83"),
                    p_code("displayLanguage", "uz"),
                ])
            }),
            json!({
                "name": "validation",
                "resource": params(vec![
                    p_uri("url", "http://snomed.info/sct?fhir_vs"),
                    p_uri("system", SCT),
                    p_code("code", "73211009"),
                    p_canon_rel(rel, "force-system-version", format!("{SCT}|{old_sct}")),
                ])
            }),
            json!({
                "name": "validation",
                "resource": params(vec![
                    p_uri("url", "http://snomed.info/sct?fhir_vs=isa/64572001"),
                    p_uri("system", SCT),
                    p_code("code", "64572001:363698007=39057004"),
                    p_canon_rel(rel, "system-version", format!("{SCT}|{new_sct}")),
                ])
            }),
            json!({
                "name": "validation",
                "resource": params(vec![
                    p_uri("url", "http://snomed.info/sct?fhir_vs"),
                    p_uri("system", SCT),
                    p_code("code", "38341003"),
                    p_canon_rel(rel, "system-version", format!("{SCT}|{ed_only_nl}")),
                    p_code("displayLanguage", "nl"),
                ])
            }),
        ]);
        cases.push(FuzzCase::post(
            format!("{ALIAS}-{rel}-batch-vc-{idx}"),
            FAM,
            "mv_batch_validate_code",
            rel,
            "/ValueSet/$batch-validate-code",
            batch,
        ));
        idx += 1;
    }

    // -----------------------------------------------------------------------
    // 3E: $translate (Multi-Version Inline ConceptMap + Implicit SNOMED/LOINC Maps)
    // -----------------------------------------------------------------------
    for r in 0..scale.clamp(1, 3) {
        let tok = rand_tok(rng);
        let &(_, old_sct, new_sct) = &mv_sct_versions[r % mv_sct_versions.len()];
        let is_r5 = rel.eq_ignore_ascii_case("r5");
        let target_obj = if is_r5 {
            json!({ "code": "2339-0", "relationship": "equivalent" })
        } else {
            json!({ "code": "2339-0", "equivalence": "equivalent" })
        };
        let cm_url = format!("http://example.org/fhir/ConceptMap/mev-mv-{tok}");
        let mut cm = json!({
            "resourceType": "ConceptMap",
            "url": cm_url,
            "version": "1.0.0",
            "status": "active",
            "group": [{
                "source": SCT,
                "sourceVersion": old_sct,
                "target": LOINC,
                "targetVersion": "2.82",
                "element": [{
                    "code": "73211009",
                    "target": [target_obj]
                }]
            }]
        });
        if is_r5 {
            cm["sourceScopeCanonical"] = json!("http://snomed.info/sct?fhir_vs");
            cm["targetScopeCanonical"] = json!("http://loinc.org/vs");
        } else {
            cm["sourceUri"] = json!("http://snomed.info/sct?fhir_vs");
            cm["targetUri"] = json!("http://loinc.org/vs");
        }
        let mut tparams = if r % 2 == 0 {
            vec![
                p_res("tx-resource", cm),
                p_uri("url", &cm_url),
                p_uri("system", SCT),
                p_str("version", old_sct),
                p_code("code", "73211009"),
                p_canon_rel(rel, "system-version", "http://loinc.org|2.82"),
            ]
        } else {
            vec![
                p_res("conceptMap", cm),
                p_uri("system", SCT),
                p_str("version", new_sct),
                p_code("code", "73211009"),
                p_canon_rel(rel, "system-version", "http://loinc.org|2.82"),
            ]
        };
        if is_r5 {
            tparams.push(p_uri("targetsystem", LOINC));
        } else {
            tparams.push(p_uri("target", "http://loinc.org/vs"));
        }
        cases.push(FuzzCase::post(
            format!("{ALIAS}-{rel}-translate-cm-{idx}"),
            FAM,
            "mv_translate_inline_cm",
            rel,
            "/ConceptMap/$translate",
            params(tparams),
        ));
        idx += 1;

        // Implicit SNOMED historical association map (SAME AS = 900000000000527005)
        let inact_code = sct_eds
            .iter()
            .find(|e| e.version.as_deref() == Some(new_sct))
            .and_then(|e| e.inactive_with_hist.first().map(String::as_str))
            .unwrap_or("126877002");
        let mut imp_params = vec![
            p_uri("url", "http://snomed.info/sct?fhir_cm=900000000000527005"),
            p_uri("system", SCT),
            p_str("version", new_sct),
            p_code("code", inact_code),
        ];
        if !is_r5 {
            imp_params.push(p_uri("target", "http://snomed.info/sct?fhir_vs"));
        }
        cases.push(FuzzCase::post(
            format!("{ALIAS}-{rel}-translate-imp-sct-{idx}"),
            FAM,
            "mv_translate_implicit_sct",
            rel,
            "/ConceptMap/$translate",
            params(imp_params),
        ));
        idx += 1;
    }

    // -----------------------------------------------------------------------
    // 3F: $subsumes (Atomic + SCG Expressions Across Multi-Version/Multi-Edition SNOMED)
    // -----------------------------------------------------------------------
    let subsumes_pairs: &[(&str, &str, &str)] = &[
        ("atomic_subsumes", "64572001", "73211009"),
        ("atomic_subsumed_by", "73211009", "64572001"),
        ("atomic_equiv", "73211009", "73211009"),
        ("atomic_not_subsumed", "73211009", "233604007"),
        (
            "scg_subsumed_by_atomic",
            "64572001",
            "64572001:363698007=39057004",
        ),
        (
            "scg_vs_scg_refinement",
            "64572001:363698007=39057004",
            "64572001:{363698007=39057004,116676008=49755003}",
        ),
        ("scg_conjunction", "73211009", "73211009+38341003"),
        ("scg_concrete", "373873005", "373873005:1142139005=#1"),
    ];
    for (si, &(stag, code_a, code_b)) in subsumes_pairs.iter().enumerate() {
        for r in 0..scale.clamp(1, 2) {
            let &(_, old_sct, new_sct) = &mv_sct_versions[(si + r) % mv_sct_versions.len()];
            let ver = if r % 2 == 0 { new_sct } else { old_sct };
            cases.push(FuzzCase::post(
                format!("{ALIAS}-{rel}-subsumes-{stag}-{idx}"),
                FAM,
                format!("mv_subsumes_{stag}"),
                rel,
                "/CodeSystem/$subsumes",
                params(vec![
                    p_uri("system", SCT),
                    p_str("version", ver),
                    p_code("codeA", code_a),
                    p_code("codeB", code_b),
                ]),
            ));
            idx += 1;
        }
    }

    // -----------------------------------------------------------------------
    // 3G: $closure (Init + Multi-Edition & Version-Pinned Concept Closure Requests)
    // -----------------------------------------------------------------------
    for r in 0..scale.clamp(1, 2) {
        let tok = rand_tok(rng);
        let cname = format!("mev-closure-{rel}-{tok}");
        // Initialize fresh closure table
        cases.push(FuzzCase::post(
            format!("{ALIAS}-{rel}-closure-init-{idx}"),
            FAM,
            "mv_closure_init",
            rel,
            "/$closure",
            params(vec![p_str("name", &cname)]),
        ));
        idx += 1;

        // Uninitialized closure with version-pinned multi-edition concepts (error parity)
        let &(_, old_sct, new_sct) = &mv_sct_versions[r % mv_sct_versions.len()];
        cases.push(FuzzCase::post(
            format!("{ALIAS}-{rel}-closure-uninit-mv-{idx}"),
            FAM,
            "mv_closure_uninit_concepts",
            rel,
            "/$closure",
            params(vec![
                p_str("name", format!("mev-uninit-{rel}-{tok}")),
                json!({
                    "name": "concept",
                    "valueCoding": { "system": SCT, "version": new_sct, "code": "73211009" }
                }),
                json!({
                    "name": "concept",
                    "valueCoding": { "system": SCT, "version": old_sct, "code": "64572001" }
                }),
                json!({
                    "name": "concept",
                    "valueCoding": { "system": LOINC, "version": "2.81", "code": "2339-0" }
                }),
            ]),
        ));
        idx += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generators::{generate_all, resolve_family_alias};
    use std::collections::HashSet;

    #[test]
    fn test_mev_alias_and_r3_r4_r5_generation() {
        assert_eq!(resolve_family_alias("mev"), FAM);
        let corpus = FuzzCorpus::default();
        let rels = vec!["r3".to_string(), "r4".to_string(), "r5".to_string()];
        let fams = vec!["mev".to_string()];
        let cases = generate_all(&corpus, 20261207, 2, &rels, Some(&fams));
        assert!(
            cases.len() >= 300,
            "expected >=300 cases at scale=2 across R3/R4/R5, got {}",
            cases.len()
        );

        let mut seen_ids = HashSet::new();
        for c in &cases {
            assert_eq!(c.family, FAM);
            assert!(
                seen_ids.insert(c.case_id.clone()),
                "duplicate case_id {}",
                c.case_id
            );
            // R3 safety: never emit valueCanonical on /r3
            if c.release == "r3" {
                let s = serde_json::to_string(&c.body).unwrap_or_default();
                assert!(
                    !s.contains("valueCanonical"),
                    "R3 case {} emitted valueCanonical",
                    c.case_id
                );
            }
        }

        // Verify all 3 pillars are represented
        let subkinds: HashSet<&str> = cases.iter().map(|c| c.subkind.as_str()).collect();
        assert!(subkinds.iter().any(|s| s.starts_with("lookup_prim_def_")));
        assert!(subkinds.iter().any(|s| s.starts_with("ecl_refine_")));
        assert!(subkinds.iter().any(|s| s.starts_with("ecl_meta_")));
        assert!(subkinds.iter().any(|s| s.starts_with("mv_loinc_")));
        assert!(subkinds.iter().any(|s| s.starts_with("mv_sct_")));
        assert!(subkinds.iter().any(|s| s == &"mv_batch_validate_code"));
        assert!(subkinds.iter().any(|s| s.starts_with("mv_translate_")));
        assert!(subkinds.iter().any(|s| s.starts_with("mv_subsumes_")));
        assert!(subkinds.iter().any(|s| s.starts_with("mv_closure_")));

        // Determinism check
        let cases2 = generate_all(&corpus, 20261207, 2, &rels, Some(&fams));
        assert_eq!(cases.len(), cases2.len());
        for (a, b) in cases.iter().zip(&cases2) {
            assert_eq!(a.case_id, b.case_id);
            assert_eq!(a.path, b.path);
            assert_eq!(a.body, b.body);
        }
    }

    #[test]
    fn test_edition_only_uri_helper() {
        assert_eq!(
            edition_only_uri("http://snomed.info/sct/11000146104/version/20260930"),
            "http://snomed.info/sct/11000146104"
        );
        assert_eq!(
            edition_only_uri("http://snomed.info/sct/900000000000207008"),
            "http://snomed.info/sct/900000000000207008"
        );
    }
}
