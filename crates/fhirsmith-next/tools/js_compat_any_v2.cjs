'use strict';
// Preload for tools/js_edition_compat.py (informational probe only): lets the JS FHIRsmith
// library register a sqlite-v2 file of ANY code system through its generic sqlite-v2 provider,
// by skipping loadSqliteV2's check that a `loinc-v2:` / `snomed-v2:` / `rxnorm-v2:` file holds that
// system. It shows what the JS reader would answer for NDC or ICD-11 if a loader admitted them
// as they are. Nothing in the JS checkout is changed; the stock server refuses such files.
const path = require('path');
const { Library } = require(path.join(process.cwd(), 'tx/library.js'));

Library.prototype.loadSqliteV2 = async function (type, details, isDefault, mode) {
  const fn = await this.getOrDownloadFile(details);
  if (mode !== 'cs') return;
  const { loadSqliteV2Factory } = require(path.join(process.cwd(), 'tx/sqlite-v2'));
  const factory = await loadSqliteV2Factory(this.i18n, fn);
  this.registerProvider(fn, factory, isDefault);
};
