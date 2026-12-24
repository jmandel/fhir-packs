#[cfg(not(target_arch = "wasm32"))]
pub use std::time::Instant;
#[cfg(not(target_arch = "wasm32"))]
pub fn utc_now() -> chrono::DateTime<chrono::Utc> {
    chrono::Utc::now()
}
#[cfg(not(target_arch = "wasm32"))]
pub fn uuid() -> uuid::Uuid {
    uuid::Uuid::new_v4()
}
#[cfg(target_arch = "wasm32")]
pub use portable::*;
#[cfg(target_arch = "wasm32")]
mod portable {
    use std::time::Duration;
    #[link(wasm_import_module = "env")]
    unsafe extern "C" {
        fn now_ms() -> i64;
        fn random_fill(dst: *mut u8, len: usize) -> i32;
    }
    #[derive(Debug, Copy, Clone, PartialOrd, Ord, PartialEq, Eq)]
    pub struct Instant(Duration);
    impl Instant {
        pub fn now() -> Self {
            thread_local! {static LAST:std::cell::Cell<u64>=const{std::cell::Cell::new(0)};}
            Self(Duration::from_millis(LAST.with(|last| {
                let n = last.get().max(unsafe { now_ms() }.max(0) as u64);
                last.set(n);
                n
            })))
        }
        pub fn elapsed(&self) -> Duration {
            Self::now().saturating_duration_since(*self)
        }
        pub fn saturating_duration_since(self, t: Self) -> Duration {
            self.0.saturating_sub(t.0)
        }
    }
    impl std::ops::Add<Duration> for Instant {
        type Output = Self;
        fn add(self, d: Duration) -> Self {
            Self(self.0.saturating_add(d))
        }
    }
    pub fn utc_now() -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::from_timestamp_millis(unsafe { now_ms() }).unwrap_or_default()
    }
    pub fn uuid() -> uuid::Uuid {
        let mut b = [0; 16];
        assert_eq!(unsafe { random_fill(b.as_mut_ptr(), 16) }, 0);
        uuid::Builder::from_random_bytes(b).into_uuid()
    }
}
