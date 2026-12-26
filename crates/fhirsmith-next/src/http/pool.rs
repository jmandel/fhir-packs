//! The threads that run requests (`workers`) and the requests waiting for one (`queue`).
//!
//! A request is either quick (a lookup, a single validation) or costly (an expansion, a
//! batch, a validation against a supplied value set, any body of `UPLOAD_BYTES` or more).
//! Costly requests run on at most `workers - 1` threads at once, so a quick one always has a
//! thread; a free thread takes the request that came first of those it may take. At most
//! `queue` requests wait, of which at most `queue / COSTLY_SHARE` costly ones; a request
//! beyond that is refused at once (HTTP 503 with Retry-After). Each thread runs one request
//! after another without handing it over, and a request whose client went away before a
//! thread took it leaves the queue (with what it holds, such as its body's memory) at once.
//! A new request wakes the thread that became free last: requests that come one at a time
//! then run on one thread, whose allocator arena still holds the memory the last one freed,
//! instead of each going to the thread that has waited longest, whose memory the allocator
//! has had time to hand back (a page fault for each 4 KiB page touched again).
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    net::IpAddr,
    pin::Pin,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
};
use tokio::sync::oneshot;

/// Requests started and finished on any pool (each counts twice), and requests running now.
static ACTIVITY: AtomicU64 = AtomicU64::new(0);
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// (requests started and finished, requests running): whether the server has been idle,
/// for the thread that hands freed memory back (`main.rs`).
pub fn activity() -> (u64, usize) {
    (
        ACTIVITY.load(Ordering::Relaxed),
        RUNNING.load(Ordering::Relaxed),
    )
}

/// Per-client concurrency cap for `Class::Costly` requests (`0`: disabled).
pub(super) struct ClientCostlyLimiter {
    limit: usize,
    in_flight: Mutex<HashMap<IpAddr, usize>>,
}

pub(super) struct ClientCostlyGuard {
    limiter: Option<(Arc<ClientCostlyLimiter>, IpAddr)>,
}

impl Drop for ClientCostlyGuard {
    fn drop(&mut self) {
        if let Some((limiter, ip)) = self.limiter.take() {
            let mut map = limiter.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(count) = map.get_mut(&ip) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    map.remove(&ip);
                }
            }
        }
    }
}

impl ClientCostlyLimiter {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            limit,
            in_flight: Mutex::new(HashMap::new()),
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.limit > 0
    }

    /// A slot for the client at `ip`, counted by address for IPv4 and by /64 for IPv6 (the
    /// least a site is given, so one client cannot take a slot per address it holds).
    pub(super) fn acquire(self: &Arc<Self>, ip: IpAddr) -> Option<ClientCostlyGuard> {
        if self.limit == 0 {
            return Some(ClientCostlyGuard { limiter: None });
        }
        let ip = match ip.to_canonical() {
            IpAddr::V6(v6) => IpAddr::V6(std::net::Ipv6Addr::from_bits(
                v6.to_bits() & !((1u128 << 64) - 1),
            )),
            v4 => v4,
        };
        let mut map = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        let count = map.entry(ip).or_insert(0);
        if *count >= self.limit {
            return None;
        }
        *count += 1;
        Some(ClientCostlyGuard {
            limiter: Some((Arc::clone(self), ip)),
        })
    }
}

/// Of the `queue` waiting places, costly requests may take one in this many.
pub(super) const COSTLY_SHARE: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Class {
    Quick,
    Costly,
}

pub(super) struct Pool {
    shared: Arc<Shared>,
}

struct Shared {
    state: Mutex<State>,
    /// One per thread: the thread waits on its own, so that a request can wake a chosen one.
    wake: Vec<Condvar>,
    /// Costly requests that may run at once (`workers - 1`).
    costly_running: usize,
    /// Requests that may wait, and costly requests that may wait.
    queue: usize,
    costly_queue: usize,
}

#[derive(Default)]
struct State {
    quick: VecDeque<Job>,
    costly: VecDeque<Job>,
    running_costly: usize,
    next_id: u64,
    closed: bool,
    /// Threads waiting for a request, the one that became free last at the end.
    idle: Vec<usize>,
}

struct Job {
    id: u64,
    run: Box<dyn FnOnce(&mut super::validation::WorkerState) + Send>,
}

/// The pool's queue is full (or the pool is closed).
#[derive(Debug)]
pub(super) struct Busy;

/// The worker running the job failed (it panicked) before answering.
#[derive(Debug)]
pub(super) struct Failed;

impl Pool {
    /// Starts `workers` threads (at least one).
    pub(super) fn new(workers: usize, queue: usize) -> Self {
        let workers = workers.max(1);
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            wake: (0..workers).map(|_| Condvar::new()).collect(),
            costly_running: (workers - 1).max(1),
            queue,
            costly_queue: (queue / COSTLY_SHARE).max(1),
        });
        for n in 0..workers {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name(format!("tx-worker-{n}"))
                .spawn(move || shared.work(n))
                .expect("worker thread starts");
        }
        Self { shared }
    }

    /// Queues `f` as a request of `class`; the returned future is its result. Dropping the
    /// future before a thread has taken `f` takes `f` off the queue (and drops it).
    pub(super) fn run<T: Send + 'static>(
        &self,
        class: Class,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<Ticket<T>, Busy> {
        self.run_local(class, move |_| f())
    }
    pub(super) fn run_local<T: Send + 'static>(
        &self,
        class: Class,
        f: impl FnOnce(&mut super::validation::WorkerState) -> T + Send + 'static,
    ) -> Result<Ticket<T>, Busy> {
        let (tx, rx) = oneshot::channel();
        let run: Box<dyn FnOnce(&mut super::validation::WorkerState) + Send> =
            Box::new(move |local| {
                let _ = tx.send(f(local));
            });
        let shared = &self.shared;
        let mut state = shared.state.lock().unwrap();
        let waiting = state.quick.len() + state.costly.len();
        if state.closed
            || waiting >= shared.queue
            || (class == Class::Costly && state.costly.len() >= shared.costly_queue)
        {
            return Err(Busy);
        }
        state.next_id += 1;
        let id = state.next_id;
        match class {
            Class::Quick => state.quick.push_back(Job { id, run }),
            Class::Costly => state.costly.push_back(Job { id, run }),
        }
        let free = state.idle.pop();
        drop(state);
        if let Some(n) = free {
            shared.wake[n].notify_one();
        }
        Ok(Ticket {
            rx,
            id,
            class,
            shared: shared.clone(),
            done: false,
        })
    }

    #[cfg(test)]
    pub(super) fn waiting(&self) -> (usize, usize) {
        let state = self.shared.state.lock().unwrap();
        (state.quick.len(), state.costly.len())
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().closed = true;
        for wake in &self.shared.wake {
            wake.notify_one();
        }
    }
}

impl Shared {
    /// Thread `me`'s loop.
    fn work(&self, me: usize) {
        let mut local = super::validation::WorkerState::default();
        let mut state = self.state.lock().unwrap();
        loop {
            // the request that came first, of those this thread may take
            let quick = state.quick.front().map(|job| job.id);
            let costly = state
                .costly
                .front()
                .filter(|_| state.running_costly < self.costly_running)
                .map(|job| job.id);
            let (job, class) = match (quick, costly) {
                (Some(quick), Some(costly)) if costly < quick => {
                    (state.costly.pop_front().unwrap(), Class::Costly)
                }
                (Some(_), _) => (state.quick.pop_front().unwrap(), Class::Quick),
                (None, Some(_)) => (state.costly.pop_front().unwrap(), Class::Costly),
                (None, None) if state.closed => return,
                (None, None) => {
                    // (a thread woken spuriously is listed still)
                    if !state.idle.contains(&me) {
                        state.idle.push(me);
                    }
                    state = self.wake[me].wait(state).unwrap();
                    continue;
                }
            };
            // (listed still if it was woken spuriously and found a request)
            if let Some(at) = state.idle.iter().position(|&n| n == me) {
                state.idle.remove(at);
            }
            if class == Class::Costly {
                state.running_costly += 1;
            }
            drop(state);
            RUNNING.fetch_add(1, Ordering::Relaxed);
            ACTIVITY.fetch_add(1, Ordering::Relaxed);
            // (a panic drops the job's answer channel: its request gets a 500)
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (job.run)(&mut local)))
                .is_err()
            {
                local = Default::default();
            }
            ACTIVITY.fetch_add(1, Ordering::Relaxed);
            RUNNING.fetch_sub(1, Ordering::Relaxed);
            state = self.state.lock().unwrap();
            if class == Class::Costly {
                state.running_costly -= 1;
            }
        }
    }
}

/// A queued request's result (`Pool::run`).
pub(super) struct Ticket<T> {
    rx: oneshot::Receiver<T>,
    id: u64,
    class: Class,
    shared: Arc<Shared>,
    /// Answered: no longer in a queue.
    done: bool,
}

impl<T> Future for Ticket<T> {
    type Output = Result<T, Failed>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let answer = Pin::new(&mut self.rx).poll(cx);
        self.done = answer.is_ready();
        answer.map(|r| r.map_err(|_| Failed))
    }
}

impl<T> Drop for Ticket<T> {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        // still queued: leave the queue now rather than when a thread reaches it
        let removed = {
            let mut state = self.shared.state.lock().unwrap();
            let queue = match self.class {
                Class::Quick => &mut state.quick,
                Class::Costly => &mut state.costly,
            };
            queue
                .iter()
                .position(|job| job.id == self.id)
                .and_then(|at| queue.remove(at))
        };
        drop(removed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::mpsc,
        time::{Duration, Instant},
    };

    /// A job that holds its thread until `release` gets a message.
    fn hold(pool: &Pool, class: Class) -> (Ticket<()>, mpsc::Sender<()>, mpsc::Receiver<()>) {
        let (release, wait) = mpsc::channel::<()>();
        let (started_tx, started) = mpsc::channel::<()>();
        let ticket = pool
            .run(class, move || {
                let _ = started_tx.send(());
                let _ = wait.recv();
            })
            .unwrap();
        (ticket, release, started)
    }

    fn started(rx: &mpsc::Receiver<()>) -> bool {
        rx.recv_timeout(Duration::from_millis(500)).is_ok()
    }

    // Costly work takes at most workers - 1 threads; a quick request queued behind costly
    // ones runs at once, on the thread left; with the costly places full a costly request is
    // refused at once.
    #[tokio::test]
    async fn quick_requests_keep_a_thread() {
        let pool = Pool::new(3, 32);
        let (_a, release_a, a) = hold(&pool, Class::Costly);
        let (_b, _release_b, b) = hold(&pool, Class::Costly);
        assert!(started(&a) && started(&b));
        let (_c, _release_c, c) = hold(&pool, Class::Costly);
        assert!(!started(&c), "a third costly request waits");
        let quick = pool.run(Class::Quick, || 7).unwrap();
        assert_eq!(quick.await.unwrap(), 7);
        // (queue 32: costly ones may take 2 places, c and one more)
        let (_d, _release_d, _) = hold(&pool, Class::Costly);
        assert!(pool.run(Class::Costly, || ()).is_err());
        assert_eq!(pool.waiting(), (0, 2));
        release_a.send(()).unwrap();
        assert!(started(&c), "c runs once a costly thread is free");
    }

    // With every thread taken, quick requests wait (they are not refused) up to `queue`, and
    // a request whose future is dropped leaves the queue at once.
    #[tokio::test]
    async fn the_queue_holds_requests_and_drops_abandoned_ones() {
        let pool = Pool::new(2, 4);
        let (_a, release_a, a) = hold(&pool, Class::Quick);
        let (_b, release_b, b) = hold(&pool, Class::Quick);
        assert!(started(&a) && started(&b));
        let waiting: Vec<_> = (0..4).map(|n| pool.run(Class::Quick, move || n)).collect();
        assert!(waiting.iter().all(Result::is_ok));
        assert!(
            pool.run(Class::Quick, || 9).is_err(),
            "the fifth is refused"
        );
        let mut waiting: Vec<_> = waiting.into_iter().map(Result::unwrap).collect();
        drop(waiting.remove(0));
        assert_eq!(pool.waiting(), (3, 0));
        let at = Instant::now();
        let late = pool.run(Class::Quick, || 4).unwrap();
        release_a.send(()).unwrap();
        release_b.send(()).unwrap();
        let mut answers = vec![];
        for ticket in waiting {
            answers.push(ticket.await.unwrap());
        }
        answers.push(late.await.unwrap());
        assert_eq!(answers, vec![1, 2, 3, 4]);
        assert!(at.elapsed() < Duration::from_secs(2));
    }

    // Requests that come one at a time run on the thread that became free last, not in turn
    // on each thread.
    #[tokio::test]
    async fn requests_one_at_a_time_keep_one_thread() {
        let pool = Pool::new(4, 32);
        // (every thread waiting first)
        std::thread::sleep(Duration::from_millis(50));
        let mut threads = vec![];
        for _ in 0..8 {
            let ticket = pool
                .run(Class::Quick, || std::thread::current().id())
                .unwrap();
            threads.push(ticket.await.unwrap());
            // (the thread lists itself as free after answering)
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(threads.iter().all(|id| *id == threads[0]), "{threads:?}");
    }

    // A job that panics fails its own request only; the thread goes on.
    #[tokio::test]
    async fn a_panicking_job_fails_only_its_request() {
        let pool = Pool::new(2, 4);
        let failed = pool.run(Class::Quick, || panic!("job fails")).unwrap();
        assert!(failed.await.is_err());
        for n in 0..4 {
            assert_eq!(pool.run(Class::Quick, move || n).unwrap().await.unwrap(), n);
        }
    }
}
