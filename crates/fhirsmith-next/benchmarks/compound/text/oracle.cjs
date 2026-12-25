"use strict";
const fs = require("fs"),
  path = require("path");
const r = __dirname;
const outDir = process.env.TX055_TEXT_OUT;
const js = process.env.FHIRSMITH_JS;
const file = process.env.SNOMED_EDITION;
const { V2Store } = require(js + "/tx/sqlite-v2/store");
const { sctTextSearch, textIndexOf, loincTextSearch } = require(js +
  "/tx/sqlite-v2/text-index");
const { TextQuery } = require(js + "/tx/library/text-match");
const cases = JSON.parse(fs.readFileSync(path.join(r, "cases.json")));
const store = new V2Store(file);
const db = store.db,
  ids = new Map(),
  codes = [],
  ord = new Int32Array(store.conceptCount + 1);
let i = 0;
for (const [id, c] of db
  .prepare("select concept_id,code from concept order by length(code),code")
  .raw()
  .iterate()) {
  codes[id] = c;
  ids.set(c, id);
  ord[id] = i++;
}
// Property IDs are local to the edition. Resolve the wire predicate before walking raw edges.
const hierarchyProperty = db
  .prepare("SELECT property_id FROM property_def WHERE is_hierarchy=1")
  .pluck()
  .get();
const siteProperty = db
  .prepare("SELECT property_id FROM property_def WHERE code='363698007'")
  .pluck()
  .get();
const parents = new Map(),
  sites = new Map(),
  active = store.active();
for (const [child, p, target] of db
  .prepare(
    "select source_id,property_id,target_id from concept_link where active=1 and property_id in (?,?)"
  )
  .raw()
  .iterate(hierarchyProperty, siteProperty)) {
  const table = p === hierarchyProperty ? parents : sites;
  if (!table.has(target)) table.set(target, []);
  table.get(target).push(child);
}
const nameCount = new Uint32Array(store.conceptCount + 1);
for (const [id, n] of db
  .prepare(
    "select concept_id,count(*) from designation where active=1 and (language='en' or language like 'en-%') group by concept_id"
  )
  .raw()
  .iterate())
  nameCount[id] = n;
const source = new Map();
function members(prop, v) {
  const key = prop + v;
  if (source.has(key)) return source.get(key);
  let root = ids.get(v),
    m;
  if (prop === "concept") {
    m = new Set([root]);
    for (const x of m) for (const y of parents.get(x) || []) m.add(y);
  } else m = new Set(sites.get(root) || []);
  source.set(key, m);
  return m;
}
const loinc = new V2Store(process.env.LOINC_EDITION);
const lclass = new Set(
  loinc.db
    .prepare(
      "select distinct a.source_id from concept_link a join property_def p using(property_id) join concept target on target.concept_id=a.target_id where p.code='CLASS' and target.display='CHEM' and a.active=1"
    )
    .pluck()
    .all()
);
const lrank = loinc.db
  .prepare("select data from system_order where name='rank'")
  .pluck()
  .get();
const out = {},
  idx = textIndexOf(store, "snomed");
for (const [id, text, language, prop, op, value, extra] of cases) {
  const preferred = language.split("-")[0],
    lang = idx.langs.has(preferred) ? preferred : "en",
    m = members(prop, value);
  const stats = { rows: 0, statements: 0 };
  const order = sctTextSearch(store, text, lang, (id) => ord[id], stats).ids;
  const lexical = new TextQuery(text)
    .tokens(lang)
    .map((t) => idx.conceptsFor(lang, t));
  const lex = lexical
    .reduce((a, b) => a.andInPlace(b))
    .andInPlace(active)
    .toArray();
  let head = lex,
    cutoff = null;
  if (lexical.length === 1 && lex.length) {
    const counts = idx.counts(lang);
    const ws = lex.map((id) => counts[id] || 1).sort((a, b) => a - b);
    cutoff = ws[Math.min(199, ws.length - 1)];
    head = lex.filter((id) => (counts[id] || 1) <= cutoff);
  }
  const narrow = head.filter((x) => m.has(x));
  const names = (a) =>
    lang === "en" ? a.reduce((s, x) => s + nameCount[x], 0) : 0;
  const kept = Array.from(order).filter((id) => m.has(id));
  out[id] = {
    codes: kept.map((x) => codes[x]),
    globalRanked: order.length,
    structural: m.size,
    globalPostingIds: lex.length,
    localPostingIds: lex.filter((x) => m.has(x)).length,
    cutoff,
    globalRefined: head.length,
    localRefined: narrow.length,
    globalTermsScored: names(head),
    localTermsScored: names(narrow),
  };
  // On small structural scopes, read every active candidate description directly.
  // This also checks the lexical index itself without using its postings for membership.
  if (m.size <= 4000) {
    const raw = new Set();
    const q = new TextQuery(text);
    const candidateIds = Array.from(m).filter((x) => active.has(x));
    const codePrefix = /^[1-9][0-9]{0,17}$/.test(text);
    if (codePrefix)
      for (const x of candidateIds) {
        if (codes[x].length <= 18 && codes[x].startsWith(text)) raw.add(x);
      }
    let descriptions = 0;
    const scan = db
      .prepare(
        "SELECT concept_id,term FROM designation WHERE active=1 AND concept_id IN (SELECT value FROM json_each(?)) AND (lower(coalesce(language,'en'))=? OR lower(language) LIKE ?||'-%')"
      )
      .raw();
    for (const [x, name] of scan.iterate(
      JSON.stringify(candidateIds),
      lang,
      lang
    )) {
      descriptions++;
      if (
        q.tokens(lang).length === 1
          ? q.nameMatches(name, lang)
          : q.nameRank(name, lang) > 0
      )
        raw.add(x);
    }
    if (raw.size !== kept.length || kept.some((x) => !raw.has(x)))
      throw Error("Primary description mismatch: " + id);
    out[id].primaryDescriptionsRead = descriptions;
    out[id].primaryMembershipCount = raw.size;
  }
  if (extra) {
    const ranks = loincTextSearch(loinc, text, preferred, (i) =>
      lrank.readUInt32LE(i * 4)
    ).ids;
    const chosen = Array.from(ranks).filter((x) => lclass.has(x));
    const rows = loinc.conceptRows(chosen);
    const lc = chosen.map((x) => rows.get(x).code);
    out[id].loincCodes = lc;
    out[id].loincPosition = extra;
  }
  console.log(
    id,
    m.size,
    order.length,
    kept.length,
    head.length,
    narrow.length
  );
}
fs.writeFileSync(path.join(outDir, "oracle.json"), JSON.stringify(out));
loinc.close();
store.close();
