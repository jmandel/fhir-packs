//! Native application wiring. HTTP routing and scheduling live in FHIRsmith.
use fhir_engine::native::Generation;
use fhirsmith_next::{
    Catalog,
    closure::Closure,
    http::{self, ValidationFactory, ValidationWorker},
    manifest::Manifest,
    session::SessionStore,
};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

pub struct Service {
    pub generation: Arc<Generation>,
    pub workers: usize,
}
impl ValidationFactory for Service {
    fn release(&self) -> &str {
        &self.generation.plan().lock.release
    }
    fn language(&self) -> &str {
        &self.generation.plan().lock.policy.language
    }
    fn catalog(&self) -> Arc<Catalog> {
        self.generation.catalog()
    }
    fn create(&self, language: &str) -> Box<dyn ValidationWorker> {
        Box::new(self.generation.worker(language))
    }
    fn health(&self) -> Value {
        json!({"ok":true,"workers":self.workers,"offline":true,"release":self.release(),"lockSha":self.generation.plan().lock_sha})
    }
}
pub fn router(
    generation: Arc<Generation>,
    m: &Manifest,
) -> Result<(axum::Router, http::Connections, http::ReloadHandle), String> {
    if m.workers == 0 || m.queue == 0 {
        return Err("workers and queue must be positive".into());
    }
    let scope = generation.plan().lock.release.clone();
    let mem = Path::new(":memory:");
    let sessions = SessionStore::open(mem, scope, m.session_idle_seconds, m.session_max_bytes)
        .map_err(|e| e.to_string())?
        .with_global_limits(m.session_max_count, m.session_max_total_bytes);
    let mut settings = m.closure.clone();
    settings.enabled = true;
    let closure = Closure::open(settings, mem).map_err(|e| e.to_string())?;
    Ok(http::project_router(
        Arc::new(Service {
            generation,
            workers: m.workers,
        }),
        Arc::new(sessions),
        Some(Arc::new(closure)),
        m,
    ))
}
