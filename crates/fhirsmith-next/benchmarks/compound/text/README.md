# Text search within an anonymous ValueSet

This experiment runs ordinary R4 and R5 HTTP expansions with anonymous ValueSets. It compares the selected Rust engine at `64d98f7`, a control that always ranks the edition-wide query and caches that ranking, and the proposed executor for restricted text windows. The comparator and candidate patches are both relative to the same Rust revision.

The 23 inputs include broad and narrow SNOMED hierarchies, finding-site relationships, numeric code prefixes, multilingual requests, multiword queries and three mixed SNOMED/LOINC sets. Inputs are tuples of label, text, requested language, property, operator and value. A seventh field, when present, places the LOINC chemistry clause first or last.

The independent reference computes the global text order with the pinned FHIRsmith JavaScript implementation at `32e35f4d7aac726148d812155359467cd7d6c48b`. Raw SNOMED relationship rows determine scope. Raw LOINC CLASS links determine chemistry membership. Within SNOMED scopes of at most 4,000 concepts, the oracle additionally reads every active description directly to check text membership. It checks all returned codes, totals and page order. The three-arm HTTP comparison checks status and all remaining fields after normalizing generated expansion timestamps, generated UUIDs and recognized timing diagnostics. [Oracle](oracle.cjs) · [Inputs](cases.json) · [Measured comparison](aggregate.json)

Use a Linux host, Rust, Python 3.11 or later, and Node 24 with the pinned FHIRsmith checkout's dependencies installed. The archived trials used SNOMED CT International 20260701 and LOINC 2.83 SQLite editions. Each edition needs its matching `.words` sidecar. Set these environment variables to paths available on your host. The output directory should be fresh.

| Variable | Input |
| --- | --- |
| `FHIRSMITH_REPO` | Rust checkout with revision `64d98f7` and the replay normalizer in `tools` |
| `FHIRSMITH_JS` | Pinned JavaScript checkout |
| `SNOMED_EDITION`, `LOINC_EDITION` | Paths to the native SQLite files beside their sidecars |
| `TX055_TEXT_OUT` | Directory for builds, private edition-derived answers and request logs |
| `MEASURE_LOCK` | Optional path to a shared host measurement lock |
| `BASELINE_BINARY`, `GLOBAL_BINARY`, `PROTOTYPE_BINARY` | Optional prebuilt executables; the script builds any missing arm |
| `NODE24` | Optional Node 24 executable |

Run `bash reproduce.sh`. The driver uses three fresh server processes per arm, warm operating-system filesystem cache, two server workers and one sequential client. Within each process every term and scope combination starts unseen. Exact count, the first ten and middle ten rotate as the initial operation. The next request asks for offset ten. Then all four windows repeat. Arm order also rotates. Positive, empty and past-end windows stay in the sample. No clinical result rows are included in the checked-in comparison.

The machine-readable distributions state their per-arm sample sizes. Each timing array holds the observed median and nearest-rank p95 in milliseconds. An exact first-use case/window cell has one observation per arm. The per-case data include the global and local candidate counts, descriptions requiring detailed scoring and the SHA-256 digest of the independent ordered identities. For a mixed-system case, these work counters cover the SNOMED branch. The installed word sidecar supplies lexical candidates to both engines. The lack of French designations in this International SNOMED edition triggers normal English fallback, while LOINC supports the French query directly.
