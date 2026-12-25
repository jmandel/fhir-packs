# December 14 replay pilot

612 selected operations, including nine complete sessions, a prefix from a tenth and 25 unbound controls. This is a targeted test of replay and specific workloads. It does not estimate fleet-wide performance.

Rust checkout bdcda10, binary SHA-256 3993e14d8a7368936064e23fcdc9a5b6afcad069edf74de064b6309390d6f114. The JS gate used aad63954 on pr489 (1.1.4-snapshot), Node 24.16.0. Production logged 1.2.0. Both local engines used the gate’s editions-r4dev-final manifest, subject to the JS provider differences in setup.json. There was no nginx in the experiment.

| Workload | Calls | Same normalized answers | Session JS / Rust ms | Inline JS / Rust ms |
|---|---:|---:|---:|---:|
| R4 serial | 307 | 302 | 611 / 194 | 1,252 / 249 |
| R4 larger uploads + unbound | 133 | 132 | 256 / 177 | 1,452 / 333 |
| R5 two lanes | 142 | 142 | 289 / 72 | 694 / 185 |
| R4 batch prefix | 30 | 25 | 1,238 / 425 | 30,845 / 422 |

Times are second-pass summed loopback HTTP milliseconds on paired, equivalent 200s only (301, 132, 142 and 25 pairs). The match column also includes equivalent 422s. Pass order was session, full, bare, then reverse, omitting bare for the batch prefix. These are warm observations from one machine. Differences in JIT, caching, provider data and order remain.

**Session reconstruction worked on the sample.** Each engine agreed with its own fully supplied version on all 612 operations. Omitting session state without restoring definitions changed 46 of the 582 negative controls on each side. The 307-call R4 sample went from 0.94 MB of request bodies to 21.37 MB inline.

**Cross-engine differences persisted in both modes.** Four R4 expansions differed on designations for identifier OIDs, including New Brunswick Medicare Number. One expansion returned 200 on JS and 422 on Rust with a v2-0360 version inconsistency. One large-upload case differed on display, and five batch-prefix expansions differed on display and designations. These require adjudication against the intended edition and FHIR semantics.

**Profile JS inline batches next.** Nine CodeSystem batch calls in the 30-call prefix took 1.10 s summed with sessions and 30.72 s inline on JS. Profile resource preparation and per-entry resolution. Full mode supplies every held definition, including potentially unrelated ones. This comparison does not establish the cost of a minimal dependency set.

## Reproduce

The run root is ~/hobby/.agent-scratch/fhirsmith-next/runs/traffic-1214. Use the environment in README.md. Each run has provenance.json, groups.json, summary.json and differences.jsonl. The original pilot index was traffic.db. final.db adds direct resource GETs and was verified against all 801 bounded sessions. The check run repeated the 100-call R4 session against the final index.

```sh
python replay.py "$D/traffic.db" "$D/repeat-r4" --closed --limit -1 --sid 0acfe90b9bddedd04795 --sid 3c8f018979672e0301a2 --sid 42b8fb249c26eff334f6 --sid 56890bbfdd889e2fc961
python replay.py "$D/traffic.db" "$D/repeat-large" --closed --limit -1 --sid 2b87bfab527e87a8ed54 --sid 006a62dd0e99ab21b1b0 --sid 2aa14e5040e04b90cf96 --standalone 25
python replay.py "$D/traffic.db" "$D/repeat-r5" --release r5 --closed --limit -1 --sid e1113e16a93a7d030c95 --sid 027b970038ad903edff3 --clients 2
python replay.py "$D/traffic.db" "$D/repeat-batch" --closed --limit 30 --sid f90e85a5fbe2e26fbb2e --modes session full
```
