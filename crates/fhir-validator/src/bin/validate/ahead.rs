//! Many things worked on at once, with the result of one after the other.
//!
//! What was found for one can change what comes out for the ones after it. So each is worked on ahead with what was
//! known when it was begun, and accepted in its turn. If those accepted in between have found something that makes a
//! difference, it is worked on again. In its turn nothing can come in between, so then it stands.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Condvar, Mutex};

pub trait Work: Sync {
    /// What those that are accepted have found.
    type Known: Send;
    /// What one begins with.
    type Start: Send;
    type Done: Send;

    /// `accepted` is how many are accepted.
    fn begin(&self, known: &Self::Known, accepted: usize) -> Self::Start;

    /// Must not panic.
    fn run(&self, item: usize, start: Self::Start) -> Self::Done;

    /// Whether something was found since that changes everything, which is quick to see.
    fn is_overtaken(&self, known: &Self::Known, done: &Self::Done) -> bool;

    /// Whether anything that was found since would have made a difference. Those before are all accepted.
    fn is_outdated(&self, known: &Self::Known, done: &Self::Done) -> bool;

    /// Returns whether to go on.
    fn accept(&self, known: &mut Self::Known, item: usize, done: Self::Done) -> bool;
}

/// How often one is worked on ahead. After that it waits for its turn.
const TRIES: usize = 2;

struct Progress<W: Work> {
    known: W::Known,
    accepted: usize,
    /// The first that nobody has begun.
    next: usize,
    /// With how many were accepted when each was begun.
    done: BTreeMap<usize, (usize, W::Done)>,
    again: BTreeSet<usize>,
    /// How often those that are not accepted were begun.
    tries: BTreeMap<usize, usize>,
    repeated: usize,
    stopped: bool,
}

impl<W: Work> Progress<W> {
    /// What to work on now, if there is anything. Never more than `ahead` after what is accepted.
    fn take(&mut self, count: usize, ahead: usize) -> Option<usize> {
        let ready = |i: &usize| *i == self.accepted || self.tries[i] < TRIES;
        let item = match self.again.iter().copied().find(ready) {
            Some(i) => {
                self.again.remove(&i);
                self.repeated += 1;
                i
            }
            None if self.next < count.min(self.accepted + ahead) => {
                self.next += 1;
                self.next - 1
            }
            None => return None,
        };
        *self.tries.entry(item).or_default() += 1;
        Some(item)
    }

    fn accept_all(&mut self, work: &W) {
        while let Some((begun, done)) = self.done.remove(&self.accepted) {
            let is_in_turn = begun == self.accepted;
            if !is_in_turn && (work.is_overtaken(&self.known, &done) || work.is_outdated(&self.known, &done)) {
                self.again.insert(self.accepted);
                break;
            }
            self.tries.remove(&self.accepted);
            self.stopped = !work.accept(&mut self.known, self.accepted, done);
            self.accepted += 1;
            if self.stopped {
                return;
            }
        }
        let known = &self.known;
        let late: Vec<usize> = self.done.iter().filter(|(_, (_, d))| work.is_overtaken(known, d)).map(|(i, _)| *i).collect();
        for i in late {
            self.done.remove(&i);
            self.again.insert(i);
        }
    }
}

/// Works on `count` items with this many threads, each with this much stack, and at most `ahead` items at a time.
/// Returns what those that are accepted have found, and how often something was worked on again.
pub fn run<W: Work>(work: &W, known: W::Known, count: usize, threads: usize, ahead: usize, stack: usize) -> (W::Known, usize)
where
    W::Known: Send,
{
    let (accepted, next, repeated, stopped) = (0, 0, 0, false);
    let (done, again, tries) = Default::default();
    let progress = Mutex::new(Progress::<W> { known, accepted, next, done, again, tries, repeated, stopped });
    let changed = Condvar::new();
    let worker = || {
        let mut p = progress.lock().unwrap();
        while !p.stopped && p.accepted < count {
            let Some(item) = p.take(count, ahead.max(threads)) else {
                p = changed.wait(p).unwrap();
                continue;
            };
            let accepted = p.accepted;
            let start = work.begin(&p.known, accepted);
            drop(p);
            let done = work.run(item, start);
            p = progress.lock().unwrap();
            if !p.stopped {
                p.done.insert(item, (accepted, done));
                p.accept_all(work);
            }
            changed.notify_all();
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..threads.clamp(1, count.max(1)) {
            std::thread::Builder::new().stack_size(stack).spawn_scoped(scope, worker).expect("thread");
        }
    });
    let p = progress.into_inner().unwrap();
    (p.known, p.repeated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    /// Item `i` adds up the numbers of those before it whose `finds` is true. The first ones wait until as many others
    /// as possible have been tried, which without the check would not know anything of them.
    struct Sums {
        finds: fn(usize) -> bool,
        runs: Vec<AtomicUsize>,
        total: AtomicUsize,
        wait_for: usize,
        stop_after: usize,
        given: Mutex<Vec<(usize, usize)>>,
    }

    impl Work for Sums {
        type Known = Vec<usize>;
        type Start = (usize, Vec<usize>);
        type Done = (usize, usize);

        fn begin(&self, known: &Vec<usize>, _: usize) -> (usize, Vec<usize>) {
            (known.len(), known.clone())
        }

        fn run(&self, item: usize, (seen, known): (usize, Vec<usize>)) -> (usize, usize) {
            let is_first = self.runs[item].fetch_add(1, SeqCst) == 0;
            while item == 0 && is_first && self.total.load(SeqCst) < self.wait_for {
                std::thread::yield_now();
            }
            self.total.fetch_add(1, SeqCst);
            (seen, known.iter().sum())
        }

        fn is_overtaken(&self, _: &Vec<usize>, _: &(usize, usize)) -> bool {
            false
        }

        fn is_outdated(&self, known: &Vec<usize>, done: &(usize, usize)) -> bool {
            known.len() > done.0
        }

        fn accept(&self, known: &mut Vec<usize>, item: usize, done: (usize, usize)) -> bool {
            if (self.finds)(item) {
                known.push(item);
            }
            self.given.lock().unwrap().push((item, done.1));
            item < self.stop_after
        }
    }

    fn sums(finds: fn(usize) -> bool, threads: usize, stop_after: usize) -> (Vec<(usize, usize)>, Vec<usize>) {
        let (count, ahead) = (50, 2 * threads);
        let wait_for = if threads == 1 { 0 } else { ahead - 1 };
        let runs = (0..count).map(|_| AtomicUsize::new(0)).collect();
        let work = Sums { finds, runs, total: AtomicUsize::new(0), wait_for, stop_after, given: Mutex::default() };
        run(&work, Vec::new(), count, threads, ahead, 1 << 20);
        (work.given.into_inner().unwrap(), work.runs.into_iter().map(AtomicUsize::into_inner).collect())
    }

    #[test]
    fn the_result_is_that_of_one_after_the_other() {
        for finds in [|_| true, |i| i == 0, |i| i % 7 == 3, |_| false] {
            let mut sum = 0;
            let expected: Vec<_> = (0..50)
                .map(|i| {
                    let before = sum;
                    sum += if finds(i) { i } else { 0 };
                    (i, before)
                })
                .collect();
            for threads in [1, 2, 6, 12] {
                let (given, runs) = sums(finds, threads, usize::MAX);
                assert_eq!(given, expected, "{threads} threads");
                assert!(runs.iter().all(|r| (1..=TRIES + 1).contains(r)), "{runs:?}");
                assert!(finds(1) || finds(3) || finds(0) || runs.iter().all(|r| *r == 1), "nothing was found: {runs:?}");
            }
        }
    }

    #[test]
    fn what_comes_after_the_end_is_not_given() {
        let (given, runs) = sums(|_| true, 6, 7);
        assert_eq!(given.iter().map(|g| g.0).collect::<Vec<_>>(), (0..=7).collect::<Vec<_>>());
        assert!(runs[20..].iter().all(|r| *r == 0), "{runs:?}");
    }
}
