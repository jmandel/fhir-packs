//! Frees what a bounded cache evicts on a thread of its own, not on the request that happened
//! to evict it.
//!
//! An evicted upload index or kept expansion can be a large tree of small allocations
//! (a 574 KB code system's index took 2.1-2.7 ms to free); freed where it was evicted, that
//! time fell on an unrelated small request (in a replay of recorded traffic, a 1 KB value
//! set validation took 3.5 ms instead of 1). The values go to one long-lived thread over a
//! bounded channel; when the channel is full or the thread cannot be started, the caller
//! frees the value itself, as before, so nothing waits and nothing accumulates.
use std::sync::{
    OnceLock,
    mpsc::{SyncSender, TrySendError, sync_channel},
};

type Item = Box<dyn Send>;

/// The most values waiting to be freed.
const QUEUE: usize = 256;

fn sender() -> Option<&'static SyncSender<Item>> {
    static SENDER: OnceLock<Option<SyncSender<Item>>> = OnceLock::new();
    SENDER
        .get_or_init(|| {
            let (send, receive) = sync_channel::<Item>(QUEUE);
            std::thread::Builder::new()
                .name("reclaim".into())
                .spawn(move || {
                    for item in receive {
                        drop(item);
                    }
                })
                .ok()
                .map(|_| send)
        })
        .as_ref()
}

/// Frees `value` on the reclaim thread (here, when its queue is full).
pub(crate) fn later<T: Send + 'static>(value: T) {
    let item: Item = Box::new(value);
    match sender() {
        Some(send) => match send.try_send(item) {
            Ok(()) => {}
            Err(TrySendError::Full(item) | TrySendError::Disconnected(item)) => drop(item),
        },
        None => drop(item),
    }
}

/// Wait until everything handed to `later` before this call is freed (for a count of the
/// memory held, as the tests take it).
pub(crate) fn settle() {
    struct Signal(std::sync::mpsc::SyncSender<()>);
    impl Drop for Signal {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
    let (done, wait) = sync_channel(1);
    let Some(send) = sender() else { return };
    // (blocking: the marker goes behind what is queued)
    if send.send(Box::new(Signal(done))).is_ok() {
        let _ = wait.recv();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use std::time::{Duration, Instant};

    struct Counted(Arc<AtomicUsize>, std::thread::ThreadId);
    impl Drop for Counted {
        fn drop(&mut self) {
            if std::thread::current().id() != self.1 {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    #[test]
    fn values_are_freed_on_another_thread() {
        let freed = Arc::new(AtomicUsize::new(0));
        let here = std::thread::current().id();
        for _ in 0..10 {
            later(Counted(freed.clone(), here));
        }
        let start = Instant::now();
        while freed.load(Ordering::SeqCst) < 10 {
            assert!(start.elapsed() < Duration::from_secs(10), "not freed");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
