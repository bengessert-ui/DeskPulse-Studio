param(
  [int]$ParentPid = 0
)
$ErrorActionPreference = 'SilentlyContinue'
[Console]::InputEncoding = [System.Text.Encoding]::UTF8
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class DeskPulseRemoteInput {
  private const uint INPUT_MOUSE = 0;
  private const uint INPUT_KEYBOARD = 1;
  private const uint MOUSEEVENTF_MOVE = 0x0001;
  private const uint MOUSEEVENTF_LEFTDOWN = 0x0002;
  private const uint MOUSEEVENTF_LEFTUP = 0x0004;
  private const uint MOUSEEVENTF_RIGHTDOWN = 0x0008;
  private const uint MOUSEEVENTF_RIGHTUP = 0x0010;
  private const uint MOUSEEVENTF_MIDDLEDOWN = 0x0020;
  private const uint MOUSEEVENTF_MIDDLEUP = 0x0040;
  private const uint MOUSEEVENTF_WHEEL = 0x0800;
  private const uint MOUSEEVENTF_HWHEEL = 0x01000;
  private const uint KEYEVENTF_EXTENDEDKEY = 0x0001;
  private const uint KEYEVENTF_KEYUP = 0x0002;
  private const uint KEYEVENTF_UNICODE = 0x0004;

  private const int SW_SHOW = 5;
  private const int SW_RESTORE = 9;

  [StructLayout(LayoutKind.Sequential)]
  private struct MOUSEINPUT {
    public int dx;
    public int dy;
    public uint mouseData;
    public uint dwFlags;
    public uint time;
    public IntPtr dwExtraInfo;
  }

  [StructLayout(LayoutKind.Sequential)]
  private struct KEYBDINPUT {
    public ushort wVk;
    public ushort wScan;
    public uint dwFlags;
    public uint time;
    public IntPtr dwExtraInfo;
  }

  [StructLayout(LayoutKind.Sequential)]
  private struct HARDWAREINPUT {
    public uint uMsg;
    public ushort wParamL;
    public ushort wParamH;
  }

  [StructLayout(LayoutKind.Explicit)]
  private struct INPUTUNION {
    [FieldOffset(0)] public MOUSEINPUT mi;
    [FieldOffset(0)] public KEYBDINPUT ki;
    [FieldOffset(0)] public HARDWAREINPUT hi;
  }

  [StructLayout(LayoutKind.Sequential)]
  private struct INPUT {
    public uint type;
    public INPUTUNION U;
  }

  [DllImport("user32.dll", SetLastError = true)]
  private static extern uint SendInput(uint nInputs, INPUT[] pInputs, int cbSize);

  [DllImport("user32.dll")]
  private static extern bool SetCursorPos(int X, int Y);

  [DllImport("user32.dll")]
  private static extern bool SetProcessDpiAwarenessContext(IntPtr dpiContext);

  [DllImport("user32.dll")]
  private static extern bool SetProcessDPIAware();

  [DllImport("user32.dll")]
  private static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);

  [DllImport("user32.dll")]
  private static extern bool IsIconic(IntPtr hWnd);

  [DllImport("user32.dll")]
  private static extern bool SetForegroundWindow(IntPtr hWnd);

  private static void InitDpiAwareness() {
    try {
      if (!SetProcessDpiAwarenessContext(new IntPtr(-4))) {
        try { SetProcessDPIAware(); } catch {}
      }
    } catch {
      try { SetProcessDPIAware(); } catch {}
    }
  }

  private static bool IsExtendedVk(ushort vk) {
    if (vk >= 0x21 && vk <= 0x28) return true;
    if (vk == 0x2D || vk == 0x2E) return true;
    if (vk == 0x5B || vk == 0x5C) return true;
    if (vk == 0x6F) return true;
    if (vk >= 0xA6 && vk <= 0xB3) return true;
    return false;
  }

  private static void SendMouse(uint flags, int dx, int dy, int wheelData) {
    INPUT[] arr = new INPUT[1];
    arr[0].type = INPUT_MOUSE;
    arr[0].U.mi.dx = dx;
    arr[0].U.mi.dy = dy;
    arr[0].U.mi.mouseData = unchecked((uint)wheelData);
    arr[0].U.mi.dwFlags = flags;
    SendInput(1, arr, Marshal.SizeOf(typeof(INPUT)));
  }

  private static void SendMouseButton(string btn, bool down) {
    string b = (btn ?? "left").Trim().ToLowerInvariant();
    if (b == "right") {
      SendMouse(down ? MOUSEEVENTF_RIGHTDOWN : MOUSEEVENTF_RIGHTUP, 0, 0, 0);
    } else if (b == "middle") {
      SendMouse(down ? MOUSEEVENTF_MIDDLEDOWN : MOUSEEVENTF_MIDDLEUP, 0, 0, 0);
    } else {
      SendMouse(down ? MOUSEEVENTF_LEFTDOWN : MOUSEEVENTF_LEFTUP, 0, 0, 0);
    }
  }

  private static void SendMouseClick(string btn) {
    string b = (btn ?? "left").Trim().ToLowerInvariant();
    if (b == "right") {
      SendMouse(MOUSEEVENTF_RIGHTDOWN, 0, 0, 0);
      SendMouse(MOUSEEVENTF_RIGHTUP, 0, 0, 0);
    } else if (b == "middle") {
      SendMouse(MOUSEEVENTF_MIDDLEDOWN, 0, 0, 0);
      SendMouse(MOUSEEVENTF_MIDDLEUP, 0, 0, 0);
    } else if (b == "double") {
      SendMouse(MOUSEEVENTF_LEFTDOWN, 0, 0, 0);
      SendMouse(MOUSEEVENTF_LEFTUP, 0, 0, 0);
      Thread.Sleep(45);
      SendMouse(MOUSEEVENTF_LEFTDOWN, 0, 0, 0);
      SendMouse(MOUSEEVENTF_LEFTUP, 0, 0, 0);
    } else {
      SendMouse(MOUSEEVENTF_LEFTDOWN, 0, 0, 0);
      SendMouse(MOUSEEVENTF_LEFTUP, 0, 0, 0);
    }
  }

  private static void SendVk(ushort vk, bool keyUp) {
    INPUT[] arr = new INPUT[1];
    arr[0].type = INPUT_KEYBOARD;
    arr[0].U.ki.wVk = vk;
    uint flags = keyUp ? KEYEVENTF_KEYUP : 0;
    if (IsExtendedVk(vk)) {
      flags |= KEYEVENTF_EXTENDEDKEY;
    }
    arr[0].U.ki.dwFlags = flags;
    SendInput(1, arr, Marshal.SizeOf(typeof(INPUT)));
  }

  private static void TapVk(ushort vk) {
    SendVk(vk, false);
    SendVk(vk, true);
  }

  private static void SendUnicodeText(string text) {
    if (string.IsNullOrEmpty(text)) return;
    for (int i = 0; i < text.Length; i++) {
      char c = text[i];
      if (c == '\r') continue;
      if (c == '\n') { TapVk(0x0D); continue; }
      INPUT[] arr = new INPUT[2];
      arr[0].type = INPUT_KEYBOARD;
      arr[0].U.ki.wScan = (ushort)c;
      arr[0].U.ki.dwFlags = KEYEVENTF_UNICODE;
      arr[1].type = INPUT_KEYBOARD;
      arr[1].U.ki.wScan = (ushort)c;
      arr[1].U.ki.dwFlags = KEYEVENTF_UNICODE | KEYEVENTF_KEYUP;
      SendInput(2, arr, Marshal.SizeOf(typeof(INPUT)));
    }
  }

  private static bool TryResolveKey(string token, out ushort vk) {
    vk = 0;
    if (string.IsNullOrEmpty(token)) return false;
    string t = token.Trim().ToLowerInvariant();
    if (t.Length == 0) return false;

    if (t.Length == 1) {
      char c = t[0];
      if (c >= 'a' && c <= 'z') {
        vk = (ushort)('A' + (c - 'a'));
        return true;
      }
      if (c >= '0' && c <= '9') {
        vk = (ushort)c;
        return true;
      }
      if (c == '.') {
        vk = 0xBE;
        return true;
      }
    }

    if (t.StartsWith("f") && t.Length >= 2 && t.Length <= 3) {
      int fn;
      if (int.TryParse(t.Substring(1), out fn) && fn >= 1 && fn <= 12) {
        vk = (ushort)(0x6F + fn);
        return true;
      }
    }

    if (t.StartsWith("num") && t.Length == 4) {
      char d = t[3];
      if (d >= '0' && d <= '9') {
        vk = (ushort)(0x60 + (d - '0'));
        return true;
      }
    }

    switch (t) {
      case "ctrl":
      case "strg":
      case "control":
        vk = 0x11; return true;
      case "alt":
      case "menu":
        vk = 0x12; return true;
      case "shift":
        vk = 0x10; return true;
      case "win":
      case "meta":
      case "lwin":
        vk = 0x5B; return true;
      case "rwin":
        vk = 0x5C; return true;
      case "nummul":
        vk = 0x6A; return true;
      case "numadd":
        vk = 0x6B; return true;
      case "numsub":
        vk = 0x6D; return true;
      case "numdec":
        vk = 0x6E; return true;
      case "numdiv":
        vk = 0x6F; return true;
      case "numlock":
        vk = 0x90; return true;
      case "enter":
      case "return":
        vk = 0x0D; return true;
      case "backspace":
      case "back":
        vk = 0x08; return true;
      case "tab":
        vk = 0x09; return true;
      case "esc":
      case "escape":
        vk = 0x1B; return true;
      case "space":
        vk = 0x20; return true;
      case "pageup":
      case "pgup":
        vk = 0x21; return true;
      case "pagedown":
      case "pgdn":
        vk = 0x22; return true;
      case "end":
        vk = 0x23; return true;
      case "home":
        vk = 0x24; return true;
      case "left":
        vk = 0x25; return true;
      case "up":
        vk = 0x26; return true;
      case "right":
        vk = 0x27; return true;
      case "down":
        vk = 0x28; return true;
      case "prtsc":
      case "printscreen":
        vk = 0x2C; return true;
      case "ins":
      case "insert":
        vk = 0x2D; return true;
      case "del":
      case "delete":
        vk = 0x2E; return true;
      case "plus":
        vk = 0xBB; return true;
      case "comma":
        vk = 0xBC; return true;
      case "minus":
        vk = 0xBD; return true;
      case "period":
        vk = 0xBE; return true;
      case "slash":
        vk = 0xBF; return true;
      case "browserback":
        vk = 0xA6; return true;
      case "browserforward":
        vk = 0xA7; return true;
      case "browserrefresh":
        vk = 0xA8; return true;
      case "volmute":
        vk = 0xAD; return true;
      case "voldown":
        vk = 0xAE; return true;
      case "volup":
        vk = 0xAF; return true;
      case "medianext":
        vk = 0xB0; return true;
      case "mediaprev":
        vk = 0xB1; return true;
      case "mediastop":
        vk = 0xB2; return true;
      case "mediaplay":
        vk = 0xB3; return true;
      default:
        return false;
    }
  }

  private static void HandleKeyCombo(string combo) {
    if (string.IsNullOrEmpty(combo)) return;
    string trimmed = combo.Trim();
    if (trimmed.Length == 0) return;

    string[] parts = trimmed.Split(new char[] { '+' }, StringSplitOptions.RemoveEmptyEntries);
    if (parts.Length == 0) return;

    List<ushort> vks = new List<ushort>(parts.Length);
    for (int i = 0; i < parts.Length; i++) {
      ushort vk;
      if (!TryResolveKey(parts[i], out vk)) {
        return;
      }
      vks.Add(vk);
    }

    for (int i = 0; i < vks.Count; i++) {
      SendVk(vks[i], false);
    }
    if (vks.Count > 1) {
      Thread.Sleep(15);
    }
    for (int i = vks.Count - 1; i >= 0; i--) {
      SendVk(vks[i], true);
    }
  }

  private static void FocusPid(int pid) {
    if (pid <= 0) return;
    try {
      Process p = Process.GetProcessById(pid);
      if (p != null) {
        IntPtr hWnd = p.MainWindowHandle;
        if (hWnd != IntPtr.Zero) {
          if (IsIconic(hWnd)) {
            ShowWindow(hWnd, SW_RESTORE);
          } else {
            ShowWindow(hWnd, SW_SHOW);
          }
          SetForegroundWindow(hWnd);
        }
      }
    } catch {}
  }

  public static void Run(int parentPid) {
    InitDpiAwareness();

    if (parentPid > 0) {
      Thread watcher = new Thread(delegate() {
        try {
          Process p = Process.GetProcessById(parentPid);
          p.WaitForExit();
          Environment.Exit(0);
        } catch {
          Environment.Exit(0);
        }
      });
      watcher.IsBackground = true;
      watcher.Start();
    }

    string line;
    while ((line = Console.In.ReadLine()) != null) {
      string cmd = line.Trim();
      if (cmd.Length == 0) continue;
      if (cmd == "EXIT") break;

      if (cmd.StartsWith("MOVE ")) {
        string[] p = cmd.Split(' ');
        int dx, dy;
        if (p.Length >= 3 && int.TryParse(p[1], out dx) && int.TryParse(p[2], out dy)) {
          SendMouse(MOUSEEVENTF_MOVE, dx, dy, 0);
        }
      } else if (cmd.StartsWith("CLICK ")) {
        SendMouseClick(cmd.Substring(6).Trim());
      } else if (cmd.StartsWith("MOUSEDOWN ")) {
        SendMouseButton(cmd.Substring(10).Trim(), true);
      } else if (cmd.StartsWith("MOUSEUP ")) {
        SendMouseButton(cmd.Substring(8).Trim(), false);
      } else if (cmd.StartsWith("ABSMOVE ")) {
        string[] p = cmd.Split(' ');
        int ax, ay;
        if (p.Length >= 3 && int.TryParse(p[1], out ax) && int.TryParse(p[2], out ay)) {
          SetCursorPos(ax, ay);
        }
      } else if (cmd.StartsWith("ABSDOWN ")) {
        string[] p = cmd.Split(' ');
        int ax, ay;
        if (p.Length >= 4 && int.TryParse(p[1], out ax) && int.TryParse(p[2], out ay)) {
          SetCursorPos(ax, ay);
          Thread.Sleep(10);
          SendMouseButton(p[3], true);
        }
      } else if (cmd.StartsWith("ABSUP ")) {
        string[] p = cmd.Split(' ');
        int ax, ay;
        if (p.Length >= 4 && int.TryParse(p[1], out ax) && int.TryParse(p[2], out ay)) {
          SetCursorPos(ax, ay);
          Thread.Sleep(10);
          SendMouseButton(p[3], false);
        }
      } else if (cmd.StartsWith("ABSCLICK ")) {
        string[] p = cmd.Split(' ');
        int ax, ay;
        if (p.Length >= 4 && int.TryParse(p[1], out ax) && int.TryParse(p[2], out ay)) {
          SetCursorPos(ax, ay);
          Thread.Sleep(15);
          SendMouseClick(p[3]);
        }
      } else if (cmd.StartsWith("ABSSCROLL ")) {
        string[] p = cmd.Split(' ');
        int ax, ay, delta;
        if (p.Length >= 4 && int.TryParse(p[1], out ax) && int.TryParse(p[2], out ay) && int.TryParse(p[3], out delta)) {
          SetCursorPos(ax, ay);
          Thread.Sleep(10);
          SendMouse(MOUSEEVENTF_WHEEL, 0, 0, delta);
        }
      } else if (cmd.StartsWith("SCROLL ")) {
        int delta;
        if (int.TryParse(cmd.Substring(7).Trim(), out delta)) {
          SendMouse(MOUSEEVENTF_WHEEL, 0, 0, delta);
        }
      } else if (cmd.StartsWith("HSCROLL ")) {
        int delta;
        if (int.TryParse(cmd.Substring(8).Trim(), out delta)) {
          SendMouse(MOUSEEVENTF_HWHEEL, 0, 0, delta);
        }
      } else if (cmd.StartsWith("FOCUSPID ")) {
        int pid;
        if (int.TryParse(cmd.Substring(9).Trim(), out pid)) {
          FocusPid(pid);
        }
      } else if (cmd.StartsWith("KEY ")) {
        HandleKeyCombo(cmd.Substring(4));
      } else if (cmd.StartsWith("TEXTB64 ")) {
        try {
          byte[] raw = Convert.FromBase64String(cmd.Substring(8).Trim());
          string txt = Encoding.UTF8.GetString(raw);
          SendUnicodeText(txt);
        } catch {}
      }
    }
  }
}
"@

[DeskPulseRemoteInput]::Run($ParentPid)
