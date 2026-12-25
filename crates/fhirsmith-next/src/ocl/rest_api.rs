use super::mapping::{
    build_rest_concepts_path, encode_path_segment, extract_ocl_designations_json, is_org_owned,
    is_public_access, is_safe_relative_ocl_path, ocl_collection_to_valueset,
    ocl_concept_to_fhir_concept, ocl_source_to_codesystem,
};
use super::{
    ApiMode, DiscoveredCollection, DiscoveredSource, OclCodeSystem, OclRemoteCs, ResolvedRef,
    SharedState, outbound_err_to_tx,
};
use crate::TxError;
use crate::indexed::Indexed;
use crate::outbound::lock_unpoison;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::Ordering;

const MAX_RESOLVE_BATCH: usize = 100;
const MAX_REFERENCE_LENGTH: usize = 2048;

impl SharedState {
    // ── OCL v2 REST API (matching upstream task204/js/tx/ocl/) ──

    async fn fetch_rest_pages(
        &self,
        server_idx: usize,
        path: &str,
        extra_query: &str,
    ) -> Result<(Vec<Value>, bool), TxError> {
        let srv = &self.servers[server_idx];
        let base_endpoint = self
            .resolve_same_origin_path(server_idx, path)
            .ok_or_else(|| {
                TxError::new(
                    502,
                    "forbidden",
                    format!("OCL rejected unsafe or off-origin path: {path}"),
                )
            })?;

        let mut results = Vec::new();
        let mut page = 1usize;
        let mut next_url: Option<String> = None;
        let mut truncated = self.max_pages == 0;

        for step in 0..self.max_pages {
            let url = match next_url.take() {
                Some(u) => u,
                None => {
                    let sep = if base_endpoint.contains('?') {
                        '&'
                    } else {
                        '?'
                    };
                    let mut u = format!("{base_endpoint}{sep}page={page}&limit={}", self.page_size);
                    if !extra_query.is_empty() {
                        u.push('&');
                        u.push_str(extra_query);
                    }
                    u
                }
            };

            let ans = self
                .send_request(server_idx, &url, None, false)
                .await
                .map_err(outbound_err_to_tx)?;

            if ans.status == 404 {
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
                break;
            };

            if let Some(arr) = body.as_array() {
                let count = arr.len();
                results.extend(arr.iter().cloned());
                if count < self.page_size {
                    break;
                }
                if step + 1 == self.max_pages {
                    truncated = true;
                    break;
                }
                page += 1;
                continue;
            }

            let items = body
                .get("results")
                .or_else(|| body.get("items"))
                .or_else(|| body.get("data"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let count = items.len();
            results.extend(items);

            if let Some(next_str) = body.get("next").and_then(Value::as_str)
                && !next_str.trim().is_empty()
            {
                if let Some(safe_next) = self.resolve_same_origin_path(server_idx, next_str) {
                    if step + 1 == self.max_pages {
                        truncated = true;
                        break;
                    }
                    next_url = Some(safe_next);
                    continue;
                }
                // Off-origin `next` link refused for SSRF/token safety.
                truncated = true;
                break;
            }

            if count >= self.page_size {
                if step + 1 == self.max_pages {
                    truncated = true;
                    break;
                }
                page += 1;
            } else {
                break;
            }
        }

        Ok((results, truncated))
    }

    async fn check_repo_public(&self, server_idx: usize, repo: &Value) -> Result<bool, TxError> {
        if !self.public_only {
            return Ok(true);
        }
        if let Some(inline) = repo
            .get("public_access")
            .or_else(|| repo.get("publicAccess"))
            .and_then(Value::as_str)
        {
            return Ok(is_public_access(Some(inline)));
        }
        let Some(repo_url) = repo.get("url").and_then(Value::as_str) else {
            return Ok(false);
        };
        if !is_safe_relative_ocl_path(repo_url) {
            return Ok(false);
        }
        let cache_key = (server_idx, repo_url.to_owned());
        if let Some(&cached) = lock_unpoison(&self.public_access).get(&cache_key) {
            return Ok(cached);
        }
        let Some(full_url) = self.resolve_same_origin_path(server_idx, repo_url) else {
            return Ok(false);
        };
        let start_gen = self.cache_gen.load(Ordering::Acquire);
        match self.send_request(server_idx, &full_url, None, false).await {
            Ok(ans) if ans.status < 300 => {
                let pub_val = ans.json.as_ref().and_then(|j| {
                    j.get("public_access")
                        .or_else(|| j.get("publicAccess"))
                        .and_then(Value::as_str)
                });
                let is_pub = is_public_access(pub_val);
                self.cache_insert_if_current(
                    &self.public_access,
                    start_gen,
                    cache_key,
                    is_pub,
                    self.cache_ttl,
                    0,
                );
                Ok(is_pub)
            }
            // Transient error: do NOT cache (matches upstream public-access.js).
            _ => Ok(false),
        }
    }

    async fn resolve_reference_batch(
        &self,
        server_idx: usize,
        canonicals: &[String],
    ) -> HashMap<String, ResolvedRef> {
        let srv = &self.servers[server_idx];
        let mut out = HashMap::new();
        // Upstream OclReferenceResolver only runs when a token is configured.
        if srv.auth_header.is_none() || canonicals.is_empty() {
            return out;
        }

        let mut misses = Vec::new();
        for c in canonicals {
            if c.len() > MAX_REFERENCE_LENGTH {
                continue;
            }
            let key = (server_idx, c.clone());
            if let Some(cached) = lock_unpoison(&self.resolved_refs).get(&key).cloned() {
                if let Some(r) = cached {
                    out.insert(c.clone(), r);
                }
            } else {
                misses.push(c.clone());
            }
        }

        let start_gen = self.cache_gen.load(Ordering::Acquire);
        let endpoint = format!("{}/$resolveReference/", srv.base_url);
        for chunk in misses.chunks(MAX_RESOLVE_BATCH) {
            let body = Value::Array(chunk.iter().cloned().map(Value::String).collect());
            let Ok(ans) = self
                .send_request(server_idx, &endpoint, Some(&body), false)
                .await
            else {
                break;
            };
            if ans.status >= 400 {
                break;
            }
            let Some(Value::Array(items)) = ans.json else {
                break;
            };
            if items.len() != chunk.len() {
                continue;
            }
            for (req_url, item) in chunk.iter().zip(items.iter()) {
                let resolved = item.get("resolved").and_then(Value::as_bool) == Some(true);
                let result = item.get("result").filter(|r| r.is_object());
                let repo_url = result.and_then(|r| r.get("url")).and_then(Value::as_str);
                let Some(repo_url) = repo_url.filter(|_| resolved) else {
                    self.cache_insert_if_current(
                        &self.resolved_refs,
                        start_gen,
                        (server_idx, req_url.clone()),
                        None,
                        self.retry_ttl,
                        0,
                    );
                    continue;
                };
                if !is_safe_relative_ocl_path(repo_url) {
                    continue;
                }
                if self.org_only && !result.is_some_and(is_org_owned) {
                    self.cache_insert_if_current(
                        &self.resolved_refs,
                        start_gen,
                        (server_idx, req_url.clone()),
                        None,
                        self.cache_ttl,
                        0,
                    );
                    continue;
                }
                if let Some(r) = result
                    && !self.check_repo_public(server_idx, r).await.unwrap_or(false)
                {
                    continue;
                }
                let rref = ResolvedRef {
                    version: result
                        .and_then(|r| r.get("version"))
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                };
                self.cache_insert_if_current(
                    &self.resolved_refs,
                    start_gen,
                    (server_idx, req_url.clone()),
                    Some(rref.clone()),
                    self.cache_ttl,
                    0,
                );
                out.insert(req_url.clone(), rref);
            }
        }
        out
    }

    async fn fetch_raw_rest_repos(
        &self,
        server_idx: usize,
        kind: &str,
        label: &str,
    ) -> Result<Vec<Value>, TxError> {
        let srv = &self.servers[server_idx];
        let mut raw = Vec::new();
        if srv.orgs.is_empty() {
            let root = format!("/{kind}/");
            let (page, trunc) = self.fetch_rest_pages(server_idx, &root, "").await?;
            if trunc {
                eprintln!(
                    "ocl: {label} discovery at {}{root} truncated at max_pages={}",
                    srv.base_url, self.max_pages
                );
            }
            raw = page;
            if raw.is_empty() {
                let (orgs, _) = self.fetch_rest_pages(server_idx, "/orgs/", "").await?;
                for org in orgs {
                    if let Some(org_id) = org
                        .get("id")
                        .or_else(|| org.get("mnemonic"))
                        .and_then(Value::as_str)
                    {
                        let ep = format!("/orgs/{}/{kind}/", encode_path_segment(org_id));
                        let (items, _) = self.fetch_rest_pages(server_idx, &ep, "").await?;
                        raw.extend(items);
                    }
                }
            }
        } else {
            for org_id in &srv.orgs {
                let ep = format!("/orgs/{}/{kind}/", encode_path_segment(org_id));
                let (items, _) = self.fetch_rest_pages(server_idx, &ep, "").await?;
                raw.extend(items);
            }
        }
        Ok(raw)
    }

    async fn collect_rest_across_servers<T, F, Fut>(
        &self,
        mut discover: F,
    ) -> Result<Vec<T>, TxError>
    where
        F: FnMut(usize) -> Fut,
        Fut: std::future::Future<Output = Result<Vec<T>, TxError>>,
    {
        let mut all = Vec::new();
        for idx in 0..self.servers.len() {
            if matches!(self.servers[idx].api_mode, ApiMode::Auto | ApiMode::Rest) {
                all.extend(discover(idx).await?);
            }
        }
        Ok(all)
    }

    pub(super) async fn discover_rest_sources_for_server(
        &self,
        server_idx: usize,
    ) -> Result<Vec<DiscoveredSource>, TxError> {
        let srv = &self.servers[server_idx];
        let raw_sources = self
            .fetch_raw_rest_repos(server_idx, "sources", "source")
            .await?;

        let mut sources = Vec::new();
        let mut canonicals = Vec::new();
        for src in raw_sources {
            if self.org_only && !is_org_owned(&src) {
                continue;
            }
            if !self.check_repo_public(server_idx, &src).await? {
                continue;
            }
            let Some(cs_json) = ocl_source_to_codesystem(&src) else {
                continue;
            };
            if !Self::source_matches_filter(srv, &cs_json) {
                continue;
            }
            let canonical_url = cs_json["url"].as_str().unwrap_or("").to_owned();
            let version = cs_json["version"].as_str().map(str::to_owned);
            let concepts_path = src
                .get("concepts_url")
                .or_else(|| src.get("conceptsUrl"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| build_rest_concepts_path(&src, "sources"));
            let concepts_url = concepts_path
                .as_deref()
                .and_then(|p| self.resolve_same_origin_path(server_idx, p));
            canonicals.push(canonical_url.clone());
            sources.push(DiscoveredSource {
                server_idx,
                canonical_url,
                version,
                concepts_url,
                cs_json,
            });
        }

        // If token is configured, check $resolveReference for default released versions
        // (keeping HEAD as an explicit version variant, matching upstream cs-ocl.cjs).
        let resolved = self.resolve_reference_batch(server_idx, &canonicals).await;
        let mut extra_heads = Vec::new();
        for src in &mut sources {
            if let Some(rref) = resolved.get(&src.canonical_url)
                && let Some(def_ver) = rref.version.as_deref()
                && src.version.as_deref() != Some(def_ver)
                && let Some(ref c_url) = src.concepts_url
                && let Some(base_repo) = c_url.strip_suffix("concepts/")
            {
                extra_heads.push(src.clone());
                src.version = Some(def_ver.to_owned());
                src.cs_json["version"] = Value::String(def_ver.to_owned());
                src.concepts_url = Some(format!(
                    "{base_repo}{}/concepts/",
                    encode_path_segment(def_ver)
                ));
            }
        }
        sources.extend(extra_heads);
        Ok(sources)
    }

    async fn get_all_rest_sources(&self) -> Result<Vec<DiscoveredSource>, TxError> {
        self.cached_list_or_fetch(&self.rest_sources, &self.rest_sources_flight, || {
            self.collect_rest_across_servers(|idx| self.discover_rest_sources_for_server(idx))
        })
        .await
    }

    pub(super) async fn fetch_rest_code_system(
        &self,
        server_idx: usize,
        url: &str,
        version: Option<&str>,
    ) -> Result<Option<OclCodeSystem>, TxError> {
        let all = self.get_all_rest_sources().await?;
        let chosen = all
            .into_iter()
            .filter(|s| s.server_idx == server_idx && s.canonical_url == url)
            .find(|s| version.is_none_or(|v| s.version.as_deref() == Some(v)));
        let Some(src) = chosen else {
            return Ok(None);
        };

        let Some(concepts_url) = src.concepts_url.as_deref() else {
            return Ok(Some(OclCodeSystem::Indexed(Arc::new(Indexed::new(
                src.cs_json,
            )))));
        };

        let (raw_concepts, truncated) = self
            .fetch_rest_pages(server_idx, concepts_url, "verbose=true")
            .await?;
        if truncated {
            // Large OCL REST source exceeded `max_pages`: never stamp `"content": "complete"`
            // or persist a truncated copy. Fall back to `Remote` single-concept lookup.
            let mut cs_json = src.cs_json;
            cs_json["content"] = Value::String("not-present".into());
            return Ok(Some(OclCodeSystem::Remote {
                meta: Arc::new(Indexed::new(cs_json)),
                handle: OclRemoteCs {
                    server_idx,
                    system: src.canonical_url,
                    version: src.version,
                    concepts_url: src.concepts_url,
                },
            }));
        }
        let concepts: Vec<Value> = raw_concepts
            .iter()
            .filter_map(ocl_concept_to_fhir_concept)
            .collect();

        let mut cs_json = src.cs_json;
        cs_json["content"] = Value::String("complete".into());
        cs_json["count"] = json!(concepts.len());
        cs_json["concept"] = Value::Array(concepts);

        Ok(Some(OclCodeSystem::Indexed(Arc::new(Indexed::new(
            cs_json,
        )))))
    }

    pub(super) async fn discover_rest_collections_for_server(
        &self,
        server_idx: usize,
    ) -> Result<Vec<DiscoveredCollection>, TxError> {
        let srv = &self.servers[server_idx];
        let raw_cols = self
            .fetch_raw_rest_repos(server_idx, "collections", "collection")
            .await?;

        let mut cols = Vec::new();
        for col in raw_cols {
            if self.org_only && !is_org_owned(&col) {
                continue;
            }
            if !self.check_repo_public(server_idx, &col).await? {
                continue;
            }
            let Some(vs_json) = ocl_collection_to_valueset(&col) else {
                continue;
            };
            if !Self::collection_matches_filter(srv, &vs_json) {
                continue;
            }
            let canonical_url = vs_json["url"].as_str().unwrap_or("").to_owned();
            let version = vs_json["version"].as_str().map(str::to_owned);
            let concepts_path = col
                .get("concepts_url")
                .or_else(|| col.get("conceptsUrl"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| build_rest_concepts_path(&col, "collections"));
            let expansion_path = col
                .get("expansion_url")
                .or_else(|| col.get("expansionUrl"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            cols.push(DiscoveredCollection {
                server_idx,
                canonical_url,
                version,
                concepts_url: concepts_path
                    .as_deref()
                    .and_then(|p| self.resolve_same_origin_path(server_idx, p)),
                expansion_url: expansion_path
                    .as_deref()
                    .and_then(|p| self.resolve_same_origin_path(server_idx, p)),
                preferred_source: col
                    .get("preferred_source")
                    .or_else(|| col.get("preferredSource"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                owner: col.get("owner").and_then(Value::as_str).map(str::to_owned),
                vs_json,
            });
        }
        Ok(cols)
    }

    async fn get_all_rest_collections(&self) -> Result<Vec<DiscoveredCollection>, TxError> {
        self.cached_list_or_fetch(
            &self.rest_collections,
            &self.rest_collections_flight,
            || {
                self.collect_rest_across_servers(|idx| {
                    self.discover_rest_collections_for_server(idx)
                })
            },
        )
        .await
    }

    async fn resolve_rest_source_canonical(
        &self,
        server_idx: usize,
        owner: &str,
        source: &str,
    ) -> Option<String> {
        let key = (server_idx, owner.to_owned(), source.to_owned());
        if let Some(cached) = lock_unpoison(&self.source_canonicals).get(&key).cloned() {
            return cached;
        }
        let path = format!(
            "/orgs/{}/sources/{}/",
            encode_path_segment(owner),
            encode_path_segment(source)
        );
        let full = self.resolve_same_origin_path(server_idx, &path)?;
        let start_gen = self.cache_gen.load(Ordering::Acquire);
        let canonical = match self.send_request(server_idx, &full, None, false).await {
            Ok(ans) if ans.status < 300 => ans.json.as_ref().and_then(|j| {
                j.get("canonical_url")
                    .or_else(|| j.get("canonicalUrl"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            }),
            _ => None,
        };
        self.cache_insert_if_current(
            &self.source_canonicals,
            start_gen,
            key,
            canonical.clone(),
            self.cache_ttl,
            0,
        );
        canonical
    }

    pub(super) async fn fetch_rest_value_set(
        &self,
        server_idx: usize,
        url: &str,
        version: Option<&str>,
    ) -> Result<Option<Value>, TxError> {
        let all = self.get_all_rest_collections().await?;
        let chosen = all
            .into_iter()
            .filter(|c| c.server_idx == server_idx && c.canonical_url == url)
            .find(|c| version.is_none_or(|v| c.version.as_deref() == Some(v)));
        let Some(col) = chosen else {
            return Ok(None);
        };

        let mut vs_json = col.vs_json;
        let mut by_system: BTreeMap<String, Vec<Value>> = BTreeMap::new();

        if let Some(concepts_url) = col.concepts_url.as_deref() {
            let (concepts, truncated) = self
                .fetch_rest_pages(server_idx, concepts_url, "verbose=true")
                .await?;
            if truncated {
                return Err(TxError::new(
                    422,
                    "too-costly",
                    format!(
                        "OCL collection '{url}' exceeded page limit ({} pages) and cannot be loaded completely",
                        self.max_pages
                    ),
                ));
            }
            for c in &concepts {
                let code = c
                    .get("code")
                    .or_else(|| c.get("id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let Some(code) = code else {
                    continue;
                };
                let system = if let Some(sc) = c
                    .get("source_canonical_url")
                    .or_else(|| c.get("sourceCanonicalUrl"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    sc.to_owned()
                } else if let (Some(owner), Some(source)) = (
                    c.get("owner")
                        .and_then(Value::as_str)
                        .or(col.owner.as_deref()),
                    c.get("source").and_then(Value::as_str),
                ) {
                    self.resolve_rest_source_canonical(server_idx, owner, source)
                        .await
                        .or_else(|| col.preferred_source.clone())
                        .unwrap_or_else(|| col.canonical_url.clone())
                } else {
                    col.preferred_source
                        .clone()
                        .unwrap_or_else(|| col.canonical_url.clone())
                };

                let mut entry = serde_json::Map::new();
                entry.insert("code".into(), Value::String(code.to_owned()));
                if let Some(disp) = c
                    .get("display_name")
                    .or_else(|| c.get("display"))
                    .or_else(|| c.get("name"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    entry.insert("display".into(), Value::String(disp.to_owned()));
                }
                let designations = extract_ocl_designations_json(c);
                if !designations.is_empty() {
                    entry.insert("designation".into(), Value::Array(designations));
                }
                by_system
                    .entry(system)
                    .or_default()
                    .push(Value::Object(entry));
            }
        }

        if !by_system.is_empty() {
            let includes: Vec<Value> = by_system
                .into_iter()
                .map(|(system, concept)| json!({ "system": system, "concept": concept }))
                .collect();
            vs_json["compose"] = json!({ "include": includes });
        } else if let Some(exp_url) = col.expansion_url.as_deref()
            && let Ok(ans) = self.send_request(server_idx, exp_url, None, false).await
            && ans.status < 300
            && let Some(resolved) = ans
                .json
                .as_ref()
                .and_then(|j| j.get("resolved_source_versions"))
                .and_then(Value::as_array)
        {
            let includes: Vec<Value> = resolved
                .iter()
                .filter_map(|e| {
                    let sys = e
                        .get("canonical_url")
                        .or_else(|| e.get("canonicalUrl"))
                        .and_then(Value::as_str)?;
                    let mut obj = serde_json::Map::new();
                    obj.insert("system".into(), Value::String(sys.to_owned()));
                    if let Some(v) = e.get("version").and_then(Value::as_str) {
                        obj.insert("version".into(), Value::String(v.to_owned()));
                    }
                    Some(Value::Object(obj))
                })
                .collect();
            if !includes.is_empty() {
                vs_json["compose"] = json!({ "include": includes });
            }
        } else if let Some(pref) = col.preferred_source.filter(|s| !s.is_empty()) {
            vs_json["compose"] = json!({ "include": [{ "system": pref }] });
        }

        Ok(Some(vs_json))
    }
}
