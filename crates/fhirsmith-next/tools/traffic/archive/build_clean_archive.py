#!/usr/bin/env python3
"""
Build a clean, sanitized, self-contained zip archive of a tx.fhir.org
production traffic capture (single-file SQLite database + sanitized plain-text
logs + sanitized configs + neutral README.md + SHA-256 manifest).

Uses a single cryptographically random 32-byte ephemeral salt in memory per run
(never written to disk or stdout) to deterministically tokenize client IPs,
sensitive HTTP headers, sensitive query parameters, and usernames across all
output artifacts.
"""

from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import gzip
import hashlib
import hmac
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import sqlite3
import subprocess
import sys
import time
from urllib.parse import parse_qsl, urlencode
import zlib

try:
    import orjson
except ImportError:
    orjson = None  # type: ignore[assignment]

# ---------------------------------------------------------------------------
# Constants & Sanitization Classification
# ---------------------------------------------------------------------------

PRESERVED_IPS = {"127.0.0.1", "0.0.0.0", "::1", "::"}

# Headers that are explicitly benign FHIR/HTTP headers even if their name contains
# substrings like "key", "token", "auth", "session", or "ip".
BENIGN_HEADERS = {
    "x-cache-id",
    "x-system-cache-id",
    "x-gdpr-disclosure",
    "x-request-id",
    "x-req-id",
    "x-powered-by",
    "x-content-type-options",
    "x-frame-options",
    "x-xss-protection",
    "x-robots-tag",
    "x-kms-encrypted",
    "strict-transport-security",
    "content-security-policy",
    "access-control-allow-credentials",
    "access-control-allow-origin",
    "access-control-allow-methods",
    "access-control-allow-headers",
    "www-authenticate",  # server challenge type only (e.g. 'Bearer', 'Basic realm="Folder Upload"')
    "sec-fetch-mode",
    "sec-fetch-site",
    "sec-fetch-dest",
    "sec-fetch-user",
    "sec-fetch-storage-access",
    "sec-ch-ua",
    "sec-ch-ua-mobile",
    "sec-ch-ua-platform",
    "sec-gpc",
    "sec-websocket-version",
    "upgrade-insecure-requests",
    "signature-agent",
    "signature-input",
}

# Headers whose values carry client/proxy IP addresses -> tokenize IPs in-place.
IP_HEADERS = {
    "x-forwarded-for",
    "z-forwarded-for",
    "x-real-ip",
    "forwarded",
    "cf-connecting-ip",
    "true-client-ip",
    "client-ip",
    "x-client-ip",
    "x-proxyuser-ip",
    "subscriber-ip-address",
    "ip-address",
    "sgsnip",
    "msip",
    "x-cluster-client-ip",
    "fastly-client-ip",
    "x-via",
    "via",
}

# Headers whose entire values must be replaced with redacted_tok_<12hex>.
SENSITIVE_HEADERS = {
    "cookie",
    "set-cookie",
    "authorization",
    "proxy-authorization",
    "x-proxy-authorization",
    "x-api-key",
    "api-key",
    "x-auth-token",
    "x-access-token",
    "x-csrf-token",
    "x-xsrf-token",
    "postman-token",
    "x-aggregate-auth",
    "signature",
    # Telecom/carrier subscriber PII headers
    "msisdn",
    "x-msisdn",
    "imsi",
    "x-imsi",
    "imei",
    "imeisv",
    "x-nokia-msisdn",
    "x-nokia-msisdn-nocc",
    "x-nokia-imsi",
    "x-nokia-user-location",
    "charging-id",
    "x-charging-id",
    # Cloud tenant/customer identifiers
    "x-ms-workflow-subscription-id",
    "x-ms-workflow-resourcegroup-name",
}

SENSITIVE_HEADER_RE = re.compile(
    r"(?:secret|token|key|auth|cookie|session|password|passwd|credential|"
    r"msisdn|imsi|imei|subscription)",
    re.IGNORECASE,
)

# Explicitly benign FHIR/web query parameter names (lowercased)
BENIGN_QUERY_PARAMS = {
    "includedesignations",
    "includedesignation",
    "designation",
    "diagnostics",
    "x-system-cache-id",
    "code",
    "codea",
    "codeb",
    "system",
    "version",
    "url",
    "valueset",
    "valuesetversion",
    "display",
    "displaylanguage",
    "filter",
    "property",
    "language",
    "count",
    "offset",
    "usage",
    "fhirversion",
    "mode",
    "type",
    "id",
    "identifier",
    "location",
    "target",
    "source",
    "return",
    "format",
    "_format",
    "_count",
    "_offset",
    "_summary",
    "_elements",
    "_limit",
    "_incomplete",
    "_sort",
    "_query",
    "_ts",
    "nocache",
    "infersystem",
    "default-to-latest-version",
    "system-version",
    "force-system-version",
    "default-valueset-version",
    "default-canonical-version",
    "profile-url",
    "lenient-display-validation",
    "activeonly",
    "authoritativeonly",
    "excludenested",
    "systemversion",
    "srcformat",
}

SENSITIVE_QPARAM_RE = re.compile(
    r"(?:token|api_?key|apikey|secret|password|passwd|auth|cookie|session|"
    r"(?:^|[_-])(?:key|sig|signature)(?:$|[_-]))",
    re.IGNORECASE,
)

SENSITIVE_BODY_PATH_RE = re.compile(
    r"(?:^/auth(?:/|$)|/(?:login|signin|oauth|tokens?)(?:\.|/|$))",
    re.IGNORECASE,
)

AUTH_PATH_RE = re.compile(r"^/auth(?:/|$)", re.IGNORECASE)
RELEASE_RE = re.compile(r"^/(r[23456])(?:/|$)", re.IGNORECASE)

# IPv4 matcher that rejects OIDs/versions by requiring non-digit/dot boundaries
# AND checking no preceding 'oid:' / 'urn:oid:' context.
IPV4_RE = re.compile(
    r"(?<![0-9.])(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)(?![0-9.])"
)
# Conservative IPv6 matcher (requires at least two colons, valid hex groups)
IPV6_RE = re.compile(
    r"(?<![0-9A-Fa-f:])(?:[0-9A-Fa-f]{1,4}:){2,7}[0-9A-Fa-f]{0,4}(?![0-9A-Fa-f:])"
    r"|(?<![0-9A-Fa-f:])::(?:[0-9A-Fa-f]{1,4}:){0,5}[0-9A-Fa-f]{1,4}(?![0-9A-Fa-f:])"
)

# URL with literal IPv4 host (plain or percent-encoded //)
URL_IPV4_RE = re.compile(
    r"(https?(?:://|%3A%2F%2F))((?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d))(?![0-9.])",
    re.IGNORECASE,
)

# Fast C-level pre-filter: URL/query can only be modified by sanitize_url_or_target
# if this regex matches.
FAST_URL_NEEDS_SANITIZE_RE = re.compile(
    r"(?:/auth|/oauth|accounts\.google\.com|github\.com/login|"
    r"token|key|secret|pass|auth|cookie|session|sig|"
    r"(?:://|%3a%2f%2f)\d{1,3}\.)",
    re.IGNORECASE,
)

# Public crawler addresses allowed in `From` header
BENIGN_FROM_RE = re.compile(
    r"(?:googlebot|bingbot|gptbot|applebot|yandexbot|duckduckbot)",
    re.IGNORECASE,
)

EMAIL_RE = re.compile(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}")

# Config secret patterns (defensive catch-all for any config file)
CONFIG_SECRET_LINE_RE = re.compile(
    r"^(\s*(?:[\"']?(?:password|passwd|secret|api[_-]?key|umls[_-]?key|vsac[_-]?key|"
    r"client[_-]?secret|webhook[_-]?secret|private[_-]?key|token|auth[_-]?token|"
    r"db[_-]?pass(?:word)?)[\"']?)\s*[:=]\s*)(.+?)(\s*[,;]?\s*)$",
    re.IGNORECASE,
)

STALL_NAME_RE = re.compile(
    r"^stall-([^-]+)-(\d{4}-\d{2}-\d{2})T(\d{2})-(\d{2})-(\d{2})-(\d{3})Z\.txt$"
)


def _json_loads(raw: bytes | str):
    if orjson is not None:
        return orjson.loads(raw)
    if isinstance(raw, bytes):
        raw = raw.decode("utf-8")
    return json.loads(raw)


def _json_dumps(obj) -> str:
    if orjson is not None:
        return orjson.dumps(obj).decode("utf-8")
    return json.dumps(obj, separators=(",", ":"), ensure_ascii=False)


def parse_server_ips(raw_values: list[str] | None) -> set[str]:
    ips: set[str] = set()
    for item in raw_values or []:
        for part in item.split(","):
            s = part.strip()
            if not s:
                continue
            ips.add(str(ipaddress.ip_address(s)))
    return ips


# ---------------------------------------------------------------------------
# Ephemeral Salted Tokenizer
# ---------------------------------------------------------------------------


class Sanitizer:
    """In-memory ephemeral salted HMAC tokenizer and sanitizer."""

    def __init__(self, *, server_ips: set[str] | None = None) -> None:
        # Ephemeral 32-byte random salt — NEVER logged or written to disk.
        self._salt = secrets.token_bytes(32)
        self._server_ips: set[str] = set(server_ips or ())
        self._cache: dict[tuple[str, str], str] = {}
        self.stats = {
            "unique_client_ips": 0,
            "redacted_header_occurrences": 0,
            "tokenized_ip_header_occurrences": 0,
            "sanitized_query_occurrences": 0,
            "redacted_auth_bodies": 0,
            "redacted_auth_log_lines": 0,
            "redacted_email_log_lines": 0,
            "redacted_config_lines": 0,
            "tokenized_config_ips": 0,
        }
        self._seen_ips: set[str] = set()

    def token(self, namespace: str, value: str, prefix: str) -> str:
        key = (namespace, value)
        hit = self._cache.get(key)
        if hit is not None:
            return hit
        digest = hmac.new(
            self._salt, f"{namespace}\0{value}".encode("utf-8"), hashlib.sha256
        ).hexdigest()[:12]
        out = f"{prefix}_{digest}"
        self._cache[key] = out
        return out

    def tokenize_ip(self, raw: str, *, allow_server_marker: bool = True) -> str:
        s = raw.strip()
        if not s:
            return s
        # Handle optional bracketed IPv6 or host:port
        port = ""
        bare = s
        if bare.startswith("["):
            end = bare.find("]")
            if end != -1:
                port = bare[end + 1 :]
                bare = bare[1:end]
        elif bare.count(":") == 1 and "." in bare:
            bare, p = bare.split(":", 1)
            if p.isdigit():
                port = ":" + p

        try:
            addr = ipaddress.ip_address(bare)
        except ValueError:
            return raw

        norm = str(addr)
        if norm in PRESERVED_IPS or addr.is_loopback or addr.is_unspecified:
            return raw
        if allow_server_marker and norm in self._server_ips:
            return f"<tx-server-ip>{port}"

        self._seen_ips.add(norm)
        self.stats["unique_client_ips"] = len(self._seen_ips)
        return f"{self.token('ip', norm, 'ip')}{port}"

    def replace_ips_in_text(
        self, text: str, *, allow_server_marker: bool = True, skip_oids: bool = True
    ) -> str:
        def repl_v4(m: re.Match[str]) -> str:
            start = m.start()
            val = m.group(0)
            if skip_oids:
                prefix = text[max(0, start - 10) : start].lower()
                if "oid:" in prefix or prefix.endswith("oid/") or prefix.endswith("oid="):
                    return val
            return self.tokenize_ip(val, allow_server_marker=allow_server_marker)

        out = IPV4_RE.sub(repl_v4, text)
        if ":" in out:

            def repl_v6(m: re.Match[str]) -> str:
                val = m.group(0)
                try:
                    ipaddress.ip_address(val)
                except ValueError:
                    return val
                return self.tokenize_ip(val, allow_server_marker=allow_server_marker)

            out = IPV6_RE.sub(repl_v6, out)
        return out

    def sanitize_host(self, host: str | None) -> str | None:
        if not host:
            return host
        # Check if host (or host:port) is an IP literal
        bare = host
        port = ""
        if bare.startswith("["):
            end = bare.find("]")
            if end != -1:
                port = bare[end + 1 :]
                bare = bare[1:end]
        elif bare.count(":") == 1 and "." in bare:
            b, p = bare.split(":", 1)
            if p.isdigit():
                bare, port = b, ":" + p
        try:
            ipaddress.ip_address(bare)
            return self.tokenize_ip(bare, allow_server_marker=True) + port
        except ValueError:
            return host

    def sanitize_query(self, path: str, query: str | None) -> str | None:
        if query is None or query == "":
            return None
        is_auth = bool(AUTH_PATH_RE.match(path or ""))
        pairs = parse_qsl(query, keep_blank_values=True)
        if not pairs:
            # Raw malformed query without k=v structure
            if is_auth:
                self.stats["sanitized_query_occurrences"] += 1
                return self.token("qval", query, "redacted_tok")
            return self._sanitize_url_embedded_ips(query)

        changed = False
        new_pairs: list[tuple[str, str]] = []
        for k, v in pairs:
            kl = k.lower()
            if is_auth:
                if kl == "return":
                    nv = self.sanitize_url_or_target(v)
                else:
                    nv = self.token("qval", f"{kl}={v}", "redacted_tok") if v else v
                if nv != v:
                    changed = True
                new_pairs.append((k, nv))
                continue

            if kl not in BENIGN_QUERY_PARAMS and SENSITIVE_QPARAM_RE.search(kl):
                nv = self.token("qval", f"{kl}={v}", "redacted_tok") if v else v
                if nv != v:
                    changed = True
                new_pairs.append((k, nv))
            else:
                nv = self._sanitize_url_embedded_ips(v)
                if nv != v:
                    changed = True
                new_pairs.append((k, nv))

        if not changed:
            return query
        self.stats["sanitized_query_occurrences"] += 1
        return urlencode(new_pairs, doseq=True)

    def _sanitize_url_embedded_ips(self, s: str) -> str:
        if "://" not in s and "%3A%2F%2F" not in s and "%3a%2f%2f" not in s:
            return s

        def repl(m: re.Match[str]) -> str:
            scheme_sep, ip = m.group(1), m.group(2)
            return scheme_sep + self.tokenize_ip(ip, allow_server_marker=True)

        return URL_IPV4_RE.sub(repl, s)

    def sanitize_url_or_target(self, target: str) -> str:
        if not target:
            return target
        # Handle full URL (e.g. Location / Referer / Origin), bare IPv4 host[:port][/...], or relative target
        target = self._sanitize_url_embedded_ips(target)
        m_bare = re.match(r"^(\d{1,3}(?:\.\d{1,3}){3})(?=$|[:/?#])", target)
        if m_bare:
            tok = self.tokenize_ip(m_bare.group(1), allow_server_marker=True)
            if tok != m_bare.group(1):
                target = tok + target[m_bare.end(1) :]
        for sip in self._server_ips:
            if sip in target:
                target = target.replace(sip, "<tx-server-ip>")
        qi = target.find("?")
        if qi == -1:
            return target
        base = target[:qi]
        q = target[qi + 1 :]
        if not q:
            return base
        # Extract path portion for auth check
        path_for_check = base
        if "://" in base:
            idx = base.find("/", base.find("://") + 3)
            path_for_check = base[idx:] if idx != -1 else "/"
        # For OAuth redirects on Location (e.g. github.com/login/oauth/authorize or accounts.google.com)
        if any(
            tok in base.lower()
            for tok in ("/oauth", "/auth/", "accounts.google.com", "github.com/login")
        ):
            path_for_check = "/auth/redirect"
        sq = self.sanitize_query(path_for_check, q)
        return f"{base}?{sq}" if sq else base

    def sanitize_headers(
        self, headers: list[list[str]] | None, *, is_response: bool = False
    ) -> list[list[str]]:
        if not headers:
            return []
        out: list[list[str]] = []
        for pair in headers:
            if not isinstance(pair, list) or len(pair) != 2:
                continue
            name, val = str(pair[0]), str(pair[1])
            nl = name.lower()

            if nl in BENIGN_HEADERS:
                for sip in self._server_ips:
                    if sip in val:
                        val = val.replace(sip, "<tx-server-ip>")
                out.append([name, val])
                continue

            if nl == "host":
                out.append([name, self.sanitize_host(val) or val])
                continue

            if nl in ("referer", "location", "origin"):
                out.append([name, self.sanitize_url_or_target(val)])
                continue

            if nl == "from":
                if not BENIGN_FROM_RE.search(val):
                    self.stats["redacted_header_occurrences"] += 1
                    out.append([name, self.token("hdr:" + nl, val, "redacted_tok")])
                else:
                    for sip in self._server_ips:
                        if sip in val:
                            val = val.replace(sip, "<tx-server-ip>")
                    out.append([name, val])
                continue

            if nl in IP_HEADERS:
                new_val = self.replace_ips_in_text(
                    val, allow_server_marker=True, skip_oids=False
                )
                if new_val != val:
                    self.stats["tokenized_ip_header_occurrences"] += 1
                out.append([name, new_val])
                continue

            if nl in SENSITIVE_HEADERS or SENSITIVE_HEADER_RE.search(nl):
                self.stats["redacted_header_occurrences"] += 1
                out.append([name, self.token("hdr:" + nl, val, "redacted_tok")])
                continue

            # For any other header, still scrub raw Bearer/Basic credentials if somehow present
            if val.startswith("Bearer ") or val.startswith("Basic "):
                self.stats["redacted_header_occurrences"] += 1
                out.append([name, self.token("hdr:" + nl, val, "redacted_tok")])
                continue

            for sip in self._server_ips:
                if sip in val:
                    val = val.replace(sip, "<tx-server-ip>")

            out.append([name, val])
        return out

    def sanitize_nginx_access_line(self, line: str) -> str:
        # Format: <ip> - <remote_user> [<time>] "<method> <target> <proto>" <st> <bytes> "<ref>" "<ua>" <rid> rl=...
        sp1 = line.find(" ")
        if sp1 == -1:
            return line
        ip_tok = self.tokenize_ip(line[:sp1], allow_server_marker=True)
        rest = line[sp1:]

        # Check remote_user: " - <user> ["
        if rest.startswith(" - "):
            lb = rest.find(" [", 3)
            if lb != -1:
                user = rest[3:lb]
                if user != "-":
                    user_tok = self.token("user", user, "user")
                    rest = f" - {user_tok}{rest[lb:]}"

        # Sanitize quoted request target and referer only if fast pre-filter triggers
        if FAST_URL_NEEDS_SANITIZE_RE.search(rest):
            q1 = rest.find('"')
            if q1 != -1:
                q2 = rest.find('"', q1 + 1)
                if q2 != -1:
                    req_str = rest[q1 + 1 : q2]
                    parts = req_str.split(" ")
                    if len(parts) >= 2:
                        new_tgt = self.sanitize_url_or_target(parts[1])
                        if new_tgt != parts[1]:
                            parts[1] = new_tgt
                            rest = rest[: q1 + 1] + " ".join(parts) + rest[q2:]
                            q2 = q1 + 1 + len(" ".join(parts))
                    # Second quoted string (Referer)
                    q3 = rest.find('"', q2 + 1)
                    if q3 != -1:
                        q4 = rest.find('"', q3 + 1)
                        if q4 != -1:
                            ref = rest[q3 + 1 : q4]
                            if ref != "-":
                                new_ref = self.sanitize_url_or_target(ref)
                                if new_ref != ref:
                                    rest = rest[: q3 + 1] + new_ref + rest[q4:]

        for sip in self._server_ips:
            if sip in rest:
                rest = rest.replace(sip, "<tx-server-ip>")

        return ip_tok + rest

    def sanitize_nginx_error_line(self, line: str) -> str:
        # Tokenize client: <ip>, host: "<ip>", and any remaining standalone IPs
        out = self.replace_ips_in_text(line, allow_server_marker=True, skip_oids=True)
        if "?" in out or "/auth" in out:
            m = re.search(r'request: "([A-Z]+ )([^" ]+)( [^"]+)?"', out)
            if m:
                new_tgt = self.sanitize_url_or_target(m.group(2))
                if new_tgt != m.group(2):
                    out = out[: m.start(2)] + new_tgt + out[m.end(2) :]
        return out

    def sanitize_server_log_line(self, line: str) -> str:
        # Fast path for standard {tx} lines without any potentially sensitive URL content
        if "info    {tx}: [" in line:
            if not FAST_URL_NEEDS_SANITIZE_RE.search(line):
                return line
            colon_slash = line.find(": /")
            if colon_slash != -1:
                url_start = colon_slash + 2
                url_end = line.find(" ", url_start)
                if url_end == -1:
                    url_end = len(line)
                orig_url = line[url_start:url_end]
                new_url = self.sanitize_url_or_target(orig_url)
                if new_url != orig_url:
                    return line[:url_start] + new_url + line[url_end:]
            return line

        # {email} lines -> redact email addresses
        if "{email}:" in line:
            new_line = EMAIL_RE.sub("<REDACTED_EMAIL>", line)
            if new_line != line:
                self.stats["redacted_email_log_lines"] += 1
            return new_line

        # {auth} lines -> tokenize usernames, numeric provider IDs, and client IPs
        if "{auth}:" in line:
            self.stats["redacted_auth_log_lines"] += 1
            out = line
            out = re.sub(
                r"(account ')([^']+)(')",
                lambda m: m.group(1) + self.token("user", m.group(2), "user") + m.group(3),
                out,
            )
            out = re.sub(
                r"(Auth: ')([^']+)(')",
                lambda m: m.group(1) + self.token("user", m.group(2), "user") + m.group(3),
                out,
            )
            out = re.sub(
                r"(GitHub login |Google login )([^\s(]+)( \(\d+\))?",
                lambda m: m.group(1)
                + self.token("user", m.group(2), "user")
                + (" (<REDACTED_ID>)" if m.group(3) else ""),
                out,
            )
            out = EMAIL_RE.sub("<REDACTED_EMAIL>", out)
            out = self.replace_ips_in_text(out, allow_server_marker=True, skip_oids=True)
            return out

        # All other non-{tx} lines (slow request, warn, error, startup, etc.)
        out = line
        if "?" in out or "/auth" in out:
            out = re.sub(
                r"\b(GET|POST|PUT|DELETE|HEAD|PATCH) (/[^\s]+)",
                lambda m: m.group(1) + " " + self.sanitize_url_or_target(m.group(2)),
                out,
            )
        if "." in out:
            out = self.replace_ips_in_text(out, allow_server_marker=True, skip_oids=True)
        return out

    def sanitize_config_text(self, rel_path: str, text: str) -> str:
        lines = text.splitlines(keepends=True)
        out_lines: list[str] = []
        in_private_key = False
        for line in lines:
            if "-----BEGIN" in line and "PRIVATE KEY" in line:
                in_private_key = True
                self.stats["redacted_config_lines"] += 1
                out_lines.append("<REDACTED_PRIVATE_KEY>\n")
                continue
            if in_private_key:
                if "-----END" in line and "PRIVATE KEY" in line:
                    in_private_key = False
                continue

            # Check secret assignment lines (skip comment lines)
            stripped = line.lstrip()
            if not stripped.startswith("#"):
                m = CONFIG_SECRET_LINE_RE.match(line.rstrip("\r\n"))
                if m:
                    val_part = m.group(2).strip().strip("\"'")
                    if val_part and val_part.lower() not in (
                        "off",
                        "on",
                        "true",
                        "false",
                        "null",
                        "none",
                    ):
                        self.stats["redacted_config_lines"] += 1
                        ending = "\n" if line.endswith("\n") else ""
                        out_lines.append(f"{m.group(1)}<REDACTED>{m.group(3)}{ending}")
                        continue

            # Tokenize client IPs in nginx config files (e.g. deny / geo blocks)
            if rel_path.endswith(".conf"):
                new_line = self.replace_ips_in_text(
                    line, allow_server_marker=True, skip_oids=True
                )
                if new_line != line:
                    self.stats["tokenized_config_ips"] += 1
                out_lines.append(new_line)
            else:
                out_lines.append(line)
        return "".join(out_lines)


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------


def parse_upstream_ms(raw: str | None) -> float | None:
    if not raw or raw == "-":
        return None
    total = 0.0
    found = False
    for part in raw.split(","):
        p = part.strip()
        if not p or p == "-":
            continue
        try:
            total += float(p) * 1000.0
            found = True
        except ValueError:
            continue
    return round(total, 3) if found else None


def parse_int_or_none(raw) -> int | None:
    if raw is None or raw == "" or raw == "-":
        return None
    if isinstance(raw, int):
        return raw
    s = str(raw).strip()
    if "," in s:
        # nginx multi-upstream values like "0, 1234" -> take last valid int
        parts = [p.strip() for p in s.split(",") if p.strip() and p.strip() != "-"]
        if not parts:
            return None
        s = parts[-1]
    try:
        return int(s)
    except ValueError:
        return None


def fmt_utc_ms(epoch_sec: float) -> str:
    dt = datetime.fromtimestamp(epoch_sec, tz=timezone.utc)
    return dt.strftime("%Y-%m-%dT%H:%M:%S.") + f"{dt.microsecond // 1000:03d}Z"


def detect_capture_start_date(source_dir: Path) -> str | None:
    cap_files = sorted((source_dir / "capture").glob("capture-*.jsonl"))
    if not cap_files:
        return None
    with cap_files[0].open("rb") as f:
        for line in f:
            if line.strip():
                rec = _json_loads(line)
                msec_val = float(rec["msec"])
                dur_ms = rec.get("duration_ms")
                start_epoch = msec_val - (int(dur_ms) if dur_ms is not None else 0) / 1000.0
                return datetime.fromtimestamp(start_epoch, tz=timezone.utc).strftime("%Y-%m-%d")
    return None


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(1024 * 1024):
            h.update(chunk)
    return h.hexdigest()


# ---------------------------------------------------------------------------
# SQLite Builder
# ---------------------------------------------------------------------------

SCHEMA_SQL = """
PRAGMA page_size = 4096;
PRAGMA journal_mode = DELETE;
PRAGMA synchronous = OFF;
PRAGMA temp_store = MEMORY;
PRAGMA cache_size = -131072;

CREATE TABLE capture_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE bodies (
    sha256      TEXT PRIMARY KEY,
    raw_bytes   INTEGER NOT NULL,
    compression TEXT NOT NULL,
    data        BLOB NOT NULL
);

CREATE TABLE requests (
    seq                    INTEGER PRIMARY KEY,
    id                     TEXT NOT NULL UNIQUE,
    segment                INTEGER NOT NULL,
    ts_start               TEXT NOT NULL,
    ts_end                 TEXT NOT NULL,
    msec                   REAL NOT NULL,
    duration_ms            INTEGER,
    upstream_response_ms   REAL,
    scheme                 TEXT NOT NULL,
    host                   TEXT,
    release                TEXT,
    method                 TEXT NOT NULL,
    path                   TEXT,
    query                  TEXT,
    protocol               TEXT,
    status                 INTEGER NOT NULL,
    upstream_status        TEXT,
    req_content_type       TEXT,
    resp_content_type      TEXT,
    req_bytes              INTEGER,
    resp_bytes             INTEGER,
    upstream_resp_bytes    INTEGER,
    req_body_bytes         INTEGER,
    req_body_sha256        TEXT,
    req_body_truncated     INTEGER NOT NULL DEFAULT 0,
    req_body_redacted      INTEGER NOT NULL DEFAULT 0,
    resp_body_sha256       TEXT,
    resp_body_truncated    INTEGER NOT NULL DEFAULT 0,
    cache_id               TEXT,
    req_cache_id           TEXT,
    resp_cache_id          TEXT,
    fhirsmith_req_id       TEXT,
    client_ip_tok          TEXT NOT NULL,
    connection             INTEGER,
    connection_requests    INTEGER,
    user_agent             TEXT,
    req_headers_json       TEXT NOT NULL,
    resp_headers_json      TEXT NOT NULL
);

CREATE TABLE stalls (
    filename TEXT PRIMARY KEY,
    worker   TEXT,
    ts_utc   TEXT,
    bytes    INTEGER NOT NULL,
    content  TEXT NOT NULL
);
"""

INDEXES_SQL = """
CREATE INDEX idx_requests_ts_start         ON requests(ts_start);
CREATE INDEX idx_requests_release_path     ON requests(release, path);
CREATE INDEX idx_requests_status           ON requests(status);
CREATE INDEX idx_requests_cache_id         ON requests(cache_id) WHERE cache_id IS NOT NULL;
CREATE INDEX idx_requests_client_ip_tok    ON requests(client_ip_tok);
CREATE INDEX idx_requests_req_body_sha256  ON requests(req_body_sha256) WHERE req_body_sha256 IS NOT NULL;
CREATE INDEX idx_requests_resp_body_sha256 ON requests(resp_body_sha256) WHERE resp_body_sha256 IS NOT NULL;
"""


def build_sqlite(
    source_dir: Path,
    db_path: Path,
    sanitizer: Sanitizer,
    *,
    max_segments: int | None = None,
) -> dict:
    t0 = time.monotonic()
    cap_dir = source_dir / "capture"
    cap_files = sorted(cap_dir.glob("capture-*.jsonl"))
    idx_files = sorted(cap_dir.glob("bodies-index-*.jsonl"))
    if max_segments is not None:
        cap_files = cap_files[:max_segments]
        idx_files = idx_files[:max_segments]

    if not cap_files:
        raise FileNotFoundError(f"No capture-*.jsonl files found in {cap_dir}")

    print(
        f"[sqlite] Loading body index from {len(idx_files)} files...", flush=True
    )
    body_index: dict[str, tuple[str, int]] = {}
    for p in idx_files:
        with p.open("rb") as f:
            for line in f:
                if not line.strip():
                    continue
                rec = _json_loads(line)
                body_index[rec["request_id"]] = (
                    rec["body_sha256"],
                    int(rec["body_bytes"]),
                )
    print(
        f"[sqlite] Indexed {len(body_index):,} body references in {time.monotonic()-t0:.1f}s",
        flush=True,
    )

    if db_path.exists():
        db_path.unlink()

    conn = sqlite3.connect(str(db_path))
    conn.executescript(SCHEMA_SQL)

    insert_req_sql = """
        INSERT INTO requests (
            seq, id, segment, ts_start, ts_end, msec, duration_ms, upstream_response_ms,
            scheme, host, release, method, path, query, protocol,
            status, upstream_status, req_content_type, resp_content_type,
            req_bytes, resp_bytes, upstream_resp_bytes,
            req_body_bytes, req_body_sha256, req_body_truncated, req_body_redacted,
            resp_body_sha256, resp_body_truncated,
            cache_id, req_cache_id, resp_cache_id, fhirsmith_req_id,
            client_ip_tok, connection, connection_requests, user_agent,
            req_headers_json, resp_headers_json
        ) VALUES (
            ?, ?, ?, ?, ?, ?, ?, ?,
            ?, ?, ?, ?, ?, ?, ?,
            ?, ?, ?, ?,
            ?, ?, ?,
            ?, ?, 0, ?,
            NULL, 0,
            ?, ?, ?, ?,
            ?, ?, ?, ?,
            ?, ?
        )
    """

    needed_shas: dict[str, int] = {}
    seq = 0
    min_ts_start: str | None = None
    max_ts_end: str | None = None
    min_ts_end: str | None = None
    first_seg = int(cap_files[0].stem.split("-")[-1])
    last_seg = int(cap_files[-1].stem.split("-")[-1])
    missing_body_refs = 0
    batch: list[tuple] = []
    BATCH_SIZE = 20_000

    print(
        f"[sqlite] Ingesting {len(cap_files)} capture segments ({first_seg}..{last_seg})...",
        flush=True,
    )
    t_req = time.monotonic()
    for seg_idx, p in enumerate(cap_files, 1):
        seg_num = int(p.stem.split("-")[-1])
        with p.open("rb") as f:
            for line in f:
                if not line.strip():
                    continue
                rec = _json_loads(line)
                seq += 1

                req_id = rec["request_id"]
                msec_val = float(rec["msec"])
                dur_ms = rec.get("duration_ms")
                if dur_ms is not None:
                    dur_ms = int(dur_ms)
                ts_end = fmt_utc_ms(msec_val)
                ts_start = fmt_utc_ms(msec_val - (dur_ms or 0) / 1000.0)

                if min_ts_start is None or ts_start < min_ts_start:
                    min_ts_start = ts_start
                if min_ts_end is None or ts_end < min_ts_end:
                    min_ts_end = ts_end
                if max_ts_end is None or ts_end > max_ts_end:
                    max_ts_end = ts_end

                target = rec.get("target")
                if target is None:
                    path = None
                    query = None
                else:
                    qi = target.find("?")
                    if qi == -1:
                        path = target
                        query = None
                    else:
                        path = target[:qi]
                        query = sanitizer.sanitize_query(path, target[qi + 1 :])

                rel_m = RELEASE_RE.match(path) if path else None
                release = rel_m.group(1).lower() if rel_m else None

                # Sanitize headers
                s_req_hdrs = sanitizer.sanitize_headers(
                    rec.get("request_headers"), is_response=False
                )
                s_resp_hdrs = sanitizer.sanitize_headers(
                    rec.get("response_headers"), is_response=True
                )

                req_ct = None
                req_cid = None
                user_agent = None
                for h, v in s_req_hdrs:
                    hl = h.lower()
                    if hl == "content-type" and req_ct is None:
                        req_ct = v
                    elif hl == "x-cache-id" and req_cid is None:
                        req_cid = v
                    elif hl == "user-agent" and user_agent is None:
                        user_agent = v

                resp_cid = None
                fs_req_id = None
                for h, v in s_resp_hdrs:
                    hl = h.lower()
                    if hl == "x-cache-id" and resp_cid is None:
                        resp_cid = v
                    elif hl == "x-request-id" and fs_req_id is None:
                        fs_req_id = v

                cache_id = req_cid or resp_cid
                client_ip_tok = sanitizer.tokenize_ip(
                    rec.get("source_ip") or "", allow_server_marker=True
                )
                host = sanitizer.sanitize_host(rec.get("host"))

                # Body handling: omit request bodies for auth/login/token endpoints
                req_body_sha = None
                req_body_bytes = None
                req_body_redacted = 0
                if rec.get("request_body_file"):
                    if path and SENSITIVE_BODY_PATH_RE.search(path):
                        req_body_redacted = 1
                        sanitizer.stats["redacted_auth_bodies"] += 1
                    else:
                        binfo = body_index.get(req_id)
                        if binfo is None:
                            missing_body_refs += 1
                        else:
                            req_body_sha, req_body_bytes = binfo
                            needed_shas[req_body_sha] = req_body_bytes

                batch.append(
                    (
                        seq,
                        req_id,
                        seg_num,
                        ts_start,
                        ts_end,
                        msec_val,
                        dur_ms,
                        parse_upstream_ms(rec.get("upstream_response_time")),
                        rec.get("scheme") or "",
                        host,
                        release,
                        rec.get("method") or "",
                        path,
                        query,
                        rec.get("protocol"),
                        int(rec["status"]),
                        rec.get("upstream_status"),
                        req_ct,
                        rec.get("sent_http_content_type"),
                        parse_int_or_none(rec.get("request_length")),
                        parse_int_or_none(rec.get("bytes_sent")),
                        parse_int_or_none(rec.get("upstream_response_length")),
                        req_body_bytes,
                        req_body_sha,
                        req_body_redacted,
                        cache_id,
                        req_cid,
                        resp_cid,
                        fs_req_id,
                        client_ip_tok,
                        parse_int_or_none(rec.get("connection")),
                        parse_int_or_none(rec.get("connection_requests")),
                        user_agent,
                        _json_dumps(s_req_hdrs),
                        _json_dumps(s_resp_hdrs),
                    )
                )
                if len(batch) >= BATCH_SIZE:
                    conn.executemany(insert_req_sql, batch)
                    conn.commit()
                    batch.clear()

        if seg_idx % 50 == 0 or seg_idx == len(cap_files):
            print(
                f"[sqlite]   {seg_idx}/{len(cap_files)} segments ({seq:,} rows, "
                f"{len(needed_shas):,} unique bodies) [{time.monotonic()-t_req:.1f}s]",
                flush=True,
            )

    if batch:
        conn.executemany(insert_req_sql, batch)
        conn.commit()
        batch.clear()

    if missing_body_refs:
        raise RuntimeError(
            f"Found {missing_body_refs} requests with request_body_file missing from bodies-index!"
        )

    # Free body_index before loading bodies
    body_index.clear()

    # Load and recompress deduplicated bodies using ThreadPoolExecutor (zlib releases GIL)
    bodies_dir = cap_dir / "bodies"
    shas_sorted = sorted(needed_shas.keys())
    print(
        f"[sqlite] Loading & zlib-compressing {len(shas_sorted):,} unique bodies...",
        flush=True,
    )
    t_body = time.monotonic()

    def load_one_body(sha: str) -> tuple[str, int, str, bytes]:
        expected_len = needed_shas[sha]
        gz_path = bodies_dir / f"{sha}.gz"
        raw = gzip.decompress(gz_path.read_bytes())
        if len(raw) != expected_len:
            raise ValueError(
                f"Body length mismatch for {sha}: got {len(raw)}, expected {expected_len}"
            )
        actual_sha = hashlib.sha256(raw).hexdigest()
        if actual_sha != sha:
            raise ValueError(f"Body SHA-256 mismatch for {sha}: got {actual_sha}")
        z = zlib.compress(raw, level=6)
        if len(z) < len(raw):
            return (sha, len(raw), "zlib", z)
        return (sha, len(raw), "none", raw)

    total_raw_body_bytes = 0
    total_stored_body_bytes = 0
    zlib_count = 0
    none_count = 0
    body_batch: list[tuple] = []

    with ThreadPoolExecutor(max_workers=min(8, os.cpu_count() or 4)) as pool:
        for i, row in enumerate(pool.map(load_one_body, shas_sorted, chunksize=64), 1):
            total_raw_body_bytes += row[1]
            total_stored_body_bytes += len(row[3])
            if row[2] == "zlib":
                zlib_count += 1
            else:
                none_count += 1
            body_batch.append(row)
            if len(body_batch) >= 2000:
                conn.executemany(
                    "INSERT INTO bodies (sha256, raw_bytes, compression, data) VALUES (?, ?, ?, ?)",
                    body_batch,
                )
                conn.commit()
                body_batch.clear()
            if i % 50_000 == 0 or i == len(shas_sorted):
                print(
                    f"[sqlite]   {i:,}/{len(shas_sorted):,} bodies "
                    f"({total_raw_body_bytes/1e9:.2f} GB raw -> {total_stored_body_bytes/1e9:.2f} GB stored) "
                    f"[{time.monotonic()-t_body:.1f}s]",
                    flush=True,
                )

    if body_batch:
        conn.executemany(
            "INSERT INTO bodies (sha256, raw_bytes, compression, data) VALUES (?, ?, ?, ?)",
            body_batch,
        )
        conn.commit()
        body_batch.clear()

    # Load stall dumps into stalls table
    fs_dir = source_dir / "fhirsmith"
    stall_files = sorted(fs_dir.glob("stall-*.txt")) if fs_dir.is_dir() else []
    print(f"[sqlite] Loading {len(stall_files)} stall dumps...", flush=True)
    for sf in stall_files:
        content = sf.read_text(encoding="utf-8", errors="replace")
        content = sanitizer.replace_ips_in_text(
            content, allow_server_marker=True, skip_oids=True
        )
        m = STALL_NAME_RE.match(sf.name)
        worker = m.group(1) if m else None
        ts_utc = (
            f"{m.group(2)}T{m.group(3)}:{m.group(4)}:{m.group(5)}.{m.group(6)}Z"
            if m
            else None
        )
        conn.execute(
            "INSERT INTO stalls (filename, worker, ts_utc, bytes, content) VALUES (?, ?, ?, ?, ?)",
            (sf.name, worker, ts_utc, len(content.encode("utf-8")), content),
        )
    conn.commit()

    # Populate capture_meta
    meta_rows = [
        ("capture_start_utc", min_ts_start or ""),
        ("capture_first_logged_utc", min_ts_end or ""),
        ("capture_end_utc", max_ts_end or ""),
        ("segment_first", f"capture-{first_seg:08d}.jsonl"),
        ("segment_last", f"capture-{last_seg:08d}.jsonl"),
        ("segment_count", str(len(cap_files))),
        ("request_count", str(seq)),
        ("unique_body_count", str(len(shas_sorted))),
        ("unique_body_raw_bytes", str(total_raw_body_bytes)),
        ("unique_body_stored_bytes", str(total_stored_body_bytes)),
        ("stall_count", str(len(stall_files))),
        ("response_bodies_captured", "false"),
        ("request_body_max_bytes", str(30 * 1024 * 1024)),
        (
            "sanitization_note",
            "Client IPs tokenized as ip_<12hex>, sensitive headers/query params as redacted_tok_<12hex>, "
            "auth/login/token request bodies omitted (req_body_redacted=1), using a single ephemeral "
            "32-byte random HMAC-SHA256 salt discarded after packaging.",
        ),
    ]
    conn.executemany(
        "INSERT INTO capture_meta (key, value) VALUES (?, ?)", meta_rows
    )
    conn.commit()

    print("[sqlite] Creating indexes...", flush=True)
    t_idx = time.monotonic()
    conn.executescript(INDEXES_SQL)
    conn.commit()
    print(f"[sqlite] Indexes created in {time.monotonic()-t_idx:.1f}s", flush=True)

    print("[sqlite] Running VACUUM & ANALYZE...", flush=True)
    t_vac = time.monotonic()
    conn.execute("PRAGMA synchronous = NORMAL;")
    conn.execute("VACUUM;")
    conn.execute("ANALYZE;")
    conn.execute("PRAGMA journal_mode = DELETE;")
    conn.commit()
    ic = conn.execute("PRAGMA integrity_check;").fetchall()
    if ic != [("ok",)]:
        raise RuntimeError(f"SQLite integrity_check failed: {ic}")

    # Verify zero dangling body references
    missing_fk = conn.execute(
        """
        SELECT COUNT(*) FROM requests r
        LEFT JOIN bodies b ON r.req_body_sha256 = b.sha256
        WHERE r.req_body_sha256 IS NOT NULL AND b.sha256 IS NULL
        """
    ).fetchone()[0]
    if missing_fk != 0:
        raise RuntimeError(f"Found {missing_fk} requests with missing bodies row!")

    conn.close()
    print(
        f"[sqlite] Finalized {db_path.name} ({db_path.stat().st_size/1e9:.2f} GB) in "
        f"{time.monotonic()-t_vac:.1f}s (total {time.monotonic()-t0:.1f}s)",
        flush=True,
    )

    return {
        "capture_start_utc": min_ts_start,
        "capture_first_logged_utc": min_ts_end,
        "capture_end_utc": max_ts_end,
        "segment_first": f"capture-{first_seg:08d}.jsonl",
        "segment_last": f"capture-{last_seg:08d}.jsonl",
        "segment_count": len(cap_files),
        "request_count": seq,
        "unique_body_count": len(shas_sorted),
        "unique_body_raw_bytes": total_raw_body_bytes,
        "unique_body_stored_bytes": total_stored_body_bytes,
        "zlib_bodies": zlib_count,
        "raw_bodies": none_count,
        "stall_count": len(stall_files),
        "sqlite_bytes": db_path.stat().st_size,
    }


# ---------------------------------------------------------------------------
# Companion Logs & Configs Sanitizer
# ---------------------------------------------------------------------------


def copy_and_sanitize_logs(
    source_dir: Path, root_dir: Path, sanitizer: Sanitizer
) -> list[str]:
    logs_dir = root_dir / "logs"
    nginx_out = logs_dir / "nginx"
    stalls_out = logs_dir / "stalls"
    nginx_out.mkdir(parents=True, exist_ok=True)
    stalls_out.mkdir(parents=True, exist_ok=True)

    written: list[str] = []
    fs_dir = source_dir / "fhirsmith"

    if fs_dir.is_dir():
        # 1. FHIRsmith server-*.log
        for p in sorted(fs_dir.glob("server-*.log")):
            t0 = time.monotonic()
            dst = logs_dir / p.name
            print(f"[logs] Sanitizing {p.name}...", flush=True)
            with p.open("r", encoding="utf-8", errors="replace") as fin, dst.open(
                "w", encoding="utf-8"
            ) as fout:
                for line in fin:
                    fout.write(sanitizer.sanitize_server_log_line(line))
            written.append(f"logs/{p.name}")
            print(
                f"[logs]   wrote {p.name} ({dst.stat().st_size/1e6:.1f} MB) in {time.monotonic()-t0:.1f}s",
                flush=True,
            )

        # 2. fhirsmith_error.log & journal-*.log inside fhirsmith/
        plain_logs = [fs_dir / "fhirsmith_error.log", *sorted(fs_dir.glob("journal-*.log"))]
        seen_names: set[str] = set()
        for src in plain_logs:
            if not src.is_file() or src.name in seen_names:
                continue
            seen_names.add(src.name)
            dst = logs_dir / src.name
            print(f"[logs] Sanitizing {src.name}...", flush=True)
            with src.open("r", encoding="utf-8", errors="replace") as fin, dst.open(
                "w", encoding="utf-8"
            ) as fout:
                for line in fin:
                    fout.write(
                        sanitizer.replace_ips_in_text(
                            line, allow_server_marker=True, skip_oids=True
                        )
                    )
            written.append(f"logs/{src.name}")

        # 4. Stall dumps -> logs/stalls/*.txt
        for sf in sorted(fs_dir.glob("stall-*.txt")):
            dst = stalls_out / sf.name
            text = sf.read_text(encoding="utf-8", errors="replace")
            dst.write_text(
                sanitizer.replace_ips_in_text(
                    text, allow_server_marker=True, skip_oids=True
                ),
                encoding="utf-8",
            )
            written.append(f"logs/stalls/{sf.name}")

    # 3. journal-*.log in config/ (e.g. journal-tx-nginx-capture.log)
    cfg_dir = source_dir / "config"
    if cfg_dir.is_dir():
        for cand in sorted(cfg_dir.glob("journal-*.log")):
            if not cand.is_file():
                continue
            rel_dst = f"logs/{cand.name}"
            if rel_dst in written:
                continue
            dst = logs_dir / cand.name
            text = cand.read_text(encoding="utf-8", errors="replace")
            dst.write_text(
                sanitizer.replace_ips_in_text(
                    text, allow_server_marker=True, skip_oids=True
                ),
                encoding="utf-8",
            )
            written.append(rel_dst)

    # 5 & 6. nginx/access.log* and nginx/error.log* (handles logrotate .1 + active)
    nginx_src = source_dir / "nginx"
    if nginx_src.is_dir():
        for acc_src in sorted(nginx_src.glob("access.log*")):
            if not acc_src.is_file() or acc_src.suffix == ".gz":
                continue
            t0 = time.monotonic()
            dst = nginx_out / acc_src.name
            print(f"[logs] Sanitizing nginx/{acc_src.name}...", flush=True)
            with acc_src.open("r", encoding="utf-8", errors="replace") as fin, dst.open(
                "w", encoding="utf-8"
            ) as fout:
                for line in fin:
                    fout.write(sanitizer.sanitize_nginx_access_line(line))
            written.append(f"logs/nginx/{acc_src.name}")
            print(
                f"[logs]   wrote nginx/{acc_src.name} ({dst.stat().st_size/1e6:.1f} MB) in {time.monotonic()-t0:.1f}s",
                flush=True,
            )

        for err_src in sorted(nginx_src.glob("error.log*")):
            if not err_src.is_file() or err_src.suffix == ".gz":
                continue
            dst = nginx_out / err_src.name
            print(f"[logs] Sanitizing nginx/{err_src.name}...", flush=True)
            with err_src.open("r", encoding="utf-8", errors="replace") as fin, dst.open(
                "w", encoding="utf-8"
            ) as fout:
                for line in fin:
                    fout.write(sanitizer.sanitize_nginx_error_line(line))
            written.append(f"logs/nginx/{err_src.name}")

    return written


def copy_and_sanitize_configs(
    source_dir: Path, root_dir: Path, sanitizer: Sanitizer
) -> list[str]:
    cfg_src = source_dir / "config"
    cfg_out = root_dir / "config"
    cfg_out.mkdir(parents=True, exist_ok=True)
    written: list[str] = []

    if not cfg_src.exists():
        return written

    for dirpath, _dirnames, filenames in os.walk(cfg_src, followlinks=True):
        rel_dir = Path(dirpath).relative_to(cfg_src)
        for fname in sorted(filenames):
            if rel_dir == Path(".") and fname.startswith("journal-") and fname.endswith(".log"):
                continue
            src = Path(dirpath) / fname
            rel_path = (rel_dir / fname).as_posix()
            dst = cfg_out / rel_dir / fname
            dst.parent.mkdir(parents=True, exist_ok=True)
            text = src.read_text(encoding="utf-8", errors="replace")
            clean = sanitizer.sanitize_config_text(rel_path, text)
            dst.write_text(clean, encoding="utf-8")
            written.append(f"config/{rel_path}")

    print(f"[config] Sanitized {len(written)} config files", flush=True)
    return sorted(written)


# ---------------------------------------------------------------------------
# Neutral README Generator
# ---------------------------------------------------------------------------


def render_readme(
    info: dict,
    log_files: list[str],
    config_files: list[str],
    *,
    archive_name: str,
    db_name: str,
    service_name: str,
    host_label: str | None,
) -> str:
    sqlite_mb = info["sqlite_bytes"] / (1024 * 1024)
    raw_gb = info["unique_body_raw_bytes"] / 1e9
    stored_mb = info["unique_body_stored_bytes"] / (1024 * 1024)

    start_date = (info.get("capture_start_utc") or "")[:10]
    end_date = (info.get("capture_end_utc") or "")[:10]
    if start_date and end_date and start_date != end_date:
        date_span = f"{start_date} to {end_date} UTC"
    elif start_date:
        date_span = f"{start_date} UTC"
    else:
        date_span = "UTC"

    host_suffix = f" (`{host_label}`)" if host_label else ""
    clock_suffix = f" (`{host_label}`)" if host_label else ""

    non_stall_logs = [p for p in sorted(log_files) if not p.startswith("logs/stalls/")]
    log_bullets = (
        "\n".join(f"- `{p}`" for p in non_stall_logs)
        if non_stall_logs
        else "- _(no companion logs packaged)_"
    )
    stall_note = f"- `logs/stalls/*.txt` ({info['stall_count']} event-loop stall sample files, also indexed in the `stalls` SQLite table)"
    cfg_bullets = (
        "\n".join(f"- `{p}`" for p in sorted(config_files))
        if config_files
        else "- _(no host config files packaged)_"
    )

    server_logs = [p for p in sorted(log_files) if p.startswith("logs/server-")]
    server_logs_label = (
        " & ".join(f"`{p}`" for p in server_logs)
        if server_logs
        else "`logs/server-YYYY-MM-DD.log`"
    )

    nginx_access_logs = [p for p in sorted(log_files) if p.startswith("logs/nginx/access.log")]
    if len(nginx_access_logs) > 1:
        nginx_rot_note = (
            "Nginx rotated logs during the capture window, so the capture spans "
            "`logs/nginx/access.log.1` (older) into `logs/nginx/access.log` (newer), "
            "and similarly `logs/nginx/error.log.1` into `logs/nginx/error.log`. "
            "Together these logs cover a broader time range than the tap window."
        )
    else:
        nginx_rot_note = (
            "Note that `logs/nginx/access.log` and `logs/nginx/error.log` may cover "
            "a broader time range than the tap window."
        )

    return f"""# {service_name} 24-Hour Production Traffic Capture ({date_span})

This archive contains a sanitized, self-contained copy of the HTTP traffic capture and companion server logs from `{service_name}`{host_suffix}.

## Capture Window & Summary

| Metric | Value |
| --- | --- |
| Earliest request start (`MIN(ts_start)`) | `{info['capture_start_utc']}` |
| First logged completion (`MIN(ts_end)`) | `{info['capture_first_logged_utc']}` |
| Last logged completion (`MAX(ts_end)`) | `{info['capture_end_utc']}` |
| Capture segments ingested | `{info['segment_first']}` .. `{info['segment_last']}` ({info['segment_count']} segments) |
| Total captured HTTP requests | `{info['request_count']:,}` |
| Unique deduplicated request bodies | `{info['unique_body_count']:,}` ({raw_gb:.2f} GB uncompressed, {stored_mb:.1f} MiB stored in SQLite) |
| Event-loop stall dump files | `{info['stall_count']}` |
| SQLite database size | `{sqlite_mb:.1f} MiB` (`{db_name}`) |

### Capture Architecture

Traffic reached `{service_name}` through `nginx` (ports 80 and 443), which proxied FHIR requests over `http://127.0.0.1:3000` to `fhirsmith-cluster`.

During the capture window, `nginx` loaded `ngx_http_js_module` with `config/tx-capture-staging/capture.js` to emit one JSON record per completed HTTP request over a local Unix datagram socket (`/run/tx-nginx-capture.sock`) to `tx-nginx-capture.service` (`config/tx-capture-staging/capture-writer.py`). For requests with bodies, `nginx` buffered request payloads via `client_body_in_file_only on` (`client_max_body_size 30M`), and `capture-writer.py` hashed each body with SHA-256 and stored deduplicated payloads alongside rotating 10,000-record JSONL metadata segments.

In this archive, all capture JSONL segments, deduplicated request bodies, and stall dumps have been consolidated and indexed into a single portable SQLite database (`{db_name}`), alongside sanitized plain-text copies of the nginx, FHIRsmith, systemd journal, and stall logs and host configuration files.

## Archive Contents

- `README.md` — this documentation
- `MANIFEST.sha256` — SHA-256 checksums for every file in the archive (standard `sha256sum` format)
- `{db_name}` — single-file SQLite database (`journal_mode=DELETE`, `page_size=4096`, `VACUUM` + `ANALYZE` applied)

### Companion Logs (`logs/`)

{log_bullets}
{stall_note}

### Host & Capture Configuration (`config/`)

{cfg_bullets}

## SQLite Schema Reference (`{db_name}`)

### `capture_meta`

Key-value metadata describing the packaged dataset.

| Column | Type | Description |
| --- | --- | --- |
| `key` | `TEXT PRIMARY KEY` | Metadata key (`capture_start_utc`, `capture_end_utc`, `request_count`, etc.) |
| `value` | `TEXT NOT NULL` | String value |

### `requests`

One row per captured HTTP request, ordered by capture sequence (`seq`).

| Column | Type | Unit / Semantics |
| --- | --- | --- |
| `seq` | `INTEGER PRIMARY KEY` | 1-based arrival order across segments `1..{info['segment_count']}` |
| `id` | `TEXT NOT NULL UNIQUE` | Nginx `$request_id` (32-hex); matches the request ID field in `logs/nginx/access.log` |
| `segment` | `INTEGER NOT NULL` | Source capture segment number (`1..{info['segment_count']}`) |
| `ts_start` | `TEXT NOT NULL` | ISO-8601 UTC start timestamp (`ts_end - duration_ms`, millisecond precision) |
| `ts_end` | `TEXT NOT NULL` | ISO-8601 UTC completion timestamp (from nginx `$msec`, millisecond precision) |
| `msec` | `REAL NOT NULL` | Nginx `$msec` epoch seconds at request completion |
| `duration_ms` | `INTEGER` | Total nginx request duration (`round($request_time * 1000)`), milliseconds |
| `upstream_response_ms` | `REAL` | Parsed nginx `$upstream_response_time * 1000`, milliseconds (`NULL` when nginx answered directly) |
| `scheme` | `TEXT NOT NULL` | `'http'` or `'https'` |
| `host` | `TEXT` | Sanitized `Host` value (`{service_name}`, `<tx-server-ip>`, etc.) |
| `release` | `TEXT` | FHIR release prefix parsed from `path` (`'r2'`, `'r3'`, `'r4'`, `'r5'`, `'r6'`), or `NULL` |
| `method` | `TEXT NOT NULL` | HTTP method (`POST`, `GET`, `HEAD`, `PUT`, `OPTIONS`, or empty for malformed requests) |
| `path` | `TEXT` | Request URI path before `?` (`NULL` for malformed requests without URI) |
| `query` | `TEXT` | Sanitized query string after `?` (`NULL` when absent or empty) |
| `protocol` | `TEXT` | HTTP protocol version (e.g., `'HTTP/1.1'`) |
| `status` | `INTEGER NOT NULL` | HTTP status code returned by nginx |
| `upstream_status` | `TEXT` | Nginx `$upstream_status` (`NULL` when nginx answered without proxying) |
| `req_content_type` | `TEXT` | Request `Content-Type` header (`NULL` if absent) |
| `resp_content_type` | `TEXT` | Nginx `$sent_http_content_type` (`NULL` if absent) |
| `req_bytes` | `INTEGER` | Total request size in bytes (`$request_length`: request line + headers + body) |
| `resp_bytes` | `INTEGER` | Total wire response bytes sent by nginx (`$bytes_sent`: headers + wire body, after gzip if applied) |
| `upstream_resp_bytes` | `INTEGER` | Upstream response bytes from FHIRsmith (`$upstream_response_length`, `NULL` if direct) |
| `req_body_bytes` | `INTEGER` | Uncompressed request body size in bytes (`NULL` if no body captured or body redacted) |
| `req_body_sha256` | `TEXT` | SHA-256 hex digest referencing `bodies.sha256` (`NULL` if no body or redacted) |
| `req_body_truncated` | `INTEGER NOT NULL` | `0` (nginx enforces a 30 MiB hard limit; larger payloads receive HTTP `413` with no body stored) |
| `req_body_redacted` | `INTEGER NOT NULL` | `1` if request body was omitted because the path matched an auth/login/token endpoint, else `0` |
| `resp_body_sha256` | `TEXT` | Always `NULL` (response bodies are not captured by the nginx tap) |
| `resp_body_truncated` | `INTEGER NOT NULL` | Always `0` (response bodies are not captured) |
| `cache_id` | `TEXT` | `COALESCE(req_cache_id, resp_cache_id)` — groups all requests in a `$cache-control` session |
| `req_cache_id` | `TEXT` | Request `X-Cache-Id` header (`NULL` if absent) |
| `resp_cache_id` | `TEXT` | Response `X-Cache-Id` header (populated on `POST /r*/$cache-control?mode=start`) |
| `fhirsmith_req_id` | `TEXT` | Response `X-Request-Id` header emitted by FHIRsmith (e.g., `'tx-4462'`) |
| `client_ip_tok` | `TEXT NOT NULL` | Salted client IP token (`ip_<12hex>`, or loopback address) |
| `connection` | `INTEGER` | Nginx `$connection` TCP connection ID |
| `connection_requests` | `INTEGER` | 1-based request sequence number on that TCP connection (`$connection_requests`) |
| `user_agent` | `TEXT` | Request `User-Agent` header (`NULL` if absent) |
| `req_headers_json` | `TEXT NOT NULL` | Sanitized JSON array of `[name, value]` request header pairs (original order preserved) |
| `resp_headers_json` | `TEXT NOT NULL` | Sanitized JSON array of `[name, value]` response header pairs (original order preserved) |

### `bodies`

Deduplicated request payloads keyed by uncompressed SHA-256 hex digest.

| Column | Type | Description |
| --- | --- | --- |
| `sha256` | `TEXT PRIMARY KEY` | SHA-256 hex digest of the uncompressed request body |
| `raw_bytes` | `INTEGER NOT NULL` | Uncompressed byte length |
| `compression` | `TEXT NOT NULL` | `'zlib'` (standard RFC 1950 zlib stream, when smaller than raw) or `'none'` |
| `data` | `BLOB NOT NULL` | Compressed or raw payload bytes |

### `stalls`

Event-loop stall dump files collected from FHIRsmith.

| Column | Type | Description |
| --- | --- | --- |
| `filename` | `TEXT PRIMARY KEY` | Original stall filename (matches `logs/stalls/<filename>`) |
| `worker` | `TEXT` | Worker identifier parsed from filename (e.g., `'m0'`, `'tx1'`, `'tx2'`) |
| `ts_utc` | `TEXT` | ISO-8601 UTC timestamp parsed from filename |
| `bytes` | `INTEGER NOT NULL` | UTF-8 byte length of `content` |
| `content` | `TEXT NOT NULL` | Full text of the stall dump |

### Indexes

- `idx_requests_ts_start` on `requests(ts_start)`
- `idx_requests_release_path` on `requests(release, path)`
- `idx_requests_status` on `requests(status)`
- `idx_requests_cache_id` on `requests(cache_id) WHERE cache_id IS NOT NULL`
- `idx_requests_client_ip_tok` on `requests(client_ip_tok)`
- `idx_requests_req_body_sha256` on `requests(req_body_sha256) WHERE req_body_sha256 IS NOT NULL`
- `idx_requests_resp_body_sha256` on `requests(resp_body_sha256) WHERE resp_body_sha256 IS NOT NULL`

## Processing Notes & Semantics

### 1. Window-Boundary Sessions vs. Bounded Sessions

Because the tap captures a fixed window (`{info['capture_first_logged_utc']}` to `{info['capture_end_utc']}`), client `$cache-control` sessions fall into four categories:

- **Bounded sessions**: both `POST /r*/$cache-control?mode=start` (which returns `resp_cache_id`) and `POST /r*/$cache-control?mode=end` (sending `req_cache_id`) occur inside the capture window.
- **Left-censored sessions**: already active before capture began (`req_cache_id` appears in requests without an earlier `mode=start` response in the capture).
- **Right-censored sessions**: started during the capture window (`mode=start` seen) without a corresponding `mode=end` before capture closed (either still running after capture ended or closed implicitly by timeout/client exit).
- **Unbounded/both-sided sessions**: neither `mode=start` nor `mode=end` occurs inside the window.

### 2. How `X-Cache-Id` and `$cache-control` Work Across Requests

1. A client starts a session with `POST /r{{3,4,5}}/$cache-control?mode=start` (no request `X-Cache-Id` header). On HTTP `200`, FHIRsmith returns the new session token in the response `X-Cache-Id` header (stored in `requests.resp_cache_id` and copied into `requests.cache_id`).
2. Subsequent terminology requests within that session send `X-Cache-Id: <token>` as a request header (`requests.req_cache_id` and `requests.cache_id`).
3. The client ends the session with `POST /r{{3,4,5}}/$cache-control?mode=end` carrying that `X-Cache-Id` request header.
4. Token values follow `<worker>.<instance>.<uuid>`, where the first dot-delimited segment indicates the FHIRsmith worker that issued the cache ID.

### 3. Body Capture & Deduplication Semantics

- **Request bodies**: Captured in full by nginx (`client_body_in_file_only on`) up to `client_max_body_size 30M`. Requests exceeding 30 MiB are rejected by nginx with HTTP `413` before proxying and have `req_body_sha256 = NULL`. Requests with no body (e.g., `GET`/`HEAD`) also have `req_body_sha256 = NULL`.
- **Deduplication**: Identical request bodies share one row in `bodies` keyed by uncompressed SHA-256. Each row stores `zlib`-compressed bytes when smaller than raw (`compression = 'zlib'`), otherwise uncompressed bytes (`compression = 'none'`).
- **Redacted auth bodies**: Requests targeting authentication/login/token paths (`req_body_redacted = 1`) have their bodies omitted (`req_body_sha256 = NULL`, `req_body_bytes = NULL`).
- **Response bodies**: Not captured by the nginx tap (`resp_body_sha256` is always `NULL`). Response sizes are recorded in `resp_bytes` (wire bytes from nginx, including headers and gzip encoding when `Content-Encoding: gzip` is present) and `upstream_resp_bytes` (uncompressed response bytes from FHIRsmith).

### 4. Timestamps & Cross-File Correlation

- **`requests` ↔ `logs/nginx/access.log*`**: Join directly on `requests.id` (32-hex nginx `$request_id`, printed immediately after the user-agent string in `access.log` / `access.log.1`). {nginx_rot_note}
- **`requests` ↔ {server_logs_label}**: FHIRsmith logs each handled request in UTC with millisecond precision using its per-worker counter `[tx-N]`, which matches `requests.fhirsmith_req_id` (from response header `X-Request-Id`). Because each cluster worker (`m0`, `tx1`, `tx2`, ...) maintains its own `tx-N` sequence, disambiguate matches using timestamp (`ts_end`), path, and HTTP status.
- **`requests` ↔ `stalls` / `logs/stalls/*.txt`**: Each stall dump records UTC start/recovery timestamps and worker name (`stalls.worker`, `stalls.ts_utc`). Note that some stall files in `logs/stalls/` may predate the start of the nginx capture tap if they were present on disk in the same daily log directory.
- **Clock basis**: All timestamps across `requests`, `logs/nginx/access.log`, `logs/nginx/error.log`, `logs/server-*.log`, `logs/journal-*.log`, and `logs/stalls/*.txt` are UTC from the same host clock{clock_suffix}.

### 5. Sanitization & Tokenization Rules

Before packaging, all artifacts were processed with a single in-memory cryptographically random 32-byte ephemeral salt (`HMAC-SHA256`, truncated to 12 lowercase hex characters) that was discarded when packaging finished:

- **Client & internal IP addresses**: Every non-loopback IPv4/IPv6 client address is tokenized deterministically as `ip_<12hex>` across `requests.client_ip_tok`, IP-bearing HTTP headers (`X-Forwarded-For`, `Z-Forwarded-For`, `X-Real-IP`, `Forwarded`, `CF-Connecting-IP`, `True-Client-IP`, `Client-IP`, `Subscriber-Ip-Address`, `Ip-Address`, `X-Via`, `Via`), `logs/nginx/access.log`, `logs/nginx/error.log`, `logs/server-*.log`, `logs/stalls/*.txt`, and nginx `deny`/`geo` blocks in `config/*.conf`. Loopback/unspecified addresses (`127.0.0.1`, `::1`, `0.0.0.0`) are preserved. The server's own public IP (when provided via `--server-ip`) is replaced with `<tx-server-ip>`.
- **Sensitive HTTP headers**: Auth, cookie, credential, telecom subscriber PII, and cloud tenant headers (`Cookie`, `Set-Cookie`, `Authorization`, `Proxy-Authorization`, `X-Proxy-Authorization`, `Postman-Token`, `Signature`, `MSISDN`/`X-MSISDN`, `IMSI`/`X-IMSI`, `IMEISV`, `X-Nokia-*`, `Charging-Id`/`X-Charging-Id`, `X-Ms-Workflow-Subscription-Id`, `X-Ms-Workflow-Resourcegroup-Name`, and any header matching `secret|token|key|auth|cookie|session|password|credential`) have their values replaced with deterministic tokens `redacted_tok_<12hex>`. Benign FHIR/HTTP headers (including `X-Cache-Id`, `X-System-Cache-Id`, `X-Request-Id`, `WWW-Authenticate`) are preserved intact.
- **Query parameters & redirect URLs**: On `/auth/*` paths (and OAuth redirect `Location` headers), query parameter values (such as OAuth `code` and `state`) are tokenized as `redacted_tok_<12hex>`. On all other paths, parameters matching credential/token/key/signature names are tokenized, while standard FHIR terminology parameters (`code`, `system`, `version`, `url`, `includeDesignations`, `x-system-cache-id`, etc.) are preserved. Embedded literal IPv4 URLs inside query values are tokenized.
- **Auth/login request bodies**: Bodies for `/auth/*`, `*/login*`, and `*/tokens*` endpoints are omitted (`req_body_redacted = 1`, `req_body_sha256 = NULL`).
- **Logs & configs**: Basic-auth usernames in `nginx/access.log` and `{{auth}}` account identifiers in `server-*.log` are tokenized as `user_<12hex>`. Email recipients in `{{email}}` log lines are replaced with `<REDACTED_EMAIL>`. Any secret/key/password directives in `config/` are replaced with `<REDACTED>`. OIDs (`urn:oid:...`, 5+ segment dotted numeric strings) and FHIR version numbers (`4.0.1`) are preserved intact.

## Starter Recipes

### SQL (`sqlite3`)

#### 1. Request counts and status distribution by FHIR release

```sql
SELECT
  COALESCE(release, '(non-fhir)') AS release,
  COUNT(*) AS total_requests,
  SUM(CASE WHEN status BETWEEN 200 AND 299 THEN 1 ELSE 0 END) AS s_2xx,
  SUM(CASE WHEN status BETWEEN 400 AND 499 THEN 1 ELSE 0 END) AS s_4xx,
  SUM(CASE WHEN status >= 500 THEN 1 ELSE 0 END) AS s_5xx,
  ROUND(AVG(duration_ms), 2) AS avg_ms,
  MAX(duration_ms) AS max_ms
FROM requests
GROUP BY 1
ORDER BY total_requests DESC;
```

#### 2. Top 15 endpoints by request volume

```sql
SELECT
  method,
  path,
  COUNT(*) AS n,
  ROUND(AVG(duration_ms), 2) AS avg_ms,
  MAX(duration_ms) AS max_ms,
  SUM(CASE WHEN req_body_sha256 IS NOT NULL THEN 1 ELSE 0 END) AS with_body
FROM requests
GROUP BY method, path
ORDER BY n DESC
LIMIT 15;
```

#### 3. Classify `$cache-control` sessions (bounded vs. window-boundary)

```sql
WITH sessions AS (
  SELECT
    cache_id,
    COUNT(*) AS reqs,
    MAX(CASE WHEN resp_cache_id IS NOT NULL THEN 1 ELSE 0 END) AS has_start,
    MAX(CASE WHEN path LIKE '%/$cache-control' AND query LIKE '%mode=end%' THEN 1 ELSE 0 END) AS has_end,
    MIN(ts_start) AS first_ts,
    MAX(ts_end) AS last_ts
  FROM requests
  WHERE cache_id IS NOT NULL
  GROUP BY cache_id
)
SELECT
  CASE
    WHEN has_start = 1 AND has_end = 1 THEN 'bounded'
    WHEN has_start = 1 AND has_end = 0 THEN 'right_censored'
    WHEN has_start = 0 AND has_end = 1 THEN 'left_censored'
    ELSE 'both_sided'
  END AS session_type,
  COUNT(*) AS session_count,
  SUM(reqs) AS total_requests
FROM sessions
GROUP BY 1
ORDER BY session_count DESC;
```

#### 4. List stall dumps and count requests in flight during each stall start

```sql
SELECT
  s.filename,
  s.worker,
  s.ts_utc,
  s.bytes,
  (
    SELECT COUNT(*)
    FROM requests r
    WHERE r.ts_start >= strftime('%Y-%m-%dT%H:%M:%SZ', s.ts_utc, '-10 minutes')
      AND r.ts_start <= s.ts_utc
      AND r.ts_end >= s.ts_utc
  ) AS in_flight_at_stall_start
FROM stalls s
ORDER BY s.ts_utc;
```

### Python 3 (Standard Library Only)

Decompress deduplicated request bodies and inspect headers for sample requests:

```python
import json
import sqlite3
import zlib

conn = sqlite3.connect("file:{db_name}?mode=ro", uri=True)
conn.row_factory = sqlite3.Row

rows = conn.execute(
    '''
    SELECT r.seq, r.ts_start, r.method, r.path, r.status, r.duration_ms,
           r.req_body_bytes, b.compression, b.data
    FROM requests r
    JOIN bodies b ON r.req_body_sha256 = b.sha256
    WHERE r.path = '/r5/CodeSystem/$validate-code'
    ORDER BY r.seq
    LIMIT 5
    '''
).fetchall()

for row in rows:
    raw = zlib.decompress(row["data"]) if row["compression"] == "zlib" else row["data"]
    assert len(raw) == row["req_body_bytes"]
    payload = json.loads(raw.decode("utf-8"))
    print(
        f"seq={{row['seq']}} ts={{row['ts_start']}} status={{row['status']}} "
        f"dur={{row['duration_ms']}}ms resourceType={{payload.get('resourceType')}} "
        f"params={{len(payload.get('parameter', []))}}"
    )

conn.close()
```

Cross-reference a request's nginx `id` and FHIRsmith `fhirsmith_req_id`:

```python
import sqlite3

conn = sqlite3.connect("file:{db_name}?mode=ro", uri=True)
row = conn.execute(
    '''
    SELECT seq, id, fhirsmith_req_id, ts_start, ts_end, duration_ms, method, path, status
    FROM requests
    WHERE fhirsmith_req_id IS NOT NULL
    ORDER BY seq
    LIMIT 1
    '''
).fetchone()
print("Sample request:", row)
# Match row[1] (nginx $request_id) in logs/nginx/access.log.1 / logs/nginx/access.log
# Match f"[{{row[2]}}]" near row[4] (ts_end UTC) in logs/server-YYYY-MM-DD.log
conn.close()
```

### Node.js (Built-In `node:sqlite` + `node:zlib`, Node 22.5+)

```javascript
const {{ DatabaseSync }} = require("node:sqlite");
const zlib = require("node:zlib");

const db = new DatabaseSync("{db_name}", {{ readOnly: true }});

const rows = db
  .prepare(
    `
    SELECT r.seq, r.ts_start, r.method, r.path, r.status, r.duration_ms,
           r.req_body_bytes, b.compression, b.data
    FROM requests r
    JOIN bodies b ON r.req_body_sha256 = b.sha256
    WHERE r.path = '/r4/ValueSet/$expand'
    ORDER BY r.seq
    LIMIT 5
    `
  )
  .all();

for (const row of rows) {{
  const buf =
    row.compression === "zlib"
      ? zlib.inflateSync(Buffer.from(row.data))
      : Buffer.from(row.data);
  if (buf.length !== row.req_body_bytes) {{
    throw new Error(`Size mismatch for seq=${{row.seq}}`);
  }}
  const payload = JSON.parse(buf.toString("utf8"));
  console.log(
    `seq=${{row.seq}} ts=${{row.ts_start}} status=${{row.status}} dur=${{row.duration_ms}}ms resourceType=${{payload.resourceType}}`
  );
}}

db.close();
```

## Verification

Verify all archive files against `MANIFEST.sha256` after extraction:

```bash
cd {archive_name}
sha256sum -c MANIFEST.sha256
```
"""


# ---------------------------------------------------------------------------
# Manifest & Zip Packaging
# ---------------------------------------------------------------------------


def write_manifest(root_dir: Path) -> Path:
    manifest_path = root_dir / "MANIFEST.sha256"
    entries: list[str] = []
    for p in sorted(root_dir.rglob("*")):
        if not p.is_file() or p == manifest_path:
            continue
        rel = p.relative_to(root_dir).as_posix()
        entries.append(f"{sha256_file(p)}  {rel}\n")
    manifest_path.write_text("".join(entries), encoding="utf-8")
    print(f"[manifest] Wrote {len(entries)} SHA-256 entries", flush=True)
    return manifest_path


def build_zip(staging_dir: Path, archive_name: str, output_zip: Path) -> None:
    output_zip.parent.mkdir(parents=True, exist_ok=True)
    if output_zip.exists():
        output_zip.unlink()
    tmp_zip = output_zip.with_name(output_zip.name + ".tmp")
    if tmp_zip.exists():
        tmp_zip.unlink()
    t0 = time.monotonic()
    print(
        f"[zip] Creating {output_zip} from {staging_dir / archive_name}...",
        flush=True,
    )
    subprocess.run(
        ["zip", "-r", "-6", str(tmp_zip.resolve()), archive_name],
        cwd=str(staging_dir),
        check=True,
        stdout=subprocess.DEVNULL,
    )
    tmp_zip.replace(output_zip)
    print(
        f"[zip] Created {output_zip} ({output_zip.stat().st_size/1e9:.2f} GB) in {time.monotonic()-t0:.1f}s",
        flush=True,
    )


# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------


def main() -> int:
    ap = argparse.ArgumentParser(
        description="Build clean, sanitized, single-SQLite .zip archive of a tx.fhir.org traffic capture."
    )
    ap.add_argument(
        "--source",
        type=Path,
        required=True,
        help="Source capture snapshot directory (containing capture/, fhirsmith/, nginx/, config/).",
    )
    ap.add_argument(
        "--staging",
        type=Path,
        default=None,
        help="Staging directory (default: <output-parent>/.staging-<archive-name>). Place on disk with >=2x uncompressed headroom.",
    )
    ap.add_argument(
        "--output",
        type=Path,
        default=None,
        help="Output .zip path (default: <source-parent>/<archive-name>.zip).",
    )
    ap.add_argument(
        "--archive-name",
        default=None,
        help="Single top-level folder name inside the zip (default: auto-detected tx-fhir-org-24h-<YYYY-MM-DD>).",
    )
    ap.add_argument(
        "--db-name",
        default="tx-capture-24h.sqlite",
        help="SQLite database filename inside the archive (default: %(default)s).",
    )
    ap.add_argument(
        "--server-ip",
        action="append",
        default=[],
        help="Capture server public IP(s) to replace with <tx-server-ip> (repeatable or comma-separated; also reads TX_CAPTURE_SERVER_IP).",
    )
    ap.add_argument(
        "--service-name",
        default="tx.fhir.org",
        help="Service hostname shown in generated neutral README.md (default: %(default)s).",
    )
    ap.add_argument(
        "--host-label",
        default=None,
        help="Optional capture host label shown in generated README.md (omitted if unset).",
    )
    ap.add_argument(
        "--max-segments",
        type=int,
        default=None,
        help="Optional cap on capture segments for fast dry-run testing.",
    )
    ap.add_argument(
        "--skip-logs",
        action="store_true",
        help="Skip large companion logs during quick dry-run testing.",
    )
    ap.add_argument(
        "--keep-staging",
        action="store_true",
        help="Keep staging directory after creating zip (recommended before running audit_clean_archive.py).",
    )
    args = ap.parse_args()

    source_dir = args.source.resolve()
    archive_name = args.archive_name
    if not archive_name:
        start_date = detect_capture_start_date(source_dir)
        archive_name = (
            f"tx-fhir-org-24h-{start_date}" if start_date else "tx-fhir-org-24h"
        )

    output_zip = (
        args.output.resolve()
        if args.output is not None
        else (source_dir.parent / f"{archive_name}.zip")
    )
    staging_dir = (
        args.staging.resolve()
        if args.staging is not None
        else (output_zip.parent / f".staging-{archive_name}")
    )

    server_ip_inputs = list(args.server_ip)
    env_server_ip = os.environ.get("TX_CAPTURE_SERVER_IP")
    if env_server_ip:
        server_ip_inputs.append(env_server_ip)
    server_ips = parse_server_ips(server_ip_inputs)

    t_all = time.monotonic()
    root_dir = staging_dir / archive_name
    if root_dir.exists():
        shutil.rmtree(root_dir)
    root_dir.mkdir(parents=True, exist_ok=True)

    sanitizer = Sanitizer(server_ips=server_ips)

    # 1. Build SQLite database
    db_path = root_dir / args.db_name
    info = build_sqlite(
        source_dir, db_path, sanitizer, max_segments=args.max_segments
    )

    # 2. Sanitize companion logs
    if args.skip_logs:
        log_files = []
    else:
        log_files = copy_and_sanitize_logs(source_dir, root_dir, sanitizer)

    # 3. Sanitize config files
    config_files = copy_and_sanitize_configs(source_dir, root_dir, sanitizer)

    # 4. Generate strictly neutral README.md
    readme_path = root_dir / "README.md"
    readme_path.write_text(
        render_readme(
            info,
            log_files,
            config_files,
            archive_name=archive_name,
            db_name=args.db_name,
            service_name=args.service_name,
            host_label=args.host_label,
        ),
        encoding="utf-8",
    )
    print(
        f"[readme] Wrote {readme_path} ({readme_path.stat().st_size:,} bytes)",
        flush=True,
    )

    # 5. Generate MANIFEST.sha256
    write_manifest(root_dir)

    # 6. Build zip archive
    build_zip(staging_dir, archive_name, output_zip)

    print("[stats] Sanitization summary:", _json_dumps(sanitizer.stats), flush=True)
    print("[stats] DB summary:", _json_dumps(info), flush=True)

    if not args.keep_staging:
        shutil.rmtree(root_dir)
        # Clean auto-created empty staging wrapper if empty
        try:
            staging_dir.rmdir()
        except OSError:
            pass
        print(f"[cleanup] Removed staging dir {root_dir}", flush=True)
    else:
        print(f"[staging] Kept staged root at {root_dir}", flush=True)

    print(f"[done] Total elapsed: {time.monotonic()-t_all:.1f}s", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
