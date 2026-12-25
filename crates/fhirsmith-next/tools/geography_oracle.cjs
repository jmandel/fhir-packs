// Exercise the pinned FHIRsmith provider classes directly, without a network server.
const path = require('node:path');
const root = path.resolve(process.argv[2]);
const {Languages, LanguageDefinitions} = require(root + '/library/languages');
const {I18nSupport} = require(root + '/library/i18nsupport');
const {OperationContext} = require(root + '/tx/operation-context');
const {FilterExecutionContext} = require(root + '/tx/cs/cs-api');
const {CountryCodeFactoryProvider} = require(root + '/tx/cs/cs-country');
const {AreaCodeFactoryProvider} = require(root + '/tx/cs/cs-areacode');
async function build(Factory, language, i18n) {
  const factory = new Factory(i18n);
  await factory.load();
  const langs = Languages.fromAcceptLanguage(language, i18n.languageDefinitions, false);
  return factory.build(new OperationContext(langs, i18n), []);
}

async function row(provider, concept) {
  return {
    code: await provider.code(concept),
    display: await provider.display(concept),
    inactive: await provider.isInactive(concept),
    definition: await provider.definition(concept),
  };
}

async function select(provider, property, operator, value) {
  const ctx = new FilterExecutionContext(true);
  await provider.filter(ctx, true, property, operator, value);
  const [filter] = await provider.executeFilters(ctx);
  const rows = [];
  while (await provider.filterMore(ctx, filter)) {
    rows.push(await row(provider, await provider.filterConcept(ctx, filter)));
  }
  return rows;
}

async function inventory(provider) {
  const iterator = await provider.iterator();
  const rows = [];
  for (let c = await provider.nextContext(iterator); c; c = await provider.nextContext(iterator)) {
    rows.push(await row(provider, c));
  }
  return {system: provider.system(), version: provider.version(), rows};
}

async function main() {
  const definitions = await LanguageDefinitions.fromFiles(path.join(root, 'tx/data'));
  const i18n = new I18nSupport(root, definitions);
  const iso = await build(CountryCodeFactoryProvider, 'en', i18n);
  const isoFr = await build(CountryCodeFactoryProvider, 'fr', i18n);
  const area = await build(AreaCodeFactoryProvider, 'en', i18n);
  const result = {
    iso: await inventory(iso),
    areas: await inventory(area),
    alpha2: await select(iso, 'code', 'regex', '[A-Z]{2}'),
    anchored: await select(iso, 'code', 'regex', 'US|NZ'),
    regions: await select(area, 'type', '=', 'region'),
    countries: await select(area, 'class', '=', 'country'),
    french: await row(isoFr, 'FR'),
  };
  process.stdout.write(JSON.stringify(result) + '\n');
}

main().catch((error) => { console.error(error); process.exitCode = 1; });
