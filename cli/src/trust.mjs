// Pure-Node cryptographic & strict JSON trust verifier implementing COMPOSABLE-PACK-SPEC §4.
// Uses native Node `crypto` Ed25519 + SHA-256 and `blake3.mjs` for `.b3tree` root checks.

import { createHash, createPublicKey, verify as ed25519Verify } from 'node:crypto';
import { verifyB3Tree } from './blake3.mjs';

const FRAME_PREFIX = Buffer.from('FHIR-PACK/v1', 'ascii');
export const ROLE_DESCRIPTOR = 1;
export const ROLE_LOCK = 2;
export const ROLE_REGISTRY_HEAD = 3;
export const ROLE_REGISTRY_SNAPSHOT = 4;
const SIG_LEN = 96;
const MAX_LOCK_BYTES = 16 * 1024 * 1024;
const MAX_DESCRIPTOR_BYTES = 64 * 1024;
const MAX_JS_SAFE_INT = Number.MAX_SAFE_INTEGER;
const ED25519_SPKI_PREFIX = Buffer.from('302a300506032b6570032100', 'hex');

/**
 * Default pinned M1 generic WASM engine SHA-256 (`fhir-validator.wasm`).
 */
export const DEFAULT_PINNED_ENGINE_SHA =
  '478a8a9b79db9ae390315b7e1db0877c7e7c5e21b7cc914d44191c06e0fca0b8';

/**
 * Pinned out-of-band default trust store supplied by the host (never bootstrapped from
 * the untrusted registry per M1-ABI §1). Authorizes both `stable` M1 registry heads and
 * legacy `v1` signed locks under the pinned engine SHA.
 */
export const DEFAULT_TRUST_STORE = Object.freeze({
  schema: 'fhir-trust-store/1',
  pinnedEngineSha: DEFAULT_PINNED_ENGINE_SHA,
  leafSigners: [
    {
      keyId: '826af98d867878c8e3006c8f49db56be3edcd13c773ed0db1bc68ed3b61e2be3',
      publicKeyHex: '363b297091f6f1b765c389a657db2c5985419ee4eb574d64ebd5bf5b6df4d074',
      allowedFormats: ['fhir-pkg-leaf/v1', 'tx-terminology/1'],
      allowedIds: ['*'],
      allowedSystems: [
        'http://snomed.info/sct',
        'http://loinc.org',
        'http://www.nlm.nih.gov/research/umls/rxnorm',
        'http://hl7.org/fhir/sid/ndc',
        'http://id.who.int/icd/release/11/mms',
        'http://id.who.int/icd/release/11/icf',
        'http://id.who.int/icd/entity',
        'http://fdasis.nlm.nih.gov',
        'https://fhir-terminology.ohdsi.org',
        'http://www.ama-assn.org/go/cpt',
      ],
      allowedRights: ['hl7-cc0', 'byo-restricted', 'merged-benchmark-control'],
      notBefore: 1700000000,
      notAfter: 1900000000,
      revoked: false,
    },
  ],
  composers: [
    {
      keyId: '02e6b55454236cb248ea8a5d9fd5bd4b533e8aca02b702a46c40404a83177d22',
      publicKeyHex: '18ad99ca8eea1c7fc3fe8e622abc05b87e56e91215fdf1712ef338483397e879',
      allowedReleases: ['R4'],
      allowedChannels: ['stable', 'v1'],
      notBefore: 1700000000,
      notAfter: 1900000000,
      revoked: false,
    },
  ],
  registrySigners: [
    {
      keyId: '02e6b55454236cb248ea8a5d9fd5bd4b533e8aca02b702a46c40404a83177d22',
      publicKeyHex: '18ad99ca8eea1c7fc3fe8e622abc05b87e56e91215fdf1712ef338483397e879',
      allowedReleases: ['R4'],
      allowedChannels: ['stable', 'v1'],
      notBefore: 1700000000,
      notAfter: 1900000000,
      revoked: false,
    },
  ],
  revokedKeyIds: [],
  sequenceState: {},
});

export const DEFAULT_TRUST_STORE_BYTES = Buffer.from(JSON.stringify(DEFAULT_TRUST_STORE), 'utf8');

export function sha256Hex(buf) {
  return createHash('sha256').update(buf).digest('hex');
}

export function sha256Bytes(buf) {
  return createHash('sha256').update(buf).digest();
}

export function isLowercaseHex(s, expectedBytes = 32) {
  if (typeof s !== 'string' || s.length !== expectedBytes * 2) return false;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (!((c >= 48 && c <= 57) || (c >= 97 && c <= 102))) return false;
  }
  return true;
}

export function buildSigningFrame(role, keyIdBuf32, payloadBuf) {
  if (
    role !== ROLE_DESCRIPTOR &&
    role !== ROLE_LOCK &&
    role !== ROLE_REGISTRY_HEAD &&
    role !== ROLE_REGISTRY_SNAPSHOT
  ) {
    throw new TrustError('UNSUPPORTED_ROLE', `Unsupported role ${role}`);
  }
  const frame = Buffer.allocUnsafe(FRAME_PREFIX.length + 1 + 1 + 32 + 8 + payloadBuf.length);
  let p = 0;
  FRAME_PREFIX.copy(frame, p); p += FRAME_PREFIX.length;
  frame[p++] = 0x00;
  frame[p++] = role;
  keyIdBuf32.copy(frame, p); p += 32;
  frame.writeBigUInt64LE(BigInt(payloadBuf.length), p); p += 8;
  payloadBuf.copy(frame, p);
  return frame;
}

export class TrustError extends Error {
  constructor(code, message) {
    super(`[${code}] ${message}`);
    this.code = code;
  }
}

/**
 * Strict JSON validator rejecting UTF-8 BOM, duplicate object keys at any depth,
 * floats/exponents, negative integers, integers > 2^53-1, and trailing bytes.
 */
export function validateStrictJson(buf, maxBytes, unsignedIntsOnly = true) {
  if (!buf || buf.length === 0) throw new TrustError('EMPTY_JSON', 'Empty JSON payload');
  if (buf.length > maxBytes) {
    throw new TrustError('OVERSIZE_JSON', `Payload ${buf.length} > max ${maxBytes}`);
  }
  if (buf.length >= 3 && buf[0] === 0xef && buf[1] === 0xbb && buf[2] === 0xbf) {
    throw new TrustError('BOM_FORBIDDEN', 'UTF-8 BOM is forbidden');
  }
  const text = new TextDecoder('utf-8', { fatal: true }).decode(buf);
  const bytes = Buffer.from(text, 'utf8');
  let pos = 0;
  const skipWs = () => {
    while (pos < bytes.length && (bytes[pos] === 32 || bytes[pos] === 9 || bytes[pos] === 13 || bytes[pos] === 10)) {
      pos++;
    }
  };
  const parseStr = () => {
    const start = pos;
    pos++; // '"'
    let escaped = false;
    while (pos < bytes.length) {
      const b = bytes[pos];
      if (b === 34) {
        const end = pos++;
        if (!escaped) return bytes.subarray(start + 1, end).toString('utf8');
        return JSON.parse(bytes.subarray(start, end + 1).toString('utf8'));
      }
      if (b === 92) {
        escaped = true;
        pos++;
        if (pos >= bytes.length) throw new TrustError('UNEXPECTED_EOF', 'Truncated escape');
        const e = bytes[pos];
        if (e === 117) pos += 5;
        else pos += 1;
      } else if (b < 0x20) {
        throw new TrustError('CONTROL_CHAR', 'Control character in JSON string');
      } else {
        pos++;
      }
    }
    throw new TrustError('UNEXPECTED_EOF', 'Unterminated string');
  };
  const parseNum = () => {
    const start = pos;
    if (bytes[pos] === 45) {
      if (unsignedIntsOnly) throw new TrustError('NEGATIVE_NUMBER', 'Negative number forbidden');
      pos++;
    }
    if (bytes[pos] === 48) {
      pos++;
      if (bytes[pos] >= 48 && bytes[pos] <= 57) throw new TrustError('LEADING_ZERO', 'Leading zero');
    } else if (bytes[pos] >= 49 && bytes[pos] <= 57) {
      while (bytes[pos] >= 48 && bytes[pos] <= 57) pos++;
    } else {
      throw new TrustError('INVALID_NUMBER', 'Invalid number');
    }
    if (bytes[pos] === 46 || bytes[pos] === 101 || bytes[pos] === 69) {
      if (unsignedIntsOnly) throw new TrustError('FLOAT_FORBIDDEN', 'Float/exponent forbidden');
    }
    if (unsignedIntsOnly) {
      const n = Number(bytes.subarray(start, pos).toString('ascii'));
      if (!Number.isSafeInteger(n) || n > MAX_JS_SAFE_INT) {
        throw new TrustError('INTEGER_RANGE', 'Integer exceeds 2^53-1');
      }
    }
  };
  const parseVal = (depth) => {
    if (depth > 64) throw new TrustError('MAX_DEPTH', 'Max JSON nesting depth exceeded');
    skipWs();
    const b = bytes[pos];
    if (b === 123) {
      pos++;
      skipWs();
      if (bytes[pos] === 125) { pos++; return; }
      const seen = new Set();
      while (true) {
        skipWs();
        if (bytes[pos] !== 34) throw new TrustError('SYNTAX_ERROR', 'Expected object key');
        const k = parseStr();
        if (seen.has(k)) throw new TrustError('DUPLICATE_KEY', `Duplicate JSON key '${k}'`);
        seen.add(k);
        skipWs();
        if (bytes[pos] !== 58) throw new TrustError('SYNTAX_ERROR', 'Expected ":"');
        pos++;
        parseVal(depth + 1);
        skipWs();
        if (bytes[pos] === 44) { pos++; continue; }
        if (bytes[pos] === 125) { pos++; return; }
        throw new TrustError('SYNTAX_ERROR', 'Expected "," or "}"');
      }
    } else if (b === 91) {
      pos++;
      skipWs();
      if (bytes[pos] === 93) { pos++; return; }
      while (true) {
        parseVal(depth + 1);
        skipWs();
        if (bytes[pos] === 44) { pos++; continue; }
        if (bytes[pos] === 93) { pos++; return; }
        throw new TrustError('SYNTAX_ERROR', 'Expected "," or "]"');
      }
    } else if (b === 34) {
      parseStr();
    } else if (b === 116 && bytes.subarray(pos, pos + 4).toString('ascii') === 'true') {
      pos += 4;
    } else if (b === 102 && bytes.subarray(pos, pos + 5).toString('ascii') === 'false') {
      pos += 5;
    } else if (b === 110 && bytes.subarray(pos, pos + 4).toString('ascii') === 'null') {
      pos += 4;
    } else if (b === 45 || (b >= 48 && b <= 57)) {
      parseNum();
    } else {
      throw new TrustError('SYNTAX_ERROR', `Unexpected byte 0x${b?.toString(16)} at ${pos}`);
    }
  };
  skipWs();
  parseVal(0);
  skipWs();
  if (pos !== bytes.length) {
    throw new TrustError('TRAILING_DATA', `Trailing data at byte ${pos}`);
  }
  return JSON.parse(text);
}

function patternMatches(allowed, value) {
  return (allowed || []).some((pat) => {
    if (pat === '*') return true;
    if (pat.endsWith('*')) return value.startsWith(pat.slice(0, -1));
    return pat === value;
  });
}

function verifyEd25519Detached(pubHex, role, payloadBuf, sigBuf) {
  if (!Buffer.isBuffer(sigBuf)) sigBuf = Buffer.from(sigBuf);
  if (!Buffer.isBuffer(payloadBuf)) payloadBuf = Buffer.from(payloadBuf);
  if (sigBuf.length !== SIG_LEN) {
    throw new TrustError('INVALID_SIG_LENGTH', `Expected ${SIG_LEN}-byte .sig, got ${sigBuf.length}`);
  }
  const rawPub = Buffer.from(pubHex, 'hex');
  const expectedKeyId = sha256Bytes(rawPub);
  const sigKeyId = sigBuf.subarray(0, 32);
  if (!expectedKeyId.equals(sigKeyId)) {
    throw new TrustError('KEY_ID_MISMATCH', 'Signature keyID does not match SHA-256(pubkey)');
  }
  const frame = buildSigningFrame(role, sigKeyId, payloadBuf);
  const pubKey = createPublicKey({
    key: Buffer.concat([ED25519_SPKI_PREFIX, rawPub]),
    format: 'der',
    type: 'spki',
  });
  const ok = ed25519Verify(null, frame, pubKey, sigBuf.subarray(32, 96));
  if (!ok) {
    throw new TrustError('SIGNATURE_INVALID', 'Ed25519 signature verification failed');
  }
  return sigKeyId.toString('hex');
}

export function verifyLock(lockBuf, lockSigBuf, trustStore, opts = {}) {
  if (trustStore.schema !== 'fhir-trust-store/1') {
    throw new TrustError('TRUST_STORE_SCHEMA', `Bad trust store schema: ${trustStore.schema}`);
  }
  if (lockSigBuf.length !== SIG_LEN) {
    throw new TrustError('INVALID_SIG_LENGTH', `Expected 96-byte lock .sig`);
  }
  const keyIdHex = Buffer.from(lockSigBuf).subarray(0, 32).toString('hex');
  if ((trustStore.revokedKeyIds || []).includes(keyIdHex)) {
    throw new TrustError('KEY_REVOKED', `Composer key ${keyIdHex} is revoked`);
  }
  const composer = (trustStore.composers || []).find((c) => c.keyId === keyIdHex);
  if (!composer || composer.revoked) {
    throw new TrustError('UNTRUSTED_COMPOSER', `Untrusted or revoked composer key ${keyIdHex}`);
  }
  verifyEd25519Detached(composer.publicKeyHex, ROLE_LOCK, lockBuf, lockSigBuf);

  const lock = validateStrictJson(lockBuf, MAX_LOCK_BYTES, true);
  if (lock.schema !== 'fhir-composite/1' || lock.abi !== 2) {
    throw new TrustError('LOCK_SCHEMA', `Expected fhir-composite/1 abi=2`);
  }
  if (!isLowercaseHex(lock.engineSha, 32)) {
    throw new TrustError('INVALID_DIGEST', `Invalid lock engineSha`);
  }
  if (opts.checkEngineSha !== false && trustStore.pinnedEngineSha && lock.engineSha !== trustStore.pinnedEngineSha) {
    throw new TrustError(
      'ENGINE_SHA_MISMATCH',
      `Lock engineSha ${lock.engineSha} != pinned ${trustStore.pinnedEngineSha}`
    );
  }
  if (!patternMatches(composer.allowedReleases, lock.release)) {
    throw new TrustError('UNAUTHORIZED_SCOPE', `Composer not allowed for release ${lock.release}`);
  }
  if (!patternMatches(composer.allowedChannels, lock.channel)) {
    throw new TrustError('UNAUTHORIZED_SCOPE', `Composer not allowed for channel ${lock.channel}`);
  }
  if (opts.nowEpoch != null) {
    if (opts.nowEpoch < lock.issuedAt || opts.nowEpoch > lock.expiresAt) {
      throw new TrustError('EXPIRED', `Lock validity window [${lock.issuedAt}, ${lock.expiresAt}] excludes ${opts.nowEpoch}`);
    }
  }
  return { lock, lockSha: sha256Hex(lockBuf), composerKeyId: keyIdHex };
}

export function verifyDescriptor(descBuf, descSigBuf, expectedSha, expectedSignerKeyId, trustStore, opts = {}) {
  const actualSha = sha256Hex(descBuf);
  if (expectedSha && actualSha !== expectedSha) {
    throw new TrustError('DESCRIPTOR_SHA_MISMATCH', `Descriptor SHA ${actualSha} != ${expectedSha}`);
  }
  if (descSigBuf.length !== SIG_LEN) {
    throw new TrustError('INVALID_SIG_LENGTH', `Expected 96-byte descriptor .sig`);
  }
  const keyIdHex = Buffer.from(descSigBuf).subarray(0, 32).toString('hex');
  if (expectedSignerKeyId && keyIdHex !== expectedSignerKeyId) {
    throw new TrustError('SIGNER_KEY_MISMATCH', `Descriptor signer ${keyIdHex} != ${expectedSignerKeyId}`);
  }
  if ((trustStore.revokedKeyIds || []).includes(keyIdHex)) {
    throw new TrustError('KEY_REVOKED', `Leaf signer key ${keyIdHex} is revoked`);
  }
  const signer = (trustStore.leafSigners || []).find((s) => s.keyId === keyIdHex);
  if (!signer || signer.revoked) {
    throw new TrustError('UNTRUSTED_LEAF_SIGNER', `Untrusted leaf signer ${keyIdHex}`);
  }
  verifyEd25519Detached(signer.publicKeyHex, ROLE_DESCRIPTOR, descBuf, descSigBuf);

  const desc = validateStrictJson(descBuf, MAX_DESCRIPTOR_BYTES, true);
  if (desc.schema !== 'fhir-leaf-descriptor/1') {
    throw new TrustError('DESCRIPTOR_SCHEMA', `Unexpected descriptor schema ${desc.schema}`);
  }
  if (!patternMatches(signer.allowedFormats, desc.format)) {
    throw new TrustError('UNAUTHORIZED_SCOPE', `Signer not authorized for format ${desc.format}`);
  }
  if (!patternMatches(signer.allowedRights, desc.rights)) {
    throw new TrustError('UNAUTHORIZED_SCOPE', `Signer not authorized for rights ${desc.rights}`);
  }
  if (desc.format === 'fhir-pkg-leaf/v1' && !patternMatches(signer.allowedIds, desc.identity[0])) {
    throw new TrustError('UNAUTHORIZED_SCOPE', `Signer not authorized for package ${desc.identity[0]}`);
  }
  if (desc.format === 'tx-terminology/1' && !patternMatches(signer.allowedSystems, desc.identity[0])) {
    throw new TrustError('UNAUTHORIZED_SCOPE', `Signer not authorized for system ${desc.identity[0]}`);
  }
  if (opts.b3treeBuf && desc.merkle) {
    verifyB3Tree(opts.b3treeBuf, desc.bytes, desc.merkle.chunkBytes, desc.merkle.root);
  }
  return { desc, descriptorSha: actualSha, signerKeyId: keyIdHex };
}
