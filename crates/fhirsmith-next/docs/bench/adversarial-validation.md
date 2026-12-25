# Adversarial requests outside plain $expand: Rust against cold JS (task 149)

Rust `server-g2` of task 147 (sha256 `dc77e413…`, main `851f047`) against FHIRsmith JS `af19aea4` (sqlite-v2, `task143/js`), same manifest (`task147/runs/t-main-1/manifest-rs.json`, 31 editions, the gate's packages), same request, measured in one batch. Only `$validate-code`, `$lookup`, `$subsumes`, `$translate`, `$compare`, `$batch-validate-code`, search, read, metadata and client-supplied content are covered here. Plain `$expand` of installed content was another agent's area.

## Method

- Scratch: `~/hobby/.agent-scratch/fhirsmith-next/task149` (below `T149`). Scripts are in `T149/scripts`, request sets in `T149/req/*.ndjson` (large bodies in `T149/req/files`), per-batch runs (round-1 bodies of both servers, server logs, pids) in `T149/runs/<batch>`, results in `T149/results/<batch>.ndjson`, logs in `T149/logs`.
- `scripts/batch.sh NAME cold|warm CMD`. It takes `heavy.lock` for the whole batch, up to 590 s, and stops if `/` has less than 1 GB free. It starts Rust on 127.0.0.1:19951 pinned to CPUs 1,7 and JS on 19952 pinned to CPUs 4,10, with idle-priority spinners on 1,4,2 as in task 147. Cold JS is `JS_NOCACHE=1`, which sets `expansionCacheMaxCodes: 1` as in `task142/scripts/js405.py`. Warm JS has its caches on. The batch waits for both `/r4/metadata`, runs CMD and stops both servers. The Rust manifest copy sets `hgvs_validation_url: null`, so no HGVS call can leave the machine. JS runs with the harness's loopback-only preload. In every batch its one blocked outbound attempt was the IANA media-type download at start (`runs/*/js-net-blocked.ndjson`). No request went to a non-loopback host. Each JS start copies the 440 MB NDC database into its run directory, and the copy is deleted when the batch stops.
- `scripts/bench.py OUT REQS…` sends each request to both servers in turn and alternates which server goes first each round. Rounds run over the whole file, so no request is sent twice in a row. It runs 5 rounds, or 3 when the first round took 1 s or more on either server. It records the per-request minimum, round 1 ("first"), status and sizes. The per-request timeout is 120 s; a connection error records whether the process is alive. For round 1 it also records server CPU (the sum of the threads' `schedstat` run time) and RSS before the request and the highest RSS sampled every 20 ms during it. It keeps round-1 bodies and compares them with `scripts/cmp.py`. That script uses task 147's normalisation (drops `timestamp`, `identifier`, `id`, `meta`, `date`, `lastUpdated`, `text`, `fullUrl`, `link` and `diagnostics`), then names the aspects that differ.
- Reproduce one request: `python3 T149/scripts/send1.py http://127.0.0.1:19951 LABEL`. Add `--curl` to get an equivalent curl command with the body written to `req/curl/`. Labels are the first column of every table. Request generators: `scripts/pool.py` reads code pools read-only from the editions into `req/pool.json` (`immutable=1`). `scripts/gen.py` writes the areas `vc`, `vcvs`, `lsub`, `batch`, `search`, `upload` and `patho`, and `scripts/gen2.py` writes the follow-up curves `extra`. `scripts/prof.py` takes perf profiles of the Rust process and `scripts/limits.py` checks the body limits. `scripts/report.py` builds the tables.
- First sight. Requests marked "first" put the round number into the uploaded resources' URLs, so each round is new content to both servers. "repeat" sends identical bytes every round.
- JS memos. Cold JS keeps its filter memos (`library/filter-memo.js`). These are kept only for package value sets and client caches, not for inline value sets. Cold JS also keeps its client caches (cache-id sessions). A warm-JS pass of `vc`, `vcvs` and `lsub` (`results/*-warm.ndjson`) moved JS minima by −9% to +23%, in both directions. The changes above 6% were all on calls under 3 ms, except `vcvs/listed-10000-absent` (1,050 → 952 ms). These operations never read the expansion cache, so all ratios below are against cold JS.
- Repeatability. Rust minima of the same request in different batches agree within 5% (for example `vc/cc-mixed-1000` 142 / 143 / 135 ms, `cc-mixed-5000` 9,145 / 9,082 / 9,113 ms).
- Measurement defect, corrected. In the first passes `batch.sh` took the Rust pid from the `timeout` wrapper, so the Rust CPU and RSS columns and the 16 GB watchdog did not see the server. Rust wall times are unaffected. From the `patho-a` batch on, the pid is the server's. The Rust CPU and RSS of the slow requests were then measured again in a Rust-only batch (section 2). No server was killed, crashed or timed out in any batch. The JS figures were right throughout.

## 1. Requests where Rust is slower than cold JS

Only requests with the same status on both servers and Rust ≥ 0.5 ms are listed, ranked by ratio. The minimum over 5 rounds is shown (3 rounds above 1 s). A ratio above 1 means Rust is slower.

| request | Rust ms | cold JS ms | ratio | status Rust/JS | request | response Rust / JS | answers |
|---|---|---|---|---|---|---|---|
| `extra/cs-_summary=true&_count=100` | 34.5 | 2.6 | 13.004 | 200/200 | 0 B | 69.6 kB / 69.6 kB | same |
| `extra/cs-_elements=url` | 38.0 | 5.0 | 7.534 | 200/200 | 0 B | 328.4 kB / 328.4 kB | same |
| `search/cs-elements` | 39.5 | 5.7 | 6.911 | 200/200 | 0 B | 370.8 kB / 370.8 kB | same |
| `extra/cs-_summary=text` | 38.7 | 8.2 | 4.736 | 200/200 | 0 B | 344.2 kB / 344.2 kB | same |
| `search/cs-all-summary` | 46.1 | 11.6 | 3.964 | 200/200 | 0 B | 679.4 kB / 679.4 kB | same |
| `search/cs-count1000-summary` | 43.5 | 11.6 | 3.755 | 200/200 | 0 B | 679.5 kB / 679.5 kB | same |
| `extra/cmp-listed-30000` | 266 | 78.0 | 3.407 | 200/200 | 1.2 MB | 177 B / 177 B | same |
| `extra/cs-_summary=true` | 43.2 | 13.4 | 3.233 | 200/200 | 0 B | 679.4 kB / 679.4 kB | same |
| `extra/cmp-listed-10000` | 96.1 | 31.5 | 3.051 | 200/200 | 467.6 kB | 225 B / 225 B | same |
| `lsub/cmp-listed-10000` | 81.2 | 27.5 | 2.956 | 200/200 | 397.5 kB | 225 B / 225 B | same |
| `extra/cmp-listed-3000` | 25.8 | 9.5 | 2.713 | 200/200 | 140.5 kB | 225 B / 225 B | same |
| `patho/rep-unknown-param-100000` | 256 | 94.5 | 2.713 | 200/200 | 4.1 MB | 325 B / 325 B | same |
| `patho/rep-property-100000` | 176 | 74.2 | 2.376 | 200/200 | 4.5 MB | 686 B / 686 B | same |
| `lsub/cmp-listed-1000` | 8.0 | 3.5 | 2.289 | 200/200 | 47.1 kB | 225 B / 225 B | same |
| `extra/cmp-listed-1000` | 8.2 | 3.6 | 2.247 | 200/200 | 47.1 kB | 225 B / 225 B | same |
| `extra/ucum-product-4000` | 2.1 | 1.3 | 1.614 | 200/200 | 0 B | 16.2 kB / 33.0 kB | DIFF result,message,display,version,issues |
| `extra/lk-loinc-part-31122` | 367 | 243 | 1.512 | 200/200 | 0 B | 6.4 MB / 6.4 MB | same |
| `extra/lk-loinc-part-12467` | 134 | 89.4 | 1.494 | 200/200 | 0 B | 2.4 MB / 2.4 MB | same |
| `extra/cs-url-rep-500` | 4.4 | 3.0 | 1.449 | 200/200 | 0 B | 37.8 kB / 37.8 kB | same |
| `lsub/lk-loinc-part-uncat` | 370 | 256 | 1.447 | 200/200 | 0 B | 6.4 MB / 6.4 MB | same |
| `extra/lk-loinc-part-12807` | 137 | 97.2 | 1.405 | 200/200 | 0 B | 2.7 MB / 2.7 MB | same |
| `lsub/lk-loinc-part-uncat-children` | 374 | 271 | 1.379 | 200/200 | 186 B | 6.4 MB / 6.4 MB | same |
| `vc/ucum-long-product-2000` | 1.3 | 0.95 | 1.379 | 200/200 | 0 B | 8.2 kB / 17.0 kB | DIFF result,message,display,version,issues |
| `patho/rep-tx-resource-100000` | 2579 | 1873 | 1.377 | 200/200 | 17.9 MB | 325 B / 325 B | same |
| `patho/rep-property-10000` | 11.7 | 8.8 | 1.332 | 200/200 | 450.1 kB | 686 B / 686 B | same |
| `extra/ucum-product-2000` | 1.2 | 1.0 | 1.173 | 200/200 | 0 B | 8.2 kB / 17.0 kB | DIFF result,message,display,version,issues |
| `patho/rep-unknown-param-10000` | 12.3 | 10.6 | 1.159 | 200/200 | 399.0 kB | 325 B / 325 B | same |
| `search/cs-title-snomed` | 2.1 | 2.0 | 1.051 | 200/200 | 0 B | 11.7 kB / 11.7 kB | same |

What the labels are (the generators have the exact bodies). A request size of 0 B is a GET.

- `cs-_summary…`, `cs-_elements…`, `cs-elements`, `cs-all-summary`, `cs-count1000-summary`: `GET /r4/CodeSystem?` with those parameters.
- `cmp-listed-N`: `ValueSet/$compare` of two inline value sets listing N SNOMED CT codes each, half of them shared.
- `rep-unknown-param-N`: `$validate-code` with N unknown parameters. `rep-property-N`: `$lookup` with `property=parent` repeated N times. `rep-tx-resource-N`: N one-concept `tx-resource` code systems.
- `lk-loinc-part-N` and `lk-loinc-part-uncat`: `$lookup` of LOINC parts with N children (LP248770-2 has 31,122).
- `ucum-product-N`: UCUM `m.m.…` with N factors.
- `cs-url-rep-500`: `url=http://loinc.org` repeated 500 times.

Every other request that both servers answered with the same status was faster on Rust: 342 of the 370 such requests (406 distinct requests in all). Most single-code `$validate-code`, `$lookup` and `$subsumes` calls took 0.2–0.5 ms on Rust and 0.5–1.1 ms on JS.

What the profiles show for these (`T149/runs/prof/prof-*.txt`, `perf record -F 1999 -g` on the Rust process over 3–40 repeats; `summary.txt` has the top self and inclusive symbols):

- **CodeSystem search with `_summary` / `_elements`.** Most of the time is serde_json parsing stored resource text into `Value` (`parse_str`, `visit_map`, `from_utf8`, `IndexMap::push_entry`, together about 40% self) and then dropping it (8–10%), before a few fields are projected. The cost is set by the bodies, not by the page: `_count=10` takes 0.8 ms, but `_count=100` takes 34.5 ms because the first 100 include large code systems such as v3-ActCode at 1.3 MB. The unprojected full listing (`search/cs-all`, 13.5 MB) is 81 ms on Rust and 158 ms on JS. JS projects from objects it already holds, so its summary costs 2.6–11.6 ms.
- **`ValueSet/$compare` of listed codes.** 53% of the time is in `char::to_lowercase` (`Map<Chars, to_lowercase>::fold`) and another 5% in `unicode::to_lower`. Strings are lowercased into new allocations (`String::from_iter`, `finish_grow`) during a stable sort of `Value`s in `engine::compare`. The cost is linear in the list size (exponent 0.98–1.01), about 3× JS at every size.
- **LOINC part `$lookup` with tens of thousands of children.** The time is SQLite steps (15%), `IndexMap::get_mut` with SipHash on `&str` keys (9% + 7% + 7%), the `read_facts_with` closure (5%) and hashing `(u32, &str, String)` tuples (3%). The cost is per child, building the JSON property rows of a 6.4 MB answer. It is linear: 898 children take 2.3 ms, 12,467 take 134 ms, 31,122 take 367 ms.
- **Many repeated parameters.**
  - With 100,000 unknown parameters, 35% is `engine::wire::arg` and 15% a glibc string routine (unexported, at libc offset `0x17631d`). `IndexMap::get_mut` takes 11% and `http::duplicates::find` 2.4%. These are repeated scans of the parameter list.
  - Repeated `property` shows the same pattern (19% glibc, 12% `get_mut`, `wire::arg`, `duplicates::find`).
  - With 100,000 `tx-resource` code systems, 46% is `catalog::View::with_params`, a cost per added resource that grows with the number already added (section 3).
- **UCUM products of thousands of factors.** The time is the parser and evaluator (`parse_term`, `eval_with`, `component_from_chunk`, dropping `ucum::parser::Node` 15%) and display rendering. JS stops after 100 terms and answers "invalid", so it does less work (section 5).

## 2. Requests where Rust takes more than 100 ms

Ranked by Rust time (paired minimum). CPU is the server's own CPU time for one request. RSS growth is the highest RSS during the request minus the RSS before it.

| request | Rust ms | cold JS ms | ratio | status Rust/JS | request size | response Rust / JS | answers | Rust CPU ms / RSS growth (first send) | JS CPU ms / RSS growth (round 1) |
|---|---|---|---|---|---|---|---|---|---|
| `vc/cc-mixed-5000` | 9145 | 10831 | 0.84 | 200/200 | 606.2 kB | 33.4 MB / 33.3 MB | DIFF message,issues | not measured | 11168 / +335 MB |
| `extra/cc-mixed-5000` | 9113 | 10690 | 0.85 | 200/200 | 606.2 kB | 33.4 MB / 33.3 MB | DIFF message,issues | 9284 / +41 MB | 11186 / +126 MB |
| `extra/cc-mixed-4000` | 5168 | 8410 | 0.61 | 200/200 | 485.8 kB | 25.2 MB / 25.1 MB | DIFF message,issues | not measured | 8662 / +100 MB |
| `patho/rep-tx-resource-100000` | 2579 | 1873 | 1.38 | 200/200 | 17.9 MB | 325 B / 325 B | same | 3062 / +0 MB | 2195 / +202 MB |
| `extra/cc-mixed-3000` | 1884 | 6112 | 0.31 | 200/200 | 364.1 kB | 13.7 MB / 13.7 MB | DIFF message,issues | 1862 / +20 MB | 6268 / +103 MB |
| `extra/cc-mixed-2000` | 719 | 3990 | 0.18 | 200/200 | 241.8 kB | 7.6 MB / 7.6 MB | DIFF message,issues | 747 / +30 MB | 4135 / +89 MB |
| `extra/cc-rxn-nodisp-4000` | 631 | 992 | 0.64 | 200/200 | 310.7 kB | 295.0 kB / 295.0 kB | same | 649 / +0 MB | 1062 / +15 MB |
| `upload/cs500000-vc-repeat` | 614 | 1389 | 0.44 | 200/200 | 28.8 MB | 278 B / 278 B | same | 1385 / +0 MB | 1802 / +82 MB |
| `upload/cs500000-vc-first` | 576 | 1364 | 0.42 | 200/200 | 28.8 MB | 280 B / 280 B | same | 1393 / +256 MB | 1765 / +82 MB |
| `lsub/lk-loinc-part-uncat-children` | 374 | 271 | 1.38 | 200/200 | 186 B | 6.4 MB / 6.4 MB | same | not measured | 450 / +56 MB |
| `lsub/lk-loinc-part-uncat` | 370 | 256 | 1.45 | 200/200 | 0 B | 6.4 MB / 6.4 MB | same | 1119 / +168 MB | 274 / +33 MB |
| `extra/lk-loinc-part-31122` | 367 | 243 | 1.51 | 200/200 | 0 B | 6.4 MB / 6.4 MB | same | not measured | 316 / +40 MB |
| `upload/cs300000-vc-first` | 326 | 620 | 0.53 | 200/200 | 17.2 MB | 280 B / 280 B | same | 912 / +87 MB | 966 / +85 MB |
| `upload/props10000-lookup-first` | 325 | 574 | 0.57 | 200/200 | 22.3 MB | 5.0 kB / 5.0 kB | same | 231 / +67 MB | 901 / +60 MB |
| `upload/props10000-vc-lang-first` | 306 | 573 | 0.53 | 200/200 | 22.3 MB | 1.0 kB / 1.0 kB | same | 316 / +20 MB | 631 / +44 MB |
| `vcvs/listed-50000-present` | 298 | 21128 | 0.01 | 200/200 | 1.0 MB | 19.5 MB / 19.8 MB | DIFF message | not measured | 21210 / +112 MB |
| `vcvs/listed-50000-absent` | 297 | 20858 | 0.01 | 200/200 | 1.0 MB | 19.5 MB / 19.8 MB | DIFF message | 793 / +127 MB | 21959 / +0 MB |
| `extra/cmp-listed-30000` | 266 | 78 | 3.41 | 200/200 | 1.2 MB | 177 B / 177 B | same | 268 / +0 MB | 103 / +2 MB |
| `patho/rep-unknown-param-100000` | 256 | 95 | 2.71 | 200/200 | 4.1 MB | 325 B / 325 B | same | 361 / +0 MB | 118 / +20 MB |
| `upload/cs300000-vc-repeat` | 218 | 652 | 0.33 | 200/200 | 17.2 MB | 278 B / 278 B | same | 966 / +245 MB | 688 / +109 MB |
| `patho/long-code-10000000` | 187 | 32907 | 0.01 | 200/200 | 10.0 MB | 30.0 MB / 30.0 MB | same | 198 / +109 MB | 33345 / +171 MB |
| `extra/cc-rxn-nodisp-2000` | 186 | 363 | 0.51 | 200/200 | 155.4 kB | 147.7 kB / 147.7 kB | same | 194 / +0 MB | 394 / +7 MB |
| `upload/sess-start-100k` | 182 | 188 | 0.97 | 200/200 | 5.6 MB | 151 B / 151 B | DIFF other-params | 102 / +0 MB | 203 / +16 MB |
| `patho/rep-property-100000` | 176 | 74 | 2.38 | 200/200 | 4.5 MB | 686 B / 686 B | same | 384 / +0 MB | 114 / +17 MB |
| `upload/chain50000-subsumes` | 156 | 202 | 0.77 | 200/200 | 5.6 MB | 85 B / 85 B | same | 184 / +0 MB | 241 / +37 MB |
| `vc/cc-mixed-1000` | 142 | 1932 | 0.07 | 200/200 | 121.2 kB | 2.1 MB / 2.1 MB | DIFF message,issues | 550 / +255 MB | 2101 / +126 MB |
| `extra/lk-loinc-part-12807` | 137 | 97 | 1.41 | 200/200 | 0 B | 2.7 MB / 2.7 MB | same | 143 / +0 MB | 122 / +4 MB |
| `vc/cc-sct-inactive-1000` | 136 | 160 | 0.85 | 200/200 | 59.0 kB | 556.1 kB / 56.0 kB | DIFF message,issues | 383 / +159 MB | 184 / +30 MB |
| `extra/cc-mixed-1000` | 135 | 1941 | 0.07 | 200/200 | 121.2 kB | 2.1 MB / 2.1 MB | DIFF message,issues | not measured | 2149 / +170 MB |
| `extra/lk-loinc-part-12467` | 134 | 89 | 1.49 | 200/200 | 0 B | 2.4 MB / 2.4 MB | same | 140 / +1 MB | 181 / +6 MB |
| `patho/rep-tx-resource-10000` | 122 | 190 | 0.64 | 200/200 | 1.8 MB | 325 B / 325 B | same | 294 / +0 MB | 318 / +16 MB |
| `vc/cc-sct-wrongdisp-1000` | 120 | 207 | 0.58 | 200/200 | 113.5 kB | 1.1 MB / 1.1 MB | same | 345 / +64 MB | 301 / +4 MB |
| `upload/listed-up100000` | 112 | 248 | 0.45 | 200/200 | 7.6 MB | 277 B / 277 B | same | 138 / +0 MB | 292 / +15 MB |
| `upload/chain50000-vv-isa` | 104 | 191 | 0.55 | 200/500 | 5.6 MB | 278 B / 285 B | DIFF status 200/500; DIFF resourceType P | 121 / +0 MB | 517 / +36 MB |
| `upload/cs100000-vv-whole-first` | 102 | 187 | 0.55 | 200/200 | 5.6 MB | 1.0 kB / 1.0 kB | same | 243 / +79 MB | 227 / +34 MB |
| `upload/cs100000-vc-first` | 102 | 186 | 0.55 | 200/200 | 5.6 MB | 278 B / 278 B | same | 177 / +27 MB | 228 / +35 MB |

Rust CPU and RSS come from `results/worst-rs.ndjson`: `scripts/batch-rs.sh` started Rust alone, because there was too little disk for JS's edition copy (section 4), and `scripts/rsmem.py` sent each of these requests three times, in the order shown in `req/worst.ndjson`. The `patho/long-code` row comes from the paired `patho-a` batch. JS CPU and RSS are round 1 of the paired batches.

- CPU is that of the whole process, so it includes background threads. The rows run in the first seconds after start include start-up work; CPU above wall time there means parallel or background work (`lk-loinc-part-uncat` 514 ms wall and 1,119 ms CPU on that first send, against 370 ms in the paired runs).
- **Rust RSS rose from 528 MB at start to 2,502 MB after the 48 requests and did not come down.** The largest steps were `vc/cc-mixed-1000` (+255 MB), `upload/cs300000-vc-repeat` (+245 MB) and `upload/cs500000-vc-first` (+256 MB). This run does not separate allocator retention from the upload index cache (`upload_cache_bytes` 64 MiB of input) from warm-up after start. It needs its own run: repeat one upload many times and watch RSS.


Profile summaries of the top ones (full lists in `T149/runs/prof/summary.txt`):

- **`CodeSystem/$validate-code` with a CodeableConcept of N codings in mixed systems (`cc-mixed-N`)**, 9.1 s at N = 5,000. Both servers emit an issue for every pair of codings from the same system ("This CodeableConcept has the codes … from the same system"), so the answer is quadratic: 2.1 MB at N = 1,000 and 33 MB at N = 5,000 on both. At N = 3,000 the largest self costs are glibc string routines at libc offsets `0x176020` / `0x176036` / `0x17631d` (memcmp or memmove variants, about 39% together), `validate::check_codings::{closure#2}` (8%) and `wire::field` (4.5%). The pairwise loop in `check_codings` grows faster than the answer. At N = 1,000, SQLite fact reads (13%), `wire::field` (7%) and `validate_request` (4%) dominate. Rust is 14× faster than JS at N = 1,000 but only 1.2× faster at N = 5,000. On the measured curve it overtakes JS at about 5,500–6,000 codings (section 3).
- **`patho/rep-tx-resource-100000`**, 2.6 s, 17.9 MB of `tx-resource`. 46% is in `catalog::View::with_params` (see section 1).
- **Large uploaded code systems (`upload/cs500000-*`, `props10000-*`, `cs300000-*`)**, 0.3–0.6 s, 0.42–0.57 of JS. The time is the JSON parse (`json_parse` `deserialize_any`, 8–10%), `Indexed::walk_concepts` (7% self, 15% inclusive), SHA-256 of the content (4.5%), `duplicates::find` (4%), SipHash and drops. Time is linear in concepts, about 1.15 µs per concept at 500k, and the same for first sight and repeat (577 / 614 ms at 500k). The repeated identical upload is not served from the upload index: the request re-parses and re-hashes. Within a session (`sess-*`), the uploaded 100k code system is used in 0.3 ms per request. Re-sending the same 5.6 MB `tx-resource` inside that session costs 10 ms on Rust and 183 ms on JS.
- **`vcvs/listed-50000-absent`** (inline compose of 37,000 listed SNOMED codes, 25,000 of them absent from the code system), 297 ms against 20.9 s on JS. The answer carries 25,002 issues (19.5 MB). The time is building and serialising those issues: `format_escaped_str` 9%, `Value` clones 12% inclusive, drops 13% inclusive, `validate::issue` 6%.
- **`lsub/lk-loinc-part-uncat`**: see section 1.
- **`batch/vs-isa-1000`**, 75 ms (JS 180). This is SQLite (23% inclusive) and `Value` clone and free, with no hot spot.

## 3. Scaling curves

Each curve varies one dimension. Values are minima in ms, Rust / JS. The exponent is the log-log slope from the previous point, Rust / JS, where 1.0 is linear. **Bold** marks super-linear growth (slope above 1.2 over a decade or more, or above 1.5 between neighbours).

| dimension (labels) | points: size = Rust / JS ms (slope Rust / JS) | verdict |
|---|---|---|
| CodeableConcept codings, mixed SCT/LOINC/RxNorm with displays (`vc/cc-mixed-N`, `extra/cc-mixed-N`) | 1 = 0.25 / 0.51; 10 = 0.87 / 18.6; 100 = 7.0 / 186; 1,000 = 135 / 1,941 (1.28 / 1.02); 2,000 = 719 / 3,990 (**2.41** / 1.04); 3,000 = 1,884 / 6,112 (**2.38** / 1.05); 4,000 = 5,168 / 8,410 (**3.51** / 1.11); 5,000 = 9,113 / 10,690 (**2.54** / 1.08) | **Rust super-linear (about N^2.5 above 1,000); JS linear.** The answer is quadratic on both (2.1 MB → 33 MB). |
| CodeableConcept codings, one system without displays (`extra/cc-rxn-nodisp-N`) | 500 = 23.4 / 82; 1,000 = 63.5 / 159 (**1.44** / 0.96); 2,000 = 186 / 372 (**1.55** / 1.23); 4,000 = 631 / 1,002 (**1.76** / 1.43) | **super-linear on both, worse on Rust** |
| CodeableConcept, same coding repeated (`vc/cc-sct-same-N`) | 10 = 0.39 / 1.6; 100 = 1.7 / 12.2; 1,000 = 49.3 / 146 (**1.47** / 1.08) | **Rust super-linear** |
| CodeableConcept, unknown codes (`vc/cc-sct-unknown-N`) | 10 = 0.47 / 1.8; 100 = 2.4 / 15.3; 1,000 = 55 / 243 (**1.36** / 1.20) | **slightly super-linear on both** |
| CodeableConcept, wrong displays / inactive (`cc-sct-wrongdisp-N`, `cc-sct-inactive-N`) | wrong display 1,000 = 120 / 207 (1.12 / 1.09); inactive 1,000 = 136 / 160 (1.06 / 1.06) | linear |
| ValueSet CodeableConcept against is-a 404684003 (`vcvs/cc-isa-finding-N`) | 10 = 1.2 / 3.2; 100 = 6.5 / 21.7; 1,000 = 92 / 260 (1.15 / 1.08) | linear |
| `$batch-validate-code` entries (mixed, same code, all invalid, against is-a) | 10 → 100 → 1,000: 0.9 → 4.6 → 43 (mixed), 0.6 → 2.4 → 22.5 (same), 0.5 → 2.3 → 24 (invalid), 1.1 → 7.4 → 75 (is-a); JS 2–4× those, slopes 0.97–1.07 | linear. 1,001 and 10,000 entries: Rust 413 (section 4); JS 0.67–1.87 s at 10,000, still linear |
| Inline compose with N listed SNOMED codes, half absent (`vcvs/listed-N-absent`) | 100 = 0.65 / 2.4; 1,000 = 3.0 / 22; 10,000 = 54 / 1,050 (1.26 / **1.67**); 50,000 = 297 / 20,858 (1.06 / **1.86**) | **JS super-linear**, Rust near-linear. Above 10,000 the "present" variant is really absent, because the pool held only 12,000 codes. |
| `concept in` filter of N codes (`vcvs/filter-in-N`) | 100 = 0.49 / 1.2; 1,000 = 1.6 / 5.0; 10,000 = 12.1 / 43; 50,000 = 37 / 118 | linear (both) |
| `$translate` with an inline or `tx-resource` ConceptMap of N elements, last code (`lsub/tr-inline-N`, `tr-txres-N`) | 100 = 0.31 / 0.67; 1,000 = 1.3 / 1.9; 10,000 = 13.8 / 15.8; 50,000 = 75 / 76 (tx-resource 90 / 102) | linear; Rust and JS about equal at large N |
| `$compare` of listed value sets (`cmp-listed-N`) | 100 = 0.83 / 1.0; 1,000 = 8.2 / 3.6; 3,000 = 25.8 / 9.5; 10,000 = 96 / 31.5; 30,000 = 266 / 78 | linear on both; Rust about 3× JS (section 1) |
| LOINC part `$lookup` by number of children (`extra/lk-loinc-part-N`) | 898 = 2.3 / 4.6; 12,467 = 134 / 89; 12,807 = 137 / 97; 31,122 = 367 / 243 | linear; Rust 1.4–1.5× JS above about 10,000 children |
| SNOMED CT `$lookup` by children (`lk-sct-fanout`, 88878007 `child`) | 1,509 = 10.4 / 16.5; 3,042 = 16.4 / 23.9 | linear |
| Uploaded flat code system, `$validate-code` of the last code (`upload/csN-vc-first`) | 1k = 1.2 / 2.8; 10k = 9.9 / 17.9; 100k = 102 / 186; 300k = 326 / 620; 500k = 577 / 1,364 (1.10 / 1.48) | linear on Rust; JS slightly super-linear at the top |
| same, identical bytes again (`csN-vc-repeat`) | 100k = 67 / 186; 300k = 218 / 653; 500k = 614 / 1,389 | linear; Rust repeat no cheaper than first sight at 500k (28.8 MB) |
| Uploaded code system with 20 properties and 10 designations per concept (`upload/propsN-*`) | 1k = 31 / 54; 3k = 94 / 166; 10k = 325 / 574 | linear |
| Nested `concept` hierarchy depth (`upload/nestD-*`) | 10 = 0.3 / 1.0; 50 = 0.5 / 1.6; 100: Rust 400, JS 200 (3.9 ms); 200–3,000: 400 on both | limit (section 4) |
| `parent`-property chain depth (`upload/chainD-*`) | subsumes root/leaf 100 = 0.6 / 1.0; 1,000 = 2.5 / 3.5; 10,000 = 26 / 34; 50,000 = 156 / 202. is-a membership 10,000 = 20 / JS 500; 50,000 = 104 / JS 500 | linear on Rust; JS fails at depth 10,000 (section 4) |
| Value sets importing value sets K deep (`upload/importsK-vv`) | 1 = 0.4 / 1.4; 5 = 0.4 / 1.0; 20 = 0.6 / 1.4; 50 = 0.9 / 2.6; 100: Rust 400 | linear; limit at 100 |
| LOINC supplement with N designations (`upload/sup-loincN-vc`) | 100 = 0.8 / 1.6; 1,000 = 1.9 / 3.5; 10,000 = 16 / 30 | linear |
| Listed codes of an uploaded code system, half absent (`upload/listed-upN`) | 1k = 1.4 / 3.2; 10k = 10.4 / 25; 100k = 112 / 248 | linear |
| Repeated unknown parameters (`patho/rep-unknown-param-N`) | 100 = 0.5 / 1.1; 1,000 = 1.3 / 1.8; 10,000 = 12.3 / 10.6; 100,000 = 256 / 94.5 (**1.32** / 0.95) | **Rust super-linear** |
| Repeated `property` in `$lookup` (`patho/rep-property-N`) | 100 = 1.0 / 1.6; 1,000 = 1.5 / 1.5; 10,000 = 11.7 / 8.8; 100,000 = 176 / 74 (**1.18** / 0.93) | Rust mildly super-linear |
| Repeated `tx-resource` (one-concept code systems, `patho/rep-tx-resource-N`) | 100 = 1.0 / 2.6; 1,000 = 9.6 / 17.8; 10,000 = 122 / 190 (**1.10**); 100,000 = 2,579 / 1,873 (**1.32** / 0.99) | **Rust super-linear** (`View::with_params`) |
| Repeated `displayLanguage` (`patho/rep-displayLanguage-N`) | 10,000 = 8.5 / 16.9; 100,000 = 90 / 169 | linear |
| Code length (`patho/long-code-N`, SNOMED CT) | 1k = 0.5 / 1.3; 100k = 1.0 / 105; 1M = 9.2 / 1,861 (1.0 / **1.25**); 10M = 187 / 32,907 (**1.31** / **1.25**) | **JS strongly super-linear (33 s at 10 MB)**; Rust mildly at 10 MB |
| Display length (`patho/long-display-N`) | 1M = 5.8 / 37.5; 10M = 80 / 790 | Rust linear; JS 1.32 |
| Leading whitespace (`patho/ws-lead-N`) | 1M = 2.4 / 5.9; 20M = 61 / 145 | linear |
| Regex filter length (`patho/long-regex-N`) | 1k = 0.4 / 1.6; 100k: Rust 422, JS 11.8; 1M: Rust 422, JS 111 | limit (section 4) |
| CodeSystem search page size with `_summary=true` | `_count=10` = 0.75 / 2.3; 100 = 34.5 / 2.6; all = 46 / 11.6 | step at the large resources (section 1) |
| UCUM `m.m.…` factors (`extra/ucum-product-N`) | 250 = 0.54 / 1.1; 1,000 = 0.75 / 0.85; 2,000 = 1.2 / 1.0; 4,000 = 2.1 / 1.3 | linear; JS answers invalid after 100 terms |

## 4. Failures, timeouts, memory and limits

There was no timeout and no crash. JS never passed 16 GB; its worst RSS growth in one request was 335 MB (`vc/cc-mixed-5000`). The watchdog missed the Rust server in the first passes (Method). In the Rust-only rerun of the heaviest requests, Rust RSS peaked at 2.5 GB, and it kept growing across requests (section 2). The slowest single answer was JS's 33 s for a 10 MB code (`patho/long-code-10000000`; Rust 187 ms). The 5xx answers and the limits that were hit:

| request | Rust | JS | note |
|---|---|---|---|
| `extra/vs-name-rep-2` … `-1000` (`ValueSet?name=x0&name=x1…`, a repeated search parameter, from 2 copies) | **500** `exception` "Search parameter must have string name and value properties", 0.2–0.7 ms | **500**, same text | a 5xx on both for any repeated string search parameter; `CodeSystem?url=…&url=…` is fine (200) |
| `search/vs-many-params`, `extra/vs-name-rep-2000` (2,000 copies, about 16 kB URL) | 500 | 431 (Node's header size limit) | |
| `extra/cs-url-rep-1000`, `-2000` | 200 (8.4 / 19.2 ms) | 431 | |
| `patho/get-long-url-100k`, `get-many-params-10k`, `get-rep-property-10000` | 414 | connection reset with no answer | |
| `patho/get-rep-property-100000`, `accept-language-10k` (30 kB `Accept-Language`) | 431 / 400 | reset / 431 | |
| `batch/*-1001`, `batch/*-10000` | **413** in 2.4–35 ms (`max_batch_entries` 1,000, as documented) | 200; 10,000 entries in 0.67–1.87 s | documented limit behaves as documented; JS has none |
| `patho/body-33mb`, `patho/ws-lead-40000000`, `limits.py` "33MiB+1" and "40MB content-length" | **413** sent at once from the `Content-Length`, with the connection closed. A client still writing sees EPIPE (Python's `http.client` reported `BrokenPipeError`); the raw socket in `limits.py` read the 413. | 200 after reading 33–40 MB (282–371 ms) | `max_request_bytes` 32 MiB as documented |
| `limits.py` "40MB chunked" | 413 after 34 MB read (74 ms) | 200 | as documented |
| `limits.py` "stall 12s" (100 bytes, then nothing for 12 s) | **408** at 12.0 s | waits, then 200 when the rest arrives | `body_timeout_seconds` 10 as documented |
| `limits.py` "32KiB/s for 14s" | **408** | no limit; still waiting at the client's 60 s read timeout | `body_min_bytes_per_second` as documented |
| `patho/deep-json-129` … `-100000` (nested arrays in an `extension` value), `deep-ext-100` … (nested `extension`) | **400** "Invalid JSON: recursion limit exceeded" | 200 | serde_json's 128-level limit; JSON up to 100 levels deep was accepted (`deep-json-100`) |
| `upload/nest100-*` (a CodeSystem whose `concept`s nest 100 deep) | **400** "recursion limit exceeded" | 200 | the JSON limit stops a legal resource. JS's own limit is 100 levels of concept ("concept is nested more than 100 levels deep") and Rust's falls at about 60. |
| `upload/nest200-*` … `nest3000-*` | 400 (JSON) | 400 (100 levels) | both refuse, with different messages |
| `upload/imports100-vv` (100 value sets importing each other) | **400** "ValueSet imports exceed 100 levels" | 200 | Rust limit |
| `upload/chain10000-vv-isa`, `chain50000-vv-isa` (is-a membership in an uploaded 10,000- / 50,000-deep `parent` chain) | 200, 20 / 104 ms | **500** "Maximum call stack size exceeded" | JS fails; Rust answers |
| `patho/long-regex-100000`, `-1000000` (a `display regex` filter of 100k / 1M characters) | **422** in 10 / 99 ms | 200 | Rust regex size limit |
| `patho/uni-lone-surrogate` (`𐀀\ud800` in a code) | 400 | 200 | Rust rejects an unpaired surrogate escape as invalid JSON |
| `extra/invalid-utf8-*`, `bom-body`, `patho/empty-body`, `not-json` | 400 | 400 | agree (OperationOutcome text differs for `not-json`) |
| `batch/bundle-batch-10`, `-100-post` (`POST /r4` with a `Bundle` of type batch) | 301 | 301 | neither serves a FHIR batch at the base |

Environment during the run. `/` stood between 0.7 and 2.3 GB free (100% used) from about 09:00 on, from other work. The first `patho-a` batch could not start: Rust reported "database or disk is full" and the JS edition copy failed. `batch.sh` has stopped at under 1 GB free since then, and `patho-a` was rerun later.

## 5. Answer differences

These are requests with the same status on both servers whose normalised bodies differ. Differences in server identity (`metadata`, `TerminologyCapabilities`) and the session `cache-id` value are expected and left out.

| request | Rust | JS | which looks right |
|---|---|---|---|
| `vc/cc-sct-inactive-10/100/1000` (CodeableConcept of N inactive SNOMED codes) | one "has a status of inactive" warning for each coding (10 / 100 / 1,000) | a warning for the first coding only | Rust reports every inactive coding. JS appears to stop at the first. Unclear which is intended. |
| `vc/cc-mixed-100/1000/5000`, `extra/cc-mixed-*` | in addition to the pairwise same-system issues (same on both), a `DEPRECATED_CONCEPT_FOUND` warning for each deprecated LOINC code (10 at N = 1,000) | no deprecated warnings in a CodeableConcept | Rust is consistent with single-code validation of a deprecated code. Needs checking against JS's single-code answer. |
| `vc/ucum-nested-200`, `extra/ucum-nested-1000/2000`, `ucum-product-250` … `4000`, `vc/ucum-long-product-2000` | `result` true, the expression valid | `result` false: "The unit has more than 100 terms and brackets at character 201" | Rust follows the UCUM grammar; JS applies a deliberate 100-term guard. |
| `vcvs/listed-*-absent`, `vcvs/filter-in-*`, `vcvs/listed-50000-present` | "The value set '(inline)' is not valid: …" | "The value set '(unidentified)' is not valid: …" | wording only; JS's word for an anonymous value set |
| `search/cm-all` (`ConceptMap?_count=1000`), entry `ConceptMap/core-102` | keeps `product` on `unmatched` targets as in the package | drops `product` | Rust preserves the package content |
| `upload/nest200` … `nest3000` (both 400) | "Invalid JSON: recursion limit exceeded" | "concept is nested more than 100 levels deep" | both refuse; JS's message is more useful |
| `patho/not-json` (both 400) | its own OperationOutcome text | a different text | wording |
| `patho/filter-long-text-1m` (`is-a` on a 1,000,000-digit code) | same result; message differs | | not chased |

## 6. Not covered

- The R5 endpoint (`/r5`), XML bodies, `$closure` and the system-level operation routes JS offers (`/r4/$validate-code` and others). Rust does not list those routes.
- Concurrency: every measurement is one request at a time. The admission queue, `max_body_reads` and `max_body_memory_bytes` under parallel load were not exercised, and neither was `upload_cache_bytes` eviction under many sessions.
- Supplements on SNOMED CT, uploaded supplements of uploaded code systems, ECL beyond the two implicit forms used, and the other installed editions' languages, which were used only through the NL edition.
- Warm-JS passes of `batch` and `upload-a`. `batch` was lost when its queue hit the two-hour limit. `upload-a` and a paired rerun of the slow requests refused to start because `/` had under 1 GB free. The warm passes that did run (`vc`, `vcvs`, `lsub`) showed no effect on these operations.
- What makes Rust's RSS grow (section 2).
- A JS profile. Only Rust was profiled. The JS slowdowns noted here (long codes, listed value sets, chains) are measured but not explained.
- CPT was skipped entirely, as instructed.
