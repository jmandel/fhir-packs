# FTS5 versus Roaring candidate retrieval

The experiment compares the server’s English word-index operator with an FTS5 index keyed by the same concept ordinals. Each query materializes the complete candidate-ID set. The harness checks that the sets agree before comparing their performance. Final designation checks, code lookup, eligibility, ranking, pagination and HTTP serving are outside this measurement.

### Replay

Use a checkout containing this document and three absolute paths. Set `EDITION_DB` to a SNOMED SQLite edition with its matching `.words` sidecar in the same directory. Set `TX_BENCHMARK` to the upstream benchmark checkout at `78bdffa769e21ac5d654f5dad412d1becf9d7e57`. Set `RUN_DIR` to a new scratch directory with room for a Rust release build and the FTS database. The benchmark requires a Rust toolchain supporting the repository, system SQLite with FTS5, and Python 3 for reporting.

```sh
repo=$(git rev-parse --show-toplevel)
mkdir -p "$RUN_DIR"
git worktree add --detach "$RUN_DIR/source" 133fbd2a1250a6484ca185a434f69d80a5d1cc98
git -C "$RUN_DIR/source" apply "$repo/benchmarks/selection/fts5-candidates.patch"

terms="$TX_BENCHMARK/k6/pools/snomed/filter-terms.json"
export CARGO_TARGET_DIR="$RUN_DIR/target"
cargo run --release --locked --manifest-path "$RUN_DIR/source/Cargo.toml" --bin fts_candidates -- \
  "$EDITION_DB" "$RUN_DIR/candidates.db" "$terms" > "$RUN_DIR/timings.ndjson"
python3 "$repo/benchmarks/selection/fts5-summary.py" "$RUN_DIR/timings.ndjson" "$terms"
```

Choose an unused FTS output path for each run. The edition and sidecar are opened for reading. The optional final flag `--slow-scope-pilots` also measures forced row-ID-first FTS on the first six 30,000-ID cases. One such pilot took 23 seconds. For timing, use an idle host and keep CPU affinity constant across arms. The original run used one physical CPU and an exclusive host timing lock.

### What is measured

The FTS builder transposes the complete word sidecar into one document per concept. It retains both the normalized original tokens and their dictionary stems in separate token namespaces. Prefix-preserving ASCII encoding allows SQLite to treat each source word as exactly one token. The FTS table is contentless, uses `detail=none` and `columnsize=0`, and has auxiliary prefix indexes for ordinary two-, three- and four-character words. Its own word-to-stem dictionary is included in the storage measurement.

Both candidates use the production query parser. Single characters match an exact token. Longer inputs match either a word prefix or the exact stem, and multiple tokens intersect. A second FTS strategy checks its lexicon to see whether the stem already covers every prefixed word. When the stem covers the prefix, a single exact FTS token produces the same result. The time to prove this is charged to the FTS arm.

Fourteen terms run across unrestricted, 30-ID and 30,000-ID scopes. A seeded selection includes a matching exemplar where possible and fills the rest by deterministic sampling. The scope sizes are capped by the edition size. Scoped strategies include the native adaptive posting probes, native text-first retrieval, FTS text-first retrieval and, for the small selection, FTS driven by row IDs in a temporary table. Initial pilots compare complete sets. Twenty-one timed passes alternate arm order, check cardinality and record the chosen plans. Scope construction is recorded separately. For the large scope, FTS drives from text after the initial experiment found substantial cost in forcing 30,000 separate MATCH probes.

The EX03 sweep separately checks complete ID equality for **every strategy on every pass** over the original input terms. Five passes rotate term and arm order. The report compares per-term medians and gives each distinct term equal weight. Both page sizes for a term use the same candidate operator. A retrospective best-of-two FTS result gives an optimistic upper bound on the measured strategies. It requires knowing which strategy wins on each input.

### Reference measurement

On SNOMED International 20260701, the original EX03 pool contained 141 distinct terms. The native operator’s median term was **87.6 µs** and its p95 term was **1,352.3 µs**. FTS5 with prefix/stem MATCH measured **229.9 / 3,134.9 µs**. Adding the lexicon simplification measured **165.3 / 3,167.9 µs**. Choosing the better FTS strategy per term in hindsight won on **35 of 141 terms**. FTS won on the rare term `hidradenocarcinoma` and on `di` restricted to 30 IDs. Native won on the unrestricted `di` query and on the same prefix restricted to 30,000 IDs.

The entire FTS conversion from 109,041 existing normalized words and 3,775,147 word/concept memberships took **5.84 seconds**. FTS occupied **36.26 MB** of live pages and **42.14 MB** on disk after its segment optimization. The original sidecar occupied **20.25 MB**, including **1.07 MB** of concept word counts used by downstream processing. Those counts would still be needed alongside a replacement candidate index. Import starting from raw terminology, peak memory and end-to-end p95 were not measured here.
