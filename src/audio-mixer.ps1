param(
  [string]$Action = 'list',
  [int]$TargetPid = 0,
  [int]$Volume = 100,
  [int]$Mute = -1,
  [string]$DeviceId = ''
)

$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

if (-not ([System.Management.Automation.PSTypeName]'DeskPulseAudioMixer').Type) {
  $csCode = @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;

public static class DeskPulseAudioMixer {
  private const int ERender = 0;
  private const int EConsole = 0;
  private const int EMultimedia = 1;
  private const int ECommunications = 2;
  private const int DEVICE_STATE_ACTIVE = 1;
  private const int STGM_READ = 0;
  private const uint CLSCTX_ALL = 23;
  private const uint PROCESS_QUERY_LIMITED_INFORMATION = 0x1000;

  private static readonly Guid IID_IAudioSessionManager2 = new Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F");
  private static readonly Guid PKEY_Device_FriendlyName_FmtId = new Guid("a45c254e-df1c-4efd-8020-67d146a850e0");
  private const uint PKEY_Device_FriendlyName_Pid = 14;

  [StructLayout(LayoutKind.Sequential)]
  private struct PROPERTYKEY {
    public Guid fmtid;
    public uint pid;
  }

  [StructLayout(LayoutKind.Sequential)]
  private struct PROPVARIANT {
    public ushort vt;
    public ushort wReserved1;
    public ushort wReserved2;
    public ushort wReserved3;
    public IntPtr p;
    public IntPtr p2;
  }

  [DllImport("ole32.dll")]
  private static extern int PropVariantClear(ref PROPVARIANT pvar);

  [DllImport("kernel32.dll", SetLastError = true)]
  private static extern IntPtr OpenProcess(uint dwDesiredAccess, bool bInheritHandle, uint dwProcessId);

  [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
  private static extern bool QueryFullProcessImageName(IntPtr hProcess, uint dwFlags, StringBuilder lpExeName, ref uint lpdwSize);

  [DllImport("kernel32.dll", SetLastError = true)]
  private static extern bool CloseHandle(IntPtr hObject);

  [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")]
  private class MMDeviceEnumeratorComObject {
  }

  [ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IMMDeviceEnumerator {
    [PreserveSig] int EnumAudioEndpoints(int dataFlow, int dwStateMask, out IMMDeviceCollection ppDevices);
    [PreserveSig] int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDevice ppEndpoint);
    [PreserveSig] int GetDevice([MarshalAs(UnmanagedType.LPWStr)] string pwstrId, out IMMDevice ppDevice);
    [PreserveSig] int RegisterEndpointNotificationCallback(IntPtr pClient);
    [PreserveSig] int UnregisterEndpointNotificationCallback(IntPtr pClient);
  }

  [ComImport, Guid("0BD7A1BE-7A1A-44DB-8397-CC5392387B5E"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IMMDeviceCollection {
    [PreserveSig] int GetCount(out uint pcDevices);
    [PreserveSig] int Item(uint nDevice, out IMMDevice ppDevice);
  }

  [ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IMMDevice {
    [PreserveSig] int Activate(ref Guid iid, uint dwClsCtx, IntPtr pActivationParams, [MarshalAs(UnmanagedType.IUnknown)] out object ppInterface);
    [PreserveSig] int OpenPropertyStore(int stgmAccess, out IPropertyStore ppProperties);
    [PreserveSig] int GetId([MarshalAs(UnmanagedType.LPWStr)] out string ppstrId);
    [PreserveSig] int GetState(out int pdwState);
  }

  [ComImport, Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IPropertyStore {
    [PreserveSig] int GetCount(out uint cProps);
    [PreserveSig] int GetAt(uint iProp, out PROPERTYKEY pkey);
    [PreserveSig] int GetValue(ref PROPERTYKEY key, out PROPVARIANT pv);
    [PreserveSig] int SetValue(ref PROPERTYKEY key, ref PROPVARIANT propvar);
    [PreserveSig] int Commit();
  }

  [ComImport, Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IAudioSessionManager2 {
    [PreserveSig] int GetAudioSessionControl(IntPtr AudioSessionGuid, uint StreamFlags, out IntPtr SessionControl);
    [PreserveSig] int GetSimpleAudioVolume(IntPtr AudioSessionGuid, uint StreamFlags, out ISimpleAudioVolume AudioVolume);
    [PreserveSig] int GetSessionEnumerator(out IAudioSessionEnumerator SessionEnum);
    [PreserveSig] int RegisterSessionNotification(IntPtr SessionNotification);
    [PreserveSig] int UnregisterSessionNotification(IntPtr SessionNotification);
    [PreserveSig] int RegisterDuckNotification([MarshalAs(UnmanagedType.LPWStr)] string sessionID, IntPtr duckNotification);
    [PreserveSig] int UnregisterDuckNotification(IntPtr duckNotification);
  }

  [ComImport, Guid("E2F5BB11-0570-40CA-ACDD-3AA01277DEE8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IAudioSessionEnumerator {
    [PreserveSig] int GetCount(out int SessionCount);
    [PreserveSig] int GetSession(int SessionCount, out IAudioSessionControl Session);
  }

  [ComImport, Guid("F4B1A599-7266-4319-A8CA-E70ACB11E8CD"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IAudioSessionControl {
    [PreserveSig] int GetState(out int pRetVal);
    [PreserveSig] int GetDisplayName([MarshalAs(UnmanagedType.LPWStr)] out string pRetVal);
    [PreserveSig] int SetDisplayName([MarshalAs(UnmanagedType.LPWStr)] string Value, ref Guid EventContext);
    [PreserveSig] int GetIconPath([MarshalAs(UnmanagedType.LPWStr)] out string pRetVal);
    [PreserveSig] int SetIconPath([MarshalAs(UnmanagedType.LPWStr)] string Value, ref Guid EventContext);
    [PreserveSig] int GetGroupingParam(out Guid pRetVal);
    [PreserveSig] int SetGroupingParam(ref Guid Override, ref Guid EventContext);
    [PreserveSig] int RegisterAudioSessionNotification(IntPtr NewNotifications);
    [PreserveSig] int UnregisterAudioSessionNotification(IntPtr NewNotifications);
  }

  [ComImport, Guid("BFB7FF88-7239-4FC9-8FA2-07C950BE9C6D"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IAudioSessionControl2 {
    [PreserveSig] int GetState(out int pRetVal);
    [PreserveSig] int GetDisplayName([MarshalAs(UnmanagedType.LPWStr)] out string pRetVal);
    [PreserveSig] int SetDisplayName([MarshalAs(UnmanagedType.LPWStr)] string Value, ref Guid EventContext);
    [PreserveSig] int GetIconPath([MarshalAs(UnmanagedType.LPWStr)] out string pRetVal);
    [PreserveSig] int SetIconPath([MarshalAs(UnmanagedType.LPWStr)] string Value, ref Guid EventContext);
    [PreserveSig] int GetGroupingParam(out Guid pRetVal);
    [PreserveSig] int SetGroupingParam(ref Guid Override, ref Guid EventContext);
    [PreserveSig] int RegisterAudioSessionNotification(IntPtr NewNotifications);
    [PreserveSig] int UnregisterAudioSessionNotification(IntPtr NewNotifications);
    [PreserveSig] int GetSessionIdentifier([MarshalAs(UnmanagedType.LPWStr)] out string pRetVal);
    [PreserveSig] int GetSessionInstanceIdentifier([MarshalAs(UnmanagedType.LPWStr)] out string pRetVal);
    [PreserveSig] int GetProcessId(out uint pRetVal);
    [PreserveSig] int IsSystemSoundsSession();
    [PreserveSig] int SetDuckingPreference([MarshalAs(UnmanagedType.Bool)] bool optOut);
  }

  [ComImport, Guid("87CE5498-68D6-44E5-9215-6DA47EF883D8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface ISimpleAudioVolume {
    [PreserveSig] int SetMasterVolume(float fLevel, ref Guid EventContext);
    [PreserveSig] int GetMasterVolume(out float pfLevel);
    [PreserveSig] int SetMute([MarshalAs(UnmanagedType.Bool)] bool bMute, ref Guid EventContext);
    [PreserveSig] int GetMute([MarshalAs(UnmanagedType.Bool)] out bool pbMute);
  }

  [ComImport, Guid("870af99c-171d-4f9e-af0d-e63df40c2bc9")]
  private class PolicyConfigClientComObject {
  }

  [ComImport, Guid("f8679f50-850a-41cf-9c72-430f290290c8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IPolicyConfig {
    [PreserveSig] int GetMixFormat([MarshalAs(UnmanagedType.LPWStr)] string pszDeviceName, out IntPtr ppFormat);
    [PreserveSig] int GetDeviceFormat([MarshalAs(UnmanagedType.LPWStr)] string pszDeviceName, int bDefault, out IntPtr ppFormat);
    [PreserveSig] int ResetDeviceFormat([MarshalAs(UnmanagedType.LPWStr)] string pszDeviceName);
    [PreserveSig] int SetDeviceFormat([MarshalAs(UnmanagedType.LPWStr)] string pszDeviceName, IntPtr pEndpointFormat, IntPtr pMixFormat);
    [PreserveSig] int GetProcessingPeriod([MarshalAs(UnmanagedType.LPWStr)] string pszDeviceName, int bDefault, out long pmftDefaultPeriod, out long pmftMinimumPeriod);
    [PreserveSig] int SetProcessingPeriod([MarshalAs(UnmanagedType.LPWStr)] string pszDeviceName, ref long pmftPeriod);
    [PreserveSig] int GetShareMode([MarshalAs(UnmanagedType.LPWStr)] string pszDeviceName, out IntPtr pMode);
    [PreserveSig] int SetShareMode([MarshalAs(UnmanagedType.LPWStr)] string pszDeviceName, IntPtr pMode);
    [PreserveSig] int GetPropertyValue([MarshalAs(UnmanagedType.LPWStr)] string pszDeviceName, ref PROPERTYKEY key, out PROPVARIANT pv);
    [PreserveSig] int SetPropertyValue([MarshalAs(UnmanagedType.LPWStr)] string pszDeviceName, ref PROPERTYKEY key, ref PROPVARIANT pv);
    [PreserveSig] int SetDefaultEndpoint([MarshalAs(UnmanagedType.LPWStr)] string wszDeviceId, int role);
    [PreserveSig] int SetEndpointVisibility([MarshalAs(UnmanagedType.LPWStr)] string wszDeviceId, int bVisible);
  }

  public class DeviceDto {
    public string id;
    public string name;
    public bool isDefault;
  }

  public class SessionDto {
    public int pid;
    public string name;
    public string processName;
    public string exePath;
    public int volume;
    public bool muted;
    public int state;
  }

  public class MixerSnapshot {
    public List<DeviceDto> devices;
    public List<SessionDto> sessions;
  }

  private static void SafeRelease(object comObj) {
    if (comObj != null && Marshal.IsComObject(comObj)) {
      try { Marshal.ReleaseComObject(comObj); } catch {}
    }
  }

  private static string GetDeviceFriendlyName(IMMDevice device) {
    IPropertyStore store = null;
    PROPVARIANT pv = new PROPVARIANT();
    try {
      int hr = device.OpenPropertyStore(STGM_READ, out store);
      if (hr != 0 || store == null) return "";
      PROPERTYKEY key = new PROPERTYKEY();
      key.fmtid = PKEY_Device_FriendlyName_FmtId;
      key.pid = PKEY_Device_FriendlyName_Pid;
      hr = store.GetValue(ref key, out pv);
      if (hr == 0) {
        if (pv.vt == 31 && pv.p != IntPtr.Zero) {
          string s = Marshal.PtrToStringUni(pv.p);
          return s != null ? s.Trim() : "";
        }
        if (pv.vt == 8 && pv.p != IntPtr.Zero) {
          string s = Marshal.PtrToStringBSTR(pv.p);
          return s != null ? s.Trim() : "";
        }
      }
    } catch {
    } finally {
      try { PropVariantClear(ref pv); } catch {}
      SafeRelease(store);
    }
    return "";
  }

  private static bool TryGetProcessInfo(int pid, out string processName, out string exePath) {
    processName = "";
    exePath = "";
    bool alive = false;
    Process proc = null;
    try {
      proc = Process.GetProcessById(pid);
      alive = true;
      processName = proc.ProcessName ?? "";
      try {
        if (proc.MainModule != null && !string.IsNullOrEmpty(proc.MainModule.FileName)) {
          exePath = proc.MainModule.FileName;
        }
      } catch {}
    } catch {
    } finally {
      if (proc != null) {
        try { proc.Dispose(); } catch {}
      }
    }

    IntPtr hProc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, (uint)pid);
    if (hProc != IntPtr.Zero) {
      alive = true;
      try {
        if (string.IsNullOrEmpty(exePath)) {
          uint sz = 1024;
          StringBuilder sb = new StringBuilder((int)sz);
          if (QueryFullProcessImageName(hProc, 0, sb, ref sz)) {
            exePath = sb.ToString();
          }
        }
      } catch {
      } finally {
        CloseHandle(hProc);
      }
    }

    if (string.IsNullOrEmpty(processName) && !string.IsNullOrEmpty(exePath)) {
      try { processName = Path.GetFileNameWithoutExtension(exePath); } catch {}
    }
    return alive;
  }

  private static string ResolveFriendlyAppName(int pid, string processName, string exePath, string sessionDisplayName) {
    string lowerProc = (processName ?? "").ToLowerInvariant();
    string lowerPath = (exePath ?? "").ToLowerInvariant();

    if (lowerProc == "chrome") return "Google Chrome";
    if (lowerProc == "msedge") return "Microsoft Edge";
    if (lowerProc == "firefox") return "Firefox";
    if (lowerProc == "brave") return "Brave";
    if (lowerProc == "vivaldi") return "Vivaldi";
    if (lowerProc == "opera") {
      if (lowerPath.IndexOf("opera gx", StringComparison.OrdinalIgnoreCase) >= 0) return "Opera GX";
      return "Opera";
    }
    if (lowerProc == "discord" || lowerProc == "discordptb" || lowerProc == "discordcanary") return "Discord";
    if (lowerProc == "spotify") return "Spotify";
    if (lowerProc == "vlc") return "VLC";
    if (lowerProc == "code") return "Visual Studio Code";
    if (lowerProc == "steam" || lowerProc == "steamwebhelper") return "Steam";
    if (lowerProc == "teams" || lowerProc == "ms-teams") return "Microsoft Teams";
    if (lowerProc == "obs64" || lowerProc == "obs32") return "OBS Studio";
    if (lowerProc == "foobar2000") return "foobar2000";
    if (lowerProc == "tidal") return "TIDAL";
    if (lowerProc == "applemusic") return "Apple Music";
    if (lowerProc == "itunes") return "iTunes";
    if (lowerProc == "slack") return "Slack";
    if (lowerProc == "telegram") return "Telegram";
    if (lowerProc == "whatsapp") return "WhatsApp";
    if (lowerProc == "zoom") return "Zoom";
    if (lowerProc == "audacity") return "Audacity";
    if (lowerProc == "microsoft.media.player") return "Media Player";

    if (!string.IsNullOrEmpty(exePath) && File.Exists(exePath)) {
      try {
        FileVersionInfo fvi = FileVersionInfo.GetVersionInfo(exePath);
        string desc = fvi.FileDescription != null ? fvi.FileDescription.Trim() : "";
        if (!string.IsNullOrEmpty(desc) && !desc.StartsWith("@") &&
            !desc.Equals("Application", StringComparison.OrdinalIgnoreCase) &&
            !desc.Equals("Launcher", StringComparison.OrdinalIgnoreCase)) {
          return desc;
        }
        string prod = fvi.ProductName != null ? fvi.ProductName.Trim() : "";
        if (!string.IsNullOrEmpty(prod) && !prod.StartsWith("@") &&
            prod.IndexOf("Operating System", StringComparison.OrdinalIgnoreCase) < 0) {
          return prod;
        }
      } catch {}
    }

    if (!string.IsNullOrEmpty(sessionDisplayName)) {
      string cleaned = sessionDisplayName.Trim();
      if (!string.IsNullOrEmpty(cleaned) && !cleaned.StartsWith("@") && !cleaned.StartsWith("%")) {
        return cleaned;
      }
    }

    if (!string.IsNullOrEmpty(processName)) {
      if (processName.Length > 1 && processName == processName.ToLowerInvariant()) {
        return char.ToUpperInvariant(processName[0]) + processName.Substring(1);
      }
      return processName;
    }

    return "App " + pid.ToString();
  }

  private static void CollectSessionsFromDevice(IMMDevice device, bool isDefaultDevice, Dictionary<int, SessionDto> byPid, Dictionary<int, bool> fromDefault) {
    object mgrObj = null;
    IAudioSessionManager2 mgr = null;
    IAudioSessionEnumerator enumerator = null;
    try {
      Guid iid = IID_IAudioSessionManager2;
      int hr = device.Activate(ref iid, CLSCTX_ALL, IntPtr.Zero, out mgrObj);
      if (hr != 0 || mgrObj == null) return;
      mgr = mgrObj as IAudioSessionManager2;
      if (mgr == null) return;

      hr = mgr.GetSessionEnumerator(out enumerator);
      if (hr != 0 || enumerator == null) return;

      int count = 0;
      hr = enumerator.GetCount(out count);
      if (hr != 0 || count <= 0) return;

      for (int i = 0; i < count; i++) {
        IAudioSessionControl ctl = null;
        try {
          hr = enumerator.GetSession(i, out ctl);
          if (hr != 0 || ctl == null) continue;

          IAudioSessionControl2 ctl2 = ctl as IAudioSessionControl2;
          ISimpleAudioVolume simpleVol = ctl as ISimpleAudioVolume;
          if (ctl2 == null || simpleVol == null) continue;

          if (ctl2.IsSystemSoundsSession() == 0) continue;

          uint rawPid = 0;
          if (ctl2.GetProcessId(out rawPid) != 0 || rawPid == 0) continue;
          int pid = (int)rawPid;

          int state = 0;
          if (ctl2.GetState(out state) != 0) continue;
          if (state != 0 && state != 1) continue;

          float level = 1.0f;
          if (simpleVol.GetMasterVolume(out level) != 0) level = 1.0f;
          int volPct = (int)Math.Round(level * 100.0f);
          if (volPct < 0) volPct = 0;
          if (volPct > 100) volPct = 100;

          bool muted = false;
          simpleVol.GetMute(out muted);

          string sessDisplayName = "";
          try { ctl2.GetDisplayName(out sessDisplayName); } catch {}

          SessionDto existing;
          if (byPid.TryGetValue(pid, out existing)) {
            bool prevDefault = false;
            fromDefault.TryGetValue(pid, out prevDefault);
            bool replace = false;
            if (state > existing.state) {
              replace = true;
            } else if (state == existing.state) {
              if (isDefaultDevice && !prevDefault) {
                replace = true;
              } else if (isDefaultDevice == prevDefault && volPct > existing.volume) {
                replace = true;
              }
            }
            if (replace) {
              existing.state = state;
              existing.volume = volPct;
              existing.muted = muted;
              fromDefault[pid] = isDefaultDevice;
            }
            continue;
          }

          string procName;
          string exePath;
          bool alive = TryGetProcessInfo(pid, out procName, out exePath);
          if (!alive && state == 0) continue;

          SessionDto dto = new SessionDto();
          dto.pid = pid;
          dto.processName = procName;
          dto.exePath = exePath;
          dto.name = ResolveFriendlyAppName(pid, procName, exePath, sessDisplayName);
          dto.volume = volPct;
          dto.muted = muted;
          dto.state = state;

          byPid[pid] = dto;
          fromDefault[pid] = isDefaultDevice;
        } catch {
        } finally {
          SafeRelease(ctl);
        }
      }
    } catch {
    } finally {
      SafeRelease(enumerator);
      SafeRelease(mgr);
      if (mgr == null) SafeRelease(mgrObj);
    }
  }

  public static MixerSnapshot ListAll() {
    MixerSnapshot snap = new MixerSnapshot();
    snap.devices = new List<DeviceDto>();
    snap.sessions = new List<SessionDto>();

    IMMDeviceEnumerator devEnum = null;
    IMMDevice defaultDev = null;
    IMMDeviceCollection collection = null;
    List<IMMDevice> nonDefaultDevices = new List<IMMDevice>();

    try {
      devEnum = (IMMDeviceEnumerator)(new MMDeviceEnumeratorComObject());

      string defaultId = "";
      int hr = devEnum.GetDefaultAudioEndpoint(ERender, EMultimedia, out defaultDev);
      if (hr == 0 && defaultDev != null) {
        string idStr = null;
        if (defaultDev.GetId(out idStr) == 0 && idStr != null) {
          defaultId = idStr;
        }
      }

      Dictionary<int, SessionDto> byPid = new Dictionary<int, SessionDto>();
      Dictionary<int, bool> fromDefault = new Dictionary<int, bool>();

      if (defaultDev != null) {
        CollectSessionsFromDevice(defaultDev, true, byPid, fromDefault);
      }

      hr = devEnum.EnumAudioEndpoints(ERender, DEVICE_STATE_ACTIVE, out collection);
      if (hr == 0 && collection != null) {
        uint devCount = 0;
        if (collection.GetCount(out devCount) == 0) {
          for (uint i = 0; i < devCount; i++) {
            IMMDevice dev = null;
            try {
              if (collection.Item(i, out dev) != 0 || dev == null) continue;
              string devId = "";
              dev.GetId(out devId);
              if (devId == null) devId = "";
              string friendly = GetDeviceFriendlyName(dev);
              if (string.IsNullOrEmpty(friendly)) friendly = devId;

              bool isDef = !string.IsNullOrEmpty(defaultId) &&
                           string.Equals(devId, defaultId, StringComparison.OrdinalIgnoreCase);

              DeviceDto d = new DeviceDto();
              d.id = devId;
              d.name = friendly;
              d.isDefault = isDef;
              snap.devices.Add(d);

              if (!isDef) {
                nonDefaultDevices.Add(dev);
                dev = null;
              }
            } catch {
            } finally {
              SafeRelease(dev);
            }
          }
        }
      }

      for (int i = 0; i < nonDefaultDevices.Count; i++) {
        CollectSessionsFromDevice(nonDefaultDevices[i], false, byPid, fromDefault);
      }

      foreach (KeyValuePair<int, SessionDto> kv in byPid) {
        snap.sessions.Add(kv.Value);
      }

      snap.sessions.Sort(delegate(SessionDto a, SessionDto b) {
        int cmpState = b.state.CompareTo(a.state);
        if (cmpState != 0) return cmpState;
        return string.Compare(a.name, b.name, StringComparison.OrdinalIgnoreCase);
      });
    } finally {
      for (int i = 0; i < nonDefaultDevices.Count; i++) {
        SafeRelease(nonDefaultDevices[i]);
      }
      SafeRelease(collection);
      SafeRelease(defaultDev);
      SafeRelease(devEnum);
    }

    return snap;
  }

  public static void SetAppVolumeMute(int targetPid, bool setVolume, int volumePct, int muteFlag) {
    if (targetPid <= 0) throw new ArgumentException("Invalid TargetPid");

    int clamped = volumePct;
    if (clamped < 0) clamped = 0;
    if (clamped > 100) clamped = 100;
    float level = clamped / 100.0f;

    IMMDeviceEnumerator devEnum = null;
    IMMDeviceCollection collection = null;
    try {
      devEnum = (IMMDeviceEnumerator)(new MMDeviceEnumeratorComObject());
      int hr = devEnum.EnumAudioEndpoints(ERender, DEVICE_STATE_ACTIVE, out collection);
      if (hr != 0 || collection == null) return;

      uint devCount = 0;
      if (collection.GetCount(out devCount) != 0) return;

      for (uint d = 0; d < devCount; d++) {
        IMMDevice dev = null;
        object mgrObj = null;
        IAudioSessionManager2 mgr = null;
        IAudioSessionEnumerator enumerator = null;
        try {
          if (collection.Item(d, out dev) != 0 || dev == null) continue;
          Guid iid = IID_IAudioSessionManager2;
          if (dev.Activate(ref iid, CLSCTX_ALL, IntPtr.Zero, out mgrObj) != 0 || mgrObj == null) continue;
          mgr = mgrObj as IAudioSessionManager2;
          if (mgr == null) continue;
          if (mgr.GetSessionEnumerator(out enumerator) != 0 || enumerator == null) continue;

          int count = 0;
          if (enumerator.GetCount(out count) != 0 || count <= 0) continue;

          for (int i = 0; i < count; i++) {
            IAudioSessionControl ctl = null;
            try {
              if (enumerator.GetSession(i, out ctl) != 0 || ctl == null) continue;
              IAudioSessionControl2 ctl2 = ctl as IAudioSessionControl2;
              ISimpleAudioVolume simpleVol = ctl as ISimpleAudioVolume;
              if (ctl2 == null || simpleVol == null) continue;

              uint rawPid = 0;
              if (ctl2.GetProcessId(out rawPid) != 0) continue;
              if ((int)rawPid != targetPid) continue;

              Guid ctx = Guid.Empty;
              if (setVolume) {
                simpleVol.SetMasterVolume(level, ref ctx);
              }
              if (muteFlag == 0 || muteFlag == 1) {
                simpleVol.SetMute(muteFlag == 1, ref ctx);
              }
            } catch {
            } finally {
              SafeRelease(ctl);
            }
          }
        } catch {
        } finally {
          SafeRelease(enumerator);
          SafeRelease(mgr);
          if (mgr == null) SafeRelease(mgrObj);
          SafeRelease(dev);
        }
      }
    } finally {
      SafeRelease(collection);
      SafeRelease(devEnum);
    }
  }

  public static void SetDefaultPlaybackDevice(string deviceId) {
    if (string.IsNullOrEmpty(deviceId)) throw new ArgumentException("Missing DeviceId");
    IPolicyConfig policy = null;
    try {
      policy = (IPolicyConfig)(new PolicyConfigClientComObject());
      int hr0 = policy.SetDefaultEndpoint(deviceId, EConsole);
      int hr1 = policy.SetDefaultEndpoint(deviceId, EMultimedia);
      int hr2 = policy.SetDefaultEndpoint(deviceId, ECommunications);
      if (hr0 != 0 && hr1 != 0 && hr2 != 0) {
        throw new COMException("SetDefaultEndpoint failed", hr1);
      }
    } finally {
      SafeRelease(policy);
    }
  }
}
'@
  Add-Type -TypeDefinition $csCode -Language CSharp
}

try {
  $act = if ($Action) { $Action.Trim().ToLowerInvariant() } else { 'list' }

  if ($act -eq 'list') {
    $snap = [DeskPulseAudioMixer]::ListAll()
    $out = [pscustomobject]@{
      devices  = @($snap.devices)
      sessions = @($snap.sessions)
    }
    [Console]::Out.WriteLine(($out | ConvertTo-Json -Depth 4 -Compress))
  } elseif ($act -eq 'setapp') {
    if ($TargetPid -le 0) {
      [Console]::Out.WriteLine('{"ok":false,"error":"Invalid TargetPid"}')
      exit 1
    }
    $hasVolParam = $PSBoundParameters.ContainsKey('Volume')
    $hasMuteParam = $PSBoundParameters.ContainsKey('Mute')
    $applyVol = ($Volume -ge 0) -and ($hasVolParam -or (-not $hasMuteParam))
    [DeskPulseAudioMixer]::SetAppVolumeMute($TargetPid, $applyVol, $Volume, $Mute)
    [Console]::Out.WriteLine('{"ok":true}')
  } elseif ($act -eq 'setdevice') {
    if ([string]::IsNullOrWhiteSpace($DeviceId)) {
      [Console]::Out.WriteLine('{"ok":false,"error":"Missing DeviceId"}')
      exit 1
    }
    [DeskPulseAudioMixer]::SetDefaultPlaybackDevice($DeviceId)
    [Console]::Out.WriteLine('{"ok":true}')
  } else {
    $errObj = [pscustomobject]@{ ok = $false; error = ('Unknown action: ' + $Action) }
    [Console]::Out.WriteLine(($errObj | ConvertTo-Json -Compress))
    exit 1
  }
} catch {
  $msg = if ($_.Exception -and $_.Exception.Message) { $_.Exception.Message } else { 'Unexpected error' }
  $errObj = [pscustomobject]@{ ok = $false; error = $msg }
  [Console]::Out.WriteLine(($errObj | ConvertTo-Json -Compress))
  exit 1
}
