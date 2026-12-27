'use strict';

const fs = require('fs');
const os = require('os');
const path = require('path');
const { execFileSync } = require('child_process');

/**
 * Default accent colors for built-in DeskPulse Studio themes.
 * Kept in sync with src/store.js so evaluateAutoTheme stays zero-dependency
 * and works cleanly even outside an Electron runtime.
 */
const THEME_DEFAULT_ACCENTS = {
  'glass-dark': '#38bdf8',
  'midnight-neon': '#a855f7',
  'minimal-clean': '#10b981',
  'nordic-light': '#2563eb',
  'studio-warm': '#f97316',
  'cyberpunk-neon': '#f43f5e',
  'emerald-carbon': '#22c55e',
  'obsidian-oled': '#e2e8f0'
};

const LIGHT_THEME_IDS = new Set(['nordic-light']);
const FALLBACK_DARK_ACCENT = '#38bdf8';
const FALLBACK_LIGHT_ACCENT = '#2563eb';

function getElectronNativeImage(override) {
  if (override && typeof override.createFromPath === 'function') {
    return override;
  }
  try {
    const electron = require('electron');
    if (electron && electron.nativeImage && typeof electron.nativeImage.createFromPath === 'function') {
      return electron.nativeImage;
    }
  } catch {
    // Running outside Electron (e.g., unit tests or plain Node)
  }
  return null;
}

function clamp(val, min, max) {
  return Math.max(min, Math.min(max, val));
}

function expandWinEnv(inputPath) {
  if (!inputPath) return '';
  return String(inputPath).replace(/%([^%]+)%/g, (_, key) => process.env[key] || `%${key}%`);
}

function normalizeHex(color) {
  if (typeof color !== 'string') return null;
  let hex = color.trim();
  if (!hex) return null;
  if (!hex.startsWith('#')) {
    if (/^[0-9a-fA-F]{3}$|^[0-9a-fA-F]{6}$/.test(hex)) {
      hex = `#${hex}`;
    } else {
      return null;
    }
  }
  if (/^#[0-9a-fA-F]{3}$/.test(hex)) {
    hex = `#${hex[1]}${hex[1]}${hex[2]}${hex[2]}${hex[3]}${hex[3]}`;
  }
  if (!/^#[0-9a-fA-F]{6}$/.test(hex)) return null;
  return hex.toLowerCase();
}

function hexToRgb(hex) {
  const norm = normalizeHex(hex);
  if (!norm) return null;
  return {
    r: parseInt(norm.slice(1, 3), 16),
    g: parseInt(norm.slice(3, 5), 16),
    b: parseInt(norm.slice(5, 7), 16)
  };
}

function rgbToHex(r, g, b) {
  const toByte = (v) => clamp(Math.round(v), 0, 255).toString(16).padStart(2, '0');
  return `#${toByte(r)}${toByte(g)}${toByte(b)}`;
}

function rgbToHsl(r, g, b) {
  const rn = r / 255;
  const gn = g / 255;
  const bn = b / 255;
  const max = Math.max(rn, gn, bn);
  const min = Math.min(rn, gn, bn);
  const d = max - min;
  const l = (max + min) / 2;

  if (d === 0) {
    return { h: 0, s: 0, l };
  }

  const s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
  let h;
  if (max === rn) {
    h = ((gn - bn) / d + (gn < bn ? 6 : 0)) * 60;
  } else if (max === gn) {
    h = ((bn - rn) / d + 2) * 60;
  } else {
    h = ((rn - gn) / d + 4) * 60;
  }
  return { h: (h + 360) % 360, s, l };
}

function hslToRgb(h, s, l) {
  const hn = ((h % 360) + 360) % 360 / 360;
  const sn = clamp(s, 0, 1);
  const ln = clamp(l, 0, 1);

  if (sn === 0) {
    const v = Math.round(ln * 255);
    return { r: v, g: v, b: v };
  }

  const hue2rgb = (p, q, t) => {
    let tn = t;
    if (tn < 0) tn += 1;
    if (tn > 1) tn -= 1;
    if (tn < 1 / 6) return p + (q - p) * 6 * tn;
    if (tn < 1 / 2) return q;
    if (tn < 2 / 3) return p + (q - p) * (2 / 3 - tn) * 6;
    return p;
  };

  const q = ln < 0.5 ? ln * (1 + sn) : ln + sn - ln * sn;
  const p = 2 * ln - q;

  return {
    r: Math.round(hue2rgb(p, q, hn + 1 / 3) * 255),
    g: Math.round(hue2rgb(p, q, hn) * 255),
    b: Math.round(hue2rgb(p, q, hn - 1 / 3) * 255)
  };
}

function relativeLuminance(r, g, b) {
  const lin = (c) => {
    const v = c / 255;
    return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
  };
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}

function contrastRatio(rgbA, rgbB) {
  const l1 = relativeLuminance(rgbA.r, rgbA.g, rgbA.b);
  const l2 = relativeLuminance(rgbB.r, rgbB.g, rgbB.b);
  const lighter = Math.max(l1, l2);
  const darker = Math.min(l1, l2);
  return (lighter + 0.05) / (darker + 0.05);
}

/**
 * Boosts vibrancy and ensures crisp WCAG contrast against dark or light glass surfaces.
 */
function boostAccentLegibility(r, g, b, mode = 'dark') {
  const isLightMode = mode === 'light';
  const hsl = rgbToHsl(r, g, b);

  // Preserve chromatic richness while avoiding neon-washed or muddy gray tones
  const targetS = hsl.s < 0.12 ? 0.52 : clamp(hsl.s * 1.18, 0.58, 0.92);
  let targetL = isLightMode
    ? clamp(hsl.l, 0.34, 0.48)
    : clamp(hsl.l, 0.54, 0.68);

  const surfaceRgb = isLightMode
    ? { r: 244, g: 247, b: 252 } // nordic-light surface
    : { r: 15, g: 23, b: 42 };   // dark glass surface
  const minContrast = isLightMode ? 4.2 : 4.8;

  let candidate = hslToRgb(hsl.h, targetS, targetL);
  let steps = 0;
  while (contrastRatio(candidate, surfaceRgb) < minContrast && steps < 14) {
    targetL = isLightMode
      ? clamp(targetL - 0.03, 0.22, 0.52)
      : clamp(targetL + 0.03, 0.45, 0.82);
    candidate = hslToRgb(hsl.h, targetS, targetL);
    steps++;
  }

  return rgbToHex(candidate.r, candidate.g, candidate.b);
}

function isReadableFile(filePath) {
  if (!filePath || typeof filePath !== 'string') return false;
  try {
    const stat = fs.statSync(filePath);
    return stat.isFile() && stat.size > 0;
  } catch {
    return false;
  }
}

/**
 * Reads the active Windows desktop wallpaper path from:
 * 1. Registry HKCU\Control Panel\Desktop\WallPaper (via lightweight reg.exe, zero PowerShell)
 * 2. %APPDATA%\Microsoft\Windows\Themes\TranscodedWallpaper
 * 3. Most recent image inside %APPDATA%\Microsoft\Windows\Themes\CachedFiles
 *
 * @returns {string|null} Absolute path to the wallpaper file, or null if unavailable.
 */
function getWindowsWallpaperPath() {
  const appData = process.env.APPDATA || path.join(os.homedir(), 'AppData', 'Roaming');
  const themesDir = path.join(appData, 'Microsoft', 'Windows', 'Themes');
  const transcodedPath = path.join(themesDir, 'TranscodedWallpaper');

  // 1. Query HKCU\Control Panel\Desktop\WallPaper (Windows only)
  if (process.platform === 'win32') {
    try {
      const stdout = execFileSync(
        'reg.exe',
        ['query', 'HKCU\\Control Panel\\Desktop', '/v', 'WallPaper'],
        { windowsHide: true, timeout: 1500, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }
      );
      const match = String(stdout || '').match(/WallPaper\s+REG_(?:EXPAND_)?SZ\s+(.+)/i);
      if (match && match[1]) {
        const regPath = path.normalize(expandWinEnv(match[1].trim().replace(/^"|"$/g, '')));
        if (isReadableFile(regPath)) {
          return regPath;
        }
      }
    } catch {
      // Fall back to TranscodedWallpaper below
    }
  }

  // 2. Windows transcoded active wallpaper (works for Spotlight, Slideshow & non-ASCII paths)
  if (isReadableFile(transcodedPath)) {
    return transcodedPath;
  }

  // 3. CachedFiles fallback (Windows stores transcoded monitor wallpapers here)
  try {
    const cachedDir = path.join(themesDir, 'CachedFiles');
    if (fs.existsSync(cachedDir)) {
      const files = fs
        .readdirSync(cachedDir)
        .map((name) => path.join(cachedDir, name))
        .filter((full) => isReadableFile(full))
        .map((full) => ({ full, mtime: fs.statSync(full).mtimeMs }))
        .sort((a, b) => b.mtime - a.mtime);
      if (files.length > 0) {
        return files[0].full;
      }
    }
  } catch {
    // Ignore unreadable Themes folder
  }

  return null;
}

/**
 * Scores pixels from a raw 32x32 BGRA/RGBA bitmap and picks the most vibrant dominant color.
 */
function extractDominantFromBitmap(bitmap, width, height, options = {}) {
  if (!Buffer.isBuffer(bitmap) || bitmap.length < 4) return null;

  const isBgra = options.pixelFormat ? options.pixelFormat === 'bgra' : process.platform !== 'darwin';
  const mode = options.mode === 'light' ? 'light' : 'dark';
  const BUCKET_COUNT = 24; // 15 deg per hue bucket

  const makeBuckets = () =>
    Array.from({ length: BUCKET_COUNT }, () => ({ weight: 0, r: 0, g: 0, b: 0, count: 0 }));

  const primaryBuckets = makeBuckets();
  const relaxedBuckets = makeBuckets();
  const totalPixels = Math.min(Math.floor(bitmap.length / 4), width * height);

  for (let i = 0; i < totalPixels; i++) {
    const offset = i * 4;
    const a = bitmap[offset + 3];
    if (a < 128) continue;

    const r = isBgra ? bitmap[offset + 2] : bitmap[offset];
    const g = bitmap[offset + 1];
    const b = isBgra ? bitmap[offset] : bitmap[offset + 2];

    const { h, s, l } = rgbToHsl(r, g, b);

    // Filter out near-black, near-white, and flat gray
    if (l < 0.08 || l > 0.93 || s < 0.08) continue;

    // Gentle center weighting reduces influence of dark taskbars/edges
    const px = i % width;
    const py = Math.floor(i / width);
    const nx = (px / Math.max(1, width - 1)) * 2 - 1;
    const ny = (py / Math.max(1, height - 1)) * 2 - 1;
    const centerWeight = 1 - 0.22 * Math.min(1, Math.hypot(nx, ny));

    const lightnessScore = Math.max(0.15, 1 - Math.abs(l - 0.5) * 1.45);
    const bucketIdx = Math.floor(h / (360 / BUCKET_COUNT)) % BUCKET_COUNT;

    if (s >= 0.20 && l >= 0.14 && l <= 0.86) {
      const weight = Math.pow(s, 1.65) * lightnessScore * centerWeight;
      const bucket = primaryBuckets[bucketIdx];
      bucket.weight += weight;
      bucket.r += r * weight;
      bucket.g += g * weight;
      bucket.b += b * weight;
      bucket.count += 1;
    } else {
      const weight = Math.pow(s, 1.2) * lightnessScore * centerWeight;
      const bucket = relaxedBuckets[bucketIdx];
      bucket.weight += weight;
      bucket.r += r * weight;
      bucket.g += g * weight;
      bucket.b += b * weight;
      bucket.count += 1;
    }
  }

  const pickBestBucket = (buckets) => {
    let bestIdx = -1;
    let bestScore = 0;
    for (let i = 0; i < buckets.length; i++) {
      // Smooth slight hue boundaries by factoring 25% of immediate neighbors
      const prev = buckets[(i - 1 + BUCKET_COUNT) % BUCKET_COUNT];
      const next = buckets[(i + 1) % BUCKET_COUNT];
      const neighborhoodScore = buckets[i].weight + 0.25 * (prev.weight + next.weight);
      if (buckets[i].weight > 0 && neighborhoodScore > bestScore) {
        bestScore = neighborhoodScore;
        bestIdx = i;
      }
    }
    return bestIdx >= 0 ? buckets[bestIdx] : null;
  };

  const winner = pickBestBucket(primaryBuckets) || pickBestBucket(relaxedBuckets);
  if (!winner || winner.weight <= 0) {
    return options.fallback || (mode === 'light' ? FALLBACK_LIGHT_ACCENT : FALLBACK_DARK_ACCENT);
  }

  const avgR = winner.r / winner.weight;
  const avgG = winner.g / winner.weight;
  const avgB = winner.b / winner.weight;

  return boostAccentLegibility(avgR, avgG, avgB, mode);
}

/**
 * Extracts a vibrant, high-contrast dominant accent hex color from:
 * - A live wallpaper descriptor `{ accentHint, imagePath }` (or direct hex string)
 * - A specific wallpaper image path
 * - The active Windows desktop wallpaper (when called with no path)
 *
 * Uses Electron's native C++ `nativeImage.createFromPath(imgPath).resize({ width: 32, height: 32 }).toBitmap()`
 * (<5ms, zero PowerShell). Falls back to `createFromBuffer` for extensionless files like TranscodedWallpaper.
 *
 * @param {string|object} [source] Image path, hex accentHint, or `{ imagePath, path, wallpaperPath, accentHint, mode, fallback }`.
 * @param {object} [options] Optional `{ mode: 'dark'|'light', fallback, nativeImage, preferImage }`.
 * @returns {string|null} Vibrant hex color (e.g. `#38bdf8`) or fallback/null if unavailable.
 */
function extractWallpaperAccent(source, options = {}) {
  const opts = typeof source === 'object' && source !== null
    ? { ...source, ...options }
    : { ...options };

  const mode = opts.mode === 'light' ? 'light' : 'dark';
  const fallback = opts.fallback !== undefined ? normalizeHex(opts.fallback) : null;

  // 1. Direct accentHint support (for live/HTML/video wallpapers or direct hex input)
  const hintRaw = typeof source === 'string' && normalizeHex(source)
    ? source
    : opts.accentHint;
  const normalizedHint = normalizeHex(hintRaw);
  if (normalizedHint && !opts.preferImage) {
    const rgb = hexToRgb(normalizedHint);
    return rgb ? boostAccentLegibility(rgb.r, rgb.g, rgb.b, mode) : normalizedHint;
  }

  // 2. Resolve image path
  let imgPath = null;
  if (typeof source === 'string' && !normalizedHint) {
    imgPath = source.trim();
  } else if (typeof source === 'object' && source !== null) {
    imgPath = source.imagePath || source.wallpaperPath || source.path || null;
  }
  if (!imgPath) {
    imgPath = getWindowsWallpaperPath();
  }
  if (!imgPath || !isReadableFile(imgPath)) {
    if (normalizedHint) {
      const rgb = hexToRgb(normalizedHint);
      return rgb ? boostAccentLegibility(rgb.r, rgb.g, rgb.b, mode) : normalizedHint;
    }
    return fallback;
  }

  // 3. Pure Electron native C++ decode + 32x32 resize + bitmap read
  const nativeImage = getElectronNativeImage(opts.nativeImage);
  if (!nativeImage) {
    return normalizedHint || fallback;
  }

  try {
    let img = nativeImage.createFromPath(imgPath);
    // Extensionless files like Windows TranscodedWallpaper may require createFromBuffer
    if ((!img || img.isEmpty()) && typeof nativeImage.createFromBuffer === 'function') {
      const buf = fs.readFileSync(imgPath);
      img = nativeImage.createFromBuffer(buf);
    }
    if (!img || img.isEmpty()) {
      return normalizedHint || fallback;
    }

    const resized = img.resize({ width: 32, height: 32, quality: 'good' });
    const size = typeof resized.getSize === 'function' ? resized.getSize() : { width: 32, height: 32 };
    const bitmap = resized.toBitmap();
    const width = Math.max(1, size.width || 32);
    const height = Math.max(1, size.height || 32);

    return extractDominantFromBitmap(bitmap, width, height, {
      mode,
      fallback: normalizedHint || fallback,
      pixelFormat: opts.pixelFormat
    });
  } catch {
    return normalizedHint || fallback;
  }
}

function parseHour(value, fallbackHour) {
  const n = Number(value);
  if (!Number.isFinite(n)) return fallbackHour;
  return ((Math.floor(n) % 24) + 24) % 24;
}

/**
 * Evaluates Day/Night Auto-Theme schedule and Wallpaper Accent Sync.
 *
 * @param {object} params
 * @param {object} [params.settings] DeskPulse settings object
 * @param {number} [params.currentHour] Hour 0..23 (defaults to current local hour)
 * @param {string|object|null} [params.wallpaperAccent] Extracted hex accent color
 * @returns {{ themeId: string, accentColor: string, changed: boolean, period: 'day'|'night' }}
 */
function evaluateAutoTheme({ settings = {}, currentHour, wallpaperAccent } = {}) {
  const safeSettings = settings && typeof settings === 'object' ? settings : {};
  const hour = currentHour === undefined || currentHour === null || Number.isNaN(Number(currentHour))
    ? new Date().getHours()
    : parseHour(currentHour, new Date().getHours());

  const dayStartHour = parseHour(safeSettings.dayStartHour, 7);
  const nightStartHour = parseHour(safeSettings.nightStartHour, 19);
  const dayThemeId = safeSettings.dayThemeId || 'nordic-light';
  const nightThemeId = safeSettings.nightThemeId || 'obsidian-oled';

  const autoThemeScheduleEnabled = Boolean(safeSettings.autoThemeScheduleEnabled);
  const wallpaperAccentSyncEnabled = Boolean(safeSettings.wallpaperAccentSyncEnabled);

  let isDay;
  if (dayStartHour < nightStartHour) {
    isDay = hour >= dayStartHour && hour < nightStartHour;
  } else if (dayStartHour > nightStartHour) {
    isDay = hour >= dayStartHour || hour < nightStartHour;
  } else {
    isDay = true;
  }

  const period = isDay ? 'day' : 'night';
  const currentThemeId = safeSettings.themeId || 'glass-dark';
  const currentAccent = normalizeHex(safeSettings.accentColor)
    || THEME_DEFAULT_ACCENTS[currentThemeId]
    || FALLBACK_DARK_ACCENT;

  const nextThemeId = autoThemeScheduleEnabled
    ? (isDay ? dayThemeId : nightThemeId)
    : currentThemeId;

  const isLightTheme = LIGHT_THEME_IDS.has(nextThemeId);
  const targetMode = isLightTheme ? 'light' : 'dark';

  const rawWallpaperAccent = typeof wallpaperAccent === 'object' && wallpaperAccent !== null
    ? wallpaperAccent.accentColor || wallpaperAccent.accentHint
    : wallpaperAccent;
  const normalizedWallpaperAccent = normalizeHex(rawWallpaperAccent);

  let nextAccentColor = currentAccent;
  if (wallpaperAccentSyncEnabled && normalizedWallpaperAccent) {
    const rgb = hexToRgb(normalizedWallpaperAccent);
    nextAccentColor = rgb
      ? boostAccentLegibility(rgb.r, rgb.g, rgb.b, targetMode)
      : normalizedWallpaperAccent;
  } else if (autoThemeScheduleEnabled && nextThemeId !== currentThemeId) {
    nextAccentColor = THEME_DEFAULT_ACCENTS[nextThemeId]
      || (isLightTheme ? FALLBACK_LIGHT_ACCENT : FALLBACK_DARK_ACCENT);
  }

  const changed =
    nextThemeId !== currentThemeId ||
    nextAccentColor.toLowerCase() !== currentAccent.toLowerCase();

  return {
    themeId: nextThemeId,
    accentColor: nextAccentColor,
    changed,
    period
  };
}

module.exports = {
  extractWallpaperAccent,
  getWindowsWallpaperPath,
  evaluateAutoTheme
};
