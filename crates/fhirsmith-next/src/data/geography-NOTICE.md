# Finite country and area tables

`geography.json` contains compact rows derived from `tx/cs/cs-country.js` and `tx/cs/cs-areacode.js` in the BSD-3-Clause FHIRsmith repository. Copyright (c) 2025–2026 Health Intersections Pty Ltd and the FHIRsmith contributors. See [the upstream license](geography-LICENSE.txt) and [the pinned revision](https://github.com/HealthIntersections/FHIRsmith/tree/3a6fece67c33b905b808657581e2155be7c93b5c).

The country table is the upstream provider's ISO 3166 edition labelled 2018. It preserves authored code order, English and French labels, former-code inactivity, definitions and user-assigned markers. The UN M49 table is unversioned in the provider and preserves its original country and region classifications. These rows are derived from the specified provider files. The importer verifies the SHA-256 of each source.

```sh
python3 tools/build_geography.py "$fhirsmith/tx/cs/cs-country.js" \
  "$fhirsmith/tx/cs/cs-areacode.js" src/data/geography.json
```

The independent oracle executes the pinned provider classes with their own lookup, iteration and filters. With the standalone server running, compare its R4 and R5 responses to those rows:

```sh
runs=$(realpath ../.agent-scratch/fhirsmith-next/runs)
node tools/geography_oracle.cjs "$fhirsmith" > "$runs/geography-upstream.json"
python3 tools/check_geography.py http://127.0.0.1:19730/r4 \
  "$runs/geography-upstream.json" "$runs/geography-r4.json"
python3 tools/check_geography.py http://127.0.0.1:19730/r5 \
  "$runs/geography-upstream.json" "$runs/geography-r5.json"
```

Pass `--clinical` when the manifest also installs ISO 3166 edition `20210120` to check explicit lookup against that edition.
