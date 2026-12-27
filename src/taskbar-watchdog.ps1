param(
  [int]$ParentPid,
  [string]$ConfigPath = ''
)
$ErrorActionPreference = 'SilentlyContinue'

# Pre-compile Win32 restore helper BEFORE waiting so crash recovery is instant (<10ms)
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class WatchdogRestore {
  private const uint SPI_SETWORKAREA = 0x002F;
  private const uint SPIF_SENDCHANGE = 0x0002;
  private const uint MONITOR_DEFAULTTOPRIMARY = 1;
  private const uint ABM_GETSTATE = 0x00000004;
  private const int ABS_AUTOHIDE = 0x00000001;

  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  [StructLayout(LayoutKind.Sequential)] public struct MONITORINFO {
    public int cbSize; public RECT rcMonitor; public RECT rcWork; public uint dwFlags;
  }
  [StructLayout(LayoutKind.Sequential)] public struct APPBARDATA {
    public int cbSize; public IntPtr hWnd; public uint uCallbackMessage; public uint uEdge; public RECT rc; public IntPtr lParam;
  }

  [DllImport("user32.dll")] private static extern bool SetProcessDpiAwarenessContext(IntPtr dpiContext);
  [DllImport("user32.dll")] private static extern bool SetProcessDPIAware();
  [DllImport("user32.dll", SetLastError = true)] public static extern IntPtr FindWindow(string lpClassName, string lpWindowName);
  [DllImport("user32.dll", SetLastError = true)] public static extern IntPtr FindWindowEx(IntPtr parentHandle, IntPtr childAfter, string className, string windowTitle);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
  [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
  [DllImport("user32.dll")] private static extern IntPtr MonitorFromPoint(POINT pt, uint dwFlags);
  [DllImport("user32.dll")] private static extern bool GetMonitorInfo(IntPtr hMonitor, ref MONITORINFO lpmi);
  [DllImport("user32.dll", SetLastError = true)] private static extern bool SystemParametersInfo(uint uiAction, uint uiParam, ref RECT pvParam, uint fWinIni);
  [DllImport("shell32.dll")] private static extern uint SHAppBarMessage(uint dwMessage, ref APPBARDATA pData);
  [DllImport("shell32.dll", CharSet = CharSet.Unicode)] public static extern void SHChangeNotify(uint wEventId, uint uFlags, string dwItem1, IntPtr dwItem2);

  public static void RestoreAll() {
    try { SetProcessDpiAwarenessContext(new IntPtr(-4)); }
    catch { try { SetProcessDPIAware(); } catch {} }

    IntPtr tray = FindWindow("Shell_TrayWnd", null);
    if (tray != IntPtr.Zero) ShowWindow(tray, 5);

    IntPtr sec = IntPtr.Zero;
    while ((sec = FindWindowEx(IntPtr.Zero, sec, "Shell_SecondaryTrayWnd", null)) != IntPtr.Zero) {
      ShowWindow(sec, 5);
    }

    try {
      MONITORINFO mi = new MONITORINFO();
      mi.cbSize = Marshal.SizeOf(typeof(MONITORINFO));
      IntPtr mon = MonitorFromPoint(new POINT { X = 0, Y = 0 }, MONITOR_DEFAULTTOPRIMARY);
      if (GetMonitorInfo(mon, ref mi)) {
        RECT rc = mi.rcMonitor;
        APPBARDATA abd = new APPBARDATA();
        abd.cbSize = Marshal.SizeOf(typeof(APPBARDATA));
        bool autoHide = (SHAppBarMessage(ABM_GETSTATE, ref abd) & ABS_AUTOHIDE) != 0;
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
        SystemParametersInfo(SPI_SETWORKAREA, 0, ref rc, SPIF_SENDCHANGE);
      }
    } catch {}

    IntPtr defView = IntPtr.Zero;
    IntPtr progman = FindWindow("Progman", null);
    if (progman != IntPtr.Zero) defView = FindWindowEx(progman, IntPtr.Zero, "SHELLDLL_DefView", null);
    if (defView == IntPtr.Zero) {
      IntPtr worker = IntPtr.Zero;
      while ((worker = FindWindowEx(IntPtr.Zero, worker, "WorkerW", null)) != IntPtr.Zero) {
        defView = FindWindowEx(worker, IntPtr.Zero, "SHELLDLL_DefView", null);
        if (defView != IntPtr.Zero) break;
      }
    }
    if (defView != IntPtr.Zero) {
      IntPtr lv = FindWindowEx(defView, IntPtr.Zero, "SysListView32", null);
      if (lv != IntPtr.Zero) ShowWindow(lv, 5);
    }
  }
}
"@

try {
  $proc = Get-Process -Id $ParentPid -ErrorAction Stop
  $proc.WaitForExit()
} catch {}

# Allow appbar-host.ps1 ~400ms to finish ABM_REMOVE cleanly on crash before resetting work area
Start-Sleep -Milliseconds 400
[WatchdogRestore]::RestoreAll()

if ($ConfigPath -and (Test-Path $ConfigPath)) {
  try {
    $raw = (Get-Content -Path $ConfigPath -Raw -Encoding UTF8).TrimStart([char]0xFEFF)
    $cfg = $raw | ConvertFrom-Json
    $userDesk = [Environment]::GetFolderPath("Desktop").ToLower()
    $pubDesk = [Environment]::GetFolderPath("CommonDesktopDirectory").ToLower()
    $mask = [System.IO.FileAttributes]::Hidden -bor [System.IO.FileAttributes]::System
    $unhidden = 0

    foreach ($f in @($cfg.fences)) {
      foreach ($it in @($f.items)) {
        $p = if ($it.originalPath) { [string]$it.originalPath } else { [string]$it.path }
        if (-not $p) { continue }
        if ([System.IO.Path]::GetFileName($p).ToLower() -eq 'desktop.ini') { continue }
        $parent = [System.IO.Path]::GetDirectoryName($p).ToLower()
        if ($parent -ne $userDesk -and $parent -ne $pubDesk) { continue }
        if ([System.IO.File]::Exists($p) -or [System.IO.Directory]::Exists($p)) {
          $cur = [System.IO.File]::GetAttributes($p)
          $next = $cur -band (-bnot $mask)
          if ($next -ne $cur) {
            [System.IO.File]::SetAttributes($p, $next)
            $unhidden++
          }
        }
      }
    }
    if ($unhidden -gt 0) {
      [WatchdogRestore]::SHChangeNotify(0x00001000, 0x1005, [Environment]::GetFolderPath("Desktop"), [IntPtr]::Zero)
      [WatchdogRestore]::SHChangeNotify(0x00001000, 0x1005, [Environment]::GetFolderPath("CommonDesktopDirectory"), [IntPtr]::Zero)
    }
  } catch {}
}
