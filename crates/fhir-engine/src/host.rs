//! Raw host ABI for `sqlite-wasm-rs 0.7.1`. No wasm-bindgen or WASI.

#[link(wasm_import_module = "env")]
unsafe extern "C" {
    fn sleep_us(us: u32);
    pub(crate) fn now_ms() -> i64;
    fn random_fill(dst: *mut u8, len: usize) -> i32;
    fn tz_offset(unix_s: i64) -> i32;
    /// Copy exactly `len` bytes from the immutable `.sqlite` pack at `offset` into `dst`.
    /// Returns 0 on success, nonzero on error.
    pub fn read_at(handle: u32, offset: i64, dst: *mut u8, len: usize) -> i32;
    pub fn read_pair(h: u32, o: i64, p: *mut u8, n: usize, o2: i64, p2: *mut u8, n2: usize) -> i32;
}

#[unsafe(no_mangle)]
pub extern "C" fn sqlite_wasm_sleep(us: u32) {
    unsafe { sleep_us(us) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sqlite_wasm_now_ms(out: *mut i64) -> i32 {
    unsafe { out.write(now_ms()) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sqlite_wasm_random(dst: *mut u8, len: usize) -> i32 {
    unsafe { random_fill(dst, len) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sqlite_wasm_tz_offset(s: i64, out: *mut i32) -> i32 {
    unsafe { out.write(tz_offset(s)) };
    0
}
