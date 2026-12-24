//! Check both directions of membership in a small, completely enumerable fixture.
//! Sampling only returned codes misses false positives in validation.
use super::super::client::{MetaClient, flatten_contains, parse_json_body};
use super::super::{InvariantKind, MetaCheckResult, classify_js_cross_check};
use crate::fhir_params::{p_bool, p_res, param_bool};
use serde_json::{Value, json};

const SYSTEM: &str = "http://example.org/fhir/CodeSystem/meta-versioned";

fn fixture(binding: &str, filter: bool, flag: Option<bool>) -> Vec<Value> {
    let latest = json!({"system":SYSTEM,"version":"1.0.0"});
    let old = json!({"system":SYSTEM,"version":"0.9.0"});
    let include = match binding {
        "implicit" => json!([{"system":SYSTEM}]),
        "explicit" => json!([latest]),
        "dual" => json!([latest, old]),
        _ => unreachable!(),
    };
    let mut exclude = old;
    if filter {
        exclude["filter"] = json!([{"property":"concept","op":"=","value":"a"}]);
    } else {
        exclude["concept"] = json!([{"code":"a"}]);
    }
    let mut params = vec![p_res(
        "valueSet",
        json!({
            "resourceType":"ValueSet","status":"active","compose":{"include":include,"exclude":[exclude]}
        }),
    )];
    for version in ["1.0.0", "0.9.0"] {
        params.push(p_res("tx-resource", json!({
            "resourceType":"CodeSystem","status":"active","url":SYSTEM,"version":version,
            "content":"complete","concept":[{"code":"a","display":"A"},{"code":"b","display":"B"}]
        })));
    }
    if let Some(value) = flag {
        params.push(p_bool("versionsMatch", value));
    }
    params
}

fn membership(expanded: &Value, version: &str, code: &str) -> Result<bool, String> {
    let rows = flatten_contains(expanded);
    let exp = &expanded["expansion"];
    if expanded["resourceType"] != "ValueSet"
        || exp["total"].as_u64() != Some(rows.len() as u64)
        || exp["offset"].as_u64().unwrap_or(0) != 0
        || rows
            .iter()
            .any(|r| r.system != SYSTEM || r.version.is_empty())
        || !rows.iter().any(|r| r.version == "1.0.0" && r.code == "b")
    {
        return Err("incomplete or unversioned expansion of two-version fixture".into());
    }
    Ok(rows.iter().any(|r| r.version == version && r.code == code))
}

async fn check(
    client: &MetaClient,
    base: &str,
    release: &str,
    params: &[Value],
    check_old: bool,
) -> Result<(), (String, Value)> {
    let resp = client
        .post_params(
            base,
            release,
            "/ValueSet/$expand",
            params.to_vec(),
            Default::default(),
        )
        .await;
    let expanded = parse_json_body(&resp).map_err(|e| (e, json!(params)))?;
    if resp.status != 200 {
        return Err((format!("expansion HTTP {}", resp.status), expanded));
    }
    // Cross-version matching may collapse two editions into one expansion row.
    // Probe the older version separately only for distinct version partitions.
    let versions: &[&str] = if check_old {
        &["1.0.0", "0.9.0"]
    } else {
        &["1.0.0"]
    };
    for &version in versions {
        for code in ["a", "b"] {
            let expected =
                membership(&expanded, version, code).map_err(|e| (e, expanded.clone()))?;
            let mut input = params.to_vec();
            input.push(json!({"name":"coding","valueCoding":{"system":SYSTEM,"version":version,"code":code}}));
            let resp = client
                .post_params(
                    base,
                    release,
                    "/ValueSet/$validate-code",
                    input.clone(),
                    Default::default(),
                )
                .await;
            let validated = parse_json_body(&resp).map_err(|e| (e, json!(input)))?;
            let actual = param_bool(&validated, "result");
            if resp.status != 200
                || validated["resourceType"] != "Parameters"
                || actual != Some(expected)
            {
                return Err((
                    format!(
                        "membership {code}@{version} expanded={expected}, validated={actual:?}, HTTP {}",
                        resp.status
                    ),
                    json!({"input":input,"expanded":expanded,"validated":validated}),
                ));
            }
        }
    }
    Ok(())
}

pub(super) async fn run(client: &MetaClient, releases: &[String]) -> Vec<MetaCheckResult> {
    let mut results = Vec::new();
    let kind = InvariantKind::ExpandValidateRoundTrip;
    for release in releases {
        let base = client.cfg.rust_release_url(release);
        for binding in ["implicit", "explicit", "dual"] {
            for (label, flag) in [
                ("default", None),
                ("true", Some(true)),
                ("false", Some(false)),
            ] {
                for filter in [false, true] {
                    let form = if filter { "filter" } else { "code" };
                    let id = format!("rt-{release}-versioned-{binding}-{label}-{form}");
                    let params = fixture(binding, filter, flag);
                    let old = binding == "dual" && flag != Some(true);
                    let sub = "versioned_exclusion";
                    results.push(match check(client, &base, release, &params, old).await {
                        Ok(()) => MetaCheckResult::pass(id, kind, sub, release),
                        Err((msg, detail)) => {
                            let mut result =
                                MetaCheckResult::fail(id, kind, sub, release, &msg, detail);
                            if let Some(js) = client.cfg.js_release_url(release) {
                                let other = check(client, &js, release, &params, old).await;
                                result.js_cross_check =
                                    classify_js_cross_check(true, Some(&other), &msg);
                            }
                            result
                        }
                    });
                }
            }
        }
    }
    results
}

#[test]
fn membership_requires_exact_version_and_complete_results() {
    let mut vs = json!({"resourceType":"ValueSet","expansion":{"total":2,"contains":[
        {"system":SYSTEM,"version":"1.0.0","code":"b"},
        {"system":SYSTEM,"version":"0.9.0","code":"a"}
    ]}});
    assert_eq!(membership(&vs, "1.0.0", "a"), Ok(false));
    assert_eq!(membership(&vs, "0.9.0", "a"), Ok(true));
    vs["expansion"]["total"] = json!(3);
    assert!(membership(&vs, "1.0.0", "a").is_err());
}
