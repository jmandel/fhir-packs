# Documentation index

## At the repository root

- [README.md](../README.md): what the server is, repository layout, build and run, implemented scope.
- [ARCHITECTURE.md](../ARCHITECTURE.md): how requests are resolved and executed: the resolved terminology view, providers, storage.
- [DEPLOYMENT.md](../DEPLOYMENT.md): how to build, configure (manifest options, data paths) and operate the service.
- [FORMAT-COMPAT.md](../FORMAT-COMPAT.md): which edition files the server reads (`tx-terminology/1`), and the rule for format changes shared with the JS engine.
- [STATUS.md](../STATUS.md): measured results of one binary (generated), plus the current reference oracle and suite.
- [AGENDA.md](../AGENDA.md): task list, decisions and their reasoning. Updated as tasks land.
- [UPSTREAM-PARITY-BUGS.md](../UPSTREAM-PARITY-BUGS.md): reviewed bugs in upstream FHIRsmith JS, and where this server follows or departs from them.
- [AGENTS.md](../AGENTS.md): where local run artifacts and temporary files go.

## In docs/

- [evaluating.md](evaluating.md): how a change is checked (the gate), the baseline numbers, and where known differences are explained.
- [not-implemented.md](not-implemented.md): what tx.fhir.org and JS FHIRsmith do that this server does not, with evidence.
- [edition-providers.md](edition-providers.md): what each terminology provider (LOINC, RxNorm, SNOMED CT, NDC, ICD-11 and others) serves, its filters, orders and edition settings.
- [icd11-editions.md](icd11-editions.md): how the WHO ICD-11 data maps into `tx-terminology/1` files.
- [ecl.md](ecl.md): how SNOMED CT ECL is compiled to a ValueSet and evaluated.
- [vcl.md](vcl.md): how VCL expressions are compiled, and where this compiler differs from FHIRsmith's parser.
- [r4-r5-operations.md](r4-r5-operations.md): how R4 and R5 operation parameters and outputs differ, and how each release encodes them.
- [package-store.md](package-store.md): how FHIR package content is prebuilt into SQLite files and read at start.
- [trace.md](trace.md): how to request a trace of how an answer was computed, and what each span means.
- [hardening.md](hardening.md): optional limits for running with untrusted clients.
- [parity-setup.md](parity-setup.md): setting up from a FHIRsmith deployment (`tx-import`), live resync, and differential fuzzing (`tx-fuzz`).
- [measurement-rules.md](measurement-rules.md): rules any speed claim must follow.
- [derived-structures.md](derived-structures.md): what the server builds from an edition file and keeps outside it, with measured costs.
- [typed-answers.md](typed-answers.md): how Parameters answers are written as typed values instead of JSON trees.
- [upstream-triage-consolidated.md](upstream-triage-consolidated.md): consolidated triage of upstream FHIRsmith issues (overlaps UPSTREAM-PARITY-BUGS.md).
- [design/](design/): design notes for implemented changes (filter IR, property names).
- [bench/](bench/), [review/](review/): per-task measurement and review reports.

## History

- [history/](history/): finished experiment reports, handoffs, dated status snapshots and the earlier workplan tracker (`history/workplan/`). Kept for the record; numbers there are from earlier builds.
