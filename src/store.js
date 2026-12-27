const fs = require('fs');
const path = require('path');
const { app } = require('electron');
const { scanWindowsTaskbarPins, scanWindowsTaskbarPinsAsync } = require('./system-utils');

const THEMES = {
  'glass-dark': {
    id: 'glass-dark',
    name: 'Frosted Glass',
    description: 'Modernes dunkles Milchglas mit klarem Cyan-Akzent',
    mode: 'dark',
    accentColor: '#38bdf8',
    surfaceBg: '15, 23, 42',
    headerBg: '30, 41, 59',
    textColor: '#f8fafc',
    mutedText: '#94a3b8',
    borderColor: 'rgba(255, 255, 255, 0.14)',
    opacity: 0.72,
    borderRadius: 16,
    blurIntensity: 18,
    glow: '0 8px 32px rgba(0, 0, 0, 0.45)'
  },
  'midnight-neon': {
    id: 'midnight-neon',
    name: 'Midnight Neon',
    description: 'Tiefes Obsidian mit violettem Studio-Glow',
    mode: 'dark',
    accentColor: '#a855f7',
    surfaceBg: '10, 10, 20',
    headerBg: '24, 16, 46',
    textColor: '#f5f3ff',
    mutedText: '#a78bfa',
    borderColor: 'rgba(168, 85, 247, 0.42)',
    opacity: 0.82,
    borderRadius: 18,
    blurIntensity: 20,
    glow: '0 0 24px rgba(168, 85, 247, 0.25), 0 12px 32px rgba(0, 0, 0, 0.6)'
  },
  'minimal-clean': {
    id: 'minimal-clean',
    name: 'Minimal Clean',
    description: 'Schlichtes dunkles Matt-Design mit feinen Linien',
    mode: 'dark',
    accentColor: '#10b981',
    surfaceBg: '20, 22, 26',
    headerBg: '28, 31, 36',
    textColor: '#f1f5f9',
    mutedText: '#9ca3af',
    borderColor: 'rgba(255, 255, 255, 0.08)',
    opacity: 0.88,
    borderRadius: 10,
    blurIntensity: 8,
    glow: '0 6px 20px rgba(0, 0, 0, 0.35)'
  },
  'nordic-light': {
    id: 'nordic-light',
    name: 'Nordic Light',
    description: 'Helles skandinavisches Glas-Design für helle Wallpaper',
    mode: 'light',
    accentColor: '#2563eb',
    surfaceBg: '244, 247, 252',
    headerBg: '255, 255, 255',
    textColor: '#0f172a',
    mutedText: '#475569',
    borderColor: 'rgba(15, 23, 42, 0.12)',
    opacity: 0.78,
    borderRadius: 16,
    blurIntensity: 20,
    glow: '0 8px 28px rgba(15, 23, 42, 0.14)'
  },
  'studio-warm': {
    id: 'studio-warm',
    name: 'Studio Amber',
    description: 'Warmes dunkles Graphit mit modernem Bernstein-Akzent',
    mode: 'dark',
    accentColor: '#f97316',
    surfaceBg: '24, 20, 18',
    headerBg: '38, 30, 26',
    textColor: '#fff7ed',
    mutedText: '#d6b8a2',
    borderColor: 'rgba(249, 115, 22, 0.28)',
    opacity: 0.80,
    borderRadius: 14,
    blurIntensity: 14,
    glow: '0 8px 30px rgba(0, 0, 0, 0.5)'
  },
  'cyberpunk-neon': {
    id: 'cyberpunk-neon',
    name: 'Cyberpunk Neon',
    description: 'Tiefes Mitternachts-Violett mit elektrischem Neon-Pink & Cyber-Glow',
    mode: 'dark',
    accentColor: '#f43f5e',
    surfaceBg: '12, 10, 28',
    headerBg: '26, 14, 46',
    textColor: '#fdf2f8',
    mutedText: '#f9a8d4',
    borderColor: 'rgba(244, 63, 94, 0.42)',
    opacity: 0.80,
    borderRadius: 16,
    blurIntensity: 20,
    glow: '0 0 26px rgba(244, 63, 94, 0.30), 0 0 12px rgba(139, 92, 246, 0.22), 0 12px 32px rgba(0, 0, 0, 0.65)'
  },
  'emerald-carbon': {
    id: 'emerald-carbon',
    name: 'Emerald Carbon',
    description: 'Stealth-Mattschwarz mit präzisem Smaragdgrün-Akzent im Gaming-Look',
    mode: 'dark',
    accentColor: '#22c55e',
    surfaceBg: '11, 14, 13',
    headerBg: '18, 24, 21',
    textColor: '#f0fdf4',
    mutedText: '#86efac',
    borderColor: 'rgba(34, 197, 94, 0.32)',
    opacity: 0.86,
    borderRadius: 12,
    blurIntensity: 12,
    glow: '0 0 22px rgba(34, 197, 94, 0.22), 0 10px 28px rgba(0, 0, 0, 0.6)'
  },
  'obsidian-oled': {
    id: 'obsidian-oled',
    name: 'Obsidian OLED',
    description: 'Ultra-minimales tiefes OLED-Schwarz mit klarem Eisweiß-Akzent',
    mode: 'dark',
    accentColor: '#e2e8f0',
    surfaceBg: '4, 6, 10',
    headerBg: '10, 13, 18',
    textColor: '#f8fafc',
    mutedText: '#94a3b8',
    borderColor: 'rgba(226, 232, 240, 0.16)',
    opacity: 0.92,
    borderRadius: 12,
    blurIntensity: 10,
    glow: '0 8px 28px rgba(0, 0, 0, 0.78)'
  }
};

const QUICK_SETUPS = [
  {
    id: 'creator-pro',
    name: 'Creator & Gaming Studio',
    badge: 'Beliebt',
    description: 'Midnight-Neon-Look mit 3 Kacheln für Games, Streaming & Projekte + schwebendem Dock.',
    themeId: 'midnight-neon',
    dockPosition: 'bottom',
    dockSize: 'normal',
    fences: [
      { title: 'Programme & Games', x: 36, y: 40, width: 320, height: 280 },
      { title: 'Streaming & Tools', x: 36, y: 344, width: 320, height: 260 },
      { title: 'Ordner & Projekte', x: 380, y: 40, width: 320, height: 280 }
    ]
  },
  {
    id: 'glass-workspace',
    name: 'Modern Glass Workspace',
    badge: 'Windows 11',
    description: 'Elegantes Frosted-Glass-Design mit 3 aufgeräumten Kacheln und Glas-Dock.',
    themeId: 'glass-dark',
    dockPosition: 'bottom',
    dockSize: 'normal',
    fences: [
      { title: 'Schnellzugriff', x: 40, y: 44, width: 310, height: 250 },
      { title: 'Apps', x: 40, y: 318, width: 310, height: 270 },
      { title: 'Dateien & Medien', x: 374, y: 44, width: 310, height: 250 }
    ]
  },
  {
    id: 'clean-minimal',
    name: 'Ultra Clean Minimal',
    badge: 'Fokus',
    description: 'Schlichte dunkle Kacheln mit kompaktem Dock – maximal viel freier Desktop.',
    themeId: 'minimal-clean',
    dockPosition: 'bottom',
    dockSize: 'compact',
    fences: [
      { title: 'Wichtigstes', x: 40, y: 44, width: 290, height: 240 },
      { title: 'Ablage', x: 40, y: 308, width: 290, height: 240 }
    ]
  },
  {
    id: 'nordic-bright',
    name: 'Nordic Light',
    badge: 'Hell',
    description: 'Luftiges helles Milchglas mit 2 offenen Kategorien und sauberem Dock.',
    themeId: 'nordic-light',
    dockPosition: 'bottom',
    dockSize: 'normal',
    fences: [
      { title: 'Arbeitsbereich', x: 44, y: 44, width: 320, height: 260 },
      { title: 'Favoriten', x: 388, y: 44, width: 320, height: 260 }
    ]
  }
];

function getDefaultPinnedApps() {
  const realPins = scanWindowsTaskbarPins();
  if (realPins.length > 0) {
    return realPins;
  }
  const windir = process.env.WINDIR || 'C:\\Windows';
  return [
    {
      id: 'pin-explorer',
      name: 'Explorer',
      path: path.join(windir, 'explorer.exe')
    },
    {
      id: 'pin-notepad',
      name: 'Editor',
      path: path.join(windir, 'System32', 'notepad.exe')
    },
    {
      id: 'pin-calc',
      name: 'Rechner',
      path: path.join(windir, 'System32', 'calc.exe')
    },
    {
      id: 'pin-cmd',
      name: 'Terminal',
      path: path.join(windir, 'System32', 'cmd.exe')
    }
  ];
}

const WIDGET_CATALOG = [
  {
    id: 'clock',
    type: 'clock',
    title: 'Uhr & Datum',
    description: 'Digital-, Analog-Glas- oder Minimal-Uhr mit Datum, Kalenderwoche (KW) & Begrüßung.',
    minWidth: 220,
    minHeight: 130,
    defaultBounds: { x: 1520, y: 40, width: 320, height: 176 }
  },
  {
    id: 'sysmon',
    type: 'sysmon',
    title: 'System-Monitor Pro',
    description: 'Live CPU, GPU (Temp/VRAM/Watt), RAM, Netzwerk-Speed, Speicher & Prozesse mit SVG-Graphen.',
    minWidth: 280,
    minHeight: 300,
    defaultBounds: { x: 1500, y: 232, width: 356, height: 372 }
  },
  {
    id: 'media',
    type: 'media',
    title: 'Medien-Player',
    description: 'Live Now-Playing (Spotify, Browser & Player), Equalizer, Steuerung & Lautstärke.',
    minWidth: 260,
    minHeight: 156,
    defaultBounds: { x: 1520, y: 620, width: 336, height: 192 }
  },
  {
    id: 'notes',
    type: 'notes',
    title: 'Notizen & To-Do',
    description: 'Farbcodierte Desktop-Notizen & Checkliste mit Fortschrittsbalken und Auto-Save.',
    minWidth: 260,
    minHeight: 210,
    defaultBounds: { x: 1520, y: 828, width: 336, height: 288 }
  },
  {
    id: 'weather',
    type: 'weather',
    title: 'Wetter',
    description: 'Dynamischer Wetter-Look mit Gefühlter Temperatur, 3-Tage-Vorschau & Stadt-Wechsel.',
    minWidth: 260,
    minHeight: 224,
    defaultBounds: { x: 1168, y: 40, width: 336, height: 244 }
  },
  {
    id: 'calendar',
    type: 'calendar',
    title: 'Monatskalender',
    description: 'Interaktiver deutscher Monatskalender mit Kalenderwochen (KW) & Heute-Button.',
    minWidth: 260,
    minHeight: 248,
    defaultBounds: { x: 1168, y: 300, width: 336, height: 296 }
  },
  {
    id: 'pomodoro',
    type: 'pomodoro',
    title: 'Fokus-Timer & Stoppuhr',
    description: 'Pomodoro-Timer (25/5/15m + Custom) mit SVG-Fortschrittsring, Signalton & Stoppuhr.',
    minWidth: 256,
    minHeight: 250,
    defaultBounds: { x: 1168, y: 612, width: 336, height: 286 }
  },
  {
    id: 'storage',
    type: 'storage',
    title: 'Laufwerke & Speicher',
    description: 'Live-Übersicht aller lokalen Laufwerke (C:, D:, ...) mit Warn-Anzeige & 1-Klick-Explorer.',
    minWidth: 250,
    minHeight: 150,
    defaultBounds: { x: 816, y: 40, width: 336, height: 216 }
  },
  {
    id: 'quickactions',
    type: 'quickactions',
    title: 'Schnell-Aktionen',
    description: 'Kompaktes Kommandodeck für Screenshot, Task-Manager, Clean Desktop, Rechner & Sperren.',
    minWidth: 260,
    minHeight: 180,
    defaultBounds: { x: 816, y: 272, width: 336, height: 224 }
  },
  {
    id: 'clipboard',
    type: 'clipboard',
    title: 'Zwischenablage-Verlauf',
    description: 'Speichert die letzten 15 kopierten Texte mit 1-Klick-Kopie, Anpinnen & schnellem Leeren.',
    minWidth: 260,
    minHeight: 210,
    defaultBounds: { x: 816, y: 512, width: 336, height: 296 }
  },
  {
    id: 'netping',
    type: 'netping',
    title: 'Gaming-Ping & Netzwerk',
    description: 'Live Download/Upload-Sparkline, Gaming-Ping (1.1.1.1 & 8.8.8.8), Jitter & Paketverlust.',
    minWidth: 270,
    minHeight: 250,
    defaultBounds: { x: 464, y: 40, width: 336, height: 276 }
  },
  {
    id: 'ai-assistant',
    type: 'ai-assistant',
    title: 'KI-Assistent & Sortierer',
    description: 'Schnellfragen, Zwischenablage-Analyse, Kontext-Shortcuts & 1-Klick-Desktop-Sortier-Assistent.',
    minWidth: 280,
    minHeight: 250,
    defaultBounds: { x: 464, y: 332, width: 344, height: 310 }
  },
  {
    id: 'phone-sync',
    type: 'phone-sync',
    title: 'Smartphone-Sync & QR',
    description: 'Lokaler WLAN-Sync per QR-Code inkl. Android-APK Download, Zwischenablage, Datei-Drop & Handy anklingeln.',
    minWidth: 280,
    minHeight: 310,
    defaultBounds: { x: 464, y: 658, width: 348, height: 390 }
  },
  {
    id: 'screenshot-hub',
    type: 'screenshot-hub',
    title: 'Screenshot- & Clip-Hub',
    description: 'Große HD-Vorschau für Windows-Screenshots & NVIDIA-Clips mit 1-Klick-Kopie, Lightbox & Drag-Out.',
    minWidth: 300,
    minHeight: 280,
    defaultBounds: { x: 816, y: 824, width: 390, height: 360 }
  }
];

function createDefaultWidgets() {
  return WIDGET_CATALOG.map((meta) => ({
    id: `widget-${meta.id}`,
    type: meta.type,
    title: meta.title,
    enabled: false,
    x: meta.defaultBounds.x,
    y: meta.defaultBounds.y,
    width: meta.defaultBounds.width,
    height: meta.defaultBounds.height,
    locked: false,
    opacityOverride: null,
    accentOverride: null,
    config:
      meta.type === 'clock'
        ? { style: 'modern-digital', showSeconds: true, use24h: true, showGreeting: true, showWeek: true }
        : meta.type === 'sysmon'
          ? { viewMode: 'sparkline' }
          : meta.type === 'notes'
            ? { text: '', todos: [], noteAccent: 'cyan' }
            : meta.type === 'weather'
              ? { city: 'Berlin', unit: 'C' }
              : meta.type === 'calendar'
                ? { showWeekNumbers: true }
                : meta.type === 'pomodoro'
                  ? { focusMin: 25, shortBreakMin: 5, longBreakMin: 15, soundEnabled: true }
                  : meta.type === 'storage'
                    ? { warnThreshold: 85 }
                    : {}
  }));
}

function createDefaultConfig() {
  const baseTheme = THEMES['glass-dark'];
  return {
    version: 1,
    settings: {
      themeId: baseTheme.id,
      accentColor: baseTheme.accentColor,
      opacity: baseTheme.opacity,
      borderRadius: baseTheme.borderRadius,
      blurIntensity: baseTheme.blurIntensity,
      animationStyle: 'fluid',
      animationSpeed: 1,
      animWindowOpen: true,
      animHoverEffects: true,
      animStagger: true,
      iconSize: 40,
      fontScale: 1,
      fencesVisible: true,
      fencesLocked: false,
      snapToGrid: true,
      snapToFences: true,
      gridSize: 16,
      deskPulseActive: true,
      lastDesktopBackup: null,
      originalWindowsBackupId: null,
      dockEnabled: true,
      replaceWindowsTaskbar: true,
      reserveTaskbarSpace: true,
      hideDockInFullscreen: true,
      gamingMode: false,
      dockStyle: 'full',
      dockAlign: 'center',
      startMenuAlign: 'left',
      dockPosition: 'bottom',
      dockSize: 'large',
      desktopContextMenu: true,
      directContextMenu: false,
      showSystemStats: true,
      launchAtStartup: false,
      startInTray: true,
      hotkeyToggleFences: 'Alt+D',
      hotkeyDrawFence: 'Alt+N',
      hotkeyControlCenter: 'Alt+C',
      hotkeySpotlight: 'Alt+Space',
      hotkeyShelf: 'Alt+S',
      hotkeySnap: 'Alt+Z',
      hotkeyAiAssist: 'Alt+A',
      dockShowAiAssist: true,
      autoCheckUpdates: true,

      // 1. Smartphone-Sync (Local LAN)
      phoneSyncEnabled: false,
      phoneSyncPort: 47821,
      phoneSyncToken: '',
      phoneSyncClipboard: true,
      phoneSyncFileDrop: true,
      phoneSyncRemoteControl: true,
      phoneSyncNotifications: true,
      phoneSyncDropTarget: 'desktop',

      // 2. Smarte KI-Widgets & Desktop-Sortier-Assistent
      aiEnabled: true,
      aiProvider: 'local',
      aiApiKey: '',
      aiEndpoint: '',
      aiModel: 'gemini-flash-latest',
      aiContextSuggestions: true,
      aiScreenVisionDefault: true,
      aiTtsVoice: 'auto',
      aiTtsRate: 1.04,

      // 3. Animierte Live-Wallpaper & Audio-Visualizer
      liveWallpaperEnabled: false,
      liveWallpaperId: 'online-cyberpunk-tokyo-rain',
      liveWallpaperMonitor: 'primary',
      liveWallpaperSelectedMonitors: '',
      liveWallpaperPerMonitorMap: '',
      liveWallpaperPerIndexMap: '',
      liveWallpaperPauseFullscreen: true,
      liveWallpaperSlideshowMin: 0,
      liveWallpaperDim: 0.08,
      audioVisualizerEnabled: false,
      audioVisualizerStyle: 'bars',
      audioVisualizerPosition: 'bottom',
      audioVisualizerHeight: 220,
      audioVisualizerOpacity: 0.9,
      audioVisualizerSensitivity: 1.35,
      audioVisualizerColorMode: 'accent',
      audioVisualizerCustomColor: '#38bdf8',
      audioVisualizerSmoothing: 0.55,
      audioVisualizerBarCount: 64,
      audioVisualizerGlow: 16,
      audioVisualizerMirror: false,

      // 4. Dynamische Auto-Themes (Tag/Nacht & Wallpaper-Sync)
      autoThemeWallpaperSync: false,
      autoThemeScheduleEnabled: false,
      autoThemeDayHour: 7,
      autoThemeNightHour: 19,
      autoThemeDayThemeId: 'nordic-light',
      autoThemeNightThemeId: 'obsidian-oled',

      // 5. Live-Ordner-Portals & Auto-Sort-Regeln
      folderPortalsEnabled: true,
      fenceRulesEnabled: false,

      // 6. Per-App-Lautstärkemixer & Audio-Geräte-Wechsler
      perAppMixerEnabled: true,
      audioDeviceSwitcherEnabled: true,

      // 7. Dynamic Shelf
      dynamicShelfEnabled: false,
      dynamicShelfPinned: false,

      // 8. Multi-Monitor Fenster-Snap-Zonen
      snapZonesEnabled: true,
      snapZonesLayoutId: 'halves',
      snapZonesGap: 8,

      // 9. Automatischer Screenshot- & NVIDIA-Clip-Hub
      screenshotHubEnabled: true,
      screenshotCustomDirs: ''
    },
    fences: [],
    fenceRules: [],
    shelfItems: [],
    wallpaperHistory: [],
    widgets: createDefaultWidgets(),
    dockItems: getDefaultPinnedApps()
  };
}

class ConfigStore {
  constructor() {
    this.configPath = path.join(app.getPath('userData'), 'deskpulse-config.json');
    this.state = this.load();
  }

  load() {
    const mergeParsed = (parsed) => {
      const defaults = createDefaultConfig();
      const savedWidgets = Array.isArray(parsed.widgets) ? parsed.widgets : [];
      const savedMap = new Map(savedWidgets.map((w) => [w.id, w]));
      const mergedWidgets = defaults.widgets.map((def) => {
        const existing = savedMap.get(def.id);
        return existing
          ? { ...def, ...existing, config: { ...(def.config || {}), ...(existing.config || {}) } }
          : def;
      });
      for (const extra of savedWidgets) {
        if (!mergedWidgets.some((w) => w.id === extra.id)) mergedWidgets.push(extra);
      }
      return {
        ...defaults,
        ...parsed,
        settings: { ...defaults.settings, ...(parsed.settings || {}) },
        fences: Array.isArray(parsed.fences) ? parsed.fences : defaults.fences,
        fenceRules: Array.isArray(parsed.fenceRules) ? parsed.fenceRules : defaults.fenceRules,
        shelfItems: Array.isArray(parsed.shelfItems) ? parsed.shelfItems : defaults.shelfItems,
        widgets: mergedWidgets,
        dockItems: Array.isArray(parsed.dockItems) ? parsed.dockItems : defaults.dockItems
      };
    };

    const bakPath = `${this.configPath}.bak`;
    if (fs.existsSync(this.configPath)) {
      try {
        const raw = fs.readFileSync(this.configPath, 'utf-8').replace(/^\uFEFF/, '');
        const parsed = JSON.parse(raw);
        if (parsed && typeof parsed === 'object') return mergeParsed(parsed);
      } catch (err) {
        console.error('Failed to load DeskPulse config, trying backup:', err);
        try {
          fs.copyFileSync(this.configPath, `${this.configPath}.corrupt-${Date.now()}.json`);
        } catch {}
        if (fs.existsSync(bakPath)) {
          try {
            const bakRaw = fs.readFileSync(bakPath, 'utf-8').replace(/^\uFEFF/, '');
            const bakParsed = JSON.parse(bakRaw);
            if (bakParsed && typeof bakParsed === 'object') {
              const recovered = mergeParsed(bakParsed);
              this.save(recovered);
              return recovered;
            }
          } catch {}
        }
      }
    } else if (fs.existsSync(bakPath)) {
      try {
        const bakRaw = fs.readFileSync(bakPath, 'utf-8').replace(/^\uFEFF/, '');
        const bakParsed = JSON.parse(bakRaw);
        if (bakParsed && typeof bakParsed === 'object') {
          const recovered = mergeParsed(bakParsed);
          this.save(recovered);
          return recovered;
        }
      } catch {}
    }

    const fresh = createDefaultConfig();
    this.save(fresh);
    return fresh;
  }

  save(stateToSave = this.state) {
    try {
      fs.mkdirSync(path.dirname(this.configPath), { recursive: true });
      const payload = JSON.stringify(stateToSave, null, 2);
      const tmpPath = `${this.configPath}.tmp-${process.pid}`;
      const bakPath = `${this.configPath}.bak`;
      fs.writeFileSync(tmpPath, payload, 'utf-8');
      if (fs.existsSync(this.configPath)) {
        try { fs.copyFileSync(this.configPath, bakPath); } catch {}
      }
      try {
        fs.renameSync(tmpPath, this.configPath);
      } catch {
        fs.writeFileSync(this.configPath, payload, 'utf-8');
        try { if (fs.existsSync(tmpPath)) fs.unlinkSync(tmpPath); } catch {}
      }
    } catch (err) {
      console.error('Failed to save DeskPulse config:', err);
    }
  }

  getState() {
    return {
      ...this.state,
      themes: THEMES,
      quickSetups: QUICK_SETUPS,
      widgetCatalog: WIDGET_CATALOG
    };
  }

  toggleWidget(widgetId, enabled) {
    const w = (this.state.widgets || []).find((x) => x.id === widgetId);
    if (!w) return null;
    w.enabled = typeof enabled === 'boolean' ? enabled : !w.enabled;
    this.save();
    return w;
  }

  updateWidget(widgetId, patch) {
    const idx = (this.state.widgets || []).findIndex((x) => x.id === widgetId);
    if (idx === -1) return null;
    const cur = this.state.widgets[idx];
    const nextConfig = patch && patch.config ? { ...(cur.config || {}), ...patch.config } : cur.config;
    this.state.widgets[idx] = { ...cur, ...patch, config: nextConfig };
    this.save();
    return this.state.widgets[idx];
  }

  updateSettings(partial) {
    this.state.settings = { ...this.state.settings, ...partial };
    this.save();
    return this.getState();
  }

  applyTheme(themeId) {
    const theme = THEMES[themeId];
    if (!theme) return this.getState();
    this.state.settings = {
      ...this.state.settings,
      themeId: theme.id,
      accentColor: theme.accentColor,
      opacity: theme.opacity,
      borderRadius: theme.borderRadius,
      blurIntensity: theme.blurIntensity
    };
    this.save();
    return this.getState();
  }

  applyQuickSetup(setupId, keepExistingItems = true) {
    const setup = QUICK_SETUPS.find((s) => s.id === setupId);
    if (!setup) return this.getState();

    const theme = THEMES[setup.themeId] || THEMES['glass-dark'];
    const existingItemsPool = keepExistingItems
      ? this.state.fences.flatMap((f) => f.items || [])
      : [];

    this.state.settings = {
      ...this.state.settings,
      themeId: theme.id,
      accentColor: theme.accentColor,
      opacity: theme.opacity,
      borderRadius: theme.borderRadius,
      blurIntensity: theme.blurIntensity,
      dockEnabled: true,
      dockPosition: setup.dockPosition || 'bottom',
      dockSize: setup.dockSize || 'normal',
      fencesVisible: true
    };

    this.state.fences = setup.fences.map((f, idx) => ({
      id: `fence-${Date.now()}-${idx}`,
      title: f.title,
      x: f.x,
      y: f.y,
      width: f.width,
      height: f.height,
      collapsed: false,
      locked: false,
      dockGroupId: null,
      accentOverride: null,
      opacityOverride: null,
      items: idx === 0 ? existingItemsPool : []
    }));

    this.save();
    return this.getState();
  }

  addFence({ title, x, y, width, height, items = [], portalPath = null }) {
    const fence = {
      id: `fence-${Date.now()}-${Math.floor(Math.random() * 1000)}`,
      title: (title || 'Neue Kachel').trim(),
      x: Math.round(x ?? 120),
      y: Math.round(y ?? 120),
      width: Math.max(220, Math.round(width ?? 320)),
      height: Math.max(160, Math.round(height ?? 260)),
      collapsed: false,
      locked: false,
      dockGroupId: null,
      accentOverride: null,
      opacityOverride: null,
      portalPath: portalPath ? String(portalPath) : null,
      items
    };
    this.state.fences.push(fence);
    this.state.settings.fencesVisible = true;
    this.save();
    return fence;
  }

  setFenceRules(rules) {
    this.state.fenceRules = Array.isArray(rules) ? rules : [];
    this.save();
    return this.state.fenceRules;
  }

  setShelfItems(items) {
    this.state.shelfItems = Array.isArray(items) ? items : [];
    this.save();
    return this.state.shelfItems;
  }

  updateFence(fenceId, patch) {
    const idx = this.state.fences.findIndex((f) => f.id === fenceId);
    if (idx === -1) return null;
    this.state.fences[idx] = { ...this.state.fences[idx], ...patch };
    this.save();
    return this.state.fences[idx];
  }

  deleteFence(fenceId) {
    this.state.fences = this.state.fences.filter((f) => f.id !== fenceId);
    this.save();
    return this.getState();
  }

  addItemsToFence(fenceId, newItems) {
    const fence = this.state.fences.find((f) => f.id === fenceId);
    if (!fence) return null;
    const existingPaths = new Set(fence.items.map((i) => i.path.toLowerCase()));
    for (const item of newItems) {
      if (!item.path || existingPaths.has(item.path.toLowerCase())) continue;
      fence.items.push({
        id: `item-${Date.now()}-${Math.floor(Math.random() * 10000)}`,
        name: item.name,
        path: item.path,
        originalPath: item.originalPath || item.path,
        movedFromDesktop: !!item.movedFromDesktop,
        isDirectory: !!item.isDirectory
      });
      existingPaths.add(item.path.toLowerCase());
    }
    this.save();
    return fence;
  }

  async importWindowsTaskbarPins() {
    const realPins = await scanWindowsTaskbarPinsAsync();
    const existing = new Set(this.state.dockItems.map((i) => i.path.toLowerCase()));
    let added = 0;
    for (const pin of realPins) {
      if (!existing.has(pin.path.toLowerCase())) {
        this.state.dockItems.push(pin);
        existing.add(pin.path.toLowerCase());
        added++;
      }
    }
    if (added > 0) this.save();
    return { added, total: this.state.dockItems.length };
  }

  removeItemFromFence(fenceId, itemId) {
    const fence = this.state.fences.find((f) => f.id === fenceId);
    if (!fence) return null;
    fence.items = fence.items.filter((i) => i.id !== itemId);
    this.save();
    return fence;
  }

  addDockItem(item) {
    if (!item || !item.path) return this.state.dockItems;
    const exists = this.state.dockItems.some(
      (i) => i.path.toLowerCase() === item.path.toLowerCase()
    );
    if (!exists) {
      this.state.dockItems.push({
        id: `pin-${Date.now()}-${Math.floor(Math.random() * 1000)}`,
        name: item.name,
        path: item.path
      });
      this.save();
    }
    return this.state.dockItems;
  }

  removeDockItem(itemId) {
    this.state.dockItems = this.state.dockItems.filter((i) => i.id !== itemId);
    this.save();
    return this.state.dockItems;
  }

  reorderDockItems(fromId, toId) {
    if (!fromId || !toId || fromId === toId) return this.state.dockItems;
    const fromIdx = this.state.dockItems.findIndex((i) => i.id === fromId);
    const toIdx = this.state.dockItems.findIndex((i) => i.id === toId);
    if (fromIdx === -1 || toIdx === -1) return this.state.dockItems;
    const [moved] = this.state.dockItems.splice(fromIdx, 1);
    this.state.dockItems.splice(toIdx, 0, moved);
    this.save();
    return this.state.dockItems;
  }

  recordWallpaperHistory(item, monitorLabel = '') {
    if (!item || !item.id) return this.state.wallpaperHistory || [];
    if (!Array.isArray(this.state.wallpaperHistory)) this.state.wallpaperHistory = [];
    const entry = {
      id: item.id,
      name: item.name || item.id,
      type: item.type || 'online-video',
      shaderId: item.shaderId || '',
      fallbackShaderId: item.fallbackShaderId || 'aurora-borealis',
      source: item.source || item.category || 'Live',
      category: item.category || 'Live',
      resolution: item.resolution || 'HD',
      accentHint: item.accentHint || '#38bdf8',
      previewGradient: item.previewGradient || '',
      thumbnailUrl: item.thumbnailUrl || '',
      previewVideoUrl: item.previewVideoUrl || '',
      videoUrl: item.videoUrl || '',
      imageUrl: item.imageUrl || '',
      filePath: item.filePath || '',
      cached: Boolean(item.cached || item.filePath),
      monitorLabel: monitorLabel || '',
      usedAt: Date.now()
    };
    this.state.wallpaperHistory = [
      entry,
      ...this.state.wallpaperHistory.filter((h) => h && h.id !== entry.id)
    ].slice(0, 48);
    this.save();
    return this.state.wallpaperHistory;
  }
}

module.exports = { ConfigStore, THEMES, QUICK_SETUPS, WIDGET_CATALOG };
