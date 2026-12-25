//! Invariant 3: `$subsumes` Algebraic Laws + `is-a` Expansion Agreement runner.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::fhir_params::{p_bool, p_code, p_int, p_res, p_uri, param_str};
use crate::types::{FuzzCorpus, Rng};

use super::super::client::{MetaClient, flatten_contains, parse_json_body};
use super::super::fixtures::{
    ACT_CODE, ICD11_FOUNDATION, ICD11_MMS, LOINC, ROLE_CODE, SCT, UCUM, fixture_dag_cs,
    fixture_hierarchical_cs, inline_vs_include, spread_sample,
};
use super::super::{InvariantKind, MetaCheckResult, classify_js_cross_check};
use super::pure::{check_subsumes_transitivity, subsumes_dual};

#[allow(clippy::too_many_arguments)]
async fn call_subsumes(
    client: &MetaClient,
    base_url: &str,
    release: &str,
    system: &str,
    code_a: &str,
    code_b: &str,
    tx_resource: Option<&Value>,
    use_coding: bool,
) -> Result<String, (String, Value)> {
    let mut params = Vec::new();
    if let Some(res) = tx_resource {
        params.push(p_res("tx-resource", res.clone()));
    }
    if use_coding {
        params.push(
            json!({ "name": "codingA", "valueCoding": { "system": system, "code": code_a } }),
        );
        params.push(
            json!({ "name": "codingB", "valueCoding": { "system": system, "code": code_b } }),
        );
    } else {
        params.push(p_uri("system", system));
        params.push(p_code("codeA", code_a));
        params.push(p_code("codeB", code_b));
    }
    let resp = client
        .post_params(
            base_url,
            release,
            "/CodeSystem/$subsumes",
            params,
            BTreeMap::new(),
        )
        .await;
    let body = parse_json_body(&resp).map_err(|e| (e, json!({ "status": resp.status })))?;
    if resp.status != 200 {
        return Err((
            format!(
                "$subsumes({code_a}, {code_b}) on {system} returned HTTP {}",
                resp.status
            ),
            json!({ "status": resp.status, "body": body }),
        ));
    }
    let outcome = param_str(&body, "outcome").ok_or_else(|| {
        (
            format!("$subsumes({code_a}, {code_b}) missing outcome parameter"),
            body.clone(),
        )
    })?;
    if subsumes_dual(outcome).is_none() {
        return Err((
            format!("$subsumes({code_a}, {code_b}) returned invalid outcome '{outcome}'"),
            body,
        ));
    }
    Ok(outcome.to_string())
}

#[derive(Clone, Debug)]
struct SubsumesDomain {
    id: String,
    subkind: String,
    release: String,
    system: String,
    tx_resource: Option<Value>,
    /// Codes to check reflexivity on.
    codes: Vec<String>,
    /// Pairs `(A, B)` to check duality (and `codeA/codeB` vs `codingA/codingB` agreement).
    pairs: Vec<(String, String)>,
    /// Triples `(A, B, C)` where `A` is expected ancestor of `B` and `B` of `C`.
    triples: Vec<(String, String, String)>,
    /// `(ancestor, non_descendants)` for `is-a` expansion agreement.
    is_a_checks: Vec<(String, Vec<String>)>,
}

fn build_subsumes_domains(
    releases: &[String],
    corpus: &FuzzCorpus,
    scale: usize,
    rng: &mut Rng,
) -> Vec<SubsumesDomain> {
    let mut domains = Vec::new();
    let hier_cs = fixture_hierarchical_cs();
    let dag_cs = fixture_dag_cs();

    for rel in releases {
        // 1. Inline hierarchical tree
        domains.push(SubsumesDomain {
            id: format!("sub-{rel}-inline-tree"),
            subkind: "inline_tree".to_string(),
            release: rel.clone(),
            system: "http://example.org/fhir/CodeSystem/meta-hier".to_string(),
            tx_resource: Some(hier_cs.clone()),
            codes: vec!["ROOT", "A", "A1", "A1a", "B", "B1", "C3"]
                .into_iter()
                .map(String::from)
                .collect(),
            pairs: vec![
                ("ROOT", "A1a"),
                ("A", "A1"),
                ("A", "A1a"),
                ("A1", "A2"),
                ("A", "B"),
                ("B", "B1a"),
                ("A1b", "C1"),
            ]
            .into_iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
            triples: vec![
                ("ROOT", "A", "A1"),
                ("ROOT", "A1", "A1a"),
                ("A", "A1", "A1b"),
                ("ROOT", "B", "B1a"),
            ]
            .into_iter()
            .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
            .collect(),
            is_a_checks: vec![
                (
                    "A".to_string(),
                    vec!["ROOT".into(), "B".into(), "B1a".into(), "C1".into()],
                ),
                ("B1".to_string(), vec!["B".into(), "B2".into(), "A1".into()]),
            ],
        });

        // 2. Inline multi-parent diamond DAG
        domains.push(SubsumesDomain {
            id: format!("sub-{rel}-inline-dag"),
            subkind: "inline_dag_multiparent".to_string(),
            release: rel.clone(),
            system: "http://example.org/fhir/CodeSystem/meta-dag".to_string(),
            tx_resource: Some(dag_cs.clone()),
            codes: vec!["TOP", "LEFT", "RIGHT", "DIAMOND", "SUB_D", "LEAF_D", "SIDE"]
                .into_iter()
                .map(String::from)
                .collect(),
            pairs: vec![
                ("TOP", "DIAMOND"),
                ("LEFT", "DIAMOND"),
                ("RIGHT", "DIAMOND"),
                ("LEFT", "LEAF_D"),
                ("RIGHT", "LEAF_D"),
                ("LEFT", "RIGHT"),
                ("MID_L", "DIAMOND"),
                ("SIDE", "DIAMOND"),
                ("DIAMOND", "LEAF_D"),
            ]
            .into_iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
            triples: vec![
                ("TOP", "LEFT", "DIAMOND"),
                ("TOP", "RIGHT", "DIAMOND"),
                ("LEFT", "DIAMOND", "SUB_D"),
                ("RIGHT", "DIAMOND", "LEAF_D"),
                ("DIAMOND", "SUB_D", "LEAF_D"),
            ]
            .into_iter()
            .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
            .collect(),
            is_a_checks: vec![
                (
                    "LEFT".to_string(),
                    vec![
                        "TOP".into(),
                        "RIGHT".into(),
                        "MID_R".into(),
                        "LEAF_R".into(),
                        "SIDE".into(),
                    ],
                ),
                (
                    "RIGHT".to_string(),
                    vec![
                        "TOP".into(),
                        "LEFT".into(),
                        "MID_L".into(),
                        "LEAF_L".into(),
                        "SIDE".into(),
                    ],
                ),
            ],
        });

        // 3. THO v3-ActCode & v3-RoleCode
        domains.push(SubsumesDomain {
            id: format!("sub-{rel}-tho-actcode"),
            subkind: "tho_v3_actcode".to_string(),
            release: rel.clone(),
            system: ACT_CODE.to_string(),
            tx_resource: None,
            codes: vec!["_ActEncounterCode", "AMB", "EMER", "IMP", "ACUTE"]
                .into_iter()
                .map(String::from)
                .collect(),
            pairs: vec![
                ("_ActEncounterCode", "AMB"),
                ("_ActEncounterCode", "IMP"),
                ("IMP", "ACUTE"),
                ("AMB", "EMER"),
                ("_ActEncounterCode", "ACUTE"),
            ]
            .into_iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
            triples: vec![("_ActEncounterCode", "IMP", "ACUTE")]
                .into_iter()
                .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
                .collect(),
            is_a_checks: vec![(
                "_ActEncounterCode".to_string(),
                vec!["_ActAccountCode".into()],
            )],
        });

        domains.push(SubsumesDomain {
            id: format!("sub-{rel}-tho-rolecode"),
            subkind: "tho_v3_rolecode".to_string(),
            release: rel.clone(),
            system: ROLE_CODE.to_string(),
            tx_resource: None,
            codes: vec![
                "_PersonalRelationshipRoleType",
                "FAMMEMB",
                "CHILD",
                "SON",
                "DAU",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            pairs: vec![
                ("FAMMEMB", "CHILD"),
                ("CHILD", "SON"),
                ("CHILD", "DAU"),
                ("SON", "DAU"),
                ("FAMMEMB", "SON"),
            ]
            .into_iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
            triples: vec![
                ("_PersonalRelationshipRoleType", "FAMMEMB", "CHILD"),
                ("FAMMEMB", "CHILD", "SON"),
            ]
            .into_iter()
            .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
            .collect(),
            is_a_checks: vec![("CHILD".to_string(), vec!["FAMMEMB".into(), "PRN".into()])],
        });

        // 4. SNOMED CT (well-known DAG + corpus-sampled pairs/chains)
        let mut sct_codes = vec![
            "138875005".to_string(), // SNOMED CT Concept
            "404684003".to_string(), // Clinical finding
            "64572001".to_string(),  // Disease
            "73211009".to_string(),  // Diabetes mellitus
            "44054006".to_string(),  // Type 2 DM
            "46635009".to_string(),  // Type 1 DM
            "22298006".to_string(),  // Myocardial infarction
        ];
        let mut sct_pairs = vec![
            ("404684003".to_string(), "64572001".to_string()),
            ("64572001".to_string(), "73211009".to_string()),
            ("73211009".to_string(), "44054006".to_string()),
            ("73211009".to_string(), "46635009".to_string()),
            ("44054006".to_string(), "46635009".to_string()),
            ("73211009".to_string(), "22298006".to_string()),
            ("404684003".to_string(), "44054006".to_string()),
        ];
        let sct_triples = vec![
            (
                "404684003".to_string(),
                "64572001".to_string(),
                "73211009".to_string(),
            ),
            (
                "64572001".to_string(),
                "73211009".to_string(),
                "44054006".to_string(),
            ),
            (
                "138875005".to_string(),
                "404684003".to_string(),
                "22298006".to_string(),
            ),
        ];
        if let Some(sct_ed) = corpus.by_system.get(SCT).and_then(|v| v.first()) {
            for (p, c) in rng.sample(&sct_ed.parent_child, 2 * scale) {
                sct_codes.push(p.clone());
                sct_pairs.push((p.clone(), c.clone()));
            }
            for (a, d) in rng.sample(&sct_ed.multi_hop_pairs, scale) {
                sct_pairs.push((a.clone(), d.clone()));
            }
        }
        domains.push(SubsumesDomain {
            id: format!("sub-{rel}-snomed"),
            subkind: "snomed".to_string(),
            release: rel.clone(),
            system: SCT.to_string(),
            tx_resource: None,
            codes: sct_codes,
            pairs: sct_pairs,
            triples: sct_triples,
            is_a_checks: vec![(
                "73211009".to_string(),
                vec!["22298006".into(), "404684003".into()],
            )],
        });

        // 5. UCUM (reflexivity + duality)
        domains.push(SubsumesDomain {
            id: format!("sub-{rel}-ucum"),
            subkind: "ucum".to_string(),
            release: rel.clone(),
            system: UCUM.to_string(),
            tx_resource: None,
            codes: vec!["m", "km", "mg/dL", "g", "L"]
                .into_iter()
                .map(String::from)
                .collect(),
            pairs: vec![("m", "km"), ("mg", "g"), ("L", "mL"), ("m", "g")]
                .into_iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            triples: vec![],
            is_a_checks: vec![],
        });

        // 6. ICD-11 MMS & LOINC (sampled from corpus on R4/R5)
        if rel != "r3" || scale >= 2 {
            if let Some(icd_ed) = corpus.by_system.get(ICD11_MMS).and_then(|v| v.first()) {
                let mut icd_codes = Vec::new();
                let mut icd_pairs = Vec::new();
                for (p, c) in rng.sample(&icd_ed.parent_child, 3 * scale) {
                    icd_codes.push(p.clone());
                    icd_pairs.push((p.clone(), c.clone()));
                }
                for (a, d) in rng.sample(&icd_ed.multi_hop_pairs, 2 * scale) {
                    icd_pairs.push((a.clone(), d.clone()));
                }
                let is_a_checks = icd_ed
                    .parent_child
                    .first()
                    .map(|(p, _)| vec![(p.clone(), vec![])])
                    .unwrap_or_default();
                if !icd_pairs.is_empty() {
                    domains.push(SubsumesDomain {
                        id: format!("sub-{rel}-icd11-mms"),
                        subkind: "icd11_mms".to_string(),
                        release: rel.clone(),
                        system: ICD11_MMS.to_string(),
                        tx_resource: None,
                        codes: icd_codes,
                        pairs: icd_pairs,
                        triples: vec![],
                        is_a_checks,
                    });
                }
            }
            if let Some(loinc_ed) = corpus.by_system.get(LOINC).and_then(|v| v.first()) {
                let mut l_codes: Vec<String> = rng
                    .sample(&loinc_ed.loinc_parts, 2 * scale)
                    .into_iter()
                    .cloned()
                    .collect();
                let mut l_pairs: Vec<(String, String)> = rng
                    .sample(&loinc_ed.parent_child, 3 * scale)
                    .into_iter()
                    .cloned()
                    .collect();
                if l_pairs.is_empty() && l_codes.len() >= 2 {
                    l_pairs.push((l_codes[0].clone(), l_codes[1].clone()));
                }
                for (c, _) in rng.sample(&loinc_ed.active_codes, 2) {
                    l_codes.push(c.clone());
                }
                if !l_codes.is_empty() {
                    domains.push(SubsumesDomain {
                        id: format!("sub-{rel}-loinc"),
                        subkind: "loinc".to_string(),
                        release: rel.clone(),
                        system: LOINC.to_string(),
                        tx_resource: None,
                        codes: l_codes,
                        pairs: l_pairs,
                        triples: vec![],
                        is_a_checks: vec![],
                    });
                }
            }
            // ICD-11 Foundation (multi-parent DAG!)
            if let Some(icdf_ed) = corpus
                .by_system
                .get(ICD11_FOUNDATION)
                .and_then(|v| v.first())
            {
                let mut f_codes = Vec::new();
                let mut f_pairs = Vec::new();
                for (p, c) in rng.sample(&icdf_ed.parent_child, 3 * scale) {
                    f_codes.push(p.clone());
                    f_pairs.push((p.clone(), c.clone()));
                }
                for (a, d) in rng.sample(&icdf_ed.multi_hop_pairs, 2 * scale) {
                    f_pairs.push((a.clone(), d.clone()));
                }
                if !f_pairs.is_empty() {
                    domains.push(SubsumesDomain {
                        id: format!("sub-{rel}-icd11-foundation"),
                        subkind: "icd11_foundation".to_string(),
                        release: rel.clone(),
                        system: ICD11_FOUNDATION.to_string(),
                        tx_resource: None,
                        codes: f_codes,
                        pairs: f_pairs,
                        triples: vec![],
                        is_a_checks: vec![],
                    });
                }
            }
        }

        // Inline CS with inactive node in the middle of a hierarchy (ROOT -> INACT_MID -> ACTIVE_LEAF)
        let inact_mid_cs = json!({
            "resourceType": "CodeSystem",
            "url": "http://example.org/fhir/CodeSystem/meta-inact-mid",
            "version": "1.0.0",
            "status": "active",
            "hierarchyMeaning": "is-a",
            "content": "complete",
            "property": [
                { "code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean" }
            ],
            "concept": [{
                "code": "M_ROOT",
                "display": "Root",
                "concept": [{
                    "code": "M_INACT",
                    "display": "Inactive Mid",
                    "property": [{ "code": "inactive", "valueBoolean": true }],
                    "concept": [
                        { "code": "M_LEAF1", "display": "Active Leaf 1" },
                        { "code": "M_LEAF2", "display": "Active Leaf 2" }
                    ]
                }, {
                    "code": "M_OTHER",
                    "display": "Other Branch"
                }]
            }]
        });
        domains.push(SubsumesDomain {
            id: format!("sub-{rel}-inline-inact-mid"),
            subkind: "inline_inactive_mid_hier".to_string(),
            release: rel.clone(),
            system: "http://example.org/fhir/CodeSystem/meta-inact-mid".to_string(),
            tx_resource: Some(inact_mid_cs),
            codes: vec!["M_ROOT", "M_INACT", "M_LEAF1", "M_OTHER"]
                .into_iter()
                .map(String::from)
                .collect(),
            pairs: vec![
                ("M_ROOT", "M_INACT"),
                ("M_INACT", "M_LEAF1"),
                ("M_ROOT", "M_LEAF1"),
                ("M_LEAF1", "M_OTHER"),
            ]
            .into_iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
            triples: vec![("M_ROOT".into(), "M_INACT".into(), "M_LEAF1".into())],
            is_a_checks: vec![
                ("M_ROOT".into(), vec![]),
                ("M_INACT".into(), vec!["M_OTHER".into()]),
            ],
        });

        // Inline CS using `child` reverse-hierarchy property
        let child_prop_cs = json!({
            "resourceType": "CodeSystem",
            "url": "http://example.org/fhir/CodeSystem/meta-child-prop",
            "version": "1.0.0",
            "status": "active",
            "hierarchyMeaning": "is-a",
            "content": "complete",
            "property": [
                { "code": "child", "uri": "http://hl7.org/fhir/concept-properties#child", "type": "code" }
            ],
            "concept": [
                {
                    "code": "CP_TOP",
                    "display": "Top",
                    "property": [
                        { "code": "child", "valueCode": "CP_MID1" },
                        { "code": "child", "valueCode": "CP_MID2" }
                    ]
                },
                {
                    "code": "CP_MID1",
                    "display": "Mid 1",
                    "property": [{ "code": "child", "valueCode": "CP_LEAF" }]
                },
                { "code": "CP_MID2", "display": "Mid 2" },
                { "code": "CP_LEAF", "display": "Leaf" }
            ]
        });
        domains.push(SubsumesDomain {
            id: format!("sub-{rel}-inline-child-prop"),
            subkind: "inline_child_property".to_string(),
            release: rel.clone(),
            system: "http://example.org/fhir/CodeSystem/meta-child-prop".to_string(),
            tx_resource: Some(child_prop_cs),
            codes: vec!["CP_TOP", "CP_MID1", "CP_MID2", "CP_LEAF"]
                .into_iter()
                .map(String::from)
                .collect(),
            pairs: vec![
                ("CP_TOP", "CP_MID1"),
                ("CP_MID1", "CP_LEAF"),
                ("CP_TOP", "CP_LEAF"),
                ("CP_MID1", "CP_MID2"),
            ]
            .into_iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
            triples: vec![("CP_TOP".into(), "CP_MID1".into(), "CP_LEAF".into())],
            is_a_checks: vec![("CP_MID1".into(), vec!["CP_MID2".into(), "CP_TOP".into()])],
        });

        // BCP-47 language subsumption (reflexivity + duality + transitivity)
        domains.push(SubsumesDomain {
            id: format!("sub-{rel}-bcp47"),
            subkind: "bcp47".to_string(),
            release: rel.clone(),
            system: "urn:ietf:bcp:47".to_string(),
            tx_resource: None,
            codes: vec!["en", "en-US", "en-Latn-US", "fr", "de-DE"]
                .into_iter()
                .map(String::from)
                .collect(),
            pairs: vec![
                ("en", "en-US"),
                ("en", "en-Latn-US"),
                ("en-US", "en-GB"),
                ("en", "fr"),
            ]
            .into_iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
            triples: vec![("en".into(), "en-Latn".into(), "en-Latn-US".into())],
            is_a_checks: vec![],
        });

        // ATC & CDCREC hierarchies (when loaded in server manifest)
        domains.push(SubsumesDomain {
            id: format!("sub-{rel}-atc"),
            subkind: "atc".to_string(),
            release: rel.clone(),
            system: "http://www.whocc.no/atc".to_string(),
            tx_resource: None,
            codes: vec!["A", "A01", "A01A", "A01AA", "A01AA01"]
                .into_iter()
                .map(String::from)
                .collect(),
            pairs: vec![
                ("A", "A01"),
                ("A01", "A01A"),
                ("A01A", "A01AA01"),
                ("A", "B"),
            ]
            .into_iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
            triples: vec![("A".into(), "A01".into(), "A01AA01".into())],
            is_a_checks: vec![("A01AA".into(), vec!["A".into(), "A01".into()])],
        });

        domains.push(SubsumesDomain {
            id: format!("sub-{rel}-cdcrec"),
            subkind: "cdcrec".to_string(),
            release: rel.clone(),
            system: "urn:oid:2.16.840.1.113883.6.238".to_string(),
            tx_resource: None,
            codes: vec!["1002-5", "1004-1", "2028-9"]
                .into_iter()
                .map(String::from)
                .collect(),
            pairs: vec![("1002-5", "1004-1"), ("1002-5", "2028-9")]
                .into_iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            triples: vec![],
            is_a_checks: vec![("1002-5".into(), vec!["2028-9".into()])],
        });
    }

    domains
}

async fn run_subsumes_domain_on_server(
    client: &MetaClient,
    base_url: &str,
    domain: &SubsumesDomain,
) -> Vec<(String, String, Result<(), (String, Value)>)> {
    let mut out = Vec::new();
    let tx_res = domain.tx_resource.as_ref();

    // Quick probe on first code to skip if edition/system not loaded
    if let Some(first) = domain.codes.first() {
        let probe = call_subsumes(
            client,
            base_url,
            &domain.release,
            &domain.system,
            first,
            first,
            tx_res,
            false,
        )
        .await;
        if let Err((ref msg, ref body)) = probe {
            let s = body.to_string();
            if msg.contains("HTTP 404")
                || s.contains("not found")
                || s.contains("not-found")
                || s.contains("Unable to provide support")
                || s.contains("Subsumption testing is not supported")
            {
                return out;
            }
        }
    }

    // 1. Reflexivity: $subsumes(A, A) == "equivalent"
    for (idx, code) in domain.codes.iter().enumerate() {
        let cid = format!("{}-refl-{idx}", domain.id);
        let res = match call_subsumes(
            client,
            base_url,
            &domain.release,
            &domain.system,
            code,
            code,
            tx_res,
            false,
        )
        .await
        {
            Ok(ref outcome) if outcome == "equivalent" => Ok(()),
            Ok(outcome) => Err((
                format!(
                    "reflexivity violated on {} for {code}: expected 'equivalent', got '{outcome}'",
                    domain.system
                ),
                json!({ "system": domain.system, "code": code, "outcome": outcome }),
            )),
            Err(e) => Err(e),
        };
        out.push((cid, format!("{}_reflexivity", domain.subkind), res));
    }

    // 2. Antisymmetry / Duality + codingA/codingB agreement
    for (idx, (a, b)) in domain.pairs.iter().enumerate() {
        let cid = format!("{}-dual-{idx}", domain.id);
        let ab = call_subsumes(
            client,
            base_url,
            &domain.release,
            &domain.system,
            a,
            b,
            tx_res,
            false,
        )
        .await;
        let ba = call_subsumes(
            client,
            base_url,
            &domain.release,
            &domain.system,
            b,
            a,
            tx_res,
            false,
        )
        .await;
        let res = match (ab, ba) {
            (Ok(o_ab), Ok(o_ba)) => {
                let expected = subsumes_dual(&o_ab).unwrap_or("");
                if o_ba != expected {
                    Err((
                        format!(
                            "duality violated on {} for ({a}, {b}): $subsumes(A,B)='{o_ab}', expected $subsumes(B,A)='{expected}', got '{o_ba}'",
                            domain.system
                        ),
                        json!({ "a": a, "b": b, "ab": o_ab, "ba": o_ba }),
                    ))
                } else {
                    Ok(())
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        };
        out.push((cid, format!("{}_duality", domain.subkind), res));

        // On first 2 pairs, also check codingA/codingB agrees with codeA/codeB
        if idx < 2 {
            let cid_coding = format!("{}-coding-{idx}", domain.id);
            let r1 = call_subsumes(
                client,
                base_url,
                &domain.release,
                &domain.system,
                a,
                b,
                tx_res,
                false,
            )
            .await;
            let r2 = call_subsumes(
                client,
                base_url,
                &domain.release,
                &domain.system,
                a,
                b,
                tx_res,
                true,
            )
            .await;
            let cmp = match (r1, r2) {
                (Ok(o1), Ok(o2)) if o1 == o2 => Ok(()),
                (Ok(o1), Ok(o2)) => Err((
                    format!(
                        "codeA/codeB vs codingA/codingB mismatch for ({a}, {b}): '{o1}' vs '{o2}'"
                    ),
                    json!({ "a": a, "b": b, "code_outcome": o1, "coding_outcome": o2 }),
                )),
                (Err(e), _) | (_, Err(e)) => Err(e),
            };
            out.push((cid_coding, format!("{}_coding_equiv", domain.subkind), cmp));
        }
    }

    // 3. Transitivity
    for (idx, (a, b, c)) in domain.triples.iter().enumerate() {
        let cid = format!("{}-trans-{idx}", domain.id);
        let ab = call_subsumes(
            client,
            base_url,
            &domain.release,
            &domain.system,
            a,
            b,
            tx_res,
            false,
        )
        .await;
        let bc = call_subsumes(
            client,
            base_url,
            &domain.release,
            &domain.system,
            b,
            c,
            tx_res,
            false,
        )
        .await;
        let ac = call_subsumes(
            client,
            base_url,
            &domain.release,
            &domain.system,
            a,
            c,
            tx_res,
            false,
        )
        .await;
        let res = match (ab, bc, ac) {
            (Ok(o_ab), Ok(o_bc), Ok(o_ac)) => {
                check_subsumes_transitivity(a, b, c, &o_ab, &o_bc, &o_ac).map_err(|m| {
                    (
                        m,
                        json!({ "a": a, "b": b, "c": c, "ab": o_ab, "bc": o_bc, "ac": o_ac }),
                    )
                })
            }
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
        };
        out.push((cid, format!("{}_transitivity", domain.subkind), res));
    }

    // 4. Agreement with `concept is-a` $expand
    for (idx, (anc, non_descs)) in domain.is_a_checks.iter().enumerate() {
        let mut exp_params = Vec::new();
        if let Some(res) = tx_res {
            exp_params.push(p_res("tx-resource", res.clone()));
        }
        exp_params.push(p_res(
            "valueSet",
            inline_vs_include(
                &format!("http://example.org/fhir/ValueSet/meta-sub-isa-{idx}"),
                &domain.system,
                None,
                vec![json!({ "property": "concept", "op": "is-a", "value": anc })],
                vec![],
            ),
        ));
        exp_params.push(p_bool("excludeNested", true));
        exp_params.push(p_int("count", 25));

        let exp_resp = client
            .post_params(
                base_url,
                &domain.release,
                "/ValueSet/$expand",
                exp_params,
                BTreeMap::new(),
            )
            .await;
        let Ok(exp_json) = parse_json_body(&exp_resp) else {
            continue;
        };
        if exp_resp.status != 200
            || exp_json.get("resourceType").and_then(Value::as_str) != Some("ValueSet")
        {
            continue;
        }
        let expanded = flatten_contains(&exp_json);
        let sampled = spread_sample(&expanded, 6);
        for (j, item) in sampled.iter().enumerate() {
            if item.code.is_empty() {
                continue;
            }
            let cid = format!("{}-isa{idx}-m{j}", domain.id);
            let fwd = call_subsumes(
                client,
                base_url,
                &domain.release,
                &domain.system,
                anc,
                &item.code,
                tx_res,
                false,
            )
            .await;
            let rev = call_subsumes(
                client,
                base_url,
                &domain.release,
                &domain.system,
                &item.code,
                anc,
                tx_res,
                false,
            )
            .await;
            let res = match (fwd, rev) {
                (Ok(f), Ok(r)) => {
                    let expected_f = if item.code == *anc {
                        f == "equivalent"
                    } else {
                        f == "subsumes" || f == "equivalent"
                    };
                    let expected_r = if item.code == *anc {
                        r == "equivalent"
                    } else {
                        r == "subsumed-by" || r == "equivalent"
                    };
                    if !expected_f || !expected_r {
                        Err((
                            format!(
                                "is-a expansion disagrees with $subsumes on {}: '{}' returned in `concept is-a {}`, but $subsumes(A,X)='{}', $subsumes(X,A)='{}'",
                                domain.system, item.code, anc, f, r
                            ),
                            json!({ "ancestor": anc, "expanded_code": item.code, "fwd": f, "rev": r }),
                        ))
                    } else {
                        Ok(())
                    }
                }
                (Err(e), _) | (_, Err(e)) => Err(e),
            };
            out.push((cid, format!("{}_isa_agree", domain.subkind), res));
        }

        // Negative: codes known NOT to be descendants of `anc` must NOT report `subsumes`/`equivalent`.
        let exp_set: HashSet<String> = expanded.iter().map(|c| c.code.clone()).collect();
        for (j, y) in non_descs.iter().enumerate() {
            if exp_set.contains(y) {
                continue;
            }
            let cid = format!("{}-isa{idx}-non{j}", domain.id);
            let res = match call_subsumes(
                client,
                base_url,
                &domain.release,
                &domain.system,
                anc,
                y,
                tx_res,
                false,
            )
            .await
            {
                Ok(o) if o == "subsumes" || o == "equivalent" => Err((
                    format!(
                        "non-descendant {y} of {anc} in {} reported $subsumes({anc}, {y}) = '{o}'",
                        domain.system
                    ),
                    json!({ "ancestor": anc, "other": y, "outcome": o }),
                )),
                Ok(_) => Ok(()),
                Err(e) => Err(e),
            };
            out.push((cid, format!("{}_isa_non_desc", domain.subkind), res));
        }
    }

    out
}

pub(in crate::metamorphic) async fn run_subsumes_laws(
    client: &MetaClient,
    releases: &[String],
    corpus: &FuzzCorpus,
    scale: usize,
    seed: u64,
) -> Vec<MetaCheckResult> {
    let mut rng = Rng::seed(seed ^ 0x3333_4444);
    let domains = build_subsumes_domains(releases, corpus, scale, &mut rng);
    let sem = Arc::new(Semaphore::new(client.cfg.concurrency.max(1)));
    let mut join_set = JoinSet::new();

    for domain in domains {
        let sem = sem.clone();
        let client = client.clone();
        join_set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok()?;
            let rust_url = client.cfg.rust_release_url(&domain.release);
            let rust_outcomes = run_subsumes_domain_on_server(&client, &rust_url, &domain).await;
            let any_fail = rust_outcomes.iter().any(|(_, _, r)| r.is_err());

            let js_map: HashMap<String, Result<(), (String, Value)>> =
                if any_fail && let Some(js_url) = client.cfg.js_release_url(&domain.release) {
                    run_subsumes_domain_on_server(&client, &js_url, &domain)
                        .await
                        .into_iter()
                        .map(|(cid, _, r)| (cid, r))
                        .collect()
                } else {
                    HashMap::new()
                };

            let mut out = Vec::with_capacity(rust_outcomes.len());
            for (cid, subkind, res) in rust_outcomes {
                match res {
                    Ok(()) => out.push(MetaCheckResult::pass(
                        cid,
                        InvariantKind::SubsumesLaws,
                        subkind,
                        &domain.release,
                    )),
                    Err((msg, details)) => {
                        let js_cc = classify_js_cross_check(
                            client.cfg.js_release_url(&domain.release).is_some(),
                            js_map.get(&cid),
                            &msg,
                        );
                        let mut r = MetaCheckResult::fail(
                            cid,
                            InvariantKind::SubsumesLaws,
                            subkind,
                            &domain.release,
                            msg,
                            details,
                        );
                        r.js_cross_check = js_cc;
                        out.push(r);
                    }
                }
            }
            Some(out)
        });
    }

    let mut results = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok(Some(batch)) = res {
            results.extend(batch);
        }
    }
    results
}
