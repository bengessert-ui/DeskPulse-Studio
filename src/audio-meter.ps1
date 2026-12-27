param(
  [int]$ParentPid = 0,
  [int]$IntervalMs = 33
)
$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

Add-Type -TypeDefinition @"
using System;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.InteropServices;
using System.Threading;

public static class DeskPulseAudioMeter {
  private static readonly Guid CLSID_MMDeviceEnumerator = new Guid("BCDE0395-E52F-467C-8E3D-C4579291692E");
  private static readonly Guid IID_IAudioMeterInformation = new Guid("C02216F6-8C67-4B5B-9D00-D008E73E0064");

  [ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IMMDeviceEnumerator {
    int EnumAudioEndpoints(int dataFlow, int dwStateMask, out IntPtr ppDevices);
    int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDevice ppEndpoint);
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

  private static IAudioMeterInformation GetMeter() {
    try {
      Type enumType = Type.GetTypeFromCLSID(CLSID_MMDeviceEnumerator);
      IMMDeviceEnumerator enumerator = (IMMDeviceEnumerator)Activator.CreateInstance(enumType);
      IMMDevice dev;
      if (enumerator.GetDefaultAudioEndpoint(0, 1, out dev) != 0 || dev == null) {
        if (enumerator.GetDefaultAudioEndpoint(0, 0, out dev) != 0 || dev == null) return null;
      }
      Guid iid = IID_IAudioMeterInformation;
      object obj;
      if (dev.Activate(ref iid, 23, IntPtr.Zero, out obj) == 0) {
        return obj as IAudioMeterInformation;
      }
    } catch {}
    return null;
  }

  public static void RunLoop(int parentPid, int intervalMs) {
    int sleepMs = Math.Max(16, Math.Min(200, intervalMs));
    Process parent = null;
    if (parentPid > 0) {
      try { parent = Process.GetProcessById(parentPid); } catch { return; }
    }
    IAudioMeterInformation meter = GetMeter();
    int tick = 0;
    float smoothPeak = 0f;
    float prevPeak = 0f;

    while (true) {
      if (parent != null) {
        try { if (parent.HasExited) break; } catch { break; }
      }
      tick++;
      // Refresh default endpoint every ~3 seconds so device switches (Headset/FxSound/Voicemeeter) track seamlessly
      if (meter == null || (tick % 90 == 0)) {
        meter = GetMeter();
      }
      float peak = 0f;
      float left = 0f;
      float right = 0f;
      if (meter != null) {
        try {
          if (meter.GetPeakValue(out peak) != 0) {
            meter = null;
            peak = 0f;
          } else {
            int chCount = 0;
            if (meter.GetMeteringChannelCount(out chCount) == 0 && chCount >= 2) {
              float[] ch = new float[chCount];
              if (meter.GetChannelsPeakValues(chCount, ch) == 0) {
                left = ch[0];
                right = ch[1];
              }
            } else {
              left = peak;
              right = peak;
            }
          }
        } catch {
          meter = null;
        }
      }
      if (peak < 0f) peak = 0f;
      if (peak > 1f) peak = 1f;
      smoothPeak = smoothPeak * 0.65f + peak * 0.35f;
      float beat = (peak - prevPeak > 0.08f && peak > 0.15f) ? Math.Min(1f, (peak - prevPeak) * 3.5f) : 0f;
      prevPeak = peak;

      Console.WriteLine(string.Format(
        CultureInfo.InvariantCulture,
        "{{\"p\":{0:0.000},\"s\":{1:0.000},\"l\":{2:0.000},\"r\":{3:0.000},\"b\":{4:0.000}}}",
        peak, smoothPeak, left, right, beat
      ));
      Console.Out.Flush();
      Thread.Sleep(sleepMs);
    }
  }
}
"@

[DeskPulseAudioMeter]::RunLoop($ParentPid, $IntervalMs)
