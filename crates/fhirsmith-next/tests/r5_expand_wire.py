"""HTTP regression tests for R5 expansion. Run with python3 tests/r5_expand_wire.py -v.

Defaults to target/release/fhirsmith-next with an isolated in-memory session DB.
Set R5_TEST_BASE for another server, or R5_TEST_CAPTURE for request/response evidence.
Only synthetic terminology is sent. No fixtures require network or installed editions.
"""
import json
import os
from pathlib import Path
import re
import subprocess
import unittest
from urllib.error import HTTPError
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[1]
A = "https://example.org/fhir/CodeSystem/parent"
B = "https://example.org/fhir/CodeSystem/child"
STAMP = "2025-01-01T00:00:00Z"


def stored(rows, total):
    return {"resourceType": "ValueSet", "status": "active",
            "expansion": {"timestamp": STAMP, "total": total, "contains": rows}}


def param(name, kind, value):
    return {"name": name, kind: value}


def nodes(rows):
    for row in rows:
        yield row
        yield from nodes(row.get("contains", []))


class ExpansionWire(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if base := os.getenv("R5_TEST_BASE"):
            cls.base = base.rstrip("/")
            return
        # /dev/stdin avoids persisting a manifest or modifying any running server.
        binary = os.getenv("R5_TEST_BINARY", str(ROOT / "target/release/fhirsmith-next"))
        proc = subprocess.Popen([binary, "--manifest", "/dev/stdin"], stdin=subprocess.PIPE,
                                stderr=subprocess.PIPE, text=True)
        def stop():
            proc.terminate()
            proc.wait(timeout=10)
            proc.stderr.close()
        cls.addClassCleanup(stop)
        proc.stdin.write('{"listen":"127.0.0.1:0","session_db":":memory:"}')
        proc.stdin.close()
        banner = proc.stderr.readline()
        match = re.search(r"http://127\.0\.0\.1:(\d+)", banner)
        if not match:
            raise RuntimeError(f"Failed to start server: {banner}")
        cls.base = f"http://127.0.0.1:{match[1]}/r5"

    def exchange(self, vs, *args, release=None):
        body = {"resourceType": "Parameters", "parameter": [param("valueSet", "resource", vs), *args]}
        base = self.base if release is None else self.base.rsplit("/", 1)[0] + "/" + release
        version = "4.0" if release == "r4" else "5.0"
        req = Request(base + "/ValueSet/$expand", json.dumps(body).encode(), {
            "Content-Type": "application/fhir+json; fhirVersion=" + version, "Accept": "application/fhir+json"})
        try:
            response = urlopen(req, timeout=25)
        except HTTPError as exc:
            response = exc
        with response:
            status, result = response.status, json.load(response)
        if dest := os.getenv("R5_TEST_CAPTURE"):
            directory = Path(dest)
            directory.mkdir(parents=True, exist_ok=True)
            (directory / (self._testMethodName + ".json")).write_text(json.dumps(
                {"request": body, "status": status, "response": result}, indent=2) + "\n")
        return status, result

    def success(self, vs, *args):
        status, body = self.exchange(vs, *args)
        self.assertEqual(status, 200, body)
        self.assertEqual(body.get("resourceType"), "ValueSet")
        return body["expansion"]

    def reject(self, vs, *args):
        status, body = self.exchange(vs, *args)
        self.assertTrue(400 <= status < 500, (status, body))
        self.assertEqual(body.get("resourceType"), "OperationOutcome")
        self.assertTrue(any(i.get("severity") in ("error", "fatal") and i.get("code")
                            for i in body.get("issue", [])), body)

    @staticmethod
    def two_codes():
        return stored([{"system": B, "code": "on"}, {"system": B, "code": "off", "inactive": True}], 2)

    def test_declared_property_uri_per_system_and_supplement(self):
        def system(url, uri, score):
            return {"resourceType": "CodeSystem", "url": url, "status": "active",
                    "content": "complete", "property": [{"code": "siteScore", "type": "integer", "uri": uri}],
                    "concept": [{"code": "a", "display": "A", "property": [{"code": "siteScore", "valueInteger": score}]}]}

        ua, ub, us = A + "#score", B + "#score", "urn:score:supplement"
        cs_a, cs_b = system(A, ua, 7), system(B, ub, 11)
        supp = system("urn:layer", us, 19)
        supp.update(content="supplement", supplements=A)
        vs = {"resourceType": "ValueSet", "status": "active", "compose": {"include": [{"system": A}, {"system": B}]}}
        bindings = [param("tx-resource", "resource", cs) for cs in [cs_a, cs_b, supp]]
        for release in ["r4", "r5"]:
            def properties(node, declaration=False):
                if release == "r5":
                    return node.get("property", [])
                expected = "ValueSet.expansion.property" if declaration else "ValueSet.expansion.contains.property"
                props = []
                for ext in node.get("extension", []):
                    if not ext["url"].endswith(expected):
                        continue
                    prop = {}
                    for child in ext["extension"]:
                        name, key = child["url"], next(k for k in child if k.startswith("value"))
                        prop[key if name == "value" else name] = child[key]
                    props.append(prop)
                return props

            def request(value_set, selector, *options):
                status, body = self.exchange(value_set, *bindings, param("property", "valueString", selector),
                                             *options, release=release)
                self.assertEqual(status, 200, body)
                return body["expansion"]

            single = dict(vs, compose={"include": [{"system": A}]})
            for selector in [ua, "siteScore", "*"]:
                exp = request(single, selector)
                self.assertIn({"code": "siteScore", "valueInteger": 7}, properties(exp["contains"][0]))
                self.assertIn({"code": "siteScore", "uri": ua}, properties(exp, True))

            activate = param("useSupplement", "valueCanonical", "urn:layer")
            for selector, score, owner in [(ua, 7, A), (ub, 11, B), (us, 19, A)]:
                exp = request(vs, selector, activate)
                self.assertEqual(properties(exp, True), [{"code": "siteScore", "uri": selector}])
                self.assertEqual([(row["system"], prop["valueInteger"]) for row in exp["contains"]
                                  for prop in properties(row)], [(owner, score)])
            status, error = self.exchange(vs, *bindings, activate, param("property", "valueString", ua),
                                          param("property", "valueString", us), release=release)
            self.assertEqual(error["resourceType"], "OperationOutcome")
            self.assertTrue(400 <= status < 500)
            page = request(vs, ub, param("offset", "valueInteger", 1), param("count", "valueInteger", 1))
            self.assertEqual((page["total"], properties(page["contains"][0])[0]["valueInteger"]), (2, 11))
            empty = request(vs, ub, param("count", "valueInteger", 0))
            self.assertEqual(empty["total"], 2)
            self.assertFalse(empty.get("contains"))

    def test_stored_property_uri_projects_rows_headings_and_declarations(self):
        props = [{"code": "first", "valueInteger": 7}, {"code": "second", "valueBoolean": False}]
        value_set = stored([{"abstract": True, "display": "Group", "property": props,
                             "contains": [{"system": A, "code": "a", "property": props}]}], 1)
        value_set["expansion"]["property"] = [{"code": "first", "uri": "urn:first"}, {"code": "second", "uri": "urn:second"}]
        choose = param("property", "valueString", "urn:second")
        result = self.success(value_set, choose)
        self.assertEqual(result["property"], [{"code": "second", "uri": "urn:second"}])
        for row in nodes(result["contains"]):
            self.assertEqual(row["property"], [{"code": "second", "valueBoolean": False}])
        empty = self.success(value_set, choose, param("count", "valueInteger", 0))
        self.assertEqual(empty["property"], result["property"])
        self.assertFalse(empty.get("contains"))

        prefix = "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion"
        def backport(node, suffix):
            for prop in node.pop("property"):
                children = [{"url": "code", "valueCode": prop["code"]}]
                if "uri" in prop:
                    children.append({"url": "uri", "valueUri": prop["uri"]})
                else:
                    key = next(k for k in prop if k.startswith("value"))
                    children.append({"url": "value", key: prop[key]})
                node.setdefault("extension", []).append({"url": prefix + suffix, "extension": children})
        exp = value_set["expansion"]
        backport(exp, ".property")
        for row in nodes(exp["contains"]):
            backport(row, ".contains.property")
        status, body = self.exchange(value_set, choose, release="r4")
        self.assertEqual(status, 200, body)
        result = body["expansion"]
        self.assertIn(exp["extension"][1], result["extension"])
        self.assertNotIn(exp["extension"][0], result["extension"])
        for row in nodes(result["contains"]):
            self.assertIn(exp["contains"][0]["extension"][1], row["extension"])
            self.assertNotIn(exp["contains"][0]["extension"][0], row["extension"])

    def test_nested_stored_import_property_conflicts(self):
        for release in ["r4", "r5"]:
            resources = []
            def attach(node, prop, decl):
                if release == "r5":
                    node["property"] = [prop]
                    return
                suffix = ".property" if decl else ".contains.property"
                url = "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion" + suffix
                value = {"url": "uri", "valueUri": prop["uri"]} if decl else {"url": "value", "valueInteger": prop["valueInteger"]}
                node["extension"] = [{"url": url, "extension": [{"url": "code", "valueCode": "rating"}, value]}]

            for score in [3, 5]:
                leaf = stored([{"system": A, "code": str(score)}], 1)
                leaf["url"] = "urn:leaf:" + str(score)
                attach(leaf["expansion"], {"code": "rating", "uri": "urn:rating:" + str(score)}, True)
                attach(leaf["expansion"]["contains"][0], {"code": "rating", "valueInteger": score}, False)
                resources.append(leaf)
            def imported(sources):
                return {"resourceType": "ValueSet", "status": "active",
                        "compose": {"include": [{"valueSet": [src["url"]]} for src in sources]}}
            branch = dict(imported(resources), url="urn:branch")
            root = imported([branch])
            bindings = [param("tx-resource", "resource", vs) for vs in [*resources, branch]]
            selectors = [param("property", "valueString", "urn:rating:" + str(n)) for n in [3, 5]]
            for leaf, n, selector in zip(resources, [3, 5], selectors):
                status, body = self.exchange(root, *bindings, selector, release=release)
                self.assertEqual(status, 200, body)
                expansion = body["expansion"]
                self.assertEqual(expansion["total"], 2)
                self.assertEqual(expansion.get("extension" if release == "r4" else "property"),
                                 leaf["expansion"]["extension" if release == "r4" else "property"])
                for row in expansion["contains"]:
                    key = "extension" if release == "r4" else "property"
                    want = leaf["expansion"]["contains"][0][key] if row["code"] == str(n) else []
                    self.assertEqual(row.get(key, []), want)
            status, body = self.exchange(root, *bindings, *selectors, release=release)
            self.assertTrue(400 <= status < 500, body)
            self.assertEqual(body["resourceType"], "OperationOutcome")

    def test_active_only_typed(self):
        exp = self.success(self.two_codes(), param("activeOnly", "valueBoolean", True))
        self.assertEqual([(r.get("system"), r.get("code")) for r in nodes(exp["contains"])], [(B, "on")])

    def test_active_only_wrong_carrier(self):
        self.reject(self.two_codes(), param("activeOnly", "valueInteger", 1))

    def test_count_wrong_carrier(self):
        self.reject(self.two_codes(), param("count", "valueString", "1"))

    def test_count_typed(self):
        exp = self.success(self.two_codes(), param("count", "valueInteger", 1))
        self.assertEqual(len(exp["contains"]), 1)
        self.assertEqual(exp["total"], 2)
        for p in exp.get("parameter", []):
            if p.get("name") == "count":
                self.assertIs(type(p["valueInteger"]), int)

    def test_duplicate_count(self):
        self.reject(self.two_codes(), param("count", "valueInteger", 1), param("count", "valueInteger", 0))

    def test_direct_offset_stored(self):
        exp = self.success(self.two_codes(), param("offset", "valueInteger", 1),
                           param("count", "valueInteger", 1))
        self.assertEqual([(r["system"], r["code"]) for r in exp.get("contains", [])], [(B, "off")])
        self.assertEqual(exp["total"], 2)

    def test_count_only_stored(self):
        exp = self.success(self.two_codes(), param("count", "valueInteger", 0))
        self.assertEqual(exp.get("contains", []), [])
        self.assertEqual(exp["total"], 2)

    def composed(self):
        cs = {"resourceType": "CodeSystem", "url": B, "status": "active", "content": "complete",
              "caseSensitive": True,
              "property": [{"code": "inactive", "type": "boolean",
                            "uri": "http://hl7.org/fhir/concept-properties#inactive"}],
              "concept": [{"code": "on"}, {"code": "off", "property": [
                  {"code": "inactive", "valueBoolean": True}]}]}
        vs = {"resourceType": "ValueSet", "status": "active",
              "compose": {"inactive": True, "include": [{"system": B}]}}
        return vs, param("tx-resource", "resource", cs)

    def test_composed_all(self):
        exp = self.success(*self.composed())
        self.assertCountEqual([(r["system"], r["code"]) for r in nodes(exp["contains"])],
                              [(B, "on"), (B, "off")])

    def test_composed_active_only(self):
        exp = self.success(*self.composed(), param("activeOnly", "valueBoolean", True))
        self.assertEqual([(r["system"], r["code"]) for r in nodes(exp["contains"])], [(B, "on")])

    def test_composed_count(self):
        exp = self.success(*self.composed(), param("count", "valueInteger", 1))
        self.assertEqual(len(exp["contains"]), 1)
        self.assertEqual(exp["total"], 2)

    def test_composed_bad_active_only(self):
        self.reject(*self.composed(), param("activeOnly", "valueInteger", 1))

    def test_composed_bad_count(self):
        self.reject(*self.composed(), param("count", "valueString", "1"))

    def mixed(self, child_version=None):
        child = {"system": B, "code": "q"}
        if child_version is not None:
            child["version"] = child_version
        return stored([{"system": A, "version": "A-2024", "code": "p", "contains": [child]}], 2)

    def test_mixed_system_no_fabricated_version(self):
        exp = self.success(self.mixed())
        rows = [(r["system"], r["code"], r.get("version")) for r in nodes(exp["contains"])]
        self.assertCountEqual(rows, [(A, "p", "A-2024"), (B, "q", None)])

    def test_mixed_system_explicit_version(self):
        exp = self.success(self.mixed("B-2025"))
        rows = [(r["system"], r["code"], r.get("version")) for r in nodes(exp["contains"])]
        self.assertCountEqual(rows, [(A, "p", "A-2024"), (B, "q", "B-2025")])

    def test_stored_group_preserved(self):
        children = [{"system": B, "code": c} for c in ("q", "r")]
        exp = self.success(stored([{"abstract": True, "display": "Section", "contains": children}], 2))
        roots = exp["contains"]
        self.assertEqual(len(roots), 1, roots)
        self.assertIs(roots[0].get("abstract"), True)
        self.assertEqual(roots[0].get("display"), "Section")
        self.assertCountEqual([(r["system"], r["code"]) for r in roots[0]["contains"]],
                              [(B, "q"), (B, "r")])


if __name__ == "__main__":
    unittest.main()
