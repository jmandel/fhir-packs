//! Request-local measurements collected only for opt-in point timing.
use crate::clock::Instant;
use std::cell::Cell;
use std::time::Duration;

#[derive(Clone, Copy, Default)]
pub struct EditionTiming {
    pub checkout: Duration,
    pub open: Duration,
    pub resolve: Duration,
    pub probe: Duration,
}

thread_local! {
    static ED_TIMING: Cell<Option<EditionTiming>> = const { Cell::new(None) };
}

#[doc(hidden)]
pub fn with_edition_timing<T>(f: impl FnOnce() -> T) -> (T, EditionTiming) {
    struct Restore(Option<EditionTiming>);
    impl Drop for Restore {
        fn drop(&mut self) {
            ED_TIMING.set(self.0);
        }
    }

    let _restore = Restore(ED_TIMING.replace(Some(EditionTiming::default())));
    (f(), ED_TIMING.get().unwrap_or_default())
}

pub(crate) fn measure<T>(
    metric: fn(&mut EditionTiming) -> &mut Duration,
    f: impl FnOnce() -> T,
) -> T {
    if ED_TIMING.get().is_none() {
        return f();
    }
    let started = Instant::now();
    let value = f();
    if let Some(mut timing) = ED_TIMING.get() {
        *metric(&mut timing) += started.elapsed();
        ED_TIMING.set(Some(timing));
    }
    value
}
