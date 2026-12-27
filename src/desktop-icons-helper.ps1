param(
  [Parameter(Mandatory=$true)][ValidateSet('save','restore')][string]$Mode,
  [Parameter(Mandatory=$true)][string]$FilePath
)
$ErrorActionPreference = 'Stop'

$code = @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public class LiveDesktopIcons {
  private const uint PROCESS_VM_OPERATION = 0x0008;
  private const uint PROCESS_VM_READ = 0x0010;
  private const uint PROCESS_VM_WRITE = 0x0020;
  private const uint MEM_COMMIT = 0x1000;
  private const uint MEM_RELEASE = 0x8000;
  private const uint PAGE_READWRITE = 0x04;
  private const uint LVM_GETITEMCOUNT = 0x1004;
  private const uint LVM_GETITEMPOSITION = 0x1010;
  private const uint LVM_SETITEMPOSITION32 = 0x1031;
  private const uint LVM_GETITEMTEXTW = 0x1073;
  private const uint LVM_ARRANGE = 0x1016;

  [StructLayout(LayoutKind.Sequential)]
  public struct POINT { public int X; public int Y; }

  [StructLayout(LayoutKind.Sequential)]
  public struct LVITEM64 {
    public uint mask;
    public int iItem;
    public int iSubItem;
    public uint state;
    public uint stateMask;
    public IntPtr pszText;
    public int cchTextMax;
    public int iImage;
    public IntPtr lParam;
    public int iIndent;
    public int iGroupId;
    public uint cColumns;
    public IntPtr puColumns;
    public IntPtr piColFmt;
    public int iGroup;
  }

  public class IconEntry {
    public string name;
    public int x;
    public int y;
  }

  [DllImport("user32.dll", SetLastError = true)] static extern IntPtr FindWindow(string cls, string name);
  [DllImport("user32.dll", SetLastError = true)] static extern IntPtr FindWindowEx(IntPtr p, IntPtr c, string cls, string name);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
  [DllImport("user32.dll")] static extern IntPtr SendMessage(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);
  [DllImport("user32.dll")] static extern bool InvalidateRect(IntPtr hWnd, IntPtr lpRect, bool bErase);
  [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool CloseHandle(IntPtr h);
  [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr VirtualAllocEx(IntPtr hProc, IntPtr addr, uint size, uint type, uint prot);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool VirtualFreeEx(IntPtr hProc, IntPtr addr, uint size, uint type);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool ReadProcessMemory(IntPtr hProc, IntPtr baseAddr, byte[] buf, uint size, out IntPtr read);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool WriteProcessMemory(IntPtr hProc, IntPtr baseAddr, byte[] buf, uint size, out IntPtr written);

  static IntPtr GetDesktopListView() {
    IntPtr defView = IntPtr.Zero;
    IntPtr progman = FindWindow("Progman", null);
    if (progman != IntPtr.Zero) defView = FindWindowEx(progman, IntPtr.Zero, "SHELLDLL_DefView", null);
    if (defView == IntPtr.Zero) {
      IntPtr w = IntPtr.Zero;
      while ((w = FindWindowEx(IntPtr.Zero, w, "WorkerW", null)) != IntPtr.Zero) {
        defView = FindWindowEx(w, IntPtr.Zero, "SHELLDLL_DefView", null);
        if (defView != IntPtr.Zero) break;
      }
    }
    return defView != IntPtr.Zero ? FindWindowEx(defView, IntPtr.Zero, "SysListView32", null) : IntPtr.Zero;
  }

  static string ReadItemName(IntPtr lv, IntPtr hProc, IntPtr remoteLvItem, IntPtr remoteText, int index) {
    LVITEM64 lvi = new LVITEM64();
    lvi.mask = 0x0001; // LVIF_TEXT
    lvi.iItem = index;
    lvi.iSubItem = 0;
    lvi.pszText = remoteText;
    lvi.cchTextMax = 260;

    int lviSize = Marshal.SizeOf(typeof(LVITEM64));
    byte[] lviBytes = new byte[lviSize];
    IntPtr unmanaged = Marshal.AllocHGlobal(lviSize);
    try {
      Marshal.StructureToPtr(lvi, unmanaged, false);
      Marshal.Copy(unmanaged, lviBytes, 0, lviSize);
    } finally {
      Marshal.FreeHGlobal(unmanaged);
    }

    IntPtr written;
    WriteProcessMemory(hProc, remoteLvItem, lviBytes, (uint)lviSize, out written);
    int charCount = SendMessage(lv, LVM_GETITEMTEXTW, new IntPtr(index), remoteLvItem).ToInt32();
    if (charCount <= 0) return "";

    byte[] textBuf = new byte[charCount * 2];
    IntPtr read;
    ReadProcessMemory(hProc, remoteText, textBuf, (uint)textBuf.Length, out read);
    return Encoding.Unicode.GetString(textBuf).TrimEnd('\0');
  }

  public static List<IconEntry> Capture() {
    var result = new List<IconEntry>();
    IntPtr lv = GetDesktopListView();
    if (lv == IntPtr.Zero) return result;

    uint pid;
    GetWindowThreadProcessId(lv, out pid);
    IntPtr hProc = OpenProcess(PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_VM_WRITE, false, pid);
    if (hProc == IntPtr.Zero) return result;

    IntPtr remotePoint = VirtualAllocEx(hProc, IntPtr.Zero, 16, MEM_COMMIT, PAGE_READWRITE);
    IntPtr remoteLvItem = VirtualAllocEx(hProc, IntPtr.Zero, 256, MEM_COMMIT, PAGE_READWRITE);
    IntPtr remoteText = VirtualAllocEx(hProc, IntPtr.Zero, 1024, MEM_COMMIT, PAGE_READWRITE);

    try {
      int count = SendMessage(lv, LVM_GETITEMCOUNT, IntPtr.Zero, IntPtr.Zero).ToInt32();
      byte[] ptBuf = new byte[8];
      IntPtr read;
      for (int i = 0; i < count; i++) {
        string name = ReadItemName(lv, hProc, remoteLvItem, remoteText, i);
        if (string.IsNullOrEmpty(name)) continue;
        SendMessage(lv, LVM_GETITEMPOSITION, new IntPtr(i), remotePoint);
        ReadProcessMemory(hProc, remotePoint, ptBuf, 8, out read);
        int x = BitConverter.ToInt32(ptBuf, 0);
        int y = BitConverter.ToInt32(ptBuf, 4);
        result.Add(new IconEntry { name = name, x = x, y = y });
      }
    } finally {
      if (remotePoint != IntPtr.Zero) VirtualFreeEx(hProc, remotePoint, 0, MEM_RELEASE);
      if (remoteLvItem != IntPtr.Zero) VirtualFreeEx(hProc, remoteLvItem, 0, MEM_RELEASE);
      if (remoteText != IntPtr.Zero) VirtualFreeEx(hProc, remoteText, 0, MEM_RELEASE);
      CloseHandle(hProc);
    }
    return result;
  }

  public static int Restore(Dictionary<string, POINT> map) {
    int moved = 0;
    IntPtr lv = GetDesktopListView();
    if (lv == IntPtr.Zero) return 0;

    uint pid;
    GetWindowThreadProcessId(lv, out pid);
    IntPtr hProc = OpenProcess(PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_VM_WRITE, false, pid);
    if (hProc == IntPtr.Zero) return 0;

    IntPtr remotePoint = VirtualAllocEx(hProc, IntPtr.Zero, 16, MEM_COMMIT, PAGE_READWRITE);
    IntPtr remoteLvItem = VirtualAllocEx(hProc, IntPtr.Zero, 256, MEM_COMMIT, PAGE_READWRITE);
    IntPtr remoteText = VirtualAllocEx(hProc, IntPtr.Zero, 1024, MEM_COMMIT, PAGE_READWRITE);

    try {
      int count = SendMessage(lv, LVM_GETITEMCOUNT, IntPtr.Zero, IntPtr.Zero).ToInt32();
      byte[] ptBuf = new byte[8];
      IntPtr written;
      for (int i = 0; i < count; i++) {
        string name = ReadItemName(lv, hProc, remoteLvItem, remoteText, i);
        POINT pt;
        if (!string.IsNullOrEmpty(name) && map.TryGetValue(name, out pt)) {
          Buffer.BlockCopy(BitConverter.GetBytes(pt.X), 0, ptBuf, 0, 4);
          Buffer.BlockCopy(BitConverter.GetBytes(pt.Y), 0, ptBuf, 4, 4);
          WriteProcessMemory(hProc, remotePoint, ptBuf, 8, out written);
          SendMessage(lv, LVM_SETITEMPOSITION32, new IntPtr(i), remotePoint);
          moved++;
        }
      }
      InvalidateRect(lv, IntPtr.Zero, true);
    } finally {
      if (remotePoint != IntPtr.Zero) VirtualFreeEx(hProc, remotePoint, 0, MEM_RELEASE);
      if (remoteLvItem != IntPtr.Zero) VirtualFreeEx(hProc, remoteLvItem, 0, MEM_RELEASE);
      if (remoteText != IntPtr.Zero) VirtualFreeEx(hProc, remoteText, 0, MEM_RELEASE);
      CloseHandle(hProc);
    }
    return moved;
  }
}
"@

Add-Type -TypeDefinition $code

    if ($Mode -eq 'save') {
  $dir = Split-Path -Parent $FilePath
  if ($dir -and -not (Test-Path $dir)) { New-Item -ItemType Directory -Path $dir -Force | Out-Null }
  $items = [LiveDesktopIcons]::Capture()
  if ($items.Count -eq 0 -and (Test-Path $FilePath)) {
    Write-Output "SKIPPED_EMPTY"
    exit 0
  }
  ConvertTo-Json -InputObject @($items) -Compress | Set-Content -Path $FilePath -Encoding UTF8
  Write-Output "SAVED:$($items.Count)"
} else {
  if (-not (Test-Path $FilePath)) { Write-Output "MISSING"; exit 0 }
  $raw = Get-Content -Path $FilePath -Raw -Encoding UTF8
  if ([string]::IsNullOrWhiteSpace($raw)) { Write-Output "RESTORED:0"; exit 0 }
  $parsed = $raw | ConvertFrom-Json
  $dict = New-Object 'System.Collections.Generic.Dictionary[string,LiveDesktopIcons+POINT]' ([System.StringComparer]::OrdinalIgnoreCase)
  foreach ($item in @($parsed)) {
    if ($item.name -and -not $dict.ContainsKey($item.name)) {
      $pt = New-Object LiveDesktopIcons+POINT
      $pt.X = [int]$item.x
      $pt.Y = [int]$item.y
      $dict.Add([string]$item.name, $pt)
    }
  }
  $moved = [LiveDesktopIcons]::Restore($dict)
  Write-Output "RESTORED:$moved"
}
