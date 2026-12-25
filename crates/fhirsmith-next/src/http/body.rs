//! Reading a request body before the request is queued (`handle_request`): how much memory
//! the bodies of requests being read or run may hold together, and how slowly a body may
//! arrive. A body holds only the bytes that have arrived, so any number may be read at once;
//! a slow one is dropped by its deadline.
use super::Error;
use axum::body::{Body, Bytes, HttpBody};
use http_body_util::BodyExt;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Shared by every endpoint of a server.
pub(super) struct Bodies {
    /// One permit per byte of a body that has arrived, held until its request ends
    /// (`max_body_memory_bytes`).
    memory: Arc<Semaphore>,
    /// The longest a body may go without a byte, and the time it has before the rate counts.
    timeout: Duration,
    /// After `timeout`, the least average rate a body must keep (0: none).
    min_rate: u64,
}

impl Bodies {
    pub(super) fn new(memory: usize, timeout: Duration, min_rate: u64) -> Self {
        Self {
            memory: Arc::new(Semaphore::new(memory)),
            timeout,
            min_rate,
        }
    }

    /// When a body that started at `start`, last sent a byte at `last` and has sent
    /// `received` bytes is given up.
    fn deadline(&self, start: Instant, last: Instant, received: usize) -> Instant {
        let idle = last + self.timeout;
        if self.min_rate == 0 {
            return idle;
        }
        let paced = Duration::from_secs_f64(received as f64 / self.min_rate as f64);
        (start + self.timeout)
            .checked_add(paced)
            .map_or(idle, |paced| idle.min(paced))
    }

    fn reserve(&self, held: &mut Option<OwnedSemaphorePermit>, bytes: usize) -> Result<(), Error> {
        if bytes == 0 {
            return Ok(());
        }
        let permit = u32::try_from(bytes)
            .ok()
            .and_then(|n| self.memory.clone().try_acquire_many_owned(n).ok())
            .ok_or_else(|| Error::busy("Request body memory is in use"))?;
        match held {
            Some(held) => held.merge(permit),
            None => *held = Some(permit),
        }
        Ok(())
    }
}

/// The memory a request body holds, given back when its request ends.
pub(super) type Held = Option<OwnedSemaphorePermit>;

/// Reads `body` (at most `max` bytes) under `bodies`' limits. Errors: 413 over `max`, 503
/// (with Retry-After) when the memory is taken, 408 when it arrives too slowly, 400 when it
/// cannot be read.
pub(super) async fn read(
    bodies: &Bodies,
    max: usize,
    mut body: Body,
) -> Result<(Bytes, Held), Error> {
    let hint = body.size_hint();
    if hint.exact() == Some(0) {
        return Ok((Bytes::new(), None));
    }
    let too_large = || {
        Error::new(
            413,
            "too-costly",
            "Request body exceeded the configured limit",
        )
    };
    let declared = usize::try_from(hint.lower()).unwrap_or(usize::MAX);
    if declared > max {
        return Err(too_large());
    }
    let mut held = None;
    let start = Instant::now();
    let mut last = start;
    // the first chunk is kept as it came (most bodies arrive in one); later ones are copied
    let mut first: Option<Bytes> = None;
    let mut joined: Vec<u8> = Vec::new();
    let mut received = 0usize;
    loop {
        let deadline = bodies.deadline(start, last, received);
        let frame = match tokio::time::timeout_at(deadline.into(), body.frame()).await {
            Err(_) => {
                return Err(Error::new(
                    408,
                    "timeout",
                    "Request body was not received in time",
                ));
            }
            Ok(None) => break,
            Ok(Some(Err(_))) => {
                return Err(Error::new(400, "invalid", "Unable to read request body"));
            }
            Ok(Some(Ok(frame))) => frame,
        };
        let Ok(data) = frame.into_data() else {
            continue;
        };
        if data.is_empty() {
            continue;
        }
        last = Instant::now();
        received = received.saturating_add(data.len());
        if received > max {
            return Err(too_large());
        }
        // memory is reserved as bytes arrive, and the buffer takes the declared length only
        // once half of it is in, so a client that declares a large body and trickles it
        // holds next to nothing
        bodies.reserve(&mut held, data.len())?;
        match first.take() {
            None if joined.is_empty() => first = Some(data),
            None => {
                if received * 2 >= declared {
                    joined.reserve(declared.saturating_sub(joined.len()));
                }
                joined.extend_from_slice(&data);
            }
            Some(first) => {
                if received * 2 >= declared {
                    joined.reserve(declared.max(received));
                }
                joined.extend_from_slice(&first);
                joined.extend_from_slice(&data);
            }
        }
    }
    let bytes = match first {
        Some(first) => first,
        None => Bytes::from(joined),
    };
    Ok((bytes, held))
}

/// Reads and drops what is left of a body the handler did not read to its end (`serve`):
/// at most `max` bytes in all, under the same deadlines as `read`; nothing is kept.
pub(super) async fn discard<B: HttpBody<Data = Bytes> + Unpin>(
    bodies: &Bodies,
    max: usize,
    mut body: B,
) {
    let start = Instant::now();
    let mut last = start;
    let mut received = 0usize;
    loop {
        let deadline = bodies.deadline(start, last, received);
        match tokio::time::timeout_at(deadline.into(), body.frame()).await {
            Ok(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref() {
                    last = Instant::now();
                    received = received.saturating_add(data.len());
                    if received > max {
                        return;
                    }
                }
            }
            _ => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{App, request, tests::app};
    use std::{
        io::{Read, Write},
        net::{SocketAddr, TcpStream},
        time::{Duration, Instant},
    };

    const VALIDATE: &str = r#"{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://unitsofmeasure.org"},{"name":"code","valueCode":"mg"}]}"#;

    /// The app on a loopback port of its own, served as `main` serves it, with connections
    /// closed after 1 s without a request.
    async fn serve(app: App) -> SocketAddr {
        let connections = super::super::Connections {
            bodies: app.config.bodies.clone(),
            max_request_bytes: app.config.max_request_bytes,
            idle: Duration::from_secs(1),
            max_connections: 0,
        };
        let router = axum::Router::new()
            .route("/r4/{*remaining}", axum::routing::any(request))
            .with_state(app);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(super::super::serve(
            listener,
            router,
            connections,
            std::future::pending(),
        ));
        addr
    }

    /// A client that sends the headers of a POST with a `length`-byte body, then one byte.
    fn slow_upload(addr: SocketAddr, length: usize) -> TcpStream {
        partial_upload(addr, length, 1)
    }

    /// A client that sends the headers of a POST with a `length`-byte body, then `sent`
    /// bytes of it (or as many as the server takes).
    fn partial_upload(addr: SocketAddr, length: usize, sent: usize) -> TcpStream {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        stream
            .write_all(
                format!(
                    "POST /r4/CodeSystem/$validate-code HTTP/1.1\r\nHost: x\r\n\
                     Content-Type: application/fhir+json\r\nContent-Length: {length}\r\n\r\n{{"
                )
                .as_bytes(),
            )
            .unwrap();
        let _ = stream.write_all(&vec![b' '; sent - 1]);
        stream
    }

    /// The status line and headers of the response on `stream` (None: closed without one).
    fn response_head(stream: &mut TcpStream) -> Option<String> {
        let mut head = Vec::new();
        let mut byte = [0u8];
        while !head.ends_with(b"\r\n\r\n") {
            match stream.read(&mut byte) {
                Ok(1) => head.push(byte[0]),
                _ => return None,
            }
        }
        Some(String::from_utf8_lossy(&head).into_owned())
    }

    fn status(head: &str) -> u16 {
        head[9..12].parse().unwrap()
    }

    /// One request on a connection of its own, its body sent in pieces of `piece` bytes
    /// every `gap`: the response head and body, and how long it took.
    fn send(
        addr: SocketAddr,
        method: &str,
        path: &str,
        body: &[u8],
        (piece, gap): (usize, Duration),
    ) -> (String, String, Duration) {
        let at = Instant::now();
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let mut text = format!("{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n");
        if !body.is_empty() {
            text += &format!(
                "Content-Type: application/fhir+json\r\nContent-Length: {}\r\n",
                body.len()
            );
        }
        text += "\r\n";
        stream.write_all(text.as_bytes()).unwrap();
        for chunk in body.chunks(piece.max(1)) {
            if !gap.is_zero() {
                std::thread::sleep(gap);
            }
            if stream.write_all(chunk).is_err() {
                break;
            }
        }
        let head = response_head(&mut stream).expect("a response");
        let mut rest = String::new();
        let _ = stream.read_to_string(&mut rest);
        (head, rest, at.elapsed())
    }

    fn quick(addr: SocketAddr, method: &str, path: &str, body: &str) -> (String, Duration) {
        let (head, _, took) = send(
            addr,
            method,
            path,
            body.as_bytes(),
            (body.len(), Duration::ZERO),
        );
        (head, took)
    }

    async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        tokio::task::spawn_blocking(f).await.unwrap()
    }

    /// A metadata read and a small validation, each answered at once with 200.
    async fn served_at_once(addr: SocketAddr) {
        let (head, took) = blocking(move || quick(addr, "GET", "/r4/metadata", "")).await;
        assert_eq!(
            (status(&head), took < Duration::from_millis(500)),
            (200, true),
            "metadata {head} after {took:?}"
        );
        let (head, took) =
            blocking(move || quick(addr, "POST", "/r4/CodeSystem/$validate-code", VALIDATE)).await;
        assert_eq!(
            (status(&head), took < Duration::from_millis(500)),
            (200, true),
            "validate-code {head} after {took:?}"
        );
    }

    // 80 clients send headers and then trickle a body (more than the queue and workers
    // together, 34 here): a lookup and a small validation are still answered at once, and
    // the slow clients get 408 at the body timeout (1 s here), before the request timeout
    // (5 s).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn slow_uploads_do_not_shut_out_quick_requests() {
        let addr = serve(app()).await;
        let at = Instant::now();
        let slow: Vec<TcpStream> =
            blocking(move || (0..80).map(|_| slow_upload(addr, 1000)).collect()).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        served_at_once(addr).await;
        for mut stream in slow {
            let head = blocking(move || response_head(&mut stream)).await.unwrap();
            assert_eq!(status(&head), 408, "{head}");
        }
        let took = at.elapsed();
        assert!(
            took > Duration::from_millis(900) && took < Duration::from_secs(3),
            "{took:?}"
        );
    }

    // A client whose body is refused part way (its memory does not fit) still reads the
    // 503 with Retry-After after sending the rest of its body, as clients do before they
    // read, rather than finding the connection reset; the connection then serves another
    // request.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_refused_body_gets_its_answer() {
        let addr = serve(app()).await;
        let held: Vec<TcpStream> = blocking(move || {
            (0..2)
                .map(|_| partial_upload(addr, 999_000, 900_000))
                .collect()
        })
        .await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let (head, rest) = blocking(move || {
            let body = format!("{{{}{}", " ".repeat(990_000), &VALIDATE[1..]);
            let mut stream = TcpStream::connect(addr).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(20)))
                .unwrap();
            let text = format!(
                "POST /r4/CodeSystem/$validate-code HTTP/1.1\r\nHost: x\r\n\
                 Content-Type: application/fhir+json\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            stream.write_all(text.as_bytes()).unwrap();
            // the whole body is sent before anything is read
            stream.write_all(body.as_bytes()).unwrap();
            let head = response_head(&mut stream).expect("an answer, not a reset");
            let length: usize = head
                .to_ascii_lowercase()
                .split("content-length: ")
                .nth(1)
                .and_then(|rest| rest.split("\r\n").next())
                .and_then(|n| n.parse().ok())
                .unwrap();
            let mut answer = vec![0; length];
            stream.read_exact(&mut answer).unwrap();
            stream
                .write_all(b"GET /r4/metadata HTTP/1.1\r\nHost: x\r\n\r\n")
                .unwrap();
            (head, response_head(&mut stream))
        })
        .await;
        assert_eq!(status(&head), 503, "{head}");
        assert!(
            head.to_ascii_lowercase().contains("\r\nretry-after: 1\r\n"),
            "{head}"
        );
        assert_eq!(rest.map(|head| status(&head)), Some(200));
        drop(held);
    }

    // A connection that sends nothing, and one that stays open after its answer, are closed
    // after the idle time (1 s here); one that keeps sending requests is not.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn idle_connections_are_closed() {
        let addr = serve(app()).await;
        let (silent, idle, busy) = blocking(move || {
            let at = Instant::now();
            let mut silent = TcpStream::connect(addr).unwrap();
            let mut idle = TcpStream::connect(addr).unwrap();
            let mut busy = TcpStream::connect(addr).unwrap();
            for stream in [&silent, &idle, &busy] {
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
            }
            let get = b"GET /r4/metadata HTTP/1.1\r\nHost: x\r\n\r\n";
            idle.write_all(get).unwrap();
            let head = response_head(&mut idle).unwrap();
            let length: usize = head
                .to_ascii_lowercase()
                .split("content-length: ")
                .nth(1)
                .and_then(|rest| rest.split("\r\n").next())
                .and_then(|n| n.parse().ok())
                .unwrap();
            let mut answer = vec![0; length];
            idle.read_exact(&mut answer).unwrap();
            let mut busy_ok = true;
            while at.elapsed() < Duration::from_millis(2_500) {
                busy.write_all(get).unwrap();
                let head = response_head(&mut busy);
                busy_ok &= head.as_deref().map(status) == Some(200);
                if let Some(head) = head {
                    let length: usize = head
                        .to_ascii_lowercase()
                        .split("content-length: ")
                        .nth(1)
                        .and_then(|rest| rest.split("\r\n").next())
                        .and_then(|n| n.parse().ok())
                        .unwrap();
                    let mut answer = vec![0; length];
                    busy.read_exact(&mut answer).unwrap();
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            let closed = |stream: &mut TcpStream| {
                let at = Instant::now();
                let mut byte = [0u8];
                (matches!(stream.read(&mut byte), Ok(0)), at.elapsed())
            };
            (closed(&mut silent), closed(&mut idle), busy_ok)
        })
        .await;
        assert!(silent.0 && idle.0, "{silent:?} {idle:?}");
        assert!(busy, "a connection in use is kept");
    }

    // Bodies of requests being read hold the memory of the bytes that have arrived, up to
    // the budget (2.5 MB here): two bodies that sent 900 KB hold 1.8 MB and a third is
    // refused with 503 once its bytes do not fit; small ones still fit; clients that only
    // declare a large body hold next to nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn body_memory_is_capped() {
        let app = app();
        let addr = serve(app).await;
        let declared: Vec<TcpStream> =
            blocking(move || (0..3).map(|_| slow_upload(addr, 999_000)).collect()).await;
        let sent: Vec<TcpStream> = blocking(move || {
            (0..2)
                .map(|_| partial_upload(addr, 999_000, 900_000))
                .collect()
        })
        .await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        served_at_once(addr).await;
        let mut third = blocking(move || partial_upload(addr, 999_000, 900_000)).await;
        let head = blocking(move || response_head(&mut third)).await.unwrap();
        assert_eq!(status(&head), 503, "{head}");
        assert!(
            head.to_ascii_lowercase().contains("\r\nretry-after: 1\r\n"),
            "{head}"
        );
        served_at_once(addr).await;
        drop((declared, sent));
    }

    // An honest body that takes longer than the body timeout (1 s) but keeps the least rate
    // (1,000 bytes/s here) is read in full and answered; a body larger than the limit
    // (1 MB here) is refused with 413 as before.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn steady_slow_uploads_are_read_in_full() {
        let app = app();
        let addr = serve(app).await;
        let padded = format!("{{{}{}", " ".repeat(6_000), &VALIDATE[1..]);
        let (head, body, took) = blocking(move || {
            send(
                addr,
                "POST",
                "/r4/CodeSystem/$validate-code",
                padded.as_bytes(),
                (500, Duration::from_millis(200)),
            )
        })
        .await;
        assert_eq!(status(&head), 200, "{head}{body}");
        assert!(
            body.contains(r#""name":"result","valueBoolean":true"#),
            "{body}"
        );
        assert!(took > Duration::from_secs(2), "{took:?}");
        let large = format!("{{{}{}", " ".repeat(1_000_001), &VALIDATE[1..]);
        let (head, _, _) = blocking(move || {
            send(
                addr,
                "POST",
                "/r4/CodeSystem/$validate-code",
                large.as_bytes(),
                (1 << 20, Duration::ZERO),
            )
        })
        .await;
        assert_eq!(status(&head), 413, "{head}");
    }
}
