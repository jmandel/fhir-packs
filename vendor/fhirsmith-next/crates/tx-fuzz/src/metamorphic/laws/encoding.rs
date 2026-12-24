//! Invariant 7: GET / POST JSON / POST Form / POST XML Encoding Equivalence runner.

use std::sync::Arc;

use fhirsmith_next::vcl;
use fhirsmith_next::xml::to_xml;
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::comparator::truncate_chars;
use crate::types::{FuzzCase, FuzzCorpus};
use crate::xml_cmp::{ContentTypeFamily, content_type_family, release_from_str};

use super::super::client::{MetaClient, parse_json_body};
use super::super::fixtures::{
    ACT_CODE, ADMIN_GENDER, ADMIN_GENDER_VS, ICD11_MMS, LOINC, OBS_STATUS_VS, RXNORM, SCT, UCUM,
    UCUM_COMMON_VS,
};
use super::super::{InvariantKind, MetaCheckResult, classify_js_cross_check};
use super::pure::{
    EncParam, compare_four_encodings, enc_params_to_fhir_parameters, encode_form_query,
    validate_and_convert_fhir_xml,
};

#[derive(Clone, Debug)]
struct EncodingEquivCase {
    id: String,
    subkind: String,
    release: String,
    path: String,
    params: Vec<EncParam>,
}

fn build_encoding_equiv_cases(releases: &[String], corpus: &FuzzCorpus) -> Vec<EncodingEquivCase> {
    let mut cases = Vec::new();
    let has_sct = corpus.by_system.contains_key(SCT);
    let has_loinc = corpus.by_system.contains_key(LOINC);
    let has_rxnorm = corpus.by_system.contains_key(RXNORM);
    let has_icd11 = corpus.by_system.contains_key(ICD11_MMS);

    let loinc_code = corpus
        .by_system
        .get(LOINC)
        .and_then(|v| v.first())
        .and_then(|ed| ed.active_codes.first())
        .map(|(c, _)| c.clone())
        .unwrap_or_else(|| "29463-7".to_string());
    let rxnorm_code = corpus
        .by_system
        .get(RXNORM)
        .and_then(|v| v.first())
        .and_then(|ed| ed.active_codes.first())
        .map(|(c, _)| c.clone());
    let icd11_code = corpus
        .by_system
        .get(ICD11_MMS)
        .and_then(|v| v.first())
        .and_then(|ed| ed.active_codes.first())
        .map(|(c, _)| c.clone());

    let vcl_gender = vcl::implicit_url(&format!("({ADMIN_GENDER})(male;female)"));

    for rel in releases {
        // 1. CodeSystem/$lookup
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-lookup-gender"),
            subkind: "lookup_core".to_string(),
            release: rel.clone(),
            path: "/CodeSystem/$lookup".to_string(),
            params: vec![
                EncParam::uri("system", ADMIN_GENDER),
                EncParam::code("code", "male"),
            ],
        });
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-lookup-ucum"),
            subkind: "lookup_ucum".to_string(),
            release: rel.clone(),
            path: "/CodeSystem/$lookup".to_string(),
            params: vec![
                EncParam::uri("system", UCUM),
                EncParam::code("code", "kg/m2"),
            ],
        });
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-lookup-bcp47"),
            subkind: "lookup_bcp47".to_string(),
            release: rel.clone(),
            path: "/CodeSystem/$lookup".to_string(),
            params: vec![
                EncParam::uri("system", "urn:ietf:bcp:47"),
                EncParam::code("code", "en-US"),
            ],
        });
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-lookup-actcode-props"),
            subkind: "lookup_repeated_property".to_string(),
            release: rel.clone(),
            path: "/CodeSystem/$lookup".to_string(),
            params: vec![
                EncParam::uri("system", ACT_CODE),
                EncParam::code("code", "AMB"),
                EncParam::code("property", "display"),
                EncParam::code("property", "parent"),
            ],
        });
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-lookup-error-unknown"),
            subkind: "lookup_error".to_string(),
            release: rel.clone(),
            path: "/CodeSystem/$lookup".to_string(),
            params: vec![
                EncParam::uri("system", ADMIN_GENDER),
                EncParam::code("code", "no-such-code"),
            ],
        });

        // 2. CodeSystem/$validate-code
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-cs-validate-valid"),
            subkind: "cs_validate_valid".to_string(),
            release: rel.clone(),
            path: "/CodeSystem/$validate-code".to_string(),
            params: vec![
                EncParam::uri("url", ADMIN_GENDER),
                EncParam::code("code", "female"),
                EncParam::str_("display", "Female"),
            ],
        });
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-cs-validate-wrong-display"),
            subkind: "cs_validate_wrong_display".to_string(),
            release: rel.clone(),
            path: "/CodeSystem/$validate-code".to_string(),
            params: vec![
                EncParam::uri("url", ADMIN_GENDER),
                EncParam::code("code", "female"),
                EncParam::str_("display", "Incorrect Display"),
                EncParam::bool_("lenient-display-validation", false),
            ],
        });
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-cs-validate-ucum-special"),
            subkind: "cs_validate_special_chars".to_string(),
            release: rel.clone(),
            path: "/CodeSystem/$validate-code".to_string(),
            params: vec![
                EncParam::uri("url", UCUM),
                EncParam::code("code", "10*3/uL"),
            ],
        });

        // 3. ValueSet/$validate-code
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-vs-validate-valid"),
            subkind: "vs_validate_valid".to_string(),
            release: rel.clone(),
            path: "/ValueSet/$validate-code".to_string(),
            params: vec![
                EncParam::uri("url", ADMIN_GENDER_VS),
                EncParam::uri("system", ADMIN_GENDER),
                EncParam::code("code", "male"),
                EncParam::str_("display", "Male"),
            ],
        });
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-vs-validate-invalid"),
            subkind: "vs_validate_invalid".to_string(),
            release: rel.clone(),
            path: "/ValueSet/$validate-code".to_string(),
            params: vec![
                EncParam::uri("url", ADMIN_GENDER_VS),
                EncParam::uri("system", ADMIN_GENDER),
                EncParam::code("code", "bogus"),
            ],
        });
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-vs-validate-vcl"),
            subkind: "vs_validate_vcl".to_string(),
            release: rel.clone(),
            path: "/ValueSet/$validate-code".to_string(),
            params: vec![
                EncParam::uri("url", &vcl_gender),
                EncParam::uri("system", ADMIN_GENDER),
                EncParam::code("code", "female"),
            ],
        });
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-vs-validate-unknown-vs"),
            subkind: "vs_validate_error".to_string(),
            release: rel.clone(),
            path: "/ValueSet/$validate-code".to_string(),
            params: vec![
                EncParam::uri("url", "http://example.org/fhir/ValueSet/does-not-exist"),
                EncParam::uri("system", ADMIN_GENDER),
                EncParam::code("code", "male"),
            ],
        });

        // 4. ValueSet/$expand
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-expand-gender"),
            subkind: "expand_core".to_string(),
            release: rel.clone(),
            path: "/ValueSet/$expand".to_string(),
            params: vec![
                EncParam::uri("url", ADMIN_GENDER_VS),
                EncParam::bool_("includeDesignations", true),
            ],
        });
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-expand-ucum-paged"),
            subkind: "expand_paged".to_string(),
            release: rel.clone(),
            path: "/ValueSet/$expand".to_string(),
            params: vec![
                EncParam::uri("url", UCUM_COMMON_VS),
                EncParam::int_("offset", 2),
                EncParam::int_("count", 5),
                EncParam::bool_("activeOnly", true),
            ],
        });
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-expand-obs-filter"),
            subkind: "expand_filter".to_string(),
            release: rel.clone(),
            path: "/ValueSet/$expand".to_string(),
            params: vec![
                EncParam::uri("url", OBS_STATUS_VS),
                EncParam::str_("filter", "fin"),
            ],
        });
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-expand-vcl"),
            subkind: "expand_vcl".to_string(),
            release: rel.clone(),
            path: "/ValueSet/$expand".to_string(),
            params: vec![EncParam::uri("url", &vcl_gender)],
        });

        // 5. CodeSystem/$subsumes
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-subsumes-actcode"),
            subkind: "subsumes_tho".to_string(),
            release: rel.clone(),
            path: "/CodeSystem/$subsumes".to_string(),
            params: vec![
                EncParam::uri("system", ACT_CODE),
                EncParam::code("codeA", "_ActEncounterCode"),
                EncParam::code("codeB", "AMB"),
            ],
        });

        // 5b. ConceptMap/$translate
        cases.push(EncodingEquivCase {
            id: format!("enc-{rel}-translate-cm101"),
            subkind: "translate_core_cm".to_string(),
            release: rel.clone(),
            path: "/ConceptMap/$translate".to_string(),
            params: vec![
                EncParam::uri("url", "http://hl7.org/fhir/ConceptMap/101"),
                EncParam::uri("system", "http://hl7.org/fhir/address-use"),
                EncParam::code("code", "home"),
            ],
        });

        // 6. Real edition encodings (SNOMED, LOINC, RxNorm, ICD-11)
        if has_sct {
            cases.push(EncodingEquivCase {
                id: format!("enc-{rel}-lookup-sct"),
                subkind: "lookup_snomed".to_string(),
                release: rel.clone(),
                path: "/CodeSystem/$lookup".to_string(),
                params: vec![
                    EncParam::uri("system", SCT),
                    EncParam::code("code", "73211009"),
                    EncParam::code("displayLanguage", "en"),
                ],
            });
            cases.push(EncodingEquivCase {
                id: format!("enc-{rel}-subsumes-sct"),
                subkind: "subsumes_snomed".to_string(),
                release: rel.clone(),
                path: "/CodeSystem/$subsumes".to_string(),
                params: vec![
                    EncParam::uri("system", SCT),
                    EncParam::code("codeA", "73211009"),
                    EncParam::code("codeB", "44054006"),
                ],
            });
        }
        if has_loinc {
            cases.push(EncodingEquivCase {
                id: format!("enc-{rel}-lookup-loinc"),
                subkind: "lookup_loinc".to_string(),
                release: rel.clone(),
                path: "/CodeSystem/$lookup".to_string(),
                params: vec![
                    EncParam::uri("system", LOINC),
                    EncParam::code("code", &loinc_code),
                ],
            });
        }
        if has_rxnorm && let Some(ref code) = rxnorm_code {
            cases.push(EncodingEquivCase {
                id: format!("enc-{rel}-cs-validate-rxnorm"),
                subkind: "cs_validate_rxnorm".to_string(),
                release: rel.clone(),
                path: "/CodeSystem/$validate-code".to_string(),
                params: vec![EncParam::uri("url", RXNORM), EncParam::code("code", code)],
            });
        }
        if has_icd11 && let Some(ref code) = icd11_code {
            cases.push(EncodingEquivCase {
                id: format!("enc-{rel}-lookup-icd11"),
                subkind: "lookup_icd11".to_string(),
                release: rel.clone(),
                path: "/CodeSystem/$lookup".to_string(),
                params: vec![
                    EncParam::uri("system", ICD11_MMS),
                    EncParam::code("code", code),
                ],
            });
        }
    }

    cases
}

async fn run_one_encoding_equiv_on_server(
    client: &MetaClient,
    base_url: &str,
    case: &EncodingEquivCase,
) -> Result<(), (String, Value)> {
    let fhir_rel = release_from_str(&case.release);
    let qs = encode_form_query(&case.params);
    let params_json = enc_params_to_fhir_parameters(&case.params);
    let xml_body = to_xml(&params_json, fhir_rel).map_err(|e| {
        (
            format!("request to_xml failed: {e}"),
            json!({ "params": params_json }),
        )
    })?;

    // 1. GET
    let get_path = if qs.is_empty() {
        case.path.clone()
    } else {
        format!("{}?{qs}", case.path)
    };
    let req_get = FuzzCase::get(
        &case.id,
        "metamorphic",
        &case.subkind,
        &case.release,
        get_path,
    )
    .with_header("Accept", "application/fhir+json");

    // 2. POST JSON
    let req_json = FuzzCase::post(
        &case.id,
        "metamorphic",
        &case.subkind,
        &case.release,
        &case.path,
        params_json,
    )
    .with_header("Content-Type", "application/fhir+json")
    .with_header("Accept", "application/fhir+json");

    // 3. POST application/x-www-form-urlencoded
    let mut req_form = FuzzCase::get(
        &case.id,
        "metamorphic",
        &case.subkind,
        &case.release,
        &case.path,
    )
    .with_header("Content-Type", "application/x-www-form-urlencoded")
    .with_header("Accept", "application/fhir+json");
    req_form.method = "POST".to_string();
    req_form.raw_body = Some(qs);

    // 4. POST XML
    let mut req_xml = FuzzCase::get(
        &case.id,
        "metamorphic",
        &case.subkind,
        &case.release,
        &case.path,
    )
    .with_header("Content-Type", "application/fhir+xml")
    .with_header("Accept", "application/fhir+xml");
    req_xml.method = "POST".to_string();
    req_xml.raw_body = Some(xml_body);

    let (r_get, r_json, r_form, r_xml) = tokio::join!(
        client.send(base_url, &req_get),
        client.send(base_url, &req_json),
        client.send(base_url, &req_form),
        client.send(base_url, &req_xml),
    );

    for (label, resp) in [
        ("GET", &r_get),
        ("POST_JSON", &r_json),
        ("POST_FORM", &r_form),
        ("POST_XML", &r_xml),
    ] {
        if let Some(ref e) = resp.transport_error {
            return Err((format!("{label} transport error: {e}"), json!({})));
        }
    }

    // Verify response Content-Type families
    for (label, resp, want_xml) in [
        ("GET", &r_get, false),
        ("POST_JSON", &r_json, false),
        ("POST_FORM", &r_form, false),
        ("POST_XML", &r_xml, true),
    ] {
        let ct = resp
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.as_str())
            .unwrap_or("");
        let expected = if want_xml {
            ContentTypeFamily::Xml
        } else {
            ContentTypeFamily::Json
        };
        if content_type_family(ct) != expected {
            return Err((
                format!("{label} returned unexpected Content-Type '{ct}'"),
                json!({
                    "encoding": label,
                    "status": resp.status,
                    "ct": ct,
                    "body": truncate_chars(&resp.raw_body, 300),
                }),
            ));
        }
    }

    let v_get = parse_json_body(&r_get).map_err(|e| {
        (
            format!("GET invalid JSON: {e}"),
            json!({ "status": r_get.status }),
        )
    })?;
    let v_json = parse_json_body(&r_json).map_err(|e| {
        (
            format!("POST_JSON invalid JSON: {e}"),
            json!({ "status": r_json.status }),
        )
    })?;
    let v_form = parse_json_body(&r_form).map_err(|e| {
        (
            format!("POST_FORM invalid JSON: {e}"),
            json!({ "status": r_form.status }),
        )
    })?;
    let v_xml = validate_and_convert_fhir_xml(&r_xml.raw_body, fhir_rel).map_err(|e| {
        (
            format!("POST_XML invalid FHIR XML: {e}"),
            json!({
                "status": r_xml.status,
                "xml_snippet": truncate_chars(&r_xml.raw_body, 500),
            }),
        )
    })?;

    compare_four_encodings(
        [r_get.status, r_json.status, r_form.status, r_xml.status],
        [&v_get, &v_json, &v_form, &v_xml],
    )
}

async fn run_search_encoding_equiv_on_server(
    client: &MetaClient,
    base_url: &str,
    release: &str,
    resource_type: &str,
    params: &[EncParam],
) -> Result<(), (String, Value)> {
    let fhir_rel = release_from_str(release);
    let qs = encode_form_query(params);

    let get_json = FuzzCase::get(
        "enc-search",
        "metamorphic",
        "search_encoding",
        release,
        format!("/{resource_type}?{qs}"),
    )
    .with_header("Accept", "application/fhir+json");

    let mut post_form_json = FuzzCase::get(
        "enc-search",
        "metamorphic",
        "search_encoding",
        release,
        format!("/{resource_type}/_search"),
    )
    .with_header("Content-Type", "application/x-www-form-urlencoded")
    .with_header("Accept", "application/fhir+json");
    post_form_json.method = "POST".to_string();
    post_form_json.raw_body = Some(qs.clone());

    let get_xml = FuzzCase::get(
        "enc-search",
        "metamorphic",
        "search_encoding",
        release,
        format!("/{resource_type}?{qs}"),
    )
    .with_header("Accept", "application/fhir+xml");

    let mut post_form_xml = FuzzCase::get(
        "enc-search",
        "metamorphic",
        "search_encoding",
        release,
        format!("/{resource_type}/_search"),
    )
    .with_header("Content-Type", "application/x-www-form-urlencoded")
    .with_header("Accept", "application/fhir+xml");
    post_form_xml.method = "POST".to_string();
    post_form_xml.raw_body = Some(qs);

    let (r_gj, r_pj, r_gx, r_px) = tokio::join!(
        client.send(base_url, &get_json),
        client.send(base_url, &post_form_json),
        client.send(base_url, &get_xml),
        client.send(base_url, &post_form_xml),
    );
    let v_gj = parse_json_body(&r_gj).map_err(|e| (format!("search GET JSON: {e}"), json!({})))?;
    let v_pj =
        parse_json_body(&r_pj).map_err(|e| (format!("search POST form JSON: {e}"), json!({})))?;
    let v_gx = validate_and_convert_fhir_xml(&r_gx.raw_body, fhir_rel)
        .map_err(|e| (format!("search GET XML: {e}"), json!({})))?;
    let v_px = validate_and_convert_fhir_xml(&r_px.raw_body, fhir_rel)
        .map_err(|e| (format!("search POST form XML: {e}"), json!({})))?;

    // Strip self-link URL differences between `/CodeSystem?...` and `/CodeSystem/_search?...`
    let strip_links = |mut v: Value| -> Value {
        if let Some(obj) = v.as_object_mut() {
            obj.remove("link");
        }
        v
    };
    let (v_gj, v_pj, v_gx, v_px) = (
        strip_links(v_gj),
        strip_links(v_pj),
        strip_links(v_gx),
        strip_links(v_px),
    );
    compare_four_encodings(
        [r_gj.status, r_pj.status, r_gx.status, r_px.status],
        [&v_gj, &v_pj, &v_gx, &v_px],
    )
}

pub(in crate::metamorphic) async fn run_encoding_equivalence(
    client: &MetaClient,
    releases: &[String],
    corpus: &FuzzCorpus,
) -> Vec<MetaCheckResult> {
    let cases = build_encoding_equiv_cases(releases, corpus);
    let sem = Arc::new(Semaphore::new(client.cfg.concurrency.max(1)));
    let mut join_set = JoinSet::new();

    for case in cases {
        let sem = sem.clone();
        let client = client.clone();
        join_set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok()?;
            let rust_url = client.cfg.rust_release_url(&case.release);
            let js_url = client.cfg.js_release_url(&case.release);
            match run_one_encoding_equiv_on_server(&client, &rust_url, &case).await {
                Ok(()) => Some(MetaCheckResult::pass(
                    case.id,
                    InvariantKind::EncodingEquivalence,
                    case.subkind,
                    case.release,
                )),
                Err((msg, details)) => {
                    let js_res = if let Some(ref ju) = js_url {
                        Some(run_one_encoding_equiv_on_server(&client, ju, &case).await)
                    } else {
                        None
                    };
                    let mut r = MetaCheckResult::fail(
                        case.id,
                        InvariantKind::EncodingEquivalence,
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

    // Also verify GET vs POST `_search` (JSON & XML) for CodeSystem and ValueSet across all releases
    for rel in releases {
        for (rt, subkind, params) in [
            (
                "CodeSystem",
                "search_cs_by_url",
                vec![EncParam::uri("url", ADMIN_GENDER)],
            ),
            (
                "ValueSet",
                "search_vs_by_url",
                vec![EncParam::uri("url", ADMIN_GENDER_VS)],
            ),
        ] {
            let sem = sem.clone();
            let client = client.clone();
            let rel_s = rel.clone();
            let cid = format!("enc-{rel_s}-{subkind}");
            join_set.spawn(async move {
                let _permit = sem.acquire_owned().await.ok()?;
                let rust_url = client.cfg.rust_release_url(&rel_s);
                let js_url = client.cfg.js_release_url(&rel_s);
                match run_search_encoding_equiv_on_server(&client, &rust_url, &rel_s, rt, &params)
                    .await
                {
                    Ok(()) => Some(MetaCheckResult::pass(
                        cid,
                        InvariantKind::EncodingEquivalence,
                        subkind,
                        rel_s,
                    )),
                    Err((msg, details)) => {
                        let js_res = if let Some(ref ju) = js_url {
                            Some(
                                run_search_encoding_equiv_on_server(
                                    &client, ju, &rel_s, rt, &params,
                                )
                                .await,
                            )
                        } else {
                            None
                        };
                        let mut r = MetaCheckResult::fail(
                            cid,
                            InvariantKind::EncodingEquivalence,
                            subkind,
                            rel_s,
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
    }

    let mut results = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok(Some(item)) = res {
            results.push(item);
        }
    }
    results
}
