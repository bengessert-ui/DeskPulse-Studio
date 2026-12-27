const fs = require('fs');
const os = require('os');
const path = require('path');
const { execFile, execFileSync } = require('child_process');

/**
 * Runs a PowerShell snippet silently.
 */
function runPs(script, timeoutMs = 6000) {
  return new Promise((resolve) => {
    execFile(
      'powershell.exe',
      ['-NoProfile', '-NonInteractive', '-WindowStyle', 'Hidden', '-Command', script],
      { windowsHide: true, timeout: timeoutMs, maxBuffer: 4 * 1024 * 1024 },
      (err, stdout) => {
        if (err) resolve({ ok: false, output: '', error: err.message });
        else resolve({ ok: true, output: (stdout || '').trim() });
      }
    );
  });
}

function runPsSync(script) {
  try {
    execFileSync(
      'powershell.exe',
      ['-NoProfile', '-NonInteractive', '-WindowStyle', 'Hidden', '-Command', script],
      { windowsHide: true, timeout: 4000 }
    );
    return true;
  } catch {
    return false;
  }
}

/**
 * Extracts numeric HWND from Electron BrowserWindow.getNativeWindowHandle().
 */
function getHwndNumber(win) {
  if (!win || win.isDestroyed()) return 0;
  const buf = win.getNativeWindowHandle();
  if (buf.length >= 8) {
    return Number(buf.readBigInt64LE(0));
  }
  return buf.readInt32LE(0);
}

/**
 * Pins an Electron window strictly to the Windows Desktop layer (behind normal app windows,
 * stays visible on Win+D, still clickable and accepts Drag & Drop).
 */
async function pinWindowToDesktop(win) {
  const hwnd = getHwndNumber(win);
  if (!hwnd) return false;

  const ps = `
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class DeskPin {
  [DllImport("user32.dll", SetLastError = true)]
  public static extern IntPtr FindWindow(string lpClassName, string lpWindowName);

  [DllImport("user32.dll", SetLastError = true)]
  public static extern IntPtr FindWindowEx(IntPtr parentHandle, IntPtr childAfter, string className, string windowTitle);

  [DllImport("user32.dll", EntryPoint = "SetWindowLongPtr")]
  public static extern IntPtr SetWindowLongPtr(IntPtr hWnd, int nIndex, IntPtr dwNewLong);

  [DllImport("user32.dll", SetLastError = true)]
  public static extern bool SetWindowPos(IntPtr hWnd, IntPtr hWndInsertAfter, int X, int Y, int cx, int cy, uint uFlags);

  public static void AttachToDesktop(long targetHwnd) {
    IntPtr hWnd = new IntPtr(targetHwnd);
    IntPtr progman = FindWindow("Progman", null);
    IntPtr desktopOwner = progman;

    // Look for the WorkerW that hosts SHELLDLL_DefView (Win 10/11 desktop icons layer)
    IntPtr worker = IntPtr.Zero;
    while ((worker = FindWindowEx(IntPtr.Zero, worker, "WorkerW", null)) != IntPtr.Zero) {
      IntPtr defView = FindWindowEx(worker, IntPtr.Zero, "SHELLDLL_DefView", null);
      if (defView != IntPtr.Zero) {
        desktopOwner = worker;
        break;
      }
    }

    if (desktopOwner != IntPtr.Zero) {
      // GWLP_HWNDPARENT = -8 (sets owner to desktop layer so Win+D does not hide it and it stays on desktop)
      SetWindowLongPtr(hWnd, -8, desktopOwner);
    }

    // HWND_BOTTOM = 1, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE = 0x0013
    SetWindowPos(hWnd, new IntPtr(1), 0, 0, 0, 0, 0x0013);
  }
}
"@
[DeskPin]::AttachToDesktop(${hwnd})
`;
  const res = await runPs(ps);
  return res.ok;
}

/**
 * Sends a window to the bottom of the Z-order without activating it.
 */
async function sendWindowToBottom(win) {
  const hwnd = getHwndNumber(win);
  if (!hwnd) return false;
  const ps = `
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class ZOrderHelper {
  [DllImport("user32.dll", SetLastError = true)]
  public static extern bool SetWindowPos(IntPtr hWnd, IntPtr hWndInsertAfter, int X, int Y, int cx, int cy, uint uFlags);
}
"@
[ZOrderHelper]::SetWindowPos([IntPtr]${hwnd}, [IntPtr]1, 0, 0, 0, 0, 0x0013)
`;
  const res = await runPs(ps);
  return res.ok;
}

/**
 * Places a window at exact physical screen coordinates bypassing Electron's workArea clamping.
 */
async function forceWindowBounds(win, physBounds, topmost = true) {
  const hwnd = getHwndNumber(win);
  if (!hwnd || !physBounds) return false;
  const x = Math.round(physBounds.x);
  const y = Math.round(physBounds.y);
  const w = Math.max(100, Math.round(physBounds.width));
  const h = Math.max(32, Math.round(physBounds.height));
  const insertAfter = topmost ? -1 : 0; // HWND_TOPMOST = -1, HWND_TOP = 0
  const ps = `
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class BoundsHelper {
  [DllImport("user32.dll")] private static extern bool SetProcessDpiAwarenessContext(IntPtr dpiContext);
  [DllImport("user32.dll")] private static extern bool SetProcessDPIAware();
  [DllImport("user32.dll", SetLastError = true)]
  private static extern bool SetWindowPos(IntPtr hWnd, IntPtr hWndInsertAfter, int X, int Y, int cx, int cy, uint uFlags);
  public static void Place(long hwnd, int after, int x, int y, int w, int h) {
    try { SetProcessDpiAwarenessContext(new IntPtr(-4)); }
    catch { try { SetProcessDPIAware(); } catch {} }
    // SWP_NOACTIVATE = 0x0010
    SetWindowPos(new IntPtr(hwnd), new IntPtr(after), x, y, w, h, 0x0010);
  }
}
"@
[BoundsHelper]::Place(${hwnd}, ${insertAfter}, ${x}, ${y}, ${w}, ${h})
`;
  const res = await runPs(ps);
  return res.ok;
}

/**
 * Shows or hides the native Windows Taskbar (Shell_TrayWnd & secondary taskbars).
 */
function buildTaskbarPs(visible) {
  const cmd = visible ? 5 : 0; // SW_SHOW = 5, SW_HIDE = 0
  return `
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class TaskbarCtrl {
  [DllImport("user32.dll", SetLastError = true)]
  public static extern IntPtr FindWindow(string lpClassName, string lpWindowName);

  [DllImport("user32.dll", SetLastError = true)]
  public static extern IntPtr FindWindowEx(IntPtr parentHandle, IntPtr childAfter, string className, string windowTitle);

  [DllImport("user32.dll")]
  public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);

  public static void SetVisible(int showCmd) {
    IntPtr tray = FindWindow("Shell_TrayWnd", null);
    if (tray != IntPtr.Zero) ShowWindow(tray, showCmd);

    // On restore (SW_SHOW), ensure secondary taskbars are also visible; do NOT hide secondary taskbars while DeskPulse only renders on primary!
    if (showCmd != 0) {
      IntPtr sec = IntPtr.Zero;
      while ((sec = FindWindowEx(IntPtr.Zero, sec, "Shell_SecondaryTrayWnd", null)) != IntPtr.Zero) {
        ShowWindow(sec, showCmd);
      }
    }
  }
}
"@
[TaskbarCtrl]::SetVisible(${cmd})
`;
}

async function setWindowsTaskbarVisible(visible) {
  const res = await runPs(buildTaskbarPs(visible));
  return res.ok;
}

function setWindowsTaskbarVisibleSync(visible) {
  return runPsSync(buildTaskbarPs(visible));
}

function buildWorkAreaPs(action, position = 'bottom', reservePx = 0) {
  const safePos = position === 'top' ? 'top' : 'bottom';
  const safePx = Math.max(0, Math.round(Number(reservePx) || 0));
  const callLine =
    action === 'reserve'
      ? `[WorkAreaCtrl]::Reserve("${safePos}", ${safePx})`
      : `[WorkAreaCtrl]::RestoreDefault()`;
  return `
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class WorkAreaCtrl {
  private const uint SPI_SETWORKAREA = 0x002F;
  private const uint SPIF_SENDCHANGE = 0x0002;
  private const uint MONITOR_DEFAULTTOPRIMARY = 1;
  private const uint ABM_GETSTATE = 0x00000004;
  private const int ABS_AUTOHIDE = 0x00000001;

  [StructLayout(LayoutKind.Sequential)]
  public struct RECT { public int Left, Top, Right, Bottom; }

  [StructLayout(LayoutKind.Sequential)]
  public struct POINT { public int X, Y; }

  [StructLayout(LayoutKind.Sequential)]
  public struct MONITORINFO {
    public int cbSize;
    public RECT rcMonitor;
    public RECT rcWork;
    public uint dwFlags;
  }

  [StructLayout(LayoutKind.Sequential)]
  public struct APPBARDATA {
    public int cbSize;
    public IntPtr hWnd;
    public uint uCallbackMessage;
    public uint uEdge;
    public RECT rc;
    public IntPtr lParam;
  }

  [DllImport("user32.dll")] private static extern bool SetProcessDpiAwarenessContext(IntPtr dpiContext);
  [DllImport("user32.dll")] private static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] private static extern IntPtr MonitorFromPoint(POINT pt, uint dwFlags);
  [DllImport("user32.dll")] private static extern bool GetMonitorInfo(IntPtr hMonitor, ref MONITORINFO lpmi);
  [DllImport("user32.dll", SetLastError = true)] private static extern bool SystemParametersInfo(uint uiAction, uint uiParam, ref RECT pvParam, uint fWinIni);
  [DllImport("user32.dll")] private static extern IntPtr FindWindow(string lpClassName, string lpWindowName);
  [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
  [DllImport("shell32.dll")] private static extern uint SHAppBarMessage(uint dwMessage, ref APPBARDATA pData);

  private static void EnsureDpiAware() {
    try { SetProcessDpiAwarenessContext(new IntPtr(-4)); }
    catch { try { SetProcessDPIAware(); } catch {} }
  }

  private static RECT GetPrimaryMonitorRect() {
    MONITORINFO mi = new MONITORINFO();
    mi.cbSize = Marshal.SizeOf(typeof(MONITORINFO));
    IntPtr mon = MonitorFromPoint(new POINT { X = 0, Y = 0 }, MONITOR_DEFAULTTOPRIMARY);
    GetMonitorInfo(mon, ref mi);
    return mi.rcMonitor;
  }

  public static bool Reserve(string position, int reservePx) {
    EnsureDpiAware();
    RECT rc = GetPrimaryMonitorRect();
    int maxReserve = (rc.Bottom - rc.Top) / 3;
    int px = Math.Max(0, Math.Min(reservePx, maxReserve));
    if (position == "top") rc.Top += px;
    else rc.Bottom -= px;
    return SystemParametersInfo(SPI_SETWORKAREA, 0, ref rc, SPIF_SENDCHANGE);
  }

  public static bool RestoreDefault() {
    EnsureDpiAware();
    RECT rc = GetPrimaryMonitorRect();
    APPBARDATA abd = new APPBARDATA();
    abd.cbSize = Marshal.SizeOf(typeof(APPBARDATA));
    bool autoHide = (SHAppBarMessage(ABM_GETSTATE, ref abd) & ABS_AUTOHIDE) != 0;

    IntPtr tray = FindWindow("Shell_TrayWnd", null);
    if (!autoHide && tray != IntPtr.Zero && IsWindowVisible(tray)) {
      RECT tr;
      if (GetWindowRect(tray, out tr)) {
        int tw = tr.Right - tr.Left;
        int th = tr.Bottom - tr.Top;
        int mw = rc.Right - rc.Left;
        int mh = rc.Bottom - rc.Top;
        if (tw >= mw - 20 && th > 0 && th < mh / 3) {
          if (tr.Top <= rc.Top + 10) rc.Top = Math.Max(rc.Top, tr.Bottom);
          else if (tr.Bottom >= rc.Bottom - 10) rc.Bottom = Math.Min(rc.Bottom, tr.Top);
        } else if (th >= mh - 20 && tw > 0 && tw < mw / 3) {
          if (tr.Left <= rc.Left + 10) rc.Left = Math.Max(rc.Left, tr.Right);
          else if (tr.Right >= rc.Right - 10) rc.Right = Math.Min(rc.Right, tr.Left);
        }
      }
    }
    return SystemParametersInfo(SPI_SETWORKAREA, 0, ref rc, SPIF_SENDCHANGE);
  }
}
"@
${callLine}
`;
}

async function setPrimaryWorkArea(position, reservePx) {
  const res = await runPs(buildWorkAreaPs('reserve', position, reservePx));
  return res.ok;
}

async function restorePrimaryWorkArea() {
  const res = await runPs(buildWorkAreaPs('restore'));
  return res.ok;
}

function restorePrimaryWorkAreaSync() {
  return runPsSync(buildWorkAreaPs('restore'));
}

/**
 * Registers or removes the "DeskPulse Studio" cascading submenu in the Windows Desktop right-click menu
 * under HKCU\Software\Classes\DesktopBackground\Shell\DeskPulse (no admin rights required).
 */
async function setDesktopContextMenu(enabled, launchExe, appPath) {
  const baseKey = 'HKCU:\\Software\\Classes\\DesktopBackground\\Shell\\DeskPulse';

  if (!enabled) {
    const ps = `if (Test-Path '${baseKey}') { Remove-Item -Path '${baseKey}' -Recurse -Force }`;
    const res = await runPs(ps);
    return res.ok;
  }

  const esc = (s) => String(s).replace(/'/g, "''");
  const baseCmd = appPath
    ? `"${launchExe}" "${appPath}"`
    : `"${launchExe}"`;

  const ps = `
$base = '${baseKey}'
if (Test-Path $base) { Remove-Item -Path $base -Recurse -Force }

New-Item -Path $base -Force | Out-Null
Set-ItemProperty -Path $base -Name 'MUIVerb' -Value 'DeskPulse Studio'
Set-ItemProperty -Path $base -Name 'SubCommands' -Value ''
Set-ItemProperty -Path $base -Name 'Icon' -Value '${esc(launchExe)},0'

$entries = @(
  @{ Key = '01_NewFence'; Label = 'Neue Kachel erstellen'; Action = 'new-fence' },
  @{ Key = '02_ToggleClean'; Label = 'Kacheln aus-/einblenden (Clean Desktop)'; Action = 'toggle-fences' },
  @{ Key = '03_ToggleLock'; Label = 'Kacheln sperren / entsperren'; Action = 'toggle-lock' },
  @{ Key = '04_OpenStudio'; Label = 'DeskPulse Studio öffnen'; Action = 'open-studio' }
)

foreach ($e in $entries) {
  $sub = "$base\\shell\\$($e.Key)"
  $cmd = "$sub\\command"
  New-Item -Path $cmd -Force | Out-Null
  Set-ItemProperty -Path $sub -Name 'MUIVerb' -Value $e.Label
  Set-ItemProperty -Path $cmd -Name '(Default)' -Value ('${esc(baseCmd)} --deskpulse-action=' + $e.Action)
}
`;
  const res = await runPs(ps);
  return res.ok;
}

/**
 * Hides or shows ALL native Windows Desktop icons (SysListView32 inside SHELLDLL_DefView)
 * instantly without restarting Explorer.
 */
function buildDesktopIconsPs(visible) {
  const cmd = visible ? 5 : 0; // SW_SHOW = 5, SW_HIDE = 0
  return `
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class DesktopIconsCtrl {
  [DllImport("user32.dll", SetLastError = true)]
  public static extern IntPtr FindWindow(string lpClassName, string lpWindowName);

  [DllImport("user32.dll", SetLastError = true)]
  public static extern IntPtr FindWindowEx(IntPtr parentHandle, IntPtr childAfter, string className, string windowTitle);

  [DllImport("user32.dll")]
  public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);

  [DllImport("user32.dll")]
  public static extern bool InvalidateRect(IntPtr hWnd, IntPtr lpRect, bool bErase);

  [DllImport("user32.dll")]
  public static extern bool UpdateWindow(IntPtr hWnd);

  public static bool SetVisible(int showCmd) {
    IntPtr defView = IntPtr.Zero;
    IntPtr progman = FindWindow("Progman", null);
    if (progman != IntPtr.Zero) {
      defView = FindWindowEx(progman, IntPtr.Zero, "SHELLDLL_DefView", null);
    }
    if (defView == IntPtr.Zero) {
      IntPtr worker = IntPtr.Zero;
      while ((worker = FindWindowEx(IntPtr.Zero, worker, "WorkerW", null)) != IntPtr.Zero) {
        defView = FindWindowEx(worker, IntPtr.Zero, "SHELLDLL_DefView", null);
        if (defView != IntPtr.Zero) break;
      }
    }
    if (defView != IntPtr.Zero) {
      IntPtr listView = FindWindowEx(defView, IntPtr.Zero, "SysListView32", null);
      if (listView != IntPtr.Zero) {
        ShowWindow(listView, showCmd);
        if (showCmd != 0) {
          InvalidateRect(listView, IntPtr.Zero, true);
          UpdateWindow(listView);
        }
        return true;
      }
    }
    return false;
  }
}
"@
if ([DesktopIconsCtrl]::SetVisible(${cmd})) { Write-Output 'OK' }
`;
}

async function setDesktopIconsVisible(visible) {
  const res = await runPs(buildDesktopIconsPs(visible));
  return res.ok && res.output.includes('OK');
}

function setDesktopIconsVisibleSync(visible) {
  return runPsSync(buildDesktopIconsPs(visible));
}

/**
 * Enables or disables the direct Windows 11 Desktop right-click menu (so DeskPulse Studio
 * appears immediately on the first right-click without "Weitere Optionen anzeigen").
 */
async function setWin11DirectContextMenu(enabled, restartExplorer = false) {
  const clsidKey = 'HKCU:\\Software\\Classes\\CLSID\\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}';
  const inprocKey = `${clsidKey}\\InprocServer32`;

  const ps = enabled
    ? `
      $changed = $false
      if (-not (Test-Path '${inprocKey}')) {
        New-Item -Path '${inprocKey}' -Force | Out-Null
        Set-ItemProperty -Path '${inprocKey}' -Name '(Default)' -Value ''
        $changed = $true
      }
      if ($changed -and ${restartExplorer ? '$true' : '$false'}) {
        Stop-Process -Name explorer -Force -ErrorAction SilentlyContinue
      }
      Write-Output $changed
    `
    : `
      $changed = $false
      if (Test-Path '${clsidKey}') {
        Remove-Item -Path '${clsidKey}' -Recurse -Force
        $changed = $true
      }
      if ($changed -and ${restartExplorer ? '$true' : '$false'}) {
        Stop-Process -Name explorer -Force -ErrorAction SilentlyContinue
      }
      Write-Output $changed
    `;

  const res = await runPs(ps);
  return res.ok;
}

/**
 * Captures live Windows Desktop icon (X, Y) positions via SysListView32 into JSON.
 */
async function backupDesktopLayout(backupFilePath) {
  const helper = path.join(__dirname, 'desktop-icons-helper.ps1').replace(/([\\/])app\.asar([\\/])/, '$1app.asar.unpacked$2');
  return new Promise((resolve) => {
    execFile(
      'powershell.exe',
      ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', helper, '-Mode', 'save', '-FilePath', backupFilePath],
      { windowsHide: true },
      (err, stdout) => {
        resolve(!err && String(stdout || '').includes('SAVED:'));
      }
    );
  });
}

/**
 * Restores live Windows Desktop icon (X, Y) positions instantaneously via SysListView32.
 */
async function restoreDesktopLayout(backupFilePath) {
  if (!backupFilePath) return false;
  if (String(backupFilePath).toLowerCase().endsWith('.reg')) {
    const esc = (s) => String(s).replace(/'/g, "''");
    const res = await runPs(`if (Test-Path '${esc(backupFilePath)}') { & reg.exe import "${esc(backupFilePath)}" | Out-Null; Write-Output "RESTORED" }`);
    return res.ok && res.output.includes('RESTORED');
  }
  const helper = path.join(__dirname, 'desktop-icons-helper.ps1').replace(/app\.asar([\\/])/, 'app.asar.unpacked$1');
  return new Promise((resolve) => {
    execFile(
      'powershell.exe',
      ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', helper, '-Mode', 'restore', '-FilePath', backupFilePath],
      { windowsHide: true },
      (err, stdout) => {
        resolve(!err && String(stdout || '').includes('RESTORED:'));
      }
    );
  });
}

function restoreDesktopLayoutSync(backupFilePath) {
  if (!backupFilePath || !fs.existsSync(backupFilePath)) return false;
  if (String(backupFilePath).toLowerCase().endsWith('.reg')) {
    const esc = (s) => String(s).replace(/'/g, "''");
    return runPsSync(`if (Test-Path '${esc(backupFilePath)}') { & reg.exe import "${esc(backupFilePath)}" | Out-Null }`);
  }
  const helper = path.join(__dirname, 'desktop-icons-helper.ps1').replace(/app\.asar([\\/])/, 'app.asar.unpacked$1');
  try {
    execFileSync(
      'powershell.exe',
      ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', helper, '-Mode', 'restore', '-FilePath', backupFilePath],
      { windowsHide: true, timeout: 6000 }
    );
    return true;
  } catch {
    return false;
  }
}

/**
 * Hides or unhides specific Desktop files/folders using Windows Hidden + System attributes (+H +S)
 * via a temp JSON file (no Windows command-line length limit!) so they disappear immediately from Desktop.
 */
async function setFilesSuperHidden(filePaths, hide) {
  const valid = (filePaths || []).filter(Boolean);
  if (!valid.length) return true;

  const tmpFile = path.join(os.tmpdir(), `deskpulse-attr-${Date.now()}-${Math.floor(Math.random() * 1000)}.txt`);
  const helper = path.join(__dirname, 'file-attr-helper.ps1').replace(/app\.asar([\\/])/, 'app.asar.unpacked$1');
  try {
    fs.writeFileSync(tmpFile, valid.join('\r\n'), 'utf-8');
  } catch {
    return false;
  }

  return new Promise((resolve) => {
    execFile(
      'powershell.exe',
      ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', helper, '-ListPath', tmpFile, '-Mode', hide ? 'hide' : 'show'],
      { windowsHide: true },
      (err) => {
        try { fs.unlinkSync(tmpFile); } catch {}
        resolve(!err);
      }
    );
  });
}

function setFilesSuperHiddenSync(filePaths, hide) {
  const valid = (filePaths || []).filter(Boolean);
  if (!valid.length) return true;

  const tmpFile = path.join(os.tmpdir(), `deskpulse-attr-exit-${Date.now()}.txt`);
  const helper = path.join(__dirname, 'file-attr-helper.ps1').replace(/app\.asar([\\/])/, 'app.asar.unpacked$1');
  try {
    fs.writeFileSync(tmpFile, valid.join('\r\n'), 'utf-8');
    execFileSync(
      'powershell.exe',
      ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', helper, '-ListPath', tmpFile, '-Mode', hide ? 'hide' : 'show'],
      { windowsHide: true, timeout: 8000 }
    );
    return true;
  } catch {
    return false;
  } finally {
    try { fs.unlinkSync(tmpFile); } catch {}
  }
}

/**
 * Pins a Live Wallpaper Electron window cleanly BEHIND SHELLDLL_DefView (Desktop Icons),
 * supporting both Win11 24H2/25H2/26H2 Raised Desktop (Progman child) and legacy WorkerW.
 */
async function pinWallpaperToDesktop(win, physBounds) {
  const hwnd = getHwndNumber(win);
  if (!hwnd || !physBounds) return false;
  const x = Math.round(physBounds.x);
  const y = Math.round(physBounds.y);
  const w = Math.max(100, Math.round(physBounds.width));
  const h = Math.max(100, Math.round(physBounds.height));

  const ps = `
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class WallPinHelper {
  public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  [DllImport("user32.dll")] private static extern bool SetProcessDpiAwarenessContext(IntPtr dpiContext);
  [DllImport("user32.dll")] private static extern bool SetProcessDPIAware();
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr FindWindow(string lpClassName, string lpWindowName);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr FindWindowEx(IntPtr parentHandle, IntPtr childAfter, string className, string windowTitle);
  [DllImport("user32.dll")] private static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);
  [DllImport("user32.dll")] private static extern int GetWindowLong(IntPtr hWnd, int nIndex);
  [DllImport("user32.dll")] private static extern int SetWindowLong(IntPtr hWnd, int nIndex, int dwNewLong);
  [DllImport("user32.dll")] private static extern IntPtr SetParent(IntPtr hWndChild, IntPtr hWndNewParent);
  [DllImport("user32.dll")] private static extern bool SetLayeredWindowAttributes(IntPtr hwnd, uint crKey, byte bAlpha, uint dwFlags);
  [DllImport("user32.dll")] private static extern bool ScreenToClient(IntPtr hWnd, ref POINT lpPoint);
  [DllImport("user32.dll")] private static extern bool SetWindowPos(IntPtr hWnd, IntPtr hWndInsertAfter, int X, int Y, int cx, int cy, uint uFlags);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr SendMessageTimeout(IntPtr hWnd, uint Msg, UIntPtr wParam, IntPtr lParam, uint fuFlags, uint uTimeout, out UIntPtr lpdwResult);

  public static bool Pin(long h, int sx, int sy, int w, int hgt) {
    try { SetProcessDpiAwarenessContext(new IntPtr(-4)); } catch { try { SetProcessDPIAware(); } catch {} }
    IntPtr hWnd = new IntPtr(h);
    IntPtr progman = FindWindow("Progman", null);
    if (progman == IntPtr.Zero) return false;
    UIntPtr res;
    SendMessageTimeout(progman, 0x052C, new UIntPtr(0x0D), new IntPtr(0x01), 0, 1000, out res);
    int progEx = GetWindowLong(progman, -20);
    IntPtr defView = FindWindowEx(progman, IntPtr.Zero, "SHELLDLL_DefView", null);
    bool isRaised = ((progEx & 0x00200000) != 0) && (defView != IntPtr.Zero);
    IntPtr parent = IntPtr.Zero;
    IntPtr after = IntPtr.Zero;
    if (isRaised) {
      parent = progman;
      after = defView;
    } else {
      IntPtr worker = IntPtr.Zero;
      EnumWindows(delegate(IntPtr top, IntPtr lp) {
        if (FindWindowEx(top, IntPtr.Zero, "SHELLDLL_DefView", null) != IntPtr.Zero) {
          worker = FindWindowEx(IntPtr.Zero, top, "WorkerW", null);
          return false;
        }
        return true;
      }, IntPtr.Zero);
      parent = worker != IntPtr.Zero ? worker : progman;
      after = worker != IntPtr.Zero ? IntPtr.Zero : defView;
    }
    if (parent == IntPtr.Zero) return false;
    int style = GetWindowLong(hWnd, -16);
    style &= ~(unchecked((int)0x80000000) | 0x00C00000 | 0x00040000 | 0x00800000 | 0x00400000 | 0x00020000 | 0x00010000);
    style |= (0x40000000 | 0x10000000 | 0x04000000);
    SetWindowLong(hWnd, -16, style);
    int ex = GetWindowLong(hWnd, -20);
    ex &= ~(0x00040000 | 0x00000100 | 0x00000200 | 0x00000001 | 0x00020000);
    ex |= (0x00000080 | 0x08000000 | 0x00000020);
    if (isRaised) ex |= 0x00080000;
    SetWindowLong(hWnd, -20, ex);
    if (isRaised) SetLayeredWindowAttributes(hWnd, 0, 255, 0x02);
    SetParent(hWnd, parent);
    POINT pt = new POINT { X = sx, Y = sy };
    ScreenToClient(parent, ref pt);
    return SetWindowPos(hWnd, after, pt.X, pt.Y, w, hgt, 0x0010 | 0x0040 | 0x0020);
  }
}
"@
if ([WallPinHelper]::Pin(${hwnd}, ${x}, ${y}, ${w}, ${h})) { Write-Output 'OK' }
`;
  const res = await runPs(ps);
  return res.ok && res.output.includes('OK');
}

async function unpinWallpaperFromDesktop(win) {
  const hwnd = getHwndNumber(win);
  if (!hwnd) return false;
  const ps = `
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class WallUnpinHelper {
  [DllImport("user32.dll")] private static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
  [DllImport("user32.dll")] private static extern IntPtr SetParent(IntPtr hWndChild, IntPtr hWndNewParent);
  [DllImport("user32.dll")] private static extern int GetWindowLong(IntPtr hWnd, int nIndex);
  [DllImport("user32.dll")] private static extern int SetWindowLong(IntPtr hWnd, int nIndex, int dwNewLong);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr FindWindow(string lpClassName, string lpWindowName);
  [DllImport("user32.dll")] private static extern bool RedrawWindow(IntPtr hWnd, IntPtr lprcUpdate, IntPtr hrgnUpdate, uint flags);
  public static void Unpin(long h) {
    IntPtr hWnd = new IntPtr(h);
    ShowWindow(hWnd, 0);
    SetParent(hWnd, IntPtr.Zero);
    int style = GetWindowLong(hWnd, -16);
    style &= ~0x40000000;
    style |= unchecked((int)0x80000000);
    SetWindowLong(hWnd, -16, style);
    IntPtr progman = FindWindow("Progman", null);
    if (progman != IntPtr.Zero) RedrawWindow(progman, IntPtr.Zero, IntPtr.Zero, 0x0185);
  }
}
"@
[WallUnpinHelper]::Unpin(${hwnd})
`;
  const res = await runPs(ps);
  return res.ok;
}

module.exports = {
  getHwndNumber,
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
};
