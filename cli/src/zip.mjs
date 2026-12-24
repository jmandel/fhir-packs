// Zero-dependency deterministic STORE ZIP64 reader (direct extent readSync, zero extraction)
// and streaming STORE ZIP64 writer matching COMPOSABLE-PACK-SPEC §4 & `pack-verify --zip`.

import fs from 'node:fs';
import { crc32 } from 'node:zlib';

const SIG_LOCAL = 0x04034b50;
const SIG_CD = 0x02014b50;
const SIG_EOCD = 0x06054b50;
const SIG_ZIP64_EOCD = 0x06064b50;
const SIG_ZIP64_LOC = 0x07064b50;
const ZIP64_LIMIT = 0xffffffffn;

// Fixed DOS epoch 1980-01-01 00:00:00
const DOS_TIME = 0x0000;
const DOS_DATE = 0x0021;

function validateEntryPath(name) {
  if (!name || name.startsWith('/') || name.includes('\\')) {
    throw new Error(`ZIP_PATH_TRAVERSAL: forbidden entry name '${name}'`);
  }
  for (const seg of name.split('/')) {
    if (!seg || seg === '.' || seg === '..') {
      throw new Error(`ZIP_PATH_TRAVERSAL: forbidden segment in '${name}'`);
    }
  }
}

/**
 * Open a deterministic STORE `.fhirpack` ZIP (supports ZIP64 >4 GiB) for direct extent reads.
 */
export function openStoreZip(zipPath) {
  const fd = fs.openSync(zipPath, 'r');
  try {
    const fileSize = fs.fstatSync(fd, { bigint: true }).size;
    if (fileSize < 22n) throw new Error('INVALID_ZIP: file too small');

    const tailLen = Number(fileSize < 65557n ? fileSize : 65557n);
    const tailOffset = fileSize - BigInt(tailLen);
    const tail = Buffer.allocUnsafe(tailLen);
    if (fs.readSync(fd, tail, 0, tailLen, tailOffset) !== tailLen) {
      throw new Error('INVALID_ZIP: short read on EOCD');
    }

    let eocdPos = -1;
    for (let i = tailLen - 22; i >= 0; i--) {
      if (tail.readUInt32LE(i) === SIG_EOCD) {
        const commentLen = tail.readUInt16LE(i + 20);
        if (i + 22 + commentLen === tailLen) {
          if (commentLen !== 0) throw new Error('ZIP_COMMENT_FORBIDDEN: archive has comment');
          eocdPos = i;
          break;
        }
      }
    }
    if (eocdPos < 0) throw new Error('INVALID_ZIP: EOCD signature not found');

    let cdEntries = BigInt(tail.readUInt16LE(eocdPos + 10));
    let cdSize = BigInt(tail.readUInt32LE(eocdPos + 12));
    let cdOffset = BigInt(tail.readUInt32LE(eocdPos + 16));

    // Check for ZIP64 EOCD Locator immediately preceding EOCD
    if (eocdPos >= 20 && tail.readUInt32LE(eocdPos - 20) === SIG_ZIP64_LOC) {
      const z64EocdOff = tail.readBigUInt64LE(eocdPos - 12);
      const z64Buf = Buffer.allocUnsafe(56);
      if (fs.readSync(fd, z64Buf, 0, 56, z64EocdOff) !== 56 || z64Buf.readUInt32LE(0) !== SIG_ZIP64_EOCD) {
        throw new Error('INVALID_ZIP: bad ZIP64 EOCD record');
      }
      cdEntries = z64Buf.readBigUInt64LE(32);
      cdSize = z64Buf.readBigUInt64LE(40);
      cdOffset = z64Buf.readBigUInt64LE(48);
    }

    const cdBuf = Buffer.allocUnsafe(Number(cdSize));
    if (fs.readSync(fd, cdBuf, 0, cdBuf.length, cdOffset) !== cdBuf.length) {
      throw new Error('INVALID_ZIP: short read on Central Directory');
    }

    const entries = new Map();
    let p = 0;
    let prevNameBuf = null;
    const localHdr = Buffer.allocUnsafe(30);

    for (let idx = 0n; idx < cdEntries; idx++) {
      if (cdBuf.readUInt32LE(p) !== SIG_CD) throw new Error('INVALID_ZIP: bad CD header');
      const flags = cdBuf.readUInt16LE(p + 8);
      if ((flags & 1) !== 0) throw new Error('ZIP_ENCRYPTED_FORBIDDEN');
      const method = cdBuf.readUInt16LE(p + 10);
      if (method !== 0) throw new Error(`ZIP_COMPRESSION_FORBIDDEN: method=${method}`);
      let compSize = BigInt(cdBuf.readUInt32LE(p + 20));
      let uncompSize = BigInt(cdBuf.readUInt32LE(p + 24));
      const nameLen = cdBuf.readUInt16LE(p + 28);
      const extraLen = cdBuf.readUInt16LE(p + 30);
      const commentLen = cdBuf.readUInt16LE(p + 32);
      if (commentLen !== 0) throw new Error('ZIP_COMMENT_FORBIDDEN');
      let localOff = BigInt(cdBuf.readUInt32LE(p + 42));

      const nameBuf = cdBuf.subarray(p + 46, p + 46 + nameLen);
      const name = nameBuf.toString('utf8');
      validateEntryPath(name);
      if (entries.has(name)) throw new Error(`ZIP_DUPLICATE_ENTRY: ${name}`);
      if (prevNameBuf && Buffer.compare(prevNameBuf, nameBuf) >= 0) {
        throw new Error(`ZIP_UNSORTED: ${name}`);
      }
      prevNameBuf = nameBuf;

      // Parse ZIP64 extra field (header ID 0x0001) if needed
      const extraStart = p + 46 + nameLen;
      const extraEnd = extraStart + extraLen;
      let ep = extraStart;
      while (ep + 4 <= extraEnd) {
        const hdrId = cdBuf.readUInt16LE(ep);
        const fldLen = cdBuf.readUInt16LE(ep + 2);
        ep += 4;
        if (hdrId === 0x0001) {
          let zp = ep;
          if (uncompSize === ZIP64_LIMIT) { uncompSize = cdBuf.readBigUInt64LE(zp); zp += 8; }
          if (compSize === ZIP64_LIMIT) { compSize = cdBuf.readBigUInt64LE(zp); zp += 8; }
          if (localOff === ZIP64_LIMIT) { localOff = cdBuf.readBigUInt64LE(zp); zp += 8; }
        }
        ep += fldLen;
      }

      if (compSize !== uncompSize) throw new Error(`INVALID_ZIP: STORE size mismatch for ${name}`);

      if (fs.readSync(fd, localHdr, 0, 30, localOff) !== 30 || localHdr.readUInt32LE(0) !== SIG_LOCAL) {
        throw new Error(`INVALID_ZIP: bad local header for ${name}`);
      }
      const lNameLen = localHdr.readUInt16LE(26);
      const lExtraLen = localHdr.readUInt16LE(28);
      const dataOffset = localOff + 30n + BigInt(lNameLen) + BigInt(lExtraLen);

      entries.set(name, { offset: dataOffset, size: uncompSize });
      p = extraEnd + commentLen;
    }

    return {
      entries,
      has(name) {
        return entries.has(name);
      },
      readEntryBytes(name) {
        const meta = entries.get(name);
        if (!meta) throw new Error(`ZIP_MISSING_ENTRY: ${name}`);
        const buf = Buffer.allocUnsafe(Number(meta.size));
        const n = fs.readSync(fd, buf, 0, buf.length, meta.offset);
        if (n !== buf.length) throw new Error(`ZIP short read for ${name}`);
        return buf;
      },
      readExtentSync(name, relOffsetBigInt, dstBuf, len) {
        const meta = entries.get(name);
        if (!meta) return -1;
        if (relOffsetBigInt < 0n || relOffsetBigInt + BigInt(len) > meta.size) return -1;
        const n = fs.readSync(fd, dstBuf, 0, len, meta.offset + relOffsetBigInt);
        return n === len ? 0 : -1;
      },
      close() {
        fs.closeSync(fd);
      },
    };
  } catch (err) {
    fs.closeSync(fd);
    throw err;
  }
}

/**
 * Stream-write a deterministic STORE ZIP64 `.fhirpack` archive.
 * Each entry in `items`: `{ name: string, bytes?: Buffer, filePath?: string }`.
 * Entries are automatically sorted bytewise by UTF-8 path.
 */
export function writeStoreZip(outPath, items) {
  const sorted = [...items].sort((a, b) =>
    Buffer.compare(Buffer.from(a.name, 'utf8'), Buffer.from(b.name, 'utf8'))
  );
  const tmpPath = `${outPath}.tmp`;
  const fd = fs.openSync(tmpPath, 'w');
  const chunkBuf = Buffer.allocUnsafe(256 * 1024);
  const cdRecords = [];
  let offset = 0n;

  try {
    for (const item of sorted) {
      validateEntryPath(item.name);
      const nameBuf = Buffer.from(item.name, 'utf8');
      let size = 0n;
      let crc = 0;

      if (item.bytes) {
        size = BigInt(item.bytes.length);
        crc = crc32(item.bytes) >>> 0;
      } else if (item.filePath) {
        const st = fs.statSync(item.filePath, { bigint: true });
        size = st.size;
        const rfd = fs.openSync(item.filePath, 'r');
        try {
          let rem = size;
          let pos = 0n;
          while (rem > 0n) {
            const want = Number(rem < BigInt(chunkBuf.length) ? rem : BigInt(chunkBuf.length));
            const n = fs.readSync(rfd, chunkBuf, 0, want, pos);
            if (n <= 0) break;
            crc = crc32(chunkBuf.subarray(0, n), crc) >>> 0;
            pos += BigInt(n);
            rem -= BigInt(n);
          }
        } finally {
          fs.closeSync(rfd);
        }
      } else {
        throw new Error(`writeStoreZip: item '${item.name}' missing bytes/filePath`);
      }

      const needZip64Size = size >= ZIP64_LIMIT;
      const needZip64Off = offset >= ZIP64_LIMIT;
      const localExtra = needZip64Size ? Buffer.allocUnsafe(20) : Buffer.alloc(0);
      if (needZip64Size) {
        localExtra.writeUInt16LE(0x0001, 0);
        localExtra.writeUInt16LE(16, 2);
        localExtra.writeBigUInt64LE(size, 4);
        localExtra.writeBigUInt64LE(size, 12);
      }

      const localHeader = Buffer.allocUnsafe(30 + nameBuf.length + localExtra.length);
      localHeader.writeUInt32LE(SIG_LOCAL, 0);
      localHeader.writeUInt16LE(needZip64Size || needZip64Off ? 45 : 20, 4); // version needed
      localHeader.writeUInt16LE(0x0800, 6); // UTF-8 flag
      localHeader.writeUInt16LE(0, 8); // STORE
      localHeader.writeUInt16LE(DOS_TIME, 10);
      localHeader.writeUInt16LE(DOS_DATE, 12);
      localHeader.writeUInt32LE(crc, 14);
      localHeader.writeUInt32LE(needZip64Size ? 0xffffffff : Number(size), 18);
      localHeader.writeUInt32LE(needZip64Size ? 0xffffffff : Number(size), 22);
      localHeader.writeUInt16LE(nameBuf.length, 26);
      localHeader.writeUInt16LE(localExtra.length, 28);
      nameBuf.copy(localHeader, 30);
      localExtra.copy(localHeader, 30 + nameBuf.length);

      const entryLocalOffset = offset;
      fs.writeSync(fd, localHeader);
      offset += BigInt(localHeader.length);

      if (item.bytes) {
        fs.writeSync(fd, item.bytes);
        offset += size;
      } else {
        const rfd = fs.openSync(item.filePath, 'r');
        try {
          let rem = size;
          let pos = 0n;
          while (rem > 0n) {
            const want = Number(rem < BigInt(chunkBuf.length) ? rem : BigInt(chunkBuf.length));
            const n = fs.readSync(rfd, chunkBuf, 0, want, pos);
            if (n <= 0) break;
            fs.writeSync(fd, chunkBuf, 0, n);
            pos += BigInt(n);
            rem -= BigInt(n);
          }
          offset += size;
        } finally {
          fs.closeSync(rfd);
        }
      }

      const cdExtraFields = [];
      if (needZip64Size) { cdExtraFields.push(size, size); }
      if (needZip64Off) { cdExtraFields.push(entryLocalOffset); }
      const cdExtra = cdExtraFields.length > 0 ? Buffer.allocUnsafe(4 + cdExtraFields.length * 8) : Buffer.alloc(0);
      if (cdExtraFields.length > 0) {
        cdExtra.writeUInt16LE(0x0001, 0);
        cdExtra.writeUInt16LE(cdExtraFields.length * 8, 2);
        for (let i = 0; i < cdExtraFields.length; i++) {
          cdExtra.writeBigUInt64LE(cdExtraFields[i], 4 + i * 8);
        }
      }

      const cd = Buffer.allocUnsafe(46 + nameBuf.length + cdExtra.length);
      cd.writeUInt32LE(SIG_CD, 0);
      cd.writeUInt16LE((3 << 8) | (needZip64Size || needZip64Off ? 45 : 20), 4); // UNIX + version
      cd.writeUInt16LE(needZip64Size || needZip64Off ? 45 : 20, 6);
      cd.writeUInt16LE(0x0800, 8); // UTF-8
      cd.writeUInt16LE(0, 10); // STORE
      cd.writeUInt16LE(DOS_TIME, 12);
      cd.writeUInt16LE(DOS_DATE, 14);
      cd.writeUInt32LE(crc, 16);
      cd.writeUInt32LE(needZip64Size ? 0xffffffff : Number(size), 20);
      cd.writeUInt32LE(needZip64Size ? 0xffffffff : Number(size), 24);
      cd.writeUInt16LE(nameBuf.length, 28);
      cd.writeUInt16LE(cdExtra.length, 30);
      cd.writeUInt16LE(0, 32); // comment len
      cd.writeUInt16LE(0, 34); // disk start
      cd.writeUInt16LE(0, 36); // internal attrs
      cd.writeUInt32LE((0o100644 << 16) >>> 0, 38); // regular file 0644
      cd.writeUInt32LE(needZip64Off ? 0xffffffff : Number(entryLocalOffset), 42);
      nameBuf.copy(cd, 46);
      cdExtra.copy(cd, 46 + nameBuf.length);
      cdRecords.push(cd);
    }

    const cdOffset = offset;
    let cdSize = 0n;
    for (const cd of cdRecords) {
      fs.writeSync(fd, cd);
      cdSize += BigInt(cd.length);
      offset += BigInt(cd.length);
    }

    const count = BigInt(cdRecords.length);
    const needZip64Eocd = count >= 0xffffn || cdSize >= ZIP64_LIMIT || cdOffset >= ZIP64_LIMIT;

    if (needZip64Eocd) {
      const z64EocdOff = offset;
      const z64 = Buffer.allocUnsafe(56);
      z64.writeUInt32LE(SIG_ZIP64_EOCD, 0);
      z64.writeBigUInt64LE(44n, 4);
      z64.writeUInt16LE(45, 12);
      z64.writeUInt16LE(45, 14);
      z64.writeUInt32LE(0, 16);
      z64.writeUInt32LE(0, 20);
      z64.writeBigUInt64LE(count, 24);
      z64.writeBigUInt64LE(count, 32);
      z64.writeBigUInt64LE(cdSize, 40);
      z64.writeBigUInt64LE(cdOffset, 48);
      fs.writeSync(fd, z64);
      offset += 56n;

      const loc = Buffer.allocUnsafe(20);
      loc.writeUInt32LE(SIG_ZIP64_LOC, 0);
      loc.writeUInt32LE(0, 4);
      loc.writeBigUInt64LE(z64EocdOff, 8);
      loc.writeUInt32LE(1, 16);
      fs.writeSync(fd, loc);
      offset += 20n;
    }

    const eocd = Buffer.allocUnsafe(22);
    eocd.writeUInt32LE(SIG_EOCD, 0);
    eocd.writeUInt16LE(0, 4);
    eocd.writeUInt16LE(0, 6);
    eocd.writeUInt16LE(needZip64Eocd ? 0xffff : Number(count), 8);
    eocd.writeUInt16LE(needZip64Eocd ? 0xffff : Number(count), 10);
    eocd.writeUInt32LE(needZip64Eocd ? 0xffffffff : Number(cdSize), 12);
    eocd.writeUInt32LE(needZip64Eocd ? 0xffffffff : Number(cdOffset), 16);
    eocd.writeUInt16LE(0, 20);
    fs.writeSync(fd, eocd);
    offset += 22n;
  } finally {
    fs.closeSync(fd);
  }
  fs.renameSync(tmpPath, outPath);
  return Number(offset);
}
