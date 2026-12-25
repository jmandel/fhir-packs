// Replay the same fixed sequence on each engine and verify each timed answer
// against that engine's independently captured fields.
import http from 'k6/http';
import exec from 'k6/execution';
import { Counter, Trend } from 'k6/metrics';
import { SharedArray } from 'k6/data';

const rows = new SharedArray('wires', () => JSON.parse(open(__ENV.INPUT)).wires);
const schedule = new SharedArray('schedule', () => JSON.parse(open(__ENV.INPUT)).schedule);
const latency = new Trend('qualified_http', true);
const checked = new Counter('checked_answers');
const failed = new Counter('witness_failures');
export const options = {summaryTrendStats: ['med', 'p(95)', 'p(99)', 'count']};

function summarize(resource, family) {
  const result = {type: resource.resourceType};
  let entries;
  if (resource.resourceType === 'ValueSet') {
    const expansion = resource.expansion;
    result.offset = expansion.offset || 0;
    result.total = expansion.total ?? null;
    entries = [];
    function add(rows, system) {
      for (const row of rows) {
        const uri = row.system ?? system;
        if ('code' in row) entries.push([uri, row.code]);
        if (row.contains) add(row.contains, uri);
      }
    }
    add(expansion.contains || [], null);
  } else if (resource.resourceType === 'Bundle') {
    result.total = resource.total ?? null;
    entries = (resource.entry || []).filter(e => e.resource).map(e => {
      const r = e.resource;
      return [r.resourceType, r.url ?? null, r.version ?? null];
    });
  } else if (resource.resourceType === 'OperationOutcome') {
    result.issues = (resource.issue || []).map(i => [i.severity, i.code]);
  } else if (resource.resourceType === 'Parameters') {
    const params = resource.parameter || [];
    const values = name => params.filter(p => p.name === name).map(p => {
      const key = Object.keys(p).find(k => k.startsWith('value'));
      return key ? p[key] : null;
    });
    const primary = family === 'SS01' ? 'outcome' : family.startsWith('LK') ? 'display' : 'result';
    const found = values(primary);
    result[primary] = found.length === 1 ? found[0] : null;
    for (const key of ['code', 'system', 'normalized-code']) {
      const v = values(key);
      if (v.length) result[key] = v[0];
    }
    if (family.startsWith('CM')) {
      entries = [];
      for (const param of params.filter(p => p.name === 'match')) {
        for (const part of param.part || []) {
          if (part.name === 'concept') {
            const c = part.valueCoding || {};
            entries.push([c.system ?? null, c.code ?? null]);
          }
        }
      }
    }
  }
  if (entries) {
    result.n = entries.length;
    result.first = entries[0] || null;
    result.last = entries[entries.length - 1] || null;
  }
  return result;
}

export default function () {
  const index = exec.scenario.iterationInTest;
  const row = rows[schedule[index]];
  const w = row.wire;
  const headers = Object.assign({Accept: 'application/fhir+json'}, w.headers || {});
  const response = http.request(w.method || 'GET', __ENV.BASE + w.path, w.body || null,
    {headers, tags: {name: __ENV.FAMILY}});
  if (index < Number(__ENV.WARM)) return;
  let ok = response.status === row[__ENV.ARM + '_status'];
  if (ok) {
    try {
      const expected = row.witness[__ENV.ARM];
      const observed = summarize(response.json(), __ENV.FAMILY);
      ok = Object.keys(expected).every(k => JSON.stringify(expected[k]) === JSON.stringify(observed[k]));
    } catch (_) { ok = false; }
  }
  checked.add(1);
  failed.add(ok ? 0 : 1);
  // Keep failed witnesses in the distribution. The report flags every affected cell.
  latency.add(response.timings.duration);
}
