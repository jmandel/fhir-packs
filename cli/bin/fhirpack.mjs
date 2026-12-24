#!/usr/bin/env node
// `fhirpack` CLI — Unified client-composed & offline-verified FHIR validation packs (M1 WASM)
//
// Exit codes for `validate`:
//   0 = completed conformant
//   1 = validation error / fatal issue
//   2 = incomplete terminology coverage under `--strict`
//   3 = trust, I/O, or runtime failure

import fs from 'node:fs';
import path from 'node:path';
import {
  composePack,
  replayCaseCapsule,
  DEFAULT_GCS_BASE,
  DEFAULT_LOCAL_CATALOG,
  EXAMPLES,
  openPack,
  planPack,
  pullPack,
  verifyPack,
} from '../src/index.mjs';

function parseArgs(argv) {
  const pos = [];
  const flags = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a.startsWith('--')) {
      const eq = a.indexOf('=');
      if (eq !== -1) {
        flags[a.slice(2, eq)] = a.slice(eq + 1);
      } else {
        const key = a.slice(2);
        const next = argv[i + 1];
        if (next !== undefined && !next.startsWith('--')) {
          flags[key] = next;
          i++;
        } else {
          flags[key] = true;
        }
      }
    } else {
      pos.push(a);
    }
  }
  return { pos, flags };
}

function splitList(val) {
  if (!val || val === true) return [];
  return String(val).split(',').map((s) => s.trim()).filter(Boolean);
}

function parseEditionsFlag(val, defaultVal) {
  if (val === undefined) return defaultVal;
  if (val === 'none' || val === '') return [];
  if (val === 'default') return 'default';
  return splitList(val);
}

function looksLikeMissingLocalPath(target) {
  return (
    target.endsWith('.fhirpack') ||
    target.startsWith('./') ||
    target.startsWith('../') ||
    target.startsWith('/')
  );
}

function printHelp() {
  console.error(`fhirpack v0.2.0 — Client-composed & offline-verified FHIR validation packs (M1 WASM)

Usage:
  fhirpack plan <preset|roots> [--editions none|default|sct-us,loinc,rxnorm] [--offline] [--compact] [--json]
  fhirpack validate <preset|roots|path.fhirpack|dir> [--range|--offline] [--editions ...] [--compact]
                    [--input file.json --profile URL | --example <id> | --system URI --code CODE]
                    [--lang de-CH] [--strict] [--save-case FILE]
                    [--privacy-mode fast|private|disconnected] [--compact-tier none|codes|displays]
                    [--unknowables-policy strict|warn-display] [--allow-fallback]
  fhirpack replay FILE [--engine PATH] [--trust-store PATH]
  fhirpack compose <root1> [<root2> ...] --out <dir> [--editions none|sct-us,loinc,rxnorm] [--offline|--range]
  fhirpack pull <preset> --legacy [--offline] [--with-editions sct-us,loinc,rxnorm] [--full] --out <file.fhirpack>
  fhirpack verify <preset|roots|zip|dir> [--range --probe-blocks 0,1] [--tamper-test]

Options: --engine <path> (or FHIR_WASM_PATH), --clock <epoch-seconds>
--privacy private --compact codes|displays selects signed clinical projections.\nLegacy catalog / Ed25519 commands (pull and bare --compact) require --legacy.

Examples (--example):
  ${Object.keys(EXAMPLES).join(', ')}
`);
}

async function main() {
  const { pos, flags } = parseArgs(process.argv.slice(2));
  if (flags.version === true) {
    console.log(JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url))).version);
    return;
  }
  if (typeof flags.compact === 'string') {
    if (flags['compact-tier']) throw Error('Choose --compact or --compact-tier');
    flags['compact-tier'] = flags.compact;
    delete flags.compact;
  }
  const cmd = pos[0];
  if (!cmd || cmd === 'help' || flags.help) {
    printHelp();
    process.exit(0);
  }

  const clockEpoch = flags.clock === undefined ? undefined : Number(flags.clock);
  if (clockEpoch !== undefined && (flags.clock === true || !Number.isSafeInteger(clockEpoch) || clockEpoch < 0))
    throw new Error('--clock requires nonnegative integer epoch seconds');
  const common = {
    release: flags.release,
    privacyMode: flags['privacy-mode'] || flags.privacy || (flags.offline ? 'disconnected' : 'fast'),
    compactTier: flags['compact-tier'],
    unknowablesPolicy: flags['unknowables-policy'] || 'strict',
    allowFallback: flags['allow-fallback'] === true,
    captureCase: Boolean(flags['save-case']),
    legacy: flags.legacy === true,
    clockEpoch,
    gcsBase: flags['gcs-base'] || process.env.FHIRPACK_GCS_BASE || DEFAULT_GCS_BASE,
    localCatalogDir:
      flags['catalog-dir'] || (fs.existsSync(DEFAULT_LOCAL_CATALOG) ? DEFAULT_LOCAL_CATALOG : null),
    cacheDir: flags['cache-dir'] || '.fhirpack/cache',
    trustStorePath: flags['trust-store'] || undefined,
    enginePath: flags.engine || undefined,
    editionsDir: flags['editions-dir'] || undefined,
  };

  if (cmd === 'replay') {
    if (!pos[1]) throw Error('Specify a case capsule file');
    const r = await replayCaseCapsule(pos[1], common);
    console.log(JSON.stringify(r));
    process.exitCode = r.complete === false || r.coverage === 'Uncovered' ? 2 :
      r.valid === false || r.result === false ? 1 : 0;
    return;
  }
  function capture(pack) {
    if (flags['save-case']) fs.writeFileSync(flags['save-case'], JSON.stringify(pack.exportCaseCapsule()),
      { flag: 'wx', mode: 0o600 });
  }
  if (cmd === 'plan') {
    const target = pos[1];
    if (!target) {
      throw new Error('Usage: fhirpack plan <preset|roots> [--editions ...] [--offline] [--compact] [--json]');
    }
    const report = await planPack({
      ...common,
      preset: target,
      offline: Boolean(flags.offline),
      source: flags.offline ? 'offline' : 'range',
      compact: Boolean(flags.compact),
      editions: parseEditionsFlag(flags.editions, ['sct-us', 'loinc', 'rxnorm']),
      release: flags.release || undefined,
    });
    if (flags.json) {
      console.log(JSON.stringify(report, null, 2));
    } else {
      console.log(`Target: ${report.preset} (${report.mode}${report.compact ? ', compact' : ''})`);
      if (report.snapshotSha) console.log(`Snap:   ${report.snapshotSha}`);
      console.log(
        `Lock:   ${report.lockSha} (${report.lockBytes} B, ${report.routesCount} routes, ${report.scopedOverrideRoutes} scoped overrides, ${report.gapsCount} static gaps)`
      );
      console.log(
        `Bytes:  required ${(report.requiredBytes / 1048576).toFixed(2)} MiB, optional ${(report.optionalSelectedBytes / 1048576).toFixed(2)} MiB, proofs ${(report.totalProofBytes / 1024).toFixed(1)} KiB`
      );
      for (const s of report.slots) {
        const tag = s.required ? 'REQ' : s.enabled ? 'OPT:ON' : 'OPT:OFF';
        console.log(
          `  [${String(s.slot).padStart(2)}] ${tag.padEnd(7)} ${s.identity[0]}#${s.identity[1]}  ${(s.bytes / 1048576).toFixed(2)} MiB  (${s.selectedRids} rids, ${s.rights})`
        );
      }
    }
    process.exit(0);
  }

  if (cmd === 'pull') {
    const preset = pos[1];
    const out = flags.out;
    if (!preset || !out) {
      throw new Error('Usage: fhirpack pull <preset> [--offline] [--with-editions ...] [--full] --out <file.fhirpack>');
    }
    const rep = await pullPack({
      ...common,
      preset,
      out,
      offline: Boolean(flags.offline || flags['no-network']),
      full: Boolean(flags.full),
      compact: flags.full ? false : true,
      withEditions: flags['with-editions'] ? splitList(flags['with-editions']) : [],
    });
    console.log(JSON.stringify(rep, null, 2));
    process.exit(0);
  }

  if (cmd === 'verify') {
    const target = pos[1];
    if (!target) {
      throw new Error('Usage: fhirpack verify <preset|roots|zip|dir> [--range --probe-blocks 0,1] [--tamper-test]');
    }
    const probeBlocks = flags['probe-blocks']
      ? splitList(flags['probe-blocks']).map((x) => Number(x))
      : [0, 1];
    const rep = await verifyPack({
      ...common,
      target,
      offline: Boolean(flags.offline),
      compact: Boolean(flags.compact),
      editions: parseEditionsFlag(flags.editions, ['sct-us', 'loinc', 'rxnorm']),
      probeBlocks,
      tamperTest: Boolean(flags['tamper-test']),
      casDir: flags.cas || undefined,
    });
    console.log(JSON.stringify(rep, null, 2));
    process.exit(0);
  }

  if (cmd === 'compose') {
    const out = flags.out;
    const rawRoots = pos.slice(1).flatMap((r) => splitList(r));
    const roots = rawRoots.map((r) => r.replaceAll('@', '#'));
    if (roots.length === 0 || !out) {
      throw new Error('Usage: fhirpack compose <pkg#ver> [<pkg#ver>...] --out <dir> [--editions ...]');
    }
    const offline = flags.range ? false : (flags.offline ? true : Boolean(common.localCatalogDir));
    const composed = await composePack({
      ...common,
      roots,
      release: flags.release || 'R4',
      editions: parseEditionsFlag(flags.editions, []),
      language: flags.lang || 'en',
      offline,
      source: offline ? 'offline' : 'range',
    });

    fs.mkdirSync(out, { recursive: true });
    const lockPath = path.join(out, 'pack.lock');
    const exportPath = path.join(out, 'pack.export.json');
    fs.writeFileSync(lockPath, composed.lockJson, 'utf8');
    fs.writeFileSync(exportPath, JSON.stringify(composed.exportEnvelope, null, 2) + '\n', 'utf8');

    console.log(
      JSON.stringify(
        {
          ok: true,
          source: 'wasm-composer',
          roots: composed.request.roots,
          editions: composed.request.editions,
          outDir: path.resolve(out),
          lockPath: path.resolve(lockPath),
          exportEnvelopePath: path.resolve(exportPath),
          snapshotSha: composed.snapshotSha,
          engineSha: composed.engineSha,
          lockSha: composed.lockSha,
          slotsCount: composed.lock.slots.length,
          routesCount: composed.lock.routes.length,
          scopedOverrideRoutes: composed.scopedOverrideRoutes,
          supplementsCount: composed.lock.supplements.length,
          gapsCount: composed.lock.gaps.length,
          timings: composed.timings,
        },
        null,
        2
      )
    );
    process.exit(0);
  }

  if (cmd === 'validate') {
    const target = pos[1];
    if (!target) {
      throw new Error(
        'Usage: fhirpack validate <preset|roots|path.fhirpack|dir> [--range|--offline] [--example <id> | --input file.json --profile URL]'
      );
    }
    const isLocalPath = fs.existsSync(target);
    if (flags.offline && !isLocalPath && looksLikeMissingLocalPath(target)) {
      throw new Error(`OFFLINE_TARGET_MISSING: '${target}' does not exist locally (offline mode refuses network)`);
    }
    const source = flags.offline || isLocalPath ? 'offline' : 'range';

    let resource;
    let profile = flags.profile || '';
    if (flags.example) {
      const ex = EXAMPLES[flags.example === 'au-core-patient' ? 'au-patient' : flags.example];
      if (!ex) throw new Error(`Unknown --example '${flags.example}'. Available: ${Object.keys(EXAMPLES).join(', ')}`);
      resource = ex.resource;
      if (!profile) profile = ex.profile;
    } else if (flags.input) {
      resource = JSON.parse(fs.readFileSync(flags.input, 'utf8'));
    } else if (flags.code && flags.system) {
      resource = null;
    } else {
      throw new Error('Specify --example <id>, --input <file.json>, or --system <uri> --code <code>');
    }

    const editions = parseEditionsFlag(
      flags.editions,
      isLocalPath ? undefined : ['sct-us', 'loinc', 'rxnorm']
    );

    const pack = await openPack({
      ...common,
      preset: isLocalPath ? undefined : target,
      path: isLocalPath ? target : undefined,
      source,
      offline: Boolean(flags.offline),
      compact: Boolean(flags.compact),
      editions,
      language: flags.lang || 'en',
    });

    try {
      if (!resource) {
        const res = pack.validateCode({
          vs: flags.vs || undefined,
          system: flags.system,
          version: flags.version || undefined,
          code: flags.code,
          display: flags.display || undefined,
          displayLanguage: flags.lang || undefined,
        });
        capture(pack);
        console.log(JSON.stringify(res, null, 2));
        console.error(JSON.stringify({ stats: pack.stats() }));
        if (res.coverage === 'Uncovered') process.exit(2);
        process.exit(res.result === false ? 1 : 0);
      }

      const res = pack.validate(resource, { profile, displayLanguage: flags.lang });
      capture(pack);
      const stats = pack.stats();
      console.log(JSON.stringify(res.outcome, null, 2));
      console.error(
        JSON.stringify({
          lockSha: pack.lockSha,
          snapshotSha: pack.snapshotSha,
          source: pack.source,
          ms: res.ms,
          valid: res.valid,
          complete: res.complete,
          coverage: res.coverage,
          http206Count: stats.http206Count,
          httpBytes: stats.httpBytes,
          uniqueVerifiedBytes: stats.uniqueVerifiedBytes,
          memoryMiB: stats.memoryMiB,
        })
      );

      let code = 0;
      if (!res.valid) code = Math.max(code, 1);
      if (!res.complete) code = Math.max(code, 2);
      process.exit(code);
    } finally {
      await pack.close();
    }
  }

  throw new Error(`Unknown command '${cmd}'. Run 'fhirpack --help'.`);
}

main().catch((err) => {
  console.error(JSON.stringify({ ok: false, error: err?.code || 'RUNTIME_ERROR', message: err?.message || String(err) }));
  process.exit(3);
});
