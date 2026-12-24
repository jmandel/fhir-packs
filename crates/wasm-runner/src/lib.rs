#[cfg(any(test, target_arch = "wasm32"))]
mod archive;
mod compact;
#[cfg(any(test, target_arch = "wasm32"))]
mod completeness;
#[cfg(target_arch = "wasm32")]
mod compose;
pub mod db;
#[cfg(any(test, target_arch = "wasm32"))]
mod graph;
#[cfg(target_arch = "wasm32")]
mod host;
pub mod loader;
#[cfg(target_arch = "wasm32")]
mod mount;
pub mod tx_server;
#[cfg(target_arch = "wasm32")]
mod verified;
#[cfg(any(test, target_arch = "wasm32"))]
mod vfs;

#[cfg(target_arch = "wasm32")]
use crate::db::SharedDb;
use crate::tx_server::TxServer;
use fhir_validator::context::Context;
use fhir_validator::element::Format;
use fhir_validator::operation_outcome;
use fhir_validator::terminology::Terminology;
use fhir_validator::terminology::model::Coding;
#[cfg(target_arch = "wasm32")]
use fhir_validator::terminology::parameters::Parameters;
#[cfg(target_arch = "wasm32")]
use fhir_validator::terminology::{Server, Shared};
use fhir_validator::validator::Validator;
use fhir_validator::validator::advisor::{ReferencePolicy, Standard};
use fhir_validator::validator::settings::Settings;
use std::alloc::{Layout, alloc, dealloc};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// Canonicals are resolvable against mounted definitions. Ordinary external
/// URLs remain opaque, and a resource can never trigger host network access.
#[derive(Default)]
struct PackFetcher(Arc<loader::Index>);
impl fhir_validator::validator::advisor::Fetcher for PackFetcher {
    fn resolves(
        &self,
        context: &Context,
        url: &str,
        kind: &str,
    ) -> fhir_validator::validator::Result<bool> {
        Ok(kind != "canonical" || context.fetch_any(url).is_some() || self.0.contains(url))
    }

    fn fetch_raw(&self, _: &str) -> fhir_validator::validator::Result<Vec<u8>> {
        Err(fhir_validator::validator::Failure::Exception(
            "External content unavailable offline".into(),
        ))
    }
}

struct Validation {
    canonicals: Arc<loader::Index>,
    context: Arc<Context>,
    terminology: RefCell<Terminology>,
    packages: Vec<String>,
    language: String,
}
impl Validation {
    #[cfg(target_arch = "wasm32")]
    fn new(
        canonicals: Arc<loader::Index>,
        packs: Vec<(Arc<fhir_validator::package::Package>, bool)>,
        tx_server: Arc<TxServer>,
        language: &str,
        route: impl Fn(&str, &str, Option<&str>, Option<&str>) -> Option<Option<(usize, usize)>>
        + Send
        + Sync
        + 'static,
    ) -> Result<Self, String> {
        let mut pkg_iter = packs.into_iter();
        let (core, _) = pkg_iter.next().ok_or("missing core")?;
        let mut packages = vec![core.info.vid()];
        let mut context = Context::new(core);
        for (pkg, master) in pkg_iter {
            packages.push(pkg.info.vid());
            context.load_package(pkg, master);
        }
        context.set_pack_route(route);
        let context = Arc::new(context);
        let shared = Arc::new(Shared::default());
        let params = Parameters::standard(language);
        let server: Arc<dyn Server> = tx_server.clone();
        let terminology = Terminology::new(context.clone(), server, shared.clone(), params);

        Ok(Self {
            canonicals,
            context,
            terminology: RefCell::new(terminology),
            packages,
            language: language.to_owned(),
        })
    }

    pub fn validate(&self, bytes: &[u8], profile_urls: &[&str]) -> Result<String, String> {
        let format = if bytes.iter().copied().find(|b| !b.is_ascii_whitespace()) == Some(b'<') {
            Format::Xml
        } else {
            Format::Json
        };

        let mut settings = Settings {
            allow_examples: true,
            language: Some(self.language.clone()),
            ..Settings::default()
        };
        settings.jurisdiction = Some(Coding::new(Some("urn:iso:std:iso:3166"), None, Some("US")));
        settings.terminology.value_set_displays = !self.context.version.starts_with(['5', '6']);

        let advisor = Rc::new(Standard {
            references: ReferencePolicy::Ignore,
            check_references_to: Vec::new(),
        });

        let validator = Validator::new(
            self.context.clone(),
            self.terminology.borrow().again(),
            settings,
            advisor,
            Some(Box::new(PackFetcher(self.canonicals.clone()))),
        );

        let mut profiles = Vec::with_capacity(profile_urls.len());
        for url in profile_urls {
            let sd = validator
                .find_profile(url, None)
                .ok_or_else(|| format!("Unable to resolve profile {url}"))?;
            profiles.push(sd);
        }

        let messages = validator.validate_source(bytes, format, &profiles)?;
        let mut out = String::new();
        operation_outcome::write_validation(messages, &self.context, false, &mut |part| {
            out.push_str(part);
        });
        Ok(out)
    }
}
struct EngineState {
    validation: std::cell::OnceCell<Result<Validation, String>>,
    tx_server: Arc<TxServer>,
    #[cfg(target_arch = "wasm32")]
    mounted: mount::Mounted,
}
impl EngineState {
    fn validate(&mut self, bytes: &[u8], profile_urls: &[&str]) -> Result<String, String> {
        self.check()?;
        loop {
            self.tx_server.reset();
            #[cfg(target_arch = "wasm32")]
            self.validation
                .get_or_init(|| self.mounted.validator(self.tx_server.clone()));
            let validation = self
                .validation
                .get()
                .ok_or("no package mounted")?
                .as_ref()
                .map_err(Clone::clone)?;
            let result = validation.validate(bytes, profile_urls);
            // Shared parsed resources live for the mount. Do not reuse answers that would
            // hide a missing provider on the next request.
            if !self.tx_server.gaps.lock().unwrap().is_empty()
                || !self.tx_server.compact.notes.lock().unwrap().is_empty()
            {
                let fresh = validation.terminology.borrow().apart();
                validation.terminology.replace(fresh);
            }
            self.check()?;
            #[cfg(target_arch = "wasm32")]
            {
                let directory = &self.mounted.directory;
                if directory.changed() {
                    // Every retry adds at least one previously unseen signed identity.
                    self.validation.take();
                    continue;
                }
                let omitted = std::mem::take(&mut *directory.composed.omitted.lock().unwrap());
                if !omitted.is_empty() {
                    // The attempted validation depended on missing input. Discard
                    // speculative diagnostics and cached negative answers together.
                    self.validation.take();
                    let mut issues = Vec::new();
                    for (slot, rid) in omitted {
                        let witness = format!("pruned:{slot}/{rid}");
                        self.tx_server.gap("pruned definition", &witness);
                        issues.push(serde_json::json!({"severity":"warning","code":"incomplete","diagnostics":witness}));
                    }
                    return Ok(
                        serde_json::json!({"resourceType":"OperationOutcome","issue":issues})
                            .to_string(),
                    );
                }
            }
            return result;
        }
    }

    fn check(&self) -> Result<(), String> {
        #[cfg(target_arch = "wasm32")]
        self.mounted.check()?;
        Ok(())
    }
    fn stats_json(&self) -> String {
        #[allow(unused_mut)]
        let mut v = serde_json::json!({"initialized":true,"packages":self.validation.get().and_then(|x|x.as_ref().ok()).map(|x|&x.packages),"memoryPages":wasm_memory_pages(),"memoryBytes":wasm_memory_pages()*65536,"txEngine":"fhirsmith-next","lookups":self.tx_server.lookups.load(std::sync::atomic::Ordering::Relaxed)});
        #[cfg(target_arch = "wasm32")]
        self.mounted.report(&mut v);
        v.to_string()
    }
}
thread_local! {
    static ENGINE: RefCell<Option<EngineState>> = const { RefCell::new(None) };
    static LAST_OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

fn set_out(bytes: Vec<u8>) {
    LAST_OUT.with(|cell| *cell.borrow_mut() = bytes);
}

fn set_out_str(s: impl Into<String>) {
    set_out(s.into().into_bytes());
}

unsafe fn slice_from_raw<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if len == 0 || ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return std::ptr::dangling_mut();
    }
    let Ok(layout) = Layout::from_size_align(len, 8) else {
        return std::ptr::null_mut();
    };
    unsafe { alloc(layout) }
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_dealloc(ptr: *mut u8, len: usize) {
    if len == 0 || ptr.is_null() {
        return;
    }
    if let Ok(layout) = Layout::from_size_align(len, 8) {
        unsafe { dealloc(ptr, layout) };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_last_result_ptr() -> *const u8 {
    LAST_OUT.with(|cell| cell.borrow().as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_last_result_len() -> usize {
    LAST_OUT.with(|cell| cell.borrow().len())
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_set_clock(unix_seconds: u64) {
    fhir_validator::clock::set(unix_seconds);
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_memory_pages() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        core::arch::wasm32::memory_size(0)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        0
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_unmount() {
    #[cfg(target_arch = "wasm32")]
    compose::wasm_compose_abort();
    #[cfg(target_arch = "wasm32")]
    mount::wasm_mount_abort();
    ENGINE.with(|cell| *cell.borrow_mut() = None);
    set_out(vec![]);
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_abi_version() -> u32 {
    2
}
#[unsafe(no_mangle)]
pub extern "C" fn wasm_coverage() -> i32 {
    ENGINE.with_borrow(|e| {
        if let Some(s) = e {
            if let Err(e) = s.check() {
                set_out_str(serde_json::json!({"complete":false,"error":e}).to_string());
                return -1;
            }
            set_out_str(s.tx_server.coverage().to_string());
            0
        } else {
            set_out_str("no mount");
            -1
        }
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn wasm_validate(
    res_ptr: *const u8,
    res_len: usize,
    profile_ptr: *const u8,
    profile_len: usize,
) -> i32 {
    let bytes = unsafe { slice_from_raw(res_ptr, res_len) };
    let profiles_raw = unsafe { slice_from_raw(profile_ptr, profile_len) };
    let profiles_str = std::str::from_utf8(profiles_raw).unwrap_or("");
    let profile_urls: Vec<&str> = profiles_str
        .split(|c| c == '\n' || c == ',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    let result = ENGINE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(state) = guard.as_mut() else {
            return Err("engine not initialized: commit a mount first".to_string());
        };
        state.validate(bytes, &profile_urls)
    });

    match result {
        Ok(outcome_json) => {
            set_out_str(outcome_json);
            0
        }
        Err(e) => {
            set_out_str(e);
            -1
        }
    }
}

/// Direct SQLite B-tree `$validate-code` lookup (against an optional ValueSet URL, or bare CodeSystem).
#[unsafe(no_mangle)]
pub extern "C" fn wasm_validate_code(
    vs_ptr: *const u8,
    vs_len: usize,
    sys_ptr: *const u8,
    sys_len: usize,
    code_ptr: *const u8,
    code_len: usize,
    disp_ptr: *const u8,
    disp_len: usize,
) -> i32 {
    let vs = std::str::from_utf8(unsafe { slice_from_raw(vs_ptr, vs_len) }).unwrap_or("");
    let sys = std::str::from_utf8(unsafe { slice_from_raw(sys_ptr, sys_len) }).unwrap_or("");
    let code = std::str::from_utf8(unsafe { slice_from_raw(code_ptr, code_len) }).unwrap_or("");
    let disp = std::str::from_utf8(unsafe { slice_from_raw(disp_ptr, disp_len) }).unwrap_or("");

    let result = ENGINE.with(|cell| {
        let guard = cell.borrow();
        let Some(state) = guard.as_ref() else {
            return Err("engine not initialized".to_string());
        };
        state.check()?;
        let out = state.tx_server.direct_validate_code(
            (!vs.is_empty()).then_some(vs),
            sys,
            code,
            (!disp.is_empty()).then_some(disp),
        );
        state.check()?;
        Ok(out.to_string())
    });

    match result {
        Ok(json) => {
            set_out_str(json);
            0
        }
        Err(e) => {
            set_out_str(e);
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_stats() -> i32 {
    let json = ENGINE.with(|cell| {
        let guard = cell.borrow();
        match guard.as_ref() {
            Some(state) => state.stats_json(),
            None => "{\"initialized\":false}".to_string(),
        }
    });
    set_out_str(json);
    0
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CodeRequest {
    vs: Option<String>,
    system: String,
    version: Option<String>,
    code: String,
    display: Option<String>,
    display_language: Option<String>,
}
#[unsafe(no_mangle)]
pub extern "C" fn wasm_validate_code_ex(ptr: *const u8, len: usize) -> i32 {
    let result = ENGINE.with(|cell| -> Result<String, String> {
        let guard = cell.borrow();
        let state = guard.as_ref().ok_or("engine not initialized")?;
        state.check()?;
        state.tx_server.reset();
        let mut r: CodeRequest = serde_json::from_slice(unsafe { slice_from_raw(ptr, len) })
            .map_err(|e| e.to_string())?;
        if let Some(v) = r.version {
            if r.system.contains('|') || v.is_empty() || v.contains('|') {
                return Err("invalid or duplicate version".into());
            }
            r.system.push('|');
            r.system.push_str(&v)
        }
        let out = state.tx_server.direct_with_language(
            r.vs.as_deref(),
            &r.system,
            &r.code,
            r.display.as_deref(),
            r.display_language.as_deref(),
        );
        state.check()?;
        Ok(out.to_string())
    });
    match result {
        Ok(s) => {
            set_out_str(s);
            0
        }
        Err(e) => {
            set_out_str(e);
            -1
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod m1_tests;
