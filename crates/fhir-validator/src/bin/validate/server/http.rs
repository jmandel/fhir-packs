//! A small HTTP/1.1 server on threads, for clients that may be slow, broken or many.
//!
//! Each connection has a thread that reads requests and writes responses. The work is done by a few other
//! threads with a large stack. Every connection, waiting body and byte of a request counts against a limit; what is over
//! a limit is refused with a response that says so, and never kept waiting without end.
//!
//! Own texts: what the server says about requests, limits and itself.

use std::collections::{HashMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::thread::Builder;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct Limits {
    /// Bytes in one body.
    pub body: usize,
    /// Bytes in all bodies that are read, waited for or worked on, without the first [`FREE`] of each.
    pub bodies: usize,
    /// Bytes in the request line and the headers together, and the number of headers.
    pub head: usize,
    pub headers: usize,
    pub connections: usize,
    pub workers: usize,
    /// How many requests with a body are read and worked on at a time for one visitor, if visitors are told apart. A proxy says who asks, in `X-Visitor`.
    pub for_visitor: Option<usize>,
    /// How long a visitor's request waits for his others.
    pub turn: Duration,
    /// What has been worked on for so long is asked to end when a request waits for a worker.
    pub yields: Option<Duration>,
    /// The stack of a worker: content nests.
    pub stack: usize,
    /// How long a client may take for the request line and headers, and the least it has to send or take of a body in
    /// a second after that time.
    pub patience: Duration,
    pub rate: usize,
    /// How long a connection may be idle between requests.
    pub idle: Duration,
    /// How long running requests may take to finish when the server stops.
    pub farewell: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            body: 64 << 20,
            bodies: 256 << 20,
            head: 64 << 10,
            headers: 200,
            connections: 256,
            workers: 6,
            for_visitor: None,
            turn: Duration::from_secs(120),
            yields: None,
            stack: 256 << 20,
            patience: Duration::from_secs(30),
            rate: 10 << 10,
            idle: Duration::from_secs(30),
            farewell: Duration::from_secs(30),
        }
    }
}

#[derive(Debug, Default)]
pub struct Request {
    pub method: String,
    /// The path as it was sent, and what follows the question mark.
    pub path: String,
    pub query: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Set when the client has hung up while its request is worked on.
    pub is_gone: Arc<AtomicBool>,
    /// Set when it has to end for another one, which waits for its worker ([`Limits::yields`]).
    pub has_to_yield: Arc<AtomicBool>,
}

impl Request {
    /// The first header with this name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// Whether somebody elsewhere may have asked for it, though the connection is from this machine: a proxy has passed it
    /// on, or a page of another site in a browser sends it.
    pub fn is_from_elsewhere(&self) -> bool {
        let passed_on = ["Forwarded", "X-Forwarded-For", "X-Forwarded-Host", "X-Real-IP", "Via"];
        passed_on.iter().any(|n| self.header(n).is_some())
            || self.header("Origin").is_some_and(|o| !self.is_own_origin(o))
            || self.header("Sec-Fetch-Site").is_some_and(|s| !matches!(s, "same-origin" | "none"))
    }

    /// Whether an origin is this server, by a name that only means this machine: any other name can be made to lead here.
    fn is_own_origin(&self, origin: &str) -> bool {
        let Some(host) = origin.strip_prefix("http://") else { return false };
        let name = host.rsplit_once(':').filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit())).map_or(host, |(n, _)| n);
        let address = name.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>();
        self.header("Host").is_some_and(|h| h.eq_ignore_ascii_case(host))
            && (name.eq_ignore_ascii_case("localhost") || address.is_ok_and(|a| a.is_loopback()))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Body,
}

/// Bytes in pieces of at most [`PIECE`], or in one that was there already. A long text that grows in one piece needs up to
/// three times its length while it is moved.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Body(Vec<Vec<u8>>);

const PIECE: usize = 64 << 10;

impl Body {
    pub fn len(&self) -> usize {
        self.0.iter().map(Vec::len).sum()
    }

    pub fn push(&mut self, mut bytes: &[u8]) {
        fhir_validator::budget::look_for(bytes.len());
        while !bytes.is_empty() {
            match self.0.last_mut() {
                Some(last) if last.len() < PIECE => {
                    let (now, later) = bytes.split_at(bytes.len().min(PIECE - last.len()));
                    last.extend_from_slice(now);
                    bytes = later;
                }
                _ => {
                    fhir_validator::budget::look_for_answer((self.0.len() + 1) * PIECE);
                    self.0.push(Vec::new());
                }
            }
        }
    }
}

impl<T: Into<Vec<u8>>> From<T> for Body {
    fn from(all: T) -> Body {
        Body(vec![all.into()])
    }
}

impl Response {
    pub fn new(status: u16, content_type: &str, body: impl Into<Body>) -> Response {
        Response { status, headers: vec![("Content-Type", content_type.into())], body: body.into() }
    }

    pub fn with(mut self, name: &'static str, value: impl Into<String>) -> Response {
        self.headers.push((name, value.into()));
        self
    }
}

/// What the server is for.
pub trait Service: Send + Sync + 'static {
    /// What a request gets when it is admitted.
    type Place: Send;

    /// An answer that takes no work, so that it is given even if all workers are busy.
    fn quick(&self, request: &Request) -> Option<Response>;
    /// Called before there is a worker for the request, for one that has to wait for others. `look` has to be called now and
    /// then in that time: it sets `is_gone` of the request.
    fn admit(&self, request: &Request, look: &dyn Fn()) -> Result<Self::Place, Response>;
    fn work(&self, request: &Request, place: Self::Place) -> Response;
    /// Whether the thread that has just worked cannot be used for others. Then a new one takes its place.
    fn is_worn(&self) -> bool {
        false
    }
    /// The answer to a request that this server refuses by itself. `request` is what is known of it.
    fn refuse(&self, status: u16, reason: &str, request: &Request) -> Response;
    /// Called once for each response, whoever made it.
    fn finish(&self, _response: &mut Response) {}
}

/// Asks a running server to stop, from anywhere.
#[derive(Default)]
pub struct Stop(AtomicBool);

impl Stop {
    pub const fn new() -> Stop {
        Stop(AtomicBool::new(false))
    }

    /// This only sets a flag, so a signal handler may call it.
    pub fn ask(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_asked(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

struct Job<P> {
    request: Request,
    place: P,
    /// The request goes back as well: its memory belongs to the thread of the connection.
    answer: mpsc::Sender<(Request, Response)>,
    has_begun: Arc<AtomicBool>,
}

/// The requests of one visitor: how many have their turn, and the numbers of those that wait, in the order in which they came.
#[derive(Default)]
struct Turns {
    running: usize,
    waiting: VecDeque<u64>,
    next: u64,
}

/// One request's turn, until this is dropped.
struct Turn<'a> {
    turns: &'a Mutex<HashMap<String, Turns>>,
    has_changed: &'a Condvar,
    visitor: String,
    /// The number while it waits.
    waits: Option<u64>,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut all = lock(self.turns);
        let Some(own) = all.get_mut(&self.visitor) else { return };
        match self.waits {
            Some(number) => own.waiting.retain(|w| *w != number),
            None => own.running -= 1,
        }
        if own.running == 0 && own.waiting.is_empty() {
            all.remove(&self.visitor);
        }
        self.has_changed.notify_all();
    }
}

struct Server<S: Service> {
    service: S,
    limits: Limits,
    stop: &'static Stop,
    jobs: Mutex<VecDeque<Job<S::Place>>>,
    has_job: Condvar,
    /// What the workers do: since when, and how it is asked to end.
    running: Mutex<Vec<(Instant, Arc<AtomicBool>)>>,
    calls: Mutex<Calls>,
    has_call: Condvar,
    turns: Mutex<HashMap<String, Turns>>,
    has_turn: Condvar,
    /// Connections that have their last answer.
    leaving: Leaving,
    /// Open connections, and bytes in all bodies.
    open: AtomicUsize,
    held: AtomicUsize,
}

/// Accepted connections, and the threads for them. A thread stays when its connection has ended.
#[derive(Default)]
struct Calls {
    /// Those that have to be refused, as there were too many when they came, are marked.
    waiting: VecDeque<(TcpStream, bool)>,
    idle: usize,
    threads: usize,
}

/// Connections with an answer after which the server hangs up. A client may still be sending then, such as the body of a
/// request that was refused for its headers. Closing a connection with something unread makes the system drop what the client
/// has not received yet, and the client sees a reset instead of the answer. So one thread reads and forgets what comes, until
/// the client closes the connection too, or has had as much time as for a body that is read.
#[derive(Default)]
struct Leaving {
    streams: Mutex<Vec<Leaver>>,
    has_some: Condvar,
}

struct Leaver {
    stream: TcpStream,
    since: Instant,
    /// When something came last, and how much in all.
    heard: Instant,
    read: usize,
}

impl Leaving {
    /// The answer has to be written. If there are too many, the oldest has to go.
    fn add(&self, stream: TcpStream) {
        if stream.shutdown(Shutdown::Write).is_err() || stream.set_nonblocking(true).is_err() {
            return;
        }
        let now = Instant::now();
        let mut streams = lock(&self.streams);
        if streams.len() >= LEAVERS {
            streams.remove(0);
        }
        streams.push(Leaver { stream, since: now, heard: now, read: 0 });
        self.has_some.notify_one();
    }

    fn see_off(&self, limits: &Limits, stop: &Stop) {
        loop {
            let mut streams = lock(&self.streams);
            while streams.is_empty() {
                streams = self.has_some.wait(streams).unwrap_or_else(|e| e.into_inner());
            }
            streams.retain_mut(|l| {
                // Whoever says nothing does not keep a server from stopping.
                let is_quiet = stop.is_asked() && l.heard.elapsed() > QUIET;
                !is_quiet && l.since.elapsed() < limits.patience + earned(l.read, limits) && l.is_there()
            });
            drop(streams);
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Leaver {
    /// Reads what there is, but not without end, as others have their turn. `false` if the client has gone.
    fn is_there(&mut self) -> bool {
        let mut part = [0; 64 << 10];
        for _ in 0..64 {
            match self.stream.read(&mut part) {
                Ok(0) => return false,
                Ok(n) => (self.read, self.heard) = (self.read + n, Instant::now()),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return e.kind() == ErrorKind::WouldBlock,
            }
        }
        true
    }
}

/// The time that a client has for this many bytes, besides that for the beginning.
fn earned(bytes: usize, limits: &Limits) -> Duration {
    Duration::from_secs((bytes / limits.rate.max(1)) as u64)
}

/// The most connections that are leaving at the same time. They have no thread and count against no other limit.
const LEAVERS: usize = 512;
/// How long a client that is leaving may say nothing when the server stops.
const QUIET: Duration = Duration::from_secs(1);
/// How often a thread that waits looks whether the server stops.
const TICK: Duration = Duration::from_millis(100);
/// Connections above the limit whose requests are read before they are told so. Others are told at once.
const REFUSED_AT_ONCE: usize = 16;
const TOO_MANY: &str = "The server has too many connections. Try again later";
const NO_TURN: &str = "Other requests from your address are still being worked on, and this one has waited too long for them. Try again later";
/// Waits until a request may be read, and tells whether it may. The second function tells whether its client has gone.
type Begin<'a> = dyn FnMut(&Request, &dyn Fn() -> bool) -> bool + 'a;
/// What a thread needs that reads and writes.
const SMALL_STACK: usize = 256 << 10;

/// Panics do not happen while a lock is held, so what it protects is whole.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Serves until `stop` is asked. Requests that were read by then are finished, for a while: the result tells
/// whether all were.
pub fn serve<S: Service>(listener: TcpListener, service: S, limits: Limits, stop: &'static Stop) -> std::io::Result<bool> {
    run(listener, Arc::new(Server::new(service, limits, stop)))
}

fn run<S: Service>(listener: TcpListener, server: Arc<Server<S>>) -> std::io::Result<bool> {
    let address = listener.local_addr()?;
    let (farewell, stop) = (server.limits.farewell, server.stop);
    for _ in 0..server.limits.workers.max(1) {
        server.start_worker()?;
    }
    let s = server.clone();
    Builder::new().name("leaving".into()).stack_size(SMALL_STACK).spawn(move || s.leaving.see_off(&s.limits, s.stop))?;
    let s = server.clone();
    let acceptor = Builder::new().name("acceptor".into()).stack_size(SMALL_STACK).spawn(move || s.accept(listener))?;
    while !stop.is_asked() {
        std::thread::sleep(TICK);
    }
    // The acceptor sees that it has to stop when the next connection comes.
    let local = match address.ip() {
        IpAddr::V4(a) if a.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(a) if a.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        a => a,
    };
    if TcpStream::connect_timeout(&SocketAddr::new(local, address.port()), Duration::from_secs(1)).is_ok() {
        let _ = acceptor.join();
    }
    let end = Instant::now() + farewell;
    let is_busy = || server.open.load(Ordering::SeqCst) > 0 || !lock(&server.leaving.streams).is_empty();
    while is_busy() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(server.open.load(Ordering::SeqCst) == 0)
}

/// So much of each body does not count against the limit for all: large ones of some must not have small ones of others refused. The number of
/// connections limits it.
const FREE: usize = 200 << 10;

/// Bytes of a body, of which those beyond [`FREE`] count against the limit for all, until this is dropped.
struct Held<'a>(&'a AtomicUsize, usize);

impl Held<'_> {
    fn counted(&self) -> usize {
        self.1.saturating_sub(FREE)
    }

    fn add(&mut self, bytes: usize, most: usize) -> bool {
        let before = self.counted();
        self.1 += bytes;
        let more = self.counted() - before;
        self.0.fetch_add(more, Ordering::SeqCst) + more <= most || more == 0
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(self.counted(), Ordering::SeqCst);
    }
}

impl<S: Service> Server<S> {
    fn new(service: S, limits: Limits, stop: &'static Stop) -> Server<S> {
        Server {
            service,
            limits,
            stop,
            jobs: Mutex::default(),
            has_job: Condvar::new(),
            running: Mutex::default(),
            calls: Mutex::default(),
            has_call: Condvar::new(),
            turns: Mutex::default(),
            has_turn: Condvar::new(),
            leaving: Leaving::default(),
            open: AtomicUsize::new(0),
            held: AtomicUsize::new(0),
        }
    }

    fn accept(self: Arc<Self>, listener: TcpListener) {
        while !self.stop.is_asked() {
            match listener.accept() {
                Ok((stream, _)) if !self.stop.is_asked() => self.clone().receive(stream),
                Ok(_) => {}
                // Such as a connection that was given up, or too many open files.
                Err(_) => std::thread::sleep(TICK),
            }
        }
    }

    /// Gives a connection to a thread that is free, or to a new one.
    fn receive(self: Arc<Self>, stream: TcpStream) {
        let others = self.open.fetch_add(1, Ordering::SeqCst);
        if others >= self.limits.connections + REFUSED_AT_ONCE {
            self.open.fetch_sub(1, Ordering::SeqCst);
            let mut response = self.service.refuse(503, TOO_MANY, &Request::default());
            self.service.finish(&mut response);
            // This thread may not wait. An answer this small fits into what the system holds for the connection.
            if stream.set_nonblocking(true).is_ok() {
                let mut all = head_of(&response, false);
                response.body.0.iter().for_each(|piece| all.extend_from_slice(piece));
                let _ = (&stream).write(&all);
                self.leaving.add(stream);
            }
            return;
        }
        let mut calls = lock(&self.calls);
        // Whoever has a place keeps it, even if many have come by the time that a thread is ready.
        calls.waiting.push_back((stream, others >= self.limits.connections));
        if calls.waiting.len() <= calls.idle {
            self.has_call.notify_one();
            return;
        }
        calls.threads += 1;
        let name = format!("connection {}", calls.threads);
        drop(calls);
        let s = self.clone();
        if Builder::new().name(name).stack_size(SMALL_STACK).spawn(move || s.answer_calls()).is_err() {
            let mut calls = lock(&self.calls);
            calls.threads -= 1;
            if calls.waiting.pop_back().is_some() {
                self.open.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }

    fn answer_calls(&self) {
        loop {
            let mut calls = lock(&self.calls);
            let (stream, is_one_too_many) = loop {
                if let Some(s) = calls.waiting.pop_front() {
                    break s;
                }
                calls.idle += 1;
                calls = self.has_call.wait(calls).unwrap_or_else(|e| e.into_inner());
                calls.idle -= 1;
            };
            drop(calls);
            let _ = catch_unwind(AssertUnwindSafe(|| self.converse(stream, is_one_too_many)));
            self.open.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Waits until fewer of this visitor's requests are worked on than may be. Nothing else is held in that time, so that others go past.
    fn turn(&self, visitor: &str, most: usize, has_gone: &dyn Fn() -> bool) -> Option<Turn<'_>> {
        let end = Instant::now() + self.limits.turn;
        let mut all = lock(&self.turns);
        let own = all.entry(visitor.to_string()).or_default();
        let number = own.next;
        own.next += 1;
        own.waiting.push_back(number);
        let mut turn = Turn { turns: &self.turns, has_changed: &self.has_turn, visitor: visitor.into(), waits: Some(number) };
        loop {
            // It is there as long as somebody waits.
            let own = all.get_mut(visitor).expect("a visitor who waits");
            if own.running < most.max(1) && own.waiting.front() == Some(&number) {
                own.waiting.pop_front();
                own.running += 1;
                turn.waits = None;
                // There may be room for the next one, too.
                self.has_turn.notify_all();
                return Some(turn);
            }
            drop(all);
            if has_gone() || Instant::now() >= end {
                return None;
            }
            all = lock(&self.turns);
            let own = all.get(visitor).expect("a visitor who waits");
            if own.running >= most.max(1) || own.waiting.front() != Some(&number) {
                all = self.has_turn.wait_timeout(all, TICK).unwrap_or_else(|e| e.into_inner()).0;
            }
        }
    }

    /// Asks the request that was worked on for longest to end, if that is long enough and nobody has asked it before. While a worker is free,
    /// nobody has to: on a busy computer it only takes a while to begin.
    fn ask_to_yield(&self) -> bool {
        let running = lock(&self.running);
        if running.len() < self.limits.workers {
            return false;
        }
        let left = running.iter().filter(|(since, r)| self.limits.yields.is_some_and(|y| since.elapsed() >= y) && !r.load(Ordering::SeqCst));
        left.min_by_key(|(since, _)| *since).map(|(_, r)| r.store(true, Ordering::SeqCst)).is_some()
    }

    fn start_worker(self: &Arc<Self>) -> std::io::Result<()> {
        let s = self.clone();
        Builder::new().name("worker".into()).stack_size(self.limits.stack).spawn(move || s.work()).map(drop)
    }

    fn work(self: &Arc<Self>) {
        loop {
            let mut jobs = lock(&self.jobs);
            let job = loop {
                if let Some(j) = jobs.pop_front() {
                    break j;
                }
                jobs = self.has_job.wait(jobs).unwrap_or_else(|e| e.into_inner());
            };
            drop(jobs);
            let Job { request, place, answer, has_begun } = job;
            let has_to_yield = request.has_to_yield.clone();
            lock(&self.running).push((Instant::now(), has_to_yield.clone()));
            // After that: whoever waits must not think that all are at work on others.
            has_begun.store(true, Ordering::SeqCst);
            let result = catch_unwind(AssertUnwindSafe(|| self.service.work(&request, place)));
            let response = result.unwrap_or_else(|_| self.service.refuse(500, "Internal error", &request));
            lock(&self.running).retain(|(_, r)| !Arc::ptr_eq(r, &has_to_yield));
            let _ = answer.send((request, response));
            if self.service.is_worn() && self.start_worker().is_ok() {
                return;
            }
        }
    }

    /// Reads requests from a connection and answers them, until either side has had enough.
    fn converse(&self, stream: TcpStream, is_one_too_many: bool) {
        let _ = stream.set_nodelay(true);
        let mut wire = Wire { stream: &stream, buffer: Vec::new(), start: 0, limits: &self.limits, stop: self.stop };
        for number in 0.. {
            let is_full = || self.open.load(Ordering::SeqCst) >= self.limits.connections;
            let idle = if number == 0 { self.limits.patience } else { self.limits.idle };
            if !wire.wait(idle, &is_full) {
                return;
            }
            let mut request = Request::default();
            let mut held = Held(&self.held, 0);
            let mut turn = None;
            let begin = &mut |r: &Request, has_gone: &dyn Fn() -> bool| {
                let Some((most, visitor)) = self.limits.for_visitor.zip(r.header("X-Visitor")) else { return true };
                turn = self.turn(visitor, most, has_gone);
                turn.is_some()
            };
            let read = wire.read_request(&mut request, &mut held, is_one_too_many, begin);
            let (mut response, goes_on) = match read {
                Ok(goes_on) => {
                    let response = self.service.quick(&request).unwrap_or_else(|| {
                        let is_gone = request.is_gone.clone();
                        let look = || is_gone.store(wire.has_hung_up(), Ordering::Relaxed);
                        // Whoever has to wait for others does it here, and not with one of the workers.
                        let place = match self.service.admit(&request, &look) {
                            Ok(place) => place,
                            Err(response) => return response,
                        };
                        let (answer, answers) = mpsc::channel();
                        let has_begun = Arc::new(AtomicBool::new(false));
                        let job = Job { request: std::mem::take(&mut request), place, answer, has_begun: has_begun.clone() };
                        lock(&self.jobs).push_back(job);
                        self.has_job.notify_one();
                        // One ends for each that waits.
                        let mut has_asked = false;
                        let (r, response) = loop {
                            match answers.recv_timeout(TICK) {
                                Ok(answer) => break answer,
                                Err(mpsc::RecvTimeoutError::Timeout) => {
                                    look();
                                    has_asked = has_asked || !has_begun.load(Ordering::SeqCst) && self.ask_to_yield();
                                }
                                Err(e) => panic!("workers answer every job: {e}"),
                            }
                        };
                        request = r;
                        response
                    });
                    (response, goes_on && !self.stop.is_asked())
                }
                Err(Problem::Lost) => return,
                Err(Problem::Refused(status, reason)) => (self.service.refuse(status, &reason, &request), false),
            };
            // Not until a slow client has taken its answer.
            drop(turn);
            self.service.finish(&mut response);
            let sent = wire.write_response(response, request.method == "HEAD", goes_on);
            if sent.is_err() {
                return;
            }
            if !goes_on {
                return self.leaving.add(stream);
            }
        }
    }
}

/// Why there is no request.
#[derive(Debug, PartialEq)]
enum Problem {
    /// The client is gone, or has been too slow to be told anything.
    Lost,
    Refused(u16, String),
}

fn refused<T>(status: u16, reason: impl Into<String>) -> Result<T, Problem> {
    Err(Problem::Refused(status, reason.into()))
}

fn is_token(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// Whether Java's class `URI` accepts these characters in a path or query.
fn is_uri(s: &str) -> bool {
    let bytes = s.as_bytes();
    (0..bytes.len()).all(|i| match bytes[i] {
        b'%' => bytes.get(i + 1..i + 3).is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit)),
        b => b.is_ascii_alphanumeric() || b"-_.!~'()*;/?:@&=+$,[]".contains(&b),
    })
}

/// One side of a connection.
struct Wire<'a> {
    stream: &'a TcpStream,
    /// What was received and not used yet begins at `start`.
    buffer: Vec<u8>,
    start: usize,
    limits: &'a Limits,
    stop: &'a Stop,
}

impl Wire<'_> {
    fn received(&self) -> &[u8] {
        &self.buffer[self.start..]
    }

    /// Reads what there is. `false` if nothing came for a moment.
    fn read_some(&mut self, end: Instant) -> Result<bool, Problem> {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Problem::Lost);
        }
        if self.start > 0 {
            self.buffer.drain(..self.start);
            self.start = 0;
        }
        let mut part = [0; 16 << 10];
        // A time of zero would mean without end.
        let _ = self.stream.set_read_timeout(Some(left.min(TICK).max(Duration::from_millis(1))));
        match self.stream.read(&mut part) {
            Ok(0) => Err(Problem::Lost),
            Ok(n) => {
                self.buffer.extend_from_slice(&part[..n]);
                Ok(true)
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => Ok(false),
            Err(_) => Err(Problem::Lost),
        }
    }

    /// Whether the client has closed the connection. What it has sent stays.
    fn has_hung_up(&self) -> bool {
        let _ = self.stream.set_read_timeout(Some(Duration::from_millis(1)));
        match self.stream.peek(&mut [0]) {
            Ok(n) => n == 0,
            Err(e) => !matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted),
        }
    }

    /// Waits for the beginning of a request.
    fn wait(&mut self, idle: Duration, is_full: &dyn Fn() -> bool) -> bool {
        let start = Instant::now();
        while self.received().is_empty() {
            // If there is no room for others, a connection that does nothing has to go.
            if self.stop.is_asked() || (is_full() && start.elapsed() > Duration::from_secs(1)) {
                return false;
            }
            if self.read_some(start + idle).is_err() {
                return false;
            }
        }
        true
    }

    /// The next line, without its end. `most` is what is left for the head.
    fn line(&mut self, end: Instant, most: &mut usize) -> Result<Vec<u8>, Problem> {
        let mut seen = 0;
        loop {
            if let Some(n) = self.received()[seen..].iter().position(|b| *b == b'\n') {
                let length = seen + n;
                let mut line = self.received()[..length].to_vec();
                self.start += length + 1;
                if length + 1 > *most {
                    return refused(431, "The request line and headers are too long");
                }
                *most -= length + 1;
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Ok(line);
            }
            seen = self.received().len();
            if seen > *most {
                return refused(431, "The request line and headers are too long");
            }
            while !self.read_some(end)? {}
        }
    }

    /// Fills in a request. The result tells whether the client may send another one after it.
    fn read_request(&mut self, r: &mut Request, held: &mut Held, is_one_too_many: bool, begin: &mut Begin) -> Result<bool, Problem> {
        let end = Instant::now() + self.limits.patience;
        let mut most = self.limits.head;
        let mut line = self.line(end, &mut most)?;
        while line.is_empty() {
            line = self.line(end, &mut most)?;
        }
        let version = parse_request_line(&line, r)?;
        loop {
            let line = self.line(end, &mut most)?;
            if line.is_empty() {
                break;
            }
            if r.headers.len() >= self.limits.headers {
                return refused(431, "There are too many headers");
            }
            r.headers.push(parse_header(&line)?);
        }
        if is_one_too_many {
            return refused(503, TOO_MANY);
        }
        let framing = framing(r)?;
        if let Some(e) = r.header("Expect") {
            if !e.eq_ignore_ascii_case("100-continue") {
                return refused(417, "The only expectation that is supported is 100-continue");
            }
        }
        if matches!(framing, Framing::Length(n) if n > self.limits.body) {
            return refused(413, self.too_large());
        }
        // What waits for others of its visitor takes no memory here: its body is still with the proxy.
        if framing != Framing::Length(0) && !begin(r, &|| self.has_hung_up()) {
            return refused(503, NO_TURN);
        }
        if r.header("Expect").is_some() && framing != Framing::Length(0) && self.received().is_empty() {
            self.write(b"HTTP/1.1 100 Continue\r\n\r\n", Instant::now(), &mut 0).map_err(|_| Problem::Lost)?;
        }
        match framing {
            Framing::Length(n) => self.read_body(&mut r.body, n, held, Instant::now())?,
            Framing::Chunked => self.read_chunks(&mut r.body, held)?,
        }
        let asks = |what: &str| {
            let all = r.headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case("Connection"));
            { all }.any(|(_, v)| v.split(',').any(|t| t.trim().eq_ignore_ascii_case(what)))
        };
        // `OPTIONS *` is for the server itself. Java's knows nothing about it, and hangs up.
        let goes_on = r.path != "*";
        Ok(goes_on && if version == 0 { asks("keep-alive") } else { !asks("close") })
    }

    fn too_large(&self) -> String {
        format!("The body is larger than the server's limit of {} bytes", self.limits.body)
    }

    /// Reads this many bytes of a body. `begin` is when the body began.
    fn read_body(&mut self, body: &mut Vec<u8>, length: usize, held: &mut Held, begin: Instant) -> Result<(), Problem> {
        let mut left = length;
        while left > 0 {
            if self.received().is_empty() {
                self.read_some(begin + self.limits.patience + earned(body.len(), self.limits))?;
                continue;
            }
            let n = left.min(self.received().len());
            if !held.add(n, self.limits.bodies) {
                return refused(503, "The server has too much to do");
            }
            body.extend_from_slice(&self.buffer[self.start..self.start + n]);
            self.start += n;
            left -= n;
        }
        Ok(())
    }

    fn read_chunks(&mut self, body: &mut Vec<u8>, held: &mut Held) -> Result<(), Problem> {
        let begin = Instant::now();
        loop {
            let end = begin + self.limits.patience + earned(body.len(), self.limits);
            let line = self.line(end, &mut 256)?;
            let size = line.split(|b| *b == b';').next().unwrap_or_default().trim_ascii();
            let digits = std::str::from_utf8(size).ok().filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit()));
            let Some(size) = digits.map(|s| usize::from_str_radix(s, 16)) else {
                return refused(400, "A chunk has no valid size");
            };
            let size = size.ok().filter(|n| *n <= self.limits.body.saturating_sub(body.len()));
            let Some(size) = size else { return refused(413, self.too_large()) };
            if size == 0 {
                let mut most = self.limits.head;
                while !self.line(end, &mut most)?.is_empty() {}
                return Ok(());
            }
            self.read_body(body, size, held, begin)?;
            match self.line(end, &mut 3) {
                Ok(rest) if rest.is_empty() => {}
                Err(Problem::Lost) => return Err(Problem::Lost),
                _ => return refused(400, "A chunk is longer than it says"),
            }
        }
    }

    /// Writes all of it to a client that takes it fast enough. `sent` is what it has taken since `begin`.
    fn write(&mut self, content: &[u8], begin: Instant, sent: &mut usize) -> std::io::Result<()> {
        let mut done = 0;
        while done < content.len() {
            let left = (begin + self.limits.patience + earned(*sent, self.limits)).saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ErrorKind::TimedOut.into());
            }
            self.stream.set_write_timeout(Some(left))?;
            match self.stream.write(&content[done..]) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(n) => {
                    done += n;
                    *sent += n;
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn write_response(&mut self, r: Response, is_head: bool, goes_on: bool) -> std::io::Result<()> {
        let (begin, mut done) = (Instant::now(), 0);
        let mut head = head_of(&r, goes_on);
        let mut pieces = if is_head { Vec::new() } else { r.body.0 }.into_iter().peekable();
        // What is short goes out at once.
        if let Some(first) = pieces.next_if(|p| p.len() <= PIECE) {
            head.extend_from_slice(&first);
        }
        // Each piece is free when it is sent.
        for piece in std::iter::once(head).chain(pieces) {
            self.write(&piece, begin, &mut done)?;
        }
        Ok(())
    }
}

fn head_of(r: &Response, goes_on: bool) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {} {}\r\nDate: {}\r\n", r.status, reason(r.status), date(now()));
    for (name, value) in &r.headers {
        // Nothing in a value may begin another header.
        let value: String = value.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        out += &format!("{name}: {value}\r\n");
    }
    // One that has no body by definition would say how long that of a 200 is.
    if r.status != 304 {
        out += &format!("Content-Length: {}\r\n", r.body.len());
    }
    if !goes_on {
        out += "Connection: close\r\n";
    }
    out += "\r\n";
    out.into_bytes()
}

/// Reads the method and target. Returns the minor version.
fn parse_request_line(line: &[u8], r: &mut Request) -> Result<u8, Problem> {
    let text = std::str::from_utf8(line).ok().filter(|t| t.is_ascii());
    let parts: Vec<&str> = text.unwrap_or_default().split(' ').collect();
    let [method, target, version] = parts[..] else { return refused(400, "Bad request line") };
    if !is_token(method) {
        return refused(400, "Bad request line");
    }
    r.method = method.into();
    let version = match version {
        "HTTP/1.1" => 1,
        "HTTP/1.0" => 0,
        v if v.starts_with("HTTP/") => return refused(505, "This version of HTTP is not supported"),
        _ => return refused(400, "Bad request line"),
    };
    // A fragment is not part of what is asked for.
    let target = target.split('#').next().unwrap_or_default();
    let absolute = ["http://", "https://"].iter().find_map(|p| target.strip_prefix(p));
    let target = absolute.map_or(target, |t| t.find('/').map_or("/", |i| &t[i..]));
    let (path, query) = target.split_once('?').map_or((target, None), |(p, q)| (p, Some(q)));
    // Java reads a second slash as the beginning of a host's name.
    if !(path.starts_with('/') || path == "*") || path.starts_with("//") || !is_uri(path) || !query.is_none_or(is_uri) {
        return refused(400, "Bad request URI");
    }
    r.path = path.into();
    r.query = query.map(str::to_string);
    Ok(version)
}

fn parse_header(line: &[u8]) -> Result<(String, String), Problem> {
    let colon = line.iter().position(|b| *b == b':');
    let name = colon.and_then(|i| std::str::from_utf8(&line[..i]).ok()).filter(|n| is_token(n));
    let (Some(name), Some(colon)) = (name, colon) else { return refused(400, "Bad header") };
    let value: String = line[colon + 1..].iter().map(|b| *b as char).collect();
    if value.chars().any(|c| c.is_control() && c != '\t') {
        return refused(400, "Bad header");
    }
    Ok((name.into(), value.trim().into()))
}

#[derive(Debug, PartialEq)]
enum Framing {
    Length(usize),
    Chunked,
}

/// How long the body is. Anything that two programs could understand in two ways is refused.
fn framing(r: &Request) -> Result<Framing, Problem> {
    let all = |name: &str| -> Vec<&str> {
        r.headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str()).collect()
    };
    let (lengths, codings) = (all("Content-Length"), all("Transfer-Encoding"));
    match (lengths.as_slice(), codings.as_slice()) {
        ([], []) => Ok(Framing::Length(0)),
        ([], [c]) if c.eq_ignore_ascii_case("chunked") => Ok(Framing::Chunked),
        ([], _) => refused(501, "The only transfer coding that is supported is chunked"),
        ([n, others @ ..], []) if others.iter().all(|o| o == n) && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
            // One that does not fit into a number is above any limit.
            Ok(Framing::Length(n.parse().unwrap_or(usize::MAX)))
        }
        (_, []) => refused(400, "Bad Content-Length"),
        _ => refused(400, "A request cannot have both Content-Length and Transfer-Encoding"),
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        304 => "Not Modified",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Content Too Large",
        417 => "Expectation Failed",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        505 => "HTTP Version Not Supported",
        _ => "Status",
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Seconds since 1970 as HTTP writes a time.
fn date(seconds: u64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (days, time) = (seconds / 86400, seconds % 86400);
    // Counting years from March makes the leap day the last one.
    let z = days + 719468;
    let (era, day_of_era) = (z / 146097, z % 146097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = (shifted + 2) % 12;
    let year = year_of_era + era * 400 + u64::from(month < 2);
    let (weekday, month) = (DAYS[(days % 7) as usize], MONTHS[month as usize]);
    format!("{weekday}, {day:02} {month} {year} {:02}:{:02}:{:02} GMT", time / 3600, time / 60 % 60, time % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The length of the answer to `/large`.
    const LARGE: usize = 8 << 20;

    /// Says what it was asked. `/blocked` takes until `is_free`, and `/patient` until the client has gone. `/later` is only
    /// admitted when it `is_free`, or when the client has gone.
    #[derive(Default)]
    struct Echo {
        is_free: AtomicBool,
        /// How many of `/blocked` have begun.
        blocked: AtomicUsize,
        waiting: AtomicUsize,
    }

    impl Service for Echo {
        type Place = ();
        fn quick(&self, r: &Request) -> Option<Response> {
            (r.path == "/quick").then(|| Response::new(200, "text/plain", "quick"))
        }
        fn admit(&self, r: &Request, look: &dyn Fn()) -> Result<(), Response> {
            if r.path == "/later" {
                self.waiting.fetch_add(1, Ordering::SeqCst);
                wait_until(|| {
                    look();
                    self.is_free.load(Ordering::SeqCst) || r.is_gone.load(Ordering::SeqCst)
                });
                self.waiting.fetch_sub(1, Ordering::SeqCst);
            }
            Ok(())
        }
        fn work(&self, r: &Request, _: ()) -> Response {
            match r.path.as_str() {
                "/panic" => panic!("asked to"),
                "/blocked" => {
                    self.blocked.fetch_add(1, Ordering::SeqCst);
                    wait_until(|| self.is_free.load(Ordering::SeqCst));
                }
                "/yields" => wait_until(|| r.has_to_yield.load(Ordering::SeqCst)),
                "/patient" => {
                    wait_until(|| r.is_gone.load(Ordering::SeqCst));
                    self.is_free.store(true, Ordering::SeqCst);
                }
                _ => {}
            }
            if r.path == "/large" {
                return Response::new(200, "text/plain", vec![b'x'; LARGE]);
            }
            Response::new(200, "text/plain", format!("{} {} {}", r.method, r.path, r.body.len()))
        }
        fn refuse(&self, status: u16, reason: &str, _: &Request) -> Response {
            Response::new(status, "text/plain", reason)
        }
    }

    fn start(limits: Limits) -> (SocketAddr, &'static Stop, std::thread::JoinHandle<bool>) {
        let (address, server, thread) = start_seen(limits);
        (address, server.stop, thread)
    }

    /// Also gives the server itself, so that a test can wait for what it knows.
    fn start_seen(limits: Limits) -> (SocketAddr, Arc<Server<Echo>>, std::thread::JoinHandle<bool>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let stop: &'static Stop = Box::leak(Box::default());
        let workers = if limits.for_visitor.is_some() { limits.workers } else { 2 };
        let limits = Limits { workers, stack: 1 << 20, ..limits };
        let server = Arc::new(Server::new(Echo::default(), limits, stop));
        let same = server.clone();
        (address, server, std::thread::spawn(move || run(listener, same).unwrap()))
    }

    /// Waits until something is so, however busy the machine is.
    fn wait_until(is_so: impl Fn() -> bool) {
        let begin = Instant::now();
        while !is_so() {
            assert!(begin.elapsed() < Duration::from_secs(60), "it did not happen");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Sends raw text and reads all that comes until the server hangs up.
    fn send(address: SocketAddr, text: &str) -> String {
        let mut s = TcpStream::connect(address).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let _ = s.write_all(text.as_bytes());
        let mut all = Vec::new();
        let _ = s.read_to_end(&mut all);
        String::from_utf8_lossy(&all).into_owned()
    }

    fn statuses(answer: &str) -> Vec<&str> {
        answer.match_indices("HTTP/1.1 ").map(|(i, _)| &answer[i + 9..i + 12]).collect()
    }

    const CLOSE: &str = "Connection: close\r\n";

    #[test]
    fn answers_requests() {
        let (at, stop, server) = start(Limits::default());
        let one = send(at, &format!("POST /a?b=c HTTP/1.1\r\nContent-Length: 3\r\n{CLOSE}\r\nabc"));
        assert!(one.starts_with("HTTP/1.1 200 OK\r\n") && one.ends_with("POST /a 3"), "{one}");
        let two = send(at, &format!("GET /quick HTTP/1.1\r\n\r\nPOST /b HTTP/1.1\r\nTransfer-Encoding: chunked\r\n{CLOSE}\r\n3;x=y\r\nabc\r\n10\r\n0123456789abcdef\r\n0\r\nX: y\r\n\r\n"));
        assert!(statuses(&two) == ["200", "200"] && two.ends_with("POST /b 19"), "{two}");
        assert!(send(at, "GET /a HTTP/1.0\r\n\r\n").ends_with("GET /a 0"));
        assert!(send(at, &format!("GET http://x.org/a HTTP/1.1\r\n{CLOSE}\r\n")).ends_with("GET /a 0"));
        let head = send(at, &format!("HEAD /abc HTTP/1.1\r\n{CLOSE}\r\n"));
        assert!(head.contains("Content-Length: 11\r\n") && head.ends_with("\r\n\r\n"), "{head}");
        let expecting = send(at, &format!("POST /a HTTP/1.1\r\nExpect: 100-continue\r\nContent-Length: 0\r\n{CLOSE}\r\n"));
        assert_eq!(statuses(&expecting), ["200"]);
        stop.ask();
        assert!(server.join().unwrap());
        assert!(TcpStream::connect(at).is_err());
    }

    #[test]
    fn refuses_what_is_wrong_or_too_large() {
        let limits = Limits { body: 100, head: 1000, headers: 5, ..Limits::default() };
        let (at, stop, _server) = start(limits);
        let long = "x".repeat(2000);
        for (text, status) in [
            ("nonsense\r\n\r\n".to_string(), "400"),
            ("GET  / HTTP/1.1\r\n\r\n".into(), "400"),
            ("G\u{e9}T / HTTP/1.1\r\n\r\n".into(), "400"),
            ("GET /a|b HTTP/1.1\r\n\r\n".into(), "400"),
            ("GET /%zz HTTP/1.1\r\n\r\n".into(), "400"),
            ("GET a HTTP/1.1\r\n\r\n".into(), "400"),
            ("GET / HTTP/2.0\r\n\r\n".into(), "505"),
            ("GET / HTTP/1.1\r\n folded: x\r\n\r\n".into(), "400"),
            ("GET / HTTP/1.1\r\nno colon\r\n\r\n".into(), "400"),
            ("GET / HTTP/1.1\r\nspace : x\r\n\r\n".into(), "400"),
            (format!("GET /{long} HTTP/1.1\r\n\r\n"), "431"),
            (format!("GET / HTTP/1.1\r\nX: {long}\r\n\r\n"), "431"),
            (format!("GET / HTTP/1.1\r\n{}\r\n", "X: y\r\n".repeat(6)), "431"),
            ("POST / HTTP/1.1\r\nContent-Length: 101\r\n\r\n".into(), "413"),
            ("POST / HTTP/1.1\r\nContent-Length: 99999999999999999999999\r\n\r\n".into(), "413"),
            ("POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n".into(), "400"),
            ("POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nab".into(), "400"),
            ("POST / HTTP/1.1\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n".into(), "400"),
            ("POST / HTTP/1.1\r\nTransfer-Encoding: gzip\r\n\r\n".into(), "501"),
            ("POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n".into(), "400"),
            ("POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffffffff\r\n".into(), "413"),
            ("POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n1\r\nabc\r\n".into(), "400"),
            ("POST / HTTP/1.1\r\nExpect: miracles\r\n\r\n".into(), "417"),
        ] {
            assert_eq!(statuses(&send(at, &text)), [status], "{text}");
        }
        stop.ask();
    }

    #[test]
    fn survives_panics_and_answers_quickly_while_busy() {
        let (at, server, _thread) = start_seen(Limits::default());
        for _ in 0..5 {
            assert_eq!(statuses(&send(at, &format!("GET /panic HTTP/1.1\r\n{CLOSE}\r\n"))), ["500"]);
        }
        let blocked: Vec<_> = (0..6).map(|_| std::thread::spawn(move || send(at, &format!("GET /blocked HTTP/1.1\r\n{CLOSE}\r\n")))).collect();
        // Two workers have one each, and the others wait.
        wait_until(|| server.service.blocked.load(Ordering::SeqCst) == 2 && lock(&server.jobs).len() == 4);
        assert_eq!(statuses(&send(at, &format!("GET /quick HTTP/1.1\r\n{CLOSE}\r\n"))), ["200"]);
        // They are finished when the server is asked to stop.
        server.stop.ask();
        server.service.is_free.store(true, Ordering::SeqCst);
        assert!(blocked.into_iter().all(|t| statuses(&t.join().unwrap()) == ["200"]));
    }

    #[test]
    fn those_that_wait_have_no_worker() {
        let (at, server, _thread) = start_seen(Limits::default());
        let later = format!("GET /later HTTP/1.1\r\n{CLOSE}\r\n");
        let gone = TcpStream::connect(at).unwrap();
        (&gone).write_all(later.as_bytes()).unwrap();
        let others: Vec<_> = (0..6).map(|_| (at, later.clone())).map(|(at, text)| std::thread::spawn(move || send(at, &text))).collect();
        let waiting = |n: usize| wait_until(|| server.service.waiting.load(Ordering::SeqCst) == n);
        waiting(7);
        assert_eq!(statuses(&send(at, &format!("GET /a HTTP/1.1\r\n{CLOSE}\r\n"))), ["200"]);
        drop(gone);
        waiting(6);
        server.service.is_free.store(true, Ordering::SeqCst);
        assert!(others.into_iter().all(|t| statuses(&t.join().unwrap()) == ["200"]));
        server.stop.ask();
    }

    #[test]
    fn gives_each_visitor_his_share() {
        let (at, server, _thread) = start_seen(Limits { workers: 4, for_visitor: Some(2), turn: Duration::from_secs(50), ..Limits::default() });
        let from = |who: &str, path: &str| format!("POST /{path} HTTP/1.1\r\n{who}Content-Length: 1\r\n{CLOSE}\r\nx");
        let ask = |text: String| std::thread::spawn(move || send(at, &text));
        let slow: Vec<_> = (0..5).map(|_| ask(from("X-Visitor: a\r\n", "blocked"))).collect();
        let waiting = |n: usize| wait_until(|| lock(&server.turns).get("a").is_some_and(|t| (t.running, t.waiting.len()) == (2, n)));
        waiting(3);
        // One who gives up leaves the queue.
        let gone = TcpStream::connect(at).unwrap();
        (&gone).write_all(from("X-Visitor: a\r\n", "blocked").as_bytes()).unwrap();
        waiting(4);
        drop(gone);
        waiting(3);
        // Others go past, also those who do not say who they are.
        assert_eq!(statuses(&send(at, &from("X-Visitor: b\r\n", "a"))), ["200"]);
        assert_eq!(statuses(&send(at, &from("", "a"))), ["200"]);
        assert_eq!(server.service.blocked.load(Ordering::SeqCst), 2);
        server.service.is_free.store(true, Ordering::SeqCst);
        assert!(slow.into_iter().all(|t| statuses(&t.join().unwrap()) == ["200"]));
        wait_until(|| lock(&server.turns).is_empty());
        server.stop.ask();

        let (at, server, _thread) = start_seen(Limits { for_visitor: Some(1), turn: Duration::from_millis(200), ..Limits::default() });
        let first = std::thread::spawn(move || send(at, &format!("POST /blocked HTTP/1.1\r\nX-Visitor: a\r\nContent-Length: 1\r\n{CLOSE}\r\nx")));
        wait_until(|| server.service.blocked.load(Ordering::SeqCst) == 1);
        let second = send(at, &format!("POST /a HTTP/1.1\r\nX-Visitor: a\r\nContent-Length: 1\r\n{CLOSE}\r\nx"));
        assert!(statuses(&second) == ["503"] && second.contains(NO_TURN), "{second}");
        server.service.is_free.store(true, Ordering::SeqCst);
        assert_eq!(statuses(&first.join().unwrap()), ["200"]);
        server.stop.ask();
    }

    #[test]
    fn what_takes_long_ends_for_those_that_wait() {
        let (at, server, _thread) = start_seen(Limits { yields: Some(Duration::from_millis(300)), ..Limits::default() });
        let ask = |path: &str| {
            let text = format!("GET /{path} HTTP/1.1\r\n{CLOSE}\r\n");
            std::thread::spawn(move || send(at, &text))
        };
        let running = |n: usize| wait_until(|| lock(&server.running).len() == n);
        let first = ask("yields");
        running(1);
        std::thread::sleep(Duration::from_millis(50));
        let second = ask("yields");
        running(2);
        // Nobody waits, so both go on.
        std::thread::sleep(Duration::from_millis(500));
        running(2);
        // One waits, so one ends: the first.
        assert_eq!(statuses(&ask("a").join().unwrap()), ["200"]);
        assert_eq!(statuses(&first.join().unwrap()), ["200"]);
        running(1);
        assert!(!second.is_finished());
        // The other one ends when there are two that wait.
        let third = ask("yields");
        running(2);
        assert_eq!(statuses(&ask("a").join().unwrap()), ["200"]);
        assert_eq!(statuses(&second.join().unwrap()), ["200"]);
        lock(&server.running).iter().for_each(|(_, r)| r.store(true, Ordering::SeqCst));
        assert_eq!(statuses(&third.join().unwrap()), ["200"]);
        server.stop.ask();
    }

    #[test]
    fn gives_up_on_slow_clients_and_too_many() {
        let limits = Limits { patience: Duration::from_millis(300), idle: Duration::from_millis(300), ..Limits::default() };
        let (at, stop, _server) = start(limits);
        let begin = Instant::now();
        assert_eq!(send(at, "GET / HTTP/1.1\r\nX"), "");
        assert_eq!(send(at, "POST / HTTP/1.1\r\nContent-Length: 10\r\n\r\nabc"), "");
        assert!(begin.elapsed() < Duration::from_secs(3));
        stop.ask();

        let (at, server, _thread) = start_seen(Limits { connections: 2, ..Limits::default() });
        // Those that say nothing at all have to go when there is no room for others, so these begin a request.
        let begin = || TcpStream::connect(at).and_then(|mut s| s.write_all(b"GET / HTTP/1.1\r\nX").map(|_| s)).unwrap();
        let connect = |n: usize| (0..n).map(|_| begin()).collect::<Vec<_>>();
        let are_open = |n: usize| server.open.load(Ordering::SeqCst) == n;
        let held = connect(2);
        wait_until(|| are_open(2));
        assert_eq!(statuses(&send(at, "GET / HTTP/1.1\r\n\r\n")), ["503"]);
        wait_until(|| are_open(2));
        // So many that they are not even heard.
        let more = connect(REFUSED_AT_ONCE);
        wait_until(|| are_open(2 + REFUSED_AT_ONCE));
        assert_eq!(statuses(&send(at, "")), ["503"]);
        drop((held, more));
        wait_until(|| are_open(0));
        assert_eq!(statuses(&send(at, &format!("GET / HTTP/1.1\r\n{CLOSE}\r\n"))), ["200"]);
        server.stop.ask();
    }

    #[test]
    fn notices_that_a_client_has_gone() {
        let (at, server, _thread) = start_seen(Limits::default());
        let mut client = TcpStream::connect(at).unwrap();
        // What it sends for later does not count as gone.
        client.write_all(b"GET /patient HTTP/1.1\r\n\r\nGET / HTTP/1.1\r\n").unwrap();
        std::thread::sleep(3 * TICK);
        assert!(!server.service.is_free.load(Ordering::SeqCst));
        drop(client);
        let mut client = TcpStream::connect(at).unwrap();
        client.write_all(b"GET /patient HTTP/1.1\r\n\r\n").unwrap();
        drop(client);
        wait_until(|| server.service.is_free.load(Ordering::SeqCst));
        server.stop.ask();
    }

    #[test]
    fn limits_all_bodies_together() {
        let (at, server, _thread) = start_seen(Limits { body: FREE + 1000, bodies: 1500, ..Limits::default() });
        let held = || server.held.load(Ordering::SeqCst);
        let mut first = TcpStream::connect(at).unwrap();
        let part = "x".repeat(FREE + 900);
        first.write_all(format!("POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n{part}", FREE + 1000).as_bytes()).unwrap();
        wait_until(|| held() >= 900);
        let post = |body: &str| send(at, &format!("POST / HTTP/1.1\r\nContent-Length: {}\r\n{CLOSE}\r\n{body}", body.len()));
        assert_eq!(statuses(&post(&part)), ["503"]);
        // Small ones go past, however much the others hold.
        server.held.fetch_add(5000, Ordering::SeqCst);
        assert_eq!(statuses(&post(&part[..FREE])), ["200"]);
        server.held.fetch_sub(5000, Ordering::SeqCst);
        drop(first);
        wait_until(|| held() == 0);
        assert_eq!(statuses(&post(&part)), ["200"]);
        server.stop.ask();
    }

    /// A client that sends all of its body before it reads, as simple ones do, and that takes its time.
    #[test]
    fn a_refusal_arrives_though_the_client_still_sends() {
        let limits = Limits { body: 1000, connections: 3, ..Limits::default() };
        let (at, server, _thread) = start_seen(limits);
        const SIZE: usize = 24 << 20;
        let ask = move |head: String, pause: Duration| {
            let mut s = TcpStream::connect(at).unwrap();
            s.write_all(head.as_bytes()).unwrap();
            std::thread::sleep(pause);
            s.write_all(&vec![b'x'; SIZE]).unwrap();
            std::thread::sleep(pause);
            let mut all = String::new();
            // This fails if the connection was reset.
            s.read_to_string(&mut all).unwrap();
            let (head, body) = all.split_once("\r\n\r\n").unwrap();
            assert!(head.contains(&format!("Content-Length: {}\r\n", body.len())), "{head}");
            head[9..12].to_string()
        };
        let head = |first: &str| format!("{first} HTTP/1.1\r\nContent-Length: {SIZE}\r\n\r\n");
        // More than the second for which the server once waited.
        let pause = Duration::from_millis(1300);
        let slow = [(head("POST /a"), "413"), (head("POST /a|b"), "400"), (head("POST"), "400")];
        let slow = slow.map(|(head, status)| (std::thread::spawn(move || ask(head, pause)), status));
        slow.into_iter().for_each(|(t, status)| assert_eq!(t.join().unwrap(), status));
        // A client has its answer before its place is free.
        wait_until(|| server.open.load(Ordering::SeqCst) == 0);
        // All places are taken: some requests are read before they are refused, and others are not.
        let _idle: Vec<_> = (0..3).map(|_| {
            let mut s = TcpStream::connect(at).unwrap();
            s.write_all(b"GET /blocked HTTP/1.1\r\n\r\n").unwrap();
            s
        }).collect();
        wait_until(|| server.open.load(Ordering::SeqCst) == 3);
        let many: Vec<_> = (0..REFUSED_AT_ONCE + 8).map(|_| {
            let head = head("POST /a");
            std::thread::spawn(move || ask(head, Duration::from_millis(100)))
        }).collect();
        many.into_iter().for_each(|t| assert_eq!(t.join().unwrap(), "503"));
        server.service.is_free.store(true, Ordering::SeqCst);
        server.stop.ask();
    }

    /// The system may still have to deliver most of an answer when the server is done with it.
    #[test]
    fn a_large_answer_arrives_at_a_slow_reader() {
        let (at, server, thread) = start_seen(Limits::default());
        let mut s = TcpStream::connect(at).unwrap();
        // What comes after the request is not read by anybody.
        write!(s, "GET /large HTTP/1.1\r\n{CLOSE}\r\nGET /a HTTP/1.1\r\n\r\n").unwrap();
        let (mut all, mut part) = (0, vec![0; 100_000]);
        loop {
            let n = s.read(&mut part).unwrap();
            if n == 0 {
                break;
            }
            all += n;
            s.write_all(b"more").unwrap();
            std::thread::sleep(Duration::from_millis(20));
            // The server may stop in the meantime, but not before this has arrived.
            server.stop.ask();
        }
        assert!(all > LARGE);
        drop(s);
        assert!(thread.join().unwrap());
    }

    #[test]
    fn writes_dates() {
        assert_eq!(date(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(date(951_827_696), "Tue, 29 Feb 2000 12:34:56 GMT");
        assert_eq!(date(1_798_761_599), "Thu, 31 Dec 2026 23:59:59 GMT");
    }
}
