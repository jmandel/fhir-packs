The BCP 47 display translations come from the FHIRsmith language provider's
`tx/data/languages.csv` and `tx/data/regions.csv` in the pinned
`engine-pr-fixes/cut` reference. The JSON preserves the translated columns,
maps the source column `jp` to BCP 47 `ja`, and omits English, which is already
supplied by the language registry. FHIRsmith's BSD license accompanies the data.

Source SHA-256 digests

| File | SHA-256 |
| --- | --- |
| `languages.csv` | `e2399dbca8d40d36ea1f1545053054a44cf06f6ad3a15cae91934edabb12eba4` |
| `regions.csv` | `5b6ebd8de32dda7ea2912007ff5b2702c64e65dfe7060714b14c9daad42423a0` |

From the repository root, reproduce and compare the complete artifact byte-for-byte:

```sh
python3 tools/import_bcp47_displays.py ../.agent-scratch/engine-pr-fixes/cut/tx/data "$TMPDIR/bcp47-display.json"
cmp "$TMPDIR/bcp47-display.json" src/engine/data/bcp47-display.json
```

The importer checks both source files before writing. It preserves Unicode, trims cells and emits sorted UTF-8 JSON.

`fhirsmith-messages.json` holds FHIRsmith's message templates (`translations/Messages.properties`
and `Messages_<lang>.properties`, read as `library/i18nsupport.js` reads them) for the message ids
this server names somewhere in `src/` (with or without a `_one`/`_other` plural suffix), in every
language that has the message. It is made from the oracle checkout `task242/pr489` (branch
`pr489`, FHIRsmith `sqlite-v2-format-round2` at `3d51805a`, which contains upstream main `c31df34d`
and adds `UNII_CODE_NOT_FOUND`, `FILTER_CODE_NOT_VALID` and `FILTER_CODE_NOT_IN_VALUE_SET`, the
messages terminology files name by id); after adding a message id to the server, make it again:

```sh
python3 -I tools/import_fhirsmith_messages.py ../.agent-scratch/fhirsmith-next/task242/pr489/translations src src/engine/data/fhirsmith-messages.json
```

| File | SHA-256 |
| --- | --- |
| `Messages.properties` | `672aca4d8c7b93aaa072ecb6378e08ec8821ce2533a31bc81214111ea7144851` |
| `Messages_ar.properties` | `c6bb40a5d9d66962fdfa74c5af3e1a012f0691c53e8b701c5c4648ea3d82ec3d` |
| `Messages_de.properties` | `53b0f8a12102cd8e1a5cb31af22aa6b2452a89c488e6a611e8f1142f09e6ad5d` |
| `Messages_es.properties` | `b9c484b8082132122f1af357e1907813d57e5f5a0139d29f234443c028388c08` |
| `Messages_ja.properties` | `e0ddbc20a608c3d377db865b236a5c87c36bb35a473ccd36ae7d3bd9b646e600` |
| `Messages_nl.properties` | `a036c830fb604c331df8c3e1e3f8962acef92331ac37f51c17e8ea5ade40c2c6` |
| `Messages_pt.properties` | `5a89b7652df9d428626e8ef95ee15b2444f5ca2d2f6751351ca24135bf2d3119` |
| `Messages_tl.properties` | `36907fb94051e853fd85dd44e1521536088b0553bb2399f8b4ef23eaca01adc5` |

(`Messages_fr`, `_ru`, `_uz` and `_zh` hold no messages.) The importer's properties reader was
checked against the `properties-file` package FHIRsmith uses on all twelve files: equal.
