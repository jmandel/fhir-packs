# fhir-validator

A validator for FHIR resources, written in Rust, that gives the results of HL7's official Java validator
([org.hl7.fhir.core](https://github.com/hapifhir/org.hl7.fhir.core)), release 7.0.10. It is a library and a command
line program, `validate`.

Nothing in it is C or assembly, and it needs no Java. It is not an HL7 product. Where the Java validator is wrong,
this one is meant to be wrong in the same way.

## Build

With a current stable Rust:

    cargo build --release

The program is then `target/release/validate`. `validate -help` describes all options; they have the names that
Java's command line gives them, where it has the same option.

For a library without an HTTP client, use `--no-default-features`. The program then cannot be used online.

## Validate files

A validator needs the definitions of FHIR, which come as packages. The first time, let it download them:

    validate -online -store packages -write-lock fhir.lock -version 4.0 patient.json

This gets seven packages (about 23 MB) for FHIR R4, keeps them in the folder `packages`, and writes down in
`fhir.lock` which ones they are. From then on exactly these are used, without a network:

    validate -store packages -lock fhir.lock -version 4.0 patient.json

After the first run each package is also there in a prepared form, from which only what a file needs is read:

| One small R4 file | Time | Memory |
|---|---|---|
| `-store packages -lock fhir.lock` | 0.06 s | 41 MB |
| `-package-cache DIR`, a folder of `.tgz` files | 0.09 s | 41 MB |
| `-package-cache ~/.fhir/packages`, Java's, with unpacked packages | 0.20 s | 42 MB |
| Either folder, the first time | about 2 s | 290 MB |
| Either folder, with `-no-prepared` | 0.7 to 1 s | 290 MB |

For packages in a folder, the prepared forms are kept in `~/.cache/fhir-validator`; `-no-prepared`, or `FHIR_VALIDATOR_PREPARED=off` in the
environment, turns that off (`docs/PACKAGES.md`).

If you have a folder of Java's already, this makes a store from it, without a network and without changing the folder:

    validate -version 4.0 -package-cache ~/.fhir/packages -store packages -write-lock fhir.lock

Against an implementation guide and one of its profiles, with another version of FHIR, or to a file:

    validate -online -store packages -write-lock fhir.lock -version 4.0 -ig hl7.fhir.us.core#7.0.0 \
        -profile http://hl7.org/fhir/us/core/StructureDefinition/us-core-patient patient.json
    validate -online -store packages -write-lock fhir.lock -version 5.0.0 -output results.json *.json

Without `-version`, the content decides, as in Java, and otherwise it is R5.

The program behaves as `java -jar validator_cli.jar` 7.0.10 does: the same options, the same text on the console, the same JSON or
XML in the file of `-output`, and exit status 1 if a file has an error. As in Java, it is 0 in spite of errors when
several files are written as JSON or XML; `-fail-on-errors` changes that. What differs is in `docs/COMMAND-LINE.md`. Most of all, it needs to be
told where packages are, and does not use the network unless it is asked to.

For other programs there is `-output-style json-lines`: one JSON object per file and line, `{"file": ..., "issues": [...]}`, or
`{"file": ..., "error": ...}` if the file could not be validated, and an exit status that says whether the program could run.

### Changed

Before it followed Java's command line, `validate` wrote one JSON object per file and line by default. A script from that time needs:

- `-output-style json-lines`. Without it the standard output has text for people, and `-output` a single indented JSON or XML document;
- `-version`, such as `-version 4.0`. Without it the version comes from the guides and the content, and is otherwise R5;
- names of options with one dash and in the case that `validate -help` shows: `-version`, not `--version`. Others are an error, which
  says how the option is written.

### Codes

Codes of small code systems are checked with the packages. LOINC, SNOMED CT, RxNorm and others need a terminology
server:

    validate -store packages -lock fhir.lock -version 4.0 -tx https://tx.fhir.org -txCache answers patient.json

Many servers have an address for each version of FHIR. `{release}` in the URL stands for `r3`, `r4` or `r5`, as
`-version` says: `-tx 'https://example.org/{release}'`. It is only added by itself for HL7's servers, as in Java.

### As a server

    validate server 8080 -store packages -lock fhir.lock
    curl http://127.0.0.1:8080/validateResource -H 'Content-Type: application/fhir+json' --data-binary @patient.json

This answers as `validator_cli server` of the Java validator does, so a program that uses that one can use this one for
validation, FHIRPath, snapshots and definitions. What is not in the first release is listed below.
Without `-online` and `-tx` it opens no connection. **With `-tx`, the codes from every request are sent to that terminology
server.** It listens on this machine only, unless `-allowNetworkAccess` is given; then something in front of it has to know who
may use it. `docs/SERVER.md` has the rest, and a running server describes itself at `/docs`.

### A library of guides

A lock may have any number of guides, in any number of versions. With `-choose-guides`, each file or request gets those that it
needs: the ones that define the profiles in its `meta.profile`, or those of `-profile`, and what else it links to. Without it, the guides are
those of `-ig`, as with Java, and a note says which others the files refer to.

    validate -online -store packages -lock fhir.lock -write-lock fhir.lock -ig hl7.fhir.us.core#7.0.0 -ig hl7.fhir.uv.ips
    validate -store packages -lock fhir.lock -choose-guides patient.json

`url|7.0.0` means that version, and a URL without one the newest release for the version of FHIR. The result says which
guides were used (`packages`) and which profiles and extensions the library does not have (`notFound`). Guides that have
nothing to do with the content cannot change its result. The first use of a package takes as long as reading it; what
it defines is then kept in the store, in the folder `index-1`, which can be deleted at any time.

## Where packages come from

There is no package cache that programs share and change behind your back. The program uses what you name and
nothing else, and never looks for `~/.fhir`.

**With a lock.** The store (`-store`) is a folder where each package is a file named by the SHA-256 of its content. Such
a file never changes. Any number of processes can use and fill a store at the same time; a file is compared with
its name each time it is read, so a damaged one is noticed and not used. The lock (`-lock`) is a small JSON file
that says what each name stands for: guides, what they depend on, wildcards, `current` and `dev` builds, and the
latest versions that Java always loads. Keep it with your project. With the same lock you get the same packages, today
and in a year. A package that is not in it is an error that names it.

| To | Use |
|---|---|
| make a lock, or look up again what a run needs | `-write-lock fhir.lock`, with `-online` or a `-package-cache` |
| add a guide, and leave the rest as it is | `-lock fhir.lock -write-lock fhir.lock -online -ig ...` |
| fill a store from a lock, on another machine | `-lock fhir.lock -online`, without files |
| test that a store has all of it, undamaged | `-lock fhir.lock`, without files |

`-write-lock` keeps the entries that a run does not need; delete the file to start again. Several processes can
write to one lock at once, and none loses what another wrote. If two of them find something different for the same
name, the second one leaves the file alone and says so. What was fetched as a `current` build may be gone from the
build server when the next one is published, so keep the store too.

**Without a lock**, names are looked up on each run as Java does it: in the folder of `-package-cache`, which has files
like `hl7.fhir.r4.core#4.0.1.tgz` or the form of Java's `~/.fhir/packages`, and with `-online` at packages2.fhir.org,
packages.fhir.org and, for `current` ones, build.fhir.org. The folder is only read, and what is downloaded is
forgotten at the end. Results may change when a new version is published. It is also slower: see above, also for how to move from such a folder to
a store with a lock.

Servers of your own can be named in a `fhir-settings.json` (`-fhir-settings`).

You need `-additional-resources FILE` only without `-online`, to validate definitions of types that are not in the core
package: guides may define some, and HL7 has a list of them. FILE is a copy of
https://fhir.github.io/ig-registry/additional-resources.json. Without it, such a definition gets a warning that the list
could not be read, and an error that its type is not known.

## Release package

    release/build.sh OUT

builds, from the last commit and with a pinned Rust, a static program for Linux on x86_64 and aarch64, an
archive of each with everything needed offline for R3, R4, R4B and R5, and the container image `fhir-validator:0.1.0`.
It needs Docker. Unpacked it has 209 MB (the archive 185 MB): 23 MB are the program (20 MB for aarch64), 78 MB the 14 packages in
`release/fhir.lock` (46 MB core definitions of four versions of FHIR, 26 MB HL7 terminology and 5 MB extensions, in the
versions that Java loads), and 105 MB their prepared form, which makes a run start in less than 0.1 s. The packages are
compressed already and kept as published, so that their digests can be compared.

    fhir-validator-0.1.0-linux-x86_64/validate -config fhir-validator-0.1.0-linux-x86_64/offline.conf patient.json
    docker run --rm --network none --read-only -v "$PWD:/data:ro" fhir-validator:0.1.0 patient.json

`-config` reads options from a file. There are three in the package:

| File | What it does |
|---|---|
| `offline.conf` | Uses the packages beside it. Opens no connection. The image uses it by itself |
| `fhirsmith-next.conf` | The same, and **sends codes** to https://fhirsmith-next.exe.xyz to be checked |
| `fhirsmith-local.conf` | The same with a server on this machine, in the network of `release/compose.yaml` |

    docker run --rm --read-only -v "$PWD:/data:ro" fhir-validator:0.1.0 \
        -config /opt/fhir-validator/fhirsmith-next.conf patient.json

As a server, with the packages in the image and without a way to anywhere:

    docker run --rm --read-only -p 127.0.0.1:8080:8080 fhir-validator:0.1.0 server 8080 -allowNetworkAccess

To run a terminology server and the validator on one machine, as a command or as a server, see `release/compose.yaml`. `release/smoke.sh OUT`
tests the program and the image without a network against recorded results of Java, and `release/smoke.sh OUT server`
with the server.

The build stops if anything in it compiles C or assembly, and `tools/check_pure_rust.py` tests the same for more
targets. What is not Rust in the static program is the C library, musl, which comes with Rust already compiled. Some
cryptographic crates have single instructions of assembly inside Rust code.

## What is sent

By default, nothing: no connection is opened. This differs from Java, which uses the web and tx.fhir.org unless told
otherwise. The defaults here give the results of Java's `-tx n/a` without a network.

- `-tx URL` sends the codes in your files to that server, with the value sets and code systems needed to check them.
  It does not send whole files. **tx.fhir.org is a public server**; for data about patients, consider one of your own.
- `-ecosystem URL` asks a registry which server is best for each code system. It learns the code systems you use, and
  the servers that it names get codes.
- `-online` sends no content, but it asks package servers for packages and URLs that occur in your files, and
  fetches definitions, keys for signatures and, with `-check-references`, resources from the addresses in your files.
  Whoever wrote a file thereby decides which addresses are asked.

Only `https` and public addresses are used, unless `-fhir-settings` allows more for a server. Certificates are always
verified. `-txLog FILE` records everything that is exchanged with terminology servers.

The cryptography under TLS is `rustls-rustcrypto`, a pre-release that has not been audited and that its authors do not
recommend for production. The usual alternatives contain C or assembly. An application can supply its own client
instead, by implementing `online::http::Http`.

## How closely it follows Java

Measured on 2026-12-22 against `validator_cli` 7.0.10. "Same" means the same issues in the same order, with the same
severity, position and text.

| Compared | Result |
|---|---|
| Official test cases, against what 7.0.10 produces | 1,653 of 1,653 outcomes agree by HL7's own rule, which ignores order |
| Examples of seven guides, without a server | 324 files, 2,346 issues: all the same |
| Definitions of three guides, kept from the authors until the end | 81 files, 951 issues: all the same |
| Randomly damaged copies of files from four guides | of 1,500, 1,480 the same and 7 different; Java crashed on 13 |
| Content of guides from build.fhir.org and packages2.fhir.org, and damaged copies, with a terminology server and with seven combinations of settings | see `docs/CI-ROUNDS.md`; what differs is listed in `docs/adjudications.json` |
| Published examples with tx.fhir.org, for R3, R4 and R5 | 219 files, 2,570 issues, 891 requests: all the same |

The official test cases are newer than release 7.0.10, which fails some of them. This validator fails the same ones.

## Not in the first release

These functions of Java's validator are beside validation, and not part of the first release. The server answers 501, and the command line ends with
an error; both say so.

| Command | Operation of the server | What it does in Java |
|---|---|---|
| `convert` | `/convert` | converts a resource from one format to another, such as JSON to XML |
| `to-version` | `/version` | converts a resource to another version of FHIR |
| `narrative` | `/narrative` | makes the text of a resource |
| `transform` | `/transform` | runs a map (StructureMap) |
| `compile` | `/compile` | compiles a map |
| `factory` | `/testdata` | makes test data |
| `txTests` | `/txTest` | tests a terminology server |

## Known limits

- Messages about content that Java itself fails on (its internal exceptions), and about malformed JSON from a
  terminology server, can differ in wording.
- Not supported: minimum and maximum version settings, proxies, `-resolution-context`, and terminology servers that only
  answer in XML.
- Signatures: certificates in PKCS#12 or JKS files, and some JWE algorithms, are reported as errors.
- Java takes the jurisdiction from the locale of the machine. Here it is the US unless `-jurisdiction` says otherwise.
- Java takes the time zone of the machine for dates that have none, so the same file can be valid on one machine and have an
  error on another. Here it is UTC unless `-timezone` says otherwise.
- `-ig` with the URL of a guide loads its package, not single files from the web.
- The end of a run tells the terminology server to forget what it kept for us, which Java's command line does not do.
- Rare content where the message or its column can differ from Java's: XML in CESU-8; UTF-16 with half a surrogate or an odd
  byte; some names and characters in XML 1.1; comments and instructions in XML just where Java's buffer of 32 bytes ends.
- Digits of other scripts (as in `１２`) count as Java counts them where that was seen. Not compared with Java: the expiry of a health
  link, the time of a signature, literals in FHIRPath, instants, and the year of a date.
- A cache folder (`-txCache`) in another version of Java's format is refused, where Java would clear it.

More detail is in `TRACKER.md`; `STATE.md` describes how results are measured. See `NOTICE` for the origin of the rules
and data.
