//! Doc-hidden fuzz surfaces and in-process fuzz drivers for HTTP routing, REST search, and uploads.
use super::cache_control::header_cache_id;
use super::dispatch::bound_too_costly_threshold;
use super::negotiate::form_body_format;
use super::route::decoded;
use super::*;

#[doc(hidden)]
#[allow(dead_code)]
pub mod fuzz_surface {
    use super::*;

    pub fn exercise_http_edge(data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let selector = data[0];
        let payload_bytes = &data[1..];
        let text = String::from_utf8_lossy(payload_bytes);

        let method = match selector & 0x07 {
            0 => Method::GET,
            1 => Method::POST,
            2 => Method::PUT,
            3 => Method::DELETE,
            4 => Method::PATCH,
            5 => Method::HEAD,
            6 => Method::OPTIONS,
            _ => Method::TRACE,
        };
        let release = match (selector >> 3) & 0x03 {
            0 => Release::R3,
            1 => Release::R4,
            _ => Release::R5,
        };

        // 1. Routing & percent-decoding
        let _ = Route::parse(&method, &text, release);
        let _ = Route::parse(&method, &format!("/r4/{text}"), release);
        let _ = Route::parse(&method, &format!("/tx/r5/ValueSet/{text}/$expand"), release);
        let _ = decoded(&text);

        // 2. Query string, parameter-type checking, form body, and format negotiation
        let query = parse_query(&text);
        let _ = param_types::query_type_issue(&query);
        let body_fmt = form_body_format(payload_bytes);

        let mut headers = HeaderMap::new();
        if let Ok(hv) = HeaderValue::from_bytes(payload_bytes) {
            headers.append(header::ACCEPT, hv.clone());
            headers.append(header::CONTENT_TYPE, hv.clone());
            headers.append(header::ACCEPT_LANGUAGE, hv.clone());
            headers.append(CACHE_HEADER, hv.clone());
            headers.append("x-forwarded-for", hv);
        }
        // Also test multi-value headers by splitting on '\n' or '\0'
        for piece in payload_bytes.split(|&b| b == b'\n' || b == 0).take(8) {
            if let Ok(hv) = HeaderValue::from_bytes(piece) {
                headers.append(header::ACCEPT, hv.clone());
                headers.append(CACHE_HEADER, hv.clone());
                headers.append("x-forwarded-for", hv);
            }
        }
        let _ = negotiate_format(Some(&text), body_fmt.as_deref(), &headers);
        let _ = body_media_type(&method, &headers);
        let _ = header_cache_id(&headers, "check");

        // 3. client_ip with X-Forwarded-For
        let mut req = Request::builder()
            .method(method.clone())
            .uri("/r4/metadata")
            .body(())
            .unwrap();
        *req.headers_mut() = headers.clone();
        req.extensions_mut()
            .insert(serve::ClientIp(std::net::IpAddr::V4(
                std::net::Ipv4Addr::LOCALHOST,
            )));
        let (parts, ()) = req.into_parts();
        let _ = client_ip(&parts, true);
        let _ = client_ip(&parts, false);

        // 4. Operation parameter decoding, paging, cache-id, and threshold bounding
        let op = match (selector >> 5) & 0x07 {
            0 => "expand",
            1 => "validate-code",
            2 => "lookup",
            3 => "translate",
            4 => "subsumes",
            5 => "compare",
            6 => "cache-control",
            _ => "closure",
        };
        if let Ok(mut params_val) =
            decode_parameters(&query, &headers, Bytes::copy_from_slice(payload_bytes), op)
        {
            let _ = cache_id(&params_val, &headers);
            params::read_paging_as_fhirsmith(&mut params_val, release.is_legacy());
            bound_too_costly_threshold(&mut params_val, 5000);
            remove_transport_params(&mut params_val, true);
        }
        let _ = params::js_int(&text);

        // 5. Unrouted JSON/XML body checks & duplicate-property scanner
        let _ = unrouted_body_error(payload_bytes, &headers);
        let _ = unrouted_xml_body_error(payload_bytes, release);
        let _ = duplicates::check(
            payload_bytes,
            headers
                .get(header::ACCEPT_LANGUAGE)
                .and_then(|v| v.to_str().ok()),
        );

        // 6. Search form/JSON/XML body, LIKE, decodeURIComponent, version matching
        let _ = search::posted_search_parameters(Some(BodyKind::Form), payload_bytes, release, &[]);
        let _ = search::posted_search_parameters(Some(BodyKind::Json), payload_bytes, release, &[]);
        let _ = search::posted_search_parameters(Some(BodyKind::Xml), payload_bytes, release, &[]);
        let _ = search::grouped(&query);
        let _ = search::decode_uri_component(&text);
        let _ = search::parse_int(&text);
        let _ = search::is_integer(&text);
        let mid = text.floor_char_boundary(text.len() / 2);
        let (a, b) = text.split_at(mid);
        let _ = search::like(a, b);
        let _ = search::version_search_matches(a, Some(b), None);

        // 7. VCL query endpoint
        let _ = vcl::vcl_answer(&text);
    }
}

/// Doc-hidden in-process fuzz driver for HTTP REST search, uploads, and parameter-type checks.
pub(crate) fn rest_fuzz_http(catalog: &Arc<Catalog>, data: &[u8]) {
    if data.is_empty() {
        return;
    }
    let sel = data[0];
    let payload = &data[1..];
    let release = match sel & 0x03 {
        0 => Release::R3,
        1 => Release::R4,
        _ => Release::R5,
    };
    let kind = match (sel >> 2) & 0x03 {
        0 => "CodeSystem",
        1 => "ValueSet",
        _ => "ConceptMap",
    };
    let op = match (sel >> 4) & 0x07 {
        0 => "expand",
        1 => "validate-code",
        2 => "lookup",
        3 => "translate",
        4 => "subsumes",
        5 => "compare",
        6 => "batch-validate-code",
        _ => "closure",
    };
    let has_cache = (sel & 0x80) != 0;

    let text = String::from_utf8_lossy(payload);
    let get_query = parse_query(&text);
    let _ = param_types::query_type_issue(&get_query);

    let extra = if (sel & 0x40) != 0 {
        vec![json!({
            "resourceType": kind,
            "id": "fuzz-extra",
            "url": format!("http://fuzz.test/extra/{kind}"),
            "version": "1.0.0",
            "name": "FuzzExtra",
            "title": "Request Extra Resource",
            "status": "active",
            "content": "complete"
        })]
    } else {
        vec![]
    };
    let view = catalog.view(extra, &json!({}));
    let base_url = format!("http://tx.fuzz{}", release.endpoint());
    let path = format!("{}/{kind}", release.endpoint());

    // 1. GET REST search execution over the real Catalog (CodeSystem / ValueSet / ConceptMap)
    let get_params = search::grouped(&get_query);
    if let Ok(chunked) = search::search_body(&view, kind, &path, &get_params, &base_url, release) {
        let _ = chunked.into_vec();
    }

    // 2. POST /_search bodies (Form, JSON, XML) + executing the resulting search
    for body_kind in [BodyKind::Form, BodyKind::Json, BodyKind::Xml] {
        if let Ok(post_params) =
            search::posted_search_parameters(Some(body_kind), payload, release, &[])
            && let Ok(chunked) =
                search::search_body(&view, kind, &path, &post_params, &base_url, release)
        {
            let _ = chunked.into_vec();
        }
    }

    // 3. Direct search helper edge cases
    let _ = search::grouped(&get_query);
    let _ = search::decode_uri_component(&text);
    let _ = search::parse_int(&text);
    let _ = search::is_integer(&text);
    let mid = text.floor_char_boundary(text.len() / 2);
    let (a, b) = text.split_at(mid);
    let _ = search::like(a, b);
    let _ = search::version_search_matches(a, Some(b), None);

    // 4. Direct Catalog REST helpers
    let _ = view.rest_read_identity(kind, &text);
    let _ = view.rest_text_candidates(kind, &text);
    let _ = view.rest_hits(kind, has_cache, (!text.is_empty()).then_some(text.as_ref()));
    let _ = fhirsmith_next::id_order()(a, b);

    // 5. Uploads fast path & fallback path + param_types on Parameters JSON
    let mut headers = HeaderMap::new();
    if has_cache {
        headers.insert(CACHE_HEADER, HeaderValue::from_static("fuzz-session"));
    }
    let bytes = Bytes::copy_from_slice(payload);
    match uploads::prepare_fast(catalog, &bytes, has_cache) {
        Ok(prepared) => {
            if let Ok((mut val, mut uploaded)) =
                uploads::decode_prepared(prepared, &get_query, &headers, op)
            {
                let _ = uploads::refuse_special_code_systems(
                    catalog,
                    &val,
                    &uploaded,
                    op == "batch-validate-code",
                );
                let mut supplied: Vec<Arc<Indexed>> = Vec::new();
                let _ = uploads::build_lazy_extra(
                    catalog,
                    &mut val,
                    &uploaded,
                    &mut supplied,
                    true,
                    true,
                );
                uploads::index_read(catalog, &mut val, &uploaded, &mut supplied);
                uploads::restore(&mut val, &uploaded.known);
                uploaded.resolve_fresh();
                let _ = param_types::parameter_type_issue(&val);
                let _ = param_types::parameter_type_issue_with_skipped(&val, &[0, 2]);
            }
        }
        Err(uploads::PrepareError::Fallback) => {
            if fhirsmith_next::json_deep::too_deep(payload).is_none() {
                let scan_uploads = duplicates::check(payload, None).unwrap_or_default();
                if let Ok((mut val, uploaded)) =
                    uploads::decode(catalog, &get_query, &headers, bytes, op, &scan_uploads)
                {
                    let _ = uploads::refuse_special_code_systems(
                        catalog,
                        &val,
                        &uploaded,
                        op == "batch-validate-code",
                    );
                    let mut supplied: Vec<Arc<Indexed>> = Vec::new();
                    uploads::index_read(catalog, &mut val, &uploaded, &mut supplied);
                    uploads::restore(&mut val, &uploaded.known);
                    let _ = param_types::parameter_type_issue(&val);
                }
            }
        }
        Err(uploads::PrepareError::TooDeep(_)) => {}
    }
}
