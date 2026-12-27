param(
  [int]$ParentPid = 0,
  [string]$Position = 'bottom',
  [int]$ReservePx = 60
)
$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

Add-Type -ReferencedAssemblies System.Windows.Forms, System.Drawing -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Windows.Forms;

public class DeskPulseAppBarForm : Form {
  private const uint ABM_NEW = 0x00000000;
  private const uint ABM_REMOVE = 0x00000001;
  private const uint ABM_QUERYPOS = 0x00000002;
  private const uint ABM_SETPOS = 0x00000003;

  private const uint ABE_TOP = 1;
  private const uint ABE_BOTTOM = 3;

  private const int ABN_POSCHANGED = 0x00000001;
  private const int ABN_FULLSCREENAPP = 0x00000002;

  private const uint MONITOR_DEFAULTTOPRIMARY = 1;
  private const uint MONITOR_DEFAULTTONEAREST = 2;
  private const int WM_DISPLAYCHANGE = 0x007E;
  private const uint WM_CLOSE = 0x0010;
  private const uint EVENT_SYSTEM_FOREGROUND = 0x0003;
  private const uint WINEVENT_OUTOFCONTEXT = 0x0000;
  private const uint GA_ROOT = 2;
  private const uint GA_ROOTOWNER = 3;

  private const int GWL_STYLE = -16;
  private const int GWL_EXSTYLE = -20;
  private const int WS_POPUP = unchecked((int)0x80000000);
  private const int WS_CHILD = 0x40000000;
  private const int WS_VISIBLE = 0x10000000;
  private const int WS_CLIPSIBLINGS = 0x04000000;
  private const int WS_CAPTION = 0x00C00000;
  private const int WS_THICKFRAME = 0x00040000;
  private const int WS_BORDER = 0x00800000;
  private const int WS_DLGFRAME = 0x00400000;
  private const int WS_MINIMIZEBOX = 0x00020000;
  private const int WS_MAXIMIZEBOX = 0x00010000;
  private const int WS_EX_TRANSPARENT = 0x00000020;
  private const int WS_EX_TOOLWINDOW = 0x00000080;
  private const int WS_EX_APPWINDOW = 0x00040000;
  private const int WS_EX_WINDOWEDGE = 0x00000100;
  private const int WS_EX_CLIENTEDGE = 0x00000200;
  private const int WS_EX_DLGMODALFRAME = 0x00000001;
  private const int WS_EX_STATICEDGE = 0x00020000;
  private const int WS_EX_LAYERED = 0x00080000;
  private const int WS_EX_NOREDIRECTIONBITMAP = 0x00200000;
  private const int WS_EX_NOACTIVATE = 0x08000000;

  private const uint LWA_ALPHA = 0x00000002;
  private const uint SWP_NOZORDER = 0x0004;
  private const uint SWP_NOACTIVATE = 0x0010;
  private const uint SWP_FRAMECHANGED = 0x0020;
  private const uint SWP_SHOWWINDOW = 0x0040;
  private const uint SWP_NOMOVE = 0x0002;
  private const uint SWP_NOSIZE = 0x0001;
  private const int SW_HIDE = 0;
  private const int SW_SHOWNOACTIVATE = 4;
  private const int SW_RESTORE = 9;
  private const uint SMTO_NORMAL = 0x0000;
  private const uint RDW_INVALIDATE = 0x0001;
  private const uint RDW_ERASE = 0x0004;
  private const uint RDW_ALLCHILDREN = 0x0080;
  private const uint RDW_UPDATENOW = 0x0100;
  private const int DWMWA_EXTENDED_FRAME_BOUNDS = 9;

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

  public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
  public delegate void WinEventDelegate(IntPtr hWinEventHook, uint eventType, IntPtr hwnd, int idObject, int idChild, uint dwEventThread, uint dwmsEventTime);

  [DllImport("user32.dll")] private static extern bool SetProcessDpiAwarenessContext(IntPtr dpiContext);
  [DllImport("user32.dll")] private static extern bool SetProcessDPIAware();
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern uint RegisterWindowMessage(string lpString);
  [DllImport("user32.dll")] private static extern IntPtr MonitorFromPoint(POINT pt, uint dwFlags);
  [DllImport("user32.dll")] private static extern bool GetMonitorInfo(IntPtr hMonitor, ref MONITORINFO lpmi);
  [DllImport("user32.dll")] private static extern bool SetLayeredWindowAttributes(IntPtr hwnd, uint crKey, byte bAlpha, uint dwFlags);
  [DllImport("user32.dll", SetLastError = true)] private static extern bool SetWindowPos(IntPtr hWnd, IntPtr hWndInsertAfter, int X, int Y, int cx, int cy, uint uFlags);
  [DllImport("user32.dll")] private static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
  [DllImport("user32.dll")] private static extern bool ShowWindowAsync(IntPtr hWnd, int nCmdShow);
  [DllImport("user32.dll")] private static extern bool IsIconic(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern bool IsWindow(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern bool IsWindowEnabled(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern IntPtr GetLastActivePopup(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern IntPtr GetAncestor(IntPtr hWnd, uint gaFlags);
  [DllImport("user32.dll")] private static extern int GetWindowLong(IntPtr hWnd, int nIndex);
  [DllImport("user32.dll")] private static extern IntPtr GetWindow(IntPtr hWnd, uint uCmd);
  [DllImport("user32.dll")] private static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
  [DllImport("user32.dll")] private static extern bool AllowSetForegroundWindow(int dwProcessId);
  [DllImport("user32.dll")] private static extern bool SetForegroundWindow(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern bool BringWindowToTop(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern void SwitchToThisWindow(IntPtr hWnd, bool fAltTab);
  [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
  [DllImport("kernel32.dll")] private static extern uint GetCurrentThreadId();
  [DllImport("user32.dll")] private static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);
  [DllImport("user32.dll")] private static extern bool PostMessage(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam);
  [DllImport("user32.dll")] private static extern IntPtr SetWinEventHook(uint eventMin, uint eventMax, IntPtr hmodWinEventProc, WinEventDelegate lpfnWinEventProc, uint idProcess, uint idThread, uint dwFlags);
  [DllImport("user32.dll")] private static extern bool UnhookWinEvent(IntPtr hWinEventHook);
  [DllImport("user32.dll")] private static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);
  [DllImport("user32.dll")] private static extern bool EnumChildWindows(IntPtr hWndParent, EnumWindowsProc lpEnumFunc, IntPtr lParam);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetWindowText(IntPtr hWnd, StringBuilder lpString, int nMaxCount);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetWindowTextLength(IntPtr hWnd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetClassName(IntPtr hWnd, StringBuilder lpClassName, int nMaxCount);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr FindWindow(string lpClassName, string lpWindowName);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr FindWindowEx(IntPtr parentHandle, IntPtr childAfter, string className, string windowTitle);
  [DllImport("user32.dll", SetLastError = true)] private static extern IntPtr SetParent(IntPtr hWndChild, IntPtr hWndNewParent);
  [DllImport("user32.dll", SetLastError = true)] private static extern int SetWindowLong(IntPtr hWnd, int nIndex, int dwNewLong);
  [DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Unicode)] private static extern IntPtr SendMessageTimeout(IntPtr hWnd, uint Msg, UIntPtr wParam, IntPtr lParam, uint fuFlags, uint uTimeout, out UIntPtr lpdwResult);
  [DllImport("user32.dll")] private static extern bool ScreenToClient(IntPtr hWnd, ref POINT lpPoint);
  [DllImport("user32.dll")] private static extern bool RedrawWindow(IntPtr hWnd, IntPtr lprcUpdate, IntPtr hrgnUpdate, uint flags);
  [DllImport("user32.dll")] private static extern bool IsZoomed(IntPtr hWnd);
  [DllImport("user32.dll", EntryPoint = "SetWindowLongPtr")] private static extern IntPtr SetWindowLongPtr64(IntPtr hWnd, int nIndex, IntPtr dwNewLong);
  [DllImport("dwmapi.dll")] private static extern int DwmGetWindowAttribute(IntPtr hwnd, int dwAttribute, out int pvAttribute, int cbAttribute);
  [DllImport("dwmapi.dll")] private static extern int DwmGetWindowAttribute(IntPtr hwnd, int dwAttribute, out RECT pvAttribute, int cbAttribute);
  [DllImport("kernel32.dll", SetLastError = true)] private static extern IntPtr OpenProcess(uint dwDesiredAccess, bool bInheritHandle, uint dwProcessId);
  [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)] private static extern bool QueryFullProcessImageName(IntPtr hProcess, uint dwFlags, StringBuilder lpExeName, ref uint lpdwSize);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] private static extern int GetPackageFamilyName(IntPtr hProcess, ref uint packageFamilyNameLength, StringBuilder packageFamilyName);
  [DllImport("kernel32.dll", SetLastError = true)] private static extern bool CloseHandle(IntPtr hObject);
  [DllImport("shell32.dll")] private static extern IntPtr SHAppBarMessage(uint dwMessage, ref APPBARDATA pData);

  private readonly uint _cbMsg;
  private readonly uint _taskbarCreatedMsg;
  private readonly System.Windows.Forms.Timer _parentTimer;
  private readonly System.Windows.Forms.Timer _reapplyTimer;
  private readonly object _stdoutLock = new object();

  private Process _parentProc;
  private int _parentPid = 0;
  private bool _parentDead = false;
  private IntPtr _fgHook = IntPtr.Zero;
  private WinEventDelegate _fgDelegate;
  private IntPtr _lastExternalFg = IntPtr.Zero;
  private IntPtr _lastSnappableFg = IntPtr.Zero;
  private long _ignoreDockHwnd = 0;
  private long _ignorePickerHwnd = 0;

  private bool _registered = false;
  private bool _applying = false;
  private bool _forceReapply = false;
  private int _registerRetries = 0;
  private long _lastApplyTick = 0;
  private int _lastApprovedWorkEdge = -1;
  private int _lastMonLeft = 0, _lastMonRight = 0;
  private string _position = "bottom";
  private int _reservePx = 60;
  private long _dockHwnd = 0;
  private int _dockX = 0, _dockY = 0, _dockW = 0, _dockH = 0;

  private static string JsonEsc(string s) {
    if (string.IsNullOrEmpty(s)) return "";
    StringBuilder sb = new StringBuilder(s.Length + 8);
    for (int i = 0; i < s.Length; i++) {
      char c = s[i];
      if (c == '\\') sb.Append("\\\\");
      else if (c == '"') sb.Append("\\\"");
      else if (c == '\r') sb.Append("\\r");
      else if (c == '\n') sb.Append("\\n");
      else if (c == '\t') sb.Append("\\t");
      else if (c < 32) sb.Append(" ");
      else sb.Append(c);
    }
    return sb.ToString();
  }

  private void EmitJson(string json) {
    lock (_stdoutLock) {
      try {
        Console.WriteLine(json);
        Console.Out.Flush();
      } catch {}
    }
  }

  public DeskPulseAppBarForm(int parentPid, string initialPos, int initialReservePx) {
    _position = (initialPos == "top") ? "top" : "bottom";
    _reservePx = Math.Max(0, initialReservePx);

    _cbMsg = RegisterWindowMessage("DeskPulseAppBarCallback");
    _taskbarCreatedMsg = RegisterWindowMessage("TaskbarCreated");

    this.FormBorderStyle = FormBorderStyle.None;
    this.ShowInTaskbar = false;
    this.StartPosition = FormStartPosition.Manual;
    this.Size = new System.Drawing.Size(1, 1);
    this.Location = new System.Drawing.Point(0, 0);

    _parentPid = parentPid;
    if (parentPid > 0) {
      try {
        _parentProc = Process.GetProcessById(parentPid);
        if (_parentProc.HasExited) _parentDead = true;
      } catch {
        _parentDead = true;
      }
    }

    _parentTimer = new System.Windows.Forms.Timer();
    _parentTimer.Interval = 500;
    _parentTimer.Tick += delegate {
      if (_parentProc != null) {
        try {
          if (_parentProc.HasExited) ShutdownClean();
        } catch {
          ShutdownClean();
        }
      }
    };

    _reapplyTimer = new System.Windows.Forms.Timer();
    _reapplyTimer.Interval = 220;
    _reapplyTimer.Tick += delegate {
      _reapplyTimer.Stop();
      if (!_applying && _reservePx > 0 && (_forceReapply || (_registered && IsWorkAreaDrifted()))) {
        ApplyReservation(_position, _reservePx);
      }
    };
  }

  protected override CreateParams CreateParams {
    get {
      CreateParams cp = base.CreateParams;
      cp.Style = WS_POPUP;
      cp.ExStyle = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED;
      return cp;
    }
  }

  protected override bool ShowWithoutActivation { get { return true; } }

  protected override void OnHandleCreated(EventArgs e) {
    base.OnHandleCreated(e);
    SetLayeredWindowAttributes(this.Handle, 0, 0, LWA_ALPHA);
  }

  private void OnForegroundChanged(IntPtr hHook, uint eventType, IntPtr hwnd, int idObject, int idChild, uint dwEventThread, uint dwmsEventTime) {
    if (hwnd == IntPtr.Zero || hwnd == this.Handle) return;
    long hVal = hwnd.ToInt64();
    if ((_ignoreDockHwnd != 0 && hVal == _ignoreDockHwnd) || (_ignorePickerHwnd != 0 && hVal == _ignorePickerHwnd)) {
      return;
    }
    _lastExternalFg = hwnd;
    IntPtr snapRoot = ResolveSnappableRoot(hwnd);
    if (snapRoot != IntPtr.Zero) _lastSnappableFg = snapRoot;
    EmitJson("{\"type\":\"fg\",\"hwnd\":" + hVal + "}");
  }

  protected override void OnLoad(EventArgs e) {
    base.OnLoad(e);
    if (_parentDead) {
      ShutdownClean();
      return;
    }
    ShowWindow(this.Handle, SW_SHOWNOACTIVATE);
    _parentTimer.Start();

    // Event-driven 0ms foreground tracking (replaces 120ms timer & fixes Studio-in-front-of-app minimize bug!)
    _fgDelegate = new WinEventDelegate(OnForegroundChanged);
    _fgHook = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, IntPtr.Zero, _fgDelegate, 0, 0, WINEVENT_OUTOFCONTEXT);
    IntPtr curFg = GetForegroundWindow();
    if (curFg != IntPtr.Zero && curFg != this.Handle) {
      _lastExternalFg = curFg;
      IntPtr initSnap = ResolveSnappableRoot(curFg);
      if (initSnap != IntPtr.Zero) _lastSnappableFg = initSnap;
    }

    if (_reservePx > 0) {
      ApplyReservation(_position, _reservePx);
    } else {
      EmitJson("{\"ready\":true,\"reservePx\":0}");
    }
    StartStdinReader();
  }

  private void StartStdinReader() {
    Thread t = new Thread(delegate() {
      try {
        string line;
        while ((line = Console.In.ReadLine()) != null) {
          string cmd = line.Trim();
          if (cmd.Length == 0) continue;
          if (this.IsDisposed || !this.IsHandleCreated) break;

          if (cmd.Equals("EXIT", StringComparison.OrdinalIgnoreCase)) {
            this.BeginInvoke((MethodInvoker)delegate { ShutdownClean(); });
            break;
          } else if (cmd.Equals("REMOVE", StringComparison.OrdinalIgnoreCase)) {
            this.BeginInvoke((MethodInvoker)delegate { _reservePx = 0; UnregisterAppBar(); });
          } else if (cmd.StartsWith("IGNOREFG ", StringComparison.OrdinalIgnoreCase)) {
            string[] parts = cmd.Split(new char[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
            long dH = 0, pH = 0;
            if (parts.Length >= 2) long.TryParse(parts[1], out dH);
            if (parts.Length >= 3) long.TryParse(parts[2], out pH);
            this.BeginInvoke((MethodInvoker)delegate {
              if (dH >= 0) _ignoreDockHwnd = dH;
              if (pH >= 0) _ignorePickerHwnd = pH;
            });
          } else if (cmd.StartsWith("LIST ", StringComparison.OrdinalIgnoreCase)) {
            string[] parts = cmd.Split(new char[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
            string reqId = parts.Length >= 2 ? parts[1] : "0";
            this.BeginInvoke((MethodInvoker)delegate { EmitWindowList(reqId); });
          } else if (cmd.StartsWith("TOGGLE ", StringComparison.OrdinalIgnoreCase)) {
            string[] parts = cmd.Split(new char[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
            long h;
            string reqId = (parts.Length >= 3) ? parts[1] : "0";
            string hStr = (parts.Length >= 3) ? parts[2] : (parts.Length >= 2 ? parts[1] : "0");
            if (long.TryParse(hStr, out h)) {
              this.BeginInvoke((MethodInvoker)delegate { ToggleTargetWindow(reqId, h); });
            }
          } else if (cmd.StartsWith("FOCUS ", StringComparison.OrdinalIgnoreCase)) {
            string[] parts = cmd.Split(new char[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
            long h;
            string reqId = (parts.Length >= 3) ? parts[1] : "0";
            string hStr = (parts.Length >= 3) ? parts[2] : (parts.Length >= 2 ? parts[1] : "0");
            if (long.TryParse(hStr, out h)) {
              this.BeginInvoke((MethodInvoker)delegate { FocusTargetWindow(reqId, h); });
            }
          } else if (cmd.StartsWith("CLOSE ", StringComparison.OrdinalIgnoreCase)) {
            string[] parts = cmd.Split(new char[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
            long h;
            if (parts.Length >= 2 && long.TryParse(parts[1], out h)) {
              this.BeginInvoke((MethodInvoker)delegate {
                IntPtr target = new IntPtr(h);
                if (target != IntPtr.Zero && IsWindow(target)) PostMessage(target, WM_CLOSE, IntPtr.Zero, IntPtr.Zero);
              });
            }
          } else if (cmd.StartsWith("PIN ", StringComparison.OrdinalIgnoreCase)) {
            string[] parts = cmd.Split(new char[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
            long h;
            if (parts.Length >= 2 && long.TryParse(parts[1], out h)) {
              this.BeginInvoke((MethodInvoker)delegate { PinToDesktop(new IntPtr(h)); });
            }
          } else if (cmd.StartsWith("BOTTOM ", StringComparison.OrdinalIgnoreCase)) {
            string[] parts = cmd.Split(new char[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
            long h;
            if (parts.Length >= 2 && long.TryParse(parts[1], out h)) {
              this.BeginInvoke((MethodInvoker)delegate { SendToBottom(new IntPtr(h)); });
            }
          } else if (cmd.StartsWith("PLACE ", StringComparison.OrdinalIgnoreCase)) {
            string[] parts = cmd.Split(new char[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
            if (parts.Length >= 6) {
              long h; int x, y, w, ht;
              if (long.TryParse(parts[1], out h) && int.TryParse(parts[2], out x) && int.TryParse(parts[3], out y) && int.TryParse(parts[4], out w) && int.TryParse(parts[5], out ht)) {
                this.BeginInvoke((MethodInvoker)delegate { PlaceDock(h, x, y, w, ht); });
              }
            }
          } else if (cmd.StartsWith("GETFG ", StringComparison.OrdinalIgnoreCase)) {
            string[] parts = cmd.Split(new char[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
            string reqId = parts.Length >= 2 ? parts[1] : "0";
            this.BeginInvoke((MethodInvoker)delegate { EmitForegroundExternal(reqId); });
          } else if (cmd.StartsWith("SNAP ", StringComparison.OrdinalIgnoreCase)) {
            string[] parts = cmd.Split(new char[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
            if (parts.Length >= 7) {
              string reqId = parts[1];
              long h; int x, y, w, ht;
              int focusFlag = 1;
              if (parts.Length >= 8) int.TryParse(parts[7], out focusFlag);
              if (long.TryParse(parts[2], out h) && int.TryParse(parts[3], out x) && int.TryParse(parts[4], out y) && int.TryParse(parts[5], out w) && int.TryParse(parts[6], out ht)) {
                this.BeginInvoke((MethodInvoker)delegate { SnapTargetWindow(reqId, h, x, y, w, ht, focusFlag != 0); });
              }
            }
          } else if (cmd.StartsWith("PINWALL ", StringComparison.OrdinalIgnoreCase)) {
            string[] parts = cmd.Split(new char[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
            if (parts.Length >= 7) {
              string reqId = parts[1];
              long h; int x, y, w, ht;
              if (long.TryParse(parts[2], out h) && int.TryParse(parts[3], out x) && int.TryParse(parts[4], out y) && int.TryParse(parts[5], out w) && int.TryParse(parts[6], out ht)) {
                this.BeginInvoke((MethodInvoker)delegate { PinWallpaperWindow(reqId, h, x, y, w, ht); });
              }
            }
          } else if (cmd.StartsWith("UNPINWALL ", StringComparison.OrdinalIgnoreCase)) {
            string[] parts = cmd.Split(new char[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
            string reqId = parts.Length >= 2 ? parts[1] : "0";
            long h = 0;
            if (parts.Length >= 3) long.TryParse(parts[2], out h);
            this.BeginInvoke((MethodInvoker)delegate { UnpinWallpaperWindow(reqId, h); });
          } else if (cmd.StartsWith("SET ", StringComparison.OrdinalIgnoreCase)) {
            string[] parts = cmd.Split(new char[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
            if (parts.Length >= 3) {
              string pos = parts[1].ToLowerInvariant() == "top" ? "top" : "bottom";
              int px;
              if (int.TryParse(parts[2], out px)) {
                this.BeginInvoke((MethodInvoker)delegate { ApplyReservation(pos, Math.Max(0, px)); });
              }
            }
          }
        }
      } catch {}
      if (!this.IsDisposed && this.IsHandleCreated) {
        try { this.BeginInvoke((MethodInvoker)delegate { ShutdownClean(); }); } catch {}
      }
    });
    t.IsBackground = true;
    t.Start();
  }

  private void PinToDesktop(IntPtr hWnd) {
    if (hWnd == IntPtr.Zero || !IsWindow(hWnd)) return;
    IntPtr owner = IntPtr.Zero;
    IntPtr progman = FindWindow("Progman", null);
    if (progman != IntPtr.Zero && FindWindowEx(progman, IntPtr.Zero, "SHELLDLL_DefView", null) != IntPtr.Zero) {
      owner = progman;
    } else {
      IntPtr worker = IntPtr.Zero;
      while ((worker = FindWindowEx(IntPtr.Zero, worker, "WorkerW", null)) != IntPtr.Zero) {
        if (FindWindowEx(worker, IntPtr.Zero, "SHELLDLL_DefView", null) != IntPtr.Zero) {
          owner = worker;
          break;
        }
      }
    }
    if (owner != IntPtr.Zero) {
      try { SetWindowLongPtr64(hWnd, -8, owner); } catch {}
    }
    SetWindowPos(hWnd, new IntPtr(1), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
  }

  private void SendToBottom(IntPtr hWnd) {
    if (hWnd == IntPtr.Zero || !IsWindow(hWnd)) return;
    SetWindowPos(hWnd, new IntPtr(1), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
  }

  private void PinWallpaperWindow(string reqId, long h, int screenX, int screenY, int w, int hgt) {
    IntPtr hWnd = new IntPtr(h);
    if (hWnd == IntPtr.Zero || !IsWindow(hWnd) || w <= 0 || hgt <= 0) {
      EmitJson("{\"type\":\"wallResult\",\"reqId\":\"" + JsonEsc(reqId) + "\",\"ok\":false,\"error\":\"invalid_hwnd\"}");
      return;
    }

    IntPtr progman = FindWindow("Progman", null);
    if (progman == IntPtr.Zero) {
      EmitJson("{\"type\":\"wallResult\",\"reqId\":\"" + JsonEsc(reqId) + "\",\"ok\":false,\"error\":\"no_progman\"}");
      return;
    }

    UIntPtr msgRes;
    SendMessageTimeout(progman, 0x052C, new UIntPtr(0x0D), new IntPtr(0x01), SMTO_NORMAL, 1000, out msgRes);

    int progEx = GetWindowLong(progman, GWL_EXSTYLE);
    IntPtr progDefView = FindWindowEx(progman, IntPtr.Zero, "SHELLDLL_DefView", null);
    bool isRaisedDesktop = ((progEx & WS_EX_NOREDIRECTIONBITMAP) != 0) && (progDefView != IntPtr.Zero);

    IntPtr targetParent = IntPtr.Zero;
    IntPtr insertAfter = IntPtr.Zero;

    if (isRaisedDesktop) {
      targetParent = progman;
      insertAfter = progDefView;
    } else {
      IntPtr legacyWorker = IntPtr.Zero;
      EnumWindows(delegate(IntPtr top, IntPtr lp) {
        if (FindWindowEx(top, IntPtr.Zero, "SHELLDLL_DefView", null) != IntPtr.Zero) {
          legacyWorker = FindWindowEx(IntPtr.Zero, top, "WorkerW", null);
          return false;
        }
        return true;
      }, IntPtr.Zero);

      if (legacyWorker != IntPtr.Zero) {
        targetParent = legacyWorker;
        insertAfter = IntPtr.Zero;
      } else if (progDefView != IntPtr.Zero) {
        targetParent = progman;
        insertAfter = progDefView;
      } else {
        EmitJson("{\"type\":\"wallResult\",\"reqId\":\"" + JsonEsc(reqId) + "\",\"ok\":false,\"error\":\"no_desktop_layer\"}");
        return;
      }
    }

    int style = GetWindowLong(hWnd, GWL_STYLE);
    style &= ~(WS_POPUP | WS_CAPTION | WS_THICKFRAME | WS_BORDER | WS_DLGFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX);
    style |= (WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS);
    SetWindowLong(hWnd, GWL_STYLE, style);

    int exStyle = GetWindowLong(hWnd, GWL_EXSTYLE);
    exStyle &= ~(WS_EX_APPWINDOW | WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE | WS_EX_DLGMODALFRAME | WS_EX_STATICEDGE);
    exStyle |= (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT);
    if (isRaisedDesktop) {
      exStyle |= WS_EX_LAYERED;
    }
    SetWindowLong(hWnd, GWL_EXSTYLE, exStyle);

    if (isRaisedDesktop) {
      SetLayeredWindowAttributes(hWnd, 0, 255, LWA_ALPHA);
    }

    SetParent(hWnd, targetParent);

    int monX = screenX;
    int monY = screenY;
    int monW = w;
    int monH = hgt;
    POINT centerPt = new POINT { X = screenX + w / 2, Y = screenY + hgt / 2 };
    IntPtr hMon = MonitorFromPoint(centerPt, MONITOR_DEFAULTTONEAREST);
    if (hMon != IntPtr.Zero) {
      MONITORINFO mi = new MONITORINFO();
      mi.cbSize = Marshal.SizeOf(typeof(MONITORINFO));
      if (GetMonitorInfo(hMon, ref mi)) {
        int rw = mi.rcMonitor.Right - mi.rcMonitor.Left;
        int rh = mi.rcMonitor.Bottom - mi.rcMonitor.Top;
        if (rw > 0 && rh > 0) {
          monX = mi.rcMonitor.Left;
          monY = mi.rcMonitor.Top;
          monW = rw;
          monH = rh;
        }
      }
    }

    POINT pt = new POINT { X = monX, Y = monY };
    ScreenToClient(targetParent, ref pt);

    bool ok = SetWindowPos(hWnd, insertAfter, pt.X, pt.Y, monW, monH, SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED);
    EmitJson(string.Format(
      "{{\"type\":\"wallResult\",\"reqId\":\"{0}\",\"ok\":{1},\"mode\":\"{2}\",\"relX\":{3},\"relY\":{4},\"monW\":{5},\"monH\":{6}}}",
      JsonEsc(reqId), ok ? "true" : "false", isRaisedDesktop ? "raised-progman" : "legacy-workerw", pt.X, pt.Y, monW, monH
    ));
  }

  private void UnpinWallpaperWindow(string reqId, long h) {
    IntPtr hWnd = new IntPtr(h);
    if (hWnd != IntPtr.Zero && IsWindow(hWnd)) {
      ShowWindow(hWnd, SW_HIDE);
      SetParent(hWnd, IntPtr.Zero);
      int style = GetWindowLong(hWnd, GWL_STYLE);
      style &= ~WS_CHILD;
      style |= WS_POPUP;
      SetWindowLong(hWnd, GWL_STYLE, style);
    }
    IntPtr progman = FindWindow("Progman", null);
    if (progman != IntPtr.Zero) {
      RedrawWindow(progman, IntPtr.Zero, IntPtr.Zero, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW);
    }
    EmitJson("{\"type\":\"wallResult\",\"reqId\":\"" + JsonEsc(reqId) + "\",\"ok\":true,\"action\":\"unpinned\"}");
  }

  private IntPtr ResolveSnappableRoot(IntPtr hwnd) {
    if (hwnd == IntPtr.Zero || !IsWindow(hwnd)) return IntPtr.Zero;
    IntPtr root = GetAncestor(hwnd, GA_ROOT);
    if (root == IntPtr.Zero) root = hwnd;
    return IsSnappableExternalWindow(root) ? root : IntPtr.Zero;
  }

  private bool IsSnappableExternalWindow(IntPtr hWnd) {
    if (hWnd == IntPtr.Zero || hWnd == this.Handle || !IsWindow(hWnd) || !IsWindowVisible(hWnd)) return false;
    uint pid = 0;
    GetWindowThreadProcessId(hWnd, out pid);
    if (pid == 0 || (int)pid == _parentPid) return false;

    int exStyle = GetWindowLong(hWnd, GWL_EXSTYLE);
    if ((exStyle & WS_EX_TOOLWINDOW) != 0) return false;
    if ((exStyle & WS_EX_NOACTIVATE) != 0 && (exStyle & WS_EX_APPWINDOW) == 0) return false;

    int cloaked = 0;
    try { DwmGetWindowAttribute(hWnd, 14, out cloaked, sizeof(int)); } catch {}
    if (cloaked != 0) return false;

    StringBuilder csb = new StringBuilder(64);
    GetClassName(hWnd, csb, csb.Capacity);
    string cls = csb.ToString();
    if (cls == "Progman" || cls == "WorkerW" || cls == "Shell_TrayWnd" || cls == "Shell_SecondaryTrayWnd" || cls == "Windows.UI.Core.CoreWindow") {
      return false;
    }
    return true;
  }

  private void EmitForegroundExternal(string reqId) {
    IntPtr target = ResolveSnappableRoot(GetForegroundWindow());
    if (target == IntPtr.Zero && _lastSnappableFg != IntPtr.Zero && IsSnappableExternalWindow(_lastSnappableFg)) {
      target = _lastSnappableFg;
    }
    if (target == IntPtr.Zero) {
      EmitJson("{\"type\":\"fgInfo\",\"reqId\":\"" + JsonEsc(reqId) + "\",\"ok\":false,\"hwnd\":0}");
      return;
    }

    uint pid = 0;
    GetWindowThreadProcessId(target, out pid);
    int tLen = GetWindowTextLength(target);
    string title = "";
    if (tLen > 0) {
      StringBuilder tsb = new StringBuilder(tLen + 1);
      GetWindowText(target, tsb, tsb.Capacity);
      title = tsb.ToString().Trim();
    }
    ProcMeta pm = QueryProcMeta((int)pid);
    RECT wr, er;
    if (!GetWindowRect(target, out wr)) wr = new RECT();
    if (DwmGetWindowAttribute(target, DWMWA_EXTENDED_FRAME_BOUNDS, out er, Marshal.SizeOf(typeof(RECT))) != 0) er = wr;

    StringBuilder sb = new StringBuilder(256);
    sb.Append("{\"type\":\"fgInfo\",\"reqId\":\"").Append(JsonEsc(reqId))
      .Append("\",\"ok\":true,\"hwnd\":").Append(target.ToInt64())
      .Append(",\"pid\":").Append(pid)
      .Append(",\"name\":\"").Append(JsonEsc(pm.name))
      .Append("\",\"title\":\"").Append(JsonEsc(title))
      .Append("\",\"maximized\":").Append(IsZoomed(target) ? "true" : "false")
      .Append(",\"minimized\":").Append(IsIconic(target) ? "true" : "false")
      .Append(",\"extRect\":{\"x\":").Append(er.Left)
      .Append(",\"y\":").Append(er.Top)
      .Append(",\"w\":").Append(er.Right - er.Left)
      .Append(",\"h\":").Append(er.Bottom - er.Top)
      .Append("}}");
    EmitJson(sb.ToString());
  }

  private static void MeasureFramePads(IntPtr hWnd, out int padL, out int padT, out int padR, out int padB) {
    padL = 0; padT = 0; padR = 0; padB = 0;
    RECT wr, er;
    if (GetWindowRect(hWnd, out wr) &&
        DwmGetWindowAttribute(hWnd, DWMWA_EXTENDED_FRAME_BOUNDS, out er, Marshal.SizeOf(typeof(RECT))) == 0) {
      int l = er.Left - wr.Left;
      int t = er.Top - wr.Top;
      int r = wr.Right - er.Right;
      int b = wr.Bottom - er.Bottom;
      if (l >= 0 && l <= 40) padL = l;
      if (t >= 0 && t <= 40) padT = t;
      if (r >= 0 && r <= 40) padR = r;
      if (b >= 0 && b <= 40) padB = b;
    }
  }

  public void SnapTargetWindow(string reqId, long h, int x, int y, int w, int hgt, bool focusAfter) {
    IntPtr hWnd = new IntPtr(h);
    if (hWnd == IntPtr.Zero || !IsWindow(hWnd) || w < 80 || hgt < 60) {
      EmitJson("{\"type\":\"snapResult\",\"reqId\":\"" + JsonEsc(reqId) + "\",\"ok\":false,\"error\":\"invalid_target\"}");
      return;
    }

    uint pid = 0;
    GetWindowThreadProcessId(hWnd, out pid);
    if (pid == 0 || (int)pid == _parentPid) {
      EmitJson("{\"type\":\"snapResult\",\"reqId\":\"" + JsonEsc(reqId) + "\",\"ok\":false,\"error\":\"self_window\"}");
      return;
    }

    StringBuilder csb = new StringBuilder(64);
    GetClassName(hWnd, csb, csb.Capacity);
    string cls = csb.ToString();
    if (cls == "Progman" || cls == "WorkerW" || cls == "Shell_TrayWnd" || cls == "Shell_SecondaryTrayWnd") {
      EmitJson("{\"type\":\"snapResult\",\"reqId\":\"" + JsonEsc(reqId) + "\",\"ok\":false,\"error\":\"shell_window\"}");
      return;
    }

    if (IsZoomed(hWnd) || IsIconic(hWnd)) {
      ShowWindowAsync(hWnd, SW_RESTORE);
      int waited = 0;
      while (waited < 60 && (IsZoomed(hWnd) || IsIconic(hWnd))) {
        Thread.Sleep(2);
        waited += 2;
      }
    }

    int padL, padT, padR, padB;
    MeasureFramePads(hWnd, out padL, out padT, out padR, out padB);

    uint flags = focusAfter
      ? (SWP_SHOWWINDOW | SWP_FRAMECHANGED)
      : (SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    IntPtr insertAfter = IntPtr.Zero;

    bool ok = SetWindowPos(hWnd, insertAfter, x - padL, y - padT, w + padL + padR, hgt + padT + padB, flags);
    int err = ok ? 0 : Marshal.GetLastWin32Error();

    if (ok) {
      RECT afterEr;
      if (DwmGetWindowAttribute(hWnd, DWMWA_EXTENDED_FRAME_BOUNDS, out afterEr, Marshal.SizeOf(typeof(RECT))) == 0) {
        int dx = Math.Abs(afterEr.Left - x);
        int dy = Math.Abs(afterEr.Top - y);
        int dw = Math.Abs((afterEr.Right - afterEr.Left) - w);
        int dh = Math.Abs((afterEr.Bottom - afterEr.Top) - hgt);
        if (dx > 1 || dy > 1 || dw > 1 || dh > 1) {
          MeasureFramePads(hWnd, out padL, out padT, out padR, out padB);
          SetWindowPos(hWnd, insertAfter, x - padL, y - padT, w + padL + padR, hgt + padT + padB, SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        }
      }

      if (focusAfter) {
        AllowSetForegroundWindow(-1);
        BringWindowToTop(hWnd);
        SetForegroundWindow(hWnd);
        _lastSnappableFg = hWnd;
        _lastExternalFg = hWnd;
      }
    }

    if (!ok) {
      string errName = (err == 5) ? "access_denied" : ("win32_" + err);
      EmitJson("{\"type\":\"snapResult\",\"reqId\":\"" + JsonEsc(reqId) + "\",\"ok\":false,\"error\":\"" + errName + "\"}");
      return;
    }

    EmitJson(string.Format(
      "{{\"type\":\"snapResult\",\"reqId\":\"{0}\",\"ok\":true,\"hwnd\":{1},\"x\":{2},\"y\":{3},\"w\":{4},\"h\":{5},\"padL\":{6},\"padT\":{7},\"padR\":{8},\"padB\":{9}}}",
      JsonEsc(reqId), h, x, y, w, hgt, padL, padT, padR, padB
    ));
  }

  private class ProcMeta {
    public string name;
    public string path;
    public string pfn;
  }

  private static ProcMeta QueryProcMeta(int pid) {
    ProcMeta pm = new ProcMeta { name = "", path = "", pfn = "" };
    try {
      Process p = Process.GetProcessById(pid);
      pm.name = p.ProcessName;
      try { if (p.MainModule != null) pm.path = p.MainModule.FileName; } catch {}
    } catch {}
    IntPtr hProc = OpenProcess(0x1000, false, (uint)pid);
    if (hProc != IntPtr.Zero) {
      try {
        if (string.IsNullOrEmpty(pm.path)) {
          uint sz = 1024;
          StringBuilder sb = new StringBuilder((int)sz);
          if (QueryFullProcessImageName(hProc, 0, sb, ref sz)) pm.path = sb.ToString();
        }
        uint pfnLen = 256;
        StringBuilder pfnSb = new StringBuilder((int)pfnLen);
        if (GetPackageFamilyName(hProc, ref pfnLen, pfnSb) == 0) pm.pfn = pfnSb.ToString();
      } catch {} finally {
        CloseHandle(hProc);
      }
    }
    return pm;
  }

  private static int UnwrapUwpChildPid(IntPtr frameHwnd, int hostPid) {
    int foundPid = 0;
    EnumChildWindows(frameHwnd, delegate(IntPtr ch, IntPtr lp) {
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

  private void EmitWindowList(string reqId) {
    HashSet<string> skip = new HashSet<string>(StringComparer.OrdinalIgnoreCase) {
      "TextInputHost", "NVIDIA Overlay", "ShellExperienceHost",
      "SearchHost", "StartMenuExperienceHost", "LockApp", "DeskPulse Studio"
    };
    Dictionary<int, ProcMeta> cache = new Dictionary<int, ProcMeta>();
    IntPtr curFg = GetForegroundWindow();
    long curFgVal = curFg.ToInt64();
    IntPtr activeRef = (curFgVal == _ignoreDockHwnd || curFgVal == _ignorePickerHwnd || curFg == this.Handle) ? _lastExternalFg : curFg;

    StringBuilder sb = new StringBuilder(4096);
    sb.Append("{\"type\":\"windows\",\"reqId\":\"").Append(JsonEsc(reqId)).Append("\",\"items\":[");
    bool first = true;

    EnumWindows(delegate(IntPtr hWnd, IntPtr lParam) {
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
      if (pid == 0 || (int)pid == _parentPid) return true;

      StringBuilder tsb = new StringBuilder(len + 1);
      GetWindowText(hWnd, tsb, tsb.Capacity);
      string title = tsb.ToString().Trim();
      if (string.IsNullOrEmpty(title) || title == "Program Manager") return true;

      StringBuilder csb = new StringBuilder(128);
      GetClassName(hWnd, csb, csb.Capacity);
      string cls = csb.ToString();

      int effPid = (int)pid;
      ProcMeta pm;
      if (!cache.TryGetValue(effPid, out pm)) {
        pm = QueryProcMeta(effPid);
        cache[effPid] = pm;
      }

      if (pm.name.Equals("ApplicationFrameHost", StringComparison.OrdinalIgnoreCase)) {
        int childPid = UnwrapUwpChildPid(hWnd, effPid);
        if (childPid > 0) {
          effPid = childPid;
          if (!cache.TryGetValue(effPid, out pm)) {
            pm = QueryProcMeta(effPid);
            cache[effPid] = pm;
          }
        }
      }

      if (string.IsNullOrEmpty(pm.name)) return true;
      if (skip.Contains(pm.name)) return true;
      if (pm.name.Equals("electron", StringComparison.OrdinalIgnoreCase) && title.StartsWith("DeskPulse")) return true;
      if (pm.name.Equals("explorer", StringComparison.OrdinalIgnoreCase)) {
        if (cls != "CabinetWClass" && cls != "ExploreWClass" && cls != "#32770") return true;
      }

      bool isActive = (!iconic && activeRef != IntPtr.Zero && (hWnd == activeRef || GetAncestor(activeRef, GA_ROOTOWNER) == hWnd));

      if (!first) sb.Append(',');
      first = false;
      sb.Append("{\"hwnd\":").Append(hWnd.ToInt64())
        .Append(",\"pid\":").Append(effPid)
        .Append(",\"name\":\"").Append(JsonEsc(pm.name))
        .Append("\",\"title\":\"").Append(JsonEsc(title))
        .Append("\",\"path\":\"").Append(JsonEsc(pm.path))
        .Append("\",\"pfn\":\"").Append(JsonEsc(pm.pfn))
        .Append("\",\"minimized\":").Append(iconic ? "true" : "false")
        .Append(",\"active\":").Append(isActive ? "true" : "false")
        .Append('}');
      return true;
    }, IntPtr.Zero);

    sb.Append("]}");
    EmitJson(sb.ToString());
  }

  private bool GetPrimaryMonitorInfo(out MONITORINFO mi) {
    mi = new MONITORINFO();
    mi.cbSize = Marshal.SizeOf(typeof(MONITORINFO));
    IntPtr mon = MonitorFromPoint(new POINT { X = 0, Y = 0 }, MONITOR_DEFAULTTOPRIMARY);
    return GetMonitorInfo(mon, ref mi);
  }

  private bool IsWorkAreaDrifted() {
    MONITORINFO mi;
    if (!GetPrimaryMonitorInfo(out mi)) return false;
    if (mi.rcMonitor.Left != _lastMonLeft || mi.rcMonitor.Right != _lastMonRight) return true;
    if (_lastApprovedWorkEdge >= 0) {
      if (_position == "top") return Math.Abs(mi.rcWork.Top - _lastApprovedWorkEdge) > 1;
      return Math.Abs(mi.rcWork.Bottom - _lastApprovedWorkEdge) > 1;
    }
    int maxReserve = (mi.rcMonitor.Bottom - mi.rcMonitor.Top) / 3;
    int px = Math.Max(0, Math.Min(_reservePx, maxReserve));
    if (_position == "top") {
      return mi.rcWork.Top < (mi.rcMonitor.Top + px - 1);
    } else {
      return mi.rcWork.Bottom > (mi.rcMonitor.Bottom - px + 1);
    }
  }

  private void EnsureRegistered() {
    if (_registered) return;
    APPBARDATA abd = new APPBARDATA();
    abd.cbSize = Marshal.SizeOf(typeof(APPBARDATA));
    abd.hWnd = this.Handle;
    abd.uCallbackMessage = _cbMsg;
    if (SHAppBarMessage(ABM_NEW, ref abd) != IntPtr.Zero) {
      _registered = true;
      _registerRetries = 0;
    }
  }

  public void UnregisterAppBar() {
    if (!_registered) return;
    _applying = true;
    try {
      APPBARDATA abd = new APPBARDATA();
      abd.cbSize = Marshal.SizeOf(typeof(APPBARDATA));
      abd.hWnd = this.Handle;
      SHAppBarMessage(ABM_REMOVE, ref abd);
      _registered = false;
      _lastApprovedWorkEdge = -1;
      EmitJson("{\"applied\":false,\"removed\":true}");
    } finally {
      _applying = false;
    }
  }

  public void ToggleTargetWindow(string reqId, long h) {
    IntPtr root = new IntPtr(h);
    if (root == IntPtr.Zero || !IsWindow(root)) {
      EmitJson("{\"type\":\"actionResult\",\"reqId\":\"" + JsonEsc(reqId) + "\",\"ok\":false,\"action\":\"dead\"}");
      return;
    }
    IntPtr popup = GetLastActivePopup(root);
    IntPtr curFg = GetForegroundWindow();
    bool matchesFg = (curFg == root || (popup != IntPtr.Zero && curFg == popup) || GetAncestor(curFg, GA_ROOTOWNER) == root);
    bool matchesLast = (_lastExternalFg != IntPtr.Zero && (_lastExternalFg == root || (popup != IntPtr.Zero && _lastExternalFg == popup) || GetAncestor(_lastExternalFg, GA_ROOTOWNER) == root));

    bool isActiveNow = !IsIconic(root) && (matchesFg || matchesLast);
    if (isActiveNow) {
      ShowWindowAsync(root, 6); // SW_MINIMIZE (async only - never hangs UI thread!)
      if (matchesLast) _lastExternalFg = IntPtr.Zero;
      EmitJson("{\"type\":\"actionResult\",\"reqId\":\"" + JsonEsc(reqId) + "\",\"ok\":true,\"action\":\"minimized\"}");
      return;
    }
    FocusTargetWindow(reqId, h);
  }

  public void FocusTargetWindow(string reqId, long h) {
    IntPtr root = new IntPtr(h);
    if (root == IntPtr.Zero || !IsWindow(root)) {
      EmitJson("{\"type\":\"actionResult\",\"reqId\":\"" + JsonEsc(reqId) + "\",\"ok\":false,\"action\":\"dead\"}");
      return;
    }

    // 1. Restore root window FIRST if iconic (async only so maximized state is preserved!)
    bool wasIconic = IsIconic(root);
    if (wasIconic) {
      ShowWindowAsync(root, 9); // SW_RESTORE
    } else if (!IsWindowVisible(root)) {
      ShowWindowAsync(root, 5); // SW_SHOW
    }

    // 2. Then resolve any active enabled popup/dialog owned by root
    IntPtr target = root;
    IntPtr popup = GetLastActivePopup(root);
    if (popup != IntPtr.Zero && popup != root && IsWindowVisible(popup) && IsWindowEnabled(popup)) {
      target = popup;
    }

    IntPtr fg = GetForegroundWindow();
    uint fgPid = 0, targetPid = 0;
    uint fgThread = fg != IntPtr.Zero ? GetWindowThreadProcessId(fg, out fgPid) : 0;
    uint targetThread = GetWindowThreadProcessId(target, out targetPid);
    uint curThread = GetCurrentThreadId();

    bool attachedFg = false;
    bool attachedTarget = false;
    bool focused = false;
    try {
      if (fgThread != 0 && fgThread != curThread) attachedFg = AttachThreadInput(curThread, fgThread, true);
      if (targetThread != 0 && targetThread != curThread && targetThread != fgThread) attachedTarget = AttachThreadInput(curThread, targetThread, true);

      AllowSetForegroundWindow(-1);
      BringWindowToTop(target);
      SetForegroundWindow(target);

      if (GetForegroundWindow() != target || IsIconic(root)) {
        bool wasTopmost = (GetWindowLong(target, -20) & 0x00000008) != 0;
        if (!wasTopmost) {
          SetWindowPos(target, new IntPtr(-1), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
          SetWindowPos(target, new IntPtr(-2), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        }
        SwitchToThisWindow(target, true);
        SetForegroundWindow(target);
      }

      IntPtr afterFg = GetForegroundWindow();
      focused = (afterFg == target || afterFg == root || GetAncestor(afterFg, GA_ROOTOWNER) == root);
      if (focused) _lastExternalFg = target;
    } finally {
      if (attachedTarget) AttachThreadInput(curThread, targetThread, false);
      if (attachedFg) AttachThreadInput(curThread, fgThread, false);
    }
    EmitJson("{\"type\":\"actionResult\",\"reqId\":\"" + JsonEsc(reqId) + "\",\"ok\":" + (focused ? "true" : "false") + ",\"action\":\"focused\"}");
  }

  public void PlaceDock(long hwnd, int x, int y, int w, int h) {
    _dockHwnd = hwnd;
    _ignoreDockHwnd = hwnd;
    _dockX = x; _dockY = y; _dockW = w; _dockH = h;
    if (_dockHwnd != 0 && _dockW > 0 && _dockH > 0) {
      SetWindowPos(new IntPtr(_dockHwnd), new IntPtr(-1), _dockX, _dockY, _dockW, _dockH, SWP_NOACTIVATE);
    }
  }

  public void ApplyReservation(string position, int reservePx) {
    _position = (position == "top") ? "top" : "bottom";
    _reservePx = Math.Max(0, reservePx);

    if (_reservePx == 0) {
      _forceReapply = false;
      UnregisterAppBar();
      return;
    }

    MONITORINFO mi;
    if (!GetPrimaryMonitorInfo(out mi)) return;

    int maxReserve = (mi.rcMonitor.Bottom - mi.rcMonitor.Top) / 3;
    int px = Math.Max(0, Math.Min(_reservePx, maxReserve));

    _applying = true;
    try {
      EnsureRegistered();
      if (!_registered) {
        // Retry if Explorer is still initializing right after TaskbarCreated
        if (_registerRetries < 5) {
          _registerRetries++;
          _reapplyTimer.Interval = 500;
          _reapplyTimer.Stop();
          _reapplyTimer.Start();
        }
        return;
      }
      _forceReapply = false;
      _reapplyTimer.Interval = 220;

      APPBARDATA abd = new APPBARDATA();
      abd.cbSize = Marshal.SizeOf(typeof(APPBARDATA));
      abd.hWnd = this.Handle;
      abd.uEdge = (_position == "top") ? ABE_TOP : ABE_BOTTOM;
      abd.rc.Left = mi.rcMonitor.Left;
      abd.rc.Right = mi.rcMonitor.Right;

      bool skipSetPos = false;
      if (_position == "top") {
        int desiredWorkTop = mi.rcMonitor.Top + px;
        abd.rc.Top = mi.rcMonitor.Top;
        abd.rc.Bottom = desiredWorkTop;
        SHAppBarMessage(ABM_QUERYPOS, ref abd);
        if (desiredWorkTop <= abd.rc.Top) {
          skipSetPos = true;
        } else {
          abd.rc.Bottom = desiredWorkTop;
        }
      } else {
        int desiredWorkBottom = mi.rcMonitor.Bottom - px;
        abd.rc.Top = desiredWorkBottom;
        abd.rc.Bottom = mi.rcMonitor.Bottom;
        SHAppBarMessage(ABM_QUERYPOS, ref abd);
        if (desiredWorkBottom >= abd.rc.Bottom) {
          skipSetPos = true;
        } else {
          abd.rc.Top = desiredWorkBottom;
        }
      }

      if (!skipSetPos) {
        SHAppBarMessage(ABM_SETPOS, ref abd);
        int w = Math.Max(1, abd.rc.Right - abd.rc.Left);
        int h = Math.Max(1, abd.rc.Bottom - abd.rc.Top);
        SetWindowPos(this.Handle, new IntPtr(1), abd.rc.Left, abd.rc.Top, w, h, SWP_NOACTIVATE);
      }

      MONITORINFO after;
      GetPrimaryMonitorInfo(out after);
      _lastMonLeft = after.rcMonitor.Left;
      _lastMonRight = after.rcMonitor.Right;
      _lastApprovedWorkEdge = (_position == "top") ? after.rcWork.Top : after.rcWork.Bottom;
      _lastApplyTick = Environment.TickCount;

      EmitJson(string.Format(
        "{{\"applied\":true,\"position\":\"{0}\",\"reservePx\":{1},\"appBarTop\":{2},\"appBarBottom\":{3},\"workTop\":{4},\"workBottom\":{5}}}",
        _position, px, abd.rc.Top, abd.rc.Bottom, after.rcWork.Top, after.rcWork.Bottom
      ));
    } finally {
      _applying = false;
    }
  }

  protected override void WndProc(ref Message m) {
    if (m.Msg == (int)_cbMsg) {
      int notify = m.WParam.ToInt32();
      if (notify == ABN_POSCHANGED && !_applying) {
        if (unchecked(Environment.TickCount - _lastApplyTick) > 350) {
          _reapplyTimer.Stop();
          _reapplyTimer.Start();
        }
      } else if (notify == ABN_FULLSCREENAPP) {
        SetWindowPos(this.Handle, new IntPtr(1), 0, 0, 0, 0, 0x0013);
        EmitJson(m.LParam != IntPtr.Zero ? "{\"abnFullscreen\":true}" : "{\"abnFullscreen\":false}");
      }
      return;
    }
    if (m.Msg == (int)_taskbarCreatedMsg) {
      _registered = false;
      _forceReapply = true;
      _registerRetries = 0;
      EmitJson("{\"taskbarCreated\":true}");
      _reapplyTimer.Interval = 300;
      _reapplyTimer.Stop();
      _reapplyTimer.Start();
    } else if (m.Msg == WM_DISPLAYCHANGE && _registered && !_applying) {
      _forceReapply = true;
      _reapplyTimer.Stop();
      _reapplyTimer.Start();
    }
    base.WndProc(ref m);
  }

  public void ShutdownClean() {
    _parentTimer.Stop();
    _reapplyTimer.Stop();
    if (_fgHook != IntPtr.Zero) {
      try { UnhookWinEvent(_fgHook); } catch {}
      _fgHook = IntPtr.Zero;
    }
    UnregisterAppBar();
    this.Close();
    Application.Exit();
  }

  protected override void OnFormClosing(FormClosingEventArgs e) {
    if (_fgHook != IntPtr.Zero) {
      try { UnhookWinEvent(_fgHook); } catch {}
      _fgHook = IntPtr.Zero;
    }
    UnregisterAppBar();
    base.OnFormClosing(e);
  }

  [STAThread]
  public static void RunHost(int parentPid, string position, int reservePx) {
    try { SetProcessDpiAwarenessContext(new IntPtr(-4)); }
    catch { try { SetProcessDPIAware(); } catch {} }

    Application.EnableVisualStyles();
    Application.Run(new DeskPulseAppBarForm(parentPid, position, reservePx));
  }
}
"@

[DeskPulseAppBarForm]::RunHost($ParentPid, $Position, $ReservePx)
