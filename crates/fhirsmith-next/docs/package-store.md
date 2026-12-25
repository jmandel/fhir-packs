# Package stores: package content in SQLite files built ahead of start (tasks 129, 130)

Code systems and value sets from FHIR packages used to be parsed from JSON at every start and held as
parsed trees and per-concept maps: on the demo manifest copy 7.5 s and ~3,400 MiB of anonymous memory, 99%
of it package content (breakdown: `../.agent-scratch/fhirsmith-next/task129/logs/breakdown.md`). With a
package store they are read from files built once and kept in the server's own directory.

## Measured (demo manifest copy, `task129/logs`, binary `server-g2w` of `5c207bc`)

| | main | store, warm | store, first start (builds) |
|---|---|---|---|
| start s (3 rounds) | 7.46-7.51 | 5.06-5.07 | 14.55-14.58 |
| idle RssAnon MiB | 3,476-3,660 | 1,161-1,179 | 1,375-1,391 (peak VmHWM 4.6-4.7 GiB) |

`--build-package-store` from nothing: 15.6 s (68 code system files, 11 value-set files). Disk: 1.2 GB (code
systems 450 MB, value sets 695 MB). Of the 5.06 s, 2.07 s is opening the 17 editions (0.77 s of it the
NDC file's sha256 check).

## Task 130: start-up, value-set summaries, known properties

Measured on the demo copy (`task130/logs`; main = `task129/server-coord`, the merged task 129; branch =
the final binary, see AGENDA row 130), 3 rounds each (`logs/memdemo-final.txt`, `logs/memdemo-build*.txt`;
peaks of a first start include the child process that builds):

| | main | branch |
|---|---|---|
| start, warm store, s | 5.12-5.20 | 1.27-1.37 |
| idle RssAnon, warm, MiB | 1,126-1,222 | 827-830 |
| peak VmHWM, warm, GiB | 2.0-2.1 | 1.5 |
| `--build-package-store` from nothing, s | 14.1-15.7 | 14.1-14.9 |
| its peak, GiB | 3.8-4.5 | 1.08-1.16 |
| first start (builds the store), s | 14.4-16.3 | 15.4-15.5 |
| its peak, GiB | 4.5-4.6 | 1.50-1.51 |
| idle RssAnon after a first start, MiB | 1,360-1,463 | 821-829 |
| store on disk | 1.2 GB (cs 450 MB, vs 695 MB) | 1.2 GB (cs 453 MB, vs 733 MB, digests 16 MB) |

**Building, bounded.** A start whose manifest has no complete build recorded in its package store
(`complete-<sha256 of the manifest's path and bytes, the importer versions and the threshold>`) runs the
same binary with `--build-package-store` first, then loads from the files as a later start does: what
building held is released with that process, so a first start's idle memory is a warm start's. A
build-only load takes the inputs one at a time, keeps none of their resources and returns free heap after
each (`malloc_trim`: without it the arenas of one input's threads stay resident beside the next, 1.9 GiB);
large files with no store are parsed and built within 32 MB of JSON at once; a package's value-set store is
written 1,024 value sets at a time (`ValueSets::build_streaming`) and then read as at a warm start; the
importer indexes the resource without copying it and makes each concept's fact when it writes it (it used
to hold a copy of the resource, a copy of its metadata with the concepts and every fact at once). The floor,
~1.1 GiB, is one resource's build: ICD-10-CM (28.7 MB of JSON, ~98,000 concepts) parsed and indexed, its
word index and the SQLite transaction. A start that still builds in process (an input changed in place
after the marker was written) loads its inputs side by side within the same 32 MB bound and then loads
again from the files (on the demo copy: peak 2.4 GiB, idle ~990 MiB after it).

Start of the branch, warm (`Start:` line): editions 0.57-0.62 s beside resource inputs 0.76-0.84 s, then
catalogs 0.45-0.47 s. What stands in the way of well under a second: the VSAC input (stat of 41,145 files
0.13 s, 41,145 summary rows read and parsed 0.2-0.4 s, 41,145 `Indexed` made 0.12 s) and the two
catalogs' ValueSet rest tables (~50,000 rows each: id claims 0.1 s, collation keys and sort 0.06 s,
indexes by id, url and identity 0.08 s). Persisting those per-catalog tables (or building them on the
first search) is the next step; not done.

Idle memory of the branch by input alone (`logs/bd-x9.tsv`, before the boxed fields; each input alone
also carries ~20 MiB of thread arenas): VSAC 326 MiB (Indexed structs ~40 MiB at 968 bytes each, the
summaries, two catalogs' indexes), fhir.tx.support 128 (the 88 stored code systems' `Concepts` and
active flags, small code systems), hl7.terminology 82 and its R5 package 92 (935 code systems each under
200 concepts in memory, as two copies), hl7.fhir.r4.core 66, r5.core 22, phinvads 8, dicom 9, editions 24.

- **Start-up.** Of main's 5.08 s warm start, 2.07 s was the 17 editions opened one after another (1.2 s of
  it RxNorm's name postings, 0.77 s the NDC file's sha256 check), 3.0 s the resource inputs one after
  another (each package's ValueSet files and the VSAC snapshot's 41,145 files hashed at every start, 51,790
  metadata rows parsed) and the two catalogs made one after the other (~0.5 s each, mostly the ValueSet
  rest table). Now: editions opened on threads of their own beside the resource inputs, each input on a
  thread of its own, the R4 and R5 catalogs made side by side, RxNorm's postings made after start (1.2 s
  on a thread of their own; a text search on RxNorm in that window makes its own), the VSAC file list read
  once, the rest table sorted by collation keys made once per id on eight threads, value-set rows parsed
  on eight threads. A start logs `Start: editions and registries opened in X s beside the resource inputs
  loaded in Y s; catalogs made in Z s`.
- **Digests.** File digests a start needs (an edition's or package's manifest `sha256`, the VSAC
  snapshot's package digest, the digest naming a package's value-set store, the link digest of a file of
  1 MB or more) are recorded in the package store directory (`digests-1.db`: path, device, inode, size,
  mtime and ctime in ns, sha256) and taken from there while the file system reports the same five values;
  a file whose times are less than 2 s old when hashed is not recorded (a write in the same clock tick could
  leave them unchanged), and the table is dropped from memory once loading is done. What is lost against
  hashing at every start: a change to the bytes that leaves device, inode, size, mtime and ctime as they
  were, i.e. a write under the file system (raw device, medium corruption); ctime cannot be set by a
  program. Without a package store directory every digest is computed as before.
- **Value-set metadata.** A stored value set with a compose keeps in memory only a summary of its
  metadata (`package_store::value_set_summary`: its top-level primitive elements but `purpose` and
  `copyright`, plus `identifier`, `jurisdiction`, `versionAlgorithmCoding` — what loading, canonical
  resolution and search read); the whole metadata is read from the store when a request needs it
  (`Indexed::metadata`, used for the release status of an imported value set:
  `View::value_set_metadata`), reads and expansions use the definition as before. A value set with
  `contained` resources keeps its whole metadata. Store: `vs2-<digest>.db` with the summary in
  `value_set` and the metadata and definition in `value_set_body` (reading the summaries no longer walks
  the definitions' overflow pages).
- **Known properties without facts.** The importer records `notSelectable`, `status`, `inactive` and
  `deprecated` of each concept as cs-cs.js reads them (`Indexed::known_values`, the function `matches`
  uses) in `x_fsn_known` (only concepts with one of them). A selection on a stored code system whose
  filters are all `concept`/`code` filters (decided from the hierarchy) or filters on those four
  properties with their standard meaning reads no fact (`Indexed::decides_without_facts`,
  `matches_without_fact`; `inactive` from the stored active flags), and skips the prefetch of every
  candidate's fact. Importer version 2 (`cs2-*`).
- **`probe_codes`** finds the code system resource once per call (was once per code): a 98k-code VSAC
  list's `$validate-code` 140 -> 114 ms repeat, its `$expand` count 10 285 -> 225 ms.
- **Indexed** boxes a code system's `Concepts`, text index and walk: 1,400 -> 968 bytes per resource.
- **Indexed compose rows (item 2), measured and not done.** Profiles of the 98k-code list
  (`perfstart/vsval*.txt`): a repeat validation spends its time checking that every listed code is in
  the code system (FHIRsmith validate.js invalidContentMessages, one probe per listed code) and building
  the set of listed codes; an expansion checks every listed code too (expand.js includeCodes). Indexed
  rows would make the membership test an index probe but not remove those whole-list checks, which the
  rules make on every request; the compose parse they would save is kept parsed for repeats
  (`DEFINITIONS`). Kept: the parse-whole-compose path.
- **Tried and not kept:** every package code system stored (`FHIRSMITH_PACKAGE_STORE_MIN=1`, 3,402 files):
  start 3.30-3.66 s and RssAnon 1,347-1,352 MiB against 1.25-1.36 s and ~850 MiB at the default 200 (each
  stored code system has its own connection and structures; a small one costs more than its tree), so
  item 5 of the task (small code systems) is not done this way.

## Task 158: one code-system file per source, slim value-set rows

**Code systems.** Every ordinary code system of a manifest source (a package directory, or a file) is in
one private file, `csp<IMPORTER_VERSION>-<digest>.db` (digest: the names and bytes of the source's
files), small and empty ones included; supplements keep their layer store. The provider tables carry a
`cs_idx` per code system, and all code systems of one file share a pool of at most four read-only
connections, opened as needed. A mixed Bundle keeps its member order (only its code systems come from the
file). Small code systems are not warmed after start; their codes are read on first use. Standalone files
(`cs<V>-<sha256>.db`, `Indexed::installed`) are unchanged and keep the `tx-terminology/1` schema; shared
edition files are not touched.

**Value sets.** `vs4-<digest>.db` keeps the strings the REST tables read (`id`, `url`, `version`,
`name`, `title`, `status`, `description`, `publisher`, `date`) as columns, and the rest of the summary,
the imports and the included systems as JSON (NULL when empty), so a start reads typed columns instead
of parsing one JSON summary per value set. Stored value sets allocate no code-system state. The
ValueSet REST table (ids, which depend on every source's precedence, and their collation order) is made
on a thread of its own after start; a REST request that comes first makes it (or waits for it). The
experimental version (`vs3`) also stored ICU sort keys per id prefix and MessagePack: on the full VSAC
manifest with 2 CPUs they saved 55 ms of the 250 ms the table takes and nothing at start, and needed the
manifest's id prefixes in the store's name; not kept.

**Store files are rebuilt, never misread.** A store file (code systems or value sets) that cannot be
opened or read at start (truncated, overwritten, another importer version inside) is rebuilt and
replaced, with a line `... (path); rebuilding it`. Builds of one file are serialized by a lock file beside
it (`<name>.lock`, removed after): two servers, or the R4 and R5 loads, starting on one empty store build
it once and the other opens it. A build writes a temporary file (`.<uuid>.building`), syncs it and
renames it, so a crash leaves no partial file under the store's name; a server that has the old file
open keeps reading it. The version is in each name (`csp<IMPORTER_VERSION>`, `vs<VALUE_SET_STORE_VERSION>`),
so files of another version are never opened; pruning (task 131) removes them once no recorded build names them. Checked by
`tests/package_store.rs`: 28 requests answer the same with no store, from an empty store, warm, from
truncated / overwritten / other-version files, and from two servers started together on one empty store
(each file built once, no lock or temporary file left).

Not covered: a file damaged inside a page the start does not read is found only when a request reads it
(it is reported and that read gives nothing, as before); a store file removed while a server uses it
(pruning by another manifest's server) can no longer be opened by a new connection of the pool.

Measured (task158/meas; VM conditions: 5.9 GiB memory cap, 2 CPUs; same machine and session, main
`e481ace` against this branch; ranges over 3 warm starts, one cold start each):

| | replay (t-main-1) manifest, main | branch | full VSAC deployment manifest, main | branch |
|---|---|---|---|---|
| start to first answer, warm, s | 1.59-1.65 | 1.14-1.29 | 3.40-3.41 | 2.45-2.51 |
| start to first answer, empty store, s | 24.2 | 21.9 | 21.6 | 23.1 |
| idle RssAnon after start, MiB | 373-375 | 210-216 | 865-869 | 656-671 |
| RssAnon after the first requests, MiB | 375-376 | 212-216 | 919-921 | 707-722 |
| store files / MiB | 64 / 117 | 31 / 166 | 92 / 1,200 | 25 / 1,098 |

Every answer of the probes (a small THO lookup, a VSAC `$validate-code` and `$expand`, ValueSet read and
searches by url and by name, a CodeSystem search) had the same digest as main's, cold and warm. Of a
warm start on the VSAC manifest, the REST table built after start costs ~90 MiB that the lazy version
of the experiment only deferred to the first search (its first ValueSet read or search waited 240-250
ms). First requests are as fast as on main (a ValueSet search by name 122-129 ms first, as main's
138-151). On a store directory written by main (`cs3`, `vs2`) and by the experimental commit (`csp1`,
`vs3`) this branch opened none of their files, built its own and answered the same. Two servers started
together on an empty store under one cap each built part of the files (1,397 + 2,034 code systems = the
3,431 of a single start; 7 + 4 value-set files) and answered the same; no lock or temporary file left.
The 5.9 GiB cap was never near: peak VmHWM 1.55 GiB on the branch, 1.86 GiB on main (a first start's
build child is a process of its own). Single cold starts on a shared machine vary by several seconds.

## Configuration

- Manifest `package_store_dir` (relative to the manifest); `FHIRSMITH_PACKAGE_STORE_DIR` overrides it
  (`off`: none). Without it everything stays in memory as before.
- `package_store_min_concepts` (default 200; `FHIRSMITH_PACKAGE_STORE_MIN`): the threshold for
  standalone imports. Manifest package stores include ordinary CodeSystems of all sizes.
- `fhirsmith-next --manifest PATH --build-package-store` loads the manifest, builds the files it lacks and
  exits. A server that starts without them builds them then and uses them from the next start on; a
  missing or unreadable file is never fatal to the answer (it is rebuilt, task 158).
- Files: `csp<V>-<digest>.db` (the code systems of one manifest source), `cs<V>-<sha256 of the
  resource>.db` and `cs<V>-file-<sha256 of the file>.link` (standalone imports), and `vs<V>-<digest>.db`
  (the ValueSet files of a package directory or a verified VSAC snapshot). A version change builds new
  files instead of reading the old ones.
- The server never writes beside the packages or into `~/.fhir`.
- **Pruning** (task 131). A server load that completes for a manifest writes its marker
  (`complete-<key>`: the manifest's canonical path, the store versions, `files:` and the name of every
  store file the load read or wrote) and then removes from the store directory the store files no
  recorded complete build names. The rule: the files named by this marker and by every other marker are
  kept; the other markers of the same manifest path (its earlier bytes, earlier store versions) no longer
  describe it and go with what only they named; a marker of another manifest that names no files (one
  written by `--build-package-store`, which may not open every file, or by an earlier server) stops the
  pruning altogether. Only names of the store's own forms are removed (`cs<V>-<hex64>.db`,
  `cs<V>-file-<hex64>.link`, `csp<V>-<hex64>.db`, `vs<V>-<hex64>.db`, and their `-journal`/`-wal`/`-shm`),
  only regular files directly in the store directory, and none changed in the last 10 minutes (a start of
  another manifest sharing the store may be building it; it is recorded once that build completes).
  `digests-1.db`, lock and temporary files, markers of other manifests and anything else stay. Two
  manifests sharing one store each keep what their last complete load used. An older server that shares
  the store with a newer one loses the files of its store version once the newer one has recorded a build
  of the same manifest, and rebuilds them on its next start.

## What the rules read

Answers for a package code system follow FHIRsmith's code-system-resource provider (tx/cs/cs-cs.js) as
`Indexed` implements it. Those rules now run on one structure for both forms: `Concepts` (codes in
traversal order, ordinals, the hierarchy in FHIRsmith's order, each concept's nesting) and facts built by
one function, `Indexed::fact_of`, from the concept as written. For a resource in memory (code systems sent
with a request, small package ones) both come from the tree as before; for a stored one `Concepts` is read
from the file once (in the background after start: 88 code systems in 0.35 s on the demo copy) and facts
are built on demand from the stored nodes and kept, most recently used, up to 128 MiB per file and 256 MiB
in all. Property filters, text search and regex filters read stored indexes. A request that needs the
whole resource (a read, a search listing it) reads it back from the file.

Checked: every reading the rules make (facts of every concept, order, walk, parents, hierarchy selections,
property ordinals, regex, ranked search in four language settings, the resource) is equal between memory
and store on 16 package code systems including ICD-10-CM, ICD-10-PCS, MDC, RadLex and v3-ActCode
(`package_store::tests`, the ignored one with `FHIRSMITH_X_EQUIVALENCE_FILES`); the whole test suite
passes with every installed code system stored (`FHIRSMITH_PACKAGE_STORE_DIR=... FHIRSMITH_PACKAGE_STORE_MIN=1`).

## What fits tx-terminology/1 as it is

A code system file is a `tx-terminology/1` file the edition reader opens (`Edition::open` in the tests):

| CodeSystem content | table |
|---|---|
| the resource without its concepts | `code_system.resource` (and url, version, name, title, content, case sensitivity, hierarchy meaning, language) |
| the resource as read, for a read of the whole resource | `resource` (type CodeSystem) |
| code, display, active (FHIRsmith's inactive rule: `inactive`, `status` retired/inactive, standards-status withdrawn) | `concept`, numbered active first as the format requires |
| designations: language, use (system, code, display), value | `item` kind 0, `item_use` |
| definition | `item` kind 1, preferred 1 |
| declared properties (code, uri, description, type) | `property` |
| property values (string, code, Coding code, integer, boolean, dateTime, decimal as text) | `literal` |
| hierarchy between concepts, in FHIRsmith's parent order | `link` on `parent` (`subsumption` 1), seq = that order; `child` as `inverse_of` |
| written order | `ix_order` `ids` / `rank` |
| the order FHIRsmith lists the whole system in | `ix_order` `walk` |
| each concept as written (extensions, property order, Coding values, designation extensions) | `node_extra` |

## What is in side tables private to this server (`x_fsn_*`), and the format addition that would make it native

Measured on the demo copy: 78 MB of the 442 MB of code system files (`dbstat`).

1. **The concept as written** is in `node_extra`, whose README meaning is "FHIR extensions etc. for
   round-trip". Addition: say that `node_extra.json` is the source node as written (here CodeSystem.concept
   without nested concepts); then (2) is not needed for fidelity. Needed because:
2. **Property values in written order, repeated values, Coding values**: `literal` has no seq, its key
   collapses a repeated value, and a value is a scalar. Addition: `literal.seq` and a JSON-typed value (or
   rely on 1).
3. **Parents that are not concepts of the resource** (a `parent` property naming a code that is not there):
   a `link` target must be a node. Kept in `x_fsn_parent` with every parent, in order. Addition: a
   `link.target_code` (or a literal on the subsumption property) for a dangling target.
4. **Nesting** (the concept a node is written inside: FHIRsmith treats it differently from a `parent`
   property, e.g. `_hierarchy` on the fact and children by property before children by nesting):
   `x_fsn_concept.nest`. Addition: a standard link role for nesting (a `group_id` or a property code).
5. **Children in FHIRsmith's order** (`x_fsn_child`). Fits natively as `ix_in` rows (by_target, seq = that
   order) once (3) and (4) are native; not done.
6. **Property values by written-order ordinal** (`x_fsn_value`, including the derived `child` values a
   regex filter reads). Native equivalent: `ix_set` kind 5/6 bitmaps by concept id plus `ix_order` rank; not
   done (needs the Roaring writer in Rust).
7. **The rules' word index** (`x_fsn_word`, `x_fsn_code`: `concept_names::NamePostings` by ordinal).
   `ix_word` (`text-match/1`) holds a word index by concept id; whether its vocabulary equals this one was
   not checked, so this stays private.
8. **Ordinal to concept id** (`x_fsn_concept.id`): redundant with `ix_order` ids/rank; kept for simple joins.
9. **Value sets.** A `tx-terminology/1` file holds one served code system, so the value sets of a package
   are in a separate private file (`vs<v>-<digest>.db`, table `value_set`: file, url, version, metadata,
   the resource with its compose as text, imports, costly flag, include systems, where the stored expansion
   rows are). Addition: a resource-file kind (a file with no served code system, or `meta format`
   `tx-resources/1`) whose `resource` table, with those columns, holds a package's ValueSets and ConceptMaps.

10. **The known properties by ordinal** (`x_fsn_known`, task 130: `notSelectable`, `status`, `inactive`,
    `deprecated` as cs-cs.js reads them from properties and the standards-status extension). Native
    equivalent: `literal` rows (or `ix_set` bitmaps) on standard property codes whose README meaning is
    FHIRsmith's derived reading (status from `status`/`inactive`/`deprecated`/`retired` and the
    extension); an addition to the format, not done.
11. **Value-set summaries** (task 130: `vs2-*.db` `value_set.summary`, the metadata elements loading,
    canonical resolution and search read; `value_set_body` with the whole metadata and definition). With
    the resource-file kind of (9), native as indexed columns of its `resource` table (url, version, name,
    title, status, publisher, date, description, identifier and jurisdiction values).
12. **Recorded file digests** (task 130: `digests-1.db` in the store directory). A cache of this server
    about its input files, not content: no format addition.

## Value sets: what was measured and chosen

The value-set store keeps what a start needs (metadata, imports, include systems) and reads the compose
text when a request needs it; the compose is parsed per request as before (`Indexed::parsed_definition`,
16 MiB of parsed composes kept), so requests behave as in memory. On the demo copy, first/repeat ms, main
vs store: `$validate-code` in a 98k-code ICD-10-CM VSAC list 214/180 vs 218/137, its `$expand` count 10
494/344 vs 438/278, a 127k SNOMED CT list 293/203 vs 312/203; small value sets equal. Main already parses
the whole compose of a large explicit list on each request that is not in its parsed cache, so indexed
compose rows (per include, per concept, indexed by system and code) would make those requests faster than
main, not just equal; not done here. Proposed schema for it: `value_set(row, url, version, id, name,
title, status, metadata json without concept lists)`, `vs_clause(row, n, kind include/exclude, system,
version, filters json, value_sets json, extensions json)`, `vs_concept(row, n, pos, system, code,
display, designations json, extensions json)` with an index on (row, system, code); the original JSON
kept for reads.

Still in memory after task 129: VSAC metadata as parsed JSON (~610 MiB for 41,145 versions: 74 MB as
text; task 130: summaries, VSAC alone 577 -> 326 MiB), code systems under the threshold and other value
sets (~250 MiB), what each stored code system keeps (`Concepts` and active flags: ~140 MiB for the 88
stored ones, built in the background at start).
