//! Scoped native pack handles. A path alone never opts a disk reader into the VFS.
use super::pool::ReaderPool;
use std::{
    cell::RefCell,
    collections::HashMap,
    marker::PhantomData,
    path::Path,
    rc::Rc,
    sync::{
        Arc, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Key(u32, u64);
struct Entry {
    key: Key,
    pool: Weak<ReaderPool>,
}
thread_local! { static LIVE: RefCell<HashMap<u32,Entry>> = RefCell::default(); }

/// Hold this guard on the VFS owner thread until its SQLite connections close.
pub struct PackHandle(Key, PhantomData<Rc<()>>);
impl PackHandle {
    pub fn register(id: u32) -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let generation = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| "pack generation exhausted")?;
        LIVE.with_borrow_mut(|live| {
            if id == 0 || live.contains_key(&id) {
                return Err("invalid or live pack handle".into());
            }
            let key = Key(id, generation);
            live.insert(
                id,
                Entry {
                    key,
                    pool: Weak::new(),
                },
            );
            Ok(Self(key, PhantomData))
        })
    }
}
impl Drop for PackHandle {
    fn drop(&mut self) {
        let _ = LIVE.try_with(|live| live.borrow_mut().remove(&self.0.0));
    }
}

pub(super) fn key(path: &Path) -> Option<Key> {
    let hex = path
        .to_str()?
        .strip_prefix("pack-")?
        .strip_suffix(".sqlite")?;
    if hex.len() != 8
        || !hex
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
    {
        return None;
    }
    let id = u32::from_str_radix(hex, 16).ok()?;
    LIVE.with_borrow(|live| live.get(&id).map(|e| e.key))
}
pub(crate) fn active(path: &Path) -> bool {
    key(path).is_some()
}
pub(super) fn get(key: Key) -> Option<Arc<ReaderPool>> {
    LIVE.with_borrow(|live| live.get(&key.0).filter(|e| e.key == key)?.pool.upgrade())
}
pub(super) fn put(key: Key, pool: &Arc<ReaderPool>) {
    LIVE.with_borrow_mut(|live| {
        if let Some(e) = live.get_mut(&key.0).filter(|e| e.key == key) {
            e.pool = Arc::downgrade(pool)
        }
    })
}
