//! Faults on purpose, for tests: at each place that catches what fails, something can be made to fail, to see that this ends in an
//! error and that nothing else is said that is not true. Only for tests and with the feature `faults`, never in a release.

use std::cell::{Cell, RefCell};
use std::panic::Location;

/// Which of the places that are passed fails, counted from 0, and whether it does so after its work and not before it.
pub type Fault = (usize, bool);

thread_local! {
    static WANTED: Cell<Option<Fault>> = const { Cell::new(None) };
    static MADE: Cell<bool> = const { Cell::new(false) };
    static PASSED: RefCell<Vec<&'static Location<'static>>> = const { RefCell::new(Vec::new()) };
}

/// Does something with a fault, or with none, and gives the places that were passed, and whether the fault was made: there is none after
/// work that failed itself.
pub fn with<T>(fault: Option<Fault>, work: impl FnOnce() -> T) -> (T, Vec<&'static Location<'static>>, bool) {
    WANTED.set(fault);
    MADE.set(false);
    PASSED.take();
    let result = work();
    WANTED.set(None);
    (result, PASSED.take(), MADE.get())
}

/// What fails here says this.
// Own text: only tests and tools/faults.py see it.
pub const TEXT: &str = "a fault on purpose";

/// Does something at a place that catches what fails.
#[track_caller]
pub(crate) fn around<T, E: From<String>>(work: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    let place = Location::caller();
    let number = PASSED.with_borrow_mut(|passed| {
        passed.push(place);
        passed.len() - 1
    });
    let fails = |late: bool| {
        if WANTED.get() != Some((number, late)) {
            return Ok(());
        }
        MADE.set(true);
        Err(E::from(TEXT.to_string()))
    };
    fails(false)?;
    let result = work()?;
    fails(true)?;
    Ok(result)
}
