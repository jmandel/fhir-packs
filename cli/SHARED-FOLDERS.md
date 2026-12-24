# Shared offline folders

```sh
fhirpack pull hl7.fhir.r4.core#4.0.1 --cache ./my-packs
fhirpack validate --cache ./my-packs --offline hl7.fhir.r4.core#4.0.1 --input patient.json
```

Use the folder selected in the browser. The CLI also accepts `--catalog-dir`. Specify the desired editions with `--with-editions` on pull and `--editions` on validation. Offline validation defaults to no optional editions. Use `--cache-dir` separately for a temporary Range cache. The SDK equivalent of `--cache` is `sharedDir`.

Only select a folder you trust. Offline mode uses its local trust store and pinned engine. Pass `--trust-store` pointing outside the folder for independent pins. Online pulls use the installed CLI pins or explicit engine and trust overrides. A pull downloads whole verified SQZ files and commits a pack record last. ZIP export remains available with `--out`.
