//! Tells on standard error where a request goes on for long, or takes much memory, without a look at its budget: it could not be ended there.
//! And for each request the longest time and the most memory between two looks, which should not grow with the content.
//! Only with the feature `gaps`; `tools/server/gaps.sh` makes such a program and uses it.
//!
//! Own texts: this is only for us.

use crate::memory::{from_here, Thread};
use std::backtrace::Backtrace;
use std::cell::{Cell, RefCell};
use std::panic::Location;
use std::time::{Duration, Instant};

/// From one look to the next: how long, and how many MB. What is free again by then counts too.
const NEXT: (Duration, isize) = (Duration::from_millis(300), 24);
/// The same for looks that really compare, which are fewer.
const REAL: (Duration, isize) = (Duration::from_secs(1), 32);

type Place = &'static Location<'static>;

#[derive(Clone, Copy)]
struct Look {
    at: Instant,
    /// What this thread had taken by then, with what it said that it was about to take.
    taken: isize,
    place: Place,
}

/// The longest and the largest step of a budget, with the looks before and after it.
#[derive(Default)]
struct Most {
    long: (Duration, Option<(Place, Place)>),
    much: (isize, Option<(Place, Place)>),
}

thread_local! {
    /// None without a budget.
    static LAST: Cell<Option<Look>> = const { Cell::new(None) };
    static LAST_REAL: Cell<Option<Look>> = const { Cell::new(None) };
    /// The most that it had taken at any time since the last real look.
    static HIGHEST: Cell<isize> = const { Cell::new(isize::MIN) };
    static MOST: RefCell<Most> = RefCell::default();
}

/// For the time of a budget. The look at its end tells what came after the last one.
#[track_caller]
pub fn begin() -> impl Drop {
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            look();
            set(None);
            let Most { long, much } = MOST.take();
            let of = |places: Option<(Place, Place)>| places.map(|(a, b)| format!("from {a} to {b}")).unwrap_or_default();
            eprintln!("MOST {} kB {} | {} ms {}", much.0 >> 10, of(much.1), long.0.as_millis(), of(long.1));
        }
    }
    MOST.take();
    from_here();
    set(Some(now(Location::caller())));
    End
}

/// For the time of what is made without the budget. What was before it counts, and it begins anew afterwards.
#[track_caller]
pub fn apart() -> impl Drop {
    struct Back(Option<Place>);
    impl Drop for Back {
        fn drop(&mut self) {
            from_here();
            set(self.0.map(now));
        }
    }
    look();
    let place = LAST.take().map(|l| l.place);
    set(None);
    Back(place)
}

/// The next step takes so much, and it was asked whether there is room for it.
pub fn expect(bytes: usize) {
    for last in [&LAST, &LAST_REAL] {
        last.set(last.get().map(|l| Look { taken: l.taken.saturating_add_unsigned(bytes), ..l }));
    }
}

#[track_caller]
pub fn look() {
    let Some(last) = LAST.get() else { return };
    let highest = from_here();
    HIGHEST.set(HIGHEST.get().max(highest));
    let next = now(Location::caller());
    MOST.with_borrow_mut(|most| {
        let places = Some((last.place, next.place));
        if next.at - last.at > most.long.0 {
            most.long = (next.at - last.at, places);
        }
        if highest - last.taken > most.much.0 {
            most.much = (highest - last.taken, places);
        }
    });
    LAST.set(Some(told(last, next, highest, NEXT, "GAP")));
}

/// Where the clock and the memory are really compared.
pub fn look_closely() {
    if let (Some(next), Some(last)) = (LAST.get(), LAST_REAL.get()) {
        LAST_REAL.set(Some(told(last, now(next.place), HIGHEST.replace(isize::MIN), REAL, "GAP between real looks,")));
    }
}

fn told(last: Look, next: Look, highest: isize, (long, much): (Duration, isize), what: &str) -> Look {
    let (took, more) = (next.at - last.at, (highest - last.taken) >> 20);
    if took < long && more < much {
        return next;
    }
    eprintln!("{what} {:.2} s {more} MB from {} to {}\n{}", took.as_secs_f64(), last.place, next.place, Backtrace::force_capture());
    // What this took is not of the next one.
    from_here();
    now(next.place)
}

fn set(look: Option<Look>) {
    LAST.set(look);
    LAST_REAL.set(look);
    HIGHEST.set(isize::MIN);
}

fn now(place: Place) -> Look {
    Look { at: Instant::now(), taken: Thread::current().taken(), place }
}
