//! Invariant 8: ValueSet Compose Set Algebra (Union, Difference, Intersection) runner.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use fhirsmith_next::vcl;
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::comparator::truncate_chars;
use crate::fhir_params::{p_code, p_int, p_res, p_uri, param_bool};
use crate::types::FuzzCorpus;

use super::super::client::{MetaClient, expansion_total, parse_json_body};
use super::super::fixtures::{
    ACT_CODE, ADMIN_GENDER, SCT, fixture_dag_cs, fixture_flat_cs, fixture_hierarchical_cs,
    inline_vs_include, vs_from_compose,
};
use super::super::{InvariantKind, MetaCheckResult, classify_js_cross_check};
use super::pure::{
    check_set_difference_law, check_set_intersection_expand_law,
    check_set_intersection_validate_law, check_set_union_law, concept_code_set,
};

/// Reference to a ValueSet either inline or by URL (including VCL implicit URLs).
#[derive(Clone, Debug)]
enum AlgebraVsSpec {
    Inline(Value),
    Url(String),
}

#[derive(Clone, Debug)]
struct ComposeAlgebraCase {
    id: String,
    subkind: String,
    release: String,
    tx_resources: Vec<Value>,
    vs_a: AlgebraVsSpec,
    vs_b: AlgebraVsSpec,
    vs_union: AlgebraVsSpec,
    vs_diff: AlgebraVsSpec,
    vs_inter: AlgebraVsSpec,
    /// Optional explicit probe codes `(system, code)` to check `validate(A∩B,x) == validate(A,x) ∧ validate(B,x)`.
    /// Additional probes are also sampled automatically from `expand(A) ∪ expand(B)`.
    extra_probes: Vec<(String, String)>,
}

fn build_compose_algebra_cases(releases: &[String]) -> Vec<ComposeAlgebraCase> {
    let mut cases = Vec::new();
    let flat_cs = fixture_flat_cs();
    let flat_url = "http://example.org/fhir/CodeSystem/meta-flat";
    let hier_cs = fixture_hierarchical_cs();
    let hier_url = "http://example.org/fhir/CodeSystem/meta-hier";
    let dag_cs = fixture_dag_cs();
    let dag_url = "http://example.org/fhir/CodeSystem/meta-dag";

    for rel in releases {
        // 1. Explicit concept includes & excludes + valueSet intersection
        {
            let url_a = "http://example.org/fhir/ValueSet/alg-explicit-a";
            let url_b = "http://example.org/fhir/ValueSet/alg-explicit-b";
            let inc_a = json!({
                "system": flat_url,
                "concept": [
                    { "code": "F01" }, { "code": "F02" }, { "code": "F03" },
                    { "code": "F04" }, { "code": "F05" }, { "code": "F06" }
                ]
            });
            let inc_b = json!({
                "system": flat_url,
                "concept": [
                    { "code": "F04" }, { "code": "F05" }, { "code": "F06" },
                    { "code": "F07" }, { "code": "F08" }, { "code": "F09" }
                ]
            });
            let vs_a = vs_from_compose(url_a, vec![inc_a.clone()], vec![]);
            let vs_b = vs_from_compose(url_b, vec![inc_b.clone()], vec![]);
            let vs_union = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-explicit-union",
                vec![inc_a.clone(), inc_b.clone()],
                vec![],
            );
            let vs_diff = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-explicit-diff",
                vec![inc_a],
                vec![inc_b],
            );
            // FHIR compose intersection: single include with multiple `valueSet` refs
            let vs_inter = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-explicit-inter",
                vec![json!({ "valueSet": [url_a, url_b] })],
                vec![],
            );
            cases.push(ComposeAlgebraCase {
                id: format!("alg-{rel}-explicit-concepts"),
                subkind: "explicit_includes_excludes".to_string(),
                release: rel.clone(),
                tx_resources: vec![flat_cs.clone(), vs_a.clone(), vs_b.clone()],
                vs_a: AlgebraVsSpec::Inline(vs_a),
                vs_b: AlgebraVsSpec::Inline(vs_b),
                vs_union: AlgebraVsSpec::Inline(vs_union),
                vs_diff: AlgebraVsSpec::Inline(vs_diff),
                vs_inter: AlgebraVsSpec::Inline(vs_inter),
                extra_probes: vec![
                    (flat_url.to_string(), "F01".to_string()),
                    (flat_url.to_string(), "F05".to_string()),
                    (flat_url.to_string(), "F08".to_string()),
                    (flat_url.to_string(), "F15".to_string()),
                ],
            });
        }

        // 2. Property & regex filters (`group = odd` vs `code regex F0[1-9]`)
        {
            let url_a = "http://example.org/fhir/ValueSet/alg-filter-a";
            let url_b = "http://example.org/fhir/ValueSet/alg-filter-b";
            let fa = json!({ "property": "group", "op": "=", "value": "odd" });
            let fb = json!({ "property": "code", "op": "regex", "value": "F0[1-9]" });
            let inc_a = json!({ "system": flat_url, "filter": [fa.clone()] });
            let inc_b = json!({ "system": flat_url, "filter": [fb.clone()] });
            let vs_a = vs_from_compose(url_a, vec![inc_a.clone()], vec![]);
            let vs_b = vs_from_compose(url_b, vec![inc_b.clone()], vec![]);
            let vs_union = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-filter-union",
                vec![inc_a.clone(), inc_b.clone()],
                vec![],
            );
            let vs_diff = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-filter-diff",
                vec![inc_a],
                vec![inc_b],
            );
            // Intersection via multiple filters inside one `include`
            let vs_inter = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-filter-inter",
                vec![json!({ "system": flat_url, "filter": [fa, fb] })],
                vec![],
            );
            cases.push(ComposeAlgebraCase {
                id: format!("alg-{rel}-property-regex-filters"),
                subkind: "property_regex_filters".to_string(),
                release: rel.clone(),
                tx_resources: vec![flat_cs.clone(), vs_a.clone(), vs_b.clone()],
                vs_a: AlgebraVsSpec::Inline(vs_a),
                vs_b: AlgebraVsSpec::Inline(vs_b),
                vs_union: AlgebraVsSpec::Inline(vs_union),
                vs_diff: AlgebraVsSpec::Inline(vs_diff),
                vs_inter: AlgebraVsSpec::Inline(vs_inter),
                extra_probes: vec![
                    (flat_url.to_string(), "F01".to_string()),
                    (flat_url.to_string(), "F02".to_string()),
                    (flat_url.to_string(), "F11".to_string()),
                    (flat_url.to_string(), "F12".to_string()),
                ],
            });
        }

        // 3. Multi-parent Diamond DAG hierarchy filters (`is-a LEFT` vs `is-a RIGHT`)
        {
            let url_a = "http://example.org/fhir/ValueSet/alg-dag-left";
            let url_b = "http://example.org/fhir/ValueSet/alg-dag-right";
            let fa = json!({ "property": "concept", "op": "is-a", "value": "LEFT" });
            let fb = json!({ "property": "concept", "op": "is-a", "value": "RIGHT" });
            let inc_a = json!({ "system": dag_url, "filter": [fa.clone()] });
            let inc_b = json!({ "system": dag_url, "filter": [fb.clone()] });
            let vs_a = vs_from_compose(url_a, vec![inc_a.clone()], vec![]);
            let vs_b = vs_from_compose(url_b, vec![inc_b.clone()], vec![]);
            let vs_union = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-dag-union",
                vec![inc_a.clone(), inc_b.clone()],
                vec![],
            );
            let vs_diff = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-dag-diff",
                vec![inc_a],
                vec![inc_b],
            );
            let vs_inter = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-dag-inter",
                vec![json!({ "system": dag_url, "filter": [fa, fb] })],
                vec![],
            );
            cases.push(ComposeAlgebraCase {
                id: format!("alg-{rel}-dag-hierarchy-filters"),
                subkind: "dag_hierarchy_filters".to_string(),
                release: rel.clone(),
                tx_resources: vec![dag_cs.clone(), vs_a.clone(), vs_b.clone()],
                vs_a: AlgebraVsSpec::Inline(vs_a),
                vs_b: AlgebraVsSpec::Inline(vs_b),
                vs_union: AlgebraVsSpec::Inline(vs_union),
                vs_diff: AlgebraVsSpec::Inline(vs_diff),
                vs_inter: AlgebraVsSpec::Inline(vs_inter),
                extra_probes: vec![
                    (dag_url.to_string(), "TOP".to_string()),
                    (dag_url.to_string(), "LEFT".to_string()),
                    (dag_url.to_string(), "RIGHT".to_string()),
                    (dag_url.to_string(), "DIAMOND".to_string()),
                    (dag_url.to_string(), "LEAF_D".to_string()),
                    (dag_url.to_string(), "SIDE".to_string()),
                ],
            });
        }

        // 4. Multi-system compose (flat + hier) union/diff/intersection via valueSet refs
        {
            let url_a = "http://example.org/fhir/ValueSet/alg-multisys-a";
            let url_b = "http://example.org/fhir/ValueSet/alg-multisys-b";
            let inc_flat_even = json!({
                "system": flat_url,
                "filter": [{ "property": "group", "op": "=", "value": "even" }]
            });
            let inc_hier_a = json!({
                "system": hier_url,
                "filter": [{ "property": "concept", "op": "is-a", "value": "A" }]
            });
            let inc_hier_a1 = json!({
                "system": hier_url,
                "filter": [{ "property": "concept", "op": "is-a", "value": "A1" }]
            });
            let inc_hier_b = json!({
                "system": hier_url,
                "filter": [{ "property": "concept", "op": "is-a", "value": "B" }]
            });
            let vs_a = vs_from_compose(
                url_a,
                vec![inc_flat_even.clone(), inc_hier_a.clone()],
                vec![],
            );
            let vs_b =
                vs_from_compose(url_b, vec![inc_hier_a1.clone(), inc_hier_b.clone()], vec![]);
            let vs_union = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-multisys-union",
                vec![
                    json!({ "valueSet": [url_a] }),
                    json!({ "valueSet": [url_b] }),
                ],
                vec![],
            );
            let vs_diff = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-multisys-diff",
                vec![json!({ "valueSet": [url_a] })],
                vec![json!({ "valueSet": [url_b] })],
            );
            let vs_inter = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-multisys-inter",
                vec![json!({ "valueSet": [url_a, url_b] })],
                vec![],
            );
            cases.push(ComposeAlgebraCase {
                id: format!("alg-{rel}-multisystem-vs-refs"),
                subkind: "multisystem_valueset_refs".to_string(),
                release: rel.clone(),
                tx_resources: vec![flat_cs.clone(), hier_cs.clone(), vs_a.clone(), vs_b.clone()],
                vs_a: AlgebraVsSpec::Inline(vs_a),
                vs_b: AlgebraVsSpec::Inline(vs_b),
                vs_union: AlgebraVsSpec::Inline(vs_union),
                vs_diff: AlgebraVsSpec::Inline(vs_diff),
                vs_inter: AlgebraVsSpec::Inline(vs_inter),
                extra_probes: vec![
                    (flat_url.to_string(), "F02".to_string()),
                    (hier_url.to_string(), "A".to_string()),
                    (hier_url.to_string(), "A1a".to_string()),
                    (hier_url.to_string(), "B1a".to_string()),
                    (hier_url.to_string(), "C1".to_string()),
                ],
            });
        }

        // 5. VCL set algebra on Diamond DAG (`concept<<LEFT` vs `concept<<RIGHT`)
        {
            let vcl_a = vcl::implicit_url(&format!("({dag_url})concept<<LEFT"));
            let vcl_b = vcl::implicit_url(&format!("({dag_url})concept<<RIGHT"));
            let vcl_union =
                vcl::implicit_url(&format!("({dag_url})(concept<<LEFT;concept<<RIGHT)"));
            let vcl_diff = vcl::implicit_url(&format!(
                "({dag_url})(concept<<LEFT)-({dag_url})concept<<RIGHT"
            ));
            let vcl_inter =
                vcl::implicit_url(&format!("({dag_url})(concept<<LEFT,concept<<RIGHT)"));
            cases.push(ComposeAlgebraCase {
                id: format!("alg-{rel}-vcl-dag"),
                subkind: "vcl_dag_algebra".to_string(),
                release: rel.clone(),
                tx_resources: vec![dag_cs.clone()],
                vs_a: AlgebraVsSpec::Url(vcl_a),
                vs_b: AlgebraVsSpec::Url(vcl_b),
                vs_union: AlgebraVsSpec::Url(vcl_union),
                vs_diff: AlgebraVsSpec::Url(vcl_diff),
                vs_inter: AlgebraVsSpec::Url(vcl_inter),
                extra_probes: vec![
                    (dag_url.to_string(), "TOP".to_string()),
                    (dag_url.to_string(), "LEFT".to_string()),
                    (dag_url.to_string(), "RIGHT".to_string()),
                    (dag_url.to_string(), "DIAMOND".to_string()),
                    (dag_url.to_string(), "SUB_D".to_string()),
                    (dag_url.to_string(), "SIDE".to_string()),
                ],
            });
        }

        // 6. VCL set algebra on core `administrative-gender` (no tx-resource needed)
        {
            let vcl_a = vcl::implicit_url(&format!("({ADMIN_GENDER})(male;female)"));
            let vcl_b = vcl::implicit_url(&format!("({ADMIN_GENDER})(female;other)"));
            let vcl_union = vcl::implicit_url(&format!(
                "(({ADMIN_GENDER})(male;female);({ADMIN_GENDER})(female;other))"
            ));
            let vcl_diff = vcl::implicit_url(&format!(
                "({ADMIN_GENDER})(male;female)-({ADMIN_GENDER})(female;other)"
            ));
            let vcl_inter = vcl::implicit_url(&format!(
                "(({ADMIN_GENDER})(male;female),({ADMIN_GENDER})(female;other))"
            ));
            cases.push(ComposeAlgebraCase {
                id: format!("alg-{rel}-vcl-core-gender"),
                subkind: "vcl_core_algebra".to_string(),
                release: rel.clone(),
                tx_resources: vec![],
                vs_a: AlgebraVsSpec::Url(vcl_a),
                vs_b: AlgebraVsSpec::Url(vcl_b),
                vs_union: AlgebraVsSpec::Url(vcl_union),
                vs_diff: AlgebraVsSpec::Url(vcl_diff),
                vs_inter: AlgebraVsSpec::Url(vcl_inter),
                extra_probes: vec![
                    (ADMIN_GENDER.to_string(), "male".to_string()),
                    (ADMIN_GENDER.to_string(), "female".to_string()),
                    (ADMIN_GENDER.to_string(), "other".to_string()),
                    (ADMIN_GENDER.to_string(), "unknown".to_string()),
                ],
            });
        }

        // 7. Real THO `v3-ActCode` hierarchy filters (`_ActEncounterCode` vs `in` subset)
        {
            let fa = json!({ "property": "concept", "op": "is-a", "value": "_ActEncounterCode" });
            let fb = json!({ "property": "code", "op": "in", "value": "AMB,IMP,EMER,ACUTE,NONAC,SS,VR,HH,PRENC" });
            let inc_a = json!({ "system": ACT_CODE, "filter": [fa.clone()] });
            let inc_b = json!({ "system": ACT_CODE, "filter": [fb.clone()] });
            let vs_a = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-tho-a",
                vec![inc_a.clone()],
                vec![],
            );
            let vs_b = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-tho-b",
                vec![inc_b.clone()],
                vec![],
            );
            let vs_union = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-tho-union",
                vec![inc_a.clone(), inc_b.clone()],
                vec![],
            );
            let vs_diff = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-tho-diff",
                vec![inc_a],
                vec![inc_b],
            );
            let vs_inter = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-tho-inter",
                vec![json!({ "system": ACT_CODE, "filter": [fa, fb] })],
                vec![],
            );
            cases.push(ComposeAlgebraCase {
                id: format!("alg-{rel}-tho-actcode"),
                subkind: "tho_actcode_filters".to_string(),
                release: rel.clone(),
                tx_resources: vec![],
                vs_a: AlgebraVsSpec::Inline(vs_a),
                vs_b: AlgebraVsSpec::Inline(vs_b),
                vs_union: AlgebraVsSpec::Inline(vs_union),
                vs_diff: AlgebraVsSpec::Inline(vs_diff),
                vs_inter: AlgebraVsSpec::Inline(vs_inter),
                extra_probes: vec![
                    (ACT_CODE.to_string(), "AMB".to_string()),
                    (ACT_CODE.to_string(), "IMP".to_string()),
                    (ACT_CODE.to_string(), "FLD".to_string()),
                    (ACT_CODE.to_string(), "_ActAccountCode".to_string()),
                ],
            });
        }

        // 8. R6 nested `filter.filter` set algebra on Diamond DAG
        if rel == "r6" {
            let fa = json!({
                "property": "parent",
                "op": "in",
                "filter": [{ "property": "concept", "op": "is-a", "value": "LEFT" }]
            });
            let fb = json!({
                "property": "parent",
                "op": "in",
                "filter": [{ "property": "concept", "op": "is-a", "value": "RIGHT" }]
            });
            let inc_a = json!({ "system": dag_url, "filter": [fa.clone()] });
            let inc_b = json!({ "system": dag_url, "filter": [fb.clone()] });
            let vs_a = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-r6-nested-a",
                vec![inc_a.clone()],
                vec![],
            );
            let vs_b = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-r6-nested-b",
                vec![inc_b.clone()],
                vec![],
            );
            let vs_union = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-r6-nested-union",
                vec![inc_a.clone(), inc_b.clone()],
                vec![],
            );
            let vs_diff = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-r6-nested-diff",
                vec![inc_a],
                vec![inc_b],
            );
            let vs_inter = vs_from_compose(
                "http://example.org/fhir/ValueSet/alg-r6-nested-inter",
                vec![json!({ "system": dag_url, "filter": [fa, fb] })],
                vec![],
            );
            cases.push(ComposeAlgebraCase {
                id: "alg-r6-nested-filter-dag".to_string(),
                subkind: "r6_nested_filter_dag".to_string(),
                release: rel.clone(),
                tx_resources: vec![dag_cs.clone()],
                vs_a: AlgebraVsSpec::Inline(vs_a),
                vs_b: AlgebraVsSpec::Inline(vs_b),
                vs_union: AlgebraVsSpec::Inline(vs_union),
                vs_diff: AlgebraVsSpec::Inline(vs_diff),
                vs_inter: AlgebraVsSpec::Inline(vs_inter),
                extra_probes: vec![
                    (dag_url.to_string(), "TOP".to_string()),
                    (dag_url.to_string(), "MID_L".to_string()),
                    (dag_url.to_string(), "MID_R".to_string()),
                    (dag_url.to_string(), "DIAMOND".to_string()),
                    (dag_url.to_string(), "SUB_D".to_string()),
                    (dag_url.to_string(), "LEAF_D".to_string()),
                ],
            });
        }
    }

    cases
}

async fn expand_algebra_vs(
    client: &MetaClient,
    base_url: &str,
    release: &str,
    tx_resources: &[Value],
    spec: &AlgebraVsSpec,
) -> Result<(BTreeSet<(String, String)>, Option<usize>), (String, Value)> {
    let mut params: Vec<Value> = tx_resources
        .iter()
        .map(|r| p_res("tx-resource", r.clone()))
        .collect();
    match spec {
        AlgebraVsSpec::Inline(vs) => params.push(p_res("valueSet", vs.clone())),
        AlgebraVsSpec::Url(url) => params.push(p_uri("url", url)),
    }
    params.push(p_int("count", 1000));
    let resp = client
        .post_params(
            base_url,
            release,
            "/ValueSet/$expand",
            params,
            BTreeMap::new(),
        )
        .await;
    if let Some(ref e) = resp.transport_error {
        return Err((format!("algebra $expand transport error: {e}"), json!({})));
    }
    if resp.status != 200 {
        return Err((
            format!("algebra $expand returned HTTP {}", resp.status),
            json!({
                "status": resp.status,
                "body": truncate_chars(&resp.raw_body, 350),
            }),
        ));
    }
    let val = parse_json_body(&resp)
        .map_err(|e| (format!("algebra $expand JSON error: {e}"), json!({})))?;
    let total = expansion_total(&val);
    let set = concept_code_set(&val);
    Ok((set, total))
}

async fn validate_algebra_vs(
    client: &MetaClient,
    base_url: &str,
    release: &str,
    tx_resources: &[Value],
    spec: &AlgebraVsSpec,
    system: &str,
    code: &str,
) -> Result<bool, (String, Value)> {
    let mut params: Vec<Value> = tx_resources
        .iter()
        .map(|r| p_res("tx-resource", r.clone()))
        .collect();
    match spec {
        AlgebraVsSpec::Inline(vs) => params.push(p_res("valueSet", vs.clone())),
        AlgebraVsSpec::Url(url) => params.push(p_uri("url", url)),
    }
    params.push(p_uri("system", system));
    params.push(p_code("code", code));
    let resp = client
        .post_params(
            base_url,
            release,
            "/ValueSet/$validate-code",
            params,
            BTreeMap::new(),
        )
        .await;
    if let Some(ref e) = resp.transport_error {
        return Err((
            format!("algebra $validate-code transport error: {e}"),
            json!({}),
        ));
    }
    if resp.status != 200 {
        return Err((
            format!("algebra $validate-code returned HTTP {}", resp.status),
            json!({
                "status": resp.status,
                "system": system,
                "code": code,
                "body": truncate_chars(&resp.raw_body, 350),
            }),
        ));
    }
    let val = parse_json_body(&resp)
        .map_err(|e| (format!("algebra $validate-code JSON error: {e}"), json!({})))?;
    param_bool(&val, "result").ok_or_else(|| {
        (
            format!("algebra $validate-code missing result bool for ({system}, {code})"),
            json!({ "body": val }),
        )
    })
}

async fn run_one_algebra_case_on_server(
    client: &MetaClient,
    base_url: &str,
    case: &ComposeAlgebraCase,
) -> Result<(), (String, Value)> {
    let ((set_a, tot_a), (set_b, tot_b), (set_u, tot_u), (set_d, tot_d), (set_i, tot_i)) = tokio::try_join!(
        expand_algebra_vs(
            client,
            base_url,
            &case.release,
            &case.tx_resources,
            &case.vs_a
        ),
        expand_algebra_vs(
            client,
            base_url,
            &case.release,
            &case.tx_resources,
            &case.vs_b
        ),
        expand_algebra_vs(
            client,
            base_url,
            &case.release,
            &case.tx_resources,
            &case.vs_union
        ),
        expand_algebra_vs(
            client,
            base_url,
            &case.release,
            &case.tx_resources,
            &case.vs_diff
        ),
        expand_algebra_vs(
            client,
            base_url,
            &case.release,
            &case.tx_resources,
            &case.vs_inter
        ),
    )?;

    // Ensure none of the 5 expansions were truncated at count=1000
    for (lbl, set, tot) in [
        ("A", &set_a, tot_a),
        ("B", &set_b, tot_b),
        ("A∪B", &set_u, tot_u),
        ("A\\B", &set_d, tot_d),
        ("A∩B", &set_i, tot_i),
    ] {
        if let Some(t) = tot
            && t > set.len()
        {
            return Err((
                format!(
                    "algebra expansion {lbl} truncated: total={t} > returned={}",
                    set.len()
                ),
                json!({ "which": lbl, "total": t, "returned": set.len() }),
            ));
        }
    }

    check_set_union_law(&set_a, &set_b, &set_u).map_err(|e| {
        (
            e,
            json!({ "a": set_a.len(), "b": set_b.len(), "union": set_u.len() }),
        )
    })?;
    check_set_difference_law(&set_a, &set_b, &set_d).map_err(|e| {
        (
            e,
            json!({ "a": set_a.len(), "b": set_b.len(), "diff": set_d.len() }),
        )
    })?;
    check_set_intersection_expand_law(&set_a, &set_b, &set_i).map_err(|e| {
        (
            e,
            json!({ "a": set_a.len(), "b": set_b.len(), "inter": set_i.len() }),
        )
    })?;

    // Collect probe codes spanning A\B, A∩B, B\A, plus explicit extra probes (including outside)
    let mut probes: Vec<(String, String)> = Vec::new();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    for p in &case.extra_probes {
        if seen.insert(p.clone()) {
            probes.push(p.clone());
        }
    }
    for src in [
        set_a
            .difference(&set_b)
            .take(2)
            .cloned()
            .collect::<Vec<_>>(),
        set_a
            .intersection(&set_b)
            .take(2)
            .cloned()
            .collect::<Vec<_>>(),
        set_b
            .difference(&set_a)
            .take(2)
            .cloned()
            .collect::<Vec<_>>(),
    ] {
        for p in src {
            if seen.insert(p.clone()) {
                probes.push(p);
            }
        }
    }

    for (sys, code) in probes {
        let (in_a, in_b, in_ab) = tokio::try_join!(
            validate_algebra_vs(
                client,
                base_url,
                &case.release,
                &case.tx_resources,
                &case.vs_a,
                &sys,
                &code
            ),
            validate_algebra_vs(
                client,
                base_url,
                &case.release,
                &case.tx_resources,
                &case.vs_b,
                &sys,
                &code
            ),
            validate_algebra_vs(
                client,
                base_url,
                &case.release,
                &case.tx_resources,
                &case.vs_inter,
                &sys,
                &code
            ),
        )?;
        check_set_intersection_validate_law(&sys, &code, in_a, in_b, in_ab).map_err(|e| {
            (
                e,
                json!({ "system": sys, "code": code, "in_a": in_a, "in_b": in_b, "in_ab": in_ab }),
            )
        })?;
    }

    Ok(())
}

/// Build SNOMED CT ECL algebraic cases dynamically from bounded live subtrees (guaranteed
/// `total <= 500` so set equality is exact without pagination truncation).
async fn build_snomed_ecl_algebra_cases(
    client: &MetaClient,
    releases: &[String],
    corpus: &FuzzCorpus,
) -> Vec<ComposeAlgebraCase> {
    if !corpus.by_system.contains_key(SCT) || releases.is_empty() {
        return Vec::new();
    }
    // Probe a couple of well-known bounded SNOMED subtrees on the first active release
    let probe_rel = &releases[0];
    let rust_url = client.cfg.rust_release_url(probe_rel);

    // Candidate pairs (ecl_a, ecl_b, label):
    // 1. Type 2 diabetes mellitus (`<< 44054006`) vs Diabetic retinopathy / nephropathy (`<< 4855003` or `<< 127013003`)
    // 2. Diabetes with ophthalmic/neurological/renal complications (`<< 44054006 : 363698007 = << 81745001`)
    // Let's probe two bounded ECL expressions on live SNOMED so we only include bounded sets (total <= 400).
    let candidate_pairs: Vec<(&str, &str, &str)> = vec![
        (
            "sct_ecl_t2dm_complications",
            "<< 44054006 : 363698007 = << 81745001",
            "<< 44054006 : 363698007 = << 64033007",
        ),
        ("sct_ecl_t2dm_vs_strict_desc", "<< 44054006", "< 44054006"),
        (
            "sct_ecl_hypertension_overlap",
            "<< 38341003 : 363698007 = << 64033007",
            "<< 59621000",
        ),
    ];

    let mut chosen: Vec<(&str, &str, &str)> = Vec::new();
    for (label, ecl_a, ecl_b) in candidate_pairs {
        let vs_a = AlgebraVsSpec::Inline(inline_vs_include(
            "http://example.org/fhir/ValueSet/alg-ecl-probe-a",
            SCT,
            None,
            vec![json!({ "property": "constraint", "op": "=", "value": ecl_a })],
            vec![],
        ));
        let vs_b = AlgebraVsSpec::Inline(inline_vs_include(
            "http://example.org/fhir/ValueSet/alg-ecl-probe-b",
            SCT,
            None,
            vec![json!({ "property": "constraint", "op": "=", "value": ecl_b })],
            vec![],
        ));
        let Ok((sa, ta)) = expand_algebra_vs(client, &rust_url, probe_rel, &[], &vs_a).await else {
            continue;
        };
        let Ok((sb, tb)) = expand_algebra_vs(client, &rust_url, probe_rel, &[], &vs_b).await else {
            continue;
        };
        let bounded_a =
            !sa.is_empty() && ta.unwrap_or(sa.len()) <= 450 && ta.unwrap_or(sa.len()) == sa.len();
        let bounded_b =
            !sb.is_empty() && tb.unwrap_or(sb.len()) <= 450 && tb.unwrap_or(sb.len()) == sb.len();
        if bounded_a && bounded_b {
            chosen.push((label, ecl_a, ecl_b));
        }
    }

    let mut out = Vec::new();
    for rel in releases {
        for &(label, ecl_a, ecl_b) in &chosen {
            let ecl_union = format!("({ecl_a}) OR ({ecl_b})");
            let ecl_diff = format!("({ecl_a}) MINUS ({ecl_b})");
            let ecl_inter = format!("({ecl_a}) AND ({ecl_b})");

            // 1. Native ECL algebraic operators (OR / MINUS / AND)
            let vs_a = inline_vs_include(
                &format!("http://example.org/fhir/ValueSet/alg-{label}-a"),
                SCT,
                None,
                vec![json!({ "property": "constraint", "op": "=", "value": ecl_a })],
                vec![],
            );
            let vs_b = inline_vs_include(
                &format!("http://example.org/fhir/ValueSet/alg-{label}-b"),
                SCT,
                None,
                vec![json!({ "property": "constraint", "op": "=", "value": ecl_b })],
                vec![],
            );
            let vs_union = inline_vs_include(
                &format!("http://example.org/fhir/ValueSet/alg-{label}-or"),
                SCT,
                None,
                vec![json!({ "property": "constraint", "op": "=", "value": ecl_union })],
                vec![],
            );
            let vs_diff = inline_vs_include(
                &format!("http://example.org/fhir/ValueSet/alg-{label}-minus"),
                SCT,
                None,
                vec![json!({ "property": "constraint", "op": "=", "value": ecl_diff })],
                vec![],
            );
            let vs_inter = inline_vs_include(
                &format!("http://example.org/fhir/ValueSet/alg-{label}-and"),
                SCT,
                None,
                vec![json!({ "property": "constraint", "op": "=", "value": ecl_inter })],
                vec![],
            );
            out.push(ComposeAlgebraCase {
                id: format!("alg-{rel}-{label}-ecl-ops"),
                subkind: format!("{label}_ecl_ops"),
                release: rel.clone(),
                tx_resources: vec![],
                vs_a: AlgebraVsSpec::Inline(vs_a.clone()),
                vs_b: AlgebraVsSpec::Inline(vs_b.clone()),
                vs_union: AlgebraVsSpec::Inline(vs_union),
                vs_diff: AlgebraVsSpec::Inline(vs_diff),
                vs_inter: AlgebraVsSpec::Inline(vs_inter),
                extra_probes: vec![
                    (SCT.to_string(), "44054006".to_string()),
                    (SCT.to_string(), "73211009".to_string()),
                ],
            });

            // 2. FHIR compose-level union / exclude / intersection wrapping those same ECL ValueSets
            let url_a = format!("http://example.org/fhir/ValueSet/alg-{label}-a");
            let url_b = format!("http://example.org/fhir/ValueSet/alg-{label}-b");
            let comp_union = vs_from_compose(
                &format!("http://example.org/fhir/ValueSet/alg-{label}-comp-union"),
                vec![
                    json!({ "valueSet": [url_a] }),
                    json!({ "valueSet": [url_b] }),
                ],
                vec![],
            );
            let comp_diff = vs_from_compose(
                &format!("http://example.org/fhir/ValueSet/alg-{label}-comp-diff"),
                vec![json!({ "valueSet": [url_a] })],
                vec![json!({ "valueSet": [url_b] })],
            );
            let comp_inter = vs_from_compose(
                &format!("http://example.org/fhir/ValueSet/alg-{label}-comp-inter"),
                vec![json!({ "valueSet": [url_a, url_b] })],
                vec![],
            );
            out.push(ComposeAlgebraCase {
                id: format!("alg-{rel}-{label}-compose"),
                subkind: format!("{label}_compose"),
                release: rel.clone(),
                tx_resources: vec![vs_a.clone(), vs_b.clone()],
                vs_a: AlgebraVsSpec::Inline(vs_a),
                vs_b: AlgebraVsSpec::Inline(vs_b),
                vs_union: AlgebraVsSpec::Inline(comp_union),
                vs_diff: AlgebraVsSpec::Inline(comp_diff),
                vs_inter: AlgebraVsSpec::Inline(comp_inter),
                extra_probes: vec![
                    (SCT.to_string(), "44054006".to_string()),
                    (SCT.to_string(), "73211009".to_string()),
                ],
            });
        }
    }
    out
}

pub(in crate::metamorphic) async fn run_compose_set_algebra(
    client: &MetaClient,
    releases: &[String],
    corpus: &FuzzCorpus,
) -> Vec<MetaCheckResult> {
    let mut cases = build_compose_algebra_cases(releases);
    cases.extend(build_snomed_ecl_algebra_cases(client, releases, corpus).await);

    let sem = Arc::new(Semaphore::new(client.cfg.concurrency.max(1)));
    let mut join_set = JoinSet::new();

    for case in cases {
        let sem = sem.clone();
        let client = client.clone();
        join_set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok()?;
            let rust_url = client.cfg.rust_release_url(&case.release);
            let js_url = client.cfg.js_release_url(&case.release);
            match run_one_algebra_case_on_server(&client, &rust_url, &case).await {
                Ok(()) => Some(MetaCheckResult::pass(
                    case.id,
                    InvariantKind::ComposeSetAlgebra,
                    case.subkind,
                    case.release,
                )),
                Err((msg, details)) => {
                    let js_res = if let Some(ref ju) = js_url {
                        Some(run_one_algebra_case_on_server(&client, ju, &case).await)
                    } else {
                        None
                    };
                    let mut r = MetaCheckResult::fail(
                        case.id,
                        InvariantKind::ComposeSetAlgebra,
                        case.subkind,
                        case.release,
                        msg.clone(),
                        details,
                    );
                    r.js_cross_check =
                        classify_js_cross_check(js_url.is_some(), js_res.as_ref(), &msg);
                    Some(r)
                }
            }
        });
    }

    let mut results = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok(Some(item)) = res {
            results.push(item);
        }
    }
    results
}
