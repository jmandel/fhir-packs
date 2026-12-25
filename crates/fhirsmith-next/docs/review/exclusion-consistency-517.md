# Exclusion checks after the aad63954 sync

See the [initial triage](triage-aad63954.md) and [local results](../../../.agent-scratch/fhirsmith-next/runs/exclusion-consistency-517/). The comparison uses JS `aad63954` and HL7/fhir-tx-ecosystem-ig `7c7c7fd9`.

## When an excluded edition is unavailable

The default for an unversioned include now follows [the upstream regression](https://github.com/jmandel/FHIRsmith/blob/aad63954/tests/tx/exclude-unknown-system.test.js). An implicit choice of edition cannot rule out an unresolved exclusion of that system. Validation reports HTTP 422 with the missing and available versions even when the excluded code differs. An explicit `versionsMatch=false` keeps partitions distinct. The existing rules also separate explicitly partitioned Swiss and Estonian includes. This distinction lets the Swiss case succeed offline.

The extra include scan only runs for an unresolved exclusion of the same system with an unknown version and no explicit version policy. Resolved cases use the existing logic. This is a validation behavior change. Expansion continues to omit unavailable clauses.

## Checking consistency independently

The [round-trip runner](../../crates/tx-fuzz/README.md#membership-consistency-on-one-server) now checks an 18-case version matrix per release. Each primary was also its own secondary endpoint to verify that the harness catches a violation when both endpoints agree. A shared label in these runs describes the same server twice.

| Primary | R4 passed | R5 passed | Version matrix per release |
| --- | ---: | ---: | ---: |
| Rust | 233/233 | 246/246 | 18/18 |
| JS | 288/298 | 258/268 | 8/18 |

All 20 failures match [#517](https://github.com/HealthIntersections/FHIRsmith/issues/517). The existing sampler skips unavailable expansions, so compare the fixed matrix directly. Other totals depend on the server's loaded resources.

## Reproducing the mixed deployment

The integration test hosts a loopback registry and terminology mocks. The official runner sends requests to a real server with Swiss SNOMED installed. The test requires remote Estonian lookups and validations and zero remote Swiss lookups and validations. The provider supplies only the concept facts and filter relationships needed by the fixture. This tests routing and composition, without validating a full Estonian database.

Use a minimal manifest with the Swiss edition, no Estonian edition and resource lists for both releases. Set `TESTS` to the suite's tests directory and `VALIDATOR` to the validator CLI jar. Use a fresh disk-backed output directory for each run.

```sh
export ECOSYSTEM_RUNNER="$PWD/tools/mixed_ecosystem.py"
export SWISS_MANIFEST="$run/swiss.json" RELEASE=r5 OUT="$run/rs-r5"
export SERVER="$PWD/target/release/fhirsmith-next"
cargo test --locked -p fhirsmith-next --test ecosystem mixed_local_swiss_remote_estonian -- --ignored --nocapture
```

For JS set `SERVER` to the checkout, set `JS_PACKAGE_CACHE` to the offline core package directory and change `OUT`. Repeat for `RELEASE=r4`. This run used the Swiss 20260607 and test 20250909 editions and validator 7.0.6.

| Registry entries for Estonia | Rust R4 / R5 | JS R4 / R5 |
| --- | --- | --- |
| Edition URI only | 12/12 each | 11/12 each |
| Edition URI and full dated version | 12/12 each | 12/12 each |

Set `ECOSYSTEM_EDITION_ONLY=1` to reproduce the first row. The only JS failure was `ecosystem-cs-ee-good`. JS resolved the short edition, returned the correct display, then reported the dated URI from the provider's capabilities as unknown. Registering the dated URI as well removed the failure. This establishes a registry compatibility difference. We have no evidence here about which keys a production registry advertises.

With both keys, Rust sent four remote lookups and five remote ValueSet validations per release. JS sent five and six respectively. Both kept Swiss work local. These are request counts in one fixed suite order. They do not measure latency. The separate Rust cache test checks that the included and excluded filter operands each incur one lookup, and that repeating the request causes no more network calls.

The controlled runs leave the published gate configuration unchanged. The six failures per release in the offline gate remain a useful check of what happens without an Estonian provider.
