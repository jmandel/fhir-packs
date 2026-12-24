//! What one request may use before it is ended, so that it cannot take a server with it.
//!
//! [`within`] does something with a [`Budget`] on this thread, and takes it away at the end. Whatever can go on for long
//! there, or takes much memory, calls [`look`]: for each element, value, message or piece of an answer. **A function that
//! looks can be ended there**, and with it everything that called it: once the budget is spent, `look` unwinds to `within`,
//! and does so again whenever it is asked. Without a budget, as on the command line, it does nothing.
//!
//! It unwinds, instead of returning an error, because then nothing that is only half worked out can be taken for a result
//! and be kept for other requests. For what requests share there are three rules:
//!
//! - It is kept when it is complete, and never before.
//! - Nobody looks while holding a lock on it, or in what a `LazyLock` or `OnceLock` runs: those would be of no use to others afterwards.
//! - What others wait for, or what takes several threads, is made [`apart`]. It is finished, and counts for nobody.

use crate::memory::{self, Thread};
use std::cell::{Cell, RefCell};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};

/// The clock and the memory are looked at once for so many calls.
const SELDOM: u32 = 256;
/// The system is asked what the program holds once for so many real looks, as that takes some microseconds.
const SELDOM_RESIDENT: u32 = 16;
/// Who ends when all requests together have too much: the one that has taken at least this part of what they may have.
const SHARE: usize = 16;

#[derive(Debug, Clone, Default)]
pub struct Budget {
    /// What the whole program may hold, in bytes, before a request that takes much of it is ended.
    pub memory: Option<usize>,
    /// How long it may take. What is made apart in that time counts, but is finished first.
    pub time: Option<Duration>,
    /// How many times it may look, for tests that end it at each place.
    pub looks: Option<u32>,
}

/// Why something was ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Spent {
    /// What it had taken, and what all together may have.
    Memory { taken: usize, limit: usize },
    Time(Duration),
    Looks(u32),
}

struct Purse {
    budget: Budget,
    /// When its time is up.
    end: Option<Instant>,
    thread: Thread,
    before: isize,
    spent: Option<Spent>,
    /// The memory that this thread took for what was made apart.
    apart: isize,
    /// Real looks since the system was asked last.
    seldom: u32,
}

thread_local! {
    /// Calls until the next real look. It stays at the largest number while there is no budget.
    static CALLS: Cell<u32> = const { Cell::new(u32::MAX) };
    static PURSE: RefCell<Option<Purse>> = const { RefCell::new(None) };
}

/// Does something with a budget. Panics go through, and what was done before that lasts.
pub fn within<T>(budget: Budget, work: impl FnOnce() -> T) -> Result<T, Spent> {
    /// Also if it panics, the next one on this thread begins without.
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            CALLS.set(u32::MAX);
            PURSE.take();
        }
    }
    let thread = Thread::current();
    CALLS.set(budget.looks.unwrap_or(SELDOM));
    #[cfg(not(target_arch = "wasm32"))]
    let end = budget.time.and_then(|time| Instant::now().checked_add(time));
    #[cfg(target_arch = "wasm32")]
    let end = None;
    PURSE.set(Some(Purse { budget, end, thread, before: thread.taken(), spent: None, apart: 0, seldom: 0 }));
    let end = End;
    let done = catch_unwind(AssertUnwindSafe(work));
    drop(end);
    done.or_else(|reason| match reason.downcast::<Spent>() {
        Ok(spent) => Err(*spent),
        Err(other) => resume_unwind(other),
    })
}

/// Does something without the budget of this thread, and counts nothing of it: not its memory either, as others have it as well.
pub fn apart<T>(work: impl FnOnce() -> T) -> T {
    let calls = CALLS.replace(u32::MAX);
    let before = PURSE.take();
    /// The same after a panic.
    struct Back(u32, Option<Purse>, isize);
    impl Drop for Back {
        fn drop(&mut self) {
            CALLS.set(self.0);
            PURSE.set(self.1.take().map(|p| Purse { apart: p.apart + p.thread.taken() - self.2, ..p }));
        }
    }
    let taken = before.as_ref().map_or(0, |p| p.thread.taken());
    let _back = Back(calls, before, taken);
    work()
}

/// From here on this thread writes the answer. It may have a little more, so that what is all but done is not ended.
pub fn for_answer() {
    PURSE.with_borrow_mut(|purse| {
        let Some(p) = purse else { return };
        p.budget.memory.iter_mut().for_each(|limit| *limit += *limit / 16);
        p.end = p.end.zip(p.budget.time).and_then(|(end, time)| end.checked_add(time / 16));
    });
}

/// For whoever starts threads: they have no budget, so this has to be [`apart`], or where there is none.
pub fn check_none() {
    debug_assert!(PURSE.with_borrow(Option::is_none), "a thread that is started here would have no budget");
}

/// Ends what this thread does if its budget is spent.
#[inline]
pub fn look() {
    let left = CALLS.get() - 1;
    CALLS.set(left);
    if left == 0 {
        look_closely();
    }
}

#[cold]
fn look_closely() {
    let spent = PURSE.with_borrow_mut(|purse| {
        let Some(p) = purse else {
            CALLS.set(u32::MAX);
            return None;
        };
        if p.spent.is_none() {
            let by_memory = || p.budget.memory.and_then(|limit| {
                let taken = usize::try_from(p.thread.taken() - p.before - p.apart).unwrap_or(0);
                let is_too_much = memory::used()? > limit || {
                    p.seldom = (p.seldom + 1) % SELDOM_RESIDENT;
                    p.seldom == 0 && taken >= limit / SHARE && has_too_much(limit + limit / 16)
                };
                (is_too_much && taken >= limit / SHARE).then_some(Spent::Memory { taken, limit })
            });
            #[cfg(not(target_arch = "wasm32"))]
            let by_time = || p.budget.time.filter(|_| p.end.is_some_and(|end| Instant::now() >= end)).map(Spent::Time);
            #[cfg(target_arch = "wasm32")]
            let by_time = || None;
            p.spent = p.budget.looks.map(Spent::Looks).or_else(by_memory).or_else(by_time);
        }
        // Whoever has caught it by mistake does not get far.
        CALLS.set(if p.spent.is_some() { 1 } else { SELDOM });
        p.spent.clone()
    });
    if let Some(spent) = spent {
        // Nothing is printed: this is no fault.
        resume_unwind(Box::new(spent));
    }
}

/// Whether the program holds more than this for the system, which also counts what is free inside it. That is given back first.
fn has_too_much(limit: usize) -> bool {
    let is_above = || memory::resident().is_some_and(|r| r > limit);
    is_above() && {
        memory::give_back();
        is_above()
    }
}

/// What the system lets this program have: the memory of the machine, or of the container if that is less.
pub fn of_the_system() -> Option<usize> {
    let number = |path: &str| std::fs::read_to_string(path).ok()?.trim().parse::<usize>().ok();
    let machine = || {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        let line = text.lines().find_map(|l| l.strip_prefix("MemTotal:"))?;
        Some(line.trim().strip_suffix("kB")?.trim().parse::<usize>().ok()? << 10)
    };
    // A container sees its own group at the top. Without one, each of the groups above can have a limit.
    let groups = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    let own = groups.lines().find_map(|l| l.strip_prefix("0::")).unwrap_or("/");
    let above = std::path::Path::new(own).ancestors().filter_map(|a| number(&format!("/sys/fs/cgroup{}/memory.max", a.display())));
    let older = number("/sys/fs/cgroup/memory/memory.limit_in_bytes");
    above.chain(older).chain(machine()).min()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn looks(n: u32) -> Budget {
        Budget { looks: Some(n), ..Budget::default() }
    }

    #[test]
    fn ends_at_a_look_and_at_every_later_one() {
        look();
        let mut count = 0;
        let work = |count: &mut u32| {
            for _ in 0..5 {
                *count += 1;
                look();
            }
        };
        assert_eq!(within(looks(3), || work(&mut count)), Err(Spent::Looks(3)));
        assert_eq!(count, 3);
        assert_eq!(within(looks(6), || work(&mut count)), Ok(()));
        // Who catches it is ended at the next look.
        let caught = within(looks(2), || {
            let first = catch_unwind(|| (0..5).for_each(|_| look()));
            assert!(first.is_err());
            look();
        });
        assert_eq!(caught, Err(Spent::Looks(2)));
        // Nothing is left of it.
        (0..1000).for_each(|_| look());
    }

    #[test]
    fn has_none_for_what_is_made_apart() {
        let work = || {
            look();
            assert_eq!(apart(|| (0..1000).map(|_| look()).count()), 1000);
            let panic = catch_unwind(|| apart(|| panic!("as a test")));
            assert!(panic.is_err());
            look();
            look();
        };
        assert_eq!(within(looks(4), work), Ok(()));
        assert_eq!(within(looks(3), work), Err(Spent::Looks(3)));
    }

    #[test]
    fn ends_when_the_time_is_up() {
        let time = Duration::from_millis(20);
        let budget = Budget { time: Some(time), ..Budget::default() };
        let begin = Instant::now();
        let ended = within(budget.clone(), || loop {
            look();
        });
        assert_eq!(ended, Err(Spent::Time(time)));
        assert!(begin.elapsed() >= time);
        // What is made apart is finished before that.
        let mut is_made = false;
        let ended = within(budget.clone(), || {
            apart(|| {
                std::thread::sleep(time);
                (0..1000).for_each(|_| look());
                is_made = true;
            });
            (0..1000).for_each(|_| look());
        });
        assert_eq!((ended, is_made), (Err(Spent::Time(time)), true));
        assert_eq!(within(Budget { time: Some(Duration::MAX), ..budget }, || (0..1000).for_each(|_| look())), Ok(()));
    }

    #[test]
    fn lets_a_panic_through() {
        assert!(catch_unwind(|| within(looks(9), || panic!("as a test"))).is_err());
        assert!(PURSE.with_borrow(Option::is_none));
    }

    #[test]
    fn ends_who_takes_much_when_all_have_too_much() {
        let limit = memory::used().map(|used| used + (64 << 20));
        let work = |step: usize| {
            let mut all = Vec::new();
            for _ in 0..100 << 20 >> 16 {
                all.push(vec![1u8; step]);
                (0..SELDOM).for_each(|_| look());
            }
        };
        // Only a program that counts its memory can do this.
        if let Some(limit) = limit {
            assert!(matches!(within(Budget { memory: Some(limit), ..Budget::default() }, || work(64 << 10)), Err(Spent::Memory { .. })));
        }
        assert_eq!(within(Budget { memory: Some(1), ..Budget::default() }, || work(0)), Ok(()));
    }
}
