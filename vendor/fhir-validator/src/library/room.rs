//! Room in memory for requests that come at the same time: a limit for all that the program holds, and waiting until
//! there is room.
//!
//! The limit is kept by three rules, and what is in use is counted by the allocator, not estimated:
//!
//! - A request says how much more it will need before it takes it. This is an estimate. It counts until the request has
//!   taken as much, or has ended.
//! - If there is no room for that, what is kept and not used at the moment is dropped, the oldest first. If that is not
//!   enough, the request waits until others have ended. While it waits it holds nothing: no context, no lock.
//! - The request that came first goes on first, and one that is alone goes on in any case. So each gets its turn, and
//!   what needs more than the limit is done by itself. If something becomes larger than was expected, it is finished, and
//!   the next one waits.
//!
//! A request whose context is there needs little. It waits for its turn, but not for others to end: otherwise a context that
//! is nearly as large as the limit could only be used by one request at a time.
//!
//! Large content waits for other large content, but not for the small requests that come all the time.

use crate::memory::{self, Thread};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

/// What an error says if there was no room for too long.
pub const NO_ROOM: &str = "The server has not enough memory for this request at the moment. Try again later";
/// What a request needs besides new contexts, and for each byte of its content.
const FOR_WORK: usize = 24 << 20;
const FOR_BYTE: usize = 12;
/// The same for a server, where the content can be of any kind. A value set whose codes all get messages takes 65 times, and
/// a server ends what takes far too much.
const FOR_BYTE_FROM_ANYBODY: usize = 80;
/// Content that needs less than this is read before there is room for the request, to find out what it needs.
/// For a server, that is 200 KB.
const UNASKED: usize = 48 << 20;
/// How often someone who waits looks, even if nobody has said that something has changed.
const TICK: Duration = Duration::from_millis(50);
/// Free memory goes back to the system if it is more than this part of the limit.
const WORTHWHILE: usize = 16;
/// How long to wait after that was of little use.
const SELDOM: Duration = Duration::from_secs(1);
/// What was used less than so many milliseconds ago is not dropped for large content: others will ask for it at once.
const LATELY: u64 = 10_000;
/// The lowest bits of the clock tell apart what is used in the same millisecond.
const COUNTED: u32 = 20;

/// What a request is about to take.
#[derive(Default)]
pub(super) struct Need {
    /// Bytes for new contexts.
    pub new: usize,
    /// When the contexts were last used that this request needs. They are not dropped for it.
    pub spared: [u64; 2],
    /// Whether it is for large content, and not for contexts.
    pub is_large: bool,
}

/// Something that keeps what can be made again.
pub(super) trait Keeper: Send + Sync {
    /// When the oldest that nobody uses was last used, and whether others are made from it: then it goes last. Those with the
    /// times in `spared` do not count.
    fn oldest(&self, spared: &[u64]) -> Option<(bool, u64)>;
    /// Drops the one that was last used then, unless somebody uses it now.
    fn drop_one(&self, used: u64);
    /// How many it has, and roughly how large they are. Only for programs that do not count memory.
    fn size(&self) -> (usize, usize);
}

pub struct Room {
    limit: usize,
    /// How long a request waits at most.
    patience: Option<Duration>,
    /// Given to what is used, so that the oldest can be found.
    clock: AtomicU64,
    since: Instant,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    /// In the order in which they came.
    works: Vec<Work>,
    next: u64,
    keepers: Vec<Weak<dyn Keeper>>,
}

struct Work {
    number: u64,
    thread: Thread,
    /// What the thread had taken when it said last what it needs.
    before: isize,
    expected: usize,
    phase: Phase,
    /// Whether it had to ask before its content was read. Others need not wait for their turn behind it.
    is_large: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// It waits for something else than room, and takes nothing: nobody has to wait for it.
    Aside,
    /// It waits for room.
    Waiting,
    /// It works, and makes contexts or something else.
    Making,
    Working,
}

impl Work {
    fn taken(&self) -> usize {
        usize::try_from(self.thread.taken() - self.before).unwrap_or(0)
    }

    /// What is still to come.
    fn left(&self) -> usize {
        self.expected.saturating_sub(self.taken())
    }
}

/// The place of a request among those that are worked on, until it is dropped. It belongs to one thread.
pub struct Place {
    room: Arc<Room>,
    number: u64,
    /// Set if nobody needs the result any more.
    is_gone: Arc<AtomicBool>,
    was_refused: AtomicBool,
}

/// What the memory is used for.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Use {
    pub used: usize,
    pub limit: usize,
    /// Requests that make contexts, that do something else, and that wait. With what they have taken since they began.
    pub making: (usize, usize),
    pub running: (usize, usize),
    pub waiting: usize,
    /// Contexts that are kept, whether in use or not.
    pub kept: usize,
}

impl std::fmt::Display for Use {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let mb = |n: usize| n >> 20;
        write!(f, "{} MB in use", mb(self.used))?;
        if self.limit < usize::MAX {
            write!(f, ", limit {}", mb(self.limit))?;
        }
        let ((m, made), (r, ran)) = (self.making, self.running);
        write!(f, "; {m} requests make contexts and took {} MB, {r} run and took {}, {} wait; {} contexts kept", mb(made), mb(ran), self.waiting, self.kept)
    }
}

impl Room {
    /// `limit` is in bytes. With `usize::MAX` nobody ever waits.
    pub fn new(limit: usize, patience: Option<Duration>) -> Arc<Room> {
        let state = Mutex::default();
        let room = Arc::new(Room { limit, patience, clock: AtomicU64::new(1), since: Instant::now(), state, changed: Condvar::new() });
        if limit < usize::MAX && memory::used().is_some() {
            let weak = Arc::downgrade(&room);
            let tidy = std::thread::Builder::new().name("memory".into()).stack_size(256 << 10).spawn(move || tidy(&weak));
            // Without it, more stays with the process.
            drop(tidy);
        }
        room
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// No two of these are the same.
    pub(super) fn now(&self) -> u64 {
        let count = self.clock.fetch_add(1, Ordering::Relaxed);
        self.milliseconds() << COUNTED | count & ((1 << COUNTED) - 1)
    }

    fn milliseconds(&self) -> u64 {
        self.since.elapsed().as_millis() as u64
    }

    fn was_used_lately(&self, used: u64) -> bool {
        self.milliseconds().saturating_sub(used >> COUNTED) < LATELY
    }

    /// The limit while large content is worked on. What small requests need stays beside it.
    fn most(&self) -> usize {
        self.limit.saturating_add(self.limit / 4)
    }

    /// Drops what may go for the large content that is being worked on, as it takes more and more.
    fn drop_for_large(&self) {
        loop {
            let state = self.state();
            let used = self.used(&state);
            let is_large = |w: &Work| w.is_large && matches!(w.phase, Phase::Making | Phase::Working);
            if used <= self.limit || !state.works.iter().any(is_large) {
                return;
            }
            let Some(((_, last), keeper)) = self.oldest(&state, &[]) else { return };
            if used <= self.most() && self.was_used_lately(last) {
                return;
            }
            drop(state);
            keeper.drop_one(last);
        }
    }

    pub(super) fn add_keeper(&self, keeper: Weak<dyn Keeper>) {
        let mut state = self.state();
        state.keepers.retain(|k| k.strong_count() > 0);
        state.keepers.push(keeper);
    }

    /// A place for the request that this thread works on. `size` is that of its content; if that is large, this waits.
    /// Setting `is_gone` ends the waiting. An error means that there was no room for too long.
    pub fn enter(self: &Arc<Room>, size: usize, is_gone: Arc<AtomicBool>) -> Result<Place, String> {
        let for_byte = if self.patience.is_some() { FOR_BYTE_FROM_ANYBODY } else { FOR_BYTE };
        let expected = FOR_WORK.saturating_add(size.saturating_mul(for_byte));
        let is_large = expected > UNASKED;
        let thread = Thread::current();
        let mut state = self.state();
        let number = state.next;
        state.next += 1;
        state.works.push(Work { number, thread, before: thread.taken(), expected: 0, phase: Phase::Working, is_large });
        drop(state);
        let place = Place { room: self.clone(), number, is_gone, was_refused: AtomicBool::new(false) };
        if is_large {
            place.wait_for(&|| Need { new: expected, is_large: true, ..Need::default() })?;
        } else {
            place.work(&mut self.state()).expected = expected;
        }
        Ok(place)
    }

    pub fn uses(&self) -> Use {
        let state = self.state();
        let mut found = Use { used: self.used(&state), limit: self.limit, ..Use::default() };
        for w in &state.works {
            let kind = match w.phase {
                Phase::Aside | Phase::Waiting => {
                    found.waiting += 1;
                    continue;
                }
                Phase::Making => &mut found.making,
                Phase::Working => &mut found.running,
            };
            *kind = (kind.0 + 1, kind.1 + w.taken());
        }
        found.kept = state.keepers.iter().filter_map(Weak::upgrade).map(|k| k.size().0).sum();
        found
    }

    fn used(&self, state: &State) -> usize {
        memory::used().unwrap_or_else(|| state.keepers.iter().filter_map(Weak::upgrade).map(|k| k.size().1).sum())
    }

    /// What can be dropped, and who has it.
    fn oldest(&self, state: &State, spared: &[u64]) -> Option<((bool, u64), Arc<dyn Keeper>)> {
        let keepers = state.keepers.iter().filter_map(Weak::upgrade);
        keepers.filter_map(|k| Some((k.oldest(spared)?, k))).min_by_key(|(used, _)| *used)
    }
}

/// Gives back what is free while the process is above the limit, and once when nobody works any more, until the room is dropped.
fn tidy(room: &Weak<Room>) {
    let mut pause = TICK;
    let mut done = 0;
    loop {
        std::thread::sleep(pause);
        pause = TICK;
        let Some(room) = room.upgrade() else { return };
        room.drop_for_large();
        let (Some(resident), Some(used)) = (memory::resident(), memory::used()) else { return };
        let worthwhile = room.limit / WORTHWHILE;
        let begun = {
            let state = room.state();
            (state.works.is_empty() && state.next != done).then_some(state.next)
        };
        if (resident > room.limit || begun.is_some()) && resident.saturating_sub(used) > worthwhile {
            done = begun.unwrap_or(done);
            let start = Instant::now();
            memory::give_back();
            // Never more than a tenth of the time, as others may have to wait. And seldom if it is of little use: what is free
            // may lie between what is in use.
            pause += start.elapsed() * 9;
            if memory::resident().is_some_and(|now| now + worthwhile > resident) {
                pause += SELDOM;
            }
        }
    }
}

impl Place {
    /// Waits until there is room for what is needed besides what was expected until now. `need` is asked again while this
    /// waits, as another request may have made in the meantime what is missing. Whoever calls this must hold nothing that
    /// others need.
    pub(super) fn wait_for(&self, need: &dyn Fn() -> Need) -> Result<(), String> {
        let room = &*self.room;
        let end = room.patience.map(|p| Instant::now() + p);
        let mut state = room.state();
        self.work(&mut state).phase = Phase::Waiting;
        loop {
            let Need { new, spared, is_large } = need();
            let own = self.work(&mut state);
            let (expected, comes_last) = (own.left().saturating_add(new), own.is_large);
            let first = state.works.iter().find(|w| w.phase == Phase::Waiting && (comes_last || !w.is_large));
            if room.limit == usize::MAX || first.is_some_and(|w| w.number == self.number) {
                let others = || state.works.iter().filter(|w| matches!(w.phase, Phase::Making | Phase::Working));
                // What large content takes is a guess, and often far too high. Only other large content waits because of it.
                let promised: usize = others().filter(|w| is_large || !w.is_large).map(Work::left).sum();
                let (asked, limit) = match is_large {
                    true => (expected, room.limit),
                    false if comes_last => (new, room.most()),
                    false if others().any(|w| w.is_large) => (expected, room.most()),
                    false => (expected, room.limit),
                };
                if room.used(&state).saturating_add(promised).saturating_add(asked) <= limit {
                    break self.go_on(&mut state, expected);
                }
                let oldest = room.oldest(&state, &spared);
                if let Some(((_, used), keeper)) = oldest.filter(|((_, used), _)| !is_large || !room.was_used_lately(*used)) {
                    // Dropping definitions takes time, in which others may go on.
                    drop(state);
                    keeper.drop_one(used);
                    drop(keeper);
                    state = room.state();
                    continue;
                }
                // Nobody waits for content of the other kind.
                if new == 0 || !others().any(|w| w.is_large == is_large) {
                    break self.go_on(&mut state, expected);
                }
            }
            if self.is_gone.load(Ordering::Relaxed) || end.is_some_and(|e| Instant::now() > e) {
                self.was_refused.store(true, Ordering::Relaxed);
                return Err(NO_ROOM.into());
            }
            state = room.changed.wait_timeout(state, TICK).unwrap_or_else(|e| e.into_inner()).0;
        }
        drop(state);
        room.changed.notify_all();
        Ok(())
    }

    fn work<'s>(&self, state: &'s mut State) -> &'s mut Work {
        state.works.iter_mut().find(|w| w.number == self.number).expect("it is there until it is dropped")
    }

    fn go_on(&self, state: &mut State, expected: usize) {
        let work = self.work(state);
        (work.before, work.expected, work.phase) = (work.thread.taken(), expected, Phase::Working);
    }

    fn set(&self, phase: Phase) {
        self.work(&mut self.room.state()).phase = phase;
        self.room.changed.notify_all();
    }

    /// Does something that makes contexts, for which there has to be room.
    pub(super) fn making<T>(&self, make: impl FnOnce() -> T) -> T {
        self.set(Phase::Making);
        let made = make();
        self.set(Phase::Working);
        made
    }

    /// Waits for something that another request may have while it waits for room, such as a lock. Without this, they
    /// would wait for each other.
    pub fn aside<T>(&self, wait: impl FnOnce() -> T) -> T {
        self.set(Phase::Aside);
        let found = wait();
        self.set(Phase::Working);
        found
    }

    /// Whether this request was given up because there was no room.
    pub fn was_refused(&self) -> bool {
        self.was_refused.load(Ordering::Relaxed)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.room.state().works.retain(|w| w.number != self.number);
        self.room.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// Something larger than the limit goes on beside small requests, and what is large waits for it.
    #[test]
    fn large_content_waits_for_large_content_only() {
        let room = Room::new(64 << 20, Some(Duration::from_secs(60)));
        let small = room.enter(1000, Arc::default()).unwrap();
        let first = room.enter(10 << 20, Arc::default()).unwrap();
        let (entered, given_up) = (AtomicUsize::new(0), Arc::new(AtomicBool::new(false)));
        std::thread::scope(|s| {
            let large = s.spawn(|| {
                let place = room.enter(10 << 20, Arc::default()).unwrap();
                entered.fetch_add(1, Ordering::SeqCst);
                drop(place);
            });
            let gone = s.spawn(|| room.enter(10 << 20, given_up.clone()).err());
            // Small ones are not held up by those that wait, also not when they ask for their context.
            for _ in 0..5 {
                let place = room.enter(1000, Arc::default()).unwrap();
                place.wait_for(&Need::default).unwrap();
                drop(place);
                std::thread::sleep(TICK);
            }
            assert_eq!(entered.load(Ordering::SeqCst), 0);
            given_up.store(true, Ordering::Relaxed);
            assert_eq!(gone.join().unwrap().as_deref(), Some(NO_ROOM));
            drop(first);
            large.join().unwrap();
        });
        assert_eq!(entered.load(Ordering::SeqCst), 1);
        drop(small);
    }

    /// Large content expects more than the limit. What small requests have just used stays, and they may make what they lack.
    #[test]
    fn small_requests_go_on_beside_large_content() {
        struct Kept(u64, AtomicBool);
        impl Keeper for Kept {
            fn oldest(&self, spared: &[u64]) -> Option<(bool, u64)> {
                (self.1.load(Ordering::SeqCst) && !spared.contains(&self.0)).then_some((false, self.0))
            }
            fn drop_one(&self, _: u64) {
                self.1.store(false, Ordering::SeqCst);
            }
            fn size(&self) -> (usize, usize) {
                (1, 0)
            }
        }
        let room = Room::new(1 << 30, Some(Duration::from_secs(60)));
        let kept = Arc::new(Kept(room.now(), AtomicBool::new(true)));
        let keeper: Arc<dyn Keeper> = kept.clone();
        room.add_keeper(Arc::downgrade(&keeper));
        let large = room.enter(64 << 20, Arc::default()).unwrap();
        std::thread::scope(|s| {
            s.spawn(|| {
                let small = room.enter(1000, Arc::default()).unwrap();
                small.wait_for(&|| Need { new: 100 << 20, ..Need::default() }).unwrap();
                assert!(kept.1.load(Ordering::SeqCst));
                // More than there may be, also beside large content.
                small.wait_for(&|| Need { new: 2 << 30, ..Need::default() }).unwrap();
                assert!(!kept.1.load(Ordering::SeqCst));
            });
        });
        drop(large);
    }
}
