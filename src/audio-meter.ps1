param(
  [int]$ParentPid = 0,
  [int]$IntervalMs = 33
)
$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.InteropServices;
using System.Threading;

public static class DeskPulseAudioMeter {
  private static readonly Guid CLSID_MMDeviceEnumerator = new Guid("BCDE0395-E52F-467C-8E3D-C4579291692E");
  private static readonly Guid IID_IAudioMeterInformation = new Guid("C02216F6-8C67-4B5B-9D00-D008E73E0064");

  [ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IMMDeviceEnumerator {
    int EnumAudioEndpoints(int dataFlow, int dwStateMask, out IMMDeviceCollection ppDevices);
    int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDevice ppEndpoint);
  }

  [ComImport, Guid("0BD7A1BE-7A1A-44DB-8397-CC5392387B5E"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IMMDeviceCollection {
    int GetCount(out int pcDevices);
    int Item(int nDevice, out IMMDevice ppDevice);
  }

  [ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IMMDevice {
    int Activate(ref Guid iid, int dwClsCtx, IntPtr pActivationParams, [MarshalAs(UnmanagedType.IUnknown)] out object ppInterface);
  }

  [ComImport, Guid("C02216F6-8C67-4B5B-9D00-D008E73E0064"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IAudioMeterInformation {
    int GetPeakValue(out float pfPeak);
    int GetMeteringChannelCount(out int pnChannelCount);
    int GetChannelsPeakValues(int u32ChannelCount, [Out, MarshalAs(UnmanagedType.LPArray, SizeParamIndex = 0)] float[] afPeakValues);
    int QueryHardwareSupport(out int pdwHardwareSupportMask);
  }

  private static List<IAudioMeterInformation> GetAllActiveMeters() {
    List<IAudioMeterInformation> meters = new List<IAudioMeterInformation>();
    try {
      Type enumType = Type.GetTypeFromCLSID(CLSID_MMDeviceEnumerator);
      IMMDeviceEnumerator enumerator = (IMMDeviceEnumerator)Activator.CreateInstance(enumType);
      // Enumerate ALL active playback endpoints (eRender = 0, DEVICE_STATE_ACTIVE = 1)
      // so audio routed to Opera/Chrome/YouTube on FxSound, Voicemeeter, Headset, Speakers, or HDMI is ALWAYS captured!
      IMMDeviceCollection col;
      if (enumerator.EnumAudioEndpoints(0, 1, out col) == 0 && col != null) {
        int count = 0;
        if (col.GetCount(out count) == 0 && count > 0) {
          for (int i = 0; i < count; i++) {
            try {
              IMMDevice dev;
              if (col.Item(i, out dev) == 0 && dev != null) {
                Guid iid = IID_IAudioMeterInformation;
                object obj;
                if (dev.Activate(ref iid, 23, IntPtr.Zero, out obj) == 0) {
                  IAudioMeterInformation m = obj as IAudioMeterInformation;
                  if (m != null) meters.Add(m);
                }
              }
            } catch {}
          }
        }
      }
      // Fallback to default endpoints if collection was empty
      if (meters.Count == 0) {
        int[] roles = new int[] { 1, 0, 2 };
        for (int r = 0; r < roles.Length; r++) {
          try {
            IMMDevice dev;
            if (enumerator.GetDefaultAudioEndpoint(0, roles[r], out dev) == 0 && dev != null) {
              Guid iid = IID_IAudioMeterInformation;
              object obj;
              if (dev.Activate(ref iid, 23, IntPtr.Zero, out obj) == 0) {
                IAudioMeterInformation m = obj as IAudioMeterInformation;
                if (m != null) { meters.Add(m); break; }
              }
            }
          } catch {}
        }
      }
    } catch {}
    return meters;
  }

  public static void RunLoop(int parentPid, int intervalMs) {
    int sleepMs = Math.Max(16, Math.Min(200, intervalMs));
    Process parent = null;
    if (parentPid > 0) {
      try { parent = Process.GetProcessById(parentPid); } catch { return; }
    }
    List<IAudioMeterInformation> meters = GetAllActiveMeters();
    int tick = 0;
    float smoothPeak = 0f;
    float prevPeak = 0f;

    while (true) {
      if (parent != null) {
        try { if (parent.HasExited) break; } catch { break; }
      }
      tick++;
      // Refresh all active render endpoints every ~3 seconds so hot-plugged headsets / device switches work seamlessly
      if (meters.Count == 0 || (tick % 90 == 0)) {
        meters = GetAllActiveMeters();
      }
      float maxPeak = 0f;
      float maxLeft = 0f;
      float maxRight = 0f;
      bool anyFailed = false;

      for (int i = 0; i < meters.Count; i++) {
        IAudioMeterInformation meter = meters[i];
        if (meter == null) continue;
        try {
          float p = 0f;
          if (meter.GetPeakValue(out p) != 0) {
            anyFailed = true;
            continue;
          }
          if (p > maxPeak) {
            maxPeak = p;
            int chCount = 0;
            if (meter.GetMeteringChannelCount(out chCount) == 0 && chCount >= 2 && chCount <= 16) {
              float[] ch = new float[chCount];
              if (meter.GetChannelsPeakValues(chCount, ch) == 0) {
                maxLeft = ch[0];
                maxRight = ch[1];
              } else {
                maxLeft = p;
                maxRight = p;
              }
            } else {
              maxLeft = p;
              maxRight = p;
            }
          }
        } catch {
          anyFailed = true;
        }
      }

      if (anyFailed) {
        meters = GetAllActiveMeters();
      }

      if (maxPeak < 0f) maxPeak = 0f;
      if (maxPeak > 1f) maxPeak = 1f;
      if (maxLeft < 0f) maxLeft = 0f;
      if (maxLeft > 1f) maxLeft = 1f;
      if (maxRight < 0f) maxRight = 0f;
      if (maxRight > 1f) maxRight = 1f;

      // Boost subtle YouTube / browser audio curves smoothly while keeping peaks punchy
      float boosted = (float)Math.Min(1.0, Math.Pow(maxPeak, 0.72) * 1.15);
      smoothPeak = smoothPeak * 0.62f + boosted * 0.38f;
      float beat = (boosted - prevPeak > 0.065f && boosted > 0.12f) ? Math.Min(1f, (boosted - prevPeak) * 3.8f) : 0f;
      prevPeak = boosted;

      Console.WriteLine(string.Format(
        CultureInfo.InvariantCulture,
        "{{\"p\":{0:0.000},\"s\":{1:0.000},\"l\":{2:0.000},\"r\":{3:0.000},\"b\":{4:0.000},\"n\":{5}}}",
        boosted, smoothPeak, maxLeft, maxRight, beat, meters.Count
      ));
      Console.Out.Flush();
      Thread.Sleep(sleepMs);
    }
  }
}
"@

[DeskPulseAudioMeter]::RunLoop($ParentPid, $IntervalMs)
