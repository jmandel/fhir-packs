"""Read R4 VSAC ValueSets and CodeSystems using only the Python standard library.

NLM documents UMLS Basic authentication and the instance read at
https://www.nlm.nih.gov/vsac/support/usingvsac/vsacfhirapi.html
The official CapabilityStatement at https://cts.nlm.nih.gov/fhir/metadata
advertises canonical and business version search, and projection with _elements.
A type listing discovers current canonicals. A search by exact URL supplies
their historical business versions, distinct from FHIR meta.versionId.
"""

import base64
from email.utils import parsedate_to_datetime
from http.client import IncompleteRead
from ipaddress import ip_address
import json
import re
import socket
import time
from urllib.error import HTTPError, URLError
from urllib.parse import quote, urlencode, urljoin, urlsplit, urlunsplit
from urllib.request import HTTPRedirectHandler, ProxyHandler, Request, build_opener


def _origin(url):
    if (
        not isinstance(url, str)
        or not url
        or any(ord(c) < 32 or c == "\\" for c in url)
    ):
        raise ValueError("Invalid VSAC request URL")
    parts = urlsplit(url)
    if (
        not parts.hostname
        or parts.username is not None
        or parts.password is not None
        or parts.fragment
    ):
        raise ValueError("Invalid VSAC request authority or fragment")
    host = parts.hostname.lower()
    try:
        local = ip_address(host).is_loopback
    except ValueError:
        local = host == "localhost"
    if parts.scheme != "https" and not (parts.scheme == "http" and local):
        raise ValueError("VSAC requests require HTTPS outside loopback")
    return (
        parts.scheme,
        host,
        (
            parts.port
            if parts.port is not None
            else (443 if parts.scheme == "https" else 80)
        ),
    )


class _SourceRedirect(HTTPRedirectHandler):
    def __init__(self, origin):
        self.origin = origin

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        try:
            if _origin(newurl) != self.origin:
                raise ValueError("VSAC redirect changed origin")
        except ValueError:
            fp.close()
            raise
        redirected = super().redirect_request(req, fp, code, msg, headers, newurl)
        if redirected is not None and req.has_header("Authorization"):
            redirected.add_unredirected_header(
                "Authorization", req.get_header("Authorization")
            )
        return redirected


def _retry_delay(headers, attempt):
    raw = headers.get("Retry-After", "") if headers else ""
    if raw.isdigit():
        return min(10, int(raw))
    if raw:
        try:
            return max(0, min(10, parsedate_to_datetime(raw).timestamp() - time.time()))
        except (TypeError, ValueError, OverflowError):
            pass
    return 0.5 * 2**attempt


class _Client:
    def __init__(self, base_url, api_key, resource_type="ValueSet", timeout=45):
        self.timeout = timeout
        self.origin = _origin(base_url)
        if urlsplit(base_url).query:
            raise ValueError("VSAC base URL cannot contain a query")
        self.base = urlsplit(base_url)
        self.resource_type = resource_type
        self.collection = base_url.rstrip("/") + "/" + resource_type
        handlers = [_SourceRedirect(self.origin)]
        if self.origin[0] == "http":
            handlers.append(ProxyHandler({}))  # Keep loopback test credentials local.
        self.opener = build_opener(*handlers)
        self.auth = (
            "Basic " + base64.b64encode(("apikey:" + api_key).encode()).decode()
            if api_key
            else None
        )

    def read(self, url):
        if _origin(url) != self.origin:
            raise ValueError("VSAC pagination changed origin")
        request = Request(url, headers={"Accept": "application/fhir+json"})
        if self.auth:
            request.add_unredirected_header("Authorization", self.auth)
        for attempt in range(3):
            try:
                with self.opener.open(request, timeout=self.timeout) as response:
                    data = json.load(response)
                    if not isinstance(data, dict):
                        raise ValueError("VSAC returned a non-object response")
                    return data, response.geturl()
            except HTTPError as exc:
                exc.close()
                if attempt == 2 or exc.code not in (408, 429, 500, 502, 503, 504):
                    raise
                delay = _retry_delay(exc.headers, attempt)
            except (
                URLError,
                TimeoutError,
                ConnectionError,
                IncompleteRead,
            ) as exc:
                cause = exc.reason if isinstance(exc, URLError) else exc
                transient = isinstance(
                    cause, (TimeoutError, ConnectionError, IncompleteRead)
                ) or (
                    isinstance(cause, socket.gaierror)
                    and cause.errno == socket.EAI_AGAIN
                )
                if attempt == 2 or not transient:
                    raise
                delay = _retry_delay(None, attempt)
            time.sleep(delay)
        raise AssertionError("unreachable")

    def next_url(self, current, href):
        result = urljoin(current, href)
        parsed = urlsplit(result)
        # VSAC sometimes spells its HTTPS Bundle.next links with HTTP. Resolve
        # the path at our configured TLS origin without ever contacting HTTP.
        if (
            self.base.scheme == "https"
            and self.origin[2] == 443
            and parsed.scheme == "http"
            and parsed.hostname == self.base.hostname
            and parsed.port in (None, 80)
            and parsed.username is None
            and parsed.password is None
            and not parsed.fragment
            and parsed.path.startswith(self.base.path.rstrip("/") + "/")
        ):
            result = urlunsplit(
                ("https", self.base.netloc, parsed.path, parsed.query, "")
            )
        if _origin(result) != self.origin:
            raise ValueError("VSAC pagination changed origin")
        return result

    def search(self, params, meta=None, collection=None):
        """Yield every entry of a paged search. ``meta`` (a dict) receives the first
        page's ``Bundle.meta.lastUpdated``, the server's clock when the search began."""
        url = (collection or self.collection) + "?" + urlencode(params)
        seen = set()
        count = 0
        expected = None
        while url:
            if url in seen:
                raise ValueError("Repeated VSAC pagination link")
            seen.add(url)
            page, effective_url = self.read(url)
            if effective_url != url:
                if effective_url in seen:
                    raise ValueError("Repeated redirected VSAC pagination link")
                seen.add(effective_url)
            if page.get("resourceType") != "Bundle" or page.get("type") != "searchset":
                raise ValueError("Expected a VSAC searchset Bundle")
            if meta is not None and "lastUpdated" not in meta:
                stamp = (page.get("meta") or {}).get("lastUpdated")
                meta["lastUpdated"] = stamp if isinstance(stamp, str) else None
            if expected is None and "total" in page:
                expected = page["total"]
                if type(expected) is not int or expected < 0:
                    raise ValueError("Invalid VSAC Bundle total")
            links = page.get("link", [])
            entries = page.get("entry", [])
            if not isinstance(links, list) or not isinstance(entries, list):
                raise ValueError("Invalid VSAC Bundle links or entries")
            next_urls = []
            for link in links:
                if not isinstance(link, dict):
                    raise ValueError("Invalid VSAC Bundle link")
                if link.get("relation") == "next":
                    href = link.get("url")
                    if not isinstance(href, str) or not href:
                        raise ValueError("Empty VSAC pagination link")
                    next_urls.append(self.next_url(effective_url, href))
            if len(next_urls) > 1:
                raise ValueError("Ambiguous VSAC pagination links")
            url = next_urls[0] if next_urls else None
            for entry in entries:
                if not isinstance(entry, dict):
                    raise ValueError("Invalid VSAC Bundle entry")
                resource = entry.get("resource")
                _identity(resource, self.resource_type)
                count += 1
                yield resource
        if expected is not None and count < expected:
            raise ValueError("VSAC pagination ended before the reported total")


def _identity(resource, resource_type="ValueSet"):
    if not isinstance(resource, dict) or resource.get("resourceType") != resource_type:
        raise ValueError(f"Expected a VSAC {resource_type}")
    url, version = resource.get("url"), resource.get("version")
    if (
        not isinstance(url, str)
        or not url
        or not isinstance(version, str)
        or not version
    ):
        raise ValueError(
            f"VSAC {resource_type} lacks a canonical URL or business version"
        )
    return url, version


def _subsetted(resource):
    return any(
        tag.get("code") == "SUBSETTED"
        for tag in resource.get("meta", {}).get("tag", [])
    )


def _complete(vs):
    if not vs.get("status") or not any(
        isinstance(vs.get(key), dict) for key in ("compose", "expansion")
    ):
        return False
    return not _subsetted(vs)


def _instance_id(value):
    if not isinstance(value, str) or not re.fullmatch(r"[A-Za-z0-9.\-]{1,64}", value):
        raise ValueError("Invalid VSAC FHIR instance ID")
    return quote(value, safe="")


def _read_full(client, path, canonical, version=None):
    vs, _ = client.read(path)
    found_url, found_version = _identity(vs)
    if found_url != canonical or (version is not None and found_version != version):
        raise ValueError("VSAC read returned a different canonical or business version")
    if not _complete(vs):
        raise ValueError("VSAC returned a partial ValueSet definition")
    return vs


def api_valuesets(base_url, api_key, canonicals=None):
    """Yield full ValueSet dicts once per (url, version). Exhaust before publishing.

    With no selection, page the current catalog. A selection is an iterable of
    unversioned VSAC canonical URLs. The instance id is the final URL segment.
    HTTP, malformed content, partial history, or identity errors propagate to
    the caller. A sync may have yielded resources before a later failure.
    Pass None as the key for an anonymous loopback fixture or public NLM data.
    """
    client = _Client(base_url, api_key)
    if canonicals is None:
        listing = client.search(
            {"_offset": 0, "_count": 1000, "_elements": "id,url,version,status"}
        )
        selections = (
            (vs["url"], _instance_id(vs.get("id")), vs["version"]) for vs in listing
        )
    else:
        if isinstance(canonicals, str):
            canonicals = (canonicals,)
        selections = (
            (url, _instance_id(urlsplit(url).path.rsplit("/", 1)[-1]), None)
            for url in canonicals
        )

    visited = set()
    for canonical, instance_id, latest in selections:
        if canonical in visited:
            continue
        visited.add(canonical)
        yield from valueset_history(client, canonical, instance_id, latest)


def valueset_history(client, canonical, instance_id, latest=None):
    """Yield every business version of one canonical, each full, once.

    The search by exact URL (``ValueSet?url=``) lists the versions, as FHIRsmith's
    VSAC sync reads them (tx/vs/vs-vsac.js processContentAndHistory); an entry that
    is only a summary is read in full by its FHIR revision. ``latest`` is the
    version the catalog listing named, read by instance if the history lacks it;
    with None the current instance is read only when the history is empty.
    """
    current_url = client.collection + "/" + instance_id
    versions = set()
    for vs in client.search({"url": canonical}):
        url, version = _identity(vs)
        if url != canonical:
            raise ValueError("VSAC history returned a different canonical")
        if version in versions:
            continue
        if not _complete(vs):
            # vread uses the FHIR revision identifier, never the business version.
            path = current_url
            if version != latest:
                revision = _instance_id(vs.get("meta", {}).get("versionId"))
                path += "/_history/" + revision
            vs = _read_full(client, path, canonical, version)
        versions.add(version)
        yield vs
    # The history normally holds the current version too (with the id <oid>-<version>
    # the JS sync stores); read the instance only when it does not.
    if latest is not None and latest not in versions:
        yield _read_full(client, current_url, canonical, latest)
    elif latest is None and not versions:
        yield _read_full(client, current_url, canonical)


def _current_value_entries(client):
    try:
        yield from client.search({"_offset": 0, "_count": 20})
    except HTTPError as exc:
        if exc.code not in (400, 413, 422):
            raise
        # A source may reject full search pages or a single oversized page.
        # Revisit the lightweight catalog; the caller checks prior identities.
        yield from client.search(
            {"_offset": 0, "_count": 1000, "_elements": "id,url,version,status"}
        )


def api_current_valuesets(base_url, api_key, canonicals=None):
    """Yield each selected canonical's current definition without enumerating history.

    An unprojected type search can supply full definitions directly. A summary
    entry is hydrated by current instance read, guarded by its listed identity.
    """
    client = _Client(base_url, api_key)
    if canonicals is not None:
        if isinstance(canonicals, str):
            canonicals = (canonicals,)
        for canonical in dict.fromkeys(canonicals):
            instance = _instance_id(urlsplit(canonical).path.rsplit("/", 1)[-1])
            yield _read_full(client, client.collection + "/" + instance, canonical)
        return

    versions = {}
    for resource in _current_value_entries(client):
        canonical, version = _identity(resource)
        if canonical in versions:
            if versions[canonical] != version:
                raise ValueError(f"Conflicting current VSAC versions for {canonical}")
            continue
        if not _complete(resource):
            instance = _instance_id(resource.get("id"))
            resource = _read_full(
                client, client.collection + "/" + instance, canonical, version
            )
        versions[canonical] = version
        yield resource


def codesystem_concept_count(resource):
    """Count source concepts at every hierarchy depth, checking codes are unique."""
    codes = set()
    levels = [resource.get("concept", [])]
    while levels:
        concepts = levels.pop()
        if not isinstance(concepts, list):
            raise ValueError("Invalid VSAC CodeSystem concept list")
        for concept in concepts:
            code = concept.get("code") if isinstance(concept, dict) else None
            if not isinstance(code, str) or not code.strip():
                raise ValueError("VSAC CodeSystem concept lacks a code")
            if code in codes:
                raise ValueError(f"Duplicate code in VSAC CodeSystem: {code}")
            codes.add(code)
            if "concept" in concept:
                levels.append(concept["concept"])
    return len(codes)


def validate_codesystem(resource):
    """Check a full, versioned source response and retain its actual content mode.

    NLM often reports the size of the whole terminology in a fragment's count
    while returning a single concept. A SUBSETTED search projection is never
    a full read, even if its content field says "complete".
    """
    canonical, version = _identity(resource, "CodeSystem")
    if not resource.get("status") or _subsetted(resource):
        raise ValueError(f"Partial VSAC CodeSystem resource for {canonical}|{version}")
    mode = resource.get("content")
    if mode not in ("complete", "fragment", "example", "not-present", "supplement"):
        raise ValueError(f"Invalid VSAC CodeSystem content for {canonical}|{version}")
    actual = codesystem_concept_count(resource)
    declared = resource.get("count")
    if "count" in resource and (type(declared) is not int or declared < 0):
        raise ValueError(f"Invalid VSAC CodeSystem count for {canonical}|{version}")
    if mode == "complete" and (
        (declared is None and actual == 0)
        or (declared is not None and actual != declared)
    ):
        raise ValueError(
            f"Incomplete VSAC CodeSystem for {canonical}|{version}: "
            f"{actual} concepts, declared count {declared}"
        )
    if (declared is not None and declared < actual) or (
        mode == "not-present" and actual
    ):
        raise ValueError(
            f"Inconsistent VSAC CodeSystem content for {canonical}|{version}"
        )
    return resource


class CodeSystemSource:
    """Read NLM's current CodeSystem catalog and selected exact business versions."""

    def __init__(self, base_url, api_key):
        self.client = _Client(base_url, api_key, "CodeSystem")
        self._current = None

    def catalog(self):
        """Return current identity records. Complete the paged listing before caching."""
        if self._current is None:
            current = {}
            for resource in self.client.search(
                {"_offset": 0, "_count": 1000, "_elements": "id,url,version"}
            ):
                canonical, version = _identity(resource, "CodeSystem")
                identifier = _instance_id(resource.get("id"))
                record = {
                    "resourceType": "CodeSystem",
                    "id": identifier,
                    "url": canonical,
                    "version": version,
                }
                if canonical in current and current[canonical] != record:
                    raise ValueError(
                        f"Conflicting current VSAC CodeSystems for {canonical}"
                    )
                current[canonical] = record
            self._current = current
        return self._current.values()

    def fetch(self, canonical, version=None):
        """Return one verified full source resource, or None if the identity is absent.

        For current, resolve NLM's logical ID in the catalog. A FHIR logical ID
        can have no relationship to the canonical (e.g. CDCREC has a URN).
        For a version pin, query the business version, independent of current.
        """
        if version is None:
            self.catalog()
            record = self._current.get(canonical)
            if record is None:
                return None
            path = self.client.collection + "/" + record["id"]
            resource, _ = self.client.read(path)
            if _identity(resource, "CodeSystem") != (canonical, record["version"]):
                raise ValueError(
                    "VSAC current read disagrees with its listed canonical or version"
                )
            return validate_codesystem(resource)

        result = None
        for resource in self.client.search({"url": canonical, "version": version}):
            if _identity(resource, "CodeSystem") != (canonical, version):
                raise ValueError(
                    "VSAC search returned a different canonical or business version"
                )
            if _subsetted(resource) or "content" not in resource:
                instance = _instance_id(resource.get("id"))
                revision = _instance_id(resource.get("meta", {}).get("versionId"))
                path = self.client.collection + "/" + instance + "/_history/" + revision
                resource, _ = self.client.read(path)
                if _identity(resource, "CodeSystem") != (canonical, version):
                    raise ValueError(
                        "VSAC vread returned a different canonical or business version"
                    )
            resource = validate_codesystem(resource)
            if result is not None and result != resource:
                raise ValueError(f"Conflicting VSAC results for {canonical}|{version}")
            result = resource
        return result
