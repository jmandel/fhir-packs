//! Immutable read-only host-callback SQLite VFS (`"pack"`) for single-threaded WASM.
//! Pages 4 KiB blocks directly from the host's `.sqlite` buffer or file handle without
//! copying the entire database into WASM linear memory.

#[cfg(target_arch = "wasm32")]
use crate::host;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod host {
    pub unsafe fn read_at(h: u32, o: i64, p: *mut u8, n: usize) -> i32 {
        if o != 0x1_0000_0001 || h != 7 {
            return 1;
        }
        unsafe { std::ptr::write_bytes(p, 7, n) };
        0
    }
    pub unsafe fn sqlite_wasm_now_ms(_: *mut i64) -> i32 {
        0
    }
    pub unsafe fn sqlite_wasm_random(_: *mut u8, _: usize) -> i32 {
        1
    }
    pub fn sqlite_wasm_sleep(_: u32) {}
}
use rusqlite::ffi::*;
use std::{
    cell::Cell,
    ffi::{CStr, c_char, c_void},
    ptr,
};

type File = *mut sqlite3_file;
type Vfs = *mut sqlite3_vfs;

use std::{cell::RefCell, collections::BTreeMap};
#[derive(serde::Serialize, Default, Clone, Copy)]
pub struct Stats {
    pub handle: u32,
    len: i64,
    epoch: u64,
    pub reads: u64,
    pub bytes: u64,
    pub faults: u64,
    pub block_hits: u64,
    pub verified: u64,
}
#[repr(C)]
struct PackFile {
    file: sqlite3_file,
    handle: u32,
    len: i64,
    epoch: u64,
}
thread_local! {
static REGISTERED:Cell<bool>=const{Cell::new(false)};
static FILES:RefCell<BTreeMap<u32,Stats>>=const{RefCell::new(BTreeMap::new())};
static EPOCH:Cell<u64>=const{Cell::new(0)};
}
pub struct Lease(pub u32);
impl Drop for Lease {
    fn drop(&mut self) {
        FILES.with_borrow_mut(|reg| reg.remove(&self.0));
        #[cfg(target_arch = "wasm32")]
        crate::verified::release(self.0);
    }
}
pub fn register(handle: u32, len: i64) -> Result<Lease, String> {
    if handle == 0 || !(100..=9007199254740991).contains(&len) {
        return Err("invalid handle or length".into());
    }
    install()?;
    FILES.with_borrow_mut(|reg| {
        if reg.contains_key(&handle) {
            return Err("handle still live".into());
        }
        let epoch = EPOCH.with(|e| {
            e.set(e.get() + 1);
            e.get()
        });
        reg.insert(
            handle,
            Stats {
                handle,
                len,
                epoch,
                ..Default::default()
            },
        );
        Ok(Lease(handle))
    })
}
pub fn stats(h: u32) -> Option<Stats> {
    FILES.with_borrow(|r| r.get(&h).copied())
}
pub fn counters() -> (usize, usize) {
    FILES.with_borrow(|r| {
        r.values().fold((0usize, 0usize), |(n, b), f| {
            (
                n.wrapping_add(f.reads as usize),
                b.wrapping_add(f.bytes as usize),
            )
        })
    })
}
unsafe extern "C" fn read(f: File, dst: *mut c_void, n: i32, offset: i64) -> i32 {
    let file = unsafe { &*f.cast::<PackFile>() };
    if offset.checked_add(n as i64).is_none() || n < 0 || offset < 0 || dst.is_null() {
        return SQLITE_IOERR_READ;
    }
    let len = n as usize;
    let available = (file.len - offset).clamp(0, n as i64) as usize;
    let dst = dst.cast::<u8>();
    let ok = FILES.with_borrow_mut(|r| {
        let Some(stat) = r.get_mut(&file.handle) else {
            return false;
        };
        if stat.epoch != file.epoch || stat.faults != 0 {
            return false;
        }
        stat.reads += 1;
        stat.bytes += available as u64;
        true
    });
    if !ok {
        return SQLITE_IOERR_READ;
    }
    if available > 0 {
        #[cfg(target_arch = "wasm32")]
        let read = crate::verified::read(file.handle, offset as u64, unsafe {
            ptr::write_bytes(dst, 0, available);
            std::slice::from_raw_parts_mut(dst, available)
        });
        #[cfg(not(target_arch = "wasm32"))]
        let read = if unsafe { host::read_at(file.handle, offset, dst, available) } == 0 {
            Ok((0, 0))
        } else {
            Err(())
        };
        if let Ok((hits, verified)) = read {
            if hits + verified > 0 {
                FILES.with_borrow_mut(|r| {
                    if let Some(s) = r.get_mut(&file.handle) {
                        s.block_hits += hits;
                        s.verified += verified
                    }
                })
            }
        } else {
            unsafe { ptr::write_bytes(dst, 0, available) };
            FILES.with_borrow_mut(|r| {
                if let Some(s) = r.get_mut(&file.handle) {
                    s.faults += 1
                }
            });
            return SQLITE_IOERR_READ;
        }
    }
    if available < len {
        unsafe { ptr::write_bytes(dst.add(available), 0, len - available) };
        return SQLITE_IOERR_SHORT_READ;
    }
    SQLITE_OK
}

unsafe extern "C" fn close(f: File) -> i32 {
    unsafe { (*f).pMethods = ptr::null() };
    SQLITE_OK
}

unsafe extern "C" fn file_size(f: File, out: *mut i64) -> i32 {
    unsafe { out.write((*f.cast::<PackFile>()).len) };
    SQLITE_OK
}

unsafe extern "C" fn write(_: File, _: *const c_void, _: i32, _: i64) -> i32 {
    SQLITE_READONLY
}

unsafe extern "C" fn truncate(_: File, _: i64) -> i32 {
    SQLITE_READONLY
}

unsafe extern "C" fn sync(_: File, _: i32) -> i32 {
    SQLITE_OK
}

unsafe extern "C" fn lock(_: File, level: i32) -> i32 {
    match level {
        SQLITE_LOCK_NONE | SQLITE_LOCK_SHARED => SQLITE_OK,
        _ => SQLITE_READONLY,
    }
}

unsafe extern "C" fn reserved(_: File, out: *mut i32) -> i32 {
    unsafe { out.write(0) };
    SQLITE_OK
}

unsafe extern "C" fn control(_: File, _: i32, _: *mut c_void) -> i32 {
    SQLITE_NOTFOUND
}

unsafe extern "C" fn sector(_: File) -> i32 {
    4096
}

unsafe extern "C" fn device(_: File) -> i32 {
    SQLITE_IOCAP_IMMUTABLE
}

static METHODS: sqlite3_io_methods = sqlite3_io_methods {
    iVersion: 1,
    xClose: Some(close),
    xFileSize: Some(file_size),
    xRead: Some(read),
    xWrite: Some(write),
    xTruncate: Some(truncate),
    xSync: Some(sync),
    xLock: Some(lock),
    xUnlock: Some(lock),
    xCheckReservedLock: Some(reserved),
    xFileControl: Some(control),
    xSectorSize: Some(sector),
    xDeviceCharacteristics: Some(device),
    ..unsafe { std::mem::zeroed() }
};

unsafe fn lookup(name: *const c_char) -> Option<Stats> {
    if name.is_null() {
        return None;
    }
    let hex = unsafe { CStr::from_ptr(name) }
        .to_str()
        .ok()?
        .strip_prefix("pack-")?
        .strip_suffix(".sqlite")?;
    if hex.len() != 8
        || !hex
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
    {
        return None;
    }
    stats(u32::from_str_radix(hex, 16).ok()?)
}

unsafe extern "C" fn open(_: Vfs, name: *const c_char, f: File, flags: i32, out: *mut i32) -> i32 {
    unsafe { (*f).pMethods = ptr::null() };
    let Some(s) = (unsafe { lookup(name) }) else {
        return SQLITE_CANTOPEN;
    };
    if flags & SQLITE_OPEN_MAIN_DB == 0 {
        return SQLITE_CANTOPEN;
    }
    if flags & SQLITE_OPEN_READONLY == 0
        || flags & (SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE | SQLITE_OPEN_DELETEONCLOSE) != 0
    {
        return SQLITE_READONLY;
    }
    unsafe {
        let file = &mut *f.cast::<PackFile>();
        file.handle = s.handle;
        file.len = s.len;
        file.epoch = s.epoch;
        file.file.pMethods = &METHODS;
        if !out.is_null() {
            out.write(SQLITE_OPEN_READONLY);
        }
    }
    SQLITE_OK
}

unsafe extern "C" fn delete(_: Vfs, _: *const c_char, _: i32) -> i32 {
    SQLITE_READONLY
}

unsafe extern "C" fn access(_: Vfs, name: *const c_char, mode: i32, out: *mut i32) -> i32 {
    unsafe { out.write((lookup(name).is_some() && mode != SQLITE_ACCESS_READWRITE) as i32) };
    SQLITE_OK
}

unsafe extern "C" fn full(_: Vfs, name: *const c_char, n: i32, out: *mut c_char) -> i32 {
    if unsafe { lookup(name) }.is_none() {
        return SQLITE_CANTOPEN;
    }
    let bytes = unsafe { CStr::from_ptr(name) }.to_bytes_with_nul();
    if n < bytes.len() as i32 {
        return SQLITE_CANTOPEN;
    }
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), out.cast(), bytes.len()) };
    SQLITE_OK
}

unsafe extern "C" fn random(_: Vfs, n: i32, out: *mut c_char) -> i32 {
    if n > 0 && unsafe { host::sqlite_wasm_random(out.cast(), n as usize) } == 0 {
        n
    } else {
        0
    }
}

unsafe extern "C" fn sleep(_: Vfs, us: i32) -> i32 {
    host::sqlite_wasm_sleep(us.max(0) as u32);
    us
}

unsafe extern "C" fn time(_: Vfs, out: *mut f64) -> i32 {
    let mut ms = 0;
    unsafe {
        host::sqlite_wasm_now_ms(&mut ms);
        out.write(2440587.5 + ms as f64 / 86400000.0);
    };
    SQLITE_OK
}

fn install() -> Result<(), String> {
    if REGISTERED.with(Cell::get) {
        return Ok(());
    }
    let mut v = Box::new(sqlite3_vfs {
        iVersion: 1,
        szOsFile: size_of::<PackFile>() as i32,
        mxPathname: 128,
        zName: c"pack".as_ptr(),
        xOpen: Some(open),
        xDelete: Some(delete),
        xAccess: Some(access),
        xFullPathname: Some(full),
        xRandomness: Some(random),
        xSleep: Some(sleep),
        xCurrentTime: Some(time),
        ..unsafe { std::mem::zeroed() }
    });
    let rc = unsafe { sqlite3_vfs_register(&mut *v, 0) };
    if rc != SQLITE_OK {
        return Err(format!("sqlite3_vfs_register failed: {rc}"));
    }
    Box::leak(v);
    REGISTERED.with(|r| r.set(true));
    Ok(())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn boundary_and_epoch() {
    let lease = register(7, 0x1_0000_0003).unwrap();
    assert!(register(7, 100).is_err());
    let mut f: PackFile = unsafe { std::mem::zeroed() };
    let file = &raw mut f.file;
    let mut b = [0xffu8; 4];
    let dst = b.as_mut_ptr().cast();
    let flags = SQLITE_OPEN_MAIN_DB | SQLITE_OPEN_READONLY;
    unsafe {
        assert_eq!(
            open(
                ptr::null_mut(),
                c"pack-00000007.sqlite-journal".as_ptr(),
                file,
                flags,
                ptr::null_mut()
            ),
            SQLITE_CANTOPEN
        );
        assert_eq!(
            open(
                ptr::null_mut(),
                c"pack-00000007.sqlite".as_ptr(),
                file,
                flags | SQLITE_OPEN_CREATE,
                ptr::null_mut()
            ),
            SQLITE_READONLY
        );
        assert_eq!(
            open(
                ptr::null_mut(),
                c"pack-00000007.sqlite".as_ptr(),
                file,
                flags,
                ptr::null_mut()
            ),
            SQLITE_OK
        );
        assert_eq!(lock(file, SQLITE_LOCK_EXCLUSIVE), SQLITE_READONLY);
        assert_eq!(read(file, dst, 4, 0x1_0000_0001), SQLITE_IOERR_SHORT_READ);
        assert_eq!(b, [7, 7, 0, 0]);
        assert_eq!(read(file, dst, 4, i64::MAX), SQLITE_IOERR_READ);
        assert_eq!(read(file, dst, 4, -1), SQLITE_IOERR_READ);
        drop(lease);
        let _new = register(7, 0x1_0000_0003).unwrap();
        assert_eq!(read(file, dst, 2, 0x1_0000_0001), SQLITE_IOERR_READ);
        assert_eq!(counters(), (0, 0));
        close(file);
    }
}
