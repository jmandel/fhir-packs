"""Offline HTTP exchanges exercise VSAC listing, history, retry, and origin boundaries."""

from collections import defaultdict, deque
from email.message import Message
import io
import json
import unittest
from unittest.mock import patch
import urllib.error
from urllib.parse import urlencode
import urllib.request
from urllib.response import addinfourl

from vsac_source import (
    CodeSystemSource,
    api_current_valuesets,
    api_valuesets,
    codesystem_concept_count,
    validate_codesystem,
)

BASE = "http://127.0.0.1:1234/fhir"
CAT = BASE + "/ValueSet"
A = "http://cts.nlm.nih.gov/fhir/ValueSet/1.2.3"
B = "http://cts.nlm.nih.gov/fhir/ValueSet/4.5.6"
LIST = (
    CAT
    + "?"
    + urlencode({"_offset": 0, "_count": 1000, "_elements": "id,url,version,status"})
)


def history(url):
    return CAT + "?" + urlencode({"url": url})


def vs(url, version):
    return {
        "resourceType": "ValueSet",
        "id": url.rsplit("/", 1)[1],
        "url": url,
        "version": version,
        "status": "active",
        "compose": {"include": []},
        "extension": [{"url": "urn:source:exact", "valueString": "kept"}],
    }


def partial(resource):
    return {
        k: v
        for k, v in resource.items()
        if k in {"resourceType", "id", "url", "version", "status"}
    }


def page(*resources, next_url=None):
    bundle = {
        "resourceType": "Bundle",
        "type": "searchset",
        "entry": [{"resource": v} for v in resources],
    }
    if next_url:
        bundle["link"] = [{"relation": "next", "url": next_url}]
    return bundle


# NLM's ID is independent of its canonical, and its fragment count covers
# the original terminology. Use fabricated concepts in these HTTP fixtures.
SOPT = "https://nahdo.org/sopt"
CDCREC = "urn:oid:2.16.840.1.113883.6.238"
CS = BASE + "/CodeSystem"
CS_LIST = (
    CS + "?" + urlencode({"_offset": 0, "_count": 1000, "_elements": "id,url,version"})
)
CURRENT_VS_LIST = CAT + "?" + urlencode({"_offset": 0, "_count": 20})


def cs(url=SOPT, version="9.2", content="complete"):
    return {
        "resourceType": "CodeSystem",
        "id": "SOPT" if url == SOPT else "CDCREC",
        "url": url,
        "version": version,
        "status": "active",
        "content": content,
        "count": 3,
        "concept": [
            {
                "code": "alpha",
                "concept": [{"code": "beta", "concept": [{"code": "gamma"}]}],
            }
        ],
    }


class Transport(urllib.request.BaseHandler):
    # Handle every HTTP(S) request before Python's socket-backed HTTPHandler.
    handler_order = 100

    def __init__(self):
        self.pages = defaultdict(deque)
        self.requests = []

    def put(self, url, body=None, status=200, **headers):
        self.pages[url].append((status, headers, body))

    def http_open(self, req):
        url = req.full_url
        self.requests.append((url, req.get_header("Authorization")))
        if not self.pages[url]:
            raise AssertionError("Unexpected request to " + url)
        status, headers, body = self.pages[url].popleft()
        message = Message()
        for key, value in headers.items():
            message[key] = value
        raw = body if isinstance(body, bytes) else json.dumps(body).encode()
        response = addinfourl(io.BytesIO(raw), message, url, status)
        response.msg = "test response"
        return response

    https_open = http_open


class VSACSourceTest(unittest.TestCase):
    def setUp(self):
        self.transport = Transport()
        real_opener = urllib.request.build_opener
        self.enterContext(
            patch(
                "vsac_source.build_opener",
                side_effect=lambda *handlers: real_opener(self.transport, *handlers),
            )
        )
        self.sleep = self.enterContext(patch("vsac_source.time.sleep"))

    def test_current_valuesets_reuse_full_pages_and_hydrate_only_subsets(self):
        a, b = vs(A, "v2"), vs(B, "old-number-but-current")
        summary = {**b, "meta": {"tag": [{"code": "SUBSETTED"}]}}
        self.transport.put(CURRENT_VS_LIST, {**page(a, next_url="?p=2"), "total": 2})
        self.transport.put(CAT + "?p=2", page(summary))
        self.transport.put(CAT + "/4.5.6", b)
        self.assertEqual(list(api_current_valuesets(BASE, None)), [a, b])
        self.assertEqual(len(self.transport.requests), 3)

    def test_oversized_full_page_restarts_with_light_catalog_and_keeps_identity(self):
        a, b = vs(A, "current"), vs(B, "also-current")
        self.transport.put(CURRENT_VS_LIST, page(a, next_url="?p=2"))
        self.transport.put(CAT + "?p=2", status=413)
        self.transport.put(LIST, page(partial(a), partial(b)))
        self.transport.put(CAT + "/4.5.6", b)
        self.assertEqual(list(api_current_valuesets(BASE, None)), [a, b])
        self.assertEqual(len(self.transport.requests), 4)

    def test_selected_current_valuesets_read_instances_once_without_history(self):
        a = vs(A, "latest")
        self.transport.put(CAT + "/1.2.3", a)
        self.assertEqual(list(api_current_valuesets(BASE, None, [A, A])), [a])
        self.transport.put(CAT + "/1.2.3", partial(a))
        with self.assertRaisesRegex(ValueError, "partial ValueSet"):
            list(api_current_valuesets(BASE, None, A))

    def test_current_valueset_listing_detects_source_version_change(self):
        self.transport.put(CURRENT_VS_LIST, page(partial(vs(A, "listed"))))
        self.transport.put(CAT + "/1.2.3", vs(A, "changed"))
        with self.assertRaisesRegex(
            ValueError, "different canonical or business version"
        ):
            list(api_current_valuesets(BASE, None))

    def test_codesystem_catalog_pages_and_current_instance_for_exact_urn(self):
        source = CodeSystemSource(BASE, "test-token")
        a = cs()
        b = {**cs(CDCREC, "1.4", "fragment"), "count": 1324, "concept": [{"code": "z"}]}
        self.transport.put(
            CS_LIST, {**page(partial(a), next_url="?cursor=2"), "total": 3}
        )
        self.transport.put(CS + "?cursor=2", page(partial(a), partial(b)))
        records = list(source.catalog())
        self.assertEqual([r["url"] for r in records], [SOPT, CDCREC])
        self.transport.put(CS + "/CDCREC", b)
        got = source.fetch(CDCREC)
        self.assertEqual(got, b)
        self.assertEqual(codesystem_concept_count(got), 1)
        self.assertIsNone(source.fetch(CDCREC + ".1"))
        self.assertEqual(len(self.transport.requests), 3)
        self.assertTrue(all(auth for _, auth in self.transport.requests))

    def test_exact_codesystem_version_search_exhausts_pages_without_latest_fallback(
        self,
    ):
        source = CodeSystemSource(BASE, None)
        r = cs(version="9.1")
        search = CS + "?" + urlencode({"url": SOPT, "version": "9.1"})
        self.transport.put(search, status=503)
        self.transport.put(search, page(next_url="?next=1"))
        self.transport.put(CS + "?next=1", page(r))
        self.assertEqual(source.fetch(SOPT, "9.1"), r)
        self.assertEqual(codesystem_concept_count(r), 3)
        self.transport.put(search, page())
        self.assertIsNone(source.fetch(SOPT, "9.1"))
        self.transport.put(search, page(cs(version="9.2")))
        with self.assertRaisesRegex(
            ValueError, "different canonical or business version"
        ):
            source.fetch(SOPT, "9.1")
        self.assertEqual(self.sleep.call_count, 1)

    def test_codesystem_vread_uses_fhir_revision_and_rechecks_business_identity(self):
        source = CodeSystemSource(BASE, None)
        r = cs(version="9.1")
        row = {**partial(r), "meta": {"versionId": "5", "tag": [{"code": "SUBSETTED"}]}}
        search = CS + "?" + urlencode({"url": SOPT, "version": "9.1"})
        revision = CS + "/SOPT/_history/5"
        for response in [r, cs(version="9.2"), vs(A, "9.1")]:
            self.transport.put(search, page(row))
            self.transport.put(revision, response)
            if response == r:
                self.assertEqual(source.fetch(SOPT, "9.1"), r)
            else:
                with self.assertRaises(ValueError):
                    source.fetch(SOPT, "9.1")

    def test_codesystem_validation_of_source_counts_and_partial_modes(self):
        complete = cs()
        self.assertEqual(validate_codesystem(complete), complete)
        for mode in ("fragment", "example"):
            r = {**complete, "content": mode}
            self.assertEqual(validate_codesystem(r)["content"], mode)
            self.assertEqual(validate_codesystem({**r, "count": 2000})["count"], 2000)
        for changes in [
            {"count": 4},
            {"count": -1},
            {"count": True},
            {"count": 2},
            {"concept": [{}]},
            {"concept": [{"code": "x", "concept": [{"code": "x"}]}]},
            {"resourceType": "ValueSet"},
            {"version": ""},
            {"content": "bogus"},
            {"meta": {"tag": [{"code": "SUBSETTED"}]}},
            {"content": "not-present"},
            {"content": "fragment", "count": 1},
        ]:
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                validate_codesystem({**complete, **changes})
        empty = {**complete, "count": 0, "concept": []}
        self.assertEqual(validate_codesystem(empty), empty)
        del empty["count"]
        with self.assertRaisesRegex(ValueError, "Incomplete"):
            validate_codesystem(empty)

    def test_codesystem_catalog_incomplete_and_current_identity_mismatch_fail(self):
        source = CodeSystemSource(BASE, None)
        r = cs()
        self.transport.put(CS_LIST, {**page(partial(r)), "total": 2})
        with self.assertRaisesRegex(ValueError, "reported total"):
            source.fetch(SOPT)
        self.transport.put(CS_LIST, page(partial(r)))
        self.transport.put(CS + "/SOPT", cs(version="now different"))
        with self.assertRaisesRegex(ValueError, "listed canonical or version"):
            source.fetch(SOPT)

    def test_listing_and_history_paginate_and_recover_missing_current(self):
        a_old, a_new, b = vs(A, "20190101"), vs(A, "20260101"), vs(B, "v1")
        self.transport.put(LIST, page(partial(a_new), next_url="?listing=2"))
        self.transport.put(CAT + "?listing=2", page(partial(a_new), partial(b)))
        self.transport.put(history(A), page(a_old, next_url=CAT + "?history=2"))
        self.transport.put(CAT + "?history=2", page(a_old, a_new))
        self.transport.put(history(B), page())
        self.transport.put(CAT + "/4.5.6", b)
        got = list(api_valuesets(BASE, "test-token"))
        self.assertEqual(got, [a_old, a_new, b])
        self.assertTrue(
            all(
                auth == "Basic YXBpa2V5OnRlc3QtdG9rZW4="
                for _, auth in self.transport.requests
            )
        )
        self.assertEqual(len(self.transport.requests), 6)

    def test_selected_latest_once_and_historical_partial_vread(self):
        latest, old = vs(A, "20250101"), vs(A, "20130101")
        subset = {
            **partial(old),
            "meta": {"versionId": "7", "tag": [{"code": "SUBSETTED"}]},
        }
        self.transport.put(history(A), page(latest, subset, latest))
        self.transport.put(CAT + "/1.2.3/_history/7", old)
        self.assertEqual(list(api_valuesets(BASE, None, [A, A])), [latest, old])
        self.assertTrue(all(auth is None for _, auth in self.transport.requests))
        # the history held the current version: no instance read
        self.assertEqual(len(self.transport.requests), 2)

    def test_selected_canonical_with_no_history_reads_the_instance(self):
        latest = vs(A, "20250101")
        self.transport.put(history(A), page())
        self.transport.put(CAT + "/1.2.3", latest)
        self.assertEqual(list(api_valuesets(BASE, None, [A])), [latest])

    def test_redirect_stays_local_and_paging_relative_to_effective_url(self):
        dest = BASE + "/res/ValueSet"
        self.transport.put(LIST, status=302, Location=dest)
        self.transport.put(dest, page(next_url="?cursor=2"))
        self.transport.put(dest + "?cursor=2", page())
        self.assertEqual(list(api_valuesets(BASE, "test-token")), [])
        self.assertEqual(
            [u for u, _ in self.transport.requests], [LIST, dest, dest + "?cursor=2"]
        )
        self.assertTrue(all(auth for _, auth in self.transport.requests))

    def test_reject_cross_origin_next_and_redirect_before_credentials_are_sent(self):
        for target in (
            "https://other.example/collect",
            "http://127.0.0.1:1235/fhir",
            "//localhost:1234/fhir",
        ):
            for via_redirect in (True, False):
                with self.subTest(target=target, via_redirect=via_redirect):
                    before = len(self.transport.requests)
                    if via_redirect:
                        self.transport.put(LIST, status=307, Location=target)
                    else:
                        self.transport.put(LIST, page(next_url=target))
                    with self.assertRaises(ValueError):
                        list(api_valuesets(BASE, "test-token"))
                    self.assertEqual(
                        [url for url, _ in self.transport.requests[before:]], [LIST]
                    )

    def test_nlm_http_spelling_of_same_tls_pagination_never_downgrades_request(self):
        base = "https://cts.nlm.nih.gov/fhir"
        listing = LIST.replace(BASE, base)
        http_next = "http://cts.nlm.nih.gov/fhir/res/ValueSet?_offset=1000"
        self.transport.put(listing, page(next_url=http_next))
        self.transport.put(http_next.replace("http:", "https:"), page())
        self.assertEqual(list(api_valuesets(base, "test-token")), [])
        self.assertTrue(
            all(u.startswith(base) and auth for u, auth in self.transport.requests)
        )
        for bad in (
            "http://cts.nlm.nih.gov:8080/fhir/page",
            "http://cts.nlm.nih.gov/outside",
            "http://user@cts.nlm.nih.gov/fhir/page",
            "http://cts.nlm.nih.gov.example/fhir/page",
        ):
            self.transport.put(listing, page(next_url=bad))
            with self.assertRaises(ValueError):
                list(api_valuesets(base, "test-token"))

    def test_invalid_partial_history_fails_after_prior_yield(self):
        old = vs(A, "old")
        self.transport.put(history(A), page(old, next_url="?p=2"))
        self.transport.put(CAT + "?p=2", page(vs(B, "unrelated")))
        values = api_valuesets(BASE, None, [A])
        self.assertEqual(next(values), old)
        with self.assertRaisesRegex(ValueError, "different canonical"):
            next(values)

    def test_invalid_bundle_and_partial_valueset_fail_closed(self):
        cases = [
            ({"resourceType": "OperationOutcome"}, None),
            ({"resourceType": "Bundle", "type": "history"}, None),
            (page({"resourceType": "CodeSystem"}), None),
            (page(vs(A, "v")), {"resourceType": "ValueSet"}),
        ]
        for result, wrong_history in cases:
            with self.subTest(result=result):
                self.transport.put(LIST, result)
                if wrong_history:
                    self.transport.put(history(A), page(wrong_history))
                with self.assertRaises(ValueError):
                    list(api_valuesets(BASE, None))
        self.transport.put(LIST, page(partial(vs(A, "v"))))
        self.transport.put(history(A), page(partial(vs(A, "old"))))
        with self.assertRaises(ValueError):
            list(api_valuesets(BASE, None))

    def test_reported_total_detects_a_truncated_last_page(self):
        self.transport.put(LIST, {**page(), "total": 10})
        with self.assertRaisesRegex(ValueError, "reported total"):
            list(api_valuesets(BASE, None))

    def test_partial_latest_can_be_hydrated_without_a_revision_id(self):
        latest = vs(A, "current")
        self.transport.put(LIST, page(partial(latest)))
        self.transport.put(history(A), page(partial(latest)))
        self.transport.put(CAT + "/1.2.3", latest)
        self.assertEqual(list(api_valuesets(BASE, None)), [latest])

    def test_stale_current_and_loop_fail(self):
        self.transport.put(LIST, page(partial(vs(A, "expected"))))
        self.transport.put(history(A), page())
        self.transport.put(CAT + "/1.2.3", vs(A, "different"))
        with self.assertRaisesRegex(
            ValueError, "different canonical or business version"
        ):
            list(api_valuesets(BASE, None))
        self.transport.put(LIST, page(next_url=LIST))
        with self.assertRaisesRegex(ValueError, "Repeated"):
            list(api_valuesets(BASE, None))

    def test_retries_are_bounded_and_json_or_auth_errors_propagate(self):
        self.transport.put(LIST, status=429, **{"Retry-After": "300"})
        self.transport.put(LIST, page())
        self.assertEqual(list(api_valuesets(BASE, "test-token")), [])
        self.sleep.assert_called_once_with(10)
        for _ in range(3):
            self.transport.put(LIST, status=503)
        with self.assertRaises(urllib.error.HTTPError) as error:
            list(api_valuesets(BASE, "test-token"))
        self.assertEqual(error.exception.code, 503)
        self.assertEqual(self.sleep.call_count, 3)
        self.transport.put(LIST, status=401)
        with self.assertRaises(urllib.error.HTTPError):
            list(api_valuesets(BASE, "test-token"))
        self.transport.put(LIST, b"bad JSON")
        with self.assertRaises(ValueError):
            list(api_valuesets(BASE, "test-token"))

    def test_plain_http_remote_and_userinfo_are_rejected(self):
        for base in (
            "http://cts.nlm.nih.gov/fhir",
            "https://me:pass@example.org/fhir",
            "http://127.0.0.1.evil.example/fhir",
            "https://example.org/fhir?cache",
        ):
            with self.subTest(base=base), self.assertRaises(ValueError):
                list(api_valuesets(base, "test-token"))
        self.assertEqual(self.transport.requests, [])


if __name__ == "__main__":
    unittest.main()
