param(
  [int]$ParentPid = 0
)
$ErrorActionPreference = 'SilentlyContinue'

$code = @"
using System;
using System.Collections.Concurrent;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Windows.Forms;

public class DesktopRightDragHook {
    private const int WH_MOUSE_LL = 14;
    private const int WM_MOUSEMOVE = 0x0200;
    private const int WM_RBUTTONDOWN = 0x0204;
    private const int WM_RBUTTONUP = 0x0205;
    private const byte VK_ESCAPE = 0x1B;
    private const int VK_RBUTTON = 0x02;

    private delegate IntPtr LowLevelMouseProc(int nCode, IntPtr wParam, IntPtr lParam);
    private static LowLevelMouseProc _proc = HookCallback;
    private static IntPtr _hookID = IntPtr.Zero;
    private static BlockingCollection<string> _queue = new BlockingCollection<string>();

    private static bool _isDesktopDown = false;
    private static bool _isDragging = false;
    private static int _startX = 0;
    private static int _startY = 0;
    private static long _lastEmitMs = 0;

    [StructLayout(LayoutKind.Sequential)]
    private struct POINT { public int x; public int y; }

    [StructLayout(LayoutKind.Sequential)]
    private struct MSLLHOOKSTRUCT {
        public POINT pt;
        public uint mouseData;
        public uint flags;
        public uint time;
        public IntPtr dwExtraInfo;
    }

    [DllImport("user32.dll", CharSet = CharSet.Auto, SetLastError = true)]
    private static extern IntPtr SetWindowsHookEx(int idHook, LowLevelMouseProc lpfn, IntPtr hMod, uint dwThreadId);

    [DllImport("user32.dll", CharSet = CharSet.Auto, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool UnhookWindowsHookEx(IntPtr hhk);

    [DllImport("user32.dll", CharSet = CharSet.Auto, SetLastError = true)]
    private static extern IntPtr CallNextHookEx(IntPtr hhk, int nCode, IntPtr wParam, IntPtr lParam);

    [DllImport("kernel32.dll", CharSet = CharSet.Auto, SetLastError = true)]
    private static extern IntPtr GetModuleHandle(string lpModuleName);

    [DllImport("user32.dll")] private static extern IntPtr WindowFromPoint(POINT Point);
    [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] private static extern short GetAsyncKeyState(int vKey);
    [DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Auto)]
    private static extern int GetClassName(IntPtr hWnd, StringBuilder lpClassName, int nMaxCount);
    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern IntPtr GetAncestor(IntPtr hwnd, uint gaFlags);
    [DllImport("user32.dll")] private static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] private static extern bool SetProcessDpiAwarenessContext(IntPtr dpiContext);
    [DllImport("user32.dll")] private static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);

    private static bool IsDesktopPoint(POINT pt) {
        IntPtr hwnd = WindowFromPoint(pt);
        if (hwnd == IntPtr.Zero) return false;

        StringBuilder cls = new StringBuilder(128);
        GetClassName(hwnd, cls, cls.Capacity);
        string name = cls.ToString();

        if (name == "Progman" || name == "WorkerW" || name == "SHELLDLL_DefView") return true;
        if (name == "SysListView32") {
            IntPtr root = GetAncestor(hwnd, 2);
            if (root != IntPtr.Zero) {
                StringBuilder rcls = new StringBuilder(128);
                GetClassName(root, rcls, rcls.Capacity);
                string rname = rcls.ToString();
                if (rname == "Progman" || rname == "WorkerW") return true;
            }
        }
        return false;
    }

    private static bool IsContextMenuOpen() {
        IntPtr fg = GetForegroundWindow();
        if (fg == IntPtr.Zero) return false;
        StringBuilder sb = new StringBuilder(128);
        GetClassName(fg, sb, sb.Capacity);
        string cls = sb.ToString();
        return cls == "#32768" || cls == "Xaml_WindowedPopupClass" || cls == "Windows.UI.Core.CoreWindow";
    }

    private static void Enqueue(string type, int x1, int y1, int x2, int y2) {
        int x = Math.Min(x1, x2);
        int y = Math.Min(y1, y2);
        int w = Math.Abs(x2 - x1);
        int h = Math.Abs(y2 - y1);
        try {
            _queue.Add("{\"type\":\"" + type + "\",\"x\":" + x + ",\"y\":" + y + ",\"w\":" + w + ",\"h\":" + h + "}");
        } catch {}
    }

    private static void DismissDesktopContextMenuAsync() {
        ThreadPool.QueueUserWorkItem(_ => {
            bool dismissed = false;
            for (int i = 0; i < 16; i++) {
                Thread.Sleep(18);
                if (IsContextMenuOpen()) {
                    keybd_event(VK_ESCAPE, 0, 0, UIntPtr.Zero);
                    keybd_event(VK_ESCAPE, 0, 2, UIntPtr.Zero);
                    dismissed = true;
                    Thread.Sleep(35);
                    if (!IsContextMenuOpen()) break;
                }
            }
            if (!dismissed) {
                Thread.Sleep(25);
            }
            try { _queue.Add("{\"type\":\"drag-ready\"}"); } catch {}
        });
    }

    private static IntPtr HookCallback(int nCode, IntPtr wParam, IntPtr lParam) {
        if (nCode >= 0) {
            int msg = wParam.ToInt32();
            if (msg != WM_RBUTTONDOWN && (!_isDesktopDown || (msg != WM_MOUSEMOVE && msg != WM_RBUTTONUP))) {
                return CallNextHookEx(_hookID, nCode, wParam, lParam);
            }

            MSLLHOOKSTRUCT info = (MSLLHOOKSTRUCT)Marshal.PtrToStructure(lParam, typeof(MSLLHOOKSTRUCT));
            if ((info.flags & 1) != 0) {
                return CallNextHookEx(_hookID, nCode, wParam, lParam);
            }

            if (msg == WM_RBUTTONDOWN) {
                if (IsDesktopPoint(info.pt)) {
                    _isDesktopDown = true;
                    _isDragging = false;
                    _startX = info.pt.x;
                    _startY = info.pt.y;
                } else {
                    _isDesktopDown = false;
                    _isDragging = false;
                }
            } else if (msg == WM_MOUSEMOVE && _isDesktopDown) {
                // Guard against missed WM_RBUTTONUP (e.g. UAC / Lock Screen)
                if ((GetAsyncKeyState(VK_RBUTTON) & 0x8000) == 0) {
                    bool wasDrag = _isDragging;
                    _isDesktopDown = false;
                    _isDragging = false;
                    if (wasDrag) { try { _queue.Add("{\"type\":\"drag-cancel\"}"); } catch {} }
                    return CallNextHookEx(_hookID, nCode, wParam, lParam);
                }
                int dx = Math.Abs(info.pt.x - _startX);
                int dy = Math.Abs(info.pt.y - _startY);
                if (!_isDragging && (dx > 40 || dy > 40)) {
                    _isDragging = true;
                }
                if (_isDragging) {
                    long now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
                    if (now - _lastEmitMs >= 30) {
                        _lastEmitMs = now;
                        Enqueue("drag-move", _startX, _startY, info.pt.x, info.pt.y);
                    }
                }
            } else if (msg == WM_RBUTTONUP && _isDesktopDown) {
                bool wasDrag = _isDragging;
                _isDesktopDown = false;
                _isDragging = false;
                int w = Math.Abs(info.pt.x - _startX);
                int h = Math.Abs(info.pt.y - _startY);
                if (wasDrag && w >= 80 && h >= 60) {
                    Enqueue("drag-end", _startX, _startY, info.pt.x, info.pt.y);
                    DismissDesktopContextMenuAsync();
                } else if (wasDrag) {
                    try { _queue.Add("{\"type\":\"drag-cancel\"}"); } catch {}
                }
            }
        }
        return CallNextHookEx(_hookID, nCode, wParam, lParam);
    }

    public static void Run(int parentPid) {
        try {
            if (!SetProcessDpiAwarenessContext(new IntPtr(-4))) SetProcessDPIAware();
        } catch {
            SetProcessDPIAware();
        }

        if (parentPid > 0) {
            Process parent = null;
            try {
                parent = Process.GetProcessById(parentPid);
                if (parent.HasExited) return;
            } catch {
                return;
            }
            Thread watcher = new Thread(() => {
                try { parent.WaitForExit(); } catch {}
                try { Application.Exit(); } catch {}
                Environment.Exit(0);
            });
            watcher.IsBackground = true;
            watcher.Start();
        }

        Thread writer = new Thread(() => {
            try {
                foreach (string line in _queue.GetConsumingEnumerable()) {
                    Console.WriteLine(line);
                    Console.Out.Flush();
                }
            } catch {
                try { Application.Exit(); } catch {}
            }
        });
        writer.IsBackground = true;
        writer.Start();

        using (Process curProcess = Process.GetCurrentProcess())
        using (ProcessModule curModule = curProcess.MainModule) {
            _hookID = SetWindowsHookEx(WH_MOUSE_LL, _proc, GetModuleHandle(curModule.ModuleName), 0);
        }
        try { _queue.Add("{\"type\":\"ready\"}"); } catch {}
        Application.Run();
        if (_hookID != IntPtr.Zero) {
            UnhookWindowsHookEx(_hookID);
        }
        try { _queue.CompleteAdding(); } catch {}
    }
}
"@

Add-Type -TypeDefinition $code -ReferencedAssemblies System.Windows.Forms
[DesktopRightDragHook]::Run($ParentPid)
