//! The time. It can be set for the whole process, to repeat a comparison with what another program said at that time.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since 1970, or 0 for the clock of the machine.
static SET: AtomicU64 = AtomicU64::new(0);

/// Says what time it is from now on, in seconds since 1970.
pub fn set(seconds: u64) {
    SET.store(seconds, Relaxed);
}

/// The time since 1970.
pub fn now() -> Duration {
    match SET.load(Relaxed) {
        #[cfg(target_arch = "wasm32")]
        0 => Duration::ZERO,
        #[cfg(not(target_arch = "wasm32"))]
        0 => SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default(),
        seconds => Duration::from_secs(seconds),
    }
}
