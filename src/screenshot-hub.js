const crypto = require('crypto');
const fs = require('fs');
const os = require('os');
const path = require('path');

let electron = {};
try {
  const loaded = require('electron');
  if (loaded && typeof loaded === 'object') {
    electron = loaded;
  }
} catch {
  electron = {};
}

const { app, clipboard, nativeImage } = electron;

const IMAGE_EXTENSIONS = new Set(['.png', '.jpg', '.jpeg', '.webp']);
const VIDEO_EXTENSIONS = new Set(['.mp4', '.mkv', '.webm']);
const MEDIA_EXTENSIONS = new Set([...IMAGE_EXTENSIONS, ...VIDEO_EXTENSIONS]);

const THUMB_CACHE_MAX = 40;
const THUMB_WIDTH = 420;
const THUMB_JPEG_QUALITY = 88;
const DEFAULT_SCAN_LIMIT = 24;
const DEFAULT_WATCH_DEBOUNCE_MS = 800;
const MAX_VIDEO_SUBDIRS = 60;
const MAX_CUSTOM_SUBDIRS = 40;
const MAX_PROBE_ENTRIES = 120;

// LRU in-memory thumbnail cache: key = "<normalizedPath>:<mtimeMs>" -> data URL
const thumbnailCache = new Map();

function normalizeKey(targetPath) {
  return path.resolve(String(targetPath)).toLowerCase();
}

function isExistingDirectory(dirPath) {
  if (!dirPath || typeof dirPath !== 'string') return false;
  const trimmed = dirPath.trim();
  if (!trimmed) return false;
  try {
    return fs.statSync(trimmed).isDirectory();
  } catch {
    return false;
  }
}

function safeGetElectronPath(name, fallbackSubdir) {
  try {
    if (app && typeof app.getPath === 'function') {
      const resolved = app.getPath(name);
      if (resolved && typeof resolved === 'string') return resolved;
    }
  } catch {
    // Fallback below if app is not ready or running outside Electron
  }
  try {
    const home = os.homedir();
    if (home) return fallbackSubdir ? path.join(home, fallbackSubdir) : home;
  } catch {
    // Ignore
  }
  return '';
}

function getOneDriveRoots() {
  const candidates = [
    process.env.OneDrive,
    process.env.OneDriveConsumer,
    process.env.OneDriveCommercial
  ];
  try {
    const home = os.homedir();
    if (home) candidates.push(path.join(home, 'OneDrive'));
  } catch {
    // Ignore
  }

  const seen = new Set();
  const roots = [];
  for (const dir of candidates) {
    if (!isExistingDirectory(dir)) continue;
    const resolved = path.resolve(dir);
    const key = resolved.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    roots.push(resolved);
  }
  return roots;
}

function hasMediaFiles(dirPath) {
  try {
    const entries = fs.readdirSync(dirPath, { withFileTypes: true });
    const count = Math.min(entries.length, MAX_PROBE_ENTRIES);
    for (let i = 0; i < count; i++) {
      const entry = entries[i];
      if (!entry.isFile()) continue;
      const ext = path.extname(entry.name).toLowerCase();
      if (MEDIA_EXTENSIONS.has(ext)) return true;
    }
  } catch {
    // Ignore unreadable directories
  }
  return false;
}

function collectMediaSubdirs(parentDir, maxSubdirs, addDir) {
  if (!isExistingDirectory(parentDir)) return;
  let entries;
  try {
    entries = fs.readdirSync(parentDir, { withFileTypes: true });
  } catch {
    return;
  }

  let checked = 0;
  for (const entry of entries) {
    if (checked >= maxSubdirs) break;
    if (!entry.isDirectory()) continue;
    if (entry.name.startsWith('.') || entry.name.startsWith('$')) continue;
    checked++;
    const subPath = path.join(parentDir, entry.name);
    if (hasMediaFiles(subPath)) {
      addDir(subPath);
    }
  }
}

/**
 * Auto-discover existing screenshot & clip capture directories without throwing
 * on missing or inaccessible paths.
 *
 * Includes:
 * - Pictures\Screenshots (and local fallback)
 * - OneDrive\Bilder\Bildschirmfotos & OneDrive\Pictures\Screenshots
 * - Videos\Captures (Xbox Game Bar)
 * - 1-level-deep Videos subfolders with media (NVIDIA ShadowPlay / GeForce Experience)
 * - Optional user-configured customDirs (and their 1-level-deep media subfolders)
 *
 * @param {string[]} [customDirs=[]]
 * @returns {string[]} Deduplicated array of existing directory paths
 */
function discoverCaptureFolders(customDirs = []) {
  const seen = new Set();
  const folders = [];

  const addDir = (dirPath) => {
    if (!isExistingDirectory(dirPath)) return;
    const resolved = path.resolve(dirPath);
    const key = resolved.toLowerCase();
    if (seen.has(key)) return;
    seen.add(key);
    folders.push(resolved);
  };

  const picturesDir = safeGetElectronPath('pictures', 'Pictures');
  const videosDir = safeGetElectronPath('videos', 'Videos');
  const homeDir = safeGetElectronPath('home', '');

  // 1. Standard Pictures\Screenshots
  if (picturesDir) {
    addDir(path.join(picturesDir, 'Screenshots'));
  }
  if (homeDir) {
    addDir(path.join(homeDir, 'Pictures', 'Screenshots'));
    addDir(path.join(homeDir, 'Bilder', 'Bildschirmfotos'));
  }

  // 2. OneDrive screenshot folders (DE & EN)
  for (const oneDriveRoot of getOneDriveRoots()) {
    addDir(path.join(oneDriveRoot, 'Bilder', 'Bildschirmfotos'));
    addDir(path.join(oneDriveRoot, 'Pictures', 'Screenshots'));
  }

  // 3. Xbox Game Bar (Videos\Captures) & NVIDIA ShadowPlay / GeForce Experience subfolders
  if (videosDir) {
    addDir(path.join(videosDir, 'Captures'));
    collectMediaSubdirs(videosDir, MAX_VIDEO_SUBDIRS, addDir);
  }
  if (homeDir) {
    const homeVideos = path.join(homeDir, 'Videos');
    addDir(path.join(homeVideos, 'Captures'));
    collectMediaSubdirs(homeVideos, MAX_VIDEO_SUBDIRS, addDir);
  }

  // 4. Optional user-configured custom capture folders
  if (Array.isArray(customDirs)) {
    for (const rawDir of customDirs) {
      if (typeof rawDir !== 'string' || !rawDir.trim()) continue;
      const trimmed = rawDir.trim();
      if (!isExistingDirectory(trimmed)) continue;
      addDir(trimmed);
      collectMediaSubdirs(trimmed, MAX_CUSTOM_SUBDIRS, addDir);
    }
  }

  return folders;
}

/**
 * Discover top-level watch roots so fs.watch covers screenshots, OneDrive,
 * Xbox Game Bar, NVIDIA ShadowPlay subfolders, and custom folders cleanly.
 *
 * @param {string[]} [customDirs=[]]
 * @returns {Array<{ dir: string, recursive: boolean }>}
 */
function discoverWatchRoots(customDirs = []) {
  const seen = new Set();
  const roots = [];

  const addRoot = (dirPath, recursive) => {
    if (!isExistingDirectory(dirPath)) return;
    const resolved = path.resolve(dirPath);
    const key = resolved.toLowerCase();
    if (seen.has(key)) return;
    seen.add(key);
    roots.push({ dir: resolved, recursive: Boolean(recursive) });
  };

  const picturesDir = safeGetElectronPath('pictures', 'Pictures');
  const videosDir = safeGetElectronPath('videos', 'Videos');
  const homeDir = safeGetElectronPath('home', '');

  if (picturesDir) {
    addRoot(path.join(picturesDir, 'Screenshots'), false);
  }
  if (homeDir) {
    addRoot(path.join(homeDir, 'Pictures', 'Screenshots'), false);
    addRoot(path.join(homeDir, 'Bilder', 'Bildschirmfotos'), false);
  }

  for (const oneDriveRoot of getOneDriveRoots()) {
    addRoot(path.join(oneDriveRoot, 'Bilder', 'Bildschirmfotos'), false);
    addRoot(path.join(oneDriveRoot, 'Pictures', 'Screenshots'), false);
  }

  // Watch Videos recursively so both Videos\Captures and newly created ShadowPlay game folders trigger updates
  if (videosDir) {
    addRoot(videosDir, true);
  }
  if (homeDir) {
    addRoot(path.join(homeDir, 'Videos'), true);
  }

  if (Array.isArray(customDirs)) {
    for (const rawDir of customDirs) {
      if (typeof rawDir !== 'string' || !rawDir.trim()) continue;
      addRoot(rawDir.trim(), true);
    }
  }

  return roots;
}

function makeMediaId(filePath, mtimeMs) {
  return crypto
    .createHash('sha1')
    .update(`${normalizeKey(filePath)}:${Math.floor(mtimeMs)}`)
    .digest('hex')
    .slice(0, 14);
}

function formatSizeMb(bytes) {
  if (!Number.isFinite(bytes) || bytes <= 0) return 0;
  return Math.round((bytes / (1024 * 1024)) * 100) / 100;
}

/**
 * Generates or retrieves a cached JPEG thumbnail data-URL (420px width, quality 88)
 * using an LRU Map capped at 40 entries keyed by `<path>:<mtimeMs>`.
 *
 * @param {string} filePath
 * @param {number} mtimeMs
 * @returns {string}
 */
function getThumbnailDataUrl(filePath, mtimeMs) {
  const cacheKey = `${normalizeKey(filePath)}:${Math.floor(mtimeMs)}`;
  if (thumbnailCache.has(cacheKey)) {
    const cached = thumbnailCache.get(cacheKey);
    // Refresh LRU recency
    thumbnailCache.delete(cacheKey);
    thumbnailCache.set(cacheKey, cached);
    return cached;
  }

  if (!nativeImage || typeof nativeImage.createFromPath !== 'function') {
    return '';
  }

  try {
    const img = nativeImage.createFromPath(filePath);
    if (!img || img.isEmpty()) return '';

    const size = typeof img.getSize === 'function' ? img.getSize() : null;
    const resized =
      size && size.width > THUMB_WIDTH
        ? img.resize({ width: THUMB_WIDTH })
        : img;

    const jpegBuffer = resized.toJPEG(THUMB_JPEG_QUALITY);
    if (!jpegBuffer || jpegBuffer.length === 0) return '';

    const dataUrl = `data:image/jpeg;base64,${jpegBuffer.toString('base64')}`;

    if (thumbnailCache.size >= THUMB_CACHE_MAX) {
      const oldestKey = thumbnailCache.keys().next().value;
      if (oldestKey !== undefined) {
        thumbnailCache.delete(oldestKey);
      }
    }
    thumbnailCache.set(cacheKey, dataUrl);
    return dataUrl;
  } catch {
    return '';
  }
}

function clearThumbnailCache() {
  thumbnailCache.clear();
}

/**
 * Scans discovered capture folders and returns the latest screenshots and video clips
 * sorted newest-first (`mtimeMs` descending).
 *
 * Accepts either `(customDirs, limit)` or `({ customDirs, limit })`.
 *
 * @param {string[] | { customDirs?: string[], limit?: number } | number} [arg1=[]]
 * @param {number} [arg2=24]
 * @returns {{
 *   items: Array<
 *     | { id: string, name: string, path: string, kind: 'image', ext: string, sizeMb: number, mtimeMs: number, folderName: string, thumb: string }
 *     | { id: string, name: string, path: string, kind: 'video', ext: string, sizeMb: number, mtimeMs: number, folderName: string }
 *   >,
 *   folders: string[],
 *   scannedAt: number
 * }}
 */
function scanMediaCaptures(arg1 = [], arg2 = DEFAULT_SCAN_LIMIT) {
  let customDirs = [];
  let limit = DEFAULT_SCAN_LIMIT;

  if (arg1 && typeof arg1 === 'object' && !Array.isArray(arg1)) {
    customDirs = Array.isArray(arg1.customDirs) ? arg1.customDirs : [];
    limit = arg1.limit !== undefined ? arg1.limit : DEFAULT_SCAN_LIMIT;
  } else if (typeof arg1 === 'number') {
    limit = arg1;
  } else {
    customDirs = Array.isArray(arg1) ? arg1 : [];
    limit = arg2 !== undefined ? arg2 : DEFAULT_SCAN_LIMIT;
  }

  const maxItems = Math.max(1, Math.min(200, Number(limit) || DEFAULT_SCAN_LIMIT));
  const folders = discoverCaptureFolders(customDirs);
  const seenFiles = new Set();
  const candidates = [];

  for (const folder of folders) {
    let entries;
    try {
      entries = fs.readdirSync(folder, { withFileTypes: true });
    } catch {
      continue;
    }

    const folderName = path.basename(folder);
    for (const entry of entries) {
      if (!entry.isFile()) continue;
      const ext = path.extname(entry.name).toLowerCase();
      if (!MEDIA_EXTENSIONS.has(ext)) continue;

      const fullPath = path.join(folder, entry.name);
      const fileKey = normalizeKey(fullPath);
      if (seenFiles.has(fileKey)) continue;
      seenFiles.add(fileKey);

      let stat;
      try {
        stat = fs.statSync(fullPath);
      } catch {
        continue;
      }

      if (!stat.isFile() || stat.size <= 0) continue;

      candidates.push({
        fullPath,
        name: entry.name,
        ext,
        kind: IMAGE_EXTENSIONS.has(ext) ? 'image' : 'video',
        size: stat.size,
        mtimeMs: stat.mtimeMs,
        folderName
      });
    }
  }

  candidates.sort((a, b) => b.mtimeMs - a.mtimeMs);
  const topCandidates = candidates.slice(0, maxItems);

  const items = topCandidates.map((entry) => {
    const mtimeMs = Math.floor(entry.mtimeMs);
    const baseItem = {
      id: makeMediaId(entry.fullPath, mtimeMs),
      name: entry.name,
      path: entry.fullPath,
      kind: entry.kind,
      ext: entry.ext.slice(1),
      sizeMb: formatSizeMb(entry.size),
      mtimeMs,
      folderName: entry.folderName
    };

    if (entry.kind === 'image') {
      baseItem.thumb = getThumbnailDataUrl(entry.fullPath, mtimeMs);
    }

    return baseItem;
  });

  return {
    items,
    folders,
    scannedAt: Date.now()
  };
}

/**
 * Copies a local image file into the system clipboard using Electron's nativeImage & clipboard APIs.
 *
 * @param {string} filePath
 * @returns {{ ok: boolean, error?: string }}
 */
function copyImageToClipboard(filePath) {
  if (!filePath || typeof filePath !== 'string') {
    return { ok: false, error: 'Invalid file path' };
  }
  if (
    !nativeImage ||
    typeof nativeImage.createFromPath !== 'function' ||
    !clipboard ||
    typeof clipboard.writeImage !== 'function'
  ) {
    return { ok: false, error: 'Electron clipboard API unavailable' };
  }

  try {
    const resolved = path.resolve(filePath);
    if (!fs.existsSync(resolved)) {
      return { ok: false, error: 'File not found' };
    }
    const img = nativeImage.createFromPath(resolved);
    if (!img || img.isEmpty()) {
      return { ok: false, error: 'Unable to decode image' };
    }
    clipboard.writeImage(img);
    return { ok: true };
  } catch (err) {
    return { ok: false, error: err && err.message ? err.message : 'Clipboard write failed' };
  }
}

function isRelevantWatchEvent(filename) {
  if (!filename) return true;
  const ext = path.extname(String(filename)).toLowerCase();
  // Directory events (e.g. new ShadowPlay game folder) have no extension
  if (!ext) return true;
  return MEDIA_EXTENSIONS.has(ext);
}

/**
 * Watches discovered top capture folders with fs.watch and an 800ms debounce,
 * invoking `onChanged()` whenever screenshots or clips are added, updated, or removed.
 */
class ScreenshotHubWatcher {
  /**
   * @param {Function | { onChanged?: Function, customDirs?: string[], debounceMs?: number }} [options={}]
   */
  constructor(options = {}) {
    if (typeof options === 'function') {
      this._onChanged = options;
      this._customDirs = [];
      this._debounceMs = DEFAULT_WATCH_DEBOUNCE_MS;
    } else {
      this._onChanged = typeof options.onChanged === 'function' ? options.onChanged : null;
      this._customDirs = Array.isArray(options.customDirs) ? [...options.customDirs] : [];
      this._debounceMs =
        Number.isFinite(options.debounceMs) && options.debounceMs >= 50
          ? options.debounceMs
          : DEFAULT_WATCH_DEBOUNCE_MS;
    }

    this._watchers = [];
    this._watchedFolders = [];
    this._debounceTimer = null;
    this._running = false;
  }

  isRunning() {
    return this._running;
  }

  getWatchedFolders() {
    return [...this._watchedFolders];
  }

  setOnChanged(callback) {
    this._onChanged = typeof callback === 'function' ? callback : null;
  }

  updateCustomDirs(customDirs = []) {
    this._customDirs = Array.isArray(customDirs) ? [...customDirs] : [];
    if (this._running) {
      this.start(this._customDirs);
    }
  }

  _scheduleEmit() {
    if (!this._running) return;
    if (this._debounceTimer) {
      clearTimeout(this._debounceTimer);
    }
    this._debounceTimer = setTimeout(() => {
      this._debounceTimer = null;
      if (!this._running || !this._onChanged) return;
      try {
        this._onChanged();
      } catch {
        // Keep watcher alive even if consumer callback throws
      }
    }, this._debounceMs);
  }

  _attachWatcher(dir, recursive) {
    const onEvent = (_eventType, filename) => {
      if (isRelevantWatchEvent(filename)) {
        this._scheduleEmit();
      }
    };

    try {
      const watcher = fs.watch(dir, { recursive, persistent: false }, onEvent);
      watcher.on('error', () => {
        // Ignore transient OS/OneDrive/unmounted drive watcher errors
      });
      this._watchers.push(watcher);
      this._watchedFolders.push(dir);
      return true;
    } catch {
      if (recursive) {
        // Fallback to non-recursive watch if recursive is unsupported
        return this._attachWatcher(dir, false);
      }
      return false;
    }
  }

  start(customDirs) {
    if (Array.isArray(customDirs)) {
      this._customDirs = [...customDirs];
    }

    this.stop();
    this._running = true;

    const roots = discoverWatchRoots(this._customDirs);
    const useRecursiveOnPlatform = process.platform === 'win32' || process.platform === 'darwin';
    const seen = new Set();

    for (const root of roots) {
      const key = normalizeKey(root.dir);
      if (seen.has(key)) continue;
      seen.add(key);

      const wantRecursive = Boolean(root.recursive && useRecursiveOnPlatform);
      const attached = this._attachWatcher(root.dir, wantRecursive);

      // If recursive watch wasn't used on a parent folder (e.g. Videos), also watch known subfolders directly
      if (!wantRecursive && root.recursive && attached) {
        for (const subDir of discoverCaptureFolders(this._customDirs)) {
          if (subDir.toLowerCase().startsWith(key + path.sep)) {
            const subKey = normalizeKey(subDir);
            if (!seen.has(subKey)) {
              seen.add(subKey);
              this._attachWatcher(subDir, false);
            }
          }
        }
      }
    }

    return this.getWatchedFolders();
  }

  stop() {
    this._running = false;
    if (this._debounceTimer) {
      clearTimeout(this._debounceTimer);
      this._debounceTimer = null;
    }
    for (const watcher of this._watchers) {
      try {
        watcher.close();
      } catch {
        // Ignore
      }
    }
    this._watchers = [];
    this._watchedFolders = [];
  }
}

module.exports = {
  IMAGE_EXTENSIONS,
  VIDEO_EXTENSIONS,
  MEDIA_EXTENSIONS,
  discoverCaptureFolders,
  discoverWatchRoots,
  scanMediaCaptures,
  copyImageToClipboard,
  clearThumbnailCache,
  ScreenshotHubWatcher
};
