//! Seeded FHIR STU3 (`/r3`) differential fuzz generator (`stu3_r3_deep`, alias `stu3`).
//!
//! Procedurally generates deterministic, seed-sensitive, scale-monotonic STU3 differential
//! test cases covering:
//! 1. `/r3/metadata`, `/r3/metadata?mode=terminology` (`Parameters`), `/r3/$versions`
//! 2. REST read, search, and `POST /_search` on `/r3/CodeSystem`, `/r3/ValueSet`, `/r3/ConceptMap`
//! 3. `POST` & `GET` `/r3/ValueSet/$expand` (inline STU3 `extensible: true`, `codesystem-subsumes`,
//!    `useSupplement` via `valueUri`, all 9 R3 filter ops, flags/paging, stored expansions, native editions)
//! 4. `/r3/ValueSet/$validate-code` & `/r3/CodeSystem/$validate-code` (`Coding`, `CodeableConcept`,
//!    `valueUri` with zero `valueCanonical`, displays, abstract/inactive/unknown codes)
//! 5. `/r3/CodeSystem/$lookup` (properties, designations, hierarchy, editions, `displayLanguage`)
//! 6. `/r3/ConceptMap/$translate` (inline STU3 `sourceReference`/`targetReference`, `sourceUri`/`targetUri`,
//!    `dependsOn.code`, `product.code`, `equivalence`, `reverse=true`, `unmapped.mode: "provided"`)
//! 7. `/r3/CodeSystem/$subsumes`, `/r3/$closure`, `/r3/ValueSet/$batch-validate-code`, `/r3/ValueSet/$compare`
//! 8. STU3 + XML combined cases (`_format`, `Accept`/`Content-Type: application/fhir+xml` across
//!    metadata, `$expand`, `$validate-code`, `$lookup`, `$translate`, `$subsumes`)
//! 9. Error & adversarial `/r3` cases (invalid params, unknown resources, malformed JSON/XML, missing args)

use serde_json::{Value, json};

use crate::types::{FhirVersion, FuzzCase, FuzzCorpus, Rng};

use super::{
    ADMIN_GENDER, ADMIN_GENDER_VS, BCP47, CPT, EXT_VS_SUPP, ISO3166, LOINC, MIME, NDC, SCT, UCUM,
    UNII, case_raw, form_encode, p_bool, p_cc, p_code, p_coding, p_int, p_res, p_str, p_uri,
    params, pick, pick_edition, pick_edition_code, pick_lang_for, pkg_cs_codes, pkg_vs_members, qs,
    val_str,
};

const FAM: &str = "stu3_r3_deep";
const R3: &str = "r3";
const EXT_CS_SUBSUMES: &str = "http://hl7.org/fhir/StructureDefinition/codesystem-subsumes";

const R3_FILTER_OPS: &[&str] = &[
    "=",
    "is-a",
    "descendent-of",
    "is-not-a",
    "regex",
    "in",
    "not-in",
    "generalizes",
    "exists",
];

const R3_EQUIVALENCES: &[&str] = &[
    "equivalent",
    "equal",
    "wider",
    "subsumes",
    "narrower",
    "specializes",
    "inexact",
    "unmatched",
    "disjoint",
];

const FALLBACK_R3_VS_URLS: &[&str] = &[
    "http://hl7.org/fhir/ValueSet/administrative-gender",
    "http://hl7.org/fhir/ValueSet/publication-status",
    "http://hl7.org/fhir/ValueSet/observation-status",
    "http://hl7.org/fhir/ValueSet/ucum-common",
    "http://hl7.org/fhir/ValueSet/name-use",
];

const FALLBACK_R3_CS_URLS: &[&str] = &[
    "http://hl7.org/fhir/administrative-gender",
    "http://hl7.org/fhir/publication-status",
    "http://hl7.org/fhir/observation-status",
    "http://hl7.org/fhir/name-use",
];

const FALLBACK_R3_CM_URLS: &[&str] = &[
    "http://hl7.org/fhir/ConceptMap/cm-administrative-gender-v2",
    "http://hl7.org/fhir/ConceptMap/cm-administrative-gender-v3",
    "http://hl7.org/fhir/ConceptMap/cm-name-use-v2",
];

/// Build a seeded inline STU3 CodeSystem using single-object `identifier`,
/// `codesystem-subsumes` modifierExtension, nested hierarchy, designations,
/// abstract (`notSelectable`), inactive, and custom properties.
fn synth_stu3_cs(rng: &mut Rng, tag: &str) -> (String, Value, Vec<(&'static str, &'static str)>) {
    let url = format!("http://example.org/fhir/r3/CodeSystem/fuzz-{tag}");
    let ver = *pick(rng, &["1.0.0", "1.1.0", "2.0.0"]);
    let lang_alt = *pick(rng, &["fr", "de", "es", "nl"]);
    let alt_dog = match lang_alt {
        "fr" => "Chien",
        "de" => "Hund",
        "es" => "Perro",
        _ => "Hond",
    };
    let case_sensitive = rng.gen_bool(75, 100);

    let cs = json!({
        "resourceType": "CodeSystem",
        "id": format!("fuzz-cs-{tag}"),
        "url": url,
        "version": ver,
        "name": format!("Stu3FuzzCs{tag}"),
        "status": "active",
        "experimental": false,
        "identifier": {
            "system": "urn:ietf:rfc:3986",
            "value": format!("urn:oid:2.16.840.1.113883.99.{}", 100 + rng.gen_range(900))
        },
        "caseSensitive": case_sensitive,
        "hierarchyMeaning": "is-a",
        "content": "complete",
        "property": [
            { "code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean" },
            { "code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean" },
            { "code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code" },
            { "code": "tag", "uri": "http://example.org/r3/prop/tag", "type": "code" },
            { "code": "rank", "uri": "http://example.org/r3/prop/rank", "type": "integer" }
        ],
        "concept": [
            {
                "code": "animal",
                "display": "Animal",
                "definition": "Root abstract concept in STU3 hierarchy",
                "modifierExtension": [{
                    "url": EXT_CS_SUBSUMES,
                    "valueCode": "mammal"
                }],
                "property": [
                    { "code": "notSelectable", "valueBoolean": true },
                    { "code": "tag", "valueCode": "root" },
                    { "code": "rank", "valueInteger": 1 }
                ]
            },
            {
                "code": "mammal",
                "display": "Mammal",
                "definition": "Warm-blooded vertebrate",
                "designation": [
                    { "language": lang_alt, "value": format!("Mammal-{lang_alt}") }
                ],
                "property": [
                    { "code": "tag", "valueCode": "group" },
                    { "code": "rank", "valueInteger": 2 }
                ],
                "concept": [
                    {
                        "code": "dog",
                        "display": "Dog",
                        "definition": "Domestic canine",
                        "designation": [
                            { "language": lang_alt, "value": alt_dog },
                            {
                                "language": "en",
                                "use": { "system": SCT, "code": "900000000000013009", "display": "Synonym" },
                                "value": "Canine"
                            }
                        ],
                        "property": [
                            { "code": "tag", "valueCode": "pet" },
                            { "code": "rank", "valueInteger": 3 }
                        ]
                    },
                    {
                        "code": "cat",
                        "display": "Cat",
                        "definition": "Domestic feline",
                        "property": [
                            { "code": "tag", "valueCode": "pet" },
                            { "code": "rank", "valueInteger": 4 }
                        ]
                    },
                    {
                        "code": "retired-wolf",
                        "display": "Retired Wolf",
                        "property": [
                            { "code": "inactive", "valueBoolean": true },
                            { "code": "status", "valueCode": "retired" },
                            { "code": "tag", "valueCode": "wild" }
                        ]
                    }
                ]
            },
            {
                "code": "bird",
                "display": "Bird",
                "property": [
                    { "code": "tag", "valueCode": "wild" },
                    { "code": "rank", "valueInteger": 5 }
                ]
            }
        ]
    });

    let codes = vec![
        ("animal", "Animal"),
        ("mammal", "Mammal"),
        ("dog", "Dog"),
        ("cat", "Cat"),
        ("retired-wolf", "Retired Wolf"),
        ("bird", "Bird"),
    ];
    (url, cs, codes)
}

/// Build an inline STU3 supplement targeting `base_cs_url`.
fn synth_stu3_supplement(rng: &mut Rng, tag: &str, base_cs_url: &str) -> (String, Value) {
    let url = format!("http://example.org/fhir/r3/CodeSystem/fuzz-supp-{tag}");
    let lang = *pick(rng, &["es", "de", "fr", "it"]);
    let cat_word = match lang {
        "es" => "Gato",
        "de" => "Katze",
        "fr" => "Chat",
        _ => "Gatto",
    };
    let supp = json!({
        "resourceType": "CodeSystem",
        "id": format!("fuzz-supp-{tag}"),
        "url": url,
        "version": "1.0.0",
        "status": "active",
        "content": "supplement",
        "supplements": base_cs_url,
        "concept": [
            {
                "code": "cat",
                "designation": [{ "language": lang, "value": cat_word }]
            },
            {
                "code": "dog",
                "designation": [{ "language": lang, "value": format!("Dog-{lang}") }]
            }
        ]
    });
    (url, supp)
}

/// Build an inline STU3 target CodeSystem for `$translate` tests.
fn synth_stu3_target_cs(tag: &str) -> (String, Value) {
    let url = format!("http://example.org/fhir/r3/CodeSystem/fuzz-target-{tag}");
    let cs = json!({
        "resourceType": "CodeSystem",
        "id": format!("fuzz-target-{tag}"),
        "url": url,
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [
            { "code": "canine", "display": "Canine" },
            { "code": "feline", "display": "Feline" },
            { "code": "avian", "display": "Avian" },
            { "code": "fallback-other", "display": "Fallback Other" }
        ]
    });
    (url, cs)
}

/// Build an inline STU3 ConceptMap using STU3-specific fields:
/// single `identifier`, `sourceReference`/`targetReference` or `sourceUri`/`targetUri`,
/// `dependsOn.code`, `product.code`, `equivalence`, and `unmapped.mode`.
fn synth_stu3_concept_map(
    rng: &mut Rng,
    tag: &str,
    src_cs: &str,
    dst_cs: &str,
    use_reference_scope: bool,
    unmapped_mode: Option<&str>,
) -> (String, Value) {
    let url = format!("http://example.org/fhir/r3/ConceptMap/fuzz-cm-{tag}");
    let eq_dog = *pick(rng, &["equivalent", "equal", "wider", "subsumes"]);
    let eq_cat = *pick(rng, &["equivalent", "narrower", "specializes", "inexact"]);
    let dep_code = *pick(rng, &["domestic", "clinical", "pet-ctx"]);
    let prod_code = *pick(rng, &["family-canidae", "order-carnivora", "tag-domestic"]);

    let mut cm = serde_json::Map::new();
    cm.insert("resourceType".into(), json!("ConceptMap"));
    cm.insert("id".into(), json!(format!("fuzz-cm-{tag}")));
    cm.insert("url".into(), json!(url));
    cm.insert("version".into(), json!("1.0.0"));
    cm.insert("status".into(), json!("active"));
    cm.insert(
        "identifier".into(),
        json!({ "system": "urn:ietf:rfc:3986", "value": format!("urn:stu3:cm:{tag}") }),
    );
    if use_reference_scope {
        cm.insert(
            "sourceReference".into(),
            json!({ "reference": format!("http://example.org/fhir/r3/ValueSet/src-{tag}") }),
        );
        cm.insert(
            "targetReference".into(),
            json!({ "reference": format!("http://example.org/fhir/r3/ValueSet/dst-{tag}") }),
        );
    } else {
        cm.insert(
            "sourceUri".into(),
            json!(format!("http://example.org/fhir/r3/ValueSet/src-{tag}")),
        );
        cm.insert(
            "targetUri".into(),
            json!(format!("http://example.org/fhir/r3/ValueSet/dst-{tag}")),
        );
    }

    let mut group = serde_json::Map::new();
    group.insert("source".into(), json!(src_cs));
    group.insert("target".into(), json!(dst_cs));
    group.insert(
        "element".into(),
        json!([
            {
                "code": "dog",
                "display": "Dog",
                "target": [{
                    "code": "canine",
                    "display": "Canine",
                    "equivalence": eq_dog,
                    "dependsOn": [{
                        "property": "http://example.org/r3/attr/context",
                        "system": "http://example.org/r3/cs/context",
                        "code": dep_code
                    }],
                    "product": [{
                        "property": "http://example.org/r3/attr/family",
                        "system": "http://example.org/r3/cs/family",
                        "code": prod_code
                    }]
                }]
            },
            {
                "code": "cat",
                "display": "Cat",
                "target": [{
                    "code": "feline",
                    "display": "Feline",
                    "equivalence": eq_cat
                }]
            },
            {
                "code": "animal",
                "display": "Animal",
                "target": [{
                    "equivalence": "unmatched",
                    "comment": "Abstract root has no direct target"
                }]
            }
        ]),
    );
    if let Some(mode) = unmapped_mode {
        let unmapped = match mode {
            "fixed" => {
                json!({ "mode": "fixed", "code": "fallback-other", "display": "Fallback Other" })
            }
            _ => json!({ "mode": "provided" }),
        };
        group.insert("unmapped".into(), unmapped);
    }
    cm.insert("group".into(), json!([Value::Object(group)]));
    (url, Value::Object(cm))
}

fn xml_case(
    case_id: String,
    subkind: &str,
    method: &str,
    path: String,
    raw_xml: Option<String>,
) -> FuzzCase {
    let mut c = match raw_xml {
        Some(body) => case_raw(case_id, FAM, subkind, R3, method, path, body)
            .with_header("Content-Type", "application/fhir+xml"),
        None => FuzzCase::get(case_id, FAM, subkind, R3, path),
    };
    c = c.with_header("Accept", "application/fhir+xml");
    c
}

/// Pick a sampled R3 package CodeSystem `(url, id, code, display)` or fallback to R3 core.
fn pick_r3_pkg_cs(corpus: &FuzzCorpus, rng: &mut Rng) -> (String, Option<String>, String, String) {
    if let Some(pkg) = corpus.packages.get(R3)
        && !pkg.code_systems.is_empty()
    {
        let cs = pick(rng, &pkg.code_systems);
        if let Some(url) = val_str(cs, "url") {
            let id = val_str(cs, "id").map(ToOwned::to_owned);
            let codes = pkg_cs_codes(cs);
            if let Some((c, d)) = rng.choose(&codes) {
                return (url.to_string(), id, c.clone(), d.clone());
            }
            return (
                url.to_string(),
                id,
                "active".to_string(),
                "Active".to_string(),
            );
        }
    }
    (
        ADMIN_GENDER.to_string(),
        None,
        (*pick(rng, &["male", "female", "other", "unknown"])).to_string(),
        "Male".to_string(),
    )
}

/// Pick a sampled R3 package ValueSet `(url, id, system, code, display)` or fallback to R3 core.
fn pick_r3_pkg_vs(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
) -> (String, Option<String>, String, String, String) {
    if let Some(pkg) = corpus.packages.get(R3)
        && !pkg.value_sets.is_empty()
    {
        let vs = pick(rng, &pkg.value_sets);
        if let Some(url) = val_str(vs, "url") {
            let id = val_str(vs, "id").map(ToOwned::to_owned);
            let members = pkg_vs_members(vs);
            if let Some((s, c, d)) = rng.choose(&members) {
                return (url.to_string(), id, s.clone(), c.clone(), d.clone());
            }
            return (
                url.to_string(),
                id,
                ADMIN_GENDER.to_string(),
                "male".to_string(),
                "Male".to_string(),
            );
        }
    }
    let code = *pick(rng, &["male", "female", "other", "unknown"]);
    let disp = match code {
        "male" => "Male",
        "female" => "Female",
        "other" => "Other",
        _ => "Unknown",
    };
    (
        ADMIN_GENDER_VS.to_string(),
        None,
        ADMIN_GENDER.to_string(),
        code.to_string(),
        disp.to_string(),
    )
}

/// Pick a native edition sample if loaded in `corpus`, rotating across SNOMED, LOINC, NDC, UNII, CPT.
fn pick_native_edition_code(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    round: usize,
) -> Option<(String, Option<String>, String, String)> {
    const NATIVE_SYSTEMS: &[&str] = &[SCT, LOINC, NDC, UNII, CPT];
    for offset in 0..NATIVE_SYSTEMS.len() {
        let sys = NATIVE_SYSTEMS[(round + offset) % NATIVE_SYSTEMS.len()];
        if let Some(ed) = pick_edition(corpus, rng, sys)
            && !ed.active_codes.is_empty()
        {
            let (code, disp) = pick_edition_code(ed, rng);
            return Some((ed.system.clone(), ed.version.clone(), code, disp));
        }
    }
    None
}

/// Generate seeded FHIR STU3 (`/r3`) differential fuzz cases (`~84 * scale` cases).
///
/// Only emits cases when `release == "r3"` (returns empty for `"r4"`/`"r5"` so multi-release
/// campaigns never duplicate `/r3` cases).
pub fn gen_stu3_r3_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    release: &str,
) -> Vec<FuzzCase> {
    if FhirVersion::from_release_str(release) != Some(FhirVersion::R3) {
        return Vec::new();
    }

    let eff_scale = scale.max(1);
    let mut cases = Vec::with_capacity(84 * eff_scale);
    let mut seq = 0usize;
    let mut next_id = |tag: &str| {
        seq += 1;
        format!("stu3-r3-{tag}-{seq:04}")
    };

    for round in 0..eff_scale {
        let tag = format!("r{round}-{}", rng.gen_range(10_000));
        let (cs_url, cs_res, cs_codes) = synth_stu3_cs(rng, &tag);
        let (supp_url, supp_res) = synth_stu3_supplement(rng, &tag, &cs_url);
        let (dst_cs_url, dst_cs_res) = synth_stu3_target_cs(&tag);

        // ===================================================================
        // 1. Metadata, Terminology Parameters, and $versions (5 * scale)
        // ===================================================================
        let meta_path = if round == 0 {
            "/metadata".to_string()
        } else {
            let mode = *pick(rng, &["full", "normative"]);
            let summary = *pick(rng, &["true", "false"]);
            if rng.gen_bool(50, 100) {
                qs("/metadata", [("mode", mode)])
            } else {
                qs("/metadata", [("_summary", summary)])
            }
        };
        cases.push(FuzzCase::get(
            next_id("metadata"),
            FAM,
            "stu3/metadata/capability-statement",
            R3,
            meta_path,
        ));
        cases.push(FuzzCase::get(
            next_id("metadata-terminology"),
            FAM,
            "stu3/metadata/terminology-parameters",
            R3,
            "/metadata?mode=terminology",
        ));
        cases.push(
            FuzzCase::get(
                next_id("versions-fhir-json"),
                FAM,
                "stu3/metadata/versions-fhir-json",
                R3,
                "/$versions",
            )
            .with_header("Accept", "application/fhir+json"),
        );
        cases.push(
            FuzzCase::get(
                next_id("versions-plain-json"),
                FAM,
                "stu3/metadata/versions-plain-json",
                R3,
                "/$versions",
            )
            .with_header("Accept", "application/json"),
        );
        cases.push(FuzzCase::get(
            next_id("root-info"),
            FAM,
            "stu3/metadata/root-endpoint",
            R3,
            "/",
        ));

        // ===================================================================
        // 2. REST read, search, and POST /_search (9 * scale)
        // ===================================================================
        let (pkg_cs_url, pkg_cs_id, pkg_cs_code, pkg_cs_disp) = pick_r3_pkg_cs(corpus, rng);
        let (pkg_vs_url, pkg_vs_id, pkg_vs_sys, pkg_vs_code, pkg_vs_disp) =
            pick_r3_pkg_vs(corpus, rng);
        let cm_search_url = if let Some(pkg) = corpus.packages.get(R3)
            && !pkg.concept_maps.is_empty()
            && let Some(u) = val_str(pick(rng, &pkg.concept_maps), "url")
        {
            u.to_string()
        } else {
            (*pick(rng, FALLBACK_R3_CM_URLS)).to_string()
        };

        let count_s = (2 + rng.gen_range(5)).to_string();
        let offset_s = rng.gen_range(3).to_string();
        cases.push(FuzzCase::get(
            next_id("cs-search-url"),
            FAM,
            "stu3/rest/codesystem-search-url",
            R3,
            qs("/CodeSystem", [("url", pkg_cs_url.as_str())]),
        ));
        cases.push(FuzzCase::get(
            next_id("cs-search-paged"),
            FAM,
            "stu3/rest/codesystem-search-paged",
            R3,
            qs(
                "/CodeSystem",
                [("_count", count_s.as_str()), ("_offset", offset_s.as_str())],
            ),
        ));
        cases.push(
            case_raw(
                next_id("cs-post-search"),
                FAM,
                "stu3/rest/codesystem-post-search",
                R3,
                "POST",
                "/CodeSystem/_search",
                form_encode([("url", pkg_cs_url.as_str()), ("_count", "3")]),
            )
            .with_header("Content-Type", "application/x-www-form-urlencoded"),
        );
        cases.push(FuzzCase::get(
            next_id("vs-search-url"),
            FAM,
            "stu3/rest/valueset-search-url",
            R3,
            qs("/ValueSet", [("url", pkg_vs_url.as_str())]),
        ));
        cases.push(
            case_raw(
                next_id("vs-post-search"),
                FAM,
                "stu3/rest/valueset-post-search",
                R3,
                "POST",
                "/ValueSet/_search",
                form_encode([("url", pkg_vs_url.as_str()), ("_count", "3")]),
            )
            .with_header("Content-Type", "application/x-www-form-urlencoded"),
        );
        cases.push(FuzzCase::get(
            next_id("cm-search-url"),
            FAM,
            "stu3/rest/conceptmap-search-url",
            R3,
            qs("/ConceptMap", [("url", cm_search_url.as_str())]),
        ));
        cases.push(
            case_raw(
                next_id("cm-post-search"),
                FAM,
                "stu3/rest/conceptmap-post-search",
                R3,
                "POST",
                "/ConceptMap/_search",
                form_encode([("url", cm_search_url.as_str()), ("_count", "3")]),
            )
            .with_header("Content-Type", "application/x-www-form-urlencoded"),
        );
        let cs_read_path = match pkg_cs_id {
            Some(ref id) => format!("/CodeSystem/{id}"),
            None => qs(
                "/CodeSystem",
                [("url", *pick(rng, FALLBACK_R3_CS_URLS)), ("_count", "1")],
            ),
        };
        cases.push(FuzzCase::get(
            next_id("cs-read"),
            FAM,
            "stu3/rest/codesystem-read",
            R3,
            cs_read_path,
        ));
        let vs_read_path = match pkg_vs_id {
            Some(ref id) => format!("/ValueSet/{id}"),
            None => qs(
                "/ValueSet",
                [("url", *pick(rng, FALLBACK_R3_VS_URLS)), ("_count", "1")],
            ),
        };
        cases.push(FuzzCase::get(
            next_id("vs-read"),
            FAM,
            "stu3/rest/valueset-read",
            R3,
            vs_read_path,
        ));

        // ===================================================================
        // 3. POST & GET /r3/ValueSet/$expand (18 * scale)
        // ===================================================================

        // 3a. Inline STU3 ValueSet with extensible=true + codesystem-subsumes hierarchy
        let vs_extensible = json!({
            "resourceType": "ValueSet",
            "id": format!("fuzz-vs-ext-{tag}"),
            "url": format!("http://example.org/fhir/r3/ValueSet/fuzz-ext-{tag}"),
            "version": "1.0.0",
            "status": "active",
            "extensible": true,
            "identifier": [{ "system": "urn:ietf:rfc:3986", "value": format!("urn:stu3:vs:{tag}") }],
            "compose": {
                "include": [{
                    "system": cs_url,
                    "filter": [{ "property": "concept", "op": "is-a", "value": "animal" }]
                }]
            }
        });
        cases.push(FuzzCase::post(
            next_id("expand-extensible-subsumes"),
            FAM,
            "stu3/expand/inline-extensible-subsumes",
            R3,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_extensible),
                p_res("tx-resource", cs_res.clone()),
                p_bool("includeDesignations", true),
            ]),
        ));

        // 3b. useSupplement via valueUri (STU3 has no valueCanonical!)
        let vs_with_supp_ext = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/r3/ValueSet/fuzz-supp-{tag}"),
            "version": "1.0.0",
            "status": "active",
            "extension": [{ "url": EXT_VS_SUPP, "valueUri": supp_url }],
            "compose": { "include": [{ "system": cs_url }] }
        });
        cases.push(FuzzCase::post(
            next_id("expand-usesupplement-uri"),
            FAM,
            "stu3/expand/use-supplement-value-uri",
            R3,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_with_supp_ext),
                p_uri("useSupplement", &supp_url),
                p_bool("includeDesignations", true),
                p_res("tx-resource", cs_res.clone()),
                p_res("tx-resource", supp_res.clone()),
            ]),
        ));

        // 3c. All 9 R3 filter ops (=, is-a, descendent-of, is-not-a, regex, in, not-in, generalizes, exists)
        for &op in R3_FILTER_OPS {
            let (prop, val) = match op {
                "=" => ("tag", "pet"),
                "is-a" => ("concept", "animal"),
                "descendent-of" => ("concept", "animal"),
                "is-not-a" => ("concept", "mammal"),
                "regex" => ("code", "^(dog|cat|bird)$"),
                "in" => ("code", "dog,cat"),
                "not-in" => ("code", "bird,retired-wolf"),
                "generalizes" => ("concept", "dog"),
                "exists" => ("tag", "true"),
                _ => ("code", "dog"),
            };
            let vs_f = json!({
                "resourceType": "ValueSet",
                "url": format!("http://example.org/fhir/r3/ValueSet/fuzz-flt-{op}-{tag}"),
                "version": "1.0.0",
                "status": "active",
                "extensible": rng.gen_bool(50, 100),
                "compose": {
                    "include": [{
                        "system": cs_url,
                        "filter": [{ "property": prop, "op": op, "value": val }]
                    }]
                }
            });
            cases.push(FuzzCase::post(
                next_id(&format!("expand-filter-{op}")),
                FAM,
                format!("stu3/expand/filter-op-{op}"),
                R3,
                "/ValueSet/$expand",
                params(vec![
                    p_res("valueSet", vs_f),
                    p_res("tx-resource", cs_res.clone()),
                ]),
            ));
        }

        // 3d. Flags & pagination: count, offset, filter, activeOnly, includeDesignations, excludeNested
        let expand_filter_word = *pick(rng, &["dog", "cat", "mam", "animal", "wolf"]);
        let expand_lang = pick_lang_for(corpus, rng, None);
        let vs_full = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/r3/ValueSet/fuzz-flags-{tag}"),
            "version": "1.0.0",
            "status": "active",
            "compose": { "include": [{ "system": cs_url }] }
        });
        cases.push(FuzzCase::post(
            next_id("expand-paging-flags"),
            FAM,
            "stu3/expand/flags-paging-activeonly",
            R3,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_full.clone()),
                p_res("tx-resource", cs_res.clone()),
                p_int("count", (1 + rng.gen_range(4)) as i64),
                p_int("offset", rng.gen_range(2) as i64),
                p_bool("activeOnly", rng.gen_bool(50, 100)),
                p_bool("includeDesignations", rng.gen_bool(60, 100)),
                p_bool("excludeNested", rng.gen_bool(50, 100)),
                p_code("displayLanguage", &expand_lang),
            ]),
        ));
        cases.push(FuzzCase::post(
            next_id("expand-text-filter"),
            FAM,
            "stu3/expand/text-filter",
            R3,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", vs_full),
                p_res("tx-resource", cs_res.clone()),
                p_str("filter", expand_filter_word),
                p_bool("activeOnly", true),
            ]),
        ));

        // 3e. GET /r3/ValueSet/$expand on core R3 ValueSet
        let get_vs_url = *pick(rng, FALLBACK_R3_VS_URLS);
        cases.push(FuzzCase::get(
            next_id("expand-get-core"),
            FAM,
            "stu3/expand/get-core-valueset",
            R3,
            qs(
                "/ValueSet/$expand",
                [
                    ("url", get_vs_url),
                    ("count", "10"),
                    ("offset", "0"),
                    ("includeDesignations", "true"),
                ],
            ),
        ));

        // 3f. Stored expansion on STU3 ValueSet
        let stored_vs = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/r3/ValueSet/fuzz-stored-{tag}"),
            "version": "1.0.0",
            "status": "active",
            "extensible": false,
            "expansion": {
                "identifier": "urn:uuid:11111111-2222-4333-8444-555555555555",
                "timestamp": "2026-06-01T00:00:00Z",
                "total": 2,
                "parameter": [{ "name": "displayLanguage", "valueCode": "en" }],
                "contains": [
                    { "system": cs_url, "code": "dog", "display": "Dog" },
                    { "system": cs_url, "code": "cat", "display": "Cat" }
                ]
            }
        });
        cases.push(FuzzCase::post(
            next_id("expand-stored"),
            FAM,
            "stu3/expand/stored-expansion",
            R3,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", stored_vs.clone()),
                p_int("count", 5),
            ]),
        ));

        // 3g. Native editions on /r3 (SNOMED / LOINC / UCUM / BCP-47 / BCP-13 / NDC / UNII / CPT)
        if let Some(sct_ed) = pick_edition(corpus, rng, SCT) {
            let parent = sct_ed
                .parent_child
                .first()
                .map(|(_, p)| p.as_str())
                .unwrap_or("73211009");
            let sct_vs = json!({
                "resourceType": "ValueSet",
                "url": format!("http://example.org/fhir/r3/ValueSet/fuzz-sct-{tag}"),
                "status": "active",
                "compose": {
                    "include": [{
                        "system": SCT,
                        "filter": [{ "property": "concept", "op": "is-a", "value": parent }]
                    }]
                }
            });
            cases.push(FuzzCase::post(
                next_id("expand-native-sct"),
                FAM,
                "stu3/expand/native-snomed",
                R3,
                "/ValueSet/$expand",
                params(vec![p_res("valueSet", sct_vs), p_int("count", 8)]),
            ));
        } else {
            cases.push(FuzzCase::post(
                next_id("expand-native-ucum"),
                FAM,
                "stu3/expand/native-ucum-common",
                R3,
                "/ValueSet/$expand",
                params(vec![
                    p_uri("url", "http://hl7.org/fhir/ValueSet/ucum-common"),
                    p_int("count", 10),
                ]),
            ));
        }

        if let Some((sys, ver, code, _)) = pick_native_edition_code(corpus, rng, round) {
            let mut inc = serde_json::Map::new();
            inc.insert("system".into(), json!(sys));
            if let Some(v) = ver {
                inc.insert("version".into(), json!(v));
            }
            inc.insert("concept".into(), json!([{ "code": code }]));
            let ed_vs = json!({
                "resourceType": "ValueSet",
                "url": format!("http://example.org/fhir/r3/ValueSet/fuzz-ed-{tag}"),
                "status": "active",
                "compose": { "include": [Value::Object(inc)] }
            });
            cases.push(FuzzCase::post(
                next_id("expand-native-edition"),
                FAM,
                "stu3/expand/native-edition-enum",
                R3,
                "/ValueSet/$expand",
                params(vec![p_res("valueSet", ed_vs), p_int("count", 5)]),
            ));
        } else {
            let bcp_vs = json!({
                "resourceType": "ValueSet",
                "url": format!("http://example.org/fhir/r3/ValueSet/fuzz-bcp47-{tag}"),
                "status": "active",
                "compose": {
                    "include": [{
                        "system": BCP47,
                        "concept": [{ "code": "en-US" }, { "code": "fr-CA" }]
                    }]
                }
            });
            cases.push(FuzzCase::post(
                next_id("expand-native-bcp47"),
                FAM,
                "stu3/expand/native-bcp47",
                R3,
                "/ValueSet/$expand",
                params(vec![p_res("valueSet", bcp_vs)]),
            ));
        }

        // 3h. Grammar/registry ValueSet expand (BCP-13 / ISO-3166 / UCUM)
        let (reg_sys, reg_code) = *pick(
            rng,
            &[
                (MIME, "application/fhir+xml"),
                (ISO3166, "US"),
                (UCUM, "mg/dL"),
                (BCP47, "en-GB"),
            ],
        );
        let reg_vs = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/r3/ValueSet/fuzz-reg-{tag}"),
            "status": "active",
            "compose": {
                "include": [{
                    "system": reg_sys,
                    "concept": [{ "code": reg_code }]
                }]
            }
        });
        cases.push(FuzzCase::post(
            next_id("expand-registry"),
            FAM,
            "stu3/expand/registry-code",
            R3,
            "/ValueSet/$expand",
            params(vec![p_res("valueSet", reg_vs)]),
        ));

        // ===================================================================
        // 4. /r3/ValueSet/$validate-code & /r3/CodeSystem/$validate-code (12 * scale)
        //    Strictly valueUri (ZERO valueCanonical!)
        // ===================================================================
        let inline_vs_url = format!("http://example.org/fhir/r3/ValueSet/fuzz-vc-{tag}");
        let inline_vs = json!({
            "resourceType": "ValueSet",
            "url": inline_vs_url,
            "version": "1.0.0",
            "status": "active",
            "compose": { "include": [{ "system": cs_url }] }
        });

        // 4a. VS $validate-code with valueCoding + correct display
        let (c_ok, d_ok) = *pick(rng, &[("dog", "Dog"), ("cat", "Cat"), ("mammal", "Mammal")]);
        cases.push(FuzzCase::post(
            next_id("vs-vc-coding-ok"),
            FAM,
            "stu3/validate/vs-coding-valid",
            R3,
            "/ValueSet/$validate-code",
            params(vec![
                p_uri("url", &inline_vs_url),
                p_coding(
                    "coding",
                    json!({ "system": cs_url, "code": c_ok, "display": d_ok }),
                ),
                p_res("tx-resource", cs_res.clone()),
                p_res("tx-resource", inline_vs.clone()),
            ]),
        ));

        // 4b. VS $validate-code with valueCoding + wrong display
        cases.push(FuzzCase::post(
            next_id("vs-vc-coding-bad-disp"),
            FAM,
            "stu3/validate/vs-coding-wrong-display",
            R3,
            "/ValueSet/$validate-code",
            params(vec![
                p_uri("url", &inline_vs_url),
                p_coding(
                    "coding",
                    json!({ "system": cs_url, "code": c_ok, "display": "Incorrect Display Label" }),
                ),
                p_res("tx-resource", cs_res.clone()),
                p_res("tx-resource", inline_vs.clone()),
            ]),
        ));

        // 4c. VS $validate-code with valueCodeableConcept (multi-coding)
        cases.push(FuzzCase::post(
            next_id("vs-vc-cc"),
            FAM,
            "stu3/validate/vs-codeable-concept",
            R3,
            "/ValueSet/$validate-code",
            params(vec![
                p_uri("url", &inline_vs_url),
                p_cc(
                    "codeableConcept",
                    json!({
                        "coding": [
                            { "system": "http://example.org/unknown-sys", "code": "zzz" },
                            { "system": cs_url, "code": "cat", "display": "Cat" }
                        ],
                        "text": "Domestic cat"
                    }),
                ),
                p_res("tx-resource", cs_res.clone()),
                p_res("tx-resource", inline_vs.clone()),
            ]),
        ));

        // 4d. VS $validate-code abstract (`notSelectable`) code
        cases.push(FuzzCase::post(
            next_id("vs-vc-abstract"),
            FAM,
            "stu3/validate/vs-abstract-code",
            R3,
            "/ValueSet/$validate-code",
            params(vec![
                p_uri("url", &inline_vs_url),
                p_uri("system", &cs_url),
                p_code("code", "animal"),
                p_bool("abstract", false),
                p_res("tx-resource", cs_res.clone()),
                p_res("tx-resource", inline_vs.clone()),
            ]),
        ));

        // 4e. VS $validate-code inactive code
        cases.push(FuzzCase::post(
            next_id("vs-vc-inactive"),
            FAM,
            "stu3/validate/vs-inactive-code",
            R3,
            "/ValueSet/$validate-code",
            params(vec![
                p_uri("url", &inline_vs_url),
                p_uri("system", &cs_url),
                p_code("code", "retired-wolf"),
                p_bool("activeOnly", true),
                p_res("tx-resource", cs_res.clone()),
                p_res("tx-resource", inline_vs.clone()),
            ]),
        ));

        // 4f. VS $validate-code unknown code
        cases.push(FuzzCase::post(
            next_id("vs-vc-unknown-code"),
            FAM,
            "stu3/validate/vs-unknown-code",
            R3,
            "/ValueSet/$validate-code",
            params(vec![
                p_uri("url", &inline_vs_url),
                p_uri("system", &cs_url),
                p_code("code", "does-not-exist-r3"),
                p_res("tx-resource", cs_res.clone()),
                p_res("tx-resource", inline_vs),
            ]),
        ));

        // 4g. VS $validate-code against stored expansion
        cases.push(FuzzCase::post(
            next_id("vs-vc-stored-exp"),
            FAM,
            "stu3/validate/vs-stored-expansion",
            R3,
            "/ValueSet/$validate-code",
            params(vec![
                p_res("valueSet", stored_vs),
                p_uri("system", &cs_url),
                p_code("code", "dog"),
                p_str("display", "Dog"),
            ]),
        ));

        // 4h. VS $validate-code GET on core R3 ValueSet
        cases.push(FuzzCase::get(
            next_id("vs-vc-get-core"),
            FAM,
            "stu3/validate/vs-get-core",
            R3,
            qs(
                "/ValueSet/$validate-code",
                [
                    ("url", pkg_vs_url.as_str()),
                    ("system", pkg_vs_sys.as_str()),
                    ("code", pkg_vs_code.as_str()),
                    ("display", pkg_vs_disp.as_str()),
                ],
            ),
        ));

        // 4i. CS $validate-code valid + display
        let (cs_c, cs_d) = *pick(rng, &cs_codes);
        cases.push(FuzzCase::post(
            next_id("cs-vc-valid"),
            FAM,
            "stu3/validate/cs-valid",
            R3,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", &cs_url),
                p_code("code", cs_c),
                p_str("display", cs_d),
                p_res("tx-resource", cs_res.clone()),
            ]),
        ));

        // 4j. CS $validate-code unknown system (checks STU3 valueUri in x-caused-by-unknown-system!)
        cases.push(FuzzCase::post(
            next_id("cs-vc-unknown-sys"),
            FAM,
            "stu3/validate/cs-unknown-system",
            R3,
            "/CodeSystem/$validate-code",
            params(vec![
                p_uri("url", format!("http://example.org/r3/unknown-cs/{tag}")),
                p_code("code", "mystery"),
            ]),
        ));

        // 4k. CS $validate-code native edition or UCUM/BCP-47/BCP-13
        if let Some((sys, ver, code, disp)) = pick_native_edition_code(corpus, rng, round + 1) {
            let mut ps = vec![p_uri("url", &sys), p_code("code", &code)];
            if let Some(v) = ver {
                ps.push(p_str("version", v));
            }
            if !disp.is_empty() && rng.gen_bool(50, 100) {
                ps.push(p_str("display", disp));
            }
            cases.push(FuzzCase::post(
                next_id("cs-vc-native"),
                FAM,
                "stu3/validate/cs-native-edition",
                R3,
                "/CodeSystem/$validate-code",
                params(ps),
            ));
        } else {
            let (sys, code) = *pick(
                rng,
                &[
                    (UCUM, "mm[Hg]"),
                    (BCP47, "en-US"),
                    (MIME, "application/fhir+json"),
                    (ISO3166, "GB"),
                ],
            );
            cases.push(FuzzCase::post(
                next_id("cs-vc-registry"),
                FAM,
                "stu3/validate/cs-registry",
                R3,
                "/CodeSystem/$validate-code",
                params(vec![p_uri("url", sys), p_code("code", code)]),
            ));
        }

        // 4l. CS $validate-code GET on core R3 CodeSystem
        cases.push(FuzzCase::get(
            next_id("cs-vc-get-core"),
            FAM,
            "stu3/validate/cs-get-core",
            R3,
            qs(
                "/CodeSystem/$validate-code",
                [
                    ("url", pkg_cs_url.as_str()),
                    ("code", pkg_cs_code.as_str()),
                    ("display", pkg_cs_disp.as_str()),
                ],
            ),
        ));

        // ===================================================================
        // 5. /r3/CodeSystem/$lookup (8 * scale)
        // ===================================================================
        // 5a. Inline CS lookup with properties, designations, hierarchy (parent/child)
        cases.push(FuzzCase::post(
            next_id("lookup-inline-dog"),
            FAM,
            "stu3/lookup/inline-props-designations",
            R3,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", &cs_url),
                p_code("code", "dog"),
                p_code("property", "tag"),
                p_code("property", "rank"),
                p_code("property", "parent"),
                p_code("property", "designation"),
                p_res("tx-resource", cs_res.clone()),
            ]),
        ));

        // 5b. Inline CS lookup on subsuming parent (`animal` -> `mammal` via codesystem-subsumes)
        cases.push(FuzzCase::post(
            next_id("lookup-inline-subsumes-hier"),
            FAM,
            "stu3/lookup/inline-hierarchy-subsumes",
            R3,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", &cs_url),
                p_code("code", "mammal"),
                p_code("property", "parent"),
                p_code("property", "child"),
                p_res("tx-resource", cs_res.clone()),
            ]),
        ));

        // 5c. Lookup with displayLanguage + Accept-Language + supplement
        let lk_lang = *pick(rng, &["fr", "de", "es", "en-US"]);
        cases.push(
            FuzzCase::post(
                next_id("lookup-display-lang"),
                FAM,
                "stu3/lookup/display-language-header",
                R3,
                "/CodeSystem/$lookup",
                params(vec![
                    p_uri("system", &cs_url),
                    p_code("code", "cat"),
                    p_code("displayLanguage", lk_lang),
                    p_uri("useSupplement", &supp_url),
                    p_res("tx-resource", cs_res.clone()),
                    p_res("tx-resource", supp_res),
                ]),
            )
            .with_header("Accept-Language", format!("{lk_lang}, en;q=0.5")),
        );

        // 5d. Lookup with valueCoding
        cases.push(FuzzCase::post(
            next_id("lookup-coding"),
            FAM,
            "stu3/lookup/value-coding",
            R3,
            "/CodeSystem/$lookup",
            params(vec![
                p_coding(
                    "coding",
                    json!({ "system": cs_url, "code": "retired-wolf" }),
                ),
                p_res("tx-resource", cs_res.clone()),
            ]),
        ));

        // 5e. GET /r3/CodeSystem/$lookup on core R3 CodeSystem
        cases.push(FuzzCase::get(
            next_id("lookup-get-core"),
            FAM,
            "stu3/lookup/get-core",
            R3,
            qs(
                "/CodeSystem/$lookup",
                [
                    ("system", pkg_cs_url.as_str()),
                    ("code", pkg_cs_code.as_str()),
                ],
            ),
        ));

        // 5f. Native edition lookup #1 (SNOMED / LOINC / NDC / UNII / CPT)
        if let Some((sys, ver, code, _)) = pick_native_edition_code(corpus, rng, round + 2) {
            let mut ps = vec![p_uri("system", &sys), p_code("code", &code)];
            if let Some(v) = ver {
                ps.push(p_str("version", v));
            }
            if rng.gen_bool(50, 100) {
                ps.push(p_code("property", "*"));
            }
            cases.push(FuzzCase::post(
                next_id("lookup-native-1"),
                FAM,
                "stu3/lookup/native-edition",
                R3,
                "/CodeSystem/$lookup",
                params(ps),
            ));
        } else {
            cases.push(FuzzCase::post(
                next_id("lookup-ucum"),
                FAM,
                "stu3/lookup/ucum",
                R3,
                "/CodeSystem/$lookup",
                params(vec![p_uri("system", UCUM), p_code("code", "kg/m2")]),
            ));
        }

        // 5g. Native edition lookup #2 (second system / registry)
        let (reg_lk_sys, reg_lk_code) = *pick(
            rng,
            &[
                (BCP47, "en-AU"),
                (MIME, "text/plain"),
                (UCUM, "mL/min"),
                (ISO3166, "DE"),
            ],
        );
        cases.push(FuzzCase::post(
            next_id("lookup-registry"),
            FAM,
            "stu3/lookup/registry",
            R3,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", reg_lk_sys),
                p_code("code", reg_lk_code),
            ]),
        ));

        // 5h. Lookup unknown code in valid system
        cases.push(FuzzCase::post(
            next_id("lookup-unknown-code"),
            FAM,
            "stu3/lookup/unknown-code",
            R3,
            "/CodeSystem/$lookup",
            params(vec![
                p_uri("system", &cs_url),
                p_code("code", "nonexistent-stu3"),
                p_res("tx-resource", cs_res.clone()),
            ]),
        ));

        // ===================================================================
        // 6. /r3/ConceptMap/$translate (10 * scale)
        // ===================================================================
        let (cm_ref_url, cm_ref_res) =
            synth_stu3_concept_map(rng, &format!("{tag}-ref"), &cs_url, &dst_cs_url, true, None);
        let (cm_uri_url, cm_uri_res) = synth_stu3_concept_map(
            rng,
            &format!("{tag}-uri"),
            &cs_url,
            &dst_cs_url,
            false,
            Some("provided"),
        );
        let (cm_fix_url, cm_fix_res) = synth_stu3_concept_map(
            rng,
            &format!("{tag}-fix"),
            &cs_url,
            &dst_cs_url,
            false,
            Some("fixed"),
        );

        // 6a. Forward translate with sourceReference/targetReference + product.code + dependsOn.code
        cases.push(FuzzCase::post(
            next_id("translate-ref-fwd"),
            FAM,
            "stu3/translate/source-target-reference",
            R3,
            "/ConceptMap/$translate",
            params(vec![
                p_uri("url", &cm_ref_url),
                p_uri("system", &cs_url),
                p_code("code", "dog"),
                p_res("tx-resource", cm_ref_res.clone()),
                p_res("tx-resource", cs_res.clone()),
                p_res("tx-resource", dst_cs_res.clone()),
            ]),
        ));

        // 6b. Forward translate with sourceUri/targetUri
        cases.push(FuzzCase::post(
            next_id("translate-uri-fwd"),
            FAM,
            "stu3/translate/source-target-uri",
            R3,
            "/ConceptMap/$translate",
            params(vec![
                p_uri("url", &cm_uri_url),
                p_uri("system", &cs_url),
                p_code("code", "cat"),
                p_res("tx-resource", cm_uri_res.clone()),
                p_res("tx-resource", cs_res.clone()),
                p_res("tx-resource", dst_cs_res.clone()),
            ]),
        ));

        // 6c. Reverse translate (`reverse=true`)
        cases.push(FuzzCase::post(
            next_id("translate-reverse"),
            FAM,
            "stu3/translate/reverse-true",
            R3,
            "/ConceptMap/$translate",
            params(vec![
                p_uri("url", &cm_ref_url),
                p_uri("system", &dst_cs_url),
                p_code("code", "canine"),
                p_bool("reverse", true),
                p_res("tx-resource", cm_ref_res.clone()),
                p_res("tx-resource", cs_res.clone()),
                p_res("tx-resource", dst_cs_res.clone()),
            ]),
        ));

        // 6d. Unmapped mode = "provided"
        cases.push(FuzzCase::post(
            next_id("translate-unmapped-provided"),
            FAM,
            "stu3/translate/unmapped-provided",
            R3,
            "/ConceptMap/$translate",
            params(vec![
                p_uri("url", &cm_uri_url),
                p_uri("system", &cs_url),
                p_code("code", "bird"),
                p_res("tx-resource", cm_uri_res.clone()),
                p_res("tx-resource", cs_res.clone()),
                p_res("tx-resource", dst_cs_res.clone()),
            ]),
        ));

        // 6e. Unmapped mode = "fixed"
        cases.push(FuzzCase::post(
            next_id("translate-unmapped-fixed"),
            FAM,
            "stu3/translate/unmapped-fixed",
            R3,
            "/ConceptMap/$translate",
            params(vec![
                p_uri("url", &cm_fix_url),
                p_uri("system", &cs_url),
                p_code("code", "bird"),
                p_res("tx-resource", cm_fix_res),
                p_res("tx-resource", cs_res.clone()),
                p_res("tx-resource", dst_cs_res.clone()),
            ]),
        ));

        // 6f. Unmatched element (`equivalence: "unmatched"`)
        cases.push(FuzzCase::post(
            next_id("translate-unmatched"),
            FAM,
            "stu3/translate/unmatched-equivalence",
            R3,
            "/ConceptMap/$translate",
            params(vec![
                p_uri("url", &cm_ref_url),
                p_uri("system", &cs_url),
                p_code("code", "animal"),
                p_res("tx-resource", cm_ref_res.clone()),
            ]),
        ));

        // 6g. Translate with valueCoding input
        cases.push(FuzzCase::post(
            next_id("translate-coding"),
            FAM,
            "stu3/translate/value-coding",
            R3,
            "/ConceptMap/$translate",
            params(vec![
                p_uri("url", &cm_ref_url),
                p_coding(
                    "coding",
                    json!({ "system": cs_url, "code": "cat", "display": "Cat" }),
                ),
                p_res("tx-resource", cm_ref_res.clone()),
            ]),
        ));

        // 6h. Translate with valueCodeableConcept input
        cases.push(FuzzCase::post(
            next_id("translate-cc"),
            FAM,
            "stu3/translate/value-codeable-concept",
            R3,
            "/ConceptMap/$translate",
            params(vec![
                p_uri("url", &cm_ref_url),
                p_cc(
                    "codeableConcept",
                    json!({ "coding": [{ "system": cs_url, "code": "dog" }], "text": "Dog" }),
                ),
                p_res("tx-resource", cm_ref_res),
            ]),
        ));

        // 6i. Translate with dependsOn parameter matching STU3 `dependsOn.code`
        let eq_extra = *pick(rng, R3_EQUIVALENCES);
        let cm_dep_url = format!("http://example.org/fhir/r3/ConceptMap/fuzz-dep-{tag}");
        let cm_dep = json!({
            "resourceType": "ConceptMap",
            "url": cm_dep_url,
            "version": "1.0.0",
            "status": "active",
            "sourceUri": format!("http://example.org/fhir/r3/ValueSet/src-dep-{tag}"),
            "targetUri": format!("http://example.org/fhir/r3/ValueSet/dst-dep-{tag}"),
            "group": [{
                "source": cs_url,
                "target": dst_cs_url,
                "element": [{
                    "code": "dog",
                    "target": [{
                        "code": "canine",
                        "equivalence": eq_extra,
                        "dependsOn": [{
                            "property": "http://example.org/r3/attr/species",
                            "system": "http://example.org/r3/cs/species",
                            "code": "canis-lupus"
                        }]
                    }]
                }]
            }]
        });
        cases.push(FuzzCase::post(
            next_id("translate-dependson"),
            FAM,
            "stu3/translate/depends-on-code",
            R3,
            "/ConceptMap/$translate",
            params(vec![
                p_uri("url", &cm_dep_url),
                p_uri("system", &cs_url),
                p_code("code", "dog"),
                json!({
                    "name": "dependency",
                    "part": [
                        p_uri("element", "http://example.org/r3/attr/species"),
                        p_cc("concept", json!({ "coding": [{ "system": "http://example.org/r3/cs/species", "code": "canis-lupus" }] }))
                    ]
                }),
                p_res("tx-resource", cm_dep),
            ]),
        ));

        // 6j. GET /r3/ConceptMap/$translate on core R3 ConceptMap
        cases.push(FuzzCase::get(
            next_id("translate-get-core"),
            FAM,
            "stu3/translate/get-core-cm",
            R3,
            qs(
                "/ConceptMap/$translate",
                [
                    (
                        "url",
                        "http://hl7.org/fhir/ConceptMap/cm-administrative-gender-v2",
                    ),
                    ("system", ADMIN_GENDER),
                    ("code", *pick(rng, &["male", "female", "other", "unknown"])),
                ],
            ),
        ));

        // ===================================================================
        // 7. $subsumes, $closure, $batch-validate-code, $compare (7 * scale)
        // ===================================================================
        // 7a. $subsumes across codesystem-subsumes link (animal -> dog)
        let (code_a, code_b) = *pick(
            rng,
            &[
                ("animal", "dog"),
                ("dog", "animal"),
                ("mammal", "cat"),
                ("dog", "dog"),
                ("dog", "bird"),
            ],
        );
        cases.push(FuzzCase::post(
            next_id("subsumes-inline"),
            FAM,
            "stu3/ops/subsumes-inline-cs",
            R3,
            "/CodeSystem/$subsumes",
            params(vec![
                p_uri("system", &cs_url),
                p_code("codeA", code_a),
                p_code("codeB", code_b),
                p_res("tx-resource", cs_res.clone()),
            ]),
        ));

        // 7b. $subsumes with CodingA / CodingB (or SNOMED when in corpus)
        if let Some(sct_ed) = pick_edition(corpus, rng, SCT)
            && let Some((child, parent)) = rng.choose(&sct_ed.parent_child)
        {
            cases.push(FuzzCase::post(
                next_id("subsumes-sct"),
                FAM,
                "stu3/ops/subsumes-snomed",
                R3,
                "/CodeSystem/$subsumes",
                params(vec![
                    p_coding("codingA", json!({ "system": SCT, "code": parent })),
                    p_coding("codingB", json!({ "system": SCT, "code": child })),
                ]),
            ));
        } else {
            cases.push(FuzzCase::get(
                next_id("subsumes-get-core"),
                FAM,
                "stu3/ops/subsumes-get-core",
                R3,
                qs(
                    "/CodeSystem/$subsumes",
                    [
                        ("system", ADMIN_GENDER),
                        ("codeA", "male"),
                        ("codeB", "male"),
                    ],
                ),
            ));
        }

        // 7c. Standalone /r3/$closure init (returns STU3 ConceptMap, single identifier, no valueCanonical)
        let cl_table = format!("stu3-fuzz-cl-{tag}");
        cases.push(FuzzCase::post(
            next_id("closure-init"),
            FAM,
            "stu3/ops/closure-init",
            R3,
            "/$closure",
            params(vec![p_str("name", &cl_table)]),
        ));

        // 7d. Standalone /r3/$closure unknown table concept add (verifies STU3 OperationOutcome error parity)
        cases.push(FuzzCase::post(
            next_id("closure-uninit-concept"),
            FAM,
            "stu3/ops/closure-uninit-error",
            R3,
            "/$closure",
            params(vec![
                p_str("name", format!("stu3-uninit-{tag}")),
                p_coding("concept", json!({ "system": ADMIN_GENDER, "code": "male" })),
                p_coding(
                    "concept",
                    json!({ "system": ADMIN_GENDER, "code": "female" }),
                ),
            ]),
        ));

        // 7e. /r3/ValueSet/$batch-validate-code (nested Parameters, strictly valueUri!)
        let batch_vs_url = format!("http://example.org/fhir/r3/ValueSet/fuzz-batch-{tag}");
        let batch_vs = json!({
            "resourceType": "ValueSet",
            "url": batch_vs_url,
            "version": "1.0.0",
            "status": "active",
            "compose": { "include": [{ "system": cs_url }] }
        });
        cases.push(FuzzCase::post(
            next_id("batch-validate-vs"),
            FAM,
            "stu3/ops/batch-validate-code-vs",
            R3,
            "/ValueSet/$batch-validate-code",
            params(vec![
                p_uri("url", &batch_vs_url),
                p_res("tx-resource", cs_res.clone()),
                p_res("tx-resource", batch_vs),
                p_res(
                    "validation",
                    params(vec![p_coding(
                        "coding",
                        json!({ "system": cs_url, "code": "dog", "display": "Dog" }),
                    )]),
                ),
                p_res(
                    "validation",
                    params(vec![p_coding(
                        "coding",
                        json!({ "system": "http://example.org/r3/unknown-batch", "code": "z" }),
                    )]),
                ),
            ]),
        ));

        // 7f. /r3/CodeSystem/$batch-validate-code
        cases.push(FuzzCase::post(
            next_id("batch-validate-cs"),
            FAM,
            "stu3/ops/batch-validate-code-cs",
            R3,
            "/CodeSystem/$batch-validate-code",
            params(vec![
                p_res("tx-resource", cs_res.clone()),
                p_res(
                    "validation",
                    params(vec![p_uri("url", &cs_url), p_code("code", "cat")]),
                ),
                p_res(
                    "validation",
                    params(vec![
                        p_uri("url", "http://example.org/r3/unknown-cs-batch"),
                        p_code("code", "missing"),
                    ]),
                ),
            ]),
        ));

        // 7g. /r3/ValueSet/$compare (two inline STU3 ValueSets via valueUri)
        let left_vs_url = format!("http://example.org/fhir/r3/ValueSet/fuzz-cmp-left-{tag}");
        let right_vs_url = format!("http://example.org/fhir/r3/ValueSet/fuzz-cmp-right-{tag}");
        let left_vs = json!({
            "resourceType": "ValueSet",
            "url": left_vs_url,
            "version": "1.0.0",
            "status": "active",
            "compose": {
                "include": [{
                    "system": cs_url,
                    "concept": [{ "code": "dog" }, { "code": "cat" }]
                }]
            }
        });
        let right_vs = json!({
            "resourceType": "ValueSet",
            "url": right_vs_url,
            "version": "1.0.0",
            "status": "active",
            "compose": {
                "include": [{
                    "system": cs_url,
                    "concept": [{ "code": "dog" }, { "code": "bird" }]
                }]
            }
        });
        cases.push(FuzzCase::post(
            next_id("compare-vs"),
            FAM,
            "stu3/ops/compare-valuesets",
            R3,
            "/ValueSet/$compare",
            params(vec![
                p_uri("left", &left_vs_url),
                p_uri("right", &right_vs_url),
                p_res("tx-resource", cs_res.clone()),
                p_res("tx-resource", left_vs),
                p_res("tx-resource", right_vs),
            ]),
        ));

        // ===================================================================
        // 8. STU3 + XML Combined Cases (8 * scale)
        // ===================================================================
        // 8a. GET /r3/metadata?_format=application/fhir%2Bxml
        cases.push(
            FuzzCase::get(
                next_id("xml-metadata-format"),
                FAM,
                "stu3/xml/metadata-format-fhir-xml",
                R3,
                "/metadata?_format=application/fhir%2Bxml",
            )
            .with_header("Accept", "*/*"),
        );

        // 8b. GET /r3/metadata?mode=terminology&_format=xml
        cases.push(
            FuzzCase::get(
                next_id("xml-metadata-term-format"),
                FAM,
                "stu3/xml/metadata-terminology-format-xml",
                R3,
                "/metadata?mode=terminology&_format=xml",
            )
            .with_header("Accept", "*/*"),
        );

        // 8c. GET /r3/$versions XML
        cases.push(xml_case(
            next_id("xml-versions"),
            "stu3/xml/versions-get",
            "GET",
            "/$versions".to_string(),
            None,
        ));

        // 8d. GET /r3/CodeSystem?url=... XML
        cases.push(xml_case(
            next_id("xml-cs-search"),
            "stu3/xml/codesystem-search",
            "GET",
            qs("/CodeSystem", [("url", ADMIN_GENDER)]),
            None,
        ));

        // 8e. POST /r3/ValueSet/$expand XML with inline STU3 ValueSet (`extensible="true"`)
        let xml_expand_body = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<Parameters xmlns="http://hl7.org/fhir">
  <parameter>
    <name value="valueSet"/>
    <resource>
      <ValueSet xmlns="http://hl7.org/fhir">
        <url value="http://example.org/fhir/r3/ValueSet/xml-expand-{tag}"/>
        <version value="1.0.0"/>
        <status value="active"/>
        <extensible value="true"/>
        <compose>
          <include>
            <system value="{ADMIN_GENDER}"/>
            <concept><code value="male"/></concept>
            <concept><code value="female"/></concept>
          </include>
        </compose>
      </ValueSet>
    </resource>
  </parameter>
  <parameter>
    <name value="includeDesignations"/>
    <valueBoolean value="true"/>
  </parameter>
</Parameters>"#
        );
        cases.push(xml_case(
            next_id("xml-expand-post"),
            "stu3/xml/expand-post-inline",
            "POST",
            "/ValueSet/$expand".to_string(),
            Some(xml_expand_body),
        ));

        // 8f. POST /r3/CodeSystem/$lookup XML
        let xml_lookup_code = *pick(rng, &["male", "female", "other", "unknown"]);
        let xml_lookup_body = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<Parameters xmlns="http://hl7.org/fhir">
  <parameter>
    <name value="system"/>
    <valueUri value="{ADMIN_GENDER}"/>
  </parameter>
  <parameter>
    <name value="code"/>
    <valueCode value="{xml_lookup_code}"/>
  </parameter>
</Parameters>"#
        );
        cases.push(xml_case(
            next_id("xml-lookup-post"),
            "stu3/xml/lookup-post",
            "POST",
            "/CodeSystem/$lookup".to_string(),
            Some(xml_lookup_body),
        ));

        // 8g. POST /r3/ConceptMap/$translate XML with inline STU3 ConceptMap
        let xml_translate_body = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<Parameters xmlns="http://hl7.org/fhir">
  <parameter>
    <name value="url"/>
    <valueUri value="http://example.org/fhir/r3/ConceptMap/xml-cm-{tag}"/>
  </parameter>
  <parameter>
    <name value="system"/>
    <valueUri value="{ADMIN_GENDER}"/>
  </parameter>
  <parameter>
    <name value="code"/>
    <valueCode value="male"/>
  </parameter>
  <parameter>
    <name value="tx-resource"/>
    <resource>
      <ConceptMap xmlns="http://hl7.org/fhir">
        <url value="http://example.org/fhir/r3/ConceptMap/xml-cm-{tag}"/>
        <version value="1.0.0"/>
        <status value="active"/>
        <sourceUri value="{ADMIN_GENDER_VS}"/>
        <targetUri value="http://example.org/fhir/r3/ValueSet/xml-dst-{tag}"/>
        <group>
          <source value="{ADMIN_GENDER}"/>
          <target value="http://example.org/fhir/r3/CodeSystem/xml-dst-{tag}"/>
          <element>
            <code value="male"/>
            <target>
              <code value="M"/>
              <equivalence value="equivalent"/>
            </target>
          </element>
        </group>
      </ConceptMap>
    </resource>
  </parameter>
</Parameters>"#
        );
        cases.push(xml_case(
            next_id("xml-translate-post"),
            "stu3/xml/translate-post",
            "POST",
            "/ConceptMap/$translate".to_string(),
            Some(xml_translate_body),
        ));

        // 8h. POST /r3/ValueSet/$validate-code XML
        let xml_vc_body = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<Parameters xmlns="http://hl7.org/fhir">
  <parameter>
    <name value="url"/>
    <valueUri value="{ADMIN_GENDER_VS}"/>
  </parameter>
  <parameter>
    <name value="coding"/>
    <valueCoding>
      <system value="{ADMIN_GENDER}"/>
      <code value="{xml_lookup_code}"/>
    </valueCoding>
  </parameter>
</Parameters>"#
        );
        cases.push(xml_case(
            next_id("xml-validate-post"),
            "stu3/xml/validate-code-post",
            "POST",
            "/ValueSet/$validate-code".to_string(),
            Some(xml_vc_body),
        ));

        // ===================================================================
        // 9. Error / Adversarial /r3 Cases (7 * scale)
        // ===================================================================
        // 9a. Unknown ValueSet URL on $expand
        cases.push(FuzzCase::post(
            next_id("adv-unknown-vs"),
            FAM,
            "stu3/adversarial/unknown-valueset-expand",
            R3,
            "/ValueSet/$expand",
            params(vec![p_uri(
                "url",
                format!("http://example.org/r3/ValueSet/missing-{tag}"),
            )]),
        ));

        // 9b. Unknown CodeSystem read (404)
        cases.push(FuzzCase::get(
            next_id("adv-unknown-cs-read"),
            FAM,
            "stu3/adversarial/unknown-codesystem-read",
            R3,
            format!("/CodeSystem/nonexistent-r3-id-{tag}"),
        ));

        // 9c. Missing required parameters on $lookup (no code/coding)
        cases.push(FuzzCase::post(
            next_id("adv-lookup-missing-code"),
            FAM,
            "stu3/adversarial/lookup-missing-code",
            R3,
            "/CodeSystem/$lookup",
            params(vec![p_uri("system", ADMIN_GENDER)]),
        ));

        // 9d. Invalid parameter type on $expand (`count` as string, unknown param)
        cases.push(FuzzCase::post(
            next_id("adv-invalid-param-type"),
            FAM,
            "stu3/adversarial/invalid-param-type",
            R3,
            "/ValueSet/$expand",
            params(vec![
                p_uri("url", ADMIN_GENDER_VS),
                p_str("count", "not-an-integer"),
                p_str("bogusStu3Param", "surprise"),
            ]),
        ));

        // 9e. Malformed JSON on /r3/ValueSet/$expand
        let bad_json = *pick(
            rng,
            &[
                r#"{"resourceType":"Parameters","parameter":[{"name":"url""#,
                r#"{"resourceType": 12345, "parameter": "not-an-array"}"#,
                r#"not valid json at all"#,
            ],
        );
        cases.push(
            case_raw(
                next_id("adv-malformed-json"),
                FAM,
                "stu3/adversarial/malformed-json",
                R3,
                "POST",
                "/ValueSet/$expand",
                bad_json,
            )
            .with_header("Content-Type", "application/fhir+json"),
        );

        // 9f. Malformed XML on /r3/CodeSystem/$lookup
        let bad_xml = *pick(
            rng,
            &[
                r#"<Parameters xmlns="http://hl7.org/fhir"><parameter><name value="code"/>"#,
                r#"<NotAParameters xmlns="http://hl7.org/fhir"/>"#,
                r#"<<<not-xml>>>"#,
            ],
        );
        cases.push(xml_case(
            next_id("adv-malformed-xml"),
            "stu3/adversarial/malformed-xml",
            "POST",
            "/CodeSystem/$lookup".to_string(),
            Some(bad_xml.to_string()),
        ));

        // 9g. Invalid regex filter on STU3 inline ValueSet
        let bad_regex_vs = json!({
            "resourceType": "ValueSet",
            "url": format!("http://example.org/fhir/r3/ValueSet/fuzz-bad-regex-{tag}"),
            "status": "active",
            "compose": {
                "include": [{
                    "system": cs_url,
                    "filter": [{ "property": "code", "op": "regex", "value": "[unclosed(group" }]
                }]
            }
        });
        cases.push(FuzzCase::post(
            next_id("adv-invalid-regex"),
            FAM,
            "stu3/adversarial/invalid-regex-filter",
            R3,
            "/ValueSet/$expand",
            params(vec![
                p_res("valueSet", bad_regex_vs),
                p_res("tx-resource", cs_res),
            ]),
        ));
    }

    cases
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generators::{generate_all, resolve_family_alias};
    use crate::types::EditionSample;

    fn sample_test_corpus() -> FuzzCorpus {
        let mut corpus = FuzzCorpus::default();
        corpus.by_system.insert(
            SCT.to_string(),
            vec![EditionSample {
                name: "sct-intl-test".to_string(),
                system: SCT.to_string(),
                version: Some(
                    "http://snomed.info/sct/900000000000207008/version/20260701".to_string(),
                ),
                active_codes: vec![
                    ("73211009".to_string(), "Diabetes mellitus".to_string()),
                    (
                        "44054006".to_string(),
                        "Diabetes mellitus type 2".to_string(),
                    ),
                ],
                parent_child: vec![("44054006".to_string(), "73211009".to_string())],
                ..Default::default()
            }],
        );
        corpus
    }

    #[test]
    fn test_stu3_determinism_seed_sensitivity_and_scale_monotonicity() {
        let corpus = sample_test_corpus();

        let mut rng1 = Rng::seed(20261206);
        let c1 = gen_stu3_r3_deep(&corpus, &mut rng1, 1, "r3");

        let mut rng2 = Rng::seed(20261206);
        let c2 = gen_stu3_r3_deep(&corpus, &mut rng2, 1, "r3");

        let mut rng_diff = Rng::seed(987654321);
        let c_diff = gen_stu3_r3_deep(&corpus, &mut rng_diff, 1, "r3");

        // 100% deterministic for same seed
        assert_eq!(
            serde_json::to_string(&c1).unwrap(),
            serde_json::to_string(&c2).unwrap()
        );
        // Seed-sensitive for different seeds
        assert_ne!(
            serde_json::to_string(&c1).unwrap(),
            serde_json::to_string(&c_diff).unwrap()
        );

        // ~80 * scale cases and strictly monotonic with scale
        let mut rng_s2 = Rng::seed(20261206);
        let c_s2 = gen_stu3_r3_deep(&corpus, &mut rng_s2, 2, "r3");
        let mut rng_s3 = Rng::seed(20261206);
        let c_s3 = gen_stu3_r3_deep(&corpus, &mut rng_s3, 3, "r3");
        assert!(c1.len() >= 75 && c1.len() <= 95, "scale=1 got {}", c1.len());
        assert!(c_s2.len() > c1.len());
        assert!(c_s3.len() > c_s2.len());
        assert_eq!(c_s2.len(), c1.len() * 2);
        assert_eq!(c_s3.len(), c1.len() * 3);

        // Non-r3 releases emit 0 cases
        let mut rng_r4 = Rng::seed(1);
        assert!(gen_stu3_r3_deep(&corpus, &mut rng_r4, 2, "r4").is_empty());
        assert!(gen_stu3_r3_deep(&corpus, &mut rng_r4, 2, "r5").is_empty());
    }

    #[test]
    fn test_stu3_no_value_canonical_and_full_surface_coverage() {
        let corpus = sample_test_corpus();
        let mut rng = Rng::seed(42);
        let cases = gen_stu3_r3_deep(&corpus, &mut rng, 2, "r3");

        for c in &cases {
            assert_eq!(c.release, "r3");
            assert_eq!(c.family, "stu3_r3_deep");
            if let Some(ref body) = c.body {
                let s = body.to_string();
                assert!(
                    !s.contains("valueCanonical"),
                    "STU3 case '{}' must not contain valueCanonical: {s}",
                    c.case_id
                );
            }
            if let Some(ref raw) = c.raw_body {
                assert!(
                    !raw.contains("valueCanonical"),
                    "STU3 raw case '{}' must not contain valueCanonical: {raw}",
                    c.case_id
                );
            }
        }

        let subkinds: Vec<&str> = cases.iter().map(|c| c.subkind.as_str()).collect();
        for required in [
            "stu3/metadata/capability-statement",
            "stu3/metadata/terminology-parameters",
            "stu3/metadata/versions-fhir-json",
            "stu3/metadata/versions-plain-json",
            "stu3/rest/codesystem-post-search",
            "stu3/rest/valueset-post-search",
            "stu3/rest/conceptmap-post-search",
            "stu3/expand/inline-extensible-subsumes",
            "stu3/expand/use-supplement-value-uri",
            "stu3/expand/filter-op-=",
            "stu3/expand/filter-op-is-a",
            "stu3/expand/filter-op-descendent-of",
            "stu3/expand/filter-op-is-not-a",
            "stu3/expand/filter-op-regex",
            "stu3/expand/filter-op-in",
            "stu3/expand/filter-op-not-in",
            "stu3/expand/filter-op-generalizes",
            "stu3/expand/filter-op-exists",
            "stu3/expand/stored-expansion",
            "stu3/validate/vs-coding-valid",
            "stu3/validate/vs-codeable-concept",
            "stu3/validate/vs-abstract-code",
            "stu3/validate/vs-inactive-code",
            "stu3/validate/cs-unknown-system",
            "stu3/lookup/inline-hierarchy-subsumes",
            "stu3/lookup/display-language-header",
            "stu3/translate/source-target-reference",
            "stu3/translate/source-target-uri",
            "stu3/translate/reverse-true",
            "stu3/translate/unmapped-provided",
            "stu3/translate/depends-on-code",
            "stu3/ops/subsumes-inline-cs",
            "stu3/ops/closure-init",
            "stu3/ops/batch-validate-code-vs",
            "stu3/ops/compare-valuesets",
            "stu3/xml/metadata-format-fhir-xml",
            "stu3/xml/metadata-terminology-format-xml",
            "stu3/xml/expand-post-inline",
            "stu3/xml/lookup-post",
            "stu3/xml/translate-post",
            "stu3/adversarial/malformed-json",
            "stu3/adversarial/malformed-xml",
        ] {
            assert!(
                subkinds.contains(&required),
                "missing required STU3 subkind `{required}`"
            );
        }
    }

    #[test]
    fn test_stu3_alias_and_generate_all_integration() {
        assert_eq!(resolve_family_alias("stu3"), "stu3_r3_deep");
        assert_eq!(resolve_family_alias("stu3_r3_deep"), "stu3_r3_deep");

        let corpus = sample_test_corpus();
        let rels_r4_r5 = vec!["r4".to_string(), "r5".to_string()];
        // Selecting alias "stu3" runs stu3_r3_deep on "r3" even if caller passed r4/r5
        let via_alias = generate_all(&corpus, 1234, 1, &rels_r4_r5, Some(&["stu3".to_string()]));
        assert!(!via_alias.is_empty());
        assert!(via_alias.iter().all(|c| c.release == "r3"));

        // Default R4/R5 run with no filter emits 0 stu3_r3_deep cases
        let default_r4_r5 = generate_all(&corpus, 1234, 1, &rels_r4_r5, None);
        assert!(
            default_r4_r5.iter().all(|c| c.family != "stu3_r3_deep"),
            "R4/R5-only run should not emit R3 cases"
        );
    }
}
