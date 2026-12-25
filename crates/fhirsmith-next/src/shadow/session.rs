//! Bounded `$cache-control` / `X-Cache-Id` session ID translation between primary and shadow.
//!
//! FHIR clients such as the HL7 Validator and IG Publisher open a terminology session via
//! `$cache-control?mode=start`, receive a server-minted `cache-id` UUID from primary, and pass
//! it on subsequent operations via `X-Cache-Id` (or `cache-id`). Because primary and shadow
//! mint independent session IDs, this module records the `primary_id -> shadow_id` mapping on
//! `mode=start` and rewrites outgoing shadow requests off the primary request path.

use axum::body::Bytes;
use axum::http::HeaderMap;
use axum::http::header::{HeaderName, HeaderValue};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::sync::watch;

/// Maximum concurrent `$cache-control` sessions tracked in memory (FIFO eviction beyond this cap).
const MAX_TRACKED_SESSIONS: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
enum SessionState {
    Pending,
    Ready(String),
    Failed,
}

/// Handle held by the shadow `mode=start` task. Completing it broadcasts the shadow's session ID
/// to waiting tasks; dropping it without calling `complete` transitions the slot to `Failed` and
/// removes the entry so waiters never block and failed starts never leak map capacity.
pub(super) struct SessionSlotHandle {
    tx: Option<watch::Sender<SessionState>>,
    map: Weak<SessionMap>,
    primary_id: String,
    generation: u64,
}

impl SessionSlotHandle {
    pub(super) fn complete(mut self, shadow_id: String) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(SessionState::Ready(shadow_id));
        }
    }
}

impl Drop for SessionSlotHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(SessionState::Failed);
            if let Some(map) = self.map.upgrade() {
                map.remove_if_generation(&self.primary_id, self.generation);
            }
        }
    }
}

struct SessionMapInner {
    next_generation: u64,
    entries: HashMap<String, (u64, watch::Receiver<SessionState>)>,
    order: VecDeque<String>,
}

/// Thread-safe, strictly bounded mapping from primary `cache-id` to shadow `cache-id`.
pub(super) struct SessionMap {
    inner: Mutex<SessionMapInner>,
}

impl SessionMap {
    pub(super) fn new() -> Self {
        Self {
            inner: Mutex::new(SessionMapInner {
                next_generation: 0,
                entries: HashMap::new(),
                order: VecDeque::new(),
            }),
        }
    }

    pub(super) fn register_pending(self: &Arc<Self>, primary_id: String) -> SessionSlotHandle {
        let (tx, rx) = watch::channel(SessionState::Pending);
        let generation = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let generation = guard.next_generation;
            guard.next_generation = guard.next_generation.wrapping_add(1);
            if guard
                .entries
                .insert(primary_id.clone(), (generation, rx))
                .is_some()
            {
                guard.order.retain(|id| id != &primary_id);
            }
            guard.order.push_back(primary_id.clone());
            while guard.entries.len() > MAX_TRACKED_SESSIONS {
                let Some(oldest) = guard.order.pop_front() else {
                    break;
                };
                guard.entries.remove(&oldest);
            }
            generation
        };
        SessionSlotHandle {
            tx: Some(tx),
            map: Arc::downgrade(self),
            primary_id,
            generation,
        }
    }

    pub(super) fn remove(&self, primary_id: &str) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.entries.remove(primary_id).is_some() {
            guard.order.retain(|id| id != primary_id);
        }
    }

    fn remove_if_generation(&self, primary_id: &str, generation: u64) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard
            .entries
            .get(primary_id)
            .is_some_and(|(gen_id, _)| *gen_id == generation)
        {
            guard.entries.remove(primary_id);
            guard.order.retain(|id| id != primary_id);
        }
    }

    /// Resolves `primary_id` to its paired shadow session ID, waiting up to `timeout` if the
    /// shadow `mode=start` call is still in flight.
    pub(super) async fn resolve(&self, primary_id: &str, timeout: Duration) -> Option<String> {
        let mut rx = {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.entries.get(primary_id)?.1.clone()
        };
        match &*rx.borrow() {
            SessionState::Ready(id) => return Some(id.clone()),
            SessionState::Failed => return None,
            SessionState::Pending => {}
        }
        tokio::time::timeout(timeout, async move {
            loop {
                if rx.changed().await.is_err() {
                    return None;
                }
                match &*rx.borrow() {
                    SessionState::Pending => continue,
                    SessionState::Ready(id) => return Some(id.clone()),
                    SessionState::Failed => return None,
                }
            }
        })
        .await
        .ok()
        .flatten()
    }
}

/// Returns true if `path` targets `/$cache-control` (e.g. `/r4/$cache-control`).
pub(super) fn is_cache_control_path(path: &str) -> bool {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .is_some_and(|seg| seg.eq_ignore_ascii_case("$cache-control"))
}

/// Extracts the `$cache-control` `mode` (`start`, `check`, `end`) from query string or body.
pub(super) fn cache_control_mode(query: Option<&str>, body: &[u8]) -> Option<String> {
    if let Some(q) = query
        && let Some(val) = query_param(q, "mode")
    {
        return Some(val.to_ascii_lowercase());
    }
    extract_body_param(body, "mode").map(|s| s.to_ascii_lowercase())
}

/// Extracts the session `cache-id` minted in a `$cache-control` response (header or JSON/XML body).
pub(super) fn extract_response_cache_id(headers: &HeaderMap, body: &[u8]) -> Option<String> {
    if let Some(val) = headers.get("x-cache-id")
        && let Ok(s) = val.to_str()
    {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    extract_body_param(body, "cache-id")
}

/// Extracts a client-supplied `cache-id` from query parameter, `X-Cache-Id` header, or body.
pub(super) fn extract_request_cache_id(
    headers: &[(HeaderName, HeaderValue)],
    query: Option<&str>,
    body: &[u8],
) -> Option<String> {
    if let Some(q) = query
        && let Some(val) = query_param(q, "cache-id")
    {
        return Some(val);
    }
    for (name, val) in headers {
        if name.as_str().eq_ignore_ascii_case("x-cache-id")
            && let Ok(s) = val.to_str()
        {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    extract_body_param(body, "cache-id")
}

/// Rewrites `primary_id` -> `shadow_id` in outgoing shadow headers, query string, and body.
pub(super) fn rewrite_request_cache_id(
    headers: &mut [(HeaderName, HeaderValue)],
    path_and_query: &mut String,
    request_body: &mut Bytes,
    primary_id: &str,
    shadow_id: &str,
) {
    if primary_id == shadow_id {
        return;
    }
    for (name, val) in headers.iter_mut() {
        if name.as_str().eq_ignore_ascii_case("x-cache-id")
            && let Ok(s) = val.to_str()
            && s.trim() == primary_id
            && let Ok(new_val) = HeaderValue::from_str(shadow_id)
        {
            *val = new_val;
        }
    }
    if let Some((path, q)) = path_and_query.split_once('?')
        && query_param(q, "cache-id").as_deref() == Some(primary_id)
    {
        let rewritten_q: String = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form_urlencoded::parse(q.as_bytes()).map(|(k, v)| {
                if k.eq_ignore_ascii_case("cache-id") && v == primary_id {
                    (k.into_owned(), shadow_id.to_owned())
                } else {
                    (k.into_owned(), v.into_owned())
                }
            }))
            .finish();
        *path_and_query = format!("{path}?{rewritten_q}");
    }
    if !request_body.is_empty()
        && extract_body_param(request_body, "cache-id").as_deref() == Some(primary_id)
        && let Ok(text) = std::str::from_utf8(request_body)
        && text.contains(primary_id)
    {
        *request_body = Bytes::from(text.replace(primary_id, shadow_id));
    }
}

fn query_param(query: &str, wanted: &str) -> Option<String> {
    for (k, v) in form_urlencoded::parse(query.as_bytes()) {
        if k.eq_ignore_ascii_case(wanted) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn extract_body_param(body: &[u8], wanted: &str) -> Option<String> {
    if body.is_empty() {
        return None;
    }
    let text = std::str::from_utf8(body).ok()?.trim();
    if text.starts_with('{') {
        if crate::json_deep::too_deep(body).is_some() {
            return None;
        }
        let val = crate::json_deep::from_slice::<Value>(body).ok()?;
        let params = val.get("parameter")?.as_array()?;
        for p in params {
            if p.get("name").and_then(Value::as_str) == Some(wanted) {
                for key in ["valueId", "valueCode", "valueString"] {
                    if let Some(s) = p.get(key).and_then(Value::as_str) {
                        let trimmed = s.trim();
                        if !trimmed.is_empty() {
                            return Some(trimmed.to_owned());
                        }
                    }
                }
            }
        }
        return None;
    }
    if text.starts_with('<') {
        let doc = roxmltree::Document::parse(text).ok()?;
        let root = doc.root_element();
        if root.tag_name().name() != "Parameters" {
            return None;
        }
        for child in root
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "parameter")
        {
            let name = child
                .children()
                .find(|c| c.is_element() && c.tag_name().name() == "name")
                .and_then(|n| n.attribute("value"));
            if name == Some(wanted) {
                for val_tag in ["valueId", "valueCode", "valueString"] {
                    if let Some(s) = child
                        .children()
                        .find(|c| c.is_element() && c.tag_name().name() == val_tag)
                        .and_then(|v| v.attribute("value"))
                    {
                        let trimmed = s.trim();
                        if !trimmed.is_empty() {
                            return Some(trimmed.to_owned());
                        }
                    }
                }
            }
        }
        return None;
    }
    if text.contains('=') && !text.contains('\n') {
        return query_param(text, wanted);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn session_map_keeps_order_bounded_on_remove_drop_and_fifo_eviction() {
        let map = Arc::new(SessionMap::new());

        // 1. Steady-state start/end cycles must not leak entries in `order`.
        for i in 0..(MAX_TRACKED_SESSIONS + 512) {
            let pid = format!("cycle-{i}");
            let handle = map.register_pending(pid.clone());
            handle.complete(format!("shadow-{i}"));
            map.remove(&pid);
        }
        {
            let guard = map.inner.lock().unwrap();
            assert_eq!(guard.entries.len(), 0);
            assert_eq!(guard.order.len(), 0);
        }

        // 2. Dropping an uncompleted handle wakes waiters with None and cleans up both maps.
        let dropped_handle = map.register_pending("failed-start".to_owned());
        let waiter_map = Arc::clone(&map);
        let waiter = tokio::spawn(async move {
            waiter_map
                .resolve("failed-start", Duration::from_secs(2))
                .await
        });
        tokio::task::yield_now().await;
        drop(dropped_handle);
        assert_eq!(waiter.await.unwrap(), None);
        {
            let guard = map.inner.lock().unwrap();
            assert_eq!(guard.entries.len(), 0);
            assert_eq!(guard.order.len(), 0);
        }

        // 3. Exceeding MAX_TRACKED_SESSIONS evicts oldest entries FIFO and keeps lengths equal.
        let overflow = 10usize;
        let total = MAX_TRACKED_SESSIONS + overflow;
        for i in 0..total {
            let handle = map.register_pending(format!("sess-{i}"));
            handle.complete(format!("shadow-{i}"));
        }
        {
            let guard = map.inner.lock().unwrap();
            assert_eq!(guard.entries.len(), MAX_TRACKED_SESSIONS);
            assert_eq!(guard.order.len(), MAX_TRACKED_SESSIONS);
            assert_eq!(guard.order.front().map(String::as_str), Some("sess-10"));
            assert_eq!(
                guard.order.back().map(String::as_str),
                Some(format!("sess-{}", total - 1)).as_deref()
            );
        }
        for i in 0..overflow {
            assert_eq!(
                map.resolve(&format!("sess-{i}"), Duration::from_millis(50))
                    .await,
                None
            );
        }
        assert_eq!(
            map.resolve("sess-10", Duration::from_millis(50)).await,
            Some("shadow-10".to_owned())
        );
    }
}
