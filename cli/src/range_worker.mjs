// Dedicated Node worker_threads HTTP 206 Range I/O worker.
// Communicates synchronously with the main WASM thread via SharedArrayBuffer + Atomics.wait.
//
// Shared layout:
//   ctrl (Int32Array, length 8):
//     [0] state: 0=idle, 1=request_ready, 2=ok, 3=error, 9=shutdown
//     [1] reqUrlLen
//     [2] reqStartLo (u32), [3] reqStartHi (u32)
//     [4] reqEndLo (u32),   [5] reqEndHi (u32)
//     [6] respLen (or error msg len)
//     [7] expectedTotalLo (unused; validated via exact Content-Range string in header check)
//   meta (BigInt64Array, length 3):
//     [1..2] optional second start and inclusive end (-1n = absent)
//     [0] expectedTotalBytes (-1n if unchecked)
//   payload (Uint8Array):
//     Request: URL UTF-8 bytes [0..reqUrlLen]
//     Response: fetched body bytes [0..respLen] (or error message UTF-8 on state=3)

import { workerData } from 'node:worker_threads';

const { ctrlSab, metaSab, payloadSab } = workerData;
const ctrl = new Int32Array(ctrlSab);
const meta = new BigInt64Array(metaSab);
const payload = new Uint8Array(payloadSab);
const td = new TextDecoder('utf-8');
const te = new TextEncoder();

function writeError(msg) {
  const bytes = te.encode(String(msg));
  const len = Math.min(bytes.length, payload.length);
  payload.set(bytes.subarray(0, len), 0);
  Atomics.store(ctrl, 6, len);
  Atomics.store(ctrl, 0, 3);
  Atomics.notify(ctrl, 0);
}

async function loop() {
  while (true) {
    Atomics.wait(ctrl, 0, 0);
    const state = Atomics.load(ctrl, 0);
    if (state === 9) break;
    if (state !== 1) {
      Atomics.wait(ctrl, 0, state);
      continue;
    }

    try {
      const urlLen = Atomics.load(ctrl, 1);
      const start = (BigInt(Atomics.load(ctrl, 3) >>> 0) << 32n) | BigInt(Atomics.load(ctrl, 2) >>> 0);
      const end = (BigInt(Atomics.load(ctrl, 5) >>> 0) << 32n) | BigInt(Atomics.load(ctrl, 4) >>> 0);
      const expectedTotal = meta[0];
      const url = td.decode(payload.slice(0, urlLen));
      async function get(lo, hi) {
        const res = await fetch(url, {
          headers: { Range: 'bytes=' + lo + '-' + hi, 'Accept-Encoding': 'identity' },
          signal: AbortSignal.timeout(14000),
        });
        const encoding = res.headers.get('content-encoding');
        const cr = /^bytes (\d+)-(\d+)\/(\d+)$/.exec(res.headers.get('content-range') || '');
        if (res.status !== 206 || (encoding && encoding.toLowerCase() !== 'identity') ||
            !cr || BigInt(cr[1]) !== lo || BigInt(cr[2]) !== hi ||
            (expectedTotal >= 0n && BigInt(cr[3]) !== expectedTotal)) {
          await res.body?.cancel();
          throw Error('Invalid Range response ' + res.status + ' for ' + url);
        }
        const data = Buffer.from(await res.arrayBuffer());
        if (data.length !== Number(hi - lo + 1n)) throw Error('SHORT_RANGE_BODY');
        return data;
      }
      const body = meta[1] < 0n ? await get(start, end)
        : Buffer.concat(await Promise.all([get(start, end), get(meta[1], meta[2])]));
      if (body.length > payload.length) throw Error('RANGE_BUFFER_OVERFLOW');
      payload.set(body, 0);
      Atomics.store(ctrl, 6, body.length);
      Atomics.store(ctrl, 0, 2);
      Atomics.notify(ctrl, 0);
    } catch (err) {
      writeError(err?.message || String(err));
    }
  }
}

loop();
