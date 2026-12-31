/**
 * DeskPulse Studio v3.0 — 1:1 Tauri v2 WebView2 UI Bridge
 *
 * Exposes the exact `window.deskpulse` API surface from `src/preload.js`
 * (all 160 methods + `on*` event listeners) over Tauri v2's `dp_invoke`,
 * `dp_send`, and `event.listen` primitives.
 *
 * Total no-op in Electron (where `window.deskpulse` is already exposed by
 * preload.js) or in non-Tauri browser contexts.
 */
(function () {
  'use strict';

  if (window.deskpulse || !window.__TAURI__ || !window.__TAURI__.core) return;

  const tauri = window.__TAURI__;
  const coreInvoke = tauri.core.invoke;
  const eventApi = tauri.event || null;

  const invoke = (channel, ...args) => coreInvoke('dp_invoke', { channel, args });

  const send = (channel, ...args) => {
    try {
      const p = coreInvoke('dp_send', { channel, args });
      if (p && typeof p.catch === 'function') p.catch(() => {});
    } catch {}
  };

  const getCurrentTauriWindow = () => {
    try {
      if (tauri.window && typeof tauri.window.getCurrentWindow === 'function') {
        return tauri.window.getCurrentWindow();
      }
      if (tauri.webviewWindow && typeof tauri.webviewWindow.getCurrentWebviewWindow === 'function') {
        return tauri.webviewWindow.getCurrentWebviewWindow();
      }
    } catch {}
    return null;
  };

  const listen = (eventName, callback, passPayload = true) => {
    const curWin = getCurrentTauriWindow();
    const listenerFn =
      curWin && typeof curWin.listen === 'function'
        ? (ev, cb) => curWin.listen(ev, cb)
        : eventApi && typeof eventApi.listen === 'function'
          ? (ev, cb) => eventApi.listen(ev, cb)
          : null;
    if (typeof callback !== 'function' || !listenerFn) {
      return () => {};
    }
    let unlistenFn = null;
    let disposed = false;

    listenerFn(eventName, (ev) => {
        if (disposed) return;
        try {
          if (passPayload) {
            callback(ev ? ev.payload : undefined);
          } else {
            callback();
          }
        } catch (err) {
          console.error('[DeskPulse Bridge] Listener error for ' + eventName + ':', err);
        }
      })
      .then((fn) => {
        if (disposed) {
          try { fn(); } catch {}
        } else {
          unlistenFn = fn;
        }
      })
      .catch((err) => {
        console.error('[DeskPulse Bridge] Failed to subscribe to ' + eventName + ':', err);
      });

    return () => {
      disposed = true;
      if (unlistenFn) {
        try { unlistenFn(); } catch {}
        unlistenFn = null;
      }
    };
  };

  const recentDroppedPathsByName = new Map();

  const deskpulseBridge = {
    getState: () => invoke('state:get'),
    updateSettings: (patch) => invoke('settings:update', patch),
    applyTheme: (themeId) => invoke('theme:apply', themeId),
    applyQuickSetup: (setupId, keepItems) => invoke('setup:apply', setupId, keepItems),

    // Fences
    createFence: (data) => invoke('fence:create', data),
    createFenceAtCursor: () => invoke('fence:create-at-cursor'),
    updateFence: (fenceId, patch) => invoke('fence:update', fenceId, patch),
    deleteFence: (fenceId) => invoke('fence:delete', fenceId),
    clearAllFences: () => invoke('fence:clear-all'),
    addItemsToFence: (fenceId, filePaths) => invoke('fence:add-items', fenceId, filePaths),
    removeItemFromFence: (fenceId, itemId) => invoke('fence:remove-item', fenceId, itemId),
    pickFilesForFence: (fenceId, pickFolders) => invoke('fence:pick-files', fenceId, pickFolders),
    importDesktopToFence: (fenceId) => invoke('fence:import-desktop', fenceId),
    toggleFencesVisible: () => invoke('fences:toggle-visible'),
    startDrawFence: () => invoke('fence:start-draw'),
    finishDrawFence: (rect) => invoke('fence:finish-draw', rect),
    cancelDrawFence: () => invoke('fence:cancel-draw'),
    setFenceBounds: (fenceId, bounds) => invoke('fence:set-bounds', fenceId, bounds),
    commitFenceBounds: (fenceId) => invoke('fence:commit-bounds', fenceId),
    setFenceRollUpExpanded: (fenceId, expanded) => invoke('fence:set-rollup-expanded', fenceId, !!expanded),
    startItemDrag: (fenceId, itemId, filePath) => send('fence:start-drag', fenceId, itemId, filePath),
    finishItemDrag: (fenceId, itemId, filePath, screenX, screenY) => invoke('fence:finish-drag', fenceId, itemId, filePath, screenX, screenY),
    moveItemBetweenFences: (fromFenceId, toFenceId, itemId) => invoke('fence:move-item', fromFenceId, toFenceId, itemId),
    pruneMissingFenceItems: () => invoke('fence:prune-missing'),

    // Desktop Widgets
    toggleWidget: (widgetId, enabled) => invoke('widget:toggle', widgetId, enabled),
    updateWidget: (widgetId, patch) => invoke('widget:update', widgetId, patch),
    setWidgetBounds: (widgetId, bounds) => invoke('widget:set-bounds', widgetId, bounds),
    commitWidgetBounds: (widgetId) => invoke('widget:commit-bounds', widgetId),
    getWeather: (city, force) => invoke('widget:weather', city, !!force),

    // Dock, Start Menu & Control Center
    addDockItems: (filePaths) => invoke('dock:add-items', filePaths),
    pickDockApp: () => invoke('dock:pick-app'),
    removeDockItem: (itemId) => invoke('dock:remove-item', itemId),
    reorderDockItems: (fromId, toId) => invoke('dock:reorder', fromId, toId),
    importWindowsTaskbarPins: () => invoke('dock:import-win-pins'),
    showDockAppMenu: (info) => invoke('dock:show-app-menu', info),
    showTaskbarMenu: () => invoke('dock:show-taskbar-menu'),
    showWinXMenu: () => invoke('dock:show-winx-menu'),
    toggleStartMenu: () => invoke('start-menu:toggle'),
    closeStartMenu: () => invoke('start-menu:close'),
    getStartMenuData: () => invoke('start-menu:data'),
    showStartAppMenu: (info) => invoke('start-menu:app-menu', info),
    toggleControlCenter: () => invoke('control-center:toggle'),
    closeControlCenter: () => invoke('control-center:close'),
    toggleTrayOverflow: (anchorX) => invoke('tray-overflow:toggle', anchorX),
    closeTrayOverflow: () => invoke('tray-overflow:close'),
    activateTrayApp: (appInfo) => invoke('tray-overflow:activate', appInfo),
    showTrayAppMenu: (appInfo) => invoke('tray-overflow:app-menu', appInfo),
    trayOverflowAction: (action, appInfo) => invoke('tray-overflow:action', action, appInfo),
    toggleSpotlight: () => invoke('spotlight:toggle'),
    closeSpotlight: () => invoke('spotlight:close'),
    toggleAiAssist: () => invoke('ai-assist:toggle'),
    openAiAssist: () => invoke('ai-assist:open').catch(() => invoke('ai-assist:toggle')),
    closeAiAssist: () => invoke('ai-assist:close'),
    showAprilWake: (payload) => invoke('april-wake:show', payload),
    updateAprilWake: (payload) => invoke('april-wake:update', payload),
    hideAprilWake: (immediate) => invoke('april-wake:hide', { immediate: !!immediate }),
    updaterGetVersion: () => invoke('updater:version'),
    updaterCheck: () => invoke('updater:check'),
    updaterDownloadAndInstall: (info) => invoke('updater:install', info),
    openExternalUrl: (url) => invoke('spotlight:open-url', url),
    copyToClipboard: (text) => invoke('spotlight:copy', text),

    // Studio Window Controls
    openStudio: (tab) => invoke('studio:open', tab),
    windowControl: (action) => invoke('window:control', action),
    killApp: () => invoke('app:kill'),

    // Master Mode Switch & Desktop Layout Backup
    toggleDeskPulseMode: (active) => invoke('system:toggle-deskpulse-mode', active),
    backupDesktopNow: () => invoke('system:backup-desktop'),
    restoreDesktopBackup: () => invoke('system:restore-desktop'),
    listBackups: () => invoke('backups:list'),
    createNamedBackup: (name) => invoke('backups:create', name),
    restoreNamedBackup: (backupId) => invoke('backups:restore', backupId),
    restoreBackup: (backupId) => invoke('backups:restore', backupId),
    deleteNamedBackup: (backupId) => invoke('backups:delete', backupId),
    setOriginalWindowsBackup: (backupId) => invoke('backups:set-original', backupId),

    // System & Files
    openPath: (targetPath) => invoke('system:open-path', targetPath),
    showInFolder: (targetPath) => invoke('system:show-in-folder', targetPath),
    getIcon: (filePath) => invoke('system:get-icon', filePath),
    getSystemStats: () => invoke('system:stats'),
    getProTelemetry: () => invoke('system:pro-telemetry'),
    getNetPingStats: () => invoke('system:net-ping'),
    getClipboardHistory: () => invoke('clipboard:list'),
    copyClipboardItem: (textOrId) => invoke('clipboard:copy', textOrId),
    pinClipboardItem: (id) => invoke('clipboard:pin', id),
    deleteClipboardItem: (id) => invoke('clipboard:delete', id),
    clearClipboardHistory: () => invoke('clipboard:clear'),
    getDiskStats: (force) => invoke('system:disk-stats', !!force),
    getMediaInfo: () => invoke('system:media-info'),
    getTrayApps: () => invoke('system:tray-apps'),
    getTrayStatus: () => invoke('system:tray-status'),
    getRunningApps: () => invoke('system:running-apps'),
    focusAppWindow: (hwnd) => invoke('system:focus-window', hwnd),
    toggleAppWindow: (hwnd) => invoke('system:toggle-window', hwnd),
    closeAppWindow: (hwnd) => invoke('system:close-window', hwnd),
    showWindowPicker: (payload) => invoke('window-picker:show', payload),
    hideWindowPicker: (immediate) => invoke('window-picker:hide', immediate),
    pickerHoverState: (hovered) => invoke('window-picker:hover', hovered),
    getMasterVolume: () => invoke('system:get-volume'),
    setMasterVolume: (percent) => invoke('system:set-volume', percent),
    getAudioState: () => invoke('system:audio-state'),
    toggleMasterMute: () => invoke('system:toggle-mute'),
    getBrightness: () => invoke('system:get-brightness'),
    setBrightness: (percent) => invoke('system:set-brightness', percent),
    mediaKey: (action) => invoke('system:media-key', action),
    systemAction: (action) => invoke('system:action', action),

    // 1. Smartphone-Sync (Local LAN)
    phoneSyncGetStatus: () => invoke('phone-sync:status'),
    phoneSyncStart: () => invoke('phone-sync:start'),
    phoneSyncStop: () => invoke('phone-sync:stop'),
    phoneSyncRegenerateToken: () => invoke('phone-sync:regen-token'),
    phoneSyncRingPhone: (message) => invoke('phone-sync:ring', message),
    phoneSyncShareFile: (filePath) => invoke('phone-sync:share-file', filePath),
    phoneSyncPickShareFile: () => invoke('phone-sync:pick-share-file'),
    phoneSyncUnshareFile: (id) => invoke('phone-sync:unshare-file', id),
    phoneSyncPushClipboard: (text) => invoke('phone-sync:push-clipboard', text),
    phoneSyncAllowFirewall: () => invoke('phone-sync:allow-firewall'),

    // 2. Smarte KI-Widgets & Sortier-Assistent
    aiAsk: (prompt, extraContext) => invoke('ai:ask', prompt, extraContext),
    aiAskAudio: (audioBase64, mimeType, extraContext) => invoke('ai:ask-audio', audioBase64, mimeType, extraContext),
    aiSetCallState: (active) => invoke('ai:set-call-state', active),
    aiTestConnection: (overrideSettings) => invoke('ai:test-connection', overrideSettings),
    aiVoiceListen: (timeoutSec) => invoke('ai:voice-listen', timeoutSec),
    aiTtsVoices: () => invoke('ai:tts-voices'),
    aiTtsSpeak: (text, opts) => invoke('ai:tts-speak', text, opts),
    aiClassifyDesktop: () => invoke('ai:classify-desktop'),
    aiApplySortPlan: (assignments) => invoke('ai:apply-sort-plan', assignments),
    aiCanUndoSort: () => invoke('ai:can-undo-sort'),
    aiUndoSort: () => invoke('ai:undo-sort'),
    aiGetContextSuggestions: () => invoke('ai:context-suggestions'),
    getAiHistory: () => invoke('ai:history-get'),
    clearAiHistory: () => invoke('ai:history-clear'),
    getAiMemories: () => invoke('ai:memories-get'),
    addAiMemory: (fact) => invoke('ai:memories-add', fact),
    deleteAiMemory: (id) => invoke('ai:memories-delete', id),
    clearAiMemories: () => invoke('ai:memories-clear'),

    // 3. Animierte Live-Wallpaper, Online-Bibliothek, Multi-Monitor & Audio-Visualizer
    wallpaperGetCatalog: () => invoke('wallpaper:catalog'),
    wallpaperGetMonitors: () => invoke('wallpaper:monitors'),
    wallpaperGetHistory: () => invoke('wallpaper:history'),
    wallpaperClearHistory: () => invoke('wallpaper:clear-history'),
    wallpaperBrowseOnline: (opts) => invoke('wallpaper:browse-online', opts),
    wallpaperSelect: (wallpaperIdOrItem, targetMonitorId) => invoke('wallpaper:select', wallpaperIdOrItem, targetMonitorId),
    wallpaperToggleMonitor: (monitorId, enabled) => invoke('wallpaper:toggle-monitor', monitorId, enabled),
    wallpaperImportCustom: (targetMonitorId) => invoke('wallpaper:import-custom', targetMonitorId),
    wallpaperDeleteCustom: (id) => invoke('wallpaper:delete-custom', id),
    wallpaperDownloadOnline: (idOrItem) => invoke('wallpaper:download', idOrItem),
    wallpaperClearCache: () => invoke('wallpaper:clear-cache'),

    // 4. Dynamische Auto-Themes
    autoThemeExtractNow: () => invoke('auto-theme:extract-now'),
    autoThemeEvaluateNow: () => invoke('auto-theme:evaluate-now'),

    // 5. Live-Ordner-Portals & Auto-Sort-Regeln
    portalGetPresets: () => invoke('portal:presets'),
    portalCreateFence: (opts) => invoke('portal:create', opts),
    portalPickFolder: () => invoke('portal:pick-folder'),
    portalRefresh: (fenceId) => invoke('portal:refresh', fenceId),
    rulesGetPresets: () => invoke('rules:presets'),
    rulesSave: (rules) => invoke('rules:save', rules),
    rulesRunNow: () => invoke('rules:run-now'),

    // 6. Per-App-Lautstärkemixer & Audio-Ausgabegeräte
    audioGetMixerState: () => invoke('audio:mixer-state'),
    audioSetDevice: (deviceId) => invoke('audio:set-device', deviceId),
    audioSetAppVolume: (pid, percent) => invoke('audio:set-app-volume', pid, percent),
    audioSetAppMute: (pid, muted) => invoke('audio:set-app-mute', pid, muted),

    // 7. Dynamic Shelf
    shelfToggle: () => invoke('shelf:toggle'),
    shelfClose: () => invoke('shelf:close'),
    shelfGetItems: () => invoke('shelf:get-items'),
    shelfAddItems: (filePaths) => invoke('shelf:add-items', filePaths),
    shelfAddText: (text, imageDataUrl) => invoke('shelf:add-text', text, imageDataUrl),
    shelfPickFiles: () => invoke('shelf:pick-files'),
    shelfRemoveItem: (id) => invoke('shelf:remove-item', id),
    shelfClear: () => invoke('shelf:clear'),
    shelfSetPinned: (pinned) => invoke('shelf:set-pinned', !!pinned),
    shelfStartDrag: (filePath) => send('shelf:start-drag', filePath),

    // 8. Multi-Monitor Fenster-Snap-Zonen
    snapOpenOverlay: () => invoke('snap:open'),
    closeSnapOverlay: () => invoke('snap:close'),
    snapGetLayouts: () => invoke('snap:layouts'),
    snapSelectZone: (payload) => invoke('snap:select-zone', payload),
    snapSetLayout: (layoutId) => invoke('snap:set-layout', layoutId),

    // 9. Screenshot- & NVIDIA-Clip-Hub
    screenshotsScan: (limit) => invoke('screenshots:scan', limit),
    screenshotsGetFolders: () => invoke('screenshots:folders'),
    screenshotsCopyImage: (filePath) => invoke('screenshots:copy-image', filePath),
    screenshotsClearCache: () => invoke('screenshots:clear-cache'),
    screenshotsPickCustomDir: () => invoke('screenshots:pick-dir'),

    // Drag & drop file path extractor (Tauri v2 fallback)
    getPathForFile: (file) => {
      if (!file) return '';
      if (typeof file === 'string') return file;
      if (typeof file.path === 'string' && file.path) return file.path;
      if (file.name && recentDroppedPathsByName.has(file.name)) {
        return recentDroppedPathsByName.get(file.name);
      }
      return file.webkitRelativePath || file.name || '';
    },

    // Subscriptions (all 25 live events)
    onStateChanged: (callback) => listen('state:changed', callback, true),
    onStudioNavigate: (callback) => listen('studio:navigate', callback, true),
    onDragPreviewUpdate: (callback) => listen('drag-preview:update', callback, true),
    onPanelOpen: (callback) => listen('panel:open', callback, false),
    onPanelClose: (callback) => listen('panel:close', callback, false),
    onPanelAnimateIn: (callback) => listen('panel:animate-in', callback, false),
    onWindowPickerData: (callback) => listen('window-picker:data', callback, true),
    onWindowPickerThumbnails: (callback) => listen('window-picker:thumbnails', callback, true),
    onWindowPickerState: (callback) => listen('window-picker:state', callback, true),
    onTrayRefresh: (callback) => listen('tray:refresh', callback, false),
    onForegroundChanged: (callback) => listen('system:fg-changed', callback, true),
    onMediaChanged: (callback) => listen('media:changed', callback, true),
    onClipboardChanged: (callback) => listen('clipboard:changed', callback, true),
    onPhoneSyncStatus: (callback) => listen('phone-sync:status-changed', callback, true),
    onWallpaperConfig: (callback) => listen('wallpaper:config', callback, true),
    onWallpaperPause: (callback) => listen('wallpaper:pause', callback, true),
    onWallpaperDownloadProgress: (callback) => listen('wallpaper:download-progress', callback, true),
    onWallpaperAudioLevel: (callback) => listen('wallpaper:audio-level', callback, true),
    onShelfChanged: (callback) => listen('shelf:changed', callback, true),
    onSnapOverlayData: (callback) => listen('snap:overlay-data', callback, true),
    onScreenshotsChanged: (callback) => listen('screenshots:changed', callback, true),
    onUpdaterProgress: (callback) => listen('updater:progress', callback, true),
    onAiCallState: (callback) => listen('ai:call-state', callback, true),
    onAiHistoryUpdated: (callback) => listen('ai:history-updated', callback, true),
    onAiMemoriesUpdated: (callback) => listen('ai:memories-updated', callback, true),
  };

  Object.defineProperty(window, 'deskpulse', {
    value: Object.freeze(deskpulseBridge),
    writable: false,
    configurable: false,
  });

  // Polyfill `-webkit-app-region: drag` for frameless Tauri v2 WebView2 windows
  const INTERACTIVE_TAGS = new Set(['BUTTON', 'INPUT', 'TEXTAREA', 'SELECT', 'OPTION', 'A', 'LABEL']);
  const isDragRegionTarget = (target) => {
    let el = target instanceof Element ? target : target && target.parentElement;
    if (!el) return false;
    // Never drag locked fences/widgets, explicit no-drag zones, or resize handles
    if (el.closest('.locked, [data-locked="true"], .no-drag, .resize-handle')) return false;
    while (el && el !== document.documentElement) {
      if (INTERACTIVE_TAGS.has(el.tagName) || el.isContentEditable) return false;
      if (el.classList && (el.classList.contains('locked') || el.classList.contains('resize-handle'))) {
        return false;
      }
      const style = window.getComputedStyle(el);
      const region = (style.getPropertyValue('-webkit-app-region') || style.getPropertyValue('app-region') || '').trim();
      if (region === 'no-drag') return false;
      if (region === 'drag') return true;
      el = el.parentElement;
    }
    return false;
  };

  document.addEventListener('mousedown', (e) => {
    if (e.button !== 0 || e.defaultPrevented) return;
    if (!isDragRegionTarget(e.target)) return;
    const win = getCurrentTauriWindow();
    if (!win) return;
    if (e.detail >= 2) {
      // Only maximize studio titlebar on double-click; fences/widgets handle their own dblclick
      const titlebar = e.target instanceof Element ? e.target.closest('.titlebar') : null;
      if (titlebar && e.detail === 2 && typeof win.toggleMaximize === 'function') {
        win.toggleMaximize().catch(() => {});
      }
      return;
    }
    if (typeof win.startDragging === 'function') {
      win.startDragging().catch(() => {});
    }
  });
})();
