param([int]$SelfPid = 0)
$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

$code = @"
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;

public class MultiWindowEnum {
  public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr hWndParent, EnumWindowsProc lpEnumFunc, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr hWnd, StringBuilder lpString, int nMaxCount);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextLength(IntPtr hWnd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr hWnd, StringBuilder lpClassName, int nMaxCount);
  [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr hWnd, int nIndex);
  [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr hWnd, uint uCmd);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);
  [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr hwnd, int dwAttribute, out int pvAttribute, int cbAttribute);
  [DllImport("kernel32.dll", SetLastError = true)] public static extern IntPtr OpenProcess(uint dwDesiredAccess, bool bInheritHandle, uint dwProcessId);
  [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)] public static extern bool QueryFullProcessImageName(IntPtr hProcess, uint dwFlags, StringBuilder lpExeName, ref uint lpdwSize);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] public static extern int GetPackageFamilyName(IntPtr hProcess, ref uint packageFamilyNameLength, StringBuilder packageFamilyName);
  [DllImport("kernel32.dll", SetLastError = true)] public static extern bool CloseHandle(IntPtr hObject);

  public class WinItem {
    public long hwnd;
    public int pid;
    public string name;
    public string title;
    public string path;
    public string pfn;
    public bool minimized;
    public bool active;
  }

  public class ProcInfo {
    public string name;
    public string path;
    public string pfn;
  }

  private static ProcInfo GetProcInfo(int pid) {
    var pi = new ProcInfo { name = "", path = "", pfn = "" };
    try {
      var p = Process.GetProcessById(pid);
      pi.name = p.ProcessName;
      try { if (p.MainModule != null) pi.path = p.MainModule.FileName; } catch {}
    } catch {}
    IntPtr hProc = OpenProcess(0x1000, false, (uint)pid);
    if (hProc != IntPtr.Zero) {
      try {
        if (string.IsNullOrEmpty(pi.path)) {
          uint sz = 1024;
          var sb = new StringBuilder((int)sz);
          if (QueryFullProcessImageName(hProc, 0, sb, ref sz)) pi.path = sb.ToString();
        }
        uint pfnLen = 256;
        var pfnSb = new StringBuilder((int)pfnLen);
        if (GetPackageFamilyName(hProc, ref pfnLen, pfnSb) == 0) {
          pi.pfn = pfnSb.ToString();
        }
      } catch {} finally {
        CloseHandle(hProc);
      }
    }
    return pi;
  }

  private static int UnwrapUwpChildPid(IntPtr frameHwnd, int hostPid) {
    int foundPid = 0;
    EnumChildWindows(frameHwnd, (ch, lp) => {
      uint cpid = 0;
      GetWindowThreadProcessId(ch, out cpid);
      if (cpid != 0 && (int)cpid != hostPid) {
        StringBuilder csb = new StringBuilder(64);
        GetClassName(ch, csb, csb.Capacity);
        if (csb.ToString() == "Windows.UI.Core.CoreWindow" || foundPid == 0) {
          foundPid = (int)cpid;
          if (csb.ToString() == "Windows.UI.Core.CoreWindow") return false;
        }
      }
      return true;
    }, IntPtr.Zero);
    return foundPid;
  }

  public static List<WinItem> List(int selfPid) {
    var list = new List<WinItem>();
    var skip = new HashSet<string>(StringComparer.OrdinalIgnoreCase) {
      "TextInputHost", "NVIDIA Overlay", "ShellExperienceHost",
      "SearchHost", "StartMenuExperienceHost", "LockApp", "DeskPulse Studio"
    };
    var procCache = new Dictionary<int, ProcInfo>();
    IntPtr fgHwnd = GetForegroundWindow();

    EnumWindows((hWnd, lParam) => {
      if (!IsWindowVisible(hWnd)) return true;
      int len = GetWindowTextLength(hWnd);
      if (len <= 0) return true;

      int exStyle = GetWindowLong(hWnd, -20);
      bool isAppWindow = (exStyle & 0x00040000) != 0;
      if ((exStyle & 0x00000080) != 0) return true;
      if ((exStyle & 0x08000000) != 0 && !isAppWindow) return true;
      if ((exStyle & 0x00080020) == 0x00080020 && !isAppWindow) return true;
      if (GetWindow(hWnd, 4) != IntPtr.Zero && !isAppWindow) return true;

      bool iconic = IsIconic(hWnd);
      if (!iconic) {
        RECT wr;
        if (GetWindowRect(hWnd, out wr) && ((wr.Right - wr.Left) <= 1 || (wr.Bottom - wr.Top) <= 1)) return true;
      }

      int cloaked = 0;
      try { DwmGetWindowAttribute(hWnd, 14, out cloaked, sizeof(int)); } catch {}
      if (cloaked != 0) return true;

      uint pid = 0;
      GetWindowThreadProcessId(hWnd, out pid);
      if (pid == 0 || (int)pid == selfPid) return true;

      var sb = new StringBuilder(len + 1);
      GetWindowText(hWnd, sb, sb.Capacity);
      string title = sb.ToString().Trim();
      if (string.IsNullOrEmpty(title) || title == "Program Manager") return true;

      var clsSb = new StringBuilder(128);
      GetClassName(hWnd, clsSb, clsSb.Capacity);
      string cls = clsSb.ToString();

      int effectivePid = (int)pid;
      ProcInfo info;
      if (!procCache.TryGetValue(effectivePid, out info)) {
        info = GetProcInfo(effectivePid);
        procCache[effectivePid] = info;
      }

      if (info.name.Equals("ApplicationFrameHost", StringComparison.OrdinalIgnoreCase)) {
        int childPid = UnwrapUwpChildPid(hWnd, effectivePid);
        if (childPid > 0) {
          effectivePid = childPid;
          if (!procCache.TryGetValue(effectivePid, out info)) {
            info = GetProcInfo(effectivePid);
            procCache[effectivePid] = info;
          }
        }
      }

      if (string.IsNullOrEmpty(info.name)) return true;
      if (skip.Contains(info.name)) return true;
      if (info.name.Equals("electron", StringComparison.OrdinalIgnoreCase) && title.StartsWith("DeskPulse")) return true;
      if (info.name.Equals("explorer", StringComparison.OrdinalIgnoreCase)) {
        if (cls != "CabinetWClass" && cls != "ExploreWClass" && cls != "#32770") return true;
      }

      list.Add(new WinItem {
        hwnd = hWnd.ToInt64(),
        pid = effectivePid,
        name = info.name,
        title = title,
        path = info.path,
        pfn = info.pfn,
        minimized = iconic,
        active = (hWnd == fgHwnd)
      });
      return true;
    }, IntPtr.Zero);

    return list;
  }
}
"@

Add-Type -TypeDefinition $code
$items = [MultiWindowEnum]::List($SelfPid)
if ($items.Count -eq 0) {
  Write-Output '[]'
} else {
  ConvertTo-Json -InputObject @($items) -Compress
}
