const crypto = require('crypto');
const fs = require('fs');
const os = require('os');
const path = require('path');

let electronMod = null;
try {
  const mod = require('electron');
  if (mod && typeof mod === 'object') {
    electronMod = mod;
  }
} catch {
  electronMod = null;
}

const DEFAULT_PORTAL_DEBOUNCE_MS = 250;
const DEFAULT_PORTAL_MAX_ITEMS = 80;
const DEFAULT_RULES_DEBOUNCE_MS = 1200;

const IGNORED_EXACT_NAMES = new Set([
  'desktop.ini',
  'thumbs.db',
  '.ds_store',
  'iconcache.db',
  'ntuser.dat'
]);

const IGNORED_TEMP_EXTENSIONS = new Set([
  '.tmp',
  '.temp',
  '.crdownload',
  '.part',
  '.partial',
  '.download',
  '.opdownload',
  '.filepart',
  '.!ut',
  '.!qb'
]);

/**
 * Built-in Auto-Sort rule preset templates (Fences 5 style).
 * `suggestedFenceTitle` helps DeskPulse bind a rule to a matching Fence by title
 * or create one when the user activates a preset.
 */
const RULE_PRESETS = [
  {
    id: 'preset-images',
    name: 'Screenshots & Bilder',
    enabled: true,
    matchType: 'ext',
    pattern: '.png,.jpg,.jpeg,.webp,.gif,.bmp,.svg,.heic,.avif,.tiff,.ico',
    targetFenceId: '',
    suggestedFenceTitle: 'Bilder'
  },
  {
    id: 'preset-installers',
    name: 'Installer & Setup',
    enabled: true,
    matchType: 'keyword',
    pattern: 'setup,installer,install,.msi,.msix,.appx',
    targetFenceId: '',
    suggestedFenceTitle: 'Programme'
  },
  {
    id: 'preset-documents',
    name: 'Dokumente & PDFs',
    enabled: true,
    matchType: 'ext',
    pattern: '.pdf,.doc,.docx,.xls,.xlsx,.ppt,.pptx,.txt,.md,.rtf,.odt,.ods,.csv,.epub',
    targetFenceId: '',
    suggestedFenceTitle: 'Dokumente'
  },
  {
    id: 'preset-games',
    name: 'Spiele-Verknüpfungen',
    enabled: true,
    matchType: 'type',
    pattern: 'game',
    targetFenceId: '',
    suggestedFenceTitle: 'Spiele'
  }
];

const GAME_URL_PROTOCOL_RE =
  /\b(?:steam|com\.epicgames\.launcher|uplay|ubisoft|upc|origin2?|ea|eadm|battlenet|blizzard|goggalaxy|riotclient|xbox|ms-xbl-[a-z0-9-]+|rockstar|playnite|itch|minecraft|roblox-player):\/\//i;

const GAME_PATH_MARKERS = [
  '\\steam\\',
  '\\steamapps\\',
  '\\epic games\\',
  '\\ubisoft\\',
  '\\ubisoft game launcher\\',
  '\\ea games\\',
  '\\origin games\\',
  '\\riot games\\',
  '\\battle.net\\',
  '\\blizzard\\',
  '\\gog galaxy\\',
  '\\gog games\\',
  '\\xboxgames\\',
  '\\rockstar games\\',
  '\\playnite\\',
  '\\minecraft\\',
  'steam.exe',
  'epicgameslauncher.exe',
  'upc.exe',
  'eadesktop.exe',
  'riotclientservices.exe',
  'battle.net.exe',
  'galaxyclient.exe'
];

const GAME_ARG_MARKERS = [
  '-applaunch',
  'rungameid',
  'com.epicgames.launcher',
  '--launch-product',
  'uplay://',
  'steam://'
];

const GAME_LAUNCHER_NAME_KEYWORDS = [
  'steam',
  'epic games',
  'ubisoft connect',
  'uplay',
  'battle.net',
  'riot client',
  'ea app',
  'gog galaxy',
  'playnite',
  'minecraft',
  'roblox',
  'valorant',
  'league of legends',
  'fortnite',
  'counter-strike',
  'cyberpunk 2077',
  'elden ring',
  'grand theft auto',
  'call of duty'
];

function getElectronApp() {
  return electronMod && electronMod.app && typeof electronMod.app.getPath === 'function'
    ? electronMod.app
    : null;
}

function getElectronShell() {
  return electronMod && electronMod.shell ? electronMod.shell : null;
}

function getUserDesktopPath() {
  const app = getElectronApp();
  if (app) {
    try {
      const p = app.getPath('desktop');
      if (p) return path.resolve(p);
    } catch {
      // Fallback below
    }
  }
  return path.resolve(path.join(os.homedir(), 'Desktop'));
}

function expandEnvVars(inputPath) {
  if (!inputPath) return '';
  return String(inputPath).replace(/%([^%]+)%/g, (_, key) => process.env[key] || `%${key}%`);
}

function normalizePathKey(p) {
  if (!p) return '';
  try {
    return path.resolve(String(p)).replace(/[\\/]+$/, '').toLowerCase();
  } catch {
    return String(p).trim().toLowerCase();
  }
}

function resolvePortalPath(rawPath) {
  if (!rawPath || typeof rawPath !== 'string') return '';
  let trimmed = rawPath.trim();
  if (!trimmed) return '';

  const app = getElectronApp();
  const home = os.homedir();
  const lower = trimmed.toLowerCase();

  if (lower === 'downloads') {
    try { return path.resolve(app ? app.getPath('downloads') : path.join(home, 'Downloads')); } catch {}
  } else if (lower === 'documents' || lower === 'dokumente') {
    try { return path.resolve(app ? app.getPath('documents') : path.join(home, 'Documents')); } catch {}
  } else if (lower === 'pictures' || lower === 'bilder') {
    try { return path.resolve(app ? app.getPath('pictures') : path.join(home, 'Pictures')); } catch {}
  } else if (lower === 'screenshots') {
    try {
      const pics = app ? app.getPath('pictures') : path.join(home, 'Pictures');
      return path.resolve(path.join(pics, 'Screenshots'));
    } catch {}
  } else if (lower === 'videos') {
    try { return path.resolve(app ? app.getPath('videos') : path.join(home, 'Videos')); } catch {}
  } else if (lower === 'desktop') {
    return getUserDesktopPath();
  }

  trimmed = expandEnvVars(trimmed);
  if (trimmed === '~' || trimmed.startsWith('~/') || trimmed.startsWith('~\\')) {
    trimmed = path.join(home, trimmed.slice(1));
  }

  return path.resolve(trimmed);
}

/**
 * Returns true if a filename should be excluded from portals & desktop auto-sort
 * (Windows metadata files, dotfiles, Office locks, browser partial downloads, temp files).
 */
function isIgnoredFileName(fileName) {
  if (!fileName || typeof fileName !== 'string') return true;
  const base = path.basename(fileName).trim();
  if (!base) return true;

  const lower = base.toLowerCase();
  if (IGNORED_EXACT_NAMES.has(lower)) return true;
  if (lower.startsWith('.') || lower.startsWith('~$')) return true;

  const ext = path.extname(lower);
  if (IGNORED_TEMP_EXTENSIONS.has(ext)) return true;

  // Catch suffixed atomic temp files such as `foo.json.tmp-12345` or `foo.crdownload`
  if (/\.tmp(?:[-._]\d+)?$/i.test(lower)) return true;
  if (/\.crdownload$/i.test(lower)) return true;

  return false;
}

function formatPortalItemName(fileName, isDirectory) {
  let name = String(fileName || '');
  if (!isDirectory) {
    const ext = path.extname(name).toLowerCase();
    if (ext === '.lnk' || ext === '.exe' || ext === '.url') {
      const stripped = name.slice(0, -ext.length);
      if (stripped) name = stripped;
    }
  }
  return name;
}

function makePortalItemId(fullPath) {
  const hash = crypto
    .createHash('sha1')
    .update(normalizePathKey(fullPath))
    .digest('hex')
    .slice(0, 12);
  return `portal-${hash}`;
}

/**
 * Scans a live portal directory and returns items shaped identically to Fence items.
 * Filters out `desktop.ini`, `thumbs.db`, hidden dotfiles, and `.tmp`/`.crdownload` temp files.
 * Sorts folders first, then newest-modified items first.
 */
function scanPortalItems(portalPath, maxItems = DEFAULT_PORTAL_MAX_ITEMS) {
  const resolved = resolvePortalPath(portalPath);
  if (!resolved) return [];

  const limit = Number.isFinite(Number(maxItems)) && Number(maxItems) > 0
    ? Math.floor(Number(maxItems))
    : DEFAULT_PORTAL_MAX_ITEMS;

  let dirStat;
  try {
    dirStat = fs.statSync(resolved);
    if (!dirStat.isDirectory()) return [];
  } catch {
    return [];
  }

  let entries;
  try {
    entries = fs.readdirSync(resolved, { withFileTypes: true });
  } catch {
    return [];
  }

  const items = [];
  for (const entry of entries) {
    const entryName = typeof entry === 'string' ? entry : entry.name;
    if (isIgnoredFileName(entryName)) continue;

    const fullPath = path.join(resolved, entryName);
    let stat = null;
    try {
      stat = fs.statSync(fullPath);
    } catch {
      try {
        stat = fs.lstatSync(fullPath);
      } catch {
        continue;
      }
    }

    const isDirectory = typeof stat.isDirectory === 'function' ? stat.isDirectory() : false;
    const mtimeMs = Number(stat.mtimeMs) || 0;

    items.push({
      id: makePortalItemId(fullPath),
      name: formatPortalItemName(entryName, isDirectory),
      path: fullPath,
      isDirectory,
      isPortalItem: true,
      mtimeMs
    });
  }

  items.sort((a, b) => {
    if (a.isDirectory !== b.isDirectory) {
      return a.isDirectory ? -1 : 1;
    }
    if (b.mtimeMs !== a.mtimeMs) {
      return b.mtimeMs - a.mtimeMs;
    }
    return a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' });
  });

  return items.slice(0, limit);
}

/**
 * Returns common Windows folders suitable for 1-click Live Folder Portal creation.
 */
function getPortalFolderPresets() {
  const app = getElectronApp();
  const home = os.homedir();
  const safePath = (key, fallbackSub) => {
    if (app) {
      try {
        return path.resolve(app.getPath(key));
      } catch {}
    }
    return path.resolve(path.join(home, fallbackSub));
  };

  const pictures = safePath('pictures', 'Pictures');
  const candidates = [
    { id: 'downloads', name: 'Downloads', path: safePath('downloads', 'Downloads') },
    { id: 'screenshots', name: 'Screenshots', path: path.join(pictures, 'Screenshots') },
    { id: 'documents', name: 'Dokumente', path: safePath('documents', 'Documents') },
    { id: 'pictures', name: 'Bilder', path: pictures },
    { id: 'videos', name: 'Videos', path: safePath('videos', 'Videos') },
    { id: 'desktop', name: 'Desktop', path: getUserDesktopPath() }
  ];

  return candidates.map((entry) => ({
    ...entry,
    exists: (() => {
      try { return fs.statSync(entry.path).isDirectory(); } catch { return false; }
    })()
  }));
}

/**
 * Manages live `fs.watch` handles for any Fence with `fence.portalPath`.
 */
class FolderPortalManager {
  constructor(options = {}) {
    this.onPortalChanged = typeof options.onPortalChanged === 'function' ? options.onPortalChanged : null;
    this.onError = typeof options.onError === 'function' ? options.onError : null;
    this.debounceMs = Number.isFinite(Number(options.debounceMs))
      ? Math.max(50, Number(options.debounceMs))
      : DEFAULT_PORTAL_DEBOUNCE_MS;
    this.maxItems = Number.isFinite(Number(options.maxItems)) && Number(options.maxItems) > 0
      ? Math.floor(Number(options.maxItems))
      : DEFAULT_PORTAL_MAX_ITEMS;

    /** @type {Map<string, { fenceId: string, portalPath: string, normalizedPath: string, watcher: fs.FSWatcher | null, debounceTimer: NodeJS.Timeout | null, lastItems: Array, closed: boolean }>} */
    this.watchers = new Map();
  }

  setOnPortalChanged(callback) {
    this.onPortalChanged = typeof callback === 'function' ? callback : null;
  }

  _emitChanged(fenceId, items) {
    if (!this.onPortalChanged) return;
    try {
      this.onPortalChanged(fenceId, items);
    } catch (err) {
      if (this.onError) {
        try { this.onError(fenceId, err); } catch {}
      }
    }
  }

  _emitError(fenceId, err) {
    if (!this.onError) return;
    try {
      this.onError(fenceId, err);
    } catch {
      // Never propagate error handler crashes
    }
  }

  _scheduleScan(fenceId) {
    const entry = this.watchers.get(fenceId);
    if (!entry || entry.closed) return;

    if (entry.debounceTimer) {
      clearTimeout(entry.debounceTimer);
    }

    entry.debounceTimer = setTimeout(() => {
      entry.debounceTimer = null;
      const current = this.watchers.get(fenceId);
      if (!current || current.closed) return;

      let dirExists = false;
      try {
        dirExists = fs.statSync(current.portalPath).isDirectory();
      } catch {
        dirExists = false;
      }

      if (!dirExists) {
        // Folder was deleted or unmounted -> gracefully stop watching without crashing
        this.stopWatcher(fenceId);
        this._emitChanged(fenceId, []);
        return;
      }

      const items = scanPortalItems(current.portalPath, this.maxItems);
      current.lastItems = items;
      this._emitChanged(fenceId, items);
    }, this.debounceMs);

    if (typeof entry.debounceTimer.unref === 'function') {
      entry.debounceTimer.unref();
    }
  }

  _startWatcher(fenceId, rawPortalPath) {
    const resolved = resolvePortalPath(rawPortalPath);
    if (!resolved) return false;

    let isDir = false;
    try {
      isDir = fs.statSync(resolved).isDirectory();
    } catch {
      isDir = false;
    }

    if (!isDir) {
      this._emitChanged(fenceId, []);
      return false;
    }

    const entry = {
      fenceId,
      portalPath: resolved,
      normalizedPath: normalizePathKey(resolved),
      watcher: null,
      debounceTimer: null,
      lastItems: [],
      closed: false
    };

    try {
      const watcher = fs.watch(resolved, { persistent: false }, (_eventType, filename) => {
        if (entry.closed) return;
        if (filename && isIgnoredFileName(String(filename))) return;
        this._scheduleScan(fenceId);
      });

      watcher.on('error', (err) => {
        // Gracefully stop watching if folder is deleted, unmounted, or loses permissions
        const wasActive = this.watchers.get(fenceId) === entry;
        this.stopWatcher(fenceId);
        this._emitError(fenceId, err);
        if (wasActive) {
          let stillExists = false;
          try { stillExists = fs.statSync(resolved).isDirectory(); } catch {}
          if (!stillExists) {
            this._emitChanged(fenceId, []);
          }
        }
      });

      entry.watcher = watcher;
      this.watchers.set(fenceId, entry);

      const initialItems = scanPortalItems(resolved, this.maxItems);
      entry.lastItems = initialItems;
      this._emitChanged(fenceId, initialItems);
      return true;
    } catch (err) {
      this._emitError(fenceId, err);
      this._emitChanged(fenceId, []);
      return false;
    }
  }

  /**
   * Starts/stops `fs.watch` handles cleanly whenever fences or `folderPortalsEnabled` changes.
   */
  syncWatchers(fences, enabled = true) {
    if (!enabled || !Array.isArray(fences)) {
      this.stopAll();
      return;
    }

    const desired = new Map();
    for (const fence of fences) {
      if (!fence || !fence.id || !fence.portalPath) continue;
      const resolved = resolvePortalPath(fence.portalPath);
      if (!resolved) continue;
      desired.set(String(fence.id), {
        portalPath: resolved,
        normalizedPath: normalizePathKey(resolved)
      });
    }

    // Stop removed or repointed watchers
    for (const [fenceId, existing] of Array.from(this.watchers.entries())) {
      const target = desired.get(fenceId);
      if (!target || target.normalizedPath !== existing.normalizedPath) {
        this.stopWatcher(fenceId);
      }
    }

    // Start new watchers
    for (const [fenceId, target] of desired.entries()) {
      const existing = this.watchers.get(fenceId);
      if (existing && !existing.closed && existing.normalizedPath === target.normalizedPath) {
        continue;
      }
      this._startWatcher(fenceId, target.portalPath);
    }
  }

  refreshFence(fenceId) {
    const entry = this.watchers.get(String(fenceId));
    if (!entry || entry.closed) return [];
    let isDir = false;
    try { isDir = fs.statSync(entry.portalPath).isDirectory(); } catch {}
    if (!isDir) {
      this.stopWatcher(fenceId);
      this._emitChanged(String(fenceId), []);
      return [];
    }
    const items = scanPortalItems(entry.portalPath, this.maxItems);
    entry.lastItems = items;
    this._emitChanged(String(fenceId), items);
    return items;
  }

  getLastItems(fenceId) {
    const entry = this.watchers.get(String(fenceId));
    return entry ? entry.lastItems : [];
  }

  isWatching(fenceId) {
    const entry = this.watchers.get(String(fenceId));
    return !!(entry && !entry.closed && entry.watcher);
  }

  getWatchedFenceIds() {
    return Array.from(this.watchers.keys());
  }

  stopWatcher(fenceId) {
    const key = String(fenceId);
    const entry = this.watchers.get(key);
    if (!entry) return;
    entry.closed = true;
    this.watchers.delete(key);

    if (entry.debounceTimer) {
      clearTimeout(entry.debounceTimer);
      entry.debounceTimer = null;
    }
    if (entry.watcher) {
      try {
        entry.watcher.close();
      } catch {
        // Ignore already-closed handle errors
      }
      entry.watcher = null;
    }
  }

  stopAll() {
    for (const fenceId of Array.from(this.watchers.keys())) {
      this.stopWatcher(fenceId);
    }
  }
}

// ============================================================================
// Auto-Sort Rules Engine
// ============================================================================

function readSmallTextPreview(filePath, maxBytes = 8192) {
  let fd = null;
  try {
    fd = fs.openSync(filePath, 'r');
    const buf = Buffer.alloc(maxBytes);
    const bytesRead = fs.readSync(fd, buf, 0, maxBytes, 0);
    if (bytesRead <= 0) return '';
    const slice = buf.subarray(0, bytesRead);
    const isUtf16 = slice.length >= 2 && ((slice[0] === 0xff && slice[1] === 0xfe) || slice[1] === 0x00);
    return slice.toString(isUtf16 ? 'utf16le' : 'utf8');
  } catch {
    return '';
  } finally {
    if (fd !== null) {
      try { fs.closeSync(fd); } catch {}
    }
  }
}

function readLnkPrintableText(filePath, maxBytes = 16384) {
  let fd = null;
  try {
    fd = fs.openSync(filePath, 'r');
    const buf = Buffer.alloc(maxBytes);
    const bytesRead = fs.readSync(fd, buf, 0, maxBytes, 0);
    if (bytesRead <= 0) return '';
    const slice = buf.subarray(0, bytesRead);
    const latin = slice.toString('latin1');
    const utf16 = slice.toString('utf16le').replace(/\u0000/g, '');
    return `${latin}\n${utf16}`;
  } catch {
    return '';
  } finally {
    if (fd !== null) {
      try { fs.closeSync(fd); } catch {}
    }
  }
}

function containsGamePathMarker(text) {
  if (!text) return false;
  const lower = String(text).toLowerCase().replace(/\//g, '\\');
  for (const marker of GAME_PATH_MARKERS) {
    if (lower.includes(marker)) return true;
  }
  return false;
}

function containsGameArgMarker(text) {
  if (!text) return false;
  const lower = String(text).toLowerCase();
  for (const marker of GAME_ARG_MARKERS) {
    if (lower.includes(marker)) return true;
  }
  return false;
}

/**
 * Heuristically determines whether a file is a PC game shortcut
 * (Steam, Epic Games, Ubisoft Connect, EA/Origin, Battle.net, GOG, Riot, Xbox, etc.).
 */
function isGameShortcut(filePath, lowerBaseName, ext, isDirectory) {
  if (isDirectory) return false;

  // 1. .url Internet shortcuts (Steam, Epic, Ubisoft, EA, Riot, etc.)
  if (ext === '.url') {
    const content = readSmallTextPreview(filePath, 8192);
    if (content) {
      if (GAME_URL_PROTOCOL_RE.test(content)) return true;
      const urlMatch = content.match(/^\s*URL\s*=\s*(.+)\s*$/im);
      if (urlMatch && urlMatch[1]) {
        const urlVal = urlMatch[1].trim();
        if (GAME_URL_PROTOCOL_RE.test(urlVal) || containsGamePathMarker(urlVal)) {
          return true;
        }
      }
      const iconMatch = content.match(/^\s*IconFile\s*=\s*(.+)\s*$/im);
      if (iconMatch && iconMatch[1] && containsGamePathMarker(iconMatch[1])) {
        return true;
      }
    }
  }

  // 2. .lnk Windows shortcuts (read via Electron shell when available, plus binary fallback)
  if (ext === '.lnk') {
    const shell = getElectronShell();
    if (shell && typeof shell.readShortcutLink === 'function') {
      try {
        const sc = shell.readShortcutLink(filePath);
        if (sc) {
          const combinedPaths = [sc.target, sc.cwd, sc.icon].filter(Boolean).join('\n');
          const combinedArgs = [sc.args, sc.description].filter(Boolean).join('\n');
          if (
            containsGamePathMarker(combinedPaths) ||
            containsGameArgMarker(combinedArgs) ||
            GAME_URL_PROTOCOL_RE.test(combinedArgs) ||
            GAME_URL_PROTOCOL_RE.test(combinedPaths)
          ) {
            return true;
          }
        }
      } catch {
        // Fallback to lightweight binary scan below
      }
    }

    const rawText = readLnkPrintableText(filePath, 16384);
    if (
      rawText &&
      (containsGamePathMarker(rawText) ||
        containsGameArgMarker(rawText) ||
        GAME_URL_PROTOCOL_RE.test(rawText))
    ) {
      return true;
    }
  }

  // 3. Direct path or launcher/game name check (restricted to shortcuts & executables)
  if (ext === '.lnk' || ext === '.url' || ext === '.exe') {
    if (containsGamePathMarker(filePath)) return true;
    const stem = lowerBaseName.slice(0, -ext.length);
    for (const kw of GAME_LAUNCHER_NAME_KEYWORDS) {
      if (stem.includes(kw)) return true;
    }
  }

  return false;
}

function parsePatternTokens(pattern, splitSpaces = false) {
  if (!pattern) return [];
  const raw = Array.isArray(pattern) ? pattern.join(',') : String(pattern);
  const splitter = splitSpaces ? /[,;|\s]+/ : /[,;|]+/;
  return raw
    .split(splitter)
    .map((t) => t.trim().toLowerCase())
    .filter(Boolean);
}

/**
 * Matches a single file path against an ordered list of Auto-Sort rules.
 * Returns the first enabled matching rule, or `null` if none match.
 *
 * Rule schema:
 * `{ id, name, enabled, matchType: 'ext' | 'keyword' | 'type', pattern, targetFenceId }`
 *
 * @param {string} filePath
 * @param {Array<object>} rules
 * @param {{ isDirectory?: boolean }} [itemMeta] Optional pre-computed metadata
 * @returns {object | null}
 */
function matchItemToRule(filePath, rules, itemMeta = null) {
  if (!filePath || typeof filePath !== 'string' || !Array.isArray(rules) || rules.length === 0) {
    return null;
  }

  const baseName = path.basename(filePath);
  if (isIgnoredFileName(baseName)) return null;

  const lowerName = baseName.toLowerCase();
  const ext = path.extname(lowerName);

  let isDirectory = false;
  if (itemMeta && typeof itemMeta.isDirectory === 'boolean') {
    isDirectory = itemMeta.isDirectory;
  } else {
    try {
      isDirectory = fs.statSync(filePath).isDirectory();
    } catch {
      isDirectory = false;
    }
  }

  let cachedGameResult = null;

  for (const rule of rules) {
    if (!rule || rule.enabled === false) continue;
    const matchType = String(rule.matchType || '').trim().toLowerCase();
    if (!matchType || !rule.pattern) continue;

    if (matchType === 'ext') {
      if (isDirectory || !ext) continue;
      const exts = parsePatternTokens(rule.pattern, true).map((t) => (t.startsWith('.') ? t : `.${t}`));
      if (exts.includes(ext)) {
        return rule;
      }
    } else if (matchType === 'keyword') {
      const keywords = parsePatternTokens(rule.pattern, false);
      for (const kw of keywords) {
        if (kw.startsWith('.')) {
          if (!isDirectory && ext === kw) return rule;
        } else if (lowerName.includes(kw)) {
          return rule;
        }
      }
    } else if (matchType === 'type') {
      const types = parsePatternTokens(rule.pattern, true);
      for (const t of types) {
        if (t === 'folder' || t === 'directory' || t === 'dir' || t === 'ordner') {
          if (isDirectory) return rule;
        } else if (t === 'file' || t === 'datei') {
          if (!isDirectory) return rule;
        } else if (t === 'shortcut' || t === 'link' || t === 'verknüpfung') {
          if (!isDirectory && (ext === '.lnk' || ext === '.url')) return rule;
        } else if (t === 'game' || t === 'spiel' || t === 'spiele') {
          if (cachedGameResult === null) {
            cachedGameResult = isGameShortcut(filePath, lowerName, ext, isDirectory);
          }
          if (cachedGameResult) return rule;
        }
      }
    }
  }

  return null;
}

/**
 * Collects a normalized lowercase Set of all file paths already referenced inside any Fence
 * (checking both `item.path` and `item.originalPath`).
 */
function collectFenceItemPathSet(fences) {
  const pathSet = new Set();
  if (!Array.isArray(fences)) return pathSet;

  for (const fence of fences) {
    if (!fence || !Array.isArray(fence.items)) continue;
    for (const item of fence.items) {
      if (!item) continue;
      if (item.path) pathSet.add(normalizePathKey(item.path));
      if (item.originalPath) pathSet.add(normalizePathKey(item.originalPath));
    }
  }
  return pathSet;
}

/**
 * Instantiates copies of the built-in preset rules, automatically linking `targetFenceId`
 * when a Fence with a matching title already exists.
 */
function createRulesFromPresets(fences = []) {
  const fenceByTitle = new Map();
  if (Array.isArray(fences)) {
    for (const f of fences) {
      if (f && f.id && f.title) {
        fenceByTitle.set(String(f.title).trim().toLowerCase(), f.id);
      }
    }
  }

  return RULE_PRESETS.map((preset) => {
    const matchedFenceId =
      fenceByTitle.get(String(preset.suggestedFenceTitle || '').trim().toLowerCase()) || '';
    return {
      id: preset.id,
      name: preset.name,
      enabled: preset.enabled,
      matchType: preset.matchType,
      pattern: preset.pattern,
      targetFenceId: matchedFenceId,
      suggestedFenceTitle: preset.suggestedFenceTitle
    };
  });
}

/**
 * Evaluates a list of file paths (or item objects) against Auto-Sort rules.
 * Skips ignored/temp files and (when `fences` is passed) files already placed inside any Fence.
 *
 * @param {Array<string | { path: string, isDirectory?: boolean }> | string} itemsOrPaths
 * @param {Array<object>} rules
 * @param {{ fences?: Array<object>, skipExisting?: boolean, requireValidTargetFence?: boolean }} [options]
 * @returns {Array<{ filePath: string, rule: object, targetFenceId: string }>}
 */
function evaluateFenceRules(itemsOrPaths, rules, options = {}) {
  const list = Array.isArray(itemsOrPaths)
    ? itemsOrPaths
    : itemsOrPaths
      ? [itemsOrPaths]
      : [];
  if (list.length === 0 || !Array.isArray(rules) || rules.length === 0) {
    return [];
  }

  const fences = Array.isArray(options.fences) ? options.fences : [];
  const skipExisting = options.skipExisting !== false;
  const requireValidTargetFence = !!options.requireValidTargetFence;

  const existingPaths = skipExisting ? collectFenceItemPathSet(fences) : new Set();
  const validFenceIds = requireValidTargetFence
    ? new Set(fences.filter((f) => f && f.id).map((f) => String(f.id)))
    : null;

  const effectiveRules = validFenceIds
    ? rules.filter((r) => r && r.enabled !== false && r.targetFenceId && validFenceIds.has(String(r.targetFenceId)))
    : rules;

  if (effectiveRules.length === 0) return [];

  const matches = [];
  const seen = new Set();

  for (const entry of list) {
    const filePath = typeof entry === 'string' ? entry : entry && entry.path;
    if (!filePath || typeof filePath !== 'string') continue;

    const normKey = normalizePathKey(filePath);
    if (!normKey || seen.has(normKey)) continue;
    seen.add(normKey);

    if (isIgnoredFileName(path.basename(filePath))) continue;
    if (skipExisting && existingPaths.has(normKey)) continue;

    const itemMeta =
      entry && typeof entry === 'object' && typeof entry.isDirectory === 'boolean'
        ? { isDirectory: entry.isDirectory }
        : null;

    const rule = matchItemToRule(filePath, effectiveRules, itemMeta);
    if (rule) {
      matches.push({
        filePath,
        rule,
        targetFenceId: rule.targetFenceId || ''
      });
    }
  }

  return matches;
}

/**
 * Watches the user's Desktop directory (`app.getPath('desktop')`) with a 1200ms debounce
 * so newly dropped or created Desktop files are matched against active Auto-Sort rules
 * and forwarded to `onRuleMatched(filePath, rule)`.
 */
class DesktopRulesWatcher {
  constructor(options = {}) {
    this.onRuleMatched = typeof options.onRuleMatched === 'function' ? options.onRuleMatched : null;
    this.onError = typeof options.onError === 'function' ? options.onError : null;
    this.getRules = typeof options.getRules === 'function' ? options.getRules : null;
    this.getFences = typeof options.getFences === 'function' ? options.getFences : null;
    this.desktopPath = options.desktopPath ? path.resolve(options.desktopPath) : getUserDesktopPath();
    this.debounceMs = Number.isFinite(Number(options.debounceMs))
      ? Math.max(100, Number(options.debounceMs))
      : DEFAULT_RULES_DEBOUNCE_MS;

    this.enabled = false;
    this.rules = Array.isArray(options.rules) ? options.rules : [];
    this.fences = Array.isArray(options.fences) ? options.fences : [];

    this.watcher = null;
    /** @type {Map<string, NodeJS.Timeout>} */
    this.pendingTimers = new Map();
    /** @type {Set<string>} */
    this.knownDesktopPaths = new Set();
    /** @type {Map<string, number>} */
    this.recentlyMatched = new Map();
  }

  setOnRuleMatched(callback) {
    this.onRuleMatched = typeof callback === 'function' ? callback : null;
  }

  _getCurrentRules() {
    if (this.getRules) {
      try {
        const res = this.getRules();
        if (Array.isArray(res)) return res;
      } catch {}
    }
    return this.rules;
  }

  _getCurrentFences() {
    if (this.getFences) {
      try {
        const res = this.getFences();
        if (Array.isArray(res)) return res;
      } catch {}
    }
    return this.fences;
  }

  _snapshotDesktop() {
    this.knownDesktopPaths.clear();
    try {
      if (!fs.existsSync(this.desktopPath)) return;
      const entries = fs.readdirSync(this.desktopPath);
      for (const name of entries) {
        if (isIgnoredFileName(name)) continue;
        this.knownDesktopPaths.add(normalizePathKey(path.join(this.desktopPath, name)));
      }
    } catch {
      // Ignore unreadable desktop snapshot
    }
  }

  _scheduleFileEvaluation(fullPath) {
    const key = normalizePathKey(fullPath);
    if (!key) return;

    const existingTimer = this.pendingTimers.get(key);
    if (existingTimer) {
      clearTimeout(existingTimer);
    }

    const timer = setTimeout(() => {
      this.pendingTimers.delete(key);
      if (!this.enabled) return;

      // File may have been moved/deleted/renamed before debounce settled
      if (!fs.existsSync(fullPath)) {
        this.knownDesktopPaths.delete(key);
        return;
      }

      if (isIgnoredFileName(path.basename(fullPath))) return;

      // Mark as known now that it has settled on Desktop
      this.knownDesktopPaths.add(key);

      // Avoid rapid duplicate notifications for the exact same file within 5 seconds
      const now = Date.now();
      const lastMatchedAt = this.recentlyMatched.get(key) || 0;
      if (now - lastMatchedAt < 5000) return;

      const fences = this._getCurrentFences();
      const existingFencePaths = collectFenceItemPathSet(fences);
      if (existingFencePaths.has(key)) return;

      const rules = this._getCurrentRules();
      const matchedRule = matchItemToRule(fullPath, rules);
      if (!matchedRule) return;

      this.recentlyMatched.set(key, now);
      // Prune stale entries from recentlyMatched map
      if (this.recentlyMatched.size > 200) {
        for (const [k, ts] of this.recentlyMatched.entries()) {
          if (now - ts > 30000) this.recentlyMatched.delete(k);
        }
      }

      if (this.onRuleMatched) {
        try {
          this.onRuleMatched(fullPath, matchedRule);
        } catch (err) {
          if (this.onError) {
            try { this.onError(err); } catch {}
          }
        }
      }
    }, this.debounceMs);

    if (typeof timer.unref === 'function') {
      timer.unref();
    }

    this.pendingTimers.set(key, timer);
  }

  _handleFsEvent(eventType, filename) {
    if (!this.enabled) return;

    if (!filename) {
      // Fallback scan when OS drops filename on burst events
      try {
        const entries = fs.readdirSync(this.desktopPath);
        for (const name of entries) {
          if (isIgnoredFileName(name)) continue;
          const fullPath = path.join(this.desktopPath, name);
          const key = normalizePathKey(fullPath);
          if (!this.knownDesktopPaths.has(key)) {
            this._scheduleFileEvaluation(fullPath);
          }
        }
      } catch {}
      return;
    }

    const nameStr = String(filename);
    if (isIgnoredFileName(nameStr)) return;

    const fullPath = path.join(this.desktopPath, nameStr);
    const key = normalizePathKey(fullPath);

    if (!fs.existsSync(fullPath)) {
      // Deleted or moved away: clear pending timer & forget so future re-drops match
      const t = this.pendingTimers.get(key);
      if (t) {
        clearTimeout(t);
        this.pendingTimers.delete(key);
      }
      this.knownDesktopPaths.delete(key);
      this.recentlyMatched.delete(key);
      return;
    }

    // Ignore plain edits to files that were already sitting on the Desktop
    if (eventType === 'change' && this.knownDesktopPaths.has(key) && !this.pendingTimers.has(key)) {
      return;
    }

    // New or newly renamed file (or still-writing pending file) -> debounce 1200ms
    if (!this.knownDesktopPaths.has(key) || this.pendingTimers.has(key)) {
      this._scheduleFileEvaluation(fullPath);
    }
  }

  /**
   * Updates rules/fences and starts or stops the Desktop watcher according to `fenceRulesEnabled`.
   * Supports both `sync(enabled, rules, fences)` and `sync({ enabled, rules, fences })`.
   */
  sync(enabledOrOptions, rules, fences) {
    let nextEnabled;
    if (enabledOrOptions && typeof enabledOrOptions === 'object') {
      nextEnabled = !!enabledOrOptions.enabled;
      if (Array.isArray(enabledOrOptions.rules)) this.rules = enabledOrOptions.rules;
      if (Array.isArray(enabledOrOptions.fences)) this.fences = enabledOrOptions.fences;
    } else {
      nextEnabled = !!enabledOrOptions;
      if (Array.isArray(rules)) this.rules = rules;
      if (Array.isArray(fences)) this.fences = fences;
    }

    this.enabled = nextEnabled;

    if (!this.enabled) {
      this.stop();
      return false;
    }

    if (this.watcher) {
      return true;
    }

    return this.start();
  }

  updateContext({ rules, fences } = {}) {
    if (Array.isArray(rules)) this.rules = rules;
    if (Array.isArray(fences)) this.fences = fences;
  }

  start() {
    this.enabled = true;
    if (this.watcher) return true;

    let isDir = false;
    try {
      isDir = fs.statSync(this.desktopPath).isDirectory();
    } catch {
      isDir = false;
    }
    if (!isDir) {
      return false;
    }

    this._snapshotDesktop();

    try {
      const watcher = fs.watch(this.desktopPath, { persistent: false }, (eventType, filename) => {
        this._handleFsEvent(eventType, filename);
      });

      watcher.on('error', (err) => {
        this.stop();
        if (this.onError) {
          try { this.onError(err); } catch {}
        }
      });

      this.watcher = watcher;
      return true;
    } catch (err) {
      if (this.onError) {
        try { this.onError(err); } catch {}
      }
      return false;
    }
  }

  stop() {
    this.enabled = false;
    for (const timer of this.pendingTimers.values()) {
      clearTimeout(timer);
    }
    this.pendingTimers.clear();
    this.recentlyMatched.clear();

    if (this.watcher) {
      try {
        this.watcher.close();
      } catch {
        // Ignore close errors
      }
      this.watcher = null;
    }
  }

  isRunning() {
    return !!this.watcher && this.enabled;
  }

  /**
   * Scans all current Desktop files against active rules (skipping files already in fences).
   */
  scanDesktopNow(options = {}) {
    let entries;
    try {
      entries = fs.readdirSync(this.desktopPath);
    } catch {
      return [];
    }
    const paths = entries
      .filter((name) => !isIgnoredFileName(name))
      .map((name) => path.join(this.desktopPath, name));

    return evaluateFenceRules(paths, this._getCurrentRules(), {
      fences: this._getCurrentFences(),
      skipExisting: options.skipExisting !== false,
      requireValidTargetFence: !!options.requireValidTargetFence
    });
  }
}

module.exports = {
  // Constants & Presets
  RULE_PRESETS,
  DEFAULT_PORTAL_DEBOUNCE_MS,
  DEFAULT_PORTAL_MAX_ITEMS,
  DEFAULT_RULES_DEBOUNCE_MS,

  // Folder Portals
  FolderPortalManager,
  scanPortalItems,
  resolvePortalPath,
  getPortalFolderPresets,

  // Auto-Sort Rules Engine
  matchItemToRule,
  evaluateFenceRules,
  DesktopRulesWatcher,
  createRulesFromPresets,
  collectFenceItemPathSet,
  isGameShortcut,
  isIgnoredFileName
};
