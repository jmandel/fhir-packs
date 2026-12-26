mod archive;
mod compose;
pub mod db;
#[cfg(not(target_arch = "wasm32"))]
mod disk;
#[cfg(all(test, feature = "seekable"))]
mod graph;
#[cfg_attr(not(target_arch = "wasm32"), path = "host/native.rs")]
#[cfg(feature = "seekable")]
mod host;
pub mod loader;
mod mount;
pub mod tx_server;
#[cfg(feature = "seekable")]
mod verified;
#[cfg(feature = "seekable")]
mod vfs;

use crate::db::SharedDb;
use crate::tx_server::TxServer;
use fhir_validator::context::Context;
use fhir_validator::element::Format;
use fhir_validator::operation_outcome;
use fhir_validator::terminology::Terminology;
use fhir_validator::terminology::parameters::Parameters;
use fhir_validator::terminology::{Server, Shared};
use fhir_validator::validator::Validator;
use fhir_validator::validator::standalone;
#[cfg(feature = "seekable")]
use std::alloc::{Layout, alloc, dealloc};
#[cfg(feature = "seekable")]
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
        Ok(self.0.contains(url) || standalone::resolves_pack_uri(context, url, kind))
    }

    fn fetch_raw(&self, _: &str) -> fhir_validator::validator::Result<Vec<u8>> {
        Err(fhir_validator::validator::Failure::Exception(
            "External content unavailable offline".into(),
        ))
    }
}

struct Validation {
    revision: usize,
    validator: Validator,
    #[cfg(feature = "seekable")]
    packages: Vec<String>,
}
impl Validation {
    fn new(
        revision: usize,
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
        #[cfg(feature = "seekable")]
        let mut packages = vec![core.info.vid()];
        let mut context = Context::new(core);
        for (pkg, master) in pkg_iter {
            #[cfg(feature = "seekable")]
            packages.push(pkg.info.vid());
            context.load_package(pkg, master);
        }
        context.set_pack_route(route);
        let context = Arc::new(context);
        let shared = Arc::new(Shared::default());
        let params = Parameters::standard(language);
        let server: Arc<dyn Server> = tx_server.clone();
        let terminology = Terminology::new(context.clone(), server, shared.clone(), params);

        let validator = Validator::new(
            context,
            terminology,
            standalone::defaults(Some(language.to_owned()), true),
            Rc::new(standalone::advisor(false)),
            Some(Box::new(PackFetcher(canonicals))),
        );
        Ok(Self {
            revision,
            validator,
            #[cfg(feature = "seekable")]
            packages,
        })
    }

    pub fn validate(&self, bytes: &[u8], profile_urls: &[&str]) -> Result<String, String> {
        let format = if bytes.iter().copied().find(|b| !b.is_ascii_whitespace()) == Some(b'<') {
            Format::Xml
        } else {
            Format::Json
        };

        let validator = &self.validator;
        validator.reset_report();
        let mut profiles = Vec::with_capacity(profile_urls.len());
        for url in profile_urls {
            let sd = validator
                .find_profile(url, None)
                .ok_or_else(|| format!("Unable to resolve profile {url}"))?;
            profiles.push(sd);
        }

        let messages = validator.validate_source(bytes, format, &profiles)?;
        let mut out = String::new();
        operation_outcome::write_validation(messages, &validator.context, false, &mut |part| {
            out.push_str(part);
        });
        Ok(out)
    }
}
struct EngineState {
    validation: std::cell::OnceCell<Result<Validation, String>>,
    tx_server: Arc<TxServer>,
    mounted: Arc<mount::Mounted>,
    language: String,
    #[cfg(feature = "seekable")]
    _leases: Vec<vfs::Lease>,
}
impl EngineState {
    fn validate(&mut self, bytes: &[u8], profile_urls: &[&str]) -> Result<String, String> {
        self.check()?;
        loop {
            self.tx_server.reset();
            self.validation.get_or_init(|| {
                self.mounted
                    .validator(self.tx_server.clone(), &self.language)
            });
            let validation = self
                .validation
                .get()
                .ok_or("no package mounted")?
                .as_ref()
                .map_err(Clone::clone)?;
            let result = validation.validate(bytes, profile_urls);
            if !self.tx_server.gaps.lock().unwrap().is_empty() {
                validation.validator.terminology.reset_incomplete_run();
            }
            self.check()?;
            {
                let directory = &self.mounted.directory;
                if directory.revision() != validation.revision {
                    // Every retry adds at least one previously unseen signed identity.
                    self.validation.take();
                    continue;
                }
            }
            return result;
        }
    }

    fn check(&self) -> Result<(), String> {
        self.mounted.check()?;
        Ok(())
    }
    #[cfg(feature = "seekable")]
    fn stats_json(&self) -> String {
        #[allow(unused_mut)]
        let mut v = serde_json::json!({"initialized":true,"packages":self.validation.get().and_then(|x|x.as_ref().ok()).map(|x|&x.packages),"memoryPages":wasm_memory_pages(),"memoryBytes":wasm_memory_pages()*65536,"txEngine":"fhirsmith-next","lookups":self.tx_server.lookups.load(std::sync::atomic::Ordering::Relaxed)});
        self.mounted.report(&mut v);
        v.to_string()
    }
}
#[cfg(feature = "seekable")]
thread_local! {
    static ENGINE: RefCell<Option<EngineState>> = const { RefCell::new(None) };
    static LAST_OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

#[cfg(feature = "seekable")]
fn set_out(bytes: Vec<u8>) {
    LAST_OUT.with(|cell| *cell.borrow_mut() = bytes);
}

#[cfg(feature = "seekable")]
fn set_out_str(s: impl Into<String>) {
    set_out(s.into().into_bytes());
}

#[cfg(feature = "seekable")]
unsafe fn slice_from_raw<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if len == 0 || ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

#[cfg(feature = "seekable")]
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

#[cfg(feature = "seekable")]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_dealloc(ptr: *mut u8, len: usize) {
    if len == 0 || ptr.is_null() {
        return;
    }
    if let Ok(layout) = Layout::from_size_align(len, 8) {
        unsafe { dealloc(ptr, layout) };
    }
}

#[cfg(feature = "seekable")]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_last_result_ptr() -> *const u8 {
    LAST_OUT.with(|cell| cell.borrow().as_ptr())
}

#[cfg(feature = "seekable")]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_last_result_len() -> usize {
    LAST_OUT.with(|cell| cell.borrow().len())
}

#[cfg(feature = "seekable")]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_set_clock(unix_seconds: u64) {
    if fhir_validator::clock::now().as_secs() != unix_seconds {
        ENGINE.with_borrow_mut(|e| {
            if let Some(state) = e {
                state.validation.take();
            }
        });
        fhir_validator::clock::set(unix_seconds);
    }
}

#[cfg(feature = "seekable")]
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

#[cfg(feature = "seekable")]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_unmount() {
    #[cfg(target_arch = "wasm32")]
    compose::wasm_compose_abort();
    #[cfg(target_arch = "wasm32")]
    mount::wasm_mount_abort();
    ENGINE.with(|cell| *cell.borrow_mut() = None);
    set_out(vec![]);
}

#[cfg(feature = "seekable")]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_abi_version() -> u32 {
    3
}
#[cfg(feature = "seekable")]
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
#[cfg(feature = "seekable")]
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
#[cfg(feature = "seekable")]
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

#[cfg(feature = "seekable")]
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

#[cfg(feature = "seekable")]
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
#[cfg(feature = "seekable")]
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
#[cfg(feature = "seekable")]
mod m1_tests;

#[cfg(not(target_arch = "wasm32"))]
pub use compose::native;
