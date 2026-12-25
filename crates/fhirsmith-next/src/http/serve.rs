//! Accepting connections and serving HTTP/1.1 on them (as `axum::serve` does), with two
//! additions: a connection that sends no complete request head for `connection_idle_seconds`
//! after it opens or after its previous response is closed, and a request body the handler
//! did not read to its end (a refusal, an error) is read and discarded, within the body
//! limits, so that the client, which sends its whole body before it reads, gets the answer
//! rather than a reset connection.
use super::body::{self, Bodies};
use axum::{Router, body::Body};
use hyper::body::{Body as HttpBody, Frame, Incoming, SizeHint};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{
    future::Future,
    net::IpAddr,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{OwnedSemaphorePermit, Semaphore, watch},
};
use tower::ServiceExt;

/// Peer IP address attached as a request extension by [`serve`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ClientIp(pub IpAddr);

/// Maximum detached body-drain tasks allowed concurrently.
const MAX_DRAIN_TASKS: usize = 64;

/// What a server's connections are held to (`serve`).
#[derive(Clone)]
pub struct Connections {
    pub(super) bodies: Arc<Bodies>,
    pub(super) max_request_bytes: usize,
    pub(super) idle: Duration,
    pub(super) max_connections: usize,
}

/// Serves `router` on `listener` until `shutdown` completes, then waits for open requests.
pub async fn serve(
    listener: TcpListener,
    router: Router,
    connections: Connections,
    shutdown: impl Future<Output = ()>,
) -> std::io::Result<()> {
    let (stop_tx, stop_rx) = watch::channel(());
    let (done_tx, done_rx) = watch::channel(());
    // (`max_connections` 0: no limit, and no permit taken)
    let conn_limit = (connections.max_connections > 0)
        .then(|| Arc::new(Semaphore::new(connections.max_connections)));
    let drain_limit = Arc::new(Semaphore::new(MAX_DRAIN_TASKS));
    let mut shutdown = std::pin::pin!(shutdown);
    loop {
        let permit = match &conn_limit {
            None => None,
            Some(limit) => tokio::select! {
                permit = limit.clone().acquire_owned() => match permit {
                    Ok(p) => Some(p),
                    Err(_) => break,
                },
                () = &mut shutdown => break,
            },
        };
        let (stream, peer) = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(pair) => pair,
                Err(error) => {
                    drop(permit);
                    if !matches!(
                        error.kind(),
                        std::io::ErrorKind::ConnectionRefused
                            | std::io::ErrorKind::ConnectionAborted
                            | std::io::ErrorKind::ConnectionReset
                    ) {
                        // (out of descriptors, for instance: wait rather than spin)
                        eprintln!("Accept failed: {error}");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    continue;
                }
            },
            () = &mut shutdown => {
                drop(permit);
                break;
            }
        };
        // (responses go out as written: with Nagle's algorithm a response's last segment
        // waits for the client's acknowledgement of the one before on a kept-alive connection)
        if let Err(error) = stream.set_nodelay(true) {
            eprintln!("TCP_NODELAY not set: {error}");
        }
        let router = router.clone();
        let limits = connections.clone();
        let drain = drain_limit.clone();
        let peer_ip = peer.ip();
        let service = hyper::service::service_fn(move |request: hyper::Request<Incoming>| {
            let expects_continue = request
                .headers()
                .get(axum::http::header::EXPECT)
                .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"100-continue"));
            let mut request = request.map(|incoming| {
                Body::new(Drained {
                    inner: Some(incoming),
                    limits: limits.clone(),
                    drain_limit: drain.clone(),
                    polled: false,
                    expects_continue,
                })
            });
            request.extensions_mut().insert(ClientIp(peer_ip));
            router.clone().oneshot(request)
        });
        let mut stop = stop_rx.clone();
        let done = done_rx.clone();
        let idle = connections.idle;
        tokio::spawn(async move {
            let _permit = permit;
            let mut builder = hyper::server::conn::http1::Builder::new();
            builder.timer(TokioTimer::new()).header_read_timeout(idle);
            let conn = builder.serve_connection(TokioIo::new(stream), service);
            let mut conn = std::pin::pin!(conn);
            tokio::select! {
                _ = conn.as_mut() => {}
                _ = stop.changed() => {
                    conn.as_mut().graceful_shutdown();
                    let _ = conn.await;
                }
            }
            drop(done);
        });
    }
    drop(stop_rx);
    let _ = stop_tx.send(());
    drop(done_rx);
    done_tx.closed().await;
    Ok(())
}

/// A request body that, dropped before its end, is read to its end on a task of its own.
struct Drained {
    inner: Option<Incoming>,
    limits: Connections,
    drain_limit: Arc<Semaphore>,
    /// The handler asked for a frame (so a client waiting for 100 Continue has had it).
    polled: bool,
    expects_continue: bool,
}

impl HttpBody for Drained {
    type Data = axum::body::Bytes;
    type Error = hyper::Error;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        self.polled = true;
        match self.inner.as_mut() {
            Some(inner) => Pin::new(inner).poll_frame(cx),
            None => Poll::Ready(None),
        }
    }
    fn is_end_stream(&self) -> bool {
        self.inner.as_ref().is_none_or(HttpBody::is_end_stream)
    }
    fn size_hint(&self) -> SizeHint {
        self.inner
            .as_ref()
            .map_or_else(|| SizeHint::with_exact(0), HttpBody::size_hint)
    }
}

impl Drop for Drained {
    fn drop(&mut self) {
        let Some(inner) = self.inner.take() else {
            return;
        };
        if inner.is_end_stream()
            || (self.expects_continue && !self.polled)
            || inner.size_hint().lower() > self.limits.max_request_bytes as u64
        {
            return;
        }
        let Ok(drain_permit): Result<OwnedSemaphorePermit, _> =
            self.drain_limit.clone().try_acquire_owned()
        else {
            return;
        };
        let limits = self.limits.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _drain_permit = drain_permit;
                body::discard(&limits.bodies, limits.max_request_bytes, inner).await;
            });
        }
    }
}
