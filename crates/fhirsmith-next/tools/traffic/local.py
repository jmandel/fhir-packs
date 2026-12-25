"""Use the same launchers, edition manifest and CPU lock as the parity gate."""

import contextlib
import fcntl
import http.client
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

from recording import digest

TOOLS = Path(__file__).resolve().parents[1]
ROOT = TOOLS.parent
sys.path.insert(0, str(TOOLS))
from tx_harness import paths as harness_paths
from tx_harness.proxy import free_port
from tx_harness.servers import stop_proc_group

SCRATCH = Path(os.getenv("GATE_SCRATCH", ROOT.parent / ".agent-scratch/fhirsmith-next"))
RUNS = Path(os.getenv("FHIRSMITH_RUNS", SCRATCH / "runs"))
JS = Path(os.getenv("JS_CHECKOUT", harness_paths.js_repo())).resolve()
RUST = Path(os.getenv("RUST_BIN", ROOT.parents[1] / "target/release/fhirsmith-next")).resolve()


def _resolve_manifest_paths(obj, base):
    if isinstance(obj, str):
        p = Path(obj)
        return str(p if p.is_absolute() else (base / p).resolve())
    if isinstance(obj, list):
        return [_resolve_manifest_paths(v, base) for v in obj]
    if isinstance(obj, dict):
        return {
            k: _resolve_manifest_paths(v, base)
            if k in ("path", "source", "receipt", "vsac_snapshot")
            else v
            for k, v in obj.items()
        }
    return obj


def prepare(out, manifest=None):
    os.umask(0o077)
    out.mkdir(parents=True)
    tmp = out / "tmp"
    tmp.mkdir()
    os.environ.update(TMPDIR=str(tmp), ECOSYSTEM_REGISTRY_URL="off")
    os.environ.setdefault("FHIRSMITH_EDITIONS", str(harness_paths.editions_dir()))
    os.environ.setdefault("JS_PACKAGE_CACHE", str(harness_paths.js_pkgcache_src()))
    os.environ.setdefault("FHIRSMITH_PACKAGE_STORE_DIR", str(out / "packages"))
    manifest = manifest or (
        Path(os.environ["FHIRSMITH_MANIFEST"])
        if os.environ.get("FHIRSMITH_MANIFEST")
        else None
    )
    if manifest is not None:
        manifest = Path(manifest).resolve()
        cfg = json.loads(manifest.read_text())
        base = manifest.parent
        for k in ("editions", "r3_resources", "resources", "r5_resources", "r6_resources"):
            if k in cfg:
                cfg[k] = _resolve_manifest_paths(cfg[k], base)
        for k in (
            "language_registry",
            "media_type_registry",
            "ucum_essence",
            "ucum_common_enumeration",
            "supplement_index_dir",
        ):
            if k in cfg and cfg[k] is not None:
                cfg[k] = _resolve_manifest_paths(cfg[k], base)
        cfg["session_db"] = ":memory:"
        cfg.pop("ecosystem", None)
        cfg["hgvs_validation_url"] = None
        (out / "manifest.json").write_text(json.dumps(cfg, indent=2))
        (out / "editions.json").write_text(
            json.dumps(
                [
                    [e["path"] if isinstance(e, dict) else e, e["path"] if isinstance(e, dict) else e]
                    for e in cfg.get("editions", [])
                ],
                indent=0,
            )
        )
    else:
        cache = out / "hashes.json"
        if "SHA_CACHE" in os.environ:
            shutil.copyfile(os.environ["SHA_CACHE"], cache)
        os.environ["SHA_CACHE"] = str(cache)
        with (out / "editions.json").open("w") as f:
            subprocess.run(
                [
                    sys.executable,
                    TOOLS / "gate/t1_manifest.py",
                    out / "manifest.json",
                    "1",
                    out,
                    "replay",
                ],
                check=True,
                stdout=f,
                cwd=ROOT,
            )

    def rev(path):
        return subprocess.check_output(
            ["git", "-C", path, "rev-parse", "HEAD"], text=True
        ).strip()

    shutil.copy2(RUST, out / "server")
    info = dict(
        args=sys.argv,
        manifest=str(manifest) if manifest else "t1_manifest.py:replay",
        repo=rev(ROOT),
        js=rev(JS),
        binary=digest((out / "server").read_bytes()),
        js_path=str(JS),
        rust_path=str(RUST),
        answer_reuse=os.getenv("FHIRSMITH_ANSWER_REUSE", "default"),
        comparator=digest((TOOLS / "tx_harness/fhir_diff.py").read_bytes()),
        scripts={
            p.name: digest(p.read_bytes()) for p in Path(__file__).parent.glob("*.py")
        },
    )
    (out / "provenance.json").write_text(json.dumps(info, indent=2))


@contextlib.contextmanager
def server(out, rel, engine, name):
    folder = out / name
    folder.mkdir()
    port = free_port()
    cfg = json.loads((out / "manifest.json").read_text())
    cfg["listen"] = f"127.0.0.1:{port}"
    cfg.pop("ecosystem", None)
    cfg["hgvs_validation_url"] = None
    manifest = folder / "manifest.json"
    manifest.write_text(json.dumps(cfg, indent=2))
    cmd = (
        [out / "server", "--manifest", manifest]
        if engine == "rust"
        else [
            sys.executable,
            TOOLS / "gate/js405.py",
            str(port),
            folder / "js",
            manifest,
            JS,
        ]
    )
    with (folder / "log").open("w") as f:
        proc = subprocess.Popen(
            cmd,
            cwd=ROOT,
            stdout=f,
            stderr=subprocess.STDOUT,
            start_new_session=True,
            env=dict(os.environ, JS_RELEASE=rel),
        )
        try:
            start = time.monotonic()
            while True:
                if proc.poll() is not None or time.monotonic() - start > 360:
                    raise RuntimeError(f"{engine} startup failed, see {f.name}")
                c = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
                try:
                    c.request("GET", f"/{rel}/metadata")
                    r = c.getresponse()
                    r.read()
                    if r.status == 200:
                        break
                except (OSError, http.client.HTTPException):
                    pass
                finally:
                    c.close()
                time.sleep(0.25)
            print(name, "ready", round(time.monotonic() - start, 1), flush=True)
            yield port
        finally:
            stop_proc_group(proc)
            if engine == "js":
                shutil.rmtree(folder / "js/terminology-cache", ignore_errors=True)


@contextlib.contextmanager
def lock():
    with (SCRATCH / "heavy.lock").open("a") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        yield
