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

#[cfg(feature = "gaps")]
mod gaps;

use crate::memory::{self, Thread};
use std::cell::{Cell, RefCell};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The clock and the memory are looked at once for so many calls.
const SELDOM: u32 = 256;
/// The system is asked what the program holds once for so many real looks, as that takes some microseconds.
const SELDOM_RESIDENT: u32 = 16;
/// The next look is a real one when a thread has taken so many bytes since the last one, however few looks that were.
const MUCH: usize = 1 << 20;
/// Who ends when all requests together have too much: the one that has taken at least this part of what they may have.
const SHARE: usize = 16;

#[derive(Debug, Clone, Default)]
pub struct Budget {
    /// What the whole program may hold, in bytes, before a request that takes much of it is ended.
    pub memory: Option<usize>,
    /// How long it may take. What is made apart in that time counts, but is finished first.
    pub time: Option<Duration>,
    /// After this time its thread goes on with a lower priority, and is of no use for others then ([`is_slowed`]).
    pub slow: Option<Duration>,
    /// It is ended when this is set, as nobody waits for it any more.
    pub gone: Option<Arc<AtomicBool>>,
    /// It is ended when this is set, as others need its thread.
    pub yields: Option<Arc<AtomicBool>>,
    /// How long its answer may be, in bytes.
    pub answer: Option<usize>,
    /// How many times it may look, for tests that end it at each place.
    pub looks: Option<u32>,
}

/// Why something was ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Spent {
    /// What it had taken, and what all together may have.
    Memory { taken: usize, limit: usize },
    /// The answer would be longer than this.
    Answer(usize),
    Time(Duration),
    Gone,
    /// After this time, for another one.
    Yielded(Duration),
    Looks(u32),
}

struct Purse {
    budget: Budget,
    #[cfg(not(target_arch = "wasm32"))]
    begun: Instant,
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
    /// Bytes that somebody is about to take at once.
    static WANTED: Cell<usize> = const { Cell::new(0) };
    /// Bytes that this thread may take until the next look is a real one. The largest number is for tests, which count the looks.
    static ROOM: Cell<usize> = const { Cell::new(MUCH) };
    static IS_SLOWED: Cell<bool> = const { Cell::new(false) };
    static PURSE: RefCell<Option<Purse>> = const { RefCell::new(None) };
    /// When its time is up. It is known also to what is made apart.
    static END: Cell<Option<Instant>> = const { Cell::new(None) };
    /// How long it has waited for answers that did not come.
    static LOST: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

/// Does something with a budget. Panics go through, and what was done before that lasts.
pub fn within<T>(budget: Budget, work: impl FnOnce() -> T) -> Result<T, Spent> {
    /// Also if it panics, the next one on this thread begins without.
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            CALLS.set(u32::MAX);
            WANTED.set(0);
            ROOM.set(MUCH);
            PURSE.take();
            END.set(None);
        }
    }
    let thread = Thread::current();
    #[cfg(feature = "gaps")]
    let _gaps = gaps::begin();
    CALLS.set(budget.looks.unwrap_or(SELDOM));
    ROOM.set(if budget.looks.is_some() { usize::MAX } else { MUCH });
    #[cfg(not(target_arch = "wasm32"))]
    END.set(budget.time.and_then(|time| Instant::now().checked_add(time)));
    #[cfg(target_arch = "wasm32")]
    END.set(None);
    LOST.set(Duration::ZERO);
    PURSE.set(Some(Purse {
        budget,
        #[cfg(not(target_arch = "wasm32"))]
        begun: Instant::now(),
        thread,
        before: thread.taken(),
        spent: None,
        apart: 0,
        seldom: 0,
    }));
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
            after_waiting();
        }
    }
    let taken = before.as_ref().map_or(0, |p| p.thread.taken());
    let _back = Back(calls, before, taken);
    #[cfg(feature = "gaps")]
    let _gaps = gaps::apart();
    work()
}

/// From here on this thread writes the answer. It may have a little more, so that what is all but done is not ended.
pub fn for_answer() {
    PURSE.with_borrow_mut(|purse| {
        let Some(p) = purse else { return };
        p.budget.memory.iter_mut().for_each(|limit| *limit += *limit / 16);
        END.set(END.get().zip(p.budget.time).and_then(|(end, time)| end.checked_add(time / 16)));
    });
}

/// How long this thread may wait for one answer, if its time has a limit: half of what is left, so that there is some to go on
/// without the answer. After a third was lost it waits no more, as others will not come either.
pub fn patience() -> Option<Duration> {
    #[cfg(target_arch = "wasm32")]
    {
        return None;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let left = END.get()?.saturating_duration_since(Instant::now());
        let lost = LOST.get();
        Some(if lost >= (left + lost) / 3 { Duration::ZERO } else { left / 2 })
    }
}

/// An answer did not come.
pub fn has_lost(time: Duration) {
    LOST.set(LOST.get() + time);
}

/// Whoever has waited does little and looks seldom. If the time is up, the next look is a real one.
pub fn after_waiting() {
    #[cfg(not(target_arch = "wasm32"))]
    if CALLS.get() != u32::MAX && END.get().is_some_and(|end| Instant::now() >= end) {
        CALLS.set(1);
    }
}

/// For whoever starts threads: they have no budget, so this has to be [`apart`], or where there is none.
pub fn check_none() {
    debug_assert!(PURSE.with_borrow(Option::is_none), "a thread that is started here would have no budget");
}

/// Ends what this thread does if its budget is spent.
#[inline]
#[cfg_attr(feature = "gaps", track_caller)]
pub fn look() {
    #[cfg(feature = "gaps")]
    gaps::look();
    let left = CALLS.get() - 1;
    CALLS.set(left);
    if left == 0 {
        look_closely();
    }
}

/// Adds to a list that grows with the content. Whatever makes things from it uses this, [`extend`] or [`copy`], so that no loop can forget to look,
/// and a list that has to be moved to twice its room is not moved if there is none.
#[inline]
#[cfg_attr(feature = "gaps", track_caller)]
pub fn push<T>(list: &mut Vec<T>, item: T) {
    look();
    if list.len() == list.capacity() {
        look_for_room::<T>(list.len());
    }
    list.push(item);
}

#[cfg_attr(feature = "gaps", track_caller)]
pub fn extend<T>(list: &mut Vec<T>, items: impl IntoIterator<Item = T>) {
    for item in items {
        push(list, item);
    }
}

#[cfg_attr(feature = "gaps", track_caller)]
pub fn collect<T>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut list = Vec::new();
    extend(&mut list, items);
    list
}

#[cfg_attr(feature = "gaps", track_caller)]
pub fn copy<T: Clone>(items: &[T]) -> Vec<T> {
    look();
    look_for_room::<T>(items.len());
    items.to_vec()
}

/// Before a place for so many items is taken at once.
#[inline]
#[cfg_attr(feature = "gaps", track_caller)]
pub fn look_for_room<T>(items: usize) {
    let bytes = items.saturating_mul(size_of::<T>());
    if bytes >= MUCH {
        look_before(bytes);
    }
}

/// The same before something is added to a set, or to a map from one half of `T` to the other. It has to be made anew when it is full.
pub fn look_for_table<T>(len: usize, capacity: usize) {
    look();
    if len == capacity {
        look_for_room::<T>(2 * len);
    }
}

/// Adds to a set that has something for each element or message.
pub fn insert<T: Eq + std::hash::Hash>(set: &mut std::collections::HashSet<T>, item: T) -> bool {
    look_for_table::<T>(set.len(), set.capacity());
    set.insert(item)
}

/// Makes room for so many bytes more in a text that becomes long.
pub fn grow(text: &mut String, more: usize) {
    look();
    let wanted = text.len() + more;
    if wanted > text.capacity() {
        look_for_room::<u8>(wanted.max(2 * text.capacity()));
        text.reserve(more);
    }
}

/// A field for what is large, and copied in lists: each copy is a look.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Copied;

impl Clone for Copied {
    #[cfg_attr(feature = "gaps", track_caller)]
    fn clone(&self) -> Copied {
        look();
        Copied
    }
}

/// The allocator says how much a thread has taken, now and then. This may not allocate, and nothing here is ever freed.
pub(crate) fn has_taken(bytes: usize) {
    let left = ROOM.get();
    if CALLS.get() == u32::MAX || left == usize::MAX {
        return;
    }
    ROOM.set(left.saturating_sub(bytes));
    if left <= bytes {
        CALLS.set(1);
    }
}

/// The same after a step that has read, copied or compared so many bytes: one for each 4 KB, so that no more than 1 MB is taken
/// between two real looks, whether by many small steps or by a few large ones.
#[inline]
#[cfg_attr(feature = "gaps", track_caller)]
pub fn look_for(bytes: usize) {
    let steps = u32::try_from(bytes / 4096).unwrap_or(u32::MAX);
    let left = CALLS.get();
    if steps > 0 && left != u32::MAX {
        CALLS.set(left.saturating_sub(steps).max(1));
    }
    look();
}

/// The same before a step that takes so many bytes at once: it is ended if there is no room for them, instead of when they are taken.
#[cfg_attr(feature = "gaps", track_caller)]
pub fn look_before(bytes: usize) {
    WANTED.set(bytes);
    look_at_once();
    WANTED.set(0);
    #[cfg(feature = "gaps")]
    gaps::expect(bytes);
}

/// To be asked before an answer grows to so many bytes: more than it may have ends the request.
pub fn look_for_answer(bytes: usize) {
    look_for(bytes.min(MUCH));
    let most = PURSE.with_borrow_mut(|p| {
        let p = p.as_mut()?;
        let most = p.budget.answer.filter(|most| bytes > *most)?;
        p.spent = Some(Spent::Answer(most));
        CALLS.set(1);
        Some(most)
    });
    if most.is_some() {
        look();
    }
}

/// The same for a step that takes long by itself, such as a whole definition: 256 of them could be half a minute, so the clock is looked at each time.
#[cfg_attr(feature = "gaps", track_caller)]
pub fn look_at_once() {
    if PURSE.with_borrow(|p| p.as_ref().is_some_and(|p| p.budget.looks.is_none())) {
        CALLS.set(1);
    }
    look();
}

#[cold]
fn look_closely() {
    #[cfg(feature = "gaps")]
    gaps::look_closely();
    let spent = PURSE.with_borrow_mut(|purse| {
        let Some(p) = purse else {
            CALLS.set(u32::MAX);
            return None;
        };
        if p.spent.is_none() {
            let by_memory = || p.budget.memory.and_then(|limit| {
                let wanted = WANTED.get();
                let taken = usize::try_from(p.thread.taken() - p.before - p.apart).unwrap_or(0).saturating_add(wanted);
                let is_too_much = memory::used()?.saturating_add(wanted) > limit || {
                    p.seldom = (p.seldom + 1) % SELDOM_RESIDENT;
                    p.seldom == 0 && taken >= limit / SHARE && has_too_much(limit + limit / 16)
                };
                (is_too_much && taken >= limit / SHARE).then_some(Spent::Memory { taken, limit })
            });
            #[cfg(not(target_arch = "wasm32"))]
            let by_time = || p.budget.time.filter(|_| END.get().is_some_and(|end| Instant::now() >= end)).map(Spent::Time);
            #[cfg(target_arch = "wasm32")]
            let by_time = || None;
            let by_client = || p.budget.gone.as_ref().filter(|g| g.load(Ordering::Relaxed)).map(|_| Spent::Gone);
            #[cfg(not(target_arch = "wasm32"))]
            let by_others = || p.budget.yields.as_ref().filter(|y| y.load(Ordering::Relaxed)).map(|_| Spent::Yielded(p.begun.elapsed()));
            #[cfg(target_arch = "wasm32")]
            let by_others = || p.budget.yields.as_ref().filter(|y| y.load(Ordering::Relaxed)).map(|_| Spent::Yielded(Duration::ZERO));
            p.spent = p.budget.looks.map(Spent::Looks).or_else(by_memory).or_else(by_time).or_else(by_client).or_else(by_others);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if p.budget.slow.is_some_and(|slow| !IS_SLOWED.get() && p.begun.elapsed() >= slow) {
            IS_SLOWED.set(true);
            lower_priority();
        }
        // Whoever has caught it by mistake does not get far.
        CALLS.set(if p.spent.is_some() { 1 } else { SELDOM });
        if ROOM.get() != usize::MAX {
            ROOM.set(MUCH);
        }
        p.spent.clone()
    });
    if let Some(spent) = spent {
        // Nothing is printed: this is no fault.
        resume_unwind(Box::new(spent));
    }
}

/// Whether this thread has a lower priority since it worked on something slow. It cannot raise it again: the system lets nobody do that without a right.
pub fn is_slowed() -> bool {
    IS_SLOWED.get()
}

/// Share an absolute HTTP deadline and disconnect signal with nested validation.
#[cfg(not(target_arch = "wasm32"))]
pub fn controlled<T>(
    deadline: Instant,
    cancel: Arc<AtomicBool>,
    work: impl FnOnce() -> T,
) -> Result<T, Spent> {
    let time = deadline.saturating_duration_since(Instant::now());
    within(Budget { time: Some(time), gone: Some(cancel), ..Budget::default() }, || {
        END.set(Some(deadline));
        work()
    })
}

/// For this thread only. Others get about 30 times its share of the processors when all want them.
#[cfg(not(target_arch = "wasm32"))]
fn lower_priority() {
    #[cfg(target_os = "linux")]
    {
        extern "C" {
            fn setpriority(which: i32, who: u32, priority: i32) -> i32;
        }
        const PRIO_PROCESS: i32 = 0;
        // SAFETY: this is the function's type in C. It takes numbers and gives one back. For Linux, 0 is the thread that calls. If it is refused, all stays as it is.
        unsafe { setpriority(PRIO_PROCESS, 0, 15) };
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
        // One look is enough after a wait, and what is made apart knows how long it may wait.
        let ended = within(budget.clone(), || {
            apart(|| std::thread::sleep(patience().unwrap() * 2));
            look();
        });
        assert_eq!((ended, patience()), (Err(Spent::Time(time)), None));
        assert_eq!(within(Budget { time: Some(Duration::MAX), ..budget }, || (0..1000).for_each(|_| look())), Ok(()));
    }

    #[test]
    fn waits_for_half_of_the_time_and_then_no_more() {
        let minute = Duration::from_secs(60);
        let budget = Budget { time: Some(minute), ..Budget::default() };
        let about = |time: Duration| patience().is_some_and(|p| p <= time && p + Duration::from_secs(5) > time);
        let waits = |lost: u64| {
            has_lost(Duration::from_secs(lost));
            apart(patience)
        };
        let all = within(budget.clone(), || (about(minute / 2), waits(6).is_some_and(|p| !p.is_zero()), waits(30)));
        assert_eq!(all, Ok((true, true, Some(Duration::ZERO))));
        // The next one begins anew.
        assert_eq!(within(budget, || about(minute / 2)), Ok(true));
        assert_eq!(within(Budget::default(), patience), Ok(None));
    }

    #[test]
    fn ends_for_nobody_and_slows_down() {
        let gone = Arc::new(AtomicBool::new(false));
        let budget = Budget { gone: Some(gone.clone()), ..Budget::default() };
        let work = || (0..1000).for_each(|_| look());
        assert_eq!(within(budget.clone(), work), Ok(()));
        gone.store(true, Ordering::Relaxed);
        assert_eq!(within(budget, work), Err(Spent::Gone));
        assert!(matches!(within(Budget { yields: Some(gone), ..Budget::default() }, work), Err(Spent::Yielded(_))));
        // In threads of their own, as it lasts.
        let after = |slow: Duration| std::thread::spawn(move || {
            within(Budget { slow: Some(slow), ..Budget::default() }, || (0..1000).for_each(|_| look())).unwrap();
            // The 19th value: the name before it has a space here, or none.
            let stat = std::fs::read_to_string("/proc/thread-self/stat").unwrap_or_default();
            let nice = stat.rsplit(") ").next().and_then(|rest| rest.split(' ').nth(16)?.parse::<i32>().ok());
            (is_slowed(), nice)
        }).join().unwrap();
        let (is_slowed, usual) = after(Duration::MAX);
        assert!(!is_slowed);
        assert_eq!(after(Duration::ZERO), (true, usual.map(|n| n.max(15))));
    }

    #[test]
    fn looks_at_once_for_long_steps() {
        let budget = Budget { time: Some(Duration::ZERO), ..Budget::default() };
        let mut count = 0;
        let ended = within(budget.clone(), || for _ in 0..SELDOM / 2 {
            count += 1;
            look_at_once();
        });
        assert_eq!((ended, count), (Err(Spent::Time(Duration::ZERO)), 1));
        // A test counts each of them once.
        assert_eq!(within(looks(4), || (0..3).for_each(|_| look_at_once())), Ok(()));
        assert_eq!(within(looks(3), || (0..3).for_each(|_| look_at_once())), Err(Spent::Looks(3)));
        look_at_once();
    }

    #[test]
    fn looks_more_often_for_large_steps() {
        let budget = Budget { time: Some(Duration::ZERO), ..Budget::default() };
        let steps = |bytes: usize| {
            let mut count = 0;
            let ended = within(budget.clone(), || for _ in 0..1000 {
                count += 1;
                look_for(bytes);
            });
            assert_eq!(ended, Err(Spent::Time(Duration::ZERO)));
            count
        };
        // The first call of each is a real look, or not, but never more than so many are between two.
        assert!(steps(0) <= SELDOM && steps(1 << 16) <= SELDOM / 16 + 1 && steps(1 << 20) <= 2 && steps(usize::MAX) <= 2);
        look_for(usize::MAX);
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
            let before = |bytes: usize| within(Budget { memory: Some(limit), ..Budget::default() }, || look_before(bytes));
            assert_eq!(before(1 << 20), Ok(()));
            assert!(matches!(before(1 << 30), Err(Spent::Memory { taken, .. }) if taken >= 1 << 30));
            assert!(matches!(within(Budget { memory: Some(limit), ..Budget::default() }, || work(64 << 10)), Err(Spent::Memory { .. })));
        }
        assert_eq!(within(Budget { memory: Some(1), ..Budget::default() }, || work(0)), Ok(()));
    }
}
