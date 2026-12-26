#!/usr/bin/env python3
"""Replay Publisher transcripts against a local JS FHIRsmith configured from the Rust manifest.

The JS server is the oracle of record for STATUS.md, so its setup is written to setup.json:
checkout commit, Node version, every library source, every edition file with the path the
Rust manifest also names, and the known places where the two configurations differ.

    tools/js_oracle.py r4 --manifest <resolved Rust manifest.json> --builds builds.txt --out DIR

The JS checkout is used read-only; all server state goes under --out.
"""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys

TOOLS = Path(__file__).resolve().parent
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

from tx_harness import paths
from tx_harness.proxy import free_port
from tx_harness.servers import copy_reflink, sha256_file as sha256, stop_proc_group, wait_ready

ROOT = paths.repo_root()
# (the scratch tree and the harness by their own place, not the checkout's: a worktree is elsewhere)
SCRATCH = paths.agent_scratch_root()
RUNS = paths.fhirsmith_scratch() / "runs"
DEFAULT_JS = paths.js_repo(SCRATCH / "engine-pr-fixes/cut-spike")  # redesign/405: reads tx-terminology/1
PACKAGE_CACHE = paths.js_pkgcache_src()
CORPUS = SCRATCH / "igcorpus/corpus/calls"
HARNESS = paths.harness_dir()
NODE = paths.node_bin()
INTERNAL = ["lang", "country", "currency", "areacode", "mimetypes", "usstates", "urls", "hgvs"]
KINDS = {
    "http://loinc.org": "loinc-v2",
    "http://snomed.info/sct": "snomed-v2",
    "http://www.nlm.nih.gov/research/umls/rxnorm": "rxnorm-v2",
    # (the official manifest's OMOP and UNII editions: tx/library.js unii-v2, and sqlite-v2 for a file
    # that names its own system)
    "http://fdasis.nlm.nih.gov": "unii-v2",
    "https://fhir-terminology.ohdsi.org": "sqlite-v2",
}
# tx-terminology/1 editions of code systems the JS branch reads only with its own provider: JS loads the
# FHIRsmith database the edition was converted from (named, with its sha256, in the edition's
# meta `provenance.sources`), found in one of SOURCE_DIRS. One ICD-11 database holds all three systems.
NATIVE = {
    "http://www.ama-assn.org/go/cpt": "cpt",
    "http://hl7.org/fhir/sid/ndc": "ndc",
    "http://id.who.int/icd/release/11/mms": "icd11",
    "http://id.who.int/icd/release/11/icf": "icd11",
    "http://id.who.int/icd/entity": "icd11",
}
NATIVE_OPTIONAL = {
    "http://fdasis.nlm.nih.gov": "unii",
    "https://fhir-terminology.ohdsi.org": "omop",
}
SOURCE_DIRS = [
    SCRATCH / "chaos-data/src",
    SCRATCH / "chaos-data/tc",
    RUNS / "task74/dl/ndc",
    SCRATCH / "main-official-1118/data/terminology-cache",
]


_CORE_PKG_RE = re.compile(r"^hl7\.fhir\.r[0-9a-z]+\.core#", re.IGNORECASE)


def _source_dirs():
    extra = [
        Path(p)
        for p in os.environ.get("JS_NATIVE_DIRS", "").split(os.pathsep)
        if p.strip()
    ]
    return extra + SOURCE_DIRS
DIFFERENCES = [
    "JS serves one FHIR release per process; the Rust server serves /r4 and /r5 from one process.",
    "JS uses its built-in providers for BCP 47, ISO 3166 countries, currencies, area codes, media types, "
    "US states, URIs and HGVS (internal:* sources) and its own tx/data/ucum-essence.xml; Rust uses its "
    "bundled tables and the registries named in its manifest.",
    "JS loads the core package from its own package cache copy of hl7.fhir.r3.core#3.0.2, "
    "hl7.fhir.r4.core#4.0.1 or hl7.fhir.r5.core#5.0.0, and THO 7.5.0 through an npm: source; "
    "Rust reads the same package versions from ~/.fhir/packages.",
    "JS marks one LOINC, RxNorm and SNOMED edition as the unversioned default (the ! marker): the one "
    "the Rust manifest's default_code_system_versions names, else the first in manifest order, which is "
    "the edition Rust defaults to. Each server applies its own rule when a request names a module or "
    "partial version.",
    "CPT, NDC and ICD-11 are tx-terminology/1 editions in the Rust manifest; JS reads them with its own providers "
    "(cpt:, ndc:, icd11:) from the FHIRsmith databases they were converted from (the edition's provenance "
    "sources, checked by sha256), so both serve the same release data, through different files. The "
    "JS NDC provider at this commit names the release 2026-11-17, the Rust edition 20261117.",
    "The Rust manifest's global_supplements entries have no JS counterpart; JS loads the same "
    "supplement file as an ordinary resource.",
    "The JS VSAC provider (internal:vsac) is not attached; the VSAC ValueSets the Rust manifest lists "
    "are loaded into JS as files, so both servers hold the same VSAC resources.",
    "$closure is disabled in the JS configuration.",
]


def converted_from(db, path):
    """The FHIRsmith database an edition was converted from (its meta `provenance.sources`)."""
    row = db.execute("select value from meta where key = 'provenance.sources'").fetchone()
    sources = json.loads(row[0]) if row else []
    if len(sources) != 1:
        raise SystemExit(f"{path}: expected one provenance source, found {sources}")
    want = sources[0]
    dirs = _source_dirs()
    for d in dirs:
        candidate = d / want["name"]
        if candidate.is_file() and candidate.stat().st_size == want["size"] and sha256(candidate) == want["sha256"]:
            return candidate.resolve(), want
    raise SystemExit(f"{path}: source {want['name']} (sha256 {want['sha256']}) not found in {dirs}")


def git(checkout, *args):
    return subprocess.run(["git", "-C", str(checkout), *args], capture_output=True, text=True).stdout.strip()


def prepare(
    release,
    port,
    dest,
    manifest,
    js,
    *,
    package_cache=None,
    cpt_copy_path=None,
    preloads=None,
):
    pkg_cache = Path(package_cache) if package_cache is not None else PACKAGE_CACHE
    cache = dest / "terminology-cache"
    cache.mkdir(parents=True)

    def link(source, name):
        (cache / name).symlink_to(source.resolve())

    for entry in pkg_cache.iterdir():
        if (entry.is_symlink() and entry.exists() and entry.is_file()
                and entry.suffix not in {".db", ".cache", ".words", ".ordinals"}
                and not entry.name.endswith(("-wal", "-shm"))):
            link(entry, entry.name)
    cfg = json.loads(manifest.read_text())
    sources = ["internal:" + name for name in INTERNAL] + ["ucum:tx/data/ucum-essence.xml"]
    attached = []
    editions = []
    native_unii_omop = os.environ.get("JS_NATIVE_UNII_OMOP", "").lower() in ("1", "true", "on", "yes")
    lib_js = js / "tx/library.js"
    js_supports_cpt_v2 = lib_js.is_file() and "'cpt-v2'" in lib_js.read_text(errors="ignore")
    for ref in cfg["editions"]:
        if "receipt" in ref:
            receipt = Path(ref["receipt"])
            path = receipt.parent / json.loads(receipt.read_text())["edition"]["path"]
        else:
            path = Path(ref["path"])
        path = path.resolve()
        system = version = js_file = provenance = None
        if path.name.startswith("CodeSystem-cpt"):
            kind = "cpt"
        else:
            with sqlite3.connect("file:" + str(path) + "?mode=ro", uri=True) as db:
                tables = {r[0] for r in db.execute("select name from sqlite_master where type = 'table'")}
                if "code_system" not in tables:
                    kind = "icd11"  # a FHIRsmith ICD-11 database
                else:
                    system, version = db.execute("select uri,version from code_system where served = 1").fetchone()
                    if js_supports_cpt_v2 and system == "http://www.ama-assn.org/go/cpt":
                        kind = "cpt-v2"
                    elif native_unii_omop and system in NATIVE_OPTIONAL:
                        kind = NATIVE_OPTIONAL[system]
                        js_file, provenance = converted_from(db, path)
                    else:
                        kind = KINDS.get(system) or NATIVE[system]
                        if system in NATIVE:
                            js_file, provenance = converted_from(db, path)
        editions.append((path, kind, system, version, js_file, provenance))
    # the unversioned default of each sqlite-v2 kind: the edition default_code_system_versions names
    # (as Rust), else the first in manifest order
    defaults = cfg.get("default_code_system_versions", {})
    default_index = {}
    for i, (path, kind, system, version, js_file, provenance) in enumerate(editions):
        if kind.endswith("-v2") and defaults.get(system) == version:
            default_index.setdefault(kind, i)
    for i, (path, kind, system, version, js_file, provenance) in enumerate(editions):
        if kind.endswith("-v2"):
            default_index.setdefault(kind, i)
    loaded = {}
    for i, (path, kind, system, version, js_file, provenance) in enumerate(editions):
        source = js_file or path
        if source in loaded:  # one ICD-11 database for its three systems
            attached.append({"edition_file": str(path), "js_source": loaded[source], "version": version,
                             "js_file": str(source), "converted_from": provenance,
                             "unversioned_default_in_js": False})
            continue
        name = "%02d-%s" % (i, source.name)
        default = default_index.get(kind) == i
        if kind in {"cpt", "icd11", "ndc", "unii", "omop"}:
            if kind == "cpt" and cpt_copy_path is not None and (js_file is None or os.environ.get("JS_CPT")):
                shutil.copyfile(cpt_copy_path, cache / name)  # explicit writable CPT copy
            else:
                copy_reflink(source, cache / name)  # JS opens these read-write
            os.chmod(cache / name, 0o644)  # CAS blobs are 0444; ensure temp copy is writable
        else:
            link(source, name)
        sources.append(kind + ("!" if default else "") + ":" + name)
        loaded[source] = sources[-1]
        attached.append({"edition_file": str(path), "js_source": sources[-1], "version": version,
                         "js_file": str(source), "converted_from": provenance,
                         "unversioned_default_in_js": default})
    resources = []
    vsac_cfg = None
    manifest_dir = manifest.resolve().parent
    res_key = {"r3": "r3_resources", "r4": "resources", "r5": "r5_resources"}[release]
    for ref in cfg.get(res_key, []):
        space = ref.get("space") if isinstance(ref, dict) else None
        if isinstance(ref, dict) and "vsac_snapshot" in ref:
            snap = (manifest_dir / ref["vsac_snapshot"]).resolve()
            pkg_dir = snap / "package"
            pkg_json = pkg_dir / "package.json"
            receipt_path = snap / "snapshot.json"
            suffix = f"={space}" if space else ""
            if receipt_path.is_file():
                # Load via JS's native VSACValueSetProvider (internal:vsac=vsac) in
                # read-only cluster follower mode: <0.1s startup, 64 MB LRU cache,
                # zero network calls, and exact tx.fhir.org search/precedence parity.
                import prod_vocab  # noqa: E402

                pkg_sha = json.loads(receipt_path.read_text()).get("package_sha256", "")
                vsac_dir = cache / "vsac"
                vsac_dir.mkdir(parents=True, exist_ok=True)
                vsac_db = vsac_dir / "vsac-valuesets.db"
                prebuilt = None
                for cand in (
                    pkg_cache / "vsac-valuesets.db",
                    snap.parent / f"js-vsac-{pkg_sha[:16]}.db",
                    snap.with_name(f"{snap.name}.js-vsac.db"),
                ):
                    if prod_vocab.js_vsac_db_matches(cand, pkg_sha):
                        prebuilt = cand.resolve()
                        break
                if prebuilt is not None:
                    vsac_db.symlink_to(prebuilt)
                else:
                    prod_vocab.build_js_vsac_db(snap, vsac_db)
                sources.append(f"internal:vsac{suffix}")
                vsac_cfg = {"apiKey": "offline-snapshot", "cluster": "follower"}
            elif pkg_json.is_file():
                meta = json.loads(pkg_json.read_text())
                pkg_name = f"{meta['name']}#{meta['version']}"
                prior = pkg_cache / pkg_name
                target = cache / pkg_name
                if prior.is_dir():
                    copy_reflink(prior.resolve(), target)
                else:
                    target.mkdir(parents=True, exist_ok=True)
                    (target / "package").symlink_to(pkg_dir.resolve())
                sources.append(f"npm:{pkg_name}{suffix}")
            else:
                folder = pkg_dir if pkg_dir.is_dir() else snap
                sources.append(f"folder:{folder}{suffix}")
            resources.append({"rust": str(snap), "js": sources[-1]})
            continue
        if isinstance(ref, dict) and "source" in ref:
            ref = ref["source"]
        path = (manifest_dir / (ref["path"] if isinstance(ref, dict) else ref)).resolve()
        if path.is_dir():
            if _CORE_PKG_RE.match(path.name):
                resources.append({"rust": str(path), "js": "core package from the JS package cache"})
                continue
            pkg_name = path.name
            prior = pkg_cache / pkg_name
            if not prior.is_dir() and release == "r4" and pkg_name.startswith("hl7.terminology"):
                prior = pkg_cache / "hl7.terminology#7.5.0"
            target = cache / pkg_name
            if prior.is_dir():
                copy_reflink(prior.resolve(), target)
            elif (path / "package" / "package.json").is_file():
                target.mkdir(parents=True, exist_ok=True)
                (target / "package").symlink_to((path / "package").resolve())
            else:
                copy_reflink(path, target)
            if space is None and pkg_name.startswith("hl7.terminology"):
                space = "tho"
            suffix = f"={space}" if space else ""
            sources.append(f"npm:{pkg_name}{suffix}")
        else:
            sources.append("file:" + str(path))
        resources.append({"rust": str(path), "js": sources[-1]})
    for name in ("hl7.fhir.r3.core#3.0.2", "hl7.fhir.r4.core#4.0.1", "hl7.fhir.r5.core#5.0.0"):
        if (pkg_cache / name).exists():
            copy_reflink((pkg_cache / name).resolve(), cache / name)
        elif (paths.pkg_dir() / name / "package" / "package.json").is_file():
            target = cache / name
            target.mkdir(parents=True, exist_ok=True)
            (target / "package").symlink_to((paths.pkg_dir() / name / "package").resolve())
    ignored = cfg.get("ignored", [])
    lib_text = "base:\n  url: http://127.0.0.1:9\nsources:\n" + "".join(f"  - {s}\n" for s in sources)
    if ignored:
        lib_text += "\nignored:\n" + "".join(f"  - {u}\n" for u in ignored)
    library = dest / "library.yml"
    library.write_text(lib_text)
    cm_vs = os.environ.get("JS_CONCEPT_MAP_VS_MATCHING", "true").lower() not in ("0", "false", "off", "no")
    cache_max_concepts = int(os.environ.get("JS_CACHE_MAX_CONCEPTS", "400000"))
    cache_max_logged_in = int(
        os.environ.get("JS_CACHE_MAX_CONCEPTS_LOGGED_IN", str(cache_max_concepts))
    )
    cache_max_total = int(os.environ.get("JS_CACHE_MAX_TOTAL_CONCEPTS", "16000000"))
    tx_cfg = {
        "enabled": True,
        "conceptMapValueSetMatching": cm_vs,
        "cacheMaxConcepts": cache_max_concepts,
        "cacheMaxConceptsLoggedIn": cache_max_logged_in,
        "cacheMaxTotalConcepts": cache_max_total,
        "librarySource": str(library),
        "closure": {"enabled": False},
        "endpoints": [{"path": "/" + release, "fhirVersion": {"r3": "3.0", "r4": "4.0", "r5": "5.0"}[release],
                       "context": None}],
    }
    if vsac_cfg is not None:
        tx_cfg["vsacCfg"] = vsac_cfg
    (dest / "config.json").write_text(json.dumps({
        "server": {"port": port, "administratorEmail": "test@example.com"},
        "stats": {"enabled": False}, "npmAudit": {"enabled": False},
        "modules": {"tx": tx_cfg}}, indent=2))
    common = HARNESS.parent / "common"
    preload_paths = (
        tuple(Path(p) for p in preloads)
        if preloads is not None
        else (common / "loopback-only.cjs", paths.offline_core_preload(), common / "loopback-bind.cjs")
    )
    (dest / "setup.json").write_text(json.dumps({
        "js_checkout": str(js), "js_commit": git(js, "rev-parse", "HEAD"),
        "js_commit_subject": git(js, "log", "-1", "--format=%s"),
        "js_branch": git(js, "rev-parse", "--abbrev-ref", "HEAD"),
        "js_worktree_clean": git(js, "status", "--porcelain", "--untracked-files=no") == "",
        "node": subprocess.run([str(NODE), "--version"], capture_output=True, text=True).stdout.strip(),
        "release": release, "rust_manifest": str(manifest),
        "offline_preloads": [p.name for p in preload_paths],
        "library_sources": sources, "editions": attached, "resources": resources,
        "known_configuration_differences": DIFFERENCES,
    }, indent=2) + "\n")
    return dict(os.environ, FHIRSMITH_DATA_DIR=str(dest), NODE_ENV="production",
                NODE_OPTIONS=" ".join(f"--require {p}" for p in preload_paths))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("release", choices=["r3", "r4", "r5"])
    ap.add_argument("--manifest", type=Path, required=True, help="Rust manifest with absolute paths")
    ap.add_argument("--builds", type=Path, required=True)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--js", type=Path, default=DEFAULT_JS, help="JS FHIRsmith checkout with node_modules")
    ap.add_argument("--startup-seconds", type=int, default=300)
    ap.add_argument("--capture-seconds", type=int, default=1200)
    args = ap.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True)
    port = free_port()
    env = prepare(args.release, port, out, args.manifest.resolve(), args.js.resolve())
    server_log = out / "server.log"
    with server_log.open("w") as log:
        proc = subprocess.Popen(
            ["nice", str(NODE), "--max-old-space-size=4096", "server.js"],
            cwd=args.js, env=env, stdout=log, stderr=log, start_new_session=True,
        )
        try:
            wait_ready(port, args.release, proc, server_log, timeout_s=args.startup_seconds)
            print(f"JS {args.release} ready on port {port}", flush=True)
            tool = [sys.executable, str(ROOT / "tools/replay_r4_report.py")]
            with (out / "capture.log").open("w") as capture:
                subprocess.run(
                    tool + ["capture", str(HARNESS), "candidate", "--format", "transcript", "--log",
                            f"{CORPUS}:{args.builds.resolve()}", "--target", f"http://127.0.0.1:{port}",
                            "--fhir", args.release, "--session", "client", "--pace", "serial",
                            "--timeout", "35", "--out", str(out)],
                    check=True, stdout=capture, stderr=subprocess.STDOUT, timeout=args.capture_seconds,
                    env=dict(os.environ, TMPDIR=str(out)))
            with (out / "vs-recordings.json").open("w") as report:
                subprocess.run(tool + ["compare", str(out / "candidate"), str(CORPUS), str(args.builds.resolve())],
                               check=True, stdout=report)
        finally:
            stop_proc_group(proc)
    shutil.rmtree(out / "terminology-cache", ignore_errors=True)
    print(f"JS {args.release} replay captured in {out}")


if __name__ == "__main__":
    main()
