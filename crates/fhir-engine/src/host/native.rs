//! The host maps handles to encoded SQZ objects. Only verified.rs sees decoded bytes.
use std::{
    cell::RefCell,
    io,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub trait NativeHost: Send + Sync {
    /// Fill the entire slice or return an error, including on a short read.
    fn read_at(&self, handle: u32, offset: u64, dst: &mut [u8]) -> io::Result<()>;
    /// Release host-side file mappings after a plan, failed bind, or session.
    /// Implementations with shared maps should tolerate an absent handle.
    fn unbind(&self, _handle: u32) {}
    fn read_pair(
        &self,
        handle: u32,
        off: u64,
        proof: &mut [u8],
        off2: u64,
        frame: &mut [u8],
    ) -> io::Result<()> {
        self.read_at(handle, off, proof)?;
        self.read_at(handle, off2, frame)
    }
}
thread_local! { static HOST:RefCell<Option<Arc<dyn NativeHost>>> = const {RefCell::new(None)}; }
pub(crate) struct Guard {
    handles: Vec<u32>,
    _owner: std::marker::PhantomData<std::rc::Rc<()>>,
}
impl Guard {
    pub fn allocate(&mut self) -> Result<u32, String> {
        let h = crate::native::next_handle()?;
        self.handles.push(h);
        Ok(h)
    }
}
pub(crate) fn install(host: Arc<dyn NativeHost>) -> Result<Guard, String> {
    HOST.with_borrow_mut(|slot| {
        if slot.is_some() {
            return Err("session already active on this thread".into());
        }
        *slot = Some(host);
        Ok(Guard {
            handles: vec![],
            _owner: Default::default(),
        })
    })
}
impl Drop for Guard {
    fn drop(&mut self) {
        crate::verified::discard_pending();
        crate::verified::wasm_clear_blocks();
        if let Ok(Some(host)) = HOST.try_with(|h| h.take()) {
            for h in self.handles.drain(..).rev() {
                host.unbind(h);
            }
        }
    }
}
fn call(f: impl FnOnce(&dyn NativeHost) -> io::Result<()>) -> i32 {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let host = HOST.with_borrow(Clone::clone);
        host.is_some_and(|h| f(h.as_ref()).is_ok())
    }));
    if matches!(result, Ok(true)) { 0 } else { 1 }
}
pub unsafe fn read_at(h: u32, o: i64, p: *mut u8, n: usize) -> i32 {
    if o < 0 {
        return 1;
    }
    call(|host| host.read_at(h, o as u64, unsafe { std::slice::from_raw_parts_mut(p, n) }))
}
pub unsafe fn read_pair(
    h: u32,
    o: i64,
    p: *mut u8,
    n: usize,
    o2: i64,
    p2: *mut u8,
    n2: usize,
) -> i32 {
    if o < 0 || o2 < 0 {
        return 1;
    }
    call(|host| {
        host.read_pair(
            h,
            o as u64,
            unsafe { std::slice::from_raw_parts_mut(p, n) },
            o2 as u64,
            unsafe { std::slice::from_raw_parts_mut(p2, n2) },
        )
    })
}
pub unsafe fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
pub unsafe fn sqlite_wasm_now_ms(out: *mut i64) -> i32 {
    unsafe { out.write(now_ms()) };
    0
}
pub fn sqlite_wasm_sleep(us: u32) {
    std::thread::sleep(Duration::from_micros(us.into()))
}
pub unsafe fn sqlite_wasm_random(p: *mut u8, n: usize) -> i32 {
    i32::from(getrandom::fill(unsafe { std::slice::from_raw_parts_mut(p, n) }).is_err())
}
