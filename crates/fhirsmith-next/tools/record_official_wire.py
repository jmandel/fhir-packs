#!/usr/bin/env python3
"""Forward a local Java TxTester run and record the HTTP exchanges on disk."""
import argparse
import base64
import gzip
import hashlib
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import signal
import threading


HOP_HEADERS = {"connection", "keep-alive", "proxy-authenticate", "proxy-authorization",
               "te", "trailer", "transfer-encoding", "upgrade"}


def body_record(raw, encoding):
    if encoding == "gzip":
        raw = gzip.decompress(raw)
    try:
        return json.loads(raw) if raw else None
    except (ValueError, UnicodeError):
        return {"base64": base64.b64encode(raw).decode("ascii")}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--backend-port", type=int, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    lock = threading.Lock()
    with gzip.open(args.out, "xt", compresslevel=1) as capture:
        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *unused):
                pass

            def exchange(self):
                body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
                headers = {k: v for k, v in self.headers.items() if k.lower() not in HOP_HEADERS}
                conn = http.client.HTTPConnection("127.0.0.1", args.backend_port, timeout=120)
                try:
                    conn.request(self.command, self.path, body, headers)
                    response = conn.getresponse()
                    raw = response.read()
                    self.send_response_only(response.status)
                    for k, v in response.getheaders():
                        if k.lower() not in HOP_HEADERS | {"content-length"}:
                            self.send_header(k, v)
                    self.send_header("Content-Length", str(len(raw)))
                    self.end_headers()
                    self.wfile.write(raw)
                    record = {
                        "method": self.command, "path": self.path, "status": response.status,
                        "user_agent": self.headers.get("User-Agent"),
                        "request_type": self.headers.get("Content-Type"),
                        "response_type": response.getheader("Content-Type"),
                        "request_sha256": hashlib.sha256(body).hexdigest(),
                        "response_sha256": hashlib.sha256(raw).hexdigest(),
                        "request": body_record(body, self.headers.get("Content-Encoding")),
                        "response": body_record(raw, response.getheader("Content-Encoding")),
                    }
                    with lock:
                        capture.write(json.dumps(record, separators=(",", ":")) + "\n")
                finally:
                    conn.close()

            do_POST = do_GET = exchange

        server = ThreadingHTTPServer(("127.0.0.1", args.port), Handler)
        server.daemon_threads = False
        def stop(*unused):
            threading.Thread(target=server.shutdown, daemon=True).start()
        signal.signal(signal.SIGTERM, stop)
        try:
            server.serve_forever()
        finally:
            server.server_close()


if __name__ == "__main__":
    main()
