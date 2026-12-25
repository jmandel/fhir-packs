# Adversarial $expand requests: Rust and cold JS

Task 148, measured 2026-11-28. Rust: main `851f047` (binary task147/server-g2, sha256 `dc77e4133e6f…`). JS: FHIRsmith `af19aea4` (sqlite-v2 engine, task143/js) with its expansion cache off. Both on the replay manifest (`config/replay.t1.local.json`: 23 SNOMED CT editions, LOINC 2.81–2.83, RxNorm 03022026, NDC, ICD-11 MMS/ICF/Foundation, UCUM, BCP-47, R4 core and THO 7.5.0 packages, the uz LOINC supplement). Every request is an R4 `ValueSet/$expand`. 413 requests in all. CPT was left out.

## Summary

Re-measured in task 163 against FHIRsmith `5ae37b26` with answer reuse off, sidecar off and on, with what
was still slower and what changed: [remaining-slow.md](remaining-slow.md).

- **More than 128 distinct exclude filters**: Rust hits its 30 s request timeout. Root minus 125 `is-a` excludes takes 16 ms, and root minus 150 times out (HTTP 503 after 30 s). Cold JS answers the same requests in 25–70 ms. The count does not matter: `count=0` also times out. This also happens with 250 single-code exclude includes: SNOMED CT root times out (JS 285 ms), and all of LOINC minus 250 codes takes 23.1 s (JS 160 ms). The threshold is in `src/engine/expand/edition_run.rs:97`: above 128 distinct exclude filters, the run returns None and the per-code exclude test is used. The per-request filter-set memo in `src/edition.rs:1429` also stops at 128 sets. The cliff stays the same with `FHIRSMITH_ANSWER_REUSE=off`.
- **ECL disjunctions get quadratically slower** in the number of `<<` operands. 2 operands take 0.8 ms, 10 take 86 ms, 40 take 1.47 s, 70 take 4.5 s and 100 take 9.5 s. Cold JS takes 1.2–72 ms for the same requests. With `count=0` the 40-operand request takes 1.5 ms, so the cost is in listing the page. In the profile, 80 % of the time goes to building and walking `BTreeSet<u32>` unions (`bulk_build_from_sorted_iter`, `dying_next`, `Union::next`) and `EclOrder::key`. The union seems to be rebuilt for each operand.
- **Excluding a system or subtree from itself**: SNOMED CT takes 885 ms (JS 18 ms), LOINC 529 ms (JS 20 ms), RxNorm 476 ms (JS 1.7 ms). The same subtree on both sides takes 17 ms for the root (JS 0.8 ms). Most of the time is SQLite row reads (`sqlite3_step` about 65 %).
- **The same subtree in several versions of SNOMED CT**: clinical finding (129k codes) in 1, 2, 3 and 4 versions takes 0.9, 183, 418 and 617 ms (JS 11–83 ms). With 6 or 9 versions Rust answers 422 too-costly ("more than 600000 keys") after 1.1 s, while JS returns the page in 77–82 ms. LOINC 2.81 + 2.82 + 2.83 whole with `count=0` is also refused after 883 ms (JS 200 in 1 ms). The profile shows key materialisation: `HashMap<compose::Key>` inserts, rehashes and lookups, and one SQL row read per code.
- **Excluding an imported value set from the SNOMED CT root** takes about 2.6 s whatever the size of the import (3,316 to 92,447 codes). JS takes 146 ms to 1.35 s.
- **SNOMED CT ECL refinements** with a wildcard value: `< 404684003 : 363698007 = *` takes 112 ms (JS 6 ms). The grouped two-attribute form takes 225–231 ms in Rust, and JS fails it with HTTP 500 ("Maximum call stack size exceeded"). The profile shows SQL relationship reads under `ecl::refine::Plan::select`. A repeat sent straight after takes 2–3 ms, because the filter-set layer keeps the set. The interleaved minimum and the reuse-off times agree, so the tables give the cold cost.
- **Chains of imports whose leaf is too costly** (clinical finding, 129k codes): depth 1 and 4 are refused in 0.7 ms and depth 16 in 971 ms. Depth 32 and 64 time out at 30 s. JS refuses every depth in about 720 ms. At depth 16, 53 % of the time is in `bitmap::checked_ranges` under `broad_hierarchy_page`.
- **Where Rust is far faster**: ICD-11 paging is 1–2 ms in Rust and 1.2–8 s in JS. LOINC 2.83 minus 2.81 takes 2 ms (JS 4.5 s). US clinical finding minus International clinical finding takes 7 ms (JS 3.0 s). NDC 11-digit at offset 500k takes 70 ms (JS 6.1 s). Cold text search is 1.1–60× faster (median about 6×; the 0.5–2 ms no-match and non-ASCII searches gain least). Imported value-set chains are 5–20× faster. Big pages with `X-Too-Costly-Threshold: 100000` are 3–4× faster.
- **No memory blow-ups.** The largest RSS growth during one request was 215 MB for Rust and 816 MB for JS, both on `sct-9editions-find-c0` (nine SNOMED CT editions, refused by both). No crashes. All Rust failures were its own 30 s timeout (HTTP 503 too-costly) or 422 too-costly.

## Method

- **Servers**: `task148/scripts/up148.sh` holds `heavy.lock` for at most 590 s per batch. It starts Rust on 127.0.0.1:19481 (CPUs 1,7) and JS on 19482 (CPUs 4,10, `JS_NOCACHE=1`, so `expansionCacheMaxCodes` is 1). Idle-priority spinners keep the clocks of CPUs 1, 4 and 2 up. The client, `bench148.py`, runs on CPU 2.
- **Rounds**: round 1 sends every request once (first sight). Later rounds repeat it, up to 5 rounds in all, or 3 if round 1 took over 1 s. Each call goes to both servers, and which server goes first alternates call by call. The "Rust ms" and "cold JS ms" columns are each server's minimum over its rounds. "First sight" is round 1.
- **Memos defeated**:
  - JS's expansion cache still keeps answers of at most one code that took 250 ms or more, and keys them on the full ValueSet JSON. So every POSTed ValueSet gets a new `title` each round.
  - JS keeps its last 8 text searches per terminology file. Before each request with a `filter`, 10 distinct no-match searches of the same compose go to both servers, untimed.
  - Rust's between-request layers (`filter_sets`, `listed_ordinals`) are evicted by the other requests in the same round. A `FHIRSMITH_ANSWER_REUSE=off` rerun of 13 requests matched the interleaved minimum within 1–3 ms (runs/reuseoff1).
- **Recorded per call**: server CPU time (sum of the process's thread runtimes from `/proc/PID/task/*/schedstat`), RSS sampled every 5 ms (a process above 16 GiB would have been killed; none was), status and body size.
- **Answers**: the round-1 bodies are compared with task147's `cmp2.py` normalisation, copied into `cmp148.py`. Volatile fields are ignored, and so is order where the order is not defined. For two OperationOutcomes only status and issue codes are compared.
- **Timeouts**: the client gives up after 120 s per call. Rust stops itself at 30 s (`timeout_seconds`). JS stops itself at 20 s ("took too long to process").
- **Profiles**: `bench148.py --perf` attaches `perf record --call-graph dwarf` to the Rust process. It sends the request once to warm up, then repeats it with nothing in between. Requests whose repeats were served by the filter-set layer were profiled again with reuse off (perfD).
- **Network**: loopback only. JS runs with the harness preloads, and `loopback-only.cjs` throws on any non-loopback connect or DNS lookup. In each run's `js-net-blocked.ndjson` the only attempt is one blocked lookup of `www.iana.org` at JS start-up (its media-types download), refused before DNS. The Rust manifest copy points the HGVS validator at `http://127.0.0.1:9/`, and no HGVS request was sent.

Reproduce, from `../.agent-scratch/fhirsmith-next/task148`:

```sh
python3 scripts/gen148.py sct req/sct.json        # also: compose others eclcurve refine extra (prep makes req/codes.json)
scripts/up148.sh sct2 --req $PWD/req/sct.json      # one batch, both servers, under heavy.lock
python3 scripts/summ148.py req/sct.json runs/sct2 --json runs/sct2/summary.json
python3 scripts/report148.py slower                 # also: slow curves fail diff all
scripts/perf148.sh perfX ID,ID                      # Rust-only profiles; reuseoff.sh for the reuse-off runs
python3 scripts/curl148.py req/all.json ID 19481    # the curl form of a request
```

A request id names a body `req/ID.json`, POSTed with `curl -s -X POST -H 'Content-Type: application/fhir+json' --data @req/ID.json 'http://127.0.0.1:19481/r4/ValueSet/$expand'` (port 19482 for JS). GET requests are given in full. The data are in these runs: sct2, compose1, others2, eclcurve1, refine1, extra1 (final), reuseoff1, and perfA–perfD (profiles). In the tables, SCT is `http://snomed.info/sct` and a version is shown by its date. The "answers" column is `same`, `oo-text` (both refused with the same issue codes and different text), or the aspects that differ. The table of every request is in [adversarial-expansions-all.md](adversarial-expansions-all.md).

## 1. Requests where Rust is slower than cold JS

Every request where Rust's minimum is more than 1.1 times JS's and at least 1 ms. They are sorted by ratio, so the timeouts come first.

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `xc-root-exclude-150-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 150 includes in all (count=10) | 30,001 | 25.1 | 1195.30 | 30,001 / 118 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-200-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 200 includes in all (count=10) | 30,001 | 26.8 | 1118.46 | 30,001 / 36.4 | 503/200 | 0.3 / 1.4 | status,type |
| `cmp-root-exclude-250-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=10) | 30,002 | 27.4 | 1093.68 | 30,002 / 29.2 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-225-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 225 includes in all (count=10) | 30,001 | 29.0 | 1035.63 | 30,001 / 29.0 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-250-isa-c0` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=0) | 30,002 | 31.8 | 943.79 | 30,002 / 31.8 | 503/200 | 0.3 / 0.5 | status,type |
| `lnc-3versions-all-c0` | include LOINC\|2.81; LOINC\|2.82; LOINC\|2.83 (count=0) | 883 | 1.0 | 906.06 | 975 / 1.2 | 422/200 | 0.3 / 0.5 | status,type |
| `xc-root-exclude-175-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 175 includes in all (count=10) | 30,002 | 33.2 | 902.36 | 30,002 / 46.7 | 503/200 | 0.3 / 1.4 | status,type |
| `cmp-root-exclude-500-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 500 includes in all (count=10) | 30,002 | 34.1 | 879.58 | 30,002 / 36.6 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-150-isa-c0` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 150 includes in all (count=0) | 30,001 | 34.4 | 870.93 | 30,001 / 34.4 | 503/200 | 0.3 / 0.5 | status,type |
| `cmp-root-exclude-1000-isa-repeated` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 1000 includes in all (count=10) | 30,002 | 44.3 | 677.54 | 30,002 / 54.9 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-250-isa-deep` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 9977002]; SCT [concept is-a 9979004]; SCT [concept is-a 9982009]; … 250 includes in all (count=10) | 30,001 | 55.4 | 541.17 | 30,002 / 61.0 | 503/200 | 0.3 / 1.4 | status,type |
| `ndc-text-a` | include NDC (count=10, filter=tablet) | 289 | 0.6 | 491.12 | 325 / 0.8 | 200/422 | 2.9 / 0.4 | status,type |
| `cmp-root-exclude-1000-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 1000 includes in all (count=10) | 30,001 | 70.2 | 427.08 | 30,002 / 79.5 | 503/200 | 0.3 / 1.4 | status,type |
| `cmp-self-exclude-rx` | include RxNorm — exclude RxNorm (count=10) | 476 | 1.7 | 276.83 | 476 / 6.4 | 200/200 | 0.4 / 0.4 | same |
| `xc-lnc-exclude-250-codes` | include LOINC — exclude LOINC 1 codes ×250 (count=10) | 23,072 | 160 | 144.30 | 23,092 / 201 | 200/200 | 1.2 / 1.2 | same |
| `sct-ecl-or100` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (1606 chars)] (count=10) | 9,457 | 72.5 | 130.40 | 9,562 / 85.4 | 200/200 | 1.3 / 1.3 | same |
| `xc-root-exclude-250-code-includes` | include SCT [concept is-a 138875005] — exclude SCT 1 codes ×250 (count=10) | 30,001 | 285 | 105.22 | 30,001 / 285 | 503/200 | 0.3 / 1.4 | status,type |
| `ecl-or-desc-70` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (1125 chars)] (count=10) | 4,516 | 45.6 | 99.00 | 4,530 / 57.5 | 200/200 | 1.3 / 1.3 | same |
| `ecl-or-desc-40` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (644 chars)] (count=10) | 1,473 | 27.1 | 54.33 | 1,480 / 31.6 | 200/200 | 1.3 / 1.3 | same |
| `ecl-or-paren-40` | include SCT [constraint = (<< 118240005 OR << 307824009 OR << 127357005… (646 chars)] (count=10) | 1,462 | 27.6 | 53.06 | 1,462 / 36.7 | 200/200 | 1.3 / 1.3 | same |
| `cmp-self-exclude-sct` | include SCT — exclude SCT (count=10) | 885 | 17.8 | 49.66 | 889 / 22.1 | 200/200 | 0.7 / 0.7 | same |
| `xc-find-exclude-250-isa` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=10) | 383 | 8.8 | 43.30 | 543 / 18.6 | 200/200 | 0.5 / 0.5 | same |
| `bi-chain-toobig-64` | include vs:big63 (count=10, 64 tx-resource value sets) | 30,001 | 724 | 41.42 | 30,001 / 846 | 503/422 | 0.3 / 7.5 | status |
| `bi-chain-toobig-32` | include vs:big31 (count=10, 32 tx-resource value sets) | 30,001 | 733 | 40.95 | 30,001 / 746 | 503/422 | 0.3 / 4.0 | status |
| `sct-ecl-refine-two` | include SCT [constraint = < 404684003 : { 363698007 = *, 116676008 = * }] (count=10) | 231 | 5.9 | 38.84 | 233 / 12.6 | 200/500 | 1.5 / 0.3 | status,type |
| `refine-two-attrs-dis` | include SCT [constraint = < 64572001 : { 363698007 = *, 116676008 = * }] (count=10) | 225 | 7.0 | 31.99 | 231 / 12.4 | 200/500 | 1.5 / 0.3 | status,type |
| `refine-two-attrs-ungrouped` | include SCT [constraint = < 404684003 : 363698007 = *, 116676008 = *] (count=10) | 144 | 4.7 | 30.57 | 144 / 5.3 | 200/200 | 1.5 / 1.5 | same |
| `xc-dis-exclude-250-isa` | include SCT [concept is-a 64572001] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=10) | 275 | 9.2 | 29.84 | 292 / 64.2 | 200/200 | 0.5 / 0.5 | same |
| `cmp-self-exclude-lnc` | include LOINC — exclude LOINC (count=10) | 529 | 19.8 | 26.71 | 529 / 19.8 | 200/200 | 0.4 / 0.4 | same |
| `ecl-or-desc-20` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (311 chars)] (count=10) | 368 | 16.7 | 22.06 | 375 / 19.9 | 200/200 | 1.3 / 1.3 | same |
| `xs-self-exclude-isa-138875005` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 138875005] (count=10) | 17.1 | 0.8 | 20.31 | 17.1 / 1.2 | 200/200 | 0.5 / 0.5 | same |
| `sct-ecl-refine-any-site` | include SCT [constraint = < 404684003 : 363698007 = *] (count=10) | 110 | 5.6 | 19.50 | 112 / 7.1 | 200/200 | 1.4 / 1.4 | same |
| `refine-site-any-root` | include SCT [constraint = < 138875005 : 363698007 = *] (count=10) | 116 | 6.1 | 18.85 | 116 / 7.4 | 200/200 | 1.4 / 1.4 | same |
| `refine-site-any-dis` | include SCT [constraint = < 64572001 : 363698007 = *] (count=10) | 96.4 | 5.1 | 18.81 | 97.3 / 6.4 | 200/200 | 1.5 / 1.4 | same |
| `refine-site-any-find` | include SCT [constraint = < 404684003 : 363698007 = *] (count=10) | 112 | 6.0 | 18.63 | 113 / 6.5 | 200/200 | 1.4 / 1.4 | same |
| `xi-root-exclude-imported-272379006` | include SCT [concept is-a 138875005] — exclude vs:x272379006 (count=10, 1 tx-resource value sets) | 2,634 | 146 | 18.02 | 2,660 / 332 | 200/200 | 1.5 / 1.5 | same |
| `refine-morph-any` | include SCT [constraint = < 404684003 : 116676008 = *] (count=10) | 84.2 | 4.8 | 17.73 | 84.2 / 5.2 | 200/200 | 1.5 / 1.5 | same |
| `cmp-self-exclude-sct-root` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 138875005] (count=10) | 17.3 | 1.0 | 17.71 | 23.0 / 1.7 | 200/200 | 0.5 / 0.5 | same |
| `ver-find-6-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; … 6 includes in all (count=10) | 1,090 | 77.1 | 14.13 | 1,147 / 83.0 | 422/200 | 0.3 / 2.1 | status,type |
| `ver-find-9-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; … 9 includes in all (count=10) | 1,128 | 82.3 | 13.71 | 1,166 / 82.3 | 422/200 | 0.3 / 2.1 | status,type |
| `ecl-minus-chain-40` | include SCT [constraint = << 404684003 MINUS (<< 118240005 OR << 307824… (665 chars)] (count=10) | 71.0 | 5.5 | 12.94 | 71.0 / 6.6 | 200/200 | 1.4 / 1.4 | same |
| `ecl-and-desc-40` | include SCT [constraint = << 404684003 AND << 404684003 AND << 40468400… (675 chars)] (count=10) | 168 | 13.4 | 12.53 | 168 / 14.8 | 200/200 | 1.4 / 1.4 | same |
| `sct-ecl-refine-ingredient` | include SCT [constraint = << 373873005 : 127489000 = *] (count=10) | 20.6 | 1.8 | 11.25 | 21.8 / 2.7 | 200/200 | 1.5 / 1.5 | same |
| `sct-4intl-find` | include SCT\|20240201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20260701 [concept is-a 404684003] (count=10) | 629 | 72.8 | 8.65 | 751 / 89.7 | 200/200 | 2.1 / 2.1 | same |
| `sct-isa-not-in-refset` | include SCT [concept is-a 404684003] [concept not-in 723264001] (count=10) | 5.9 | 0.7 | 8.10 | 6.4 / 1.1 | 200/422 | 1.4 / 0.4 | status,type |
| `ecl-or-desc-10` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (154 chars)] (count=10) | 85.9 | 11.3 | 7.59 | 86.9 / 15.1 | 200/200 | 1.3 / 1.3 | same |
| `ver-find-4-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; SCT\|20240201 [concept is-a 404684003] (count=10) | 617 | 83.4 | 7.39 | 673 / 98.7 | 200/200 | 2.1 / 2.1 | same |
| `ecl-or-paren-10` | include SCT [constraint = (<< 118240005 OR << 307824009 OR << 127357005… (156 chars)] (count=10) | 84.5 | 11.7 | 7.20 | 86.7 / 28.4 | 200/200 | 1.3 / 1.3 | same |
| `sct-ecl-or10` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (154 chars)] (count=10) | 84.6 | 11.9 | 7.10 | 86.4 / 13.1 | 200/200 | 1.3 / 1.3 | same |
| `cmp-root-exclude-1000-same` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 64572001] ×1000 (count=10) | 327 | 51.7 | 6.33 | 362 / 64.6 | 200/200 | 1.4 / 1.4 | same |
| `ver-dis-4-c10` | include SCT\|20260701 [concept is-a 64572001]; SCT\|20250201 [concept is-a 64572001]; SCT\|20240801 [concept is-a 64572001]; SCT\|20240201 [concept is-a 64572001] (count=10) | 446 | 71.3 | 6.26 | 479 / 81.4 | 200/200 | 2.2 / 2.1 | same |
| `xi-root-exclude-imported-373873005` | include SCT [concept is-a 138875005] — exclude vs:x373873005 (count=10, 1 tx-resource value sets) | 2,635 | 435 | 6.06 | 2,636 / 726 | 200/200 | 1.5 / 1.5 | same |
| `sct-ecl-and` | include SCT [constraint = << 404684003 AND << 64572001 AND ^ 723264001] (count=10) | 4.6 | 0.8 | 5.93 | 4.9 / 1.1 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-404684003` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 404684003] (count=10) | 4.6 | 0.8 | 5.52 | 6.6 / 1.0 | 200/200 | 0.5 / 0.5 | same |
| `ver-find-3-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003] (count=10) | 418 | 79.7 | 5.24 | 461 / 98.3 | 200/200 | 2.1 / 2.1 | same |
| `cmp-self-exclude-sct-find` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 404684003] (count=10) | 4.2 | 0.9 | 4.65 | 7.9 / 0.9 | 200/200 | 0.5 / 0.5 | same |
| `ecl-minus-chain-10` | include SCT [constraint = << 404684003 MINUS (<< 118240005 OR << 307824… (175 chars)] (count=10) | 17.6 | 3.9 | 4.53 | 18.4 / 5.2 | 200/200 | 1.4 / 1.4 | same |
| `cmp-self-exclude-sct-dis` | include SCT [concept is-a 64572001] — exclude SCT [concept is-a 64572001] (count=10) | 3.1 | 0.8 | 3.75 | 3.6 / 1.1 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-64572001` | include SCT [concept is-a 64572001] — exclude SCT [concept is-a 64572001] (count=10) | 3.2 | 0.9 | 3.65 | 4.6 / 1.2 | 200/200 | 0.5 / 0.5 | same |
| `imp-root-exclude-imported-finding` | include SCT [concept is-a 138875005] — exclude vs:cfind1 (count=10, 2 tx-resource value sets) | 2,662 | 735 | 3.62 | 2,662 / 735 | 200/422 | 1.5 / 0.7 | status,type |
| `ecl-and-desc-10` | include SCT [constraint = << 404684003 AND << 404684003 AND << 40468400… (165 chars)] (count=10) | 41.7 | 11.5 | 3.62 | 42.8 / 13.5 | 200/200 | 1.4 / 1.4 | same |
| `xi-root-exclude-imported-71388002` | include SCT [concept is-a 138875005] — exclude vs:x71388002 (count=10, 1 tx-resource value sets) | 2,641 | 816 | 3.24 | 2,641 / 872 | 200/200 | 1.5 / 1.5 | same |
| `rx-has-ingredient-c1000` | include RxNorm [has_ingredient = CUI:161] (count=1000) | 52.6 | 18.1 | 2.90 | 57.7 / 18.1 | 200/200 | 239.7 / 239.7 | same |
| `cmp-find-exclude-100-codes` | include SCT [concept is-a 404684003] — exclude SCT 100 codes (count=10) | 253 | 98.5 | 2.57 | 258 / 238 | 200/200 | 1.5 / 1.5 | same |
| `xs-self-exclude-isa-71388002` | include SCT [concept is-a 71388002] — exclude SCT [concept is-a 71388002] (count=10) | 2.1 | 0.8 | 2.53 | 2.1 / 1.0 | 200/200 | 0.5 / 0.5 | same |
| `sct-2versions-find` | include SCT\|20250201 [concept is-a 404684003]; SCT\|20260701 [concept is-a 404684003] (count=10) | 182 | 72.9 | 2.49 | 230 / 103 | 200/200 | 2.1 / 2.1 | same |
| `refine-group-site-lung` | include SCT [constraint = < 404684003 : { 363698007 = << 39057004 }] (count=10) | 2.8 | 1.2 | 2.33 | 2.8 / 2.4 | 200/200 | 1.5 / 1.5 | same |
| `ver-find-2-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003] (count=10) | 183 | 78.6 | 2.33 | 225 / 114 | 200/200 | 2.1 / 2.1 | same |
| `sct-three-filters` | include SCT [concept is-a 404684003] [concept is-a 64572001] [inactive = false] (count=10) | 13.7 | 6.3 | 2.20 | 15.7 / 6.5 | 200/200 | 1.5 / 1.5 | same |
| `cmp-find-exclude-1000-codes` | include SCT [concept is-a 404684003] — exclude SCT 1000 codes (count=10) | 249 | 117 | 2.12 | 255 / 163 | 200/200 | 1.4 / 1.4 | same |
| `xs-self-exclude-isa-123037004` | include SCT [concept is-a 123037004] — exclude SCT [concept is-a 123037004] (count=10) | 1.6 | 0.8 | 1.96 | 1.8 / 1.0 | 200/200 | 0.5 / 0.5 | same |
| `ndc-all-o100000` | include NDC (count=10, offset=100000) | 1.1 | 0.5 | 1.95 | 5.3 / 0.9 | 200/200 | 1.5 / 0.4 | total,codes |
| `xi-root-exclude-imported-64572001` | include SCT [concept is-a 138875005] — exclude vs:x64572001 (count=10, 1 tx-resource value sets) | 2,620 | 1,350 | 1.94 | 2,620 / 1,505 | 200/200 | 1.5 / 1.5 | same |
| `ecl-or-desc-5` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (74 chars)] (count=10) | 17.0 | 9.0 | 1.90 | 19.5 / 17.1 | 200/200 | 1.3 / 1.3 | same |
| `sct-ecl-refine-site` | include SCT [constraint = < 404684003 : 363698007 = << 39057004] (count=10) | 2.0 | 1.2 | 1.72 | 2.0 / 6.0 | 200/200 | 1.5 / 1.5 | same |
| `sct-desc-leaf-finding-c10` | include SCT [concept descendent-leaf 404684003] (count=10) | 8.2 | 4.9 | 1.68 | 8.6 / 6.6 | 200/200 | 1.5 / 1.5 | same |
| `ver-dis-2-c10` | include SCT\|20260701 [concept is-a 64572001]; SCT\|20250201 [concept is-a 64572001] (count=10) | 117 | 73.6 | 1.59 | 125 / 85.5 | 200/200 | 2.2 / 2.1 | same |
| `imp-root-exclude-imported-dis` | include SCT [concept is-a 138875005] — exclude vs:cdis1 (count=10, 2 tx-resource value sets) | 2,682 | 1,731 | 1.55 | 2,682 / 1,731 | 200/200 | 1.5 / 1.5 | same |
| `sct-inactive-true` | include SCT [inactive = true] (count=10) | 6.5 | 4.2 | 1.54 | 7.0 / 7.3 | 200/200 | 3.9 / 3.8 | same |
| `filters-isa-2` | include SCT [concept is-a 404684003] [concept is-a 64572001] (count=10) | 9.6 | 6.5 | 1.49 | 9.6 / 6.9 | 200/200 | 1.5 / 1.5 | same |
| `refine-site-lung` | include SCT [constraint = < 404684003 : 363698007 = << 39057004] (count=10) | 1.9 | 1.3 | 1.45 | 2.0 / 7.0 | 200/200 | 1.5 / 1.5 | same |
| `mx-lnc-usesupplement-uz` | include LOINC\|2.82 [CLASS = CHEM] (count=1000, useSupplement=https://terminology.dhp.uz/fhir/CodeSystem/lo… (67 chars), displayLanguage=uz) | 54.0 | 37.5 | 1.44 | 61.0 / 59.2 | 200/200 | 139.7 / 139.7 | same |
| `filters-isa-3` | include SCT [concept is-a 404684003] [concept is-a 64572001] [concept is-a 128139000] (count=10) | 2.4 | 1.7 | 1.41 | 2.4 / 2.0 | 200/200 | 1.4 / 1.4 | same |
| `sct-two-isa-intersect` | include SCT [concept is-a 404684003] [concept is-a 64572001] (count=10) | 9.0 | 6.4 | 1.40 | 9.9 / 9.6 | 200/200 | 1.5 / 1.5 | same |
| `xs-self-exclude-isa-373873005` | include SCT [concept is-a 373873005] — exclude SCT [concept is-a 373873005] (count=10) | 1.1 | 0.8 | 1.37 | 1.4 / 1.3 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-105590001` | include SCT [concept is-a 105590001] — exclude SCT [concept is-a 105590001] (count=10) | 1.2 | 0.9 | 1.35 | 1.2 / 1.0 | 200/200 | 0.5 / 0.5 | same |
| `bi-chain-toobig-16` | include vs:big15 (count=10, 16 tx-resource value sets) | 971 | 726 | 1.34 | 971 / 747 | 422/422 | 0.4 / 2.3 | oo-text |
| `sct-ecl-minus` | include SCT [constraint = << 404684003 MINUS << 64572001] (count=10) | 4.7 | 3.7 | 1.27 | 5.2 / 4.6 | 200/200 | 1.4 / 1.4 | same |
| `imp-diamond-14` | include vs:d14-0; vs:d14-1 (count=10, 30 tx-resource value sets) | 30,005 | 24,981 | 1.20 | 30,005 / 24,981 | 503/422 | 0.3 / 59.4 | status |
| `sct-find-minus-dis-o0` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 64572001] (count=10, offset=0) | 4.4 | 3.8 | 1.17 | 4.4 / 5.3 | 200/200 | 1.4 / 1.4 | same |
| `lnc-desig-langs-c1000` | include LOINC [CLASS = CHEM] (count=1000, includeDesignations=True, designation=de-DE, designation=fr-FR, designation=es-ES, designation=it-IT, designation=nl-NL, designation=zh-CN, designation=ru-RU, designation=pt-BR, designation=tr-TR, designation=ko-KR) | 54.6 | 48.1 | 1.13 | 68.3 / 49.0 | 200/200 | 653.1 / 653.1 | same |
| `imp-diamond-10` | include vs:d10-0; vs:d10-1 (count=10, 22 tx-resource value sets) | 26,280 | 23,695 | 1.11 | 26,477 / 23,695 | 200/422 | 2.9 / 57.3 | status,type |

## 2. Requests where Rust takes more than 100 ms

Ranked by Rust's time. CPU is the server's CPU time for the fastest call. RSS growth is the largest over all rounds.

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|--- Rust CPU ms | Rust RSS growth MB |
|---|---|---:|---:|---:|---:|---|---:|---|---:|---:|
| `imp-diamond-14` | include vs:d14-0; vs:d14-1 (count=10, 30 tx-resource value sets) | 30,005 | 24,981 | 1.20 | 30,005 / 24,981 | 503/422 | 0.3 / 59.4 | status | 29,798 | 38 |
| `cmp-root-exclude-1000-isa-repeated` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 1000 includes in all (count=10) | 30,002 | 44.3 | 677.54 | 30,002 / 54.9 | 503/200 | 0.3 / 1.4 | status,type | -29862.3 | 143 |
| `xc-root-exclude-250-isa-c0` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=0) | 30,002 | 31.8 | 943.79 | 30,002 / 31.8 | 503/200 | 0.3 / 0.5 | status,type | 29,884 | 116 |
| `cmp-root-exclude-250-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=10) | 30,002 | 27.4 | 1093.68 | 30,002 / 29.2 | 503/200 | 0.3 / 1.4 | status,type | 29,875 | 184 |
| `cmp-root-exclude-500-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 500 includes in all (count=10) | 30,002 | 34.1 | 879.58 | 30,002 / 36.6 | 503/200 | 0.3 / 1.4 | status,type | 29,882 | 124 |
| `xc-root-exclude-175-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 175 includes in all (count=10) | 30,002 | 33.2 | 902.36 | 30,002 / 46.7 | 503/200 | 0.3 / 1.4 | status,type | 29,886 | 123 |
| `xc-root-exclude-200-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 200 includes in all (count=10) | 30,001 | 26.8 | 1118.46 | 30,001 / 36.4 | 503/200 | 0.3 / 1.4 | status,type | 29,870 | 148 |
| `xc-root-exclude-250-code-includes` | include SCT [concept is-a 138875005] — exclude SCT 1 codes ×250 (count=10) | 30,001 | 285 | 105.22 | 30,001 / 285 | 503/200 | 0.3 / 1.4 | status,type | 29,872 | 112 |
| `xc-root-exclude-225-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 225 includes in all (count=10) | 30,001 | 29.0 | 1035.63 | 30,001 / 29.0 | 503/200 | 0.3 / 1.4 | status,type | 29,871 | 116 |
| `xc-root-exclude-150-isa-c0` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 150 includes in all (count=0) | 30,001 | 34.4 | 870.93 | 30,001 / 34.4 | 503/200 | 0.3 / 0.5 | status,type | -30277.3 | 136 |
| `xc-root-exclude-250-isa-deep` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 9977002]; SCT [concept is-a 9979004]; SCT [concept is-a 9982009]; … 250 includes in all (count=10) | 30,001 | 55.4 | 541.17 | 30,002 / 61.0 | 503/200 | 0.3 / 1.4 | status,type | -29918.2 | 115 |
| `xc-root-exclude-150-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 150 includes in all (count=10) | 30,001 | 25.1 | 1195.30 | 30,001 / 118 | 503/200 | 0.3 / 1.4 | status,type | 29,579 | 194 |
| `cmp-root-exclude-1000-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 1000 includes in all (count=10) | 30,001 | 70.2 | 427.08 | 30,002 / 79.5 | 503/200 | 0.3 / 1.4 | status,type | 29,840 | 122 |
| `bi-chain-toobig-64` | include vs:big63 (count=10, 64 tx-resource value sets) | 30,001 | 724 | 41.42 | 30,001 / 846 | 503/422 | 0.3 / 7.5 | status | 29,880 | 0 |
| `bi-chain-toobig-32` | include vs:big31 (count=10, 32 tx-resource value sets) | 30,001 | 733 | 40.95 | 30,001 / 746 | 503/422 | 0.3 / 4.0 | status | 29,882 | 0 |
| `imp-diamond-10` | include vs:d10-0; vs:d10-1 (count=10, 22 tx-resource value sets) | 26,280 | 23,695 | 1.11 | 26,477 / 23,695 | 200/422 | 2.9 / 57.3 | status,type | 26,164 | 38 |
| `xc-lnc-exclude-250-codes` | include LOINC — exclude LOINC 1 codes ×250 (count=10) | 23,072 | 160 | 144.30 | 23,092 / 201 | 200/200 | 1.2 / 1.2 | same | 22,992 | 36 |
| `sct-ecl-or100` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (1606 chars)] (count=10) | 9,457 | 72.5 | 130.40 | 9,562 / 85.4 | 200/200 | 1.3 / 1.3 | same | 9,421 | 62 |
| `imp-diamond-8` | include vs:d8-0; vs:d8-1 (count=10, 18 tx-resource value sets) | 6,558 | 24,498 | 0.27 | 6,558 / 24,953 | 200/422 | 2.6 / 57.7 | status,type | 6,519 | 16 |
| `ecl-or-desc-70` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (1125 chars)] (count=10) | 4,516 | 45.6 | 99.00 | 4,530 / 57.5 | 200/200 | 1.3 / 1.3 | same | 4,498 | 45 |
| `imp-root-exclude-imported-dis` | include SCT [concept is-a 138875005] — exclude vs:cdis1 (count=10, 2 tx-resource value sets) | 2,682 | 1,731 | 1.55 | 2,682 / 1,731 | 200/200 | 1.5 / 1.5 | same | 2,666 | 131 |
| `imp-root-exclude-imported-finding` | include SCT [concept is-a 138875005] — exclude vs:cfind1 (count=10, 2 tx-resource value sets) | 2,662 | 735 | 3.62 | 2,662 / 735 | 200/422 | 1.5 / 0.7 | status,type | 2,646 | 111 |
| `xi-root-exclude-imported-71388002` | include SCT [concept is-a 138875005] — exclude vs:x71388002 (count=10, 1 tx-resource value sets) | 2,641 | 816 | 3.24 | 2,641 / 872 | 200/200 | 1.5 / 1.5 | same | 2,630 | 116 |
| `xi-root-exclude-imported-373873005` | include SCT [concept is-a 138875005] — exclude vs:x373873005 (count=10, 1 tx-resource value sets) | 2,635 | 435 | 6.06 | 2,636 / 726 | 200/200 | 1.5 / 1.5 | same | 2,624 | 116 |
| `xi-root-exclude-imported-272379006` | include SCT [concept is-a 138875005] — exclude vs:x272379006 (count=10, 1 tx-resource value sets) | 2,634 | 146 | 18.02 | 2,660 / 332 | 200/200 | 1.5 / 1.5 | same | 2,622 | 116 |
| `xi-root-exclude-imported-64572001` | include SCT [concept is-a 138875005] — exclude vs:x64572001 (count=10, 1 tx-resource value sets) | 2,620 | 1,350 | 1.94 | 2,620 / 1,505 | 200/200 | 1.5 / 1.5 | same | 2,607 | 116 |
| `imp-diamond-6` | include vs:d6-0; vs:d6-1 (count=10, 14 tx-resource value sets) | 1,621 | 9,085 | 0.18 | 1,621 / 9,085 | 200/200 | 2.3 / 2.3 | same | 1,615 | 0 |
| `ecl-or-desc-40` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (644 chars)] (count=10) | 1,473 | 27.1 | 54.33 | 1,480 / 31.6 | 200/200 | 1.3 / 1.3 | same | 1,465 | 25 |
| `ecl-or-paren-40` | include SCT [constraint = (<< 118240005 OR << 307824009 OR << 127357005… (646 chars)] (count=10) | 1,462 | 27.6 | 53.06 | 1,462 / 36.7 | 200/200 | 1.3 / 1.3 | same | 1,454 | 22 |
| `ver-find-9-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; … 9 includes in all (count=10) | 1,128 | 82.3 | 13.71 | 1,166 / 82.3 | 422/200 | 0.3 / 2.1 | status,type | 1,109 | 162 |
| `tc-props-find-c10000` | include SCT [concept is-a 404684003] (count=10000, property=*) | 1,118 | 1,554 | 0.72 | 1,197 / 1,654 | 200/200 | 22,794.7 / 22,794.6 | same | 1,111 | 183 |
| `sct-9editions-find-c0` | include SCT\|20240201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; … 9 includes in all (count=0) | 1,106 | 8,821 | 0.12 | 1,236 / 9,655 | 422/422 | 0.3 / 1.1 | oo-text | 1,101 | 214 |
| `ver-find-6-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; … 6 includes in all (count=10) | 1,090 | 77.1 | 14.13 | 1,147 / 83.0 | 422/200 | 0.3 / 2.1 | status,type | 1,084 | 145 |
| `icd11-mms-c10000` | include ICD-11 mms (count=10000) | 1,052 | 4,207 | 0.25 | 1,064 / 4,207 | 200/200 | 3,201.3 / 3,201.3 | same | 1,046 | 31 |
| `bi-chain-toobig-16` | include vs:big15 (count=10, 16 tx-resource value sets) | 971 | 726 | 1.34 | 971 / 747 | 422/422 | 0.4 / 2.3 | oo-text | 966 | 0 |
| `cmp-self-exclude-sct` | include SCT — exclude SCT (count=10) | 885 | 17.8 | 49.66 | 889 / 22.1 | 200/200 | 0.7 / 0.7 | same | 880 | 118 |
| `lnc-3versions-all-c0` | include LOINC\|2.81; LOINC\|2.82; LOINC\|2.83 (count=0) | 883 | 1.0 | 906.06 | 975 / 1.2 | 422/200 | 0.3 / 0.5 | status,type | 879 | 180 |
| `sct-4intl-find` | include SCT\|20240201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20260701 [concept is-a 404684003] (count=10) | 629 | 72.8 | 8.65 | 751 / 89.7 | 200/200 | 2.1 / 2.1 | same | 626 | 139 |
| `imp-wide-union-200` | include vs:w0; vs:w1; vs:w2; … 200 includes in all (count=10, 200 tx-resource value sets) | 626 | 1,233 | 0.51 | 626 / 1,257 | 200/200 | 1.5 / 1.5 | same | 621 | 51 |
| `imp-dis-and-isa-22298006` | include SCT [concept is-a 22298006] vs:cdis1 (count=10, 2 tx-resource value sets) | 619 | 1,491 | 0.41 | 619 / 1,491 | 200/200 | 1.7 / 1.7 | same | 615 | 53 |
| `ver-find-4-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; SCT\|20240201 [concept is-a 404684003] (count=10) | 617 | 83.4 | 7.39 | 673 / 98.7 | 200/200 | 2.1 / 2.1 | same | 613 | 120 |
| `cmp-self-exclude-lnc` | include LOINC — exclude LOINC (count=10) | 529 | 19.8 | 26.71 | 529 / 19.8 | 200/200 | 0.4 / 0.4 | same | 526 | 89 |
| `imp-wide-intersect-200` | include vs:w0,w1,w2… (count=10, 200 tx-resource value sets) | 493 | 3,707 | 0.13 | 495 / 3,718 | 200/200 | 15.6 / 15.5 | same | 490 | 23 |
| `cmp-self-exclude-rx` | include RxNorm — exclude RxNorm (count=10) | 476 | 1.7 | 276.83 | 476 / 6.4 | 200/200 | 0.4 / 0.4 | same | 473 | 91 |
| `icd11-mms-text-a` | include ICD-11 mms (count=10, filter=a) | 458 | 616 | 0.74 | 459 / 752 | 200/200 | 4.1 / 3.7 | codes,expansion-ext | 456 | 21 |
| `ver-dis-4-c10` | include SCT\|20260701 [concept is-a 64572001]; SCT\|20250201 [concept is-a 64572001]; SCT\|20240801 [concept is-a 64572001]; SCT\|20240201 [concept is-a 64572001] (count=10) | 446 | 71.3 | 6.26 | 479 / 81.4 | 200/200 | 2.2 / 2.1 | same | 444 | 58 |
| `tc-find-threshold-100k-c100k` | include SCT [concept is-a 404684003] (count=100000, X-Too-Costly-Threshold: 100000) | 443 | 1,749 | 0.25 | 462 / 1,888 | 200/200 | 9,821.8 / 9,821.7 | same | 440 | 28 |
| `ver-find-3-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003] (count=10) | 418 | 79.7 | 5.24 | 461 / 98.3 | 200/200 | 2.1 / 2.1 | same | 414 | 119 |
| `tc-dis-threshold-100k` | include SCT [concept is-a 64572001] (count=100000, X-Too-Costly-Threshold: 100000) | 415 | 1,454 | 0.29 | 469 / 1,573 | 200/200 | 9,552.1 / 9,552.1 | same | 411 | 96 |
| `imp-diamond-4` | include vs:d4-0; vs:d4-1 (count=10, 10 tx-resource value sets) | 402 | 2,230 | 0.18 | 402 / 2,230 | 200/200 | 2.0 / 2.0 | same | 400 | 0 |
| `xc-find-exclude-250-isa` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=10) | 383 | 8.8 | 43.30 | 543 / 18.6 | 200/200 | 0.5 / 0.5 | same | 380 | 8 |
| `ecl-or-desc-20` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (311 chars)] (count=10) | 368 | 16.7 | 22.06 | 375 / 19.9 | 200/200 | 1.3 / 1.3 | same | 366 | 8 |
| `cmp-root-exclude-1000-same` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 64572001] ×1000 (count=10) | 327 | 51.7 | 6.33 | 362 / 64.6 | 200/200 | 1.4 / 1.4 | same | 325 | 0 |
| `sct-props-many-c1000` | include SCT [concept is-a 404684003] (count=1000, property=parent, property=child, property=inactive, property=moduleId, property=normalForm, property=normalFormTerse, property=sufficientlyDefined, property=effectiveTime, property=363698007, property=116676008, property=*) | 312 | 343 | 0.91 | 335 / 429 | 200/200 | 2,890.9 / 2,890.9 | same | 308 | 41 |
| `tc-lnc-desig-c10000` | include LOINC (count=10000, includeDesignations=True) | 309 | 401 | 0.77 | 321 / 474 | 200/200 | 9,476.8 / 9,476.8 | same | 305 | 108 |
| `imp-chain-big-4` | include vs:cbig3 (count=10, 4 tx-resource value sets) | 291 | 2,723 | 0.11 | 291 / 2,736 | 200/200 | 1.7 / 1.7 | same | 288 | 37 |
| `ndc-text-a` | include NDC (count=10, filter=tablet) | 289 | 0.6 | 491.12 | 325 / 0.8 | 200/422 | 2.9 / 0.4 | status,type | 288 | 73 |
| `xc-dis-exclude-250-isa` | include SCT [concept is-a 64572001] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=10) | 275 | 9.2 | 29.84 | 292 / 64.2 | 200/200 | 0.5 / 0.5 | same | 274 | 14 |
| `cmp-find-exclude-100-codes` | include SCT [concept is-a 404684003] — exclude SCT 100 codes (count=10) | 253 | 98.5 | 2.57 | 258 / 238 | 200/200 | 1.5 / 1.5 | same | 251 | 20 |
| `cmp-find-exclude-1000-codes` | include SCT [concept is-a 404684003] — exclude SCT 1000 codes (count=10) | 249 | 117 | 2.12 | 255 / 163 | 200/200 | 1.4 / 1.4 | same | 247 | 22 |
| `cmp-find-exclude-5000-codes` | include SCT [concept is-a 404684003] — exclude SCT 5000 codes (count=10) | 246 | 306 | 0.80 | 248 / 306 | 200/200 | 1.5 / 1.5 | same | 244 | 0 |
| `sct-ecl-refine-two` | include SCT [constraint = < 404684003 : { 363698007 = *, 116676008 = * }] (count=10) | 231 | 5.9 | 38.84 | 233 / 12.6 | 200/500 | 1.5 / 0.3 | status,type | 230 | 3 |
| `imp-wide-union-50` | include vs:w0; vs:w1; vs:w2; … 50 includes in all (count=10, 50 tx-resource value sets) | 227 | 1,046 | 0.22 | 227 / 1,065 | 200/200 | 1.5 / 1.5 | same | 225 | 51 |
| `refine-two-attrs-dis` | include SCT [constraint = < 64572001 : { 363698007 = *, 116676008 = * }] (count=10) | 225 | 7.0 | 31.99 | 231 / 12.4 | 200/500 | 1.5 / 0.3 | status,type | 224 | 3 |
| `lnc-props-c1000` | include LOINC [CLASS = CHEM] (count=1000, property=COMPONENT, property=PROPERTY, property=TIME_ASPCT, property=SYSTEM, property=SCALE_TYP, property=METHOD_TYP, property=CLASS, property=STATUS, property=ORDER_OBS, property=EXAMPLE_UNITS, property=parent, property=child, property=*) | 205 | 222 | 0.92 | 253 / 286 | 200/200 | 5,460.3 / 5,461.4 | properties,expansion-ext | 202 | 39 |
| `imp-wide-intersect-50` | include vs:w0,w1,w2… (count=10, 50 tx-resource value sets) | 185 | 1,244 | 0.15 | 185 / 1,322 | 200/200 | 4.2 / 4.2 | same | 183 | 23 |
| `ver-find-2-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003] (count=10) | 183 | 78.6 | 2.33 | 225 / 114 | 200/200 | 2.1 / 2.1 | same | 182 | 79 |
| `imp-wide-union-10` | include vs:w0; vs:w1; vs:w2; … 10 includes in all (count=10, 10 tx-resource value sets) | 182 | 1,247 | 0.15 | 182 / 1,249 | 200/200 | 1.5 / 1.5 | same | 180 | 23 |
| `sct-2versions-find` | include SCT\|20250201 [concept is-a 404684003]; SCT\|20260701 [concept is-a 404684003] (count=10) | 182 | 72.9 | 2.49 | 230 / 103 | 200/200 | 2.1 / 2.1 | same | 180 | 65 |
| `tc-desig-find-c10000` | include SCT [concept is-a 404684003] (count=10000, includeDesignations=True) | 175 | 260 | 0.67 | 179 / 329 | 200/200 | 4,321.6 / 4,321.6 | same | 174 | 47 |
| `ecl-and-desc-40` | include SCT [constraint = << 404684003 AND << 404684003 AND << 40468400… (675 chars)] (count=10) | 168 | 13.4 | 12.53 | 168 / 14.8 | 200/200 | 1.4 / 1.4 | same | 167 | 2 |
| `sct-text-root-digit` | include SCT [concept is-a 138875005] (count=10, filter=1) | 167 | 190 | 0.88 | 169 / 226 | 200/200 | 1.5 / 1.5 | same | 166 | 9 |
| `xi-import-64572001` | include vs:x64572001 (count=10, 1 tx-resource value sets) | 167 | 989 | 0.17 | 167 / 1,018 | 200/200 | 1.4 / 1.4 | same | 166 | 26 |
| `imp-core-procedure-and-body-site` | include vs:procedure-code; vs:body-site (count=10) | 162 | 669 | 0.24 | 162 / 679 | 200/200 | 1.7 / 1.6 | same | 161 | 28 |
| `imp-wide-intersect-10` | include vs:w0,w1,w2… (count=10, 10 tx-resource value sets) | 156 | 1,088 | 0.14 | 156 / 1,112 | 200/200 | 1.2 / 1.2 | same | 154 | 23 |
| `icd11-mms-desig-c1000` | include ICD-11 mms (count=1000, includeDesignations=True, displayLanguage=fr) | 153 | 1,567 | 0.10 | 185 / 1,574 | 200/200 | 3,946.8 / 3,969.1 | designations | 152 | 42 |
| `imp-chain-big-1` | include vs:cbig0 (count=10, 1 tx-resource value sets) | 147 | 1,070 | 0.14 | 147 / 1,070 | 200/200 | 1.4 / 1.4 | same | 146 | 37 |
| `refine-two-attrs-ungrouped` | include SCT [constraint = < 404684003 : 363698007 = *, 116676008 = *] (count=10) | 144 | 4.7 | 30.57 | 144 / 5.3 | 200/200 | 1.5 / 1.5 | same | 142 | 0 |
| `ver-dis-2-c10` | include SCT\|20260701 [concept is-a 64572001]; SCT\|20250201 [concept is-a 64572001] (count=10) | 117 | 73.6 | 1.59 | 125 / 85.5 | 200/200 | 2.2 / 2.1 | same | 117 | 17 |
| `refine-site-any-root` | include SCT [constraint = < 138875005 : 363698007 = *] (count=10) | 116 | 6.1 | 18.85 | 116 / 7.4 | 200/200 | 1.4 / 1.4 | same | 115 | 0 |
| `refine-site-any-find` | include SCT [constraint = < 404684003 : 363698007 = *] (count=10) | 112 | 6.0 | 18.63 | 113 / 6.5 | 200/200 | 1.4 / 1.4 | same | 111 | 1 |
| `sct-ecl-refine-any-site` | include SCT [constraint = < 404684003 : 363698007 = *] (count=10) | 110 | 5.6 | 19.50 | 112 / 7.1 | 200/200 | 1.4 / 1.4 | same | 109 | 25 |
| `sct-ecl-dotted` | include SCT [constraint = << 404684003 . 363698007] (count=10) | 109 | 270 | 0.40 | 110 / 274 | 200/200 | 1.5 / 1.5 | same | 108 | 2 |
| `sct-ecl-cardinality` | include SCT [constraint = < 404684003 : [2..*] 363698007 = *] (count=10) | 109 | 243 | 0.45 | 110 / 266 | 200/200 | 1.5 / 1.5 | same | 108 | 0 |
| `rx-text-scd-mg` | include RxNorm [TTY = SCD] (count=10, filter=mg) | 108 | 2,141 | 0.05 | 108 / 2,362 | 200/200 | 2.6 / 2.6 | same | 107 | 0 |
| `xi-import-71388002` | include vs:x71388002 (count=10, 1 tx-resource value sets) | 101 | 660 | 0.15 | 123 / 722 | 200/200 | 1.6 / 1.6 | same | 100 | 55 |

### Where the time goes

These come from the Rust profiles (perfA–perfD). The percentages are self time unless the line says otherwise. Each profile names the requests it covers. Rust frames below SQLite could often not be unwound, so the inclusive lists are partial.

- **More than 128 exclude filters** (`xc-root-exclude-150-isa`, perfA). Self time is mostly SQLite: `sqlite3VdbeExec` 11.7 %, `sqlite3BtreeIndexMoveto` 11.1 %, record compares 7.5 %, `jsonEachColumn`. Inclusive, `sqlite3_step` is 61 %. Then SipHash string hashing and `IndexMap<String, Value>::get_mut` at about 2 % each, and `Edition::matches_native_many` at 2.2 %. With 125 excludes the same request takes 16–17 ms, and nothing in it is SQL-bound.
  - The LOINC form (`xc-lnc-exclude-250-codes`, 23 s) is all per-code catalog work: `catalog::View::candidates` 19.7 % inclusive, `View::source` 11 %, `View::find_resource_arc` 6 %, `compose::Clause::accepts` 5.9 %, `ConceptList::lists` 4.5 %, with SipHash and `String::clone` under them.
  - The cliff is decided in `src/engine/expand/edition_run.rs:97`. The per-request memo of filter sets (`src/edition.rs:1429`) also stops caching after 128 sets.
- **ECL OR of descendants** (`ecl-or-desc-40`, perfB). `BTreeMap<u32>` `IntoIter::dying_next` 20.3 %, `bulk_build_from_sorted_iter` 19.4 %, `btree Iter::next` 15.7 %, `EclOrder::key` 14.4 %, `Cloned<btree::set::Union<u32>>::next` 10.3 %. This is sorted-set union and order work that grows with operands × accumulated size. `ecl-and-desc-40` (40 copies of `<< 404684003` joined by AND, 168 ms, profiled with reuse off) shows the same `BTreeSet` iteration and building, plus `Intersection::next`.
- **Self-exclusion of a whole system** (`cmp-self-exclude-sct`, `cmp-self-exclude-rx`, perfA and perfD). `sqlite3_step` is 60–66 % inclusive, with sorter work (`vdbeSorter*`) and `jsonEachColumn`. The Rust frames that show are `Edition::probe_codes` and `Node::excluded_many`. The codes of the include seem to be read through SQL and then tested one by one. For subtrees the cost grows with subtree size: 131 codes take 0.6 ms, 129k take 4.6 ms and 383k take 17 ms (section 3).
- **Excluding a subtree's own codes** (`cmp-find-exclude-100-codes`, `xc-find-exclude-250-isa`, perfA). `Node::excluded_many::{closure}` has 22.8 % self in the 250 `is-a` case, then `Edition::matches_id` and SQLite. The 100-code case is spent in `HashMap<compose::Key>` rehash and insert and in SQL row reads.
- **One exclude repeated 1000 times** (`cmp-root-exclude-1000-same`, 327 ms against 52 ms for JS). `Edition::exclusion` has 91 % self. The same filter is evaluated again for each of the 1000 copies; the code dedupes only to count the distinct filters.
- **Several versions; LOINC 3 versions with count=0; imports; diamonds and wide unions** (`ver-find-4/6`, `lnc-3versions-all-c0`, `imp-diamond-6`, `imp-wide-union-200`, `imp-chain-big-1`, perfB). These are dominated by materialising keys. In self time: `free` 9–11 %, `HashMap<compose::Key,()>::contains_key` 6–7 %, `RawTable::reserve_rehash` 4–6 %, `insert` 2–3 %, plus SQL row reads (`sqlite3BtreeTableMoveto` 4–8 %). Inclusive Rust frames: `Node::identity`, `expand::keys`, `expand::clause_keys`, `expand::direct`. In the diamond case each path through the import graph is expanded again (time doubles per level), and so it does in JS.
- **Excluding an imported value set** (`xi-root-exclude-imported-272379006`, 2.6 s, perfA and perfD). The time is spread out: SipHash, `Path::hash`, `Formatter::write_str`, `IndexMap::get_mut`, `Edition::filter_contains`, `Clause::accepts`, `catalog::View::source`. This is per-code catalog and string work over the 383k root codes. `imp-dis-and-isa-22298006` (619 ms) has the same `View::source`, `View::matches`, `Path::hash` and `fmt` signature.
- **ECL wildcard refinements** (`refine-two-attrs-dis`, `refine-site-any-find`, `sct-ecl-dotted`, perfD with reuse off). SQLite is 60–75 % (`sqlite3VdbeExec`, `IndexMoveto`, `vdbeRecordCompareInt`). Inclusive frames are `ecl::hierarchy` (43 %), `ecl::refine::Plan::select`, `relations_sql_of` and `Plan::matches`: relationship rows are read for each source concept.
- **Too-costly import chain** (`bi-chain-toobig-16`, perfD). `bitmap::checked_ranges` under `Edition::broad_hierarchy_page` has 53 % self. The hierarchy bitmap of the too-big leaf is scanned again for each level before the refusal.
- **Text search on NDC and RxNorm; ICD-11 text** (`ndc-text-a` 290 ms, `rx-text-scd-mg` 110 ms, `rx-text-tablet` 83 ms, `icd11-mms-text-a` 485 ms, perfC). `text_search::Query::rank` 15–18 %, `Words::dedup_first` 5–7 %, `rank_words`, `word_matches`, plus SQLite FTS5 (`fts5ExprNodeTest_STRING`). Inclusive, `Edition::search_scores` and `sql_page_ids_ordered` are 17 % for NDC: every candidate name is ranked. ICD-11 adds `unicode_normalization::canonical_combining_class` at 12.3 % and SQLite `instr` and `lower` (4–5 % each).
- **Large pages and outputs** (`icd11-mms-c10000` 1.05 s, `lnc-all-c10000` 94 ms, `lnc-props-c1000` 205 ms, `sct-props-many-c1000` 312 ms, `icd11-mms-desig-c1000` 152 ms, `rx-has-ingredient-c1000` 53 ms, perfC). The time is spread over SQL fact reads (`Edition::read_facts_with`, `View::bulk`), `serde_json::Value` building and dropping (`drop_glue<Value>`, `IndexMap::get_mut`, `IndexMap` equality, string hashing) and JSON writing (`format_escaped_str`). `release::encode_extension` and `write_properties` are 5 % for the LOINC properties. No single function stands out.
- **`sct-text-root-digit`** (filter `1` on the SNOMED CT root, 167 ms against 190 ms for JS). SQLite table and index seeks (`sqlite3BtreeTableMoveto` 15 %), reading candidates one row at a time.

## 3. Scaling curves

Each table varies one thing. The ids carry the value that was varied, and the request column shows it.

- **Subtree size** (`curve-subtree`): count 100 costs about 1 ms whatever the size. Count 1000 costs 4.4–5.9 ms, and that is the page, not the subtree. JS grows with subtree size: 2.3 ms for 131 codes and 29 ms for the root at count 100.
- **Offset** (`curve-offset`): Rust is flat at about 1.3 ms from offset 0 to 383,340 on the root, and at 0.4 ms to 534,400 on the whole system. JS is flat at about 29 ms and 22 ms. The text-filtered and `MINUS` pages are flat too.
- **Count** (`curve-count`) is linear: 1, 10, 100, 1000, 5000 and 10000 codes take 0.6, 1.3, 1.9, 5.7, 26 and 50 ms in Rust, and 32, 29, 31, 46, 89 and 154 ms in JS.
- **Includes** (`curve-includes`): N single-code includes cost about 0.02 ms per include in Rust and 0.05 ms in JS. N `is-a` includes cost 0.6 ms for 1, 3 ms for 10, 5 ms for 50 and 19 ms for 228, where JS is level with Rust.
- **Excludes** (`curve-excludes`, `curve-exclude-cliff`): 1, 10, 100, 110 and 125 `is-a` excludes take 13–19 ms. From 150 on, every request times out.
- **Self-exclusion** (`curve-self-exclude`) grows with subtree size, from 0.6 ms to 17 ms. JS stays at 0.8 ms.
- **Imports** (`curve-imports`):
  - A chain of 1–64 imports of a 131-code set takes 0.7–3.5 ms (JS 2.5–43 ms).
  - A chain of a 3,316-code set takes 4.2, 6.2, 16 and 55 ms for depths 1, 4, 16 and 64 (JS 33, 67, 285 and 1,131 ms).
  - A diamond of 2 imports per level doubles per level in both: depths 1, 2, 4, 6, 8 and 10 take 45, 98, 402, 1,621, 6,558 and 26,280 ms in Rust. JS takes 226, 622, 2,230 and 9,085 ms to depth 6, then gives up at its 20 s limit (422).
- **Excluded imports** (`curve-imports-exclude`): about 2.6 s for every import size.
- **ECL OR** (`curve-ecl-or`) is quadratic; see the summary. `OR` of 10 or 100 single concepts takes 0.7 and 5 ms. With 1000 concepts both servers reject the expression as invalid.
- **Versions** (`curve-versions`): about 200 ms per added version of a 129k subtree, and about 110–150 ms per version of a 92k subtree. For a 131-code subtree each version adds 0.3 ms.
- **Refinements** (`curve-refine`): one wildcard attribute takes 84–116 ms whatever the focus (64572001, 404684003 or the root). A value-constrained attribute takes 1.9–2.8 ms. Two wildcard attributes take 144 ms ungrouped and 225 ms grouped.
- **Filters in one include** (`curve-filters`): 1 to 6 `is-a` filters take 0.7, 9.6, 2.4, 1.1 and 0.5 ms. The cost is the intersection of the two largest sets.


#### curve-subtree

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `sct-isa-22298006-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/22298006 count=100 | 0.8 | 1.9 | 0.44 | 1.0 / 5.7 | 200/200 | 13.0 / 13.0 | same |
| `sct-isa-22298006-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/22298006 count=1000 | 0.9 | 2.0 | 0.48 | 1.0 / 5.7 | 200/200 | 17.5 / 17.5 | same |
| `sct-isa-272379006-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/272379006 count=100 | 0.9 | 1.9 | 0.50 | 1.0 / 4.2 | 200/200 | 9.3 / 9.3 | same |
| `sct-isa-272379006-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/272379006 count=1000 | 4.2 | 11.2 | 0.38 | 6.0 / 22.3 | 200/200 | 136.8 / 136.8 | same |
| `sct-isa-363787002-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/363787002 count=100 | 0.9 | 2.7 | 0.32 | 1.0 / 3.9 | 200/200 | 9.1 / 9.2 | same |
| `sct-isa-363787002-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/363787002 count=1000 | 4.5 | 11.4 | 0.40 | 6.2 / 15.8 | 200/200 | 87.2 / 87.2 | same |
| `sct-isa-373873005-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/373873005 count=100 | 0.9 | 3.9 | 0.23 | 1.1 / 5.1 | 200/200 | 10.3 / 10.3 | same |
| `sct-isa-373873005-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/373873005 count=1000 | 4.5 | 12.8 | 0.35 | 6.6 / 19.5 | 200/200 | 97.4 / 97.4 | same |
| `sct-isa-105590001-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/105590001 count=100 | 0.9 | 4.1 | 0.23 | 1.1 / 5.5 | 200/200 | 9.1 / 9.1 | same |
| `sct-isa-105590001-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/105590001 count=1000 | 4.7 | 13.5 | 0.35 | 5.5 / 16.7 | 200/200 | 85.5 / 85.5 | same |
| `sct-isa-123037004-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/123037004 count=100 | 1.0 | 5.0 | 0.19 | 1.4 / 6.6 | 200/200 | 10.2 / 10.3 | same |
| `sct-isa-123037004-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/123037004 count=1000 | 5.2 | 13.4 | 0.39 | 5.9 / 20.8 | 200/200 | 97.1 / 97.1 | same |
| `sct-isa-71388002-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/71388002 count=100 | 1.0 | 6.5 | 0.15 | 1.2 / 10.4 | 200/200 | 10.2 / 10.2 | same |
| `sct-isa-71388002-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/71388002 count=1000 | 4.7 | 15.2 | 0.31 | 5.5 / 17.9 | 200/200 | 99.5 / 99.5 | same |
| `sct-isa-64572001-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/64572001 count=100 | 1.2 | 9.1 | 0.13 | 1.3 / 10.4 | 200/200 | 9.8 / 9.8 | same |
| `sct-isa-64572001-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/64572001 count=1000 | 6.1 | 18.5 | 0.33 | 6.2 / 22.0 | 200/200 | 93.2 / 93.3 | same |
| `sct-isa-404684003-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/404684003 count=100 | 1.3 | 11.9 | 0.11 | 1.3 / 13.4 | 200/200 | 9.5 / 9.6 | same |
| `sct-isa-404684003-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/404684003 count=1000 | 5.2 | 20.9 | 0.25 | 7.0 / 27.2 | 200/200 | 91.8 / 91.9 | same |
| `sct-isa-138875005-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=100 | 2.1 | 30.0 | 0.07 | 2.4 / 33.7 | 200/200 | 9.7 / 9.7 | same |
| `sct-isa-138875005-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=1000 | 6.0 | 38.7 | 0.15 | 8.0 / 48.2 | 200/200 | 89.4 / 89.4 | same |

#### curve-offset

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `sct-isa-root-o0-c10` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=10 offset=0 | 1.4 | 28.8 | 0.05 | 1.4 / 32.8 | 200/200 | 1.5 / 1.5 | same |
| `sct-isa-root-o1000-c10` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=10 offset=1000 | 1.3 | 29.0 | 0.04 | 2.1 / 32.6 | 200/200 | 1.6 / 1.6 | same |
| `sct-isa-root-o10000-c10` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=10 offset=10000 | 1.4 | 28.9 | 0.05 | 1.4 / 33.1 | 200/200 | 1.5 / 1.6 | same |
| `sct-isa-root-o100000-c10` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=10 offset=100000 | 1.4 | 30.4 | 0.04 | 2.5 / 36.1 | 200/200 | 1.7 / 1.7 | same |
| `sct-isa-root-o300000-c10` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=10 offset=300000 | 2.0 | 30.0 | 0.07 | 2.0 / 32.9 | 200/200 | 1.5 / 1.5 | same |
| `sct-isa-root-o383340-c10` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=10 offset=383340 | 1.2 | 29.9 | 0.04 | 2.3 / 32.5 | 200/200 | 1.1 / 1.1 | same |
| `sct-all-o0-c10` | GET url=http://snomed.info/sct?fhir_vs count=10 offset=0 | 0.5 | 22.5 | 0.02 | 1.3 / 30.9 | 200/200 | 1.6 / 1.6 | same |
| `sct-all-o10000-c10` | GET url=http://snomed.info/sct?fhir_vs count=10 offset=10000 | 0.4 | 22.4 | 0.02 | 0.7 / 29.5 | 200/200 | 1.7 / 1.7 | same |
| `sct-all-o100000-c10` | GET url=http://snomed.info/sct?fhir_vs count=10 offset=100000 | 0.4 | 22.3 | 0.02 | 1.4 / 26.3 | 200/200 | 2.0 / 2.0 | same |
| `sct-all-o500000-c10` | GET url=http://snomed.info/sct?fhir_vs count=10 offset=500000 | 0.5 | 21.9 | 0.02 | 0.6 / 29.6 | 200/200 | 4.1 / 0.8 | total,codes,expansion-ext |
| `sct-all-o534400-c10` | GET url=http://snomed.info/sct?fhir_vs count=10 offset=534400 | 0.4 | 22.1 | 0.02 | 2.2 / 22.4 | 200/200 | 1.7 / 0.8 | total,codes,expansion-ext |
| `sct-find-minus-dis-o0` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 64572001] (count=10, offset=0) | 4.4 | 3.8 | 1.17 | 4.4 / 5.3 | 200/200 | 1.4 / 1.4 | same |
| `sct-find-text-o0` | include SCT [concept is-a 404684003] (count=10, offset=0, filter=a) | 1.9 | 56.1 | 0.03 | 2.9 / 88.1 | 200/200 | 1.5 / 1.5 | same |
| `sct-find-minus-dis-o10000` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 64572001] (count=10, offset=10000) | 4.0 | 3.7 | 1.06 | 4.5 / 4.5 | 200/200 | 1.5 / 1.5 | same |
| `sct-find-text-o10000` | include SCT [concept is-a 404684003] (count=10, offset=1000, filter=a) | 6.4 | 57.6 | 0.11 | 6.6 / 76.6 | 200/200 | 1.8 / 1.7 | same |
| `sct-find-minus-dis-o100000` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 64572001] (count=10, offset=100000) | 3.9 | 3.6 | 1.06 | 4.2 / 4.1 | 200/200 | 0.6 / 0.6 | same |
| `sct-find-text-o100000` | include SCT [concept is-a 404684003] (count=10, offset=10000, filter=a) | 1.6 | 53.6 | 0.03 | 1.7 / 79.2 | 200/200 | 0.6 / 0.6 | same |
| `sct-find-minus-dis-o128000` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 64572001] (count=10, offset=128000) | 3.9 | 3.6 | 1.08 | 4.9 / 4.2 | 200/200 | 0.6 / 0.6 | same |
| `sct-find-text-o128000` | include SCT [concept is-a 404684003] (count=10, offset=12800, filter=a) | 1.7 | 53.4 | 0.03 | 1.7 / 61.6 | 200/200 | 0.6 / 0.6 | same |

#### curve-count

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `sct-isa-root-count1` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=1 | 0.6 | 29.2 | 0.02 | 0.7 / 32.8 | 200/200 | 0.7 / 0.7 | same |
| `sct-isa-root-count10` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=10 | 1.2 | 28.9 | 0.04 | 1.3 / 32.8 | 200/200 | 1.5 / 1.5 | same |
| `sct-isa-root-count100` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=100 | 1.8 | 29.9 | 0.06 | 2.6 / 41.5 | 200/200 | 9.7 / 9.7 | same |
| `sct-isa-root-count1000` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=1000 | 6.4 | 42.1 | 0.15 | 6.4 / 47.3 | 200/200 | 89.4 / 89.4 | same |
| `sct-isa-root-count5000` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=5000 | 26.4 | 86.6 | 0.30 | 28.5 / 104 | 200/200 | 451.9 / 451.9 | same |
| `sct-isa-root-count10000` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=10000 | 49.1 | 155 | 0.32 | 54.8 / 324 | 200/200 | 908.0 / 908.1 | same |

#### curve-includes

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `cmp-n1-code-includes` | include SCT 1 codes (count=1000) | 0.6 | 1.1 | 0.53 | 8.2 / 12.5 | 200/200 | 0.5 / 0.5 | same |
| `cmp-n10-code-includes` | include SCT 1 codes ×10 (count=1000) | 0.5 | 1.3 | 0.41 | 0.7 / 5.5 | 200/200 | 1.3 / 1.3 | same |
| `cmp-n100-code-includes` | include SCT 1 codes ×100 (count=1000) | 1.8 | 6.6 | 0.28 | 2.2 / 14.7 | 200/200 | 9.4 / 9.4 | same |
| `cmp-n500-code-includes` | include SCT 1 codes ×500 (count=1000) | 8.6 | 30.2 | 0.28 | 13.1 / 57.7 | 200/200 | 46.0 / 46.0 | same |
| `cmp-n2000-code-includes` | include SCT 1 codes ×2000 (count=1000) | 39.9 | 109 | 0.37 | 41.0 / 114 | 200/200 | 91.7 / 91.7 | same |
| `cmp-one-include-10-codes` | include SCT 10 codes (count=1000) | 0.6 | 1.6 | 0.35 | 0.7 / 2.6 | 200/200 | 1.3 / 1.3 | same |
| `cmp-one-include-100-codes` | include SCT 100 codes (count=1000) | 0.8 | 2.9 | 0.29 | 3.6 / 3.4 | 200/200 | 9.4 / 9.4 | same |
| `cmp-one-include-1000-codes` | include SCT 1000 codes (count=1000) | 6.7 | 21.0 | 0.32 | 6.7 / 21.4 | 200/200 | 91.7 / 91.7 | same |
| `cmp-one-include-5000-codes` | include SCT 5000 codes (count=1000) | 6.7 | 54.5 | 0.12 | 11.0 / 59.7 | 200/200 | 91.7 / 91.7 | same |
| `cmp-n1-isa-includes` | include SCT [concept is-a 118240005] (count=10) | 0.6 | 1.7 | 0.38 | 2.6 / 15.6 | 200/200 | 1.4 / 1.3 | same |
| `cmp-n1-isa-includes-c0` | include SCT [concept is-a 118240005] (count=0) | 0.4 | 0.9 | 0.44 | 0.4 / 2.6 | 200/200 | 0.5 / 0.5 | same |
| `cmp-n10-isa-includes` | include SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 10 includes in all (count=10) | 3.9 | 8.4 | 0.46 | 5.2 / 13.2 | 200/200 | 1.3 / 1.3 | same |
| `cmp-n10-isa-includes-c0` | include SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 10 includes in all (count=0) | 3.0 | 8.2 | 0.37 | 3.3 / 11.3 | 200/200 | 0.5 / 0.5 | same |
| `cmp-n50-isa-includes` | include SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 50 includes in all (count=10) | 5.3 | 11.0 | 0.48 | 5.8 / 17.9 | 200/200 | 1.3 / 1.3 | same |
| `cmp-n50-isa-includes-c0` | include SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 50 includes in all (count=0) | 5.2 | 10.2 | 0.51 | 5.2 / 12.1 | 200/200 | 0.5 / 0.5 | same |
| `cmp-n228-isa-includes` | include SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 228 includes in all (count=10) | 18.3 | 18.7 | 0.98 | 18.3 / 23.1 | 200/200 | 1.3 / 1.3 | same |
| `cmp-n228-isa-includes-c0` | include SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 228 includes in all (count=0) | 18.8 | 18.0 | 1.05 | 18.8 / 22.1 | 200/200 | 0.5 / 0.5 | same |
| `cmp-in-list-10` | include SCT [concept in 404684003,122003,127009,129007,134006,140004,… (72 chars)] (count=10) | 0.5 | 1.7 | 0.32 | 0.5 / 2.3 | 200/200 | 1.4 / 1.4 | same |
| `cmp-in-list-100` | include SCT [concept in 404684003,122003,127009,129007,134006,140004,… (702 chars)] (count=10) | 0.8 | 2.3 | 0.34 | 0.8 / 3.1 | 200/200 | 1.4 / 1.4 | same |
| `cmp-in-list-1000` | include SCT [concept in 404684003,122003,127009,129007,134006,140004,… (7822 chars)] (count=10) | 3.7 | 11.5 | 0.32 | 4.2 / 13.0 | 200/200 | 1.4 / 1.4 | same |
| `cmp-in-list-5000` | include SCT [concept in 404684003,122003,127009,129007,134006,140004,… (42816 chars)] (count=10) | 16.8 | 65.0 | 0.26 | 16.8 / 65.0 | 200/200 | 1.4 / 1.4 | same |

#### curve-excludes

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `cmp-root-exclude-1-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003] (count=10) | 14.3 | 20.1 | 0.71 | 18.3 / 22.0 | 200/200 | 1.4 / 1.4 | same |
| `cmp-root-exclude-10-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 10 includes in all (count=10) | 12.8 | 19.3 | 0.67 | 19.2 / 22.8 | 200/200 | 1.4 / 1.4 | same |
| `cmp-root-exclude-100-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 100 includes in all (count=10) | 17.6 | 23.2 | 0.76 | 18.8 / 26.7 | 200/200 | 1.4 / 1.4 | same |
| `cmp-root-exclude-250-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=10) | 30,002 | 27.4 | 1093.68 | 30,002 / 29.2 | 503/200 | 0.3 / 1.4 | status,type |
| `cmp-root-exclude-500-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 500 includes in all (count=10) | 30,002 | 34.1 | 879.58 | 30,002 / 36.6 | 503/200 | 0.3 / 1.4 | status,type |
| `cmp-root-exclude-1000-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 1000 includes in all (count=10) | 30,001 | 70.2 | 427.08 | 30,002 / 79.5 | 503/200 | 0.3 / 1.4 | status,type |
| `cmp-root-exclude-1000-isa-repeated` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 1000 includes in all (count=10) | 30,002 | 44.3 | 677.54 | 30,002 / 54.9 | 503/200 | 0.3 / 1.4 | status,type |
| `cmp-root-exclude-1000-same` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 64572001] ×1000 (count=10) | 327 | 51.7 | 6.33 | 362 / 64.6 | 200/200 | 1.4 / 1.4 | same |
| `cmp-root-exclude-one-include-of-1000-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept in 404684003,122003,127009,129007,134006,140004,… (7822 chars)] (count=10) | 15.6 | 33.8 | 0.46 | 15.9 / 42.6 | 200/200 | 1.4 / 1.4 | same |
| `cmp-find-exclude-100-codes` | include SCT [concept is-a 404684003] — exclude SCT 100 codes (count=10) | 253 | 98.5 | 2.57 | 258 / 238 | 200/200 | 1.5 / 1.5 | same |
| `cmp-find-exclude-1000-codes` | include SCT [concept is-a 404684003] — exclude SCT 1000 codes (count=10) | 249 | 117 | 2.12 | 255 / 163 | 200/200 | 1.4 / 1.4 | same |
| `cmp-find-exclude-5000-codes` | include SCT [concept is-a 404684003] — exclude SCT 5000 codes (count=10) | 246 | 306 | 0.80 | 248 / 306 | 200/200 | 1.5 / 1.5 | same |
| `cmp-self-exclude-sct` | include SCT — exclude SCT (count=10) | 885 | 17.8 | 49.66 | 889 / 22.1 | 200/200 | 0.7 / 0.7 | same |
| `cmp-self-exclude-sct-root` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 138875005] (count=10) | 17.3 | 1.0 | 17.71 | 23.0 / 1.7 | 200/200 | 0.5 / 0.5 | same |
| `cmp-self-exclude-sct-find` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 404684003] (count=10) | 4.2 | 0.9 | 4.65 | 7.9 / 0.9 | 200/200 | 0.5 / 0.5 | same |
| `cmp-self-exclude-sct-dis` | include SCT [concept is-a 64572001] — exclude SCT [concept is-a 64572001] (count=10) | 3.1 | 0.8 | 3.75 | 3.6 / 1.1 | 200/200 | 0.5 / 0.5 | same |
| `cmp-self-exclude-sct-22298006` | include SCT [concept is-a 22298006] — exclude SCT [concept is-a 22298006] (count=10) | 0.4 | 0.7 | 0.55 | 0.5 / 0.9 | 200/200 | 0.5 / 0.5 | same |
| `cmp-self-exclude-lnc` | include LOINC — exclude LOINC (count=10) | 529 | 19.8 | 26.71 | 529 / 19.8 | 200/200 | 0.4 / 0.4 | same |
| `cmp-self-exclude-rx` | include RxNorm — exclude RxNorm (count=10) | 476 | 1.7 | 276.83 | 476 / 6.4 | 200/200 | 0.4 / 0.4 | same |
| `cmp-root-exclude-finding-o200k` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003] (count=10, offset=200000) | 13.1 | 20.3 | 0.65 | 19.9 / 23.2 | 200/200 | 1.7 / 1.7 | same |
| `cmp-lnc-exclude-chem` | include LOINC — exclude LOINC [CLASS = CHEM] (count=10, offset=100000) | 6.0 | 24.5 | 0.24 | 6.2 / 25.9 | 200/200 | 1.5 / 1.4 | same |

#### curve-imports

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `imp-chain-small-1` | include vs:csmall0 (count=10, 1 tx-resource value sets) | 0.7 | 2.5 | 0.27 | 0.7 / 8.7 | 200/200 | 1.6 / 1.6 | same |
| `imp-chain-small-4` | include vs:csmall3 (count=10, 4 tx-resource value sets) | 0.7 | 3.7 | 0.20 | 0.8 / 7.6 | 200/200 | 1.8 / 1.8 | same |
| `imp-chain-small-16` | include vs:csmall15 (count=10, 16 tx-resource value sets) | 1.3 | 12.5 | 0.10 | 1.4 / 22.5 | 200/200 | 2.8 / 2.8 | same |
| `imp-chain-small-64` | include vs:csmall63 (count=10, 64 tx-resource value sets) | 3.5 | 43.1 | 0.08 | 4.8 / 50.3 | 200/200 | 6.6 / 6.6 | same |
| `imp-chain-mid-1` | include vs:cmid0 (count=10, 1 tx-resource value sets) | 4.2 | 32.7 | 0.13 | 4.5 / 46.2 | 200/200 | 1.4 / 1.4 | same |
| `imp-chain-mid-4` | include vs:cmid3 (count=10, 4 tx-resource value sets) | 6.2 | 66.6 | 0.09 | 6.9 / 79.2 | 200/200 | 1.6 / 1.6 | same |
| `imp-chain-mid-16` | include vs:cmid15 (count=10, 16 tx-resource value sets) | 16.3 | 285 | 0.06 | 16.3 / 303 | 200/200 | 2.6 / 2.5 | same |
| `imp-chain-mid-64` | include vs:cmid63 (count=10, 64 tx-resource value sets) | 54.8 | 1,131 | 0.05 | 55.7 / 1,347 | 200/200 | 6.3 / 6.3 | same |
| `imp-chain-big-1` | include vs:cbig0 (count=10, 1 tx-resource value sets) | 147 | 1,070 | 0.14 | 147 / 1,070 | 200/200 | 1.4 / 1.4 | same |
| `imp-chain-big-4` | include vs:cbig3 (count=10, 4 tx-resource value sets) | 291 | 2,723 | 0.11 | 291 / 2,736 | 200/200 | 1.7 / 1.7 | same |
| `imp-diamond-1` | include vs:d1-0; vs:d1-1 (count=10, 4 tx-resource value sets) | 45.1 | 226 | 0.20 | 45.1 / 240 | 200/200 | 1.5 / 1.5 | same |
| `imp-diamond-2` | include vs:d2-0; vs:d2-1 (count=10, 6 tx-resource value sets) | 97.5 | 622 | 0.16 | 98.0 / 666 | 200/200 | 1.7 / 1.7 | same |
| `imp-diamond-4` | include vs:d4-0; vs:d4-1 (count=10, 10 tx-resource value sets) | 402 | 2,230 | 0.18 | 402 / 2,230 | 200/200 | 2.0 / 2.0 | same |
| `imp-diamond-6` | include vs:d6-0; vs:d6-1 (count=10, 14 tx-resource value sets) | 1,621 | 9,085 | 0.18 | 1,621 / 9,085 | 200/200 | 2.3 / 2.3 | same |
| `imp-diamond-8` | include vs:d8-0; vs:d8-1 (count=10, 18 tx-resource value sets) | 6,558 | 24,498 | 0.27 | 6,558 / 24,953 | 200/422 | 2.6 / 57.7 | status,type |
| `imp-diamond-10` | include vs:d10-0; vs:d10-1 (count=10, 22 tx-resource value sets) | 26,280 | 23,695 | 1.11 | 26,477 / 23,695 | 200/422 | 2.9 / 57.3 | status,type |
| `imp-diamond-14` | include vs:d14-0; vs:d14-1 (count=10, 30 tx-resource value sets) | 30,005 | 24,981 | 1.20 | 30,005 / 24,981 | 503/422 | 0.3 / 59.4 | status |
| `imp-wide-union-2` | include vs:w0; vs:w1 (count=10, 2 tx-resource value sets) | 6.2 | 43.2 | 0.14 | 6.2 / 43.2 | 200/200 | 1.4 / 1.4 | same |
| `imp-wide-intersect-2` | include vs:w0,w1 (count=10, 2 tx-resource value sets) | 13.2 | 34.7 | 0.38 | 13.2 / 38.7 | 200/200 | 0.9 / 0.9 | same |
| `imp-wide-union-10` | include vs:w0; vs:w1; vs:w2; … 10 includes in all (count=10, 10 tx-resource value sets) | 182 | 1,247 | 0.15 | 182 / 1,249 | 200/200 | 1.5 / 1.5 | same |
| `imp-wide-intersect-10` | include vs:w0,w1,w2… (count=10, 10 tx-resource value sets) | 156 | 1,088 | 0.14 | 156 / 1,112 | 200/200 | 1.2 / 1.2 | same |
| `imp-wide-union-50` | include vs:w0; vs:w1; vs:w2; … 50 includes in all (count=10, 50 tx-resource value sets) | 227 | 1,046 | 0.22 | 227 / 1,065 | 200/200 | 1.5 / 1.5 | same |
| `imp-wide-intersect-50` | include vs:w0,w1,w2… (count=10, 50 tx-resource value sets) | 185 | 1,244 | 0.15 | 185 / 1,322 | 200/200 | 4.2 / 4.2 | same |
| `imp-wide-union-200` | include vs:w0; vs:w1; vs:w2; … 200 includes in all (count=10, 200 tx-resource value sets) | 626 | 1,233 | 0.51 | 626 / 1,257 | 200/200 | 1.5 / 1.5 | same |
| `imp-wide-intersect-200` | include vs:w0,w1,w2… (count=10, 200 tx-resource value sets) | 493 | 3,707 | 0.13 | 495 / 3,718 | 200/200 | 15.6 / 15.5 | same |
| `imp-dis-and-isa-22298006` | include SCT [concept is-a 22298006] vs:cdis1 (count=10, 2 tx-resource value sets) | 619 | 1,491 | 0.41 | 619 / 1,491 | 200/200 | 1.7 / 1.7 | same |
| `imp-root-exclude-imported-dis` | include SCT [concept is-a 138875005] — exclude vs:cdis1 (count=10, 2 tx-resource value sets) | 2,682 | 1,731 | 1.55 | 2,682 / 1,731 | 200/200 | 1.5 / 1.5 | same |
| `imp-root-exclude-imported-finding` | include SCT [concept is-a 138875005] — exclude vs:cfind1 (count=10, 2 tx-resource value sets) | 2,662 | 735 | 3.62 | 2,662 / 735 | 200/422 | 1.5 / 0.7 | status,type |
| `imp-import-too-big` | include vs:cfind1 (count=10, 2 tx-resource value sets) | 0.7 | 721 | 0.00 | 0.8 / 936 | 422/422 | 0.4 / 0.8 | oo-text |
| `imp-core-clinical-findings` | include vs:clinical-findings (count=10) | 0.8 | 708 | 0.00 | 0.8 / 744 | 422/422 | 0.4 / 0.7 | oo-text |
| `imp-core-procedure-and-body-site` | include vs:procedure-code; vs:body-site (count=10) | 162 | 669 | 0.24 | 162 / 679 | 200/200 | 1.7 / 1.6 | same |

#### curve-ecl-or

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `ecl-or-desc-2` | include SCT [constraint = << 118240005 OR << 307824009] (count=10) | 0.8 | 1.2 | 0.63 | 9.9 / 25.6 | 200/200 | 1.4 / 1.3 | same |
| `ecl-or-desc-5` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (74 chars)] (count=10) | 17.0 | 9.0 | 1.90 | 19.5 / 17.1 | 200/200 | 1.3 / 1.3 | same |
| `ecl-or-desc-10` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (154 chars)] (count=10) | 85.9 | 11.3 | 7.59 | 86.9 / 15.1 | 200/200 | 1.3 / 1.3 | same |
| `ecl-or-desc-20` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (311 chars)] (count=10) | 368 | 16.7 | 22.06 | 375 / 19.9 | 200/200 | 1.3 / 1.3 | same |
| `ecl-or-desc-40` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (644 chars)] (count=10) | 1,473 | 27.1 | 54.33 | 1,480 / 31.6 | 200/200 | 1.3 / 1.3 | same |
| `ecl-or-desc-70` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (1125 chars)] (count=10) | 4,516 | 45.6 | 99.00 | 4,530 / 57.5 | 200/200 | 1.3 / 1.3 | same |
| `ecl-or-self-10` | include SCT [constraint = 404684003 OR 122003 OR 127009 OR 129007 OR 13… (99 chars)] (count=10) | 0.7 | 1.6 | 0.42 | 0.8 / 5.8 | 200/200 | 1.4 / 1.4 | same |
| `ecl-or-self-100` | include SCT [constraint = 404684003 OR 122003 OR 127009 OR 129007 OR 13… (999 chars)] (count=10) | 5.1 | 7.7 | 0.66 | 5.3 / 20.6 | 200/200 | 1.4 / 1.4 | same |
| `ecl-or-self-1000` | include SCT [constraint = 404684003 OR 122003 OR 127009 OR 129007 OR 13… (10819 chars)] (count=10) | 0.5 | 3.6 | 0.13 | 0.5 / 9.2 | 400/400 | 11.0 / 11.0 | oo-text |
| `ecl-or-desc-10-c0` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (154 chars)] (count=0) | 1.2 | 10.9 | 0.11 | 1.6 / 14.6 | 200/200 | 0.5 / 0.5 | same |
| `ecl-or-paren-10` | include SCT [constraint = (<< 118240005 OR << 307824009 OR << 127357005… (156 chars)] (count=10) | 84.5 | 11.7 | 7.20 | 86.7 / 28.4 | 200/200 | 1.3 / 1.3 | same |
| `ecl-and-desc-10` | include SCT [constraint = << 404684003 AND << 404684003 AND << 40468400… (165 chars)] (count=10) | 41.7 | 11.5 | 3.62 | 42.8 / 13.5 | 200/200 | 1.4 / 1.4 | same |
| `ecl-minus-chain-10` | include SCT [constraint = << 404684003 MINUS (<< 118240005 OR << 307824… (175 chars)] (count=10) | 17.6 | 3.9 | 4.53 | 18.4 / 5.2 | 200/200 | 1.4 / 1.4 | same |
| `ecl-or-desc-40-c0` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (644 chars)] (count=0) | 1.5 | 27.0 | 0.06 | 1.7 / 28.3 | 200/200 | 0.5 / 0.5 | same |
| `ecl-or-paren-40` | include SCT [constraint = (<< 118240005 OR << 307824009 OR << 127357005… (646 chars)] (count=10) | 1,462 | 27.6 | 53.06 | 1,462 / 36.7 | 200/200 | 1.3 / 1.3 | same |
| `ecl-and-desc-40` | include SCT [constraint = << 404684003 AND << 404684003 AND << 40468400… (675 chars)] (count=10) | 168 | 13.4 | 12.53 | 168 / 14.8 | 200/200 | 1.4 / 1.4 | same |
| `ecl-minus-chain-40` | include SCT [constraint = << 404684003 MINUS (<< 118240005 OR << 307824… (665 chars)] (count=10) | 71.0 | 5.5 | 12.94 | 71.0 / 6.6 | 200/200 | 1.4 / 1.4 | same |

#### curve-versions

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `ver-find-1-c10` | include SCT\|20260701 [concept is-a 404684003] (count=10) | 0.9 | 10.9 | 0.08 | 1.2 / 13.1 | 200/200 | 1.4 / 1.4 | same |
| `ver-find-2-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003] (count=10) | 183 | 78.6 | 2.33 | 225 / 114 | 200/200 | 2.1 / 2.1 | same |
| `ver-find-3-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003] (count=10) | 418 | 79.7 | 5.24 | 461 / 98.3 | 200/200 | 2.1 / 2.1 | same |
| `ver-find-4-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; SCT\|20240201 [concept is-a 404684003] (count=10) | 617 | 83.4 | 7.39 | 673 / 98.7 | 200/200 | 2.1 / 2.1 | same |
| `ver-find-6-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; … 6 includes in all (count=10) | 1,090 | 77.1 | 14.13 | 1,147 / 83.0 | 422/200 | 0.3 / 2.1 | status,type |
| `ver-find-9-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; … 9 includes in all (count=10) | 1,128 | 82.3 | 13.71 | 1,166 / 82.3 | 422/200 | 0.3 / 2.1 | status,type |
| `ver-dis-1-c10` | include SCT\|20260701 [concept is-a 64572001] (count=10) | 0.9 | 8.3 | 0.11 | 0.9 / 9.2 | 200/200 | 1.5 / 1.5 | same |
| `ver-22298006-1-c10` | include SCT\|20260701 [concept is-a 22298006] (count=10) | 0.5 | 1.2 | 0.39 | 0.5 / 1.5 | 200/200 | 1.6 / 1.6 | same |
| `ver-dis-2-c10` | include SCT\|20260701 [concept is-a 64572001]; SCT\|20250201 [concept is-a 64572001] (count=10) | 117 | 73.6 | 1.59 | 125 / 85.5 | 200/200 | 2.2 / 2.1 | same |
| `ver-22298006-2-c10` | include SCT\|20260701 [concept is-a 22298006]; SCT\|20250201 [concept is-a 22298006] (count=10) | 0.9 | 3.0 | 0.28 | 1.0 / 9.6 | 200/200 | 2.4 / 2.4 | same |
| `ver-dis-4-c10` | include SCT\|20260701 [concept is-a 64572001]; SCT\|20250201 [concept is-a 64572001]; SCT\|20240801 [concept is-a 64572001]; SCT\|20240201 [concept is-a 64572001] (count=10) | 446 | 71.3 | 6.26 | 479 / 81.4 | 200/200 | 2.2 / 2.1 | same |
| `ver-22298006-4-c10` | include SCT\|20260701 [concept is-a 22298006]; SCT\|20250201 [concept is-a 22298006]; SCT\|20240801 [concept is-a 22298006]; SCT\|20240201 [concept is-a 22298006] (count=10) | 1.2 | 4.7 | 0.25 | 1.4 / 19.5 | 200/200 | 2.7 / 2.7 | same |

#### curve-refine

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `refine-site-lung` | include SCT [constraint = < 404684003 : 363698007 = << 39057004] (count=10) | 1.9 | 1.3 | 1.45 | 2.0 / 7.0 | 200/200 | 1.5 / 1.5 | same |
| `refine-site-any-dis` | include SCT [constraint = < 64572001 : 363698007 = *] (count=10) | 96.4 | 5.1 | 18.81 | 97.3 / 6.4 | 200/200 | 1.5 / 1.4 | same |
| `refine-site-any-find` | include SCT [constraint = < 404684003 : 363698007 = *] (count=10) | 112 | 6.0 | 18.63 | 113 / 6.5 | 200/200 | 1.4 / 1.4 | same |
| `refine-site-any-root` | include SCT [constraint = < 138875005 : 363698007 = *] (count=10) | 116 | 6.1 | 18.85 | 116 / 7.4 | 200/200 | 1.4 / 1.4 | same |
| `refine-morph-any` | include SCT [constraint = < 404684003 : 116676008 = *] (count=10) | 84.2 | 4.8 | 17.73 | 84.2 / 5.2 | 200/200 | 1.5 / 1.5 | same |
| `refine-two-attrs-dis` | include SCT [constraint = < 64572001 : { 363698007 = *, 116676008 = * }] (count=10) | 225 | 7.0 | 31.99 | 231 / 12.4 | 200/500 | 1.5 / 0.3 | status,type |
| `refine-two-attrs-ungrouped` | include SCT [constraint = < 404684003 : 363698007 = *, 116676008 = *] (count=10) | 144 | 4.7 | 30.57 | 144 / 5.3 | 200/200 | 1.5 / 1.5 | same |
| `refine-group-site-lung` | include SCT [constraint = < 404684003 : { 363698007 = << 39057004 }] (count=10) | 2.8 | 1.2 | 2.33 | 2.8 / 2.4 | 200/200 | 1.5 / 1.5 | same |

#### curve-filters

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `filters-isa-1` | include SCT [concept is-a 404684003] (count=10) | 0.7 | 12.5 | 0.06 | 0.8 / 12.5 | 200/200 | 1.4 / 1.4 | same |
| `filters-isa-2` | include SCT [concept is-a 404684003] [concept is-a 64572001] (count=10) | 9.6 | 6.5 | 1.49 | 9.6 / 6.9 | 200/200 | 1.5 / 1.5 | same |
| `filters-isa-3` | include SCT [concept is-a 404684003] [concept is-a 64572001] [concept is-a 128139000] (count=10) | 2.4 | 1.7 | 1.41 | 2.4 / 2.0 | 200/200 | 1.4 / 1.4 | same |
| `filters-isa-4` | include SCT [concept is-a 404684003] [concept is-a 64572001] [concept is-a 128139000] [concept is-a 609623002] (count=10) | 1.1 | 1.1 | 1.03 | 1.1 / 1.3 | 200/200 | 1.4 / 1.4 | same |
| `filters-isa-6` | include SCT [concept is-a 404684003] [concept is-a 64572001] [concept is-a 128139000] [concept is-a 609623002] [concept is-a 414029004] [concept is-a 414916001] (count=10) | 0.5 | 0.9 | 0.52 | 0.5 / 1.0 | 200/200 | 0.5 / 0.5 | same |

#### curve-exclude-cliff

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `xc-root-exclude-110-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 110 includes in all (count=10) | 17.5 | 23.4 | 0.75 | 26.3 / 58.9 | 200/200 | 1.4 / 1.4 | same |
| `xc-root-exclude-125-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 125 includes in all (count=10) | 15.7 | 23.7 | 0.66 | 16.3 / 29.3 | 200/200 | 1.4 / 1.4 | same |
| `xc-root-exclude-150-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 150 includes in all (count=10) | 30,001 | 25.1 | 1195.30 | 30,001 / 118 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-175-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 175 includes in all (count=10) | 30,002 | 33.2 | 902.36 | 30,002 / 46.7 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-200-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 200 includes in all (count=10) | 30,001 | 26.8 | 1118.46 | 30,001 / 36.4 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-225-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 225 includes in all (count=10) | 30,001 | 29.0 | 1035.63 | 30,001 / 29.0 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-250-isa-deep` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 9977002]; SCT [concept is-a 9979004]; SCT [concept is-a 9982009]; … 250 includes in all (count=10) | 30,001 | 55.4 | 541.17 | 30,002 / 61.0 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-250-code-includes` | include SCT [concept is-a 138875005] — exclude SCT 1 codes ×250 (count=10) | 30,001 | 285 | 105.22 | 30,001 / 285 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-find-exclude-250-isa` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=10) | 383 | 8.8 | 43.30 | 543 / 18.6 | 200/200 | 0.5 / 0.5 | same |
| `xc-dis-exclude-250-isa` | include SCT [concept is-a 64572001] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=10) | 275 | 9.2 | 29.84 | 292 / 64.2 | 200/200 | 0.5 / 0.5 | same |
| `xc-root-exclude-150-isa-c0` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 150 includes in all (count=0) | 30,001 | 34.4 | 870.93 | 30,001 / 34.4 | 503/200 | 0.3 / 0.5 | status,type |
| `xc-root-exclude-250-isa-c0` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=0) | 30,002 | 31.8 | 943.79 | 30,002 / 31.8 | 503/200 | 0.3 / 0.5 | status,type |
| `xc-lnc-exclude-250-codes` | include LOINC — exclude LOINC 1 codes ×250 (count=10) | 23,072 | 160 | 144.30 | 23,092 / 201 | 200/200 | 1.2 / 1.2 | same |

#### curve-self-exclude

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `xs-self-exclude-isa-22298006` | include SCT [concept is-a 22298006] — exclude SCT [concept is-a 22298006] (count=10) | 0.6 | 1.1 | 0.56 | 0.6 / 1.8 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-272379006` | include SCT [concept is-a 272379006] — exclude SCT [concept is-a 272379006] (count=10) | 0.6 | 0.8 | 0.70 | 0.6 / 1.1 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-363787002` | include SCT [concept is-a 363787002] — exclude SCT [concept is-a 363787002] (count=10) | 0.7 | 0.9 | 0.83 | 0.7 / 1.1 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-373873005` | include SCT [concept is-a 373873005] — exclude SCT [concept is-a 373873005] (count=10) | 1.1 | 0.8 | 1.37 | 1.4 / 1.3 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-105590001` | include SCT [concept is-a 105590001] — exclude SCT [concept is-a 105590001] (count=10) | 1.2 | 0.9 | 1.35 | 1.2 / 1.0 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-123037004` | include SCT [concept is-a 123037004] — exclude SCT [concept is-a 123037004] (count=10) | 1.6 | 0.8 | 1.96 | 1.8 / 1.0 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-71388002` | include SCT [concept is-a 71388002] — exclude SCT [concept is-a 71388002] (count=10) | 2.1 | 0.8 | 2.53 | 2.1 / 1.0 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-64572001` | include SCT [concept is-a 64572001] — exclude SCT [concept is-a 64572001] (count=10) | 3.2 | 0.9 | 3.65 | 4.6 / 1.2 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-404684003` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 404684003] (count=10) | 4.6 | 0.8 | 5.52 | 6.6 / 1.0 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-138875005` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 138875005] (count=10) | 17.1 | 0.8 | 20.31 | 17.1 / 1.2 | 200/200 | 0.5 / 0.5 | same |

#### curve-imports-exclude

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `xi-root-exclude-imported-272379006` | include SCT [concept is-a 138875005] — exclude vs:x272379006 (count=10, 1 tx-resource value sets) | 2,634 | 146 | 18.02 | 2,660 / 332 | 200/200 | 1.5 / 1.5 | same |
| `xi-import-272379006` | include vs:x272379006 (count=10, 1 tx-resource value sets) | 4.6 | 36.0 | 0.13 | 4.6 / 56.9 | 200/200 | 1.4 / 1.4 | same |
| `xi-root-exclude-imported-373873005` | include SCT [concept is-a 138875005] — exclude vs:x373873005 (count=10, 1 tx-resource value sets) | 2,635 | 435 | 6.06 | 2,636 / 726 | 200/200 | 1.5 / 1.5 | same |
| `xi-import-373873005` | include vs:x373873005 (count=10, 1 tx-resource value sets) | 36.3 | 284 | 0.13 | 36.3 / 330 | 200/200 | 1.5 / 1.5 | same |
| `xi-root-exclude-imported-71388002` | include SCT [concept is-a 138875005] — exclude vs:x71388002 (count=10, 1 tx-resource value sets) | 2,641 | 816 | 3.24 | 2,641 / 872 | 200/200 | 1.5 / 1.5 | same |
| `xi-import-71388002` | include vs:x71388002 (count=10, 1 tx-resource value sets) | 101 | 660 | 0.15 | 123 / 722 | 200/200 | 1.6 / 1.6 | same |
| `xi-root-exclude-imported-64572001` | include SCT [concept is-a 138875005] — exclude vs:x64572001 (count=10, 1 tx-resource value sets) | 2,620 | 1,350 | 1.94 | 2,620 / 1,505 | 200/200 | 1.5 / 1.5 | same |
| `xi-import-64572001` | include vs:x64572001 (count=10, 1 tx-resource value sets) | 167 | 989 | 0.17 | 167 / 1,018 | 200/200 | 1.4 / 1.4 | same |

## 4. Failures, timeouts, memory

Every request where either server timed out or returned 5xx, or where the two status codes differ.

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `bi-chain-toobig-32` | include vs:big31 (count=10, 32 tx-resource value sets) | 30,001 | 733 | 40.95 | 30,001 / 746 | 503/422 | 0.3 / 4.0 | status |
| `bi-chain-toobig-64` | include vs:big63 (count=10, 64 tx-resource value sets) | 30,001 | 724 | 41.42 | 30,001 / 846 | 503/422 | 0.3 / 7.5 | status |
| `cmp-root-exclude-1000-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 1000 includes in all (count=10) | 30,001 | 70.2 | 427.08 | 30,002 / 79.5 | 503/200 | 0.3 / 1.4 | status,type |
| `cmp-root-exclude-1000-isa-repeated` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 1000 includes in all (count=10) | 30,002 | 44.3 | 677.54 | 30,002 / 54.9 | 503/200 | 0.3 / 1.4 | status,type |
| `cmp-root-exclude-250-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=10) | 30,002 | 27.4 | 1093.68 | 30,002 / 29.2 | 503/200 | 0.3 / 1.4 | status,type |
| `cmp-root-exclude-500-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 500 includes in all (count=10) | 30,002 | 34.1 | 879.58 | 30,002 / 36.6 | 503/200 | 0.3 / 1.4 | status,type |
| `imp-diamond-10` | include vs:d10-0; vs:d10-1 (count=10, 22 tx-resource value sets) | 26,280 | 23,695 | 1.11 | 26,477 / 23,695 | 200/422 | 2.9 / 57.3 | status,type |
| `imp-diamond-14` | include vs:d14-0; vs:d14-1 (count=10, 30 tx-resource value sets) | 30,005 | 24,981 | 1.20 | 30,005 / 24,981 | 503/422 | 0.3 / 59.4 | status |
| `imp-diamond-8` | include vs:d8-0; vs:d8-1 (count=10, 18 tx-resource value sets) | 6,558 | 24,498 | 0.27 | 6,558 / 24,953 | 200/422 | 2.6 / 57.7 | status,type |
| `imp-root-exclude-imported-finding` | include SCT [concept is-a 138875005] — exclude vs:cfind1 (count=10, 2 tx-resource value sets) | 2,662 | 735 | 3.62 | 2,662 / 735 | 200/422 | 1.5 / 0.7 | status,type |
| `lnc-3versions-all-c0` | include LOINC\|2.81; LOINC\|2.82; LOINC\|2.83 (count=0) | 883 | 1.0 | 906.06 | 975 / 1.2 | 422/200 | 0.3 / 0.5 | status,type |
| `ndc-text-a` | include NDC (count=10, filter=tablet) | 289 | 0.6 | 491.12 | 325 / 0.8 | 200/422 | 2.9 / 0.4 | status,type |
| `refine-two-attrs-dis` | include SCT [constraint = < 64572001 : { 363698007 = *, 116676008 = * }] (count=10) | 225 | 7.0 | 31.99 | 231 / 12.4 | 200/500 | 1.5 / 0.3 | status,type |
| `sct-ecl-refine-two` | include SCT [constraint = < 404684003 : { 363698007 = *, 116676008 = * }] (count=10) | 231 | 5.9 | 38.84 | 233 / 12.6 | 200/500 | 1.5 / 0.3 | status,type |
| `sct-isa-not-in-refset` | include SCT [concept is-a 404684003] [concept not-in 723264001] (count=10) | 5.9 | 0.7 | 8.10 | 6.4 / 1.1 | 200/422 | 1.4 / 0.4 | status,type |
| `ver-find-6-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; … 6 includes in all (count=10) | 1,090 | 77.1 | 14.13 | 1,147 / 83.0 | 422/200 | 0.3 / 2.1 | status,type |
| `ver-find-9-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; … 9 includes in all (count=10) | 1,128 | 82.3 | 13.71 | 1,166 / 82.3 | 422/200 | 0.3 / 2.1 | status,type |
| `xc-root-exclude-150-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 150 includes in all (count=10) | 30,001 | 25.1 | 1195.30 | 30,001 / 118 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-150-isa-c0` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 150 includes in all (count=0) | 30,001 | 34.4 | 870.93 | 30,001 / 34.4 | 503/200 | 0.3 / 0.5 | status,type |
| `xc-root-exclude-175-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 175 includes in all (count=10) | 30,002 | 33.2 | 902.36 | 30,002 / 46.7 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-200-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 200 includes in all (count=10) | 30,001 | 26.8 | 1118.46 | 30,001 / 36.4 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-225-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 225 includes in all (count=10) | 30,001 | 29.0 | 1035.63 | 30,001 / 29.0 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-250-code-includes` | include SCT [concept is-a 138875005] — exclude SCT 1 codes ×250 (count=10) | 30,001 | 285 | 105.22 | 30,001 / 285 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-250-isa-c0` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=0) | 30,002 | 31.8 | 943.79 | 30,002 / 31.8 | 503/200 | 0.3 / 0.5 | status,type |
| `xc-root-exclude-250-isa-deep` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 9977002]; SCT [concept is-a 9979004]; SCT [concept is-a 9982009]; … 250 includes in all (count=10) | 30,001 | 55.4 | 541.17 | 30,002 / 61.0 | 503/200 | 0.3 / 1.4 | status,type |

- **Rust timeouts (HTTP 503 too-costly at 30 s)**: 15 requests. 12 are more than 128 distinct exclude filters, including `count=0`. 2 are chains of too-costly imports of depth 32 and 64, which JS refuses in 0.7 s. The last is the depth-14 diamond, which JS stops at 20 s with a 422.
- **Rust 422 where JS answers 200**: six or more SNOMED CT versions of a 129k subtree, and three LOINC versions with `count=0`. Both say "Composition requires materializing more than 600000 keys". JS answers both in 1–83 ms.
- **JS 500**: two grouped two-attribute ECL refinements ("Maximum call stack size exceeded").
- **JS 422 where Rust answers 200**:
  - The depth-8 and depth-10 diamond imports. JS stopped at its 20 s limit, and Rust took 6.6 and 26.3 s.
  - NDC text search, which JS does not support.
  - `not-in` on a refset, which JS does not understand (FILTER_NOT_UNDERSTOOD).
  - Excluding an imported set of over 100,000 codes, which JS refuses as too costly.
- **Memory**: the largest RSS growth during one call was 215 MB for Rust and 816 MB for JS, both on `sct-9editions-find-c0` (nine editions' clinical-finding subtrees, refused by both). Next were 194 MB for Rust (`xc-root-exclude-150-isa`) and 481 MB for JS (`imp-chain-mid-64`). Nothing came near 16 GiB. The 100,000-code pages (9.6 MB bodies) grew Rust by 28–96 MB and JS by 218–364 MB.

## 5. Answer differences

Bodies compared after `cmp148` normalisation. Requests where either side timed out or returned 5xx are listed in section 4 instead. I did not chase these differences.

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `icd11-found-o70000` | include http://id.who.int/icd/entity (count=10, offset=70000) | 1.1 | 7,965 | 0.00 | 12.7 / 7,995 | 200/200 | 1.6 / 1.8 | codes |
| `icd11-mms-desig-c1000` | include ICD-11 mms (count=1000, includeDesignations=True, displayLanguage=fr) | 153 | 1,567 | 0.10 | 185 / 1,574 | 200/200 | 3,946.8 / 3,969.1 | designations |
| `icd11-mms-text-a` | include ICD-11 mms (count=10, filter=a) | 458 | 616 | 0.74 | 459 / 752 | 200/200 | 4.1 / 3.7 | codes,expansion-ext |
| `imp-diamond-10` | include vs:d10-0; vs:d10-1 (count=10, 22 tx-resource value sets) | 26,280 | 23,695 | 1.11 | 26,477 / 23,695 | 200/422 | 2.9 / 57.3 | status,type |
| `imp-diamond-8` | include vs:d8-0; vs:d8-1 (count=10, 18 tx-resource value sets) | 6,558 | 24,498 | 0.27 | 6,558 / 24,953 | 200/422 | 2.6 / 57.7 | status,type |
| `imp-root-exclude-imported-finding` | include SCT [concept is-a 138875005] — exclude vs:cfind1 (count=10, 2 tx-resource value sets) | 2,662 | 735 | 3.62 | 2,662 / 735 | 200/422 | 1.5 / 0.7 | status,type |
| `lnc-3versions-all-c0` | include LOINC\|2.81; LOINC\|2.82; LOINC\|2.83 (count=0) | 883 | 1.0 | 906.06 | 975 / 1.2 | 422/200 | 0.3 / 0.5 | status,type |
| `lnc-props-c1000` | include LOINC [CLASS = CHEM] (count=1000, property=COMPONENT, property=PROPERTY, property=TIME_ASPCT, property=SYSTEM, property=SCALE_TYP, property=METHOD_TYP, property=CLASS, property=STATUS, property=ORDER_OBS, property=EXAMPLE_UNITS, property=parent, property=child, property=*) | 205 | 222 | 0.92 | 253 / 286 | 200/200 | 5,460.3 / 5,461.4 | properties,expansion-ext |
| `ndc-all-o0` | include NDC (count=10, offset=0) | 1.0 | 0.8 | 1.17 | 8.3 / 2.1 | 200/200 | 1.4 / 0.4 | total,codes |
| `ndc-all-o100000` | include NDC (count=10, offset=100000) | 1.1 | 0.5 | 1.95 | 5.3 / 0.9 | 200/200 | 1.5 / 0.4 | total,codes |
| `ndc-all-o1000000` | include NDC (count=10, offset=1000000) | 0.9 | 0.5 | 1.64 | 3.1 / 0.7 | 200/200 | 2.0 / 0.4 | total,codes |
| `ndc-text-a` | include NDC (count=10, filter=tablet) | 289 | 0.6 | 491.12 | 325 / 0.8 | 200/422 | 2.9 / 0.4 | status,type |
| `sct-all-o500000-c10` | GET url=http://snomed.info/sct?fhir_vs count=10 offset=500000 | 0.5 | 21.9 | 0.02 | 0.6 / 29.6 | 200/200 | 4.1 / 0.8 | total,codes,expansion-ext |
| `sct-all-o534400-c10` | GET url=http://snomed.info/sct?fhir_vs count=10 offset=534400 | 0.4 | 22.1 | 0.02 | 2.2 / 22.4 | 200/200 | 1.7 / 0.8 | total,codes,expansion-ext |
| `sct-desig-be-c1000-lang` | include SCT\|20231115 [concept is-a 404684003] (count=1000, includeDesignations=True, displayLanguage=fr-BE,nl-BE;q=0.5) | 54.5 | 92.1 | 0.59 | 175 / 114 | 200/200 | 757.6 / 757.7 | designations |
| `sct-isa-not-in-refset` | include SCT [concept is-a 404684003] [concept not-in 723264001] (count=10) | 5.9 | 0.7 | 8.10 | 6.4 / 1.1 | 200/422 | 1.4 / 0.4 | status,type |
| `ver-find-6-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; … 6 includes in all (count=10) | 1,090 | 77.1 | 14.13 | 1,147 / 83.0 | 422/200 | 0.3 / 2.1 | status,type |
| `ver-find-9-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; … 9 includes in all (count=10) | 1,128 | 82.3 | 13.71 | 1,166 / 82.3 | 422/200 | 0.3 / 2.1 | status,type |

- **`sct-all-o500000-c10`, `sct-all-o534400-c10`** (the whole SNOMED CT system, deep offsets). Rust lists 534,402 codes, including the historical tail, and pages into it. JS returns an empty page with total 383,345 past that offset, although its own `count=0` answer says 534,402. Rust is consistent; JS contradicts itself.
- **`sct-isa-not-in-refset`**. Rust applies `concept not-in 723264001`, which is documented as supported for SNOMED CT. JS answers 422 FILTER_NOT_UNDERSTOOD. Rust looks right.
- **`sct-ecl-refine-two`, `refine-two-attrs-dis`** (listed in section 4). JS fails with HTTP 500 and Rust answers. Rust looks right.
- **`sct-desig-be-c1000-lang`** (Belgian edition, `includeDesignations`, displayLanguage `fr-BE,nl-BE;q=0.5`): 3 of 1000 codes differ. Rust adds a French synonym designation. JS has an en-US `preferredForLanguage` designation instead. Unclear which is right.
- **`lnc-props-c1000`** (`property=*` among others): 4 of 1000 codes differ. JS adds an `mdc` property (an ISO 11073 MDC coding) and declares it in the expansion's properties; Rust does not report `mdc`. JS looks more complete.
- **`icd11-mms-desig-c1000`**: 133 of 1000 codes carry the same designations in different multiplicity (duplicates on one side). **`icd11-mms-text-a`** has different codes on the first page of a text search ranked by relevance, and a different expansion extension. **`icd11-found-o70000`** has different codes at offset 70,000 of the Foundation, where the whole-system order differs. Not judged.
- **`ndc-all-*`**: JS answers the whole NDC system with an empty page and total 0. This is the known cs-ndc.js behaviour (docs/edition-providers.md), and Rust lists the 1,049,697 codes. **`ndc-text-a`**: Rust 200, JS 422.
- **`ver-find-6-c10`, `ver-find-9-c10`, `lnc-3versions-all-c0`**: Rust is refused at its 600,000-key bound; see section 4.
- **`imp-diamond-8`, `imp-diamond-10`**: JS gave up at its 20 s limit and Rust answered.
- **`imp-root-exclude-imported-finding`**: Rust excludes an imported value set of over 100,000 codes, and JS refuses it as too costly (`VALUESET_TOO_COSTLY`). Rust's answer is complete. It is unclear whether the import should have been refused.

## 6. What I did not cover

- **R5**: no R5 requests. Every request was R4 `$expand`. There was no `$validate-code` against these value sets, no `$lookup` and no `$subsumes`.
- **Concurrency**: no parallel requests. Every call was serial, so worker contention, queueing and the `too-costly` 503 under overload were not tested.
- **Sessions**: no `cache-id` sessions, no uploaded code systems (`tx-resource` CodeSystems) and no request-local supplements. The only supplement tested was the globally configured uz LOINC supplement, by `displayLanguage` and `useSupplement` (`lnc-supp-uz-c1000`, `mx-lnc-usesupplement-uz`).
- **Hierarchical output**: `excludeNested=false` gave a flat answer on both servers, and no request produced a nested `contains`. `excludeNotForUI`, `activeOnly` with `inactive` filters and ICF were not looked at.
- **Text search**: the text-filter cases were short words, one six-word phrase, non-ASCII words, CJK and a digit. There were no wildcard characters, punctuation-only filters or very long (kilobyte) filters.
- **ECL**: no history supplements (`{{ +HISTORY }}`), concrete-value refinements or very deep nesting.
- **Package-store and THO value sets**: only a sample of big ones (v3-ActCode, jurisdiction, ucum-units/common, languages, observation-codes, clinical-findings, procedure-code, medication-codes, body-site, condition-code). Not every package value set was swept.
- **JS with its cache on**: not measured. Every JS number here is cold. I prepared a run of the 72 requests whose cold JS minimum was over 100 ms (`scripts/cacheon.sh`), but JS could not start: copying its edition files into its terminology cache failed because the disk was full (590 MB free on `/` at the end, not from this task's files).
- **Profiles**: the perf call graphs are partial, because Rust frames under SQLite could not always be unwound. The statements above about where time goes are from self time and the Rust frames that did unwind. The thresholds named in section 2 come from reading the code next to the measured cliff; I did not change them to test.
- **The first compose batch** (`runs/cmp1-superseded`) is not used. Its request list was regenerated with the same ids for different requests. Its big-import findings were measured again as `bi-chain-toobig-*` in extra1.
