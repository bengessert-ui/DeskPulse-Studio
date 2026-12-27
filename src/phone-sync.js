'use strict';

const http = require('http');
const dgram = require('dgram');
const os = require('os');
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const { EventEmitter } = require('events');

const DISCOVERY_PORT = 47822;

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
<title>DeskPulse Command Deck – ${safePc}</title>
<style>
  :root{
    --bg:#0b1120;--surface:rgba(15,23,42,.78);--surface-2:rgba(30,41,59,.7);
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
    position:sticky;top:0;z-index:20;display:flex;align-items:center;justify-content:space-between;gap:10px;
    padding:calc(12px + env(safe-area-inset-top,0px)) 14px 12px;
    background:rgba(11,17,32,.84);backdrop-filter:blur(18px);-webkit-backdrop-filter:blur(18px);
    border-bottom:1px solid var(--border);
  }
  .brand{display:flex;align-items:center;gap:10px;min-width:0}
  .brand-icon{width:34px;height:34px;border-radius:10px;background:linear-gradient(135deg,var(--accent),var(--accent-2));color:var(--on-accent);font-weight:800;font-size:14px;display:flex;align-items:center;justify-content:center;flex-shrink:0;box-shadow:0 4px 16px rgba(56,189,248,.28)}
  .brand-title{font-size:14.5px;font-weight:700;line-height:1.15;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .brand-sub{font-size:11px;color:var(--muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .topbar-right{display:flex;align-items:center;gap:7px;flex-shrink:0}
  .native-switch-btn{
    display:none;align-items:center;gap:4px;padding:5px 9px;border-radius:999px;
    border:1px solid rgba(56,189,248,.35);background:rgba(56,189,248,.14);color:var(--accent);
    font-size:11px;font-weight:700;cursor:pointer;flex-shrink:0;white-space:nowrap;
  }
  .native-switch-btn:active{transform:scale(.96)}
  .conn-pill{display:inline-flex;align-items:center;gap:6px;padding:5px 9px;border-radius:999px;font-size:11.5px;font-weight:600;background:rgba(255,255,255,.06);border:1px solid var(--border);flex-shrink:0}
  .dot{width:7px;height:7px;border-radius:50%;background:var(--warn);box-shadow:0 0 8px var(--warn)}
  .conn-pill.ok .dot{background:var(--success);box-shadow:0 0 8px var(--success)}
  .conn-pill.err .dot{background:var(--danger);box-shadow:0 0 8px var(--danger)}

  .container{max-width:620px;margin:0 auto;padding:14px}
  .apk-banner{
    position:relative;margin-bottom:14px;padding:14px 16px;border-radius:var(--radius);
    background:linear-gradient(135deg,rgba(56,189,248,.18),rgba(129,140,248,.15)),var(--surface);
    border:1px solid rgba(56,189,248,.36);box-shadow:0 10px 28px rgba(0,0,0,.32);
  }
  .apk-banner-head{display:flex;align-items:flex-start;justify-content:space-between;gap:10px;margin-bottom:10px}
  .apk-banner-title{font-size:14.5px;font-weight:700;color:var(--text);margin:0 0 3px}
  .apk-banner-sub{font-size:12px;color:var(--muted);line-height:1.4;margin:0}
  .apk-dismiss{
    width:28px;height:28px;border-radius:999px;border:1px solid var(--border);
    background:rgba(255,255,255,.06);color:var(--muted);font-size:17px;line-height:1;
    display:inline-flex;align-items:center;justify-content:center;cursor:pointer;flex-shrink:0;
  }
  .tab-panel{display:none;flex-direction:column;gap:12px;animation:fadeUp .2s ease}
  .tab-panel.active{display:flex}
  @keyframes fadeUp{from{opacity:0;transform:translateY(8px)}to{opacity:1;transform:translateY(0)}}

  .card{
    background:var(--surface);border:1px solid var(--border);border-radius:var(--radius);padding:14px;
    box-shadow:0 10px 30px rgba(0,0,0,.3);
  }
  .card-head{display:flex;align-items:center;justify-content:space-between;gap:10px;margin-bottom:10px}
  .card-title{font-size:14.5px;font-weight:700;display:flex;align-items:center;gap:7px;margin:0}
  .badge{font-size:10.5px;font-weight:700;padding:3px 8px;border-radius:999px;background:rgba(56,189,248,.15);color:var(--accent);border:1px solid rgba(56,189,248,.28)}
  .badge.ok{background:rgba(74,222,128,.15);color:var(--success);border-color:rgba(74,222,128,.32)}
  .muted{color:var(--muted);font-size:12.5px}

  .tel-grid{display:grid;grid-template-columns:repeat(4,1fr);gap:8px}
  .tel-box{padding:10px 8px;border-radius:13px;background:rgba(0,0,0,.3);border:1px solid var(--border);text-align:center}
  .tel-lbl{font-size:10.5px;color:var(--muted);text-transform:uppercase;letter-spacing:.4px}
  .tel-val{font-size:16px;font-weight:800;margin-top:3px;color:var(--text)}
  .tel-sub{font-size:10px;color:var(--accent);margin-top:2px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}

  .now-playing{
    display:flex;align-items:center;justify-content:space-between;gap:10px;
    padding:10px 12px;border-radius:13px;background:rgba(0,0,0,.28);border:1px solid var(--border);margin-bottom:12px;
  }
  .np-meta{min-width:0;flex:1}
  .np-title{font-size:13.5px;font-weight:700;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .np-artist{font-size:11.5px;color:var(--muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;margin-top:2px}

  .media-controls{display:flex;align-items:center;justify-content:center;gap:14px;margin:6px 0 14px}
  .media-btn{
    width:50px;height:50px;border-radius:50%;border:1px solid var(--border);
    background:rgba(255,255,255,.07);color:var(--text);display:flex;align-items:center;justify-content:center;
    cursor:pointer;transition:transform .12s,background .15s;
  }
  .media-btn:active{transform:scale(.92)}
  .media-btn.play{width:64px;height:64px;background:linear-gradient(135deg,var(--accent),var(--accent-2));color:var(--on-accent);border:none;box-shadow:0 8px 22px rgba(56,189,248,.32)}

  .vol-row{display:flex;align-items:center;gap:10px;padding:9px 12px;border-radius:13px;background:rgba(0,0,0,.28);border:1px solid var(--border)}
  input[type="range"]{flex:1;accent-color:var(--accent);height:6px;cursor:pointer}
  .vol-val{min-width:40px;text-align:right;font-size:13px;font-weight:700;color:var(--accent)}

  .deck-grid{display:grid;grid-template-columns:repeat(4,1fr);gap:8px}
  .deck-tile{
    display:flex;flex-direction:column;align-items:center;justify-content:center;gap:6px;
    padding:12px 6px;border-radius:14px;border:1px solid var(--border);background:rgba(255,255,255,.05);
    color:var(--text);font-size:11px;font-weight:600;text-align:center;cursor:pointer;min-height:74px;
    transition:transform .12s,background .15s,border-color .15s;
  }
  .deck-tile:active{transform:scale(.95)}
  .deck-tile.on{background:rgba(56,189,248,.18);border-color:rgba(56,189,248,.55);color:#e0f2fe;box-shadow:0 0 18px rgba(56,189,248,.18)}
  .deck-tile .ico{font-size:20px;line-height:1}

  .chip-row{display:flex;gap:7px;flex-wrap:wrap}
  .chip{
    padding:7px 11px;border-radius:999px;border:1px solid var(--border);
    background:rgba(255,255,255,.06);color:var(--text);font-size:12px;font-weight:600;cursor:pointer;
  }
  .chip:active{transform:scale(.96)}
  .chip.active{background:rgba(56,189,248,.22);border-color:var(--accent);color:var(--accent)}
  .chip.danger{background:rgba(248,113,113,.14);border-color:rgba(248,113,113,.38);color:#fecaca}

  .mixer-row{
    display:flex;flex-direction:column;gap:6px;padding:9px 11px;border-radius:12px;
    background:rgba(0,0,0,.24);border:1px solid rgba(255,255,255,.08);margin-bottom:7px;
  }
  .mixer-top{display:flex;align-items:center;justify-content:space-between;gap:8px;font-size:12.5px;font-weight:600}

  .screen-preview-box{
    position:relative;border-radius:13px;overflow:hidden;background:#020617;border:1px solid var(--border);
    aspect-ratio:16/9;display:flex;align-items:center;justify-content:center;margin-bottom:10px;
  }
  .screen-preview-box img{width:100%;height:100%;object-fit:contain;display:block}
  .touchpad{
    position:relative;width:100%;height:210px;border-radius:16px;
    background:linear-gradient(145deg,rgba(15,23,42,.92),rgba(30,41,59,.78));
    border:1.5px solid rgba(56,189,248,.34);touch-action:none;user-select:none;
    display:flex;flex-direction:column;align-items:center;justify-content:center;gap:6px;
    box-shadow:inset 0 0 36px rgba(56,189,248,.08);
  }
  .touchpad.active{border-color:var(--accent);box-shadow:inset 0 0 42px rgba(56,189,248,.2)}
  .tp-hint{font-size:12.5px;color:var(--muted);pointer-events:none;text-align:center;padding:0 16px}
  .key-grid{display:grid;grid-template-columns:repeat(4,1fr);gap:7px;margin-top:10px}
  .key-btn{
    padding:10px 6px;border-radius:11px;border:1px solid var(--border);background:rgba(255,255,255,.07);
    color:var(--text);font-size:12px;font-weight:700;cursor:pointer;text-align:center;
  }
  .key-btn:active{transform:scale(.95);background:rgba(56,189,248,.2)}

  .app-grid{display:grid;grid-template-columns:repeat(2,1fr);gap:8px}
  .app-tile{
    display:flex;align-items:center;gap:9px;padding:11px 12px;border-radius:13px;
    border:1px solid var(--border);background:rgba(255,255,255,.055);color:var(--text);
    font-size:13px;font-weight:600;cursor:pointer;text-align:left;min-width:0;
  }
  .app-tile:active{transform:scale(.97);background:rgba(56,189,248,.16)}
  .app-tile span{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}

  .clip-box{
    background:rgba(0,0,0,.32);border:1px solid var(--border);border-radius:12px;padding:11px;
    min-height:66px;max-height:160px;overflow:auto;font-size:13px;line-height:1.45;
    white-space:pre-wrap;word-break:break-word;color:var(--text);margin-bottom:10px;
  }
  .clip-box.empty{color:var(--muted);font-style:italic}

  textarea,input[type="text"]{
    width:100%;background:rgba(0,0,0,.32);border:1px solid var(--border);border-radius:12px;
    color:var(--text);padding:11px 12px;font:inherit;font-size:14px;outline:none;resize:vertical;
  }
  textarea:focus,input[type="text"]:focus{border-color:var(--accent);box-shadow:0 0 0 3px rgba(56,189,248,.18)}

  .btn-row{display:flex;gap:8px;flex-wrap:wrap;margin-top:10px}
  .btn{
    flex:1;min-height:42px;display:inline-flex;align-items:center;justify-content:center;gap:7px;
    padding:9px 12px;border-radius:12px;border:1px solid var(--border);
    background:rgba(255,255,255,.07);color:var(--text);font-size:13.5px;font-weight:600;
    cursor:pointer;transition:transform .12s,background .15s;text-decoration:none;
  }
  .btn:active{transform:scale(.97)}
  .btn.primary{background:linear-gradient(135deg,var(--accent),#0ea5e9);color:var(--on-accent);border-color:transparent;box-shadow:0 6px 18px rgba(56,189,248,.24)}
  .btn.subtle{background:rgba(255,255,255,.05);color:var(--text)}
  .btn.danger{background:rgba(248,113,113,.15);border-color:rgba(248,113,113,.38);color:#fecaca}
  .btn.sm{min-height:34px;padding:6px 10px;font-size:12px}

  .drop-zone{
    border:1.5px dashed rgba(56,189,248,.42);border-radius:14px;padding:18px 12px;text-align:center;
    background:rgba(56,189,248,.05);
  }
  .progress-wrap{margin-top:10px;display:none}
  .progress-wrap.show{display:block}
  .progress-bar{height:8px;border-radius:999px;background:rgba(255,255,255,.1);overflow:hidden;margin-top:5px}
  .progress-fill{height:100%;width:0%;background:linear-gradient(90deg,var(--accent),var(--accent-2));transition:width .12s linear}

  .file-list{display:flex;flex-direction:column;gap:7px}
  .file-item{
    display:flex;align-items:center;justify-content:space-between;gap:8px;
    padding:9px 11px;border-radius:12px;background:rgba(255,255,255,.045);border:1px solid rgba(255,255,255,.08);
  }
  .file-meta{min-width:0;flex:1}
  .file-name{font-size:13px;font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .file-sub{font-size:11px;color:var(--muted);margin-top:2px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .btn-mini{
    padding:7px 10px;border-radius:9px;border:1px solid rgba(56,189,248,.35);
    background:rgba(56,189,248,.14);color:var(--accent);font-size:12px;font-weight:700;
    text-decoration:none;flex-shrink:0;cursor:pointer;
  }
  .btn-mini.danger{border-color:rgba(248,113,113,.4);background:rgba(248,113,113,.15);color:#fecaca}

  .toggle-row{
    display:flex;align-items:center;justify-content:space-between;gap:10px;
    padding:10px 12px;border-radius:12px;background:rgba(0,0,0,.24);border:1px solid var(--border);margin-bottom:8px;
  }
  .ai-log{
    max-height:200px;overflow:auto;display:flex;flex-direction:column;gap:8px;margin-bottom:10px;
  }
  .ai-msg{padding:9px 11px;border-radius:12px;font-size:13px;line-height:1.45;white-space:pre-wrap}
  .ai-msg.user{background:rgba(56,189,248,.16);border:1px solid rgba(56,189,248,.3);align-self:flex-end;max-width:88%}
  .ai-msg.bot{background:rgba(255,255,255,.06);border:1px solid var(--border);align-self:flex-start;max-width:95%}

  .stat-grid{display:grid;grid-template-columns:1fr 1fr;gap:8px;margin-bottom:10px}
  .stat-box{padding:10px;border-radius:12px;background:rgba(0,0,0,.26);border:1px solid var(--border)}
  .stat-label{font-size:11px;color:var(--muted);margin-bottom:3px}
  .stat-value{font-size:17px;font-weight:700}

  .bottom-nav{
    position:fixed;left:0;right:0;bottom:0;z-index:25;
    display:grid;grid-template-columns:repeat(5,1fr);gap:2px;
    padding:7px 6px calc(7px + env(safe-area-inset-bottom,0px));
    background:rgba(11,17,32,.9);backdrop-filter:blur(22px);-webkit-backdrop-filter:blur(22px);
    border-top:1px solid var(--border);
  }
  .nav-btn{
    display:flex;flex-direction:column;align-items:center;justify-content:center;gap:3px;
    padding:6px 2px;border-radius:11px;border:0;background:transparent;color:var(--muted);
    font-size:10.5px;font-weight:600;cursor:pointer;
  }
  .nav-btn.active{color:var(--accent);background:rgba(56,189,248,.13)}

  .toast{
    position:fixed;left:50%;bottom:calc(84px + env(safe-area-inset-bottom,0px));transform:translate(-50%,16px);
    z-index:50;padding:9px 15px;border-radius:999px;font-size:12.5px;font-weight:600;
    background:rgba(15,23,42,.96);border:1px solid rgba(56,189,248,.42);color:var(--text);
    box-shadow:0 12px 32px rgba(0,0,0,.5);opacity:0;pointer-events:none;transition:opacity .2s,transform .2s;
    max-width:92vw;text-align:center;
  }
  .toast.show{opacity:1;transform:translate(-50%,0)}
  .toast.err{border-color:rgba(248,113,113,.55);color:#fecaca}

  .ring-overlay{
    position:fixed;inset:0;z-index:100;display:none;align-items:center;justify-content:center;padding:24px;
    background:rgba(11,17,32,.92);
  }
  .ring-overlay.show{display:flex}
  .ring-card{
    width:100%;max-width:340px;text-align:center;padding:28px 20px;border-radius:24px;
    background:linear-gradient(160deg,rgba(56,189,248,.22),rgba(15,23,42,.95));
    border:1px solid rgba(56,189,248,.5);box-shadow:0 0 50px rgba(56,189,248,.35);
    animation:pulseRing 1.1s infinite;
  }
  @keyframes pulseRing{0%,100%{transform:scale(1)}50%{transform:scale(1.03)}}
  .ring-icon{width:68px;height:68px;margin:0 auto 14px;border-radius:50%;background:var(--accent);color:var(--on-accent);display:flex;align-items:center;justify-content:center}

  /* v2.4 Monect + AnyDesk Remote, Macro Pad, Task-Manager & File Explorer */
  .seg-tabs{display:grid;grid-template-columns:repeat(5,1fr);gap:5px;padding:4px;border-radius:13px;background:rgba(0,0,0,.32);border:1px solid var(--border);margin-bottom:12px}
  .seg-tab{padding:8px 3px;border-radius:9px;border:0;background:transparent;color:var(--muted);font-size:11px;font-weight:700;cursor:pointer;text-align:center;line-height:1.25;transition:background .15s,color .15s}
  .seg-tab.active{background:rgba(56,189,248,.22);color:var(--accent);box-shadow:inset 0 0 0 1px rgba(56,189,248,.42)}
  .macro-pane{display:none;flex-direction:column;gap:9px}
  .macro-pane.active{display:flex}
  .macro-sec-lbl{font-size:11px;font-weight:700;text-transform:uppercase;letter-spacing:.45px;color:var(--muted);margin:2px 0 -3px}
  .pres-big-grid{display:grid;grid-template-columns:1fr 1fr;gap:10px}
  .pres-big-btn{min-height:86px;border-radius:16px;border:1px solid rgba(56,189,248,.4);background:linear-gradient(145deg,rgba(56,189,248,.22),rgba(129,140,248,.16));color:var(--text);font-size:17px;font-weight:800;cursor:pointer;display:flex;align-items:center;justify-content:center;gap:8px}
  .pres-big-btn:active{transform:scale(.96);background:rgba(56,189,248,.34)}
  .pres-timer-row{display:flex;align-items:center;justify-content:space-between;gap:8px;padding:9px 12px;border-radius:12px;background:rgba(0,0,0,.28);border:1px solid var(--border)}
  .pres-timer-val{font-family:ui-monospace,SFMono-Regular,Consolas,monospace;font-size:20px;font-weight:800;color:var(--accent)}
  .numpad-grid{display:grid;grid-template-columns:repeat(4,1fr);gap:7px}
  .num-btn{min-height:46px;border-radius:12px;border:1px solid var(--border);background:rgba(255,255,255,.075);color:var(--text);font-size:15px;font-weight:800;cursor:pointer;display:flex;align-items:center;justify-content:center}
  .num-btn:active{transform:scale(.94);background:rgba(56,189,248,.24)}
  .num-btn.op{background:rgba(56,189,248,.13);border-color:rgba(56,189,248,.3);color:#bae6fd;font-size:13.5px}
  .num-btn.accent{background:linear-gradient(135deg,var(--accent),#0ea5e9);color:var(--on-accent);border-color:transparent}
  .num-btn.span2{grid-column:span 2}
  .key-grid-3{display:grid;grid-template-columns:repeat(3,1fr);gap:7px}
  .key-grid-5{display:grid;grid-template-columns:repeat(5,1fr);gap:6px}

  /* AnyDesk Fullscreen Landscape Remote Desktop Overlay */
  .rd-overlay{position:fixed;inset:0;z-index:90;background:#000;display:none;overflow:hidden;touch-action:none;user-select:none}
  .rd-overlay.show{display:block}
  .rd-stage{position:absolute;inset:0;display:flex;align-items:center;justify-content:center;overflow:hidden;touch-action:none}
  .rd-img{width:100%;height:100%;object-fit:contain;display:block;transform-origin:center center;will-change:transform;pointer-events:none}
  .rd-tap-dot{position:fixed;width:26px;height:26px;border-radius:50%;border:2px solid #38bdf8;background:rgba(56,189,248,.38);transform:translate(-50%,-50%) scale(.4);opacity:0;pointer-events:none;z-index:93;transition:transform .22s ease,opacity .22s ease}
  .rd-hud-wrap{position:fixed;top:calc(8px + env(safe-area-inset-top,0px));left:8px;right:8px;z-index:92;display:flex;flex-direction:column;align-items:center;gap:6px;pointer-events:none}
  .rd-hud-toggle{pointer-events:auto;padding:5px 12px;border-radius:999px;border:1px solid rgba(56,189,248,.48);background:rgba(2,6,23,.78);backdrop-filter:blur(12px);color:#e0f2fe;font-size:11.5px;font-weight:700;cursor:pointer;box-shadow:0 6px 20px rgba(0,0,0,.5)}
  .rd-hud-bar{pointer-events:auto;display:flex;align-items:center;gap:5px;flex-wrap:wrap;justify-content:center;max-width:100%;padding:7px 9px;border-radius:14px;background:rgba(2,6,23,.84);backdrop-filter:blur(16px);border:1px solid rgba(255,255,255,.16);box-shadow:0 12px 34px rgba(0,0,0,.65)}
  .rd-hud-bar.collapsed{display:none}
  .rd-hbtn{padding:6px 9px;border-radius:9px;border:1px solid rgba(255,255,255,.15);background:rgba(255,255,255,.08);color:#f8fafc;font-size:11.5px;font-weight:700;cursor:pointer;white-space:nowrap}
  .rd-hbtn:active{transform:scale(.94);background:rgba(56,189,248,.25)}
  .rd-hbtn.active{background:rgba(56,189,248,.26);border-color:#38bdf8;color:#e0f2fe}
  .rd-hbtn.danger{background:rgba(248,113,113,.22);border-color:rgba(248,113,113,.5);color:#fecaca}
  .rd-kb-bar{pointer-events:auto;display:none;align-items:center;gap:6px;width:min(520px,96vw);padding:7px 8px;border-radius:13px;background:rgba(2,6,23,.92);border:1px solid rgba(56,189,248,.42);box-shadow:0 10px 28px rgba(0,0,0,.7)}
  .rd-kb-bar.show{display:flex}
  .rd-kb-bar input{flex:1;padding:8px 10px;font-size:13.5px;border-radius:9px}

  /* Task Manager & File Explorer */
  .task-badges{display:flex;gap:5px;align-items:center;flex-wrap:wrap;margin-top:3px}
  .t-pill{font-size:10.5px;font-weight:700;padding:2px 6px;border-radius:6px;background:rgba(56,189,248,.14);color:#bae6fd;border:1px solid rgba(56,189,248,.25)}
  .t-pill.ram{background:rgba(129,140,248,.16);color:#c7d2fe;border-color:rgba(129,140,248,.28)}
  .t-pill.hot{background:rgba(251,191,36,.18);color:#fde68a;border-color:rgba(251,191,36,.38)}
  .btn-mini:disabled{opacity:.42;cursor:not-allowed}
  .fs-toolbar{display:flex;align-items:center;gap:7px;margin:8px 0}
  .fs-crumbs{flex:1;min-width:0;display:flex;align-items:center;gap:4px;overflow-x:auto;padding:6px 9px;border-radius:10px;background:rgba(0,0,0,.3);border:1px solid var(--border);font-size:12px;white-space:nowrap}
  .fs-crumb{border:0;background:transparent;color:#bae6fd;font:inherit;font-weight:600;padding:2px 4px;border-radius:6px;cursor:pointer;flex-shrink:0}
  .fs-crumb:active{background:rgba(56,189,248,.2)}
  .fs-sep{color:var(--muted);font-size:11px}
  .fs-row-dir{cursor:pointer}
  .fs-row-dir:active{background:rgba(56,189,248,.14)}
  .fs-actions{display:flex;gap:5px;flex-shrink:0;align-items:center}

  /* Image Lightbox */
  .img-lightbox{position:fixed;inset:0;z-index:95;background:rgba(2,6,23,.94);backdrop-filter:blur(12px);display:none;flex-direction:column;align-items:center;justify-content:center;padding:16px;gap:12px}
  .img-lightbox.show{display:flex}
  .img-lb-top{width:100%;max-width:680px;display:flex;align-items:center;justify-content:space-between;gap:10px}
  .img-lb-name{font-size:13.5px;font-weight:700;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;flex:1}
  .img-lb-img{max-width:100%;max-height:78dvh;object-fit:contain;border-radius:12px;border:1px solid var(--border);background:#020617}
</style>
</head>
<body>
  <header class="topbar">
    <div class="brand">
      <div class="brand-icon">DP</div>
      <div style="min-width:0">
        <div class="brand-title">DeskPulse Deck</div>
        <div class="brand-sub" id="pcNameLabel">${safePc}</div>
      </div>
    </div>
    <div class="topbar-right">
      <button class="native-switch-btn" id="btnSwitchPc" type="button">📱 PC</button>
      <div class="conn-pill" id="connPill"><span class="dot"></span><span id="connText">Verbindet…</span></div>
    </div>
  </header>

  <main class="container">
    <div class="apk-banner" id="apkBanner">
      <div class="apk-banner-head">
        <div>
          <div class="apk-banner-title">DeskPulse Android-App v2.4 (.apk)</div>
          <p class="apk-banner-sub">AnyDesk Multi-Monitor Vollbild, Monect Macro-Pads, PC Datei-Explorer, Task-Manager &amp; Share-Drop.</p>
        </div>
        <button class="apk-dismiss" id="btnDismissApkBanner" type="button" aria-label="Banner schließen">&times;</button>
      </div>
      <div class="btn-row" style="margin-top:0">
        <a class="btn primary" href="/download/deskpulse-mobile.apk" download="DeskPulse-Mobile.apk">📲 APK herunterladen</a>
        <a class="btn subtle" id="openInAppLink" href="#">⚡ In App öffnen</a>
      </div>
    </div>

    <!-- TAB 1: COMMAND DECK (TELEMETRY, MEDIA, AUDIO MIXER, STREAM-DECK, POWER) -->
    <section class="tab-panel active" id="tab-deck">
      <div class="card">
        <div class="card-head">
          <h2 class="card-title">📊 Live PC-Telemetrie</h2>
          <span class="badge ok" id="telStatusBadge">Live</span>
        </div>
        <div class="tel-grid">
          <div class="tel-box"><div class="tel-lbl">CPU</div><div class="tel-val" id="telCpu">–%</div><div class="tel-sub" id="telCpuSub">Last</div></div>
          <div class="tel-box"><div class="tel-lbl">GPU</div><div class="tel-val" id="telGpu">–%</div><div class="tel-sub" id="telGpuTemp">–°C</div></div>
          <div class="tel-box"><div class="tel-lbl">RAM</div><div class="tel-val" id="telRam">–%</div><div class="tel-sub" id="telRamSub">– GB</div></div>
          <div class="tel-box"><div class="tel-lbl">Netz</div><div class="tel-val" id="telNet">–</div><div class="tel-sub">Mbps</div></div>
        </div>
      </div>

      <div class="card" id="remoteMediaCard">
        <div class="card-head">
          <h2 class="card-title">🎵 Medien &amp; Master-Audio</h2>
          <span class="badge" id="npBadge">Bereit</span>
        </div>
        <div class="now-playing">
          <div class="np-meta">
            <div class="np-title" id="npTitle">Keine aktive Medienwiedergabe</div>
            <div class="np-artist" id="npArtist">Spotify, YouTube oder Browser-Audio</div>
          </div>
        </div>
        <div class="media-controls">
          <button class="media-btn" data-media="prev" aria-label="Zurück"><svg width="22" height="22" viewBox="0 0 24 24" fill="currentColor"><path d="M6 6h2v12H6zm3.5 6l8.5 6V6z"/></svg></button>
          <button class="media-btn play" data-media="play-pause" aria-label="Play/Pause"><svg width="26" height="26" viewBox="0 0 24 24" fill="currentColor"><path d="M6 5l9 7-9 7V5zm10 0h2v14h-2z"/></svg></button>
          <button class="media-btn" data-media="next" aria-label="Weiter"><svg width="22" height="22" viewBox="0 0 24 24" fill="currentColor"><path d="M6 18l8.5-6L6 6v12zM16 6v12h2V6h-2z"/></svg></button>
        </div>
        <div class="vol-row">
          <button class="media-btn" data-media="mute" aria-label="Stumm" style="width:38px;height:38px;flex-shrink:0"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M11 5L6 9H2v6h4l5 4V5z"/><line x1="23" y1="9" x2="17" y2="15"/><line x1="17" y1="9" x2="23" y2="15"/></svg></button>
          <input type="range" id="volSlider" min="0" max="100" value="50">
          <span class="vol-val" id="volValue">50%</span>
        </div>
      </div>

      <div class="card" id="remoteDeckCard">
        <div class="card-head">
          <h2 class="card-title">⚡ DeskPulse Stream-Deck</h2>
          <span class="badge">1-Tap</span>
        </div>
        <div class="deck-grid">
          <button class="deck-tile" data-dp-toggle="clean" id="dt-clean"><span class="ico">🧹</span><span>Clean Mode</span></button>
          <button class="deck-tile" data-dp-toggle="gaming" id="dt-gaming"><span class="ico">🎮</span><span>Gaming</span></button>
          <button class="deck-tile" data-dp-toggle="wallpaper" id="dt-wallpaper"><span class="ico">🌌</span><span>Wallpaper</span></button>
          <button class="deck-tile" data-dp-toggle="visualizer" id="dt-visualizer"><span class="ico">🎵</span><span>Visualizer</span></button>
          <button class="deck-tile" data-dp-toggle="snap"><span class="ico">📐</span><span>Snap-Zonen</span></button>
          <button class="deck-tile" data-dp-toggle="shelf"><span class="ico">📂</span><span>Shelf</span></button>
          <button class="deck-tile" data-dp-toggle="screenshot"><span class="ico">📸</span><span>Screenshot</span></button>
          <button class="deck-tile" data-power="lock"><span class="ico">🔒</span><span>Sperren</span></button>
        </div>
      </div>

      <div class="card" id="remoteThemeCard">
        <div class="card-head">
          <h2 class="card-title">🎨 Themes &amp; Live-Wallpaper</h2>
          <button class="btn subtle sm" id="btnRefreshThemes" style="flex:0">Laden</button>
        </div>
        <div class="muted" style="font-size:11.5px;margin-bottom:6px">Desktop-Theme</div>
        <div class="chip-row" id="mobileThemeChips" style="margin-bottom:10px">
          <span class="muted">Tippe „Laden“ für Designs &amp; Wallpaper.</span>
        </div>
        <div class="muted" style="font-size:11.5px;margin-bottom:6px">Live-Wallpaper</div>
        <div class="chip-row" id="mobileWpChips"></div>
      </div>

      <div class="card" id="remoteMixerCard">
        <div class="card-head">
          <h2 class="card-title">🎛️ Audio-Geräte &amp; App-Mixer</h2>
          <button class="btn subtle sm" id="btnRefreshMixer" style="flex:0">Laden</button>
        </div>
        <div class="chip-row" id="audioDeviceChips" style="margin-bottom:10px">
          <span class="muted">Tippe „Laden“ für alle Ausgabegeräte &amp; App-Regler.</span>
        </div>
        <div id="audioSessionList"></div>
      </div>

      <div class="card" id="remotePowerCard">
        <div class="card-head">
          <h2 class="card-title">🌙 PC Power &amp; Sleep-Timer</h2>
          <span class="badge" id="sleepTimerBadge">Aus</span>
        </div>
        <div class="chip-row" style="margin-bottom:10px">
          <button class="chip" data-sleep-min="15">⏱️ 15 Min</button>
          <button class="chip" data-sleep-min="30">⏱️ 30 Min</button>
          <button class="chip" data-sleep-min="60">⏱️ 60 Min</button>
          <button class="chip" data-sleep-min="120">⏱️ 2 Std</button>
          <button class="chip danger" data-sleep-min="0">✕ Timer aus</button>
        </div>
        <div class="btn-row" style="margin-top:0">
          <button class="btn subtle sm" data-power-confirm="sleep">💤 Standby</button>
          <button class="btn subtle sm" data-power-confirm="restart">🔄 Neustart</button>
          <button class="btn danger sm" data-power-confirm="shutdown">⏻ Aus</button>
        </div>
      </div>
    </section>

    <!-- TAB 2: MULTI-MONITOR REMOTE DESKTOP, TOUCHPAD, MONECT MACRO PADS & KEYBOARD -->
    <section class="tab-panel" id="tab-mouse">
      <div class="card" id="mouseCard">
        <div class="card-head" style="flex-wrap:wrap">
          <h2 class="card-title">🖥️ Live Remote Desktop</h2>
          <div style="display:flex;gap:5px;flex-wrap:wrap">
            <button class="btn subtle sm" id="btnScreenLive" style="flex:0">▶ Live Stream</button>
            <button class="btn subtle sm" id="btnScreenSnap" style="flex:0">📷 Foto</button>
            <button class="chip" id="btnScreenQuality" type="button" style="padding:5px 9px;font-size:11.5px">SD</button>
            <button class="btn primary sm" id="btnScreenFullscreen" style="flex:0">⛶ Vollbild</button>
          </div>
        </div>
        <div class="chip-row" id="monitorChips" style="margin-bottom:9px"></div>
        <div class="screen-preview-box" id="screenPreviewWrap" style="display:none;cursor:crosshair;touch-action:none">
          <img id="screenPreviewImg" alt="PC Bildschirmvorschau" style="cursor:crosshair;pointer-events:none">
          <div id="screenModeBadge" style="position:absolute;right:8px;top:8px;padding:3px 8px;border-radius:999px;background:rgba(2,6,23,.78);border:1px solid rgba(56,189,248,.4);font-size:10.5px;font-weight:700;color:#bae6fd;pointer-events:none">Foto</div>
          <div id="screenTapHint" style="position:absolute;left:8px;bottom:8px;padding:3px 8px;border-radius:999px;background:rgba(2,6,23,.78);border:1px solid rgba(56,189,248,.4);font-size:10.5px;color:#bae6fd;pointer-events:none">👆 Tippen=Links · 2×=Doppel · Halten=Rechts</div>
          <div id="screenTapDot" style="position:absolute;width:22px;height:22px;border-radius:50%;border:2px solid #38bdf8;background:rgba(56,189,248,.35);transform:translate(-50%,-50%) scale(.4);opacity:0;pointer-events:none;transition:transform .24s ease,opacity .24s ease"></div>
        </div>
        <div class="touchpad" id="touchpad">
          <div style="font-size:26px;opacity:.55;pointer-events:none">🖱️</div>
          <div class="tp-hint">1 Finger: Bewegen / Tippen = Linksklick<br>2 Finger: Tippen = Rechtsklick · Ziehen = Scrollen</div>
        </div>
        <div class="btn-row">
          <button class="btn subtle sm" data-click="left">Links</button>
          <button class="btn subtle sm" data-click="double">Doppel</button>
          <button class="btn subtle sm" data-click="right">Rechts</button>
          <button class="btn subtle sm" data-scroll="360">▲</button>
          <button class="btn subtle sm" data-scroll="-360">▼</button>
        </div>
        <div class="vol-row" style="margin-top:10px">
          <span class="muted" style="font-size:11.5px;white-space:nowrap">Tempo</span>
          <input type="range" id="tpSens" min="8" max="32" value="17">
          <span class="vol-val" id="tpSensVal">1.7×</span>
        </div>
      </div>

      <div class="card" id="macroPadCard">
        <div class="card-head">
          <h2 class="card-title">🎮 Monect Macro-Pad</h2>
          <span class="badge" id="macroModeBadge">Medien</span>
        </div>
        <div class="seg-tabs" id="macroSegTabs">
          <button class="seg-tab active" data-macro-tab="media" type="button">🎬<br>Medien</button>
          <button class="seg-tab" data-macro-tab="pres" type="button">📊<br>Präsi</button>
          <button class="seg-tab" data-macro-tab="browser" type="button">🌐<br>Browser</button>
          <button class="seg-tab" data-macro-tab="numpad" type="button">🔢<br>Numpad</button>
          <button class="seg-tab" data-macro-tab="desktops" type="button">🖥️<br>Desktops</button>
        </div>

        <!-- Macro 1: Medien -->
        <div class="macro-pane active" id="macro-media">
          <div class="key-grid-3">
            <button class="key-btn" data-media="prev">⏮ Zurück</button>
            <button class="key-btn" data-media="play-pause" style="background:rgba(56,189,248,.22);border-color:rgba(56,189,248,.45);color:#e0f2fe">⏯ Play/Pause</button>
            <button class="key-btn" data-media="next">⏭ Weiter</button>
            <button class="key-btn" data-key="left">⏪ -10s</button>
            <button class="key-btn" data-key="volmute">🔇 Stumm</button>
            <button class="key-btn" data-key="right">+10s ⏩</button>
            <button class="key-btn" data-key="voldown">🔉 Vol −</button>
            <button class="key-btn" data-key="f">⛶ Vollbild (F)</button>
            <button class="key-btn" data-key="volup">🔊 Vol +</button>
          </div>
          <div class="btn-row" style="margin-top:0">
            <button class="btn subtle sm" data-key="c">💬 Untertitel (C)</button>
            <button class="btn subtle sm" data-key="space">␣ Pause (Space)</button>
          </div>
        </div>

        <!-- Macro 2: Präsentation -->
        <div class="macro-pane" id="macro-pres">
          <div class="key-grid-5">
            <button class="key-btn" data-key="f5" style="color:#bae6fd">▶ F5</button>
            <button class="key-btn" data-key="shift+f5">Ab Folie</button>
            <button class="key-btn" data-key="b">⬛ B</button>
            <button class="key-btn" data-key="w">⬜ W</button>
            <button class="key-btn" data-key="esc" style="color:#fecaca">Esc</button>
          </div>
          <div class="pres-big-grid">
            <button class="pres-big-btn" data-key="left">◀ Zurück</button>
            <button class="pres-big-btn" data-key="right">Weiter ▶</button>
          </div>
          <div class="pres-timer-row">
            <div>
              <div class="muted" style="font-size:10.5px">Präsi-Timer</div>
              <div class="pres-timer-val" id="presTimerVal">00:00</div>
            </div>
            <div style="display:flex;gap:6px">
              <button class="chip active" id="btnPresTimerToggle" type="button">▶ Start</button>
              <button class="chip" id="btnPresTimerReset" type="button">↺ Reset</button>
            </div>
          </div>
          <div class="toggle-row" id="presVolKeyRow" style="margin-bottom:0">
            <div>
              <div style="font-size:12.5px;font-weight:700">🔊 Lautstärketasten = Folien</div>
              <div class="muted" style="font-size:11px">Lauter → Weiter · Leiser → Zurück</div>
            </div>
            <button class="chip" id="btnPresVolKeys" type="button">Aus</button>
          </div>
        </div>

        <!-- Macro 3: Browser -->
        <div class="macro-pane" id="macro-browser">
          <div style="display:flex;gap:7px">
            <input type="text" id="browserUrlInput" placeholder="https://youtube.com oder URL eingeben…" autocomplete="off" inputmode="url">
            <button class="btn primary sm" id="btnOpenBrowserUrl" style="flex:0 0 auto;min-width:78px">Öffnen</button>
          </div>
          <div class="key-grid">
            <button class="key-btn" data-key="browserback">◀ Zurück</button>
            <button class="key-btn" data-key="browserforward">Vor ▶</button>
            <button class="key-btn" data-key="ctrl+r">↻ Reload</button>
            <button class="key-btn" data-key="ctrl+f">🔍 Suche</button>
            <button class="key-btn" data-key="ctrl+t">➕ Tab</button>
            <button class="key-btn" data-key="ctrl+w" style="color:#fecaca">✕ Tab zu</button>
            <button class="key-btn" data-key="ctrl+shift+t">↩ Öffnen</button>
            <button class="key-btn" data-key="f11">⛶ F11</button>
            <button class="key-btn" data-key="ctrl+shift+tab">⇤ Tab −</button>
            <button class="key-btn" data-key="ctrl+tab">Tab + ⇥</button>
            <button class="key-btn" data-key="ctrl+minus">➖ Zoom</button>
            <button class="key-btn" data-key="ctrl+plus">➕ Zoom</button>
          </div>
          <div class="btn-row" style="margin-top:0">
            <button class="btn subtle sm" data-key="ctrl+0">Zoom 100%</button>
            <button class="btn subtle sm" data-key="ctrl+l">Adressleiste</button>
          </div>
        </div>

        <!-- Macro 4: Numpad -->
        <div class="macro-pane" id="macro-numpad">
          <div class="numpad-grid">
            <button class="num-btn op" data-key="numlock">Num</button>
            <button class="num-btn op" data-key="numdiv">/</button>
            <button class="num-btn op" data-key="nummul">*</button>
            <button class="num-btn op" data-key="backspace">⌫</button>
            <button class="num-btn" data-key="num7">7</button>
            <button class="num-btn" data-key="num8">8</button>
            <button class="num-btn" data-key="num9">9</button>
            <button class="num-btn op" data-key="numsub">−</button>
            <button class="num-btn" data-key="num4">4</button>
            <button class="num-btn" data-key="num5">5</button>
            <button class="num-btn" data-key="num6">6</button>
            <button class="num-btn op" data-key="numadd">+</button>
            <button class="num-btn" data-key="num1">1</button>
            <button class="num-btn" data-key="num2">2</button>
            <button class="num-btn" data-key="num3">3</button>
            <button class="num-btn op" data-key="del" style="color:#fecaca">Del</button>
            <button class="num-btn span2" data-key="num0">0</button>
            <button class="num-btn" data-key="numdec">.</button>
            <button class="num-btn accent" data-key="enter">↵</button>
          </div>
          <div class="macro-sec-lbl">Pfeile &amp; Navigation</div>
          <div class="key-grid">
            <button class="key-btn" data-key="home">Home</button>
            <button class="key-btn" data-key="up">▲</button>
            <button class="key-btn" data-key="pgup">PgUp</button>
            <button class="key-btn" data-key="end">End</button>
            <button class="key-btn" data-key="left">◀</button>
            <button class="key-btn" data-key="down">▼</button>
            <button class="key-btn" data-key="right">▶</button>
            <button class="key-btn" data-key="pgdn">PgDn</button>
          </div>
        </div>

        <!-- Macro 5: Virtuelle Desktops, Snap & System -->
        <div class="macro-pane" id="macro-desktops">
          <div class="macro-sec-lbl">Virtuelle Desktops</div>
          <div class="key-grid-5">
            <button class="key-btn" data-key="win+tab">Übers.</button>
            <button class="key-btn" data-key="ctrl+win+left">◀ Desk</button>
            <button class="key-btn" data-key="ctrl+win+right">Desk ▶</button>
            <button class="key-btn" data-key="ctrl+win+d">➕ Neu</button>
            <button class="key-btn" data-key="ctrl+win+f4" style="color:#fecaca">✕ Zu</button>
          </div>
          <div class="macro-sec-lbl">Fenster-Snap</div>
          <div class="key-grid-5">
            <button class="key-btn" data-key="win+left">◧ Links</button>
            <button class="key-btn" data-key="win+right">◨ Rechts</button>
            <button class="key-btn" data-key="win+up">⬆ Max</button>
            <button class="key-btn" data-key="win+down">⬇ Min</button>
            <button class="key-btn" data-key="win+d">Desktop</button>
          </div>
          <div class="macro-sec-lbl">Windows System</div>
          <div class="key-grid-5">
            <button class="key-btn" data-key="ctrl+shift+esc">Tasks</button>
            <button class="key-btn" data-key="win+shift+s">Snip</button>
            <button class="key-btn" data-key="win+v">Clip</button>
            <button class="key-btn" data-key="win+e">Explorer</button>
            <button class="key-btn" data-key="win+p">Display</button>
          </div>
        </div>
      </div>

      <div class="card" id="keyboardCard">
        <div class="card-head">
          <h2 class="card-title">⌨️ Funk-Tastatur &amp; Hotkeys</h2>
        </div>
        <div style="display:flex;gap:8px">
          <input type="text" id="kbTextInput" placeholder="Text direkt am PC tippen…" autocomplete="off">
          <button class="btn primary" id="btnKbSend" style="flex:0 0 auto;min-width:86px">Tippen</button>
        </div>
        <div class="key-grid">
          <button class="key-btn" data-key="enter">↵ Enter</button>
          <button class="key-btn" data-key="backspace">⌫ Back</button>
          <button class="key-btn" data-key="space">␣ Space</button>
          <button class="key-btn" data-key="esc">Esc</button>
          <button class="key-btn" data-key="alt+tab">Alt+Tab</button>
          <button class="key-btn" data-key="win+d">Win+D</button>
          <button class="key-btn" data-key="f11">F11 Voll</button>
          <button class="key-btn" data-key="alt+f4" style="color:#fecaca">Alt+F4</button>
          <button class="key-btn" data-key="ctrl+c">Strg+C</button>
          <button class="key-btn" data-key="ctrl+v">Strg+V</button>
          <button class="key-btn" data-key="ctrl+z">Strg+Z</button>
          <button class="key-btn" data-key="tab">Tab ⇥</button>
        </div>
      </div>
    </section>

    <!-- TAB 3: PC APP LAUNCHER, WINDOW MANAGER & REMOTE TASK-MANAGER -->
    <section class="tab-panel" id="tab-apps">
      <div class="card" id="appsPinnedCard">
        <div class="card-head">
          <h2 class="card-title">🚀 PC-Apps starten</h2>
          <button class="btn subtle sm" id="btnRefreshApps" style="flex:0">Aktualisieren</button>
        </div>
        <div class="app-grid" id="pinnedAppsGrid">
          <div class="muted" style="grid-column:1/-1;text-align:center;padding:12px 0">Lade angeheftete Apps…</div>
        </div>
      </div>

      <div class="card" id="appsWindowsCard">
        <div class="card-head">
          <h2 class="card-title">🪟 Geöffnete PC-Fenster</h2>
          <span class="badge" id="winCountBadge">0</span>
        </div>
        <div class="file-list" id="runningWinList">
          <div class="muted" style="text-align:center;padding:12px 0">Noch keine Fenster geladen.</div>
        </div>
      </div>

      <div class="card" id="taskManagerCard">
        <div class="card-head" style="flex-wrap:wrap">
          <h2 class="card-title">⚙️ Remote PC Task-Manager</h2>
          <div style="display:flex;gap:5px;align-items:center">
            <span class="badge" id="taskCountBadge">0</span>
            <button class="chip" id="btnTaskAutoRefresh" type="button" style="padding:4px 8px;font-size:11px">🔄 Auto</button>
            <button class="btn subtle sm" id="btnRefreshTasks" style="flex:0">Neu</button>
          </div>
        </div>
        <input type="text" id="taskSearchInput" placeholder="Prozess suchen (z. B. chrome, discord, code)…" autocomplete="off" style="margin-bottom:8px">
        <div class="chip-row" id="taskSortChips" style="margin-bottom:10px">
          <button class="chip active" data-task-sort="cpu" type="button">CPU %</button>
          <button class="chip" data-task-sort="ram" type="button">RAM</button>
          <button class="chip" data-task-sort="name" type="button">Name</button>
        </div>
        <div class="file-list" id="taskList">
          <div class="muted" style="text-align:center;padding:12px 0">Lade Prozesse…</div>
        </div>
      </div>
    </section>

    <!-- TAB 4: REMOTE PC FILE EXPLORER, CLIPBOARD & FILE DROP -->
    <section class="tab-panel" id="tab-files">
      <div class="card" id="fsExplorerCard">
        <div class="card-head">
          <h2 class="card-title">📁 Remote PC Datei-Explorer</h2>
          <div style="display:flex;gap:6px;align-items:center">
            <span class="badge" id="fsCountBadge">0</span>
            <button class="btn subtle sm" id="btnFsRefresh" style="flex:0">Neu</button>
          </div>
        </div>
        <div class="chip-row" id="fsQuickChips" style="margin-bottom:6px"></div>
        <div class="chip-row" id="fsDriveChips" style="margin-bottom:4px"></div>
        <div class="fs-toolbar">
          <button class="btn subtle sm" id="btnFsUp" style="flex:0 0 auto" disabled>⬆ Hoch</button>
          <div class="fs-crumbs" id="fsBreadcrumb"><span class="muted">Lade Ordner…</span></div>
        </div>
        <div style="display:flex;gap:7px;margin-bottom:8px">
          <input type="text" id="fsFilterInput" placeholder="In diesem Ordner filtern…" autocomplete="off" style="flex:1">
        </div>
        <div class="chip-row" id="fsSortChips" style="margin-bottom:10px">
          <button class="chip active" data-fs-sort="name" type="button">Name</button>
          <button class="chip" data-fs-sort="mtime" type="button">Datum</button>
          <button class="chip" data-fs-sort="size" type="button">Größe</button>
        </div>
        <div class="file-list" id="fsEntryList">
          <div class="muted" style="text-align:center;padding:12px 0">Wähle einen Schnellordner oder ein Laufwerk…</div>
        </div>
      </div>

      <div class="card" id="clipboardCard">
        <div class="card-head">
          <h2 class="card-title">📋 PC-Zwischenablage</h2>
          <span class="badge" id="clipUpdated">Live</span>
        </div>
        <div class="clip-box empty" id="pcClipBox">Noch kein Inhalt vom PC empfangen…</div>
        <div class="btn-row">
          <button class="btn primary sm" id="btnCopyPcClip">1-Tap Kopieren</button>
          <button class="btn subtle sm" id="btnRefreshClip" style="flex:0 0 auto">Neu</button>
        </div>
        <textarea id="phoneClipInput" rows="2" placeholder="Text oder Link an PC-Zwischenablage senden…" style="margin-top:10px"></textarea>
        <div class="btn-row">
          <button class="btn subtle sm" id="btnPastePhone">Einfügen</button>
          <button class="btn primary sm" id="btnSendClip">An PC senden</button>
        </div>
      </div>

      <div class="card" id="fileDropCard">
        <div class="card-head">
          <h2 class="card-title">📤 Datei- &amp; Foto-Drop</h2>
          <span class="badge">bis 50 MB</span>
        </div>
        <div class="drop-zone" id="dropZone">
          <div style="font-size:14px;font-weight:700;margin-bottom:4px">Fotos &amp; Dateien kabellos an PC</div>
          <div class="muted" style="margin-bottom:12px">Tipp: In Android-App auch direkt über „Teilen → DeskPulse“!</div>
          <div class="btn-row" style="margin-top:0">
            <button class="btn primary sm" id="btnPickFiles">Dateien wählen</button>
            <button class="btn subtle sm" id="btnTakePhoto">Foto aufnehmen</button>
          </div>
          <input type="file" id="inputFiles" multiple hidden>
          <input type="file" id="inputCamera" accept="image/*" capture="environment" hidden>
        </div>
        <div class="progress-wrap" id="uploadProgressWrap">
          <div style="display:flex;justify-content:space-between;font-size:12px">
            <span id="uploadProgressLabel">Sende…</span>
            <span id="uploadProgressPct">0%</span>
          </div>
          <div class="progress-bar"><div class="progress-fill" id="uploadProgressFill"></div></div>
        </div>
        <div class="file-list" id="uploadedList" style="margin-top:10px"></div>
      </div>

      <div class="card" id="pcFilesCard">
        <div class="card-head">
          <h2 class="card-title">📥 Vom PC geteilt</h2>
          <button class="btn subtle sm" id="btnRefreshFiles" style="flex:0">Neu</button>
        </div>
        <div class="file-list" id="pcFilesList">
          <div class="muted" style="text-align:center;padding:10px 0">Keine Dateien vom PC freigegeben.</div>
        </div>
      </div>
    </section>

    <!-- TAB 5: MOBILE AI, NOTIFY & NATIVE APP SETTINGS -->
    <section class="tab-panel" id="tab-more">
      <div class="card" id="aiMobileCard">
        <div class="card-head">
          <h2 class="card-title">🤖 DeskPulse KI-Assistent</h2>
          <button class="chip active" id="btnAiScreenVision" type="button" style="padding:4px 9px;font-size:11px">👁️ PC-Screen</button>
        </div>
        <div class="ai-log" id="aiLog">
          <div class="ai-msg bot">Frag mich etwas, lass mich deinen PC-Bildschirm analysieren (👁️) oder steuere deinen PC (z. B. „Desktop aufräumen“, „Lautstärke 40%“, „Öffne YouTube“).</div>
        </div>
        <div style="display:flex;gap:8px">
          <input type="text" id="aiPromptInput" placeholder="Frage oder PC-Befehl…">
          <button class="btn primary" id="btnAiSend" style="flex:0 0 auto;min-width:78px">Senden</button>
        </div>
      </div>

      <div class="card" id="notifyCard">
        <div class="card-head">
          <h2 class="card-title">💬 Nachricht an PC-Desktop</h2>
        </div>
        <input type="text" id="notifyTitle" maxlength="80" placeholder="Titel (optional)" style="margin-bottom:8px">
        <textarea id="notifyMessage" rows="2" placeholder="Nachricht auf dem PC-Monitor anzeigen…"></textarea>
        <div class="btn-row">
          <button class="btn primary sm" id="btnSendNotify">Nachricht senden</button>
        </div>
      </div>

      <div class="card">
        <div class="card-head">
          <h2 class="card-title">📱 Gerät &amp; App-Optionen</h2>
          <span class="badge" id="audioReadyBadge">Audio bereit</span>
        </div>
        <div id="nativeOptsWrap" style="display:none">
          <div id="androidUpdateBanner" class="toggle-row" style="display:none;border-color:rgba(74,222,128,.5);background:rgba(74,222,128,.12)">
            <div><div style="font-size:13px;font-weight:700;color:#bbf7d0" id="androidUpdateTitle">⬆️ App-Update verfügbar</div><div class="muted" style="font-size:11px">Direkt in der App installieren – ohne Browser</div></div>
            <button class="chip active" id="btnAndroidInstallUpdate" type="button">Updaten</button>
          </div>
          <div class="toggle-row">
            <div><div style="font-size:13px;font-weight:700">🔄 Android-App Update</div><div class="muted" style="font-size:11px" id="androidVerInfo">Version 2.4.0 · UI lädt immer live vom PC</div></div>
            <button class="chip" id="btnCheckAndroidUpdate" type="button">Prüfen</button>
          </div>
          <div class="toggle-row">
            <div><div style="font-size:13px;font-weight:700">🔊 Lautstärketasten → PC</div><div class="muted" style="font-size:11px">Handy-Tasten regeln PC-Master-Volume</div></div>
            <button class="chip" id="btnToggleVolRocker" type="button">Aus</button>
          </div>
          <div class="toggle-row">
            <div><div style="font-size:13px;font-weight:700">💡 Bildschirm aktiv halten</div><div class="muted" style="font-size:11px">Ideal als permanentes Stream-Deck</div></div>
            <button class="chip" id="btnToggleKeepAwake" type="button">Aus</button>
          </div>
        </div>
        <div class="stat-grid">
          <div class="stat-box"><div class="stat-label">Handy-Akku</div><div class="stat-value" id="batteryValue">–</div></div>
          <div class="stat-box"><div class="stat-label">Ladestatus</div><div class="stat-value" id="chargingValue">–</div></div>
        </div>
        <input type="text" id="deviceNameInput" maxlength="40" placeholder="Gerätename (sichtbar am PC)">
        <div class="btn-row">
          <button class="btn primary sm" id="btnSaveStatus">Speichern</button>
          <button class="btn subtle sm" id="btnTestRing">🔔 Test-Ping</button>
        </div>
      </div>
    </section>
  </main>

  <nav class="bottom-nav">
    <button class="nav-btn active" data-tab="deck">
      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/></svg>
      <span>Deck</span>
    </button>
    <button class="nav-btn" data-tab="mouse">
      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="2" y="3" width="20" height="14" rx="2"/><line x1="8" y1="21" x2="16" y2="21"/><line x1="12" y1="17" x2="12" y2="21"/></svg>
      <span>Remote</span>
    </button>
    <button class="nav-btn" data-tab="apps">
      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"/></svg>
      <span>Apps &amp; Tasks</span>
    </button>
    <button class="nav-btn" data-tab="files">
      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" y1="3" x2="12" y2="15"/></svg>
      <span>Dateien</span>
    </button>
    <button class="nav-btn" data-tab="more">
      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.6.85 1 1.51 1H21a2 2 0 1 1 0 4h-.09c-.66 0-1.25.4-1.51 1z"/></svg>
      <span>KI &amp; App</span>
    </button>
  </nav>

  <div class="toast" id="toast"></div>

  <!-- ANYDESK FULLSCREEN LANDSCAPE REMOTE DESKTOP OVERLAY -->
  <div class="rd-overlay" id="rdOverlay">
    <div class="rd-stage" id="rdStage">
      <img class="rd-img" id="rdImg" alt="Live PC Remote Desktop">
    </div>
    <div class="rd-tap-dot" id="rdTapDot"></div>
    <div class="rd-hud-wrap">
      <button class="rd-hud-toggle" id="rdHudToggle" type="button">☰ Remote HUD</button>
      <div class="rd-hud-bar" id="rdHudBar">
        <button class="rd-hbtn" id="rdMonBtn" type="button">🖥️ M1</button>
        <button class="rd-hbtn active" id="rdModeBtn" type="button">✋ Drag</button>
        <button class="rd-hbtn" id="rdZoomResetBtn" type="button">1×</button>
        <button class="rd-hbtn" id="rdQualBtn" type="button">SD</button>
        <button class="rd-hbtn" id="rdKbToggleBtn" type="button">⌨️</button>
        <button class="rd-hbtn" data-rd-key="esc" type="button">Esc</button>
        <button class="rd-hbtn" data-rd-key="win" type="button">Win</button>
        <button class="rd-hbtn" data-rd-key="alt+tab" type="button">Alt+Tab</button>
        <button class="rd-hbtn" data-rd-key="ctrl+c" type="button">Strg+C</button>
        <button class="rd-hbtn" data-rd-key="ctrl+v" type="button">Strg+V</button>
        <button class="rd-hbtn" data-rd-key="enter" type="button">Enter</button>
        <button class="rd-hbtn" data-rd-key="backspace" type="button">⌫</button>
        <button class="rd-hbtn" data-rd-key="ctrl+shift+esc" type="button">Task-Mgr</button>
        <button class="rd-hbtn danger" data-rd-key="alt+f4" type="button">Alt+F4</button>
        <button class="rd-hbtn danger" id="rdCloseBtn" type="button">✕ Beenden</button>
      </div>
      <div class="rd-kb-bar" id="rdKbBar">
        <input type="text" id="rdKbInput" placeholder="Text an Remote-PC senden…" autocomplete="off">
        <button class="rd-hbtn active" id="rdKbSendBtn" type="button">Tippen</button>
        <button class="rd-hbtn" id="rdKbEnterBtn" type="button">↵</button>
        <button class="rd-hbtn" id="rdKbCloseBtn" type="button">✕</button>
      </div>
    </div>
  </div>

  <!-- IMAGE LIGHTBOX FOR REMOTE PC FILE EXPLORER -->
  <div class="img-lightbox" id="imgLightbox">
    <div class="img-lb-top">
      <div class="img-lb-name" id="imgLbName">Vorschau</div>
      <button class="btn-mini" id="imgLbDownload" type="button">⬇ Laden</button>
      <button class="btn-mini danger" id="imgLbClose" type="button">✕</button>
    </div>
    <img class="img-lb-img" id="imgLbImg" alt="Bildvorschau">
  </div>

  <div class="ring-overlay" id="ringOverlay">
    <div class="ring-card">
      <div class="ring-icon">
        <svg width="34" height="34" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2"><path d="M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.73 21a2 2 0 0 1-3.46 0"/></svg>
      </div>
      <h2 style="margin:0 0 8px;font-size:20px">Handy wird angeklingelt!</h2>
      <p id="ringMessage" style="margin:0 0 20px;color:#cbd5e1;font-size:13.5px">DeskPulse Studio ruft dein Gerät an.</p>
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
  let activeTab = 'deck';
  let sleepEndsAt = null;
  let pendingPower = null;
  let pendingPowerTimer = null;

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

  let toastTimer = null;
  function showToast(msg, isErr) {
    const el = document.getElementById('toast');
    el.textContent = msg;
    el.className = 'toast show' + (isErr ? ' err' : '');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.remove('show'), 2500);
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

  const isNativeAndroidApp = (() => {
    try { return Boolean(window.DeskPulseAndroid && typeof window.DeskPulseAndroid.isNativeApp === 'function' && window.DeskPulseAndroid.isNativeApp()); }
    catch { return false; }
  })();

  const apkBanner = document.getElementById('apkBanner');
  const openInAppLink = document.getElementById('openInAppLink');
  const btnDismissApkBanner = document.getElementById('btnDismissApkBanner');
  const btnSwitchPc = document.getElementById('btnSwitchPc');
  const nativeOptsWrap = document.getElementById('nativeOptsWrap');

  if (openInAppLink) openInAppLink.href = 'deskpulse://connect?url=' + encodeURIComponent(location.href);

  if (isNativeAndroidApp) {
    if (apkBanner) apkBanner.style.display = 'none';
    if (btnSwitchPc) {
      btnSwitchPc.style.display = 'inline-flex';
      btnSwitchPc.addEventListener('click', () => {
        try { window.DeskPulseAndroid.openServerSettings(); } catch {}
      });
    }
    if (nativeOptsWrap) {
      nativeOptsWrap.style.display = 'block';
      const btnVol = document.getElementById('btnToggleVolRocker');
      const btnAwake = document.getElementById('btnToggleKeepAwake');
      const syncNativeBtns = () => {
        try {
          const v = window.DeskPulseAndroid.getVolumeRockerPc && window.DeskPulseAndroid.getVolumeRockerPc();
          btnVol.textContent = v ? 'Aktiv' : 'Aus';
          btnVol.classList.toggle('active', !!v);
        } catch {}
        try {
          const a = window.DeskPulseAndroid.getKeepAwake && window.DeskPulseAndroid.getKeepAwake();
          btnAwake.textContent = a ? 'Aktiv' : 'Aus';
          btnAwake.classList.toggle('active', !!a);
        } catch {}
      };
      syncNativeBtns();
      btnVol.addEventListener('click', () => {
        try {
          const next = !window.DeskPulseAndroid.getVolumeRockerPc();
          window.DeskPulseAndroid.setVolumeRockerPc(next);
          syncNativeBtns();
          showToast(next ? 'Handy-Tasten regeln jetzt PC-Lautstärke' : 'Standard-Handylautstärke wiederhergestellt');
        } catch {}
      });
      btnAwake.addEventListener('click', () => {
        try {
          const next = !window.DeskPulseAndroid.getKeepAwake();
          window.DeskPulseAndroid.setKeepAwake(next);
          syncNativeBtns();
          showToast(next ? 'Bildschirm bleibt aktiv' : 'Normaler Bildschirm-Timeout');
        } catch {}
      });
      let pendingApkUrl = '/download/deskpulse-mobile.apk';
      async function checkAndroidAppUpdate(manual) {
        try {
          const v = await api('/api/app-version');
          const curCode = (window.DeskPulseAndroid.getVersionCode && window.DeskPulseAndroid.getVersionCode()) || 0;
          const curName = (window.DeskPulseAndroid.getAppVersion && window.DeskPulseAndroid.getAppVersion()) || '2.0.0';
          const infoEl = document.getElementById('androidVerInfo');
          const ban = document.getElementById('androidUpdateBanner');
          if (infoEl) infoEl.textContent = 'Installiert: v' + curName + ' · PC-Server: v' + (v.versionName || curName);
          if (v && v.versionCode > curCode) {
            pendingApkUrl = v.apkUrl || '/download/deskpulse-mobile.apk';
            document.getElementById('androidUpdateTitle').textContent = '⬆️ Update v' + v.versionName + ' verfügbar';
            if (ban) ban.style.display = 'flex';
            if (manual) showToast('Update v' + v.versionName + ' bereit zum Installieren!');
          } else {
            if (ban) ban.style.display = 'none';
            if (manual) showToast('✓ Android-App ist aktuell (v' + curName + ')');
          }
        } catch {
          if (manual) showToast('Update-Prüfung fehlgeschlagen', true);
        }
      }
      document.getElementById('btnCheckAndroidUpdate').addEventListener('click', () => checkAndroidAppUpdate(true));
      document.getElementById('btnAndroidInstallUpdate').addEventListener('click', () => {
        try {
          if (window.DeskPulseAndroid.installApkUpdate) window.DeskPulseAndroid.installApkUpdate(pendingApkUrl);
        } catch { showToast('Bitte APK manuell laden', true); }
      });
      setTimeout(() => checkAndroidAppUpdate(false), 1800);
    }
  } else {
    try { if (apkBanner && localStorage.getItem('dp_sync_apk_banner_dismissed') === '1') apkBanner.style.display = 'none'; } catch {}
    if (btnDismissApkBanner && apkBanner) {
      btnDismissApkBanner.addEventListener('click', () => {
        apkBanner.style.display = 'none';
        try { localStorage.setItem('dp_sync_apk_banner_dismissed', '1'); } catch {}
      });
    }
  }

  async function api(p, opts = {}) {
    const headers = Object.assign({ 'X-DP-Token': TOKEN }, opts.headers || {});
    const res = await fetch(p, Object.assign({}, opts, { headers }));
    let data = null;
    try { data = await res.json(); } catch {}
    if (!res.ok) throw new Error((data && data.error) || ('HTTP ' + res.status));
    return data;
  }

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

  document.querySelectorAll('.nav-btn').forEach(btn => {
    btn.addEventListener('click', () => {
      ensureAudio();
      activeTab = btn.dataset.tab;
      document.querySelectorAll('.nav-btn').forEach(b => b.classList.toggle('active', b === btn));
      document.querySelectorAll('.tab-panel').forEach(p => p.classList.toggle('active', p.id === 'tab-' + activeTab));
      if (activeTab === 'apps') { loadAppsAndWindows(); loadTasks(true); }
      if (activeTab === 'deck') pollTelemetry();
      if (activeTab === 'mouse') loadMonitors();
      if (activeTab === 'files') { ensureFsLoaded(); refreshClipboard(); refreshPcFiles(); }
      if (activeTab !== 'mouse') {
        stopInlineScreenStream(true);
      }
    });
  });

  function applyFeatureFlags() {
    const toggleCard = (id, enabled) => {
      const el = document.getElementById(id);
      if (!el) return;
      el.style.opacity = enabled ? '1' : '0.45';
      el.style.pointerEvents = enabled ? 'auto' : 'none';
    };
    toggleCard('fsExplorerCard', features.fileDrop);
    toggleCard('clipboardCard', features.clipboardSync);
    toggleCard('fileDropCard', features.fileDrop);
    toggleCard('pcFilesCard', features.fileDrop);
    toggleCard('remoteMediaCard', features.remoteControl);
    toggleCard('remoteDeckCard', features.remoteControl);
    toggleCard('remoteMixerCard', features.remoteControl);
    toggleCard('remotePowerCard', features.remoteControl);
    toggleCard('mouseCard', features.remoteControl);
    toggleCard('macroPadCard', features.remoteControl);
    toggleCard('keyboardCard', features.remoteControl);
    toggleCard('taskManagerCard', features.remoteControl);
    toggleCard('notifyCard', features.notifications);
  }
  applyFeatureFlags();

  // ---- VOLUME + ANDROID HARDWARE ROCKER HOOK ----
  const volSlider = document.getElementById('volSlider');
  const volValue = document.getElementById('volValue');
  volSlider.value = BOOT.volume;
  volValue.textContent = BOOT.volume + '%';
  let volTimer = null;
  function sendVolume(val) {
    const v = Math.max(0, Math.min(100, Math.round(Number(val) || 0)));
    volSlider.value = v;
    volValue.textContent = v + '%';
    clearTimeout(volTimer);
    volTimer = setTimeout(async () => {
      try {
        await api('/api/volume', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ volume: v, deviceId, deviceName: deviceNameInput.value.trim() }),
        });
      } catch (e) { showToast(e.message, true); }
    }, 60);
  }
  volSlider.addEventListener('input', () => sendVolume(volSlider.value));
  window.__dpStepVolume = (delta) => {
    const cur = Number(volSlider.value) || 0;
    const next = Math.max(0, Math.min(100, cur + Number(delta || 0)));
    vibrate(12);
    sendVolume(next);
    showToast('PC-Lautstärke: ' + next + '%');
  };

  // ---- LIVE PC TELEMETRY & DECK STATE ----
  function updateSleepBadge() {
    const b = document.getElementById('sleepTimerBadge');
    if (!b) return;
    if (!sleepEndsAt || sleepEndsAt <= Date.now()) {
      sleepEndsAt = null;
      b.textContent = 'Aus';
      return;
    }
    const remSec = Math.max(0, Math.round((sleepEndsAt - Date.now()) / 1000));
    const m = Math.floor(remSec / 60);
    const s = String(remSec % 60).padStart(2, '0');
    b.textContent = 'Aus in ' + m + ':' + s;
  }

  async function pollTelemetry() {
    if (document.hidden) return;
    try {
      const d = await api('/api/telemetry');
      const t = d.telemetry || {};
      const cpu = typeof t.cpuPercent === 'number' ? Math.round(t.cpuPercent) : (typeof t.cpu === 'number' ? Math.round(t.cpu) : null);
      const gpu = typeof t.gpuPercent === 'number' ? Math.round(t.gpuPercent) : (typeof t.gpu === 'number' ? Math.round(t.gpu) : null);
      const gpuTemp = typeof t.gpuTemp === 'number' && t.gpuTemp > 0 ? Math.round(t.gpuTemp) : null;
      const ram = typeof t.memPercent === 'number' ? Math.round(t.memPercent) : (typeof t.ramPercent === 'number' ? Math.round(t.ramPercent) : null);
      const down = typeof t.netDownMbps === 'number' ? t.netDownMbps : (typeof t.downMbps === 'number' ? t.downMbps : 0);

      if (cpu !== null) document.getElementById('telCpu').textContent = cpu + '%';
      document.getElementById('telGpu').textContent = gpu !== null ? (gpu + '%') : '–';
      document.getElementById('telGpuTemp').textContent = gpuTemp !== null ? (gpuTemp + ' °C') : 'GPU';
      if (ram !== null) document.getElementById('telRam').textContent = ram + '%';
      if (t.memUsedGb && t.memTotalGb) document.getElementById('telRamSub').textContent = t.memUsedGb + '/' + t.memTotalGb + 'G';
      document.getElementById('telNet').textContent = Number(down || 0).toFixed(1);

      const m = d.media || {};
      if (m.title) {
        document.getElementById('npTitle').textContent = m.title;
        document.getElementById('npArtist').textContent = m.artist || m.app || 'Aktiv';
        document.getElementById('npBadge').textContent = m.status === 'Playing' ? '▶ Läuft' : '⏸ Pause';
      } else {
        document.getElementById('npTitle').textContent = 'Keine aktive Wiedergabe';
        document.getElementById('npArtist').textContent = 'Spotify, YouTube oder Browser-Audio';
        document.getElementById('npBadge').textContent = 'Bereit';
      }
      if (d.audio && typeof d.audio.volume === 'number' && !volTimer) {
        volSlider.value = d.audio.volume;
        volValue.textContent = d.audio.volume + '%';
      }
      const st = d.states || {};
      const setOn = (id, on) => { const el = document.getElementById(id); if (el) el.classList.toggle('on', !!on); };
      setOn('dt-clean', !st.fencesVisible);
      setOn('dt-gaming', st.gamingMode);
      setOn('dt-wallpaper', st.liveWallpaperEnabled);
      setOn('dt-visualizer', st.audioVisualizerEnabled);
      sleepEndsAt = st.sleepTimerEndsAt || null;
      updateSleepBadge();
    } catch {}
  }

  // ---- MEDIA, STREAM-DECK, MIXER, POWER ----
  document.querySelectorAll('[data-media]').forEach(btn => {
    btn.addEventListener('click', async () => {
      vibrate(15);
      try {
        await api('/api/media', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ action: btn.dataset.media, deviceId, deviceName: deviceNameInput.value.trim() }),
        });
        setTimeout(pollTelemetry, 350);
      } catch (e) { showToast(e.message, true); }
    });
  });

  document.querySelectorAll('[data-dp-toggle]').forEach(btn => {
    btn.addEventListener('click', async () => {
      const key = btn.dataset.dpToggle;
      vibrate(20);
      try {
        await api('/api/deskpulse-toggle', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ key }),
        });
        showToast('Ausgeführt: ' + btn.textContent.trim());
        setTimeout(pollTelemetry, 350);
      } catch (e) { showToast(e.message, true); }
    });
  });

  document.querySelectorAll('[data-power]').forEach(btn => {
    btn.addEventListener('click', async () => {
      vibrate(25);
      try {
        await api('/api/power', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ action: btn.dataset.power }) });
        showToast('PC wird gesperrt');
      } catch (e) { showToast(e.message, true); }
    });
  });

  document.querySelectorAll('[data-power-confirm]').forEach(btn => {
    btn.addEventListener('click', async () => {
      const act = btn.dataset.powerConfirm;
      if (pendingPower !== act) {
        pendingPower = act;
        clearTimeout(pendingPowerTimer);
        pendingPowerTimer = setTimeout(() => { pendingPower = null; }, 4000);
        vibrate(25);
        return showToast('Nochmal tippen zum Bestätigen: ' + btn.textContent.trim(), true);
      }
      pendingPower = null;
      try {
        await api('/api/power', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ action: act }) });
        showToast('Befehl gesendet: ' + act);
      } catch (e) { showToast(e.message, true); }
    });
  });

  document.querySelectorAll('[data-sleep-min]').forEach(btn => {
    btn.addEventListener('click', async () => {
      const minutes = Number(btn.dataset.sleepMin);
      vibrate(20);
      try {
        const res = await api('/api/sleep-timer', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ minutes }) });
        sleepEndsAt = res.endsAt || null;
        updateSleepBadge();
        showToast(minutes > 0 ? ('Sleep-Timer: PC fährt in ' + minutes + ' Min herunter') : 'Sleep-Timer abgebrochen');
      } catch (e) { showToast(e.message, true); }
    });
  });

  async function loadAudioMixer() {
    const devWrap = document.getElementById('audioDeviceChips');
    const sesWrap = document.getElementById('audioSessionList');
    devWrap.innerHTML = '<span class="muted">Lade Audio-Geräte…</span>';
    try {
      const res = await api('/api/audio-mixer');
      devWrap.innerHTML = '';
      (res.devices || []).forEach(dev => {
        const c = document.createElement('button');
        c.className = 'chip' + (dev.isDefault ? ' active' : '');
        c.textContent = (dev.isDefault ? '🔊 ' : '') + dev.name;
        c.addEventListener('click', async () => {
          vibrate(15);
          await api('/api/audio-device', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ deviceId: dev.id }) });
          showToast('Ausgabe: ' + dev.name);
          loadAudioMixer();
        });
        devWrap.appendChild(c);
      });
      if (!devWrap.children.length) devWrap.innerHTML = '<span class="muted">Keine Ausgabegeräte gefunden.</span>';

      sesWrap.innerHTML = '';
      (res.sessions || []).forEach(ses => {
        const row = document.createElement('div');
        row.className = 'mixer-row';
        const top = document.createElement('div');
        top.className = 'mixer-top';
        const nm = document.createElement('span');
        nm.textContent = ses.name || ('PID ' + ses.pid);
        const mBtn = document.createElement('button');
        mBtn.className = 'btn-mini' + (ses.muted ? ' danger' : '');
        mBtn.textContent = ses.muted ? '🔇 Stumm' : (Math.round(ses.volume) + '%');
        let isMuted = !!ses.muted;
        mBtn.addEventListener('click', async () => {
          isMuted = !isMuted;
          await api('/api/app-mute', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ pid: ses.pid, muted: isMuted }) });
          mBtn.className = 'btn-mini' + (isMuted ? ' danger' : '');
          mBtn.textContent = isMuted ? '🔇 Stumm' : (slider.value + '%');
        });
        top.appendChild(nm);
        top.appendChild(mBtn);
        const slider = document.createElement('input');
        slider.type = 'range'; slider.min = '0'; slider.max = '100'; slider.value = String(Math.round(ses.volume));
        let tmr = null;
        slider.addEventListener('input', () => {
          if (!isMuted) mBtn.textContent = slider.value + '%';
          clearTimeout(tmr);
          tmr = setTimeout(() => {
            api('/api/app-volume', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ pid: ses.pid, volume: Number(slider.value) }) }).catch(() => {});
          }, 80);
        });
        row.appendChild(top);
        row.appendChild(slider);
        sesWrap.appendChild(row);
      });
    } catch (e) {
      devWrap.innerHTML = '<span class="muted">Fehler: ' + e.message + '</span>';
    }
  }
  document.getElementById('btnRefreshMixer').addEventListener('click', loadAudioMixer);

  // ---- MOBILE THEME & LIVE-WALLPAPER SWITCHER ----
  async function loadThemesAndWallpapers() {
    const tWrap = document.getElementById('mobileThemeChips');
    const wWrap = document.getElementById('mobileWpChips');
    if (!tWrap || !wWrap) return;
    tWrap.innerHTML = '<span class="muted">Lade Designs…</span>';
    try {
      const res = await api('/api/themes-wallpapers');
      tWrap.innerHTML = '';
      (res.themes || []).forEach(th => {
        const b = document.createElement('button');
        b.className = 'chip' + (res.activeThemeId === th.id ? ' active' : '');
        b.textContent = th.name || th.id;
        b.addEventListener('click', async () => {
          vibrate(14);
          await api('/api/apply-theme-wallpaper', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ themeId: th.id }) });
          showToast('Theme: ' + (th.name || th.id));
          loadThemesAndWallpapers();
        });
        tWrap.appendChild(b);
      });
      wWrap.innerHTML = '';
      (res.wallpapers || []).forEach(wp => {
        const b = document.createElement('button');
        b.className = 'chip' + (res.activeWallpaperId === wp.id ? ' active' : '');
        b.textContent = (wp.type === 'video' ? '🎬 ' : '✨ ') + (wp.name || wp.id);
        b.addEventListener('click', async () => {
          vibrate(14);
          await api('/api/apply-theme-wallpaper', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ wallpaperId: wp.id }) });
          showToast('Wallpaper: ' + (wp.name || wp.id));
          loadThemesAndWallpapers();
          setTimeout(pollTelemetry, 350);
        });
        wWrap.appendChild(b);
      });
      if (!wWrap.children.length) wWrap.innerHTML = '<span class="muted">Keine Wallpaper verfügbar.</span>';
    } catch (e) {
      tWrap.innerHTML = '<span class="muted">Fehler: ' + e.message + '</span>';
    }
  }
  const btnRefreshThemes = document.getElementById('btnRefreshThemes');
  if (btnRefreshThemes) btnRefreshThemes.addEventListener('click', loadThemesAndWallpapers);

  // ---- TOUCHPAD, SCREEN PREVIEW & KEYBOARD ----
  const touchpad = document.getElementById('touchpad');
  const tpSens = document.getElementById('tpSens');
  const tpSensVal = document.getElementById('tpSensVal');
  tpSens.addEventListener('input', () => { tpSensVal.textContent = (Number(tpSens.value) / 10).toFixed(1) + '×'; });

  let tpActive = false;
  let tpStartTime = 0;
  let tpMovedDist = 0;
  let tpMaxFingers = 0;
  let tpLastX = 0, tpLastY = 0;
  let pendingDx = 0, pendingDy = 0, pendingScroll = 0;
  let tpFlushTimer = null;

  function flushMouseQueue() {
    tpFlushTimer = null;
    if (pendingDx !== 0 || pendingDy !== 0) {
      const dx = Math.round(pendingDx), dy = Math.round(pendingDy);
      pendingDx = 0; pendingDy = 0;
      api('/api/mouse', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ action: 'move', dx, dy }) }).catch(() => {});
    }
    if (pendingScroll !== 0) {
      const delta = Math.round(pendingScroll);
      pendingScroll = 0;
      api('/api/mouse', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ action: 'scroll', delta }) }).catch(() => {});
    }
  }

  touchpad.addEventListener('touchstart', (e) => {
    e.preventDefault();
    touchpad.classList.add('active');
    tpActive = true;
    tpMaxFingers = Math.max(tpMaxFingers, e.touches.length);
    if (e.touches.length === 1) {
      tpStartTime = Date.now();
      tpMovedDist = 0;
      tpLastX = e.touches[0].clientX;
      tpLastY = e.touches[0].clientY;
    } else if (e.touches.length >= 2) {
      tpLastY = (e.touches[0].clientY + e.touches[1].clientY) / 2;
    }
  }, { passive: false });

  touchpad.addEventListener('touchmove', (e) => {
    e.preventDefault();
    if (!tpActive) return;
    const sens = Number(tpSens.value) / 10;
    if (e.touches.length === 1 && tpMaxFingers === 1) {
      const dx = (e.touches[0].clientX - tpLastX) * sens * 1.4;
      const dy = (e.touches[0].clientY - tpLastY) * sens * 1.4;
      tpLastX = e.touches[0].clientX;
      tpLastY = e.touches[0].clientY;
      tpMovedDist += Math.hypot(dx, dy);
      pendingDx += dx;
      pendingDy += dy;
    } else if (e.touches.length >= 2) {
      const midY = (e.touches[0].clientY + e.touches[1].clientY) / 2;
      const dy = midY - tpLastY;
      tpLastY = midY;
      tpMovedDist += Math.abs(dy);
      pendingScroll += dy * 6;
    }
    if (!tpFlushTimer) tpFlushTimer = setTimeout(flushMouseQueue, 26);
  }, { passive: false });

  touchpad.addEventListener('touchend', (e) => {
    e.preventDefault();
    if (e.touches.length === 0) {
      touchpad.classList.remove('active');
      const dur = Date.now() - tpStartTime;
      if (tpMovedDist < 14 && dur < 260) {
        const button = tpMaxFingers >= 2 ? 'right' : 'left';
        vibrate(14);
        api('/api/mouse', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ action: 'click', button }) }).catch(() => {});
      }
      tpActive = false;
      tpMaxFingers = 0;
    }
  }, { passive: false });

  document.querySelectorAll('[data-click]').forEach(btn => {
    btn.addEventListener('click', () => {
      vibrate(14);
      api('/api/mouse', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ action: 'click', button: btn.dataset.click }) }).catch(e => showToast(e.message, true));
    });
  });
  document.querySelectorAll('[data-scroll]').forEach(btn => {
    btn.addEventListener('click', () => {
      vibrate(10);
      api('/api/mouse', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ action: 'scroll', delta: Number(btn.dataset.scroll) }) }).catch(() => {});
    });
  });

  // ---- MULTI-MONITOR LIVE REMOTE DESKTOP (INLINE + ANYDESK LANDSCAPE FULLSCREEN) ----
  const mjpegClientId = 'mjpeg_' + deviceId;
  let monitorsList = [];
  let selectedDisplayId = '';
  let screenQuality = 'sd';
  let screenLiveActive = false;
  let rdOpen = false;
  let rdMode = 'drag';
  let rdZoom = 1;
  let rdPanX = 0;
  let rdPanY = 0;

  function getMonitorShortLabel(mon, idx) {
    return 'M' + ((mon && mon.index) ? mon.index : (idx + 1));
  }
  function getSelectedMonitorLabel() {
    if (!monitorsList.length) return 'M1';
    const idx = monitorsList.findIndex(m => String(m.id) === String(selectedDisplayId));
    const i = idx >= 0 ? idx : 0;
    return getMonitorShortLabel(monitorsList[i], i);
  }
  function syncQualityButtons() {
    const label = screenQuality === 'hd' ? 'HD' : 'SD';
    const b1 = document.getElementById('btnScreenQuality');
    const b2 = document.getElementById('rdQualBtn');
    if (b1) { b1.textContent = label; b1.classList.toggle('active', screenQuality === 'hd'); }
    if (b2) { b2.textContent = label; b2.classList.toggle('active', screenQuality === 'hd'); }
  }
  function syncMonitorChipsUi() {
    const wrap = document.getElementById('monitorChips');
    const rdBtn = document.getElementById('rdMonBtn');
    if (rdBtn) rdBtn.textContent = '🖥️ ' + getSelectedMonitorLabel();
    if (!wrap) return;
    wrap.innerHTML = '';
    if (!monitorsList.length) return;
    monitorsList.forEach((m, idx) => {
      const idStr = String(m.id);
      const chip = document.createElement('button');
      chip.type = 'button';
      chip.className = 'chip' + (idStr === String(selectedDisplayId) ? ' active' : '');
      const lbl = getMonitorShortLabel(m, idx);
      const resTxt = (m.width && m.height) ? (' · ' + m.width + '×' + m.height) : '';
      chip.textContent = lbl + (m.primary || m.isPrimary ? ' ★' : '') + (monitorsList.length <= 3 ? resTxt : '');
      chip.addEventListener('click', () => {
        vibrate(12);
        selectedDisplayId = idStr;
        syncMonitorChipsUi();
        if (rdOpen) {
          startRdStream();
        } else if (screenLiveActive) {
          startInlineScreenStream();
        } else if (document.getElementById('screenPreviewWrap').style.display !== 'none') {
          refreshScreenPreview();
        }
      });
      wrap.appendChild(chip);
    });
  }
  async function loadMonitors() {
    if (!features.remoteControl) return;
    try {
      const res = await api('/api/monitors');
      const list = Array.isArray(res.monitors) ? res.monitors : (Array.isArray(res.displays) ? res.displays : []);
      monitorsList = list;
      if (list.length) {
        const exists = list.some(m => String(m.id) === String(selectedDisplayId));
        if (!exists) {
          const prim = list.find(m => m.primary || m.isPrimary) || list[0];
          selectedDisplayId = String(prim.id);
        }
      }
      syncMonitorChipsUi();
    } catch {}
  }

  function buildPreviewUrl(isFullscreen) {
    const w = isFullscreen ? (screenQuality === 'hd' ? 1440 : 960) : (screenQuality === 'hd' ? 1200 : 854);
    const q = screenQuality === 'hd' ? 76 : 62;
    const params = new URLSearchParams({ token: TOKEN, width: String(w), quality: String(q), t: String(Date.now()) });
    if (selectedDisplayId) params.set('displayId', selectedDisplayId);
    return '/api/screen-preview?' + params.toString();
  }
  function buildStreamUrl(isFullscreen) {
    const w = isFullscreen ? (screenQuality === 'hd' ? 1440 : 960) : (screenQuality === 'hd' ? 1152 : 800);
    const q = screenQuality === 'hd' ? 72 : 56;
    const fps = isFullscreen ? (screenQuality === 'hd' ? 5 : 6) : (screenQuality === 'hd' ? 4 : 5);
    const params = new URLSearchParams({
      token: TOKEN,
      fps: String(fps),
      w: String(w),
      q: String(q),
      clientId: mjpegClientId,
      t: String(Date.now()),
    });
    if (selectedDisplayId) params.set('displayId', selectedDisplayId);
    return '/api/screen-stream?' + params.toString();
  }

  function computeImageRatio(imgEl, clientX, clientY) {
    const rect = imgEl.getBoundingClientRect();
    if (!rect.width || !rect.height) return null;
    const natW = imgEl.naturalWidth || rect.width;
    const natH = imgEl.naturalHeight || rect.height;
    const boxRatio = rect.width / rect.height;
    const imgRatio = natW / natH;
    let renderW = rect.width, renderH = rect.height, offX = 0, offY = 0;
    if (imgRatio > boxRatio) {
      renderH = rect.width / imgRatio;
      offY = (rect.height - renderH) / 2;
    } else {
      renderW = rect.height * imgRatio;
      offX = (rect.width - renderW) / 2;
    }
    const xRatio = Math.max(0, Math.min(1, (clientX - rect.left - offX) / renderW));
    const yRatio = Math.max(0, Math.min(1, (clientY - rect.top - offY) / renderH));
    return { xRatio, yRatio, rect };
  }

  function sendAbsMouse(action, extra) {
    const payload = Object.assign({ action }, extra || {});
    if (selectedDisplayId) payload.displayId = selectedDisplayId;
    return api('/api/mouse', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload),
    });
  }

  function flashDot(dotEl, x, y, isRight) {
    if (!dotEl) return;
    dotEl.style.left = x + 'px';
    dotEl.style.top = y + 'px';
    dotEl.style.borderColor = isRight ? '#fbbf24' : '#38bdf8';
    dotEl.style.background = isRight ? 'rgba(251,191,36,.35)' : 'rgba(56,189,248,.35)';
    dotEl.style.opacity = '1';
    dotEl.style.transform = 'translate(-50%,-50%) scale(1.18)';
    setTimeout(() => {
      dotEl.style.opacity = '0';
      dotEl.style.transform = 'translate(-50%,-50%) scale(.4)';
    }, 260);
  }

  function refreshScreenPreview() {
    const wrap = document.getElementById('screenPreviewWrap');
    const img = document.getElementById('screenPreviewImg');
    const badge = document.getElementById('screenModeBadge');
    wrap.style.display = 'flex';
    img.src = buildPreviewUrl(false);
    if (badge) badge.textContent = 'Foto · ' + getSelectedMonitorLabel();
  }
  function startInlineScreenStream() {
    const wrap = document.getElementById('screenPreviewWrap');
    const img = document.getElementById('screenPreviewImg');
    const btn = document.getElementById('btnScreenLive');
    const badge = document.getElementById('screenModeBadge');
    screenLiveActive = true;
    wrap.style.display = 'flex';
    img.src = buildStreamUrl(false);
    if (btn) { btn.textContent = '⏹ Stopp'; btn.classList.add('primary'); btn.classList.remove('subtle'); }
    if (badge) badge.textContent = '● Live · ' + getSelectedMonitorLabel();
  }
  function stopInlineScreenStream(clearSrc) {
    const img = document.getElementById('screenPreviewImg');
    const btn = document.getElementById('btnScreenLive');
    const badge = document.getElementById('screenModeBadge');
    const wasLive = screenLiveActive;
    screenLiveActive = false;
    if (btn) { btn.textContent = '▶ Live Stream'; btn.classList.remove('primary'); btn.classList.add('subtle'); }
    if (wasLive && img) {
      if (clearSrc) {
        img.src = '';
      } else {
        img.src = buildPreviewUrl(false);
        if (badge) badge.textContent = 'Foto · ' + getSelectedMonitorLabel();
      }
    }
  }

  document.getElementById('btnScreenSnap').addEventListener('click', () => {
    vibrate(12);
    stopInlineScreenStream(true);
    refreshScreenPreview();
  });
  document.getElementById('btnScreenLive').addEventListener('click', () => {
    vibrate(14);
    if (screenLiveActive) stopInlineScreenStream(false);
    else startInlineScreenStream();
  });
  document.getElementById('btnScreenQuality').addEventListener('click', () => {
    vibrate(10);
    screenQuality = screenQuality === 'sd' ? 'hd' : 'sd';
    syncQualityButtons();
    if (screenLiveActive) startInlineScreenStream();
    else if (document.getElementById('screenPreviewWrap').style.display !== 'none') refreshScreenPreview();
    showToast('Qualität: ' + screenQuality.toUpperCase());
  });

  // Inline Screen Preview Tap / Double-Tap / Long-Press
  const screenPreviewWrap = document.getElementById('screenPreviewWrap');
  const screenImg = document.getElementById('screenPreviewImg');
  if (screenPreviewWrap && screenImg) {
    let inlineLongTimer = null;
    let inlineLongFired = false;
    let inlineStartX = 0, inlineStartY = 0;
    let inlineMoved = false;
    let inlineLastTap = null;
    let inlineTapTimer = null;
    let inlineLastTouchAt = 0;

    function fireInlineClick(clientX, clientY, button) {
      const r = computeImageRatio(screenImg, clientX, clientY);
      if (!r) return;
      const boxRect = screenPreviewWrap.getBoundingClientRect();
      flashDot(document.getElementById('screenTapDot'), clientX - boxRect.left, clientY - boxRect.top, button === 'right');
      vibrate(button === 'right' ? 28 : 14);
      sendAbsMouse('abs-click', { xRatio: r.xRatio, yRatio: r.yRatio, button }).then(() => {
        if (!screenLiveActive) setTimeout(refreshScreenPreview, 360);
      }).catch(err => showToast(err.message, true));
    }

    screenPreviewWrap.addEventListener('touchstart', (e) => {
      if (e.touches.length !== 1) return;
      e.preventDefault();
      inlineLastTouchAt = Date.now();
      const t = e.touches[0];
      inlineStartX = t.clientX;
      inlineStartY = t.clientY;
      inlineMoved = false;
      inlineLongFired = false;
      clearTimeout(inlineLongTimer);
      inlineLongTimer = setTimeout(() => {
        if (!inlineMoved) {
          inlineLongFired = true;
          clearTimeout(inlineTapTimer);
          inlineLastTap = null;
          fireInlineClick(inlineStartX, inlineStartY, 'right');
        }
      }, 440);
    }, { passive: false });

    screenPreviewWrap.addEventListener('touchmove', (e) => {
      if (e.touches.length !== 1) return;
      const t = e.touches[0];
      if (Math.hypot(t.clientX - inlineStartX, t.clientY - inlineStartY) > 12) {
        inlineMoved = true;
        clearTimeout(inlineLongTimer);
      }
    }, { passive: true });

    screenPreviewWrap.addEventListener('touchend', (e) => {
      e.preventDefault();
      clearTimeout(inlineLongTimer);
      if (inlineLongFired || inlineMoved) return;
      const now = Date.now();
      const cx = inlineStartX, cy = inlineStartY;
      if (inlineLastTap && (now - inlineLastTap.t) < 260 && Math.hypot(cx - inlineLastTap.x, cy - inlineLastTap.y) < 32) {
        clearTimeout(inlineTapTimer);
        inlineLastTap = null;
        fireInlineClick(cx, cy, 'double');
      } else {
        inlineLastTap = { x: cx, y: cy, t: now };
        clearTimeout(inlineTapTimer);
        inlineTapTimer = setTimeout(() => {
          inlineLastTap = null;
          fireInlineClick(cx, cy, 'left');
        }, 215);
      }
    }, { passive: false });

    screenPreviewWrap.addEventListener('click', (e) => {
      if (Date.now() - inlineLastTouchAt < 700) return;
      fireInlineClick(e.clientX, e.clientY, 'left');
    });
  }

  // ---- FULLSCREEN ANYDESK LANDSCAPE OVERLAY ----
  const rdOverlay = document.getElementById('rdOverlay');
  const rdStage = document.getElementById('rdStage');
  const rdImg = document.getElementById('rdImg');
  const rdHudBar = document.getElementById('rdHudBar');
  const rdKbBar = document.getElementById('rdKbBar');
  const rdKbInput = document.getElementById('rdKbInput');

  function applyRdTransform() {
    if (!rdImg) return;
    if (rdZoom <= 1.001) {
      rdZoom = 1; rdPanX = 0; rdPanY = 0;
    } else {
      const maxX = (window.innerWidth * (rdZoom - 1)) / 2;
      const maxY = (window.innerHeight * (rdZoom - 1)) / 2;
      rdPanX = Math.max(-maxX, Math.min(maxX, rdPanX));
      rdPanY = Math.max(-maxY, Math.min(maxY, rdPanY));
    }
    rdImg.style.transform = 'translate3d(' + rdPanX.toFixed(1) + 'px,' + rdPanY.toFixed(1) + 'px,0) scale(' + rdZoom.toFixed(3) + ')';
    const zb = document.getElementById('rdZoomResetBtn');
    if (zb) zb.textContent = rdZoom <= 1.02 ? '1×' : (rdZoom.toFixed(1) + '×');
  }

  function startRdStream() {
    if (!rdImg) return;
    rdImg.src = buildStreamUrl(true);
    syncMonitorChipsUi();
  }

  function openRdOverlay() {
    if (!features.remoteControl) return showToast('Fernsteuerung ist deaktiviert', true);
    stopInlineScreenStream(true);
    rdOpen = true;
    rdZoom = 1; rdPanX = 0; rdPanY = 0;
    applyRdTransform();
    if (rdHudBar) rdHudBar.classList.remove('collapsed');
    if (rdKbBar) rdKbBar.classList.remove('show');
    if (rdOverlay) rdOverlay.classList.add('show');
    syncQualityButtons();
    if (!monitorsList.length) loadMonitors();
    startRdStream();
    try {
      if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.setFullscreenLandscape === 'function') {
        window.DeskPulseAndroid.setFullscreenLandscape(true);
      } else {
        if (document.documentElement.requestFullscreen) document.documentElement.requestFullscreen().catch(() => {});
        if (screen.orientation && screen.orientation.lock) screen.orientation.lock('landscape').catch(() => {});
      }
    } catch {}
  }

  function closeRdOverlay() {
    if (!rdOpen) return;
    rdOpen = false;
    if (rdImg) rdImg.src = '';
    if (rdKbBar) rdKbBar.classList.remove('show');
    if (rdOverlay) rdOverlay.classList.remove('show');
    try {
      if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.setFullscreenLandscape === 'function') {
        window.DeskPulseAndroid.setFullscreenLandscape(false);
      } else {
        if (document.fullscreenElement && document.exitFullscreen) document.exitFullscreen().catch(() => {});
        if (screen.orientation && screen.orientation.unlock) screen.orientation.unlock();
      }
    } catch {}
  }

  document.getElementById('btnScreenFullscreen').addEventListener('click', () => { vibrate(16); openRdOverlay(); });
  document.getElementById('rdCloseBtn').addEventListener('click', () => { vibrate(14); closeRdOverlay(); });
  document.getElementById('rdHudToggle').addEventListener('click', () => {
    if (rdHudBar) rdHudBar.classList.toggle('collapsed');
  });
  document.getElementById('rdMonBtn').addEventListener('click', () => {
    vibrate(12);
    if (monitorsList.length > 1) {
      const curIdx = monitorsList.findIndex(m => String(m.id) === String(selectedDisplayId));
      const next = monitorsList[(curIdx + 1) % monitorsList.length];
      selectedDisplayId = String(next.id);
      startRdStream();
      showToast('Monitor: ' + getSelectedMonitorLabel());
    } else {
      loadMonitors();
      showToast('Nur 1 Monitor erkannt');
    }
  });
  document.getElementById('rdModeBtn').addEventListener('click', () => {
    vibrate(12);
    rdMode = rdMode === 'drag' ? 'pan' : 'drag';
    const b = document.getElementById('rdModeBtn');
    if (b) {
      b.textContent = rdMode === 'drag' ? '✋ Drag' : '🔍 Pan';
      b.classList.toggle('active', rdMode === 'drag');
    }
    showToast(rdMode === 'drag' ? '1-Finger Ziehen = Maus-Drag' : '1-Finger Ziehen = Bild verschieben');
  });
  document.getElementById('rdZoomResetBtn').addEventListener('click', () => {
    vibrate(10);
    rdZoom = 1; rdPanX = 0; rdPanY = 0;
    applyRdTransform();
  });
  document.getElementById('rdQualBtn').addEventListener('click', () => {
    vibrate(10);
    screenQuality = screenQuality === 'sd' ? 'hd' : 'sd';
    syncQualityButtons();
    if (rdOpen) startRdStream();
  });
  document.getElementById('rdKbToggleBtn').addEventListener('click', () => {
    if (!rdKbBar) return;
    const willShow = !rdKbBar.classList.contains('show');
    rdKbBar.classList.toggle('show', willShow);
    if (willShow && rdKbInput) setTimeout(() => rdKbInput.focus(), 50);
  });
  document.getElementById('rdKbCloseBtn').addEventListener('click', () => {
    if (rdKbBar) rdKbBar.classList.remove('show');
  });
  async function sendRdKbText() {
    if (!rdKbInput) return;
    const text = rdKbInput.value;
    if (!text) return;
    try {
      await api('/api/keyboard', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ text }) });
      rdKbInput.value = '';
      vibrate(12);
    } catch (e) { showToast(e.message, true); }
  }
  document.getElementById('rdKbSendBtn').addEventListener('click', sendRdKbText);
  if (rdKbInput) rdKbInput.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); sendRdKbText(); } });
  document.getElementById('rdKbEnterBtn').addEventListener('click', () => {
    vibrate(12);
    api('/api/keyboard', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ key: 'enter' }) }).catch(() => {});
  });
  document.querySelectorAll('[data-rd-key]').forEach(btn => {
    btn.addEventListener('click', () => {
      vibrate(12);
      api('/api/keyboard', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ key: btn.dataset.rdKey }) }).catch(e => showToast(e.message, true));
    });
  });

  if (rdStage && rdImg) {
    let rdStartX = 0, rdStartY = 0, rdLastX = 0, rdLastY = 0, rdStartTime = 0;
    let rdMovedDist = 0, rdLongFired = false, rdLongTimer = null;
    let rdDraggingRemote = false, rdDragMoveTimer = null, rdPendingMove = null;
    let rdLastTap = null, rdTapTimer = null;
    let rdTwoActive = false, rdPinchStartDist = 0, rdPinchStartZoom = 1;
    let rdTwoLastDist = 0, rdTwoLastMidX = 0, rdTwoLastMidY = 0;
    let rdScrollAccum = 0, rdScrollTimer = null, rdScrollPoint = null;
    let rdLastTouchAt = 0;

    function flushRdMove() {
      rdDragMoveTimer = null;
      if (rdPendingMove) {
        const pt = rdPendingMove;
        rdPendingMove = null;
        sendAbsMouse('abs-move', { xRatio: pt.xRatio, yRatio: pt.yRatio }).catch(() => {});
      }
    }
    function flushRdScroll() {
      rdScrollTimer = null;
      if (rdScrollAccum !== 0 && rdScrollPoint) {
        const delta = Math.round(rdScrollAccum);
        const pt = rdScrollPoint;
        rdScrollAccum = 0;
        sendAbsMouse('abs-scroll', { xRatio: pt.xRatio, yRatio: pt.yRatio, delta }).catch(() => {});
      }
    }
    function fireRdClick(cx, cy, button) {
      const r = computeImageRatio(rdImg, cx, cy);
      if (!r) return;
      flashDot(document.getElementById('rdTapDot'), cx, cy, button === 'right');
      vibrate(button === 'right' ? 28 : 14);
      sendAbsMouse('abs-click', { xRatio: r.xRatio, yRatio: r.yRatio, button }).catch(() => {});
    }

    rdStage.addEventListener('touchstart', (e) => {
      e.preventDefault();
      rdLastTouchAt = Date.now();
      if (e.touches.length === 1) {
        rdTwoActive = false;
        const t = e.touches[0];
        rdStartX = rdLastX = t.clientX;
        rdStartY = rdLastY = t.clientY;
        rdStartTime = Date.now();
        rdMovedDist = 0;
        rdLongFired = false;
        rdDraggingRemote = false;
        clearTimeout(rdLongTimer);
        rdLongTimer = setTimeout(() => {
          if (rdMovedDist < 12 && !rdTwoActive) {
            rdLongFired = true;
            clearTimeout(rdTapTimer);
            rdLastTap = null;
            fireRdClick(rdStartX, rdStartY, 'right');
          }
        }, 440);
      } else if (e.touches.length >= 2) {
        clearTimeout(rdLongTimer);
        if (rdDraggingRemote) {
          rdDraggingRemote = false;
          const r = computeImageRatio(rdImg, rdLastX, rdLastY);
          if (r) sendAbsMouse('abs-up', { xRatio: r.xRatio, yRatio: r.yRatio, button: 'left' }).catch(() => {});
        }
        rdTwoActive = true;
        const t0 = e.touches[0], t1 = e.touches[1];
        rdPinchStartDist = rdTwoLastDist = Math.hypot(t1.clientX - t0.clientX, t1.clientY - t0.clientY) || 1;
        rdPinchStartZoom = rdZoom;
        rdTwoLastMidX = (t0.clientX + t1.clientX) / 2;
        rdTwoLastMidY = (t0.clientY + t1.clientY) / 2;
      }
    }, { passive: false });

    rdStage.addEventListener('touchmove', (e) => {
      e.preventDefault();
      if (e.touches.length === 1 && !rdTwoActive) {
        const t = e.touches[0];
        const dx = t.clientX - rdLastX;
        const dy = t.clientY - rdLastY;
        rdLastX = t.clientX;
        rdLastY = t.clientY;
        rdMovedDist += Math.hypot(dx, dy);
        if (rdMovedDist > 10) clearTimeout(rdLongTimer);
        if (rdLongFired) return;

        const useRemoteDrag = (rdMode === 'drag') || (rdZoom <= 1.05 && rdMode !== 'pan');
        if (useRemoteDrag) {
          if (rdMovedDist > 10) {
            if (!rdDraggingRemote) {
              rdDraggingRemote = true;
              const r0 = computeImageRatio(rdImg, rdStartX, rdStartY);
              if (r0) sendAbsMouse('abs-down', { xRatio: r0.xRatio, yRatio: r0.yRatio, button: 'left' }).catch(() => {});
            }
            const r = computeImageRatio(rdImg, t.clientX, t.clientY);
            if (r) {
              rdPendingMove = r;
              if (!rdDragMoveTimer) rdDragMoveTimer = setTimeout(flushRdMove, 32);
            }
          }
        } else if (rdZoom > 1.02) {
          rdPanX += dx;
          rdPanY += dy;
          applyRdTransform();
        }
      } else if (e.touches.length >= 2) {
        const t0 = e.touches[0], t1 = e.touches[1];
        const dist = Math.hypot(t1.clientX - t0.clientX, t1.clientY - t0.clientY) || 1;
        const midX = (t0.clientX + t1.clientX) / 2;
        const midY = (t0.clientY + t1.clientY) / 2;
        const distStep = Math.abs(dist - rdTwoLastDist);
        const totalScaleDelta = Math.abs(dist / rdPinchStartDist - 1);
        const dMidX = midX - rdTwoLastMidX;
        const dMidY = midY - rdTwoLastMidY;
        rdTwoLastDist = dist;
        rdTwoLastMidX = midX;
        rdTwoLastMidY = midY;

        if (totalScaleDelta > 0.08 || distStep > 7) {
          rdZoom = Math.max(1, Math.min(4, rdPinchStartZoom * (dist / rdPinchStartDist)));
          rdPanX += dMidX;
          rdPanY += dMidY;
          applyRdTransform();
        } else if (Math.abs(dMidY) > 2) {
          const r = computeImageRatio(rdImg, midX, midY);
          if (r) {
            rdScrollPoint = r;
            rdScrollAccum += dMidY * 5.5;
            if (!rdScrollTimer) rdScrollTimer = setTimeout(flushRdScroll, 38);
          }
        }
      }
    }, { passive: false });

    rdStage.addEventListener('touchend', (e) => {
      e.preventDefault();
      clearTimeout(rdLongTimer);
      if (e.touches.length === 0) {
        if (rdDraggingRemote) {
          rdDraggingRemote = false;
          if (rdDragMoveTimer) { clearTimeout(rdDragMoveTimer); rdDragMoveTimer = null; }
          rdPendingMove = null;
          const r = computeImageRatio(rdImg, rdLastX, rdLastY);
          if (r) sendAbsMouse('abs-up', { xRatio: r.xRatio, yRatio: r.yRatio, button: 'left' }).catch(() => {});
        } else if (!rdTwoActive && !rdLongFired && rdMovedDist < 12 && (Date.now() - rdStartTime) < 380) {
          const now = Date.now();
          const cx = rdStartX, cy = rdStartY;
          if (rdLastTap && (now - rdLastTap.t) < 260 && Math.hypot(cx - rdLastTap.x, cy - rdLastTap.y) < 34) {
            clearTimeout(rdTapTimer);
            rdLastTap = null;
            fireRdClick(cx, cy, 'double');
          } else {
            rdLastTap = { x: cx, y: cy, t: now };
            clearTimeout(rdTapTimer);
            rdTapTimer = setTimeout(() => {
              rdLastTap = null;
              fireRdClick(cx, cy, 'left');
            }, 215);
          }
        }
        rdTwoActive = false;
      }
    }, { passive: false });

    rdStage.addEventListener('click', (e) => {
      if (Date.now() - rdLastTouchAt < 700) return;
      fireRdClick(e.clientX, e.clientY, 'left');
    });
  }

  // ---- MONECT-STYLE MACRO PAD (MEDIEN, PRÄSI, BROWSER, NUMPAD, DESKTOPS) ----
  let activeMacroTab = 'media';
  const macroNames = { media: 'Medien', pres: 'Präsentation', browser: 'Browser', numpad: 'Numpad', desktops: 'Desktops' };
  document.querySelectorAll('[data-macro-tab]').forEach(btn => {
    btn.addEventListener('click', () => {
      vibrate(10);
      activeMacroTab = btn.dataset.macroTab;
      document.querySelectorAll('[data-macro-tab]').forEach(b => b.classList.toggle('active', b === btn));
      document.querySelectorAll('.macro-pane').forEach(p => p.classList.toggle('active', p.id === 'macro-' + activeMacroTab));
      const badge = document.getElementById('macroModeBadge');
      if (badge) badge.textContent = macroNames[activeMacroTab] || activeMacroTab;
    });
  });

  // Präsi Timer & Hardware Volume Keys for Slides
  let presSeconds = 0;
  let presTimerInt = null;
  let presVolKeysActive = false;
  function renderPresTimer() {
    const el = document.getElementById('presTimerVal');
    if (!el) return;
    const m = String(Math.floor(presSeconds / 60)).padStart(2, '0');
    const s = String(presSeconds % 60).padStart(2, '0');
    el.textContent = m + ':' + s;
  }
  const btnPresTimerToggle = document.getElementById('btnPresTimerToggle');
  if (btnPresTimerToggle) {
    btnPresTimerToggle.addEventListener('click', () => {
      vibrate(12);
      if (presTimerInt) {
        clearInterval(presTimerInt);
        presTimerInt = null;
        btnPresTimerToggle.textContent = '▶ Start';
      } else {
        presTimerInt = setInterval(() => { presSeconds++; renderPresTimer(); }, 1000);
        btnPresTimerToggle.textContent = '⏸ Pause';
      }
    });
  }
  const btnPresTimerReset = document.getElementById('btnPresTimerReset');
  if (btnPresTimerReset) {
    btnPresTimerReset.addEventListener('click', () => {
      vibrate(10);
      if (presTimerInt) { clearInterval(presTimerInt); presTimerInt = null; }
      presSeconds = 0;
      renderPresTimer();
      if (btnPresTimerToggle) btnPresTimerToggle.textContent = '▶ Start';
    });
  }
  const btnPresVolKeys = document.getElementById('btnPresVolKeys');
  if (btnPresVolKeys) {
    if (!isNativeAndroidApp) {
      const row = document.getElementById('presVolKeyRow');
      if (row) row.style.display = 'none';
    }
    btnPresVolKeys.addEventListener('click', () => {
      vibrate(14);
      presVolKeysActive = !presVolKeysActive;
      btnPresVolKeys.textContent = presVolKeysActive ? 'Aktiv' : 'Aus';
      btnPresVolKeys.classList.toggle('active', presVolKeysActive);
      try {
        if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.setVolumeKeyMode === 'function') {
          if (presVolKeysActive) {
            window.DeskPulseAndroid.setVolumeKeyMode('slides');
          } else {
            const pcVol = window.DeskPulseAndroid.getVolumeRockerPc && window.DeskPulseAndroid.getVolumeRockerPc();
            window.DeskPulseAndroid.setVolumeKeyMode(pcVol ? 'pc-volume' : 'off');
          }
        }
      } catch {}
      showToast(presVolKeysActive ? 'Lautstärketasten steuern jetzt Folien' : 'Folien-Tasten deaktiviert');
    });
  }

  // Browser Quick URL Opener
  const browserUrlInput = document.getElementById('browserUrlInput');
  async function openRemoteBrowserUrl() {
    if (!browserUrlInput) return;
    let url = browserUrlInput.value.trim();
    if (!url) return showToast('Bitte URL eingeben', true);
    if (!new RegExp('^https?://', 'i').test(url)) url = 'https://' + url;
    try {
      await api('/api/open-url', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ url }),
      });
      browserUrlInput.value = '';
      vibrate(16);
      showToast('URL am PC geöffnet');
    } catch (e) { showToast(e.message, true); }
  }
  const btnOpenBrowserUrl = document.getElementById('btnOpenBrowserUrl');
  if (btnOpenBrowserUrl) btnOpenBrowserUrl.addEventListener('click', openRemoteBrowserUrl);
  if (browserUrlInput) browserUrlInput.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); openRemoteBrowserUrl(); } });

  const kbTextInput = document.getElementById('kbTextInput');
  async function sendKbText() {
    const text = kbTextInput.value;
    if (!text) return;
    try {
      await api('/api/keyboard', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ text }) });
      kbTextInput.value = '';
      vibrate(15);
    } catch (e) { showToast(e.message, true); }
  }
  document.getElementById('btnKbSend').addEventListener('click', sendKbText);
  kbTextInput.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); sendKbText(); } });
  document.querySelectorAll('[data-key]').forEach(btn => {
    btn.addEventListener('click', () => {
      vibrate(12);
      api('/api/keyboard', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ key: btn.dataset.key }) }).catch(e => showToast(e.message, true));
    });
  });

  // ---- APPS & WINDOWS ----
  async function loadAppsAndWindows() {
    try {
      const d = await api('/api/apps');
      const grid = document.getElementById('pinnedAppsGrid');
      grid.innerHTML = '';
      (d.pinned || []).forEach(app => {
        const b = document.createElement('button');
        b.className = 'app-tile';
        b.innerHTML = '<span>🚀</span><span></span>';
        b.children[1].textContent = app.name;
        b.addEventListener('click', async () => {
          vibrate(18);
          await api('/api/launch-app', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ path: app.path }) });
          showToast('Starte ' + app.name);
          setTimeout(loadAppsAndWindows, 1200);
        });
        grid.appendChild(b);
      });
      if (!grid.children.length) grid.innerHTML = '<div class="muted" style="grid-column:1/-1;text-align:center">Keine angehefteten Apps.</div>';

      const wList = document.getElementById('runningWinList');
      const wins = d.windows || [];
      document.getElementById('winCountBadge').textContent = String(wins.length);
      wList.innerHTML = '';
      wins.forEach(w => {
        const row = document.createElement('div');
        row.className = 'file-item';
        const meta = document.createElement('div');
        meta.className = 'file-meta';
        meta.innerHTML = '<div class="file-name"></div><div class="file-sub"></div>';
        meta.querySelector('.file-name').textContent = w.title;
        meta.querySelector('.file-sub').textContent = w.name;
        const fBtn = document.createElement('button');
        fBtn.className = 'btn-mini'; fBtn.textContent = 'Fokus';
        fBtn.addEventListener('click', async () => {
          vibrate(14);
          await api('/api/focus-window', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ hwnd: w.hwnd }) });
          showToast('Aktiviert: ' + w.name);
        });
        const cBtn = document.createElement('button');
        cBtn.className = 'btn-mini danger'; cBtn.textContent = '×';
        cBtn.addEventListener('click', async () => {
          vibrate(18);
          await api('/api/close-window', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ hwnd: w.hwnd }) });
          row.remove();
          showToast('Geschlossen: ' + w.name);
        });
        row.appendChild(meta); row.appendChild(fBtn); row.appendChild(cBtn);
        wList.appendChild(row);
      });
      if (!wins.length) wList.innerHTML = '<div class="muted" style="text-align:center;padding:10px 0">Keine offenen Fenster erkannt.</div>';
    } catch (e) { showToast(e.message, true); }
  }
  document.getElementById('btnRefreshApps').addEventListener('click', loadAppsAndWindows);

  // ---- REMOTE PC TASK-MANAGER ----
  let taskSort = 'cpu';
  let taskAutoRefresh = false;
  let taskSearchTimer = null;
  let pendingKillPid = 0;
  let pendingKillTimer = null;

  async function loadTasks(silent) {
    if (!features.remoteControl) return;
    const listEl = document.getElementById('taskList');
    const badgeEl = document.getElementById('taskCountBadge');
    const searchEl = document.getElementById('taskSearchInput');
    if (!listEl) return;
    const q = searchEl ? searchEl.value.trim() : '';
    try {
      const params = new URLSearchParams({ sort: taskSort, limit: '60' });
      if (q) params.set('q', q);
      const res = await api('/api/tasks?' + params.toString());
      const tasks = Array.isArray(res.tasks) ? res.tasks : (Array.isArray(res.processes) ? res.processes : []);
      if (badgeEl) badgeEl.textContent = String(tasks.length);
      listEl.innerHTML = '';
      if (!tasks.length) {
        listEl.innerHTML = '<div class="muted" style="text-align:center;padding:10px 0">Keine Prozesse gefunden.</div>';
        return;
      }
      tasks.forEach(t => {
        const pid = Number(t.pid) || 0;
        const cpuVal = typeof t.cpuPercent === 'number' ? t.cpuPercent : (typeof t.cpu === 'number' ? t.cpu : 0);
        const ramVal = typeof t.ramMb === 'number' ? t.ramMb : (typeof t.memMb === 'number' ? t.memMb : (typeof t.memoryMb === 'number' ? t.memoryMb : (typeof t.workingSetMb === 'number' ? t.workingSetMb : 0)));
        const winTitle = t.windowTitle || t.title || '';
        const hasWin = Boolean(t.hasWindow || t.hwnd || winTitle);
        const isProtected = Boolean(t.protected || t.isSystem);

        const row = document.createElement('div');
        row.className = 'file-item';
        const meta = document.createElement('div');
        meta.className = 'file-meta';
        const nm = document.createElement('div');
        nm.className = 'file-name';
        nm.textContent = t.name || ('PID ' + pid);
        const sub = document.createElement('div');
        sub.className = 'file-sub';
        sub.textContent = 'PID ' + pid + (winTitle ? (' · ' + winTitle) : '');
        const badges = document.createElement('div');
        badges.className = 'task-badges';
        const cpuPill = document.createElement('span');
        cpuPill.className = 't-pill' + (cpuVal >= 25 ? ' hot' : '');
        cpuPill.textContent = 'CPU ' + Number(cpuVal || 0).toFixed(1) + '%';
        const ramPill = document.createElement('span');
        ramPill.className = 't-pill ram';
        ramPill.textContent = Math.round(Number(ramVal || 0)) + ' MB';
        badges.appendChild(cpuPill);
        badges.appendChild(ramPill);
        meta.appendChild(nm);
        meta.appendChild(sub);
        meta.appendChild(badges);
        row.appendChild(meta);

        const acts = document.createElement('div');
        acts.className = 'fs-actions';
        if (hasWin) {
          const fBtn = document.createElement('button');
          fBtn.type = 'button';
          fBtn.className = 'btn-mini';
          fBtn.textContent = 'Fokus';
          fBtn.addEventListener('click', async () => {
            vibrate(14);
            try {
              await api('/api/tasks/focus', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ pid, hwnd: Number(t.hwnd) || 0 }),
              });
              showToast('Fokus: ' + (t.name || pid));
            } catch (e) { showToast(e.message, true); }
          });
          acts.appendChild(fBtn);
        }

        const kBtn = document.createElement('button');
        kBtn.type = 'button';
        kBtn.className = 'btn-mini danger';
        if (isProtected) {
          kBtn.disabled = true;
          kBtn.textContent = '🛡️';
          kBtn.title = 'Geschützter Systemprozess';
        } else {
          kBtn.textContent = (pendingKillPid === pid) ? 'Sicher?' : 'Beenden';
          kBtn.addEventListener('click', async () => {
            if (pendingKillPid !== pid) {
              pendingKillPid = pid;
              clearTimeout(pendingKillTimer);
              kBtn.textContent = 'Sicher?';
              vibrate(20);
              showToast('Nochmal tippen zum Beenden: ' + (t.name || pid), true);
              pendingKillTimer = setTimeout(() => {
                if (pendingKillPid === pid) {
                  pendingKillPid = 0;
                  kBtn.textContent = 'Beenden';
                }
              }, 3500);
              return;
            }
            pendingKillPid = 0;
            clearTimeout(pendingKillTimer);
            vibrate(28);
            try {
              await api('/api/tasks/kill', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ pid, force: true }),
              });
              row.remove();
              showToast('Beendet: ' + (t.name || ('PID ' + pid)));
              setTimeout(() => loadTasks(true), 600);
            } catch (e) {
              kBtn.textContent = 'Beenden';
              showToast(e.message, true);
            }
          });
        }
        acts.appendChild(kBtn);
        row.appendChild(acts);
        listEl.appendChild(row);
      });
    } catch (e) {
      if (!silent) showToast(e.message, true);
      listEl.innerHTML = '<div class="muted" style="text-align:center;padding:10px 0">Fehler beim Laden: ' + e.message + '</div>';
    }
  }
  const btnRefreshTasks = document.getElementById('btnRefreshTasks');
  if (btnRefreshTasks) btnRefreshTasks.addEventListener('click', () => { vibrate(12); loadTasks(false); });
  const btnTaskAutoRefresh = document.getElementById('btnTaskAutoRefresh');
  if (btnTaskAutoRefresh) {
    btnTaskAutoRefresh.addEventListener('click', () => {
      vibrate(10);
      taskAutoRefresh = !taskAutoRefresh;
      btnTaskAutoRefresh.classList.toggle('active', taskAutoRefresh);
      btnTaskAutoRefresh.textContent = taskAutoRefresh ? '🔄 Auto An' : '🔄 Auto';
      if (taskAutoRefresh) loadTasks(true);
    });
  }
  document.querySelectorAll('[data-task-sort]').forEach(btn => {
    btn.addEventListener('click', () => {
      vibrate(10);
      taskSort = btn.dataset.taskSort;
      document.querySelectorAll('[data-task-sort]').forEach(b => b.classList.toggle('active', b === btn));
      loadTasks(false);
    });
  });
  const taskSearchInput = document.getElementById('taskSearchInput');
  if (taskSearchInput) {
    taskSearchInput.addEventListener('input', () => {
      clearTimeout(taskSearchTimer);
      taskSearchTimer = setTimeout(() => loadTasks(true), 280);
    });
  }
  setInterval(() => {
    if (taskAutoRefresh && activeTab === 'apps' && !document.hidden) loadTasks(true);
  }, 4000);

  // ---- REMOTE PC FILE EXPLORER & IMAGE LIGHTBOX ----
  let fsRootsLoaded = false;
  let fsCurrentPath = '';
  let fsParentPath = '';
  let fsSort = 'name';
  let fsFilterTimer = null;
  let lbDownloadUrl = '';
  let lbDownloadName = '';
  let lbDownloadMime = '';

  const imgLightbox = document.getElementById('imgLightbox');
  const imgLbImg = document.getElementById('imgLbImg');
  const imgLbName = document.getElementById('imgLbName');

  function triggerFileDownload(relUrl, fileName, mimeType) {
    try {
      if (isNativeAndroidApp && window.DeskPulseAndroid && typeof window.DeskPulseAndroid.downloadFile === 'function') {
        window.DeskPulseAndroid.downloadFile(relUrl, fileName || 'datei', mimeType || 'application/octet-stream');
        showToast('Download gestartet: ' + (fileName || 'Datei'));
        return;
      }
    } catch {}
    const a = document.createElement('a');
    a.href = relUrl;
    if (fileName) a.setAttribute('download', fileName);
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
  }

  function openImageLightbox(urlInline, urlDownload, fileName, mimeType) {
    if (!imgLightbox || !imgLbImg) return;
    lbDownloadUrl = urlDownload;
    lbDownloadName = fileName || 'bild.jpg';
    lbDownloadMime = mimeType || 'image/jpeg';
    if (imgLbName) imgLbName.textContent = lbDownloadName;
    imgLbImg.src = urlInline;
    imgLightbox.classList.add('show');
  }
  function closeImageLightbox() {
    if (!imgLightbox) return;
    imgLightbox.classList.remove('show');
    if (imgLbImg) imgLbImg.src = '';
  }
  const imgLbClose = document.getElementById('imgLbClose');
  if (imgLbClose) imgLbClose.addEventListener('click', closeImageLightbox);
  const imgLbDownload = document.getElementById('imgLbDownload');
  if (imgLbDownload) imgLbDownload.addEventListener('click', () => { vibrate(14); triggerFileDownload(lbDownloadUrl, lbDownloadName, lbDownloadMime); });
  if (imgLightbox) imgLightbox.addEventListener('click', (e) => { if (e.target === imgLightbox) closeImageLightbox(); });

  function isImageFilename(name) {
    const lower = String(name || '').toLowerCase();
    return lower.endsWith('.png') || lower.endsWith('.jpg') || lower.endsWith('.jpeg') || lower.endsWith('.gif') || lower.endsWith('.webp') || lower.endsWith('.bmp') || lower.endsWith('.svg');
  }
  function getFileIcon(name) {
    const l = String(name || '').toLowerCase();
    if (isImageFilename(l)) return '🖼️';
    if (l.endsWith('.mp4') || l.endsWith('.mkv') || l.endsWith('.mov') || l.endsWith('.webm') || l.endsWith('.avi')) return '🎬';
    if (l.endsWith('.mp3') || l.endsWith('.wav') || l.endsWith('.flac') || l.endsWith('.ogg')) return '🎵';
    if (l.endsWith('.zip') || l.endsWith('.rar') || l.endsWith('.7z') || l.endsWith('.tar') || l.endsWith('.gz')) return '📦';
    if (l.endsWith('.pdf')) return '📕';
    if (l.endsWith('.doc') || l.endsWith('.docx') || l.endsWith('.txt') || l.endsWith('.md')) return '📝';
    if (l.endsWith('.xls') || l.endsWith('.xlsx') || l.endsWith('.csv')) return '📊';
    if (l.endsWith('.ppt') || l.endsWith('.pptx')) return '📽️';
    if (l.endsWith('.exe') || l.endsWith('.msi')) return '⚙️';
    return '📄';
  }

  function renderFsBreadcrumbs(curPath) {
    const wrap = document.getElementById('fsBreadcrumb');
    if (!wrap) return;
    wrap.innerHTML = '';
    if (!curPath) {
      wrap.innerHTML = '<span class="muted">Kein Ordner gewählt</span>';
      return;
    }
    const bs = String.fromCharCode(92);
    const norm = curPath.replace(new RegExp('/', 'g'), bs);
    const rawParts = norm.split(bs).filter(Boolean);
    let acc = '';
    rawParts.forEach((part, idx) => {
      if (idx === 0 && part.endsWith(':')) {
        acc = part + bs;
      } else if (idx === 0) {
        acc = part;
      } else {
        acc = acc.endsWith(bs) ? (acc + part) : (acc + bs + part);
      }
      if (idx > 0) {
        const sep = document.createElement('span');
        sep.className = 'fs-sep';
        sep.textContent = '›';
        wrap.appendChild(sep);
      }
      const target = acc;
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'fs-crumb';
      b.textContent = part;
      b.addEventListener('click', () => { vibrate(10); loadFsList(target); });
      wrap.appendChild(b);
    });
    wrap.scrollLeft = wrap.scrollWidth;
  }

  async function loadFsRoots() {
    if (!features.fileDrop) return;
    const qWrap = document.getElementById('fsQuickChips');
    const dWrap = document.getElementById('fsDriveChips');
    if (!qWrap || !dWrap) return;
    try {
      const res = await api('/api/fs/roots');
      const quick = Array.isArray(res.quick) ? res.quick : (Array.isArray(res.folders) ? res.folders : (Array.isArray(res.shortcuts) ? res.shortcuts : []));
      const drives = Array.isArray(res.drives) ? res.drives : [];
      qWrap.innerHTML = '';
      quick.forEach(item => {
        const b = document.createElement('button');
        b.type = 'button';
        b.className = 'chip' + (fsCurrentPath && item.path && fsCurrentPath.toLowerCase() === item.path.toLowerCase() ? ' active' : '');
        b.textContent = (item.icon ? (item.icon + ' ') : '📁 ') + (item.label || item.name || item.id);
        b.addEventListener('click', () => { vibrate(12); loadFsList(item.path); });
        qWrap.appendChild(b);
      });
      dWrap.innerHTML = '';
      drives.forEach(drv => {
        const b = document.createElement('button');
        b.type = 'button';
        const dPath = drv.path || (drv.letter ? (drv.letter + ':' + String.fromCharCode(92)) : '');
        b.className = 'chip' + (fsCurrentPath && dPath && fsCurrentPath.toLowerCase() === dPath.toLowerCase() ? ' active' : '');
        let freeTxt = '';
        if (typeof drv.freeGb === 'number') freeTxt = ' · ' + drv.freeGb.toFixed(0) + ' GB frei';
        else if (typeof drv.freeBytes === 'number' && drv.freeBytes > 0) freeTxt = ' · ' + Math.round(drv.freeBytes / 1073741824) + ' GB frei';
        b.textContent = '💾 ' + (drv.label || drv.name || drv.letter || dPath) + freeTxt;
        b.addEventListener('click', () => { vibrate(12); loadFsList(dPath); });
        dWrap.appendChild(b);
      });
      fsRootsLoaded = true;
      if (!fsCurrentPath && quick.length && quick[0].path) {
        loadFsList(quick[0].path);
      } else if (!fsCurrentPath && drives.length) {
        const firstDrv = drives[0].path || (drives[0].letter ? (drives[0].letter + ':' + String.fromCharCode(92)) : '');
        if (firstDrv) loadFsList(firstDrv);
      }
    } catch (e) {
      qWrap.innerHTML = '<span class="muted">Roots Fehler: ' + e.message + '</span>';
    }
  }

  async function loadFsList(dirPath) {
    if (!features.fileDrop) return;
    const listEl = document.getElementById('fsEntryList');
    const upBtn = document.getElementById('btnFsUp');
    const countBadge = document.getElementById('fsCountBadge');
    const filterEl = document.getElementById('fsFilterInput');
    if (!listEl) return;
    const q = filterEl ? filterEl.value.trim() : '';
    listEl.innerHTML = '<div class="muted" style="text-align:center;padding:12px 0">Lade Ordner…</div>';
    try {
      const params = new URLSearchParams({ path: dirPath || '', sort: fsSort });
      if (q) params.set('q', q);
      const res = await api('/api/fs/list?' + params.toString());
      fsCurrentPath = res.path || dirPath || '';
      fsParentPath = res.parent || res.parentPath || '';
      if (upBtn) upBtn.disabled = !fsParentPath;
      renderFsBreadcrumbs(fsCurrentPath);

      const entries = Array.isArray(res.entries) ? res.entries : (Array.isArray(res.items) ? res.items : []);
      if (countBadge) countBadge.textContent = String(entries.length);
      listEl.innerHTML = '';
      if (!entries.length) {
        listEl.innerHTML = '<div class="muted" style="text-align:center;padding:12px 0">Ordner ist leer.</div>';
        return;
      }

      entries.forEach(entry => {
        const isDir = Boolean(entry.isDir || entry.isDirectory || entry.type === 'dir' || entry.type === 'directory');
        const row = document.createElement('div');
        row.className = 'file-item' + (isDir ? ' fs-row-dir' : '');
        const meta = document.createElement('div');
        meta.className = 'file-meta';
        const nm = document.createElement('div');
        nm.className = 'file-name';
        nm.textContent = (isDir ? '📁 ' : (getFileIcon(entry.name) + ' ')) + (entry.name || '');
        const sub = document.createElement('div');
        sub.className = 'file-sub';
        const mtimeVal = entry.mtimeMs || entry.mtime || entry.modifiedAt;
        const dtStr = mtimeVal ? new Date(mtimeVal).toLocaleDateString('de-DE') : '';
        sub.textContent = isDir ? (dtStr || 'Ordner') : (formatSize(Number(entry.size) || 0) + (dtStr ? (' · ' + dtStr) : ''));
        meta.appendChild(nm);
        meta.appendChild(sub);
        row.appendChild(meta);

        if (isDir) {
          const arrow = document.createElement('span');
          arrow.className = 'muted';
          arrow.textContent = '›';
          arrow.style.fontSize = '18px';
          arrow.style.padding = '0 4px';
          row.appendChild(arrow);
          row.addEventListener('click', () => { vibrate(10); loadFsList(entry.path); });
        } else {
          const acts = document.createElement('div');
          acts.className = 'fs-actions';
          const dlUrl = '/api/fs/download?token=' + encodeURIComponent(TOKEN) + '&path=' + encodeURIComponent(entry.path);
          if (isImageFilename(entry.name)) {
            const viewBtn = document.createElement('button');
            viewBtn.type = 'button';
            viewBtn.className = 'btn-mini';
            viewBtn.textContent = '👁️';
            viewBtn.title = 'Vorschau';
            viewBtn.addEventListener('click', () => {
              vibrate(10);
              openImageLightbox(dlUrl + '&inline=1', dlUrl, entry.name, entry.mimeType || 'image/jpeg');
            });
            acts.appendChild(viewBtn);
          }
          const dlBtn = document.createElement('button');
          dlBtn.type = 'button';
          dlBtn.className = 'btn-mini';
          dlBtn.textContent = '⬇ Laden';
          dlBtn.addEventListener('click', () => {
            vibrate(14);
            triggerFileDownload(dlUrl, entry.name, entry.mimeType || 'application/octet-stream');
          });
          acts.appendChild(dlBtn);

          if (features.remoteControl) {
            const openBtn = document.createElement('button');
            openBtn.type = 'button';
            openBtn.className = 'btn-mini';
            openBtn.textContent = '▶ PC';
            openBtn.addEventListener('click', async () => {
              vibrate(14);
              try {
                await api('/api/fs/open', {
                  method: 'POST',
                  headers: { 'Content-Type': 'application/json' },
                  body: JSON.stringify({ path: entry.path, reveal: false }),
                });
                showToast('Am PC geöffnet: ' + entry.name);
              } catch (e) { showToast(e.message, true); }
            });
            acts.appendChild(openBtn);
          }
          row.appendChild(acts);
        }
        listEl.appendChild(row);
      });
    } catch (e) {
      listEl.innerHTML = '<div class="muted" style="text-align:center;padding:12px 0">Fehler: ' + e.message + '</div>';
    }
  }

  function ensureFsLoaded() {
    if (!fsRootsLoaded) loadFsRoots();
  }
  const btnFsUp = document.getElementById('btnFsUp');
  if (btnFsUp) btnFsUp.addEventListener('click', () => { if (fsParentPath) { vibrate(10); loadFsList(fsParentPath); } });
  const btnFsRefresh = document.getElementById('btnFsRefresh');
  if (btnFsRefresh) btnFsRefresh.addEventListener('click', () => { vibrate(10); loadFsRoots(); if (fsCurrentPath) loadFsList(fsCurrentPath); });
  const fsFilterInput = document.getElementById('fsFilterInput');
  if (fsFilterInput) {
    fsFilterInput.addEventListener('input', () => {
      clearTimeout(fsFilterTimer);
      fsFilterTimer = setTimeout(() => { if (fsCurrentPath) loadFsList(fsCurrentPath); }, 260);
    });
  }
  document.querySelectorAll('[data-fs-sort]').forEach(btn => {
    btn.addEventListener('click', () => {
      vibrate(10);
      fsSort = btn.dataset.fsSort;
      document.querySelectorAll('[data-fs-sort]').forEach(b => b.classList.toggle('active', b === btn));
      if (fsCurrentPath) loadFsList(fsCurrentPath);
    });
  });

  // ---- ANDROID HARDWARE BACK & PRESENTATION SLIDE HOOKS ----
  window.__dpOnAndroidBack = () => {
    if (imgLightbox && imgLightbox.classList.contains('show')) {
      closeImageLightbox();
      return true;
    }
    if (rdOpen) {
      closeRdOverlay();
      return true;
    }
    if (activeTab === 'files' && fsParentPath) {
      loadFsList(fsParentPath);
      return true;
    }
    return false;
  };

  window.__dpOnSlideKey = (dir) => {
    const isNext = (dir === 'next' || dir === 'right' || dir === 'forward' || Number(dir) > 0);
    const key = isNext ? 'right' : 'left';
    vibrate(14);
    api('/api/keyboard', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ key }),
    }).catch(() => {});
    showToast(isNext ? '▶ Nächste Folie' : '◀ Vorherige Folie');
    return true;
  };

  // ---- CLIPBOARD & FILES ----
  function renderPcClipboard(text, updatedAt) {
    currentPcClipboard = text || '';
    const box = document.getElementById('pcClipBox');
    box.textContent = currentPcClipboard || 'PC-Zwischenablage ist leer.';
    box.classList.toggle('empty', !currentPcClipboard);
    if (updatedAt) document.getElementById('clipUpdated').textContent = new Date(updatedAt).toLocaleTimeString('de-DE', { hour:'2-digit', minute:'2-digit' });
  }
  async function refreshClipboard() {
    if (!features.clipboardSync) return;
    try { const d = await api('/api/clipboard'); renderPcClipboard(d.text, d.updatedAt); } catch {}
  }
  async function copyTextFallback(text) {
    if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.copyClipboard === 'function') {
      try { if (window.DeskPulseAndroid.copyClipboard(text) !== false) return true; } catch {}
    }
    if (navigator.clipboard && navigator.clipboard.writeText) {
      try { await navigator.clipboard.writeText(text); return true; } catch {}
    }
    const ta = document.createElement('textarea');
    ta.value = text; ta.style.position = 'fixed'; ta.style.opacity = '0';
    document.body.appendChild(ta); ta.select();
    let ok = false; try { ok = document.execCommand('copy'); } catch {}
    document.body.removeChild(ta);
    return ok;
  }
  document.getElementById('btnCopyPcClip').addEventListener('click', async () => {
    if (!currentPcClipboard) return showToast('Zwischenablage ist leer', true);
    const ok = await copyTextFallback(currentPcClipboard);
    vibrate(18);
    showToast(ok ? 'Kopiert!' : 'Kopieren fehlgeschlagen', !ok);
  });
  document.getElementById('btnRefreshClip').addEventListener('click', refreshClipboard);
  document.getElementById('btnPastePhone').addEventListener('click', async () => {
    try {
      if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.readClipboard === 'function') {
        document.getElementById('phoneClipInput').value = window.DeskPulseAndroid.readClipboard() || '';
        return showToast('Eingefügt');
      }
      if (navigator.clipboard && navigator.clipboard.readText) {
        document.getElementById('phoneClipInput').value = await navigator.clipboard.readText();
        return showToast('Eingefügt');
      }
    } catch {}
    showToast('Bitte im Feld lange tippen → Einfügen', true);
  });
  document.getElementById('btnSendClip').addEventListener('click', async () => {
    const text = document.getElementById('phoneClipInput').value;
    if (!text) return showToast('Bitte Text eingeben', true);
    try {
      await api('/api/clipboard', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ text, deviceId, deviceName: deviceNameInput.value.trim() }) });
      vibrate(20);
      showToast('An PC gesendet');
    } catch (e) { showToast(e.message, true); }
  });

  function formatSize(bytes) {
    if (bytes < 1024) return bytes + ' B';
    if (bytes < 1048576) return (bytes / 1024).toFixed(1) + ' KB';
    if (bytes < 1073741824) return (bytes / 1048576).toFixed(2) + ' MB';
    return (bytes / 1073741824).toFixed(2) + ' GB';
  }
  function renderPcFiles(files) {
    const list = document.getElementById('pcFilesList');
    if (!files || !files.length) {
      list.innerHTML = '<div class="muted" style="text-align:center;padding:10px 0">Keine Dateien vom PC freigegeben.</div>';
      return;
    }
    list.innerHTML = '';
    files.forEach(f => {
      const row = document.createElement('div'); row.className = 'file-item';
      row.innerHTML = '<div class="file-meta"><div class="file-name"></div><div class="file-sub"></div></div>';
      row.querySelector('.file-name').textContent = f.name;
      row.querySelector('.file-sub').textContent = formatSize(f.size);
      const dlUrl = '/api/download/' + encodeURIComponent(f.id) + '?token=' + encodeURIComponent(TOKEN);
      const dl = document.createElement('a');
      dl.className = 'btn-mini'; dl.textContent = '⬇ Laden';
      dl.href = dlUrl;
      dl.setAttribute('download', f.name);
      dl.addEventListener('click', (ev) => {
        if (isNativeAndroidApp && window.DeskPulseAndroid && typeof window.DeskPulseAndroid.downloadFile === 'function') {
          ev.preventDefault();
          vibrate(14);
          triggerFileDownload(dlUrl, f.name, 'application/octet-stream');
        }
      });
      row.appendChild(dl);
      list.appendChild(row);
    });
  }
  async function refreshPcFiles() {
    if (!features.fileDrop) return;
    try { const d = await api('/api/pc-files'); renderPcFiles(d.files || []); } catch {}
  }
  function uploadSingleFile(file) {
    return new Promise((resolve, reject) => {
      if (file.size > 50 * 1024 * 1024) return reject(new Error(file.name + ' > 50 MB'));
      const wrap = document.getElementById('uploadProgressWrap');
      wrap.classList.add('show');
      document.getElementById('uploadProgressLabel').textContent = 'Sende: ' + file.name;
      const xhr = new XMLHttpRequest();
      xhr.open('POST', '/api/upload', true);
      xhr.setRequestHeader('X-DP-Token', TOKEN);
      xhr.setRequestHeader('X-File-Name', encodeURIComponent(file.name || ('foto_' + Date.now() + '.jpg')));
      xhr.setRequestHeader('X-Device-Name', encodeURIComponent(deviceNameInput.value.trim() || defaultDeviceName()));
      xhr.setRequestHeader('Content-Type', file.type || 'application/octet-stream');
      xhr.upload.onprogress = (ev) => {
        if (ev.lengthComputable) {
          const p = Math.round((ev.loaded / ev.total) * 100);
          document.getElementById('uploadProgressPct').textContent = p + '%';
          document.getElementById('uploadProgressFill').style.width = p + '%';
        }
      };
      xhr.onload = () => {
        try {
          const res = JSON.parse(xhr.responseText || '{}');
          if (xhr.status >= 200 && xhr.status < 300 && res.ok) resolve(res.file);
          else reject(new Error(res.error || ('Fehler ' + xhr.status)));
        } catch { reject(new Error('Ungültige Antwort')); }
      };
      xhr.onerror = () => reject(new Error('Netzwerkfehler'));
      xhr.send(file);
    });
  }
  async function handleFiles(fileList) {
    const files = Array.from(fileList || []);
    if (!files.length) return;
    const ul = document.getElementById('uploadedList');
    let okCount = 0;
    for (const file of files) {
      try {
        const saved = await uploadSingleFile(file);
        okCount++;
        const item = document.createElement('div');
        item.className = 'file-item';
        item.innerHTML = '<div class="file-meta"><div class="file-name"></div><div class="file-sub"></div></div><span class="badge ok">Gesendet</span>';
        item.querySelector('.file-name').textContent = saved.name;
        item.querySelector('.file-sub').textContent = formatSize(saved.size) + ' • auf PC gespeichert';
        ul.prepend(item);
      } catch (e) { showToast(e.message, true); }
    }
    setTimeout(() => document.getElementById('uploadProgressWrap').classList.remove('show'), 800);
    if (okCount > 0) { vibrate([20, 40, 20]); showToast(okCount + ' Datei(en) gesendet!'); }
  }
  const inputFiles = document.getElementById('inputFiles');
  const inputCamera = document.getElementById('inputCamera');
  document.getElementById('btnPickFiles').addEventListener('click', () => inputFiles.click());
  document.getElementById('btnTakePhoto').addEventListener('click', () => inputCamera.click());
  inputFiles.addEventListener('change', () => { handleFiles(inputFiles.files); inputFiles.value = ''; });
  inputCamera.addEventListener('change', () => { handleFiles(inputCamera.files); inputCamera.value = ''; });
  document.getElementById('btnRefreshFiles').addEventListener('click', refreshPcFiles);

  // ---- MOBILE AI & NOTIFY & STATUS ----
  const aiLog = document.getElementById('aiLog');
  const aiPromptInput = document.getElementById('aiPromptInput');
  const btnAiScreenVision = document.getElementById('btnAiScreenVision');
  let aiIncludeScreen = true;
  if (btnAiScreenVision) {
    btnAiScreenVision.addEventListener('click', () => {
      aiIncludeScreen = !aiIncludeScreen;
      btnAiScreenVision.classList.toggle('active', aiIncludeScreen);
      btnAiScreenVision.textContent = aiIncludeScreen ? '👁️ PC-Screen' : '👁️ Aus';
      showToast(aiIncludeScreen ? 'KI sieht deinen PC-Bildschirm' : 'Bildschirm-Vision pausiert');
    });
  }
  async function sendAiPrompt() {
    const prompt = aiPromptInput.value.trim();
    if (!prompt) return;
    aiPromptInput.value = '';
    const uDiv = document.createElement('div'); uDiv.className = 'ai-msg user'; uDiv.textContent = prompt;
    aiLog.appendChild(uDiv); aiLog.scrollTop = aiLog.scrollHeight;
    const waitDiv = document.createElement('div'); waitDiv.className = 'ai-msg bot'; waitDiv.textContent = aiIncludeScreen ? '👁️ Analysiere PC-Bildschirm & denke nach…' : '✨ Denke nach…';
    aiLog.appendChild(waitDiv); aiLog.scrollTop = aiLog.scrollHeight;
    try {
      const res = await api('/api/ai', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ prompt, includeScreen: aiIncludeScreen }) });
      waitDiv.textContent = (res && res.answer) || 'Fertig.';
      aiLog.scrollTop = aiLog.scrollHeight;
    } catch (e) { waitDiv.remove(); showToast(e.message, true); }
  }
  document.getElementById('btnAiSend').addEventListener('click', sendAiPrompt);
  aiPromptInput.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); sendAiPrompt(); } });

  function getBatterySnapshot() {
    if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.getBatteryInfo === 'function') {
      try {
        const info = JSON.parse(window.DeskPulseAndroid.getBatteryInfo());
        if (info && typeof info.level === 'number' && info.level >= 0) return { level: Math.round(info.level), charging: !!info.charging };
      } catch {}
    }
    if (!batteryObj) return null;
    return { level: Math.round(batteryObj.level * 100), charging: !!batteryObj.charging };
  }
  function renderBatteryUi() {
    const snap = getBatterySnapshot();
    document.getElementById('batteryValue').textContent = snap ? (snap.level + '%') : 'N/V';
    document.getElementById('chargingValue').textContent = snap ? (snap.charging ? 'Lädt ⚡' : 'Akku') : 'N/V';
  }
  async function sendDeviceStatus(silent) {
    const name = deviceNameInput.value.trim() || defaultDeviceName();
    localStorage.setItem('dp_sync_device_name', name);
    try {
      await api('/api/status', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ deviceId, deviceName: name, battery: getBatterySnapshot() }) });
      if (!silent) showToast('Status gespeichert');
    } catch (e) { if (!silent) showToast(e.message, true); }
  }
  if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.getBatteryInfo === 'function') {
    renderBatteryUi(); sendDeviceStatus(true);
  } else if (navigator.getBattery) {
    navigator.getBattery().then(b => { batteryObj = b; renderBatteryUi(); sendDeviceStatus(true); }).catch(() => renderBatteryUi());
  } else { renderBatteryUi(); }
  document.getElementById('btnSaveStatus').addEventListener('click', () => sendDeviceStatus(false));

  document.getElementById('btnSendNotify').addEventListener('click', async () => {
    const title = document.getElementById('notifyTitle').value.trim();
    const message = document.getElementById('notifyMessage').value.trim();
    if (!message) return showToast('Bitte Nachricht eingeben', true);
    try {
      await api('/api/notify', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ title, message, deviceId, deviceName: deviceNameInput.value.trim() || defaultDeviceName() }) });
      document.getElementById('notifyMessage').value = '';
      vibrate(20); showToast('Nachricht auf PC angezeigt');
    } catch (e) { showToast(e.message, true); }
  });

  // ---- RING / PING ----
  function playRingBurst() {
    const ctx = ensureAudio(); if (!ctx) return;
    const now = ctx.currentTime;
    [880, 1174.66, 1318.51, 1760].forEach((freq, idx) => {
      const osc = ctx.createOscillator(), gain = ctx.createGain();
      osc.type = 'triangle'; osc.frequency.setValueAtTime(freq, now + idx * 0.14);
      gain.gain.setValueAtTime(0.001, now + idx * 0.14);
      gain.gain.exponentialRampToValueAtTime(0.35, now + idx * 0.14 + 0.02);
      gain.gain.exponentialRampToValueAtTime(0.001, now + idx * 0.14 + 0.24);
      osc.connect(gain); gain.connect(ctx.destination);
      osc.start(now + idx * 0.14); osc.stop(now + idx * 0.14 + 0.26);
    });
  }
  function stopRing() {
    clearInterval(ringInterval); clearTimeout(ringTimeout);
    ringInterval = null; ringTimeout = null; vibrate(0);
    document.getElementById('ringOverlay').classList.remove('show');
  }
  function triggerRing(message, durationMs) {
    stopRing();
    document.getElementById('ringMessage').textContent = message || 'DeskPulse Studio klingelt dein Gerät an!';
    document.getElementById('ringOverlay').classList.add('show');
    const pulse = () => { playRingBurst(); vibrate([350, 120, 350, 120, 500]); };
    pulse();
    ringInterval = setInterval(pulse, 1200);
    ringTimeout = setTimeout(stopRing, Math.min(Math.max(durationMs || 10000, 3000), 30000));
  }
  document.getElementById('btnStopRing').addEventListener('click', stopRing);
  document.getElementById('btnTestRing').addEventListener('click', () => { ensureAudio(); triggerRing('Test-Klingelton von DeskPulse', 4000); });

  // ---- SSE LIVE STREAM ----
  const connPill = document.getElementById('connPill');
  const connText = document.getElementById('connText');
  let es = null;
  function connectSse() {
    if (es) { try { es.close(); } catch {} }
    const q = new URLSearchParams({ token: TOKEN, deviceId, deviceName: deviceNameInput.value.trim() || defaultDeviceName() });
    es = new EventSource('/api/events?' + q.toString());
    es.onopen = () => { connPill.className = 'conn-pill ok'; connText.textContent = 'Verbunden'; sendDeviceStatus(true); pollTelemetry(); };
    es.onerror = () => { connPill.className = 'conn-pill err'; connText.textContent = 'Verbindung…'; };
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
    es.addEventListener('clipboard', (ev) => { try { const d = JSON.parse(ev.data); renderPcClipboard(d.text, d.updatedAt); } catch {} });
    es.addEventListener('pc-files', (ev) => { try { const d = JSON.parse(ev.data); renderPcFiles(d.files || []); } catch {} });
    es.addEventListener('config', (ev) => { try { const d = JSON.parse(ev.data); if (d.features) { features = Object.assign({}, features, d.features); applyFeatureFlags(); } } catch {} });
    es.addEventListener('ring', (ev) => { try { const d = JSON.parse(ev.data); triggerRing(d.message, d.durationMs); } catch { triggerRing('DeskPulse Studio klingelt!', 10000); } });
    es.addEventListener('shutdown', () => { connPill.className = 'conn-pill err'; connText.textContent = 'PC beendet'; });
  }
  window.addEventListener('pagehide', () => {
    stopInlineScreenStream(true);
    if (rdImg) rdImg.src = '';
  });

  connectSse();
  pollTelemetry();
  setInterval(() => { if (activeTab === 'deck') pollTelemetry(); }, 3000);
  setInterval(updateSleepBadge, 1000);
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
    this.discoverySocket = null;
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
    this.mjpegClients = new Map(); // clientId -> { res, stop, createdAt }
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
      'onGetTelemetry',
      'onGetAudioMixer',
      'onSetAudioDevice',
      'onSetAppVolume',
      'onSetAppMute',
      'onGetAppsAndWindows',
      'onLaunchApp',
      'onFocusWindow',
      'onCloseWindow',
      'onMouseInput',
      'onKeyboardInput',
      'onScreenPreview',
      'onGetMonitors',
      'onFsRoots',
      'onFsList',
      'onFsResolveFile',
      'onFsOpenOnPc',
      'onGetTasks',
      'onKillTask',
      'onFocusTask',
      'onOpenUrl',
      'onPowerAction',
      'onSleepTimer',
      'onDeskPulseToggle',
      'onGetThemesAndWallpapers',
      'onApplyThemeOrWallpaper',
      'onAiAsk',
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

      // App Version Check for In-App Android APK Auto-Update
      if (method === 'GET' && pathname === '/api/app-version') {
        let pkgVer = '2.4.0';
        try { pkgVer = require('../package.json').version || pkgVer; } catch {}
        return this._writeJson(res, 200, {
          ok: true,
          versionName: '2.4.0',
          versionCode: 5,
          desktopVersion: pkgVer,
          apkAvailable: Boolean(resolveApkPath()),
          apkUrl: '/download/deskpulse-mobile.apk',
        });
      }

      // Live PC Telemetry + Now-Playing + DeskPulse States
      if (method === 'GET' && pathname === '/api/telemetry') {
        const data = this.callbacks.onGetTelemetry ? await this.callbacks.onGetTelemetry() : {};
        return this._writeJson(res, 200, { ok: true, ...(data || {}) });
      }

      // Per-App Audio Mixer & Device Switcher
      if (method === 'GET' && pathname === '/api/audio-mixer') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const data = this.callbacks.onGetAudioMixer ? await this.callbacks.onGetAudioMixer() : { devices: [], sessions: [] };
        return this._writeJson(res, 200, { ok: true, ...(data || {}) });
      }
      if (method === 'POST' && pathname === '/api/audio-device') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 32 * 1024);
        const r = this.callbacks.onSetAudioDevice ? await this.callbacks.onSetAudioDevice(body.deviceId) : { ok: false };
        return this._writeJson(res, 200, { ok: true, ...(r || {}) });
      }
      if (method === 'POST' && pathname === '/api/app-volume') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 32 * 1024);
        const r = this.callbacks.onSetAppVolume ? await this.callbacks.onSetAppVolume(body.pid, body.volume) : { ok: false };
        return this._writeJson(res, 200, { ok: true, ...(r || {}) });
      }
      if (method === 'POST' && pathname === '/api/app-mute') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 32 * 1024);
        const r = this.callbacks.onSetAppMute ? await this.callbacks.onSetAppMute(body.pid, !!body.muted) : { ok: false };
        return this._writeJson(res, 200, { ok: true, ...(r || {}) });
      }

      // PC App Launcher & Running Window Manager
      if (method === 'GET' && pathname === '/api/apps') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const data = this.callbacks.onGetAppsAndWindows ? await this.callbacks.onGetAppsAndWindows() : { pinned: [], windows: [] };
        return this._writeJson(res, 200, { ok: true, ...(data || {}) });
      }
      if (method === 'POST' && pathname === '/api/launch-app') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 32 * 1024);
        const r = this.callbacks.onLaunchApp ? await this.callbacks.onLaunchApp(body.path) : { ok: false };
        this._recordEvent('remote', 'App gestartet', path.basename(String(body.path || '')));
        return this._writeJson(res, 200, { ok: true, ...(r || {}) });
      }
      if (method === 'POST' && pathname === '/api/focus-window') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 16 * 1024);
        const r = this.callbacks.onFocusWindow ? await this.callbacks.onFocusWindow(body.hwnd) : { ok: false };
        return this._writeJson(res, 200, { ok: true, ...(r || {}) });
      }
      if (method === 'POST' && pathname === '/api/close-window') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 16 * 1024);
        const r = this.callbacks.onCloseWindow ? await this.callbacks.onCloseWindow(body.hwnd) : { ok: false };
        return this._writeJson(res, 200, { ok: true, ...(r || {}) });
      }

      // Wireless Touchpad & Keyboard
      if (method === 'POST' && pathname === '/api/mouse') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 16 * 1024);
        if (this.callbacks.onMouseInput) { try { this.callbacks.onMouseInput(body); } catch {} }
        return this._writeJson(res, 200, { ok: true });
      }
      if (method === 'POST' && pathname === '/api/keyboard') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 32 * 1024);
        if (this.callbacks.onKeyboardInput) { try { this.callbacks.onKeyboardInput(body); } catch {} }
        return this._writeJson(res, 200, { ok: true });
      }

      // Multi-Monitor List
      if (method === 'GET' && pathname === '/api/monitors') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const data = this.callbacks.onGetMonitors ? await this.callbacks.onGetMonitors() : { monitors: [] };
        const payload = Array.isArray(data) ? { monitors: data } : (data || { monitors: [] });
        return this._writeJson(res, 200, { ok: true, ...payload });
      }

      // Live PC Screen Preview JPEG (supports displayId, width, quality)
      if (method === 'GET' && pathname === '/api/screen-preview') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const displayId = parsedUrl.searchParams.get('displayId') || undefined;
        const rawW = parsedUrl.searchParams.get('width') || parsedUrl.searchParams.get('w');
        const rawQ = parsedUrl.searchParams.get('quality') || parsedUrl.searchParams.get('q');
        const width = rawW !== null && Number.isFinite(Number(rawW))
          ? Math.max(320, Math.min(1920, Math.round(Number(rawW))))
          : undefined;
        const quality = rawQ !== null && Number.isFinite(Number(rawQ))
          ? Math.max(25, Math.min(95, Math.round(Number(rawQ))))
          : undefined;
        const jpgBuf = this.callbacks.onScreenPreview
          ? await this.callbacks.onScreenPreview({ displayId, width, quality })
          : null;
        if (!jpgBuf || !Buffer.isBuffer(jpgBuf)) {
          return this._writeJson(res, 503, { ok: false, error: 'Bildschirmvorschau nicht verfügbar.' });
        }
        res.writeHead(200, {
          'Content-Type': 'image/jpeg',
          'Content-Length': jpgBuf.length,
          'Cache-Control': 'no-store',
        });
        return res.end(jpgBuf);
      }

      // Live MJPEG Remote Desktop Stream (AnyDesk-style sequential loop, max 2 concurrent streams)
      if (method === 'GET' && pathname === '/api/screen-stream') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        if (!this.callbacks.onScreenPreview) {
          return this._writeJson(res, 503, { ok: false, error: 'Live-Stream nicht verfügbar.' });
        }
        const displayId = parsedUrl.searchParams.get('displayId') || undefined;
        const rawFps = Number(parsedUrl.searchParams.get('fps'));
        const fps = Number.isFinite(rawFps) ? Math.max(1, Math.min(10, Math.round(rawFps))) : 5;
        const rawW = Number(parsedUrl.searchParams.get('w') || parsedUrl.searchParams.get('width'));
        const w = Number.isFinite(rawW) ? Math.max(640, Math.min(1600, Math.round(rawW))) : 960;
        const rawQ = Number(parsedUrl.searchParams.get('q') || parsedUrl.searchParams.get('quality'));
        const q = Number.isFinite(rawQ) ? Math.max(35, Math.min(85, Math.round(rawQ))) : 58;
        const clientId = (parsedUrl.searchParams.get('clientId') || crypto.randomBytes(6).toString('hex')).slice(0, 64);

        // Replace existing stream for the same clientId
        const existingStream = this.mjpegClients.get(clientId);
        if (existingStream) {
          try { existingStream.stop(); } catch {}
          this.mjpegClients.delete(clientId);
        }
        // Cap concurrent streams to 2 by evicting oldest
        while (this.mjpegClients.size >= 2) {
          const oldestKey = this.mjpegClients.keys().next().value;
          const oldest = this.mjpegClients.get(oldestKey);
          this.mjpegClients.delete(oldestKey);
          if (oldest) {
            try { oldest.stop(); } catch {}
          }
        }

        res.writeHead(200, {
          'Content-Type': 'multipart/x-mixed-replace; boundary=dpframe',
          'Cache-Control': 'no-store, no-cache, must-revalidate',
          Pragma: 'no-cache',
          Connection: 'keep-alive',
          'X-Accel-Buffering': 'no',
        });

        let closed = false;
        let timer = null;
        const stopStream = () => {
          if (closed) return;
          closed = true;
          if (timer) { clearTimeout(timer); timer = null; }
          const cur = this.mjpegClients.get(clientId);
          if (cur && cur.res === res) {
            this.mjpegClients.delete(clientId);
          }
          try { if (!res.writableEnded) res.end(); } catch {}
        };

        this.mjpegClients.set(clientId, { res, stop: stopStream, createdAt: Date.now() });
        req.on('close', stopStream);
        res.on('close', stopStream);
        res.on('error', stopStream);

        const frameIntervalMs = Math.round(1000 / fps);
        const sendNextFrame = async () => {
          if (closed || !this.running) return stopStream();
          const t0 = Date.now();
          try {
            const jpgBuf = await this.callbacks.onScreenPreview({ displayId, width: w, quality: q });
            if (closed || !this.running) return stopStream();
            if (jpgBuf && Buffer.isBuffer(jpgBuf) && jpgBuf.length > 0) {
              const header = `--dpframe\r\nContent-Type: image/jpeg\r\nContent-Length: ${jpgBuf.length}\r\n\r\n`;
              const ok1 = res.write(header);
              const ok2 = res.write(jpgBuf);
              const ok3 = res.write('\r\n');
              if (!ok1 || !ok2 || !ok3) {
                await new Promise((resolveDrain) => {
                  const done = () => {
                    res.removeListener('drain', done);
                    res.removeListener('close', done);
                    clearTimeout(drainGuard);
                    resolveDrain();
                  };
                  const drainGuard = setTimeout(done, 1500);
                  res.once('drain', done);
                  res.once('close', done);
                });
              }
            }
          } catch {
            if (closed) return;
          }
          if (closed || !this.running) return stopStream();
          const elapsed = Date.now() - t0;
          const wait = Math.max(15, frameIntervalMs - elapsed);
          timer = setTimeout(sendNextFrame, wait);
        };
        sendNextFrame();
        return;
      }

      // Remote PC File Explorer Routes
      if (method === 'GET' && pathname === '/api/fs/roots') {
        if (!this._requireFeature(res, 'fileDrop')) return;
        const data = this.callbacks.onFsRoots ? await this.callbacks.onFsRoots() : { quick: [], drives: [] };
        return this._writeJson(res, 200, { ok: true, ...(data || {}) });
      }
      if (method === 'GET' && pathname === '/api/fs/list') {
        if (!this._requireFeature(res, 'fileDrop')) return;
        const dirPath = parsedUrl.searchParams.get('path') || '';
        const sort = parsedUrl.searchParams.get('sort') || 'name';
        const q = parsedUrl.searchParams.get('q') || '';
        const showHidden = parsedUrl.searchParams.get('showHidden') === '1' || parsedUrl.searchParams.get('showHidden') === 'true';
        const data = this.callbacks.onFsList
          ? await this.callbacks.onFsList(dirPath, { sort, q, showHidden })
          : { ok: false, error: 'Datei-Explorer nicht verfügbar.' };
        if (data && data.ok === false) {
          return this._writeJson(res, data.statusCode || 400, data);
        }
        return this._writeJson(res, 200, { ok: true, ...(data || {}) });
      }
      if ((method === 'GET' || method === 'HEAD') && pathname === '/api/fs/download') {
        if (!this._requireFeature(res, 'fileDrop')) return;
        const reqPath = parsedUrl.searchParams.get('path') || '';
        const inline = parsedUrl.searchParams.get('inline') === '1' || parsedUrl.searchParams.get('inline') === 'true';
        const resolved = this.callbacks.onFsResolveFile ? await this.callbacks.onFsResolveFile(reqPath) : null;
        const targetPath = typeof resolved === 'string'
          ? resolved
          : (resolved && resolved.ok !== false ? (resolved.path || resolved.filePath || '') : '');
        if (!targetPath) {
          return this._writeJson(res, (resolved && resolved.statusCode) || 404, {
            ok: false,
            error: (resolved && resolved.error) || 'Datei nicht gefunden oder nicht freigegeben.',
          });
        }
        let stat;
        try {
          stat = fs.statSync(targetPath);
          if (!stat.isFile()) throw new Error('Keine Datei');
        } catch {
          return this._writeJson(res, 404, { ok: false, error: 'Datei nicht gefunden.' });
        }
        const fileName = (resolved && resolved.name) || path.basename(targetPath);
        const mimeType = (resolved && resolved.mimeType) || getMimeType(targetPath);
        const asciiName = fileName.replace(/[^\x20-\x7e]/g, '_').replace(/"/g, '');
        const dispType = inline ? 'inline' : 'attachment';
        const dispHeader = `${dispType}; filename="${asciiName}"; filename*=UTF-8''${encodeURIComponent(fileName)}`;
        const totalSize = stat.size;
        const rangeHeader = req.headers.range;

        if (typeof rangeHeader === 'string' && /^bytes=/i.test(rangeHeader)) {
          const match = /^bytes=(\d*)-(\d*)$/i.exec(rangeHeader.trim());
          if (!match || totalSize === 0) {
            res.writeHead(416, { 'Content-Range': `bytes */${totalSize}` });
            return res.end();
          }
          let start = match[1] ? parseInt(match[1], 10) : 0;
          let end = match[2] ? parseInt(match[2], 10) : totalSize - 1;
          if (!match[1] && match[2]) {
            const suffix = parseInt(match[2], 10);
            start = Math.max(0, totalSize - suffix);
            end = totalSize - 1;
          }
          if (isNaN(start) || isNaN(end) || start > end || start >= totalSize) {
            res.writeHead(416, { 'Content-Range': `bytes */${totalSize}` });
            return res.end();
          }
          end = Math.min(end, totalSize - 1);
          const chunkSize = end - start + 1;
          res.writeHead(206, {
            'Content-Type': mimeType,
            'Content-Length': chunkSize,
            'Content-Range': `bytes ${start}-${end}/${totalSize}`,
            'Accept-Ranges': 'bytes',
            'Content-Disposition': dispHeader,
            'Cache-Control': 'no-store',
          });
          if (method === 'HEAD') return res.end();
          const stream = fs.createReadStream(targetPath, { start, end });
          stream.on('error', () => { if (!res.headersSent) res.statusCode = 500; res.end(); });
          stream.pipe(res);
          return;
        }

        res.writeHead(200, {
          'Content-Type': mimeType,
          'Content-Length': totalSize,
          'Accept-Ranges': 'bytes',
          'Content-Disposition': dispHeader,
          'Cache-Control': 'no-store',
        });
        if (method === 'HEAD') return res.end();
        const stream = fs.createReadStream(targetPath);
        stream.on('error', () => { if (!res.headersSent) res.statusCode = 500; res.end(); });
        stream.pipe(res);
        if (!inline) {
          this._recordEvent('file-out', `Explorer-Download: ${fileName}`, clientIp);
        }
        return;
      }
      if (method === 'POST' && pathname === '/api/fs/open') {
        if (!this._requireFeature(res, 'fileDrop')) return;
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 32 * 1024);
        const r = this.callbacks.onFsOpenOnPc
          ? await this.callbacks.onFsOpenOnPc(body.path, { reveal: !!body.reveal })
          : { ok: false, error: 'Öffnen am PC nicht verfügbar.' };
        if (r && r.ok === false) {
          return this._writeJson(res, r.statusCode || 400, r);
        }
        this._recordEvent('remote', 'Datei am PC geöffnet', path.basename(String(body.path || '')));
        return this._writeJson(res, 200, { ok: true, ...(r || {}) });
      }

      // Remote PC Task-Manager Routes
      if (method === 'GET' && pathname === '/api/tasks') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const sort = parsedUrl.searchParams.get('sort') || 'cpu';
        const rawLimit = Number(parsedUrl.searchParams.get('limit'));
        const limit = Number.isFinite(rawLimit) ? Math.max(5, Math.min(200, Math.round(rawLimit))) : 50;
        const q = parsedUrl.searchParams.get('q') || '';
        const data = this.callbacks.onGetTasks
          ? await this.callbacks.onGetTasks({ sort, limit, q })
          : { tasks: [] };
        const payload = Array.isArray(data) ? { tasks: data } : (data || { tasks: [] });
        return this._writeJson(res, 200, { ok: true, ...payload });
      }
      if (method === 'POST' && pathname === '/api/tasks/kill') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 16 * 1024);
        const pid = Number(body.pid);
        if (!Number.isInteger(pid) || pid <= 0) {
          return this._writeJson(res, 400, { ok: false, error: 'Ungültige Prozess-ID (PID).' });
        }
        const r = this.callbacks.onKillTask
          ? await this.callbacks.onKillTask(pid, { force: body.force !== false })
          : { ok: false, error: 'Task-Manager nicht verfügbar.' };
        if (r && r.ok === false) {
          return this._writeJson(res, r.statusCode || 400, r);
        }
        this._recordEvent('remote', 'Prozess beendet', `PID ${pid}`);
        return this._writeJson(res, 200, { ok: true, ...(r || {}) });
      }
      if (method === 'POST' && pathname === '/api/tasks/focus') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 16 * 1024);
        const r = this.callbacks.onFocusTask
          ? await this.callbacks.onFocusTask({ pid: Number(body.pid) || 0, hwnd: Number(body.hwnd) || 0 })
          : { ok: false };
        return this._writeJson(res, 200, { ok: true, ...(r || {}) });
      }

      // Remote Browser URL Opener
      if (method === 'POST' && pathname === '/api/open-url') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 16 * 1024);
        const url = String(body.url || '').trim();
        if (!/^https?:\/\//i.test(url) || url.length > 2048) {
          return this._writeJson(res, 400, { ok: false, error: 'Ungültige URL (muss mit http:// oder https:// beginnen).' });
        }
        const r = this.callbacks.onOpenUrl
          ? await this.callbacks.onOpenUrl(url)
          : { ok: false, error: 'URL-Öffner nicht verfügbar.' };
        if (r && r.ok === false) {
          return this._writeJson(res, r.statusCode || 400, r);
        }
        this._recordEvent('remote', 'URL am PC geöffnet', url.slice(0, 80));
        return this._writeJson(res, 200, { ok: true, ...(r || {}) });
      }

      // DeskPulse Stream-Deck Toggles, Power & Sleep-Timer
      if (method === 'POST' && pathname === '/api/deskpulse-toggle') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 16 * 1024);
        const r = this.callbacks.onDeskPulseToggle ? await this.callbacks.onDeskPulseToggle(String(body.key || '')) : { ok: false };
        this._recordEvent('remote', 'Deck-Aktion: ' + String(body.key || ''), clientIp);
        return this._writeJson(res, 200, { ok: true, ...(r || {}) });
      }
      if (method === 'POST' && pathname === '/api/power') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 16 * 1024);
        const act = String(body.action || '').trim().toLowerCase();
        if (!['lock', 'sleep', 'restart', 'shutdown'].includes(act)) {
          return this._writeJson(res, 400, { ok: false, error: 'Unbekannte Power-Aktion.' });
        }
        this._recordEvent('action', 'Power: ' + act, clientIp);
        if (this.callbacks.onPowerAction) { try { await this.callbacks.onPowerAction(act); } catch {} }
        return this._writeJson(res, 200, { ok: true, action: act });
      }
      if (method === 'POST' && pathname === '/api/sleep-timer') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 16 * 1024);
        const r = this.callbacks.onSleepTimer ? this.callbacks.onSleepTimer(Number(body.minutes) || 0) : { active: false };
        this._recordEvent('action', Number(body.minutes) > 0 ? ('Sleep-Timer: ' + Number(body.minutes) + ' Min') : 'Sleep-Timer aus', clientIp);
        return this._writeJson(res, 200, { ok: true, ...(r || {}) });
      }

      // Mobile Theme & Live-Wallpaper Switcher
      if (method === 'GET' && pathname === '/api/themes-wallpapers') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const data = this.callbacks.onGetThemesAndWallpapers
          ? await this.callbacks.onGetThemesAndWallpapers()
          : { themes: [], wallpapers: [] };
        return this._writeJson(res, 200, { ok: true, ...(data || {}) });
      }
      if (method === 'POST' && pathname === '/api/apply-theme-wallpaper') {
        if (!this._requireFeature(res, 'remoteControl')) return;
        const body = await this._readJsonBody(req, 16 * 1024);
        const r = this.callbacks.onApplyThemeOrWallpaper
          ? await this.callbacks.onApplyThemeOrWallpaper(body || {})
          : { ok: false };
        this._recordEvent('remote', body && body.themeId ? ('Theme: ' + body.themeId) : ('Wallpaper: ' + (body && body.wallpaperId || '')), clientIp);
        return this._writeJson(res, 200, { ok: true, ...(r || {}) });
      }

      // Mobile AI Assistant (with optional PC Screen Vision)
      if (method === 'POST' && pathname === '/api/ai') {
        const body = await this._readJsonBody(req, 64 * 1024);
        const prompt = String(body.prompt || '').trim().slice(0, 1200);
        if (!prompt) return this._writeJson(res, 400, { ok: false, error: 'Leere Anfrage.' });
        const r = this.callbacks.onAiAsk
          ? await this.callbacks.onAiAsk(prompt, { includeScreen: Boolean(body.includeScreen) })
          : { ok: false, answer: 'KI nicht verfügbar.' };
        return this._writeJson(res, 200, { ok: true, ...(r || {}) });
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

  _startDiscoveryResponder() {
    this._stopDiscoveryResponder();
    try {
      const sock = dgram.createSocket({ type: 'udp4', reuseAddr: true });
      sock.on('error', () => {
        try { sock.close(); } catch {}
        if (this.discoverySocket === sock) this.discoverySocket = null;
      });
      sock.on('message', (msg, rinfo) => {
        try {
          const text = msg.toString('utf8').trim();
          if (text !== 'DESKPULSE_DISCOVER') return;
          const reply = Buffer.from(JSON.stringify({
            type: 'deskpulse-pc',
            pcName: this.pcName,
            ip: this.ip,
            port: this.port,
            version: '2.4.0',
          }), 'utf8');
          sock.send(reply, rinfo.port, rinfo.address, () => {});
        } catch {}
      });
      sock.bind(DISCOVERY_PORT, '0.0.0.0', () => {
        try { sock.setBroadcast(true); } catch {}
      });
      this.discoverySocket = sock;
    } catch {
      this.discoverySocket = null;
    }
  }

  _stopDiscoveryResponder() {
    if (this.discoverySocket) {
      try { this.discoverySocket.close(); } catch {}
      this.discoverySocket = null;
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
    this._startDiscoveryResponder();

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

    for (const stream of this.mjpegClients.values()) {
      try { stream.stop(); } catch {}
    }
    this.mjpegClients.clear();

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
    this._stopDiscoveryResponder();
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
