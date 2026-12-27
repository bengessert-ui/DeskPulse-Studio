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
using System.Text;
using System.Threading;

public static class DeskPulseAudioMeter {
  private static readonly Guid CLSID_MMDeviceEnumerator = new Guid("BCDE0395-E52F-467C-8E3D-C4579291692E");
  private static readonly Guid IID_IAudioMeterInformation = new Guid("C02216F6-8C67-4B5B-9D00-D008E73E0064");
  private static readonly Guid IID_IAudioClient = new Guid("1CB9AD4C-DBFA-4C32-B178-C2F568A703B2");
  private static readonly Guid IID_IAudioCaptureClient = new Guid("C8ADBD64-E71E-48A0-A4DE-185C395CD317");
  private static readonly Guid KSDATAFORMAT_SUBTYPE_IEEE_FLOAT = new Guid("00000003-0000-0010-8000-00aa00389b71");
  private static readonly Guid KSDATAFORMAT_SUBTYPE_PCM = new Guid("00000001-0000-0010-8000-00aa00389b71");

  private const int AUDCLNT_SHAREMODE_SHARED = 0;
  private const uint AUDCLNT_STREAMFLAGS_LOOPBACK = 0x00020000;
  private const uint AUDCLNT_BUFFERFLAGS_SILENT = 0x00000002;
  private const uint CLSCTX_ALL = 23;
  private const int FFT_N = 1024;
  private const int NUM_BANDS = 32;

  [ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IMMDeviceEnumerator {
    [PreserveSig] int EnumAudioEndpoints(int dataFlow, int dwStateMask, out IMMDeviceCollection ppDevices);
    [PreserveSig] int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDevice ppEndpoint);
    [PreserveSig] int GetDevice([MarshalAs(UnmanagedType.LPWStr)] string pwstrId, out IMMDevice ppDevice);
  }

  [ComImport, Guid("0BD7A1BE-7A1A-44DB-8397-CC5392387B5E"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IMMDeviceCollection {
    [PreserveSig] int GetCount(out uint pcDevices);
    [PreserveSig] int Item(uint nDevice, out IMMDevice ppDevice);
  }

  [ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IMMDevice {
    [PreserveSig] int Activate(ref Guid iid, uint dwClsCtx, IntPtr pActivationParams, [MarshalAs(UnmanagedType.IUnknown)] out object ppInterface);
    [PreserveSig] int OpenPropertyStore(int stgmAccess, out IntPtr ppProperties);
    [PreserveSig] int GetId([MarshalAs(UnmanagedType.LPWStr)] out string ppstrId);
    [PreserveSig] int GetState(out int pdwState);
  }

  [ComImport, Guid("C02216F6-8C67-4B5B-9D00-D008E73E0064"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IAudioMeterInformation {
    [PreserveSig] int GetPeakValue(out float pfPeak);
    [PreserveSig] int GetMeteringChannelCount(out int pnChannelCount);
    [PreserveSig] int GetChannelsPeakValues(int u32ChannelCount, [Out, MarshalAs(UnmanagedType.LPArray, SizeParamIndex = 0)] float[] afPeakValues);
    [PreserveSig] int QueryHardwareSupport(out int pdwHardwareSupportMask);
  }

  [ComImport, Guid("1CB9AD4C-DBFA-4C32-B178-C2F568A703B2"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IAudioClient {
    [PreserveSig] int Initialize(int ShareMode, uint StreamFlags, long hnsBufferDuration, long hnsPeriodicity, IntPtr pFormat, IntPtr AudioSessionGuid);
    [PreserveSig] int GetBufferSize(out uint pNumBufferFrames);
    [PreserveSig] int GetStreamLatency(out long phnsLatency);
    [PreserveSig] int GetCurrentPadding(out uint pNumPaddingFrames);
    [PreserveSig] int IsFormatSupported(int ShareMode, IntPtr pFormat, out IntPtr ppClosestMatch);
    [PreserveSig] int GetMixFormat(out IntPtr ppDeviceFormat);
    [PreserveSig] int GetDevicePeriod(out long phnsDefaultDevicePeriod, out long phnsMinimumDevicePeriod);
    [PreserveSig] int Start();
    [PreserveSig] int Stop();
    [PreserveSig] int Reset();
    [PreserveSig] int SetEventHandle(IntPtr eventHandle);
    [PreserveSig] int GetService(ref Guid riid, [MarshalAs(UnmanagedType.IUnknown)] out object ppv);
  }

  [ComImport, Guid("C8ADBD64-E71E-48A0-A4DE-185C395CD317"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  private interface IAudioCaptureClient {
    [PreserveSig] int GetBuffer(out IntPtr ppData, out uint pNumFramesToRead, out uint pdwFlags, out ulong pu64DevicePosition, out ulong pu64QPCPosition);
    [PreserveSig] int ReleaseBuffer(uint NumFramesRead);
    [PreserveSig] int GetNextPacketSize(out uint pNumFramesInNextPacket);
  }

  private static void SafeRelease(object obj) {
    if (obj != null && Marshal.IsComObject(obj)) {
      try { Marshal.ReleaseComObject(obj); } catch {}
    }
  }

  private sealed class LoopbackSession {
    public string DeviceId;
    public IAudioClient Client;
    public IAudioCaptureClient Capture;
    public int Channels;
    public int SampleRate;
    public int BitsPerSample;
    public bool IsFloat;
    public int BlockAlign;

    public void Dispose() {
      if (Client != null) {
        try { Client.Stop(); } catch {}
      }
      SafeRelease(Capture);
      SafeRelease(Client);
      Capture = null;
      Client = null;
    }
  }

  private sealed class ScanResult {
    public int ActiveCount;
    public string DefaultId;
    public string LoudestId;
    public float MaxPeak;
    public float MaxLeft;
    public float MaxRight;
  }

  private static IMMDeviceEnumerator CreateEnumerator() {
    try {
      Type enumType = Type.GetTypeFromCLSID(CLSID_MMDeviceEnumerator);
      return (IMMDeviceEnumerator)Activator.CreateInstance(enumType);
    } catch {
      return null;
    }
  }

  private static ScanResult ScanActiveEndpoints() {
    ScanResult res = new ScanResult();
    res.DefaultId = "";
    res.LoudestId = "";
    IMMDeviceEnumerator enumerator = CreateEnumerator();
    if (enumerator == null) return res;

    IMMDevice defDev = null;
    IMMDeviceCollection col = null;
    try {
      if (enumerator.GetDefaultAudioEndpoint(0, 1, out defDev) == 0 && defDev != null) {
        string did;
        if (defDev.GetId(out did) == 0 && !string.IsNullOrEmpty(did)) res.DefaultId = did;
      }
      SafeRelease(defDev); defDev = null;

      if (enumerator.EnumAudioEndpoints(0, 1, out col) == 0 && col != null) {
        uint count = 0;
        if (col.GetCount(out count) == 0 && count > 0) {
          res.ActiveCount = (int)count;
          for (uint i = 0; i < count; i++) {
            IMMDevice dev = null;
            object meterObj = null;
            try {
              if (col.Item(i, out dev) != 0 || dev == null) continue;
              string id = "";
              dev.GetId(out id);
              Guid iid = IID_IAudioMeterInformation;
              if (dev.Activate(ref iid, CLSCTX_ALL, IntPtr.Zero, out meterObj) != 0 || meterObj == null) continue;
              IAudioMeterInformation meter = meterObj as IAudioMeterInformation;
              if (meter == null) continue;
              float p = 0f;
              if (meter.GetPeakValue(out p) != 0) continue;
              if (p > res.MaxPeak) {
                res.MaxPeak = p;
                res.LoudestId = id ?? "";
                int chCount = 0;
                if (meter.GetMeteringChannelCount(out chCount) == 0 && chCount >= 2 && chCount <= 16) {
                  float[] ch = new float[chCount];
                  if (meter.GetChannelsPeakValues(chCount, ch) == 0) {
                    res.MaxLeft = ch[0];
                    res.MaxRight = ch[1];
                  } else {
                    res.MaxLeft = p;
                    res.MaxRight = p;
                  }
                } else {
                  res.MaxLeft = p;
                  res.MaxRight = p;
                }
              }
            } catch {
            } finally {
              SafeRelease(meterObj);
              SafeRelease(dev);
            }
          }
        }
      }
    } catch {
    } finally {
      SafeRelease(defDev);
      SafeRelease(col);
      SafeRelease(enumerator);
    }
    return res;
  }

  private static LoopbackSession OpenLoopback(string targetDeviceId) {
    IMMDeviceEnumerator enumerator = CreateEnumerator();
    if (enumerator == null) return null;
    IMMDevice dev = null;
    object clientObj = null;
    object captureObj = null;
    IntPtr fmtPtr = IntPtr.Zero;
    try {
      int hr = -1;
      if (!string.IsNullOrEmpty(targetDeviceId)) {
        hr = enumerator.GetDevice(targetDeviceId, out dev);
      }
      if (hr != 0 || dev == null) {
        hr = enumerator.GetDefaultAudioEndpoint(0, 1, out dev);
      }
      if (hr != 0 || dev == null) {
        hr = enumerator.GetDefaultAudioEndpoint(0, 0, out dev);
      }
      if (hr != 0 || dev == null) return null;

      string actualId = "";
      dev.GetId(out actualId);

      Guid iidClient = IID_IAudioClient;
      if (dev.Activate(ref iidClient, CLSCTX_ALL, IntPtr.Zero, out clientObj) != 0 || clientObj == null) return null;
      IAudioClient client = clientObj as IAudioClient;
      if (client == null) return null;

      if (client.GetMixFormat(out fmtPtr) != 0 || fmtPtr == IntPtr.Zero) return null;

      ushort formatTag = (ushort)Marshal.ReadInt16(fmtPtr, 0);
      ushort channels = (ushort)Marshal.ReadInt16(fmtPtr, 2);
      int sampleRate = Marshal.ReadInt32(fmtPtr, 4);
      ushort blockAlign = (ushort)Marshal.ReadInt16(fmtPtr, 12);
      ushort bitsPerSample = (ushort)Marshal.ReadInt16(fmtPtr, 14);
      bool isFloat = (formatTag == 3);

      if (formatTag == 0xFFFE) {
        byte[] gBytes = new byte[16];
        Marshal.Copy(new IntPtr(fmtPtr.ToInt64() + 24), gBytes, 0, 16);
        Guid subFmt = new Guid(gBytes);
        isFloat = (subFmt == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT);
        if (!isFloat && subFmt != KSDATAFORMAT_SUBTYPE_PCM) return null;
      } else if (formatTag != 3 && formatTag != 1) {
        return null;
      }

      if (channels == 0 || sampleRate <= 0 || blockAlign == 0) return null;

      // 100ms shared-mode loopback buffer (1000000 * 100ns units)
      hr = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 1000000, 0, fmtPtr, IntPtr.Zero);
      if (hr != 0) return null;

      Guid iidCap = IID_IAudioCaptureClient;
      if (client.GetService(ref iidCap, out captureObj) != 0 || captureObj == null) return null;
      IAudioCaptureClient cap = captureObj as IAudioCaptureClient;
      if (cap == null) return null;

      if (client.Start() != 0) return null;

      LoopbackSession sess = new LoopbackSession();
      sess.DeviceId = actualId ?? "";
      sess.Client = client;
      sess.Capture = cap;
      sess.Channels = channels;
      sess.SampleRate = sampleRate;
      sess.BitsPerSample = bitsPerSample;
      sess.IsFloat = isFloat;
      sess.BlockAlign = blockAlign;

      // Ownership transferred to session
      clientObj = null;
      captureObj = null;
      return sess;
    } catch {
      return null;
    } finally {
      if (fmtPtr != IntPtr.Zero) {
        try { Marshal.FreeCoTaskMem(fmtPtr); } catch {}
      }
      SafeRelease(captureObj);
      SafeRelease(clientObj);
      SafeRelease(dev);
      SafeRelease(enumerator);
    }
  }

  private static void ComputeFft(double[] re, double[] im) {
    int n = re.Length;
    int j = 0;
    for (int i = 0; i < n; i++) {
      if (i < j) {
        double tr = re[i]; re[i] = re[j]; re[j] = tr;
        double ti = im[i]; im[i] = im[j]; im[j] = ti;
      }
      int m = n >> 1;
      while (m >= 1 && j >= m) {
        j -= m;
        m >>= 1;
      }
      j += m;
    }

    for (int len = 2; len <= n; len <<= 1) {
      double ang = -2.0 * Math.PI / len;
      double wlenR = Math.Cos(ang);
      double wlenI = Math.Sin(ang);
      int half = len >> 1;
      for (int i = 0; i < n; i += len) {
        double wR = 1.0;
        double wI = 0.0;
        for (int k = 0; k < half; k++) {
          int uIdx = i + k;
          int vIdx = uIdx + half;
          double uR = re[uIdx];
          double uI = im[uIdx];
          double vR = re[vIdx] * wR - im[vIdx] * wI;
          double vI = re[vIdx] * wI + im[vIdx] * wR;
          re[uIdx] = uR + vR;
          im[uIdx] = uI + vI;
          re[vIdx] = uR - vR;
          im[vIdx] = uI - vI;
          double nextWR = wR * wlenR - wI * wlenI;
          wI = wR * wlenI + wI * wlenR;
          wR = nextWR;
        }
      }
    }
  }

  public static void RunLoop(int parentPid, int intervalMs) {
    int sleepMs = Math.Max(16, Math.Min(100, intervalMs));
    Process parent = null;
    if (parentPid > 0) {
      try { parent = Process.GetProcessById(parentPid); } catch { return; }
    }

    double[] hann = new double[FFT_N];
    for (int i = 0; i < FFT_N; i++) {
      hann[i] = 0.5 * (1.0 - Math.Cos(2.0 * Math.PI * i / (FFT_N - 1)));
    }

    float[] ring = new float[FFT_N];
    int ringPos = 0;
    double[] fftRe = new double[FFT_N];
    double[] fftIm = new double[FFT_N];
    double[] smoothBands = new double[NUM_BANDS];
    byte[] packetBuf = new byte[65536];

    ScanResult lastScan = ScanActiveEndpoints();
    string targetId = !string.IsNullOrEmpty(lastScan.LoudestId) && lastScan.MaxPeak > 0.002f
      ? lastScan.LoudestId
      : lastScan.DefaultId;
    LoopbackSession session = OpenLoopback(targetId);

    int tick = 0;
    int silentTicks = 0;
    double agcCeiling = 0.06;
    double smoothPeak = 0.0;
    double prevBass = 0.0;
    StringBuilder sb = new StringBuilder(512);

    try {
      while (true) {
        if (parent != null) {
          try { if (parent.HasExited) break; } catch { break; }
        }
        tick++;

        // Periodically scan all active devices (every ~1.5s, or faster if current device is silent for >0.8s)
        bool shouldScan = (tick % 45 == 0) || (session == null && tick % 25 == 0) || (silentTicks >= 24 && tick % 18 == 0);
        if (shouldScan) {
          lastScan = ScanActiveEndpoints();
          string desired = (!string.IsNullOrEmpty(lastScan.LoudestId) && lastScan.MaxPeak > 0.002f)
            ? lastScan.LoudestId
            : lastScan.DefaultId;

          if (session == null || (!string.IsNullOrEmpty(desired) && desired != session.DeviceId && (silentTicks >= 15 || lastScan.MaxPeak > 0.008f))) {
            if (session != null) { session.Dispose(); session = null; }
            Array.Clear(ring, 0, ring.Length);
            session = OpenLoopback(desired);
            silentTicks = 0;
          }
        }

        double peakL = 0.0;
        double peakR = 0.0;
        double rawPeak = 0.0;
        bool gotFftAudio = false;
        string mode = "fft";

        if (session != null && session.Capture != null) {
          bool failed = false;
          try {
            uint packetFrames = 0;
            int guard = 0;
            while (guard++ < 32) {
              int hr = session.Capture.GetNextPacketSize(out packetFrames);
              if (hr != 0) { failed = true; break; }
              if (packetFrames == 0) break;

              IntPtr dataPtr;
              uint framesAvail;
              uint flags;
              ulong devPos;
              ulong qpcPos;
              hr = session.Capture.GetBuffer(out dataPtr, out framesAvail, out flags, out devPos, out qpcPos);
              if (hr != 0) { failed = true; break; }

              try {
                if ((flags & AUDCLNT_BUFFERFLAGS_SILENT) != 0 || dataPtr == IntPtr.Zero || framesAvail == 0) {
                  int zCount = (int)Math.Min(framesAvail, (uint)FFT_N);
                  for (int f = 0; f < zCount; f++) {
                    ring[ringPos] = 0f;
                    ringPos = (ringPos + 1) & (FFT_N - 1);
                  }
                } else {
                  int byteLen = (int)(framesAvail * (uint)session.BlockAlign);
                  if (byteLen > packetBuf.Length) packetBuf = new byte[Math.Min(byteLen + 4096, 1024 * 1024)];
                  int copyLen = Math.Min(byteLen, packetBuf.Length);
                  Marshal.Copy(dataPtr, packetBuf, 0, copyLen);
                  int framesToRead = copyLen / session.BlockAlign;
                  int ch = session.Channels;

                  if (session.IsFloat && session.BitsPerSample == 32) {
                    for (int f = 0; f < framesToRead; f++) {
                      int baseOff = f * session.BlockAlign;
                      float sL = BitConverter.ToSingle(packetBuf, baseOff);
                      float sR = ch >= 2 ? BitConverter.ToSingle(packetBuf, baseOff + 4) : sL;
                      float mono = 0.5f * (sL + sR);
                      if (ch > 2) {
                        for (int c = 2; c < Math.Min(ch, 8); c++) {
                          mono += 0.25f * BitConverter.ToSingle(packetBuf, baseOff + c * 4);
                        }
                      }
                      double aL = Math.Abs(sL);
                      double aR = Math.Abs(sR);
                      if (aL > peakL) peakL = aL;
                      if (aR > peakR) peakR = aR;
                      ring[ringPos] = mono;
                      ringPos = (ringPos + 1) & (FFT_N - 1);
                    }
                  } else if (!session.IsFloat && session.BitsPerSample == 16) {
                    for (int f = 0; f < framesToRead; f++) {
                      int baseOff = f * session.BlockAlign;
                      float sL = BitConverter.ToInt16(packetBuf, baseOff) / 32768f;
                      float sR = ch >= 2 ? (BitConverter.ToInt16(packetBuf, baseOff + 2) / 32768f) : sL;
                      float mono = 0.5f * (sL + sR);
                      double aL = Math.Abs(sL);
                      double aR = Math.Abs(sR);
                      if (aL > peakL) peakL = aL;
                      if (aR > peakR) peakR = aR;
                      ring[ringPos] = mono;
                      ringPos = (ringPos + 1) & (FFT_N - 1);
                    }
                  }
                  gotFftAudio = true;
                }
              } finally {
                session.Capture.ReleaseBuffer(framesAvail);
              }
            }
          } catch {
            failed = true;
          }

          if (failed) {
            session.Dispose();
            session = null;
          }
        }

        rawPeak = Math.Max(peakL, peakR);
        if (gotFftAudio && rawPeak > 0.0006) {
          silentTicks = 0;
        } else {
          silentTicks++;
          // Decay ring buffer softly when packets stop arriving so FFT settles cleanly to 0
          for (int i = 0; i < FFT_N; i++) ring[i] *= 0.72f;
        }

        double bass = 0.0, mid = 0.0, high = 0.0;

        if (session != null) {
          mode = "fft";
          for (int i = 0; i < FFT_N; i++) {
            int idx = (ringPos + i) & (FFT_N - 1);
            fftRe[i] = ring[idx] * hann[i];
            fftIm[i] = 0.0;
          }
          ComputeFft(fftRe, fftIm);

          // Adaptive Auto-Gain Control so quiet YouTube/browser audio AND loud Spotify/games both look vibrant!
          if (rawPeak > agcCeiling) {
            agcCeiling = agcCeiling * 0.78 + rawPeak * 0.22;
          } else {
            agcCeiling = Math.Max(0.035, agcCeiling * 0.992);
          }
          double agcGain = 0.85 / Math.Max(0.035, agcCeiling);
          if (agcGain > 14.0) agcGain = 14.0;

          int sr = session.SampleRate > 0 ? session.SampleRate : 48000;
          double minFreq = 28.0;
          double maxFreq = Math.Min(16000.0, sr * 0.45);
          double logRatio = Math.Log(maxFreq / minFreq);
          int halfN = FFT_N / 2;

          for (int b = 0; b < NUM_BANDS; b++) {
            double f0 = minFreq * Math.Exp(logRatio * b / NUM_BANDS);
            double f1 = minFreq * Math.Exp(logRatio * (b + 1) / NUM_BANDS);
            int k0 = Math.Max(1, (int)Math.Floor(f0 * FFT_N / sr));
            int k1 = Math.Min(halfN - 1, Math.Max(k0, (int)Math.Ceiling(f1 * FFT_N / sr)));

            double magSum = 0.0;
            double magMax = 0.0;
            int cnt = 0;
            for (int k = k0; k <= k1; k++) {
              double m = Math.Sqrt(fftRe[k] * fftRe[k] + fftIm[k] * fftIm[k]) / (FFT_N * 0.25);
              magSum += m;
              if (m > magMax) magMax = m;
              cnt++;
            }
            double mag = cnt > 0 ? (magSum / cnt) * 0.55 + magMax * 0.45 : 0.0;
            // Perceptual treble boost so highs dance cleanly alongside bass
            double tilt = 1.0 + 1.35 * ((double)b / (NUM_BANDS - 1));
            double val = Math.Pow(Math.Min(1.0, mag * agcGain * tilt * 2.2), 0.74);
            if (rawPeak < 0.0005) val *= 0.35;
            smoothBands[b] = val > smoothBands[b]
              ? smoothBands[b] * 0.35 + val * 0.65
              : smoothBands[b] * 0.74 + val * 0.26;
          }

          for (int b = 0; b < 7; b++) bass += smoothBands[b];
          bass /= 7.0;
          for (int b = 7; b < 20; b++) mid += smoothBands[b];
          mid /= 13.0;
          for (int b = 20; b < NUM_BANDS; b++) high += smoothBands[b];
          high /= (NUM_BANDS - 20);
        } else {
          // Graceful multi-device peak fallback if loopback failed
          mode = "peak";
          ScanResult fb = ScanActiveEndpoints();
          lastScan = fb;
          rawPeak = fb.MaxPeak;
          peakL = fb.MaxLeft;
          peakR = fb.MaxRight;
          double normP = Math.Min(1.0, Math.Pow(Math.Max(0.0, rawPeak), 0.68) * 1.45);
          for (int b = 0; b < NUM_BANDS; b++) {
            double u = (double)b / (NUM_BANDS - 1);
            double shape = Math.Exp(-u * 1.8) * 0.75 + 0.25 * Math.Abs(Math.Sin(tick * 0.24 + b * 0.45));
            double val = Math.Min(1.0, normP * shape);
            smoothBands[b] = smoothBands[b] * 0.6 + val * 0.4;
          }
          bass = normP;
          mid = normP * 0.78;
          high = normP * 0.55;
        }

        double normPeak = Math.Min(1.0, rawPeak * (0.85 / Math.Max(0.035, agcCeiling)));
        if (rawPeak < 0.0005) normPeak = 0.0;
        smoothPeak = smoothPeak * 0.62 + normPeak * 0.38;
        double beat = (bass - prevBass > 0.09 && bass > 0.16) ? Math.Min(1.0, (bass - prevBass) * 3.8) : 0.0;
        prevBass = bass;

        sb.Length = 0;
        sb.Append("{\"p\":"); sb.Append(normPeak.ToString("0.000", CultureInfo.InvariantCulture));
        sb.Append(",\"s\":"); sb.Append(smoothPeak.ToString("0.000", CultureInfo.InvariantCulture));
        sb.Append(",\"l\":"); sb.Append(Math.Min(1.0, peakL * 3.0).ToString("0.000", CultureInfo.InvariantCulture));
        sb.Append(",\"r\":"); sb.Append(Math.Min(1.0, peakR * 3.0).ToString("0.000", CultureInfo.InvariantCulture));
        sb.Append(",\"bass\":"); sb.Append(bass.ToString("0.000", CultureInfo.InvariantCulture));
        sb.Append(",\"mid\":"); sb.Append(mid.ToString("0.000", CultureInfo.InvariantCulture));
        sb.Append(",\"high\":"); sb.Append(high.ToString("0.000", CultureInfo.InvariantCulture));
        sb.Append(",\"b\":"); sb.Append(beat.ToString("0.000", CultureInfo.InvariantCulture));
        sb.Append(",\"n\":"); sb.Append(lastScan.ActiveCount);
        sb.Append(",\"mode\":\""); sb.Append(mode); sb.Append("\",\"bands\":[");
        for (int b = 0; b < NUM_BANDS; b++) {
          if (b > 0) sb.Append(',');
          sb.Append(smoothBands[b].ToString("0.00", CultureInfo.InvariantCulture));
        }
        sb.Append("]}");
        Console.WriteLine(sb.ToString());
        Console.Out.Flush();
        Thread.Sleep(sleepMs);
      }
    } finally {
      if (session != null) session.Dispose();
    }
  }
}
"@

[DeskPulseAudioMeter]::RunLoop($ParentPid, $IntervalMs)
