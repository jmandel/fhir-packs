// Shared by the generated per-case wrappers (see run_matrix.py).  The wrapper
// imports the unmodified upstream case module and passes its request builder
// and pool here, so the requests are the ones the upstream script sends.
//
// MODE=timed    every response is classed full / empty / negative / error and
//               timed per class; responses whose request is in the oracle are
//               digested and compared.
// MODE=capture  walks a systematic sample of the pool once, one request at a
//               time per client, and logs one JSON line per answer.
import http from 'k6/http';
import crypto from 'k6/crypto';
import exec from 'k6/execution';
import { Trend, Counter } from 'k6/metrics';

const BASE = __ENV.BASE_URL;
const CASE = __ENV.TEST_ID;
const MODE = __ENV.MODE || 'timed';
const HEADERS = { Accept: 'application/fhir+json' };
const oracle = MODE === 'timed' && __ENV.ORACLE ? JSON.parse(open(__ENV.ORACLE)) : {};

const classes = ['full', 'empty', 'negative', 'error'];
const time = {}, seen = {};
for (const c of classes) {
  time[c] = new Trend(`time_${c}`, true);
  seen[c] = new Counter(`seen_${c}`);
}
const checked = new Counter('digest_checked');
const differed = new Counter('digest_differed');

export const options = {
  summaryTrendStats: ['avg', 'min', 'med', 'max', 'p(90)', 'p(95)', 'p(99)', 'count'],
  discardResponseBodies: false,
};

// Values a server stamps on each response (a fresh id, the clock).
export function stable(body) {
  return body
    .replace(/"(identifier|timestamp|lastUpdated)"\s*:\s*"[^"]*"/g, '"$1":""')
    .replace(/"id"\s*:\s*"(urn:uuid:)?[0-9a-fA-F]{8}-[0-9a-fA-F-]{27}"/g, '"id":""');
}

function parsed(res) {
  try { return JSON.parse(res.body); } catch (e) { return null; }
}

export function classify(res, json) {
  if (res.status === 0 || res.status >= 500) return 'error';
  const notFound = res.status === 404 ||
    (json && json.resourceType === 'OperationOutcome' && json.issue && json.issue[0] && json.issue[0].code === 'not-found');
  if (CASE === 'LK05') return notFound ? 'negative' : (res.status === 200 ? 'full' : 'error');
  if (res.status !== 200 || !json) return 'error';
  if (json.resourceType === 'ValueSet') {
    if (!json.expansion) return 'error';
    return (json.expansion.contains || []).length ? 'full' : 'empty';
  }
  if (json.resourceType === 'Bundle') return (json.entry || []).length ? 'full' : 'empty';
  if (json.resourceType === 'Parameters') {
    const result = (json.parameter || []).find((p) => p.name === 'result');
    return result && result.valueBoolean === false ? 'negative' : 'full';
  }
  return 'error';
}

function send(req) {
  const params = { headers: Object.assign({}, HEADERS, req.headers || {}), tags: { name: CASE } };
  return req.method === 'POST' ? http.post(BASE + req.path, req.body, params) : http.get(BASE + req.path, params);
}

const key = (req) => `${req.method || 'GET'} ${req.path} ${req.body || ''}`;
const sha = (text) => crypto.sha256(text, 'hex');

function meaning(json) {
  if (!json) return null;
  if (json.resourceType === 'ValueSet' && json.expansion) {
    const codes = (json.expansion.contains || []).map((c) => `${c.system}|${c.code}`);
    return { n: codes.length, total: json.expansion.total === undefined ? null : json.expansion.total,
             ordered: sha(codes.join(' ')), set: sha(codes.slice().sort().join(' ')) };
  }
  if (json.resourceType === 'Bundle') {
    const urls = (json.entry || []).map((e) => `${e.resource && e.resource.url}|${e.resource && e.resource.version}`).sort();
    return { n: urls.length, total: json.total === undefined ? null : json.total, set: sha(urls.join(' ')) };
  }
  if (json.resourceType === 'Parameters') {
    const out = {};
    const targets = [];
    for (const p of json.parameter || []) {
      if (p.name === 'result') out.result = p.valueBoolean;
      if (p.name === 'outcome') out.outcome = p.valueCode;
      if (p.name === 'display') out.display = p.valueString;
      if (p.name === 'match') {
        for (const part of p.part || []) {
          if (part.name === 'concept' && part.valueCoding) targets.push(`${part.valueCoding.system}|${part.valueCoding.code}`);
        }
      }
    }
    if (targets.length) out.targets = targets.sort().join(' ');
    return out;
  }
  return { type: json.resourceType };
}

export function run(pool, request) {
  if (MODE === 'capture') {
    const stride = Math.max(1, parseInt(__ENV.STRIDE || '1'));
    const passes = parseInt(__ENV.PASSES || '1');
    return function () {
      const at = exec.scenario.iterationInTest;
      const index = (Math.floor(at / passes) * stride) % pool.length;
      const req = request(pool[index]);
      const res = send(req);
      const json = parsed(res);
      console.log(JSON.stringify({ key: key(req), index, status: res.status, class: classify(res, json),
        digest: sha(stable(res.body || '')), bytes: (res.body || '').length, ms: res.timings.duration,
        meaning: meaning(json) }));
    };
  }
  return function () {
    const req = request(pool[Math.floor(Math.random() * pool.length)]);
    const res = send(req);
    const kind = classify(res, parsed(res));
    time[kind].add(res.timings.duration);
    seen[kind].add(1);
    const want = oracle[key(req)];
    if (want !== undefined) {
      checked.add(1);
      if (sha(stable(res.body || '')) !== want) differed.add(1);
    }
  };
}

export function handleSummary(data) {
  if (!__ENV.OUT) return {};
  const m = data.metrics;
  const trend = (name) => (m[name] ? m[name].values : null);
  const count = (name) => (m[name] ? m[name].values.count : 0);
  const out = {
    case: CASE, mode: MODE, vus: parseInt(__ENV.VUS || '0'),
    all: trend('http_req_duration'), requests: count('http_reqs'), rate: m.http_reqs ? m.http_reqs.values.rate : null,
    classes: {}, digest_checked: count('digest_checked'), digest_differed: count('digest_differed'),
  };
  for (const c of classes) out.classes[c] = { count: count(`seen_${c}`), time: trend(`time_${c}`) };
  return { [__ENV.OUT]: JSON.stringify(out) };
}
