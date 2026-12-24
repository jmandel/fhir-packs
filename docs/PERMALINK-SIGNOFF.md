# Reproducible validation permalinks • M2 sign-off

**Conditional approval.** Ship one fragment format for configuration and synthetic examples.
M1 verifies the evidence and recomputes the pack. M2 owns consent, the published-only rule
on both copy and open, exact execution settings, and honest presentation of replay status.
A lock digest detects a different composition. It authenticates neither the sender nor the resource.

## Wire contract

Use exactly `#share=<base64url(raw-DEFLATE(UTF-8 JSON))>`, unpadded, with no other parameters.
Never accept a query-string equivalent. Do not include a lock, mount token, key, server URL or executable.

```json
{
  "v": 1,
  "engineSha": "<64 lowercase hex characters>",
  "snapshotSha": "<64 lowercase hex characters>",
  "composerRevision": 1,
  "release": "R4",
  "roots": ["hl7.fhir.au.core#2.0.0"],
  "editions": [],
  "lang": "en-AU",
  "clock": {"mode": "fixed", "epoch": 1750000000},
  "lockSha": "<64 lowercase hex characters>",
  "profile": "http://hl7.org.au/fhir/core/StructureDefinition/au-core-patient|2.0.0",
  "syntax": "json",
  "resource": "{\"resourceType\":\"Patient\",\"id\":\"synthetic\"}"
}
```

All fields except resource are required. Use null profile for base validation, otherwise an exact canonical
with version when available. Syntax is json or xml. Resource is the original editor string, including
line endings, whitespace and intentionally malformed input. Omission means configuration only. Clear
the editor on open and never combine the link with a previously entered patient.
Each edition is an object with system, version and descriptorSha. Match all three against exactly one
available snapshot row and map to its unique composer key. Empty means mode none, otherwise mode explicit.
Reject duplicate roots or editions. Preserve root order and freeze edition choices, language and clock.
Use the epoch for composition and validation. Trust verification always uses independent current time.

## Copy and open

- Resolve latest and patch ranges against the already verified snapshot. Use the resolved ordered
  lock roots and descriptor identities. Disable copy for current, CI, ambiguous builds, unavailable
  packages or non-published dependencies. Explain which package blocks sharing.
- Match every package slot to an ok stable or published version in that release by coordinate and
  descriptor digest. A numeric version alone proves nothing. Always send allowCI=false.
  Internal dependency ranges may resolve inside the pinned snapshot to published versions only.
- Freeze real time to the validation's actual epoch. If the request changed or the time was never
  captured, re-run the frozen configuration before claiming reproduction of a previous result.
  Recompose from the exact request and copy the returned lockSha. Never hash reserialized JSON.
- On open, parse and preview locally. Show roots, profile, editions, clock, resource inclusion,
  estimated download and trust status. Label unverified claims. Require **Run** before link-driven
  downloads, composition or validation. Use ordinary budget confirmation and cancellation.
  Never auto-save a pack, persist the resource, bypass a budget or follow a URL from the payload.
- Load only an approved engine pinned by the trusted host. Hash decoded bytes before compiling.
  Require engineSha, release and composerRevision compatibility. Fail closed on upgrade mismatch.
  Future historical engines require a maintained allowlist. Offer a separate explicit migration
  that creates a new result and digest. Never silently substitute latest.
- Verify current trust anchors and revocations, then the signed pinned snapshot by digest. Prefer a
  fresh signed head for live status. With no verified head or a different digest, label the replay
  **Archival • pinned snapshot YYYY-MM-DD UTC** using verified generatedAt. A failed live signature,
  revoked signer or invalid head must not trigger an automatic downgrade. Show offline trust age.
- Archival selection must leave live sequence watermarks intact. Never rewind the system clock or
  substitute a different snapshot if the pinned object is missing. Distinguish unavailable artifacts,
  revoked trust, engine mismatch, invalid fragment and nonreproducible lock in errors.
- Verify descriptors and BLAKE3 blocks through M1. Compare computed lockSha to the fragment before
  mounting. Abort on mismatch. Mount only with the returned single-use token and exact lockJson.
  The lock does not bind profile, resource, syntax or user intent. Never display “verified patient”.
- Cancel stale work on hashchange/back/forward. Discard late results by generation. Editing the
  request or example clears replay status. Offer a clean reset without retaining resource history.

## Privacy and limits

[URL fragments](https://developer.mozilla.org/en-US/docs/Web/URI/Reference/Fragment) stay out of the
initial HTTP request. They remain visible to scripts, history, sync, extensions and link recipients.
Later Range requests can reveal terminology access patterns. Compression provides no confidentiality.

- Default **Share configuration only**. Enable **Include synthetic example** only by explicit choice.
  Warn “Use synthetic examples only. Anyone with the link can read its contents. Never share PHI.”
  Do not infer that a user-edited example is synthetic. Keep resources out of telemetry, exceptions,
  logs, service-worker messages for caching and analytics. Never record location.href or location.hash.
- Treat all values as untrusted text. Avoid HTML rendering and external XML resolution. Use fixed
  origin paths built from validated digests. Reject unknown fields at every level, duplicate keys,
  unsupported versions, malformed UTF-8, invalid types, unsafe integers and invalid language tags.
- Bound the encoded payload to 87,382 characters before decoding, then 65,536 compressed bytes.
  Enforce 262,144 inflated bytes during decompression and stop immediately on overflow. Reject
  trailing streams, truncation, invalid alphabet and noncanonical encoding. Bound depth and counts
  (at most 64 total mounted slots). Check the same limits on copy.
- Warn above 8 KiB total URL length. Offer a downloadable replay JSON file for long links or a
  configuration-only link plus separately supplied synthetic input. Never truncate silently.

## Required release checks

- [ ] Exact published roots round-trip after latest changes. Reject current, wildcard input, unknown
      channels and transitive CI on open, including when the snapshot matches the live head.
- [ ] US Core + mCODE and reversed roots preserve their respective scoped winners. CH language,
      edition toggles, versioned profiles and fixed date-sensitive validation reproduce.
- [ ] Headless replay and replay after head promotion succeed with archival status. A subsequent
      live rollback or fork fails. Live latest still works after selecting the head snapshot again.
- [ ] Corrupted signature, revoked signer, wrong engine, missing artifact, edited lock SHA and
      changed route all block execution. No fallback to a newer registry or engine.
- [ ] Configuration-only open clears prior input. Synthetic JSON, XML and broken input preserve
      exact text. A changed resource never acquires an authenticity badge.
- [ ] Reject oversized, malformed, duplicated and unknown fields before network access. Exercise
      decompression overflow, long-link fallback, hash navigation and stale response cancellation.
- [ ] Browser network and storage traces show no link-triggered fetch before consent, no resource
      leakage, no automatic offline save and no bypass of the on-demand download budget.
