param(
  [int]$ParentPid = 0
)
$ErrorActionPreference = 'SilentlyContinue'
[Console]::InputEncoding = [System.Text.Encoding]::UTF8
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

Add-Type -TypeDefinition @"
using System;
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
  private const uint KEYEVENTF_KEYUP = 0x0002;
  private const uint KEYEVENTF_UNICODE = 0x0004;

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

  private static void SendMouse(uint flags, int dx, int dy, int wheelData) {
    INPUT[] arr = new INPUT[1];
    arr[0].type = INPUT_MOUSE;
    arr[0].U.mi.dx = dx;
    arr[0].U.mi.dy = dy;
    arr[0].U.mi.mouseData = unchecked((uint)wheelData);
    arr[0].U.mi.dwFlags = flags;
    SendInput(1, arr, Marshal.SizeOf(typeof(INPUT)));
  }

  private static void SendVk(ushort vk, bool keyUp) {
    INPUT[] arr = new INPUT[1];
    arr[0].type = INPUT_KEYBOARD;
    arr[0].U.ki.wVk = vk;
    arr[0].U.ki.dwFlags = keyUp ? KEYEVENTF_KEYUP : 0;
    SendInput(1, arr, Marshal.SizeOf(typeof(INPUT)));
  }

  private static void TapVk(ushort vk) {
    SendVk(vk, false);
    SendVk(vk, true);
  }

  private static void TapCombo(ushort modVk, ushort keyVk) {
    SendVk(modVk, false);
    SendVk(keyVk, false);
    SendVk(keyVk, true);
    SendVk(modVk, true);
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

  private static void HandleKeyName(string name) {
    string k = (name ?? "").Trim().ToLowerInvariant();
    if (k == "enter" || k == "return") TapVk(0x0D);
    else if (k == "backspace" || k == "back") TapVk(0x08);
    else if (k == "tab") TapVk(0x09);
    else if (k == "esc" || k == "escape") TapVk(0x1B);
    else if (k == "space") TapVk(0x20);
    else if (k == "up") TapVk(0x26);
    else if (k == "down") TapVk(0x28);
    else if (k == "left") TapVk(0x25);
    else if (k == "right") TapVk(0x27);
    else if (k == "delete" || k == "del") TapVk(0x2E);
    else if (k == "f11") TapVk(0x7A);
    else if (k == "f5") TapVk(0x74);
    else if (k == "win") TapVk(0x5B);
    else if (k == "alt+tab") TapCombo(0x12, 0x09);
    else if (k == "alt+f4") TapCombo(0x12, 0x73);
    else if (k == "win+d") TapCombo(0x5B, 0x44);
    else if (k == "win+tab") TapCombo(0x5B, 0x09);
    else if (k == "ctrl+c") TapCombo(0x11, 0x43);
    else if (k == "ctrl+v") TapCombo(0x11, 0x56);
    else if (k == "ctrl+z") TapCombo(0x11, 0x5A);
    else if (k == "ctrl+a") TapCombo(0x11, 0x41);
    else if (k == "ctrl+w") TapCombo(0x11, 0x57);
    else if (k == "ctrl+t") TapCombo(0x11, 0x54);
  }

  public static void Run(int parentPid) {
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
      } else if (cmd == "CLICK left") {
        SendMouse(MOUSEEVENTF_LEFTDOWN, 0, 0, 0);
        SendMouse(MOUSEEVENTF_LEFTUP, 0, 0, 0);
      } else if (cmd == "CLICK right") {
        SendMouse(MOUSEEVENTF_RIGHTDOWN, 0, 0, 0);
        SendMouse(MOUSEEVENTF_RIGHTUP, 0, 0, 0);
      } else if (cmd == "CLICK middle") {
        SendMouse(MOUSEEVENTF_MIDDLEDOWN, 0, 0, 0);
        SendMouse(MOUSEEVENTF_MIDDLEUP, 0, 0, 0);
      } else if (cmd == "CLICK double") {
        SendMouse(MOUSEEVENTF_LEFTDOWN, 0, 0, 0);
        SendMouse(MOUSEEVENTF_LEFTUP, 0, 0, 0);
        Thread.Sleep(45);
        SendMouse(MOUSEEVENTF_LEFTDOWN, 0, 0, 0);
        SendMouse(MOUSEEVENTF_LEFTUP, 0, 0, 0);
      } else if (cmd.StartsWith("ABSCLICK ")) {
        string[] p = cmd.Split(' ');
        int ax, ay;
        if (p.Length >= 4 && int.TryParse(p[1], out ax) && int.TryParse(p[2], out ay)) {
          SetCursorPos(ax, ay);
          Thread.Sleep(15);
          string btn = p[3];
          if (btn == "right") {
            SendMouse(MOUSEEVENTF_RIGHTDOWN, 0, 0, 0);
            SendMouse(MOUSEEVENTF_RIGHTUP, 0, 0, 0);
          } else if (btn == "double") {
            SendMouse(MOUSEEVENTF_LEFTDOWN, 0, 0, 0); SendMouse(MOUSEEVENTF_LEFTUP, 0, 0, 0);
            Thread.Sleep(45);
            SendMouse(MOUSEEVENTF_LEFTDOWN, 0, 0, 0); SendMouse(MOUSEEVENTF_LEFTUP, 0, 0, 0);
          } else {
            SendMouse(MOUSEEVENTF_LEFTDOWN, 0, 0, 0);
            SendMouse(MOUSEEVENTF_LEFTUP, 0, 0, 0);
          }
        }
      } else if (cmd.StartsWith("SCROLL ")) {
        int delta;
        if (int.TryParse(cmd.Substring(7).Trim(), out delta)) {
          SendMouse(MOUSEEVENTF_WHEEL, 0, 0, delta);
        }
      } else if (cmd.StartsWith("KEY ")) {
        HandleKeyName(cmd.Substring(4));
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
