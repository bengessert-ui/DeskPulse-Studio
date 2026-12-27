param(
  [int]$ParentPid = 0
)
$ErrorActionPreference = 'SilentlyContinue'

Add-Type -TypeDefinition @"
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public class FullscreenMonitor {
  private const uint MONITOR_DEFAULTTOPRIMARY = 1;
  private const uint MONITOR_DEFAULTTONEAREST = 2;
  private const int GWL_STYLE = -16;
  private const int GWL_EXSTYLE = -20;
  private const int WS_CAPTION = 0x00C00000;
  private const int WS_THICKFRAME = 0x00040000;
  private const int WS_EX_TRANSPARENT = 0x00000020;
  private const int WS_EX_TOOLWINDOW = 0x00000080;
  private const int WS_EX_NOACTIVATE = 0x08000000;
  private const int DWMWA_EXTENDED_FRAME_BOUNDS = 9;
  private const int DWMWA_CLOAKED = 14;

  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  [StructLayout(LayoutKind.Sequential)] public struct MONITORINFO {
    public int cbSize; public RECT rcMonitor; public RECT rcWork; public uint dwFlags;
  }

  public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

  [DllImport("user32.dll")] private static extern bool SetProcessDpiAwarenessContext(IntPtr dpiContext);
  [DllImport("user32.dll")] private static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] private static extern bool IsWindow(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern bool IsIconic(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern bool IsZoomed(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
  [DllImport("user32.dll")] private static extern bool EnumWindows(EnumWindowsProc cb, IntPtr lParam);
  [DllImport("dwmapi.dll")] private static extern int DwmGetWindowAttribute(IntPtr hwnd, int dwAttribute, out RECT pvAttribute, int cbAttribute);
  [DllImport("dwmapi.dll")] private static extern int DwmGetWindowAttribute(IntPtr hwnd, int dwAttribute, out int pvAttribute, int cbAttribute);
  [DllImport("user32.dll")] private static extern int GetWindowLong(IntPtr hWnd, int nIndex);
  [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);
  [DllImport("user32.dll", CharSet = CharSet.Auto)] private static extern int GetClassName(IntPtr hWnd, StringBuilder lpClassName, int nMaxCount);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetWindowText(IntPtr hWnd, StringBuilder lpString, int nMaxCount);
  [DllImport("user32.dll")] private static extern IntPtr MonitorFromPoint(POINT pt, uint dwFlags);
  [DllImport("user32.dll")] private static extern IntPtr MonitorFromWindow(IntPtr hwnd, uint dwFlags);
  [DllImport("user32.dll")] private static extern bool GetMonitorInfo(IntPtr hMonitor, ref MONITORINFO lpmi);
  [DllImport("shell32.dll")] private static extern int SHQueryUserNotificationState(out int pquns);

  private static bool IsExcludedClass(string cls) {
    return cls == "Progman" || cls == "WorkerW" || cls == "Shell_TrayWnd" ||
           cls == "Shell_SecondaryTrayWnd" || cls == "NotifyIconOverflowWindow" ||
           cls == "DV2ControlHost" || cls == "SysShadow" ||
           cls == "XamlExplorerHostIslandWindow" || cls == "TopLevelWindowForOverflowXamlIsland" ||
           cls == "Shell_InputSwitchTopLevelWindow" || cls == "ApplicationManager_ImmersiveShellWindow" ||
           cls == "Windows.UI.Input.InputSite.WindowClass" || cls == "CEF-OSC-WIDGET" ||
           cls == "EdgeUiInputTopWndClass" || cls == "NativeHWNDHost";
  }

  private static string GetProcessNameSafe(uint pid) {
    try { return Process.GetProcessById((int)pid).ProcessName ?? ""; }
    catch { return ""; }
  }

  private static bool IsExcludedProcessName(string pn) {
    return pn.Equals("ShellExperienceHost", StringComparison.OrdinalIgnoreCase) ||
           pn.Equals("StartMenuExperienceHost", StringComparison.OrdinalIgnoreCase) ||
           pn.Equals("SearchHost", StringComparison.OrdinalIgnoreCase) ||
           pn.Equals("TextInputHost", StringComparison.OrdinalIgnoreCase) ||
           pn.Equals("LockApp", StringComparison.OrdinalIgnoreCase) ||
           pn.Equals("NVIDIA Overlay", StringComparison.OrdinalIgnoreCase) ||
           pn.Equals("NVIDIA Share", StringComparison.OrdinalIgnoreCase) ||
           pn.Equals("GameBar", StringComparison.OrdinalIgnoreCase) ||
           pn.Equals("RTSS", StringComparison.OrdinalIgnoreCase);
  }

  private static bool IsWinKeyOrShellOverlay(IntPtr fg, uint fgPid, uint excludePid) {
    if (fg == IntPtr.Zero || !IsWindow(fg) || !IsWindowVisible(fg) || IsIconic(fg)) return false;

    // 1. User pressed Windows key / Win+S / Win+A / Win+N / Win+Tab -> Windows Shell Start/Search/QuickSettings is foreground!
    string pn = GetProcessNameSafe(fgPid);
    if (pn.Equals("StartMenuExperienceHost", StringComparison.OrdinalIgnoreCase) ||
        pn.Equals("SearchHost", StringComparison.OrdinalIgnoreCase) ||
        pn.Equals("ShellExperienceHost", StringComparison.OrdinalIgnoreCase)) {
      return true;
    }

    // 2. Native Taskbar / Win11 XAML Start/Overflow has foreground
    StringBuilder csb = new StringBuilder(128);
    GetClassName(fg, csb, csb.Capacity);
    string cls = csb.ToString();
    if (cls == "Shell_TrayWnd" || cls == "XamlExplorerHostIslandWindow" ||
        cls == "TopLevelWindowForOverflowXamlIsland" || cls == "MultitaskingViewFrame") {
      return true;
    }

    // 3. User clicked DeskPulse Taskbar / Start / Control Center / Tray / Spotlight / Window Picker / Studio
    //    (NOT background desktop Fence/Widget!) -> keep taskbar visible & clickable!
    if (excludePid != 0 && fgPid == excludePid) {
      StringBuilder tsb = new StringBuilder(128);
      GetWindowText(fg, tsb, tsb.Capacity);
      string title = tsb.ToString();
      if (title != "DeskPulse Fence" && title != "DeskPulse Widget") {
        return true;
      }
    }

    return false;
  }

  private static bool GetVisibleRect(IntPtr hwnd, out RECT r) {
    if (DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, out r, Marshal.SizeOf(typeof(RECT))) == 0) {
      return true;
    }
    return GetWindowRect(hwnd, out r);
  }

  private static bool IsCloaked(IntPtr hwnd) {
    int cloaked = 0;
    if (DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, out cloaked, sizeof(int)) == 0) {
      return cloaked != 0;
    }
    return false;
  }

  // Returns: 1 = fullscreen, 0 = normal non-fullscreen, -2 = instant reveal (Windows key / DeskPulse UI active!)
  private static int CheckState(uint excludePid) {
    IntPtr fg = GetForegroundWindow();
    if (fg != IntPtr.Zero) {
      uint fgPid;
      GetWindowThreadProcessId(fg, out fgPid);
      if (IsWinKeyOrShellOverlay(fg, fgPid, excludePid)) {
        return -2;
      }
    }

    IntPtr hPrimary = MonitorFromPoint(new POINT { X = 0, Y = 0 }, MONITOR_DEFAULTTOPRIMARY);
    MONITORINFO mi = new MONITORINFO();
    mi.cbSize = Marshal.SizeOf(typeof(MONITORINFO));
    if (!GetMonitorInfo(hPrimary, ref mi)) return 0;

    RECT m = mi.rcMonitor;
    RECT w = mi.rcWork;
    bool hasReservedWorkArea = (w.Top != m.Top || w.Bottom != m.Bottom || w.Left != m.Left || w.Right != m.Right);

    int quns = 0;
    bool qunsOk = (SHQueryUserNotificationState(out quns) == 0);
    bool isD3dFull = qunsOk && (quns == 3);

    bool topIsFullscreen = false;
    bool foundTopApp = false;

    EnumWindows((h, l) => {
      if (h == IntPtr.Zero || !IsWindow(h) || !IsWindowVisible(h) || IsIconic(h)) return true;
      if (IsCloaked(h)) return true;

      uint pid;
      GetWindowThreadProcessId(h, out pid);
      if (pid == 0 || (excludePid != 0 && pid == excludePid)) return true;

      int exStyle = GetWindowLong(h, GWL_EXSTYLE);
      if ((exStyle & WS_EX_TOOLWINDOW) != 0) return true;
      if ((exStyle & WS_EX_NOACTIVATE) != 0) return true;
      if ((exStyle & WS_EX_TRANSPARENT) != 0) return true;

      StringBuilder sb = new StringBuilder(128);
      GetClassName(h, sb, sb.Capacity);
      string cls = sb.ToString();
      if (IsExcludedClass(cls)) return true;
      if (IsExcludedProcessName(GetProcessNameSafe(pid))) return true;

      IntPtr mon = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
      if (mon != hPrimary) return true;

      RECT r;
      if (!GetVisibleRect(h, out r)) return true;
      int rw = r.Right - r.Left;
      int rh = r.Bottom - r.Top;
      if (rw < 200 || rh < 150) return true;

      foundTopApp = true;

      bool coversMonitor =
        r.Left <= m.Left + 4 &&
        r.Top <= m.Top + 4 &&
        r.Right >= m.Right - 4 &&
        r.Bottom >= m.Bottom - 4;

      if (!coversMonitor) {
        topIsFullscreen = false;
        return false;
      }

      if (isD3dFull || hasReservedWorkArea) {
        topIsFullscreen = true;
        return false;
      }

      int style = GetWindowLong(h, GWL_STYLE);
      bool hasCaption = (style & WS_CAPTION) == WS_CAPTION;
      bool hasThickFrame = (style & WS_THICKFRAME) == WS_THICKFRAME;
      bool zoomed = IsZoomed(h);
      topIsFullscreen = (!hasCaption || !hasThickFrame || (!zoomed && qunsOk && quns == 4));
      return false;
    }, IntPtr.Zero);

    return (foundTopApp && topIsFullscreen) ? 1 : 0;
  }

  public static void Run(int parentPid) {
    try { SetProcessDpiAwarenessContext(new IntPtr(-4)); }
    catch { try { SetProcessDPIAware(); } catch {} }

    Process parent = null;
    if (parentPid > 0) {
      try {
        parent = Process.GetProcessById(parentPid);
        if (parent.HasExited) return;
      } catch {
        return;
      }
    }

    bool emittedState = false;
    int consecutiveFalse = 0;
    int ticksSinceHeartbeat = 0;

    while (true) {
      if (parent != null) {
        try { if (parent.HasExited) break; } catch { break; }
      }

      int st = CheckState((uint)Math.Max(0, parentPid));
      ticksSinceHeartbeat++;

      if (st == 1) {
        consecutiveFalse = 0;
        if (!emittedState) {
          emittedState = true;
          ticksSinceHeartbeat = 0;
          Console.WriteLine("{\"fullscreen\":true}");
          Console.Out.Flush();
        }
      } else if (st == -2) {
        // Instant reveal (0ms delay!) when user presses Windows key or interacts with DeskPulse Taskbar/Start/Control Center
        consecutiveFalse = 0;
        if (emittedState) {
          emittedState = false;
          ticksSinceHeartbeat = 0;
          Console.WriteLine("{\"fullscreen\":false}");
          Console.Out.Flush();
        }
      } else {
        if (emittedState) {
          consecutiveFalse++;
          if (consecutiveFalse >= 3) {
            emittedState = false;
            consecutiveFalse = 0;
            ticksSinceHeartbeat = 0;
            Console.WriteLine("{\"fullscreen\":false}");
            Console.Out.Flush();
          }
        } else if (ticksSinceHeartbeat >= 20) {
          ticksSinceHeartbeat = 0;
          Console.WriteLine("{\"fullscreen\":false,\"heartbeat\":true}");
          Console.Out.Flush();
        }
      }
      Thread.Sleep(80);
    }
  }
}
"@

[FullscreenMonitor]::Run($ParentPid)
