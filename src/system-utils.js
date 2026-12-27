const crypto = require('crypto');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { execFile } = require('child_process');
const { app, shell, nativeImage } = require('electron');

const iconCache = new Map();
const inFlightIcons = new Map();

const WIN11_FOLDER_SVG =
  'data:image/svg+xml;utf8,' +
  encodeURIComponent(
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs><linearGradient id="g1" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="#ffd54f"/><stop offset="100%" stop-color="#f59e0b"/></linearGradient><linearGradient id="g2" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="#fde047"/><stop offset="100%" stop-color="#f59e0b"/></linearGradient></defs><path fill="#d97706" d="M6 15a5 5 0 0 1 5-5h14l5 5h23a5 5 0 0 1 5 5v30a5 5 0 0 1-5 5H11a5 5 0 0 1-5-5V15z"/><rect x="6" y="21" width="52" height="34" rx="5" fill="url(#g2)"/><path fill="rgba(255,255,255,0.28)" d="M11 21h42a5 5 0 0 1 5 5v2H6v-2a5 5 0 0 1 5-5z"/></svg>'
  );
let lastCpuInfo = null;
let lastCpuSampleTs = 0;
let lastCpuPercent = 0;
let cachedStatsSnapshot = { data: null, ts: 0 };
let cachedDiskInfo = { drive: 'C:', freeGb: '--', totalGb: '--', usedPercent: 0, ts: 0 };

const SYSTEM_CATALOG = [
  { id: 'windows-settings', name: 'Windows-Einstellungen', category: 'System', keywords: 'settings einstellungen system config' },
  { id: 'windows-update', name: 'Windows Update', category: 'System', keywords: 'update aktualisierung patch sicherheit' },
  { id: 'installed-apps', name: 'Installierte Apps', category: 'System', keywords: 'apps programme deinstallieren software' },
  { id: 'startup-apps', name: 'Autostart-Apps', category: 'System', keywords: 'autostart startup hochfahren boot' },
  { id: 'storage-settings', name: 'Speicher & Festplatten', category: 'System', keywords: 'speicher storage festplatte disk platz' },
  { id: 'system-info', name: 'Systeminformationen (Info)', category: 'System', keywords: 'info about pc specs cpu ram hardware' },
  { id: 'windows-security', name: 'Windows-Sicherheit (Defender)', category: 'System', keywords: 'security sicherheit defender virus firewall' },
  { id: 'personalization', name: 'Personalisierung & Hintergrund', category: 'System', keywords: 'wallpaper hintergrund theme design farben' },
  { id: 'display-settings', name: 'Anzeige & Monitore', category: 'System', keywords: 'monitor display bildschirm auflösung hz' },
  { id: 'night-light', name: 'Nachtmodus (Night Light)', category: 'System', keywords: 'nachtmodus night light augen blaufilter' },
  { id: 'sound-settings', name: 'Sound & Audio', category: 'System', keywords: 'sound audio lautsprecher mikrofon kopfhörer' },
  { id: 'sound-mixer', name: 'Lautstärke-Mixer', category: 'System', keywords: 'mixer volume lautstärke apps audio' },
  { id: 'sound-devices', name: 'Audiogeräte (Klassisch)', category: 'System', keywords: 'wiedergabegeräte aufnahme mmsys sound' },
  { id: 'wifi-settings', name: 'WLAN & Netzwerk', category: 'System', keywords: 'wifi wlan internet netzwerk' },
  { id: 'bluetooth-settings', name: 'Bluetooth & Geräte', category: 'System', keywords: 'bluetooth geräte controller maus tastatur' },
  { id: 'vpn-settings', name: 'VPN-Verbindungen', category: 'System', keywords: 'vpn proxy netzwerk' },
  { id: 'power-settings', name: 'Netzbetrieb & Akku', category: 'System', keywords: 'akku battery energie sparmodus power' },
  { id: 'focus-settings', name: 'Fokus & Nicht stören', category: 'System', keywords: 'fokus dnd nicht stören benachrichtigungen' },
  { id: 'account-settings', name: 'Benutzerkonto', category: 'System', keywords: 'konto account profil benutzer' },
  { id: 'recycle-bin', name: 'Papierkorb', category: 'Werkzeuge', keywords: 'papierkorb trash müll recycle bin gelöscht' },
  { id: 'terminal', name: 'Windows Terminal / PowerShell', category: 'Werkzeuge', keywords: 'terminal powershell cmd konsole shell' },
  { id: 'task-manager', name: 'Task-Manager', category: 'Werkzeuge', keywords: 'task manager prozesse leistung cpu ram' },
  { id: 'control-panel', name: 'Systemsteuerung (Klassisch)', category: 'Werkzeuge', keywords: 'systemsteuerung control panel' },
  { id: 'device-manager', name: 'Geräte-Manager', category: 'Werkzeuge', keywords: 'geräte manager device treiber driver' },
  { id: 'disk-management', name: 'Datenträgerverwaltung', category: 'Werkzeuge', keywords: 'datenträger partition festplatte disk' },
  { id: 'services', name: 'Windows-Dienste', category: 'Werkzeuge', keywords: 'dienste services hintergrund' },
  { id: 'snipping-tool', name: 'Snipping Tool (Screenshot)', category: 'Werkzeuge', keywords: 'screenshot bildschirmfoto snipping' },
  { id: 'clipboard', name: 'Zwischenablage (Win+V)', category: 'Windows 11', keywords: 'zwischenablage clipboard kopiert verlauf' },
  { id: 'task-view', name: 'Task-Ansicht & Virtuelle Desktops', category: 'Windows 11', keywords: 'task view virtuelle desktops fenster übersicht' },
  { id: 'notifications', name: 'Benachrichtigungscenter (Win+N)', category: 'Windows 11', keywords: 'benachrichtigungen notifications kalender' },
  { id: 'emoji', name: 'Emoji-Auswahl (Win+.)', category: 'Windows 11', keywords: 'emoji symbole gif kaomoji' },
  { id: 'project', name: 'Projizieren / Monitor-Modus (Win+P)', category: 'Windows 11', keywords: 'projizieren beamer zweiter bildschirm erweitern' },
  { id: 'win-run', name: 'Ausführen-Dialog (Win+R)', category: 'Werkzeuge', keywords: 'ausführen run befehl' },
  { id: 'explorer', name: 'Datei-Explorer', category: 'Werkzeuge', keywords: 'explorer dateien ordner laufwerke' }
];

function readCpuTimes() {
  const cpus = os.cpus();
  let idle = 0;
  let total = 0;
  for (const cpu of cpus) {
    idle += cpu.times.idle;
    total += cpu.times.user + cpu.times.nice + cpu.times.sys + cpu.times.irq + cpu.times.idle;
  }
  return { idle, total };
}

function formatUptime(seconds) {
  const hrs = Math.floor(seconds / 3600);
  const mins = Math.floor((seconds % 3600) / 60);
  if (hrs > 0) return `${hrs}h ${mins}m`;
  return `${mins}m`;
}

function runPowerShell(script, timeoutMs = 6000) {
  return new Promise((resolve) => {
    execFile(
      'powershell.exe',
      ['-NoProfile', '-NonInteractive', '-WindowStyle', 'Hidden', '-Command', script],
      { windowsHide: true, timeout: timeoutMs, maxBuffer: 4 * 1024 * 1024 },
      (err, stdout) => {
        if (err) resolve('');
        else resolve((stdout || '').trim());
      }
    );
  });
}

// Bounded concurrency queue for PowerShell icon extractions (prevents CPU storm on cold start)
let psIconActive = 0;
const psIconQueue = [];
function runPowerShellIconQueued(script) {
  return new Promise((resolve) => {
    const start = () => {
      psIconActive++;
      runPowerShell(script, 5000).then((res) => {
        psIconActive--;
        if (psIconQueue.length > 0) psIconQueue.shift()();
        resolve(res);
      });
    };
    if (psIconActive < 4) start();
    else psIconQueue.push(start);
  });
}

async function refreshDiskInfoIfNeeded() {
  const now = Date.now();
  if (now - cachedDiskInfo.ts < 15000) return cachedDiskInfo;
  cachedDiskInfo.ts = now;
  const sysDrive = (process.env.SystemDrive || 'C:').toUpperCase();
  try {
    if (typeof fs.statfsSync === 'function') {
      const st = fs.statfsSync(`${sysDrive}\\`);
      const total = Number(st.blocks) * Number(st.bsize);
      const free = Number(st.bavail) * Number(st.bsize);
      const used = Math.max(0, total - free);
      if (total > 0) {
        cachedDiskInfo = {
          drive: sysDrive,
          freeGb: (free / 1024 / 1024 / 1024).toFixed(0),
          totalGb: (total / 1024 / 1024 / 1024).toFixed(0),
          usedPercent: Math.round((used / total) * 100),
          ts: now
        };
        return cachedDiskInfo;
      }
    }
  } catch {}
  return cachedDiskInfo;
}

async function getSystemStats() {
  const now = Date.now();
  if (cachedStatsSnapshot.data && now - cachedStatsSnapshot.ts < 850) {
    return cachedStatsSnapshot.data;
  }

  if (!lastCpuInfo) {
    lastCpuInfo = readCpuTimes();
    lastCpuSampleTs = now;
  } else if (now - lastCpuSampleTs >= 500) {
    const current = readCpuTimes();
    const idleDiff = current.idle - lastCpuInfo.idle;
    const totalDiff = current.total - lastCpuInfo.total;
    if (totalDiff > 0) {
      lastCpuPercent = Math.max(0, Math.min(100, Math.round((1 - idleDiff / totalDiff) * 100)));
      lastCpuInfo = current;
      lastCpuSampleTs = now;
    }
  }

  const totalMem = os.totalmem();
  const freeMem = os.freemem();
  const usedMem = totalMem - freeMem;
  const memPercent = Math.round((usedMem / totalMem) * 100);
  const disk = await refreshDiskInfoIfNeeded();

  const snap = {
    cpuPercent: lastCpuPercent,
    memPercent: Math.max(0, Math.min(100, memPercent)),
    usedMemGb: (usedMem / 1024 / 1024 / 1024).toFixed(1),
    totalMemGb: (totalMem / 1024 / 1024 / 1024).toFixed(0),
    uptime: formatUptime(os.uptime()),
    username: os.userInfo().username || 'Windows',
    disk
  };
  cachedStatsSnapshot = { data: snap, ts: now };
  return snap;
}

function expandWinEnv(p) {
  if (!p) return '';
  return String(p).replace(/%([^%]+)%/g, (_, name) => process.env[name] || `%${name}%`);
}

/**
 * Parses IconFile=... from Windows .url Internet Shortcut files (Steam, Epic, Ubisoft, etc.)
 */
function parseUrlShortcutIcon(urlFilePath) {
  try {
    const buf = fs.readFileSync(urlFilePath);
    const isUtf16 = buf.length >= 2 && ((buf[0] === 0xFF && buf[1] === 0xFE) || buf[1] === 0x00);
    const content = buf.toString(isUtf16 ? 'utf16le' : 'utf8');
    const match = content.match(/^\s*IconFile\s*=\s*(.+)\s*$/im);
    if (match && match[1]) {
      const stripped = match[1].trim().replace(/^"|"$/g, '').replace(/,\s*-?\d+$/, '').trim();
      const cleaned = stripped ? path.normalize(expandWinEnv(stripped)) : '';
      if (cleaned && fs.existsSync(cleaned)) {
        return cleaned;
      }
    }
  } catch {
    // Ignore unreadable .url
  }
  return null;
}

async function extractIconViaDotNet(targetPath) {
  const esc = (s) => String(s).replace(/'/g, "''");
  const ps = `
Add-Type -AssemblyName System.Drawing
$p = '${esc(targetPath)}'
if (Test-Path $p) {
  try {
    if ($p.ToLower().EndsWith('.ico')) {
      $ico = New-Object System.Drawing.Icon($p, 48, 48)
    } else {
      $ico = [System.Drawing.Icon]::ExtractAssociatedIcon($p)
    }
    if ($ico) {
      $bmp = $ico.ToBitmap()
      $ms = New-Object System.IO.MemoryStream
      $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
      $b64 = [Convert]::ToBase64String($ms.ToArray())
      $ms.Dispose(); $bmp.Dispose(); $ico.Dispose()
      Write-Output "data:image/png;base64,$b64"
    }
  } catch {}
}
`;
  const out = await runPowerShell(ps);
  return out && out.startsWith('data:image/png;base64,') ? out : null;
}

async function loadImageFileAsDataUrl(imgPath) {
  const lower = imgPath.toLowerCase();
  if (lower.endsWith('.ico') || lower.endsWith('.png') || lower.endsWith('.jpg') || lower.endsWith('.jpeg')) {
    try {
      const img = nativeImage.createFromPath(imgPath);
      if (!img.isEmpty()) {
        return img.resize({ width: 64, height: 64 }).toDataURL();
      }
    } catch {
      // Fallback to .NET for multi-frame .ico files
    }
    if (lower.endsWith('.ico')) {
      return extractIconViaDotNet(imgPath);
    }
  }
  return null;
}

function getDiskIconCachePath(key) {
  try {
    const dir = path.join(app.getPath('userData'), 'icon-cache-v2');
    fs.mkdirSync(dir, { recursive: true });
    const hash = crypto.createHash('md5').update(key).digest('hex');
    return path.join(dir, `${hash}.png`);
  } catch {
    return null;
  }
}

function readDiskIconCache(key) {
  const p = getDiskIconCachePath(key);
  if (!p || !fs.existsSync(p)) return null;
  try {
    const buf = fs.readFileSync(p);
    if (buf.length > 100) return `data:image/png;base64,${buf.toString('base64')}`;
  } catch {}
  return null;
}

function writeDiskIconCache(key, dataUrl) {
  if (!dataUrl || !dataUrl.startsWith('data:image/png;base64,')) return;
  const p = getDiskIconCachePath(key);
  if (!p) return;
  try {
    const b64 = dataUrl.slice('data:image/png;base64,'.length);
    fs.writeFileSync(p, Buffer.from(b64, 'base64'));
  } catch {}
}

/**
 * Pure-Node ultra-fast (<2ms) MSIX/WindowsApps logo resolver via AppxManifest.xml.
 * Fixes WhatsApp.Root.exe, MSI Center (DCv2.exe), Spotify Store, WinStore, Outlook, etc.
 */
async function resolveWindowsAppsPackageIcon(exePath) {
  if (!exePath || !/\\windowsapps\\/i.test(exePath)) return null;
  try {
    let dir = path.dirname(exePath);
    let manifestPath = null;
    for (let i = 0; i < 4 && dir; i++) {
      const cand = path.join(dir, 'AppxManifest.xml');
      if (fs.existsSync(cand)) {
        manifestPath = cand;
        break;
      }
      const parent = path.dirname(dir);
      if (parent === dir) break;
      dir = parent;
    }
    if (!manifestPath) return null;
    const xml = fs.readFileSync(manifestPath, 'utf-8');
    const relExe = path.relative(dir, exePath).replace(/\//g, '\\').toLowerCase();

    // Extract candidate logo paths from matching Application or first VisualElements + Properties Logo
    const candidates = [];
    const appBlocks = xml.match(/<Application\b[\s\S]*?<\/Application>/gi) || [];
    let chosenBlock = appBlocks.find((b) => {
      const m = b.match(/\bExecutable="([^"]+)"/i);
      return m && m[1].replace(/\//g, '\\').toLowerCase() === relExe;
    }) || appBlocks[0] || '';

    for (const attr of ['Square44x44Logo', 'Square150x150Logo', 'Logo']) {
      const m = chosenBlock.match(new RegExp(`\\b${attr}="([^"]+)"`, 'i'));
      if (m && m[1] && !m[1].startsWith('ms-resource:')) candidates.push(m[1]);
    }
    const propLogo = xml.match(/<Properties>[\s\S]*?<Logo>([^<]+)<\/Logo>/i);
    if (propLogo && propLogo[1] && !propLogo[1].startsWith('ms-resource:')) candidates.push(propLogo[1].trim());

    for (const logoRel of candidates) {
      const full = path.join(dir, logoRel.replace(/\//g, '\\'));
      const assetDir = path.dirname(full);
      const base = path.basename(full, path.extname(full));
      if (fs.existsSync(assetDir)) {
        const rx = new RegExp(`^${base.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}(\\.(scale|targetsize|altform).*)?\\.png$`, 'i');
        const entries = fs.readdirSync(assetDir);
        const matches = entries
          .filter((f) => rx.test(f) && !/contrast|lightunplated|theme-light/i.test(f))
          .map((f) => {
            const fullFile = path.join(assetDir, f);
            let size = 0;
            try { size = fs.statSync(fullFile).size; } catch {}
            let score = 0;
            if (/altform-unplated/i.test(f)) score += 30;
            if (/targetsize-(256|96|64|48)/i.test(f)) score += 20;
            else if (/scale-(400|200|150)/i.test(f)) score += 10;
            return { fullFile, score, size };
          })
          .sort((a, b) => (b.score - a.score) || (b.size - a.size));

        if (matches.length > 0) {
          const url = await loadImageFileAsDataUrl(matches[0].fullFile);
          if (url) return url;
        }
      }
      if (fs.existsSync(full)) {
        const url = await loadImageFileAsDataUrl(full);
        if (url) return url;
      }
    }
  } catch {}
  return null;
}

/**
 * Windows Shell IShellItemImageFactory::GetImage(64x64) extractor — handles ALL MSIX .lnk files
 * (e.g. AMD Software: Adrenalin Edition.lnk), split-pack UWP apps (Photos), and shell:AppsFolder\...
 */
async function extractShellImageFactoryIcon(parsingName) {
  const esc = (s) => String(s || '').replace(/'/g, "''");
  const ps = `
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @"
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;

public static class ShellImgIcon {
  [StructLayout(LayoutKind.Sequential)] public struct SIZE { public int cx; public int cy; }
  [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("bcc18b79-ba16-442f-80c4-8a59c30c463b")]
  interface IShellItemImageFactory {
    [PreserveSig] int GetImage(SIZE size, int flags, out IntPtr phbm);
  }
  [DllImport("shell32.dll", CharSet = CharSet.Unicode, PreserveSig = true)]
  static extern int SHCreateItemFromParsingName(string pszPath, IntPtr pbc, ref Guid riid, out IShellItemImageFactory ppv);
  [DllImport("gdi32.dll")] static extern bool DeleteObject(IntPtr hObject);

  public static string GetBase64(string target, int sz) {
    Guid iid = new Guid("bcc18b79-ba16-442f-80c4-8a59c30c463b");
    IShellItemImageFactory fac;
    if (SHCreateItemFromParsingName(target, IntPtr.Zero, ref iid, out fac) != 0 || fac == null) return "";
    IntPtr hbm = IntPtr.Zero;
    try {
      SIZE s = new SIZE { cx = sz, cy = sz };
      if (fac.GetImage(s, 0x00000004, out hbm) != 0 || hbm == IntPtr.Zero) {
        if (fac.GetImage(s, 0x00000000, out hbm) != 0 || hbm == IntPtr.Zero) return "";
      }
      using (Bitmap bmp = Image.FromHbitmap(hbm)) {
        using (MemoryStream ms = new MemoryStream()) {
          bmp.Save(ms, ImageFormat.Png);
          return "data:image/png;base64," + Convert.ToBase64String(ms.ToArray());
        }
      }
    } catch { return ""; } finally {
      if (hbm != IntPtr.Zero) DeleteObject(hbm);
      try { Marshal.ReleaseComObject(fac); } catch {}
    }
  }
}
"@ -ReferencedAssemblies System.Drawing
$res = [ShellImgIcon]::GetBase64('${esc(parsingName)}', 64)
if ($res) { Write-Output $res }
`;
  const out = await runPowerShellIconQueued(ps);
  return out && out.startsWith('data:image/png;base64,') ? out : null;
}

async function resolveUwpAppIcon(appId) {
  const [pkgFamily, targetAppId] = String(appId || '').split('!');
  if (!pkgFamily) return null;
  const pkgName = pkgFamily.replace(/_[a-z0-9]{13}$/i, '');
  const esc = (s) => String(s || '').replace(/'/g, "''");
  const ps = `
$pkg = Get-AppxPackage -Name '${esc(pkgName)}' -ErrorAction SilentlyContinue | Where-Object { $_.PackageFamilyName -ieq '${esc(pkgFamily)}' } | Select-Object -First 1
if (-not $pkg) { $pkg = Get-AppxPackage -ErrorAction SilentlyContinue | Where-Object { $_.PackageFamilyName -ieq '${esc(pkgFamily)}' } | Select-Object -First 1 }
if (-not $pkg -or -not $pkg.InstallLocation) { exit 0 }
$root = $pkg.InstallLocation
$manifest = Join-Path $root 'AppxManifest.xml'
if (-not (Test-Path $manifest)) { exit 0 }
[xml]$xml = Get-Content $manifest -Raw
$apps = @($xml.Package.Applications.Application)
$appNode = if ('${esc(targetAppId)}') { $apps | Where-Object { $_.Id -ieq '${esc(targetAppId)}' } | Select-Object -First 1 } else { $null }
if (-not $appNode) { $appNode = $apps[0] }
$candidates = @(
  $appNode.VisualElements.Square44x44Logo,
  $appNode.VisualElements.Square150x150Logo,
  $xml.Package.Properties.Logo
) | Where-Object { $_ -and ($_ -notmatch '^ms-resource:') }

foreach ($logoRel in $candidates) {
  $rel = ([string]$logoRel) -replace '/', '\\'
  $full = Join-Path $root $rel
  $dir = Split-Path -Parent $full
  $base = [System.IO.Path]::GetFileNameWithoutExtension($full)
  if (Test-Path $dir) {
    $rx = '^' + [regex]::Escape($base) + '(\\.(scale|targetsize|altform).*)?\\.png$'
    $files = Get-ChildItem -Path $dir -File -ErrorAction SilentlyContinue | Where-Object {
      $_.Name -imatch $rx -and $_.Name -inotmatch 'contrast|lightunplated|theme-light'
    }
    $best = $files | Sort-Object @{ Expression = { if ($_.Name -imatch 'altform-unplated') { 3 } elseif ($_.Name -imatch 'targetsize-(48|64|96|256)') { 2 } elseif ($_.Name -imatch 'scale-(200|400|150)') { 1 } else { 0 } }; Descending = $true }, @{ Expression = { $_.Length }; Descending = $true } | Select-Object -First 1
    if ($best) { Write-Output $best.FullName; exit 0 }
  }
  if (Test-Path $full) { Write-Output $full; exit 0 }
}
`;
  const pngPath = await runPowerShellIconQueued(ps);
  if (pngPath && fs.existsSync(pngPath)) {
    const imgUrl = await loadImageFileAsDataUrl(pngPath);
    if (imgUrl) return imgUrl;
  }
  // Fallback for split-pack UWP apps (e.g. Photos) & Win32 AppsFolder AUMIDs
  return extractShellImageFactoryIcon(`shell:AppsFolder\\${appId}`);
}

async function getFileIconDataUrl(filePath) {
  if (!filePath) return null;
  const key = filePath.toLowerCase();
  if (iconCache.has(key)) return iconCache.get(key);
  if (inFlightIcons.has(key)) return inFlightIcons.get(key);

  const task = (async () => {
    try {
      if (key.startsWith('shell:appsfolder\\')) {
        const cachedDisk = readDiskIconCache(key);
        if (cachedDisk) {
          iconCache.set(key, cachedDisk);
          return cachedDisk;
        }
        const appId = filePath.slice('shell:AppsFolder\\'.length);
        const uwpIcon = await resolveUwpAppIcon(appId);
        if (uwpIcon) {
          iconCache.set(key, uwpIcon);
          writeDiskIconCache(key, uwpIcon);
          return uwpIcon;
        }
        return null;
      }

      // Direct WindowsApps .exe path (e.g. WhatsApp.Root.exe, DCv2.exe, Spotify.exe) -> pure-Node AppxManifest.xml logo!
      if (/\\windowsapps\\/i.test(filePath)) {
        const cachedDisk = readDiskIconCache(key);
        if (cachedDisk) {
          iconCache.set(key, cachedDisk);
          return cachedDisk;
        }
        const msixIcon = await resolveWindowsAppsPackageIcon(filePath);
        if (msixIcon) {
          iconCache.set(key, msixIcon);
          writeDiskIconCache(key, msixIcon);
          return msixIcon;
        }
      }

      if (!fs.existsSync(filePath)) return null;

      try {
        if (fs.statSync(filePath).isDirectory()) {
          iconCache.set(key, WIN11_FOLDER_SVG);
          return WIN11_FOLDER_SVG;
        }
      } catch {}

      const cachedDisk = readDiskIconCache(key);
      if (cachedDisk) {
        iconCache.set(key, cachedDisk);
        return cachedDisk;
      }

      let iconTarget = filePath;
      let isEmptyTargetLnk = false;

      if (key.endsWith('.url')) {
        const urlIcon = parseUrlShortcutIcon(filePath);
        if (urlIcon) {
          const directImg = await loadImageFileAsDataUrl(urlIcon);
          if (directImg) {
            iconCache.set(key, directImg);
            writeDiskIconCache(key, directImg);
            return directImg;
          }
          iconTarget = urlIcon;
        }
      }

      if (key.endsWith('.lnk')) {
        try {
          const sc = shell.readShortcutLink(filePath);
          const rawIconPath = expandWinEnv((sc.icon || '').replace(/^"|"$/g, '').replace(/,\s*-?\d+$/, '').trim());
          const iconPath = rawIconPath ? path.normalize(rawIconPath) : '';
          const targetPath = sc.target ? path.normalize(expandWinEnv(sc.target)) : '';

          if (!targetPath && !iconPath) {
            // MSIX/UWP Start Menu .lnk (e.g. AMD Software: Adrenalin Edition.lnk) — use Windows Shell IShellItemImageFactory!
            isEmptyTargetLnk = true;
          }

          if (iconPath && fs.existsSync(iconPath)) {
            const directImg = await loadImageFileAsDataUrl(iconPath);
            if (directImg) {
              iconCache.set(key, directImg);
              writeDiskIconCache(key, directImg);
              return directImg;
            }
            if (iconPath.toLowerCase().endsWith('.exe')) {
              iconTarget = iconPath;
            }
          }

          if (iconTarget === filePath && targetPath && fs.existsSync(targetPath)) {
            try {
              if (fs.statSync(targetPath).isDirectory()) {
                iconCache.set(key, WIN11_FOLDER_SVG);
                return WIN11_FOLDER_SVG;
              }
            } catch {}
            iconTarget = targetPath;
            if (/\\windowsapps\\/i.test(targetPath)) {
              const msixIcon = await resolveWindowsAppsPackageIcon(targetPath);
              if (msixIcon) {
                iconCache.set(key, msixIcon);
                writeDiskIconCache(key, msixIcon);
                return msixIcon;
              }
            }
          }
        } catch {}
      }

      if (isEmptyTargetLnk) {
        const shellIcon = await extractShellImageFactoryIcon(filePath);
        if (shellIcon) {
          iconCache.set(key, shellIcon);
          writeDiskIconCache(key, shellIcon);
          return shellIcon;
        }
      }

      const direct = await loadImageFileAsDataUrl(iconTarget);
      if (direct) {
        iconCache.set(key, direct);
        writeDiskIconCache(key, direct);
        return direct;
      }

      // Fast in-process native Electron icon extraction FIRST (honors .lnk .dll + iconIndex!)
      if (!isEmptyTargetLnk && key.endsWith('.lnk') && iconTarget === filePath) {
        try {
          const icon = await app.getFileIcon(filePath, { size: 'large' });
          if (icon && !icon.isEmpty()) {
            const dataUrl = icon.toDataURL();
            iconCache.set(key, dataUrl);
            writeDiskIconCache(key, dataUrl);
            return dataUrl;
          }
        } catch {}
      }

      if (iconTarget.toLowerCase().endsWith('.exe') || iconTarget.toLowerCase().endsWith('.ico')) {
        const shellHi = await extractShellImageFactoryIcon(iconTarget);
        if (shellHi) {
          iconCache.set(key, shellHi);
          writeDiskIconCache(key, shellHi);
          return shellHi;
        }
        const dotNetUrl = await extractIconViaDotNet(iconTarget);
        if (dotNetUrl) {
          iconCache.set(key, dotNetUrl);
          writeDiskIconCache(key, dotNetUrl);
          return dotNetUrl;
        }
      }

      try {
        const icon = await app.getFileIcon(iconTarget, { size: 'large' });
        if (icon && !icon.isEmpty()) {
          const dataUrl = icon.toDataURL();
          iconCache.set(key, dataUrl);
          writeDiskIconCache(key, dataUrl);
          return dataUrl;
        }
      } catch {}

      return null;
    } catch {
      return null;
    } finally {
      inFlightIcons.delete(key);
    }
  })();

  inFlightIcons.set(key, task);
  return task;
}

async function getRunningApps() {
  const scriptPath = path.join(__dirname, 'running-apps.ps1').replace(/app\.asar([\\/])/, 'app.asar.unpacked$1');
  return new Promise((resolve) => {
    execFile(
      'powershell.exe',
      ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', scriptPath, '-SelfPid', String(process.pid)],
      { windowsHide: true },
      (err, stdout) => {
        if (err || !stdout) return resolve([]);
        try {
          const parsed = JSON.parse(stdout.trim());
          resolve(Array.isArray(parsed) ? parsed : [parsed]);
        } catch {
          resolve([]);
        }
      }
    );
  });
}

function getRecentFiles(limit = 6) {
  const recentDir = path.join(process.env.APPDATA || '', 'Microsoft', 'Windows', 'Recent');
  const junkRx = /^(ms-gamingoverlay|ms-screenclip|ms-gamebar|ms-settings|ms-windows-store|ms-actioncenter|ms-availablenetworks|ms-contact-support|ms-people|ms-photos|ms-clock|desktop\.ini|thumbs\.db)/i;
  try {
    if (!fs.existsSync(recentDir)) return [];
    const candidates = fs
      .readdirSync(recentDir)
      .filter((f) => f.toLowerCase().endsWith('.lnk'))
      .map((f) => {
        const name = f.slice(0, -4);
        const full = path.join(recentDir, f);
        let mtime = 0;
        try { mtime = fs.statSync(full).mtimeMs; } catch {}
        return { name, path: full, mtime };
      })
      .filter((item) => item.name && !junkRx.test(item.name))
      .sort((a, b) => b.mtime - a.mtime);

    const out = [];
    for (const item of candidates) {
      if (out.length >= limit) break;
      try {
        const sc = shell.readShortcutLink(item.path);
        const target = sc && sc.target ? expandWinEnv(sc.target) : '';
        if (target && !fs.existsSync(target)) continue;
      } catch {}
      out.push(item);
    }
    return out;
  } catch {
    return [];
  }
}

async function focusAppWindow(hwnd) {
  if (!hwnd) return false;
  const ps = `
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class WinFocus {
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern void SwitchToThisWindow(IntPtr hWnd, bool fAltTab);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
  [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
  [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);

  public static void Focus(long h) {
    IntPtr target = new IntPtr(h);
    if (target == IntPtr.Zero) return;
    if (IsIconic(target)) ShowWindow(target, 9);
    else if (!IsWindowVisible(target)) ShowWindow(target, 5);
    IntPtr fg = GetForegroundWindow();
    uint fgPid = 0, targetPid = 0;
    uint fgThread = fg != IntPtr.Zero ? GetWindowThreadProcessId(fg, out fgPid) : 0;
    uint targetThread = GetWindowThreadProcessId(target, out targetPid);
    uint curThread = GetCurrentThreadId();

    if (fgThread != 0 && fgThread != curThread) AttachThreadInput(curThread, fgThread, true);
    if (targetThread != 0 && targetThread != curThread) AttachThreadInput(curThread, targetThread, true);

    BringWindowToTop(target);
    SetForegroundWindow(target);
    SwitchToThisWindow(target, true);

    if (targetThread != 0 && targetThread != curThread) AttachThreadInput(curThread, targetThread, false);
    if (fgThread != 0 && fgThread != curThread) AttachThreadInput(curThread, fgThread, false);
  }
}
"@
[WinFocus]::Focus(${Number(hwnd)})
`;
  await runPowerShell(ps);
  return true;
}

async function closeAppWindow(hwnd) {
  if (!hwnd) return false;
  const ps = `
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class WinClose {
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam);
}
"@
[WinClose]::PostMessage([IntPtr]${Number(hwnd)}, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
`;
  await runPowerShell(ps);
  return true;
}

function describePath(filePath) {
  let isDirectory = false;
  try {
    isDirectory = fs.statSync(filePath).isDirectory();
  } catch {
    isDirectory = false;
  }
  let name = path.basename(filePath);
  if (!isDirectory) {
    const ext = path.extname(name).toLowerCase();
    if (ext === '.lnk' || ext === '.exe' || ext === '.url') {
      name = name.slice(0, -ext.length);
    }
  }
  return { name: name || filePath, path: filePath, isDirectory };
}

function movePathSafe(src, dest) {
  try {
    fs.renameSync(src, dest);
    return true;
  } catch (err) {
    if (err && err.code === 'EXDEV') {
      fs.cpSync(src, dest, { recursive: true });
      fs.rmSync(src, { recursive: true, force: true });
      return true;
    }
    throw err;
  }
}

function isPathOnDesktop(filePath) {
  if (!filePath) return false;
  const userDesktop = path.resolve(app.getPath('desktop')).toLowerCase();
  const publicDesktop = path.resolve(path.join(process.env.PUBLIC || 'C:\\Users\\Public', 'Desktop')).toLowerCase();
  const parentDir = path.dirname(path.resolve(filePath)).toLowerCase();
  return parentDir === userDesktop || parentDir === publicDesktop;
}

function moveDesktopItemToVault(filePath, _fenceId) {
  // Non-destructive mode: never move files off Desktop! Keep exact original path and toggle +H/+S visibility dynamically.
  const resolved = path.resolve(filePath);
  const onDesktop = isPathOnDesktop(resolved);
  return {
    storedPath: resolved,
    originalPath: resolved,
    movedFromDesktop: onDesktop
  };
}

function restoreVaultItemToDesktop(item) {
  // Non-destructive mode: file never left Desktop; if legacy vault file still exists, move it back safely once.
  if (!item || !item.originalPath || !item.path) {
    return { restored: false, restoredPath: item?.path || '' };
  }
  if (item.path.toLowerCase() === item.originalPath.toLowerCase()) {
    return { restored: true, restoredPath: item.originalPath };
  }
  try {
    if (fs.existsSync(item.path) && !fs.existsSync(item.originalPath)) {
      fs.mkdirSync(path.dirname(item.originalPath), { recursive: true });
      movePathSafe(item.path, item.originalPath);
    }
    return { restored: true, restoredPath: item.originalPath };
  } catch {
    return { restored: false, restoredPath: item.originalPath };
  }
}

function scanWindowsTaskbarPins() {
  const pinnedDir = path.join(
    process.env.APPDATA || '',
    'Microsoft',
    'Internet Explorer',
    'Quick Launch',
    'User Pinned',
    'TaskBar'
  );
  const items = [];
  try {
    if (!fs.existsSync(pinnedDir)) return items;
    const entries = fs.readdirSync(pinnedDir);
    for (const entry of entries) {
      if (!entry.toLowerCase().endsWith('.lnk')) continue;
      const fullPath = path.join(pinnedDir, entry);
      const desc = describePath(fullPath);
      const hash = crypto.createHash('md5').update(fullPath.toLowerCase()).digest('hex').slice(0, 12);
      items.push({
        id: `winpin-${hash}`,
        name: desc.name,
        path: fullPath
      });
    }
  } catch {
    // Ignore
  }
  return items;
}

async function scanWindowsTaskbarUwpPins() {
  const ps = `
$fav = (Get-ItemProperty 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Taskband' -ErrorAction SilentlyContinue).Favorites
if (-not $fav) { Write-Output '[]'; exit 0 }
$utf16 = [System.Text.Encoding]::Unicode.GetString($fav)
$matches = [regex]::Matches($utf16, '[A-Za-z0-9_.\\-]+_[a-z0-9]{13}![A-Za-z0-9_.\\-]+')
$seen = @{}
$ids = @()
foreach ($m in $matches) {
  $v = $m.Value
  $k = $v.ToLowerInvariant()
  if (-not $seen.ContainsKey($k)) { $seen[$k] = $true; $ids += $v }
}
if ($ids.Count -eq 0) { Write-Output '[]'; exit 0 }
$startApps = Get-StartApps
$out = @()
foreach ($id in $ids) {
  $sa = $startApps | Where-Object { $_.AppID -ieq $id } | Select-Object -First 1
  $name = if ($sa -and $sa.Name) { $sa.Name } else { ($id -split '_')[0] }
  $out += [pscustomobject]@{ appId = $id; name = $name }
}
ConvertTo-Json -InputObject @($out) -Compress
`;
  const raw = await runPowerShell(ps);
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw);
    const list = Array.isArray(parsed) ? parsed : [parsed];
    return list
      .filter((x) => x && x.appId)
      .map((x) => {
        const fullPath = `shell:AppsFolder\\${x.appId}`;
        const hash = crypto.createHash('md5').update(fullPath.toLowerCase()).digest('hex').slice(0, 12);
        return { id: `winpin-uwp-${hash}`, name: x.name || x.appId, path: fullPath };
      });
  } catch {
    return [];
  }
}

async function scanWindowsTaskbarPinsAsync() {
  const lnkPins = scanWindowsTaskbarPins();
  const uwpPins = await scanWindowsTaskbarUwpPins();
  return [...lnkPins, ...uwpPins];
}

function scanStartMenuApps() {
  const roots = [
    path.join(process.env.PROGRAMDATA || 'C:\\ProgramData', 'Microsoft', 'Windows', 'Start Menu', 'Programs'),
    path.join(process.env.APPDATA || '', 'Microsoft', 'Windows', 'Start Menu', 'Programs')
  ];
  const results = [];
  const seen = new Set();

  function walk(dir, depth = 0) {
    if (depth > 3) return;
    try {
      if (!fs.existsSync(dir)) return;
      const entries = fs.readdirSync(dir, { withFileTypes: true });
      for (const entry of entries) {
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) {
          walk(full, depth + 1);
        } else if (/\.(lnk|url)$/i.test(entry.name)) {
          const cleanName = entry.name.slice(0, -4);
          const lower = cleanName.toLowerCase();
          if (lower.includes('uninstall') || lower.includes('deinstall') || lower === 'readme' || lower === 'about java') continue;
          if (seen.has(lower)) continue;
          seen.add(lower);
          results.push({ name: cleanName, path: full, isUwp: false });
        }
      }
    } catch {}
  }

  for (const r of roots) walk(r, 0);
  results.sort((a, b) => a.name.localeCompare(b.name, 'de'));
  return results;
}

async function scanStartMenuAppsAsync() {
  const base = scanStartMenuApps();
  const seen = new Set(base.map((a) => a.name.toLowerCase()));
  try {
    const out = await runPowerShell(
      `[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; Get-StartApps | Select-Object Name, AppID | ConvertTo-Json -Compress`,
      6000
    );
    if (out) {
      const parsed = JSON.parse(out);
      const list = Array.isArray(parsed) ? parsed : [parsed];
      for (const item of list) {
        const name = String(item && item.Name || '').trim();
        const appId = String(item && item.AppID || '').trim();
        if (!name || !appId) continue;
        const lower = name.toLowerCase();
        if (lower.includes('uninstall') || lower.includes('deinstall') || seen.has(lower)) continue;
        if (appId.includes('!')) {
          seen.add(lower);
          base.push({ name, path: `shell:AppsFolder\\${appId}`, isUwp: true, appId });
        }
      }
    }
  } catch {}
  base.sort((a, b) => a.name.localeCompare(b.name, 'de'));
  return base;
}

async function runAsAdmin(filePath) {
  if (!filePath || /^shell:/i.test(filePath)) return false;
  const esc = (s) => String(s).replace(/'/g, "''");
  await runPowerShell(`Start-Process -FilePath '${esc(filePath)}' -Verb RunAs`, 8000);
  return true;
}

async function invokeTrayUiaItem(bridgeHwnd, uiaName) {
  if (!bridgeHwnd || !uiaName) return false;
  const esc = (s) => String(s).replace(/'/g, "''");
  const ps = `
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
try {
  $el = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]${Number(bridgeHwnd)})
  if ($null -eq $el) { exit 0 }
  $cond = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::AutomationIdProperty, "NotifyItemIcon")
  $items = $el.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)
  $target = '${esc(uiaName)}'
  foreach ($it in $items) {
    if ($it.Current.Name -eq $target) {
      $pat = $null
      if ($it.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pat)) {
        $pat.Invoke()
        Write-Output "OK"
      }
      break
    }
  }
} catch {}
`;
  const out = await runPowerShell(ps, 4000);
  return out.includes('OK');
}

async function killProcessTree(pids) {
  const list = Array.isArray(pids) ? pids.map(Number).filter((n) => n > 0) : [Number(pids)].filter((n) => n > 0);
  if (!list.length) return false;
  await runPowerShell(`Stop-Process -Id @(${list.join(',')}) -Force -ErrorAction SilentlyContinue`, 5000);
  return true;
}

function getQuickUserFolders() {
  const home = os.homedir();
  return [
    { name: 'Desktop', path: app.getPath('desktop') },
    { name: 'Downloads', path: app.getPath('downloads') },
    { name: 'Dokumente', path: app.getPath('documents') },
    { name: 'Bilder', path: app.getPath('pictures') },
    { name: 'Videos', path: app.getPath('videos') },
    { name: 'Benutzerordner', path: home }
  ];
}

function scanDesktopItems() {
  const desktopPaths = [
    app.getPath('desktop'),
    path.join(process.env.PUBLIC || 'C:\\Users\\Public', 'Desktop')
  ];
  const seen = new Set();
  const items = [];

  for (const dir of desktopPaths) {
    try {
      if (!fs.existsSync(dir)) continue;
      const entries = fs.readdirSync(dir);
      for (const entry of entries) {
        if (entry.toLowerCase() === 'desktop.ini') continue;
        const fullPath = path.join(dir, entry);
        const key = fullPath.toLowerCase();
        if (seen.has(key)) continue;
        seen.add(key);
        items.push(describePath(fullPath));
      }
    } catch {
      // Ignore
    }
  }
  return items;
}

async function sendKeyCombo(vkList) {
  if (!vkList || !vkList.length) return;
  const isExt = (vk) => vk === 0x5B || vk === 0x5C || (vk >= 0x21 && vk <= 0x2E);
  const downs = vkList
    .map((vk) => `[KeyCombo]::keybd_event(${vk}, 0, ${isExt(vk) ? 1 : 0}, [UIntPtr]::Zero)`)
    .join('\n');
  const ups = [...vkList]
    .reverse()
    .map((vk) => `[KeyCombo]::keybd_event(${vk}, 0, ${isExt(vk) ? 3 : 2}, [UIntPtr]::Zero)`)
    .join('\n');
  const ps = `
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class KeyCombo {
  [DllImport("user32.dll")]
  public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
}
"@
${downs}
Start-Sleep -Milliseconds 40
${ups}
`;
  await runPowerShell(ps, 4000);
}

async function sendMediaKey(action) {
  const vkMap = {
    playpause: 0xB3,
    next: 0xB0,
    prev: 0xB1,
    mute: 0xAD,
    volup: 0xAF,
    voldown: 0xAE
  };
  const vk = vkMap[action];
  if (vk) await sendKeyCombo([vk]);
}

const AUDIO_COM_CS = `
using System;
using System.Runtime.InteropServices;
[Guid("5CDF2C82-841E-4546-9722-0CF74078229A"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IAudioEndpointVolume {
  int RegisterControlChangeNotify(IntPtr pNotify);
  int UnregisterControlChangeNotify(IntPtr pNotify);
  int GetChannelCount(out uint pnChannelCount);
  int SetMasterVolumeLevel(float fLevelDB, Guid pguidEventContext);
  int SetMasterVolumeLevelScalar(float fLevel, Guid pguidEventContext);
  int GetMasterVolumeLevel(out float pfLevelDB);
  int GetMasterVolumeLevelScalar(out float pfLevel);
  int SetChannelVolumeLevel(uint nChannel, float fLevelDB, Guid pguidEventContext);
  int SetChannelVolumeLevelScalar(uint nChannel, float fLevel, Guid pguidEventContext);
  int GetChannelVolumeLevel(uint nChannel, out float pfLevelDB);
  int GetChannelVolumeLevelScalar(uint nChannel, out float pfLevel);
  int SetMute([MarshalAs(UnmanagedType.Bool)] bool bMute, Guid pguidEventContext);
  int GetMute(out bool pbMute);
}
[Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDevice {
  int Activate(ref Guid id, int clsCtx, IntPtr activationParams, out IAudioEndpointVolume aev);
}
[Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceEnumerator {
  int f();
  int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDevice endpoint);
}
[ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class MMDeviceEnumeratorComObject { }
public class MasterAudio {
  static IAudioEndpointVolume GetVol() {
    var enumerator = new MMDeviceEnumeratorComObject() as IMMDeviceEnumerator;
    IMMDevice dev;
    enumerator.GetDefaultAudioEndpoint(0, 1, out dev);
    var iid = typeof(IAudioEndpointVolume).GUID;
    IAudioEndpointVolume vol;
    dev.Activate(ref iid, 23, IntPtr.Zero, out vol);
    return vol;
  }
  public static int GetPercent() {
    var vol = GetVol();
    if (vol == null) return 50;
    float v; vol.GetMasterVolumeLevelScalar(out v);
    return (int)Math.Round(v * 100);
  }
  public static string GetStateJson() {
    var vol = GetVol();
    if (vol == null) return "{\"volume\":50,\"muted\":false}";
    float v; vol.GetMasterVolumeLevelScalar(out v);
    bool m; vol.GetMute(out m);
    return "{\"volume\":" + (int)Math.Round(v * 100) + ",\"muted\":" + (m ? "true" : "false") + "}";
  }
  public static void SetPercent(int p) {
    var vol = GetVol();
    if (vol == null) return;
    float v = Math.Max(0, Math.Min(100, p)) / 100.0f;
    vol.SetMasterVolumeLevelScalar(v, Guid.Empty);
    if (p > 0) vol.SetMute(false, Guid.Empty);
  }
  public static string ToggleMute() {
    var vol = GetVol();
    if (vol == null) return "{\"volume\":50,\"muted\":false}";
    bool m; vol.GetMute(out m);
    vol.SetMute(!m, Guid.Empty);
    float v; vol.GetMasterVolumeLevelScalar(out v);
    return "{\"volume\":" + (int)Math.Round(v * 100) + ",\"muted\":" + (!m ? "true" : "false") + "}";
  }
}
`;

let volQueueRunning = false;
let pendingVolTarget = null;

async function getAudioState() {
  const out = await runPowerShell(`Add-Type -TypeDefinition @'\n${AUDIO_COM_CS}\n'@; [MasterAudio]::GetStateJson()`);
  try {
    const parsed = JSON.parse(out);
    return {
      volume: Number.isFinite(Number(parsed.volume)) ? Number(parsed.volume) : 50,
      muted: !!parsed.muted
    };
  } catch {
    return { volume: 50, muted: false };
  }
}

async function getMasterVolume() {
  const st = await getAudioState();
  return st.volume;
}

async function toggleMasterMute() {
  const out = await runPowerShell(`Add-Type -TypeDefinition @'\n${AUDIO_COM_CS}\n'@; [MasterAudio]::ToggleMute()`);
  try {
    const parsed = JSON.parse(out);
    return {
      volume: Number.isFinite(Number(parsed.volume)) ? Number(parsed.volume) : 50,
      muted: !!parsed.muted
    };
  } catch {
    return { volume: 50, muted: false };
  }
}

async function setMasterVolume(percent) {
  const clamped = Math.max(0, Math.min(100, Math.round(Number(percent) || 0)));
  pendingVolTarget = clamped;
  if (volQueueRunning) return clamped;
  volQueueRunning = true;
  try {
    while (pendingVolTarget !== null) {
      const target = pendingVolTarget;
      pendingVolTarget = null;
      await runPowerShell(`Add-Type -TypeDefinition @'\n${AUDIO_COM_CS}\n'@; [MasterAudio]::SetPercent(${target})`);
    }
  } finally {
    volQueueRunning = false;
  }
  return clamped;
}

async function getBrightness() {
  const out = await runPowerShell(
    `$b = Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightness -ErrorAction SilentlyContinue | Select-Object -First 1; if ($b) { $b.CurrentBrightness }`
  );
  const parsed = parseInt(out, 10);
  return Number.isFinite(parsed) ? parsed : null;
}

async function setBrightness(percent) {
  const clamped = Math.max(5, Math.min(100, Math.round(Number(percent) || 50)));
  await runPowerShell(
    `$m = Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightnessMethods -ErrorAction SilentlyContinue | Select-Object -First 1; if ($m) { Invoke-CimMethod -InputObject $m -MethodName WmiSetBrightness -Arguments @{ Brightness = [byte]${clamped}; Timeout = [uint32]1 } | Out-Null }`
  );
  return clamped;
}

async function setWindowsMinAnimate(enabled) {
  const val = enabled ? 1 : 0;
  const ps = `
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class DpWinAnim {
  [StructLayout(LayoutKind.Sequential)] public struct ANIMATIONINFO { public uint cbSize; public int iMinAnimate; }
  [DllImport("user32.dll", SetLastError = true)]
  public static extern bool SystemParametersInfo(uint uiAction, uint uiParam, ref ANIMATIONINFO pvParam, uint fWinIni);
  public static void Set(int v) {
    var ai = new ANIMATIONINFO { cbSize = (uint)Marshal.SizeOf(typeof(ANIMATIONINFO)), iMinAnimate = v };
    SystemParametersInfo(0x0049, ai.cbSize, ref ai, 3);
  }
}
"@
[DpWinAnim]::Set(${val})
`;
  await runPowerShell(ps, 4000);
  return true;
}

async function launchTaskManagerReliably(sys32) {
  const tmPath = path.join(sys32, 'Taskmgr.exe');
  // Check if an invisible/trapped Taskmgr.exe (MainWindowHandle=0) is blocking single-instance launches
  const status = await runPowerShell(
    `$p = Get-Process -Name Taskmgr -ErrorAction SilentlyContinue | Select-Object -First 1; if (-not $p) { 'NONE' } elseif ($p.MainWindowHandle -eq 0) { 'HIDDEN' } else { 'VISIBLE:' + $p.MainWindowHandle }`,
    3000
  );
  if (status === 'HIDDEN') {
    await runPowerShell(
      `Start-Process -FilePath 'powershell.exe' -Verb RunAs -WindowStyle Hidden -ArgumentList '-NoProfile -ExecutionPolicy Bypass -Command "Stop-Process -Name Taskmgr -Force -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 250; Start-Process C:\\Windows\\System32\\Taskmgr.exe"'`,
      6000
    );
    return true;
  }
  await launchShellTool(tmPath);
  return true;
}

async function launchShellTool(target, args = '') {
  const esc = (s) => String(s || '').replace(/'/g, "''");
  if (!args) {
    try {
      const err = await shell.openPath(target);
      if (!err) return true;
    } catch {}
    await runPowerShell(`Start-Process -FilePath '${esc(target)}'`, 5000);
    return true;
  }
  await runPowerShell(`Start-Process -FilePath '${esc(target)}' -ArgumentList '${esc(args)}'`, 5000);
  return true;
}

async function runSystemAction(action) {
  const winDir = process.env.WINDIR || 'C:\\Windows';
  const sys32 = path.join(winDir, 'System32');
  switch (action) {
    case 'start-menu':
      await sendKeyCombo([0x5B]);
      break;
    case 'win-search':
      await sendKeyCombo([0x5B, 0x53]);
      break;
    case 'win-run':
      await sendKeyCombo([0x5B, 0x52]);
      break;
    case 'clipboard':
      await sendKeyCombo([0x5B, 0x56]); // Win+V
      break;
    case 'task-view':
      await sendKeyCombo([0x5B, 0x09]); // Win+Tab
      break;
    case 'notifications':
      await sendKeyCombo([0x5B, 0x4E]); // Win+N
      break;
    case 'emoji':
      await sendKeyCombo([0x5B, 0xBE]); // Win+.
      break;
    case 'project':
      await sendKeyCombo([0x5B, 0x50]); // Win+P
      break;
    case 'quick-settings':
      await sendKeyCombo([0x5B, 0x41]); // Win+A
      break;
    case 'win-x':
      await sendKeyCombo([0x5B, 0x58]); // Win+X
      break;
    case 'taskbar-settings':
      await shell.openExternal('ms-settings:taskbar');
      break;
    case 'display-settings':
      await shell.openExternal('ms-settings:display');
      break;
    case 'night-light':
      await shell.openExternal('ms-settings:nightlight');
      break;
    case 'sound-settings':
      await shell.openExternal('ms-settings:sound');
      break;
    case 'sound-mixer':
      await shell.openExternal('ms-settings:apps-volume');
      break;
    case 'sound-devices':
      await launchShellTool(path.join(sys32, 'control.exe'), 'mmsys.cpl');
      break;
    case 'wifi-settings':
      await shell.openExternal('ms-settings:network-wifi');
      break;
    case 'bluetooth-settings':
      await shell.openExternal('ms-settings:bluetooth');
      break;
    case 'vpn-settings':
      await shell.openExternal('ms-settings:network-vpn');
      break;
    case 'network-settings':
      await shell.openExternal('ms-settings:network-status');
      break;
    case 'mic-settings':
      await shell.openExternal('ms-settings:privacy-microphone');
      break;
    case 'airplane-mode':
      await shell.openExternal('ms-settings:network-airplanemode');
      break;
    case 'focus-settings':
      await shell.openExternal('ms-settings:quiethours');
      break;
    case 'windows-settings':
      await shell.openExternal('ms-settings:');
      break;
    case 'windows-update':
      await shell.openExternal('ms-settings:windowsupdate');
      break;
    case 'installed-apps':
      await shell.openExternal('ms-settings:appsfeatures');
      break;
    case 'startup-apps':
      await shell.openExternal('ms-settings:startupapps');
      break;
    case 'storage-settings':
      await shell.openExternal('ms-settings:storagesense');
      break;
    case 'power-settings':
      await shell.openExternal('ms-settings:powersleep');
      break;
    case 'system-info':
      await shell.openExternal('ms-settings:about');
      break;
    case 'personalization':
      await shell.openExternal('ms-settings:personalization');
      break;
    case 'account-settings':
      await shell.openExternal('ms-settings:yourinfo');
      break;
    case 'windows-security':
      await shell.openExternal('windowsdefender:');
      break;
    case 'snipping-tool':
      await shell.openExternal('ms-screenclip:');
      break;
    case 'recycle-bin':
      await launchShellTool(path.join(winDir, 'explorer.exe'), 'shell:RecycleBinFolder');
      break;
    case 'terminal':
      await runPowerShell("if (Get-Command wt.exe -ErrorAction SilentlyContinue) { Start-Process wt.exe } else { Start-Process powershell.exe }", 5000);
      break;
    case 'control-panel':
      await launchShellTool(path.join(sys32, 'control.exe'));
      break;
    case 'device-manager':
      await launchShellTool(path.join(sys32, 'devmgmt.msc'));
      break;
    case 'disk-management':
      await launchShellTool(path.join(sys32, 'diskmgmt.msc'));
      break;
    case 'services':
      await launchShellTool(path.join(sys32, 'services.msc'));
      break;
    case 'task-manager':
      await launchTaskManagerReliably(sys32);
      break;
    case 'calculator':
      try {
        await shell.openExternal('ms-calculator:');
      } catch {
        await launchShellTool(path.join(sys32, 'calc.exe'));
      }
      break;
    case 'show-desktop':
      await runPowerShell('(New-Object -ComObject Shell.Application).ToggleDesktop()', 4000);
      break;
    case 'explorer':
      await launchShellTool(path.join(winDir, 'explorer.exe'));
      break;
    case 'lock-pc':
      execFile(path.join(sys32, 'rundll32.exe'), ['user32.dll,LockWorkStation'], { windowsHide: true }, () => {});
      break;
    case 'sleep-pc':
      await runPowerShell("Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.Application]::SetSuspendState([System.Windows.Forms.PowerState]::Suspend, $false, $false)", 5000);
      break;
    case 'hibernate-pc':
      execFile(path.join(sys32, 'shutdown.exe'), ['/h'], { windowsHide: true }, () => {});
      break;
    case 'signout-pc':
      execFile(path.join(sys32, 'shutdown.exe'), ['/l'], { windowsHide: true }, () => {});
      break;
    case 'restart-pc':
      execFile(path.join(sys32, 'shutdown.exe'), ['/r', '/t', '0'], { windowsHide: true }, () => {});
      break;
    case 'shutdown-pc':
      execFile(path.join(sys32, 'shutdown.exe'), ['/s', '/t', '0'], { windowsHide: true }, () => {});
      break;
    default:
      break;
  }
}

const EMPTY_MEDIA_INFO = {
  active: false,
  title: '',
  artist: '',
  album: '',
  status: 'Stopped',
  appName: ''
};
let cachedDiskStats = { drives: [], ts: 0 };
let diskStatsInFlight = null;

async function getDiskStats(forceRefresh = false) {
  const now = Date.now();
  if (!forceRefresh && cachedDiskStats.drives.length > 0 && now - cachedDiskStats.ts < 15000) {
    return cachedDiskStats.drives;
  }
  if (diskStatsInFlight) return diskStatsInFlight;

  const ps = `
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$drives = [System.IO.DriveInfo]::GetDrives() | Where-Object { $_.DriveType -eq 'Fixed' -and $_.IsReady } | ForEach-Object {
  $total = [double]$_.TotalSize
  $free = [double]$_.AvailableFreeSpace
  $used = $total - $free
  $pct = if ($total -gt 0) { [int][Math]::Round(($used / $total) * 100) } else { 0 }
  $lbl = if ($_.VolumeLabel) { $_.VolumeLabel.Trim() } else { '' }
  [pscustomobject]@{
    letter  = $_.Name.TrimEnd('\\')
    mount   = $_.Name
    label   = if ($lbl) { $lbl } else { 'Lokaler Datenträger' }
    usedGb  = [Math]::Round($used / 1GB, 1)
    totalGb = [Math]::Round($total / 1GB, 1)
    freeGb  = [Math]::Round($free / 1GB, 1)
    percent = $pct
  }
}
ConvertTo-Json -InputObject @($drives) -Compress
`;

  diskStatsInFlight = (async () => {
    try {
      const out = await runPowerShell(ps);
      if (out) {
        const parsed = JSON.parse(out);
        const list = (Array.isArray(parsed) ? parsed : [parsed]).filter((d) => d && d.letter);
        cachedDiskStats = { drives: list, ts: Date.now() };
        return list;
      }
    } catch {
      // Keep last cached result
    } finally {
      diskStatsInFlight = null;
    }
    return cachedDiskStats.drives;
  })();

  return diskStatsInFlight;
}

async function getMediaInfo() {
  const scriptPath = path.join(__dirname, 'media-info.ps1').replace(/app\.asar([\\/])/, 'app.asar.unpacked$1');
  return new Promise((resolve) => {
    execFile(
      'powershell.exe',
      ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', scriptPath],
      { windowsHide: true, encoding: 'utf8' },
      (err, stdout) => {
        if (err || !stdout) return resolve({ ...EMPTY_MEDIA_INFO });
        try {
          const parsed = JSON.parse(stdout.trim());
          resolve({ ...EMPTY_MEDIA_INFO, ...(parsed || {}) });
        } catch {
          resolve({ ...EMPTY_MEDIA_INFO });
        }
      }
    );
  });
}

let cachedProTelemetry = { data: null, ts: 0 };
let proTelemetryInFlight = null;
let lastNetSample = null;

async function getProTelemetry() {
  const now = Date.now();
  if (cachedProTelemetry.data && now - cachedProTelemetry.ts < 1500) {
    return cachedProTelemetry.data;
  }
  if (proTelemetryInFlight) return proTelemetryInFlight;

  proTelemetryInFlight = (async () => {
    try {
      const base = await getSystemStats();
      const cpus = os.cpus() || [];
      const cpuModel = cpus[0] ? cpus[0].model.replace(/\(R\)|\(TM\)|CPU|Processor/gi, '').replace(/\s+/g, ' ').trim() : 'CPU';
      const cpuCores = cpus.length || 1;
      const cpuSpeedGhz = cpus[0] && cpus[0].speed ? (cpus[0].speed / 1000).toFixed(2) : '--';

      const ps = `
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$gpu = $null
$nv = Get-Command nvidia-smi -ErrorAction SilentlyContinue
if ($nv) {
  try {
    $line = (& nvidia-smi --query-gpu=name,utilization.gpu,temperature.gpu,memory.used,memory.total,power.draw,fan.speed --format=csv,noheader,nounits 2>$null | Select-Object -First 1)
    if ($line) {
      $p = $line -split ','
      if ($p.Count -ge 5 -and $p[1].Trim() -match '^[0-9.]+$' -and $p[2].Trim() -match '^[0-9.]+$' -and $p[3].Trim() -match '^[0-9.]+$' -and $p[4].Trim() -match '^[0-9.]+$') {
        $gpu = [pscustomobject]@{
          name = $p[0].Trim()
          load = [int][Math]::Round([double]$p[1].Trim())
          tempC = [int][Math]::Round([double]$p[2].Trim())
          vramUsedMb = [int][Math]::Round([double]$p[3].Trim())
          vramTotalMb = [int][Math]::Round([double]$p[4].Trim())
          powerW = if ($p.Count -ge 6 -and $p[5].Trim() -match '^[0-9.]+$') { [Math]::Round([double]$p[5].Trim(), 1) } else { $null }
          fanPct = if ($p.Count -ge 7 -and $p[6].Trim() -match '^[0-9.]+$') { [int][Math]::Round([double]$p[6].Trim()) } else { $null }
        }
      }
    }
  } catch {}
}
$rx = 0L; $tx = 0L; $nicName = ''; $bestSum = -1L
try {
  $nics = [System.Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces() | Where-Object {
    $_.OperationalStatus -eq 'Up' -and $_.NetworkInterfaceType -ne 'Loopback' -and $_.NetworkInterfaceType -ne 'Tunnel' -and $_.Description -notmatch 'Hyper-V|vEthernet|WSL|VMware|VirtualBox|Bluetooth|TAP-'
  }
  foreach ($n in $nics) {
    $st = $n.GetIPStatistics()
    $rx += $st.BytesReceived
    $tx += $st.BytesSent
    $sum = $st.BytesReceived + $st.BytesSent
    if ($sum -gt $bestSum) { $bestSum = $sum; $nicName = $n.Name }
  }
} catch {}
$procs = (Get-Process -ErrorAction SilentlyContinue).Count
ConvertTo-Json -InputObject ([pscustomobject]@{ gpu = $gpu; rx = $rx; tx = $tx; nic = $nicName; procs = $procs }) -Compress
`;
      let gpu = null;
      let netDownBps = 0;
      let netUpBps = 0;
      let nicName = '';
      let procCount = 0;

      const out = await runPowerShell(ps);
      if (out) {
        try {
          const parsed = JSON.parse(out);
          if (parsed.gpu) {
            const g = parsed.gpu;
            const totalGb = +(g.vramTotalMb / 1024).toFixed(1);
            const usedGb = +(g.vramUsedMb / 1024).toFixed(1);
            gpu = {
              name: g.name.replace(/^NVIDIA\s+GeForce\s+/i, '').trim(),
              load: Math.max(0, Math.min(100, Number(g.load) || 0)),
              tempC: Number(g.tempC) || 0,
              vramUsedGb: usedGb,
              vramTotalGb: totalGb,
              vramPercent: g.vramTotalMb > 0 ? Math.round((g.vramUsedMb / g.vramTotalMb) * 100) : 0,
              powerW: g.powerW,
              fanPct: g.fanPct
            };
          }
          const rx = Number(parsed.rx) || 0;
          const tx = Number(parsed.tx) || 0;
          nicName = parsed.nic || '';
          procCount = Number(parsed.procs) || 0;
          const ts = Date.now();
          if (lastNetSample && ts > lastNetSample.ts) {
            const dt = (ts - lastNetSample.ts) / 1000;
            netDownBps = Math.max(0, Math.round((rx - lastNetSample.rx) / dt));
            netUpBps = Math.max(0, Math.round((tx - lastNetSample.tx) / dt));
          }
          lastNetSample = { rx, tx, ts };
        } catch {}
      }

      const data = {
        ...base,
        cpuModel,
        cpuCores,
        cpuSpeedGhz,
        gpu,
        net: { name: nicName, downBps: netDownBps, upBps: netUpBps },
        procCount
      };
      cachedProTelemetry = { data, ts: Date.now() };
      return data;
    } finally {
      proTelemetryInFlight = null;
    }
  })();

  return proTelemetryInFlight;
}

async function getTrayApps() {
  const scriptPath = path.join(__dirname, 'tray-apps.ps1').replace(/app\.asar([\\/])/, 'app.asar.unpacked$1');
  return new Promise((resolve) => {
    execFile(
      'powershell.exe',
      ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', scriptPath, '-SelfPid', String(process.pid)],
      { windowsHide: true, encoding: 'utf8' },
      (err, stdout) => {
        if (err || !stdout) return resolve([]);
        try {
          const parsed = JSON.parse(stdout.trim());
          resolve(Array.isArray(parsed) ? parsed : [parsed]);
        } catch {
          resolve([]);
        }
      }
    );
  });
}

async function killProcessByPid(pid) {
  const n = Number(pid);
  if (!n || n <= 0) return false;
  await runPowerShell(`Stop-Process -Id ${n} -Force -ErrorAction SilentlyContinue`);
  return true;
}

let cachedNetPing = { data: null, ts: 0 };
let netPingInFlight = null;
let lastNetPingSample = null;
const netPingLossWindow = [];
const netPingMsWindow = [];

async function getNetPingStats() {
  const now = Date.now();
  if (cachedNetPing.data && now - cachedNetPing.ts < 2000) {
    return cachedNetPing.data;
  }
  if (netPingInFlight) return netPingInFlight;

  netPingInFlight = (async () => {
    try {
      const ps = `
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$rx = 0L; $tx = 0L; $nicName = ''
try {
  $nics = [System.Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces() | Where-Object {
    $_.OperationalStatus -eq 'Up' -and $_.NetworkInterfaceType -ne 'Loopback' -and $_.NetworkInterfaceType -ne 'Tunnel'
  }
  $bestTraffic = -1L
  foreach ($n in $nics) {
    $st = $n.GetIPStatistics()
    $rx += $st.BytesReceived
    $tx += $st.BytesSent
    $sum = $st.BytesReceived + $st.BytesSent
    if ($sum -gt $bestTraffic) {
      $bestTraffic = $sum
      $nicName = $n.Name
    }
  }
} catch {}

$cfMs = $null; $ggMs = $null
try {
  $p1 = New-Object System.Net.NetworkInformation.Ping
  $p2 = New-Object System.Net.NetworkInformation.Ping
  $t1 = $p1.SendPingAsync('1.1.1.1', 1000)
  $t2 = $p2.SendPingAsync('8.8.8.8', 1000)
  [void][System.Threading.Tasks.Task]::WhenAll(@($t1, $t2)).Wait(1200)
  if ($t1.Status -eq 'RanToCompletion' -and $t1.Result.Status -eq 'Success') { $cfMs = [int]$t1.Result.RoundtripTime }
  if ($t2.Status -eq 'RanToCompletion' -and $t2.Result.Status -eq 'Success') { $ggMs = [int]$t2.Result.RoundtripTime }
  $p1.Dispose(); $p2.Dispose()
} catch {}

ConvertTo-Json -InputObject ([pscustomobject]@{
  nic = $nicName
  rx = $rx
  tx = $tx
  cfMs = $cfMs
  ggMs = $ggMs
}) -Compress
`;
      let nicName = '';
      let downBps = 0;
      let upBps = 0;
      let cloudflareMs = null;
      let googleMs = null;

      const out = await runPowerShell(ps);
      if (out) {
        try {
          const parsed = JSON.parse(out);
          nicName = parsed.nic || '';
          const rx = Number(parsed.rx) || 0;
          const tx = Number(parsed.tx) || 0;
          const ts = Date.now();
          if (lastNetPingSample && ts > lastNetPingSample.ts) {
            const dt = (ts - lastNetPingSample.ts) / 1000;
            downBps = Math.max(0, Math.round((rx - lastNetPingSample.rx) / dt));
            upBps = Math.max(0, Math.round((tx - lastNetPingSample.tx) / dt));
          }
          lastNetPingSample = { rx, tx, ts };
          cloudflareMs = typeof parsed.cfMs === 'number' ? parsed.cfMs : null;
          googleMs = typeof parsed.ggMs === 'number' ? parsed.ggMs : null;
        } catch {}
      }

      const pingMs = cloudflareMs !== null ? cloudflareMs : googleMs;
      netPingLossWindow.push(pingMs !== null);
      if (netPingLossWindow.length > 20) netPingLossWindow.shift();
      const lostCount = netPingLossWindow.filter((ok) => !ok).length;
      const packetLossPct = netPingLossWindow.length ? Math.round((lostCount / netPingLossWindow.length) * 100) : 0;

      let jitterMs = 0;
      if (pingMs !== null) {
        netPingMsWindow.push(pingMs);
        if (netPingMsWindow.length > 10) netPingMsWindow.shift();
        if (netPingMsWindow.length >= 2) {
          let diffSum = 0;
          for (let i = 1; i < netPingMsWindow.length; i++) {
            diffSum += Math.abs(netPingMsWindow[i] - netPingMsWindow[i - 1]);
          }
          jitterMs = Math.round(diffSum / (netPingMsWindow.length - 1));
        }
      }

      const data = {
        nicName: nicName || 'Netzwerk',
        downBps,
        upBps,
        cloudflareMs,
        googleMs,
        pingMs,
        packetLossPct,
        jitterMs,
        online: pingMs !== null,
        ts: Date.now()
      };
      cachedNetPing = { data, ts: data.ts };
      return data;
    } finally {
      netPingInFlight = null;
    }
  })();

  return netPingInFlight;
}

let cachedTrayStatus = { data: { micActive: false, micApp: '', netConnected: true, netType: 'ethernet', volume: 50, muted: false }, ts: 0 };
let trayStatusInFlight = null;

async function getTrayStatus() {
  const now = Date.now();
  if (now - cachedTrayStatus.ts < 3500) return cachedTrayStatus.data;
  if (trayStatusInFlight) return trayStatusInFlight;
  trayStatusInFlight = (async () => {
    const ps = `
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$micApps = New-Object System.Collections.Generic.List[string]
try {
  $roots = @(
    'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone',
    'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone\\NonPackaged'
  )
  foreach ($r in $roots) {
    if (-not (Test-Path $r)) { continue }
    Get-ChildItem $r -ErrorAction SilentlyContinue | ForEach-Object {
      $p = Get-ItemProperty $_.PSPath -ErrorAction SilentlyContinue
      if ($p -and $p.LastUsedTimeStart -gt 0 -and $p.LastUsedTimeStop -eq 0) {
        $leaf = Split-Path $_.Name -Leaf
        $clean = ''
        if ($leaf.Contains('#')) {
          $parts = $leaf -split '#'
          $clean = [System.IO.Path]::GetFileNameWithoutExtension($parts[-1])
        } else {
          $clean = ($leaf -replace '_[a-z0-9]{13}$', '')
          if ($clean -match '\\.([^.]+)$') { $clean = $Matches[1] }
        }
        if ($clean -and -not $micApps.Contains($clean)) { $micApps.Add($clean) }
      }
    }
  }
} catch {}
$netType = 'none'
try {
  $nics = [System.Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces() | Where-Object {
    $_.OperationalStatus -eq 'Up' -and $_.NetworkInterfaceType -ne 'Loopback' -and $_.NetworkInterfaceType -ne 'Tunnel' -and $_.Description -notmatch 'Hyper-V|vEthernet|WSL|VMware|VirtualBox|Bluetooth|TAP-|Tailscale|ZeroTier'
  }
  $hasEth = $false; $hasWifi = $false
  foreach ($n in $nics) {
    $gws = $n.GetIPProperties().GatewayAddresses
    if (-not $gws -or $gws.Count -eq 0) { continue }
    if ($n.NetworkInterfaceType -eq 'Wireless80211') { $hasWifi = $true }
    else { $hasEth = $true }
  }
  if ($hasEth) { $netType = 'ethernet' }
  elseif ($hasWifi) { $netType = 'wifi' }
} catch {}
$micJoined = ($micApps -join ', ')
ConvertTo-Json -InputObject ([pscustomobject]@{ micActive = ($micJoined -ne ''); micApp = $micJoined; netConnected = ($netType -ne 'none'); netType = $netType }) -Compress
`;
    try {
      const [out, audio] = await Promise.all([runPowerShell(ps), getAudioState()]);
      if (out) {
        const parsed = JSON.parse(out);
        cachedTrayStatus = {
          data: { ...parsed, volume: audio.volume, muted: audio.muted },
          ts: Date.now()
        };
      }
    } catch {} finally {
      trayStatusInFlight = null;
    }
    return cachedTrayStatus.data;
  })();
  return trayStatusInFlight;
}

module.exports = {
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
  scanWindowsTaskbarPins,
  scanWindowsTaskbarPinsAsync,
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
};
