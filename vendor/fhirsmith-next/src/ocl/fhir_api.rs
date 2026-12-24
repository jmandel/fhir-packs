use super::mapping::{
    encode_path_segment, encode_query_component, extract_fhir_candidates, find_bundle_next,
    is_code_not_found_outcome, ocl_concept_to_fact, parse_fhir_lookup_parameters,
    parse_fhir_validate_parameters, pick_best_candidate,
};
use super::{
    ApiMode, ExpandKey, FhirFetch, OclCodeSystem, OclRemoteCs, OclValidateOutcome, SharedState,
    ValidateKey, outbound_err_to_tx,
};
use crate::TxError;
use crate::fact::{Fact, Text};
use crate::indexed::Indexed;
use crate::outbound::lock_unpoison;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;

fn expansion_approx_bytes(val: &Option<Value>) -> usize {
    match val {
        Some(v) => crate::packed::value_bytes(v).saturating_add(128),
        None => 64,
    }
}

impl SharedState {
    /// Fetch paginated FHIR resources (`GET /{kind}?_count={page_size}`).
    /// Returns `Ok(None)` if the endpoint returns 404/405/non-FHIR (allowing REST fallback).
    pub(super) async fn discover_fhir_resources(
        &self,
        server_idx: usize,
        kind: &str,
    ) -> Result<Option<Vec<Value>>, TxError> {
        let srv = &self.servers[server_idx];
        let mut next_url = Some(format!("{}/{kind}?_count={}", srv.base_url, self.page_size));
        let mut out = Vec::new();
        let mut pages = 0usize;

        while let Some(url) = next_url.take() {
            if pages >= self.max_pages {
                break;
            }
            let ans = self
                .send_request(server_idx, &url, None, true)
                .await
                .map_err(outbound_err_to_tx)?;

            if matches!(ans.status, 404 | 405 | 501) {
                if pages == 0 {
                    return Ok(None);
                }
                break;
            }
            if ans.status >= 400 {
                return Err(Self::map_http_error(
                    &srv.base_url,
                    ans.status,
                    ans.json.as_ref(),
                ));
            }
            let Some(body) = ans.json else {
                if pages == 0 {
                    return Ok(None);
                }
                break;
            };
            pages += 1;
            match body["resourceType"].as_str() {
                Some("Bundle") => {
                    for entry in body["entry"].as_array().into_iter().flatten() {
                        if let Some(res) = entry.get("resource")
                            && res["resourceType"].as_str() == Some(kind)
                        {
                            out.push(res.clone());
                        }
                    }
                    if let Some(link) = find_bundle_next(&body) {
                        next_url = self.resolve_same_origin_path(server_idx, link);
                    }
                }
                Some(rt) if rt == kind => {
                    out.push(body);
                }
                _ => {
                    if pages == 1 {
                        return Ok(None);
                    }
                    break;
                }
            }
        }
        Ok(Some(out))
    }

    async fn fetch_fhir_candidate(
        &self,
        server_idx: usize,
        kind: &str,
        url: &str,
        version: Option<&str>,
    ) -> Result<FhirFetch<Value>, TxError> {
        let srv = &self.servers[server_idx];
        let mut req_url = format!(
            "{}/{kind}?url={}",
            srv.base_url,
            encode_query_component(url)
        );
        if let Some(v) = version {
            req_url.push_str("&version=");
            req_url.push_str(&encode_query_component(v));
        }

        let ans = self
            .send_request(server_idx, &req_url, None, true)
            .await
            .map_err(outbound_err_to_tx)?;

        if matches!(ans.status, 404 | 405 | 501) {
            return Ok(FhirFetch::NotFhir);
        }
        if ans.status >= 400 {
            return Err(Self::map_http_error(
                &srv.base_url,
                ans.status,
                ans.json.as_ref(),
            ));
        }
        let Some(body) = ans.json else {
            return Ok(FhirFetch::NotFhir);
        };
        let rt = body["resourceType"].as_str();
        if rt != Some("Bundle") && rt != Some(kind) {
            return Ok(FhirFetch::NotFhir);
        }

        let allowed = if kind == "CodeSystem" {
            &srv.sources
        } else {
            &srv.collections
        };
        let candidates = extract_fhir_candidates(&body, kind);
        match pick_best_candidate(candidates, url, version)
            .filter(|res| Self::resource_matches_filter(srv, allowed, res))
        {
            Some(chosen) => Ok(FhirFetch::Found(chosen)),
            None => Ok(FhirFetch::EmptyFhir),
        }
    }

    pub(super) async fn fetch_fhir_code_system(
        &self,
        server_idx: usize,
        url: &str,
        version: Option<&str>,
    ) -> Result<FhirFetch<OclCodeSystem>, TxError> {
        let mut cs = match self
            .fetch_fhir_candidate(server_idx, "CodeSystem", url, version)
            .await?
        {
            FhirFetch::Found(cs) => cs,
            FhirFetch::EmptyFhir => return Ok(FhirFetch::EmptyFhir),
            FhirFetch::NotFhir => return Ok(FhirFetch::NotFhir),
        };

        let has_concepts = cs["concept"].as_array().is_some_and(|arr| !arr.is_empty());
        let content = cs["content"].as_str().unwrap_or("");
        let resolved_ver = cs["version"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        if has_concepts || matches!(content, "complete" | "fragment") {
            if content.is_empty() && has_concepts {
                cs["content"] = Value::String("complete".into());
            }
            return Ok(FhirFetch::Found(OclCodeSystem::Indexed(Arc::new(
                Indexed::new(cs),
            ))));
        }

        // Metadata-only FHIR CodeSystem (`content: "not-present"`): back it with remote
        // `$lookup` / `$validate-code` operations on this OCL FHIR server.
        let meta = Arc::new(Indexed::new(cs));
        Ok(FhirFetch::Found(OclCodeSystem::Remote {
            meta,
            handle: OclRemoteCs {
                server_idx,
                system: url.to_owned(),
                version: resolved_ver.or_else(|| version.map(str::to_owned)),
                concepts_url: None,
            },
        }))
    }

    pub(super) async fn fetch_fhir_value_set(
        &self,
        server_idx: usize,
        url: &str,
        version: Option<&str>,
    ) -> Result<FhirFetch<Value>, TxError> {
        let mut vs = match self
            .fetch_fhir_candidate(server_idx, "ValueSet", url, version)
            .await?
        {
            FhirFetch::Found(vs) => vs,
            FhirFetch::EmptyFhir => return Ok(FhirFetch::EmptyFhir),
            FhirFetch::NotFhir => return Ok(FhirFetch::NotFhir),
        };

        let has_compose = vs
            .get("compose")
            .and_then(|c| c.get("include"))
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        let has_expansion = vs
            .get("expansion")
            .and_then(|e| e.get("contains"))
            .and_then(Value::as_array)
            .is_some();

        // If the FHIR /ValueSet listing returned a metadata stub without compose/expansion,
        // expand it once from OCL's /ValueSet/$expand and keep the expansion on the ValueSet.
        if !has_compose && !has_expansion {
            let ver_owned = vs["version"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| version.map(str::to_owned));
            if let Some(expanded) = self
                .fetch_fhir_expand(server_idx, url, ver_owned.as_deref(), None, None, None)
                .await?
                && let Some(exp) = expanded.get("expansion")
            {
                vs["expansion"] = exp.clone();
            }
        }

        Ok(FhirFetch::Found(vs))
    }

    async fn fetch_fhir_expand(
        &self,
        server_idx: usize,
        url: &str,
        version: Option<&str>,
        filter: Option<&str>,
        offset: Option<usize>,
        count: Option<usize>,
    ) -> Result<Option<Value>, TxError> {
        let srv = &self.servers[server_idx];
        let mut req_url = format!(
            "{}/ValueSet/$expand?url={}",
            srv.base_url,
            encode_query_component(url)
        );
        if let Some(v) = version {
            req_url.push_str("&version=");
            req_url.push_str(&encode_query_component(v));
        }
        if let Some(f) = filter {
            req_url.push_str("&filter=");
            req_url.push_str(&encode_query_component(f));
        }
        if let Some(o) = offset {
            req_url.push_str(&format!("&offset={o}"));
        }
        if let Some(c) = count {
            req_url.push_str(&format!("&count={c}"));
        }

        let ans = self
            .send_request(server_idx, &req_url, None, true)
            .await
            .map_err(outbound_err_to_tx)?;

        if matches!(ans.status, 404 | 405 | 501) {
            return Ok(None);
        }
        if ans.status >= 400 {
            return Err(Self::map_http_error(
                &srv.base_url,
                ans.status,
                ans.json.as_ref(),
            ));
        }
        let Some(body) = ans.json else {
            return Ok(None);
        };
        if body["resourceType"].as_str() == Some("ValueSet") {
            Ok(Some(body))
        } else {
            Ok(None)
        }
    }

    pub(super) async fn remote_expand_value_set(
        &self,
        url: &str,
        version: Option<&str>,
        filter: Option<&str>,
        offset: Option<usize>,
        count: Option<usize>,
    ) -> Result<Option<Value>, TxError> {
        let cache_key = ExpandKey {
            url: url.to_owned(),
            version: version.map(str::to_owned),
            filter: filter.map(str::to_owned),
            offset,
            count,
        };
        self.sf_expansions
            .run(
                cache_key.clone(),
                || {
                    lock_unpoison(&self.expansions)
                        .get(&cache_key)
                        .cloned()
                        .map(Ok)
                },
                || {
                    let cache_key = cache_key.clone();
                    let url_owned = url.to_owned();
                    let ver_owned = version.map(str::to_owned);
                    let filter_owned = filter.map(str::to_owned);
                    let start_gen = self.cache_gen.load(Ordering::Acquire);
                    async move {
                        for idx in 0..self.servers.len() {
                            if matches!(self.servers[idx].api_mode, ApiMode::Auto | ApiMode::Fhir)
                                && let Some(expanded) = self
                                    .fetch_fhir_expand(
                                        idx,
                                        &url_owned,
                                        ver_owned.as_deref(),
                                        filter_owned.as_deref(),
                                        offset,
                                        count,
                                    )
                                    .await?
                            {
                                let entry = Some(expanded.clone());
                                let bytes = expansion_approx_bytes(&entry);
                                self.cache_insert_if_current(
                                    &self.expansions,
                                    start_gen,
                                    cache_key,
                                    entry,
                                    self.cache_ttl,
                                    bytes,
                                );
                                return Ok(Some(expanded));
                            }
                        }

                        self.cache_insert_if_current(
                            &self.expansions,
                            start_gen,
                            cache_key,
                            None,
                            self.retry_ttl,
                            expansion_approx_bytes(&None),
                        );
                        Ok(None)
                    }
                },
            )
            .await
    }

    // ── Remote CodeSystem $lookup & $validate-code ──

    pub(super) async fn lookup_remote_code(
        &self,
        handle: &OclRemoteCs,
        code: &str,
    ) -> Result<Option<Fact>, TxError> {
        let cache_key = (
            handle.server_idx,
            handle.system.clone(),
            handle.version.clone(),
            code.to_owned(),
        );
        self.sf_concepts
            .run(
                cache_key.clone(),
                || {
                    lock_unpoison(&self.concepts)
                        .get(&cache_key)
                        .cloned()
                        .map(Ok)
                },
                || {
                    let cache_key = cache_key.clone();
                    let handle = handle.clone();
                    let code_owned = code.to_owned();
                    let start_gen = self.cache_gen.load(Ordering::Acquire);
                    async move {
                        let code = code_owned.as_str();
                        let srv = &self.servers[handle.server_idx];

                        // If this is an OCL REST source handle with a concepts_url, fetch single concept directly,
                        // trying lowercase/uppercase case variants on 404 (matching `tx/ocl/cs-ocl.cjs:1442`).
                        if let Some(concepts_url) = handle.concepts_url.as_deref() {
                            let trimmed = concepts_url.trim_end_matches('/');
                            let mut candidates = vec![code.to_owned()];
                            let lower = code.to_lowercase();
                            if lower != code {
                                candidates.push(lower);
                            }
                            let upper = code.to_uppercase();
                            if upper != code && !candidates.contains(&upper) {
                                candidates.push(upper);
                            }
                            for cand in candidates {
                                let req_url = format!("{trimmed}/{}/", encode_path_segment(&cand));
                                let ans = self
                                    .send_request(handle.server_idx, &req_url, None, false)
                                    .await
                                    .map_err(outbound_err_to_tx)?;
                                if ans.status == 404 {
                                    continue;
                                }
                                if ans.status >= 400 {
                                    return Err(Self::map_http_error(
                                        &srv.base_url,
                                        ans.status,
                                        ans.json.as_ref(),
                                    ));
                                }
                                let fact = ans.json.as_ref().and_then(ocl_concept_to_fact);
                                if fact.is_some() {
                                    self.cache_insert_if_current(
                                        &self.concepts,
                                        start_gen,
                                        cache_key,
                                        fact.clone(),
                                        self.cache_ttl,
                                        0,
                                    );
                                    return Ok(fact);
                                }
                            }
                            self.cache_insert_if_current(
                                &self.concepts,
                                start_gen,
                                cache_key,
                                None,
                                self.retry_ttl,
                                0,
                            );
                            return Ok(None);
                        }

                        // OCL FHIR API: GET /CodeSystem/$lookup?system=...&code=...[&version=...]
                        let mut req_url = format!(
                            "{}/CodeSystem/$lookup?system={}&code={}",
                            srv.base_url,
                            encode_query_component(&handle.system),
                            encode_query_component(code)
                        );
                        if let Some(v) = handle.version.as_deref().filter(|s| !s.is_empty()) {
                            req_url.push_str("&version=");
                            req_url.push_str(&encode_query_component(v));
                        }

                        let ans = self
                            .send_request(handle.server_idx, &req_url, None, true)
                            .await
                            .map_err(outbound_err_to_tx)?;

                        if ans.status < 300
                            && let Some(ref body) = ans.json
                            && body["resourceType"].as_str() == Some("Parameters")
                        {
                            let fact = parse_fhir_lookup_parameters(code, body);
                            self.cache_insert_if_current(
                                &self.concepts,
                                start_gen,
                                cache_key,
                                Some(fact.clone()),
                                self.cache_ttl,
                                0,
                            );
                            return Ok(Some(fact));
                        }

                        // Explicit "code not found" OperationOutcome (404 or 422 with not-found/code-invalid)
                        if ans.status == 404
                            || is_code_not_found_outcome(ans.status, ans.json.as_ref())
                        {
                            self.cache_insert_if_current(
                                &self.concepts,
                                start_gen,
                                cache_key,
                                None,
                                self.retry_ttl,
                                0,
                            );
                            return Ok(None);
                        }

                        // If $lookup is unsupported (405/501), try falling back to $validate-code.
                        if matches!(ans.status, 405 | 501)
                            && let Some(outcome) =
                                self.remote_validate_code(&handle, code, None).await?
                        {
                            let fact = outcome.result.then(|| Fact {
                                code: Some(Text::copy(code)),
                                display: outcome.display.as_deref().map(Text::copy),
                                inactive: Some(outcome.inactive),
                                status: Some(outcome.inactive.then(|| Text::copy("inactive"))),
                                ..Fact::default()
                            });
                            let ttl = if fact.is_some() {
                                self.cache_ttl
                            } else {
                                self.retry_ttl
                            };
                            self.cache_insert_if_current(
                                &self.concepts,
                                start_gen,
                                cache_key,
                                fact.clone(),
                                ttl,
                                0,
                            );
                            return Ok(fact);
                        }

                        Err(Self::map_http_error(
                            &srv.base_url,
                            ans.status,
                            ans.json.as_ref(),
                        ))
                    }
                },
            )
            .await
    }

    pub(super) async fn remote_validate_code(
        &self,
        handle: &OclRemoteCs,
        code: &str,
        display: Option<&str>,
    ) -> Result<Option<OclValidateOutcome>, TxError> {
        let cache_key = ValidateKey {
            server_idx: handle.server_idx,
            system: handle.system.clone(),
            version: handle.version.clone(),
            code: code.to_owned(),
            display: display.map(str::to_owned),
        };
        self.sf_validates
            .run(
                cache_key.clone(),
                || {
                    lock_unpoison(&self.validates)
                        .get(&cache_key)
                        .cloned()
                        .map(Ok)
                },
                || {
                    let cache_key = cache_key.clone();
                    let handle = handle.clone();
                    let code_owned = code.to_owned();
                    let display_owned = display.map(str::to_owned);
                    let start_gen = self.cache_gen.load(Ordering::Acquire);
                    async move {
                        let srv = &self.servers[handle.server_idx];
                        let mut params = vec![
                            json!({"name": "url", "valueUri": handle.system}),
                            json!({"name": "code", "valueCode": code_owned}),
                        ];
                        if let Some(v) = handle.version.as_deref().filter(|s| !s.is_empty()) {
                            params.push(json!({"name": "version", "valueString": v}));
                        }
                        if let Some(d) = display_owned.as_deref().filter(|s| !s.is_empty()) {
                            params.push(json!({"name": "display", "valueString": d}));
                        }
                        let body = json!({"resourceType": "Parameters", "parameter": params});
                        let req_url = format!("{}/CodeSystem/$validate-code", srv.base_url);

                        let ans = self
                            .send_request(handle.server_idx, &req_url, Some(&body), true)
                            .await
                            .map_err(outbound_err_to_tx)?;

                        if matches!(ans.status, 404 | 405 | 501) {
                            return Ok(None);
                        }
                        if ans.status >= 400 {
                            return Err(Self::map_http_error(
                                &srv.base_url,
                                ans.status,
                                ans.json.as_ref(),
                            ));
                        }
                        let Some(resp) = ans.json else {
                            return Ok(None);
                        };
                        if resp["resourceType"].as_str() != Some("Parameters") {
                            return Ok(None);
                        }
                        let outcome = parse_fhir_validate_parameters(&resp);
                        self.cache_insert_if_current(
                            &self.validates,
                            start_gen,
                            cache_key,
                            Some(outcome.clone()),
                            self.cache_ttl,
                            0,
                        );
                        Ok(Some(outcome))
                    }
                },
            )
            .await
    }
}
