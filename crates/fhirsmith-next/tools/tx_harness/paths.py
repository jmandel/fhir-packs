"""Canonical environment-variable & path contract for FHIR terminology harnesses.

Supported environment variables:
  FHIRSMITH_SCRATCH          Root scratch dir for fhirsmith-next runs/artifacts
                             (default: $HOME/hobby/.agent-scratch/fhirsmith-next)
  FHIRSMITH_AGENT_SCRATCH    Parent scratch dir for cross-repo artifacts
                             (default: FHIRSMITH_SCRATCH.parent)
  FHIRSMITH_SSD_CAS          Hot SSD two-tier CAS root (default: $HOME/hobby/.tx-cas)
  FHIRSMITH_COLD_CAS         Cold HDD two-tier CAS root (default: /media/barracuda/tx-cas)
  FHIRSMITH_EDITIONS         Directory containing tx-terminology/1 *.db editions
                             (default: $FHIRSMITH_SSD_CAS/gate-editions)
  FHIRSMITH_CLASSIC_DIR      Directory containing classic SNOMED v21 .cache files
                             (also checks FHIRSMITH_CLASSIC_CACHE_DIR;
                             default: $FHIRSMITH_AGENT_SCRATCH/engine-pr-draft/tc)
  FHIRSMITH_VALIDATOR_JAR    Path to HL7 FHIR validator_cli.jar
                             (default: $FHIRSMITH_AGENT_SCRATCH/main-official-1118/validator-7.0.6/validator_cli.jar)
  FHIRSMITH_NODE_BIN         Path to Node.js binary
                             (default: shutil.which("node") -> newest ~/.nvm node -> "node")
  FHIRSMITH_RUST_BIN         Path to Rust fhirsmith-next server binary
                             (default: repo target/release/fhirsmith-next)
  FHIRSMITH_JS_REPO          Path to JS FHIRsmith checkout
                             (default: caller-provided default or $FHIRSMITH_SCRATCH/js-main)
  FHIRSMITH_PKG_DIR          FHIR package cache directory (default: $HOME/.fhir/packages)
  FHIRSMITH_PACKAGE_STORE_DIR Rust package store directory
                             (default: active CAS view rust-package-store)
  FHIRSMITH_JS_PKGCACHE_SRC  Pre-warmed JS terminology-cache seed dir
                             (default: $FHIRSMITH_SSD_CAS/js-pkgcache)
  GATE_OUT                   Parity gate working output directory
                             (default: $FHIRSMITH_SCRATCH/gate)
  SUPPLEMENTS                Rust supplement index cache directory
                             (default: active CAS view supplements)
  FHIRSMITH_HEAVY_LOCK       Path to flock serialization lock file
  FHIRSMITH_PUBLISHER_JAR    Path to HL7 IG publisher.jar
  FHIRSMITH_SUSHI_BIN_DIR    Directory containing SUSHI binary on PATH
  HARNESS                    Path to fhirsmith-harness/replay checkout
  JS_CPT                     Path to classic CPT sqlite database copied for JS runs
"""

from __future__ import annotations

import os
import re
import shutil
from pathlib import Path

_SEMVER_RE = re.compile(r"^v?(\d+)(?:\.(\d+))?(?:\.(\d+))?")


def _env_path(name: str) -> Path | None:
    raw = os.environ.get(name, "").strip()
    return Path(raw) if raw else None


def repo_root() -> Path:
    return Path(__file__).resolve().parents[2]


def fhirsmith_scratch() -> Path:
    return _env_path("FHIRSMITH_SCRATCH") or (
        Path.home() / "hobby/.agent-scratch/fhirsmith-next"
    )


def agent_scratch_root() -> Path:
    return _env_path("FHIRSMITH_AGENT_SCRATCH") or fhirsmith_scratch().parent


def ssd_cas_root() -> Path:
    return _env_path("FHIRSMITH_SSD_CAS") or (Path.home() / "hobby/.tx-cas")


def cold_cas_root() -> Path:
    return _env_path("FHIRSMITH_COLD_CAS") or Path("/media/barracuda/tx-cas")


def active_cas_view_dir() -> Path:
    cur = ssd_cas_root() / "current.json"
    if cur.exists():
        return cur.resolve().parent
    return ssd_cas_root()


def gate_out_dir() -> Path:
    return _env_path("GATE_OUT") or (fhirsmith_scratch() / "gate")


def supplements_dir() -> Path:
    return _env_path("SUPPLEMENTS") or (active_cas_view_dir() / "supplements")


def editions_dir() -> Path:
    return _env_path("FHIRSMITH_EDITIONS") or (ssd_cas_root() / "gate-editions")


def classic_dir() -> Path:
    return (
        _env_path("FHIRSMITH_CLASSIC_DIR")
        or _env_path("FHIRSMITH_CLASSIC_CACHE_DIR")
        or (agent_scratch_root() / "engine-pr-draft/tc")
    )


def validator_jar() -> Path:
    return _env_path("FHIRSMITH_VALIDATOR_JAR") or (
        agent_scratch_root()
        / "main-official-1118/validator-7.0.6/validator_cli.jar"
    )


def _semver_key(name: str) -> tuple[int, int, int]:
    m = _SEMVER_RE.match(name)
    if not m:
        return (0, 0, 0)
    return (int(m.group(1)), int(m.group(2) or 0), int(m.group(3) or 0))


def _find_nvm_node(home: Path | None = None) -> Path | None:
    nvm_dir = (home or Path.home()) / ".nvm/versions/node"
    if not nvm_dir.is_dir():
        return None
    candidates: list[tuple[tuple[int, int, int], Path]] = []
    for child in nvm_dir.iterdir():
        node_path = child / "bin/node"
        if node_path.is_file():
            candidates.append((_semver_key(child.name), node_path))
    if not candidates:
        return None
    candidates.sort(key=lambda item: item[0], reverse=True)
    return candidates[0][1]


def node_bin() -> Path:
    env_val = _env_path("FHIRSMITH_NODE_BIN")
    if env_val is not None:
        return env_val
    which_node = shutil.which("node")
    if which_node:
        return Path(which_node)
    nvm = _find_nvm_node()
    if nvm is not None:
        return nvm
    return Path("node")


def js_repo(default: Path | None = None) -> Path:
    env_val = _env_path("FHIRSMITH_JS_REPO")
    if env_val is not None:
        return env_val
    if default is not None:
        return default
    return fhirsmith_scratch() / "js-main"


def pkg_dir() -> Path:
    return _env_path("FHIRSMITH_PKG_DIR") or (Path.home() / ".fhir/packages")


def package_store_dir() -> Path:
    return _env_path("FHIRSMITH_PACKAGE_STORE_DIR") or (
        active_cas_view_dir() / "rust-package-store"
    )


def js_pkgcache_src() -> Path:
    return _env_path("FHIRSMITH_JS_PKGCACHE_SRC") or (ssd_cas_root() / "js-pkgcache")


def heavy_lock() -> Path:
    return _env_path("FHIRSMITH_HEAVY_LOCK") or (fhirsmith_scratch() / "heavy.lock")


def harness_dir() -> Path:
    return _env_path("HARNESS") or (Path.home() / "hobby/fhirsmith-harness/replay")


def harness_common_dir() -> Path:
    return harness_dir().parent / "common"


def offline_core_preload() -> Path:
    return repo_root() / "tools/js_compat_offline_core.cjs"


def publisher_jar() -> Path:
    return _env_path("FHIRSMITH_PUBLISHER_JAR") or (
        agent_scratch_root() / "ig-build/tools/publisher.jar"
    )


def sushi_bin_dir() -> Path:
    return _env_path("FHIRSMITH_SUSHI_BIN_DIR") or (
        agent_scratch_root() / "ig-build/tools/bin"
    )


def cpt_source_path() -> Path:
    return _env_path("JS_CPT") or (
        agent_scratch_root() / "chaos-data/tc/CodeSystem-cpt-2023.db"
    )


def default_rust_bin() -> Path:
    env_val = _env_path("FHIRSMITH_RUST_BIN")
    if env_val is not None:
        return env_val
    return repo_root().parents[1] / "target/release/fhirsmith-next"
