#!/usr/bin/env python3
"""Make dated, immutable snapshots of NLM VSAC value sets for the server to load at start.

The snapshot holds what FHIRsmith's live VSAC provider holds after a sync
(tx/vs/vs-vsac.js refreshValueSets): every version of every value set the NLM
catalog lists, as the search by exact URL returns them. A refresh repeats the JS
sync on top of the previous snapshot:

1. list the current catalog (``ValueSet?_count=1000&_elements=id,url,version,status``)
   and queue each URL whose listed url|version the previous snapshot lacks;
2. queue each URL VSAC changed since the previous snapshot's watermark
   (``res/ValueSet/?_lastUpdated=ge<watermark>``);
3. read every version of each queued URL (``ValueSet?url=``); the new snapshot is the
   previous one with these versions added or replaced (nothing is removed, as JS
   never deletes a row).

Layout under --root::

    snapshots/vsac-<UTC time>-<digest>/snapshot.json   counts, watermark, package digest
    snapshots/vsac-<UTC time>-<digest>/package/        the value sets, one file per version
    latest -> snapshots/vsac-...                        the newest snapshot (replaced atomically)
    work/                                               the run in progress (resumable)

A snapshot directory is built hidden and renamed into place only once complete and
checked, so a visible directory is never half written. An interrupted or failed run
leaves ``work/``: running the same command again resumes it, re-reading only the URLs
it had not finished. The API key is read from VSAC_API_KEY or the --env-file and sent
only to the --base-url origin.
"""

import argparse
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta, timezone
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import sys
import time

# The sibling modules, also under `python3 -I` (which leaves the script directory off the path).
sys.path.insert(0, str(Path(__file__).resolve().parent))

FORMAT = "fhirsmith-next-vsac-snapshot/1"
NLM_BASE = "https://cts.nlm.nih.gov/fhir"
LISTING = {"_offset": 0, "_count": 1000, "_elements": "id,url,version,status"}
# The first refresh after a snapshot with no watermark looks back as far as JS does
# when it has none stored (tx/vs/vs-vsac.js _scanLastUpdated).
DEFAULT_LOOKBACK = timedelta(days=10)


def log(message):
    print(f"{datetime.now(timezone.utc):%H:%M:%SZ} {message}", file=sys.stderr, flush=True)


def write_atomic(path, data):
    temp = path.with_name(f".{path.name}.{os.getpid()}.tmp")
    with open(temp, "wb") as stream:
        stream.write(data)
        stream.flush()
        os.fsync(stream.fileno())
    os.replace(temp, path)


def dump(value):
    return (json.dumps(value, ensure_ascii=False, sort_keys=True, indent=1) + "\n").encode()


def url_key(url):
    return hashlib.sha256(url.encode()).hexdigest()


def read_snapshot(directory):
    """The snapshot's receipt, after checking its package against the recorded digest
    (the digest the server checks on load): a damaged snapshot is never a base."""
    from import_vsac import file_digest, manifest_hash

    directory = Path(directory)
    receipt = json.loads((directory / "snapshot.json").read_text())
    if receipt.get("format") != FORMAT:
        raise ValueError(f"{directory}: not a {FORMAT} snapshot")
    package = directory / "package"
    files = {
        p.name: file_digest(p)
        for p in package.iterdir()
        if p.is_file() and p.name.endswith(".json") and p.name.startswith(("ValueSet-", "CodeSystem-"))
    }
    if len(files) != receipt["versions"] or manifest_hash(files) != receipt["package_sha256"]:
        raise ValueError(
            f"{directory}: package does not match snapshot.json "
            f"({len(files)} files, {receipt['versions']} recorded)"
        )
    return receipt


def snapshot_resources(directory):
    """(url, version) -> file path of each value set in a snapshot."""
    package = Path(directory) / "package"
    index = json.loads((package / ".index.json").read_text())
    return {
        (row["url"], row["version"]): package / row["filename"]
        for row in index["files"]
        if row.get("resourceType") == "ValueSet"
    }


class Run:
    """One snapshot run: its plan in work/run.json, each URL's versions in work/fetched/."""

    def __init__(self, root, options):
        self.root = Path(root)
        self.work = self.root / "work"
        self.fetched = self.work / "fetched"
        self.options = options

    def load(self):
        path = self.work / "run.json"
        if not path.is_file():
            return None
        plan = json.loads(path.read_text())
        if plan.get("options") != self.options:
            raise ValueError(
                f"{self.work} holds an unfinished run with other options "
                f"({plan.get('options')}); rerun with those, or pass --restart"
            )
        return plan

    def save(self, plan):
        self.fetched.mkdir(parents=True, exist_ok=True)
        write_atomic(self.work / "run.json", dump(plan))

    def done(self, url):
        return (self.fetched / f"{url_key(url)}.json").is_file()

    def record(self, url, versions):
        write_atomic(
            self.fetched / f"{url_key(url)}.json",
            dump({"url": url, "versions": versions}),
        )

    def versions(self, url):
        return json.loads((self.fetched / f"{url_key(url)}.json").read_text())["versions"]


def plan_run(client, previous, args, base_resources):
    """Phases 1 and 1b: the URLs to read, and the watermark the next refresh starts from."""
    from vsac_source import _identity, _instance_id

    queue = {}  # url -> (instance id, listed version); insertion order is the read order
    meta = {}
    listed = 0
    if args.canonical:
        for url in args.canonical:
            queue.setdefault(url, (_instance_id(url.rstrip("/").rsplit("/", 1)[-1]), None))
        # A selection still records the server's clock as its watermark.
        for _ in client.search({"_offset": 0, "_count": 1, "_elements": "id,url,version"}, meta):
            break
    else:
        for resource in client.search(LISTING, meta):
            url, version = _identity(resource)
            listed += 1
            if (url, version) not in base_resources:
                queue.setdefault(url, (_instance_id(resource.get("id")), version))
            if args.limit and listed >= args.limit:
                break
            if listed % 5000 == 0:
                log(f"listing: {listed} value sets, {len(queue)} to read")
    watermark = meta.get("lastUpdated")
    changed = 0
    if previous is not None and not args.canonical:
        since = previous.get("watermark") or (
            datetime.now(timezone.utc) - DEFAULT_LOOKBACK
        ).isoformat()
        meta = {}
        held = {url for url, _ in base_resources}
        for resource in client.search(
            {"_lastUpdated": "ge" + since, "_offset": 0, "_count": 100, "_elements": "id,url,version,status"},
            meta,
            collection=args.base_url.rstrip("/") + "/res/ValueSet/",
        ):
            url, version = _identity(resource)
            changed += 1
            if args.limit and url not in held and url not in queue:
                continue  # a capped snapshot follows only the URLs it holds
            queue.setdefault(url, (_instance_id(resource.get("id")), version))
        # The server's clock when the scan began: changes after it are found next time.
        watermark = meta.get("lastUpdated") or watermark
    return {
        "options": args.options,
        "base": previous["name"] if previous else None,
        "started": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "watermark": watermark,
        "listed": listed,
        "changed_since_watermark": changed,
        "queue": [[url, instance, version] for url, (instance, version) in queue.items()],
    }


def read_queue(client, run, plan, args):
    """Phase 2, resumable: each URL's versions are saved as soon as they are read. A URL
    that fails is tried once more after the others (as JS requeues it)."""
    from vsac_source import valueset_history

    pending = [entry for entry in plan["queue"] if not run.done(entry[0])]
    total = len(plan["queue"])
    if len(pending) < total:
        log(f"resuming: {total - len(pending)} of {total} URLs already read")
    failures = {}
    started = time.monotonic()
    def read(entry):
        try:
            return entry, list(valueset_history(client, entry[0], entry[1], entry[2])), None
        except Exception as error:  # noqa: BLE001 - every failure is reported below
            return entry, None, f"{type(error).__name__}: {error}"

    for attempt in (1, 2):
        retry = []
        # VSAC takes about 1.5 s to answer each search whatever else it is doing, so a few
        # requests at a time shorten a full snapshot in proportion
        with ThreadPoolExecutor(max_workers=args.workers) as pool:
            results = pool.map(read, pending)
            for n, ((url, instance, version), versions, error) in enumerate(results, 1):
                if error is not None:
                    failures[url] = error
                    retry.append([url, instance, version])
                    continue
                failures.pop(url, None)
                run.record(url, versions)
                if n % args.progress_every == 0 or n == len(pending):
                    rate = n / max(time.monotonic() - started, 1e-6)
                    log(
                        f"pass {attempt}: {n} of {len(pending)} URLs read"
                        f" ({rate:.2f}/s, about {(len(pending) - n) / rate / 60:.0f} min left)"
                    )
        if not retry:
            break
        log(f"pass {attempt}: {len(retry)} URLs failed" + ("; trying them again" if attempt == 1 else ""))
        pending = retry
        started = time.monotonic()
    return failures


def assemble(run, plan, base_resources, failures):
    """The value sets of the new snapshot, with counts of new and changed versions."""
    from import_vsac import encoded

    fetched = {}
    for url, _, _ in plan["queue"]:
        if url in failures:
            continue
        for resource in run.versions(url):
            fetched[(resource["url"], resource["version"])] = resource
    counts = {"new": 0, "updated": 0, "unchanged": 0}
    for key, resource in fetched.items():
        old = base_resources.get(key)
        if old is None:
            counts["new"] += 1
        elif old.read_bytes() != encoded(strip(resource)):
            counts["updated"] += 1
        else:
            counts["unchanged"] += 1

    def resources():
        for key, path in base_resources.items():
            if key not in fetched:
                yield json.loads(path.read_bytes())
        yield from fetched.values()

    return resources, counts


def strip(resource):
    """The value set as the snapshot stores it: no code system version pins in the
    compose, as JS serves it (tx/vs/vs-vsac.js _prepare)."""
    if "compose" not in resource:
        return resource
    compose = dict(resource["compose"])
    for part in ("include", "exclude"):
        if part in compose:
            compose[part] = [{k: v for k, v in c.items() if k != "version"} for c in compose[part]]
    return {**resource, "compose": compose}


class Unchanged(Exception):
    """The refresh built the package the previous snapshot already holds."""


def publish_snapshot(root, resources, plan, counts, failures, previous, args):
    from import_vsac import file_digest, manifest_hash, publish

    snapshots = root / "snapshots"
    snapshots.mkdir(parents=True, exist_ok=True)
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    receipt = {}

    def finish(staging, built):
        if previous is not None and built["package_sha256"] == previous.get("package_sha256"):
            # the refresh changed nothing (every URL it read failed, say): no second copy
            raise Unchanged(built["package_sha256"])
        package = staging / "package"
        files = {
            p.name: file_digest(p)
            for p in package.iterdir()
            if p.name.startswith(("ValueSet-", "CodeSystem-")) and p.name.endswith(".json")
        }
        if len(files) != built["files"] or manifest_hash(files) != built["package_sha256"]:
            raise ValueError("The staged package does not match what was written")
        urls = {row["url"] for row in json.loads((package / ".index.json").read_text())["files"]}
        receipt.update(
            {
                "format": FORMAT,
                "name": built["name"],
                "created": datetime.now(timezone.utc).isoformat(timespec="seconds"),
                "source": str(args.seed.resolve()) if args.seed else args.base_url,
                "base": plan["base"],
                "watermark": plan["watermark"]
                if not failures
                else (previous or {}).get("watermark"),
                "selection": plan["options"],
                "listed": plan["listed"],
                "read_urls": len(plan["queue"]) - len(failures),
                "changed_since_watermark": plan["changed_since_watermark"],
                "failed_urls": sorted(failures),
                "canonicals": len(urls),
                "versions": len(files),
                **counts,
                "package": built["package"],
                "package_sha256": built["package_sha256"],
            }
        )

    def finish_and_write(staging, built):
        finish(staging, built)
        write_atomic(staging / "snapshot.json", dump(receipt))

    result = publish(
        resources(), snapshots, "server-default", None, label=f"vsac-{stamp}", finish=finish_and_write
    )
    return Path(result["resource"]["path"]), receipt


def seed(root, args):
    """The first snapshot, from a FHIRsmith mirror or a package: what it holds, with the
    mirror's _lastUpdated watermark (none for a package: the first refresh looks back
    DEFAULT_LOOKBACK, and its listing finds what the package lacks)."""
    from contextlib import closing
    import sqlite3

    from import_vsac import sqlite_valuesets

    source = args.seed.resolve()
    watermark = None
    if source.is_file():
        resources = list(sqlite_valuesets(source, None))
        with closing(sqlite3.connect(source.as_uri() + "?mode=ro", uri=True)) as db:
            row = db.execute(
                "SELECT value FROM vsac_settings WHERE key = 'vsac_last_updated_date'"
            ).fetchone()
            watermark = row[0] if row else None
    else:
        package = source / "package" if (source / "package").is_dir() else source
        resources = [json.loads(p.read_bytes()) for p in sorted(package.glob("ValueSet-*.json"))]
    plan = {
        "options": args.options,
        "base": None,
        "watermark": watermark,
        "listed": 0,
        "changed_since_watermark": 0,
        "queue": [],
    }
    counts = {"new": len(resources), "updated": 0, "unchanged": 0}
    target, receipt = publish_snapshot(root, lambda: iter(resources), plan, counts, {}, None, args)
    point_latest(root, target)
    log(f"seeded {target.name} from {source}: {receipt['canonicals']} value sets, {receipt['versions']} versions")
    print(json.dumps({"snapshot": str(target), **receipt}, indent=2))
    return 0


def point_latest(root, target):
    link = root / "latest"
    temp = root / f".latest.{os.getpid()}"
    if temp.is_symlink() or temp.exists():
        temp.unlink()
    temp.symlink_to(Path("snapshots") / target.name)
    os.replace(temp, link)


def sweep(root):
    """Remove staging directories a killed run left (hidden, never loadable)."""
    for stale in (root / "snapshots").glob(".vsac-build-*"):
        shutil.rmtree(stale, ignore_errors=True)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--root", required=True, type=Path, help="snapshot directory (created if absent)")
    parser.add_argument("--base-url", default=NLM_BASE)
    parser.add_argument("--env-file", type=Path, default=Path(".env"))
    parser.add_argument("--full", action="store_true", help="ignore the previous snapshot and read everything")
    parser.add_argument("--restart", action="store_true", help="discard an unfinished run instead of resuming it")
    parser.add_argument(
        "--canonical", action="append", help="only this value set URL and its versions (repeatable)"
    )
    parser.add_argument(
        "--limit", type=int, default=0, help="only the first N value sets of the catalog listing (a bounded check)"
    )
    parser.add_argument(
        "--allow-failures",
        action="store_true",
        help="publish even if some URLs still fail after a retry: they keep their previous versions"
        " and the watermark stays where it was, so the next refresh reads them again",
    )
    parser.add_argument(
        "--seed",
        type=Path,
        help="make the first snapshot without the network from a FHIRsmith VSAC mirror"
        " (terminology-cache/vsac/vsac-valuesets.db) or an unpacked VSAC package directory;"
        " refreshes then read only what changed since",
    )
    parser.add_argument("--timeout", type=float, default=120, help="seconds per HTTP request (default 120)")
    parser.add_argument("--workers", type=int, default=4, help="VSAC requests in flight at once (default 4)")
    parser.add_argument("--progress-every", type=int, default=100)
    args = parser.parse_args(argv)
    args.options = {"canonical": sorted(args.canonical or []), "limit": args.limit, "full": args.full}

    root = args.root.resolve()
    root.mkdir(parents=True, exist_ok=True)
    lock = open(root / ".lock", "w")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        print(f"VSAC snapshot failed: another run holds {root / '.lock'}", file=sys.stderr)
        return 1
    try:
        from import_vsac import api_key
        from vsac_source import _Client

        sweep(root)
        previous = None
        if not args.full and (root / "latest").exists():
            previous = read_snapshot(root / "latest")
            if previous.get("selection", {}).get("canonical") != args.options["canonical"] or (
                previous.get("selection", {}).get("limit") != args.limit
            ):
                raise ValueError(
                    f"The latest snapshot was made with {previous.get('selection')}; a refresh must use the"
                    " same --canonical/--limit (or pass --full)"
                )
        if args.seed:
            if previous is not None or args.canonical or args.limit:
                raise ValueError("--seed makes the first snapshot of a --root, with no --canonical or --limit")
            return seed(root, args)
        base_resources = snapshot_resources(root / "latest") if previous else {}
        run = Run(root, args.options)
        if args.restart and run.work.exists():
            shutil.rmtree(run.work)
        client = _Client(args.base_url, api_key(args.env_file), timeout=args.timeout)
        plan = run.load()
        if plan is not None and plan.get("base") != (previous or {}).get("name"):
            log("the unfinished run was based on another snapshot; starting again")
            shutil.rmtree(run.work)
            plan = None
        if plan is None:
            log("refresh of " + previous["name"] if previous else "full snapshot")
            plan = plan_run(client, previous, args, base_resources)
            run.save(plan)
            log(
                f"{plan['listed']} listed, {plan['changed_since_watermark']} versions changed since the watermark,"
                f" {len(plan['queue'])} URLs to read"
            )
        failures = read_queue(client, run, plan, args)
        if failures and not args.allow_failures:
            for url, reason in sorted(failures.items())[:20]:
                print(f"  {url}: {reason}", file=sys.stderr)
            print(
                f"VSAC snapshot failed: {len(failures)} URLs could not be read (listed above, at most 20)."
                f" Nothing was published; run the same command again to resume.",
                file=sys.stderr,
            )
            return 2
        if not plan["queue"] and previous is not None:
            log(f"no changes since {previous['name']}; nothing to publish")
            shutil.rmtree(run.work)
            print(json.dumps({"snapshot": str((root / "latest").resolve()), "changed": False}, indent=2))
            return 0
        resources, counts = assemble(run, plan, base_resources, failures)
        if previous is not None and not failures and counts["new"] == counts["updated"] == 0:
            log(f"no new or changed versions since {previous['name']}; nothing to publish")
            shutil.rmtree(run.work)
            print(json.dumps({"snapshot": str((root / "latest").resolve()), "changed": False}, indent=2))
            return 0
        try:
            target, receipt = publish_snapshot(root, resources, plan, counts, failures, previous, args)
        except Unchanged:
            # latest keeps its watermark; the URLs that failed are found again next time (the
            # watermark has not moved past them, and the listing still names what latest lacks)
            log(
                f"the package is the one {previous['name']} holds ({len(failures)} URLs failed);"
                " nothing to publish"
            )
            shutil.rmtree(run.work)
            print(
                json.dumps(
                    {
                        "snapshot": str((root / "latest").resolve()),
                        "changed": False,
                        "read_urls": len(plan["queue"]) - len(failures),
                        "failed_urls": sorted(failures),
                    },
                    indent=2,
                )
            )
            return 0
        point_latest(root, target)
        shutil.rmtree(run.work)
        log(
            f"published {target.name}: {receipt['canonicals']} value sets, {receipt['versions']} versions"
            f" ({counts['new']} new, {counts['updated']} changed)"
        )
        print(json.dumps({"snapshot": str(target), **receipt}, indent=2))
        return 0
    except (OSError, ValueError, RuntimeError, KeyError) as error:
        print(f"VSAC snapshot failed: {type(error).__name__}: {error}", file=sys.stderr)
        return 1
    finally:
        lock.close()


if __name__ == "__main__":
    raise SystemExit(main())
