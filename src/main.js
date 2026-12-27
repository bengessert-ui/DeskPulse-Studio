const fs = require('fs');
const path = require('path');
const zlib = require('zlib');
const { spawn } = require('child_process');
const {
  app,
  BrowserWindow,
  ipcMain,
  Menu,
  Tray,
  screen,
  shell,
  dialog,
  globalShortcut,
  nativeImage,
  desktopCapturer,
  clipboard,
  powerMonitor
} = require('electron');
const { ConfigStore } = require('./store');
const { createModulesManager } = require('./modules-manager');
const {
  SYSTEM_CATALOG,
  getSystemStats,
  getProTelemetry,
  getNetPingStats,
  getTrayStatus,
  getDiskStats,
  getMediaInfo,
  getTrayApps,
  killProcessByPid,
  killProcessTree,
  invokeTrayUiaItem,
  runAsAdmin,
  getFileIconDataUrl,
  describePath,
  moveDesktopItemToVault,
  restoreVaultItemToDesktop,
  scanStartMenuApps,
  scanStartMenuAppsAsync,
  getQuickUserFolders,
  getRecentFiles,
  scanDesktopItems,
  sendMediaKey,
  getAudioState,
  toggleMasterMute,
  getMasterVolume,
  setMasterVolume,
  getBrightness,
  setBrightness,
  getRunningApps,
  focusAppWindow,
  closeAppWindow,
  setWindowsMinAnimate,
  runSystemAction
} = require('./system-utils');
const {
  pinWindowToDesktop,
  pinWallpaperToDesktop,
  unpinWallpaperFromDesktop,
  sendWindowToBottom,
  forceWindowBounds,
  setWindowsTaskbarVisible,
  setWindowsTaskbarVisibleSync,
  setPrimaryWorkArea,
  restorePrimaryWorkArea,
  restorePrimaryWorkAreaSync,
  setDesktopContextMenu,
  setDesktopIconsVisible,
  setDesktopIconsVisibleSync,
  setWin11DirectContextMenu,
  backupDesktopLayout,
  restoreDesktopLayout,
  restoreDesktopLayoutSync,
  setFilesSuperHidden,
  setFilesSuperHiddenSync
} = require('./win32-bridge');

// Prevent multiple instances
app.setAppUserModelId('com.deskpulse.studio');
const gotTheLock = app.requestSingleInstanceLock();
if (!gotTheLock) {
  app.exit(0);
}

let store;
let modulesMgr = null;
let tray = null;
let studioWindow = null;
let dockWindow = null;
let controlCenterWindow = null;
let startMenuWindow = null;
let startMenuContextMenuOpen = false;
let startMenuIsOpen = false;
let controlCenterIsOpen = false;
let trayOverflowWindow = null;
let trayOverflowIsOpen = false;
let trayOverflowOpenSeq = 0;
let lastTrayOverflowBlur = 0;
let trayOverflowMenuOpen = false;
let spotlightWindow = null;
let spotlightIsOpen = false;
let spotlightOpenSeq = 0;
let lastSpotlightBlur = 0;
let startMenuOpenSeq = 0;
let controlCenterOpenSeq = 0;
let windowPickerWindow = null;
let windowPickerReady = false;
let pendingWindowPickerPayload = null;
let windowPickerHovered = false;
let windowPickerHideTimer = null;
let windowPickerFadeTimer = null;
let windowPickerRefreshTimer = null;
let windowPickerClosing = false;
let windowPickerActivePayload = null;
const windowPickerThumbCache = new Map();
let lastStartMenuBlur = 0;
let lastControlCenterBlur = 0;
let drawOverlayWindow = null;
let cachedStartMenuApps = null;
let cachedStartMenuAppsTs = 0;
let startMenuAppsRefreshing = false;
let dragPreviewWindow = null;
let dragHookProc = null;
let watchdogProc = null;
let appBarHostProc = null;
let appBarReqSeq = 0;
const appBarPendingReqs = new Map();
let mediaWatcherProc = null;
let lastMediaInfo = { active: false, title: '', artist: '', album: '', status: 'Stopped', appName: '' };
let fullscreenMonitorProc = null;
let fullscreenActive = false;
let workAreaCurrentlyReserved = false;
let lastWorkAreaSig = null;
let dragConfirmMode = false;
let dragReadyAt = 0;
let isDisplayTransitioning = false;
let displayTransitionTimer = null;
let masterModeInFlight = false;
let lastSuperHiddenSig = '';
let activeFenceDrag = null;
const dockShortcutMetaCache = new Map();
const fenceWindows = new Map();
const rollupExpandedFences = new Set();
const widgetWindows = new Map();
const weatherCache = new Map();
let clipboardPollTimer = null;
let lastClipboardText = '';
let clipboardHistory = [];
const MAX_CLIPBOARD_ITEMS = 15;
let isQuitting = false;
let explicitKillRequested = false;
let dockRestoreTimers = [];
let dockHealthTimer = null;
let lastFsMonitorFalseAt = 0;

function killDeskPulseApp() {
  explicitKillRequested = true;
  isQuitting = true;
  if (modulesMgr) modulesMgr.stopAllModulesSync();
  stopFullscreenMonitor();
  stopMediaWatcher();
  stopClipboardWatcher();
  stopDesktopDragHook();
  restoreWindowsTaskbarOnExit();
  app.quit();
}
let suppressBoundsSave = new Set();
let suppressWidgetBoundsSave = new Set();
let windowsTaskbarCurrentlyHidden = false;
let desktopIconsCurrentlyHidden = false;
const DEFAULT_ORIGINAL_BACKUP_ID = 'bk-1797779381423';

function createAppIconImage(size = 32) {
  const width = size;
  const height = size;
  const raw = Buffer.alloc((width * 4 + 1) * height);
  const cx = width / 2;
  const cy = height / 2;
  const r = width * 0.44;

  for (let y = 0; y < height; y++) {
    const rowStart = y * (width * 4 + 1);
    raw[rowStart] = 0;
    for (let x = 0; x < width; x++) {
      const px = rowStart + 1 + x * 4;
      const dx = Math.abs(x - cx + 0.5);
      const dy = Math.abs(y - cy + 0.5);
      const cornerR = width * 0.24;
      const qx = Math.max(dx - (r - cornerR), 0);
      const qy = Math.max(dy - (r - cornerR), 0);
      const dist = Math.hypot(qx, qy) - cornerR;

      if (dist <= 0.5) {
        const alpha = dist < -0.5 ? 255 : Math.round((0.5 - dist) * 255);
        const t = (x + y) / (width + height);
        let R = Math.round(99 * (1 - t) + 56 * t);
        let G = Math.round(102 * (1 - t) + 189 * t);
        let B = Math.round(241 * (1 - t) + 248 * t);

        const inLeft = x >= width * 0.24 && x <= width * 0.46;
        const inRight = x >= width * 0.54 && x <= width * 0.76;
        const inTop = y >= height * 0.24 && y <= height * 0.46;
        const inBottom = y >= height * 0.54 && y <= height * 0.76;
        if ((inLeft || inRight) && (inTop || inBottom)) {
          R = 255;
          G = 255;
          B = 255;
        }

        raw[px] = R;
        raw[px + 1] = G;
        raw[px + 2] = B;
        raw[px + 3] = alpha;
      }
    }
  }

  function crc32(buf) {
    let c = 0xffffffff;
    for (let i = 0; i < buf.length; i++) {
      c ^= buf[i];
      for (let k = 0; k < 8; k++) {
        c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
      }
    }
    return (c ^ 0xffffffff) >>> 0;
  }

  function chunk(type, data) {
    const len = Buffer.alloc(4);
    len.writeUInt32BE(data.length, 0);
    const typeBuf = Buffer.from(type, 'ascii');
    const crcBuf = Buffer.alloc(4);
    crcBuf.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0);
    return Buffer.concat([len, typeBuf, data, crcBuf]);
  }

  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = 6;
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const compressed = zlib.deflateSync(raw);
  const png = Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk('IHDR', ihdr),
    chunk('IDAT', compressed),
    chunk('IEND', Buffer.alloc(0))
  ]);
  return nativeImage.createFromBuffer(png);
}

const preloadPath = path.join(__dirname, 'preload.js');
const publicDir = path.join(__dirname, '..', 'public');

function getLaunchExecutablePath() {
  const portable = process.env.PORTABLE_EXECUTABLE_FILE;
  if (portable && fs.existsSync(portable)) return portable;
  return process.execPath;
}

function getCloseFadeDelayMs() {
  const s = store && store.state && store.state.settings ? store.state.settings : {};
  if (s.animationStyle === 'off' || s.animWindowOpen === false) return 25;
  const speed = Math.max(0.5, Number(s.animationSpeed) || 1);
  return Math.min(320, Math.max(80, Math.round(165 / speed)));
}

function hidePanelImmediate(win, flagSetter) {
  if (typeof flagSetter === 'function') flagSetter(false);
  if (win && !win.isDestroyed()) {
    try { win.webContents.send('panel:close'); } catch {}
    if (win.isVisible()) win.hide();
  }
}

function enrichDockItemMeta(item) {
  if (!item || !item.path) return item;
  const key = String(item.path).toLowerCase();
  if (dockShortcutMetaCache.has(key)) {
    return { ...item, ...dockShortcutMetaCache.get(key) };
  }
  const meta = { resolvedExe: '', resolvedExeName: '', pfn: '' };
  const raw = String(item.path);
  if (/^shell:appsfolder\\/i.test(raw)) {
    const after = raw.slice('shell:AppsFolder\\'.length);
    meta.pfn = (after.split('!')[0] || '').trim();
  } else if (key.endsWith('.lnk')) {
    try {
      const sc = shell.readShortcutLink(raw);
      if (sc && sc.target) {
        meta.resolvedExe = sc.target;
        meta.resolvedExeName = path.basename(sc.target, path.extname(sc.target));
      }
    } catch {}
  } else if (key.endsWith('.exe')) {
    meta.resolvedExe = raw;
    meta.resolvedExeName = path.basename(raw, '.exe');
  }
  dockShortcutMetaCache.set(key, meta);
  return { ...item, ...meta };
}

function getEnrichedState() {
  const st = store.getState();
  return {
    ...st,
    dockItems: (st.dockItems || []).map(enrichDockItemMeta)
  };
}

function sendToAllUiWindows(channel, payload) {
  const sendTo = (win) => {
    if (win && !win.isDestroyed()) {
      win.webContents.send(channel, payload);
    }
  };
  sendTo(studioWindow);
  sendTo(dockWindow);
  sendTo(controlCenterWindow);
  sendTo(startMenuWindow);
  sendTo(trayOverflowWindow);
  sendTo(spotlightWindow);
  sendTo(windowPickerWindow);
  for (const win of fenceWindows.values()) sendTo(win);
  for (const win of widgetWindows.values()) sendTo(win);
  if (modulesMgr) {
    for (const win of modulesMgr.getOverlayWindows()) sendTo(win);
  }
}

function broadcastState() {
  const state = getEnrichedState();
  sendToAllUiWindows('state:changed', state);
  updateTrayMenu();
}

function syncLoginItem() {
  if (!store || !store.state || !store.state.settings) return;
  try {
    const launchExe = getLaunchExecutablePath();
    const args = app.isPackaged ? ['--autostart'] : [app.getAppPath(), '--autostart'];
    app.setLoginItemSettings({
      openAtLogin: !!store.state.settings.launchAtStartup,
      path: launchExe,
      args
    });
  } catch {}
}

async function syncDesktopContextMenu(restartExplorerIfChanged = false) {
  const enabled = !!store.state.settings.desktopContextMenu;
  const appPath = app.isPackaged ? null : app.getAppPath();
  await setDesktopContextMenu(enabled, getLaunchExecutablePath(), appPath);
  await setWin11DirectContextMenu(!!store.state.settings.directContextMenu, restartExplorerIfChanged);
}

function getBackupsDir() {
  return path.join(app.getPath('userData'), 'backups');
}

function getBackupsIndexPath() {
  return path.join(getBackupsDir(), 'index.json');
}

function readBackupsIndex() {
  try {
    const p = getBackupsIndexPath();
    if (fs.existsSync(p)) {
      const parsed = JSON.parse(fs.readFileSync(p, 'utf-8').replace(/^\uFEFF/, ''));
      return Array.isArray(parsed) ? parsed : [];
    }
  } catch {
    // Ignore
  }
  return [];
}

function writeBackupsIndex(list) {
  fs.mkdirSync(getBackupsDir(), { recursive: true });
  const target = getBackupsIndexPath();
  const tmp = `${target}.tmp`;
  fs.writeFileSync(tmp, JSON.stringify(list, null, 2), 'utf-8');
  fs.renameSync(tmp, target);
}

function getDesktopBackupPath() {
  return path.join(getBackupsDir(), 'desktop-layout-backup.json');
}

function resolveOriginalWindowsBackup() {
  const list = readBackupsIndex();
  const wantedId = store && store.state && store.state.settings
    ? store.state.settings.originalWindowsBackupId
    : null;
  if (wantedId) {
    const found = list.find((b) => b.id === wantedId);
    if (found && (found.iconsFile || found.regFile) && fs.existsSync(found.iconsFile || found.regFile)) return found;
  }
  const byOrigTag = list.find((b) => String(b.id || '').startsWith('bk-orig-') && (b.iconsFile || b.regFile) && fs.existsSync(b.iconsFile || b.regFile));
  if (byOrigTag) return byOrigTag;
  const byDefaultId = list.find((b) => b.id === DEFAULT_ORIGINAL_BACKUP_ID && (b.iconsFile || b.regFile) && fs.existsSync(b.iconsFile || b.regFile));
  if (byDefaultId) return byDefaultId;
  // Fall back to the OLDEST valid backup (not newest!)
  return [...list].reverse().find((b) => (b.iconsFile || b.regFile) && fs.existsSync(b.iconsFile || b.regFile)) || null;
}

function getOriginalWindowsLayoutPath() {
  const entry = resolveOriginalWindowsBackup();
  if (entry) {
    const candidate = entry.iconsFile || entry.regFile;
    if (candidate && fs.existsSync(candidate)) return candidate;
  }
  return getDesktopBackupPath();
}

async function ensureDefaultOriginalWindowsBackup() {
  if (!store || !store.state || !store.state.settings) return;
  let list = readBackupsIndex();
  const currentId = store.state.settings.originalWindowsBackupId;
  if (currentId && list.some((b) => b.id === currentId)) return;

  // On fresh/first installation (no backups exist yet), capture the user's Original Windows desktop automatically!
  if (list.length === 0) {
    try {
      const id = `bk-orig-${Date.now()}`;
      const iconsFile = path.join(getBackupsDir(), `${id}.icons.json`);
      const cfgFile = path.join(getBackupsDir(), `${id}.json`);
      fs.mkdirSync(getBackupsDir(), { recursive: true });
      const ok = await backupDesktopLayout(iconsFile);
      if (ok && fs.existsSync(iconsFile)) {
        fs.writeFileSync(
          cfgFile,
          JSON.stringify({ settings: store.state.settings, fences: store.state.fences, dockItems: store.state.dockItems }, null, 2),
          'utf-8'
        );
        const entry = {
          id,
          name: 'Ursprungs-Backup (Original Windows)',
          createdAt: new Date().toLocaleString('de-DE'),
          fenceCount: store.state.fences.length,
          dockCount: store.state.dockItems.length,
          themeId: store.state.settings.themeId,
          iconsFile,
          cfgFile
        };
        list = [entry];
        writeBackupsIndex(list);
        store.updateSettings({ originalWindowsBackupId: id, lastDesktopBackup: entry.createdAt });
        return;
      }
    } catch {}
  }

  const resolved = resolveOriginalWindowsBackup();
  if (resolved && resolved.id) {
    store.updateSettings({ originalWindowsBackupId: resolved.id });
  }
}

async function createDesktopSnapshot() {
  const ok = await backupDesktopLayout(getDesktopBackupPath());
  if (ok) {
    const stamp = new Date().toLocaleString('de-DE');
    store.updateSettings({ lastDesktopBackup: stamp });
  }
  return ok;
}

async function setDeskPulseMode(active) {
  if (masterModeInFlight) return getEnrichedState();
  const wantActive = !!active;
  if (wantActive === !!store.state.settings.deskPulseActive) {
    return getEnrichedState();
  }
  masterModeInFlight = true;
  try {
    if (!wantActive) {
      store.updateSettings({ deskPulseActive: false });
      globalShortcut.unregisterAll();
      hidePanelImmediate(controlCenterWindow, (v) => { controlCenterIsOpen = v; });
      hidePanelImmediate(startMenuWindow, (v) => { startMenuIsOpen = v; });
      hidePanelImmediate(trayOverflowWindow, (v) => { trayOverflowIsOpen = v; });
      hidePanelImmediate(spotlightWindow, (v) => { spotlightIsOpen = v; });
      scheduleHideWindowPicker(true);
      if (drawOverlayWindow && !drawOverlayWindow.isDestroyed()) drawOverlayWindow.close();
      if (dockWindow && !dockWindow.isDestroyed()) dockWindow.hide();
      for (const win of fenceWindows.values()) {
        if (!win.isDestroyed()) win.hide();
      }
      for (const win of widgetWindows.values()) {
        if (!win.isDestroyed()) win.hide();
      }

      stopFullscreenMonitor();
      fullscreenActive = false;
      stopMediaWatcher();
      stopClipboardWatcher();
      stopDesktopDragHook();
      if (modulesMgr) await modulesMgr.stopAllModules();
      await stopAppBarReservationAsync();

      for (const fence of store.state.fences) {
        for (const item of fence.items || []) {
          if (item.movedFromDesktop) {
            const res = restoreVaultItemToDesktop(item);
            if (res.restored && res.restoredPath) {
              item.path = res.restoredPath;
              item.originalPath = res.restoredPath;
            }
          }
        }
      }
      store.save();

      await setWindowsTaskbarVisible(true);
      windowsTaskbarCurrentlyHidden = false;
      workAreaCurrentlyReserved = false;
      lastWorkAreaSig = null;
      await restorePrimaryWorkArea();

      await setDesktopIconsVisible(true);
      desktopIconsCurrentlyHidden = false;
      lastSuperHiddenSig = '';
      await setFilesSuperHidden(collectFencedDesktopPaths(), false);

      const layoutPath = getOriginalWindowsLayoutPath();
      if (layoutPath && fs.existsSync(layoutPath)) {
        await new Promise((r) => setTimeout(r, 800));
        await restoreDesktopLayout(layoutPath);
        await new Promise((r) => setTimeout(r, 800));
        await restoreDesktopLayout(layoutPath);
      }
    } else {
      store.updateSettings({ deskPulseActive: true });
      registerShortcuts();
      syncFenceWindows();
      syncWidgetWindows();
      lastSuperHiddenSig = '';
      await syncDesktopCleanState();
      await syncDockWindow();
      prewarmStartMenu();
      prewarmControlCenter();
      prewarmTrayOverflow();
      prewarmSpotlight();
      ensureWindowPicker();
      ensureDragPreviewWindow();
      startDesktopDragHook();
      startMediaWatcher();
      startClipboardWatcher();
      if (modulesMgr) await modulesMgr.syncAllModules(true);
    }

    broadcastState();
    return getEnrichedState();
  } finally {
    masterModeInFlight = false;
  }
}

function collectFencedDesktopPaths() {
  const userDesktop = path.resolve(app.getPath('desktop')).toLowerCase();
  const publicDesktop = path.resolve(path.join(process.env.PUBLIC || 'C:\\Users\\Public', 'Desktop')).toLowerCase();
  const paths = new Set();
  for (const fence of store.state.fences || []) {
    if (fence.portalPath) continue;
    for (const item of fence.items || []) {
      const p = item.originalPath || item.path;
      if (!p) continue;
      if (path.basename(p).toLowerCase() === 'desktop.ini') continue;
      const parent = path.dirname(path.resolve(p)).toLowerCase();
      if (parent === userDesktop || parent === publicDesktop) {
        paths.add(path.resolve(p));
      }
    }
  }
  return Array.from(paths);
}

let cleanSyncRunning = false;
let cleanSyncQueued = false;

async function syncDesktopCleanState() {
  if (cleanSyncRunning) {
    cleanSyncQueued = true;
    return;
  }
  cleanSyncRunning = true;
  try {
    do {
      cleanSyncQueued = false;
      const isCleanDesktop = !!(store.state.settings.deskPulseActive && !store.state.settings.fencesVisible);
      if (isCleanDesktop) {
        if (!desktopIconsCurrentlyHidden) {
          ensureTaskbarWatchdog();
          const ok = await setDesktopIconsVisible(false);
          if (ok) desktopIconsCurrentlyHidden = true;
        }
      } else {
        const fencedPaths = collectFencedDesktopPaths();
        const shouldHideFencedOnDesktop = !!(store.state.settings.deskPulseActive && store.state.settings.fencesVisible);
        const nextSig = `${shouldHideFencedOnDesktop ? 'H' : 'S'}:${[...fencedPaths].sort().join('|')}`;
        // Hide fenced items BEFORE showing SysListView32 so fenced icons never flash on Clean Desktop exit!
        if (fencedPaths.length && shouldHideFencedOnDesktop && nextSig !== lastSuperHiddenSig) {
          ensureTaskbarWatchdog();
          await setFilesSuperHidden(fencedPaths, true);
          lastSuperHiddenSig = nextSig;
        }
        if (desktopIconsCurrentlyHidden) {
          const ok = await setDesktopIconsVisible(true);
          if (ok) desktopIconsCurrentlyHidden = false;
        }
        if (fencedPaths.length && !shouldHideFencedOnDesktop && nextSig !== lastSuperHiddenSig) {
          await setFilesSuperHidden(fencedPaths, false);
          lastSuperHiddenSig = nextSig;
        }
      }
    } while (cleanSyncQueued);
  } finally {
    cleanSyncRunning = false;
  }
}

function resolveHelperScript(fileName) {
  return path.join(__dirname, fileName).replace(/app\.asar([\\/])/, 'app.asar.unpacked$1');
}

function ensureTaskbarWatchdog() {
  if (watchdogProc) return;
  const scriptPath = resolveHelperScript('taskbar-watchdog.ps1');
  const args = [
    '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden',
    '-File', scriptPath,
    '-ParentPid', String(process.pid)
  ];
  if (store && store.configPath) {
    args.push('-ConfigPath', store.configPath);
  }
  // IMPORTANT: Do NOT set detached: true — Windows PowerShell 5.1 exits in 70ms under DETACHED_PROCESS!
  watchdogProc = spawn('powershell.exe', args, { windowsHide: true, stdio: 'ignore' });
  watchdogProc.unref();
  watchdogProc.on('exit', () => {
    watchdogProc = null;
  });
}

async function syncWindowsTaskbarReplacement() {
  const shouldHideNative = !!(
    store.state.settings.deskPulseActive &&
    store.state.settings.dockEnabled &&
    store.state.settings.replaceWindowsTaskbar
  );
  if (shouldHideNative && !windowsTaskbarCurrentlyHidden) {
    windowsTaskbarCurrentlyHidden = true;
    ensureTaskbarWatchdog();
    await setWindowsTaskbarVisible(false);
  } else if (!shouldHideNative && windowsTaskbarCurrentlyHidden) {
    await setWindowsTaskbarVisible(true);
    windowsTaskbarCurrentlyHidden = false;
  }
}

let exitRestored = false;
function restoreWindowsTaskbarOnExit() {
  if (!gotTheLock || exitRestored) return;
  exitRestored = true;
  if (windowsTaskbarCurrentlyHidden || (store && store.state.settings.deskPulseActive && store.state.settings.replaceWindowsTaskbar)) {
    setWindowsTaskbarVisibleSync(true);
    windowsTaskbarCurrentlyHidden = false;
  }
  if (workAreaCurrentlyReserved || appBarHostProc) {
    stopAppBarReservation(true);
    restorePrimaryWorkAreaSync();
  }
  stopMediaWatcher();
  stopClipboardWatcher();
  if (desktopIconsCurrentlyHidden) {
    setDesktopIconsVisibleSync(true);
    desktopIconsCurrentlyHidden = false;
  }
  if (store && store.state.settings.deskPulseActive) {
    const fencedPaths = collectFencedDesktopPaths();
    if (fencedPaths.length) {
      setFilesSuperHiddenSync(fencedPaths, false);
    }
    const origLayout = getOriginalWindowsLayoutPath();
    if (origLayout && fs.existsSync(origLayout)) {
      restoreDesktopLayoutSync(origLayout);
    }
  }
}

function createStudioWindow(initialTab = 'dashboard') {
  if (studioWindow && !studioWindow.isDestroyed()) {
    studioWindow.show();
    studioWindow.focus();
    studioWindow.webContents.send('panel:open');
    if (initialTab) {
      studioWindow.webContents.send('studio:navigate', initialTab);
    }
    return studioWindow;
  }

  studioWindow = new BrowserWindow({
    width: 1140,
    height: 760,
    minWidth: 920,
    minHeight: 620,
    frame: false,
    transparent: false,
    backgroundColor: '#0b1020',
    icon: createAppIconImage(64),
    show: false,
    webPreferences: {
      preload: preloadPath,
      contextIsolation: true,
      nodeIntegration: false
    }
  });

  studioWindow.loadFile(path.join(publicDir, 'studio.html'));

  studioWindow.once('ready-to-show', () => {
    studioWindow.show();
    studioWindow.webContents.send('panel:open');
    if (initialTab) {
      studioWindow.webContents.send('studio:navigate', initialTab);
    }
  });

  studioWindow.on('close', (e) => {
    if (!isQuitting) {
      e.preventDefault();
      studioWindow.hide();
    }
  });

  studioWindow.on('closed', () => {
    studioWindow = null;
  });

  return studioWindow;
}

function cleanupSingletonDockGroups() {
  const counts = new Map();
  for (const f of store.state.fences || []) {
    if (f.dockGroupId) counts.set(f.dockGroupId, (counts.get(f.dockGroupId) || 0) + 1);
  }
  let changed = false;
  for (const f of store.state.fences || []) {
    if (f.dockGroupId && (counts.get(f.dockGroupId) || 0) < 2) {
      f.dockGroupId = null;
      changed = true;
    }
  }
  if (changed) store.save();
}

function isFenceVisuallyCollapsed(fence) {
  if (!fence) return false;
  if (fence.collapsed) return true;
  if (fence.rollUp && !rollupExpandedFences.has(fence.id)) return true;
  return false;
}

function snapFenceGeometry(fenceId, raw, isResize = false) {
  const settings = store.state.settings;
  const SNAP = 18;
  const grid = settings.gridSize || 16;
  let { x, y, width, height } = raw;
  let snappedX = false;
  let snappedY = false;
  let dockedPartner = null;

  if (settings.snapToFences !== false) {
    const self = store.state.fences.find((f) => f.id === fenceId);
    const myGroup = !isResize && self ? self.dockGroupId : null;
    const others = store.state.fences.filter(
      (f) => f.id !== fenceId && (!myGroup || f.dockGroupId !== myGroup)
    );
    for (const o of others) {
      const oh = isFenceVisuallyCollapsed(o) ? 46 : o.height;
      const oRight = o.x + o.width;
      const oBottom = o.y + oh;
      const myRight = x + width;
      const myBottom = y + height;

      const overlapsY = y < oBottom + SNAP && myBottom > o.y - SNAP;
      const overlapsX = x < oRight + SNAP && myRight > o.x - SNAP;

      // Flush horizontal docking (side by side)
      if (!snappedX && overlapsY) {
        if (Math.abs(x - oRight) <= SNAP) {
          if (isResize) { width += x - oRight; }
          x = oRight;
          snappedX = true;
          dockedPartner = o;
        } else if (Math.abs(myRight - o.x) <= SNAP) {
          if (isResize) { width = o.x - x; } else { x = o.x - width; }
          snappedX = true;
          dockedPartner = o;
        }
      }

      // Flush vertical docking (stacked)
      if (!snappedY && overlapsX) {
        if (Math.abs(y - oBottom) <= SNAP) {
          if (isResize) { height += y - oBottom; }
          y = oBottom;
          snappedY = true;
          dockedPartner = o;
        } else if (Math.abs(myBottom - o.y) <= SNAP) {
          if (isResize) { height = o.y - y; } else { y = o.y - height; }
          snappedY = true;
          dockedPartner = o;
        }
      }

      // Line-to-line alignment (matching top/bottom/left/right lines!)
      if (!snappedX) {
        if (Math.abs(x - o.x) <= SNAP) {
          if (isResize) { width += x - o.x; }
          x = o.x;
          snappedX = true;
        } else if (Math.abs(myRight - oRight) <= SNAP) {
          if (isResize) { width = oRight - x; } else { x = oRight - width; }
          snappedX = true;
        }
      }
      if (!snappedY) {
        if (Math.abs(y - o.y) <= SNAP) {
          if (isResize) { height += y - o.y; }
          y = o.y;
          snappedY = true;
        } else if (Math.abs(myBottom - oBottom) <= SNAP) {
          if (isResize) { height = oBottom - y; } else { y = oBottom - height; }
          snappedY = true;
        }
      }
    }
  }

  if (settings.snapToGrid !== false) {
    if (!snappedX) x = Math.round(x / grid) * grid;
    if (!snappedY) y = Math.round(y / grid) * grid;
    if (isResize) {
      if (!snappedX) width = Math.max(210, Math.round(width / grid) * grid);
      if (!snappedY) height = Math.max(150, Math.round(height / grid) * grid);
    }
  }

  return {
    bounds: {
      x: Math.round(x),
      y: Math.round(y),
      width: Math.max(210, Math.round(width)),
      height: Math.max(150, Math.round(height))
    },
    dockedPartner
  };
}

function createFenceWindow(fence) {
  const settings = store.state.settings;
  const isLocked = !!settings.fencesLocked || !!fence.locked;
  const visuallyCollapsed = isFenceVisuallyCollapsed(fence);
  const targetHeight = visuallyCollapsed ? 46 : fence.height;

  const win = new BrowserWindow({
    x: fence.x,
    y: fence.y,
    width: fence.width,
    height: targetHeight,
    minWidth: 210,
    minHeight: visuallyCollapsed ? 46 : 150,
    frame: false,
    transparent: true,
    backgroundColor: '#00000000',
    skipTaskbar: true,
    resizable: !isLocked && !visuallyCollapsed,
    movable: !isLocked,
    minimizable: false,
    maximizable: false,
    hasShadow: false,
    show: false,
    webPreferences: {
      preload: preloadPath,
      contextIsolation: true,
      nodeIntegration: false
    }
  });

  win.loadFile(path.join(publicDir, 'fence.html'), {
    query: { id: fence.id }
  });

  win.once('ready-to-show', async () => {
    await pinWindowToDesktop(win);
    if (store.state.settings.deskPulseActive && store.state.settings.fencesVisible && !store.state.settings.gamingMode) {
      win.showInactive();
      await sendWindowToBottom(win);
    }
  });

  win.on('blur', () => {
    sendWindowToBottom(win);
  });

  win.on('show', () => {
    sendWindowToBottom(win);
  });

  let saveTimer = null;
  const scheduleBoundsSave = () => {
    if (suppressBoundsSave.has(fence.id) || isDisplayTransitioning) return;
    if (saveTimer) clearTimeout(saveTimer);
    saveTimer = setTimeout(() => {
      if (win.isDestroyed()) return;
      const rawBounds = win.getBounds();
      const current = store.state.fences.find((f) => f.id === fence.id);
      if (!current || current.locked || store.state.settings.fencesLocked) return;

      const prevX = current.x;
      const prevY = current.y;
      const { bounds, dockedPartner } = snapFenceGeometry(fence.id, rawBounds, false);
      const dx = bounds.x - prevX;
      const dy = bounds.y - prevY;

      const visuallyCollapsed = isFenceVisuallyCollapsed(current);
      const patch = { x: bounds.x, y: bounds.y, width: bounds.width };
      if (!visuallyCollapsed && rawBounds.height >= 150) patch.height = bounds.height;

      // Apply magnetic docking group if snapped flush to another fence
      if (dockedPartner && !current.dockGroupId) {
        const groupId = dockedPartner.dockGroupId || `grp-${Date.now()}`;
        patch.dockGroupId = groupId;
        if (!dockedPartner.dockGroupId) {
          store.updateFence(dockedPartner.id, { dockGroupId: groupId });
        }
      }

      store.updateFence(fence.id, patch);

      // Snap this window to exact aligned coordinates
      if (bounds.x !== rawBounds.x || bounds.y !== rawBounds.y) {
        suppressBoundsSave.add(fence.id);
        win.setBounds({
          x: bounds.x,
          y: bounds.y,
          width: bounds.width,
          height: visuallyCollapsed ? 46 : bounds.height
        });
        setTimeout(() => suppressBoundsSave.delete(fence.id), 220);
      }

      // Move docked group partners together when dragging a docked fence
      if (current.dockGroupId && (dx !== 0 || dy !== 0)) {
        for (const partner of store.state.fences) {
          if (partner.id === fence.id || partner.dockGroupId !== current.dockGroupId) continue;
          if (partner.locked) continue;
          const nx = partner.x + dx;
          const ny = partner.y + dy;
          store.updateFence(partner.id, { x: nx, y: ny });
          const pWin = fenceWindows.get(partner.id);
          if (pWin && !pWin.isDestroyed()) {
            suppressBoundsSave.add(partner.id);
            pWin.setBounds({
              x: nx,
              y: ny,
              width: partner.width,
              height: isFenceVisuallyCollapsed(partner) ? 46 : partner.height
            });
            setTimeout(() => suppressBoundsSave.delete(partner.id), 220);
          }
        }
      }

      broadcastState();
    }, 170);
  };

  win.on('move', scheduleBoundsSave);
  win.on('resize', scheduleBoundsSave);

  win.on('closed', () => {
    fenceWindows.delete(fence.id);
    rollupExpandedFences.delete(fence.id);
  });

  fenceWindows.set(fence.id, win);
  return win;
}

function clampWidgetBounds(widget) {
  const rawW = Math.round(widget.width || 320);
  const rawH = Math.round(widget.height || 160);
  const hasPos = typeof widget.x === 'number' && typeof widget.y === 'number';
  const display = hasPos
    ? screen.getDisplayNearestPoint({
        x: Math.round(widget.x + rawW / 2),
        y: Math.round(widget.y + rawH / 2)
      })
    : screen.getPrimaryDisplay();
  const { workArea } = display;
  const minW = 220;
  const minH = 110;
  const width = Math.max(minW, Math.min(workArea.width - 16, rawW));
  const height = Math.max(minH, Math.min(workArea.height - 16, rawH));
  const x = hasPos
    ? Math.max(workArea.x, Math.min(workArea.x + workArea.width - width, Math.round(widget.x)))
    : workArea.x + workArea.width - width - 24;
  const y = hasPos
    ? Math.max(workArea.y, Math.min(workArea.y + workArea.height - height, Math.round(widget.y)))
    : workArea.y + 32;
  return { x, y, width, height };
}

function createWidgetWindow(widget) {
  const settings = store.state.settings;
  const isLocked = !!settings.fencesLocked || !!widget.locked;
  const bounds = clampWidgetBounds(widget);

  const win = new BrowserWindow({
    ...bounds,
    minWidth: 220,
    minHeight: 110,
    frame: false,
    transparent: true,
    backgroundColor: '#00000000',
    skipTaskbar: true,
    resizable: !isLocked,
    movable: !isLocked,
    minimizable: false,
    maximizable: false,
    hasShadow: false,
    show: false,
    webPreferences: {
      preload: preloadPath,
      contextIsolation: true,
      nodeIntegration: false
    }
  });

  win.loadFile(path.join(publicDir, 'widget.html'), {
    query: { id: widget.id }
  });

  win.once('ready-to-show', async () => {
    await pinWindowToDesktop(win);
    if (store.state.settings.deskPulseActive && store.state.settings.fencesVisible && !store.state.settings.gamingMode && widget.enabled) {
      win.showInactive();
      await sendWindowToBottom(win);
    }
  });

  win.on('blur', () => sendWindowToBottom(win));
  win.on('show', () => sendWindowToBottom(win));

  let saveTimer = null;
  const scheduleSave = () => {
    if (suppressWidgetBoundsSave.has(widget.id) || isDisplayTransitioning) return;
    if (saveTimer) clearTimeout(saveTimer);
    saveTimer = setTimeout(() => {
      if (win.isDestroyed()) return;
      const cur = (store.state.widgets || []).find((w) => w.id === widget.id);
      if (!cur || cur.locked || store.state.settings.fencesLocked) return;
      const raw = win.getBounds();
      const grid = store.state.settings.gridSize || 16;
      const snapped = store.state.settings.snapToGrid !== false
        ? {
            x: Math.round(raw.x / grid) * grid,
            y: Math.round(raw.y / grid) * grid,
            width: Math.max(220, Math.round(raw.width / grid) * grid),
            height: Math.max(110, Math.round(raw.height / grid) * grid)
          }
        : raw;
      store.updateWidget(widget.id, snapped);
      if (snapped.x !== raw.x || snapped.y !== raw.y) {
        suppressWidgetBoundsSave.add(widget.id);
        win.setBounds(snapped);
        setTimeout(() => suppressWidgetBoundsSave.delete(widget.id), 220);
      }
      broadcastState();
    }, 170);
  };

  win.on('move', scheduleSave);
  win.on('resize', scheduleSave);
  win.on('closed', () => {
    widgetWindows.delete(widget.id);
  });

  widgetWindows.set(widget.id, win);
  return win;
}

function syncWidgetWindows() {
  const { widgets = [], settings } = store.state;
  const enabledIds = new Set(widgets.filter((w) => w.enabled).map((w) => w.id));

  for (const [id, win] of widgetWindows.entries()) {
    if (!enabledIds.has(id)) {
      if (!win.isDestroyed()) win.destroy();
      widgetWindows.delete(id);
    }
  }

  if (!settings.deskPulseActive || !settings.fencesVisible || settings.gamingMode) {
    for (const win of widgetWindows.values()) {
      if (!win.isDestroyed() && win.isVisible()) win.hide();
    }
    return;
  }

  for (const widget of widgets) {
    if (!widget.enabled) continue;
    let win = widgetWindows.get(widget.id);
    if (!win || win.isDestroyed()) {
      win = createWidgetWindow(widget);
    } else {
      const isLocked = !!settings.fencesLocked || !!widget.locked;
      win.setMovable(!isLocked);
      win.setResizable(!isLocked);
      const target = clampWidgetBounds(widget);
      const cur = win.getBounds();
      if (cur.x !== target.x || cur.y !== target.y || cur.width !== target.width || cur.height !== target.height) {
        suppressWidgetBoundsSave.add(widget.id);
        win.setBounds(target);
        setTimeout(() => suppressWidgetBoundsSave.delete(widget.id), 220);
      }
      if (!win.isVisible()) {
        win.showInactive();
        win.webContents.send('panel:open');
        sendWindowToBottom(win);
      }
    }
  }
}

function syncFenceWindows() {
  const { fences, settings } = store.state;
  const activeIds = new Set(fences.map((f) => f.id));

  for (const [id, win] of fenceWindows.entries()) {
    if (!activeIds.has(id)) {
      if (!win.isDestroyed()) win.destroy();
      fenceWindows.delete(id);
      rollupExpandedFences.delete(id);
    }
  }

  if (!settings.deskPulseActive || settings.gamingMode) {
    for (const win of fenceWindows.values()) {
      if (!win.isDestroyed() && win.isVisible()) win.hide();
    }
    return;
  }

  for (const fence of fences) {
    let win = fenceWindows.get(fence.id);
    if (!win || win.isDestroyed()) {
      win = createFenceWindow(fence);
    } else {
      const isLocked = !!settings.fencesLocked || !!fence.locked;
      const visuallyCollapsed = isFenceVisuallyCollapsed(fence);
      win.setMovable(!isLocked);
      win.setResizable(!isLocked && !visuallyCollapsed);
      const targetHeight = visuallyCollapsed ? 46 : fence.height;
      const currentBounds = win.getBounds();
      if (
        currentBounds.x !== fence.x ||
        currentBounds.y !== fence.y ||
        currentBounds.width !== fence.width ||
        currentBounds.height !== targetHeight
      ) {
        suppressBoundsSave.add(fence.id);
        win.setMinimumSize(210, visuallyCollapsed ? 46 : 150);
        win.setBounds({
          x: fence.x,
          y: fence.y,
          width: fence.width,
          height: targetHeight
        });
        setTimeout(() => suppressBoundsSave.delete(fence.id), 250);
      }

      if (settings.fencesVisible) {
        if (!win.isVisible()) {
          win.showInactive();
          win.webContents.send('panel:open');
          sendWindowToBottom(win);
        }
      } else {
        if (win.isVisible()) win.hide();
      }
    }
  }
}

function createFenceNearCursor() {
  const cursor = screen.getCursorScreenPoint();
  const display = screen.getDisplayNearestPoint(cursor);
  const { workArea } = display;
  const width = 340;
  const height = 270;
  const x = Math.min(workArea.x + workArea.width - width - 20, Math.max(workArea.x + 20, cursor.x - 40));
  const y = Math.min(workArea.y + workArea.height - height - 80, Math.max(workArea.y + 20, cursor.y - 20));
  const count = store.state.fences.length + 1;
  const fence = store.addFence({
    title: `Kachel ${count}`,
    x,
    y,
    width,
    height
  });
  syncFenceWindows();
  syncWidgetWindows();
  syncDesktopCleanState();
  broadcastState();
  return fence;
}

function computeDockBounds() {
  const display = screen.getPrimaryDisplay();
  const { bounds, workArea } = display;
  const { dockPosition, dockSize, dockStyle, replaceWindowsTaskbar, showSystemStats } = store.state.settings;
  const itemCount = store.state.dockItems.length;

  const heightMap = { compact: 46, normal: 52, large: 60 };
  const height = heightMap[dockSize] || 52;
  const isFullWidth = dockStyle !== 'floating';

  // Use full display bounds when replacing Windows Taskbar so it sits flush at the very bottom/top edge
  const refArea = replaceWindowsTaskbar ? bounds : workArea;

  if (isFullWidth) {
    const width = refArea.width;
    const x = refArea.x;
    const y =
      dockPosition === 'top'
        ? refArea.y
        : refArea.y + refArea.height - height;
    return { x, y, width, height };
  }

  const baseWidth = 420 + itemCount * 54 + (showSystemStats ? 190 : 90);
  const width = Math.min(refArea.width - 24, Math.max(600, baseWidth));
  const x = Math.round(refArea.x + (refArea.width - width) / 2);
  const y =
    dockPosition === 'top'
      ? refArea.y + 6
      : refArea.y + refArea.height - height - 6;

  return { x, y, width, height };
}

function getDockPhysicalBounds() {
  const bounds = computeDockBounds();
  const scale = screen.getPrimaryDisplay().scaleFactor || 1;
  return {
    bounds,
    physBounds: {
      x: Math.round(bounds.x * scale),
      y: Math.round(bounds.y * scale),
      width: Math.round(bounds.width * scale),
      height: Math.round(bounds.height * scale)
    }
  };
}

function getWinHwndNumber(win) {
  if (!win || win.isDestroyed()) return 0;
  try {
    const buf = win.getNativeWindowHandle();
    return buf.length >= 8 ? Number(buf.readBigInt64LE(0)) : buf.readInt32LE(0);
  } catch {
    return 0;
  }
}

function placeDockWindowRaw() {
  if (!dockWindow || dockWindow.isDestroyed()) return false;
  const { physBounds } = getDockPhysicalBounds();
  const hwnd = getWinHwndNumber(dockWindow);
  if (hwnd && appBarHostProc && !appBarHostProc.killed && appBarHostProc.stdin && appBarHostProc.stdin.writable) {
    try {
      appBarHostProc.stdin.write(
        `PLACE ${hwnd} ${physBounds.x} ${physBounds.y} ${physBounds.width} ${physBounds.height}\n`
      );
      return true;
    } catch {}
  }
  forceWindowBounds(dockWindow, physBounds, true);
  return false;
}

function sendAppBarIgnoreFg() {
  if (!appBarHostProc || appBarHostProc.killed || !appBarHostProc.stdin || !appBarHostProc.stdin.writable) return;
  const dH = dockWindow && !dockWindow.isDestroyed() ? getWinHwndNumber(dockWindow) : 0;
  const pH = windowPickerWindow && !windowPickerWindow.isDestroyed() ? getWinHwndNumber(windowPickerWindow) : 0;
  try { appBarHostProc.stdin.write(`IGNOREFG ${dH} ${pH}\n`); } catch {}
}

function sendAppBarRpc(cmdLine, reqId, timeoutMs = 1500) {
  return new Promise((resolve) => {
    if (!appBarHostProc || appBarHostProc.killed || !appBarHostProc.stdin || !appBarHostProc.stdin.writable) {
      return resolve(null);
    }
    const timer = setTimeout(() => {
      appBarPendingReqs.delete(reqId);
      resolve(null);
    }, timeoutMs);
    appBarPendingReqs.set(reqId, (data) => {
      clearTimeout(timer);
      resolve(data);
    });
    try {
      appBarHostProc.stdin.write(cmdLine + '\n');
    } catch {
      clearTimeout(timer);
      appBarPendingReqs.delete(reqId);
      resolve(null);
    }
  });
}

function ensureAppBarReservation(position, reservePx) {
  const safePos = position === 'top' ? 'top' : 'bottom';
  const safePx = Math.max(0, Math.round(Number(reservePx) || 0));

  if (appBarHostProc && !appBarHostProc.killed && appBarHostProc.stdin && appBarHostProc.stdin.writable) {
    try {
      appBarHostProc.stdin.write(`SET ${safePos} ${safePx}\n`);
      sendAppBarIgnoreFg();
      return;
    } catch {}
  }

  const scriptPath = resolveHelperScript('appbar-host.ps1');
  appBarHostProc = spawn(
    'powershell.exe',
    [
      '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden',
      '-File', scriptPath,
      '-ParentPid', String(process.pid),
      '-Position', safePos,
      '-ReservePx', String(safePx)
    ],
    { windowsHide: true, stdio: ['pipe', 'pipe', 'ignore'] }
  );

  let buf = '';
  appBarHostProc.stdout.on('data', (chunk) => {
    buf += chunk.toString('utf8');
    const lines = buf.split(/\r?\n/);
    buf = lines.pop() || '';
    for (const line of lines) {
      const trimmed = line.trim();
      if (!trimmed.startsWith('{')) continue;
      try {
        const evt = JSON.parse(trimmed);
        if (evt.reqId && appBarPendingReqs.has(String(evt.reqId))) {
          const cb = appBarPendingReqs.get(String(evt.reqId));
          appBarPendingReqs.delete(String(evt.reqId));
          cb(evt);
          continue;
        }
        if (evt.type === 'fg' && dockWindow && !dockWindow.isDestroyed()) {
          dockWindow.webContents.send('system:fg-changed', Number(evt.hwnd) || 0);
        } else if (evt.taskbarCreated) {
          // Explorer restarted: re-hide native taskbar, re-sync clean desktop & re-pin fences/widgets!
          windowsTaskbarCurrentlyHidden = false;
          desktopIconsCurrentlyHidden = false;
          lastSuperHiddenSig = '';
          setTimeout(async () => {
            if (!store || !store.state.settings.deskPulseActive) return;
            await syncWindowsTaskbarReplacement();
            await syncDesktopCleanState();
            for (const win of fenceWindows.values()) { if (!win.isDestroyed()) pinWindowToDesktop(win); }
            for (const win of widgetWindows.values()) { if (!win.isDestroyed()) pinWindowToDesktop(win); }
            if (modulesMgr) modulesMgr.syncWallpaperWindows(true).catch(() => {});
          }, 500);
        } else if (typeof evt.abnFullscreen === 'boolean') {
          // Do NOT fight fullscreen-monitor.ps1 (single Z-order source of truth eliminates taskbar flickering in games & videos!)
        } else if ((evt.applied || evt.ready) && !fullscreenActive && dockWindow && !dockWindow.isDestroyed()) {
          sendAppBarIgnoreFg();
          placeDockWindowRaw();
          setTimeout(() => { if (!fullscreenActive) placeDockWindowRaw(); }, 120);
          if (evt.ready && modulesMgr && store && store.state.settings.liveWallpaperEnabled) {
            setTimeout(() => { if (modulesMgr) modulesMgr.syncWallpaperWindows(true).catch(() => {}); }, 250);
          }
        }
      } catch {}
    }
  });

  appBarHostProc.on('exit', () => {
    appBarHostProc = null;
    lastWorkAreaSig = null;
    for (const cb of appBarPendingReqs.values()) { try { cb(null); } catch {} }
    appBarPendingReqs.clear();
    if (!isQuitting && store && store.state.settings.deskPulseActive && store.state.settings.dockEnabled) {
      setTimeout(() => {
        if (!isQuitting && !appBarHostProc && store && store.state.settings.deskPulseActive && store.state.settings.dockEnabled) {
          syncDockWindow();
        }
      }, 1500);
    }
  });

  setTimeout(sendAppBarIgnoreFg, 600);
}

function stopAppBarReservationAsync() {
  return new Promise((resolve) => {
    const proc = appBarHostProc;
    appBarHostProc = null;
    workAreaCurrentlyReserved = false;
    lastWorkAreaSig = null;
    if (!proc) return resolve();
    let done = false;
    const finish = () => { if (!done) { done = true; resolve(); } };
    proc.once('exit', finish);
    try {
      if (proc.stdin && proc.stdin.writable) {
        proc.stdin.write('EXIT\n');
        proc.stdin.end();
      }
    } catch {}
    setTimeout(() => {
      try { if (!proc.killed) proc.kill(); } catch {}
      finish();
    }, 650);
  });
}

function stopAppBarReservation(sync = false) {
  const proc = appBarHostProc;
  appBarHostProc = null;
  workAreaCurrentlyReserved = false;
  lastWorkAreaSig = null;
  if (!proc) return;
  try {
    if (proc.stdin && proc.stdin.writable) {
      proc.stdin.write('EXIT\n');
      proc.stdin.end();
    }
  } catch {}
  if (sync) {
    setTimeout(() => { try { if (!proc.killed) proc.kill(); } catch {} }, 180);
  } else {
    setTimeout(() => {
      try { if (!proc.killed) proc.kill(); } catch {}
    }, 600);
  }
}

function broadcastMediaInfo(info) {
  lastMediaInfo = info;
  const sendTo = (win) => {
    if (win && !win.isDestroyed()) {
      win.webContents.send('media:changed', info);
    }
  };
  sendTo(studioWindow);
  sendTo(dockWindow);
  sendTo(controlCenterWindow);
  for (const win of widgetWindows.values()) {
    sendTo(win);
  }
  if (modulesMgr) modulesMgr.broadcastMediaToWallpapers(info);
}

function startMediaWatcher() {
  if (mediaWatcherProc) return;
  const scriptPath = resolveHelperScript('media-info.ps1');
  mediaWatcherProc = spawn(
    'powershell.exe',
    [
      '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden',
      '-File', scriptPath, '-Watch', '-ParentPid', String(process.pid), '-IntervalMs', '900'
    ],
    { windowsHide: true, stdio: ['ignore', 'pipe', 'ignore'] }
  );
  let buf = '';
  mediaWatcherProc.stdout.on('data', (chunk) => {
    buf += chunk.toString('utf8');
    const lines = buf.split(/\r?\n/);
    buf = lines.pop() || '';
    for (const line of lines) {
      const trimmed = line.trim();
      if (!trimmed.startsWith('{')) continue;
      try {
        broadcastMediaInfo(JSON.parse(trimmed));
      } catch {}
    }
  });
  mediaWatcherProc.on('exit', () => {
    mediaWatcherProc = null;
  });
}

function stopMediaWatcher() {
  if (mediaWatcherProc) {
    try { mediaWatcherProc.kill(); } catch {}
    mediaWatcherProc = null;
  }
}

function broadcastClipboardHistory() {
  for (const win of widgetWindows.values()) {
    if (win && !win.isDestroyed()) {
      win.webContents.send('clipboard:changed', clipboardHistory);
    }
  }
}

function sortAndTrimClipboardHistory() {
  const pinned = clipboardHistory.filter((i) => i.pinned).sort((a, b) => b.ts - a.ts);
  const unpinned = clipboardHistory.filter((i) => !i.pinned).sort((a, b) => b.ts - a.ts);
  const maxUnpinned = Math.max(0, MAX_CLIPBOARD_ITEMS - pinned.length);
  clipboardHistory = [...pinned, ...unpinned.slice(0, maxUnpinned)];
}

function pollClipboardOnce() {
  if (!store || !store.state.settings.deskPulseActive) return;
  let text = '';
  try { text = clipboard.readText(); } catch { return; }
  if (!text || !text.trim() || text === lastClipboardText) return;
  lastClipboardText = text;
  const idx = clipboardHistory.findIndex((i) => i.text === text);
  if (idx !== -1) {
    clipboardHistory[idx].ts = Date.now();
  } else {
    clipboardHistory.unshift({
      id: `clip-${Date.now()}-${Math.floor(Math.random() * 1000)}`,
      text,
      pinned: false,
      ts: Date.now()
    });
  }
  sortAndTrimClipboardHistory();
  broadcastClipboardHistory();
  if (modulesMgr) modulesMgr.onPcClipboardChanged(text);
}

function startClipboardWatcher() {
  if (clipboardPollTimer) return;
  pollClipboardOnce();
  clipboardPollTimer = setInterval(pollClipboardOnce, 1000);
}

function stopClipboardWatcher() {
  if (clipboardPollTimer) {
    clearInterval(clipboardPollTimer);
    clipboardPollTimer = null;
  }
}

async function syncDockWindow() {
  await syncWindowsTaskbarReplacement();

  const {
    dockEnabled,
    deskPulseActive,
    replaceWindowsTaskbar,
    reserveTaskbarSpace,
    hideDockInFullscreen,
    gamingMode,
    dockPosition,
    dockSize,
    dockStyle
  } = store.state.settings;

  const shouldReserve = !!(deskPulseActive && dockEnabled && replaceWindowsTaskbar && reserveTaskbarSpace !== false);
  if (deskPulseActive) {
    const display = screen.getPrimaryDisplay();
    const heightMap = { compact: 46, normal: 52, large: 60 };
    const height = heightMap[dockSize] || 52;
    const edgeMargin = dockStyle !== 'floating' ? 0 : 8;
    const reservePx = shouldReserve ? Math.round((height + edgeMargin) * (display.scaleFactor || 1)) : 0;
    const sig = `${dockPosition || 'bottom'}:${reservePx}`;
    if (sig !== lastWorkAreaSig || !appBarHostProc) {
      if (shouldReserve) ensureTaskbarWatchdog();
      ensureAppBarReservation(dockPosition || 'bottom', reservePx);
      workAreaCurrentlyReserved = shouldReserve;
      lastWorkAreaSig = sig;
    }
  } else if (workAreaCurrentlyReserved || appBarHostProc) {
    stopAppBarReservation(false);
  }

  if (!dockEnabled || !deskPulseActive) {
    stopFullscreenMonitor();
    fullscreenActive = false;
    if (dockWindow && !dockWindow.isDestroyed()) {
      dockWindow.hide();
    }
    return;
  }

  if (hideDockInFullscreen !== false || gamingMode) {
    startFullscreenMonitor();
  } else {
    stopFullscreenMonitor();
    fullscreenActive = false;
  }

  const { bounds, physBounds } = getDockPhysicalBounds();

  if (!dockWindow || dockWindow.isDestroyed()) {
    dockWindow = new BrowserWindow({
      ...bounds,
      frame: false,
      transparent: true,
      backgroundColor: '#00000000',
      alwaysOnTop: true,
      skipTaskbar: true,
      resizable: false,
      movable: false,
      minimizable: false,
      maximizable: false,
      hasShadow: false,
      show: false,
      webPreferences: {
        preload: preloadPath,
        contextIsolation: true,
        nodeIntegration: false
      }
    });

    dockWindow.setAlwaysOnTop(true, 'screen-saver');
    dockWindow.loadFile(path.join(publicDir, 'dock.html'));
    dockWindow.once('ready-to-show', async () => {
      if (!dockWindow || dockWindow.isDestroyed()) return;
      if (!placeDockWindowRaw()) {
        await forceWindowBounds(dockWindow, getDockPhysicalBounds().physBounds, true);
      }
      if (!fullscreenActive && store.state.settings.deskPulseActive && store.state.settings.dockEnabled) {
        dockWindow.showInactive();
        placeDockWindowRaw();
        setTimeout(() => { if (!fullscreenActive) placeDockWindowRaw(); }, 250);
      }
    });
    let dockMoveGuard = false;
    const enforceDockBounds = () => {
      if (dockMoveGuard || fullscreenActive || !dockWindow || dockWindow.isDestroyed() || !dockWindow.isVisible()) return;
      const cur = dockWindow.getBounds();
      const target = computeDockBounds();
      if (
        Math.abs(cur.y - target.y) > 2 ||
        Math.abs(cur.x - target.x) > 2 ||
        Math.abs(cur.width - target.width) > 2 ||
        Math.abs(cur.height - target.height) > 2
      ) {
        dockMoveGuard = true;
        placeDockWindowRaw();
        setTimeout(() => { dockMoveGuard = false; }, 120);
      }
    };
    dockWindow.on('move', enforceDockBounds);
    dockWindow.on('resize', enforceDockBounds);
    dockWindow.on('close', (e) => {
      if (!isQuitting) {
        e.preventDefault();
      }
    });
    dockWindow.on('closed', () => {
      dockWindow = null;
    });
  } else {
    if (!placeDockWindowRaw()) {
      await forceWindowBounds(dockWindow, physBounds, true);
    }
    if (!fullscreenActive && !dockWindow.isVisible()) {
      dockWindow.setAlwaysOnTop(true, 'screen-saver');
      dockWindow.showInactive();
      placeDockWindowRaw();
    }
  }
  sendAppBarIgnoreFg();
}

function restoreDockAfterFullscreen() {
  if (
    fullscreenActive ||
    !store ||
    !store.state.settings.deskPulseActive ||
    !store.state.settings.dockEnabled
  ) {
    return;
  }
  if (!dockWindow || dockWindow.isDestroyed()) {
    syncDockWindow();
    return;
  }
  dockWindow.setAlwaysOnTop(true, 'screen-saver');
  if (!dockWindow.isVisible()) {
    dockWindow.showInactive();
  }
  if (!placeDockWindowRaw()) {
    forceWindowBounds(dockWindow, getDockPhysicalBounds().physBounds, true).catch(() => {});
  }
}

function handleFullscreenState(isFullscreen) {
  const next = !!isFullscreen;
  const wasFullscreen = fullscreenActive;
  fullscreenActive = next;
  for (const t of dockRestoreTimers) clearTimeout(t);
  dockRestoreTimers = [];

  if (fullscreenActive) {
    if (windowPickerWindow && !windowPickerWindow.isDestroyed() && windowPickerWindow.isVisible()) {
      scheduleHideWindowPicker(true);
    }
    hidePanelImmediate(startMenuWindow, (v) => { startMenuIsOpen = v; });
    hidePanelImmediate(controlCenterWindow, (v) => { controlCenterIsOpen = v; });
    hidePanelImmediate(trayOverflowWindow, (v) => { trayOverflowIsOpen = v; });
    hidePanelImmediate(spotlightWindow, (v) => { spotlightIsOpen = v; });
    if (modulesMgr) {
      modulesMgr.closeShelfSmooth();
      modulesMgr.closeSnapOverlay();
      modulesMgr.setWallpaperPaused(true);
    }
    if (dragPreviewWindow && !dragPreviewWindow.isDestroyed() && dragPreviewWindow.isVisible()) {
      dragConfirmMode = false;
      dragPreviewWindow.hide();
    }
    if (dockWindow && !dockWindow.isDestroyed() && dockWindow.isVisible()) {
      dockWindow.hide();
    }
  } else {
    if (modulesMgr) {
      modulesMgr.setWallpaperPaused(!!(store && store.state.settings.gamingMode));
    }
    restoreDockAfterFullscreen();
    if (wasFullscreen) {
      // Games exiting exclusive fullscreen often perform a delayed DXGI/HDR mode switch:
      // re-assert visibility, topmost z-order and AppBar reservation at +300ms and +1100ms!
      dockRestoreTimers.push(setTimeout(() => restoreDockAfterFullscreen(), 300));
      dockRestoreTimers.push(setTimeout(() => {
        if (!fullscreenActive && store && store.state.settings.deskPulseActive && store.state.settings.dockEnabled) {
          lastWorkAreaSig = null;
          syncDockWindow().catch(() => {});
          restoreDockAfterFullscreen();
        }
      }, 1100));
    }
  }
}

function startFullscreenMonitor() {
  if (fullscreenMonitorProc) return;
  const scriptPath = resolveHelperScript('fullscreen-monitor.ps1');
  fullscreenMonitorProc = spawn(
    'powershell.exe',
    [
      '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden',
      '-File', scriptPath,
      '-ParentPid', String(process.pid)
    ],
    { windowsHide: true, stdio: ['ignore', 'pipe', 'ignore'] }
  );

  let buffer = '';
  fullscreenMonitorProc.stdout.on('data', (chunk) => {
    buffer += chunk.toString('utf8');
    const lines = buffer.split(/\r?\n/);
    buffer = lines.pop() || '';
    for (const line of lines) {
      const trimmed = line.trim();
      if (!trimmed.startsWith('{')) continue;
      try {
        const evt = JSON.parse(trimmed);
        if (typeof evt.fullscreen === 'boolean') {
          if (!evt.fullscreen) lastFsMonitorFalseAt = Date.now();
          if (evt.heartbeat) {
            if (fullscreenActive) handleFullscreenState(false);
            else if (dockWindow && !dockWindow.isDestroyed() && !dockWindow.isVisible() && store && store.state.settings.deskPulseActive && store.state.settings.dockEnabled) {
              restoreDockAfterFullscreen();
            }
          } else {
            handleFullscreenState(evt.fullscreen);
          }
        }
      } catch {
        // Ignore malformed lines
      }
    }
  });

  fullscreenMonitorProc.on('exit', () => {
    fullscreenMonitorProc = null;
    if (fullscreenActive) handleFullscreenState(false);
    if (!isQuitting && store && store.state.settings.deskPulseActive && store.state.settings.dockEnabled &&
        (store.state.settings.hideDockInFullscreen !== false || store.state.settings.gamingMode)) {
      setTimeout(() => { if (!isQuitting && !fullscreenMonitorProc) startFullscreenMonitor(); }, 2000);
    }
  });
}

function stopFullscreenMonitor() {
  if (fullscreenMonitorProc) {
    try {
      fullscreenMonitorProc.kill();
    } catch {
      // Ignore
    }
    fullscreenMonitorProc = null;
  }
}

function computeControlCenterBounds() {
  const { bounds, workArea } = screen.getPrimaryDisplay();
  const { dockPosition, replaceWindowsTaskbar } = store.state.settings;
  const refArea = replaceWindowsTaskbar ? bounds : workArea;
  const dockBounds = dockWindow && !dockWindow.isDestroyed() ? dockWindow.getBounds() : computeDockBounds();
  const gap = 6;
  const edgePad = 12;
  const width = Math.round(Math.min(440, refArea.width - 24));
  const x = Math.round(refArea.x + refArea.width - width - edgePad);
  let height, y;
  if (dockPosition === 'top') {
    const topY = dockBounds.y + dockBounds.height + gap;
    const maxH = Math.max(320, (refArea.y + refArea.height - edgePad) - topY);
    height = Math.round(Math.min(820, maxH));
    y = Math.round(topY);
  } else {
    const bottomY = dockBounds.y - gap;
    const maxH = Math.max(320, bottomY - (refArea.y + edgePad));
    height = Math.round(Math.min(820, maxH));
    y = Math.round(Math.max(refArea.y + edgePad, bottomY - height));
  }
  return { x, y, width, height };
}

function setBoundsIfChanged(win, next) {
  if (!win || win.isDestroyed()) return;
  const target = {
    x: Math.round(next.x),
    y: Math.round(next.y),
    width: Math.round(next.width),
    height: Math.round(next.height)
  };
  const cur = win.getBounds();
  if (cur.x !== target.x || cur.y !== target.y || cur.width !== target.width || cur.height !== target.height) {
    const wasResizable = win.isResizable();
    if (!wasResizable) win.setResizable(true);
    win.setBounds(target);
    if (!wasResizable) win.setResizable(false);
  }
}

function computeStartMenuBounds() {
  const { bounds, workArea } = screen.getPrimaryDisplay();
  const { dockPosition, startMenuAlign, replaceWindowsTaskbar, dockStyle, dockEnabled } = store.state.settings;
  const refArea = replaceWindowsTaskbar ? bounds : workArea;
  const dockVis = dockEnabled && dockWindow && !dockWindow.isDestroyed() && dockWindow.isVisible();
  const dockBounds = dockVis ? dockWindow.getBounds() : computeDockBounds();
  const gap = 6;
  const edgePad = 12;
  const width = Math.round(Math.min(700, refArea.width - 24));
  let x;
  if (startMenuAlign === 'center') {
    x = Math.round(refArea.x + (refArea.width - width) / 2);
  } else if (dockStyle === 'floating' && dockVis) {
    x = Math.round(Math.max(refArea.x + edgePad, Math.min(refArea.x + refArea.width - width - edgePad, dockBounds.x)));
  } else {
    x = Math.round(refArea.x + edgePad);
  }
  let height, y;
  if (dockPosition === 'top') {
    const topY = dockVis ? dockBounds.y + dockBounds.height + gap : refArea.y + edgePad;
    const maxH = Math.max(320, (refArea.y + refArea.height - edgePad) - topY);
    height = Math.round(Math.min(720, maxH));
    y = Math.round(topY);
  } else {
    const bottomY = dockVis ? dockBounds.y - gap : refArea.y + refArea.height - edgePad;
    const maxH = Math.max(320, bottomY - (refArea.y + edgePad));
    height = Math.round(Math.min(720, maxH));
    y = Math.round(Math.max(refArea.y + edgePad, bottomY - height));
  }
  return { x, y, width, height };
}

function closeStartMenuSmooth() {
  startMenuIsOpen = false;
  if (!startMenuWindow || startMenuWindow.isDestroyed() || !startMenuWindow.isVisible()) return;
  const seq = startMenuOpenSeq;
  startMenuWindow.webContents.send('panel:close');
  setTimeout(() => {
    if (seq === startMenuOpenSeq && !startMenuIsOpen && startMenuWindow && !startMenuWindow.isDestroyed()) {
      startMenuWindow.hide();
    }
  }, getCloseFadeDelayMs());
}

function prewarmStartMenu() {
  if (startMenuWindow && !startMenuWindow.isDestroyed()) return startMenuWindow;
  const bounds = computeStartMenuBounds();
  startMenuWindow = new BrowserWindow({
    ...bounds,
    frame: false,
    transparent: true,
    backgroundColor: '#00000000',
    alwaysOnTop: true,
    skipTaskbar: true,
    resizable: false,
    movable: false,
    hasShadow: false,
    show: false,
    webPreferences: {
      preload: preloadPath,
      contextIsolation: true,
      nodeIntegration: false
    }
  });
  startMenuWindow.setAlwaysOnTop(true, 'screen-saver', 1);
  startMenuWindow.loadFile(path.join(publicDir, 'start-menu.html'));
  startMenuWindow.on('blur', () => {
    if (startMenuContextMenuOpen) return;
    lastStartMenuBlur = Date.now();
    closeStartMenuSmooth();
  });
  startMenuWindow.on('closed', () => {
    startMenuWindow = null;
    startMenuIsOpen = false;
  });
  return startMenuWindow;
}

function toggleStartMenu() {
  if (!store || !store.state.settings.deskPulseActive || fullscreenActive) return;
  if (Date.now() - lastStartMenuBlur < 180) return;
  scheduleHideWindowPicker(true);
  closeControlCenterSmooth();
  closeTrayOverflowSmooth();
  closeSpotlightSmooth();
  const win = prewarmStartMenu();
  if (startMenuIsOpen && win.isVisible()) {
    closeStartMenuSmooth();
    return;
  }
  const seq = ++startMenuOpenSeq;
  startMenuIsOpen = true;
  setBoundsIfChanged(win, computeStartMenuBounds());
  const openNow = () => {
    if (seq !== startMenuOpenSeq || !startMenuIsOpen || win.isDestroyed()) return;
    win.show();
    win.focus();
    win.webContents.send('panel:open');
  };
  if (win.webContents.isLoading()) {
    win.webContents.once('did-finish-load', openNow);
  } else {
    openNow();
  }
}

function ensureWindowPicker() {
  if (windowPickerWindow && !windowPickerWindow.isDestroyed()) return windowPickerWindow;
  windowPickerReady = false;
  windowPickerWindow = new BrowserWindow({
    x: 0,
    y: 0,
    width: 320,
    height: 196,
    frame: false,
    transparent: true,
    backgroundColor: '#00000000',
    alwaysOnTop: true,
    skipTaskbar: true,
    resizable: false,
    movable: false,
    hasShadow: false,
    show: false,
    webPreferences: {
      preload: preloadPath,
      contextIsolation: true,
      nodeIntegration: false
    }
  });
  windowPickerWindow.setAlwaysOnTop(true, 'screen-saver', 2);
  windowPickerWindow.loadFile(path.join(publicDir, 'window-picker.html'));
  windowPickerWindow.webContents.once('did-finish-load', () => {
    windowPickerReady = true;
    sendAppBarIgnoreFg();
    if (pendingWindowPickerPayload) {
      const p = pendingWindowPickerPayload;
      pendingWindowPickerPayload = null;
      showWindowPicker(p);
    }
  });
  windowPickerWindow.on('closed', () => {
    windowPickerWindow = null;
    windowPickerReady = false;
    windowPickerHovered = false;
    if (windowPickerRefreshTimer) { clearInterval(windowPickerRefreshTimer); windowPickerRefreshTimer = null; }
  });
  return windowPickerWindow;
}

let windowPickerCaptureSeq = 0;
let currentPickerSig = '';

function notifyDockPickerState(open, appKey = null) {
  if (dockWindow && !dockWindow.isDestroyed()) {
    dockWindow.webContents.send('window-picker:state', { open: !!open, appKey });
  }
}

function isThumbnailLikelyBlank(img) {
  try {
    if (!img || img.isEmpty()) return true;
    const sz = img.getSize();
    if (sz.width < 16 || sz.height < 16) return true;
    const bmp = img.toBitmap();
    if (!bmp || bmp.length < 64) return true;
    const step = Math.max(4, Math.floor(bmp.length / 400) * 4);
    let nonDark = 0;
    for (let i = 0; i < bmp.length - 3; i += step) {
      if (bmp[i + 3] > 20 && (bmp[i] > 10 || bmp[i + 1] > 10 || bmp[i + 2] > 10)) {
        nonDark++;
        if (nonDark >= 6) return false;
      }
    }
    return true;
  } catch {
    return false;
  }
}

function captureWindowPickerThumbs(payload, seq) {
  if (!payload || !Array.isArray(payload.windows) || !payload.windows.length) return;
  desktopCapturer
    .getSources({ types: ['window'], thumbnailSize: { width: 460, height: 260 }, fetchWindowIcons: false })
    .then((sources) => {
      if (seq !== windowPickerCaptureSeq || !windowPickerWindow || windowPickerWindow.isDestroyed() || !windowPickerWindow.isVisible()) return;
      const wanted = new Set(payload.windows.map((w) => String(w.hwnd)));
      const thumbs = {};
      for (const src of sources) {
        const m = String(src.id || '').match(/^window:(\d+):/i);
        if (m && wanted.has(m[1])) {
          if (!isThumbnailLikelyBlank(src.thumbnail)) {
            const dataUrl = src.thumbnail.toDataURL();
            if (dataUrl && dataUrl.length > 200) {
              thumbs[m[1]] = dataUrl;
              windowPickerThumbCache.set(m[1], dataUrl);
              if (windowPickerThumbCache.size > 48) {
                const firstKey = windowPickerThumbCache.keys().next().value;
                windowPickerThumbCache.delete(firstKey);
              }
            }
          }
        }
      }
      // Fill any missing/minimized windows from LRU cache so minimized previews stay crisp!
      for (const h of wanted) {
        if (!thumbs[h] && windowPickerThumbCache.has(h)) {
          thumbs[h] = windowPickerThumbCache.get(h);
        }
      }
      windowPickerWindow.webContents.send('window-picker:thumbnails', { seq, thumbs });
    })
    .catch(() => {});
}

function showWindowPicker(payload) {
  if (fullscreenActive || !store || !store.state.settings.deskPulseActive) return;
  if (!payload || !Array.isArray(payload.windows) || payload.windows.length === 0) return;
  if (windowPickerHideTimer) { clearTimeout(windowPickerHideTimer); windowPickerHideTimer = null; }
  if (windowPickerFadeTimer) { clearTimeout(windowPickerFadeTimer); windowPickerFadeTimer = null; }
  const wasClosing = windowPickerClosing;
  windowPickerClosing = false;

  const win = ensureWindowPicker();
  if (!windowPickerReady || win.webContents.isLoading()) {
    pendingWindowPickerPayload = payload;
    return;
  }

  const hwndsSig = payload.windows.map((w) => `${w.hwnd}:${w.title || ''}:${w.minimized ? 1 : 0}:${w.active ? 1 : 0}`).join(',');
  const nextSig = `${payload.appKey || payload.appName || ''}::${hwndsSig}`;
  if (win.isVisible() && !wasClosing && nextSig === currentPickerSig) {
    win.moveTop();
    notifyDockPickerState(true, payload.appKey || null);
    return;
  }
  currentPickerSig = nextSig;
  windowPickerActivePayload = payload;

  const { bounds } = screen.getPrimaryDisplay();
  const { dockPosition } = store.state.settings;
  const dockBounds = dockWindow && !dockWindow.isDestroyed() ? dockWindow.getBounds() : computeDockBounds();

  const count = Math.min(5, payload.windows.length);
  const cardW = 232;
  const gap = 10;
  const width = Math.min(bounds.width - 24, Math.max(266, count * cardW + (count - 1) * gap + 34));
  const height = 194;
  const centerX = dockBounds.x + (payload.anchorX || dockBounds.width / 2);
  const x = Math.round(Math.min(bounds.x + bounds.width - width - 10, Math.max(bounds.x + 10, centerX - width / 2)));
  const y =
    dockPosition === 'top'
      ? dockBounds.y + dockBounds.height
      : Math.max(bounds.y + 10, dockBounds.y - height);

  const seq = ++windowPickerCaptureSeq;
  const cachedThumbs = {};
  for (const w of payload.windows) {
    const k = String(w.hwnd);
    if (windowPickerThumbCache.has(k)) cachedThumbs[k] = windowPickerThumbCache.get(k);
  }

  setBoundsIfChanged(win, { x, y, width, height });
  win.webContents.send('window-picker:data', { ...payload, seq, cachedThumbs });
  if (!win.isVisible()) win.showInactive();
  win.moveTop();
  sendAppBarIgnoreFg();
  notifyDockPickerState(true, payload.appKey || null);

  captureWindowPickerThumbs(payload, seq);
  if (windowPickerRefreshTimer) clearInterval(windowPickerRefreshTimer);
  windowPickerRefreshTimer = setInterval(() => {
    if (seq !== windowPickerCaptureSeq || !windowPickerWindow || windowPickerWindow.isDestroyed() || !windowPickerWindow.isVisible()) {
      clearInterval(windowPickerRefreshTimer);
      windowPickerRefreshTimer = null;
      return;
    }
    captureWindowPickerThumbs(windowPickerActivePayload, seq);
  }, 1100);
}

function scheduleHideWindowPicker(immediate = false, expectedSeq = null) {
  if (expectedSeq !== null && expectedSeq !== windowPickerCaptureSeq) return;
  if (windowPickerHideTimer) { clearTimeout(windowPickerHideTimer); windowPickerHideTimer = null; }
  if (windowPickerFadeTimer) { clearTimeout(windowPickerFadeTimer); windowPickerFadeTimer = null; }
  if (immediate) {
    windowPickerHovered = false;
    windowPickerClosing = false;
    pendingWindowPickerPayload = null;
    windowPickerActivePayload = null;
    currentPickerSig = '';
    if (windowPickerRefreshTimer) { clearInterval(windowPickerRefreshTimer); windowPickerRefreshTimer = null; }
    if (windowPickerWindow && !windowPickerWindow.isDestroyed() && windowPickerWindow.isVisible()) {
      windowPickerWindow.webContents.send('panel:close');
      windowPickerWindow.hide();
    }
    notifyDockPickerState(false, null);
    return;
  }
  const closeSeq = windowPickerCaptureSeq;
  windowPickerHideTimer = setTimeout(() => {
    windowPickerHideTimer = null;
    if (closeSeq === windowPickerCaptureSeq && !windowPickerHovered && windowPickerWindow && !windowPickerWindow.isDestroyed() && windowPickerWindow.isVisible()) {
      windowPickerClosing = true;
      windowPickerWindow.webContents.send('panel:close');
      windowPickerFadeTimer = setTimeout(() => {
        windowPickerFadeTimer = null;
        if (closeSeq === windowPickerCaptureSeq && !windowPickerHovered && windowPickerClosing && windowPickerWindow && !windowPickerWindow.isDestroyed()) {
          windowPickerClosing = false;
          currentPickerSig = '';
          windowPickerActivePayload = null;
          if (windowPickerRefreshTimer) { clearInterval(windowPickerRefreshTimer); windowPickerRefreshTimer = null; }
          windowPickerWindow.hide();
          notifyDockPickerState(false, null);
        }
      }, getCloseFadeDelayMs());
    }
  }, 360);
}

function closeControlCenterSmooth() {
  controlCenterIsOpen = false;
  if (!controlCenterWindow || controlCenterWindow.isDestroyed() || !controlCenterWindow.isVisible()) return;
  const seq = controlCenterOpenSeq;
  controlCenterWindow.webContents.send('panel:close');
  setTimeout(() => {
    if (seq === controlCenterOpenSeq && !controlCenterIsOpen && controlCenterWindow && !controlCenterWindow.isDestroyed()) {
      controlCenterWindow.hide();
    }
  }, getCloseFadeDelayMs());
}

function prewarmControlCenter() {
  if (controlCenterWindow && !controlCenterWindow.isDestroyed()) return controlCenterWindow;
  const bounds = computeControlCenterBounds();
  controlCenterWindow = new BrowserWindow({
    ...bounds,
    frame: false,
    transparent: true,
    backgroundColor: '#00000000',
    alwaysOnTop: true,
    skipTaskbar: true,
    resizable: false,
    movable: false,
    hasShadow: false,
    show: false,
    webPreferences: {
      preload: preloadPath,
      contextIsolation: true,
      nodeIntegration: false
    }
  });
  controlCenterWindow.setAlwaysOnTop(true, 'screen-saver', 1);
  controlCenterWindow.loadFile(path.join(publicDir, 'control-center.html'));
  controlCenterWindow.on('blur', () => {
    lastControlCenterBlur = Date.now();
    closeControlCenterSmooth();
  });
  controlCenterWindow.on('closed', () => {
    controlCenterWindow = null;
    controlCenterIsOpen = false;
  });
  return controlCenterWindow;
}

function toggleControlCenter() {
  if (!store || !store.state.settings.deskPulseActive || fullscreenActive) return;
  if (Date.now() - lastControlCenterBlur < 180) return;
  scheduleHideWindowPicker(true);
  closeStartMenuSmooth();
  closeTrayOverflowSmooth();
  closeSpotlightSmooth();
  const win = prewarmControlCenter();
  if (controlCenterIsOpen && win.isVisible()) {
    closeControlCenterSmooth();
    return;
  }
  const seq = ++controlCenterOpenSeq;
  controlCenterIsOpen = true;
  setBoundsIfChanged(win, computeControlCenterBounds());
  const openNow = () => {
    if (seq !== controlCenterOpenSeq || !controlCenterIsOpen || win.isDestroyed()) return;
    win.show();
    win.focus();
    win.webContents.send('panel:open');
  };
  if (win.webContents.isLoading()) {
    win.webContents.once('did-finish-load', openNow);
  } else {
    openNow();
  }
}

function computeTrayOverflowBounds(anchorX) {
  const { bounds, workArea } = screen.getPrimaryDisplay();
  const { dockPosition, replaceWindowsTaskbar } = store.state.settings;
  const refArea = replaceWindowsTaskbar ? bounds : workArea;
  const dockBounds = dockWindow && !dockWindow.isDestroyed() ? dockWindow.getBounds() : computeDockBounds();
  const width = 408;
  const height = Math.min(420, refArea.height - 96);
  const centerX = typeof anchorX === 'number' && anchorX > 0
    ? dockBounds.x + anchorX
    : refArea.x + refArea.width - width / 2 - 190;
  const x = Math.round(Math.min(refArea.x + refArea.width - width - 12, Math.max(refArea.x + 12, centerX - width / 2)));
  const y =
    dockPosition === 'top'
      ? dockBounds.y + dockBounds.height + 6
      : Math.max(refArea.y + 12, dockBounds.y - height - 6);
  return { x, y, width, height };
}

function closeTrayOverflowSmooth() {
  trayOverflowIsOpen = false;
  if (!trayOverflowWindow || trayOverflowWindow.isDestroyed() || !trayOverflowWindow.isVisible()) return;
  const seq = trayOverflowOpenSeq;
  trayOverflowWindow.webContents.send('panel:close');
  setTimeout(() => {
    if (seq === trayOverflowOpenSeq && !trayOverflowIsOpen && trayOverflowWindow && !trayOverflowWindow.isDestroyed()) {
      trayOverflowWindow.hide();
    }
  }, getCloseFadeDelayMs());
}

function prewarmTrayOverflow() {
  if (trayOverflowWindow && !trayOverflowWindow.isDestroyed()) return trayOverflowWindow;
  const bounds = computeTrayOverflowBounds();
  trayOverflowWindow = new BrowserWindow({
    ...bounds,
    frame: false,
    transparent: true,
    backgroundColor: '#00000000',
    alwaysOnTop: true,
    skipTaskbar: true,
    resizable: false,
    movable: false,
    hasShadow: false,
    show: false,
    webPreferences: {
      preload: preloadPath,
      contextIsolation: true,
      nodeIntegration: false
    }
  });
  trayOverflowWindow.setAlwaysOnTop(true, 'screen-saver', 1);
  trayOverflowWindow.loadFile(path.join(publicDir, 'tray-overflow.html'));
  trayOverflowWindow.on('blur', () => {
    if (trayOverflowMenuOpen) return;
    lastTrayOverflowBlur = Date.now();
    closeTrayOverflowSmooth();
  });
  trayOverflowWindow.on('closed', () => {
    trayOverflowWindow = null;
    trayOverflowIsOpen = false;
  });
  return trayOverflowWindow;
}

function toggleTrayOverflow(anchorX) {
  if (!store || !store.state.settings.deskPulseActive || fullscreenActive) return;
  if (Date.now() - lastTrayOverflowBlur < 180) return;
  scheduleHideWindowPicker(true);
  closeStartMenuSmooth();
  closeControlCenterSmooth();
  closeSpotlightSmooth();
  const win = prewarmTrayOverflow();
  if (trayOverflowIsOpen && win.isVisible()) {
    closeTrayOverflowSmooth();
    return;
  }
  const seq = ++trayOverflowOpenSeq;
  trayOverflowIsOpen = true;
  setBoundsIfChanged(win, computeTrayOverflowBounds(anchorX));
  const openNow = () => {
    if (seq !== trayOverflowOpenSeq || !trayOverflowIsOpen || win.isDestroyed()) return;
    win.show();
    win.focus();
    win.webContents.send('panel:open');
  };
  if (win.webContents.isLoading()) {
    win.webContents.once('did-finish-load', openNow);
  } else {
    openNow();
  }
}

function computeSpotlightBounds() {
  const cursor = screen.getCursorScreenPoint();
  const display = screen.getDisplayNearestPoint(cursor) || screen.getPrimaryDisplay();
  const { workArea } = display;
  const width = Math.min(656, workArea.width - 24);
  const height = Math.min(476, workArea.height - 24);
  const x = Math.round(workArea.x + (workArea.width - width) / 2);
  const y = Math.round(workArea.y + Math.max(48, Math.min(160, workArea.height * 0.16)));
  return { x, y, width, height };
}

function closeSpotlightSmooth() {
  spotlightIsOpen = false;
  if (!spotlightWindow || spotlightWindow.isDestroyed() || !spotlightWindow.isVisible()) return;
  const seq = spotlightOpenSeq;
  spotlightWindow.webContents.send('panel:close');
  setTimeout(() => {
    if (seq === spotlightOpenSeq && !spotlightIsOpen && spotlightWindow && !spotlightWindow.isDestroyed()) {
      spotlightWindow.hide();
    }
  }, getCloseFadeDelayMs());
}

function prewarmSpotlight() {
  if (spotlightWindow && !spotlightWindow.isDestroyed()) return spotlightWindow;
  const bounds = computeSpotlightBounds();
  spotlightWindow = new BrowserWindow({
    ...bounds,
    frame: false,
    transparent: true,
    backgroundColor: '#00000000',
    alwaysOnTop: true,
    skipTaskbar: true,
    resizable: false,
    movable: false,
    hasShadow: false,
    show: false,
    webPreferences: {
      preload: preloadPath,
      contextIsolation: true,
      nodeIntegration: false
    }
  });
  spotlightWindow.setAlwaysOnTop(true, 'screen-saver', 1);
  spotlightWindow.loadFile(path.join(publicDir, 'spotlight.html'));
  spotlightWindow.on('blur', () => {
    lastSpotlightBlur = Date.now();
    closeSpotlightSmooth();
  });
  spotlightWindow.on('closed', () => {
    spotlightWindow = null;
    spotlightIsOpen = false;
  });
  return spotlightWindow;
}

function toggleSpotlight(fromHotkey = false) {
  if (!store || !store.state.settings.deskPulseActive || fullscreenActive) return;
  if (!fromHotkey && Date.now() - lastSpotlightBlur < 180) return;
  scheduleHideWindowPicker(true);
  closeStartMenuSmooth();
  closeControlCenterSmooth();
  closeTrayOverflowSmooth();
  const win = prewarmSpotlight();
  if (spotlightIsOpen && win.isVisible()) {
    closeSpotlightSmooth();
    return;
  }
  const seq = ++spotlightOpenSeq;
  spotlightIsOpen = true;
  setBoundsIfChanged(win, computeSpotlightBounds());
  const openNow = () => {
    if (seq !== spotlightOpenSeq || !spotlightIsOpen || win.isDestroyed()) return;
    win.setAlwaysOnTop(true, 'screen-saver', 1);
    win.show();
    win.moveTop();
    app.focus({ steal: true });
    win.focus();
    win.webContents.send('panel:open');
  };
  if (win.webContents.isLoading()) {
    win.webContents.once('did-finish-load', openNow);
  } else {
    openNow();
  }
}

function ensureDragPreviewWindow() {
  if (dragPreviewWindow && !dragPreviewWindow.isDestroyed()) {
    return dragPreviewWindow;
  }
  dragPreviewWindow = new BrowserWindow({
    x: 0,
    y: 0,
    width: 300,
    height: 200,
    frame: false,
    transparent: true,
    backgroundColor: '#00000000',
    alwaysOnTop: true,
    skipTaskbar: true,
    resizable: true,
    movable: false,
    minimizable: false,
    maximizable: false,
    hasShadow: false,
    show: false,
    webPreferences: {
      preload: preloadPath,
      contextIsolation: true,
      nodeIntegration: false
    }
  });
  dragPreviewWindow.setAlwaysOnTop(true, 'screen-saver', 1);
  dragPreviewWindow.loadFile(path.join(publicDir, 'drag-preview.html'));
  dragPreviewWindow.on('blur', () => {
    if (Date.now() - dragReadyAt < 280) {
      if (dragConfirmMode && dragPreviewWindow && !dragPreviewWindow.isDestroyed() && dragPreviewWindow.isVisible()) {
        setTimeout(() => {
          if (dragConfirmMode && dragPreviewWindow && !dragPreviewWindow.isDestroyed() && dragPreviewWindow.isVisible()) {
            app.focus({ steal: true });
            dragPreviewWindow.focus();
          }
        }, 40);
      }
      return;
    }
    if (dragConfirmMode && dragPreviewWindow && !dragPreviewWindow.isDestroyed()) {
      dragConfirmMode = false;
      dragPreviewWindow.hide();
    }
  });
  dragPreviewWindow.on('closed', () => {
    dragPreviewWindow = null;
    dragConfirmMode = false;
  });
  return dragPreviewWindow;
}

let pendingDragConfirm = null;

function handleDesktopDragEvent(evt) {
  if (!store || !store.state.settings.deskPulseActive || store.state.settings.gamingMode || fullscreenActive) return;

  if (evt.type === 'drag-cancel') {
    pendingDragConfirm = null;
    dragConfirmMode = false;
    if (dragPreviewWindow && !dragPreviewWindow.isDestroyed() && dragPreviewWindow.isVisible()) {
      dragPreviewWindow.hide();
    }
    return;
  }

  if (evt.type === 'drag-ready') {
    if (!pendingDragConfirm) return;
    const { finalRect, popupBounds } = pendingDragConfirm;
    pendingDragConfirm = null;
    const win = ensureDragPreviewWindow();
    const accentColor = store.state.settings.accentColor || '#38bdf8';
    dragConfirmMode = true;
    dragReadyAt = Date.now();
    win.setIgnoreMouseEvents(false);
    setBoundsIfChanged(win, popupBounds);
    win.setAlwaysOnTop(true, 'screen-saver', 1);
    win.show();
    win.moveTop();
    app.focus({ steal: true });
    win.focus();
    const nextNum = store.state.fences.length + 1;
    win.webContents.send('drag-preview:update', {
      mode: 'confirm',
      rect: finalRect,
      defaultTitle: `Kachel ${nextNum}`,
      accentColor
    });
    return;
  }

  if (evt.type !== 'drag-move' && evt.type !== 'drag-end') return;

  const rawRect = {
    x: Math.round(evt.x),
    y: Math.round(evt.y),
    width: Math.max(10, Math.round(evt.w)),
    height: Math.max(10, Math.round(evt.h))
  };

  let dipRect = rawRect;
  try {
    dipRect = screen.screenToDipRect(null, rawRect);
  } catch {
    dipRect = rawRect;
  }

  const win = ensureDragPreviewWindow();
  const accentColor = store.state.settings.accentColor || '#38bdf8';

  if (evt.type === 'drag-move') {
    pendingDragConfirm = null;
    dragConfirmMode = false;
    win.setIgnoreMouseEvents(true);
    const bounds = {
      x: Math.round(dipRect.x),
      y: Math.round(dipRect.y),
      width: Math.max(40, Math.round(dipRect.width)),
      height: Math.max(40, Math.round(dipRect.height))
    };
    setBoundsIfChanged(win, bounds);
    if (!win.isVisible()) win.showInactive();
    win.webContents.send('drag-preview:update', {
      mode: 'dragging',
      rect: bounds,
      accentColor
    });
  } else if (evt.type === 'drag-end') {
    if (dipRect.width < 80 || dipRect.height < 60) {
      pendingDragConfirm = null;
      dragConfirmMode = false;
      if (win.isVisible()) win.hide();
      return;
    }
    const disp = screen.getDisplayNearestPoint({ x: Math.round(dipRect.x), y: Math.round(dipRect.y) }) || screen.getPrimaryDisplay();
    const wa = disp.workArea;
    const finalW = Math.max(220, Math.round(dipRect.width));
    const finalH = Math.max(160, Math.round(dipRect.height));
    const finalX = Math.max(wa.x, Math.min(wa.x + wa.width - finalW, Math.round(dipRect.x)));
    const finalY = Math.max(wa.y, Math.min(wa.y + wa.height - finalH, Math.round(dipRect.y)));
    const finalRect = { x: finalX, y: finalY, width: finalW, height: finalH };
    const popW = Math.max(290, finalW);
    const popH = Math.max(175, finalH);
    const popupBounds = {
      x: Math.max(wa.x, Math.min(wa.x + wa.width - popW, finalX)),
      y: Math.max(wa.y, Math.min(wa.y + wa.height - popH, finalY)),
      width: popW,
      height: popH
    };
    pendingDragConfirm = { finalRect, popupBounds };
  }
}

function startDesktopDragHook() {
  if (dragHookProc) return;
  const scriptPath = resolveHelperScript('desktop-drag-hook.ps1');
  dragHookProc = spawn(
    'powershell.exe',
    ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', scriptPath, '-ParentPid', String(process.pid)],
    { windowsHide: true, stdio: ['ignore', 'pipe', 'ignore'] }
  );

  let buffer = '';
  dragHookProc.stdout.on('data', (chunk) => {
    buffer += chunk.toString('utf8');
    const lines = buffer.split(/\r?\n/);
    buffer = lines.pop() || '';
    for (const line of lines) {
      const trimmed = line.trim();
      if (!trimmed.startsWith('{')) continue;
      try {
        const evt = JSON.parse(trimmed);
        handleDesktopDragEvent(evt);
      } catch {
        // Ignore malformed lines
      }
    }
  });

  dragHookProc.on('exit', () => {
    dragHookProc = null;
  });
}

function stopDesktopDragHook() {
  if (dragHookProc) {
    try {
      dragHookProc.kill();
    } catch {
      // Ignore
    }
    dragHookProc = null;
  }
  if (dragPreviewWindow && !dragPreviewWindow.isDestroyed()) {
    dragConfirmMode = false;
    dragPreviewWindow.hide();
  }
}

function openDrawOverlay() {
  if (drawOverlayWindow && !drawOverlayWindow.isDestroyed()) {
    drawOverlayWindow.focus();
    return;
  }

  const { bounds } = screen.getPrimaryDisplay();
  drawOverlayWindow = new BrowserWindow({
    x: bounds.x,
    y: bounds.y,
    width: bounds.width,
    height: bounds.height,
    frame: false,
    transparent: true,
    backgroundColor: '#00000000',
    alwaysOnTop: true,
    skipTaskbar: true,
    resizable: false,
    movable: false,
    fullscreenable: false,
    hasShadow: false,
    webPreferences: {
      preload: preloadPath,
      contextIsolation: true,
      nodeIntegration: false
    }
  });

  drawOverlayWindow.loadFile(path.join(publicDir, 'draw-overlay.html'));
  drawOverlayWindow.on('closed', () => {
    drawOverlayWindow = null;
  });
}

function handleCliAction(argv) {
  const arg = (argv || []).find((a) => String(a).startsWith('--deskpulse-action='));
  if (!arg) return false;
  const action = arg.split('=')[1];

  if (action === 'new-fence') {
    createFenceNearCursor();
    return true;
  }
  if (action === 'toggle-fences') {
    store.updateSettings({ fencesVisible: !store.state.settings.fencesVisible });
    syncFenceWindows();
    syncWidgetWindows();
    syncDesktopCleanState();
    broadcastState();
    return true;
  }
  if (action === 'toggle-lock') {
    store.updateSettings({ fencesLocked: !store.state.settings.fencesLocked });
    syncFenceWindows();
    syncWidgetWindows();
    broadcastState();
    return true;
  }
  if (action === 'open-studio') {
    createStudioWindow('dashboard');
    return true;
  }
  return false;
}

function registerShortcuts() {
  globalShortcut.unregisterAll();
  if (!store || !store.state.settings.deskPulseActive) return;
  const { hotkeyToggleFences, hotkeyDrawFence, hotkeyControlCenter, hotkeySpotlight, hotkeyShelf, hotkeySnap, hotkeyAiAssist } = store.state.settings;

  const tryRegister = (accelerator, handler) => {
    if (!accelerator) return;
    try {
      globalShortcut.register(accelerator, handler);
    } catch (err) {
      console.warn('Could not register hotkey:', accelerator, err.message);
    }
  };

  tryRegister(hotkeyToggleFences, async () => {
    if (!store.state.settings.deskPulseActive || fullscreenActive) return;
    const next = !store.state.settings.fencesVisible;
    store.updateSettings({ fencesVisible: next });
    syncFenceWindows();
    syncWidgetWindows();
    await syncDesktopCleanState();
    broadcastState();
  });

  tryRegister(hotkeyDrawFence, () => {
    if (!store.state.settings.deskPulseActive || fullscreenActive || store.state.settings.gamingMode) return;
    createFenceNearCursor();
  });

  tryRegister(hotkeyControlCenter, () => {
    if (!store.state.settings.deskPulseActive || fullscreenActive) return;
    toggleControlCenter();
  });

  const spotKey = hotkeySpotlight === undefined ? 'Alt+Space' : hotkeySpotlight;
  if (spotKey) {
    tryRegister(spotKey, () => {
      toggleSpotlight(true);
    });
  }

  const shelfKey = hotkeyShelf === undefined ? 'Alt+S' : hotkeyShelf;
  if (shelfKey) {
    tryRegister(shelfKey, () => {
      if (!store.state.settings.deskPulseActive || fullscreenActive) return;
      if (store.state.settings.dynamicShelfEnabled === false) {
        store.updateSettings({ dynamicShelfEnabled: true });
        broadcastState();
      }
      if (modulesMgr) modulesMgr.toggleShelf();
    });
  }

  const snapKey = hotkeySnap === undefined ? 'Alt+Z' : hotkeySnap;
  if (snapKey) {
    tryRegister(snapKey, () => {
      if (!store.state.settings.deskPulseActive || fullscreenActive || store.state.settings.snapZonesEnabled === false) return;
      if (modulesMgr) modulesMgr.openSnapOverlay().catch(() => {});
    });
  }

  const aiAssistKey = hotkeyAiAssist === undefined ? 'Alt+A' : hotkeyAiAssist;
  if (aiAssistKey) {
    tryRegister(aiAssistKey, () => {
      if (!store.state.settings.deskPulseActive || fullscreenActive || store.state.settings.aiEnabled === false) return;
      if (modulesMgr) modulesMgr.toggleAiAssist();
    });
  }
}

function updateTrayMenu() {
  if (!tray) return;
  const { fencesVisible, fencesLocked, dockEnabled, deskPulseActive } = store.state.settings;
  const menu = Menu.buildFromTemplate([
    { label: 'DeskPulse Studio öffnen', click: () => createStudioWindow('dashboard') },
    {
      label: deskPulseActive
        ? 'Alles ausschalten (Original Windows-Modus)'
        : 'DeskPulse-Modus wieder einschalten',
      click: () => setDeskPulseMode(!store.state.settings.deskPulseActive)
    },
    { type: 'separator' },
    { label: '+ Neue Desktop-Kachel erstellen (Alt+N)', click: () => createFenceNearCursor() },
    {
      label: fencesVisible ? 'Desktop Clean (Alles ausblenden) [Alt+D]' : 'Desktop wiederherstellen (Alles einblenden) [Alt+D]',
      click: async () => {
        store.updateSettings({ fencesVisible: !store.state.settings.fencesVisible });
        syncFenceWindows();
        syncWidgetWindows();
        await syncDesktopCleanState();
        broadcastState();
      }
    },
    {
      label: fencesLocked ? 'Kacheln & Widgets entsperren' : 'Kacheln & Widgets sperren',
      click: () => {
        store.updateSettings({ fencesLocked: !store.state.settings.fencesLocked });
        syncFenceWindows();
        syncWidgetWindows();
        broadcastState();
      }
    },
    {
      label: dockEnabled ? 'DeskPulse Taskleiste deaktivieren (Windows-Leiste zurück)' : 'DeskPulse Taskleiste aktivieren',
      click: async () => {
        store.updateSettings({ dockEnabled: !store.state.settings.dockEnabled });
        await syncDockWindow();
        broadcastState();
      }
    },
    {
      label: 'Taskleiste sofort wiederherstellen / einblenden',
      click: async () => {
        fullscreenActive = false;
        lastWorkAreaSig = null;
        await syncDockWindow();
        restoreDockAfterFullscreen();
      }
    },
    { label: 'Kontrollfeld öffnen (Alt+C)', click: () => toggleControlCenter() },
    { label: 'Fenster einrasten / Snap-Zonen (Alt+Z)', click: () => { if (modulesMgr) modulesMgr.openSnapOverlay().catch(() => {}); } },
    { label: 'Dynamic Shelf öffnen (Alt+S)', click: () => { if (modulesMgr) modulesMgr.toggleShelf(); } },
    { type: 'separator' },
    {
      label: '☠ DeskPulse komplett beenden (Kill)',
      click: () => killDeskPulseApp()
    }
  ]);
  tray.setContextMenu(menu);
}

function createTray() {
  tray = new Tray(createAppIconImage(32));
  tray.setToolTip('DeskPulse Studio – Desktop Fences & Taskleiste');
  tray.on('click', () => createStudioWindow('dashboard'));
  tray.on('double-click', () => createStudioWindow('dashboard'));
  updateTrayMenu();
}

function setupIpc() {
  ipcMain.handle('state:get', () => getEnrichedState());

  ipcMain.handle('settings:update', async (_e, patch) => {
    const p = patch || {};
    const nextPatch = p.gamingMode === true ? { ...p, hideDockInFullscreen: true } : p;
    store.updateSettings(nextPatch);
    if (typeof p.launchAtStartup === 'boolean') {
      syncLoginItem();
    }
    if (typeof p.desktopContextMenu === 'boolean' || typeof p.directContextMenu === 'boolean') {
      await syncDesktopContextMenu(typeof p.directContextMenu === 'boolean');
    }

    const keys = Object.keys(nextPatch);
    const visualOnlyKeys = new Set([
      'themeId', 'accentColor', 'opacity', 'borderRadius', 'blurIntensity',
      'animationStyle', 'animationSpeed', 'animWindowOpen', 'animHoverEffects',
      'animStagger', 'iconSize', 'fontScale', 'showSystemStats', 'startInTray',
      'snapToGrid', 'snapToFences', 'gridSize', 'dockAlign', 'startMenuAlign',
      'phoneSyncEnabled', 'phoneSyncPort', 'phoneSyncToken', 'phoneSyncClipboard',
      'phoneSyncFileDrop', 'phoneSyncRemoteControl', 'phoneSyncNotifications', 'phoneSyncDropTarget',
      'aiEnabled', 'aiProvider', 'aiApiKey', 'aiEndpoint', 'aiModel', 'aiContextSuggestions', 'aiScreenVisionDefault', 'aiTtsVoice', 'aiTtsRate',
      'liveWallpaperEnabled', 'liveWallpaperId', 'liveWallpaperMonitor', 'liveWallpaperSelectedMonitors',
      'liveWallpaperPerMonitorMap', 'liveWallpaperPerIndexMap', 'liveWallpaperPauseFullscreen',
      'liveWallpaperDim', 'audioVisualizerEnabled', 'audioVisualizerStyle', 'audioVisualizerPosition',
      'audioVisualizerHeight', 'audioVisualizerOpacity', 'audioVisualizerSensitivity',
      'audioVisualizerColorMode', 'audioVisualizerCustomColor', 'audioVisualizerSmoothing',
      'audioVisualizerBarCount', 'audioVisualizerGlow', 'audioVisualizerMirror',
      'autoThemeWallpaperSync', 'autoThemeScheduleEnabled', 'autoThemeDayHour', 'autoThemeNightHour',
      'autoThemeDayThemeId', 'autoThemeNightThemeId',
      'folderPortalsEnabled', 'fenceRulesEnabled',
      'perAppMixerEnabled', 'audioDeviceSwitcherEnabled',
      'dynamicShelfEnabled', 'dynamicShelfPinned', 'hotkeyShelf',
      'snapZonesEnabled', 'snapZonesLayoutId', 'snapZonesGap', 'hotkeySnap',
      'hotkeyAiAssist', 'dockShowAiAssist', 'liveWallpaperSlideshowMin', 'autoCheckUpdates',
      'screenshotHubEnabled', 'screenshotCustomDirs'
    ]);
    const needsStructuralSync = keys.some((k) => !visualOnlyKeys.has(k));

    if (needsStructuralSync) {
      syncFenceWindows();
      syncWidgetWindows();
      await syncDesktopCleanState();
      await syncDockWindow();
    } else if (p.startMenuAlign !== undefined && startMenuWindow && !startMenuWindow.isDestroyed()) {
      setBoundsIfChanged(startMenuWindow, computeStartMenuBounds());
    }
    if (modulesMgr) {
      await modulesMgr.handleSettingsUpdate(nextPatch);
      if (p.gamingMode !== undefined) {
        modulesMgr.setWallpaperPaused(fullscreenActive || !!store.state.settings.gamingMode);
      }
    }
    if (p.replaceWindowsTaskbar !== undefined && controlCenterWindow && !controlCenterWindow.isDestroyed() && controlCenterWindow.isVisible()) {
      setBoundsIfChanged(controlCenterWindow, computeControlCenterBounds());
    }
    if (
      p.hotkeyToggleFences !== undefined ||
      p.hotkeyDrawFence !== undefined ||
      p.hotkeyControlCenter !== undefined ||
      p.hotkeySpotlight !== undefined ||
      p.hotkeyShelf !== undefined ||
      p.hotkeySnap !== undefined ||
      p.hotkeyAiAssist !== undefined
    ) {
      registerShortcuts();
    }
    broadcastState();
    return getEnrichedState();
  });

  ipcMain.handle('theme:apply', (_e, themeId) => {
    store.applyTheme(themeId);
    if (modulesMgr) modulesMgr.syncWallpaperWindows(false).catch(() => {});
    broadcastState();
    return getEnrichedState();
  });

  ipcMain.handle('setup:apply', async (_e, setupId, keepItems) => {
    const prevPaths = collectFencedDesktopPaths();
    if (!keepItems) {
      for (const fence of store.state.fences) {
        for (const item of fence.items || []) {
          restoreVaultItemToDesktop(item);
        }
      }
    }
    store.applyQuickSetup(setupId, keepItems);
    const nextSet = new Set(collectFencedDesktopPaths().map((p) => p.toLowerCase()));
    const toUnhide = prevPaths.filter((p) => !nextSet.has(p.toLowerCase()));
    if (toUnhide.length) await setFilesSuperHidden(toUnhide, false);
    lastSuperHiddenSig = '';
    syncFenceWindows();
    syncWidgetWindows();
    await syncDesktopCleanState();
    await syncDockWindow();
    broadcastState();
    return getEnrichedState();
  });

  ipcMain.handle('fence:create', async (_e, data) => {
    const fence = store.addFence(data || {});
    syncFenceWindows();
    syncWidgetWindows();
    await syncDesktopCleanState();
    broadcastState();
    return fence;
  });

  ipcMain.handle('fence:create-at-cursor', () => {
    hidePanelImmediate(controlCenterWindow, (v) => { controlCenterIsOpen = v; });
    hidePanelImmediate(spotlightWindow, (v) => { spotlightIsOpen = v; });
    return createFenceNearCursor();
  });

  ipcMain.handle('fence:update', (_e, fenceId, patch) => {
    const nextPatch = { ...(patch || {}) };
    const win = fenceWindows.get(fenceId);
    const cur = store.state.fences.find((f) => f.id === fenceId);
    if (win && !win.isDestroyed() && cur && nextPatch.x === undefined && nextPatch.y === undefined) {
      const live = win.getBounds();
      nextPatch.x = live.x;
      nextPatch.y = live.y;
      nextPatch.width = live.width;
      if (!isFenceVisuallyCollapsed(cur) && live.height >= 150 && nextPatch.height === undefined) {
        nextPatch.height = live.height;
      }
    }
    if (nextPatch.rollUp === true) {
      rollupExpandedFences.add(fenceId);
      nextPatch.collapsed = false;
    } else if (nextPatch.rollUp === false || nextPatch.collapsed === true) {
      rollupExpandedFences.delete(fenceId);
    }
    const updated = store.updateFence(fenceId, nextPatch);
    if (nextPatch.dockGroupId === null) cleanupSingletonDockGroups();
    syncFenceWindows();
    broadcastState();
    return updated;
  });

  ipcMain.handle('fence:delete', async (_e, fenceId) => {
    const prevPaths = collectFencedDesktopPaths();
    const target = store.state.fences.find((f) => f.id === fenceId);
    if (target && !target.portalPath && Array.isArray(target.items)) {
      for (const item of target.items) {
        restoreVaultItemToDesktop(item);
      }
    }
    store.deleteFence(fenceId);
    cleanupSingletonDockGroups();
    const nextSet = new Set(collectFencedDesktopPaths().map((p) => p.toLowerCase()));
    const toUnhide = prevPaths.filter((p) => !nextSet.has(p.toLowerCase()));
    if (toUnhide.length) await setFilesSuperHidden(toUnhide, false);
    syncFenceWindows();
    if (modulesMgr) modulesMgr.handleSettingsUpdate({ folderPortalsEnabled: store.state.settings.folderPortalsEnabled });
    broadcastState();
    return store.getState();
  });

  ipcMain.handle('fence:clear-all', async () => {
    const toUnhide = collectFencedDesktopPaths();
    for (const fence of store.state.fences) {
      if (fence.portalPath) continue;
      for (const item of fence.items || []) {
        restoreVaultItemToDesktop(item);
      }
    }
    store.state.fences = [];
    store.save();
    if (toUnhide.length) await setFilesSuperHidden(toUnhide, false);
    syncFenceWindows();
    if (modulesMgr) modulesMgr.handleSettingsUpdate({ folderPortalsEnabled: store.state.settings.folderPortalsEnabled });
    broadcastState();
    return store.getState();
  });

  ipcMain.handle('fence:add-items', async (_e, fenceId, filePaths) => {
    const items = (filePaths || []).filter(Boolean).map((fp) => {
      const desc = describePath(fp);
      const vault = moveDesktopItemToVault(fp, fenceId);
      return {
        ...desc,
        path: vault.storedPath,
        originalPath: vault.originalPath,
        movedFromDesktop: vault.movedFromDesktop
      };
    });
    const updated = store.addItemsToFence(fenceId, items);
    await syncDesktopCleanState();
    broadcastState();
    return updated;
  });

  ipcMain.handle('fence:remove-item', async (_e, fenceId, itemId) => {
    const prevPaths = collectFencedDesktopPaths();
    const fence = store.state.fences.find((f) => f.id === fenceId);
    if (fence) {
      const targetItem = fence.items.find((i) => i.id === itemId);
      if (targetItem) restoreVaultItemToDesktop(targetItem);
    }
    const updated = store.removeItemFromFence(fenceId, itemId);
    const nextSet = new Set(collectFencedDesktopPaths().map((p) => p.toLowerCase()));
    const toUnhide = prevPaths.filter((p) => !nextSet.has(p.toLowerCase()));
    if (toUnhide.length) await setFilesSuperHidden(toUnhide, false);
    broadcastState();
    return updated;
  });

  ipcMain.handle('fence:pick-files', async (_e, fenceId, pickFolders = false) => {
    const res = await dialog.showOpenDialog({
      title: pickFolders ? 'Ordner zur Kachel hinzufügen' : 'Programme & Dateien hinzufügen',
      properties: pickFolders ? ['openDirectory', 'multiSelections'] : ['openFile', 'multiSelections']
    });
    if (res.canceled || !res.filePaths.length) return null;
    const items = res.filePaths.map((fp) => {
      const desc = describePath(fp);
      const vault = moveDesktopItemToVault(fp, fenceId);
      return {
        ...desc,
        path: vault.storedPath,
        originalPath: vault.originalPath,
        movedFromDesktop: vault.movedFromDesktop
      };
    });
    const updated = store.addItemsToFence(fenceId, items);
    await syncDesktopCleanState();
    broadcastState();
    return updated;
  });

  ipcMain.on('fence:start-drag', (event, payload) => {
    if (!payload || !payload.filePath || !fs.existsSync(payload.filePath)) return;
    activeFenceDrag = { fenceId: payload.fenceId, itemId: payload.itemId, filePath: payload.filePath.toLowerCase(), ts: Date.now() };
    try {
      event.sender.startDrag({ file: payload.filePath, icon: createAppIconImage(24) });
    } catch {}
  });

  ipcMain.handle('fence:import-desktop', async (_e, fenceId) => {
    const alreadyFenced = new Set(collectFencedDesktopPaths().map((p) => p.toLowerCase()));
    const desktopItems = scanDesktopItems()
      .filter((desc) => desc && desc.path && !alreadyFenced.has(path.resolve(desc.path).toLowerCase()))
      .map((desc) => {
        const vault = moveDesktopItemToVault(desc.path, fenceId);
        return {
          ...desc,
          path: vault.storedPath,
          originalPath: vault.originalPath,
          movedFromDesktop: vault.movedFromDesktop
        };
      });
    const updated = store.addItemsToFence(fenceId, desktopItems);
    await syncDesktopCleanState();
    broadcastState();
    return { count: desktopItems.length, fence: updated };
  });

  ipcMain.handle('fences:toggle-visible', async () => {
    if (!store.state.settings.deskPulseActive) return getEnrichedState();
    store.updateSettings({ fencesVisible: !store.state.settings.fencesVisible });
    syncFenceWindows();
    syncWidgetWindows();
    await syncDesktopCleanState();
    broadcastState();
    return getEnrichedState();
  });

  ipcMain.handle('fence:start-draw', () => {
    hidePanelImmediate(controlCenterWindow, (v) => { controlCenterIsOpen = v; });
    openDrawOverlay();
    return true;
  });

  ipcMain.handle('fence:finish-draw', async (_e, rect) => {
    pendingDragConfirm = null;
    if (drawOverlayWindow && !drawOverlayWindow.isDestroyed()) {
      drawOverlayWindow.close();
    }
    if (dragPreviewWindow && !dragPreviewWindow.isDestroyed()) {
      dragConfirmMode = false;
      dragPreviewWindow.hide();
    }
    if (rect && rect.width >= 90 && rect.height >= 70) {
      const fence = store.addFence({
        title: rect.title || 'Neue Kachel',
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height
      });
      syncFenceWindows();
      syncWidgetWindows();
      await syncDesktopCleanState();
      broadcastState();
      return fence;
    }
    return null;
  });

  ipcMain.handle('fence:cancel-draw', () => {
    pendingDragConfirm = null;
    if (drawOverlayWindow && !drawOverlayWindow.isDestroyed()) {
      drawOverlayWindow.close();
    }
    if (dragPreviewWindow && !dragPreviewWindow.isDestroyed()) {
      dragConfirmMode = false;
      dragPreviewWindow.hide();
    }
    return true;
  });

  ipcMain.handle('fence:set-bounds', (_e, fenceId, bounds) => {
    const current = store.state.fences.find((f) => f.id === fenceId);
    if (!current || current.locked || store.state.settings.fencesLocked || isFenceVisuallyCollapsed(current)) return;
    const win = fenceWindows.get(fenceId);
    if (win && !win.isDestroyed()) {
      suppressBoundsSave.add(fenceId);
      win.setBounds(bounds);
    }
  });

  ipcMain.handle('fence:commit-bounds', (_e, fenceId) => {
    const current = store.state.fences.find((f) => f.id === fenceId);
    const win = fenceWindows.get(fenceId);
    if (!win || win.isDestroyed() || !current || current.locked || store.state.settings.fencesLocked || isFenceVisuallyCollapsed(current)) {
      suppressBoundsSave.delete(fenceId);
      return null;
    }
    const raw = win.getBounds();
    const { bounds, dockedPartner } = snapFenceGeometry(fenceId, raw, true);
    win.setBounds(bounds);
    setTimeout(() => suppressBoundsSave.delete(fenceId), 200);

    const patch = { x: bounds.x, y: bounds.y, width: bounds.width, height: bounds.height };
    if (dockedPartner && !current.dockGroupId) {
      const groupId = dockedPartner.dockGroupId || `grp-${Date.now()}`;
      patch.dockGroupId = groupId;
      if (!dockedPartner.dockGroupId) store.updateFence(dockedPartner.id, { dockGroupId: groupId });
    }
    const updated = store.updateFence(fenceId, patch);
    broadcastState();
    return updated;
  });

  ipcMain.handle('fence:set-rollup-expanded', (_e, fenceId, expanded) => {
    const fence = store.state.fences.find((f) => f.id === fenceId);
    const win = fenceWindows.get(fenceId);
    if (!fence || !fence.rollUp || fence.collapsed || !win || win.isDestroyed()) return false;
    const wantExpanded = !!expanded;
    if (wantExpanded === rollupExpandedFences.has(fenceId)) return wantExpanded;
    if (wantExpanded) rollupExpandedFences.add(fenceId);
    else rollupExpandedFences.delete(fenceId);
    const isLocked = !!store.state.settings.fencesLocked || !!fence.locked;
    const live = win.getBounds();
    suppressBoundsSave.add(fenceId);
    win.setResizable(!isLocked && wantExpanded);
    win.setMinimumSize(210, wantExpanded ? 150 : 46);
    win.setBounds({ x: live.x, y: live.y, width: live.width, height: wantExpanded ? Math.max(150, fence.height) : 46 });
    setTimeout(() => suppressBoundsSave.delete(fenceId), 260);
    return wantExpanded;
  });

  // Desktop Widgets IPC
  ipcMain.handle('widget:toggle', (_e, widgetId, enabled) => {
    const updated = store.toggleWidget(widgetId, enabled);
    syncWidgetWindows();
    broadcastState();
    return updated;
  });

  ipcMain.handle('widget:update', (_e, widgetId, patch) => {
    const nextPatch = { ...(patch || {}) };
    // Preserve live window position on whichever monitor the widget currently sits before locking/updating
    const win = widgetWindows.get(widgetId);
    if (win && !win.isDestroyed() && nextPatch.x === undefined && nextPatch.y === undefined) {
      const live = win.getBounds();
      nextPatch.x = live.x;
      nextPatch.y = live.y;
      nextPatch.width = live.width;
      nextPatch.height = live.height;
    }
    const updated = store.updateWidget(widgetId, nextPatch);
    syncWidgetWindows();
    broadcastState();
    return updated;
  });

  ipcMain.handle('widget:set-bounds', (_e, widgetId, bounds) => {
    const cur = (store.state.widgets || []).find((w) => w.id === widgetId);
    if (!cur || cur.locked || store.state.settings.fencesLocked) return;
    const win = widgetWindows.get(widgetId);
    if (win && !win.isDestroyed()) {
      suppressWidgetBoundsSave.add(widgetId);
      win.setBounds(bounds);
    }
  });

  ipcMain.handle('widget:commit-bounds', (_e, widgetId) => {
    const cur = (store.state.widgets || []).find((w) => w.id === widgetId);
    const win = widgetWindows.get(widgetId);
    if (!win || win.isDestroyed() || !cur || cur.locked || store.state.settings.fencesLocked) {
      suppressWidgetBoundsSave.delete(widgetId);
      return null;
    }
    const raw = win.getBounds();
    const grid = store.state.settings.gridSize || 16;
    const bounds = store.state.settings.snapToGrid !== false
      ? {
          x: Math.round(raw.x / grid) * grid,
          y: Math.round(raw.y / grid) * grid,
          width: Math.max(220, Math.round(raw.width / grid) * grid),
          height: Math.max(110, Math.round(raw.height / grid) * grid)
        }
      : raw;
    win.setBounds(bounds);
    setTimeout(() => suppressWidgetBoundsSave.delete(widgetId), 200);
    const updated = store.updateWidget(widgetId, bounds);
    broadcastState();
    return updated;
  });

  ipcMain.handle('widget:weather', async (_e, city, force = false) => {
    const q = String(city || 'Berlin').trim() || 'Berlin';
    const key = q.toLowerCase();
    const cached = weatherCache.get(key);
    if (!force && cached && Date.now() - cached.ts < 10 * 60 * 1000) {
      return cached.data;
    }
    const https = require('https');
    const url = `https://wttr.in/${encodeURIComponent(q)}?format=j1&lang=de`;
    return new Promise((resolve) => {
      const req = https.get(url, { timeout: 6000, headers: { 'User-Agent': 'DeskPulseStudio/1.1' } }, (res) => {
        let raw = '';
        res.on('data', (c) => { raw += c; });
        res.on('end', () => {
          try {
            const json = JSON.parse(raw);
            const cur = (json.current_condition && json.current_condition[0]) || {};
            const area = (json.nearest_area && json.nearest_area[0]) || {};
            const cityName = (area.areaName && area.areaName[0] && area.areaName[0].value) || q;
            const desc =
              (cur.lang_de && cur.lang_de[0] && cur.lang_de[0].value) ||
              (cur.weatherDesc && cur.weatherDesc[0] && cur.weatherDesc[0].value) ||
              'Unbekannt';
            const forecast = (json.weather || []).slice(0, 3).map((d) => ({
              date: d.date,
              code: String((d.hourly && d.hourly[4] && d.hourly[4].weatherCode) || (d.hourly && d.hourly[0] && d.hourly[0].weatherCode) || cur.weatherCode || ''),
              minC: Number(d.mintempC),
              maxC: Number(d.maxtempC),
              minF: Number(d.mintempF),
              maxF: Number(d.maxtempF)
            }));
            const data = {
              ok: true,
              city: cityName,
              tempC: Number(cur.temp_C ?? 0),
              tempF: Number(cur.temp_F ?? 32),
              feelsLikeC: Number(cur.FeelsLikeC ?? cur.temp_C ?? 0),
              feelsLikeF: Number(cur.FeelsLikeF ?? cur.temp_F ?? 32),
              humidity: Number(cur.humidity ?? 0),
              windKmph: Number(cur.windspeedKmph ?? 0),
              code: String(cur.weatherCode || ''),
              desc,
              forecast,
              updatedAt: new Date().toLocaleTimeString('de-DE', { hour: '2-digit', minute: '2-digit' })
            };
            weatherCache.set(key, { ts: Date.now(), data });
            resolve(data);
          } catch {
            resolve({ ok: false, city: q, error: 'Wetterdaten nicht lesbar' });
          }
        });
      });
      req.on('error', () => resolve({ ok: false, city: q, error: 'Offline' }));
      req.on('timeout', () => {
        req.destroy();
        resolve({ ok: false, city: q, error: 'Zeitüberschreitung' });
      });
    });
  });

  ipcMain.handle('dock:add-items', async (_e, filePaths) => {
    for (const p of filePaths || []) {
      if (!p) continue;
      store.addDockItem(describePath(p));
    }
    await syncDockWindow();
    broadcastState();
    return store.state.dockItems;
  });

  ipcMain.handle('dock:pick-app', async () => {
    const res = await dialog.showOpenDialog({
      title: 'Programm oder Datei an die Taskleiste anpinnen',
      properties: ['openFile', 'multiSelections']
    });
    if (res.canceled || !res.filePaths.length) return null;
    for (const p of res.filePaths) {
      store.addDockItem(describePath(p));
    }
    await syncDockWindow();
    broadcastState();
    return store.state.dockItems;
  });

  ipcMain.handle('dock:remove-item', async (_e, itemId) => {
    store.removeDockItem(itemId);
    await syncDockWindow();
    broadcastState();
    return store.state.dockItems;
  });

  ipcMain.handle('dock:reorder', (_e, fromId, toId) => {
    const items = store.reorderDockItems(fromId, toId);
    broadcastState();
    return items;
  });

  ipcMain.handle('start-menu:toggle', () => {
    toggleStartMenu();
    return true;
  });

  ipcMain.handle('start-menu:close', () => {
    closeStartMenuSmooth();
    return true;
  });

  ipcMain.handle('start-menu:data', async () => {
    const now = Date.now();
    if (!cachedStartMenuApps) {
      cachedStartMenuApps = await scanStartMenuAppsAsync();
      cachedStartMenuAppsTs = now;
    } else if (!startMenuAppsRefreshing && now - cachedStartMenuAppsTs > 60000) {
      startMenuAppsRefreshing = true;
      scanStartMenuAppsAsync()
        .then((apps) => { if (apps && apps.length) { cachedStartMenuApps = apps; cachedStartMenuAppsTs = Date.now(); } })
        .catch(() => {})
        .finally(() => { startMenuAppsRefreshing = false; });
    }
    return {
      apps: cachedStartMenuApps,
      folders: getQuickUserFolders(),
      recent: getRecentFiles(6),
      catalog: SYSTEM_CATALOG,
      username: require('os').userInfo().username || 'Windows'
    };
  });

  ipcMain.handle('start-menu:app-menu', (e, info) => {
    if (!info || !info.path) return false;
    const win = BrowserWindow.fromWebContents(e.sender);
    const isUwp = !!info.isUwp || /^shell:appsfolder\\/i.test(String(info.path));
    const existingPin = (store.state.dockItems || []).find(
      (d) => d.path && d.path.toLowerCase() === String(info.path).toLowerCase()
    );
    const tpl = [
      {
        label: 'Öffnen',
        click: () => {
          closeStartMenuSmooth();
          if (isUwp) {
            require('child_process').execFile('explorer.exe', [info.path], { windowsHide: true }, () => {});
          } else {
            shell.openPath(info.path);
          }
        }
      }
    ];
    if (!isUwp && /\.(lnk|exe|bat|cmd)$/i.test(String(info.path))) {
      tpl.push({
        label: 'Als Administrator ausführen',
        click: () => {
          closeStartMenuSmooth();
          runAsAdmin(info.path);
        }
      });
    }
    tpl.push({
      label: existingPin ? 'Von Taskleiste lösen' : 'An Taskleiste anheften',
      click: async () => {
        if (existingPin) {
          store.removeDockItem(existingPin.id);
        } else {
          store.addDockItem({ name: info.name || describePath(info.path).name, path: info.path });
        }
        await syncDockWindow();
        broadcastState();
      }
    });
    if (!isUwp && fs.existsSync(info.path)) {
      tpl.push({
        label: 'Dateispeicherort öffnen',
        click: () => {
          closeStartMenuSmooth();
          let target = info.path;
          if (target.toLowerCase().endsWith('.lnk')) {
            try {
              const sc = shell.readShortcutLink(target);
              if (sc && sc.target && fs.existsSync(sc.target)) target = sc.target;
            } catch {}
          }
          shell.showItemInFolder(target);
        }
      });
    }
    const menu = Menu.buildFromTemplate(tpl);
    startMenuContextMenuOpen = true;
    menu.popup({
      window: win || undefined,
      callback: () => {
        setTimeout(() => {
          startMenuContextMenuOpen = false;
          if (win && !win.isDestroyed() && win.isVisible() && !win.isFocused()) {
            closeStartMenuSmooth();
          }
        }, 60);
      }
    });
    return true;
  });

  ipcMain.handle('dock:import-win-pins', async () => {
    const res = await store.importWindowsTaskbarPins();
    await syncDockWindow();
    broadcastState();
    return res;
  });

  ipcMain.handle('dock:show-taskbar-menu', (e) => {
    const win = BrowserWindow.fromWebContents(e.sender);
    const s = store.state.settings;
    const menu = Menu.buildFromTemplate([
      { label: 'Task-Manager', click: () => runSystemAction('task-manager') },
      { label: 'DeskPulse Taskleisten-Einstellungen', click: () => createStudioWindow('dock') },
      { label: 'Windows Taskleisten-Einstellungen', click: () => runSystemAction('taskbar-settings') },
      { type: 'separator' },
      { label: 'Desktop anzeigen', click: () => runSystemAction('show-desktop') },
      {
        label: s.fencesVisible ? 'Clean Desktop (Alles ausblenden)' : 'Desktop wieder einblenden',
        click: async () => {
          store.updateSettings({ fencesVisible: !store.state.settings.fencesVisible });
          syncFenceWindows();
          syncWidgetWindows();
          await syncDesktopCleanState();
          broadcastState();
        }
      },
      {
        label: 'Kacheln & Widgets sperren',
        type: 'checkbox',
        checked: !!s.fencesLocked,
        click: () => {
          store.updateSettings({ fencesLocked: !store.state.settings.fencesLocked });
          syncFenceWindows();
          syncWidgetWindows();
          broadcastState();
        }
      },
      { type: 'separator' },
      {
        label: s.dockStyle === 'floating' ? 'Stil: Volle Breite (Windows 11)' : 'Stil: Schwebendes Dock',
        click: async () => {
          store.updateSettings({ dockStyle: s.dockStyle === 'floating' ? 'full' : 'floating' });
          await syncDockWindow();
          broadcastState();
        }
      },
      {
        label: 'Original Windows-Taskleiste anzeigen',
        click: async () => {
          store.updateSettings({ replaceWindowsTaskbar: false });
          await syncDockWindow();
          broadcastState();
        }
      }
    ]);
    menu.popup({ window: win || undefined });
    return true;
  });

  ipcMain.handle('dock:show-winx-menu', (e) => {
    const win = BrowserWindow.fromWebContents(e.sender);
    const menu = Menu.buildFromTemplate([
      { label: 'Installierte Apps', click: () => runSystemAction('installed-apps') },
      { label: 'System (Info)', click: () => runSystemAction('system-info') },
      { label: 'Geräte-Manager', click: () => runSystemAction('device-manager') },
      { label: 'Netzwerkverbindungen', click: () => runSystemAction('network-settings') },
      { label: 'Datenträgerverwaltung', click: () => runSystemAction('disk-management') },
      { type: 'separator' },
      { label: 'Windows Terminal', click: () => runSystemAction('terminal') },
      { label: 'Windows Terminal (Administrator)', click: () => runAsAdmin('wt.exe') },
      { type: 'separator' },
      { label: 'Task-Manager', click: () => runSystemAction('task-manager') },
      { label: 'Windows-Einstellungen', click: () => runSystemAction('windows-settings') },
      { label: 'Datei-Explorer', click: () => runSystemAction('explorer') },
      { label: 'Ausführen (Win+R)', click: () => runSystemAction('win-run') },
      { type: 'separator' },
      {
        label: 'Herunterfahren oder abmelden',
        submenu: [
          { label: 'Sperren', click: () => runSystemAction('lock-pc') },
          { label: 'Energie sparen', click: () => runSystemAction('sleep-pc') },
          { label: 'Abmelden', click: () => { restoreWindowsTaskbarOnExit(); runSystemAction('signout-pc'); } },
          { type: 'separator' },
          { label: 'Neu starten', click: () => { restoreWindowsTaskbarOnExit(); runSystemAction('restart-pc'); } },
          { label: 'Herunterfahren', click: () => { restoreWindowsTaskbarOnExit(); runSystemAction('shutdown-pc'); } }
        ]
      },
      { label: 'Desktop anzeigen', click: () => runSystemAction('show-desktop') }
    ]);
    menu.popup({ window: win || undefined });
    return true;
  });

  ipcMain.handle('dock:show-app-menu', (e, info) => {
    if (!info) return false;
    scheduleHideWindowPicker(true);
    const win = BrowserWindow.fromWebContents(e.sender);
    const isUwp = /^shell:appsfolder\\/i.test(String(info.path || ''));
    const tpl = [];
    if (info.path) {
      tpl.push({
        label: info.runningCount > 0 ? 'Neues Fenster öffnen' : 'Öffnen',
        click: () => {
          if (isUwp) {
            require('child_process').execFile('explorer.exe', [info.path], { windowsHide: true }, () => {});
          } else {
            shell.openPath(info.path);
          }
        }
      });
      if (!isUwp && /\.(lnk|exe|bat|cmd)$/i.test(String(info.path))) {
        tpl.push({
          label: 'Als Administrator ausführen',
          click: () => runAsAdmin(info.path)
        });
      }
    }
    if (info.isPinned && info.itemId) {
      tpl.push({
        label: 'Von Taskleiste lösen',
        click: async () => {
          store.removeDockItem(info.itemId);
          await syncDockWindow();
          broadcastState();
        }
      });
    } else if (info.path) {
      tpl.push({
        label: 'An Taskleiste anheften',
        click: async () => {
          const dockEntry = isUwp ? { name: info.name || 'App', path: info.path } : describePath(info.path);
          store.addDockItem(dockEntry);
          await syncDockWindow();
          broadcastState();
        }
      });
    }
    if (info.path && !isUwp && fs.existsSync(info.path)) {
      tpl.push({
        label: 'Dateispeicherort öffnen',
        click: () => shell.showItemInFolder(info.path)
      });
    }
    if (Array.isArray(info.hwnds) && info.hwnds.length > 0) {
      tpl.push({ type: 'separator' });
      tpl.push({
        label: info.hwnds.length > 1 ? `Alle ${info.hwnds.length} Fenster schließen` : 'Fenster schließen',
        click: async () => {
          for (const h of info.hwnds) {
            if (appBarHostProc && !appBarHostProc.killed && appBarHostProc.stdin && appBarHostProc.stdin.writable) {
              try { appBarHostProc.stdin.write(`CLOSE ${Number(h)}\n`); continue; } catch {}
            }
            await closeAppWindow(h);
          }
        }
      });
    }
    if (!tpl.length) return false;
    const menu = Menu.buildFromTemplate(tpl);
    menu.popup({ window: win || undefined });
    return true;
  });

  ipcMain.handle('control-center:toggle', () => {
    toggleControlCenter();
    return true;
  });

  ipcMain.handle('control-center:close', () => {
    closeControlCenterSmooth();
    return true;
  });

  ipcMain.handle('tray-overflow:toggle', (_e, anchorX) => {
    toggleTrayOverflow(anchorX);
    return true;
  });

  ipcMain.handle('tray-overflow:close', () => {
    closeTrayOverflowSmooth();
    return true;
  });

  async function activateTrayApp(appInfo) {
    if (!appInfo) return false;
    const kind = String(appInfo.systemKind || '').toLowerCase();
    const { execFile } = require('child_process');

    // Tier 1: Special built-in & system tray apps
    if (kind === 'deskpulse') {
      createStudioWindow('dashboard');
      return true;
    }
    if (kind === 'security') {
      await shell.openExternal('windowsdefender:');
      return true;
    }
    if (kind === 'bluetooth') {
      await shell.openExternal('ms-settings:bluetooth');
      return true;
    }
    if (kind === 'usb-eject') {
      execFile('rundll32.exe', ['shell32.dll,Control_RunDLL', 'hotplug.dll'], { windowsHide: true }, () => {});
      return true;
    }
    if (kind === 'nvidia') {
      const nvApp = path.join(process.env.ProgramFiles || 'C:\\Program Files', 'NVIDIA Corporation', 'NVIDIA App', 'CEF', 'NVIDIA App.exe');
      if (fs.existsSync(nvApp)) {
        await shell.openPath(nvApp);
      } else {
        execFile('explorer.exe', ['shell:AppsFolder\\NVIDIACorp.NVIDIAControlPanel_56jybvy8sckqj!NVIDIACorp.NVIDIAControlPanel'], { windowsHide: true }, () => {});
      }
      return true;
    }
    if (kind === 'onedrive') {
      const odDir = process.env.OneDrive || process.env.OneDriveConsumer || '';
      if (odDir && fs.existsSync(odDir)) await shell.openPath(odDir);
      else await shell.openPath(appInfo.path || '');
      return true;
    }
    if (kind === 'opera') {
      const operaExe = path.join(process.env.LOCALAPPDATA || '', 'Programs', 'Opera GX', 'opera.exe');
      if (fs.existsSync(operaExe)) { await shell.openPath(operaExe); return true; }
    }
    if (kind === 'taskmgr') {
      execFile('taskmgr.exe', [], { windowsHide: true }, () => {});
      return true;
    }

    // Tier 2: Visible main window -> focus immediately
    if (appInfo.hwnd && Number(appInfo.hwnd) > 0) {
      const reqId = String(++appBarReqSeq);
      const res = await sendAppBarRpc(`FOCUS ${reqId} ${Number(appInfo.hwnd)}`, reqId, 1200);
      if (!res) await focusAppWindow(Number(appInfo.hwnd));
      return true;
    }

    // Tier 3: UWP / MSIX package with AUMID (e.g. WhatsApp Beta, Spotify, ChatGPT, MSI Center)
    if (appInfo.aumid) {
      execFile('explorer.exe', [`shell:AppsFolder\\${appInfo.aumid}`], { windowsHide: true }, () => {});
      return true;
    }

    // Tier 4: Native Windows 11 UIA InvokePattern (Voicemeeter, FxSound, Java Update, Steam, etc.)
    if (appInfo.uiaBridgeHwnd && appInfo.uiaName) {
      const invoked = await invokeTrayUiaItem(appInfo.uiaBridgeHwnd, appInfo.uiaName);
      if (invoked) return true;
    }

    // Tier 5: Hidden main window unhide + focus
    if (appInfo.hiddenHwnd && Number(appInfo.hiddenHwnd) > 0) {
      const reqId = String(++appBarReqSeq);
      const res = await sendAppBarRpc(`FOCUS ${reqId} ${Number(appInfo.hiddenHwnd)}`, reqId, 1200);
      if (!res) await focusAppWindow(Number(appInfo.hiddenHwnd));
      return true;
    }

    // Tier 6: Desktop EXE fallback
    if (appInfo.path && fs.existsSync(appInfo.path)) {
      await shell.openPath(appInfo.path);
      return true;
    }
    return false;
  }

  ipcMain.handle('tray-overflow:activate', async (_e, appInfo) => {
    closeTrayOverflowSmooth();
    return activateTrayApp(appInfo);
  });

  ipcMain.handle('tray-overflow:app-menu', (e, appInfo) => {
    if (!appInfo) return false;
    const win = BrowserWindow.fromWebContents(e.sender);
    const tpl = [
      {
        label: 'Öffnen / In den Vordergrund',
        click: async () => {
          closeTrayOverflowSmooth();
          await activateTrayApp(appInfo);
        }
      }
    ];
    if (!appInfo.isSystem && appInfo.path && fs.existsSync(appInfo.path)) {
      tpl.push({
        label: 'Dateispeicherort öffnen',
        click: () => {
          closeTrayOverflowSmooth();
          shell.showItemInFolder(appInfo.path);
        }
      });
    }
    if (!appInfo.isSystem && appInfo.systemKind !== 'deskpulse' && (appInfo.pid > 0 || (Array.isArray(appInfo.allPids) && appInfo.allPids.length > 0))) {
      tpl.push({ type: 'separator' });
      tpl.push({
        label: 'Prozess beenden',
        click: async () => {
          const pids = Array.isArray(appInfo.allPids) && appInfo.allPids.length > 0 ? appInfo.allPids : [appInfo.pid];
          await killProcessTree(pids);
          if (trayOverflowWindow && !trayOverflowWindow.isDestroyed() && trayOverflowWindow.isVisible()) {
            trayOverflowWindow.focus();
            trayOverflowWindow.webContents.send('tray:refresh');
          }
        }
      });
    }
    const menu = Menu.buildFromTemplate(tpl);
    trayOverflowMenuOpen = true;
    menu.popup({
      window: win || undefined,
      callback: () => {
        setTimeout(() => {
          trayOverflowMenuOpen = false;
          if (win && !win.isDestroyed() && win.isVisible() && !win.isFocused()) {
            closeTrayOverflowSmooth();
          }
        }, 60);
      }
    });
    return true;
  });

  ipcMain.handle('spotlight:toggle', () => {
    toggleSpotlight();
    return true;
  });

  ipcMain.handle('spotlight:close', () => {
    closeSpotlightSmooth();
    return true;
  });

  ipcMain.handle('spotlight:open-url', async (_e, url) => {
    const str = String(url || '').trim();
    if (!/^https?:\/\//i.test(str)) return false;
    await shell.openExternal(str);
    return true;
  });

  ipcMain.handle('spotlight:copy', (_e, text) => {
    clipboard.writeText(String(text ?? ''));
    return true;
  });

  ipcMain.handle('studio:open', (_e, tab) => {
    createStudioWindow(tab || 'dashboard');
    return true;
  });

  ipcMain.handle('window:control', (e, action) => {
    const win = BrowserWindow.fromWebContents(e.sender);
    if (!win || win.isDestroyed()) return;
    if (action === 'minimize') win.minimize();
    else if (action === 'maximize') {
      if (win.isMaximized()) win.unmaximize();
      else win.maximize();
    } else if (action === 'close') {
      // Never quit the app on window close — always minimize Studio to System Tray
      win.hide();
    }
  });

  ipcMain.handle('app:kill', () => {
    killDeskPulseApp();
    return true;
  });

  ipcMain.handle('system:toggle-deskpulse-mode', async (_e, active) => {
    return setDeskPulseMode(active);
  });

  ipcMain.handle('system:backup-desktop', async () => {
    const id = `bk-${Date.now()}`;
    const label = `Desktop-Backup ${new Date().toLocaleTimeString('de-DE', { hour: '2-digit', minute: '2-digit' })}`;
    const iconsFile = path.join(getBackupsDir(), `${id}.icons.json`);
    const cfgFile = path.join(getBackupsDir(), `${id}.json`);
    fs.mkdirSync(getBackupsDir(), { recursive: true });
    const ok = await backupDesktopLayout(iconsFile);
    const snapshot = {
      settings: store.state.settings,
      fences: store.state.fences,
      dockItems: store.state.dockItems
    };
    fs.writeFileSync(cfgFile, JSON.stringify(snapshot, null, 2), 'utf-8');
    const entry = {
      id,
      name: label,
      createdAt: new Date().toLocaleString('de-DE'),
      fenceCount: store.state.fences.length,
      dockCount: store.state.dockItems.length,
      themeId: store.state.settings.themeId,
      iconsFile,
      cfgFile
    };
    const list = readBackupsIndex();
    list.unshift(entry);
    writeBackupsIndex(list);
    store.updateSettings({ lastDesktopBackup: entry.createdAt });
    broadcastState();
    return { ok, stamp: entry.createdAt };
  });

  ipcMain.handle('system:restore-desktop', async () => {
    const ok = await restoreDesktopLayout(getOriginalWindowsLayoutPath());
    return { ok };
  });

  ipcMain.handle('backups:set-original', (_e, backupId) => {
    const list = readBackupsIndex();
    const target = list.find((b) => b.id === backupId);
    if (!target || (!target.iconsFile && !target.regFile)) {
      return { ok: false };
    }
    store.updateSettings({ originalWindowsBackupId: target.id });
    broadcastState();
    return { ok: true, id: target.id, name: target.name };
  });

  ipcMain.handle('backups:list', () => readBackupsIndex());

  ipcMain.handle('backups:create', async (_e, name) => {
    const id = `bk-${Date.now()}`;
    const label = (name || '').trim() || `Desktop-Backup ${new Date().toLocaleTimeString('de-DE', { hour: '2-digit', minute: '2-digit' })}`;
    const iconsFile = path.join(getBackupsDir(), `${id}.icons.json`);
    const cfgFile = path.join(getBackupsDir(), `${id}.json`);
    fs.mkdirSync(getBackupsDir(), { recursive: true });

    await backupDesktopLayout(iconsFile);
    const snapshot = {
      settings: store.state.settings,
      fences: store.state.fences,
      dockItems: store.state.dockItems
    };
    fs.writeFileSync(cfgFile, JSON.stringify(snapshot, null, 2), 'utf-8');

    const entry = {
      id,
      name: label,
      createdAt: new Date().toLocaleString('de-DE'),
      fenceCount: store.state.fences.length,
      dockCount: store.state.dockItems.length,
      themeId: store.state.settings.themeId,
      iconsFile,
      cfgFile
    };
    const list = readBackupsIndex();
    list.unshift(entry);
    writeBackupsIndex(list);
    store.updateSettings({ lastDesktopBackup: entry.createdAt });
    broadcastState();
    return entry;
  });

  ipcMain.handle('backups:restore', async (_e, backupId) => {
    const list = readBackupsIndex();
    const entry = list.find((b) => b.id === backupId);
    if (!entry) return { ok: false };

    let toUnhide = [];
    if (entry.cfgFile && fs.existsSync(entry.cfgFile)) {
      try {
        const snap = JSON.parse(fs.readFileSync(entry.cfgFile, 'utf-8').replace(/^\uFEFF/, ''));
        const prevBackupStamp = store.state.settings.lastDesktopBackup;
        const prevOriginalBackupId = store.state.settings.originalWindowsBackupId;
        const prevLaunch = store.state.settings.launchAtStartup;
        const prevStartTray = store.state.settings.startInTray;
        const prevCtx = store.state.settings.desktopContextMenu;
        const prevDirect = store.state.settings.directContextMenu;
        if (snap.settings) {
          store.state.settings = {
            ...store.state.settings,
            ...snap.settings,
            lastDesktopBackup: prevBackupStamp || snap.settings.lastDesktopBackup,
            originalWindowsBackupId: prevOriginalBackupId || snap.settings.originalWindowsBackupId || null,
            launchAtStartup: prevLaunch,
            startInTray: prevStartTray,
            desktopContextMenu: prevCtx,
            directContextMenu: prevDirect,
            fencesVisible: true,
            deskPulseActive: true
          };
        }
        if (Array.isArray(snap.fences) && snap.fences.length > 0) {
          const prevPaths = collectFencedDesktopPaths();
          store.state.fences = snap.fences;
          const nextSet = new Set(collectFencedDesktopPaths().map((p) => p.toLowerCase()));
          toUnhide = prevPaths.filter((p) => !nextSet.has(p.toLowerCase()));
        }
        if (Array.isArray(snap.dockItems) && snap.dockItems.length > 0 && (!store.state.dockItems || store.state.dockItems.length === 0)) {
          store.state.dockItems = snap.dockItems;
        }
        store.save();
      } catch {
        return { ok: false };
      }
    }

    // Unhide removed fenced items FIRST and let Explorer repopulate SysListView32 BEFORE restoring icon coordinates!
    await setDesktopIconsVisible(true);
    desktopIconsCurrentlyHidden = false;
    if (toUnhide.length) {
      await setFilesSuperHidden(toUnhide, false);
      await new Promise((r) => setTimeout(r, 650));
    }

    let layoutOk = true;
    const layoutFile = entry.iconsFile || entry.regFile;
    if (layoutFile && fs.existsSync(layoutFile)) {
      layoutOk = await restoreDesktopLayout(layoutFile);
    }

    lastSuperHiddenSig = '';
    syncFenceWindows();
    syncWidgetWindows();
    registerShortcuts();
    await syncDockWindow();
    await syncDesktopCleanState();
    broadcastState();
    return { ok: layoutOk, name: entry.name };
  });

  ipcMain.handle('backups:delete', async (_e, backupId) => {
    const list = readBackupsIndex();
    if (store.state.settings.originalWindowsBackupId === backupId && list.length <= 1) {
      return list;
    }
    const target = list.find((b) => b.id === backupId);
    const next = list.filter((b) => b.id !== backupId);
    const defaultBackup = path.resolve(getDesktopBackupPath()).toLowerCase();
    const stillUsed = new Set(
      next.flatMap((b) => [b.iconsFile, b.regFile, b.cfgFile]).filter(Boolean).map((p) => path.resolve(p).toLowerCase())
    );
    const safeUnlink = (f) => {
      if (!f) return;
      const resolved = path.resolve(f).toLowerCase();
      if (resolved === defaultBackup || stillUsed.has(resolved)) return;
      try { if (fs.existsSync(f)) fs.unlinkSync(f); } catch {}
    };
    if (target) {
      safeUnlink(target.iconsFile);
      safeUnlink(target.regFile);
      safeUnlink(target.cfgFile);
    }
    writeBackupsIndex(next);
    if (store.state.settings.originalWindowsBackupId === backupId) {
      const nextOrig = resolveOriginalWindowsBackup();
      store.updateSettings({ originalWindowsBackupId: nextOrig ? nextOrig.id : null });
      broadcastState();
    }
    return next;
  });

  ipcMain.handle('system:open-path', async (_e, targetPath) => {
    if (!targetPath) return '';
    if (/^shell:appsfolder\\/i.test(String(targetPath))) {
      require('child_process').execFile('explorer.exe', [targetPath], { windowsHide: true }, () => {});
      return '';
    }
    return shell.openPath(targetPath);
  });

  ipcMain.handle('system:show-in-folder', (_e, targetPath) => {
    if (!targetPath) return false;
    shell.showItemInFolder(targetPath);
    return true;
  });

  ipcMain.handle('system:get-icon', async (_e, filePath) => {
    return getFileIconDataUrl(filePath);
  });

  ipcMain.handle('system:stats', async () => getSystemStats());

  ipcMain.handle('system:pro-telemetry', async () => getProTelemetry());

  ipcMain.handle('system:net-ping', async () => getNetPingStats());

  ipcMain.handle('clipboard:list', () => clipboardHistory);
  ipcMain.handle('clipboard:copy', (_e, textOrId) => {
    const found = clipboardHistory.find((i) => i.id === textOrId);
    const text = found ? found.text : String(textOrId || '');
    if (!text) return false;
    lastClipboardText = text;
    clipboard.writeText(text);
    return true;
  });
  ipcMain.handle('clipboard:pin', (_e, id) => {
    const item = clipboardHistory.find((i) => i.id === id);
    if (!item) return clipboardHistory;
    item.pinned = !item.pinned;
    sortAndTrimClipboardHistory();
    broadcastClipboardHistory();
    return clipboardHistory;
  });
  ipcMain.handle('clipboard:delete', (_e, id) => {
    clipboardHistory = clipboardHistory.filter((i) => i.id !== id);
    broadcastClipboardHistory();
    return clipboardHistory;
  });
  ipcMain.handle('clipboard:clear', () => {
    const hasUnpinned = clipboardHistory.some((i) => !i.pinned);
    clipboardHistory = hasUnpinned ? clipboardHistory.filter((i) => i.pinned) : [];
    try { lastClipboardText = clipboard.readText() || ''; } catch {}
    broadcastClipboardHistory();
    return clipboardHistory;
  });

  ipcMain.handle('system:disk-stats', async (_e, force) => getDiskStats(!!force));

  ipcMain.handle('system:media-info', async () => {
    if (mediaWatcherProc) return lastMediaInfo;
    const info = await getMediaInfo();
    lastMediaInfo = info;
    return info;
  });

  ipcMain.handle('system:tray-apps', async () => getTrayApps());

  ipcMain.handle('system:tray-status', async () => getTrayStatus());

  ipcMain.handle('system:running-apps', async () => {
    const reqId = String(++appBarReqSeq);
    const res = await sendAppBarRpc(`LIST ${reqId}`, reqId, 1200);
    if (res && Array.isArray(res.items)) {
      return res.items;
    }
    return getRunningApps();
  });

  ipcMain.handle('system:focus-window', async (_e, hwnd) => {
    const n = Number(hwnd);
    if (!n) return { ok: false, action: 'dead' };
    const seqAtCall = windowPickerCaptureSeq;
    const reqId = String(++appBarReqSeq);
    let result = await sendAppBarRpc(`FOCUS ${reqId} ${n}`, reqId, 1200);
    if (!result) {
      await focusAppWindow(n);
      result = { ok: true, action: 'focused' };
    }
    scheduleHideWindowPicker(true, seqAtCall);
    return result;
  });

  ipcMain.handle('system:toggle-window', async (_e, hwnd) => {
    const n = Number(hwnd);
    if (!n) return { ok: false, action: 'dead' };
    const seqAtCall = windowPickerCaptureSeq;
    const reqId = String(++appBarReqSeq);
    let result = await sendAppBarRpc(`TOGGLE ${reqId} ${n}`, reqId, 1200);
    if (!result) {
      await focusAppWindow(n);
      result = { ok: true, action: 'focused' };
    }
    scheduleHideWindowPicker(true, seqAtCall);
    return result;
  });

  ipcMain.handle('system:close-window', async (_e, hwnd) => {
    const n = Number(hwnd);
    if (!n) return false;
    if (appBarHostProc && !appBarHostProc.killed && appBarHostProc.stdin && appBarHostProc.stdin.writable) {
      try {
        appBarHostProc.stdin.write(`CLOSE ${n}\n`);
        return true;
      } catch {}
    }
    return closeAppWindow(n);
  });

  ipcMain.handle('window-picker:show', (_e, payload) => {
    showWindowPicker(payload);
    return true;
  });

  ipcMain.handle('window-picker:hide', (_e, immediate) => {
    scheduleHideWindowPicker(!!immediate);
    return true;
  });

  ipcMain.handle('window-picker:hover', (_e, hovered) => {
    windowPickerHovered = !!hovered;
    if (hovered) {
      if (windowPickerHideTimer) { clearTimeout(windowPickerHideTimer); windowPickerHideTimer = null; }
      if (windowPickerFadeTimer) { clearTimeout(windowPickerFadeTimer); windowPickerFadeTimer = null; }
      if (windowPickerClosing && windowPickerWindow && !windowPickerWindow.isDestroyed()) {
        windowPickerClosing = false;
        windowPickerWindow.webContents.send('panel:open');
      }
    } else {
      scheduleHideWindowPicker(false);
    }
    return true;
  });

  ipcMain.handle('system:get-volume', async () => getMasterVolume());

  ipcMain.handle('system:set-volume', async (_e, percent) => setMasterVolume(percent));

  ipcMain.handle('system:audio-state', async () => getAudioState());

  ipcMain.handle('system:toggle-mute', async () => toggleMasterMute());

  ipcMain.handle('system:get-brightness', async () => getBrightness());

  ipcMain.handle('system:set-brightness', async (_e, percent) => setBrightness(percent));

  ipcMain.handle('system:media-key', async (_e, action) => {
    await sendMediaKey(action);
    return true;
  });

  ipcMain.handle('system:action', async (_e, action) => {
    if (action === 'restart-pc' || action === 'shutdown-pc' || action === 'signout-pc') {
      restoreWindowsTaskbarOnExit();
    }
    await runSystemAction(action);
    return true;
  });
}

app.on('second-instance', (_event, commandLine) => {
  if (!store) return;
  if (Array.isArray(commandLine) && commandLine.includes('--autostart') && store.state.settings.startInTray) return;
  const handled = handleCliAction(commandLine);
  if (!handled) {
    createStudioWindow('dashboard');
  }
});

if (gotTheLock) app.whenReady().then(async () => {
  store = new ConfigStore();
  await ensureDefaultOriginalWindowsBackup();
  modulesMgr = createModulesManager({
    app,
    BrowserWindow,
    ipcMain,
    dialog,
    screen,
    shell,
    clipboard,
    nativeImage,
    desktopCapturer,
    store,
    getEnrichedState,
    broadcastState,
    syncFenceWindows,
    syncWidgetWindows,
    syncDesktopCleanState,
    getWinHwndNumber,
    sendAppBarRpc,
    nextAppBarReqId: () => String(++appBarReqSeq),
    pinWallpaperToDesktop,
    unpinWallpaperFromDesktop,
    getLastMediaInfo: () => lastMediaInfo,
    getProTelemetry,
    getAudioState,
    toggleMasterMute,
    getRunningApps,
    focusAppWindow,
    closeAppWindow,
    getLastClipboardText: () => lastClipboardText,
    setLastClipboardText: (t) => { lastClipboardText = String(t || ''); },
    pushClipboardHistoryItem: (text) => {
      const idx = clipboardHistory.findIndex((i) => i.text === text);
      if (idx !== -1) clipboardHistory[idx].ts = Date.now();
      else clipboardHistory.unshift({ id: `clip-${Date.now()}-${Math.floor(Math.random() * 1000)}`, text, pinned: false, ts: Date.now() });
      sortAndTrimClipboardHistory();
      broadcastClipboardHistory();
    },
    getCloseFadeDelayMs,
    hidePanelImmediate,
    resolveHelperScript,
    sendToAllUiWindows,
    describePath,
    scanDesktopItems,
    getRecentFiles,
    sendMediaKey,
    setMasterVolume,
    runSystemAction,
    toggleCleanDesktop: async () => {
      const next = !store.state.settings.fencesVisible;
      store.updateSettings({ fencesVisible: next });
      syncFenceWindows();
      syncWidgetWindows();
      await syncDesktopCleanState();
      broadcastState();
    },
    createFenceNearCursor,
    openStudio: (tab) => createStudioWindow(tab || 'dashboard'),
    getFileIconDataUrl
  });
  setupIpc();
  modulesMgr.setupModuleIpc();
  createTray();
  syncLoginItem();
  registerShortcuts();
  if (!fs.existsSync(getDesktopBackupPath())) {
    await createDesktopSnapshot();
  }
  await syncDesktopContextMenu(false);
  syncFenceWindows();
  syncWidgetWindows();
  await syncDesktopCleanState();
  await syncDockWindow();
  // Ensure native Windows window animations match DeskPulse's animWindowOpen setting
  if (store.state.settings.animWindowOpen !== false && store.state.settings.animationStyle !== 'off') {
    setWindowsMinAnimate(true).catch(() => {});
  }
  // Prewarm Start Menu UWP + Win32 app catalog in background
  scanStartMenuAppsAsync().then((apps) => {
    if (apps && apps.length) {
      cachedStartMenuApps = apps;
      cachedStartMenuAppsTs = Date.now();
    }
  }).catch(() => {});

  if (store.state.settings.deskPulseActive) {
    prewarmStartMenu();
    prewarmControlCenter();
    prewarmTrayOverflow();
    prewarmSpotlight();
    ensureWindowPicker();
    ensureDragPreviewWindow();
    startDesktopDragHook();
    startMediaWatcher();
    startClipboardWatcher();
    modulesMgr.syncAllModules(false).catch(() => {});
  }

  const isAutostartLaunch = process.argv.includes('--autostart');
  const handledCli = handleCliAction(process.argv);
  if (!handledCli && !(isAutostartLaunch && store.state.settings.startInTray)) {
    createStudioWindow('dashboard');
  }

  const triggerDisplayRestore = (delayMs = 700) => {
    isDisplayTransitioning = true;
    if (displayTransitionTimer) clearTimeout(displayTransitionTimer);
    displayTransitionTimer = setTimeout(() => {
      displayTransitionTimer = null;
      lastWorkAreaSig = null;
      syncDockWindow();
      syncFenceWindows();
      syncWidgetWindows();
      if (modulesMgr) modulesMgr.syncWallpaperWindows(true).catch(() => {});
      if (startMenuWindow && !startMenuWindow.isDestroyed()) setBoundsIfChanged(startMenuWindow, computeStartMenuBounds());
      if (controlCenterWindow && !controlCenterWindow.isDestroyed()) setBoundsIfChanged(controlCenterWindow, computeControlCenterBounds());
      setTimeout(() => { isDisplayTransitioning = false; }, 500);
    }, delayMs);
  };

  screen.on('display-metrics-changed', (_e, _display, changedMetrics) => {
    if (Array.isArray(changedMetrics) && changedMetrics.length > 0 && changedMetrics.every((m) => m === 'workArea')) {
      return;
    }
    triggerDisplayRestore(400);
  });
  screen.on('display-added', () => triggerDisplayRestore(800));
  screen.on('display-removed', () => { isDisplayTransitioning = true; triggerDisplayRestore(800); });
  powerMonitor.on('lock-screen', () => { isDisplayTransitioning = true; if (modulesMgr) modulesMgr.setWallpaperPaused(true); });
  powerMonitor.on('suspend', () => { isDisplayTransitioning = true; if (modulesMgr) modulesMgr.setWallpaperPaused(true); });
  powerMonitor.on('unlock-screen', () => { if (modulesMgr) modulesMgr.setWallpaperPaused(fullscreenActive || !!(store && store.state.settings.gamingMode)); triggerDisplayRestore(900); });
  powerMonitor.on('resume', () => { if (modulesMgr) modulesMgr.setWallpaperPaused(fullscreenActive || !!(store && store.state.settings.gamingMode)); triggerDisplayRestore(900); });
  // Lightweight 4s Dock watchdog (pure JS, zero subprocesses) so taskbar never stays hidden after game exits
  if (!dockHealthTimer) {
    dockHealthTimer = setInterval(() => {
      if (isQuitting || isDisplayTransitioning || fullscreenActive || !store) return;
      if (!store.state.settings.deskPulseActive || !store.state.settings.dockEnabled) return;
      if (!dockWindow || dockWindow.isDestroyed()) {
        syncDockWindow().catch(() => {});
      } else if (!dockWindow.isVisible()) {
        restoreDockAfterFullscreen();
      }
    }, 4000);
  }

  powerMonitor.on('shutdown', () => {
    explicitKillRequested = true;
    isQuitting = true;
    restoreWindowsTaskbarOnExit();
  });
});

app.on('before-quit', (e) => {
  if (!explicitKillRequested) {
    e.preventDefault();
    if (studioWindow && !studioWindow.isDestroyed() && studioWindow.isVisible()) {
      studioWindow.hide();
    }
    return;
  }
  isQuitting = true;
  if (dockHealthTimer) { clearInterval(dockHealthTimer); dockHealthTimer = null; }
  if (modulesMgr) modulesMgr.stopAllModulesSync();
  stopFullscreenMonitor();
  stopMediaWatcher();
  stopClipboardWatcher();
  stopDesktopDragHook();
  restoreWindowsTaskbarOnExit();
});

app.on('will-quit', () => {
  globalShortcut.unregisterAll();
  if (modulesMgr) modulesMgr.stopAllModulesSync();
  stopFullscreenMonitor();
  stopMediaWatcher();
  stopClipboardWatcher();
  stopDesktopDragHook();
  restoreWindowsTaskbarOnExit();
});

process.on('SIGINT', () => {
  if (modulesMgr) modulesMgr.stopAllModulesSync();
  stopFullscreenMonitor();
  stopMediaWatcher();
  stopClipboardWatcher();
  stopDesktopDragHook();
  restoreWindowsTaskbarOnExit();
  process.exit(0);
});

process.on('SIGTERM', () => {
  if (modulesMgr) modulesMgr.stopAllModulesSync();
  stopFullscreenMonitor();
  stopMediaWatcher();
  stopClipboardWatcher();
  stopDesktopDragHook();
  restoreWindowsTaskbarOnExit();
  process.exit(0);
});

app.on('window-all-closed', (e) => {
  if (!isQuitting) {
    e.preventDefault();
  }
});
