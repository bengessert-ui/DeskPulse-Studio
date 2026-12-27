const { contextBridge, ipcRenderer, webUtils } = require('electron');

contextBridge.exposeInMainWorld('deskpulse', {
  getState: () => ipcRenderer.invoke('state:get'),
  updateSettings: (patch) => ipcRenderer.invoke('settings:update', patch),
  applyTheme: (themeId) => ipcRenderer.invoke('theme:apply', themeId),
  applyQuickSetup: (setupId, keepItems) => ipcRenderer.invoke('setup:apply', setupId, keepItems),

  // Fences
  createFence: (data) => ipcRenderer.invoke('fence:create', data),
  createFenceAtCursor: () => ipcRenderer.invoke('fence:create-at-cursor'),
  updateFence: (fenceId, patch) => ipcRenderer.invoke('fence:update', fenceId, patch),
  deleteFence: (fenceId) => ipcRenderer.invoke('fence:delete', fenceId),
  clearAllFences: () => ipcRenderer.invoke('fence:clear-all'),
  addItemsToFence: (fenceId, filePaths) => ipcRenderer.invoke('fence:add-items', fenceId, filePaths),
  removeItemFromFence: (fenceId, itemId) => ipcRenderer.invoke('fence:remove-item', fenceId, itemId),
  pickFilesForFence: (fenceId, pickFolders) => ipcRenderer.invoke('fence:pick-files', fenceId, pickFolders),
  importDesktopToFence: (fenceId) => ipcRenderer.invoke('fence:import-desktop', fenceId),
  toggleFencesVisible: () => ipcRenderer.invoke('fences:toggle-visible'),
  startDrawFence: () => ipcRenderer.invoke('fence:start-draw'),
  finishDrawFence: (rect) => ipcRenderer.invoke('fence:finish-draw', rect),
  cancelDrawFence: () => ipcRenderer.invoke('fence:cancel-draw'),
  setFenceBounds: (fenceId, bounds) => ipcRenderer.invoke('fence:set-bounds', fenceId, bounds),
  commitFenceBounds: (fenceId) => ipcRenderer.invoke('fence:commit-bounds', fenceId),
  setFenceRollUpExpanded: (fenceId, expanded) => ipcRenderer.invoke('fence:set-rollup-expanded', fenceId, !!expanded),
  startItemDrag: (payload) => ipcRenderer.send('fence:start-drag', payload),

  // Desktop Widgets
  toggleWidget: (widgetId, enabled) => ipcRenderer.invoke('widget:toggle', widgetId, enabled),
  updateWidget: (widgetId, patch) => ipcRenderer.invoke('widget:update', widgetId, patch),
  setWidgetBounds: (widgetId, bounds) => ipcRenderer.invoke('widget:set-bounds', widgetId, bounds),
  commitWidgetBounds: (widgetId) => ipcRenderer.invoke('widget:commit-bounds', widgetId),
  getWeather: (city, force) => ipcRenderer.invoke('widget:weather', city, !!force),

  // Dock, Start Menu & Control Center
  addDockItems: (filePaths) => ipcRenderer.invoke('dock:add-items', filePaths),
  pickDockApp: () => ipcRenderer.invoke('dock:pick-app'),
  removeDockItem: (itemId) => ipcRenderer.invoke('dock:remove-item', itemId),
  reorderDockItems: (fromId, toId) => ipcRenderer.invoke('dock:reorder', fromId, toId),
  importWindowsTaskbarPins: () => ipcRenderer.invoke('dock:import-win-pins'),
  showDockAppMenu: (info) => ipcRenderer.invoke('dock:show-app-menu', info),
  showTaskbarMenu: () => ipcRenderer.invoke('dock:show-taskbar-menu'),
  showWinXMenu: () => ipcRenderer.invoke('dock:show-winx-menu'),
  toggleStartMenu: () => ipcRenderer.invoke('start-menu:toggle'),
  closeStartMenu: () => ipcRenderer.invoke('start-menu:close'),
  getStartMenuData: () => ipcRenderer.invoke('start-menu:data'),
  showStartAppMenu: (info) => ipcRenderer.invoke('start-menu:app-menu', info),
  toggleControlCenter: () => ipcRenderer.invoke('control-center:toggle'),
  closeControlCenter: () => ipcRenderer.invoke('control-center:close'),
  toggleTrayOverflow: (anchorX) => ipcRenderer.invoke('tray-overflow:toggle', anchorX),
  closeTrayOverflow: () => ipcRenderer.invoke('tray-overflow:close'),
  activateTrayApp: (appInfo) => ipcRenderer.invoke('tray-overflow:activate', appInfo),
  showTrayAppMenu: (appInfo) => ipcRenderer.invoke('tray-overflow:app-menu', appInfo),
  toggleSpotlight: () => ipcRenderer.invoke('spotlight:toggle'),
  closeSpotlight: () => ipcRenderer.invoke('spotlight:close'),
  toggleAiAssist: () => ipcRenderer.invoke('ai-assist:toggle'),
  closeAiAssist: () => ipcRenderer.invoke('ai-assist:close'),
  updaterGetVersion: () => ipcRenderer.invoke('updater:version'),
  updaterCheck: () => ipcRenderer.invoke('updater:check'),
  updaterDownloadAndInstall: (info) => ipcRenderer.invoke('updater:install', info),
  openExternalUrl: (url) => ipcRenderer.invoke('spotlight:open-url', url),
  copyToClipboard: (text) => ipcRenderer.invoke('spotlight:copy', text),

  // Studio Window Controls
  openStudio: (tab) => ipcRenderer.invoke('studio:open', tab),
  windowControl: (action) => ipcRenderer.invoke('window:control', action),
  killApp: () => ipcRenderer.invoke('app:kill'),

  // Master Mode Switch & Desktop Layout Backup
  toggleDeskPulseMode: (active) => ipcRenderer.invoke('system:toggle-deskpulse-mode', active),
  backupDesktopNow: () => ipcRenderer.invoke('system:backup-desktop'),
  restoreDesktopBackup: () => ipcRenderer.invoke('system:restore-desktop'),
  listBackups: () => ipcRenderer.invoke('backups:list'),
  createNamedBackup: (name) => ipcRenderer.invoke('backups:create', name),
  restoreNamedBackup: (backupId) => ipcRenderer.invoke('backups:restore', backupId),
  deleteNamedBackup: (backupId) => ipcRenderer.invoke('backups:delete', backupId),
  setOriginalWindowsBackup: (backupId) => ipcRenderer.invoke('backups:set-original', backupId),

  // System & Files
  openPath: (targetPath) => ipcRenderer.invoke('system:open-path', targetPath),
  showInFolder: (targetPath) => ipcRenderer.invoke('system:show-in-folder', targetPath),
  getIcon: (filePath) => ipcRenderer.invoke('system:get-icon', filePath),
  getSystemStats: () => ipcRenderer.invoke('system:stats'),
  getProTelemetry: () => ipcRenderer.invoke('system:pro-telemetry'),
  getNetPingStats: () => ipcRenderer.invoke('system:net-ping'),
  getClipboardHistory: () => ipcRenderer.invoke('clipboard:list'),
  copyClipboardItem: (textOrId) => ipcRenderer.invoke('clipboard:copy', textOrId),
  pinClipboardItem: (id) => ipcRenderer.invoke('clipboard:pin', id),
  deleteClipboardItem: (id) => ipcRenderer.invoke('clipboard:delete', id),
  clearClipboardHistory: () => ipcRenderer.invoke('clipboard:clear'),
  getDiskStats: (force) => ipcRenderer.invoke('system:disk-stats', !!force),
  getMediaInfo: () => ipcRenderer.invoke('system:media-info'),
  getTrayApps: () => ipcRenderer.invoke('system:tray-apps'),
  getTrayStatus: () => ipcRenderer.invoke('system:tray-status'),
  getRunningApps: () => ipcRenderer.invoke('system:running-apps'),
  focusAppWindow: (hwnd) => ipcRenderer.invoke('system:focus-window', hwnd),
  toggleAppWindow: (hwnd) => ipcRenderer.invoke('system:toggle-window', hwnd),
  closeAppWindow: (hwnd) => ipcRenderer.invoke('system:close-window', hwnd),
  showWindowPicker: (payload) => ipcRenderer.invoke('window-picker:show', payload),
  hideWindowPicker: (immediate) => ipcRenderer.invoke('window-picker:hide', immediate),
  pickerHoverState: (hovered) => ipcRenderer.invoke('window-picker:hover', hovered),
  getMasterVolume: () => ipcRenderer.invoke('system:get-volume'),
  setMasterVolume: (percent) => ipcRenderer.invoke('system:set-volume', percent),
  getAudioState: () => ipcRenderer.invoke('system:audio-state'),
  toggleMasterMute: () => ipcRenderer.invoke('system:toggle-mute'),
  getBrightness: () => ipcRenderer.invoke('system:get-brightness'),
  setBrightness: (percent) => ipcRenderer.invoke('system:set-brightness', percent),
  mediaKey: (action) => ipcRenderer.invoke('system:media-key', action),
  systemAction: (action) => ipcRenderer.invoke('system:action', action),

  // 1. Smartphone-Sync (Local LAN)
  phoneSyncGetStatus: () => ipcRenderer.invoke('phone-sync:status'),
  phoneSyncStart: () => ipcRenderer.invoke('phone-sync:start'),
  phoneSyncStop: () => ipcRenderer.invoke('phone-sync:stop'),
  phoneSyncRegenerateToken: () => ipcRenderer.invoke('phone-sync:regen-token'),
  phoneSyncRingPhone: (message) => ipcRenderer.invoke('phone-sync:ring', message),
  phoneSyncShareFile: (filePath) => ipcRenderer.invoke('phone-sync:share-file', filePath),
  phoneSyncPickShareFile: () => ipcRenderer.invoke('phone-sync:pick-share-file'),
  phoneSyncUnshareFile: (id) => ipcRenderer.invoke('phone-sync:unshare-file', id),
  phoneSyncPushClipboard: (text) => ipcRenderer.invoke('phone-sync:push-clipboard', text),
  phoneSyncAllowFirewall: () => ipcRenderer.invoke('phone-sync:allow-firewall'),

  // 2. Smarte KI-Widgets & Sortier-Assistent (inkl. Neural-Stimme, Gemini Audio-STT, Vision & Hintergrund-Call)
  aiAsk: (prompt, extraContext) => ipcRenderer.invoke('ai:ask', prompt, extraContext),
  aiAskAudio: (audioBase64, mimeType, extraContext) => ipcRenderer.invoke('ai:ask-audio', audioBase64, mimeType, extraContext),
  aiSetCallState: (active) => ipcRenderer.invoke('ai:set-call-state', active),
  aiTestConnection: (overrideSettings) => ipcRenderer.invoke('ai:test-connection', overrideSettings),
  aiVoiceListen: (timeoutSec) => ipcRenderer.invoke('ai:voice-listen', timeoutSec),
  aiTtsVoices: () => ipcRenderer.invoke('ai:tts-voices'),
  aiTtsSpeak: (text, opts) => ipcRenderer.invoke('ai:tts-speak', text, opts),
  aiClassifyDesktop: () => ipcRenderer.invoke('ai:classify-desktop'),
  aiApplySortPlan: (assignments) => ipcRenderer.invoke('ai:apply-sort-plan', assignments),
  aiCanUndoSort: () => ipcRenderer.invoke('ai:can-undo-sort'),
  aiUndoSort: () => ipcRenderer.invoke('ai:undo-sort'),
  aiGetContextSuggestions: () => ipcRenderer.invoke('ai:context-suggestions'),

  // 3. Animierte Live-Wallpaper, Online-Bibliothek, Multi-Monitor & Audio-Visualizer
  wallpaperGetCatalog: () => ipcRenderer.invoke('wallpaper:catalog'),
  wallpaperGetMonitors: () => ipcRenderer.invoke('wallpaper:monitors'),
  wallpaperGetHistory: () => ipcRenderer.invoke('wallpaper:history'),
  wallpaperClearHistory: () => ipcRenderer.invoke('wallpaper:clear-history'),
  wallpaperBrowseOnline: (opts) => ipcRenderer.invoke('wallpaper:browse-online', opts),
  wallpaperSelect: (wallpaperIdOrItem, targetMonitorId) => ipcRenderer.invoke('wallpaper:select', wallpaperIdOrItem, targetMonitorId),
  wallpaperToggleMonitor: (monitorId, enabled) => ipcRenderer.invoke('wallpaper:toggle-monitor', monitorId, enabled),
  wallpaperImportCustom: (targetMonitorId) => ipcRenderer.invoke('wallpaper:import-custom', targetMonitorId),
  wallpaperDeleteCustom: (id) => ipcRenderer.invoke('wallpaper:delete-custom', id),
  wallpaperDownloadOnline: (idOrItem) => ipcRenderer.invoke('wallpaper:download', idOrItem),
  wallpaperClearCache: () => ipcRenderer.invoke('wallpaper:clear-cache'),

  // 4. Dynamische Auto-Themes
  autoThemeExtractNow: () => ipcRenderer.invoke('auto-theme:extract-now'),
  autoThemeEvaluateNow: () => ipcRenderer.invoke('auto-theme:evaluate-now'),

  // 5. Live-Ordner-Portals & Auto-Sort-Regeln
  portalGetPresets: () => ipcRenderer.invoke('portal:presets'),
  portalCreateFence: (opts) => ipcRenderer.invoke('portal:create', opts),
  portalPickFolder: () => ipcRenderer.invoke('portal:pick-folder'),
  portalRefresh: (fenceId) => ipcRenderer.invoke('portal:refresh', fenceId),
  rulesGetPresets: () => ipcRenderer.invoke('rules:presets'),
  rulesSave: (rules) => ipcRenderer.invoke('rules:save', rules),
  rulesRunNow: () => ipcRenderer.invoke('rules:run-now'),

  // 6. Per-App-Lautstärkemixer & Audio-Ausgabegeräte
  audioGetMixerState: () => ipcRenderer.invoke('audio:mixer-state'),
  audioSetDevice: (deviceId) => ipcRenderer.invoke('audio:set-device', deviceId),
  audioSetAppVolume: (pid, percent) => ipcRenderer.invoke('audio:set-app-volume', pid, percent),
  audioSetAppMute: (pid, muted) => ipcRenderer.invoke('audio:set-app-mute', pid, muted),

  // 7. Dynamic Shelf
  shelfToggle: () => ipcRenderer.invoke('shelf:toggle'),
  shelfClose: () => ipcRenderer.invoke('shelf:close'),
  shelfGetItems: () => ipcRenderer.invoke('shelf:get-items'),
  shelfAddItems: (filePaths) => ipcRenderer.invoke('shelf:add-items', filePaths),
  shelfAddText: (text, imageDataUrl) => ipcRenderer.invoke('shelf:add-text', text, imageDataUrl),
  shelfPickFiles: () => ipcRenderer.invoke('shelf:pick-files'),
  shelfRemoveItem: (id) => ipcRenderer.invoke('shelf:remove-item', id),
  shelfClear: () => ipcRenderer.invoke('shelf:clear'),
  shelfSetPinned: (pinned) => ipcRenderer.invoke('shelf:set-pinned', !!pinned),
  shelfStartDrag: (filePath) => ipcRenderer.send('shelf:start-drag', filePath),

  // 8. Multi-Monitor Fenster-Snap-Zonen
  snapOpenOverlay: () => ipcRenderer.invoke('snap:open'),
  closeSnapOverlay: () => ipcRenderer.invoke('snap:close'),
  snapGetLayouts: () => ipcRenderer.invoke('snap:layouts'),
  snapSelectZone: (payload) => ipcRenderer.invoke('snap:select-zone', payload),
  snapSetLayout: (layoutId) => ipcRenderer.invoke('snap:set-layout', layoutId),

  // 9. Screenshot- & NVIDIA-Clip-Hub
  screenshotsScan: (limit) => ipcRenderer.invoke('screenshots:scan', limit),
  screenshotsGetFolders: () => ipcRenderer.invoke('screenshots:folders'),
  screenshotsCopyImage: (filePath) => ipcRenderer.invoke('screenshots:copy-image', filePath),
  screenshotsClearCache: () => ipcRenderer.invoke('screenshots:clear-cache'),
  screenshotsPickCustomDir: () => ipcRenderer.invoke('screenshots:pick-dir'),

  // Electron 45+ drag & drop file path extractor
  getPathForFile: (file) => {
    try {
      return webUtils.getPathForFile(file);
    } catch {
      return file.path || '';
    }
  },

  // Subscriptions
  onStateChanged: (callback) => {
    const handler = (_event, state) => callback(state);
    ipcRenderer.on('state:changed', handler);
    return () => ipcRenderer.removeListener('state:changed', handler);
  },
  onStudioNavigate: (callback) => {
    const handler = (_event, tab) => callback(tab);
    ipcRenderer.on('studio:navigate', handler);
    return () => ipcRenderer.removeListener('studio:navigate', handler);
  },
  onDragPreviewUpdate: (callback) => {
    const handler = (_event, payload) => callback(payload);
    ipcRenderer.on('drag-preview:update', handler);
    return () => ipcRenderer.removeListener('drag-preview:update', handler);
  },
  onPanelOpen: (callback) => {
    const handler = () => callback();
    ipcRenderer.on('panel:open', handler);
    return () => ipcRenderer.removeListener('panel:open', handler);
  },
  onPanelClose: (callback) => {
    const handler = () => callback();
    ipcRenderer.on('panel:close', handler);
    return () => ipcRenderer.removeListener('panel:close', handler);
  },
  onPanelAnimateIn: (callback) => {
    const handler = () => callback();
    ipcRenderer.on('panel:animate-in', handler);
    return () => ipcRenderer.removeListener('panel:animate-in', handler);
  },
  onWindowPickerData: (callback) => {
    const handler = (_event, payload) => callback(payload);
    ipcRenderer.on('window-picker:data', handler);
    return () => ipcRenderer.removeListener('window-picker:data', handler);
  },
  onWindowPickerThumbnails: (callback) => {
    const handler = (_event, payload) => callback(payload);
    ipcRenderer.on('window-picker:thumbnails', handler);
    return () => ipcRenderer.removeListener('window-picker:thumbnails', handler);
  },
  onWindowPickerState: (callback) => {
    const handler = (_event, payload) => callback(payload);
    ipcRenderer.on('window-picker:state', handler);
    return () => ipcRenderer.removeListener('window-picker:state', handler);
  },
  onTrayRefresh: (callback) => {
    const handler = () => callback();
    ipcRenderer.on('tray:refresh', handler);
    return () => ipcRenderer.removeListener('tray:refresh', handler);
  },
  onForegroundChanged: (callback) => {
    const handler = (_event, hwnd) => callback(hwnd);
    ipcRenderer.on('system:fg-changed', handler);
    return () => ipcRenderer.removeListener('system:fg-changed', handler);
  },
  onMediaChanged: (callback) => {
    const handler = (_event, info) => callback(info);
    ipcRenderer.on('media:changed', handler);
    return () => ipcRenderer.removeListener('media:changed', handler);
  },
  onClipboardChanged: (callback) => {
    const handler = (_event, items) => callback(items);
    ipcRenderer.on('clipboard:changed', handler);
    return () => ipcRenderer.removeListener('clipboard:changed', handler);
  },
  onPhoneSyncStatus: (callback) => {
    const handler = (_event, status) => callback(status);
    ipcRenderer.on('phone-sync:status-changed', handler);
    return () => ipcRenderer.removeListener('phone-sync:status-changed', handler);
  },
  onWallpaperConfig: (callback) => {
    const handler = (_event, cfg) => callback(cfg);
    ipcRenderer.on('wallpaper:config', handler);
    return () => ipcRenderer.removeListener('wallpaper:config', handler);
  },
  onWallpaperPause: (callback) => {
    const handler = (_event, paused) => callback(paused);
    ipcRenderer.on('wallpaper:pause', handler);
    return () => ipcRenderer.removeListener('wallpaper:pause', handler);
  },
  onWallpaperDownloadProgress: (callback) => {
    const handler = (_event, info) => callback(info);
    ipcRenderer.on('wallpaper:download-progress', handler);
    return () => ipcRenderer.removeListener('wallpaper:download-progress', handler);
  },
  onWallpaperAudioLevel: (callback) => {
    const handler = (_event, lvl) => callback(lvl);
    ipcRenderer.on('wallpaper:audio-level', handler);
    return () => ipcRenderer.removeListener('wallpaper:audio-level', handler);
  },
  onShelfChanged: (callback) => {
    const handler = (_event, payload) => callback(payload);
    ipcRenderer.on('shelf:changed', handler);
    return () => ipcRenderer.removeListener('shelf:changed', handler);
  },
  onSnapOverlayData: (callback) => {
    const handler = (_event, payload) => callback(payload);
    ipcRenderer.on('snap:overlay-data', handler);
    return () => ipcRenderer.removeListener('snap:overlay-data', handler);
  },
  onScreenshotsChanged: (callback) => {
    const handler = (_event, items) => callback(items);
    ipcRenderer.on('screenshots:changed', handler);
    return () => ipcRenderer.removeListener('screenshots:changed', handler);
  },
  onUpdaterProgress: (callback) => {
    const handler = (_event, info) => callback(info);
    ipcRenderer.on('updater:progress', handler);
    return () => ipcRenderer.removeListener('updater:progress', handler);
  },
  onAiCallState: (callback) => {
    const handler = (_event, info) => callback(info);
    ipcRenderer.on('ai:call-state', handler);
    return () => ipcRenderer.removeListener('ai:call-state', handler);
  }
});
