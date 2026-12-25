"""Repeat local release and pinned FHIRsmith HTTP workloads with process restarts."""

import argparse
import concurrent.futures
import hashlib
import gzip
import json
import os
from pathlib import Path
import signal
import shutil
import socket
import sqlite3
import subprocess
import threading
import time
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[1]
SCRATCH = ROOT.parent / ".agent-scratch"
CUT = SCRATCH / "engine-pr-fixes/cut-spike"  # redesign/405: reads tx-terminology/1
CACHE = SCRATCH / "engine-pr-draft/tc"
LOINC = "http://loinc.org"
EDITION = SCRATCH / "fhirsmith-next/editions-t1/fixtures/loinc-2.83-ko.db"  # tx-terminology/1
NATIVE_SCT = EDITION.parent / "sct-intl-20250201-lo.db"
SUPPLEMENT = SCRATCH / "suppdisk/loinc-supplement-uz.json"
LAYERS = ROOT / "state/supplements"
ARMS = ["rust", "pr", "builtin"]
CASES = ["ordinal", "supplement", "batch"]


def requests():
    with sqlite3.connect(f"file:{EDITION}?mode=ro&immutable=1", uri=True) as db:
        codes = [
            r[0]
            for r in db.execute(
                "SELECT code FROM concept WHERE code GLOB '[0-9]*-*' AND EXISTS (SELECT 1 FROM literal l JOIN property p ON p.id=l.property_id WHERE l.subject_id=concept.id AND p.code='STATUS' AND l.value='ACTIVE') ORDER BY id LIMIT 301"
            )
        ]
    body = {
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": LOINC},
            *[
                {
                    "name": "validation",
                    "resource": {
                        "resourceType": "Parameters",
                        "parameter": [{"name": "code", "valueCode": code}],
                    },
                }
                for code in codes
            ],
        ],
    }
    expand = "ValueSet/$expand?"
    return {
        "ordinal": (
            expand
            + urlencode(
                dict(url=LOINC + "/vs", offset=200000, count=50, excludeNested="true")
            ),
            None,
        ),
        "supplement": (
            expand
            + urlencode(
                dict(
                    url=LOINC + "/vs",
                    displayLanguage="uz",
                    filter="qon",
                    count=10,
                    excludeNested="true",
                )
            ),
            None,
        ),
        "batch": ("CodeSystem/$batch-validate-code", json.dumps(body).encode()),
        "probe": (
            "CodeSystem/$lookup?"
            + urlencode(dict(system=LOINC, code="8480-6", property="STATUS")),
            None,
        ),
    }


def call(base, query):
    route, data = query
    start = time.monotonic_ns()
    try:
        with urlopen(
            Request(base + route, data, {"Content-Type": "application/fhir+json"}),
            timeout=120,
        ) as response:
            raw = response.read()
            status = response.status
    except HTTPError as e:
        status, raw = e.code, e.read()
    return status, (time.monotonic_ns() - start) / 1e6, json.loads(raw)


def answer(case, body):
    if case in ("ordinal", "supplement"):
        rows = body["expansion"].get("contains", [])
        assert len(rows) == (50 if case == "ordinal" else 10)
        return rows

    def checked(params):
        fields = sorted(params["parameter"], key=lambda p: p["name"])
        assert any(
            p.get("name") == "result" and isinstance(p.get("valueBoolean"), bool)
            for p in fields
        )
        if case != "belgian301":
            assert any(
                p.get("name") == "result" and p.get("valueBoolean") is True
                for p in fields
            )
        return fields

    if case == "point-validation":
        return checked(body)
    if case == "probe":
        fields = sorted(body["parameter"], key=lambda p: p["name"])
        assert any(
            p.get("name") == "display"
            and p.get("valueString") == "Systolic blood pressure"
            for p in fields
        )
        return fields
    entries = [p["resource"] for p in body["parameter"] if p.get("resource")]
    assert len(entries) == 301
    return [checked(p) for p in entries]


def digest(value):
    return hashlib.sha256(
        json.dumps(
            value, sort_keys=True, separators=(",", ":"), ensure_ascii=False
        ).encode()
    ).hexdigest()


def snapshot(pid):
    fields = dict(
        line.split(":", 1)
        for line in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines()[1:]
        if ":" in line
    )
    result = {
        k: int(fields[k].split()[0]) for k in ("Rss", "Private_Clean", "Private_Dirty")
    }
    result["cpu_s"] = process_cpu(pid)
    return result


def process_cpu(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().split()
    return (int(fields[13]) + int(fields[14])) / os.sysconf("SC_CLK_TCK")


def configuration(arm, directory, port, publisher=False, edition=EDITION):
    work_tmp = directory.resolve() / "tmp"
    work_tmp.mkdir()
    env = dict(os.environ, TMPDIR=str(work_tmp))
    if arm == "rust":
        manifest = directory / "manifest.json"
        manifest.write_text(
            json.dumps(
                {
                    "listen": f"127.0.0.1:{port}",
                    "session_db": str(directory / "sessions.sqlite"),
                    "workers": 2,
                    "queue": 2,
                    "editions": [
                        str(
                            NATIVE_SCT
                            if publisher
                            else edition
                        )
                    ],
                    "resources": [] if publisher else [str(SUPPLEMENT)],
                    "global_supplements": (
                        []
                        if publisher
                        else [json.loads(SUPPLEMENT.read_text())["url"] + "|2.82"]
                    ),
                    "supplement_index_dir": str(LAYERS),
                }
            )
        )
        return (
            [str(directory.parent / "fhirsmith-next"), "--manifest", str(manifest)],
            ROOT,
            env,
        )
    node = Path.home() / ".nvm/versions/node/v24.16.0/bin/node"
    cache = directory / "terminology-cache"
    cache.mkdir()
    # the pr arm reads the same tx-terminology/1 files as the rust arm (CACHE holds earlier builds)
    native = {EDITION.name: EDITION, NATIVE_SCT.name: NATIVE_SCT}
    for source in CACHE.iterdir():
        if source.exists() and source.name not in native and not source.name.endswith((".words", ".ordinals")):
            (cache / source.name).symlink_to(source.resolve())
    for name, path in native.items():
        (cache / name).symlink_to(path.resolve())
    builtin_name = "Loinc_2.83-379-ti.db"
    if arm == "builtin" and not publisher and not (cache / builtin_name).exists():
        comparison_index = SCRATCH / "fhirsmith-next/benchmark-cache" / builtin_name
        (cache / builtin_name).symlink_to(comparison_index.resolve(strict=True))
    yml = directory / "library.yml"
    source = (
        "loinc-v2!:loinc-2.83-ko.db" if arm == "pr" else "loinc!:Loinc_2.83-379-ti.db"
    )
    if publisher:
        source = (
            "snomed-v2!:sct-intl-20250201-lo.db"
            if arm == "pr"
            else "snomed!:sct_intl_20250201.cache"
        )
    else:
        source += f"\n  - file:{SUPPLEMENT}"
    yml.write_text(f"base:\n  url: http://127.0.0.1:9\nsources:\n  - {source}\n")
    cfg = {
        "server": {"port": port},
        "stats": {"enabled": False},
        "npmAudit": {"enabled": False},
        "modules": {
            "tx": {
                "enabled": True,
                "librarySource": str(yml),
                "closure": {"enabled": False},
                "endpoints": [{"path": "/r4", "fhirVersion": "4.0", "context": None}],
            }
        },
    }
    (directory / "config.json").write_text(json.dumps(cfg))
    common = next(d for d in (ROOT.parent / "fhirsmith-harness", Path.home() / "hobby/fhirsmith-harness") if d.is_dir()) / "common"
    env.update(
        FHIRSMITH_DATA_DIR=str(directory),
        NODE_ENV="production",
        NODE_OPTIONS=" ".join(
            "--require " + str(common / name)
            for name in ("loopback-only.cjs", "offline-core.cjs", "loopback-bind.cjs")
        ),
    )
    return [str(node), "server.js"], CUT, env


def bench(args):
    edition = EDITION
    private_indexes = []
    if args.index_cold_dir:
        if args.arms != ["rust"] or args.publisher:
            raise ValueError(
                "Private-index cold runs use --arms rust and the LOINC workloads"
            )
        args.index_cold_dir.mkdir(parents=True, exist_ok=False)
        path = args.index_cold_dir.resolve() / EDITION.name
        shutil.copyfile(EDITION, path)
        private_indexes.append(path)
        edition = private_indexes[0]
    queries = requests()
    if args.point_validation:
        queries["probe"] = (
            "CodeSystem/$validate-code?" + urlencode(dict(url=LOINC, code="8480-6")),
            None,
        )
    if args.publisher:
        archive = (
            SCRATCH
            / "igcorpus/corpus/calls/inami.fhir.be.ereferral@release-3.0.0~hl7-be.ndjson.gz"
        )
        with gzip.open(archive) as inp:
            example = next(row for row in map(json.loads, inp) if row["seq"] == 44)
        queries = {
            "belgian301": (
                "ValueSet/$batch-validate-code",
                json.dumps(example["req_body"]).encode(),
            )
        }
    args.out.mkdir(parents=True, exist_ok=False)
    shutil.copy2(args.binary, args.out / "fhirsmith-next")
    base = f"http://127.0.0.1:{args.port}/r4/"
    output_lock = threading.Lock()
    expected = {}

    def save(record):
        with output_lock:
            print(json.dumps(record), flush=True, file=out)

    with (args.out / "samples.jsonl").open("w") as out:
        for repetition in range(args.repeats):
            cases = (
                list(queries)
                if args.publisher
                else CASES[repetition % 3 :] + CASES[: repetition % 3]
            )
            for arm in (
                args.arms[repetition % len(args.arms) :]
                + args.arms[: repetition % len(args.arms)]
            ):
                folder = args.out / f"{repetition+1}-{arm}"
                folder.mkdir()
                cmd, cwd, env = configuration(
                    arm, folder, args.port, args.publisher, edition
                )
                if private_indexes:
                    for path in private_indexes:
                        with path.open("rb") as f:
                            os.fsync(f.fileno())
                            os.posix_fadvise(f.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)
                    resident = list(
                        map(
                            int,
                            subprocess.check_output(
                                [
                                    "fincore",
                                    "--bytes",
                                    "--noheadings",
                                    "--output",
                                    "RES",
                                    *private_indexes,
                                ]
                            ).split(),
                        )
                    )
                    save(
                        dict(
                            arm=arm,
                            rep=repetition + 1,
                            case="before_start",
                            resident_bytes=resident,
                        )
                    )
                    assert not any(resident), resident
                with (folder / "server.log").open("w") as log:
                    started = time.monotonic()
                    with socket.socket() as sock:
                        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
                        sock.bind(("127.0.0.1", args.port))
                    process = subprocess.Popen(
                        ["taskset", "-c", args.cpus, *cmd],
                        cwd=cwd,
                        env=env,
                        stdout=log,
                        stderr=subprocess.STDOUT,
                        start_new_session=True,
                    )
                    try:
                        while True:
                            if (
                                process.poll() is not None
                                or time.monotonic() - started > 120
                            ):
                                raise RuntimeError(
                                    f"startup failed: see {folder}/server.log"
                                )
                            try:
                                with urlopen(base + "metadata", timeout=3) as r:
                                    r.read()
                                break
                            except (URLError, TimeoutError):
                                time.sleep(0.05)
                        save(
                            dict(
                                arm=arm,
                                rep=repetition + 1,
                                case="ready",
                                ms=(time.monotonic() - started) * 1000,
                                **snapshot(process.pid),
                            )
                        )

                        def measured(case, phase):
                            cpu = process_cpu(process.pid)
                            status, ms, body = call(base, queries[case])
                            record = dict(
                                arm=arm,
                                rep=repetition + 1,
                                case=case,
                                phase=phase,
                                status=status,
                                ms=ms,
                            )
                            if phase != "overload":
                                record["cpu_ms"] = 1000 * (
                                    process_cpu(process.pid) - cpu
                                )
                            if status == 200:
                                value = answer(
                                    (
                                        "point-validation"
                                        if case == "probe" and args.point_validation
                                        else case
                                    ),
                                    body,
                                )
                                record["sha256"] = digest(value)
                                with output_lock:
                                    assert (
                                        expected.setdefault(
                                            (arm, case) if args.publisher else case,
                                            record["sha256"],
                                        )
                                        == record["sha256"]
                                    ), (arm, case)

                                record["total"] = body.get("expansion", {}).get("total")
                                if phase in ("first", "cold"):
                                    (folder / (case + ".json")).write_text(
                                        json.dumps(body, ensure_ascii=False)
                                    )
                            elif (
                                phase != "overload"
                                or status != 503
                                or body.get("resourceType") != "OperationOutcome"
                            ):
                                raise RuntimeError((arm, case, phase, status, body))
                            save(record)
                            return status

                        for i, case in enumerate(cases):
                            measured(case, "cold" if i == 0 else "first")
                            for _ in range(args.warm):
                                measured(case, "warm")
                        save(
                            dict(
                                arm=arm,
                                rep=repetition + 1,
                                case="loaded",
                                **snapshot(process.pid),
                            )
                        )
                        if (
                            arm == "rust"
                            and not args.publisher
                            and not private_indexes
                            and args.warm
                        ):
                            n = 24
                            gate = threading.Barrier(n)

                            def task(i):
                                gate.wait()
                                return measured(
                                    (["ordinal", "supplement", "batch", "probe"])[
                                        i % 4
                                    ],
                                    "overload",
                                )

                            burst_started = time.monotonic()
                            with concurrent.futures.ThreadPoolExecutor(
                                max_workers=n
                            ) as pool:
                                list(pool.map(task, range(n)))
                            save(
                                dict(
                                    arm=arm,
                                    rep=repetition + 1,
                                    case="burst",
                                    ms=(time.monotonic() - burst_started) * 1000,
                                )
                            )
                            measured("probe", "recovered")
                            measured("batch", "recovered")
                    finally:
                        if process.poll() is None:
                            os.killpg(process.pid, signal.SIGTERM)
                        try:
                            process.wait(10)
                        except subprocess.TimeoutExpired:
                            os.killpg(process.pid, signal.SIGKILL)
                            process.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--publisher",
        action="store_true",
        help="Run original Belgian 301-entry SNOMED case and retain independent arm digests.",
    )
    parser.add_argument(
        "--index-cold-dir",
        type=Path,
        help="Create a private LOINC edition copy on the specified filesystem; evict and verify zero residency before each process.",
    )
    parser.add_argument(
        "--point-validation",
        action="store_true",
        help="Use validation for the cheap burst probe; default uses lookup with STATUS.",
    )
    parser.add_argument("--arms", nargs="+", choices=ARMS, default=ARMS)
    parser.add_argument(
        "--binary", type=Path, default=ROOT.parents[1] / "target/release/fhirsmith-next"
    )
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--port", type=int, default=19883)
    parser.add_argument("--cpus", default="6,7")
    parser.add_argument("--warm", type=int, default=10)
    parser.add_argument("--repeats", type=int, default=3)
    bench(parser.parse_args())
