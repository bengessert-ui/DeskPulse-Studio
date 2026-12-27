'use strict';

const { execFile } = require('child_process');

/**
 * Built-in Multi-Monitor Window Snap Zone presets (FancyZones-style).
 * All zone coordinates { x, y, w, h } are normalized in [0..1] relative to the monitor workArea.
 */
const SNAP_LAYOUTS = Object.freeze({
  halves: Object.freeze({
    id: 'halves',
    name: '50 / 50 Split',
    description: '2 gleich große Spalten nebeneinander',
    zones: Object.freeze([
      Object.freeze({ id: 'left', label: 'Links', x: 0, y: 0, w: 0.5, h: 1 }),
      Object.freeze({ id: 'right', label: 'Rechts', x: 0.5, y: 0, w: 0.5, h: 1 })
    ])
  }),
  thirds: Object.freeze({
    id: 'thirds',
    name: '3 Spalten (Ultrawide)',
    description: '3 gleich große Spalten für breite Monitore',
    zones: Object.freeze([
      Object.freeze({ id: 'left', label: 'Links', x: 0, y: 0, w: 1 / 3, h: 1 }),
      Object.freeze({ id: 'center', label: 'Mitte', x: 1 / 3, y: 0, w: 1 / 3, h: 1 }),
      Object.freeze({ id: 'right', label: 'Rechts', x: 2 / 3, y: 0, w: 1 / 3, h: 1 })
    ])
  }),
  focus: Object.freeze({
    id: 'focus',
    name: 'Fokus + Seitenleiste',
    description: '65 % Hauptbereich links, 35 % Seitenleiste rechts',
    zones: Object.freeze([
      Object.freeze({ id: 'main', label: 'Fokus (65 %)', x: 0, y: 0, w: 0.65, h: 1 }),
      Object.freeze({ id: 'sidebar', label: 'Seitenleiste (35 %)', x: 0.65, y: 0, w: 0.35, h: 1 })
    ])
  }),
  'priority-grid': Object.freeze({
    id: 'priority-grid',
    name: 'Gaming & Chat (3 Zonen)',
    description: '60 % Hauptfenster links, 40 % rechts geteilt in Oben & Unten',
    zones: Object.freeze([
      Object.freeze({ id: 'main', label: 'Hauptfenster', x: 0, y: 0, w: 0.6, h: 1 }),
      Object.freeze({ id: 'right-top', label: 'Rechts Oben', x: 0.6, y: 0, w: 0.4, h: 0.5 }),
      Object.freeze({ id: 'right-bottom', label: 'Rechts Unten', x: 0.6, y: 0.5, w: 0.4, h: 0.5 })
    ])
  }),
  quad: Object.freeze({
    id: 'quad',
    name: '4er-Raster (2×2)',
    description: '4 gleich große Quadranten',
    zones: Object.freeze([
      Object.freeze({ id: 'top-left', label: 'Oben Links', x: 0, y: 0, w: 0.5, h: 0.5 }),
      Object.freeze({ id: 'top-right', label: 'Oben Rechts', x: 0.5, y: 0, w: 0.5, h: 0.5 }),
      Object.freeze({ id: 'bottom-left', label: 'Unten Links', x: 0, y: 0.5, w: 0.5, h: 0.5 }),
      Object.freeze({ id: 'bottom-right', label: 'Unten Rechts', x: 0.5, y: 0.5, w: 0.5, h: 0.5 })
    ])
  }),
  'top-bottom': Object.freeze({
    id: 'top-bottom',
    name: 'Oben / Unten (50/50)',
    description: '2 gleich große horizontale Hälften',
    zones: Object.freeze([
      Object.freeze({ id: 'top', label: 'Oben', x: 0, y: 0, w: 1, h: 0.5 }),
      Object.freeze({ id: 'bottom', label: 'Unten', x: 0, y: 0.5, w: 1, h: 0.5 })
    ])
  })
});

function clamp01(v) {
  const n = Number(v);
  if (!Number.isFinite(n)) return 0;
  if (n < 0) return 0;
  if (n > 1) return 1;
  return n;
}

function resolveZones(layoutId) {
  if (Array.isArray(layoutId)) return layoutId;
  if (layoutId && typeof layoutId === 'object' && Array.isArray(layoutId.zones)) {
    return layoutId.zones;
  }
  const key = typeof layoutId === 'string' ? layoutId : 'halves';
  const preset = SNAP_LAYOUTS[key] || SNAP_LAYOUTS.halves;
  return preset.zones;
}

/**
 * Converts a normalized layout's zones into exact integer pixel rectangles
 * strictly clamped inside `workArea` (never overlapping the DeskPulse Taskbar).
 *
 * Uses uniform outer margin `gap` and exact inter-zone spacing `gap`:
 *   splitCoord(n) = origin + gap / 2 + n * (span - gap)
 *
 * @param {{ x?: number, y?: number, width: number, height: number }} workArea
 * @param {string | { zones: Array }} layoutId
 * @param {number} [gap=8]
 * @returns {Array<{ id: string, index: number, label: string, x: number, y: number, width: number, height: number, norm: { x: number, y: number, w: number, h: number } }>}
 */
function computeZoneRects(workArea, layoutId = 'halves', gap = 8) {
  if (!workArea || !Number.isFinite(Number(workArea.width)) || !Number.isFinite(Number(workArea.height))) {
    return [];
  }

  const wx = Math.round(Number(workArea.x) || 0);
  const wy = Math.round(Number(workArea.y) || 0);
  const ww = Math.max(1, Math.round(Number(workArea.width)));
  const wh = Math.max(1, Math.round(Number(workArea.height)));

  // Cap gap safely so even small monitors always retain usable zone dimensions
  const maxSafeGap = Math.max(0, Math.floor(Math.min(ww, wh) / 8));
  const rawGap = Number.isFinite(Number(gap)) ? Math.round(Number(gap)) : 8;
  const g = Math.max(0, Math.min(rawGap, maxSafeGap));
  const halfFloor = Math.floor(g / 2);
  const halfCeil = Math.ceil(g / 2);
  const halfExact = g / 2;

  const zones = resolveZones(layoutId);
  const eps = 1e-6;

  const mapStart = (origin, span, n) => {
    if (n <= eps) return origin + g;
    const split = origin + Math.round(halfExact + n * (span - g));
    return split + halfFloor;
  };

  const mapEnd = (origin, span, n) => {
    if (n >= 1 - eps) return origin + span - g;
    const split = origin + Math.round(halfExact + n * (span - g));
    return split - halfCeil;
  };

  return zones.map((zone, idx) => {
    const nx = clamp01(zone.x);
    const ny = clamp01(zone.y);
    const nw = clamp01(zone.w);
    const nh = clamp01(zone.h);
    const nx2 = clamp01(nx + nw);
    const ny2 = clamp01(ny + nh);

    const left = Math.max(wx, Math.min(wx + ww - 1, mapStart(wx, ww, nx)));
    const top = Math.max(wy, Math.min(wy + wh - 1, mapStart(wy, wh, ny)));
    const right = Math.max(left + 1, Math.min(wx + ww, mapEnd(wx, ww, nx2)));
    const bottom = Math.max(top + 1, Math.min(wy + wh, mapEnd(wy, wh, ny2)));

    return {
      id: zone.id || `zone-${idx + 1}`,
      index: idx + 1,
      label: zone.label || `Zone ${idx + 1}`,
      x: left,
      y: top,
      width: right - left,
      height: bottom - top,
      norm: { x: nx, y: ny, w: nw, h: nh }
    };
  });
}

/**
 * Snaps a Win32 window (`hwnd`) cleanly to exact physical screen coordinates `physRect`:
 * - Per-Monitor V2 DPI aware so mixed-DPI multi-monitor coordinates never shift.
 * - Restores maximized or minimized windows via `ShowWindowAsync(h, SW_RESTORE)` before moving.
 * - Compensates invisible Windows 10/11 DWM shadow borders (`DWMWA_EXTENDED_FRAME_BOUNDS` vs `GetWindowRect`)
 *   so snapped windows sit flush to zone edges with zero 7px shadow gap.
 * - Re-checks DWM frame bounds once after moving in case the window crossed to a monitor with a different DPI.
 *
 * @param {number | bigint | string} hwnd
 * @param {{ x: number, y: number, width: number, height: number }} physRect
 * @param {{ activate?: boolean, timeoutMs?: number }} [options]
 * @returns {Promise<{ ok: boolean, hwnd?: number, targetRect?: object, appliedRect?: object, borderInset?: object, error?: string }>}
 */
function snapWindowToRect(hwnd, physRect, options = {}) {
  const numHwnd = typeof hwnd === 'bigint' ? Number(hwnd) : Number(hwnd);
  if (!Number.isSafeInteger(numHwnd) || numHwnd === 0) {
    return Promise.resolve({ ok: false, error: 'Invalid HWND' });
  }
  if (
    !physRect ||
    !Number.isFinite(Number(physRect.x)) ||
    !Number.isFinite(Number(physRect.y)) ||
    !Number.isFinite(Number(physRect.width)) ||
    !Number.isFinite(Number(physRect.height))
  ) {
    return Promise.resolve({ ok: false, error: 'Invalid target rectangle' });
  }

  const targetX = Math.round(Number(physRect.x));
  const targetY = Math.round(Number(physRect.y));
  const targetW = Math.max(80, Math.round(Number(physRect.width)));
  const targetH = Math.max(60, Math.round(Number(physRect.height)));
  const activate = options.activate !== false;
  const timeoutMs = Number.isFinite(Number(options.timeoutMs)) ? Math.max(1500, Number(options.timeoutMs)) : 6000;

  const ps = `
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
using System.Threading;

public class DeskPulseSnapper {
  private const int SW_RESTORE = 9;
  private const int DWMWA_EXTENDED_FRAME_BOUNDS = 9;
  private const uint SWP_NOZORDER = 0x0004;
  private const uint SWP_NOACTIVATE = 0x0010;
  private const uint SWP_SHOWWINDOW = 0x0040;
  private const uint SWP_NOOWNERZORDER = 0x0200;
  private const uint SWP_ASYNCWINDOWPOS = 0x4000;

  [StructLayout(LayoutKind.Sequential)]
  public struct RECT {
    public int Left;
    public int Top;
    public int Right;
    public int Bottom;
  }

  [DllImport("user32.dll")] private static extern bool SetProcessDpiAwarenessContext(IntPtr dpiContext);
  [DllImport("user32.dll")] private static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] private static extern bool IsWindow(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern bool IsZoomed(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern bool IsIconic(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern bool ShowWindowAsync(IntPtr hWnd, int nCmdShow);
  [DllImport("user32.dll", SetLastError = true)] private static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
  [DllImport("user32.dll", SetLastError = true)] private static extern bool SetWindowPos(IntPtr hWnd, IntPtr hWndInsertAfter, int X, int Y, int cx, int cy, uint uFlags);
  [DllImport("user32.dll")] private static extern bool AllowSetForegroundWindow(int dwProcessId);
  [DllImport("user32.dll")] private static extern bool BringWindowToTop(IntPtr hWnd);
  [DllImport("user32.dll")] private static extern bool SetForegroundWindow(IntPtr hWnd);
  [DllImport("dwmapi.dll")] private static extern int DwmGetWindowAttribute(IntPtr hwnd, int dwAttribute, out RECT pvAttribute, int cbAttribute);

  private static void EnsureDpiAware() {
    try { SetProcessDpiAwarenessContext(new IntPtr(-4)); }
    catch { try { SetProcessDPIAware(); } catch {} }
  }

  private static void MeasureInvisibleBorder(IntPtr hWnd, out int padL, out int padT, out int padR, out int padB) {
    padL = 0; padT = 0; padR = 0; padB = 0;
    RECT winRc;
    if (!GetWindowRect(hWnd, out winRc)) return;
    RECT frameRc;
    int hr = DwmGetWindowAttribute(hWnd, DWMWA_EXTENDED_FRAME_BOUNDS, out frameRc, Marshal.SizeOf(typeof(RECT)));
    if (hr != 0) return;
    if ((frameRc.Right - frameRc.Left) <= 0 || (frameRc.Bottom - frameRc.Top) <= 0) return;

    int l = frameRc.Left - winRc.Left;
    int t = frameRc.Top - winRc.Top;
    int r = winRc.Right - frameRc.Right;
    int b = winRc.Bottom - frameRc.Bottom;

    // Clamp to sane Win10/11 shadow inset range (0..32px)
    padL = (l > 0 && l <= 32) ? l : 0;
    padT = (t > 0 && t <= 32) ? t : 0;
    padR = (r > 0 && r <= 32) ? r : 0;
    padB = (b > 0 && b <= 32) ? b : 0;
  }

  public static string Snap(long rawHwnd, int x, int y, int w, int h, bool activate) {
    EnsureDpiAware();
    IntPtr hWnd = new IntPtr(rawHwnd);
    if (hWnd == IntPtr.Zero || !IsWindow(hWnd)) {
      return "{\\"ok\\":false,\\"error\\":\\"Window not found\\"}";
    }

    // Restore maximized or minimized windows first so SetWindowPos and DWM frame bounds are accurate
    if (IsZoomed(hWnd) || IsIconic(hWnd)) {
      ShowWindowAsync(hWnd, SW_RESTORE);
      for (int i = 0; i < 12; i++) {
        Thread.Sleep(15);
        if (!IsZoomed(hWnd) && !IsIconic(hWnd)) break;
      }
    }

    int padL, padT, padR, padB;
    MeasureInvisibleBorder(hWnd, out padL, out padT, out padR, out padB);

    int adjX = x - padL;
    int adjY = y - padT;
    int adjW = Math.Max(80, w + padL + padR);
    int adjH = Math.Max(60, h + padT + padB);

    uint flags = SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_SHOWWINDOW | (activate ? 0u : SWP_NOACTIVATE);
    bool moved = SetWindowPos(hWnd, IntPtr.Zero, adjX, adjY, adjW, adjH, flags);
    if (!moved) {
      // Fallback for hung/async windows
      moved = SetWindowPos(hWnd, IntPtr.Zero, adjX, adjY, adjW, adjH, flags | SWP_ASYNCWINDOWPOS);
    }

    // Re-measure once after move in case window crossed onto a monitor with a different DPI scaling
    int padL2, padT2, padR2, padB2;
    MeasureInvisibleBorder(hWnd, out padL2, out padT2, out padR2, out padB2);
    if (padL2 != padL || padT2 != padT || padR2 != padR || padB2 != padB) {
      padL = padL2; padT = padT2; padR = padR2; padB = padB2;
      adjX = x - padL;
      adjY = y - padT;
      adjW = Math.Max(80, w + padL + padR);
      adjH = Math.Max(60, h + padT + padB);
      SetWindowPos(hWnd, IntPtr.Zero, adjX, adjY, adjW, adjH, flags);
    }

    if (activate) {
      try {
        AllowSetForegroundWindow(-1);
        BringWindowToTop(hWnd);
        SetForegroundWindow(hWnd);
      } catch {}
    }

    return string.Format(
      "{{\\"ok\\":{0},\\"appliedRect\\":{{\\"x\\":{1},\\"y\\":{2},\\"width\\":{3},\\"height\\":{4}}},\\"borderInset\\":{{\\"left\\":{5},\\"top\\":{6},\\"right\\":{7},\\"bottom\\":{8}}}}}",
      moved ? "true" : "false", adjX, adjY, adjW, adjH, padL, padT, padR, padB
    );
  }
}
"@
[DeskPulseSnapper]::Snap(${numHwnd}, ${targetX}, ${targetY}, ${targetW}, ${targetH}, ${activate ? '$true' : '$false'})
`;

  return new Promise((resolve) => {
    execFile(
      'powershell.exe',
      ['-NoProfile', '-NonInteractive', '-WindowStyle', 'Hidden', '-Command', ps],
      { windowsHide: true, timeout: timeoutMs, maxBuffer: 1024 * 1024 },
      (err, stdout) => {
        if (err) {
          resolve({ ok: false, hwnd: numHwnd, error: err.message });
          return;
        }
        const out = String(stdout || '').trim();
        try {
          const parsed = JSON.parse(out);
          resolve({
            ...parsed,
            hwnd: numHwnd,
            targetRect: { x: targetX, y: targetY, width: targetW, height: targetH }
          });
        } catch {
          resolve({
            ok: false,
            hwnd: numHwnd,
            error: out || 'Unexpected PowerShell output'
          });
        }
      }
    );
  });
}

module.exports = {
  SNAP_LAYOUTS,
  computeZoneRects,
  snapWindowToRect
};
