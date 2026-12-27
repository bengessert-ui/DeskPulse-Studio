param(
  [int]$SelfPid = 0
)
$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes

Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public class TrayNativeHelper {
  public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

  [StructLayout(LayoutKind.Sequential)]
  public struct UNICODE_STRING {
    public ushort Length;
    public ushort MaximumLength;
    public IntPtr Buffer;
  }

  [StructLayout(LayoutKind.Sequential)]
  public struct SYSTEM_PROCESS_ID_INFORMATION {
    public IntPtr ProcessId;
    public UNICODE_STRING ImageName;
  }

  [DllImport("kernel32.dll", SetLastError = true)]
  public static extern IntPtr OpenProcess(uint dwDesiredAccess, bool bInheritHandle, int dwProcessId);

  [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
  public static extern bool QueryFullProcessImageName(IntPtr hProcess, int dwFlags, StringBuilder lpExeName, ref int lpdwSize);

  [DllImport("kernel32.dll", SetLastError = true)]
  public static extern bool CloseHandle(IntPtr hObject);

  [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
  public static extern uint QueryDosDevice(string lpDeviceName, StringBuilder lpTargetPath, uint ucchMax);

  [DllImport("ntdll.dll")]
  public static extern int NtQuerySystemInformation(int SystemInformationClass, ref SYSTEM_PROCESS_ID_INFORMATION SystemInformation, int SystemInformationLength, out int ReturnLength);

  [DllImport("shell32.dll")]
  public static extern int SHGetKnownFolderPath(ref Guid rfid, uint dwFlags, IntPtr hToken, out IntPtr ppszPath);

  [DllImport("ole32.dll")]
  public static extern void CoTaskMemFree(IntPtr pv);

  [DllImport("user32.dll")]
  public static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);

  [DllImport("user32.dll")]
  public static extern bool EnumChildWindows(IntPtr hWndParent, EnumWindowsProc lpEnumFunc, IntPtr lParam);

  [DllImport("user32.dll", CharSet = CharSet.Unicode)]
  public static extern IntPtr FindWindow(string lpClassName, string lpWindowName);

  [DllImport("user32.dll", CharSet = CharSet.Unicode)]
  public static extern IntPtr FindWindowEx(IntPtr hwndParent, IntPtr hwndChildAfter, string lpszClass, string lpszWindow);

  [DllImport("user32.dll")]
  public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);

  [DllImport("user32.dll")]
  public static extern bool IsWindowVisible(IntPtr hWnd);

  [DllImport("user32.dll", CharSet = CharSet.Unicode)]
  public static extern int GetClassName(IntPtr hWnd, StringBuilder lpClassName, int nMaxCount);

  [DllImport("user32.dll", CharSet = CharSet.Unicode)]
  public static extern int GetWindowText(IntPtr hWnd, StringBuilder lpString, int nMaxCount);

  [DllImport("user32.dll")]
  public static extern int GetWindowLong(IntPtr hWnd, int nIndex);

  private static Dictionary<string, string> _deviceMap;

  private static Dictionary<string, string> GetDeviceMap() {
    if (_deviceMap != null) return _deviceMap;
    _deviceMap = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
    for (char c = 'A'; c <= 'Z'; c++) {
      string drv = c + ":";
      StringBuilder sb = new StringBuilder(512);
      if (QueryDosDevice(drv, sb, (uint)sb.Capacity) > 0) {
        string dev = sb.ToString();
        if (!string.IsNullOrEmpty(dev) && !_deviceMap.ContainsKey(dev)) {
          _deviceMap[dev] = drv;
        }
      }
    }
    return _deviceMap;
  }

  public static string NtPathToDos(string ntPath) {
    if (string.IsNullOrEmpty(ntPath)) return "";
    Dictionary<string, string> map = GetDeviceMap();
    foreach (KeyValuePair<string, string> kv in map) {
      if (ntPath.StartsWith(kv.Key + "\\", StringComparison.OrdinalIgnoreCase)) {
        return kv.Value + ntPath.Substring(kv.Key.Length);
      }
    }
    return ntPath;
  }

  public static string GetPath(int pid) {
    IntPtr h = OpenProcess(0x1000, false, pid);
    if (h != IntPtr.Zero) {
      try {
        StringBuilder sb = new StringBuilder(1024);
        int sz = sb.Capacity;
        if (QueryFullProcessImageName(h, 0, sb, ref sz)) return sb.ToString();
      } finally {
        CloseHandle(h);
      }
    }
    // Zero-admin fallback for elevated/SYSTEM processes (e.g. NVDisplay.Container, RTSS, MonectServer)
    IntPtr buf = IntPtr.Zero;
    try {
      int bufBytes = 1024;
      buf = Marshal.AllocHGlobal(bufBytes);
      SYSTEM_PROCESS_ID_INFORMATION info = new SYSTEM_PROCESS_ID_INFORMATION();
      info.ProcessId = new IntPtr(pid);
      info.ImageName.Length = 0;
      info.ImageName.MaximumLength = (ushort)bufBytes;
      info.ImageName.Buffer = buf;
      int retLen = 0;
      int st = NtQuerySystemInformation(88, ref info, Marshal.SizeOf(info), out retLen);
      if (st == 0 && info.ImageName.Length > 0 && info.ImageName.Buffer != IntPtr.Zero) {
        string raw = Marshal.PtrToStringUni(info.ImageName.Buffer, info.ImageName.Length / 2);
        return NtPathToDos(raw);
      }
    } catch {} finally {
      if (buf != IntPtr.Zero) Marshal.FreeHGlobal(buf);
    }
    return "";
  }

  public static string ExpandKnownFolder(string raw) {
    if (string.IsNullOrWhiteSpace(raw)) return "";
    string p = raw.Trim();
    if (p.StartsWith("{") && p.Length > 38 && p[37] == '}') {
      string guidStr = p.Substring(0, 38);
      Guid g;
      if (Guid.TryParse(guidStr, out g)) {
        IntPtr ptr = IntPtr.Zero;
        try {
          if (SHGetKnownFolderPath(ref g, 0, IntPtr.Zero, out ptr) == 0 && ptr != IntPtr.Zero) {
            string baseDir = Marshal.PtrToStringUni(ptr);
            string rest = p.Substring(38).TrimStart('\\');
            return string.IsNullOrEmpty(rest) ? baseDir : System.IO.Path.Combine(baseDir, rest);
          }
        } catch {} finally {
          if (ptr != IntPtr.Zero) CoTaskMemFree(ptr);
        }
      }
    }
    return p;
  }

  public class BridgeInfo {
    public long hwnd;
    public string zone;
  }

  public static List<BridgeInfo> FindTrayBridges() {
    List<BridgeInfo> res = new List<BridgeInfo>();
    string[] parents = new string[] {
      "TopLevelWindowForOverflowXamlIsland",
      "Shell_TrayWnd",
      "Shell_SecondaryTrayWnd"
    };
    foreach (string cls in parents) {
      string zone = (cls == "TopLevelWindowForOverflowXamlIsland") ? "overflow" : "promoted";
      IntPtr p = IntPtr.Zero;
      while ((p = FindWindowEx(IntPtr.Zero, p, cls, null)) != IntPtr.Zero) {
        EnumChildWindows(p, delegate(IntPtr ch, IntPtr lp) {
          StringBuilder sb = new StringBuilder(128);
          GetClassName(ch, sb, sb.Capacity);
          if (sb.ToString() == "Windows.UI.Composition.DesktopWindowContentBridge") {
            res.Add(new BridgeInfo { hwnd = ch.ToInt64(), zone = zone });
          }
          return true;
        }, IntPtr.Zero);
      }
    }
    return res;
  }

  public class PidWinMeta {
    public long visibleHwnd;
    public long hiddenHwnd;
    public bool hasTrayWindow;
  }

  private static bool IsDummyClass(string cls) {
    if (string.IsNullOrEmpty(cls)) return true;
    if (cls == "IME" || cls == "MSCTFIME UI" || cls == "GDI+ Hook Window Class" ||
        cls == "OleDdeWndClass" || cls == "Base_PowerMessageWindow" || cls == "tooltips_class32" ||
        cls == "Electron_NotifyIconHostWindow" || cls == "TrayiconMessageWindow" ||
        cls == "Chrome_StatusTrayWindow" || cls == "SecHealth Window Class" ||
        cls.StartsWith("crashpad_") || cls.StartsWith("H.NotifyIcon")) {
      return true;
    }
    return false;
  }

  private static bool IsTrayHostClass(string cls, string title) {
    if (string.IsNullOrEmpty(cls)) return false;
    if (cls == "Electron_NotifyIconHostWindow" || cls == "TrayiconMessageWindow" ||
        cls == "Chrome_StatusTrayWindow" || cls == "SecHealth Window Class" ||
        cls.StartsWith("H.NotifyIcon") || cls.StartsWith("VBCABLE") ||
        cls.StartsWith("CDownloadTracker") || cls.IndexOf("SysTray", StringComparison.OrdinalIgnoreCase) >= 0 ||
        cls.IndexOf("NotifyIcon", StringComparison.OrdinalIgnoreCase) >= 0) {
      return true;
    }
    if (!string.IsNullOrEmpty(title) && (
      title.IndexOf("SysTray", StringComparison.OrdinalIgnoreCase) >= 0 ||
      title.IndexOf("Browser Assistant", StringComparison.OrdinalIgnoreCase) >= 0)) {
      return true;
    }
    return false;
  }

  public static Dictionary<int, PidWinMeta> ScanWindows() {
    Dictionary<int, PidWinMeta> map = new Dictionary<int, PidWinMeta>();
    EnumWindows(delegate(IntPtr hWnd, IntPtr lp) {
      uint pid = 0;
      GetWindowThreadProcessId(hWnd, out pid);
      if (pid == 0) return true;
      int ipid = (int)pid;

      StringBuilder csb = new StringBuilder(128);
      GetClassName(hWnd, csb, csb.Capacity);
      string cls = csb.ToString();

      StringBuilder tsb = new StringBuilder(256);
      GetWindowText(hWnd, tsb, tsb.Capacity);
      string title = tsb.ToString().Trim();

      PidWinMeta meta;
      if (!map.TryGetValue(ipid, out meta)) {
        meta = new PidWinMeta();
        map[ipid] = meta;
      }

      if (IsTrayHostClass(cls, title)) {
        meta.hasTrayWindow = true;
      }

      if (IsDummyClass(cls)) return true;
      int exStyle = GetWindowLong(hWnd, -20);
      bool isTool = (exStyle & 0x00000080) != 0;
      bool isNoAct = (exStyle & 0x08000000) != 0;
      bool isAppWin = (exStyle & 0x00040000) != 0;
      if (isTool && !isAppWin) return true;
      if (isNoAct && !isAppWin) return true;

      bool vis = IsWindowVisible(hWnd);
      if (vis && !string.IsNullOrEmpty(title)) {
        if (meta.visibleHwnd == 0) meta.visibleHwnd = hWnd.ToInt64();
      } else if (!vis && !string.IsNullOrEmpty(title)) {
        int style = GetWindowLong(hWnd, -16);
        bool hasCaption = (style & 0x00C00000) == 0x00C00000;
        if (hasCaption || cls.StartsWith("JUCE_") || cls.StartsWith("WinUIDesktop") || cls.IndexOf("MainWindow", StringComparison.OrdinalIgnoreCase) >= 0 || cls == "TaskManagerWindow") {
          if (meta.hiddenHwnd == 0) meta.hiddenHwnd = hWnd.ToInt64();
        }
      }
      return true;
    }, IntPtr.Zero);
    return map;
  }
}
"@

function Get-AppxDisplayAndAumid {
  param([string]$ExePath)
  if (-not $ExePath -or $ExePath -notmatch '(?i)\\WindowsApps\\([^\\]+)\\') { return $null }
  $pkgFull = $Matches[1]
  $parts = $pkgFull -split '_'
  $pkgFamily = if ($parts.Length -ge 2) { $parts[0] + '_' + $parts[$parts.Length - 1] } else { '' }
  $dir = [System.IO.Path]::GetDirectoryName($ExePath)
  $manifestPath = $null
  for ($i = 0; $i -lt 4 -and $dir; $i++) {
    $cand = Join-Path $dir 'AppxManifest.xml'
    if ([System.IO.File]::Exists($cand)) { $manifestPath = $cand; break }
    $dir = [System.IO.Path]::GetDirectoryName($dir)
  }
  $displayName = ''
  $appId = 'App'
  if ($manifestPath) {
    try {
      [xml]$xml = Get-Content -Path $manifestPath -Raw -Encoding UTF8
      $apps = $xml.Package.Applications.Application
      $chosen = $null
      if ($apps) {
        $rel = $ExePath.Substring($dir.Length).TrimStart('\')
        foreach ($a in @($apps)) {
          if ($a.Executable -and $a.Executable.Replace('/', '\').Equals($rel, [System.StringComparison]::OrdinalIgnoreCase)) {
            $chosen = $a; break
          }
        }
        if (-not $chosen) { $chosen = @($apps)[0] }
        if ($chosen) {
          if ($chosen.Id) { $appId = [string]$chosen.Id }
          $ve = $chosen.VisualElements
          if ($ve -and $ve.DisplayName -and $ve.DisplayName -notlike 'ms-resource:*') {
            $displayName = ([string]$ve.DisplayName).Trim()
          }
        }
      }
      if (-not $displayName -and $xml.Package.Properties.DisplayName -and $xml.Package.Properties.DisplayName -notlike 'ms-resource:*') {
        $displayName = ([string]$xml.Package.Properties.DisplayName).Trim()
      }
    } catch {}
  }
  return @{
    displayName = $displayName
    aumid       = if ($pkgFamily) { "$pkgFamily!$appId" } else { '' }
    pkgPrefix   = $parts[0].ToLowerInvariant()
  }
}

function Clean-TrayDisplayName {
  param([string]$Raw)
  if ([string]::IsNullOrWhiteSpace($Raw)) { return '' }
  $line = (($Raw -split "[\r\n]")[0]).Trim()
  $line = $line -replace '\s+-\s+(Keine Ma.+|No actions.+|keine Verbindung.+)$', ''
  $line = $line -replace '\s+CPU:\s*\d+%.*$', ''
  $line = $line -replace '\s+is (connected|ready|working).*$', ''
  $line = $line -replace '\s+–\s+synchronisiert$', ''
  return $line.Trim()
}

# 1. Scan all running processes (including elevated via NtQuerySystemInformation) & windows
$winMap = [TrayNativeHelper]::ScanWindows()
$runningByPath = @{}
$runningByBase = @{}
$runningByPkgPrefix = @{}
$allProcs = Get-Process -ErrorAction SilentlyContinue

foreach ($proc in $allProcs) {
  $exe = ''
  try { $exe = $proc.Path } catch {}
  if (-not $exe) { $exe = [TrayNativeHelper]::GetPath($proc.Id) }
  if (-not $exe) { continue }

  $key = $exe.ToLowerInvariant()
  $base = [System.IO.Path]::GetFileName($exe).ToLowerInvariant()
  $wm = if ($winMap.ContainsKey($proc.Id)) { $winMap[$proc.Id] } else { $null }
  $visHwnd = if ($wm -and $wm.visibleHwnd -gt 0) { $wm.visibleHwnd } else { 0 }
  $hidHwnd = if ($wm -and $wm.hiddenHwnd -gt 0) { $wm.hiddenHwnd } else { 0 }
  $hasTray = if ($wm) { [bool]$wm.hasTrayWindow } else { $false }

  if (-not $runningByPath.ContainsKey($key)) {
    $runningByPath[$key] = @{
      pid           = $proc.Id
      allPids       = (New-Object System.Collections.Generic.List[int])
      hwnd          = $visHwnd
      hiddenHwnd    = $hidHwnd
      hasTrayWindow = $hasTray
      path          = $exe
      pname         = $proc.ProcessName
    }
  }
  $entry = $runningByPath[$key]
  $entry.allPids.Add($proc.Id)
  if ($visHwnd -gt 0 -and $entry.hwnd -eq 0) {
    $entry.hwnd = $visHwnd
    $entry.pid = $proc.Id
  } elseif ($hidHwnd -gt 0 -and $entry.hiddenHwnd -eq 0) {
    $entry.hiddenHwnd = $hidHwnd
    if ($entry.hwnd -eq 0) { $entry.pid = $proc.Id }
  }
  if ($hasTray) { $entry.hasTrayWindow = $true }

  if (-not $runningByBase.ContainsKey($base)) { $runningByBase[$base] = $entry }
  if ($exe -match '(?i)\\WindowsApps\\([^_\\]+)_') {
    $pfx = $Matches[1].ToLowerInvariant()
    if (-not $runningByPkgPrefix.ContainsKey($pfx)) { $runningByPkgPrefix[$pfx] = $entry }
  }
}

# 2. Load NotifyIconSettings registry entries (with IconSnapshot PNG base64)
$regEntries = New-Object System.Collections.Generic.List[object]
Get-ChildItem "HKCU:\Control Panel\NotifyIconSettings" -ErrorAction SilentlyContinue | ForEach-Object {
  $prop = Get-ItemProperty $_.PSPath -ErrorAction SilentlyContinue
  if (-not $prop -or -not $prop.ExecutablePath) { return }
  $exe = [TrayNativeHelper]::ExpandKnownFolder([string]$prop.ExecutablePath)
  if (-not $exe) { return }
  $snapB64 = ''
  if ($prop.IconSnapshot -and $prop.IconSnapshot -is [byte[]] -and $prop.IconSnapshot.Length -gt 24) {
    $snapB64 = 'data:image/png;base64,' + [Convert]::ToBase64String($prop.IconSnapshot)
  }
  $regEntries.Add([pscustomobject]@{
    regKey     = $_.PSChildName
    exe        = $exe
    exeLower   = $exe.ToLowerInvariant()
    baseLower  = [System.IO.Path]::GetFileName($exe).ToLowerInvariant()
    tooltip    = if ($prop.InitialTooltip) { ([string]$prop.InitialTooltip).Trim() } else { '' }
    publisher  = if ($prop.Publisher) { ([string]$prop.Publisher).Trim() } else { '' }
    iconGuid   = if ($prop.IconGuid) { ([string]$prop.IconGuid).Trim().ToUpperInvariant() } else { '' }
    uid        = if ($null -ne $prop.UID) { [string]$prop.UID } else { '' }
    isPromoted = ($prop.IsPromoted -eq 1)
    snapshot   = $snapB64
  })
}

# 3. Query Live Windows 11 UIA NotifyItemIcon entries across DesktopWindowContentBridge windows
$uiaItems = New-Object System.Collections.Generic.List[object]
try {
  $bridges = [TrayNativeHelper]::FindTrayBridges()
  $cond = New-Object System.Windows.Automation.PropertyCondition(
    [System.Windows.Automation.AutomationElement]::AutomationIdProperty,
    "NotifyItemIcon"
  )
  foreach ($b in $bridges) {
    try {
      $el = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]$b.hwnd)
      if ($null -eq $el) { continue }
      $found = $el.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)
      foreach ($item in $found) {
        $n = ''
        try { $n = ([string]$item.Current.Name).Trim() } catch {}
        if (-not $n) { continue }
        $uiaItems.Add([pscustomobject]@{
          uiaName    = $n
          cleanName  = Clean-TrayDisplayName $n
          bridgeHwnd = $b.hwnd
          zone       = $b.zone
        })
      }
    } catch {}
  }
} catch {}

function Find-ProcForReg {
  param($Reg)
  if ($runningByPath.ContainsKey($Reg.exeLower)) { return $runningByPath[$Reg.exeLower] }
  if ($Reg.exe -match '(?i)\\WindowsApps\\([^_\\]+)_') {
    $pfx = $Matches[1].ToLowerInvariant()
    if ($runningByPkgPrefix.ContainsKey($pfx)) { return $runningByPkgPrefix[$pfx] }
  }
  if ($runningByBase.ContainsKey($Reg.baseLower)) { return $runningByBase[$Reg.baseLower] }
  # Known companion binaries
  if ($Reg.baseLower -eq 'onedrive.exe' -and $runningByBase.ContainsKey('onedrive.sync.service.exe')) {
    return $runningByBase['onedrive.sync.service.exe']
  }
  if ($Reg.baseLower -eq 'pcremotereceiver.exe' -and $runningByBase.ContainsKey('monectserver.exe')) {
    return $runningByBase['monectserver.exe']
  }
  if ($Reg.baseLower -eq 'voicemeeterpro.exe' -and $runningByBase.ContainsKey('voicemeeterpro_x64.exe')) {
    return $runningByBase['voicemeeterpro_x64.exe']
  }
  if ($Reg.baseLower -eq 'nvdisplay.container.exe' -and $runningByBase.ContainsKey('nvcontainer.exe')) {
    return $runningByBase['nvcontainer.exe']
  }
  return $null
}

$results = New-Object System.Collections.Generic.List[object]
$usedKeys = @{}
$usedProcPaths = @{}

function Add-TrayResult {
  param($Name, $Tooltip, $Path, $Aumid, $PidVal, $AllPids, $Hwnd, $HiddenHwnd, $Snapshot, $BridgeHwnd, $UiaName, $IsSystem, $Zone, $SystemKind, $DedupKey)
  if (-not $DedupKey) { $DedupKey = ($Path + '|' + $Name).ToLowerInvariant() }
  if ($usedKeys.ContainsKey($DedupKey)) { return }
  $usedKeys[$DedupKey] = $true
  if ($Path -and -not $IsSystem) { $usedProcPaths[$Path.ToLowerInvariant()] = $true }
  $results.Add([pscustomobject]@{
    id            = $DedupKey
    name          = $Name
    tooltip       = if ($Tooltip) { $Tooltip } else { $Name }
    path          = if ($Path) { $Path } else { '' }
    aumid         = if ($Aumid) { $Aumid } else { '' }
    pid           = [int]$PidVal
    allPids       = @($AllPids)
    hwnd          = [int64]$Hwnd
    hiddenHwnd    = [int64]$HiddenHwnd
    iconSnapshot  = if ($Snapshot) { $Snapshot } else { '' }
    uiaBridgeHwnd = [int64]$BridgeHwnd
    uiaName       = if ($UiaName) { $UiaName } else { '' }
    isSystem      = [bool]$IsSystem
    systemKind    = if ($SystemKind) { $SystemKind } else { '' }
    zone          = if ($Zone) { $Zone } else { 'overflow' }
  })
}

# Step A: Process every live UIA NotifyItemIcon (100% genuinely active in Windows 11 right now!)
foreach ($u in $uiaItems) {
  $ul = $u.uiaName.ToLowerInvariant()
  $cl = $u.cleanName.ToLowerInvariant()

  # Virtual Explorer shell icons: Bluetooth & Safely Remove Hardware
  if ($ul -match 'bluetooth') {
    $btReg = $regEntries | Where-Object { $_.baseLower -eq 'explorer.exe' -and $_.iconGuid -eq '{7820AE78-23E3-4229-82C1-E41CB67D5B9C}' -and $_.snapshot } | Select-Object -First 1
    $snap = if ($btReg) { $btReg.snapshot } else { '' }
    Add-TrayResult -Name 'Bluetooth-Geräte' -Tooltip $u.uiaName -Path '' -Aumid '' -PidVal 0 -AllPids @() -Hwnd 0 -HiddenHwnd 0 -Snapshot $snap -BridgeHwnd $u.bridgeHwnd -UiaName $u.uiaName -IsSystem $true -Zone $u.zone -SystemKind 'bluetooth' -DedupKey 'sys:bluetooth'
    continue
  }
  if ($ul -match 'hardware sicher entfernen|safely remove|medium auswerfen') {
    $usbReg = $regEntries | Where-Object { $_.baseLower -eq 'explorer.exe' -and $_.uid -eq '0' -and $_.snapshot } | Select-Object -First 1
    $snap = if ($usbReg) { $usbReg.snapshot } else { '' }
    Add-TrayResult -Name 'Hardware auswerfen' -Tooltip $u.uiaName -Path '' -Aumid '' -PidVal 0 -AllPids @() -Hwnd 0 -HiddenHwnd 0 -Snapshot $snap -BridgeHwnd $u.bridgeHwnd -UiaName $u.uiaName -IsSystem $true -Zone $u.zone -SystemKind 'usb-eject' -DedupKey 'sys:usb-eject'
    continue
  }

  # Match UIA item to a running process + NotifyIconSettings entry
  $matchedReg = $null
  $matchedProc = $null
  $bestScore = 0

  foreach ($r in $regEntries) {
    if ($r.baseLower -eq 'explorer.exe') { continue }
    $p = Find-ProcForReg $r
    if (-not $p) { continue }

    $score = 0
    $tipL = $r.tooltip.ToLowerInvariant()
    $baseNoExt = [System.IO.Path]::GetFileNameWithoutExtension($p.path).ToLowerInvariant()
    $appx = Get-AppxDisplayAndAumid $p.path
    $appxNameL = if ($appx -and $appx.displayName) { $appx.displayName.ToLowerInvariant() } else { '' }

    if ($tipL -and ($ul -eq $tipL -or $cl -eq $tipL)) { $score = 100 }
    elseif ($appxNameL -and ($cl -eq $appxNameL -or $ul.StartsWith($appxNameL))) { $score = 95 }
    elseif ($tipL -and $tipL.Length -ge 4 -and ($ul.Contains($tipL) -or $tipL.Contains($cl))) { $score = 85 }
    elseif ($baseNoExt -eq 'securityhealthsystray' -and $ul -match 'windows-sicherheit|windows security') { $score = 95 }
    elseif (($baseNoExt -eq 'nvcontainer' -or $baseNoExt -eq 'nvdisplay.container') -and $ul -match 'nvidia') { $score = 95 }
    elseif ($baseNoExt -eq 'jucheck' -and $ul -match 'java') { $score = 95 }
    elseif ($baseNoExt -eq 'taskmgr' -and $ul -match 'task-manager|task manager') { $score = 95 }
    elseif ($baseNoExt -eq 'browser_assistant' -and $ul -match 'opera') { $score = 90 }
    elseif ($baseNoExt -eq 'voicemeeterpro_x64' -and $ul -match 'voicemeeter') { $score = 95 }
    elseif ($baseNoExt -eq 'deskpulse studio' -and $ul -match 'deskpulse') { $score = 95 }
    elseif ($baseNoExt -eq 'streampulse studio' -and $ul -match 'streampulse') { $score = 95 }
    elseif ($baseNoExt.Length -ge 4 -and ($cl.Contains($baseNoExt) -or $baseNoExt.Contains($cl))) { $score = 75 }

    if ($score -gt $bestScore -or ($score -eq $bestScore -and $score -gt 0 -and $r.snapshot -and (-not $matchedReg -or -not $matchedReg.snapshot))) {
      $bestScore = $score
      $matchedReg = $r
      $matchedProc = $p
    }
  }

  if ($matchedProc) {
    $baseL = [System.IO.Path]::GetFileName($matchedProc.path).ToLowerInvariant()
    $appx = Get-AppxDisplayAndAumid $matchedProc.path
    $aumid = if ($appx) { $appx.aumid } else { '' }
    $disp = $u.cleanName
    if ($baseL -eq 'securityhealthsystray.exe') { $disp = 'Windows-Sicherheit' }
    elseif ($baseL -eq 'nvcontainer.exe' -or $baseL -eq 'nvdisplay.container.exe') { $disp = 'NVIDIA' }
    elseif ($baseL -eq 'jucheck.exe') { $disp = 'Java Update' }
    elseif ($baseL -eq 'browser_assistant.exe') { $disp = 'Opera GX' }
    elseif ($baseL -eq 'taskmgr.exe') { $disp = 'Task-Manager' }
    elseif ($baseL -eq 'deskpulse studio.exe') { $disp = 'DeskPulse Studio' }
    elseif ($baseL -eq 'streampulse studio.exe') { $disp = 'StreamPulse Studio' }
    elseif ($appx -and $appx.displayName) { $disp = $appx.displayName }

    $snap = if ($matchedReg) { $matchedReg.snapshot } else { '' }
    $isSelf = ($SelfPid -gt 0 -and $matchedProc.allPids.Contains($SelfPid)) -or ($baseL -eq 'deskpulse studio.exe')
    $sysKind = if ($isSelf) { 'deskpulse' } elseif ($baseL -eq 'securityhealthsystray.exe') { 'security' } elseif ($baseL -eq 'nvcontainer.exe' -or $baseL -eq 'nvdisplay.container.exe') { 'nvidia' } elseif ($baseL -eq 'browser_assistant.exe') { 'opera' } elseif ($baseL -eq 'taskmgr.exe') { 'taskmgr' } else { '' }
    $dedup = if ($sysKind -eq 'nvidia') { 'sys:nvidia' } elseif ($isSelf) { 'sys:deskpulse' } else { 'proc:' + $matchedProc.path.ToLowerInvariant() }

    Add-TrayResult -Name $disp -Tooltip $u.uiaName -Path $matchedProc.path -Aumid $aumid -PidVal $matchedProc.pid -AllPids $matchedProc.allPids -Hwnd $matchedProc.hwnd -HiddenHwnd $matchedProc.hiddenHwnd -Snapshot $snap -BridgeHwnd $u.bridgeHwnd -UiaName $u.uiaName -IsSystem $false -Zone $u.zone -SystemKind $sysKind -DedupKey $dedup
  } else {
    # Still show live UIA item even if process wasn't matched (never drop a real Windows tray icon!)
    Add-TrayResult -Name $u.cleanName -Tooltip $u.uiaName -Path '' -Aumid '' -PidVal 0 -AllPids @() -Hwnd 0 -HiddenHwnd 0 -Snapshot '' -BridgeHwnd $u.bridgeHwnd -UiaName $u.uiaName -IsSystem $true -Zone $u.zone -SystemKind 'uia-only' -DedupKey ('uia:' + $cl)
  }
}

# Step B: Gap-fill running apps with NotifyIconSettings that have an active tray-host window or are minimized-to-tray (e.g. Discord, Steam, LGHUB, MSI Center, OneDrive, Wallpaper Engine, RTSS)
$knownTrayCompanions = @('discord.exe','steam.exe','lghub_system_tray.exe','roccat_swarm_monitor.exe','dcv2.exe','onedrive.exe','onedrive.sync.service.exe','rtss.exe','msiafterburner.exe','monectserver.exe','pcremotereceiver.exe','fxsound.exe','voicemeeterpro_x64.exe','securityhealthsystray.exe','nvcontainer.exe','jucheck.exe','wallpaper32.exe','wallpaper64.exe','protonvpn.client.exe','epicgameslauncher.exe','upc.exe','goveedesktop.exe','ts3client_win64.exe','teamspeak.exe','virtualdesktop.streamer.exe','whatsapp.root.exe','spotify.exe','streampulse studio.exe','deskpulse studio.exe')

foreach ($r in $regEntries) {
  if ($r.baseLower -eq 'explorer.exe') { continue }
  $p = Find-ProcForReg $r
  if (-not $p) { continue }
  $pKey = $p.path.ToLowerInvariant()
  if ($usedProcPaths.ContainsKey($pKey)) { continue }

  $baseL = [System.IO.Path]::GetFileName($p.path).ToLowerInvariant()
  # Only include if it genuinely has a tray window, has no visible taskbar window (minimized to tray), or is a known tray app
  $qualifies = $p.hasTrayWindow -or ($p.hwnd -eq 0) -or ($knownTrayCompanions -contains $baseL)
  if (-not $qualifies) { continue }

  $appx = Get-AppxDisplayAndAumid $p.path
  $aumid = if ($appx) { $appx.aumid } else { '' }

  $name = ''
  if ($baseL -eq 'securityhealthsystray.exe') { $name = 'Windows-Sicherheit' }
  elseif ($baseL -eq 'nvcontainer.exe' -or $baseL -eq 'nvdisplay.container.exe') { $name = 'NVIDIA' }
  elseif ($baseL -eq 'jucheck.exe') { $name = 'Java Update' }
  elseif ($baseL -eq 'browser_assistant.exe') { $name = 'Opera GX' }
  elseif ($baseL -eq 'taskmgr.exe') { $name = 'Task-Manager' }
  elseif ($baseL -eq 'onedrive.sync.service.exe' -or $baseL -eq 'onedrive.exe') { $name = 'OneDrive' }
  elseif ($baseL -eq 'monectserver.exe') { $name = 'PC Remote Receiver' }
  elseif ($baseL -eq 'deskpulse studio.exe') { $name = 'DeskPulse Studio' }
  elseif ($baseL -eq 'streampulse studio.exe') { $name = 'StreamPulse Studio' }
  elseif ($appx -and $appx.displayName) { $name = $appx.displayName }
  elseif ($r.tooltip) { $name = Clean-TrayDisplayName $r.tooltip }

  if (-not $name) {
    try {
      $vi = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($p.path)
      $pn = if ($vi.ProductName) { $vi.ProductName.Trim() } else { '' }
      $fd = if ($vi.FileDescription) { $vi.FileDescription.Trim() } else { '' }
      if ($pn -and $pn -notmatch 'Windows.*Operating System|Betriebssystem Microsoft|\.Root$') { $name = $pn }
      elseif ($fd -and $fd -notmatch 'Windows.*Operating System|Betriebssystem Microsoft|\.Root$') { $name = $fd }
    } catch {}
  }
  if (-not $name) { $name = [System.IO.Path]::GetFileNameWithoutExtension($p.path) }
  $name = Clean-TrayDisplayName $name

  # Find best snapshot among all reg entries for same exe/base
  $snap = $r.snapshot
  if (-not $snap) {
    $alt = $regEntries | Where-Object { ($_.exeLower -eq $pKey -or $_.baseLower -eq $baseL) -and $_.snapshot } | Select-Object -First 1
    if ($alt) { $snap = $alt.snapshot }
  }

  $isSelf = ($SelfPid -gt 0 -and $p.allPids.Contains($SelfPid)) -or ($baseL -eq 'deskpulse studio.exe')
  $sysKind = if ($isSelf) { 'deskpulse' } elseif ($baseL -eq 'securityhealthsystray.exe') { 'security' } elseif ($baseL -eq 'nvcontainer.exe' -or $baseL -eq 'nvdisplay.container.exe') { 'nvidia' } elseif ($baseL -eq 'browser_assistant.exe') { 'opera' } elseif ($baseL -eq 'taskmgr.exe') { 'taskmgr' } elseif ($baseL -eq 'onedrive.sync.service.exe' -or $baseL -eq 'onedrive.exe') { 'onedrive' } else { '' }
  $zone = if ($r.isPromoted) { 'promoted' } else { 'overflow' }
  $dedup = if ($sysKind -eq 'nvidia') { 'sys:nvidia' } elseif ($isSelf) { 'sys:deskpulse' } else { 'proc:' + $pKey }

  Add-TrayResult -Name $name -Tooltip $(if ($r.tooltip) { $r.tooltip } else { $name }) -Path $p.path -Aumid $aumid -PidVal $p.pid -AllPids $p.allPids -Hwnd $p.hwnd -HiddenHwnd $p.hiddenHwnd -Snapshot $snap -BridgeHwnd 0 -UiaName '' -IsSystem $false -Zone $zone -SystemKind $sysKind -DedupKey $dedup
}

$sorted = $results | Sort-Object -Property name
if ($sorted.Count -eq 0) {
  Write-Output '[]'
} else {
  ConvertTo-Json -InputObject @($sorted) -Compress
}
