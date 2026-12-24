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
//   meta (BigInt64Array, length 2):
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
    if (state !== 1) continue;

    try {
      const urlLen = Atomics.load(ctrl, 1);
      const start = (BigInt(Atomics.load(ctrl, 3) >>> 0) << 32n) | BigInt(Atomics.load(ctrl, 2) >>> 0);
      const end = (BigInt(Atomics.load(ctrl, 5) >>> 0) << 32n) | BigInt(Atomics.load(ctrl, 4) >>> 0);
      const expectedTotal = meta[0];
      const expectedLen = Number(end - start + 1n);
      const url = td.decode(payload.slice(0, urlLen));

      const res = await fetch(url, {
        method: 'GET',
        headers: {
          Range: `bytes=${start}-${end}`,
          'Accept-Encoding': 'identity',
        },
      });

      if (res.status !== 206) {
        writeError(`HTTP_${res.status}: expected 206 Partial Content for ${url} bytes=${start}-${end}`);
        continue;
      }

      const contentEncoding = res.headers.get('content-encoding');
      if (contentEncoding && contentEncoding.toLowerCase() !== 'identity') {
        writeError(`ENCODED_RANGE: forbidden content-encoding '${contentEncoding}'`);
        continue;
      }

      const cr = res.headers.get('content-range') || '';
      const m = /^bytes (\d+)-(\d+)\/(\d+)$/.exec(cr.trim());
      if (!m) {
        writeError(`BAD_CONTENT_RANGE: '${cr}'`);
        continue;
      }
      const crStart = BigInt(m[1]);
      const crEnd = BigInt(m[2]);
      const crTotal = BigInt(m[3]);
      if (crStart !== start || crEnd !== end || (expectedTotal >= 0n && crTotal !== expectedTotal)) {
        writeError(
          `CONTENT_RANGE_MISMATCH: got bytes ${crStart}-${crEnd}/${crTotal}, expected ${start}-${end}/${expectedTotal}`
        );
        continue;
      }

      const ab = await res.arrayBuffer();
      const body = new Uint8Array(ab);
      if (body.length !== expectedLen) {
        writeError(`SHORT_RANGE_BODY: got ${body.length} bytes, expected ${expectedLen}`);
        continue;
      }
      if (body.length > payload.length) {
        writeError(`RANGE_BUFFER_OVERFLOW: ${body.length} > ${payload.length}`);
        continue;
      }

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
