/* Evaluate concrete/concept controls with FHIRsmith's actual ValueSet expansion worker. */
const fs = require("fs"),
  path = require("path");
const [sourcePath, database, mode, fixturePath, outputPath] =
  process.argv.slice(2);
const source = path.resolve(sourcePath),
  db = path.resolve(database),
  fixtures = JSON.parse(fs.readFileSync(fixturePath));
const output = path.resolve(outputPath);
process.chdir(source);
global.test = { skip() {} };
const { TestUtilities } = require(source + "/tests/test-utilities");
const { OperationContext } = require(source + "/tx/operation-context");
const { ExpandWorker, ValueSetExpander } = require(source +
  "/tx/workers/expand");
const ValueSet = require(source + "/tx/library/valueset");
const { TxParameters } = require(source + "/tx/params");
const { SearchFilterText } = require(source + "/tx/library/designations");
(async () => {
  const ld = await TestUtilities.loadLanguageDefinitions(),
    i18n = await TestUtilities.loadTranslations(ld);
  const factory =
    mode === "classic"
      ? new (require(source + "/tx/cs/cs-snomed").SnomedServicesFactory)(
          i18n,
          db,
          "read"
        )
      : new (require(source + "/tx/sqlite-v2/snomed").SnomedV2Factory)(
          i18n,
          db
        );
  await factory.load();
  const provider = {
    getCodeSystemProvider: async (ctx, url) =>
      url === "http://snomed.info/sct" ? factory.build(ctx, []) : null,
    loadSupplements: () => [],
    findValueSet: async () => null,
    listVersions: () => [],
    listCodeSystemVersions: async () => [],
    getFhirVersion: () => "4.0.1",
  };
  const results = {};
  for (const item of fixtures) {
    const ctx = new OperationContext("en", i18n);
    const worker = new ExpandWorker(
      ctx,
      { info() {}, debug() {}, warn() {}, error() {} },
      provider,
      ld,
      i18n
    );
    worker.additionalResources = [];
    const params = new TxParameters(ld, i18n, false);
    params.count = 1000;
    params.offset = 0;
    params.filter = "";
    try {
      const value = item.body.parameter[0].resource;
      const response = await new ValueSetExpander(worker, params).expand(
        new ValueSet(value),
        new SearchFilterText("")
      );
      const body = response.jsonObj || response;
      results[item.id] = {
        result: "success",
        codes: (body.expansion.contains || []).map((i) => i.code),
        body,
      };
    } catch (e) {
      results[item.id] = {
        result: "error",
        message: String(e.message || e),
        code: e.code || null,
        status: e.status || null,
        issue: e.outcome || null,
      };
    }
  }
  fs.writeFileSync(output, JSON.stringify(results, null, 1));
  await factory.close?.();
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
