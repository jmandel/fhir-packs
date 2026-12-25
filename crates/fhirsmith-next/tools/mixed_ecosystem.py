#!/usr/bin/env python3
"""Run the official ecosystem suite against a local Swiss edition and loopback EE.

Use as ECOSYSTEM_RUNNER for the ignored mixed_local_swiss_remote_estonian
integration test. Set SERVER (Rust binary or JS checkout), RELEASE (r4/r5),
SWISS_MANIFEST, VALIDATOR, TESTS and OUT (fresh directory). For JS set
JS_PACKAGE_CACHE to the offline core package cache.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import time
from urllib.request import urlopen

import js_oracle


def main():
    out = Path(os.environ["OUT"]).resolve()
    out.mkdir(parents=True)
    server = Path(os.environ["SERVER"]).resolve()
    release = os.environ["RELEASE"]
    registry = os.environ["ECOSYSTEM_REGISTRY_URL"]
    if not registry.startswith("http://127.0.0.1:"):
        raise ValueError("expected the test's loopback registry")
    config = json.loads(Path(os.environ["SWISS_MANIFEST"]).read_text())
    port = int(os.environ.get("PORT", "19972"))
    config.update(listen=f"127.0.0.1:{port}", session_db=":memory:",
                  ecosystem=dict(registry_url=registry, allow_private_addresses=True))
    manifest = out / "manifest.json"
    manifest.write_text(json.dumps(config, indent=2))
    env = os.environ.copy()
    if server.is_dir():
        env = js_oracle.prepare(release, port, out, manifest, server,
                                package_cache=os.environ["JS_PACKAGE_CACHE"])
        env["HOME"] = str(out)
        path = out / "config.json"
        settings = json.loads(path.read_text())
        settings["modules"]["tx"]["ecosystem"] = dict(use=True, registry=registry,
                                                      allowPrivateAddresses=True)
        path.write_text(json.dumps(settings, indent=2))
        cmd = ["node", "--max-old-space-size=1536", "server.js"]
    else:
        cmd = [server, "--manifest", manifest]
    url = f"http://127.0.0.1:{port}/{release}"
    with (out / "server.log").open("w") as log:
        proc = subprocess.Popen(cmd, cwd=server if server.is_dir() else None, env=env,
                                stdout=log, stderr=subprocess.STDOUT)
        try:
            for _ in range(120):
                if proc.poll() is not None:
                    raise RuntimeError(f"server exited, see {log.name}")
                try:
                    with urlopen(url + "/metadata", timeout=2) as response:
                        response.read()
                    break
                except OSError:
                    time.sleep(.5)
            else:
                raise TimeoutError(url)
            return subprocess.call([
                sys.executable, Path(__file__).with_name("ecosystem_official.py"),
                "--url", url, "--validator", os.environ["VALIDATOR"], "--tight",
                "--tests", os.environ["TESTS"], "--suites", "ecosystem", "--out", out / "suite",
            ])
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


if __name__ == "__main__":
    sys.exit(main())
