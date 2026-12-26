//! Room in memory for requests that come at the same time: a limit for all that the program holds, and waiting until
//! there is room.
//!
//! What is in use is counted by the allocator, not estimated. The process holds more, as free memory between blocks that are in use
//! cannot go back to the system. What remains of that after giving back counts as used, too, so that the limit holds for the process.
//! These rules keep it:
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
//! Large content waits for other large content, but not for the small requests that come all the time. In a server there is
//! always a thread for those: large content only gets the others, and has none while it waits.
//!
//! Own texts: Java has no library of packages.

use crate::memory::{self, Thread};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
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
/// If the process holds more than this part of the limit beyond what is in use, and is above the limit, the log says so, but not more often than this.
const FAR: usize = 4;
const SAID: Duration = Duration::from_secs(60);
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

/// What is different for a server.
#[derive(Debug, Clone, Copy)]
pub struct Serving {
    /// How long a request waits at most. For large content, that is after its turn has come.
    pub patience: Duration,
    /// How long it waits in all, also for its turn. Without this, large content waits as long as there is some before it.
    pub longest_wait: Option<Duration>,
    /// How many requests with large content are worked on at the same time.
    pub most_large: usize,
    /// Gets a line for the log if the process holds far more than is in use.
    pub say: fn(&str),
}

pub struct Room {
    limit: usize,
    serving: Option<Serving>,
    /// Given to what is used, so that the oldest can be found.
    clock: AtomicU64,
    since: Instant,
    state: Mutex<State>,
    changed: Condvar,
    /// What the process held beyond what was in use when free memory was last given back, or less if it has become less since.
    beyond: AtomicUsize,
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
    /// Whether there was room for its content.
    is_admitted: bool,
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

/// The place of a request among those that are worked on, until it is dropped. It belongs to one thread at a time.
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
    /// What the process holds beyond that and cannot give back.
    pub beyond: usize,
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
        write!(f, "{} MB in use and {} beyond that", mb(self.used), mb(self.beyond))?;
        if self.limit < usize::MAX {
            write!(f, ", limit {}", mb(self.limit))?;
        }
        let ((m, made), (r, ran)) = (self.making, self.running);
        write!(f, "; {m} requests make contexts and took {} MB, {r} run and took {}, {} wait; {} contexts kept", mb(made), mb(ran), self.waiting, self.kept)
    }
}

impl Room {
    /// `limit` is in bytes. With `usize::MAX` nobody ever waits.
    pub fn new(limit: usize, serving: Option<Serving>) -> Arc<Room> {
        let state = Mutex::default();
        let room = Arc::new(Room { limit, serving, clock: AtomicU64::new(1), since: Instant::now(), state, changed: Condvar::new(), beyond: AtomicUsize::new(0) });
        if limit < usize::MAX && memory::used().is_some() {
            memory::keep_no_large_blocks();
            let weak = Arc::downgrade(&room);
            let tidy = std::thread::Builder::new().name("memory".into()).stack_size(256 << 10).spawn(move || tidy(&weak));
            // Without it, more stays with the process.
            drop(tidy);
        }
        room
    }

    /// A line for the log of a server.
    pub(super) fn say(&self, line: &str) {
        if let Some(serving) = &self.serving {
            (serving.say)(line);
        }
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

    /// What a request with this much content will take.
    fn expected(&self, size: usize) -> usize {
        let for_byte = if self.serving.is_some() { FOR_BYTE_FROM_ANYBODY } else { FOR_BYTE };
        FOR_WORK.saturating_add(size.saturating_mul(for_byte))
    }

    /// Whether a request with this much content has to wait for others.
    pub fn is_large(&self, size: usize) -> bool {
        self.expected(size) > UNASKED
    }

    /// A place for the request that this thread works on. `size` is that of its content; if that is large, this waits.
    /// Setting `is_gone` ends the waiting. An error means that there was no room for too long.
    pub fn enter(self: &Arc<Room>, size: usize, is_gone: Arc<AtomicBool>) -> Result<Place, String> {
        self.enter_looking(size, is_gone, &|| ())
    }

    /// The same, where `look` is called now and then while this waits, and may set `is_gone`.
    pub fn enter_looking(self: &Arc<Room>, size: usize, is_gone: Arc<AtomicBool>, look: &dyn Fn()) -> Result<Place, String> {
        let (expected, is_large) = (self.expected(size), self.is_large(size));
        let thread = Thread::current();
        let mut state = self.state();
        let number = state.next;
        state.next += 1;
        state.works.push(Work { number, thread, before: thread.taken(), expected: 0, phase: Phase::Working, is_large, is_admitted: !is_large });
        drop(state);
        let place = Place { room: self.clone(), number, is_gone, was_refused: AtomicBool::new(false) };
        if is_large {
            place.wait(&|| Need { new: expected, is_large: true, ..Need::default() }, look)?;
            place.work(&mut self.state()).is_admitted = true;
        } else {
            place.work(&mut self.state()).expected = expected;
        }
        Ok(place)
    }

    /// A place for work that no request does and that can take much, such as unpacking packages. It waits for nobody. While it
    /// lasts, it is as if large content were worked on: contexts are dropped for it, and small requests do not wait.
    pub fn enter_beside(self: &Arc<Room>) -> Place {
        let thread = Thread::current();
        let mut state = self.state();
        let number = state.next;
        state.next += 1;
        state.works.push(Work { number, thread, before: thread.taken(), expected: 0, phase: Phase::Working, is_large: true, is_admitted: false });
        drop(state);
        Place { room: self.clone(), number, is_gone: Arc::default(), was_refused: AtomicBool::new(false) }
    }

    pub fn uses(&self) -> Use {
        let state = self.state();
        let beyond = self.beyond.load(Ordering::Relaxed);
        let mut found = Use { used: self.used(&state) - beyond, beyond, limit: self.limit, ..Use::default() };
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
        let used = memory::used().unwrap_or_else(|| state.keepers.iter().filter_map(Weak::upgrade).map(|k| k.size().1).sum());
        used + self.beyond.load(Ordering::Relaxed)
    }

    /// Looks what the process holds now, and beyond what is in use. While nothing has been given back, that can only show that it is less than before.
    fn measure(&self, after_giving_back: bool) -> Option<usize> {
        let held = memory::own()?;
        let beyond = held.saturating_sub(memory::used()?);
        match after_giving_back {
            true => self.beyond.store(beyond, Ordering::Relaxed),
            false => _ = self.beyond.fetch_min(beyond, Ordering::Relaxed),
        }
        Some(held)
    }

    /// Drops what is kept and not used at the moment until the limit is kept again, and returns how much that was.
    fn drop_until_there_is_room(&self) -> usize {
        for count in 0.. {
            let state = self.state();
            let oldest = if self.used(&state) > self.limit { self.oldest(&state, &[]) } else { None };
            drop(state);
            let Some(((_, last), keeper)) = oldest else { return count };
            keeper.drop_one(last);
        }
        unreachable!()
    }

    /// What can be dropped, and who has it.
    fn oldest(&self, state: &State, spared: &[u64]) -> Option<((bool, u64), Arc<dyn Keeper>)> {
        let keepers = state.keepers.iter().filter_map(Weak::upgrade);
        keepers.filter_map(|k| Some((k.oldest(spared)?, k))).min_by_key(|(used, _)| *used)
    }
}

/// Gives back what is free while the process is above the limit, and once when nobody works any more, until the room is dropped.
fn tidy(room: &Weak<Room>) {
    let mut next = Instant::now();
    let mut done = 0;
    let mut said: Option<Instant> = None;
    loop {
        std::thread::sleep(TICK);
        let Some(room) = room.upgrade() else { return };
        room.drop_for_large();
        let (Some(held), Some(used)) = (room.measure(false), memory::used()) else { return };
        if Instant::now() < next {
            continue;
        }
        let worthwhile = room.limit / WORTHWHILE;
        let begun = {
            let state = room.state();
            (state.works.is_empty() && state.next != done).then_some(state.next)
        };
        if (held > room.limit || begun.is_some()) && held.saturating_sub(used) > worthwhile {
            done = begun.unwrap_or(done);
            let start = Instant::now();
            memory::give_back();
            let Some(mut now) = room.measure(true) else { return };
            let beyond = room.beyond.load(Ordering::Relaxed);
            if now > room.limit && beyond > room.limit / FAR {
                let count = room.drop_until_there_is_room();
                if count > 0 {
                    memory::give_back();
                }
                let before = now;
                now = room.measure(true).unwrap_or(now);
                if let Some(serving) = room.serving.filter(|_| said.is_none_or(|s| s.elapsed() > SAID)) {
                    said = Some(Instant::now());
                    let mb = |n: usize| n >> 20;
                    (serving.say)(&format!(
                        "Warning: the process held {} MB, {} of them beyond what is in use, and the limit is {}. {count} contexts that nobody used were dropped, and now it holds {}",
                        mb(before), mb(beyond), mb(room.limit), mb(now)
                    ));
                }
            }
            // Never more than a tenth of the time, as others may have to wait. And seldom if it is of little use: what is free
            // may lie between what is in use.
            next = Instant::now() + start.elapsed() * 9;
            if now + worthwhile > held {
                next += SELDOM;
            }
        }
    }
}

impl Place {
    /// Waits until there is room for what is needed besides what was expected until now. `need` is asked again while this
    /// waits, as another request may have made in the meantime what is missing. Whoever calls this must hold nothing that
    /// others need.
    pub(super) fn wait_for(&self, need: &dyn Fn() -> Need) -> Result<(), String> {
        self.wait(need, &|| ())
    }

    fn wait(&self, need: &dyn Fn() -> Need, look: &dyn Fn()) -> Result<(), String> {
        let room = &*self.room;
        let last = room.serving.and_then(|s| s.longest_wait).map(|most| Instant::now() + most);
        let mut end = None;
        let mut state = room.state();
        self.work(&mut state).phase = Phase::Waiting;
        loop {
            let Need { new, spared, is_large } = need();
            let own = self.work(&mut state);
            let (expected, comes_last) = (own.left().saturating_add(new), own.is_large);
            let first = state.works.iter().find(|w| w.phase == Phase::Waiting && (comes_last || !w.is_large));
            let is_first = first.is_some_and(|w| w.number == self.number);
            let admitted = || state.works.iter().filter(|w| w.is_large && w.is_admitted).count();
            // Others leave again, so this comes to an end.
            let has_thread = !is_large || room.serving.is_none_or(|s| admitted() < s.most_large);
            // There can be more large ones in the line than are worked on at a time, and they hold no thread.
            if end.is_none() && (is_first || !is_large) {
                end = room.serving.map(|s| Instant::now() + s.patience);
            }
            if has_thread && (room.limit == usize::MAX || is_first) {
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
            if self.is_gone.load(Ordering::Relaxed) || [end, last].into_iter().flatten().any(|e| Instant::now() > e) {
                self.was_refused.store(true, Ordering::Relaxed);
                return Err(NO_ROOM.into());
            }
            drop(room.changed.wait_timeout(state, TICK));
            look();
            state = room.state();
        }
        drop(state);
        room.changed.notify_all();
        Ok(())
    }

    /// Has the thread that calls this go on with what another one began.
    pub fn take_over(&self) {
        let work = &mut *self.room.state();
        let work = self.work(work);
        work.thread = Thread::current();
        work.before = work.thread.taken();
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

    const SERVING: Serving = Serving { patience: Duration::from_secs(60), longest_wait: None, most_large: 2, say: |_| () };

    /// Something larger than the limit goes on beside small requests, and what is large waits for it.
    #[test]
    fn large_content_waits_for_large_content_only() {
        let room = Room::new(64 << 20, Some(SERVING));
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

    /// One in the line gives up too, though its turn has not come.
    #[test]
    fn waiting_can_have_an_end() {
        let room = Room::new(64 << 20, Some(Serving { longest_wait: Some(Duration::from_millis(200)), most_large: 1, ..SERVING }));
        let first = room.enter(10 << 20, Arc::default()).unwrap();
        std::thread::scope(|s| {
            let others: Vec<_> = (0..3).map(|_| s.spawn(|| room.enter(10 << 20, Arc::default()).err())).collect();
            others.into_iter().for_each(|o| assert_eq!(o.join().unwrap().as_deref(), Some(NO_ROOM)));
        });
        drop(first);
        room.enter(10 << 20, Arc::default()).unwrap();
    }

    /// Though there is room for all, only so many large ones go on at a time.
    #[test]
    fn large_content_leaves_a_thread() {
        let room = Room::new(usize::MAX, Some(SERVING));
        let enter = || room.enter(10 << 20, Arc::default()).unwrap();
        let (first, second) = (enter(), enter());
        let looked = AtomicUsize::new(0);
        std::thread::scope(|s| {
            let third = s.spawn(|| {
                let look = || _ = looked.fetch_add(1, Ordering::SeqCst);
                let place = room.enter_looking(10 << 20, Arc::default(), &look).unwrap();
                std::thread::scope(|s| s.spawn(|| place.take_over()).join().unwrap());
            });
            while looked.load(Ordering::SeqCst) < 3 {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!((room.uses().running.0, room.uses().waiting), (2, 1));
            // One that waits for its contexts still has its thread.
            first.aside(|| std::thread::sleep(TICK * 3));
            assert_eq!((room.uses().running.0, room.uses().waiting), (2, 1));
            drop(room.enter(1000, Arc::default()).unwrap());
            drop(first);
            third.join().unwrap();
        });
        drop(second);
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
        let room = Room::new(1 << 30, Some(SERVING));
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
