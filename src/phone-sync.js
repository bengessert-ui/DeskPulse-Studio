'use strict';

const http = require('http');
const os = require('os');
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const { EventEmitter } = require('events');

const MAX_UPLOAD_BYTES = 50 * 1024 * 1024; // 50 MB
const MAX_JSON_BODY_BYTES = 70 * 1024 * 1024; // Allow base64 overhead up to ~50 MB raw
const MAX_RECENT_EVENTS = 50;
const MAX_SHARED_FILES = 50;
const CHUNK_SESSION_TTL_MS = 15 * 60 * 1000;

const DEFAULT_FEATURES = Object.freeze({
  clipboardSync: true,
  fileDrop: true,
  remoteControl: true,
  notifications: true,
});

// ============================================================================
// Pure JS ISO/IEC 18004 QR Code Generator (Versions 1-10, Byte Mode, EC L & M)
// ============================================================================

const GF_EXP = new Uint8Array(512);
const GF_LOG = new Uint8Array(256);
(function initGaloisField() {
  let x = 1;
  for (let i = 0; i < 255; i++) {
    GF_EXP[i] = x;
    GF_LOG[x] = i;
    x <<= 1;
    if (x & 0x100) x ^= 0x11d;
  }
  for (let i = 255; i < 512; i++) {
    GF_EXP[i] = GF_EXP[i - 255];
  }
})();

function gfMul(a, b) {
  if (a === 0 || b === 0) return 0;
  return GF_EXP[GF_LOG[a] + GF_LOG[b]];
}

const RS_GEN_CACHE = new Map();
function getRsGeneratorPoly(ecCount) {
  if (RS_GEN_CACHE.has(ecCount)) return RS_GEN_CACHE.get(ecCount);
  let poly = new Uint8Array([1]);
  for (let i = 0; i < ecCount; i++) {
    const next = new Uint8Array(poly.length + 1);
    const factor = GF_EXP[i];
    for (let j = 0; j < poly.length; j++) {
      next[j] ^= poly[j];
      next[j + 1] ^= gfMul(poly[j], factor);
    }
    poly = next;
  }
  RS_GEN_CACHE.set(ecCount, poly);
  return poly;
}

function computeRsRemainder(data, ecCount) {
  const gen = getRsGeneratorPoly(ecCount);
  const rem = new Uint8Array(ecCount);
  for (let i = 0; i < data.length; i++) {
    const factor = data[i] ^ rem[0];
    for (let j = 0; j < ecCount - 1; j++) {
      rem[j] = rem[j + 1];
    }
    rem[ecCount - 1] = 0;
    if (factor !== 0) {
      for (let j = 0; j < ecCount; j++) {
        rem[j] ^= gfMul(gen[j + 1], factor);
      }
    }
  }
  return rem;
}

// ISO/IEC 18004 Table 9 specs for Versions 1..10
// blocks: array of [blockCount, dataCodewordsPerBlock]
const QR_VERSION_SPECS = {
  M: {
    ecIndicator: 0, // 00
    versions: [
      null,
      { v: 1, data: 16, ecPerBlock: 10, blocks: [[1, 16]], align: [] },
      { v: 2, data: 28, ecPerBlock: 16, blocks: [[1, 28]], align: [6, 18] },
      { v: 3, data: 44, ecPerBlock: 26, blocks: [[1, 44]], align: [6, 22] },
      { v: 4, data: 64, ecPerBlock: 18, blocks: [[2, 32]], align: [6, 26] },
      { v: 5, data: 86, ecPerBlock: 24, blocks: [[2, 43]], align: [6, 30] },
      { v: 6, data: 108, ecPerBlock: 16, blocks: [[4, 27]], align: [6, 34] },
      { v: 7, data: 124, ecPerBlock: 18, blocks: [[4, 31]], align: [6, 22, 38] },
      { v: 8, data: 154, ecPerBlock: 22, blocks: [[2, 38], [2, 39]], align: [6, 24, 42] },
      { v: 9, data: 182, ecPerBlock: 22, blocks: [[3, 36], [2, 37]], align: [6, 26, 46] },
      { v: 10, data: 216, ecPerBlock: 26, blocks: [[4, 43], [1, 44]], align: [6, 28, 50] },
    ],
  },
  L: {
    ecIndicator: 1, // 01
    versions: [
      null,
      { v: 1, data: 19, ecPerBlock: 7, blocks: [[1, 19]], align: [] },
      { v: 2, data: 34, ecPerBlock: 10, blocks: [[1, 34]], align: [6, 18] },
      { v: 3, data: 55, ecPerBlock: 15, blocks: [[1, 55]], align: [6, 22] },
      { v: 4, data: 80, ecPerBlock: 20, blocks: [[1, 80]], align: [6, 26] },
      { v: 5, data: 108, ecPerBlock: 26, blocks: [[1, 108]], align: [6, 30] },
      { v: 6, data: 136, ecPerBlock: 18, blocks: [[2, 68]], align: [6, 34] },
      { v: 7, data: 156, ecPerBlock: 20, blocks: [[2, 78]], align: [6, 22, 38] },
      { v: 8, data: 194, ecPerBlock: 24, blocks: [[2, 97]], align: [6, 24, 42] },
      { v: 9, data: 232, ecPerBlock: 30, blocks: [[2, 116]], align: [6, 26, 46] },
      { v: 10, data: 274, ecPerBlock: 18, blocks: [[2, 68], [2, 69]], align: [6, 28, 50] },
    ],
  },
};

function selectQrVersion(byteLen, preferredEc = 'M') {
  const ecOrder = preferredEc === 'L' ? ['L'] : ['M', 'L'];
  for (const ec of ecOrder) {
    const table = QR_VERSION_SPECS[ec];
    for (let v = 1; v <= 10; v++) {
      const spec = table.versions[v];
      const countBits = v <= 9 ? 8 : 16;
      const maxBytes = Math.floor((spec.data * 8 - 4 - countBits) / 8);
      if (byteLen <= maxBytes) {
        return { ec, ecIndicator: table.ecIndicator, spec };
      }
    }
  }
  throw new Error(`QR payload too long (${byteLen} bytes, max 271 bytes)`);
}

function buildQrCodewords(bytes, spec) {
  const bits = [];
  const pushBits = (val, len) => {
    for (let i = len - 1; i >= 0; i--) {
      bits.push((val >> i) & 1);
    }
  };

  // Byte mode indicator (0100) + character count indicator
  pushBits(0b0100, 4);
  pushBits(bytes.length, spec.v <= 9 ? 8 : 16);
  for (let i = 0; i < bytes.length; i++) {
    pushBits(bytes[i], 8);
  }

  const totalDataBits = spec.data * 8;
  // Terminator (up to 4 zero bits)
  const termLen = Math.min(4, totalDataBits - bits.length);
  for (let i = 0; i < termLen; i++) bits.push(0);
  // Pad to byte boundary
  while (bits.length % 8 !== 0) bits.push(0);

  const dataCodewords = new Uint8Array(spec.data);
  let byteIdx = 0;
  for (let i = 0; i < bits.length; i += 8) {
    let b = 0;
    for (let j = 0; j < 8; j++) b = (b << 1) | bits[i + j];
    dataCodewords[byteIdx++] = b;
  }
  // Pad bytes alternating 0xEC, 0x11
  const padBytes = [0xec, 0x11];
  let padIdx = 0;
  while (byteIdx < spec.data) {
    dataCodewords[byteIdx++] = padBytes[padIdx];
    padIdx ^= 1;
  }

  // Split into blocks and calculate Reed-Solomon EC codewords
  const dataBlocks = [];
  const ecBlocks = [];
  let offset = 0;
  for (const [count, blockDataLen] of spec.blocks) {
    for (let b = 0; b < count; b++) {
      const slice = dataCodewords.subarray(offset, offset + blockDataLen);
      offset += blockDataLen;
      dataBlocks.push(slice);
      ecBlocks.push(computeRsRemainder(slice, spec.ecPerBlock));
    }
  }

  // Interleave data codewords, then EC codewords
  const interleaved = [];
  let maxDataBlockLen = 0;
  for (const blk of dataBlocks) {
    if (blk.length > maxDataBlockLen) maxDataBlockLen = blk.length;
  }
  for (let i = 0; i < maxDataBlockLen; i++) {
    for (const blk of dataBlocks) {
      if (i < blk.length) interleaved.push(blk[i]);
    }
  }
  for (let i = 0; i < spec.ecPerBlock; i++) {
    for (const ec of ecBlocks) {
      interleaved.push(ec[i]);
    }
  }
  return new Uint8Array(interleaved);
}

function computeFormatBits(ecIndicator, maskPattern) {
  const data = (ecIndicator << 3) | (maskPattern & 7);
  let rem = data << 10;
  for (let i = 4; i >= 0; i--) {
    if (rem & (1 << (i + 10))) rem ^= 0x537 << i;
  }
  return ((data << 10) | rem) ^ 0x5412;
}

function computeVersionBits(version) {
  let rem = version << 12;
  for (let i = 5; i >= 0; i--) {
    if (rem & (1 << (i + 12))) rem ^= 0x1f25 << i;
  }
  return (version << 12) | rem;
}

function evalMaskCondition(mask, r, c) {
  switch (mask) {
    case 0: return (r + c) % 2 === 0;
    case 1: return r % 2 === 0;
    case 2: return c % 3 === 0;
    case 3: return (r + c) % 3 === 0;
    case 4: return (Math.floor(r / 2) + Math.floor(c / 3)) % 2 === 0;
    case 5: return ((r * c) % 2) + ((r * c) % 3) === 0;
    case 6: return (((r * c) % 2) + ((r * c) % 3)) % 2 === 0;
    case 7: return (((r + c) % 2) + ((r * c) % 3)) % 2 === 0;
    default: return false;
  }
}

function scoreQrMatrix(modules, size) {
  let penalty = 0;

  // Rule 1: 5+ consecutive same-color modules in row or col
  for (let r = 0; r < size; r++) {
    let runColor = modules[r][0];
    let runLen = 1;
    for (let c = 1; c < size; c++) {
      if (modules[r][c] === runColor) {
        runLen++;
      } else {
        if (runLen >= 5) penalty += 3 + (runLen - 5);
        runColor = modules[r][c];
        runLen = 1;
      }
    }
    if (runLen >= 5) penalty += 3 + (runLen - 5);
  }
  for (let c = 0; c < size; c++) {
    let runColor = modules[0][c];
    let runLen = 1;
    for (let r = 1; r < size; r++) {
      if (modules[r][c] === runColor) {
        runLen++;
      } else {
        if (runLen >= 5) penalty += 3 + (runLen - 5);
        runColor = modules[r][c];
        runLen = 1;
      }
    }
    if (runLen >= 5) penalty += 3 + (runLen - 5);
  }

  // Rule 2: 2x2 blocks of same color
  for (let r = 0; r < size - 1; r++) {
    for (let c = 0; c < size - 1; c++) {
      const v = modules[r][c];
      if (v === modules[r][c + 1] && v === modules[r + 1][c] && v === modules[r + 1][c + 1]) {
        penalty += 3;
      }
    }
  }

  // Rule 3: Finder-like 1:1:3:1:1 patterns with 4 light modules on either side
  const checkFinderLike = (arr) => {
    let count = 0;
    for (let i = 0; i <= arr.length - 11; i++) {
      if (
        (arr[i] === 1 && arr[i + 1] === 0 && arr[i + 2] === 1 && arr[i + 3] === 1 && arr[i + 4] === 1 &&
          arr[i + 5] === 0 && arr[i + 6] === 1 && arr[i + 7] === 0 && arr[i + 8] === 0 && arr[i + 9] === 0 && arr[i + 10] === 0) ||
        (arr[i] === 0 && arr[i + 1] === 0 && arr[i + 2] === 0 && arr[i + 3] === 0 && arr[i + 4] === 1 &&
          arr[i + 5] === 0 && arr[i + 6] === 1 && arr[i + 7] === 1 && arr[i + 8] === 1 && arr[i + 9] === 0 && arr[i + 10] === 1)
      ) {
        count++;
      }
    }
    return count * 40;
  };
  for (let r = 0; r < size; r++) {
    penalty += checkFinderLike(modules[r]);
  }
  const colBuf = new Uint8Array(size);
  for (let c = 0; c < size; c++) {
    for (let r = 0; r < size; r++) colBuf[r] = modules[r][c];
    penalty += checkFinderLike(colBuf);
  }

  // Rule 4: Dark/light balance
  let dark = 0;
  for (let r = 0; r < size; r++) {
    for (let c = 0; c < size; c++) dark += modules[r][c];
  }
  const total = size * size;
  const k = Math.floor(Math.abs(dark * 20 - total * 10) / total);
  penalty += k * 10;

  return penalty;
}

function encodeQrMatrix(text, ecLevel = 'M') {
  const bytes = Buffer.from(String(text || ''), 'utf8');
  const { ec, ecIndicator, spec } = selectQrVersion(bytes.length, ecLevel);
  const version = spec.v;
  const size = 17 + 4 * version;

  const base = Array.from({ length: size }, () => new Uint8Array(size));
  const isFunc = Array.from({ length: size }, () => new Uint8Array(size));

  const setFunc = (r, c, dark) => {
    if (r >= 0 && r < size && c >= 0 && c < size) {
      base[r][c] = dark ? 1 : 0;
      isFunc[r][c] = 1;
    }
  };

  // Finder patterns + white separators
  const drawFinder = (topR, topC) => {
    for (let dr = -1; dr <= 7; dr++) {
      for (let dc = -1; dc <= 7; dc++) {
        const r = topR + dr;
        const c = topC + dc;
        if (r < 0 || r >= size || c < 0 || c >= size) continue;
        const inBorder = dr === 0 || dr === 6 || dc === 0 || dc === 6;
        const inCenter = dr >= 2 && dr <= 4 && dc >= 2 && dc <= 4;
        const inPattern = dr >= 0 && dr <= 6 && dc >= 0 && dc <= 6;
        setFunc(r, c, inPattern && (inBorder || inCenter));
      }
    }
  };
  drawFinder(0, 0);
  drawFinder(0, size - 7);
  drawFinder(size - 7, 0);

  // Timing patterns
  for (let i = 8; i < size - 8; i++) {
    setFunc(6, i, i % 2 === 0);
    setFunc(i, 6, i % 2 === 0);
  }

  // Alignment patterns
  const align = spec.align;
  for (let i = 0; i < align.length; i++) {
    for (let j = 0; j < align.length; j++) {
      const cr = align[i];
      const cc = align[j];
      if (
        (cr === 6 && cc === 6) ||
        (cr === 6 && cc === size - 7) ||
        (cr === size - 7 && cc === 6)
      ) {
        continue;
      }
      for (let dr = -2; dr <= 2; dr++) {
        for (let dc = -2; dc <= 2; dc++) {
          const dist = Math.max(Math.abs(dr), Math.abs(dc));
          setFunc(cr + dr, cc + dc, dist !== 1);
        }
      }
    }
  }

  // Reserve format info areas & dark module
  for (let i = 0; i <= 8; i++) {
    if (i !== 6) {
      setFunc(8, i, 0);
      setFunc(i, 8, 0);
    }
  }
  for (let i = size - 8; i < size; i++) {
    setFunc(8, i, 0);
  }
  for (let i = size - 7; i < size; i++) {
    setFunc(i, 8, 0);
  }
  setFunc(size - 8, 8, 1); // Dark module (4*V + 9, 8)

  // Version info for V >= 7
  if (version >= 7) {
    const vBits = computeVersionBits(version);
    for (let i = 0; i < 18; i++) {
      const bit = (vBits >> i) & 1;
      const a = Math.floor(i / 3);
      const b = size - 11 + (i % 3);
      setFunc(a, b, bit);
      setFunc(b, a, bit);
    }
  }

  // Place data + EC bits in zigzag order
  const codewords = buildQrCodewords(bytes, spec);
  const totalBits = codewords.length * 8;
  let bitIndex = 0;
  let goingUp = true;

  for (let rightCol = size - 1; rightCol >= 1; rightCol -= 2) {
    if (rightCol === 6) rightCol = 5; // Skip vertical timing column
    for (let step = 0; step < size; step++) {
      const r = goingUp ? size - 1 - step : step;
      for (let dx = 0; dx < 2; dx++) {
        const c = rightCol - dx;
        if (isFunc[r][c]) continue;
        let bit = 0;
        if (bitIndex < totalBits) {
          bit = (codewords[bitIndex >> 3] >> (7 - (bitIndex & 7))) & 1;
        }
        base[r][c] = bit;
        bitIndex++;
      }
    }
    goingUp = !goingUp;
  }

  const applyFormatBits = (mat, formatBits) => {
    // Top-left copy: bits 14..7 along row 8, bits 6..0 up col 8
    const tlCoords = [
      [8, 0], [8, 1], [8, 2], [8, 3], [8, 4], [8, 5], [8, 7], [8, 8],
      [7, 8], [5, 8], [4, 8], [3, 8], [2, 8], [1, 8], [0, 8],
    ];
    // Split copy: bits 14..8 up col 8 (bottom-left), bits 7..0 right along row 8 (top-right)
    const splitCoords = [
      [size - 1, 8], [size - 2, 8], [size - 3, 8], [size - 4, 8],
      [size - 5, 8], [size - 6, 8], [size - 7, 8],
      [8, size - 8], [8, size - 7], [8, size - 6], [8, size - 5],
      [8, size - 4], [8, size - 3], [8, size - 2], [8, size - 1],
    ];
    for (let idx = 0; idx < 15; idx++) {
      const bit = (formatBits >> (14 - idx)) & 1;
      mat[tlCoords[idx][0]][tlCoords[idx][1]] = bit;
      mat[splitCoords[idx][0]][splitCoords[idx][1]] = bit;
    }
    mat[size - 8][8] = 1;
  };

  // Evaluate all 8 masks and choose lowest penalty
  let bestMask = 0;
  let bestPenalty = Infinity;
  let bestMatrix = null;

  for (let mask = 0; mask < 8; mask++) {
    const candidate = Array.from({ length: size }, (_, r) => {
      const row = new Uint8Array(size);
      for (let c = 0; c < size; c++) {
        let v = base[r][c];
        if (!isFunc[r][c] && evalMaskCondition(mask, r, c)) {
          v ^= 1;
        }
        row[c] = v;
      }
      return row;
    });
    const formatBits = computeFormatBits(ecIndicator, mask);
    applyFormatBits(candidate, formatBits);
    const penalty = scoreQrMatrix(candidate, size);
    if (penalty < bestPenalty) {
      bestPenalty = penalty;
      bestMask = mask;
      bestMatrix = candidate;
    }
  }

  return {
    version,
    ecLevel: ec,
    mask: bestMask,
    size,
    modules: bestMatrix,
  };
}

/**
 * Generates a crisp, scannable ISO/IEC 18004 SVG QR code in pure JS.
 * @param {string} text
 * @param {{ quietZone?: number, darkColor?: string, lightColor?: string, ecLevel?: 'M'|'L', size?: number }} [options]
 * @returns {string}
 */
function generateQrSvg(text, options = {}) {
  const quietZone = Number.isInteger(options.quietZone) && options.quietZone >= 2 ? options.quietZone : 4;
  const darkColor = options.darkColor || '#0f172a';
  const lightColor = options.lightColor || '#ffffff';
  const ecLevel = options.ecLevel === 'L' ? 'L' : 'M';
  const qr = encodeQrMatrix(text, ecLevel);
  const dim = qr.size + quietZone * 2;

  // Compact path merging horizontal dark runs per row
  const pathParts = [];
  for (let r = 0; r < qr.size; r++) {
    const row = qr.modules[r];
    let c = 0;
    while (c < qr.size) {
      if (row[c] === 1) {
        const start = c;
        while (c < qr.size && row[c] === 1) c++;
        const len = c - start;
        pathParts.push(`M${start + quietZone} ${r + quietZone}h${len}v1h-${len}z`);
      } else {
        c++;
      }
    }
  }

  const sizeAttr = options.size ? ` width="${options.size}" height="${options.size}"` : '';
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${dim} ${dim}"${sizeAttr} shape-rendering="crispEdges" role="img" aria-label="DeskPulse QR-Code">` +
    `<rect width="${dim}" height="${dim}" fill="${lightColor}"/>` +
    `<path d="${pathParts.join('')}" fill="${darkColor}"/>` +
    `</svg>`
  );
}

// ============================================================================
// Network, Security & Filesystem Helpers
// ============================================================================

const VIRTUAL_ADAPTER_RE =
  /(vethernet|wsl|hyper-v|virtualbox|vbox|vmware|vmnet|docker|tailscale|zerotier|hamachi|nordlynx|wireguard|openvpn|\btun\d*\b|\btap\d*\b|loopback|teredo|isatap|bluetooth|npcap|radmin|container|default switch)/i;
const PHYSICAL_ADAPTER_RE = /(wi-?fi|wlan|ethernet|lan|local area|drahtlos)/i;

function isPrivate172(ip) {
  const parts = ip.split('.').map(Number);
  return parts[0] === 172 && parts[1] >= 16 && parts[1] <= 31;
}

/**
 * Picks the best non-internal IPv4 LAN address, preferring 192.168.x / 10.x / 172.16-31.x
 * and avoiding WSL, Hyper-V, VirtualBox, VMware, and vEthernet virtual adapters.
 * @param {string} [preferredIp]
 * @returns {string}
 */
function detectBestLanIp(preferredIp) {
  if (preferredIp && /^\d{1,3}(\.\d{1,3}){3}$/.test(preferredIp)) {
    return preferredIp;
  }

  const nets = os.networkInterfaces();
  const candidates = [];

  for (const [name, addrs] of Object.entries(nets)) {
    if (!Array.isArray(addrs)) continue;
    for (const addr of addrs) {
      const isV4 = addr.family === 'IPv4' || addr.family === 4;
      if (!isV4 || addr.internal || !addr.address) continue;
      if (addr.address.startsWith('169.254.') || addr.address.startsWith('127.')) continue;

      let score = 0;
      const isVirtual = VIRTUAL_ADAPTER_RE.test(name);
      if (isVirtual) score -= 250;
      if (PHYSICAL_ADAPTER_RE.test(name) && !isVirtual) score += 40;

      if (addr.address.startsWith('192.168.')) score += 100;
      else if (addr.address.startsWith('10.')) score += 80;
      else if (isPrivate172(addr.address)) score += 70;
      else score += 20;

      // Windows WSL / Hyper-V often uses 172.17-31.x.1 gateway subnets
      if (isVirtual && addr.address.endsWith('.1')) score -= 50;

      candidates.push({ name, address: addr.address, score, isVirtual });
    }
  }

  if (candidates.length === 0) return '127.0.0.1';
  candidates.sort((a, b) => b.score - a.score);
  return candidates[0].address;
}

function generatePairToken() {
  return String(crypto.randomInt(100000, 1000000));
}

function safeTokenEqual(provided, expected) {
  if (typeof provided !== 'string' || typeof expected !== 'string') return false;
  const a = Buffer.from(provided, 'utf8');
  const b = Buffer.from(expected, 'utf8');
  if (a.length !== b.length || a.length === 0) return false;
  return crypto.timingSafeEqual(a, b);
}

const RESERVED_WIN_NAMES = /^(con|prn|aux|nul|com[1-9]|lpt[1-9])$/i;

function sanitizeFilename(rawName) {
  let name = String(rawName || '').trim();
  try {
    name = decodeURIComponent(name);
  } catch {
    // Keep raw string if not URI-encoded
  }
  // Extract basename across both POSIX and Windows separators
  name = name.replace(/\\/g, '/').split('/').pop() || '';
  // Strip null bytes, control chars, and Windows-illegal characters
  name = name.replace(/[\x00-\x1f\x7f<>:"/\\|?*]/g, '_');
  // Collapse whitespace & trim trailing dots/spaces (Windows limitation)
  name = name.replace(/\s+/g, ' ').replace(/^[.\s]+|[.\s]+$/g, '');

  if (!name) {
    name = `upload_${Date.now()}.bin`;
  }

  const parsed = path.parse(name);
  let base = parsed.name || 'datei';
  let ext = (parsed.ext || '').slice(0, 20);

  if (RESERVED_WIN_NAMES.test(base)) {
    base = `_${base}`;
  }
  if (base.length > 140) {
    base = base.slice(0, 140);
  }
  return `${base}${ext}`;
}

function getUniqueFilePath(targetDir, safeName) {
  const resolvedDir = path.resolve(targetDir);
  const parsed = path.parse(safeName);
  let candidate = path.resolve(resolvedDir, safeName);
  let counter = 1;

  while (fs.existsSync(candidate)) {
    candidate = path.resolve(resolvedDir, `${parsed.name} (${counter})${parsed.ext}`);
    counter++;
    if (counter > 9999) {
      candidate = path.resolve(resolvedDir, `${parsed.name}_${Date.now()}${parsed.ext}`);
      break;
    }
  }

  // Final path traversal guard
  const rel = path.relative(resolvedDir, candidate);
  if (rel.startsWith('..') || path.isAbsolute(rel)) {
    throw new Error('Ungültiger Zielpfad');
  }
  return candidate;
}

const MIME_TYPES = {
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.gif': 'image/gif',
  '.webp': 'image/webp',
  '.svg': 'image/svg+xml',
  '.pdf': 'application/pdf',
  '.txt': 'text/plain; charset=utf-8',
  '.md': 'text/markdown; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.csv': 'text/csv; charset=utf-8',
  '.zip': 'application/zip',
  '.7z': 'application/x-7z-compressed',
  '.mp3': 'audio/mpeg',
  '.wav': 'audio/wav',
  '.mp4': 'video/mp4',
  '.webm': 'video/webm',
  '.mov': 'video/quicktime',
  '.doc': 'application/msword',
  '.docx': 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
  '.xls': 'application/vnd.ms-excel',
  '.xlsx': 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
  '.pptx': 'application/vnd.openxmlformats-officedocument.presentationml.presentation',
};

function getMimeType(filePath) {
  const ext = path.extname(filePath || '').toLowerCase();
  return MIME_TYPES[ext] || 'application/octet-stream';
}

function escapeHtml(str) {
  return String(str || '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function normalizeClientIp(rawIp) {
  if (!rawIp) return 'unknown';
  return rawIp.startsWith('::ffff:') ? rawIp.slice(7) : rawIp;
}

function resolveApkPath() {
  const candidates = [
    path.join(__dirname, '..', 'build', 'DeskPulse-Mobile.apk').replace(/([\\/])app\.asar([\\/])/, '$1app.asar.unpacked$2'),
    path.join(__dirname, '..', 'build', 'DeskPulse-Mobile.apk'),
    process.resourcesPath ? path.join(process.resourcesPath, 'app.asar.unpacked', 'build', 'DeskPulse-Mobile.apk') : '',
  ];
  const seen = new Set();
  for (const candidate of candidates) {
    if (!candidate || seen.has(candidate)) continue;
    seen.add(candidate);
    try {
      if (fs.existsSync(candidate) && fs.statSync(candidate).isFile()) {
        return candidate;
      }
    } catch {
      // Ignore unreadable path candidate
    }
  }
  return '';
}

// ============================================================================
// Mobile Web-App HTML Templates (Dark-Glass German UI, Zero External Assets)
// ============================================================================

function renderPairingHtml(pcName, invalidAttempt) {
  const safePc = escapeHtml(pcName);
  return `<!DOCTYPE html>
<html lang="de">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<meta name="theme-color" content="#0b1120">
<title>DeskPulse Sync – Koppeln</title>
<style>
  :root{--bg:#0b1120;--card:rgba(15,23,42,.78);--border:rgba(255,255,255,.14);--accent:#38bdf8;--text:#f8fafc;--muted:#94a3b8;--danger:#f87171}
  *{box-sizing:border-box}
  body{margin:0;min-height:100dvh;display:flex;align-items:center;justify-content:center;padding:20px;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;background:radial-gradient(circle at 20% 0%,rgba(56,189,248,.18),transparent 45%),radial-gradient(circle at 80% 100%,rgba(99,102,241,.16),transparent 45%),var(--bg);color:var(--text)}
  .card{width:100%;max-width:380px;background:var(--card);backdrop-filter:blur(20px);-webkit-backdrop-filter:blur(20px);border:1px solid var(--border);border-radius:20px;padding:28px 24px;box-shadow:0 20px 50px rgba(0,0,0,.5);text-align:center}
  .logo{width:54px;height:54px;margin:0 auto 14px;border-radius:16px;background:linear-gradient(135deg,#38bdf8,#6366f1);display:flex;align-items:center;justify-content:center;font-weight:800;font-size:22px;color:#082f49;box-shadow:0 8px 24px rgba(56,189,248,.3)}
  h1{margin:0 0 6px;font-size:20px;font-weight:700}
  p{margin:0 0 20px;font-size:14px;color:var(--muted);line-height:1.45}
  input{width:100%;padding:14px 16px;font-size:24px;letter-spacing:8px;text-align:center;font-weight:700;color:var(--text);background:rgba(0,0,0,.32);border:1px solid var(--border);border-radius:14px;outline:none;margin-bottom:14px}
  input:focus{border-color:var(--accent);box-shadow:0 0 0 3px rgba(56,189,248,.22)}
  button{width:100%;padding:14px;border:0;border-radius:14px;font-size:15px;font-weight:700;background:var(--accent);color:#082f49;cursor:pointer}
  button:active{transform:scale(.98)}
  .err{margin-bottom:14px;padding:10px 12px;border-radius:10px;background:rgba(248,113,113,.14);border:1px solid rgba(248,113,113,.35);color:var(--danger);font-size:13px}
</style>
</head>
<body>
  <div class="card">
    <div class="logo">DP</div>
    <h1>DeskPulse Sync</h1>
    <p>Bitte gib den 6-stelligen Kopplungs-Code von <strong>${safePc}</strong> ein oder scanne den QR-Code in DeskPulse Studio.</p>
    ${invalidAttempt ? '<div class="err">Ungültiger Kopplungs-Code. Bitte erneut versuchen.</div>' : ''}
    <form method="GET" action="/">
      <input name="token" type="tel" inputmode="numeric" pattern="[0-9]{6}" maxlength="6" placeholder="000000" autocomplete="one-time-code" required autofocus>
      <button type="submit">Mit PC verbinden</button>
    </form>
  </div>
</body>
</html>`;
}

function renderMobileAppHtml({ pcName, token, features, volume }) {
  const safePc = escapeHtml(pcName);
  const bootstrapJson = JSON.stringify({
    pcName,
    token,
    features,
    volume: typeof volume === 'number' ? volume : 50,
  }).replace(/</g, '\\u003c');

  return `<!DOCTYPE html>
<html lang="de">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no,viewport-fit=cover">
<meta name="theme-color" content="#0b1120">
<meta name="apple-mobile-web-app-capable" content="yes">
<meta name="apple-mobile-web-app-status-bar-style" content="black-translucent">
<title>DeskPulse Sync – ${safePc}</title>
<style>
  :root{
    --bg:#0b1120;--surface:rgba(15,23,42,.74);--surface-2:rgba(30,41,59,.68);
    --border:rgba(255,255,255,.12);--accent:#38bdf8;--accent-2:#818cf8;
    --on-accent:#082f49;--text:#f8fafc;--muted:#94a3b8;
    --success:#4ade80;--warn:#fbbf24;--danger:#f87171;--radius:18px;
  }
  *{box-sizing:border-box;-webkit-tap-highlight-color:transparent}
  html,body{margin:0;padding:0;min-height:100dvh;background:var(--bg);color:var(--text);font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Helvetica,Arial,sans-serif;overscroll-behavior:none}
  body{
    background:
      radial-gradient(circle at 12% 0%,rgba(56,189,248,.18),transparent 42%),
      radial-gradient(circle at 90% 18%,rgba(129,140,248,.16),transparent 40%),
      radial-gradient(circle at 50% 100%,rgba(14,165,233,.10),transparent 50%),
      var(--bg);
    padding-bottom:calc(82px + env(safe-area-inset-bottom,0px));
  }
  .topbar{
    position:sticky;top:0;z-index:20;display:flex;align-items:center;justify-content:space-between;gap:12px;
    padding:calc(12px + env(safe-area-inset-top,0px)) 16px 12px;
    background:rgba(11,17,32,.78);backdrop-filter:blur(18px);-webkit-backdrop-filter:blur(18px);
    border-bottom:1px solid var(--border);
  }
  .brand{display:flex;align-items:center;gap:10px;min-width:0}
  .brand-icon{width:36px;height:36px;border-radius:11px;background:linear-gradient(135deg,var(--accent),var(--accent-2));color:var(--on-accent);font-weight:800;font-size:15px;display:flex;align-items:center;justify-content:center;flex-shrink:0;box-shadow:0 4px 16px rgba(56,189,248,.28)}
  .brand-title{font-size:15px;font-weight:700;line-height:1.15;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .brand-sub{font-size:11.5px;color:var(--muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .topbar-right{display:flex;align-items:center;gap:8px;flex-shrink:0}
  .native-switch-btn{
    display:none;align-items:center;gap:5px;padding:6px 10px;border-radius:999px;
    border:1px solid rgba(56,189,248,.35);background:rgba(56,189,248,.14);color:var(--accent);
    font-size:11.5px;font-weight:700;cursor:pointer;flex-shrink:0;white-space:nowrap;
  }
  .native-switch-btn:active{transform:scale(.96)}
  .conn-pill{display:inline-flex;align-items:center;gap:6px;padding:6px 10px;border-radius:999px;font-size:12px;font-weight:600;background:rgba(255,255,255,.06);border:1px solid var(--border);flex-shrink:0}
  .dot{width:8px;height:8px;border-radius:50%;background:var(--warn);box-shadow:0 0 8px var(--warn)}
  .conn-pill.ok .dot{background:var(--success);box-shadow:0 0 8px var(--success)}
  .conn-pill.err .dot{background:var(--danger);box-shadow:0 0 8px var(--danger)}

  .container{max-width:600px;margin:0 auto;padding:16px}
  .apk-banner{
    position:relative;margin-bottom:14px;padding:14px 16px;border-radius:var(--radius);
    background:linear-gradient(135deg,rgba(56,189,248,.16),rgba(129,140,248,.14)),var(--surface);
    backdrop-filter:blur(18px);-webkit-backdrop-filter:blur(18px);
    border:1px solid rgba(56,189,248,.34);box-shadow:0 10px 28px rgba(0,0,0,.32);
  }
  .apk-banner-head{display:flex;align-items:flex-start;justify-content:space-between;gap:10px;margin-bottom:10px}
  .apk-banner-title{font-size:15px;font-weight:700;color:var(--text);margin:0 0 3px}
  .apk-banner-sub{font-size:12.5px;color:var(--muted);line-height:1.4;margin:0}
  .apk-dismiss{
    width:28px;height:28px;border-radius:999px;border:1px solid var(--border);
    background:rgba(255,255,255,.06);color:var(--muted);font-size:17px;line-height:1;
    display:inline-flex;align-items:center;justify-content:center;cursor:pointer;flex-shrink:0;
  }
  .apk-dismiss:active{transform:scale(.94)}
  .tab-panel{display:none;flex-direction:column;gap:14px;animation:fadeUp .22s ease}
  .tab-panel.active{display:flex}
  @keyframes fadeUp{from{opacity:0;transform:translateY(8px)}to{opacity:1;transform:translateY(0)}}

  .card{
    background:var(--surface);backdrop-filter:blur(18px);-webkit-backdrop-filter:blur(18px);
    border:1px solid var(--border);border-radius:var(--radius);padding:16px;
    box-shadow:0 10px 30px rgba(0,0,0,.32);
  }
  .card-head{display:flex;align-items:center;justify-content:space-between;gap:10px;margin-bottom:12px}
  .card-title{font-size:15px;font-weight:700;display:flex;align-items:center;gap:8px;margin:0}
  .badge{font-size:11px;font-weight:600;padding:3px 8px;border-radius:999px;background:rgba(56,189,248,.14);color:var(--accent);border:1px solid rgba(56,189,248,.28)}
  .muted{color:var(--muted);font-size:13px}
  .disabled-box{padding:26px 16px;text-align:center;color:var(--muted);font-size:14px}

  .clip-box{
    background:rgba(0,0,0,.32);border:1px solid var(--border);border-radius:12px;padding:12px;
    min-height:76px;max-height:190px;overflow:auto;font-size:13.5px;line-height:1.45;
    white-space:pre-wrap;word-break:break-word;color:var(--text);margin-bottom:12px;
  }
  .clip-box.empty{color:var(--muted);font-style:italic}

  textarea,input[type="text"]{
    width:100%;background:rgba(0,0,0,.32);border:1px solid var(--border);border-radius:12px;
    color:var(--text);padding:12px;font:inherit;font-size:14px;outline:none;resize:vertical;
  }
  textarea:focus,input[type="text"]:focus{border-color:var(--accent);box-shadow:0 0 0 3px rgba(56,189,248,.18)}

  .btn-row{display:flex;gap:10px;flex-wrap:wrap;margin-top:10px}
  .btn{
    flex:1;min-height:44px;display:inline-flex;align-items:center;justify-content:center;gap:8px;
    padding:10px 14px;border-radius:12px;border:1px solid var(--border);
    background:rgba(255,255,255,.07);color:var(--text);font-size:14px;font-weight:600;
    cursor:pointer;transition:transform .12s,background .15s,border-color .15s;text-decoration:none;
  }
  .btn:active{transform:scale(.97)}
  .btn.primary{background:linear-gradient(135deg,var(--accent),#0ea5e9);color:var(--on-accent);border-color:transparent;box-shadow:0 6px 18px rgba(56,189,248,.26)}
  .btn.subtle{background:rgba(255,255,255,.05);color:var(--text)}
  .btn.danger{background:rgba(248,113,113,.15);border-color:rgba(248,113,113,.35);color:#fecaca}
  .btn:disabled{opacity:.45;pointer-events:none}

  .drop-zone{
    border:1.5px dashed rgba(56,189,248,.42);border-radius:14px;padding:22px 14px;text-align:center;
    background:rgba(56,189,248,.05);transition:background .15s,border-color .15s;
  }
  .drop-zone.dragover{background:rgba(56,189,248,.14);border-color:var(--accent)}
  .progress-wrap{margin-top:12px;display:none}
  .progress-wrap.show{display:block}
  .progress-bar{height:8px;border-radius:999px;background:rgba(255,255,255,.1);overflow:hidden;margin-top:6px}
  .progress-fill{height:100%;width:0%;background:linear-gradient(90deg,var(--accent),var(--accent-2));transition:width .12s linear}

  .file-list{display:flex;flex-direction:column;gap:8px}
  .file-item{
    display:flex;align-items:center;justify-content:space-between;gap:10px;
    padding:10px 12px;border-radius:12px;background:rgba(255,255,255,.045);border:1px solid rgba(255,255,255,.08);
  }
  .file-meta{min-width:0;flex:1}
  .file-name{font-size:13.5px;font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .file-sub{font-size:11.5px;color:var(--muted);margin-top:2px}
  .btn-mini{
    padding:8px 12px;border-radius:10px;border:1px solid rgba(56,189,248,.35);
    background:rgba(56,189,248,.14);color:var(--accent);font-size:12.5px;font-weight:700;
    text-decoration:none;flex-shrink:0;
  }

  .media-controls{display:flex;align-items:center;justify-content:center;gap:14px;margin:8px 0 18px}
  .media-btn{
    width:56px;height:56px;border-radius:50%;border:1px solid var(--border);
    background:rgba(255,255,255,.07);color:var(--text);display:flex;align-items:center;justify-content:center;
    cursor:pointer;transition:transform .12s,background .15s;
  }
  .media-btn:active{transform:scale(.92)}
  .media-btn.play{width:72px;height:72px;background:linear-gradient(135deg,var(--accent),var(--accent-2));color:var(--on-accent);border:none;box-shadow:0 10px 26px rgba(56,189,248,.32)}

  .vol-row{display:flex;align-items:center;gap:12px;padding:10px 12px;border-radius:14px;background:rgba(0,0,0,.26);border:1px solid var(--border)}
  input[type="range"]{flex:1;accent-color:var(--accent);height:6px;cursor:pointer}
  .vol-val{min-width:42px;text-align:right;font-size:13.5px;font-weight:700;color:var(--accent)}

  .quick-grid{display:grid;grid-template-columns:repeat(3,1fr);gap:10px}
  .quick-btn{
    display:flex;flex-direction:column;align-items:center;justify-content:center;gap:8px;
    padding:16px 8px;border-radius:14px;border:1px solid var(--border);background:rgba(255,255,255,.055);
    color:var(--text);font-size:12.5px;font-weight:600;text-align:center;cursor:pointer;
  }
  .quick-btn:active{transform:scale(.96);background:rgba(56,189,248,.16)}
  .quick-btn svg{color:var(--accent)}

  .stat-grid{display:grid;grid-template-columns:1fr 1fr;gap:10px;margin-bottom:12px}
  .stat-box{padding:12px;border-radius:13px;background:rgba(0,0,0,.26);border:1px solid var(--border)}
  .stat-label{font-size:11.5px;color:var(--muted);margin-bottom:4px}
  .stat-value{font-size:18px;font-weight:700}

  .bottom-nav{
    position:fixed;left:0;right:0;bottom:0;z-index:25;
    display:grid;grid-template-columns:repeat(4,1fr);gap:4px;
    padding:8px 8px calc(8px + env(safe-area-inset-bottom,0px));
    background:rgba(11,17,32,.86);backdrop-filter:blur(22px);-webkit-backdrop-filter:blur(22px);
    border-top:1px solid var(--border);
  }
  .nav-btn{
    display:flex;flex-direction:column;align-items:center;justify-content:center;gap:4px;
    padding:7px 4px;border-radius:12px;border:0;background:transparent;color:var(--muted);
    font-size:11px;font-weight:600;cursor:pointer;transition:color .15s,background .15s;
  }
  .nav-btn.active{color:var(--accent);background:rgba(56,189,248,.12)}

  .toast{
    position:fixed;left:50%;bottom:calc(88px + env(safe-area-inset-bottom,0px));transform:translate(-50%,16px);
    z-index:50;padding:10px 16px;border-radius:999px;font-size:13px;font-weight:600;
    background:rgba(15,23,42,.95);border:1px solid rgba(56,189,248,.4);color:var(--text);
    box-shadow:0 12px 32px rgba(0,0,0,.5);opacity:0;pointer-events:none;transition:opacity .2s,transform .2s;
    max-width:90vw;text-align:center;
  }
  .toast.show{opacity:1;transform:translate(-50%,0)}
  .toast.err{border-color:rgba(248,113,113,.55);color:#fecaca}

  .ring-overlay{
    position:fixed;inset:0;z-index:100;display:none;align-items:center;justify-content:center;padding:24px;
    background:rgba(11,17,32,.9);backdrop-filter:blur(24px);-webkit-backdrop-filter:blur(24px);
  }
  .ring-overlay.show{display:flex}
  .ring-card{
    width:100%;max-width:340px;text-align:center;padding:30px 22px;border-radius:24px;
    background:linear-gradient(160deg,rgba(56,189,248,.22),rgba(15,23,42,.92));
    border:1px solid rgba(56,189,248,.5);box-shadow:0 0 50px rgba(56,189,248,.35);
    animation:pulseRing 1.1s infinite;
  }
  @keyframes pulseRing{0%,100%{transform:scale(1)}50%{transform:scale(1.03)}}
  .ring-icon{width:72px;height:72px;margin:0 auto 14px;border-radius:50%;background:var(--accent);color:var(--on-accent);display:flex;align-items:center;justify-content:center}
</style>
</head>
<body>
  <header class="topbar">
    <div class="brand">
      <div class="brand-icon">DP</div>
      <div style="min-width:0">
        <div class="brand-title">DeskPulse Sync</div>
        <div class="brand-sub" id="pcNameLabel">${safePc}</div>
      </div>
    </div>
    <div class="topbar-right">
      <button class="native-switch-btn" id="btnSwitchPc" type="button">📱 PC wechseln</button>
      <div class="conn-pill" id="connPill"><span class="dot"></span><span id="connText">Verbindet…</span></div>
    </div>
  </header>

  <main class="container">
    <div class="apk-banner" id="apkBanner">
      <div class="apk-banner-head">
        <div>
          <div class="apk-banner-title">DeskPulse Android-App (.apk)</div>
          <p class="apk-banner-sub">Einmal installieren für direkten Start vom Homescreen, native Datei-Auswahl &amp; Akku-Sync.</p>
        </div>
        <button class="apk-dismiss" id="btnDismissApkBanner" type="button" aria-label="Banner schließen">&times;</button>
      </div>
      <div class="btn-row" style="margin-top:0">
        <a class="btn primary" href="/download/deskpulse-mobile.apk" download="DeskPulse-Mobile.apk">📲 APK herunterladen</a>
        <a class="btn subtle" id="openInAppLink" href="#">⚡ In App öffnen</a>
      </div>
    </div>

    <!-- TAB 1: ZWISCHENABLAGE -->
    <section class="tab-panel active" id="tab-clipboard">
      <div class="card" id="clipboardCard">
        <div class="card-head">
          <h2 class="card-title">PC-Zwischenablage</h2>
          <span class="badge" id="clipUpdated">Live</span>
        </div>
        <div class="clip-box empty" id="pcClipBox">Noch kein Inhalt vom PC empfangen…</div>
        <div class="btn-row">
          <button class="btn primary" id="btnCopyPcClip">1-Tap Kopieren</button>
          <button class="btn subtle" id="btnRefreshClip" style="flex:0 0 auto">Aktualisieren</button>
        </div>
      </div>

      <div class="card" id="clipboardSendCard">
        <div class="card-head">
          <h2 class="card-title">An PC senden</h2>
          <span class="muted">Text oder Link</span>
        </div>
        <textarea id="phoneClipInput" rows="4" placeholder="Text, Notiz oder Link eingeben und direkt in die PC-Zwischenablage senden…"></textarea>
        <div class="btn-row">
          <button class="btn subtle" id="btnPastePhone">Einfügen</button>
          <button class="btn primary" id="btnSendClip">An PC senden</button>
        </div>
      </div>
    </section>

    <!-- TAB 2: DATEI- & FOTO-DROP -->
    <section class="tab-panel" id="tab-files">
      <div class="card" id="fileDropCard">
        <div class="card-head">
          <h2 class="card-title">Datei- &amp; Foto-Drop</h2>
          <span class="badge">bis 50 MB</span>
        </div>
        <div class="drop-zone" id="dropZone">
          <div style="font-size:14.5px;font-weight:700;margin-bottom:4px">Fotos &amp; Dateien an PC senden</div>
          <div class="muted" style="margin-bottom:14px">Landet direkt im DeskPulse Zielordner</div>
          <div class="btn-row" style="margin-top:0">
            <button class="btn primary" id="btnPickFiles">Dateien wählen</button>
            <button class="btn subtle" id="btnTakePhoto">Foto aufnehmen</button>
          </div>
          <input type="file" id="inputFiles" multiple hidden>
          <input type="file" id="inputCamera" accept="image/*" capture="environment" hidden>
        </div>
        <div class="progress-wrap" id="uploadProgressWrap">
          <div style="display:flex;justify-content:space-between;font-size:12.5px">
            <span id="uploadProgressLabel">Sende…</span>
            <span id="uploadProgressPct">0%</span>
          </div>
          <div class="progress-bar"><div class="progress-fill" id="uploadProgressFill"></div></div>
        </div>
        <div class="file-list" id="uploadedList" style="margin-top:12px"></div>
      </div>

      <div class="card" id="pcFilesCard">
        <div class="card-head">
          <h2 class="card-title">Vom PC geteilt</h2>
          <button class="btn subtle" id="btnRefreshFiles" style="flex:0;min-height:32px;padding:4px 10px;font-size:12px">Neu laden</button>
        </div>
        <div class="file-list" id="pcFilesList">
          <div class="muted" style="text-align:center;padding:12px 0">Keine Dateien vom PC freigegeben.</div>
        </div>
      </div>
    </section>

    <!-- TAB 3: PC-FERNBEDIENUNG -->
    <section class="tab-panel" id="tab-remote">
      <div class="card" id="remoteMediaCard">
        <div class="card-head">
          <h2 class="card-title">Medien &amp; Lautstärke</h2>
          <span class="badge">Fernbedienung</span>
        </div>
        <div class="media-controls">
          <button class="media-btn" data-media="prev" aria-label="Vorheriger Titel">
            <svg width="24" height="24" viewBox="0 0 24 24" fill="currentColor"><path d="M6 6h2v12H6zm3.5 6l8.5 6V6z"/></svg>
          </button>
          <button class="media-btn play" data-media="play-pause" aria-label="Play / Pause">
            <svg width="30" height="30" viewBox="0 0 24 24" fill="currentColor"><path d="M6 5l9 7-9 7V5zm10 0h2v14h-2z"/></svg>
          </button>
          <button class="media-btn" data-media="next" aria-label="Nächster Titel">
            <svg width="24" height="24" viewBox="0 0 24 24" fill="currentColor"><path d="M6 18l8.5-6L6 6v12zM16 6v12h2V6h-2z"/></svg>
          </button>
        </div>
        <div class="vol-row">
          <button class="media-btn" data-media="mute" aria-label="Stumm" style="width:40px;height:40px;flex-shrink:0">
            <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M11 5L6 9H2v6h4l5 4V5z"/><line x1="23" y1="9" x2="17" y2="15"/><line x1="17" y1="9" x2="23" y2="15"/></svg>
          </button>
          <input type="range" id="volSlider" min="0" max="100" value="50">
          <span class="vol-val" id="volValue">50%</span>
        </div>
      </div>

      <div class="card" id="remoteQuickCard">
        <div class="card-head">
          <h2 class="card-title">Schnellaktionen</h2>
        </div>
        <div class="quick-grid">
          <button class="quick-btn" data-action="lock">
            <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/></svg>
            <span>PC sperren</span>
          </button>
          <button class="quick-btn" data-action="clean-desktop">
            <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/></svg>
            <span>Desktop aufräumen</span>
          </button>
          <button class="quick-btn" data-action="screenshot">
            <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M23 19a2 2 0 0 1-2 2H3a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h4l2-3h6l2 3h4a2 2 0 0 1 2 2z"/><circle cx="12" cy="13" r="4"/></svg>
            <span>Screenshot</span>
          </button>
        </div>
      </div>
    </section>

    <!-- TAB 4: STATUS & PING -->
    <section class="tab-panel" id="tab-status">
      <div class="card">
        <div class="card-head">
          <h2 class="card-title">Gerätestatus &amp; Akku</h2>
          <span class="badge" id="audioReadyBadge">Audio bereit</span>
        </div>
        <div class="stat-grid">
          <div class="stat-box">
            <div class="stat-label">Handy-Akku</div>
            <div class="stat-value" id="batteryValue">–</div>
          </div>
          <div class="stat-box">
            <div class="stat-label">Ladestatus</div>
            <div class="stat-value" id="chargingValue">–</div>
          </div>
        </div>
        <label class="muted" for="deviceNameInput" style="display:block;margin-bottom:6px">Gerätename (sichtbar am PC)</label>
        <input type="text" id="deviceNameInput" maxlength="40" placeholder="z. B. Bens Smartphone">
        <div class="btn-row">
          <button class="btn primary" id="btnSaveStatus">Status senden</button>
          <button class="btn subtle" id="btnTestRing">Klingelton testen</button>
        </div>
      </div>

      <div class="card" id="notifyCard">
        <div class="card-head">
          <h2 class="card-title">Benachrichtigung an PC</h2>
        </div>
        <input type="text" id="notifyTitle" maxlength="80" placeholder="Titel (optional, z. B. Erinnerung)" style="margin-bottom:10px">
        <textarea id="notifyMessage" rows="3" placeholder="Nachricht direkt auf dem PC-Desktop anzeigen…"></textarea>
        <div class="btn-row">
          <button class="btn primary" id="btnSendNotify">Nachricht senden</button>
        </div>
      </div>
    </section>
  </main>

  <nav class="bottom-nav">
    <button class="nav-btn active" data-tab="clipboard">
      <svg width="21" height="21" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="8" y="2" width="8" height="4" rx="1"/><path d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2"/></svg>
      <span>Ablage</span>
    </button>
    <button class="nav-btn" data-tab="files">
      <svg width="21" height="21" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" y1="3" x2="12" y2="15"/></svg>
      <span>Dateien</span>
    </button>
    <button class="nav-btn" data-tab="remote">
      <svg width="21" height="21" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polygon points="5 3 19 12 5 21 5 3"/></svg>
      <span>Steuerung</span>
    </button>
    <button class="nav-btn" data-tab="status">
      <svg width="21" height="21" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.73 21a2 2 0 0 1-3.46 0"/></svg>
      <span>Status</span>
    </button>
  </nav>

  <div class="toast" id="toast"></div>

  <div class="ring-overlay" id="ringOverlay">
    <div class="ring-card">
      <div class="ring-icon">
        <svg width="36" height="36" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2"><path d="M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.73 21a2 2 0 0 1-3.46 0"/></svg>
      </div>
      <h2 style="margin:0 0 8px;font-size:21px">Handy wird angeklingelt!</h2>
      <p id="ringMessage" style="margin:0 0 22px;color:#cbd5e1;font-size:14px">DeskPulse Studio ruft dein Gerät an.</p>
      <button class="btn primary" id="btnStopRing" style="width:100%">Stumm schalten</button>
    </div>
  </div>

<script>
(() => {
  const BOOT = ${bootstrapJson};
  const TOKEN = BOOT.token;
  let features = Object.assign({ clipboardSync:true, fileDrop:true, remoteControl:true, notifications:true }, BOOT.features || {});
  let currentPcClipboard = '';
  let audioCtx = null;
  let ringInterval = null;
  let ringTimeout = null;
  let batteryObj = null;

  const deviceId = (() => {
    let id = localStorage.getItem('dp_sync_device_id');
    if (!id) {
      id = 'dev_' + Math.random().toString(36).slice(2, 10) + Date.now().toString(36);
      localStorage.setItem('dp_sync_device_id', id);
    }
    return id;
  })();

  const defaultDeviceName = () => {
    const ua = navigator.userAgent || '';
    if (/iPhone/i.test(ua)) return 'iPhone';
    if (/iPad/i.test(ua)) return 'iPad';
    if (/Samsung|SM-/i.test(ua)) return 'Samsung Galaxy';
    if (/Pixel/i.test(ua)) return 'Google Pixel';
    if (/Android/i.test(ua)) return 'Android-Handy';
    return 'Smartphone';
  };

  const deviceNameInput = document.getElementById('deviceNameInput');
  deviceNameInput.value = localStorage.getItem('dp_sync_device_name') || defaultDeviceName();

  // Toast helper
  let toastTimer = null;
  function showToast(msg, isErr) {
    const el = document.getElementById('toast');
    el.textContent = msg;
    el.className = 'toast show' + (isErr ? ' err' : '');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.remove('show'), 2600);
  }

  function vibrate(pattern) {
    try { if (navigator.vibrate) navigator.vibrate(pattern); } catch {}
    try {
      if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.vibrate === 'function') {
        const ms = Array.isArray(pattern) ? Number(pattern[0]) : Number(pattern);
        if (Number.isFinite(ms) && ms > 0) window.DeskPulseAndroid.vibrate(ms);
      }
    } catch {}
  }

  // Native Android Companion App Banner & Bridge setup
  const isNativeAndroidApp = (() => {
    try {
      return Boolean(window.DeskPulseAndroid && typeof window.DeskPulseAndroid.isNativeApp === 'function' && window.DeskPulseAndroid.isNativeApp());
    } catch { return false; }
  })();

  const apkBanner = document.getElementById('apkBanner');
  const openInAppLink = document.getElementById('openInAppLink');
  const btnDismissApkBanner = document.getElementById('btnDismissApkBanner');
  const btnSwitchPc = document.getElementById('btnSwitchPc');

  if (openInAppLink) {
    openInAppLink.href = 'deskpulse://connect?url=' + encodeURIComponent(location.href);
  }
  if (isNativeAndroidApp) {
    if (apkBanner) apkBanner.style.display = 'none';
    if (btnSwitchPc) {
      btnSwitchPc.style.display = 'inline-flex';
      btnSwitchPc.addEventListener('click', () => {
        try {
          if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.openServerSettings === 'function') {
            window.DeskPulseAndroid.openServerSettings();
          }
        } catch {}
      });
    }
  } else {
    try {
      if (apkBanner && localStorage.getItem('dp_sync_apk_banner_dismissed') === '1') {
        apkBanner.style.display = 'none';
      }
    } catch {}
    if (btnDismissApkBanner && apkBanner) {
      btnDismissApkBanner.addEventListener('click', () => {
        apkBanner.style.display = 'none';
        try { localStorage.setItem('dp_sync_apk_banner_dismissed', '1'); } catch {}
      });
    }
  }

  async function api(path, opts = {}) {
    const headers = Object.assign({ 'X-DP-Token': TOKEN }, opts.headers || {});
    const res = await fetch(path, Object.assign({}, opts, { headers }));
    let data = null;
    try { data = await res.json(); } catch {}
    if (!res.ok) {
      throw new Error((data && data.error) || ('HTTP ' + res.status));
    }
    return data;
  }

  // Unlock Web Audio on first user interaction
  function ensureAudio() {
    try {
      const AC = window.AudioContext || window.webkitAudioContext;
      if (!AC) return null;
      if (!audioCtx) audioCtx = new AC();
      if (audioCtx.state === 'suspended') audioCtx.resume();
      const badge = document.getElementById('audioReadyBadge');
      if (badge) badge.textContent = 'Audio aktiv';
      return audioCtx;
    } catch { return null; }
  }
  window.addEventListener('pointerdown', ensureAudio, { once: true });

  // Tabs
  document.querySelectorAll('.nav-btn').forEach(btn => {
    btn.addEventListener('click', () => {
      ensureAudio();
      const tab = btn.dataset.tab;
      document.querySelectorAll('.nav-btn').forEach(b => b.classList.toggle('active', b === btn));
      document.querySelectorAll('.tab-panel').forEach(p => p.classList.toggle('active', p.id === 'tab-' + tab));
    });
  });

  // Feature flags rendering
  function applyFeatureFlags() {
    const toggleCard = (id, enabled, label) => {
      const el = document.getElementById(id);
      if (!el) return;
      el.style.opacity = enabled ? '1' : '0.45';
      el.style.pointerEvents = enabled ? 'auto' : 'none';
      el.title = enabled ? '' : (label + ' ist am PC deaktiviert');
    };
    toggleCard('clipboardCard', features.clipboardSync, 'Zwischenablage');
    toggleCard('clipboardSendCard', features.clipboardSync, 'Zwischenablage');
    toggleCard('fileDropCard', features.fileDrop, 'Datei-Drop');
    toggleCard('pcFilesCard', features.fileDrop, 'Datei-Drop');
    toggleCard('remoteMediaCard', features.remoteControl, 'Fernbedienung');
    toggleCard('remoteQuickCard', features.remoteControl, 'Fernbedienung');
    toggleCard('notifyCard', features.notifications, 'Benachrichtigungen');
  }
  applyFeatureFlags();

  // ---- CLIPBOARD ----
  function renderPcClipboard(text, updatedAt) {
    currentPcClipboard = text || '';
    const box = document.getElementById('pcClipBox');
    if (currentPcClipboard) {
      box.textContent = currentPcClipboard;
      box.classList.remove('empty');
    } else {
      box.textContent = 'PC-Zwischenablage ist derzeit leer.';
      box.classList.add('empty');
    }
    if (updatedAt) {
      const d = new Date(updatedAt);
      document.getElementById('clipUpdated').textContent = d.toLocaleTimeString('de-DE', { hour:'2-digit', minute:'2-digit', second:'2-digit' });
    }
  }

  async function refreshClipboard() {
    if (!features.clipboardSync) return;
    try {
      const data = await api('/api/clipboard');
      renderPcClipboard(data.text, data.updatedAt);
    } catch (e) { showToast(e.message, true); }
  }

  async function copyTextFallback(text) {
    if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.copyClipboard === 'function') {
      try {
        const res = window.DeskPulseAndroid.copyClipboard(text);
        if (res !== false) return true;
      } catch {}
    }
    if (navigator.clipboard && navigator.clipboard.writeText) {
      try { await navigator.clipboard.writeText(text); return true; } catch {}
    }
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.focus();
    ta.select();
    let ok = false;
    try { ok = document.execCommand('copy'); } catch {}
    document.body.removeChild(ta);
    return ok;
  }

  document.getElementById('btnCopyPcClip').addEventListener('click', async () => {
    if (!currentPcClipboard) return showToast('Zwischenablage ist leer', true);
    const ok = await copyTextFallback(currentPcClipboard);
    vibrate(20);
    showToast(ok ? 'In Handy-Zwischenablage kopiert' : 'Kopieren fehlgeschlagen', !ok);
  });

  document.getElementById('btnRefreshClip').addEventListener('click', refreshClipboard);

  document.getElementById('btnPastePhone').addEventListener('click', async () => {
    try {
      if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.readClipboard === 'function') {
        const nativeTxt = window.DeskPulseAndroid.readClipboard();
        if (typeof nativeTxt === 'string') {
          document.getElementById('phoneClipInput').value = nativeTxt;
          showToast(nativeTxt ? 'Aus Zwischenablage eingefügt' : 'Zwischenablage ist leer', !nativeTxt);
          return;
        }
      }
      if (navigator.clipboard && navigator.clipboard.readText) {
        const txt = await navigator.clipboard.readText();
        document.getElementById('phoneClipInput').value = txt;
        showToast('Aus Zwischenablage eingefügt');
      } else {
        showToast('Bitte direkt im Textfeld einfügen', true);
      }
    } catch { showToast('Bitte im Textfeld lange tippen → Einfügen', true); }
  });

  document.getElementById('btnSendClip').addEventListener('click', async () => {
    const input = document.getElementById('phoneClipInput');
    const text = input.value;
    if (!text) return showToast('Bitte zuerst Text eingeben', true);
    try {
      await api('/api/clipboard', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ text, deviceId, deviceName: deviceNameInput.value.trim() }),
      });
      vibrate(25);
      showToast('An PC-Zwischenablage gesendet');
    } catch (e) { showToast(e.message, true); }
  });

  // ---- FILES & PHOTO DROP ----
  function formatSize(bytes) {
    if (bytes < 1024) return bytes + ' B';
    if (bytes < 1024 * 1024) return (bytes / 1024).toFixed(1) + ' KB';
    return (bytes / (1024 * 1024)).toFixed(2) + ' MB';
  }

  function renderPcFiles(files) {
    const list = document.getElementById('pcFilesList');
    if (!files || files.length === 0) {
      list.innerHTML = '<div class="muted" style="text-align:center;padding:12px 0">Keine Dateien vom PC freigegeben.</div>';
      return;
    }
    list.innerHTML = '';
    files.forEach(f => {
      const row = document.createElement('div');
      row.className = 'file-item';
      const meta = document.createElement('div');
      meta.className = 'file-meta';
      const nameEl = document.createElement('div');
      nameEl.className = 'file-name';
      nameEl.textContent = f.name;
      const subEl = document.createElement('div');
      subEl.className = 'file-sub';
      subEl.textContent = formatSize(f.size);
      meta.appendChild(nameEl);
      meta.appendChild(subEl);

      const dl = document.createElement('a');
      dl.className = 'btn-mini';
      dl.href = '/api/download/' + encodeURIComponent(f.id) + '?token=' + encodeURIComponent(TOKEN);
      dl.setAttribute('download', f.name);
      dl.textContent = 'Laden';

      row.appendChild(meta);
      row.appendChild(dl);
      list.appendChild(row);
    });
  }

  async function refreshPcFiles() {
    if (!features.fileDrop) return;
    try {
      const data = await api('/api/pc-files');
      renderPcFiles(data.files || []);
    } catch (e) { showToast(e.message, true); }
  }

  function uploadSingleFile(file) {
    return new Promise((resolve, reject) => {
      if (file.size > 50 * 1024 * 1024) {
        return reject(new Error(file.name + ' ist größer als 50 MB'));
      }
      const wrap = document.getElementById('uploadProgressWrap');
      const label = document.getElementById('uploadProgressLabel');
      const pct = document.getElementById('uploadProgressPct');
      const fill = document.getElementById('uploadProgressFill');
      wrap.classList.add('show');
      label.textContent = 'Sende: ' + file.name;
      pct.textContent = '0%';
      fill.style.width = '0%';

      const xhr = new XMLHttpRequest();
      xhr.open('POST', '/api/upload', true);
      xhr.setRequestHeader('X-DP-Token', TOKEN);
      xhr.setRequestHeader('X-File-Name', encodeURIComponent(file.name || ('foto_' + Date.now() + '.jpg')));
      xhr.setRequestHeader('X-Device-Name', encodeURIComponent(deviceNameInput.value.trim() || defaultDeviceName()));
      xhr.setRequestHeader('Content-Type', file.type || 'application/octet-stream');

      xhr.upload.onprogress = (ev) => {
        if (ev.lengthComputable) {
          const p = Math.round((ev.loaded / ev.total) * 100);
          pct.textContent = p + '%';
          fill.style.width = p + '%';
        }
      };
      xhr.onload = () => {
        try {
          const res = JSON.parse(xhr.responseText || '{}');
          if (xhr.status >= 200 && xhr.status < 300 && res.ok) resolve(res.file);
          else reject(new Error(res.error || ('Upload-Fehler ' + xhr.status)));
        } catch {
          reject(new Error('Ungültige Serverantwort'));
        }
      };
      xhr.onerror = () => reject(new Error('Netzwerkfehler beim Senden'));
      xhr.send(file);
    });
  }

  async function handleFiles(fileList) {
    if (!features.fileDrop) return showToast('Datei-Drop ist am PC deaktiviert', true);
    const files = Array.from(fileList || []);
    if (!files.length) return;
    const uploadedList = document.getElementById('uploadedList');
    let okCount = 0;
    for (const file of files) {
      try {
        const saved = await uploadSingleFile(file);
        okCount++;
        const item = document.createElement('div');
        item.className = 'file-item';
        item.innerHTML = '<div class="file-meta"><div class="file-name"></div><div class="file-sub"></div></div><span class="badge">Gesendet</span>';
        item.querySelector('.file-name').textContent = saved.name;
        item.querySelector('.file-sub').textContent = formatSize(saved.size) + ' • gespeichert auf PC';
        uploadedList.prepend(item);
      } catch (e) {
        showToast(e.message, true);
      }
    }
    setTimeout(() => document.getElementById('uploadProgressWrap').classList.remove('show'), 900);
    if (okCount > 0) {
      vibrate([20, 40, 20]);
      showToast(okCount === 1 ? 'Datei an PC gesendet!' : (okCount + ' Dateien an PC gesendet!'));
    }
  }

  const inputFiles = document.getElementById('inputFiles');
  const inputCamera = document.getElementById('inputCamera');
  document.getElementById('btnPickFiles').addEventListener('click', () => inputFiles.click());
  document.getElementById('btnTakePhoto').addEventListener('click', () => inputCamera.click());
  inputFiles.addEventListener('change', () => { handleFiles(inputFiles.files); inputFiles.value = ''; });
  inputCamera.addEventListener('change', () => { handleFiles(inputCamera.files); inputCamera.value = ''; });
  document.getElementById('btnRefreshFiles').addEventListener('click', refreshPcFiles);

  const dz = document.getElementById('dropZone');
  dz.addEventListener('dragover', (e) => { e.preventDefault(); dz.classList.add('dragover'); });
  dz.addEventListener('dragleave', () => dz.classList.remove('dragover'));
  dz.addEventListener('drop', (e) => { e.preventDefault(); dz.classList.remove('dragover'); handleFiles(e.dataTransfer.files); });

  // ---- REMOTE CONTROL ----
  document.querySelectorAll('[data-media]').forEach(btn => {
    btn.addEventListener('click', async () => {
      const action = btn.dataset.media;
      vibrate(15);
      try {
        await api('/api/media', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ action, deviceId, deviceName: deviceNameInput.value.trim() }),
        });
        showToast('Befehl gesendet: ' + action);
      } catch (e) { showToast(e.message, true); }
    });
  });

  const volSlider = document.getElementById('volSlider');
  const volValue = document.getElementById('volValue');
  volSlider.value = BOOT.volume;
  volValue.textContent = BOOT.volume + '%';
  let volTimer = null;
  volSlider.addEventListener('input', () => {
    const val = Number(volSlider.value);
    volValue.textContent = val + '%';
    clearTimeout(volTimer);
    volTimer = setTimeout(async () => {
      try {
        await api('/api/volume', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ volume: val, deviceId, deviceName: deviceNameInput.value.trim() }),
        });
      } catch (e) { showToast(e.message, true); }
    }, 90);
  });

  document.querySelectorAll('[data-action]').forEach(btn => {
    btn.addEventListener('click', async () => {
      const action = btn.dataset.action;
      vibrate(25);
      try {
        await api('/api/action', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ action, deviceId, deviceName: deviceNameInput.value.trim() }),
        });
        const labels = { lock: 'PC wird gesperrt', 'clean-desktop': 'Desktop wird aufgeräumt', screenshot: 'Screenshot ausgelöst' };
        showToast(labels[action] || 'Aktion ausgeführt');
      } catch (e) { showToast(e.message, true); }
    });
  });

  // ---- STATUS, BATTERY & NOTIFICATIONS ----
  function getBatterySnapshot() {
    if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.getBatteryInfo === 'function') {
      try {
        const raw = window.DeskPulseAndroid.getBatteryInfo();
        const info = typeof raw === 'string' ? JSON.parse(raw) : raw;
        if (info && typeof info.level === 'number' && Number.isFinite(info.level) && info.level >= 0) {
          const level = info.level <= 1 && info.level > 0 && !Number.isInteger(info.level)
            ? Math.round(info.level * 100)
            : Math.max(0, Math.min(100, Math.round(info.level)));
          return {
            level,
            charging: Boolean(info.charging),
          };
        }
      } catch {}
    }
    if (!batteryObj) return null;
    return {
      level: Math.round(batteryObj.level * 100),
      charging: Boolean(batteryObj.charging),
    };
  }

  function renderBatteryUi() {
    const snap = getBatterySnapshot();
    document.getElementById('batteryValue').textContent = snap ? (snap.level + '%') : 'N/V';
    document.getElementById('chargingValue').textContent = snap ? (snap.charging ? 'Lädt ⚡' : 'Akku') : 'Nicht unterstützt';
  }

  async function sendDeviceStatus(silent) {
    const name = deviceNameInput.value.trim() || defaultDeviceName();
    localStorage.setItem('dp_sync_device_name', name);
    try {
      await api('/api/status', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          deviceId,
          deviceName: name,
          battery: getBatterySnapshot(),
        }),
      });
      if (!silent) showToast('Status an PC übermittelt');
    } catch (e) {
      if (!silent) showToast(e.message, true);
    }
  }

  if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.getBatteryInfo === 'function') {
    renderBatteryUi();
    sendDeviceStatus(true);
  } else if (navigator.getBattery) {
    navigator.getBattery().then(b => {
      batteryObj = b;
      renderBatteryUi();
      sendDeviceStatus(true);
      b.addEventListener('levelchange', () => { renderBatteryUi(); sendDeviceStatus(true); });
      b.addEventListener('chargingchange', () => { renderBatteryUi(); sendDeviceStatus(true); });
    }).catch(() => renderBatteryUi());
  } else {
    renderBatteryUi();
  }

  document.getElementById('btnSaveStatus').addEventListener('click', () => sendDeviceStatus(false));

  document.getElementById('btnSendNotify').addEventListener('click', async () => {
    const title = document.getElementById('notifyTitle').value.trim();
    const message = document.getElementById('notifyMessage').value.trim();
    if (!message) return showToast('Bitte eine Nachricht eingeben', true);
    try {
      await api('/api/notify', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ title, message, deviceId, deviceName: deviceNameInput.value.trim() || defaultDeviceName() }),
      });
      document.getElementById('notifyMessage').value = '';
      vibrate(20);
      showToast('Benachrichtigung auf PC angezeigt');
    } catch (e) { showToast(e.message, true); }
  });

  // ---- RING / PING ("Handy anklingeln") ----
  function playRingBurst() {
    const ctx = ensureAudio();
    if (!ctx) return;
    const now = ctx.currentTime;
    const notes = [880, 1174.66, 1318.51, 1760];
    notes.forEach((freq, idx) => {
      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      osc.type = 'triangle';
      osc.frequency.setValueAtTime(freq, now + idx * 0.14);
      gain.gain.setValueAtTime(0.001, now + idx * 0.14);
      gain.gain.exponentialRampToValueAtTime(0.35, now + idx * 0.14 + 0.02);
      gain.gain.exponentialRampToValueAtTime(0.001, now + idx * 0.14 + 0.24);
      osc.connect(gain);
      gain.connect(ctx.destination);
      osc.start(now + idx * 0.14);
      osc.stop(now + idx * 0.14 + 0.26);
    });
  }

  function stopRing() {
    clearInterval(ringInterval);
    clearTimeout(ringTimeout);
    ringInterval = null;
    ringTimeout = null;
    vibrate(0);
    document.getElementById('ringOverlay').classList.remove('show');
  }

  function triggerRing(message, durationMs) {
    stopRing();
    document.getElementById('ringMessage').textContent = message || 'DeskPulse Studio klingelt dein Gerät an!';
    document.getElementById('ringOverlay').classList.add('show');
    const pulse = () => {
      playRingBurst();
      try { if (navigator.vibrate) navigator.vibrate([350, 120, 350, 120, 500]); } catch {}
      try {
        if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.vibrate === 'function') {
          window.DeskPulseAndroid.vibrate(600);
        }
      } catch {}
    };
    pulse();
    ringInterval = setInterval(pulse, 1200);
    ringTimeout = setTimeout(stopRing, Math.min(Math.max(durationMs || 10000, 3000), 30000));
  }

  document.getElementById('btnStopRing').addEventListener('click', stopRing);
  document.getElementById('btnTestRing').addEventListener('click', () => {
    ensureAudio();
    triggerRing('Test-Klingelton von DeskPulse Sync', 4500);
  });

  // ---- SSE LIVE STREAM ----
  const connPill = document.getElementById('connPill');
  const connText = document.getElementById('connText');
  let es = null;

  function connectSse() {
    if (es) { try { es.close(); } catch {} }
    const q = new URLSearchParams({
      token: TOKEN,
      deviceId,
      deviceName: deviceNameInput.value.trim() || defaultDeviceName(),
    });
    es = new EventSource('/api/events?' + q.toString());

    es.onopen = () => {
      connPill.className = 'conn-pill ok';
      connText.textContent = 'Verbunden';
      sendDeviceStatus(true);
    };

    es.onerror = () => {
      connPill.className = 'conn-pill err';
      connText.textContent = 'Verbindung…';
    };

    es.addEventListener('init', (ev) => {
      try {
        const d = JSON.parse(ev.data);
        if (d.features) { features = Object.assign({}, features, d.features); applyFeatureFlags(); }
        if (d.pcName) document.getElementById('pcNameLabel').textContent = d.pcName;
        if (typeof d.volume === 'number') { volSlider.value = d.volume; volValue.textContent = d.volume + '%'; }
        if (d.clipboard !== undefined) renderPcClipboard(d.clipboard, d.clipboardUpdatedAt);
        if (Array.isArray(d.pcFiles)) renderPcFiles(d.pcFiles);
      } catch {}
    });

    es.addEventListener('clipboard', (ev) => {
      try {
        const d = JSON.parse(ev.data);
        renderPcClipboard(d.text, d.updatedAt);
      } catch {}
    });

    es.addEventListener('pc-files', (ev) => {
      try {
        const d = JSON.parse(ev.data);
        renderPcFiles(d.files || []);
      } catch {}
    });

    es.addEventListener('config', (ev) => {
      try {
        const d = JSON.parse(ev.data);
        if (d.features) { features = Object.assign({}, features, d.features); applyFeatureFlags(); }
      } catch {}
    });

    es.addEventListener('ring', (ev) => {
      try {
        const d = JSON.parse(ev.data);
        triggerRing(d.message, d.durationMs);
      } catch {
        triggerRing('DeskPulse Studio klingelt dein Gerät an!', 10000);
      }
    });

    es.addEventListener('shutdown', () => {
      connPill.className = 'conn-pill err';
      connText.textContent = 'PC beendet';
    });
  }

  connectSse();
  setInterval(() => { renderBatteryUi(); sendDeviceStatus(true); }, 60000);
})();
</script>
</body>
</html>`;
}

// ============================================================================
// PhoneSyncServer
// ============================================================================

class PhoneSyncServer extends EventEmitter {
  constructor(options = {}) {
    super();
    this.server = null;
    this.running = false;
    this.ip = detectBestLanIp(options.preferredIp);
    this.port = Number(options.port) || 47821;
    this.pairToken = this._normalizeToken(options.pairToken || options.token) || generatePairToken();
    this.pcName = options.pcName || os.hostname();
    this.dropFolder = options.dropFolder || path.join(os.homedir(), 'Desktop');
    this.features = this._mergeFeatures(DEFAULT_FEATURES, options);
    this.volume = typeof options.volume === 'number' ? Math.max(0, Math.min(100, Math.round(options.volume))) : 50;

    this.callbacks = {};
    this._mergeCallbacks(options);

    this.url = '';
    this.qrSvg = '';
    this.pcClipboard = '';
    this.pcClipboardUpdatedAt = null;
    this.lastPhoneBattery = null;

    this.sseClients = new Map(); // clientId -> { res, deviceId, name, ip, connectedAt }
    this.connectedDevices = new Map(); // deviceId -> { id, name, ip, connectedAt, lastSeen, battery, online }
    this.sharedPcFiles = []; // [{ id, name, filePath, size, ext, mimeType, sharedAt }]
    this.recentEvents = []; // newest first
    this.chunkSessions = new Map(); // uploadId -> { tmpPath, name, totalChunks, receivedChunks, size, createdAt }
    this.activeSockets = new Set();

    this._heartbeatTimer = null;
    this._cleanupTimer = null;
  }

  _normalizeToken(token) {
    if (typeof token === 'number' && Number.isFinite(token)) token = String(token);
    if (typeof token !== 'string') return '';
    const trimmed = token.trim();
    return trimmed.length >= 4 ? trimmed : '';
  }

  _mergeFeatures(base, cfg = {}) {
    const src = cfg.features && typeof cfg.features === 'object' ? cfg.features : {};
    const pick = (key) => {
      if (typeof src[key] === 'boolean') return src[key];
      if (typeof cfg[key] === 'boolean') return cfg[key];
      return base[key];
    };
    return {
      clipboardSync: pick('clipboardSync'),
      fileDrop: pick('fileDrop'),
      remoteControl: pick('remoteControl'),
      notifications: pick('notifications'),
    };
  }

  _mergeCallbacks(cfg = {}) {
    const names = [
      'onClipboardFromPhone',
      'onFileFromPhone',
      'onMediaAction',
      'onVolumeChange',
      'onQuickAction',
      'onNotifyFromPhone',
      'onDeviceStatus',
      'onStatusChange',
      'onLog',
    ];
    for (const name of names) {
      if (typeof cfg[name] === 'function') {
        this.callbacks[name] = cfg[name];
      }
    }
  }

  _refreshUrlAndQr() {
    if (!this.running) {
      this.url = '';
      this.qrSvg = '';
      return;
    }
    this.url = `http://${this.ip}:${this.port}/?token=${encodeURIComponent(this.pairToken)}`;
    this.qrSvg = generateQrSvg(this.url, { size: 220, ecLevel: 'M' });
  }

  _recordEvent(type, title, detail = '') {
    const entry = {
      id: crypto.randomBytes(6).toString('hex'),
      type,
      title,
      detail,
      timestamp: Date.now(),
    };
    this.recentEvents.unshift(entry);
    if (this.recentEvents.length > MAX_RECENT_EVENTS) {
      this.recentEvents.length = MAX_RECENT_EVENTS;
    }
    this._notifyStatusChange();
    return entry;
  }

  _notifyStatusChange() {
    const status = this.getStatus();
    this.emit('status', status);
    if (this.callbacks.onStatusChange) {
      try { this.callbacks.onStatusChange(status); } catch {}
    }
  }

  _sendSse(res, eventName, payload) {
    try {
      res.write(`event: ${eventName}\ndata: ${JSON.stringify(payload)}\n\n`);
      return true;
    } catch {
      return false;
    }
  }

  _broadcastSse(eventName, payload) {
    let count = 0;
    for (const [cid, client] of this.sseClients.entries()) {
      if (this._sendSse(client.res, eventName, payload)) {
        count++;
      } else {
        this.sseClients.delete(cid);
      }
    }
    return count;
  }

  _extractToken(req, parsedUrl) {
    const qToken = parsedUrl.searchParams.get('token');
    if (qToken) return qToken.trim();
    const hToken = req.headers['x-dp-token'];
    if (typeof hToken === 'string' && hToken.trim()) return hToken.trim();
    const auth = req.headers.authorization;
    if (typeof auth === 'string' && auth.toLowerCase().startsWith('bearer ')) {
      return auth.slice(7).trim();
    }
    return '';
  }

  _writeJson(res, statusCode, body) {
    const payload = JSON.stringify(body);
    res.writeHead(statusCode, {
      'Content-Type': 'application/json; charset=utf-8',
      'Content-Length': Buffer.byteLength(payload),
      'Cache-Control': 'no-store',
      'X-Content-Type-Options': 'nosniff',
    });
    res.end(payload);
  }

  _requireFeature(res, featureName) {
    if (this.features[featureName]) return true;
    this._writeJson(res, 403, {
      ok: false,
      error: `Die Funktion "${featureName}" ist in DeskPulse Studio deaktiviert.`,
      feature: featureName,
    });
    return false;
  }

  _readJsonBody(req, maxBytes = MAX_JSON_BODY_BYTES) {
    return new Promise((resolve, reject) => {
      const chunks = [];
      let total = 0;
      let aborted = false;

      req.on('data', (chunk) => {
        if (aborted) return;
        total += chunk.length;
        if (total > maxBytes) {
          aborted = true;
          reject(Object.assign(new Error('Anfrage zu groß (max. 50 MB).'), { statusCode: 413 }));
          req.resume();
          return;
        }
        chunks.push(chunk);
      });
      req.on('end', () => {
        if (aborted) return;
        if (total === 0) return resolve({});
        try {
          resolve(JSON.parse(Buffer.concat(chunks).toString('utf8')));
        } catch {
          reject(Object.assign(new Error('Ungültiges JSON-Format.'), { statusCode: 400 }));
        }
      });
      req.on('error', (err) => {
        if (!aborted) reject(err);
      });
    });
  }

  _upsertDevice({ deviceId, deviceName, ip, battery, online }) {
    const id = String(deviceId || ip || 'phone').slice(0, 64);
    const now = Date.now();
    const prev = this.connectedDevices.get(id) || {
      id,
      name: 'Smartphone',
      ip: ip || 'unknown',
      connectedAt: now,
      lastSeen: now,
      battery: null,
      online: true,
    };

    const next = {
      ...prev,
      name: (typeof deviceName === 'string' && deviceName.trim()) ? deviceName.trim().slice(0, 48) : prev.name,
      ip: ip || prev.ip,
      lastSeen: now,
      online: typeof online === 'boolean' ? online : prev.online,
      battery: battery !== undefined ? battery : prev.battery,
    };

    this.connectedDevices.set(id, next);

    if (battery && typeof battery.level === 'number' && Number.isFinite(battery.level)) {
      const level = Math.max(0, Math.min(100, Math.round(battery.level)));
      this.lastPhoneBattery = {
        level,
        charging: Boolean(battery.charging),
        deviceName: next.name,
        updatedAt: now,
      };
      next.battery = { level, charging: Boolean(battery.charging) };
    }

    return next;
  }

  _getPublicPcFiles() {
    // Prune deleted files lazily
    this.sharedPcFiles = this.sharedPcFiles.filter((f) => {
      try {
        return fs.existsSync(f.filePath);
      } catch {
        return false;
      }
    });
    return this.sharedPcFiles.map((f) => ({
      id: f.id,
      name: f.name,
      size: f.size,
      ext: f.ext,
      sharedAt: f.sharedAt,
    }));
  }

  async _handleUpload(req, res, parsedUrl, clientIp) {
    if (!this._requireFeature(res, 'fileDrop')) return;

    const targetDir = this.dropFolder || path.join(os.homedir(), 'Desktop');
    fs.mkdirSync(targetDir, { recursive: true });

    const contentType = String(req.headers['content-type'] || '').toLowerCase();
    const headerDeviceName = (() => {
      const raw = req.headers['x-device-name'];
      if (typeof raw !== 'string') return 'Smartphone';
      try { return decodeURIComponent(raw).slice(0, 48); } catch { return raw.slice(0, 48); }
    })();

    // Mode 1: JSON base64 (single or chunked)
    if (contentType.includes('application/json')) {
      let body;
      try {
        body = await this._readJsonBody(req, MAX_JSON_BODY_BYTES);
      } catch (err) {
        return this._writeJson(res, err.statusCode || 400, { ok: false, error: err.message });
      }

      const safeName = sanitizeFilename(body.name || parsedUrl.searchParams.get('name') || `upload_${Date.now()}.bin`);
      const b64 = typeof body.data === 'string' ? body.data.replace(/^data:[^;]+;base64,/, '') : '';
      const chunkBuf = Buffer.from(b64, 'base64');
      const deviceName = (typeof body.deviceName === 'string' && body.deviceName.trim()) || headerDeviceName;

      // Chunked upload
      if (body.uploadId && Number.isInteger(body.totalChunks) && body.totalChunks > 1) {
        const uploadId = String(body.uploadId).replace(/[^a-zA-Z0-9_-]/g, '').slice(0, 64);
        const chunkIndex = Number(body.chunkIndex);
        if (!uploadId || !Number.isInteger(chunkIndex) || chunkIndex < 0 || chunkIndex >= body.totalChunks) {
          return this._writeJson(res, 400, { ok: false, error: 'Ungültige Chunk-Parameter.' });
        }

        let session = this.chunkSessions.get(uploadId);
        if (!session) {
          const tmpPath = path.join(os.tmpdir(), `dp_chunk_${uploadId}_${Date.now()}.part`);
          session = {
            tmpPath,
            name: safeName,
            totalChunks: body.totalChunks,
            receivedChunks: 0,
            size: 0,
            createdAt: Date.now(),
          };
          this.chunkSessions.set(uploadId, session);
        }

        if (session.size + chunkBuf.length > MAX_UPLOAD_BYTES) {
          try { fs.unlinkSync(session.tmpPath); } catch {}
          this.chunkSessions.delete(uploadId);
          return this._writeJson(res, 413, { ok: false, error: 'Datei überschreitet das Limit von 50 MB.' });
        }

        await fs.promises.appendFile(session.tmpPath, chunkBuf);
        session.size += chunkBuf.length;
        session.receivedChunks++;

        if (session.receivedChunks < session.totalChunks) {
          return this._writeJson(res, 200, {
            ok: true,
            partial: true,
            receivedChunks: session.receivedChunks,
            totalChunks: session.totalChunks,
          });
        }

        const savedPath = getUniqueFilePath(targetDir, session.name);
        try {
          await fs.promises.rename(session.tmpPath, savedPath);
        } catch {
          await fs.promises.copyFile(session.tmpPath, savedPath);
          await fs.promises.unlink(session.tmpPath).catch(() => {});
        }
        this.chunkSessions.delete(uploadId);

        const finalName = path.basename(savedPath);
        const info = { name: finalName, savedPath, size: session.size, deviceName, ip: clientIp };
        this._finalizeReceivedFile(info);
        return this._writeJson(res, 200, { ok: true, file: { name: finalName, savedPath, size: session.size } });
      }

      // Single JSON base64 upload
      if (chunkBuf.length > MAX_UPLOAD_BYTES) {
        return this._writeJson(res, 413, { ok: false, error: 'Datei überschreitet das Limit von 50 MB.' });
      }

      const savedPath = getUniqueFilePath(targetDir, safeName);
      await fs.promises.writeFile(savedPath, chunkBuf);
      const finalName = path.basename(savedPath);
      const info = { name: finalName, savedPath, size: chunkBuf.length, deviceName, ip: clientIp };
      this._finalizeReceivedFile(info);
      return this._writeJson(res, 200, { ok: true, file: { name: finalName, savedPath, size: chunkBuf.length } });
    }

    // Mode 2: Raw binary stream upload
    const contentLength = Number(req.headers['content-length'] || 0);
    if (contentLength > MAX_UPLOAD_BYTES) {
      return this._writeJson(res, 413, { ok: false, error: 'Datei überschreitet das Limit von 50 MB.' });
    }

    const rawName = req.headers['x-file-name'] || parsedUrl.searchParams.get('name') || `foto_${Date.now()}.bin`;
    const safeName = sanitizeFilename(rawName);
    const savedPath = getUniqueFilePath(targetDir, safeName);
    const tmpPath = `${savedPath}.dp_uploading_${crypto.randomBytes(4).toString('hex')}`;

    await new Promise((resolve) => {
      const ws = fs.createWriteStream(tmpPath);
      let written = 0;
      let failed = false;

      const fail = (statusCode, message) => {
        if (failed) return;
        failed = true;
        ws.destroy();
        fs.unlink(tmpPath, () => {});
        if (!res.headersSent) {
          this._writeJson(res, statusCode, { ok: false, error: message });
        }
        resolve();
      };

      req.on('data', (chunk) => {
        if (failed) return;
        written += chunk.length;
        if (written > MAX_UPLOAD_BYTES) {
          fail(413, 'Datei überschreitet das Limit von 50 MB.');
          req.resume();
          return;
        }
        if (!ws.write(chunk)) {
          req.pause();
          ws.once('drain', () => { if (!failed) req.resume(); });
        }
      });

      req.on('end', () => {
        if (failed) return;
        ws.end();
      });

      req.on('aborted', () => fail(499, 'Upload abgebrochen.'));
      req.on('error', () => fail(500, 'Fehler beim Empfangen der Datei.'));
      ws.on('error', () => fail(500, 'Datei konnte nicht gespeichert werden.'));

      ws.on('finish', () => {
        if (failed) return;
        fs.rename(tmpPath, savedPath, (err) => {
          if (err) {
            return fail(500, 'Datei konnte nicht finalisiert werden.');
          }
          const finalName = path.basename(savedPath);
          const info = { name: finalName, savedPath, size: written, deviceName: headerDeviceName, ip: clientIp };
          this._finalizeReceivedFile(info);
          this._writeJson(res, 200, { ok: true, file: { name: finalName, savedPath, size: written } });
          resolve();
        });
      });
    });
  }

  _finalizeReceivedFile(info) {
    this._recordEvent('file-in', `Datei empfangen: ${info.name}`, `${Math.round(info.size / 1024)} KB von ${info.deviceName || 'Handy'}`);
    this.emit('file', info);
    if (this.callbacks.onFileFromPhone) {
      try { this.callbacks.onFileFromPhone({ name: info.name, savedPath: info.savedPath, size: info.size }); } catch {}
    }
  }

  async _handleRequest(req, res) {
    const clientIp = normalizeClientIp(req.socket && req.socket.remoteAddress);
    let parsedUrl;
    try {
      parsedUrl = new URL(req.url || '/', `http://${req.headers.host || 'localhost'}`);
    } catch {
      return this._writeJson(res, 400, { ok: false, error: 'Ungültige URL.' });
    }

    const pathname = parsedUrl.pathname;
    const method = (req.method || 'GET').toUpperCase();
    const providedToken = this._extractToken(req, parsedUrl);
    const isAuthorized = safeTokenEqual(providedToken, this.pairToken);

    // Root mobile web app
    if (method === 'GET' && pathname === '/') {
      if (!isAuthorized) {
        const html = renderPairingHtml(this.pcName, Boolean(providedToken));
        res.writeHead(401, {
          'Content-Type': 'text/html; charset=utf-8',
          'Cache-Control': 'no-store',
          'X-Content-Type-Options': 'nosniff',
        });
        return res.end(html);
      }

      const html = renderMobileAppHtml({
        pcName: this.pcName,
        token: this.pairToken,
        features: this.features,
        volume: this.volume,
      });
      res.writeHead(200, {
        'Content-Type': 'text/html; charset=utf-8',
        'Cache-Control': 'no-store',
        'Referrer-Policy': 'no-referrer',
        'X-Content-Type-Options': 'nosniff',
      });
      return res.end(html);
    }

    // Native Android companion APK download (unauthenticated for Android DownloadManager)
    if ((method === 'GET' || method === 'HEAD') && pathname === '/download/deskpulse-mobile.apk') {
      const apkPath = resolveApkPath();
      if (!apkPath) {
        return this._writeJson(res, 404, {
          ok: false,
          error: 'DeskPulse-Mobile.apk nicht gefunden.',
        });
      }
      let stat;
      try {
        stat = fs.statSync(apkPath);
      } catch {
        return this._writeJson(res, 404, {
          ok: false,
          error: 'DeskPulse-Mobile.apk konnte nicht gelesen werden.',
        });
      }
      res.writeHead(200, {
        'Content-Type': 'application/vnd.android.package-archive',
        'Content-Disposition': 'attachment; filename="DeskPulse-Mobile.apk"',
        'Content-Length': stat.size,
        'Cache-Control': 'no-cache',
      });
      if (method === 'HEAD') {
        return res.end();
      }
      const stream = fs.createReadStream(apkPath);
      stream.on('error', () => {
        if (!res.headersSent) res.statusCode = 500;
        res.end();
      });
      stream.pipe(res);
      this._recordEvent('file-out', 'Android-App heruntergeladen (DeskPulse-Mobile.apk)', clientIp);
      return;
    }

    // All API routes require valid token
    if (!isAuthorized) {
      return this._writeJson(res, 401, {
        ok: false,
        error: 'Ungültiger oder fehlender Kopplungs-Code (Token).',
      });
    }

    try {
      // SSE Live Events
      if (method === 'GET' && pathname === '/api/events') {
        const deviceId = (parsedUrl.searchParams.get('deviceId') || `sse_${clientIp}`).slice(0, 64);
        const deviceName = (parsedUrl.searchParams.get('deviceName') || 'Smartphone').slice(0, 48);
        const clientId = crypto.randomBytes(8).toString('hex');

        res.writeHead(200, {
          'Content-Type': 'text/event-stream; charset=utf-8',
          'Cache-Control': 'no-cache, no-transform',
          Connection: 'keep-alive',
          'X-Accel-Buffering': 'no',
        });
        res.write(': connected\n\n');

        this.sseClients.set(clientId, {
          res,
          deviceId,
          name: deviceName,
          ip: clientIp,
          connectedAt: Date.now(),
        });

        const dev = this._upsertDevice({ deviceId, deviceName, ip: clientIp, online: true });
        this._recordEvent('connect', `${dev.name} verbunden`, clientIp);
        this.emit('device-connect', dev);

        this._sendSse(res, 'init', {
          pcName: this.pcName,
          features: this.features,
          volume: this.volume,
          clipboard: this.features.clipboardSync ? this.pcClipboard : '',
          clipboardUpdatedAt: this.pcClipboardUpdatedAt,
          pcFiles: this.features.fileDrop ? this._getPublicPcFiles() : [],
        });

        req.on('close', () => {
          this.sseClients.delete(clientId);
          // Check if same device still has another active SSE stream
          let stillOnline = false;
          for (const c of this.sseClients.values()) {
            if (c.deviceId === deviceId) { stillOnline = true; break; }
          }
          if (!stillOnline) {
            const existing = this.connectedDevices.get(deviceId);
            if (existing) {
              existing.online = false;
              existing.lastSeen = Date.now();
              this.emit('device-disconnect', existing);
              this._notifyStatusChange();
            }
          }
        });
        return;
      }

      // Clipboard GET
      if (method === 'GET' && pathname === '/api/clipboard') {
        if (!this._requireFeature(res, 'clipboardSync')) return;
        return this._writeJson(res, 200, {
          ok: true,
          text: this.pcClipboard,
          updatedAt: this.pcClipboardUpdatedAt,
        });
      }

      // Clipboard POST
      if (method === 'POST' && pathname === '/api/clipboard') {
        if (!this._requireFeature(res, 'clipboardSync')) return;
        const body = await this._readJsonBody(req, 2 * 1024 * 1024);
        const text = typeof body.text === 'string' ? body.text : '';
        this.pcClipboard = text;
        this.pcClipboardUpdatedAt = Date.now();
        const devName = (typeof body.deviceName === 'string' && body.deviceName.trim()) || 'Smartphone';
        this._recordEvent('clipboard-in', 'Zwischenablage vom Handy', text.slice(0, 60));
        this._broadcastSse('clipboard', { text, updatedAt: this.pcClipboardUpdatedAt, source: 'phone' });
        this.emit('clipboard', text, { deviceName: devName, ip: clientIp });
        if (this.callbacks.onClipboardFromPhone) {
          try { this.callbacks.onClipboardFromPhone(text); } catch {}
        }
        return this._writeJson(res, 200, { ok: true });
      }

      // File Upload
      if (method === 'POST' && pathname === '/api/upload') {
        return await this._handleUpload(req, res, parsedUrl, clientIp);
      }

      // List PC Shared Files
      if (method === 'GET' && pathname === '/api/pc-files') {
        if (!this._requireFeature(res, 'fileDrop')) return;
        return this._writeJson(res, 200, { ok: true, files: this._getPublicPcFiles() });
      }

      // Download PC Shared File
      if (method === 'GET' && pathname.startsWith('/api/download/')) {
        if (!this._requireFeature(res, 'fileDrop')) return;
        const id = decodeURIComponent(pathname.slice('/api/download/'.length));
        const entry = this.sharedPcFiles.find((f) => f.id === id);
        if (!entry || !fs.existsSync(entry.filePath)) {
          return this._writeJson(res, 404, { ok: false, error: 'Datei nicht gefunden.' });
        }
        const stat = fs.statSync(entry.filePath);
        const asciiName = entry.name.replace(/[^\x20-\x7e]/g, '_').replace(/"/g, '');
        res.writeHead(200, {
          'Content-Type': entry.mimeType || getMimeType(entry.filePath),
          'Content-Length': stat.size,
          'Content-Disposition': `attachment; filename="${asciiName}"; filename*=UTF-8''${encodeURIComponent(entry.name)}`,
          'Cache-Control': 'no-store',
        });
        const stream = fs.createReadStream(entry.filePath);
        stream.on('error', () => { if (!res.headersSent) res.statusCode = 500; res.end(); });
        stream.pipe(res);
        this._recordEvent('file-out', `Heruntergeladen: ${entry.name}`, clientIp);
        return;
      }

      // Media Control
      if (method === 'POST' && pathname === '/api/media') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 64 * 1024);
        const action = String(body.action || '').trim().toLowerCase();
        const allowed = new Set(['play-pause', 'play', 'pause', 'prev', 'next', 'mute', 'stop']);
        if (!allowed.has(action)) {
          return this._writeJson(res, 400, { ok: false, error: 'Unbekannte Medienaktion.' });
        }
        this._recordEvent('remote', `Medien: ${action}`, body.deviceName || clientIp);
        this.emit('media', action, { deviceName: body.deviceName, ip: clientIp });
        if (this.callbacks.onMediaAction) {
          try { this.callbacks.onMediaAction(action); } catch {}
        }
        return this._writeJson(res, 200, { ok: true, action });
      }

      // Volume Control
      if (method === 'POST' && pathname === '/api/volume') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 64 * 1024);
        let vol = Number(body.volume);
        if (!Number.isFinite(vol)) {
          return this._writeJson(res, 400, { ok: false, error: 'Ungültiger Lautstärkewert.' });
        }
        vol = Math.max(0, Math.min(100, Math.round(vol)));
        this.volume = vol;
        this.emit('volume', vol, { deviceName: body.deviceName, ip: clientIp });
        if (this.callbacks.onVolumeChange) {
          try { this.callbacks.onVolumeChange(vol); } catch {}
        }
        return this._writeJson(res, 200, { ok: true, volume: vol });
      }

      // Quick Actions (Lock PC, Clean Desktop, Screenshot)
      if (method === 'POST' && pathname === '/api/action') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 64 * 1024);
        const action = String(body.action || '').trim().toLowerCase();
        const allowed = new Set(['lock', 'clean-desktop', 'screenshot']);
        if (!allowed.has(action)) {
          return this._writeJson(res, 400, { ok: false, error: 'Unbekannte Schnellaktion.' });
        }
        this._recordEvent('action', `Aktion: ${action}`, body.deviceName || clientIp);
        this.emit('action', action, { deviceName: body.deviceName, ip: clientIp });
        if (this.callbacks.onQuickAction) {
          try { this.callbacks.onQuickAction(action); } catch {}
        }
        return this._writeJson(res, 200, { ok: true, action });
      }

      // Device Status & Battery
      if (method === 'POST' && pathname === '/api/status') {
        const body = await this._readJsonBody(req, 64 * 1024);
        const dev = this._upsertDevice({
          deviceId: body.deviceId || clientIp,
          deviceName: body.deviceName,
          ip: clientIp,
          battery: body.battery,
          online: true,
        });
        this.emit('device-status', dev);
        if (this.callbacks.onDeviceStatus) {
          try { this.callbacks.onDeviceStatus(dev); } catch {}
        }
        this._notifyStatusChange();
        return this._writeJson(res, 200, { ok: true, device: dev });
      }

      // Custom Notification from Phone -> PC
      if (method === 'POST' && pathname === '/api/notify') {
        if (!this._requireFeature(res, 'notifications')) return;
        const body = await this._readJsonBody(req, 64 * 1024);
        const message = String(body.message || '').trim().slice(0, 1000);
        const title = String(body.title || body.deviceName || 'Smartphone').trim().slice(0, 120);
        if (!message) {
          return this._writeJson(res, 400, { ok: false, error: 'Nachricht darf nicht leer sein.' });
        }
        const payload = {
          title,
          message,
          deviceName: String(body.deviceName || 'Smartphone').slice(0, 48),
          ip: clientIp,
          timestamp: Date.now(),
        };
        this._recordEvent('notify', title, message.slice(0, 80));
        this.emit('notify', payload);
        if (this.callbacks.onNotifyFromPhone) {
          try { this.callbacks.onNotifyFromPhone(payload); } catch {}
        }
        return this._writeJson(res, 200, { ok: true });
      }

      return this._writeJson(res, 404, { ok: false, error: 'Endpunkt nicht gefunden.' });
    } catch (err) {
      this.emit('error', err);
      if (!res.headersSent) {
        return this._writeJson(res, err.statusCode || 500, {
          ok: false,
          error: err.message || 'Interner Serverfehler.',
        });
      }
    }
  }

  _listenOnPort(port) {
    return new Promise((resolve, reject) => {
      const srv = http.createServer((req, res) => {
        this._handleRequest(req, res).catch((err) => {
          this.emit('error', err);
          if (!res.headersSent) {
            this._writeJson(res, 500, { ok: false, error: 'Serverfehler.' });
          }
        });
      });

      srv.on('connection', (socket) => {
        this.activeSockets.add(socket);
        socket.on('close', () => this.activeSockets.delete(socket));
      });

      const onError = (err) => {
        srv.removeListener('listening', onListening);
        reject(err);
      };
      const onListening = () => {
        srv.removeListener('error', onError);
        resolve(srv);
      };
      srv.once('error', onError);
      srv.once('listening', onListening);
      srv.listen(port, '0.0.0.0');
    });
  }

  /**
   * Starts the LAN Phone-Sync HTTP/SSE server.
   * @param {object} [config]
   * @returns {Promise<object>} Current status
   */
  async start(config = {}) {
    if (config && typeof config === 'object') {
      this._mergeCallbacks(config);
      if (config.pairToken || config.token) {
        const tok = this._normalizeToken(config.pairToken || config.token);
        if (tok) this.pairToken = tok;
      }
      if (config.dropFolder) this.dropFolder = config.dropFolder;
      if (config.pcName) this.pcName = config.pcName;
      if (typeof config.volume === 'number') {
        this.volume = Math.max(0, Math.min(100, Math.round(config.volume)));
      }
      this.features = this._mergeFeatures(this.features, config);
    }

    const desiredPort = config.port !== undefined ? Number(config.port) : this.port;
    const allowFallback = config.allowPortFallback !== false;

    if (this.running) {
      if (Number.isInteger(desiredPort) && desiredPort >= 0 && desiredPort !== this.port && desiredPort !== 0) {
        await this.stop();
      } else {
        this.ip = detectBestLanIp(config.preferredIp);
        this._refreshUrlAndQr();
        this._broadcastSse('config', { features: this.features });
        return this.getStatus();
      }
    }

    this.ip = detectBestLanIp(config.preferredIp);

    let srv = null;
    const basePort = Number.isInteger(desiredPort) && desiredPort >= 0 ? desiredPort : 47821;
    const maxAttempts = allowFallback && basePort > 0 ? 11 : 1;

    for (let i = 0; i < maxAttempts; i++) {
      const tryPort = i === maxAttempts - 1 && allowFallback && maxAttempts > 1 ? 0 : basePort + i;
      try {
        srv = await this._listenOnPort(tryPort);
        break;
      } catch (err) {
        if (err && err.code === 'EADDRINUSE' && i < maxAttempts - 1) continue;
        throw err;
      }
    }

    this.server = srv;
    const addr = srv.address();
    this.port = typeof addr === 'object' && addr ? addr.port : basePort;
    this.running = true;
    this._refreshUrlAndQr();

    this._heartbeatTimer = setInterval(() => {
      for (const [cid, client] of this.sseClients.entries()) {
        try {
          client.res.write(': ping\n\n');
        } catch {
          this.sseClients.delete(cid);
        }
      }
    }, 20000);
    if (this._heartbeatTimer.unref) this._heartbeatTimer.unref();

    this._cleanupTimer = setInterval(() => {
      const now = Date.now();
      for (const [id, session] of this.chunkSessions.entries()) {
        if (now - session.createdAt > CHUNK_SESSION_TTL_MS) {
          fs.unlink(session.tmpPath, () => {});
          this.chunkSessions.delete(id);
        }
      }
    }, 5 * 60 * 1000);
    if (this._cleanupTimer.unref) this._cleanupTimer.unref();

    this._recordEvent('server', 'Phone-Sync gestartet', `${this.ip}:${this.port}`);
    return this.getStatus();
  }

  /**
   * Stops the LAN server cleanly and closes all SSE streams and open sockets.
   * @returns {Promise<object>} Current status
   */
  async stop() {
    if (this._heartbeatTimer) {
      clearInterval(this._heartbeatTimer);
      this._heartbeatTimer = null;
    }
    if (this._cleanupTimer) {
      clearInterval(this._cleanupTimer);
      this._cleanupTimer = null;
    }

    for (const client of this.sseClients.values()) {
      try {
        this._sendSse(client.res, 'shutdown', { reason: 'Server gestoppt' });
        client.res.end();
      } catch {}
    }
    this.sseClients.clear();

    for (const dev of this.connectedDevices.values()) {
      dev.online = false;
    }

    for (const session of this.chunkSessions.values()) {
      fs.unlink(session.tmpPath, () => {});
    }
    this.chunkSessions.clear();

    const srv = this.server;
    this.server = null;
    this.running = false;
    this._refreshUrlAndQr();

    if (srv) {
      for (const socket of this.activeSockets) {
        try { socket.destroy(); } catch {}
      }
      this.activeSockets.clear();
      await new Promise((resolve) => srv.close(() => resolve()));
    }

    this._notifyStatusChange();
    return this.getStatus();
  }

  /**
   * Updates runtime configuration (feature flags, drop folder, token, callbacks, volume).
   * @param {object} config
   * @returns {object} Current status
   */
  updateConfig(config = {}) {
    if (!config || typeof config !== 'object') return this.getStatus();
    this._mergeCallbacks(config);

    if (config.dropFolder) this.dropFolder = config.dropFolder;
    if (config.pcName) this.pcName = config.pcName;
    if (typeof config.volume === 'number') {
      this.volume = Math.max(0, Math.min(100, Math.round(config.volume)));
    }

    if (config.pairToken || config.token) {
      const tok = this._normalizeToken(config.pairToken || config.token);
      if (tok && tok !== this.pairToken) {
        this.pairToken = tok;
      }
    }

    if (config.preferredIp) {
      this.ip = detectBestLanIp(config.preferredIp);
    }

    this.features = this._mergeFeatures(this.features, config);
    this._refreshUrlAndQr();

    if (this.running) {
      this._broadcastSse('config', { features: this.features });
    }
    this._notifyStatusChange();
    return this.getStatus();
  }

  /**
   * Regenerates a fresh 6-digit pairing token and updates URL & QR SVG.
   * @returns {object} Current status
   */
  regenerateToken() {
    this.pairToken = generatePairToken();
    this._refreshUrlAndQr();
    this._recordEvent('security', 'Neuer Kopplungs-Code erzeugt', '');
    return this.getStatus();
  }

  /**
   * Pushes the latest PC clipboard text to all connected smartphones via SSE.
   * @param {string} text
   * @returns {{ ok: boolean, clientsNotified: number }}
   */
  pushPcClipboard(text) {
    const val = typeof text === 'string' ? text : String(text ?? '');
    if (val === this.pcClipboard && this.pcClipboardUpdatedAt !== null) {
      return { ok: true, clientsNotified: 0 };
    }
    this.pcClipboard = val;
    this.pcClipboardUpdatedAt = Date.now();
    if (!this.running || !this.features.clipboardSync) {
      return { ok: true, clientsNotified: 0 };
    }
    const clientsNotified = this._broadcastSse('clipboard', {
      text: val,
      updatedAt: this.pcClipboardUpdatedAt,
      source: 'pc',
    });
    return { ok: true, clientsNotified };
  }

  /**
   * Sends an audible/vibrating ring signal ("Handy anklingeln") to all connected smartphones.
   * @param {string} [message]
   * @param {number} [durationMs]
   * @returns {{ ok: boolean, clientsNotified: number }}
   */
  ringPhone(message = 'DeskPulse Studio klingelt dein Handy an!', durationMs = 10000) {
    if (!this.running) return { ok: false, clientsNotified: 0 };
    const clientsNotified = this._broadcastSse('ring', {
      message,
      durationMs,
      timestamp: Date.now(),
    });
    this._recordEvent('ring', 'Handy angeklingelt', `${clientsNotified} Gerät(e) erreicht`);
    return { ok: true, clientsNotified };
  }

  /**
   * Shares a local PC file so connected smartphones can download it in 1 tap.
   * @param {string} filePath
   * @returns {{ id: string, name: string, size: number, ext: string, sharedAt: number, downloadUrl: string }}
   */
  sharePcFile(filePath) {
    const resolved = path.resolve(String(filePath || ''));
    const stat = fs.statSync(resolved);
    if (!stat.isFile()) {
      throw new Error('Nur reguläre Dateien können geteilt werden.');
    }

    const existing = this.sharedPcFiles.find((f) => f.filePath === resolved);
    if (existing) {
      existing.size = stat.size;
      existing.sharedAt = Date.now();
      this.sharedPcFiles = [existing, ...this.sharedPcFiles.filter((f) => f.id !== existing.id)];
      if (this.running && this.features.fileDrop) {
        this._broadcastSse('pc-files', { files: this._getPublicPcFiles() });
      }
      return {
        id: existing.id,
        name: existing.name,
        size: existing.size,
        ext: existing.ext,
        sharedAt: existing.sharedAt,
        downloadUrl: this.running
          ? `http://${this.ip}:${this.port}/api/download/${existing.id}?token=${encodeURIComponent(this.pairToken)}`
          : '',
      };
    }

    const entry = {
      id: crypto.randomBytes(8).toString('hex'),
      name: path.basename(resolved),
      filePath: resolved,
      size: stat.size,
      ext: path.extname(resolved).toLowerCase(),
      mimeType: getMimeType(resolved),
      sharedAt: Date.now(),
    };

    this.sharedPcFiles.unshift(entry);
    if (this.sharedPcFiles.length > MAX_SHARED_FILES) {
      this.sharedPcFiles.length = MAX_SHARED_FILES;
    }

    this._recordEvent('share', `Datei freigegeben: ${entry.name}`, `${Math.round(entry.size / 1024)} KB`);
    if (this.running && this.features.fileDrop) {
      this._broadcastSse('pc-files', { files: this._getPublicPcFiles() });
    }

    return {
      id: entry.id,
      name: entry.name,
      size: entry.size,
      ext: entry.ext,
      sharedAt: entry.sharedAt,
      downloadUrl: this.running
        ? `http://${this.ip}:${this.port}/api/download/${entry.id}?token=${encodeURIComponent(this.pairToken)}`
        : '',
    };
  }

  /**
   * Removes a shared PC file by ID.
   * @param {string} id
   * @returns {boolean}
   */
  unsharePcFile(id) {
    const before = this.sharedPcFiles.length;
    this.sharedPcFiles = this.sharedPcFiles.filter((f) => f.id !== id);
    const removed = this.sharedPcFiles.length < before;
    if (removed && this.running && this.features.fileDrop) {
      this._broadcastSse('pc-files', { files: this._getPublicPcFiles() });
    }
    return removed;
  }

  /**
   * Returns complete server status for DeskPulse Studio UI.
   */
  getStatus() {
    const devices = Array.from(this.connectedDevices.values()).sort((a, b) => {
      if (a.online !== b.online) return a.online ? -1 : 1;
      return (b.lastSeen || 0) - (a.lastSeen || 0);
    });

    return {
      running: this.running,
      url: this.url,
      qrSvg: this.qrSvg,
      ip: this.ip,
      port: this.port,
      token: this.pairToken,
      connectedDevices: devices,
      recentEvents: this.recentEvents.slice(),
      lastPhoneBattery: this.lastPhoneBattery ? { ...this.lastPhoneBattery } : null,
      features: { ...this.features },
      dropFolder: this.dropFolder,
      sharedFilesCount: this.sharedPcFiles.length,
      apkAvailable: Boolean(resolveApkPath()),
      apkDownloadUrl: this.running ? 'http://' + this.ip + ':' + this.port + '/download/deskpulse-mobile.apk' : '',
    };
  }
}

module.exports = {
  PhoneSyncServer,
  generateQrSvg,
  encodeQrMatrix,
  detectBestLanIp,
  sanitizeFilename,
  DEFAULT_FEATURES,
};
