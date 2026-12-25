"""Compare two running R5 servers with sct-test-20250909 installed.

Run sequentially over keep-alive connections. Alternate the order of the two
servers between blocks. Require identical complete responses and report the
median per-operation time across blocks. Include a whole-system control.
"""
import argparse
import json
import statistics
import time
from contextlib import ExitStack, closing
from http.client import HTTPConnection
from pathlib import Path

SYSTEM = "http://snomed.info/sct"
VERSION = "http://snomed.info/xsct/31000003106/version/20250909"


def cases():
    edition = dict(system=SYSTEM, version=VERSION)
    disease = dict(edition, filter=[dict(property="concept", op="is-a", value="64572001")])
    for name, code, includes, excludes, expected in [
        ("whole", "64572001", [edition], [], True),
        ("included", "64572001", [disease], [], True),
        ("outside", "138875005", [disease], [], False),
        ("excluded", "64572001", [disease], [disease], False),
        ("included-last", "138875005", [disease] * 7 + [edition], [], True),
        ("outside-eight", "138875005", [disease] * 8, [], False),
    ]:
        compose = dict(include=includes)
        if excludes:
            compose["exclude"] = excludes
        vs = dict(resourceType="ValueSet", status="active", compose=compose)
        params = [dict(name="valueSet", resource=vs),
                  dict(name="coding", valueCoding=dict(edition, code=code))]
        yield name, json.dumps(dict(resourceType="Parameters", parameter=params)), expected

    # Same translated display, with the supplement bound at different depths.
    system = "http://example.org/CodeSystem/projection"
    child = "http://example.org/ValueSet/child"
    pack = "http://example.org/CodeSystem/nl"
    base = dict(resourceType="CodeSystem", url=system, status="active", content="complete",
                concept=[dict(code="A", display="Alpha")])
    supplement = dict(resourceType="CodeSystem", url=pack, status="active",
                      content="supplement", supplements=system,
                      concept=[dict(code="A", designation=[dict(language="nl", value="Alfa")])])
    whole = dict(system=system)
    for scope in ("direct", "inherited", "local"):
        vs = dict(resourceType="ValueSet", status="active", compose=dict(
            include=[whole if scope == "direct" else dict(valueSet=[child])]))
        params = [dict(name="valueSet", resource=vs),
                  dict(name="coding", valueCoding=dict(system=system, code="A", display="Alfa")),
                  dict(name="tx-resource", resource=base),
                  dict(name="tx-resource", resource=supplement)]
        nested = dict(resourceType="ValueSet", url=child, status="active", compose=dict(
            include=[whole], inactive=False))
        if scope == "local":
            nested["extension"] = [dict(
                url="http://hl7.org/fhir/StructureDefinition/valueset-supplement",
                valueCanonical=pack)]
        else:
            params.append(dict(name="useSupplement", valueCanonical=pack))
        if scope != "direct":
            params.append(dict(name="tx-resource", resource=nested))
        yield "supplement-" + scope, json.dumps(dict(resourceType="Parameters", parameter=params)), True


def batch_cases():
    edition = dict(system=SYSTEM, version=VERSION)
    disease = dict(edition, filter=[dict(property="concept", op="is-a", value="64572001")])
    inside = dict(edition, code="64572001")
    outside = dict(edition, code="138875005")
    for name, include, override in [
        ("inherited", disease, 0), ("mixed", disease, 4), ("all-local", disease, 1),
        ("distinct-local", disease, 1), ("same-url", disease, 1),
    ]:
        target = dict(name="valueSet", resource=dict(
            resourceType="ValueSet", status="active", compose=dict(include=[include])))
        params = [target] if override != 1 else []
        expected = []
        for i in range(32):
            local = [dict(name="coding", valueCoding=outside if i % 2 else inside)]
            whole = override == 4 and i % 4 == 1
            if name == "distinct-local":
                local.append(dict(target, resource=dict(target["resource"], id=f"target-{i}")))
            elif name == "same-url":
                # Same canonical, alternating definitions. Codes outside the
                # hierarchy must succeed only on the whole-edition entries.
                whole = i % 4 >= 2
                resource = dict(target["resource"], url="urn:shared", version="1",
                                compose=dict(include=[edition if whole else include]))
                local.append(dict(target, resource=resource))
            elif whole:
                local.append(dict(name="valueSet", resource=dict(
                    resourceType="ValueSet", status="active", compose=dict(include=[edition]))))
            elif override == 1:
                local.append(target)
            expected.append(whole or i % 2 == 0)
            params.append(dict(name="validation", resource=dict(resourceType="Parameters", parameter=local)))
        yield "batch-" + name, json.dumps(dict(resourceType="Parameters", parameter=params)), expected

    system = "urn:bench"
    concepts = [dict(code=str(i), display=f"Item {i}") for i in range(32)]
    cs = dict(resourceType="CodeSystem", url=system, status="active", content="complete",
              caseSensitive=True, concept=concepts)
    vs = dict(resourceType="ValueSet", status="active", compose=dict(include=[dict(system=system)]))
    for count, unique in [(2, 2), (32, 32), (32, 4)]:
        codings = [dict(system=system, code=str(i % unique)) for i in range(count)]
        params = [dict(name="valueSet", resource=vs), dict(name="tx-resource", resource=cs),
                  dict(name="codeableConcept", valueCodeableConcept=dict(coding=codings))]
        yield f"concept-{count}-{unique}-unique", json.dumps(dict(resourceType="Parameters", parameter=params)), True


def resolution_cases():
    """Vary compose shape while keeping the submitted codings fixed."""
    system = "urn:bench"
    rows = [dict(system=system, code=str(i), display=f"Item {i}") for i in range(256)]
    codings = [dict(system=system, code=str(i)) for i in range(32)]
    cs = dict(resourceType="CodeSystem", url=system, status="active", content="complete",
              caseSensitive=True, concept=[dict(code=r["code"], display=r["display"]) for r in rows[:32]])
    whole = dict(resourceType="ValueSet", status="active", compose=dict(include=[dict(system=system)]))
    stored = dict(resourceType="ValueSet", status="active", expansion=dict(
        timestamp="2026-01-01T00:00:00Z", total=len(rows), contains=rows))
    imported = whole
    children = []
    for i in range(8):
        url = f"urn:child:{i}"
        children.append(dict(imported, url=url))
        imported = dict(whole, compose=dict(include=[dict(valueSet=[url])]))
    versions = [dict(cs, version=v) for v in ("1", "2")]
    overload = dict(whole, compose=dict(include=[dict(system=system, version=v) for v in ("1", "2")]))
    for name, vs, resources, count in [
        ("flat-one", whole, [cs], 1), ("flat-32", whole, [cs], 32),
        ("imports-32", imported, [cs, *children], 32),
        ("versions-32", overload, versions, 32),
        ("stored-one", stored, [cs], 1), ("stored-32", stored, [cs], 32),
    ]:
        params = [dict(name="valueSet", resource=vs)]
        params.extend(dict(name="tx-resource", resource=res) for res in resources)
        params.append(dict(name="codeableConcept", valueCodeableConcept=dict(coding=codings[:count])))
        yield name, json.dumps(dict(resourceType="Parameters", parameter=params)), True


def upload_cases():
    """Keep one coding fixed and vary the size of a repeated inline CodeSystem."""
    body = next(body for name, body, _ in resolution_cases() if name == "flat-one")
    request = json.loads(body)
    cs = next(p["resource"] for p in request["parameter"] if p["name"] == "tx-resource")
    for count in (1, 32, 256, 1024):
        cs["concept"] = [dict(code=str(i), display=f"Item {i}") for i in range(count)]
        body = json.dumps(request)
        yield f"upload-{count}", body, True
        if count == 1024:
            # Change only whitespace inside the CodeSystem, preserving its parsed value.
            yield "upload-1024-spaced", body.replace('"concept": [', '"concept":  [', 1), True


def upload_text_cases():
    """Send the same Unicode displays as raw UTF-8 and JSON escapes, plus ASCII controls."""
    for name, body, expected in upload_cases():
        if name in ("upload-1", "upload-32"):
            yield name, body, expected
        if name != "upload-1024":
            continue
        yield name + "-ascii", body, expected
        request = json.loads(body)
        cs = next(p["resource"] for p in request["parameter"] if p["name"] == "tx-resource")
        for concept in cs["concept"]:
            concept["display"] = "Café 肺炎 🧬 " + concept["code"]
        for encoding, escape in [("utf8", False), ("escaped", True)]:
            yield name + "-" + encoding, json.dumps(request, ensure_ascii=escape), expected


def upload_shape_cases():
    """Vary the location of a property and cover nested and multilingual concepts."""
    raw = next(body for name, body, _ in upload_cases() if name == "upload-1024")
    for name in ("first-property", "last-property", "all-properties", "nested", "designation"):
        request = json.loads(raw)
        cs = next(p["resource"] for p in request["parameter"] if p["name"] == "tx-resource")
        concepts = cs["concept"]
        if name == "nested":
            cs["concept"] = [dict(code="root", concept=concepts)]
        elif name == "designation":
            for concept in concepts:
                concept["designation"] = [dict(language="fr", value="Texte")]
        else:
            if name == "first-property":
                concepts = concepts[:1]
            elif name == "last-property":
                concepts = concepts[-1:]
            for concept in concepts:
                concept["property"] = [dict(code="status", valueCode="active")]
        yield name, json.dumps(request), True


def unique_upload(body, sequence):
    """Change only the supplied CodeSystem id. Keep the response and byte length stable."""
    key = '"resourceType": "CodeSystem",'
    if body.count(key) != 1:
        raise ValueError("expected a single supplied CodeSystem")
    return body.replace(key, f'{key} "id": "probe-{sequence:010d}",')


def installed_cases():
    """Install the flat-32 tx-resource in the R5 manifest before running these."""
    for name, body, expected in resolution_cases():
        if name.startswith("flat-"):
            request = json.loads(body)
            request["parameter"] = [p for p in request["parameter"] if p["name"] != "tx-resource"]
            yield name.replace("flat-", "installed-"), json.dumps(request), expected


def prime_uploads(client, spaced):
    """Seed exact-text recognition on a disposable local server only."""
    empty = '{"resourceType":"Parameters","parameter":[]}'
    for name, body, _ in upload_cases():
        if name.startswith("upload-1024") and name.endswith("-spaced") != spaced:
            continue
        data = post_json(client, "$cache-control?mode=start", empty)
        session = next(p["valueId"] for p in json.loads(data)["parameter"] if p["name"] == "cache-id")
        try:
            result = post(client, body, "validate-code", session)
            if not any(p.get("valueBoolean") is True and p["name"] == "result"
                       for p in json.loads(result)["parameter"]):
                raise ValueError(f"{name} session validation failed")
        finally:
            post_json(client, "$cache-control?mode=end", empty, session)


def post(client, body, operation, session=None):
    return post_json(client, f"ValueSet/${operation}", body, session)


def post_json(client, path, body, session=None):
    headers = {"Content-Type": "application/fhir+json"}
    if session:
        headers["X-Cache-Id"] = session
    client.request("POST", f"/r5/{path}", body, headers)
    response = client.getresponse()
    data = response.read()
    if response.status != 200:
        raise RuntimeError((response.status, data[:500]))
    return data


def cpu_ns(pid):
    # Sum Linux scheduler runtime across long-lived server threads. Sample only
    # between blocks, outside the latency measurement.
    return sum(int(p.read_text().split()[0])
               for p in Path(f"/proc/{pid}/task").glob("*/schedstat"))


def measure(clients, blocks, repeats, pids, probes, *, unique=False):
    for case, (name, body, expected) in enumerate(probes):
        operation = "batch-validate-code" if isinstance(expected, list) else "validate-code"
        wire = body.encode("utf-8")
        first = post(clients[0], wire, operation)
        params = json.loads(first)["parameter"]
        def result(parts):
            return next(p["valueBoolean"] for p in parts if p["name"] == "result")

        actual = ([result(p["resource"]["parameter"]) for p in params]
                  if isinstance(expected, list) else result(params))
        if actual != expected:
            raise ValueError((name, params))
        for client in clients:
            for _ in range(10):
                if post(client, wire, operation) != first:
                    raise ValueError(f"{name} warmup response changed")
        samples = [[], []]
        cpu = [[], []]
        for i in range(blocks):
            start_id = (case * blocks + i) * repeats
            bodies = ([unique_upload(body, start_id + k).encode("utf-8") for k in range(repeats)]
                      if unique else [wire] * repeats)
            for j in (i % 2, 1 - i % 2):
                if pids:
                    cpu_start = cpu_ns(pids[j])
                start = time.perf_counter_ns()
                for request in bodies:
                    if post(clients[j], request, operation) != first:
                        raise ValueError(f"{name} response changed")
                samples[j].append((time.perf_counter_ns() - start) / repeats / 1000)
                if pids:
                    cpu[j].append((cpu_ns(pids[j]) - cpu_start) / repeats / 1000)
        before, after = map(statistics.median, samples)
        print(json.dumps(dict(case=name, before_us=before, after_us=after,
                              change_pct=100 * (after / before - 1), samples_us=samples,
                              cpu_samples_us=cpu if pids else None)), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ports", type=int, nargs=2)
    parser.add_argument("--pids", type=int, nargs=2,
                        help="Linux server PIDs in port order, for CPU measurements")
    parser.add_argument("--blocks", type=int, default=12)
    parser.add_argument("--repeats", type=int, default=40)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--batch", dest="probes", action="store_const", const=batch_cases,
                       help="exercise batch and multi-coding validation")
    group.add_argument("--resolution", dest="probes", action="store_const", const=resolution_cases,
                       help="exercise imports, multiple versions and stored expansions")
    group.add_argument("--installed", dest="probes", action="store_const", const=installed_cases,
                       help="exercise the flat cases with urn:bench installed in both manifests")
    group.add_argument("--uploads", dest="probes", action="store_const", const=upload_cases,
                       help="validate one code against repeated CodeSystems of increasing size")
    group.add_argument("--upload-text", dest="probes", action="store_const", const=upload_text_cases,
                       help="compare ASCII, UTF-8 and escaped Unicode CodeSystem displays")
    group.add_argument("--upload-shapes", dest="probes", action="store_const",
                       const=upload_shape_cases, help="exercise complex CodeSystem uploads")
    parser.add_argument("--unique", action="store_true",
                        help="give every timed upload request a distinct CodeSystem id")
    parser.add_argument("--prime-upload-port", type=int,
                        help="start temporary sessions to seed --uploads on one disposable server")
    parser.add_argument("--prime-spaced", action="store_true",
                        help="seed the alternate JSON spelling of the large upload instead")
    parser.set_defaults(probes=cases)
    args = parser.parse_args()
    upload_probes = (upload_cases, upload_text_cases, upload_shape_cases)
    if args.unique and (args.probes not in upload_probes or args.prime_upload_port is not None):
        parser.error("--unique requires an upload probe without priming")
    if args.prime_spaced and args.prime_upload_port is None:
        parser.error("--prime-spaced requires --prime-upload-port")
    with ExitStack() as stack:
        connections = [stack.enter_context(closing(HTTPConnection("127.0.0.1", p, timeout=30)))
                       for p in args.ports]
        if args.prime_upload_port is not None:
            if args.probes is not upload_cases or args.ports.count(args.prime_upload_port) != 1:
                parser.error("--prime-upload-port requires --uploads and one matching port")
            prime_uploads(connections[args.ports.index(args.prime_upload_port)], args.prime_spaced)
        measure(connections, args.blocks, args.repeats, args.pids, args.probes(), unique=args.unique)
