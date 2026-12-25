//! Dedicated OS worker pool for `fhirpack serve`.
//!
//! Each worker thread owns its own thread-local `Session` (`Validator` + `Catalog` + `TxServer` +
//! SQLite `"pack"` VFS leases + 32 MiB frame LRU), sharing only the immutable `Arc<VerifiedRegistry>`
//! and `Arc<SqzTransport>`. No `Validator`, `Catalog`, or SQLite `Connection` ever crosses threads.

use crate::transport::SqzTransport;
use fhir_wasm_sqlite_runner::native::{
    ComposeRequest, LeafDescriptor, Session, TxError, ValidateResult, VerifiedRegistry, set_clock,
};
use serde_json::Value;
use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

const MAX_SUPPORTED_LANG_LEN: usize = 35;

pub enum JobKind {
    Validate {
        bytes: Vec<u8>,
        profiles: Vec<String>,
        language: Option<String>,
    },
    ExecuteTx {
        kind: String,
        op: String,
        params: Value,
        cancel: Arc<AtomicBool>,
        timeout: Duration,
    },
    Stats,
}

pub enum JobReply {
    Validate {
        result: Result<ValidateResult, String>,
        elapsed_ms: f64,
    },
    Tx {
        result: Result<Value, TxError>,
        elapsed_ms: f64,
    },
    Stats(Value),
}

struct WorkItem {
    job: JobKind,
    reply: oneshot::Sender<JobReply>,
}

struct SharedQueue {
    cap: usize,
    items: Mutex<QueueState>,
    available: Condvar,
}

struct QueueState {
    buf: std::collections::VecDeque<WorkItem>,
    closed: bool,
}

impl SharedQueue {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            items: Mutex::new(QueueState {
                buf: std::collections::VecDeque::with_capacity(cap),
                closed: false,
            }),
            available: Condvar::new(),
        }
    }

    fn try_push(&self, item: WorkItem) -> Result<(), WorkItem> {
        let mut st = self.items.lock().unwrap();
        if st.closed || st.buf.len() >= self.cap {
            return Err(item);
        }
        st.buf.push_back(item);
        self.available.notify_one();
        Ok(())
    }

    fn pop_blocking(&self) -> Option<WorkItem> {
        let mut st = self.items.lock().unwrap();
        loop {
            if let Some(item) = st.buf.pop_front() {
                return Some(item);
            }
            if st.closed {
                return None;
            }
            st = self.available.wait(st).unwrap();
        }
    }

    fn close(&self) {
        let mut st = self.items.lock().unwrap();
        st.closed = true;
        self.available.notify_all();
    }
}

pub struct WorkerPool {
    queue: Arc<SharedQueue>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    active_cancels: Arc<Mutex<Vec<Arc<AtomicBool>>>>,
    pub worker_count: usize,
    pub release: String,
    pub language: String,
    pub lock_sha: String,
    pub snapshot_sha: String,
    pub roots: Vec<String>,
    pub editions: Vec<String>,
    pub offline: bool,
    pub started_at: Instant,
    in_flight: Arc<AtomicUsize>,
}

impl WorkerPool {
    pub fn start(
        worker_count: usize,
        queue_capacity: usize,
        registry: Arc<VerifiedRegistry>,
        transport: Arc<SqzTransport>,
        base_request: ComposeRequest,
    ) -> Result<Self, String> {
        if worker_count == 0 || worker_count > 32 {
            return Err("workers must be between 1 and 32".into());
        }
        // Freeze the process-wide validation clock once before spawning any worker thread.
        let fhir_wasm_sqlite_runner::native::ClockPolicy::Fixed { epoch } = base_request.clock
        else {
            return Err("server requires a fixed validation clock epoch".into());
        };
        set_clock(epoch)?;

        let queue = Arc::new(SharedQueue::new(queue_capacity.max(worker_count * 4)));
        let active_cancels: Arc<Mutex<Vec<Arc<AtomicBool>>>> = Arc::default();
        let in_flight = Arc::new(AtomicUsize::new(0));
        let mut threads = Vec::with_capacity(worker_count);
        let mut ready_rxs = Vec::with_capacity(worker_count);

        for idx in 0..worker_count {
            let (tx, rx) = std::sync::mpsc::sync_channel::<Result<(String, String), String>>(1);
            ready_rxs.push(rx);
            let q = queue.clone();
            let reg = registry.clone();
            let tr = transport.clone();
            let req = base_request.clone();
            let cancels = active_cancels.clone();
            let inflight = in_flight.clone();
            let handle = thread::Builder::new()
                .name(format!("fhirpack-worker-{idx}"))
                .spawn(move || worker_loop(reg, tr, req, q, cancels, inflight, tx))
                .map_err(|e| format!("spawn worker {idx}: {e}"))?;
            threads.push(handle);
        }

        let mut expected_lock_sha: Option<String> = None;
        let mut release = base_request.release.clone();
        for (idx, rx) in ready_rxs.into_iter().enumerate() {
            match rx.recv() {
                Ok(Ok((lock_sha, rel))) => {
                    if let Some(ref prev) = expected_lock_sha {
                        if prev != &lock_sha {
                            queue.close();
                            for h in threads {
                                let _ = h.join();
                            }
                            return Err(format!(
                                "worker {idx} lock mismatch: {lock_sha} != {prev}"
                            ));
                        }
                    } else {
                        expected_lock_sha = Some(lock_sha);
                        release = rel;
                    }
                }
                Ok(Err(e)) => {
                    queue.close();
                    for h in threads {
                        let _ = h.join();
                    }
                    return Err(format!("worker {idx} failed to start: {e}"));
                }
                Err(_) => {
                    queue.close();
                    for h in threads {
                        let _ = h.join();
                    }
                    return Err(format!("worker {idx} exited during startup"));
                }
            }
        }

        Ok(Self {
            queue,
            threads: Mutex::new(threads),
            active_cancels,
            worker_count,
            release,
            language: base_request.language.clone(),
            lock_sha: expected_lock_sha.unwrap_or_default(),
            snapshot_sha: registry.head().snapshot_sha.clone(),
            roots: base_request.roots,
            editions: base_request.editions.r#use,
            offline: transport.is_offline(),
            started_at: Instant::now(),
            in_flight,
        })
    }

    pub async fn submit(&self, job: JobKind) -> Result<JobReply, &'static str> {
        let (tx, rx) = oneshot::channel();
        if self.queue.try_push(WorkItem { job, reply: tx }).is_err() {
            return Err("server busy (worker queue saturated)");
        }
        rx.await.map_err(|_| "worker terminated")
    }

    pub fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::Relaxed)
    }

    pub fn shutdown(&self) {
        self.queue.close();
        if let Ok(cancels) = self.active_cancels.lock() {
            for c in cancels.iter() {
                c.store(true, Ordering::Relaxed);
            }
        }
        let handles: Vec<JoinHandle<()>> = std::mem::take(&mut *self.threads.lock().unwrap());
        for h in handles {
            let _ = h.join();
        }
    }
}

fn open_worker_session(
    reg: &VerifiedRegistry,
    tr: &Arc<SqzTransport>,
    req: &ComposeRequest,
) -> Result<Session, String> {
    let host_tr = tr.clone();
    Session::open(tr.clone(), reg, req.clone(), move |h, d: &LeafDescriptor| {
        host_tr.bind(h, d)
    })
}

fn valid_bcp47_tag(lang: &str) -> bool {
    !lang.is_empty()
        && lang.len() <= MAX_SUPPORTED_LANG_LEN
        && lang
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn worker_loop(
    reg: Arc<VerifiedRegistry>,
    tr: Arc<SqzTransport>,
    base_req: ComposeRequest,
    queue: Arc<SharedQueue>,
    active_cancels: Arc<Mutex<Vec<Arc<AtomicBool>>>>,
    in_flight: Arc<AtomicUsize>,
    ready: std::sync::mpsc::SyncSender<Result<(String, String), String>>,
) {
    let mut session = match open_worker_session(&reg, &tr, &base_req) {
        Ok(s) => {
            let _ = ready.send(Ok((s.lock_sha().to_owned(), s.release().to_owned())));
            s
        }
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let mut current_lang = base_req.language.clone();

    while let Some(item) = queue.pop_blocking() {
        in_flight.fetch_add(1, Ordering::Relaxed);
        let t0 = Instant::now();
        let reply = match item.job {
            JobKind::Validate {
                bytes,
                profiles,
                language,
            } => {
                let target_lang = language.as_deref().unwrap_or(&base_req.language);
                let mut err: Option<String> = None;
                if target_lang != current_lang {
                    if !valid_bcp47_tag(target_lang) {
                        err = Some(format!("invalid language tag '{target_lang}'"));
                    } else {
                        // Drop old language-bound session cleanly before opening new one on this thread.
                        drop(session);
                        let mut next_req = base_req.clone();
                        next_req.language = target_lang.to_owned();
                        match open_worker_session(&reg, &tr, &next_req) {
                            Ok(s) => {
                                session = s;
                                current_lang = target_lang.to_owned();
                            }
                            Err(e) => {
                                // Attempt recovery to base language so worker stays healthy.
                                if let Ok(s) = open_worker_session(&reg, &tr, &base_req) {
                                    session = s;
                                    current_lang = base_req.language.clone();
                                    err = Some(e);
                                } else {
                                    let _ = item.reply.send(JobReply::Validate {
                                        result: Err(e),
                                        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                                    });
                                    in_flight.fetch_sub(1, Ordering::Relaxed);
                                    return;
                                }
                            }
                        }
                    }
                }
                let result = if let Some(e) = err {
                    Err(e)
                } else {
                    let refs: Vec<&str> = profiles.iter().map(String::as_str).collect();
                    let r = session.validate(&bytes, &refs);
                    if session.check().is_err() {
                        // A latched read fault retires and remounts this worker's session.
                        drop(session);
                        let mut next_req = base_req.clone();
                        next_req.language = current_lang.clone();
                        match open_worker_session(&reg, &tr, &next_req) {
                            Ok(s) => session = s,
                            Err(re) => {
                                let _ = item.reply.send(JobReply::Validate {
                                    result: Err(format!("fault recovery failed: {re}")),
                                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                                });
                                in_flight.fetch_sub(1, Ordering::Relaxed);
                                return;
                            }
                        }
                    }
                    r
                };
                JobReply::Validate {
                    result,
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                }
            }
            JobKind::ExecuteTx {
                kind,
                op,
                params,
                cancel,
                timeout,
            } => {
                {
                    let mut list = active_cancels.lock().unwrap();
                    list.push(cancel.clone());
                }
                let result = session.execute_tx(&kind, &op, params, cancel.clone(), timeout);
                {
                    let mut list = active_cancels.lock().unwrap();
                    list.retain(|c| !Arc::ptr_eq(c, &cancel));
                }
                JobReply::Tx {
                    result,
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                }
            }
            JobKind::Stats => JobReply::Stats(session.stats()),
        };
        let _ = item.reply.send(reply);
        in_flight.fetch_sub(1, Ordering::Relaxed);
    }

    // Explicit owner-thread teardown before thread exits.
    session.close();
}
