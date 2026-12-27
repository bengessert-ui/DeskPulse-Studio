const fs = require('fs');
const os = require('os');
const path = require('path');
const { spawn, execFile } = require('child_process');
const { PhoneSyncServer } = require('./phone-sync');
const { NEURAL_VOICES, synthesizeSpeech } = require('./tts-engine');
const {
  WALLPAPER_CATEGORIES,
  getWallpaperCatalog,
  getWallpaperById,
  browseOnlineWallpapers,
  importCustomWallpaper,
  deleteCustomWallpaper,
  downloadOnlineWallpaper,
  clearWallpaperCache
} = require('./wallpaper-catalog');
const {
  extractWallpaperAccent,
  getWindowsWallpaperPath,
  evaluateAutoTheme
} = require('./auto-theme');
const {
  askAssistant,
  askAssistantWithAudio,
  testAiConnection,
  classifyDesktopItems,
  getContextSuggestions
} = require('./ai-engine');
const {
  RULE_PRESETS,
  FolderPortalManager,
  DesktopRulesWatcher,
  getPortalFolderPresets,
  resolvePortalPath,
  scanPortalItems,
  evaluateFenceRules
} = require('./folder-portal');
const {
  SNAP_LAYOUTS,
  computeZoneRects,
  snapWindowToRect
} = require('./snap-zones');
const {
  discoverCaptureFolders,
  scanMediaCaptures,
  copyImageToClipboard,
  clearThumbnailCache,
  ScreenshotHubWatcher
} = require('./screenshot-hub');
const {
  checkForUpdates,
  downloadAndLaunchInstaller
} = require('./updater');

function createModulesManager(ctx) {
  const {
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
    nextAppBarReqId,
    pinWallpaperToDesktop,
    unpinWallpaperFromDesktop,
    getLastMediaInfo,
    getProTelemetry,
    getAudioState,
    toggleMasterMute,
    getRunningApps,
    focusAppWindow,
    closeAppWindow,
    getLastClipboardText,
    setLastClipboardText,
    pushClipboardHistoryItem,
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
    toggleCleanDesktop,
    createFenceNearCursor,
    openStudio,
    getFileIconDataUrl
  } = ctx;

  // Live module state
  let phoneSyncServer = null;
  const wallpaperWindows = new Map(); // displayId -> BrowserWindow
  let wallpaperPaused = false;
  let audioMeterProc = null;
  let remoteInputProc = null;
  let sleepTimerHandle = null;
  let sleepTimerEndsAt = null;
  let voiceProc = null;
  let autoThemeTimer = null;
  let folderPortalManager = null;
  let desktopRulesWatcher = null;
  let screenshotHubWatcher = null;
  let shelfWindow = null;
  let shelfIsOpen = false;
  let shelfOpenSeq = 0;
  let aiAssistWindow = null;
  let aiAssistIsOpen = false;
  let aiAssistOpenSeq = 0;
  let wallpaperSlideshowTimer = null;
  const autoSortUndoStack = [];
  let snapOverlayWindow = null;
  let snapOverlayOpen = false;
  let activeSnapTarget = null;
  let audioMixerInFlight = null;

  function parseCustomScreenshotDirs() {
    const raw = String((store.state.settings && store.state.settings.screenshotCustomDirs) || '');
    return raw
      .split(/[;\r\n]+/)
      .map((s) => s.trim())
      .filter((s) => s && fs.existsSync(s));
  }

  // =========================================================================
  // 1. SMARTPHONE-SYNC (Local LAN + QR)
  // =========================================================================
  function getPhoneSyncDropDir() {
    const s = store.state.settings || {};
    if (s.phoneSyncDropTarget === 'downloads') {
      return app.getPath('downloads');
    }
    return app.getPath('desktop');
  }

  function ensurePhoneSyncInstance() {
    if (phoneSyncServer) return phoneSyncServer;
    const s = store.state.settings || {};
    phoneSyncServer = new PhoneSyncServer({
      port: Number(s.phoneSyncPort) || 47821,
      pairToken: s.phoneSyncToken || undefined,
      dropFolder: getPhoneSyncDropDir(),
      features: {
        clipboardSync: s.phoneSyncClipboard !== false,
        fileDrop: s.phoneSyncFileDrop !== false,
        remoteControl: s.phoneSyncRemoteControl !== false,
        notifications: s.phoneSyncNotifications !== false
      },
      onClipboardFromPhone: (text) => {
        if (!text) return;
        try {
          setLastClipboardText(text);
          clipboard.writeText(text);
          if (typeof pushClipboardHistoryItem === 'function') {
            pushClipboardHistoryItem(text);
          }
        } catch {}
      },
      onFileFromPhone: (info) => {
        const receivedPath = info && (info.savedPath || info.filePath);
        if (!receivedPath) return;
        const settings = store.state.settings || {};
        if (settings.phoneSyncDropTarget === 'fence') {
          let targetFence = (store.state.fences || []).find(
            (f) => !f.portalPath && /phone|handy|smartphone|drop/i.test(f.title || '')
          );
          if (!targetFence) {
            targetFence = store.addFence({
              title: 'Smartphone-Drop',
              x: 420,
              y: 60,
              width: 320,
              height: 260
            });
          }
          const desc = describePath(receivedPath);
          if (desc) {
            store.addItemsToFence(targetFence.id, [desc]);
            syncFenceWindows();
            syncDesktopCleanState().catch(() => {});
            broadcastState();
          }
        }
      },
      onMediaAction: (action) => {
        if (action === 'mute' && typeof toggleMasterMute === 'function') {
          toggleMasterMute().catch(() => {});
        } else if (action) {
          sendMediaKey(action).catch(() => {});
        }
      },
      onVolumeChange: (val) => {
        if (typeof val === 'number') setMasterVolume(val).catch(() => {});
      },
      onQuickAction: (action) => {
        if (action === 'lock') runSystemAction('lock').catch(() => {});
        else if (action === 'clean-desktop') toggleCleanDesktop().catch(() => {});
        else if (action === 'screenshot') runSystemAction('screenshot').catch(() => {});
      },
      onGetTelemetry: async () => {
        const s = store.state.settings || {};
        const [tel, audio] = await Promise.all([
          typeof getProTelemetry === 'function' ? getProTelemetry().catch(() => null) : Promise.resolve(null),
          typeof getAudioState === 'function' ? getAudioState().catch(() => null) : Promise.resolve(null)
        ]);
        if (audio && typeof audio.volume === 'number' && phoneSyncServer) {
          phoneSyncServer.volume = Math.max(0, Math.min(100, Math.round(audio.volume)));
        }
        return {
          telemetry: tel || {},
          media: typeof getLastMediaInfo === 'function' ? (getLastMediaInfo() || {}) : {},
          audio: audio || { volume: phoneSyncServer ? phoneSyncServer.volume : 50, muted: false },
          states: {
            fencesVisible: s.fencesVisible !== false,
            gamingMode: !!s.gamingMode,
            liveWallpaperEnabled: !!s.liveWallpaperEnabled,
            audioVisualizerEnabled: !!s.audioVisualizerEnabled,
            sleepTimerEndsAt: sleepTimerEndsAt || null
          }
        };
      },
      onGetAudioMixer: async () => {
        return runAudioMixerPs(['-Mode', 'all']);
      },
      onSetAudioDevice: async (deviceId) => {
        if (!deviceId) return { ok: false };
        return runAudioMixerPs(['-Mode', 'set-device', '-DeviceId', String(deviceId)]);
      },
      onSetAppVolume: async (pid, percent) => {
        const p = Math.max(0, Math.min(100, Math.round(Number(percent) || 0)));
        return runAudioMixerPs(['-Mode', 'set-app-volume', '-ProcessId', String(Number(pid) || 0), '-Volume', String(p)]);
      },
      onSetAppMute: async (pid, muted) => {
        return runAudioMixerPs(['-Mode', 'set-app-mute', '-ProcessId', String(Number(pid) || 0), '-Muted', muted ? '1' : '0']);
      },
      onGetAppsAndWindows: async () => {
        const pinned = (store.state.dockItems || []).map((it) => ({
          id: it.id,
          name: it.name || path.basename(it.path || '', path.extname(it.path || '')),
          path: it.path || ''
        }));
        let windows = [];
        try {
          if (typeof getRunningApps === 'function') {
            const running = await getRunningApps();
            if (Array.isArray(running)) {
              for (const appItem of running) {
                const winList = Array.isArray(appItem.windows) && appItem.windows.length
                  ? appItem.windows
                  : (appItem.hwnd ? [{ hwnd: appItem.hwnd, title: appItem.title || appItem.name }] : []);
                for (const w of winList) {
                  if (!w.hwnd) continue;
                  windows.push({
                    hwnd: Number(w.hwnd),
                    name: appItem.name || w.title || 'Fenster',
                    title: w.title || appItem.name || 'Fenster'
                  });
                }
              }
            }
          }
        } catch {}
        return { pinned, windows: windows.slice(0, 35) };
      },
      onLaunchApp: async (targetPath) => {
        if (!targetPath) return { ok: false };
        try {
          const err = await shell.openPath(String(targetPath));
          return { ok: !err, error: err || '' };
        } catch (e) {
          return { ok: false, error: e.message };
        }
      },
      onFocusWindow: async (hwnd) => {
        const h = Number(hwnd) || 0;
        if (!h) return { ok: false };
        const reqId = nextAppBarReqId();
        const rpc = await sendAppBarRpc(`FOCUS ${reqId} ${h}`, reqId, 1200);
        if (rpc && rpc.ok) return { ok: true };
        if (typeof focusAppWindow === 'function') {
          await focusAppWindow(h).catch(() => {});
          return { ok: true };
        }
        return { ok: false };
      },
      onCloseWindow: async (hwnd) => {
        const h = Number(hwnd) || 0;
        if (!h) return { ok: false };
        if (typeof closeAppWindow === 'function') {
          await closeAppWindow(h).catch(() => {});
          return { ok: true };
        }
        return { ok: false };
      },
      onGetMonitors: () => {
        return {
          monitors: getSortedDisplays().map((d) => {
            const phys = screen.dipToScreenRect(null, d.bounds);
            return {
              id: String(d.id),
              index: d.index,
              label: d.label,
              posLabel: d.posLabel,
              isPrimary: d.isPrimary,
              width: d.bounds.width,
              height: d.bounds.height,
              physWidth: Math.round(phys.width),
              physHeight: Math.round(phys.height),
              scaleFactor: d.scaleFactor || 1
            };
          })
        };
      },
      onMouseInput: (payload) => {
        const p = payload || {};
        const resolveDisplay = (dispId) => {
          const sorted = getSortedDisplays();
          if (dispId) {
            const match = sorted.find((d) => String(d.id) === String(dispId) || String(d.index) === String(dispId));
            if (match) return match;
          }
          return sorted.find((d) => d.isPrimary) || sorted[0] || screen.getPrimaryDisplay();
        };
        const toAbs = (xr, yr, dispId) => {
          const target = resolveDisplay(dispId);
          const phys = screen.dipToScreenRect(null, target.bounds);
          return {
            ax: Math.round(phys.x + Math.max(0, Math.min(1, Number(xr) || 0)) * phys.width),
            ay: Math.round(phys.y + Math.max(0, Math.min(1, Number(yr) || 0)) * phys.height)
          };
        };
        if (p.action === 'move') {
          const dx = Math.max(-400, Math.min(400, Math.round(Number(p.dx) || 0)));
          const dy = Math.max(-400, Math.min(400, Math.round(Number(p.dy) || 0)));
          if (dx !== 0 || dy !== 0) sendRemoteInputLine(`MOVE ${dx} ${dy}`);
        } else if (p.action === 'click') {
          const btn = ['left', 'right', 'middle', 'double'].includes(p.button) ? p.button : 'left';
          sendRemoteInputLine(`CLICK ${btn}`);
        } else if (p.action === 'down' || p.action === 'up') {
          const btn = ['left', 'right', 'middle'].includes(p.button) ? p.button : 'left';
          sendRemoteInputLine(`${p.action === 'down' ? 'MOUSEDOWN' : 'MOUSEUP'} ${btn}`);
        } else if (p.action === 'abs-click') {
          const { ax, ay } = toAbs(p.xRatio, p.yRatio, p.displayId);
          const btn = ['left', 'right', 'middle', 'double'].includes(p.button) ? p.button : 'left';
          sendRemoteInputLine(`ABSCLICK ${ax} ${ay} ${btn}`);
        } else if (p.action === 'abs-move') {
          const { ax, ay } = toAbs(p.xRatio, p.yRatio, p.displayId);
          sendRemoteInputLine(`ABSMOVE ${ax} ${ay}`);
        } else if (p.action === 'abs-down' || p.action === 'abs-up') {
          const { ax, ay } = toAbs(p.xRatio, p.yRatio, p.displayId);
          const btn = ['left', 'right', 'middle'].includes(p.button) ? p.button : 'left';
          sendRemoteInputLine(`${p.action === 'abs-down' ? 'ABSDOWN' : 'ABSUP'} ${ax} ${ay} ${btn}`);
        } else if (p.action === 'abs-scroll') {
          const { ax, ay } = toAbs(p.xRatio, p.yRatio, p.displayId);
          const delta = Math.max(-1200, Math.min(1200, Math.round(Number(p.delta) || 0)));
          if (delta !== 0) sendRemoteInputLine(`ABSSCROLL ${ax} ${ay} ${delta}`);
        } else if (p.action === 'scroll') {
          const delta = Math.max(-1200, Math.min(1200, Math.round(Number(p.delta) || 0)));
          if (delta !== 0) sendRemoteInputLine(`SCROLL ${delta}`);
        } else if (p.action === 'hscroll') {
          const delta = Math.max(-1200, Math.min(1200, Math.round(Number(p.delta) || 0)));
          if (delta !== 0) sendRemoteInputLine(`HSCROLL ${delta}`);
        }
      },
      onKeyboardInput: (payload) => {
        const p = payload || {};
        if (typeof p.text === 'string' && p.text.length > 0) {
          const b64 = Buffer.from(p.text.slice(0, 400), 'utf8').toString('base64');
          sendRemoteInputLine(`TEXTB64 ${b64}`);
        } else if (typeof p.key === 'string' && p.key.trim()) {
          const safeKey = p.key.trim().toLowerCase().replace(/[^a-z0-9+._-]/g, '');
          if (safeKey) sendRemoteInputLine(`KEY ${safeKey}`);
        }
      },
      onScreenPreview: async (opts = {}) => {
        if (!desktopCapturer) return null;
        try {
          const sorted = getSortedDisplays();
          const dispId = opts && opts.displayId ? String(opts.displayId) : '';
          const target = (dispId && sorted.find((d) => String(d.id) === dispId || String(d.index) === dispId))
            || sorted.find((d) => d.isPrimary)
            || sorted[0]
            || screen.getPrimaryDisplay();
          const width = Math.max(640, Math.min(1920, Math.round(Number(opts && opts.width) || 960)));
          const quality = Math.max(35, Math.min(90, Math.round(Number(opts && opts.quality) || 65)));
          const aspect = (target && target.bounds && target.bounds.width > 0)
            ? (target.bounds.height / target.bounds.width)
            : (9 / 16);
          const height = Math.max(360, Math.min(1440, Math.round(width * aspect)));
          const sources = await desktopCapturer.getSources({
            types: ['screen'],
            thumbnailSize: { width, height }
          });
          if (!sources || !sources.length) return null;
          const targetId = String(target.id);
          const src = sources.find((s) => String(s.display_id) === targetId)
            || sources[Math.max(0, (target.index || 1) - 1)]
            || sources[0];
          if (!src || !src.thumbnail || src.thumbnail.isEmpty()) return null;
          return src.thumbnail.toJPEG(quality);
        } catch {
          return null;
        }
      },
      onFsRoots: () => {
        const quickDefs = [
          { id: 'desktop', label: 'Desktop', icon: '🖥️', key: 'desktop' },
          { id: 'downloads', label: 'Downloads', icon: '⬇️', key: 'downloads' },
          { id: 'documents', label: 'Dokumente', icon: '📄', key: 'documents' },
          { id: 'pictures', label: 'Bilder', icon: '🖼️', key: 'pictures' },
          { id: 'videos', label: 'Videos', icon: '🎬', key: 'videos' },
          { id: 'music', label: 'Musik', icon: '🎵', key: 'music' },
          { id: 'home', label: 'Benutzer', icon: '🏠', key: 'home' }
        ];
        const quick = [];
        for (const q of quickDefs) {
          try {
            const p = app.getPath(q.key);
            if (p && fs.existsSync(p)) quick.push({ id: q.id, label: q.label, icon: q.icon, path: p });
          } catch {}
        }
        const drives = [];
        for (let c = 65; c <= 90; c++) {
          const letter = String.fromCharCode(c);
          const rootPath = `${letter}:\\`;
          try {
            if (!fs.existsSync(rootPath)) continue;
            let freeGb = 0;
            let totalGb = 0;
            let usedPercent = 0;
            if (typeof fs.statfsSync === 'function') {
              const st = fs.statfsSync(rootPath);
              const bsize = Number(st.bsize || 4096);
              const total = Number(st.blocks || 0) * bsize;
              const free = Number(st.bavail || st.bfree || 0) * bsize;
              totalGb = Math.round((total / (1024 ** 3)) * 10) / 10;
              freeGb = Math.round((free / (1024 ** 3)) * 10) / 10;
              usedPercent = total > 0 ? Math.round(((total - free) / total) * 100) : 0;
            }
            drives.push({ drive: `${letter}:`, path: rootPath, freeGb, totalGb, usedPercent });
          } catch {}
        }
        return { quick, drives };
      },
      onFsList: async (dirPath, opts = {}) => {
        const resolved = path.resolve(String(dirPath || app.getPath('home')));
        const stat = fs.statSync(resolved);
        if (!stat.isDirectory()) throw new Error('Kein Ordner.');
        const showHidden = Boolean(opts && opts.showHidden);
        const q = String((opts && opts.q) || '').trim().toLowerCase();
        const sortBy = String((opts && opts.sort) || 'name').toLowerCase();

        const categorize = (isDir, ext) => {
          if (isDir) return 'folder';
          if (['.png', '.jpg', '.jpeg', '.gif', '.webp', '.bmp', '.svg'].includes(ext)) return 'image';
          if (['.mp4', '.mkv', '.webm', '.mov', '.avi'].includes(ext)) return 'video';
          if (['.mp3', '.wav', '.flac', '.ogg', '.m4a'].includes(ext)) return 'audio';
          if (ext === '.pdf') return 'pdf';
          if (['.doc', '.docx', '.xls', '.xlsx', '.ppt', '.pptx', '.txt', '.md', '.rtf'].includes(ext)) return 'doc';
          if (['.zip', '.7z', '.rar', '.tar', '.gz'].includes(ext)) return 'archive';
          if (['.js', '.ts', '.py', '.json', '.html', '.css', '.ps1', '.java', '.cpp', '.c', '.cs'].includes(ext)) return 'code';
          if (['.exe', '.msi', '.lnk', '.bat', '.cmd', '.apk'].includes(ext)) return 'app';
          return 'file';
        };

        const dirents = await fs.promises.readdir(resolved, { withFileTypes: true });
        const entries = [];
        for (const d of dirents) {
          const name = d.name;
          if (!showHidden && (name.startsWith('.') || name.startsWith('$') || name === 'System Volume Information' || name === 'desktop.ini' || name === 'Thumbs.db')) {
            continue;
          }
          if (q && !name.toLowerCase().includes(q)) continue;
          const full = path.join(resolved, name);
          let isDir = d.isDirectory();
          let size = 0;
          let mtimeMs = 0;
          try {
            const st = fs.statSync(full);
            isDir = st.isDirectory();
            size = isDir ? 0 : st.size;
            mtimeMs = st.mtimeMs || 0;
          } catch {
            continue;
          }
          const ext = isDir ? '' : path.extname(name).toLowerCase();
          entries.push({ name, path: full, isDir, size, mtimeMs, ext, category: categorize(isDir, ext) });
        }

        entries.sort((a, b) => {
          if (a.isDir !== b.isDir) return a.isDir ? -1 : 1;
          if (sortBy === 'date') return (b.mtimeMs || 0) - (a.mtimeMs || 0);
          if (sortBy === 'size') return (b.size || 0) - (a.size || 0);
          return a.name.localeCompare(b.name, 'de', { sensitivity: 'base' });
        });

        const parsed = path.parse(resolved);
        const parentPath = parsed.root && parsed.root.toLowerCase() === resolved.toLowerCase() ? null : path.dirname(resolved);
        const breadcrumbs = [];
        if (parsed.root) {
          breadcrumbs.push({ name: parsed.root.replace(/\\$/, ''), path: parsed.root });
          const rest = resolved.slice(parsed.root.length).split(/[\\/]+/).filter(Boolean);
          let acc = parsed.root;
          for (const seg of rest) {
            acc = path.join(acc, seg);
            breadcrumbs.push({ name: seg, path: acc });
          }
        }
        const totalCount = entries.length;
        return {
          path: resolved,
          parentPath,
          breadcrumbs,
          totalCount,
          truncated: totalCount > 450,
          items: entries.slice(0, 450)
        };
      },
      onFsResolveFile: (filePath) => {
        const resolved = path.resolve(String(filePath || ''));
        if (!fs.existsSync(resolved)) return { ok: false, error: 'Datei nicht gefunden.' };
        const st = fs.statSync(resolved);
        if (!st.isFile()) return { ok: false, error: 'Nur reguläre Dateien können geladen werden.' };
        return { ok: true, filePath: resolved, name: path.basename(resolved), size: st.size };
      },
      onFsOpenOnPc: async (filePath, opts = {}) => {
        const resolved = path.resolve(String(filePath || ''));
        if (!fs.existsSync(resolved)) return { ok: false, error: 'Pfad nicht gefunden.' };
        if (opts && opts.reveal) {
          shell.showItemInFolder(resolved);
          return { ok: true };
        }
        const err = await shell.openPath(resolved);
        return { ok: !err, error: err || '' };
      },
      onGetTasks: async (opts = {}) => {
        const sortBy = String((opts && opts.sort) || 'cpu').toLowerCase();
        const limit = Math.max(10, Math.min(120, Number(opts && opts.limit) || 50));
        const q = String((opts && opts.q) || '').trim().toLowerCase();
        const cpuCores = Math.max(1, os.cpus().length || 4);
        const totalMemMb = Math.round(os.totalmem() / (1024 * 1024));
        const usedMemMb = Math.round((os.totalmem() - os.freemem()) / (1024 * 1024));
        const protectedSet = new Set(['system', 'idle', 'registry', 'smss', 'csrss', 'wininit', 'services', 'lsass', 'winlogon', 'dwm', 'svchost', 'memory compression', 'fontdrvhost']);
        if (!global.__dpPrevProcCpu) global.__dpPrevProcCpu = new Map();
        const prevMap = global.__dpPrevProcCpu;

        const psCmd = "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8; Get-Process | ForEach-Object { [PSCustomObject]@{ pid=$_.Id; name=$_.ProcessName; ram=[math]::Round($_.WorkingSet64/1MB,1); cpu=if($null -ne $_.CPU){[math]::Round($_.CPU,3)}else{0}; hwnd=[int64]$_.MainWindowHandle; title=$_.MainWindowTitle } } | ConvertTo-Json -Compress";
        const rawList = await new Promise((resolve) => {
          execFile('powershell.exe', ['-NoProfile', '-NonInteractive', '-WindowStyle', 'Hidden', '-Command', psCmd], { windowsHide: true, timeout: 7000, maxBuffer: 6 * 1024 * 1024 }, (err, stdout) => {
            if (err || !stdout) return resolve([]);
            try {
              const parsed = JSON.parse(String(stdout).trim());
              resolve(Array.isArray(parsed) ? parsed : [parsed]);
            } catch {
              resolve([]);
            }
          });
        });

        const now = Date.now();
        const nextMap = new Map();
        const procs = [];
        for (const p of rawList) {
          const pid = Number(p.pid) || 0;
          const name = String(p.name || '');
          const title = String(p.title || '');
          const ramMb = Number(p.ram) || 0;
          const cpuSec = Number(p.cpu) || 0;
          const hwnd = Number(p.hwnd) || 0;
          let cpuPercent = 0;
          const prev = prevMap.get(pid);
          if (prev && now > prev.ts && cpuSec >= prev.cpuSec) {
            const dtSec = (now - prev.ts) / 1000;
            cpuPercent = Math.round(Math.max(0, Math.min(100, ((cpuSec - prev.cpuSec) / (dtSec * cpuCores)) * 100)) * 10) / 10;
          }
          nextMap.set(pid, { cpuSec, ts: now });
          if (q && !name.toLowerCase().includes(q) && !title.toLowerCase().includes(q)) continue;
          const isProtected = pid <= 4 || pid === process.pid || protectedSet.has(name.toLowerCase());
          procs.push({ pid, name, title, hwnd, ramMb, cpuPercent, hasWindow: hwnd > 0, isProtected });
        }
        global.__dpPrevProcCpu = nextMap;

        procs.sort((a, b) => {
          if (sortBy === 'ram') return (b.ramMb - a.ramMb) || (b.cpuPercent - a.cpuPercent);
          if (sortBy === 'name') return a.name.localeCompare(b.name, 'de', { sensitivity: 'base' });
          return (b.cpuPercent - a.cpuPercent) || (b.ramMb - a.ramMb);
        });
        return { cpuCores, totalMemMb, usedMemMb, processes: procs.slice(0, limit) };
      },
      onKillTask: async (pid, opts = {}) => {
        const n = Math.round(Number(pid) || 0);
        if (n <= 4 || n === process.pid) return { ok: false, error: 'Systemprozess geschützt.' };
        const args = ['/PID', String(n), '/T'];
        if (opts && opts.force !== false) args.push('/F');
        return new Promise((resolve) => {
          execFile('taskkill.exe', args, { windowsHide: true, timeout: 6000 }, (err) => {
            if (!err) return resolve({ ok: true });
            try { process.kill(n); resolve({ ok: true }); } catch (e) { resolve({ ok: false, error: e.message || err.message }); }
          });
        });
      },
      onFocusTask: async ({ pid, hwnd } = {}) => {
        const h = Number(hwnd) || 0;
        if (h > 0) {
          const reqId = nextAppBarReqId();
          const rpc = await sendAppBarRpc(`FOCUS ${reqId} ${h}`, reqId, 1200);
          if (rpc && rpc.ok) return { ok: true };
          if (typeof focusAppWindow === 'function') {
            await focusAppWindow(h).catch(() => {});
            return { ok: true };
          }
        }
        const n = Math.round(Number(pid) || 0);
        if (n > 4) {
          sendRemoteInputLine(`FOCUSPID ${n}`);
          return { ok: true };
        }
        return { ok: false };
      },
      onOpenUrl: async (url) => {
        const clean = String(url || '').trim().slice(0, 2048);
        if (!/^https?:\/\//i.test(clean)) return { ok: false, error: 'Nur http/https URLs erlaubt.' };
        await shell.openExternal(clean);
        return { ok: true };
      },
      onPowerAction: async (action) => {
        if (action === 'lock') return runSystemAction('lock').catch(() => {});
        if (action === 'sleep') return runSystemAction('sleep').catch(() => {});
        if (action === 'restart') return runSystemAction('restart').catch(() => {});
        if (action === 'shutdown') return runSystemAction('shutdown').catch(() => {});
      },
      onSleepTimer: (minutes) => {
        if (sleepTimerHandle) {
          clearTimeout(sleepTimerHandle);
          sleepTimerHandle = null;
        }
        const mins = Number(minutes) || 0;
        if (mins <= 0) {
          sleepTimerEndsAt = null;
          return { active: false, endsAt: null };
        }
        const clamped = Math.max(1, Math.min(480, Math.round(mins)));
        sleepTimerEndsAt = Date.now() + clamped * 60 * 1000;
        sleepTimerHandle = setTimeout(() => {
          sleepTimerHandle = null;
          sleepTimerEndsAt = null;
          runSystemAction('shutdown').catch(() => {});
        }, clamped * 60 * 1000);
        return { active: true, minutes: clamped, endsAt: sleepTimerEndsAt };
      },
      onDeskPulseToggle: async (key) => {
        const s = store.state.settings || {};
        if (key === 'clean') {
          await toggleCleanDesktop().catch(() => {});
          return { key, active: store.state.settings.fencesVisible !== false };
        }
        if (key === 'gaming') {
          const next = !s.gamingMode;
          store.updateSettings({ gamingMode: next });
          broadcastState();
          return { key, active: next };
        }
        if (key === 'wallpaper') {
          const next = !s.liveWallpaperEnabled;
          store.updateSettings({ liveWallpaperEnabled: next });
          await syncWallpaperWindows(false);
          broadcastState();
          return { key, active: next };
        }
        if (key === 'visualizer') {
          const next = !s.audioVisualizerEnabled;
          store.updateSettings({ audioVisualizerEnabled: next, liveWallpaperEnabled: next ? true : s.liveWallpaperEnabled });
          await syncWallpaperWindows(false);
          broadcastState();
          return { key, active: next };
        }
        if (key === 'snap') {
          await openSnapOverlay().catch(() => {});
          return { key, active: true };
        }
        if (key === 'shelf') {
          toggleShelf();
          return { key, active: shelfIsOpen };
        }
        if (key === 'screenshot') {
          await runSystemAction('screenshot').catch(() => {});
          return { key, active: true };
        }
        return { key, active: false };
      },
      onAiAsk: async (prompt, opts = {}) => {
        return runUnifiedAiPrompt(prompt, { includeScreen: Boolean(opts && opts.includeScreen) });
      },
      onGetThemesAndWallpapers: () => {
        const userDataDir = app.getPath('userData');
        const themes = Object.values((store.state && store.state.themes) || getEnrichedState().themes || {}).map((t) => ({
          id: t.id,
          name: t.name,
          accentColor: t.accentColor
        }));
        const history = getMergedWallpaperHistory(userDataDir).slice(0, 14).map((w) => ({
          id: w.id,
          name: w.name,
          source: w.source || w.category || 'Live'
        }));
        return {
          activeThemeId: store.state.settings.themeId,
          activeWallpaperId: store.state.settings.liveWallpaperId,
          themes,
          wallpapers: history
        };
      },
      onApplyThemeOrWallpaper: async (payload = {}) => {
        if (payload.themeId) {
          store.applyTheme(payload.themeId);
          broadcastState();
          return { ok: true, themeId: payload.themeId };
        }
        if (payload.wallpaperId) {
          const userDataDir = app.getPath('userData');
          const item = getWallpaperById(userDataDir, payload.wallpaperId);
          if (item) {
            const selected = parseSelectedMonitorIds();
            const perMap = parsePerMonitorWallpaperMap();
            const perIdx = parsePerIndexWallpaperMap();
            const displays = getSortedDisplays();
            for (const d of displays) {
              if (selected.includes(d.id)) {
                perMap[d.id] = item.id;
                perIdx[String(d.index - 1)] = item.id;
              }
            }
            store.updateSettings({
              liveWallpaperEnabled: true,
              liveWallpaperId: item.id,
              liveWallpaperPerMonitorMap: JSON.stringify(perMap),
              liveWallpaperPerIndexMap: JSON.stringify(perIdx)
            });
            store.recordWallpaperHistory(item, 'Alle');
            await syncWallpaperWindows(false);
            broadcastState();
            return { ok: true, wallpaperId: item.id };
          }
        }
        return { ok: false };
      },
      onStatusChange: (status) => {
        sendToAllUiWindows('phone-sync:status-changed', status);
      }
    });
    if (!s.phoneSyncToken && phoneSyncServer.pairToken) {
      store.updateSettings({ phoneSyncToken: phoneSyncServer.pairToken });
    }
    return phoneSyncServer;
  }

  function stopRemoteInputProc() {
    if (remoteInputProc) {
      try {
        if (remoteInputProc.stdin && remoteInputProc.stdin.writable) {
          remoteInputProc.stdin.write('EXIT\n');
          remoteInputProc.stdin.end();
        }
      } catch {}
      try { remoteInputProc.kill(); } catch {}
      remoteInputProc = null;
    }
  }

  function sendRemoteInputLine(line) {
    if (!line) return;
    if (!remoteInputProc || remoteInputProc.killed || !remoteInputProc.stdin || !remoteInputProc.stdin.writable) {
      const scriptPath = resolveHelperScript('remote-input.ps1');
      remoteInputProc = spawn(
        'powershell.exe',
        ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', scriptPath, '-ParentPid', String(process.pid)],
        { windowsHide: true, stdio: ['pipe', 'ignore', 'ignore'] }
      );
      remoteInputProc.on('exit', () => { remoteInputProc = null; });
    }
    try {
      remoteInputProc.stdin.write(line + '\n');
    } catch {}
  }

  async function syncPhoneSync() {
    const s = store.state.settings || {};
    const wantRun = !!(s.deskPulseActive && s.phoneSyncEnabled);
    if (!wantRun) {
      stopRemoteInputProc();
      if (phoneSyncServer && phoneSyncServer.running) {
        await phoneSyncServer.stop().catch(() => {});
      }
      return;
    }
    const srv = ensurePhoneSyncInstance();
    const cfg = {
      port: Number(s.phoneSyncPort) || 47821,
      pairToken: s.phoneSyncToken || srv.pairToken,
      dropFolder: getPhoneSyncDropDir(),
      features: {
        clipboardSync: s.phoneSyncClipboard !== false,
        fileDrop: s.phoneSyncFileDrop !== false,
        remoteControl: s.phoneSyncRemoteControl !== false,
        notifications: s.phoneSyncNotifications !== false
      }
    };
    try {
      if (!srv.running) {
        const st = await srv.start(cfg);
        if (st && st.token && st.token !== s.phoneSyncToken) {
          store.updateSettings({ phoneSyncToken: st.token });
        }
        const curClip = getLastClipboardText();
        if (curClip) srv.pushPcClipboard(curClip);
        sendToAllUiWindows('phone-sync:status-changed', st);
      } else {
        const st = srv.updateConfig(cfg);
        sendToAllUiWindows('phone-sync:status-changed', st);
      }
    } catch (err) {
      console.error('PhoneSync start error:', err.message);
    }
  }

  function onPcClipboardChanged(text) {
    if (phoneSyncServer && phoneSyncServer.running && store.state.settings.phoneSyncClipboard !== false) {
      try {
        phoneSyncServer.pushPcClipboard(text);
      } catch {}
    }
  }

  // =========================================================================
  // 3. LIVE-WALLPAPER (PER-MONITOR) & REAL COREAUDIO VISUALIZER
  // =========================================================================
  function getSortedDisplays() {
    const primary = screen.getPrimaryDisplay();
    const all = screen.getAllDisplays().slice().sort((a, b) => (a.bounds.x - b.bounds.x) || (a.bounds.y - b.bounds.y));
    return all.map((d, idx) => {
      const isPrimary = d.id === primary.id;
      let posLabel = isPrimary ? 'Hauptmonitor' : (d.bounds.x < primary.bounds.x ? 'Links' : (d.bounds.x > primary.bounds.x ? 'Rechts' : `Monitor ${idx + 1}`));
      return {
        id: String(d.id),
        index: idx + 1,
        isPrimary,
        label: `Monitor ${idx + 1} (${posLabel})`,
        posLabel,
        width: d.bounds.width,
        height: d.bounds.height,
        bounds: d.bounds,
        scaleFactor: d.scaleFactor || 1,
        display: d
      };
    });
  }

  function parseSelectedMonitorIds() {
    const s = store.state.settings || {};
    const raw = String(s.liveWallpaperSelectedMonitors || '').trim();
    const displays = getSortedDisplays();
    if (raw) {
      const ids = raw.split(',').map((x) => x.trim()).filter(Boolean);
      const valid = ids.filter((id) => displays.some((d) => d.id === id));
      if (valid.length) return valid;
    }
    if (s.liveWallpaperMonitor === 'all') {
      return displays.map((d) => d.id);
    }
    const prim = displays.find((d) => d.isPrimary) || displays[0];
    return prim ? [prim.id] : [];
  }

  function parsePerMonitorWallpaperMap() {
    const raw = String((store.state.settings && store.state.settings.liveWallpaperPerMonitorMap) || '').trim();
    if (!raw) return {};
    try {
      const parsed = JSON.parse(raw);
      return (parsed && typeof parsed === 'object') ? parsed : {};
    } catch {
      return {};
    }
  }

  function parsePerIndexWallpaperMap() {
    const raw = String((store.state.settings && store.state.settings.liveWallpaperPerIndexMap) || '').trim();
    if (!raw) return {};
    try {
      const parsed = JSON.parse(raw);
      return (parsed && typeof parsed === 'object') ? parsed : {};
    } catch {
      return {};
    }
  }

  function getWallpaperIdForDisplay(dispId, dispIndex0 = null) {
    const map = parsePerMonitorWallpaperMap();
    const idxMap = parsePerIndexWallpaperMap();
    const s = store.state.settings || {};
    if (dispId && map[String(dispId)]) return map[String(dispId)];
    if (dispIndex0 !== null && idxMap[String(dispIndex0)]) return idxMap[String(dispIndex0)];
    return s.liveWallpaperId || 'online-cyberpunk-tokyo-rain';
  }

  function getMergedWallpaperHistory(userDataDir) {
    const saved = Array.isArray(store.state.wallpaperHistory) ? store.state.wallpaperHistory : [];
    const catalog = getWallpaperCatalog(userDataDir);
    const catalogById = new Map(catalog.map((c) => [c.id, c]));
    const merged = [];
    const seen = new Set();

    for (const h of saved) {
      if (!h || !h.id || seen.has(h.id)) continue;
      seen.add(h.id);
      const live = catalogById.get(h.id);
      merged.push(live ? { ...h, ...live, usedAt: h.usedAt || Date.now(), monitorLabel: h.monitorLabel || '' } : h);
    }
    // Also include all previously downloaded online/custom wallpapers so user's past picks appear immediately!
    for (const item of catalog) {
      if (!item || !item.id || seen.has(item.id)) continue;
      if ((item.type === 'online-video' || item.type === 'online-image') && item.cached) {
        seen.add(item.id);
        merged.push({ ...item, usedAt: item.savedAt || Date.now() });
      } else if (item.type === 'custom-video' || item.type === 'custom-image') {
        seen.add(item.id);
        merged.push({ ...item, usedAt: item.addedAt ? Date.parse(item.addedAt) || Date.now() : Date.now() });
      }
    }
    return merged;
  }

  function buildWallpaperPayload(dispId = null, dispIndex0 = null) {
    const s = store.state.settings || {};
    const userDataDir = app.getPath('userData');
    const wpId = dispId ? getWallpaperIdForDisplay(dispId, dispIndex0) : (s.liveWallpaperId || 'online-cyberpunk-tokyo-rain');
    const item = getWallpaperById(userDataDir, wpId) || getWallpaperById(userDataDir, 'shader-aurora-borealis');
    const dimVal = typeof s.liveWallpaperDim === 'number' ? s.liveWallpaperDim : 0.08;
    return {
      id: item ? item.id : 'shader-aurora-borealis',
      type: item ? item.type : 'shader',
      shaderId: item && item.shaderId ? item.shaderId : (item && item.fallbackShaderId ? item.fallbackShaderId : 'aurora-borealis'),
      fallbackShaderId: item && item.fallbackShaderId ? item.fallbackShaderId : 'aurora-borealis',
      filePath: item && item.filePath ? item.filePath : '',
      videoUrl: item && item.filePath ? item.filePath : (item && item.videoUrl ? item.videoUrl : ''),
      imageUrl: item && item.filePath ? item.filePath : (item && item.imageUrl ? item.imageUrl : ''),
      accentColor: s.accentColor || '#38bdf8',
      dim: dimVal,
      dimOpacity: dimVal,
      visualizerEnabled: !!s.audioVisualizerEnabled,
      visualizerStyle: s.audioVisualizerStyle || 'bars',
      visualizerPosition: s.audioVisualizerPosition || 'bottom',
      visualizerHeight: typeof s.audioVisualizerHeight === 'number' ? s.audioVisualizerHeight : 220,
      visualizerOpacity: typeof s.audioVisualizerOpacity === 'number' ? s.audioVisualizerOpacity : 0.9,
      visualizerSensitivity: typeof s.audioVisualizerSensitivity === 'number' ? s.audioVisualizerSensitivity : 1.35,
      visualizerColorMode: s.audioVisualizerColorMode || 'accent',
      visualizerCustomColor: s.audioVisualizerCustomColor || '#38bdf8',
      visualizerSmoothing: typeof s.audioVisualizerSmoothing === 'number' ? s.audioVisualizerSmoothing : 0.55,
      visualizerBarCount: typeof s.audioVisualizerBarCount === 'number' ? s.audioVisualizerBarCount : 64,
      visualizerGlow: typeof s.audioVisualizerGlow === 'number' ? s.audioVisualizerGlow : 16,
      visualizerMirror: !!s.audioVisualizerMirror,
      paused: wallpaperPaused,
      mediaState: getLastMediaInfo()
    };
  }

  let audioMeterLastTickAt = 0;
  let audioMeterBackoffMs = 1000;
  let audioMeterRestartTimer = null;
  let audioMeterWatchdogTimer = null;

  function stopAudioMeter() {
    if (audioMeterRestartTimer) {
      clearTimeout(audioMeterRestartTimer);
      audioMeterRestartTimer = null;
    }
    if (audioMeterWatchdogTimer) {
      clearInterval(audioMeterWatchdogTimer);
      audioMeterWatchdogTimer = null;
    }
    if (audioMeterProc) {
      const p = audioMeterProc;
      audioMeterProc = null;
      try { p.kill(); } catch {}
    }
  }

  function isAudioMeterWanted() {
    const s = store.state.settings || {};
    return !!(s.deskPulseActive && s.liveWallpaperEnabled && s.audioVisualizerEnabled && !wallpaperPaused && wallpaperWindows.size > 0);
  }

  function syncAudioMeter() {
    if (!isAudioMeterWanted()) {
      stopAudioMeter();
      return;
    }
    if (audioMeterProc && !audioMeterProc.killed) return;
    if (audioMeterRestartTimer) {
      clearTimeout(audioMeterRestartTimer);
      audioMeterRestartTimer = null;
    }

    const scriptPath = resolveHelperScript('audio-meter.ps1');
    const proc = spawn(
      'powershell.exe',
      ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', scriptPath, '-ParentPid', String(process.pid), '-IntervalMs', '33'],
      { windowsHide: true, stdio: ['ignore', 'pipe', 'ignore'] }
    );
    audioMeterProc = proc;
    audioMeterLastTickAt = Date.now();
    let buf = '';

    proc.stdout.on('data', (chunk) => {
      if (audioMeterProc !== proc) return;
      buf += chunk.toString('utf8');
      if (buf.length > 65536) buf = buf.slice(-16384);
      const lines = buf.split(/\r?\n/);
      buf = lines.pop() || '';
      const latest = lines.filter((l) => l.trim().startsWith('{')).pop();
      if (!latest) return;
      try {
        const lvl = JSON.parse(latest.trim());
        audioMeterLastTickAt = Date.now();
        audioMeterBackoffMs = 1000;
        for (const win of wallpaperWindows.values()) {
          if (win && !win.isDestroyed()) {
            win.webContents.send('wallpaper:audio-level', lvl);
          }
        }
      } catch {}
    });

    proc.on('exit', () => {
      if (audioMeterProc === proc) {
        audioMeterProc = null;
        if (isAudioMeterWanted() && !audioMeterRestartTimer) {
          const delay = audioMeterBackoffMs;
          audioMeterBackoffMs = Math.min(10000, Math.round(audioMeterBackoffMs * 1.8));
          audioMeterRestartTimer = setTimeout(() => {
            audioMeterRestartTimer = null;
            syncAudioMeter();
          }, delay);
        }
      }
    });

    if (!audioMeterWatchdogTimer) {
      audioMeterWatchdogTimer = setInterval(() => {
        if (!isAudioMeterWanted()) {
          stopAudioMeter();
          return;
        }
        if (audioMeterProc && Date.now() - audioMeterLastTickAt > 6000) {
          const stale = audioMeterProc;
          audioMeterProc = null;
          try { stale.kill(); } catch {}
          syncAudioMeter();
        }
      }, 3000);
    }
  }

  async function pinWallpaperWin(win, display) {
    if (!win || win.isDestroyed() || !display) return;
    const hwnd = getWinHwndNumber(win);
    if (!hwnd) return;
    const phys = screen.dipToScreenRect(null, display.bounds);
    const reqId = nextAppBarReqId();
    const res = await sendAppBarRpc(
      `PINWALL ${reqId} ${hwnd} ${Math.round(phys.x)} ${Math.round(phys.y)} ${Math.round(phys.width)} ${Math.round(phys.height)}`,
      reqId,
      2000
    );
    if (!res || !res.ok) {
      await pinWallpaperToDesktop(win, phys).catch(() => {});
    }
  }

  async function destroyAllWallpapers() {
    stopAudioMeter();
    for (const [dispId, win] of wallpaperWindows.entries()) {
      wallpaperWindows.delete(dispId);
      if (win && !win.isDestroyed()) {
        const hwnd = getWinHwndNumber(win);
        if (hwnd) {
          const reqId = nextAppBarReqId();
          const res = await sendAppBarRpc(`UNPINWALL ${reqId} ${hwnd}`, reqId, 1200);
          if (!res) {
            await unpinWallpaperFromDesktop(win).catch(() => {});
          }
        }
        try { win.destroy(); } catch {}
      }
    }
  }

  async function syncWallpaperWindows(forceRepin = false) {
    const s = store.state.settings || {};
    const wantActive = !!(s.deskPulseActive && s.liveWallpaperEnabled);
    if (!wantActive) {
      await destroyAllWallpapers();
      return;
    }

    const selectedIds = new Set(parseSelectedMonitorIds());
    const displays = getSortedDisplays().filter((d) => selectedIds.has(d.id));
    const activeIds = new Set(displays.map((d) => d.id));

    for (const [dispId, win] of wallpaperWindows.entries()) {
      if (!activeIds.has(dispId)) {
        wallpaperWindows.delete(dispId);
        if (win && !win.isDestroyed()) {
          const hwnd = getWinHwndNumber(win);
          if (hwnd) {
            const reqId = nextAppBarReqId();
            await sendAppBarRpc(`UNPINWALL ${reqId} ${hwnd}`, reqId, 1000);
          }
          try { win.destroy(); } catch {}
        }
      }
    }

    for (const dispInfo of displays) {
      const disp = dispInfo.display;
      const dispKey = dispInfo.id;
      const dispIdx0 = dispInfo.index - 1;
      const payload = buildWallpaperPayload(dispKey, dispIdx0);
      let win = wallpaperWindows.get(dispKey);
      if (!win || win.isDestroyed()) {
        win = new BrowserWindow({
          x: disp.bounds.x,
          y: disp.bounds.y,
          width: disp.bounds.width,
          height: disp.bounds.height,
          frame: false,
          transparent: false,
          backgroundColor: '#050811',
          skipTaskbar: true,
          focusable: false,
          resizable: true,
          enableLargerThanScreen: true,
          movable: false,
          minimizable: false,
          maximizable: false,
          fullscreenable: false,
          hasShadow: false,
          show: false,
          paintWhenInitiallyHidden: true,
          webPreferences: {
            preload: path.join(__dirname, 'preload.js'),
            contextIsolation: true,
            nodeIntegration: false,
            backgroundThrottling: false
          }
        });
        win.setIgnoreMouseEvents(true);
        wallpaperWindows.set(dispKey, win);

        win.webContents.once('did-finish-load', async () => {
          if (win.isDestroyed()) return;
          win.showInactive();
          await pinWallpaperWin(win, disp);
          if (!win.isDestroyed()) {
            win.webContents.send('wallpaper:config', buildWallpaperPayload(dispKey, dispIdx0));
          }
          // Re-send config cleanly after SetParent compositor settle so video & visualizer always start!
          setTimeout(() => {
            if (!win.isDestroyed()) {
              win.webContents.send('wallpaper:config', buildWallpaperPayload(dispKey, dispIdx0));
            }
          }, 480);
          syncAudioMeter();
        });

        win.on('closed', () => {
          if (wallpaperWindows.get(dispKey) === win) wallpaperWindows.delete(dispKey);
          syncAudioMeter();
        });

        win.loadFile(path.join(__dirname, '..', 'public', 'wallpaper.html'));
      } else {
        if (forceRepin) {
          await pinWallpaperWin(win, disp);
        }
        if (!win.isDestroyed()) {
          win.webContents.send('wallpaper:config', payload);
        }
      }
    }
    syncAudioMeter();
  }

  function setWallpaperPaused(paused) {
    const s = store.state.settings || {};
    const next = !!(paused && (s.liveWallpaperPauseFullscreen !== false || s.gamingMode));
    if (wallpaperPaused === next) return;
    wallpaperPaused = next;
    for (const win of wallpaperWindows.values()) {
      if (win && !win.isDestroyed()) {
        win.webContents.send('wallpaper:pause', wallpaperPaused);
      }
    }
    syncAudioMeter();
  }

  function broadcastMediaToWallpapers(info) {
    for (const win of wallpaperWindows.values()) {
      if (win && !win.isDestroyed()) {
        win.webContents.send('media:changed', info);
      }
    }
  }

  function syncWallpaperSlideshow() {
    if (wallpaperSlideshowTimer) {
      clearInterval(wallpaperSlideshowTimer);
      wallpaperSlideshowTimer = null;
    }
    const s = store.state.settings || {};
    const mins = Number(s.liveWallpaperSlideshowMin) || 0;
    if (!s.deskPulseActive || !s.liveWallpaperEnabled || mins <= 0) return;
    wallpaperSlideshowTimer = setInterval(async () => {
      if (wallpaperPaused) return;
      const curS = store.state.settings || {};
      if (!curS.deskPulseActive || !curS.liveWallpaperEnabled) return;
      const pool = getWallpaperCatalog(app.getPath('userData')).filter(
        (w) => w.cached || w.type === 'shader' || w.type === 'custom-video' || w.type === 'custom-image'
      );
      if (pool.length < 2) return;
      const curIdx = pool.findIndex((w) => w.id === curS.liveWallpaperId);
      const nextItem = pool[(curIdx + 1) % pool.length];
      if (!nextItem) return;
      const perMap = parsePerMonitorWallpaperMap();
      const perIdx = parsePerIndexWallpaperMap();
      const displays = getSortedDisplays();
      const selSet = new Set(parseSelectedMonitorIds());
      for (const d of displays) {
        if (selSet.has(d.id)) {
          perMap[d.id] = nextItem.id;
          perIdx[String(d.index - 1)] = nextItem.id;
        }
      }
      store.updateSettings({
        liveWallpaperId: nextItem.id,
        liveWallpaperPerMonitorMap: JSON.stringify(perMap),
        liveWallpaperPerIndexMap: JSON.stringify(perIdx)
      });
      await syncWallpaperWindows(false);
      if (store.state.settings.autoThemeWallpaperSync) runAutoThemeEvaluation(true);
      broadcastState();
    }, Math.max(1, mins) * 60 * 1000);
  }

  // =========================================================================
  // 4. DYNAMISCHE AUTO-THEMES (Tag/Nacht & Wallpaper-Farb-Sync)
  // =========================================================================
  function resolveCurrentWallpaperAccent() {
    const s = store.state.settings || {};
    if (s.liveWallpaperEnabled && s.liveWallpaperId) {
      const wp = getWallpaperById(app.getPath('userData'), s.liveWallpaperId);
      if (wp) {
        if (wp.type === 'custom-image' && wp.filePath && fs.existsSync(wp.filePath)) {
          const extracted = extractWallpaperAccent(wp.filePath);
          if (extracted) return extracted;
        }
        if (wp.accentHint) return wp.accentHint;
      }
    }
    const winWall = getWindowsWallpaperPath();
    if (winWall) {
      return extractWallpaperAccent(winWall);
    }
    return null;
  }

  function runAutoThemeEvaluation(forceWallpaperExtract = false) {
    const s = store.state.settings || {};
    if (!s.deskPulseActive) return { changed: false };
    const wantSync = forceWallpaperExtract || !!s.autoThemeWallpaperSync;
    const wantSchedule = !!s.autoThemeScheduleEnabled;
    if (!wantSync && !wantSchedule) return { changed: false };

    const wallpaperAccent = wantSync ? resolveCurrentWallpaperAccent() : null;
    const evalResult = evaluateAutoTheme({
      settings: {
        ...s,
        dayStartHour: Number(s.autoThemeDayHour ?? 7),
        nightStartHour: Number(s.autoThemeNightHour ?? 19),
        dayThemeId: s.autoThemeDayThemeId || 'nordic-light',
        nightThemeId: s.autoThemeNightThemeId || 'obsidian-oled',
        wallpaperAccentSyncEnabled: wantSync,
        autoThemeScheduleEnabled: wantSchedule
      },
      wallpaperAccent
    });

    if (evalResult && evalResult.changed) {
      if (wantSchedule && evalResult.themeId && evalResult.themeId !== s.themeId) {
        store.applyTheme(evalResult.themeId);
      }
      if (wantSync && evalResult.accentColor && evalResult.accentColor !== store.state.settings.accentColor) {
        store.updateSettings({ accentColor: evalResult.accentColor });
      }
      broadcastState();
      // Keep live wallpaper accent synced per monitor without clobbering individual monitor wallpapers
      if (s.liveWallpaperEnabled) {
        const displays = getSortedDisplays();
        for (const [dispKey, win] of wallpaperWindows.entries()) {
          if (win && !win.isDestroyed()) {
            const dispObj = displays.find((d) => d.id === dispKey);
            const idx0 = dispObj ? (dispObj.index - 1) : null;
            win.webContents.send('wallpaper:config', buildWallpaperPayload(dispKey, idx0));
          }
        }
      }
      return { ...evalResult, wallpaperAccent };
    }
    return { ...evalResult, wallpaperAccent };
  }

  function syncAutoThemeTimer() {
    const s = store.state.settings || {};
    const wantTimer = !!(s.deskPulseActive && (s.autoThemeWallpaperSync || s.autoThemeScheduleEnabled));
    if (!wantTimer) {
      if (autoThemeTimer) {
        clearInterval(autoThemeTimer);
        autoThemeTimer = null;
      }
      return;
    }
    runAutoThemeEvaluation(false);
    if (!autoThemeTimer) {
      autoThemeTimer = setInterval(() => {
        runAutoThemeEvaluation(false);
      }, 60 * 1000);
    }
  }

  // =========================================================================
  // 5. LIVE-ORDNER-PORTALS & AUTO-SORT-REGELN
  // =========================================================================
  function syncFolderPortalsAndRules() {
    const s = store.state.settings || {};
    if (!folderPortalManager) {
      folderPortalManager = new FolderPortalManager({
        onPortalChanged: (fenceId, items) => {
          const fence = (store.state.fences || []).find((f) => f.id === fenceId);
          if (!fence || !fence.portalPath) return;
          fence.items = items;
          broadcastState();
        }
      });
    }
    folderPortalManager.syncWatchers(
      store.state.fences || [],
      !!(s.deskPulseActive && s.folderPortalsEnabled !== false)
    );

    if (!desktopRulesWatcher) {
      desktopRulesWatcher = new DesktopRulesWatcher({
        getRules: () => store.state.fenceRules || [],
        getFences: () => store.state.fences || [],
        onRuleMatched: (filePath, rule) => {
          if (!rule || !rule.targetFenceId) return;
          const target = (store.state.fences || []).find((f) => f.id === rule.targetFenceId && !f.portalPath);
          if (!target) return;
          const desc = describePath(filePath);
          if (!desc) return;
          store.addItemsToFence(target.id, [desc]);
          syncFenceWindows();
          syncDesktopCleanState().catch(() => {});
          broadcastState();
        }
      });
    }
    desktopRulesWatcher.sync(
      !!(s.deskPulseActive && s.fenceRulesEnabled),
      store.state.fenceRules || [],
      store.state.fences || []
    );
  }

  // =========================================================================
  // 6. PER-APP-LAUTSTÄRKEMIXER & AUDIO-GERÄTE-WECHSLER
  // =========================================================================
  function runAudioMixerPs(extraArgs = []) {
    const scriptPath = resolveHelperScript('audio-mixer.ps1');
    return new Promise((resolve) => {
      execFile(
        'powershell.exe',
        ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', scriptPath, ...extraArgs],
        { windowsHide: true, timeout: 7000, maxBuffer: 4 * 1024 * 1024 },
        (err, stdout) => {
          const raw = String(stdout || '').trim();
          if (raw) {
            try {
              const start = raw.indexOf('{');
              const parsed = JSON.parse(start >= 0 ? raw.slice(start) : raw);
              return resolve(parsed);
            } catch {}
          }
          resolve({ ok: false, error: err ? err.message : 'audio-mixer failed', devices: [], sessions: [] });
        }
      );
    });
  }

  // =========================================================================
  // 7. DYNAMIC SHELF
  // =========================================================================
  function computeShelfBounds() {
    const primary = screen.getPrimaryDisplay();
    const wa = primary.workArea;
    const width = Math.min(780, Math.max(520, wa.width - 120));
    const height = 186;
    const x = Math.round(wa.x + (wa.width - width) / 2);
    const y = wa.y + 10;
    return { x, y, width, height };
  }

  function broadcastShelfState() {
    if (shelfWindow && !shelfWindow.isDestroyed()) {
      shelfWindow.webContents.send('shelf:changed', {
        items: store.state.shelfItems || [],
        pinned: !!store.state.settings.dynamicShelfPinned
      });
    }
  }

  function closeShelfSmooth() {
    if (!shelfWindow || shelfWindow.isDestroyed() || !shelfIsOpen) return;
    shelfIsOpen = false;
    const mySeq = ++shelfOpenSeq;
    const delay = getCloseFadeDelayMs();
    if (delay > 0) {
      shelfWindow.webContents.send('panel:close');
      setTimeout(() => {
        if (shelfOpenSeq === mySeq && !shelfIsOpen && shelfWindow && !shelfWindow.isDestroyed()) {
          shelfWindow.hide();
        }
      }, delay);
    } else {
      shelfWindow.hide();
    }
  }

  function ensureShelfWindow() {
    if (shelfWindow && !shelfWindow.isDestroyed()) return shelfWindow;
    const bounds = computeShelfBounds();
    shelfWindow = new BrowserWindow({
      ...bounds,
      frame: false,
      transparent: true,
      resizable: false,
      movable: false,
      skipTaskbar: true,
      alwaysOnTop: true,
      hasShadow: false,
      show: false,
      webPreferences: {
        preload: path.join(__dirname, 'preload.js'),
        contextIsolation: true,
        nodeIntegration: false,
        backgroundThrottling: false
      }
    });
    shelfWindow.setAlwaysOnTop(true, 'screen-saver');
    shelfWindow.loadFile(path.join(__dirname, '..', 'public', 'shelf.html'));
    shelfWindow.on('blur', () => {
      if (!store.state.settings.dynamicShelfPinned && shelfIsOpen) {
        closeShelfSmooth();
      }
    });
    shelfWindow.on('closed', () => {
      shelfWindow = null;
      shelfIsOpen = false;
    });
    return shelfWindow;
  }

  function toggleShelf(forceOpen = null) {
    if (!store.state.settings.deskPulseActive) return false;
    const win = ensureShelfWindow();
    const shouldOpen = typeof forceOpen === 'boolean' ? forceOpen : !shelfIsOpen;
    if (!shouldOpen) {
      closeShelfSmooth();
      return false;
    }
    const bounds = computeShelfBounds();
    win.setBounds(bounds);
    shelfIsOpen = true;
    shelfOpenSeq++;
    win.show();
    win.focus();
    win.webContents.send('panel:open');
    broadcastShelfState();
    return true;
  }

  // =========================================================================
  // 7B. TASKBAR KI COMPUTER-ASSIST DRAWER (Alt+A / Taskbar ✨ Button)
  // =========================================================================
  function computeAiAssistBounds() {
    const primary = screen.getPrimaryDisplay();
    const wa = primary.workArea;
    const width = 410;
    const height = Math.min(560, Math.max(420, wa.height - 40));
    const isTop = (store.state.settings && store.state.settings.dockPosition) === 'top';
    const x = Math.round(wa.x + wa.width - width - 14);
    const y = isTop ? (wa.y + 12) : Math.round(wa.y + wa.height - height - 12);
    return { x, y, width, height };
  }

  function closeAiAssistSmooth() {
    if (!aiAssistWindow || aiAssistWindow.isDestroyed() || !aiAssistIsOpen) return;
    aiAssistIsOpen = false;
    const mySeq = ++aiAssistOpenSeq;
    const delay = getCloseFadeDelayMs();
    if (delay > 0) {
      aiAssistWindow.webContents.send('panel:close');
      setTimeout(() => {
        if (aiAssistOpenSeq === mySeq && !aiAssistIsOpen && aiAssistWindow && !aiAssistWindow.isDestroyed()) {
          aiAssistWindow.hide();
        }
      }, delay);
    } else {
      aiAssistWindow.hide();
    }
  }

  function ensureAiAssistWindow() {
    if (aiAssistWindow && !aiAssistWindow.isDestroyed()) return aiAssistWindow;
    const bounds = computeAiAssistBounds();
    aiAssistWindow = new BrowserWindow({
      ...bounds,
      frame: false,
      transparent: true,
      resizable: false,
      movable: false,
      skipTaskbar: true,
      alwaysOnTop: true,
      hasShadow: false,
      show: false,
      webPreferences: {
        preload: path.join(__dirname, 'preload.js'),
        contextIsolation: true,
        nodeIntegration: false,
        backgroundThrottling: false
      }
    });
    aiAssistWindow.setAlwaysOnTop(true, 'screen-saver');
    aiAssistWindow.loadFile(path.join(__dirname, '..', 'public', 'ai-assist.html'));
    aiAssistWindow.on('blur', () => {
      if (aiAssistIsOpen) closeAiAssistSmooth();
    });
    aiAssistWindow.on('closed', () => {
      aiAssistWindow = null;
      aiAssistIsOpen = false;
    });
    return aiAssistWindow;
  }

  function toggleAiAssist(forceOpen = null) {
    if (!store.state.settings.deskPulseActive) return false;
    const win = ensureAiAssistWindow();
    const shouldOpen = typeof forceOpen === 'boolean' ? forceOpen : !aiAssistIsOpen;
    if (!shouldOpen) {
      closeAiAssistSmooth();
      return false;
    }
    const bounds = computeAiAssistBounds();
    win.setBounds(bounds);
    aiAssistIsOpen = true;
    aiAssistOpenSeq++;
    const showNow = () => {
      if (!win || win.isDestroyed()) return;
      win.show();
      win.focus();
      win.webContents.send('panel:open');
    };
    if (win.webContents.isLoading()) win.webContents.once('did-finish-load', showNow);
    else showNow();
    return true;
  }

  // =========================================================================
  // 8. MULTI-MONITOR FENSTER-SNAP-ZONEN
  // =========================================================================
  function closeSnapOverlay() {
    snapOverlayOpen = false;
    activeSnapTarget = null;
    if (snapOverlayWindow && !snapOverlayWindow.isDestroyed()) {
      snapOverlayWindow.hide();
    }
  }

  function ensureSnapOverlayWindow(workArea) {
    if (snapOverlayWindow && !snapOverlayWindow.isDestroyed()) {
      snapOverlayWindow.setBounds(workArea);
      return snapOverlayWindow;
    }
    snapOverlayWindow = new BrowserWindow({
      ...workArea,
      frame: false,
      transparent: true,
      resizable: false,
      movable: false,
      skipTaskbar: true,
      alwaysOnTop: true,
      hasShadow: false,
      show: false,
      webPreferences: {
        preload: path.join(__dirname, 'preload.js'),
        contextIsolation: true,
        nodeIntegration: false,
        backgroundThrottling: false
      }
    });
    snapOverlayWindow.setAlwaysOnTop(true, 'screen-saver');
    snapOverlayWindow.loadFile(path.join(__dirname, '..', 'public', 'snap-overlay.html'));
    snapOverlayWindow.on('blur', () => {
      if (snapOverlayOpen) closeSnapOverlay();
    });
    snapOverlayWindow.on('closed', () => {
      snapOverlayWindow = null;
      snapOverlayOpen = false;
    });
    return snapOverlayWindow;
  }

  async function openSnapOverlay() {
    const s = store.state.settings || {};
    if (!s.deskPulseActive || s.snapZonesEnabled === false) return { ok: false, reason: 'disabled' };
    if (snapOverlayOpen) {
      closeSnapOverlay();
      return { ok: true, closed: true };
    }

    // Sub-10ms foreground capture via AppBar host
    const reqId = nextAppBarReqId();
    const fgInfo = await sendAppBarRpc(`GETFG ${reqId}`, reqId, 1200);
    if (!fgInfo || !fgInfo.ok || !fgInfo.hwnd) {
      return { ok: false, error: 'Kein aktives Anwendungsfenster erkannt.' };
    }

    // Determine which monitor the target window (or cursor) is on
    let display = screen.getDisplayNearestPoint(screen.getCursorScreenPoint());
    if (fgInfo.extRect && fgInfo.extRect.w > 0 && fgInfo.extRect.h > 0) {
      try {
        const dipRect = screen.screenToDipRect(null, {
          x: fgInfo.extRect.x,
          y: fgInfo.extRect.y,
          width: fgInfo.extRect.w,
          height: fgInfo.extRect.h
        });
        display = screen.getDisplayMatching(dipRect) || display;
      } catch {}
    }

    const allDisplays = screen.getAllDisplays();
    const dispIdx = Math.max(0, allDisplays.findIndex((d) => d.id === display.id)) + 1;
    const monitorLabel = allDisplays.length > 1
      ? `Monitor ${dispIdx} (${display.bounds.width}×${display.bounds.height})`
      : `${display.bounds.width}×${display.bounds.height}`;

    activeSnapTarget = {
      hwnd: Number(fgInfo.hwnd),
      title: fgInfo.title || fgInfo.name || 'Fenster',
      display
    };

    const win = ensureSnapOverlayWindow(display.workArea);
    const payload = {
      hwnd: activeSnapTarget.hwnd,
      title: activeSnapTarget.title,
      layoutId: s.snapZonesLayoutId || 'halves',
      gap: typeof s.snapZonesGap === 'number' ? s.snapZonesGap : 8,
      workArea: display.workArea,
      monitorLabel,
      layouts: SNAP_LAYOUTS
    };

    const sendAndShow = () => {
      if (!win || win.isDestroyed()) return;
      snapOverlayOpen = true;
      win.setBounds(display.workArea);
      win.show();
      win.focus();
      win.webContents.send('snap:overlay-data', payload);
      win.webContents.send('panel:open');
    };

    if (win.webContents.isLoading()) {
      win.webContents.once('did-finish-load', sendAndShow);
    } else {
      sendAndShow();
    }
    return { ok: true };
  }

  // =========================================================================
  // 9. SCREENSHOT- & NVIDIA-CLIP-HUB
  // =========================================================================
  function syncScreenshotWatcher() {
    const s = store.state.settings || {};
    const wantWatch = !!(s.deskPulseActive && s.screenshotHubEnabled !== false);
    if (!wantWatch) {
      if (screenshotHubWatcher) {
        screenshotHubWatcher.stop();
      }
      return;
    }
    const customDirs = parseCustomScreenshotDirs();
    if (!screenshotHubWatcher) {
      screenshotHubWatcher = new ScreenshotHubWatcher({
        userDataDir: app.getPath('userData'),
        customDirs,
        limit: 24,
        onChange: (items) => {
          sendToAllUiWindows('screenshots:changed', items);
        }
      });
    } else {
      screenshotHubWatcher.setCustomDirs(customDirs);
    }
    screenshotHubWatcher.start();
  }

  async function captureActiveScreenBase64() {
    if (!desktopCapturer) return '';
    try {
      const sources = await desktopCapturer.getSources({
        types: ['screen'],
        thumbnailSize: { width: 1280, height: 720 }
      });
      if (!sources || !sources.length) return '';
      const cursorDisp = screen.getDisplayNearestPoint(screen.getCursorScreenPoint());
      const src = sources.find((s) => String(s.display_id) === String(cursorDisp.id))
        || sources.find((s) => String(s.display_id) === String(screen.getPrimaryDisplay().id))
        || sources[0];
      if (!src || !src.thumbnail || src.thumbnail.isEmpty()) return '';
      return src.thumbnail.toJPEG(74).toString('base64');
    } catch {
      return '';
    }
  }

  async function executeAiAction(action) {
    if (!action || !action.type) return;
    const t = String(action.type).toLowerCase();
    const val = action.value !== undefined ? String(action.value) : '';
    const s = store.state.settings || {};

    if (t === 'clean-desktop' || t === 'toggle-fences') {
      await toggleCleanDesktop().catch(() => {});
    } else if (t === 'new-fence' || t === 'draw-fence') {
      createFenceNearCursor();
    } else if (t === 'open-studio') {
      openStudio(action.tab || val || 'dashboard');
    } else if (t === 'open-snap') {
      await openSnapOverlay().catch(() => {});
    } else if (t === 'open-shelf') {
      toggleShelf(true);
    } else if (t === 'open-control-center') {
      openStudio('smart-sync');
    } else if (t === 'screenshot' || (t === 'system-action' && action.id === 'snipping-tool')) {
      await runSystemAction('screenshot').catch(() => {});
    } else if (t === 'lock-pc') {
      await runSystemAction('lock').catch(() => {});
    } else if (t === 'toggle-gaming-mode') {
      store.updateSettings({ gamingMode: !s.gamingMode });
      broadcastState();
    } else if (t === 'toggle-wallpaper') {
      store.updateSettings({ liveWallpaperEnabled: !s.liveWallpaperEnabled });
      await syncWallpaperWindows(false);
      broadcastState();
    } else if (t === 'toggle-visualizer') {
      const next = !s.audioVisualizerEnabled;
      store.updateSettings({ audioVisualizerEnabled: next, liveWallpaperEnabled: next ? true : s.liveWallpaperEnabled });
      await syncWallpaperWindows(false);
      broadcastState();
    } else if (t === 'media' && val) {
      if (val === 'mute' && typeof toggleMasterMute === 'function') await toggleMasterMute().catch(() => {});
      else await sendMediaKey(val).catch(() => {});
    } else if (t === 'set-volume') {
      const pct = Math.max(0, Math.min(100, Math.round(Number(val) || 50)));
      await setMasterVolume(pct).catch(() => {});
    } else if (t === 'sleep-timer') {
      const mins = Number(val) || 0;
      if (sleepTimerHandle) { clearTimeout(sleepTimerHandle); sleepTimerHandle = null; }
      if (mins > 0) {
        const clamped = Math.max(1, Math.min(480, Math.round(mins)));
        sleepTimerEndsAt = Date.now() + clamped * 60 * 1000;
        sleepTimerHandle = setTimeout(() => {
          sleepTimerHandle = null;
          sleepTimerEndsAt = null;
          runSystemAction('shutdown').catch(() => {});
        }, clamped * 60 * 1000);
      } else {
        sleepTimerEndsAt = null;
      }
    } else if (t === 'apply-theme') {
      const themeId = action.themeId || val;
      if (themeId) {
        store.applyTheme(themeId);
        broadcastState();
      }
    } else if (t === 'open-url' && /^https?:\/\//i.test(val)) {
      shell.openExternal(val).catch(() => {});
    } else if (t === 'open-app' && val) {
      const key = val.toLowerCase().trim();
      const windir = process.env.WINDIR || 'C:\\Windows';
      const quickMap = {
        explorer: path.join(windir, 'explorer.exe'),
        notepad: path.join(windir, 'System32', 'notepad.exe'),
        calc: path.join(windir, 'System32', 'calc.exe'),
        taskmgr: path.join(windir, 'System32', 'Taskmgr.exe'),
        terminal: 'wt.exe',
        settings: 'ms-settings:',
        spotify: 'spotify:',
        discord: 'discord:',
        steam: 'steam://open/main'
      };
      // Check pinned dock items first for exact match (Opera GX, Discord, OBS, etc.)
      const pinMatch = (store.state.dockItems || []).find(
        (d) => (d.name || '').toLowerCase().includes(key) || (d.path || '').toLowerCase().includes(key)
      );
      if (pinMatch && pinMatch.path) {
        shell.openPath(pinMatch.path).catch(() => {});
      } else if (quickMap[key]) {
        if (quickMap[key].includes(':')) shell.openExternal(quickMap[key]).catch(() => {});
        else shell.openPath(quickMap[key]).catch(() => {});
      }
    } else if (t === 'undo-sort') {
      const snap = autoSortUndoStack.pop();
      if (snap && Array.isArray(snap.fences)) {
        store.state.fences = JSON.parse(JSON.stringify(snap.fences));
        store.save();
        syncFenceWindows();
        await syncDesktopCleanState();
        broadcastState();
      }
    }
  }

  async function runUnifiedAiPrompt(prompt, extraContext = {}) {
    const s = store.state.settings || {};
    if (s.aiEnabled === false) {
      return { ok: false, answer: 'Der KI-Assistent ist derzeit im Studio deaktiviert.', mode: 'disabled' };
    }
    const visualIntentRe = /(bildschirm|screen|siehst\s+du|schau\s+mal|guck\s+mal|hilf\s+mir\s+hier|was\s+ist\s+(?:das|hier)|was\s+steht|erklär\s+mir\s+das|fehler|error|im\s+fenster|auf\s+dem\s+monitor|was\s+läuft)/i;
    const wantScreen = Boolean(
      (extraContext && extraContext.includeScreen) ||
      (s.aiApiKey && visualIntentRe.test(String(prompt || '')))
    );
    let screenImageBase64 = '';
    if (wantScreen && s.aiApiKey) {
      screenImageBase64 = await captureActiveScreenBase64();
    }
    let stats = null;
    try {
      if (typeof getProTelemetry === 'function') stats = await getProTelemetry();
    } catch {}

    const context = {
      themeId: s.themeId,
      gamingMode: !!s.gamingMode,
      clipboard: (() => { try { return clipboard.readText().slice(0, 2000); } catch { return ''; } })(),
      media: typeof getLastMediaInfo === 'function' ? getLastMediaInfo() : null,
      fenceCount: (store.state.fences || []).length,
      fenceTitles: (store.state.fences || []).map((f) => f.title),
      widgetCount: (store.state.widgets || []).filter((w) => w.enabled).length,
      dockCount: (store.state.dockItems || []).length,
      stats,
      screenImageBase64,
      ...(extraContext || {})
    };
    const res = await askAssistant({ prompt, context, settings: s });
    if (res && res.action) {
      await executeAiAction(res.action);
    }
    return res;
  }

  // =========================================================================
  // IPC REGISTRATION
  // =========================================================================
  function setupModuleIpc() {
    // 1. Phone Sync IPCs
    ipcMain.handle('phone-sync:status', () => {
      if (phoneSyncServer) return phoneSyncServer.getStatus();
      const s = store.state.settings || {};
      return {
        running: false,
        url: '',
        qrSvg: '',
        ip: '',
        port: Number(s.phoneSyncPort) || 47821,
        token: s.phoneSyncToken || '',
        connectedDevices: [],
        recentEvents: [],
        lastPhoneBattery: null,
        features: {
          clipboardSync: s.phoneSyncClipboard !== false,
          fileDrop: s.phoneSyncFileDrop !== false,
          remoteControl: s.phoneSyncRemoteControl !== false,
          notifications: s.phoneSyncNotifications !== false
        },
        dropFolder: getPhoneSyncDropDir(),
        sharedFilesCount: 0
      };
    });

    ipcMain.handle('phone-sync:start', async () => {
      store.updateSettings({ phoneSyncEnabled: true });
      await syncPhoneSync();
      broadcastState();
      return phoneSyncServer ? phoneSyncServer.getStatus() : { running: false };
    });

    ipcMain.handle('phone-sync:stop', async () => {
      store.updateSettings({ phoneSyncEnabled: false });
      await syncPhoneSync();
      broadcastState();
      return phoneSyncServer ? phoneSyncServer.getStatus() : { running: false };
    });

    ipcMain.handle('phone-sync:regen-token', () => {
      const srv = ensurePhoneSyncInstance();
      const st = srv.regenerateToken();
      store.updateSettings({ phoneSyncToken: st.token });
      sendToAllUiWindows('phone-sync:status-changed', st);
      broadcastState();
      return st;
    });

    ipcMain.handle('phone-sync:ring', (_e, message) => {
      if (!phoneSyncServer || !phoneSyncServer.running) return { ok: false, clientsNotified: 0 };
      return phoneSyncServer.ringPhone(message || 'DeskPulse Studio klingelt dein Handy an!');
    });

    ipcMain.handle('phone-sync:share-file', (_e, filePath) => {
      if (!phoneSyncServer || !filePath) return { ok: false, error: 'Server nicht aktiv' };
      try {
        const entry = phoneSyncServer.sharePcFile(filePath);
        sendToAllUiWindows('phone-sync:status-changed', phoneSyncServer.getStatus());
        return { ok: true, entry };
      } catch (err) {
        return { ok: false, error: err.message };
      }
    });

    ipcMain.handle('phone-sync:pick-share-file', async () => {
      const res = await dialog.showOpenDialog({
        title: 'Datei für Smartphone freigeben',
        properties: ['openFile', 'multiSelections']
      });
      if (res.canceled || !res.filePaths.length) return { ok: false, canceled: true };
      const srv = ensurePhoneSyncInstance();
      const shared = [];
      for (const fp of res.filePaths) {
        try { shared.push(srv.sharePcFile(fp)); } catch {}
      }
      sendToAllUiWindows('phone-sync:status-changed', srv.getStatus());
      return { ok: true, shared, status: srv.getStatus() };
    });

    ipcMain.handle('phone-sync:unshare-file', (_e, id) => {
      if (!phoneSyncServer) return false;
      const ok = phoneSyncServer.unsharePcFile(id);
      sendToAllUiWindows('phone-sync:status-changed', phoneSyncServer.getStatus());
      return ok;
    });

    ipcMain.handle('phone-sync:push-clipboard', (_e, text) => {
      if (!phoneSyncServer || !phoneSyncServer.running) return { ok: false, clientsNotified: 0 };
      const val = typeof text === 'string' ? text : clipboard.readText();
      return phoneSyncServer.pushPcClipboard(val || '');
    });

    ipcMain.handle('phone-sync:allow-firewall', async () => {
      const port = Number((store.state.settings && store.state.settings.phoneSyncPort) || 47821);
      return new Promise((resolve) => {
        const cmd = `netsh advfirewall firewall delete rule name="DeskPulse Phone-Sync TCP" >nul 2>&1 & netsh advfirewall firewall delete rule name="DeskPulse Phone-Sync UDP" >nul 2>&1 & netsh advfirewall firewall add rule name="DeskPulse Phone-Sync TCP" dir=in action=allow protocol=TCP localport=${port} profile=any & netsh advfirewall firewall add rule name="DeskPulse Phone-Sync UDP" dir=in action=allow protocol=UDP localport=47822 profile=any`;
        execFile(
          'powershell.exe',
          ['-NoProfile', '-NonInteractive', '-Command', `Start-Process cmd.exe -ArgumentList '/c ${cmd.replace(/'/g, "''")}' -Verb RunAs -WindowStyle Hidden -Wait`],
          { windowsHide: true, timeout: 25000 },
          (err) => resolve({ ok: !err, error: err ? err.message : '' })
        );
      });
    });

    // 2. AI Assistant & Desktop Sorter IPCs
    ipcMain.handle('ai:ask', async (_e, prompt, extraContext = {}) => {
      return runUnifiedAiPrompt(prompt, extraContext);
    });

    ipcMain.handle('ai:ask-audio', async (_e, audioBase64, mimeType = 'audio/webm', extraContext = {}) => {
      const s = store.state.settings || {};
      if (s.aiEnabled === false) {
        return { ok: false, answer: 'Der KI-Assistent ist derzeit im Studio deaktiviert.', mode: 'disabled' };
      }
      let screenImageBase64 = '';
      if (extraContext && extraContext.includeScreen && s.aiApiKey) {
        screenImageBase64 = await captureActiveScreenBase64();
      }
      let stats = null;
      try {
        if (typeof getProTelemetry === 'function') stats = await getProTelemetry();
      } catch {}
      const context = {
        themeId: s.themeId,
        gamingMode: !!s.gamingMode,
        clipboard: (() => { try { return clipboard.readText().slice(0, 2000); } catch { return ''; } })(),
        media: typeof getLastMediaInfo === 'function' ? getLastMediaInfo() : null,
        fenceCount: (store.state.fences || []).length,
        fenceTitles: (store.state.fences || []).map((f) => f.title),
        widgetCount: (store.state.widgets || []).filter((w) => w.enabled).length,
        dockCount: (store.state.dockItems || []).length,
        stats,
        screenImageBase64,
        ...(extraContext || {})
      };
      const res = await askAssistantWithAudio({ audioBase64, mimeType, context, settings: s });
      if (res && res.action) {
        await executeAiAction(res.action);
      }
      return res;
    });

    ipcMain.handle('ai:set-call-state', (_e, active) => {
      sendToAllUiWindows('ai:call-state', { active: !!active });
      return { active: !!active };
    });

    ipcMain.handle('ai:test-connection', async (_e, overrideSettings = null) => {
      const merged = { ...(store.state.settings || {}), ...(overrideSettings || {}) };
      return testAiConnection(merged);
    });

    ipcMain.handle('ai:tts-voices', () => NEURAL_VOICES);

    ipcMain.handle('ai:tts-speak', async (_e, text, opts = {}) => {
      const s = store.state.settings || {};
      const voiceId = (opts && opts.voiceId) || s.aiTtsVoice || 'auto';
      const rate = typeof (opts && opts.rate) === 'number' ? opts.rate : (typeof s.aiTtsRate === 'number' ? s.aiTtsRate : 1.04);
      return synthesizeSpeech({ text, voiceId, rate, settings: s });
    });

    ipcMain.handle('ai:voice-listen', (_e, timeoutSec = 9) => {
      return new Promise((resolve) => {
        if (voiceProc) {
          try { voiceProc.kill(); } catch {}
          voiceProc = null;
        }
        const scriptPath = resolveHelperScript('voice-helper.ps1');
        const sec = Math.max(4, Math.min(15, Number(timeoutSec) || 9));
        voiceProc = execFile(
          'powershell.exe',
          ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', scriptPath, '-TimeoutSeconds', String(sec), '-Culture', 'de-DE'],
          { windowsHide: true, timeout: (sec + 5) * 1000, maxBuffer: 1024 * 1024 },
          (err, stdout) => {
            voiceProc = null;
            const raw = String(stdout || '').trim();
            if (raw) {
              try {
                const start = raw.indexOf('{');
                return resolve(JSON.parse(start >= 0 ? raw.slice(start) : raw));
              } catch {}
            }
            resolve({ ok: false, error: err ? 'Spracherkennung abgebrochen.' : 'Keine Sprache erkannt.' });
          }
        );
      });
    });

    ipcMain.handle('ai:classify-desktop', () => {
      const desktopItems = scanDesktopItems();
      return classifyDesktopItems(desktopItems, store.state.fences || []);
    });

    ipcMain.handle('ai:apply-sort-plan', async (_e, assignments = []) => {
      if (!Array.isArray(assignments) || !assignments.length) return { ok: true, moved: 0 };
      const preSnapshot = JSON.parse(JSON.stringify(store.state.fences || []));
      let moved = 0;
      const createdByTitle = new Map();
      const primary = screen.getPrimaryDisplay().workArea;

      for (const item of assignments) {
        const filePath = item.filePath || (item.item && item.item.path);
        if (!filePath || !fs.existsSync(filePath)) continue;

        let targetFence = item.targetFenceId
          ? (store.state.fences || []).find((f) => f.id === item.targetFenceId && !f.portalPath)
          : null;

        if (!targetFence && item.targetFenceTitle) {
          const titleKey = String(item.targetFenceTitle).trim().toLowerCase();
          targetFence = (store.state.fences || []).find(
            (f) => !f.portalPath && String(f.title || '').trim().toLowerCase() === titleKey
          ) || createdByTitle.get(titleKey);

          if (!targetFence) {
            const idx = (store.state.fences || []).length;
            const col = idx % 3;
            const row = Math.floor(idx / 3);
            targetFence = store.addFence({
              title: item.targetFenceTitle,
              x: primary.x + 40 + col * 340,
              y: primary.y + 44 + row * 280,
              width: 320,
              height: 260
            });
            createdByTitle.set(titleKey, targetFence);
          }
        }

        if (targetFence) {
          const desc = describePath(filePath);
          if (desc) {
            store.addItemsToFence(targetFence.id, [desc]);
            moved++;
          }
        }
      }

      if (moved > 0) {
        autoSortUndoStack.push({
          label: `KI-Sortierung (${moved} Icons)`,
          ts: Date.now(),
          fences: preSnapshot
        });
        if (autoSortUndoStack.length > 8) autoSortUndoStack.shift();
        syncFenceWindows();
        await syncDesktopCleanState();
        broadcastState();
      }
      return { ok: true, moved, canUndo: autoSortUndoStack.length > 0, state: getEnrichedState() };
    });

    ipcMain.handle('ai:can-undo-sort', () => {
      const top = autoSortUndoStack[autoSortUndoStack.length - 1];
      return { canUndo: !!top, count: autoSortUndoStack.length, label: top ? top.label : '' };
    });

    ipcMain.handle('ai:undo-sort', async () => {
      const snap = autoSortUndoStack.pop();
      if (!snap || !Array.isArray(snap.fences)) {
        return { ok: false, error: 'Keine automatische Sortierung zum Rückgängigmachen vorhanden.' };
      }
      store.state.fences = JSON.parse(JSON.stringify(snap.fences));
      store.save();
      syncFenceWindows();
      await syncDesktopCleanState();
      broadcastState();
      return {
        ok: true,
        undoneLabel: snap.label,
        remaining: autoSortUndoStack.length,
        state: getEnrichedState()
      };
    });

    ipcMain.handle('ai:context-suggestions', () => {
      return getContextSuggestions({
        dockItems: store.state.dockItems || [],
        fences: store.state.fences || [],
        recentFiles: getRecentFiles(12)
      });
    });

    // 2B. Taskbar KI Computer-Assist Drawer IPCs
    ipcMain.handle('ai-assist:toggle', () => toggleAiAssist());
    ipcMain.handle('ai-assist:close', () => { closeAiAssistSmooth(); return true; });

    // 2C. Seamless In-App Auto-Updater (Desktop & Android)
    ipcMain.handle('updater:version', () => ({
      version: app.getVersion(),
      androidApkVersion: '2.4.0',
      androidVersionCode: 5
    }));
    ipcMain.handle('updater:check', async () => {
      return checkForUpdates(app.getVersion());
    });
    ipcMain.handle('updater:install', async (_e, info = {}) => {
      try {
        return await downloadAndLaunchInstaller({
          downloadUrl: info.downloadUrl,
          fileName: info.fileName,
          currentVersion: app.getVersion(),
          onProgress: (prog) => sendToAllUiWindows('updater:progress', prog),
          onBeforeExit: () => {
            try { stopAllModulesSync(); } catch {}
            app.exit(0);
          }
        });
      } catch (err) {
        return { ok: false, error: err && err.message ? err.message : 'Update fehlgeschlagen' };
      }
    });

    // 3. Live Wallpaper, Per-Monitor & Online Library IPCs
    ipcMain.handle('wallpaper:catalog', () => {
      const items = getWallpaperCatalog(app.getPath('userData'));
      return { categories: WALLPAPER_CATEGORIES, items };
    });

    ipcMain.handle('wallpaper:monitors', () => {
      const selected = new Set(parseSelectedMonitorIds());
      const userDataDir = app.getPath('userData');
      return getSortedDisplays().map((d) => {
        const wpId = getWallpaperIdForDisplay(d.id, d.index - 1);
        const wpItem = getWallpaperById(userDataDir, wpId);
        return {
          id: d.id,
          index: d.index,
          isPrimary: d.isPrimary,
          label: d.label,
          posLabel: d.posLabel,
          width: d.width,
          height: d.height,
          enabled: selected.has(d.id),
          wallpaperId: wpId,
          wallpaperName: wpItem ? wpItem.name : wpId
        };
      });
    });

    ipcMain.handle('wallpaper:history', () => {
      return getMergedWallpaperHistory(app.getPath('userData'));
    });

    ipcMain.handle('wallpaper:clear-history', () => {
      store.state.wallpaperHistory = [];
      store.save();
      broadcastState();
      return { ok: true };
    });

    ipcMain.handle('wallpaper:browse-online', async (_e, opts = {}) => {
      if (typeof browseOnlineWallpapers !== 'function') {
        return { ok: false, items: [], error: 'Online-Browser nicht verfügbar' };
      }
      return browseOnlineWallpapers(opts || {});
    });

    ipcMain.handle('wallpaper:toggle-monitor', async (_e, monitorId, enabled) => {
      const idStr = String(monitorId || '');
      const selected = new Set(parseSelectedMonitorIds());
      if (enabled) selected.add(idStr);
      else selected.delete(idStr);
      const nextList = Array.from(selected);
      store.updateSettings({
        liveWallpaperSelectedMonitors: nextList.join(','),
        liveWallpaperEnabled: nextList.length > 0 ? store.state.settings.liveWallpaperEnabled : false
      });
      await syncWallpaperWindows(true);
      broadcastState();
      return nextList;
    });

    ipcMain.handle('wallpaper:select', async (_e, wallpaperIdOrItem, targetMonitorId = 'all') => {
      const userDataDir = app.getPath('userData');
      const isObj = wallpaperIdOrItem && typeof wallpaperIdOrItem === 'object';
      const wpId = isObj ? wallpaperIdOrItem.id : String(wallpaperIdOrItem || '');
      let item = getWallpaperById(userDataDir, wpId) || (isObj ? wallpaperIdOrItem : null);
      if (!item) return { ok: false, error: 'Wallpaper nicht gefunden.' };

      if ((item.type === 'online-video' || item.type === 'online-image') && !item.cached) {
        const dl = await downloadOnlineWallpaper(userDataDir, item, (prog) => {
          sendToAllUiWindows('wallpaper:download-progress', prog);
        });
        if (!dl || !dl.ok) {
          const bareFb = String(item.fallbackShaderId || 'cyberpunk-grid').replace(/^shader-/, '');
          const fallbackId = `shader-${bareFb}`;
          store.updateSettings({ liveWallpaperEnabled: true, liveWallpaperId: fallbackId });
          await syncWallpaperWindows(false);
          broadcastState();
          return { ok: true, fallback: true, error: dl ? dl.error : 'Offline-Fallback' };
        }
        item = getWallpaperById(userDataDir, item.id) || { ...item, cached: true, filePath: dl.filePath };
      }

      const patch = { liveWallpaperEnabled: true };
      const selected = new Set(parseSelectedMonitorIds());
      const perMap = parsePerMonitorWallpaperMap();
      const perIdx = parsePerIndexWallpaperMap();
      const displays = getSortedDisplays();
      let monitorLabel = 'Alle Monitore';

      if (targetMonitorId && targetMonitorId !== 'all') {
        const monKey = String(targetMonitorId);
        const dispObj = displays.find((d) => d.id === monKey);
        selected.add(monKey);
        perMap[monKey] = item.id;
        if (dispObj) {
          perIdx[String(dispObj.index - 1)] = item.id;
          monitorLabel = dispObj.label;
        }
        patch.liveWallpaperSelectedMonitors = Array.from(selected).join(',');
        patch.liveWallpaperPerMonitorMap = JSON.stringify(perMap);
        patch.liveWallpaperPerIndexMap = JSON.stringify(perIdx);
        patch.liveWallpaperId = item.id;
      } else {
        patch.liveWallpaperId = item.id;
        for (const d of displays) {
          if (selected.has(d.id)) {
            perMap[d.id] = item.id;
            perIdx[String(d.index - 1)] = item.id;
          }
        }
        patch.liveWallpaperPerMonitorMap = JSON.stringify(perMap);
        patch.liveWallpaperPerIndexMap = JSON.stringify(perIdx);
      }

      store.updateSettings(patch);
      store.recordWallpaperHistory(item, monitorLabel);
      await syncWallpaperWindows(false);
      if (store.state.settings.autoThemeWallpaperSync) {
        runAutoThemeEvaluation(true);
      }
      broadcastState();
      return { ok: true, item };
    });

    ipcMain.handle('wallpaper:download', async (_e, wallpaperIdOrItem) => {
      const userDataDir = app.getPath('userData');
      return downloadOnlineWallpaper(userDataDir, wallpaperIdOrItem, (prog) => {
        sendToAllUiWindows('wallpaper:download-progress', prog);
      });
    });

    ipcMain.handle('wallpaper:import-custom', async (_e, targetMonitorId = 'all') => {
      const res = await dialog.showOpenDialog({
        title: 'Eigenes Live-Wallpaper oder Bild hochladen',
        properties: ['openFile'],
        filters: [
          { name: 'Wallpaper-Medien (Video & Bild)', extensions: ['mp4', 'webm', 'gif', 'jpg', 'jpeg', 'png', 'webp'] }
        ]
      });
      if (res.canceled || !res.filePaths.length) return { ok: false, canceled: true };
      try {
        const imported = importCustomWallpaper(res.filePaths[0], '', app.getPath('userData'));
        const selected = new Set(parseSelectedMonitorIds());
        const perMap = parsePerMonitorWallpaperMap();
        const perIdx = parsePerIndexWallpaperMap();
        const displays = getSortedDisplays();
        let monitorLabel = 'Alle Monitore';
        if (targetMonitorId && targetMonitorId !== 'all') {
          const monKey = String(targetMonitorId);
          selected.add(monKey);
          perMap[monKey] = imported.id;
          const dispObj = displays.find((d) => d.id === monKey);
          if (dispObj) {
            perIdx[String(dispObj.index - 1)] = imported.id;
            monitorLabel = dispObj.label;
          }
        } else {
          for (const d of displays) {
            if (selected.has(d.id)) {
              perMap[d.id] = imported.id;
              perIdx[String(d.index - 1)] = imported.id;
            }
          }
        }
        store.updateSettings({
          liveWallpaperEnabled: true,
          liveWallpaperId: imported.id,
          liveWallpaperSelectedMonitors: Array.from(selected).join(','),
          liveWallpaperPerMonitorMap: JSON.stringify(perMap),
          liveWallpaperPerIndexMap: JSON.stringify(perIdx)
        });
        store.recordWallpaperHistory(imported, monitorLabel);
        await syncWallpaperWindows(false);
        broadcastState();
        return { ok: true, item: imported };
      } catch (err) {
        return { ok: false, error: err.message };
      }
    });

    ipcMain.handle('wallpaper:delete-custom', async (_e, id) => {
      const userDataDir = app.getPath('userData');
      const res = deleteCustomWallpaper(userDataDir, id);
      if (store.state.settings.liveWallpaperId === id) {
        store.updateSettings({ liveWallpaperId: 'shader-aurora-borealis' });
        await syncWallpaperWindows(false);
      }
      broadcastState();
      return res;
    });

    ipcMain.handle('wallpaper:clear-cache', () => {
      return clearWallpaperCache(app.getPath('userData'));
    });

    // 4. Auto-Theme IPCs
    ipcMain.handle('auto-theme:extract-now', () => {
      const accent = resolveCurrentWallpaperAccent();
      if (accent) {
        store.updateSettings({ accentColor: accent });
        broadcastState();
        return { ok: true, accentColor: accent };
      }
      return { ok: false, error: 'Keine dominante Wallpaper-Farbe ermittelbar.' };
    });

    ipcMain.handle('auto-theme:evaluate-now', () => {
      return runAutoThemeEvaluation(true);
    });

    // 5. Folder Portals & Rules IPCs
    ipcMain.handle('portal:presets', () => getPortalFolderPresets());

    ipcMain.handle('portal:pick-folder', async () => {
      const res = await dialog.showOpenDialog({
        title: 'Ordner für Live-Ordner-Portal wählen',
        properties: ['openDirectory']
      });
      if (res.canceled || !res.filePaths.length) return { ok: false, canceled: true };
      const picked = res.filePaths[0];
      return { ok: true, path: picked, name: path.basename(picked) || picked };
    });

    ipcMain.handle('portal:create', async (_e, opts = {}) => {
      const resolved = resolvePortalPath(opts.portalPath || opts.path || 'downloads');
      if (!resolved || !fs.existsSync(resolved)) {
        return { ok: false, error: 'Zielordner existiert nicht.' };
      }
      const title = (opts.title || path.basename(resolved) || 'Ordner-Portal').trim();
      const items = scanPortalItems(resolved);
      const primary = screen.getPrimaryDisplay().workArea;
      const offset = ((store.state.fences || []).length % 5) * 32;
      const fence = store.addFence({
        title,
        x: primary.x + 80 + offset,
        y: primary.y + 80 + offset,
        width: 360,
        height: 290,
        portalPath: resolved,
        items
      });
      syncFenceWindows();
      syncFolderPortalsAndRules();
      broadcastState();
      return { ok: true, fence };
    });

    ipcMain.handle('portal:refresh', (_e, fenceId) => {
      if (folderPortalManager && fenceId) {
        folderPortalManager.refreshFence(fenceId);
        return true;
      }
      return false;
    });

    ipcMain.handle('rules:presets', () => RULE_PRESETS);

    ipcMain.handle('rules:save', (_e, rules) => {
      const saved = store.setFenceRules(Array.isArray(rules) ? rules : []);
      syncFolderPortalsAndRules();
      broadcastState();
      return saved;
    });

    ipcMain.handle('rules:run-now', async () => {
      const desktopItems = scanDesktopItems();
      const matches = evaluateFenceRules(desktopItems, store.state.fenceRules || [], {
        fences: store.state.fences || []
      });
      const preSnapshot = JSON.parse(JSON.stringify(store.state.fences || []));
      let moved = 0;
      for (const m of matches) {
        const target = (store.state.fences || []).find((f) => f.id === m.targetFenceId && !f.portalPath);
        if (!target) continue;
        const desc = describePath(m.filePath);
        if (desc) {
          store.addItemsToFence(target.id, [desc]);
          moved++;
        }
      }
      if (moved > 0) {
        autoSortUndoStack.push({
          label: `Kachel-Regeln (${moved} Dateien)`,
          ts: Date.now(),
          fences: preSnapshot
        });
        if (autoSortUndoStack.length > 8) autoSortUndoStack.shift();
        syncFenceWindows();
        await syncDesktopCleanState();
        broadcastState();
      }
      return { ok: true, matched: matches.length, moved, canUndo: autoSortUndoStack.length > 0 };
    });

    // 6. Per-App Audio Mixer & Device Switcher IPCs
    ipcMain.handle('audio:mixer-state', async () => {
      if (audioMixerInFlight) return audioMixerInFlight;
      audioMixerInFlight = runAudioMixerPs(['-Mode', 'all']).finally(() => {
        audioMixerInFlight = null;
      });
      return audioMixerInFlight;
    });

    ipcMain.handle('audio:set-device', async (_e, deviceId) => {
      if (!deviceId) return { ok: false };
      return runAudioMixerPs(['-Mode', 'set-device', '-DeviceId', String(deviceId)]);
    });

    ipcMain.handle('audio:set-app-volume', async (_e, pid, percent) => {
      const p = Math.max(0, Math.min(100, Math.round(Number(percent) || 0)));
      return runAudioMixerPs(['-Mode', 'set-app-volume', '-ProcessId', String(Number(pid) || 0), '-Volume', String(p)]);
    });

    ipcMain.handle('audio:set-app-mute', async (_e, pid, muted) => {
      return runAudioMixerPs(['-Mode', 'set-app-mute', '-ProcessId', String(Number(pid) || 0), '-Muted', muted ? '1' : '0']);
    });

    // 7. Dynamic Shelf IPCs
    ipcMain.handle('shelf:toggle', () => toggleShelf());
    ipcMain.handle('shelf:close', () => { closeShelfSmooth(); return true; });
    ipcMain.handle('shelf:get-items', () => ({
      items: store.state.shelfItems || [],
      pinned: !!store.state.settings.dynamicShelfPinned
    }));

    ipcMain.handle('shelf:add-items', (_e, filePaths = []) => {
      const list = Array.isArray(store.state.shelfItems) ? [...store.state.shelfItems] : [];
      const existing = new Set(list.filter((i) => i.path).map((i) => i.path.toLowerCase()));
      for (const fp of filePaths || []) {
        if (!fp || typeof fp !== 'string' || !fs.existsSync(fp)) continue;
        if (existing.has(fp.toLowerCase())) continue;
        const stat = (() => { try { return fs.statSync(fp); } catch { return null; } })();
        list.unshift({
          id: `shelf-${Date.now()}-${Math.floor(Math.random() * 10000)}`,
          kind: stat && stat.isDirectory() ? 'folder' : 'file',
          name: path.basename(fp) || fp,
          path: fp,
          size: stat && stat.isFile() ? stat.size : 0,
          isDirectory: !!(stat && stat.isDirectory()),
          addedAt: Date.now()
        });
        existing.add(fp.toLowerCase());
      }
      store.setShelfItems(list.slice(0, 40));
      broadcastShelfState();
      return { items: store.state.shelfItems, pinned: !!store.state.settings.dynamicShelfPinned };
    });

    ipcMain.handle('shelf:add-text', (_e, text = '', imageDataUrl = '') => {
      const cleanText = String(text || '').trim();
      if (!cleanText && !imageDataUrl) return { items: store.state.shelfItems || [], pinned: !!store.state.settings.dynamicShelfPinned };
      const list = Array.isArray(store.state.shelfItems) ? [...store.state.shelfItems] : [];
      list.unshift({
        id: `shelf-${Date.now()}-${Math.floor(Math.random() * 10000)}`,
        kind: imageDataUrl ? 'image' : 'text',
        name: imageDataUrl ? 'Zwischenablage-Bild' : (cleanText.slice(0, 42) + (cleanText.length > 42 ? '…' : '')),
        text: cleanText,
        imageDataUrl: imageDataUrl || '',
        addedAt: Date.now()
      });
      store.setShelfItems(list.slice(0, 40));
      broadcastShelfState();
      return { items: store.state.shelfItems, pinned: !!store.state.settings.dynamicShelfPinned };
    });

    ipcMain.handle('shelf:pick-files', async () => {
      const res = await dialog.showOpenDialog({
        title: 'Dateien in Dynamic Shelf ablegen',
        properties: ['openFile', 'multiSelections']
      });
      if (res.canceled || !res.filePaths.length) return { items: store.state.shelfItems || [], pinned: !!store.state.settings.dynamicShelfPinned };
      const list = Array.isArray(store.state.shelfItems) ? [...store.state.shelfItems] : [];
      const existing = new Set(list.filter((i) => i.path).map((i) => i.path.toLowerCase()));
      for (const fp of res.filePaths) {
        if (!fp || existing.has(fp.toLowerCase())) continue;
        const stat = (() => { try { return fs.statSync(fp); } catch { return null; } })();
        list.unshift({
          id: `shelf-${Date.now()}-${Math.floor(Math.random() * 10000)}`,
          kind: stat && stat.isDirectory() ? 'folder' : 'file',
          name: path.basename(fp) || fp,
          path: fp,
          size: stat && stat.isFile() ? stat.size : 0,
          isDirectory: !!(stat && stat.isDirectory()),
          addedAt: Date.now()
        });
        existing.add(fp.toLowerCase());
      }
      store.setShelfItems(list.slice(0, 40));
      broadcastShelfState();
      return { items: store.state.shelfItems, pinned: !!store.state.settings.dynamicShelfPinned };
    });

    ipcMain.handle('shelf:remove-item', (_e, id) => {
      const list = (store.state.shelfItems || []).filter((i) => i.id !== id);
      store.setShelfItems(list);
      broadcastShelfState();
      return { items: store.state.shelfItems, pinned: !!store.state.settings.dynamicShelfPinned };
    });

    ipcMain.handle('shelf:clear', () => {
      store.setShelfItems([]);
      broadcastShelfState();
      return { items: [], pinned: !!store.state.settings.dynamicShelfPinned };
    });

    ipcMain.handle('shelf:set-pinned', (_e, pinned) => {
      store.updateSettings({ dynamicShelfPinned: !!pinned });
      broadcastShelfState();
      broadcastState();
      return { items: store.state.shelfItems || [], pinned: !!pinned };
    });

    ipcMain.on('shelf:start-drag', async (event, filePath) => {
      if (!filePath || !fs.existsSync(filePath)) return;
      try {
        let iconImg = nativeImage.createEmpty();
        try {
          const dataUrl = await getFileIconDataUrl(filePath);
          if (dataUrl) iconImg = nativeImage.createFromDataURL(dataUrl);
        } catch {}
        if (iconImg.isEmpty()) {
          try { iconImg = await app.getFileIcon(filePath, { size: 'normal' }); } catch {}
        }
        event.sender.startDrag({ file: filePath, icon: iconImg });
      } catch {}
    });

    // 8. Window Snap Zones IPCs
    ipcMain.handle('snap:open', () => openSnapOverlay());
    ipcMain.handle('snap:close', () => { closeSnapOverlay(); return true; });
    ipcMain.handle('snap:layouts', () => SNAP_LAYOUTS);
    ipcMain.handle('snap:set-layout', (_e, layoutId) => {
      if (SNAP_LAYOUTS[layoutId]) {
        store.updateSettings({ snapZonesLayoutId: layoutId });
        broadcastState();
      }
      return store.state.settings.snapZonesLayoutId;
    });

    ipcMain.handle('snap:select-zone', async (_e, payload = {}) => {
      const hwnd = Number(payload.hwnd || (activeSnapTarget && activeSnapTarget.hwnd) || 0);
      const display = (activeSnapTarget && activeSnapTarget.display) || screen.getPrimaryDisplay();
      const layoutId = payload.layoutId || store.state.settings.snapZonesLayoutId || 'halves';
      const gap = typeof store.state.settings.snapZonesGap === 'number' ? store.state.settings.snapZonesGap : 8;
      closeSnapOverlay();
      if (!hwnd) return { ok: false, error: 'Kein Zielfenster.' };

      let dipZone = payload.zone;
      if (!dipZone || typeof dipZone.width !== 'number') {
        const rects = computeZoneRects(display.workArea, layoutId, gap);
        dipZone = rects.find((z) => z.id === payload.zoneId || z.index === payload.zoneIndex) || rects[0];
      }
      if (!dipZone) return { ok: false, error: 'Zone nicht gefunden.' };

      const phys = screen.dipToScreenRect(null, {
        x: Math.round(dipZone.x),
        y: Math.round(dipZone.y),
        width: Math.round(dipZone.width),
        height: Math.round(dipZone.height)
      });

      const reqId = nextAppBarReqId();
      const rpcRes = await sendAppBarRpc(
        `SNAP ${reqId} ${hwnd} ${Math.round(phys.x)} ${Math.round(phys.y)} ${Math.round(phys.width)} ${Math.round(phys.height)} 1`,
        reqId,
        2500
      );
      if (rpcRes && rpcRes.ok) return rpcRes;
      return snapWindowToRect(hwnd, phys, { activate: true });
    });

    // 9. Screenshot & Clip Hub IPCs
    ipcMain.handle('screenshots:scan', async (_e, limit = 24) => {
      const customDirs = parseCustomScreenshotDirs();
      return scanMediaCaptures(customDirs, Math.max(4, Math.min(80, Number(limit) || 24)));
    });

    ipcMain.handle('screenshots:folders', () => discoverCaptureFolders(parseCustomScreenshotDirs()));
    ipcMain.handle('screenshots:copy-image', (_e, filePath) => copyImageToClipboard(filePath));
    ipcMain.handle('screenshots:clear-cache', () => clearThumbnailCache(app.getPath('userData')));
    ipcMain.handle('screenshots:pick-dir', async () => {
      const res = await dialog.showOpenDialog({
        title: 'Zusätzlichen Screenshot- oder Clip-Ordner wählen',
        properties: ['openDirectory']
      });
      if (res.canceled || !res.filePaths.length) return { ok: false, canceled: true };
      const picked = res.filePaths[0];
      const existing = parseCustomScreenshotDirs();
      if (!existing.some((d) => d.toLowerCase() === picked.toLowerCase())) {
        existing.push(picked);
        store.updateSettings({ screenshotCustomDirs: existing.join(';') });
        syncScreenshotWatcher();
        broadcastState();
      }
      return { ok: true, dir: picked, customDirs: existing };
    });
  }

  // =========================================================================
  // LIFECYCLE SYNC / START / STOP
  // =========================================================================
  async function syncAllModules(forceWallpaperRepin = false) {
    await syncPhoneSync();
    await syncWallpaperWindows(forceWallpaperRepin);
    syncWallpaperSlideshow();
    syncAutoThemeTimer();
    syncFolderPortalsAndRules();
    syncScreenshotWatcher();
    if (!store.state.settings.deskPulseActive) {
      hidePanelImmediate(shelfWindow, (v) => { shelfIsOpen = v; });
      hidePanelImmediate(aiAssistWindow, (v) => { aiAssistIsOpen = v; });
      closeSnapOverlay();
    }
  }

  async function stopAllModules() {
    if (autoThemeTimer) {
      clearInterval(autoThemeTimer);
      autoThemeTimer = null;
    }
    if (wallpaperSlideshowTimer) {
      clearInterval(wallpaperSlideshowTimer);
      wallpaperSlideshowTimer = null;
    }
    if (folderPortalManager) {
      try { folderPortalManager.stopAll(); } catch {}
    }
    if (desktopRulesWatcher) {
      try { desktopRulesWatcher.stop(); } catch {}
    }
    if (screenshotHubWatcher) {
      try { screenshotHubWatcher.stop(); } catch {}
    }
    if (phoneSyncServer && phoneSyncServer.running) {
      await phoneSyncServer.stop().catch(() => {});
    }
    stopRemoteInputProc();
    if (sleepTimerHandle) { clearTimeout(sleepTimerHandle); sleepTimerHandle = null; sleepTimerEndsAt = null; }
    hidePanelImmediate(shelfWindow, (v) => { shelfIsOpen = v; });
    closeSnapOverlay();
    await destroyAllWallpapers();
  }

  function stopAllModulesSync() {
    stopAudioMeter();
    stopRemoteInputProc();
    if (sleepTimerHandle) { clearTimeout(sleepTimerHandle); sleepTimerHandle = null; sleepTimerEndsAt = null; }
    if (voiceProc) { try { voiceProc.kill(); } catch {} voiceProc = null; }
    if (autoThemeTimer) {
      clearInterval(autoThemeTimer);
      autoThemeTimer = null;
    }
    if (wallpaperSlideshowTimer) {
      clearInterval(wallpaperSlideshowTimer);
      wallpaperSlideshowTimer = null;
    }
    if (folderPortalManager) { try { folderPortalManager.stopAll(); } catch {} }
    if (desktopRulesWatcher) { try { desktopRulesWatcher.stop(); } catch {} }
    if (screenshotHubWatcher) { try { screenshotHubWatcher.stop(); } catch {} }
    if (phoneSyncServer && phoneSyncServer.running) {
      try { phoneSyncServer.stop(); } catch {}
    }
    for (const win of wallpaperWindows.values()) {
      if (win && !win.isDestroyed()) {
        try { win.destroy(); } catch {}
      }
    }
    wallpaperWindows.clear();
  }

  function handleSettingsUpdate(patch) {
    const p = patch || {};
    const promises = [];
    if (
      p.phoneSyncEnabled !== undefined || p.phoneSyncPort !== undefined ||
      p.phoneSyncClipboard !== undefined || p.phoneSyncFileDrop !== undefined ||
      p.phoneSyncRemoteControl !== undefined || p.phoneSyncNotifications !== undefined ||
      p.phoneSyncDropTarget !== undefined || p.phoneSyncToken !== undefined
    ) {
      promises.push(syncPhoneSync());
    }
    if (
      p.liveWallpaperEnabled !== undefined || p.liveWallpaperId !== undefined ||
      p.liveWallpaperMonitor !== undefined || p.liveWallpaperSelectedMonitors !== undefined ||
      p.liveWallpaperPerMonitorMap !== undefined || p.liveWallpaperPauseFullscreen !== undefined ||
      p.liveWallpaperSlideshowMin !== undefined ||
      p.liveWallpaperDim !== undefined || p.audioVisualizerEnabled !== undefined ||
      p.audioVisualizerStyle !== undefined || p.audioVisualizerPosition !== undefined ||
      p.audioVisualizerHeight !== undefined || p.audioVisualizerOpacity !== undefined ||
      p.audioVisualizerSensitivity !== undefined || p.audioVisualizerColorMode !== undefined ||
      p.audioVisualizerCustomColor !== undefined || p.audioVisualizerSmoothing !== undefined ||
      p.audioVisualizerBarCount !== undefined || p.audioVisualizerGlow !== undefined ||
      p.audioVisualizerMirror !== undefined || p.accentColor !== undefined || p.themeId !== undefined
    ) {
      promises.push(syncWallpaperWindows(p.liveWallpaperMonitor !== undefined || p.liveWallpaperSelectedMonitors !== undefined));
      syncWallpaperSlideshow();
    }
    if (
      p.autoThemeWallpaperSync !== undefined || p.autoThemeScheduleEnabled !== undefined ||
      p.autoThemeDayHour !== undefined || p.autoThemeNightHour !== undefined ||
      p.autoThemeDayThemeId !== undefined || p.autoThemeNightThemeId !== undefined
    ) {
      syncAutoThemeTimer();
    }
    if (p.folderPortalsEnabled !== undefined || p.fenceRulesEnabled !== undefined) {
      syncFolderPortalsAndRules();
    }
    if (p.screenshotHubEnabled !== undefined || p.screenshotCustomDirs !== undefined) {
      syncScreenshotWatcher();
    }
    if (p.dynamicShelfEnabled === false) {
      closeShelfSmooth();
    }
    if (p.snapZonesEnabled === false) {
      closeSnapOverlay();
    }
    return Promise.all(promises);
  }

  function getOverlayWindows() {
    const list = [];
    if (shelfWindow && !shelfWindow.isDestroyed()) list.push(shelfWindow);
    if (aiAssistWindow && !aiAssistWindow.isDestroyed()) list.push(aiAssistWindow);
    if (snapOverlayWindow && !snapOverlayWindow.isDestroyed()) list.push(snapOverlayWindow);
    for (const w of wallpaperWindows.values()) {
      if (w && !w.isDestroyed()) list.push(w);
    }
    return list;
  }

  return {
    setupModuleIpc,
    syncAllModules,
    stopAllModules,
    stopAllModulesSync,
    handleSettingsUpdate,
    syncWallpaperWindows,
    setWallpaperPaused,
    broadcastMediaToWallpapers,
    onPcClipboardChanged,
    toggleShelf,
    closeShelfSmooth,
    toggleAiAssist,
    closeAiAssistSmooth,
    openSnapOverlay,
    closeSnapOverlay,
    getOverlayWindows
  };
}

module.exports = { createModulesManager };
