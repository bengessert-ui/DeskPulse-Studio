//! Native Rust Win32 External Window Animation Engine for DeskPulse Studio v3.0.4+
//!
//! Hooks `EVENT_OBJECT_SHOW`, `EVENT_SYSTEM_MINIMIZEEND`, and `EVENT_OBJECT_UNCLOAKED`
//! via `SetWinEventHook` on a dedicated Win32 message-pump thread and animates external
//! Windows applications (Opera GX, Chrome, Discord, Explorer, Steam, VS Code, etc.)
//! at ~120 FPS using the user's selected `animationStyle` and `animationSpeed`.
//!
//! Safety guarantees:
//! - Never animates DeskPulse's own process, shell/desktop/taskbar windows, tooltips, menus,
//!   tiny popups (< 260x180), or exclusive fullscreen games/videos.
//! - Maximized windows (`IsZoomed`) NEVER change size (`SWP_NOSIZE`), so they never un-maximize.
//! - RAII `RestoreGuard` guarantees exact original `(x, y, w, h)` and original `GWL_EXSTYLE`
//!   (removing temporary `WS_EX_LAYERED` if added) are ALWAYS restored on completion or abort.

use once_cell::sync::Lazy;
use parking_lot::{Mutex, RwLock};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct WinAnimConfig {
    pub enabled: bool,
    pub style: String,
    pub speed: f64,
}

impl Default for WinAnimConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            style: "fluid".to_string(),
            speed: 1.0,
        }
    }
}

static CONFIG: Lazy<RwLock<WinAnimConfig>> = Lazy::new(|| RwLock::new(WinAnimConfig::default()));
static STARTED: AtomicBool = AtomicBool::new(false);
static ACTIVE_HWNDS: Lazy<Mutex<HashSet<isize>>> = Lazy::new(|| Mutex::new(HashSet::new()));
static RECENT_HWNDS: Lazy<Mutex<HashMap<isize, Instant>>> = Lazy::new(|| Mutex::new(HashMap::new()));

pub fn update_config(enabled: bool, style: &str, speed: f64) {
    let mut cfg = CONFIG.write();
    cfg.enabled = enabled && style != "off";
    cfg.style = style.to_string();
    cfg.speed = speed.clamp(0.4, 2.5);
}

#[cfg(windows)]
pub fn start_window_animator() {
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::Builder::new()
        .name("deskpulse-win-anim-hook".into())
        .spawn(|| {
            run_hook_loop();
        })
        .ok();
}

#[cfg(not(windows))]
pub fn start_window_animator() {}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::Win32::Foundation::{COLORREF, HWND, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetAncestor, GetClassNameW, GetMessageW, GetWindowLongW, GetWindowRect,
        GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed,
        SetLayeredWindowAttributes, SetWindowLongW, SetWindowPos, TranslateMessage,
        EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_MINIMIZEEND, GA_ROOT, GWL_EXSTYLE,
        GWL_STYLE, LWA_ALPHA, MSG, OBJID_WINDOW, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE,
        SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, WINEVENT_OUTOFCONTEXT,
        WINEVENT_SKIPOWNPROCESS, WS_CAPTION, WS_CHILD, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW,
    };

    const SKIP_CLASSES: &[&str] = &[
        "Progman",
        "WorkerW",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "NotifyIconOverflowWindow",
        "Windows.UI.Core.CoreWindow",
        "ForegroundStaging",
        "ApplicationManager_DesktopShellWindow",
        "Xaml_WindowedPopupClass",
        "XamlExplorerHostIslandWindow",
        "PopupHost",
        "TaskListThumbnailWnd",
        "MultitaskingViewFrame",
        "EdgeUiInputTopWndClass",
        "tooltips_class32",
        "SysShadow",
        "Auto-Suggest Dropdown",
        "#32768",
        "IME",
        "MSCTFIME UI",
    ];

    pub fn run_hook_loop() {
        unsafe {
            let h1 = SetWinEventHook(
                EVENT_OBJECT_SHOW,
                EVENT_OBJECT_SHOW,
                None,
                Some(win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            let h2 = SetWinEventHook(
                EVENT_SYSTEM_MINIMIZEEND,
                EVENT_SYSTEM_MINIMIZEEND,
                None,
                Some(win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            let h3 = SetWinEventHook(
                EVENT_OBJECT_UNCLOAKED,
                EVENT_OBJECT_UNCLOAKED,
                None,
                Some(win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            if !h1.is_invalid() {
                let _ = UnhookWinEvent(h1);
            }
            if !h2.is_invalid() {
                let _ = UnhookWinEvent(h2);
            }
            if !h3.is_invalid() {
                let _ = UnhookWinEvent(h3);
            }
        }
    }

    unsafe extern "system" fn win_event_proc(
        _hook: HWINEVENTHOOK,
        _event: u32,
        hwnd: HWND,
        id_object: i32,
        id_child: i32,
        _event_thread: u32,
        _event_time: u32,
    ) {
        if id_object != OBJID_WINDOW.0 || id_child != 0 || hwnd.0.is_null() {
            return;
        }
        let cfg = CONFIG.read().clone();
        if !cfg.enabled || cfg.style == "off" {
            return;
        }
        let raw = hwnd.0 as isize;

        // Fast debounce check before any Win32 inspection
        {
            let mut rec = RECENT_HWNDS.lock();
            if rec.len() > 256 {
                let now = Instant::now();
                rec.retain(|_, t| now.duration_since(*t) < Duration::from_secs(5));
            }
            if let Some(prev) = rec.get(&raw) {
                if prev.elapsed() < Duration::from_millis(650) {
                    return;
                }
            }
            if ACTIVE_HWNDS.lock().contains(&raw) {
                return;
            }
        }

        if !is_animatable_window(hwnd) {
            return;
        }

        // Claim this HWND for animation
        {
            let mut active = ACTIVE_HWNDS.lock();
            if !active.insert(raw) {
                return;
            }
            RECENT_HWNDS.lock().insert(raw, Instant::now());
        }

        std::thread::spawn(move || {
            animate_window(raw, cfg);
        });
    }

    fn is_animatable_window(hwnd: HWND) -> bool {
        unsafe {
            if !IsWindow(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return false;
            }
            // Must be a top-level root window
            if GetAncestor(hwnd, GA_ROOT) != hwnd {
                return false;
            }
            // Skip own process
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == std::process::id() {
                return false;
            }
            // Skip cloaked UWP background frames
            let mut cloaked: u32 = 0;
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut _,
                std::mem::size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
            {
                return false;
            }

            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if (style & WS_CHILD.0) != 0 {
                return false;
            }
            if (ex_style & WS_EX_TOOLWINDOW.0) != 0 || (ex_style & WS_EX_NOACTIVATE.0) != 0 {
                return false;
            }

            // Skip known system / shell / overlay classes
            let mut cls_buf = [0u16; 128];
            let cls_len = GetClassNameW(hwnd, &mut cls_buf) as usize;
            if cls_len > 0 {
                let cls = String::from_utf16_lossy(&cls_buf[..cls_len]);
                if SKIP_CLASSES.iter().any(|s| s.eq_ignore_ascii_case(&cls)) {
                    return false;
                }
            }

            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_err() {
                return false;
            }
            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            if w < 260 || h < 180 {
                return false;
            }

            // Skip borderless fullscreen games / videos (no caption & covers entire monitor)
            if (style & WS_CAPTION.0) == 0 && !IsZoomed(hwnd).as_bool() {
                let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                    let mw = mi.rcMonitor.right - mi.rcMonitor.left;
                    let mh = mi.rcMonitor.bottom - mi.rcMonitor.top;
                    if w >= mw - 4 && h >= mh - 4 {
                        return false;
                    }
                }
            }

            true
        }
    }

    struct RestoreGuard {
        raw: isize,
        orig_rect: RECT,
        orig_ex_style: i32,
        added_layered: bool,
        is_maximized: bool,
    }

    impl Drop for RestoreGuard {
        fn drop(&mut self) {
            unsafe {
                let hwnd = HWND(self.raw as *mut _);
                if IsWindow(hwnd).as_bool() && !IsIconic(hwnd).as_bool() {
                    let flags = SWP_NOZORDER
                        | SWP_NOACTIVATE
                        | SWP_NOOWNERZORDER
                        | if self.is_maximized { SWP_NOSIZE } else { Default::default() };
                    let w = (self.orig_rect.right - self.orig_rect.left).max(100);
                    let h = (self.orig_rect.bottom - self.orig_rect.top).max(80);
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        self.orig_rect.left,
                        self.orig_rect.top,
                        w,
                        h,
                        flags,
                    );
                    if self.added_layered {
                        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
                        let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, self.orig_ex_style);
                    }
                }
            }
            ACTIVE_HWNDS.lock().remove(&self.raw);
            RECENT_HWNDS.lock().insert(self.raw, Instant::now());
        }
    }

    fn animate_window(raw: isize, cfg: WinAnimConfig) {
        // Brief settle so newly created apps (Opera, Chrome, Discord) finish initial layout
        std::thread::sleep(Duration::from_millis(12));

        let hwnd = HWND(raw as *mut _);
        let (orig_rect, orig_ex_style, is_maximized) = unsafe {
            if !IsWindow(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                ACTIVE_HWNDS.lock().remove(&raw);
                return;
            }
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_err() {
                ACTIVE_HWNDS.lock().remove(&raw);
                return;
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
            let max = IsZoomed(hwnd).as_bool();
            (r, ex, max)
        };

        let orig_w = (orig_rect.right - orig_rect.left).max(200) as f64;
        let orig_h = (orig_rect.bottom - orig_rect.top).max(150) as f64;
        let orig_x = orig_rect.left as f64;
        let orig_y = orig_rect.top as f64;

        let already_layered = (orig_ex_style as u32 & WS_EX_LAYERED.0) != 0;
        let added_layered = if !already_layered {
            unsafe {
                let _ = SetWindowLongW(
                    hwnd,
                    GWL_EXSTYLE,
                    (orig_ex_style as u32 | WS_EX_LAYERED.0) as i32,
                );
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 15, LWA_ALPHA);
            }
            true
        } else {
            false
        };

        // RAII guard ensures exact position, size, and non-layered style are ALWAYS restored
        let _guard = RestoreGuard {
            raw,
            orig_rect,
            orig_ex_style,
            added_layered,
            is_maximized,
        };

        let base_ms = match cfg.style.as_str() {
            "minimal" => 210.0,
            "zoom-pop" | "cyber" => 260.0,
            "hologram-glitch" => 340.0,
            "bouncy" | "gravity-drop" | "spring-glide" => 360.0,
            "vortex-spin" | "flip-3d" | "liquid-morph" | "aurora-wave" => 340.0,
            _ => 290.0,
        };
        let duration_ms = (base_ms / cfg.speed.clamp(0.4, 2.5)).clamp(120.0, 750.0);
        let duration = Duration::from_secs_f64(duration_ms / 1000.0);
        let start = Instant::now();

        loop {
            let elapsed = start.elapsed();
            let t = (elapsed.as_secs_f64() / duration.as_secs_f64()).min(1.0);

            unsafe {
                if !IsWindow(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                    break;
                }
            }

            let (dx, dy, sx, sy, alpha) = sample_style(&cfg.style, t);

            let (x, y, w, h, flags) = if is_maximized {
                // Maximized windows: NEVER resize (keeps maximized state intact!)
                let nx = (orig_x + dx).round() as i32;
                let ny = (orig_y + dy).round() as i32;
                (
                    nx,
                    ny,
                    orig_w as i32,
                    orig_h as i32,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS,
                )
            } else {
                let nw = (orig_w * sx).max(160.0);
                let nh = (orig_h * sy).max(120.0);
                let nx = (orig_x + (orig_w - nw) * 0.5 + dx).round() as i32;
                let ny = (orig_y + (orig_h - nh) * 0.5 + dy).round() as i32;
                (
                    nx,
                    ny,
                    nw.round() as i32,
                    nh.round() as i32,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS,
                )
            };

            unsafe {
                let _ = SetWindowPos(hwnd, None, x, y, w, h, flags);
                if added_layered {
                    let a = (alpha.clamp(0.05, 1.0) * 255.0).round() as u8;
                    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), a, LWA_ALPHA);
                }
            }

            if t >= 1.0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(8)); // ~120 FPS
        }
        // `_guard` drops here and snaps exact final rect + restores GWL_EXSTYLE!
    }

    /// Returns `(dx, dy, scale_x, scale_y, alpha)` for `t in [0.0, 1.0]`.
    fn sample_style(style: &str, t: f64) -> (f64, f64, f64, f64, f64) {
        let ease_out = 1.0 - (1.0 - t).powi(3);
        let ease_quint = 1.0 - (1.0 - t).powi(5);
        // Back-out overshoot curve
        let c1 = 1.70158;
        let c3 = c1 + 1.0;
        let ease_back = 1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2);

        match style {
            "hologram-glitch" => {
                // Sci-Fi Hologram Glitch: sharp horizontal RGB-style jitter slices + flicker pulse + vertical scan
                let decay = (1.0 - t).powi(2);
                let step = (t * 14.0).floor();
                let jitter = if t < 0.85 {
                    let sign = if (step as i32) % 2 == 0 { 1.0 } else { -1.0 };
                    let amp = if (step as i32) % 3 == 0 { 28.0 } else { 14.0 };
                    sign * amp * decay
                } else {
                    0.0
                };
                let dy = 26.0 * (1.0 - ease_quint);
                let sx = 0.92 + 0.08 * ease_out;
                let sy = 0.88 + 0.12 * ease_out;
                let flicker = if t < 0.18 {
                    0.25
                } else if t < 0.30 {
                    0.85
                } else if t < 0.42 {
                    0.40
                } else if t < 0.56 {
                    0.95
                } else if t < 0.68 {
                    0.62
                } else {
                    0.75 + 0.25 * ((t - 0.68) / 0.32)
                };
                (jitter, dy, sx, sy, flicker)
            }
            "spring-glide" => {
                let dy = 56.0 * (1.0 - ease_back);
                let s = 0.90 + 0.10 * ease_back;
                (0.0, dy, s, s, ease_out)
            }
            "bouncy" => {
                // Elastic spring bounce
                let elastic = if t == 0.0 || t == 1.0 {
                    t
                } else {
                    2.0_f64.powf(-8.0 * t) * ((t * 10.0 - 0.75) * (2.0 * std::f64::consts::PI / 3.0)).sin() + 1.0
                };
                let dy = 64.0 * (1.0 - elastic);
                let s = 0.84 + 0.16 * elastic;
                (0.0, dy, s, s, (t * 2.2).min(1.0))
            }
            "liquid-morph" => {
                // Dynamic Island horizontal pill morph into full window
                let sx = 0.68 + 0.32 * ease_back;
                let sy = 0.76 + 0.24 * ease_quint;
                let dy = 34.0 * (1.0 - ease_quint);
                (0.0, dy, sx, sy, ease_out)
            }
            "glass-bloom" => {
                let s = 0.86 + 0.14 * ease_quint;
                (0.0, 12.0 * (1.0 - ease_quint), s, s, t.powf(0.65))
            }
            "gravity-drop" => {
                // Drops from above with subtle landing bounce
                let dy = -92.0 * (1.0 - ease_back);
                let s = 0.94 + 0.06 * ease_out;
                (0.0, dy, s, s, (t * 2.0).min(1.0))
            }
            "flip-3d" => {
                // Horizontal 3D perspective card unfold
                let sx = 0.42 + 0.58 * ease_back;
                let sy = 0.92 + 0.08 * ease_out;
                (0.0, 14.0 * (1.0 - ease_out), sx, sy, ease_out)
            }
            "vortex-spin" => {
                // Spiral orbital swoop into place
                let angle = (1.0 - ease_quint) * std::f64::consts::PI * 1.15;
                let radius = 58.0 * (1.0 - ease_quint);
                let dx = angle.cos() * radius - radius * (1.0 - ease_quint);
                let dy = angle.sin() * radius;
                let s = 0.80 + 0.20 * ease_back;
                (dx, dy, s, s, ease_out)
            }
            "silk-reveal" => {
                // Silky vertical curtain unfold
                let sy = 0.56 + 0.44 * ease_quint;
                let dy = -28.0 * (1.0 - ease_quint);
                (0.0, dy, 0.97 + 0.03 * ease_out, sy, ease_out)
            }
            "aurora-wave" => {
                let dx = ((1.0 - t) * std::f64::consts::PI * 2.0).sin() * 34.0 * (1.0 - t);
                let dy = 42.0 * (1.0 - ease_quint);
                let s = 0.92 + 0.08 * ease_out;
                (dx, dy, s, s, ease_out)
            }
            "zoom-pop" => {
                let s = 0.78 + 0.22 * ease_back;
                (0.0, 0.0, s, s, (t * 2.4).min(1.0))
            }
            "slide-glide" => {
                let dx = -76.0 * (1.0 - ease_quint);
                let dy = 18.0 * (1.0 - ease_quint);
                (dx, dy, 0.98 + 0.02 * ease_out, 0.98 + 0.02 * ease_out, ease_out)
            }
            "cyber" => {
                let s = 0.86 + 0.14 * ease_back;
                let dx = if t < 0.35 { 12.0 * (1.0 - t / 0.35) } else { 0.0 };
                let dy = 24.0 * (1.0 - ease_quint);
                let pulse = if t < 0.22 { 0.35 } else if t < 0.36 { 0.9 } else { 0.7 + 0.3 * t };
                (dx, dy, s, s, pulse)
            }
            "minimal" => {
                let dy = 16.0 * (1.0 - ease_out);
                (0.0, dy, 0.98 + 0.02 * ease_out, 0.98 + 0.02 * ease_out, ease_out)
            }
            _ => {
                // "fluid" default
                let dy = 38.0 * (1.0 - ease_quint);
                let s = 0.92 + 0.08 * ease_out;
                (0.0, dy, s, s, ease_out)
            }
        }
    }
}

#[cfg(windows)]
use imp::run_hook_loop;
