"""Transparent HTTP logging proxy and loopback port allocation helpers."""

from __future__ import annotations

import http.client
import http.server
import json
import socket
import threading
import time
from typing import Any

HOP_BY_HOP = frozenset(
    {
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "te",
        "trailers",
        "transfer-encoding",
        "upgrade",
        "proxy-connection",
        "content-length",
    }
)


def free_port(reserved: frozenset[int] = frozenset({9095})) -> int:
    """Allocate an ephemeral unused loopback TCP port, skipping reserved ports."""
    while True:
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        if port not in reserved:
            return port


class PortPool:
    """Deterministic loopback TCP port allocator within `[lo, hi]`."""

    def __init__(
        self, lo: int, hi: int, *, reserved: frozenset[int] = frozenset({9095})
    ) -> None:
        self._lo = lo
        self._hi = hi
        self._reserved = reserved
        self._used: set[int] = set()

    def alloc(self) -> int:
        for p in range(self._lo, self._hi + 1):
            if p in self._used or p in self._reserved:
                continue
            with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
                sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
                try:
                    sock.bind(("127.0.0.1", p))
                except OSError:
                    continue
            self._used.add(p)
            return p
        raise RuntimeError(f"No free port available in {self._lo}..{self._hi}")

    def release(self, port: int) -> None:
        self._used.discard(port)


def try_parse_json(raw: bytes, content_type: str) -> Any:
    if not raw:
        return None
    if "json" in content_type.lower() or raw.lstrip().startswith((b"{", b"[")):
        try:
            return json.loads(raw.decode("utf-8"))
        except Exception:
            pass
    return raw.decode("utf-8", errors="replace")


def _read_chunked(rfile: Any) -> bytes:
    chunks: list[bytes] = []
    while True:
        line = rfile.readline()
        if not line:
            break
        size_str = line.split(b";", 1)[0].strip()
        if not size_str:
            continue
        size = int(size_str, 16)
        if size == 0:
            while True:
                trl = rfile.readline()
                if trl in (b"\r\n", b"\n", b""):
                    break
            break
        chunks.append(rfile.read(size))
        rfile.read(2)  # CRLF
    return b"".join(chunks)


class LoggingProxy:
    """Lightweight transparent HTTP logging proxy sitting in front of a TX server.

    Supports both ephemeral listening ports (`listen_port=0`) and explicit ports,
    and handles both `Content-Length` and chunked request bodies.
    """

    def __init__(
        self,
        upstream_host: str,
        upstream_port: int,
        *,
        listen_port: int = 0,
        upstream_timeout: float = 240.0,
    ) -> None:
        self.upstream_host = upstream_host
        self.upstream_port = upstream_port
        self.listen_port = listen_port
        self.port = listen_port
        self.upstream_timeout = upstream_timeout
        self.records: list[dict[str, Any]] = []
        self._lock = threading.Lock()
        self._seq = 0
        self._server: http.server.ThreadingHTTPServer | None = None
        self._thread: threading.Thread | None = None

    def reset_records(self) -> list[dict[str, Any]]:
        with self._lock:
            old = self.records
            self.records = []
            self._seq = 0
            return old

    def start(self) -> int:
        proxy = self

        class ReuseThreadingHTTPServer(http.server.ThreadingHTTPServer):
            allow_reuse_address = True

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, format: str, *args: Any) -> None:
                pass  # quiet

            def _handle(self) -> None:
                t0 = time.monotonic()
                te = (self.headers.get("Transfer-Encoding") or "").lower()
                if "chunked" in te:
                    req_raw = _read_chunked(self.rfile)
                else:
                    content_len = int(self.headers.get("Content-Length", "0") or "0")
                    req_raw = self.rfile.read(content_len) if content_len > 0 else b""

                fwd_headers: dict[str, str] = {}
                for k, v in self.headers.items():
                    kl = k.lower()
                    if kl in HOP_BY_HOP or kl in ("host", "accept-encoding"):
                        continue
                    fwd_headers[k] = v
                fwd_headers["Host"] = f"{proxy.upstream_host}:{proxy.upstream_port}"
                fwd_headers["Accept-Encoding"] = "identity"
                if req_raw:
                    fwd_headers["Content-Length"] = str(len(req_raw))

                conn = http.client.HTTPConnection(
                    proxy.upstream_host,
                    proxy.upstream_port,
                    timeout=proxy.upstream_timeout,
                )
                try:
                    conn.request(
                        self.command, self.path, body=req_raw, headers=fwd_headers
                    )
                    resp = conn.getresponse()
                    resp_raw = resp.read()
                    resp_status = resp.status
                    resp_reason = resp.reason
                    resp_headers = resp.getheaders()
                except Exception as exc:
                    err_body = json.dumps(
                        {
                            "resourceType": "OperationOutcome",
                            "issue": [
                                {
                                    "severity": "fatal",
                                    "code": "exception",
                                    "diagnostics": f"proxy upstream error: {exc}",
                                }
                            ],
                        }
                    ).encode("utf-8")
                    resp_status = 502
                    resp_reason = "Bad Gateway"
                    resp_headers = [("Content-Type", "application/fhir+json")]
                    resp_raw = err_body
                finally:
                    conn.close()

                elapsed_ms = round((time.monotonic() - t0) * 1000.0, 2)
                req_ct = self.headers.get("Content-Type", "")
                resp_ct = ""
                for hk, hv in resp_headers:
                    if hk.lower() == "content-type":
                        resp_ct = hv
                        break

                selected_req_hdrs = {
                    k.lower(): v
                    for k, v in self.headers.items()
                    if k.lower()
                    in ("accept", "content-type", "x-cache-id", "accept-language")
                }

                with proxy._lock:
                    proxy._seq += 1
                    seq = proxy._seq
                    proxy.records.append(
                        {
                            "seq": seq,
                            "method": self.command,
                            "path": self.path,
                            "req_headers": selected_req_hdrs,
                            "req_body": try_parse_json(req_raw, req_ct),
                            "req_raw_len": len(req_raw),
                            "status": resp_status,
                            "resp_content_type": resp_ct,
                            "resp_body": try_parse_json(resp_raw, resp_ct),
                            "resp_raw_len": len(resp_raw),
                            "elapsed_ms": elapsed_ms,
                        }
                    )

                self.send_response(resp_status, resp_reason)
                for hk, hv in resp_headers:
                    if hk.lower() in HOP_BY_HOP:
                        continue
                    self.send_header(hk, hv)
                self.send_header("Content-Length", str(len(resp_raw)))
                self.send_header("Connection", "close")
                self.end_headers()
                if resp_raw and self.command != "HEAD":
                    self.wfile.write(resp_raw)

            do_GET = _handle
            do_POST = _handle
            do_PUT = _handle
            do_DELETE = _handle
            do_HEAD = _handle
            do_OPTIONS = _handle

        self._server = ReuseThreadingHTTPServer(
            ("127.0.0.1", self.listen_port), Handler
        )
        self._server.daemon_threads = True
        self.port = self._server.server_address[1]
        self.listen_port = self.port
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()
        return self.port

    def stop(self) -> None:
        if self._server is not None:
            self._server.shutdown()
            self._server.server_close()
            self._server = None
        if self._thread is not None:
            self._thread.join(timeout=5)
            self._thread = None

    def __enter__(self) -> LoggingProxy:
        self.start()
        return self

    def __exit__(self, *exc: Any) -> None:
        self.stop()
