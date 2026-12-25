Run `adjudicate-js.cjs` from the handoff root, passing a FHIRsmith checkout, the appropriate 20260701 edition, engine type, the request-pool file, and the output path. The SQLite-v2 worker used the same database as the Rust tests. The classic worker used the original SNOMED cache for that release. Node 24.16.0 and FHIRsmith commit 32e35f4d7aac726148d812155359467cd7d6c48b were used for both. The R4 REST controls use the same explicit edition in each request.

```bash
node adjudicate-js.cjs "$FHIRSMITH_JS" "$DB" v2 compatibility/requests.json compatibility/reference-v2.json
node adjudicate-js.cjs "$FHIRSMITH_JS" "$CLASSIC_CACHE" classic compatibility/requests.json compatibility/reference-classic.json
python adjudicate_http.py --requests compatibility/requests.json --out compatibility/tx-dev.json --endpoint https://tx-dev.fhir.org/r4
python adjudicate_http.py --requests compatibility/requests.json --repo "$REPO" --manifest "$MANIFEST" --binary "$FIXED" --out compatibility/fix-only.json
python compatibility/adjudicate.py --data compatibility --database "$DB" --out compatibility/adjudication.json
```
