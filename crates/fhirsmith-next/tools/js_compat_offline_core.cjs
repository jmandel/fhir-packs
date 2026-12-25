'use strict';
// Preload for the JS server under tools/js_edition_compat.py: resolve the two FHIR core packages to
// fixed versions so startup makes no package-server request. The module moved between JS revisions.
const fs = require('fs');
const path = require('path');
const file = ['library/fhir/package-manager.js', 'library/package-manager.js']
  .map(p => path.join(process.cwd(), p)).find(p => fs.existsSync(p));
if (!file) throw new Error('js_compat_offline_core: package-manager.js not found under ' + process.cwd());
const { PackageManager } = require(file);
const original = PackageManager.prototype.resolveVersion;
PackageManager.prototype.resolveVersion = async function (id, version) {
  if (!version && id === 'hl7.fhir.r3.core') return '3.0.2';
  if (!version && id === 'hl7.fhir.r4.core') return '4.0.1';
  if (!version && id === 'hl7.fhir.r5.core') return '5.0.0';
  return original.call(this, id, version);
};
