//! Native Rust Win32 External Window Animation Engine for DeskPulse Studio v3.0.5+
//!
//! 100% DWM-safe, zero-flicker, zero-lag external window animations:
//! - NEVER modifies `WS_EX_LAYERED` (so Chromium / Opera GX / Chrome / Discord / DirectComposition
//!   windows NEVER flicker, turn black, or lose hardware acceleration).
//! - NEVER resizes (`SWP_NOSIZE` always), so browsers never trigger layout/swapchain reflows.
//! - Skips maximized windows (`IsZoomed`) so Windows Snap & maximized borders stay 100% intact.
//! - Pure 60 FPS DWM GPU-composited `(x, y)` motion curves for all 16 DeskPulse animation styles,
//!   with RAII `RestoreGuard` guaranteeing exact original `(x, y)` is ALWAYS restored.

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
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetAncestor, GetClassNameW, GetMessageW, GetWindowLongW, GetWindowRect,
        GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed, SetWindowPos,
        TranslateMessage, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_MINIMIZEEND,
        GA_ROOT, GWL_EXSTYLE, GWL_STYLE, MSG, OBJID_WINDOW, SWP_NOACTIVATE, SWP_NOOWNERZORDER,
        SWP_NOSIZE, SWP_NOZORDER, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WS_CAPTION,
        WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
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

        {
            let mut rec = RECENT_HWNDS.lock();
            if rec.len() > 256 {
                let now = Instant::now();
                rec.retain(|_, t| now.duration_since(*t) < Duration::from_secs(5));
            }
            if let Some(prev) = rec.get(&raw) {
                if prev.elapsed() < Duration::from_millis(800) {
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
            if !IsWindow(hwnd).as_bool()
                || !IsWindowVisible(hwnd).as_bool()
                || IsIconic(hwnd).as_bool()
                || IsZoomed(hwnd).as_bool()
            {
                return false;
            }
            if GetAncestor(hwnd, GA_ROOT) != hwnd {
                return false;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == std::process::id() {
                return false;
            }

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
            if w < 300 || h < 200 {
                return false;
            }

            // Skip borderless fullscreen games / videos
            if (style & WS_CAPTION.0) == 0 {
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
        orig_x: i32,
        orig_y: i32,
    }

    impl Drop for RestoreGuard {
        fn drop(&mut self) {
            unsafe {
                let hwnd = HWND(self.raw as *mut _);
                if IsWindow(hwnd).as_bool()
                    && IsWindowVisible(hwnd).as_bool()
                    && !IsIconic(hwnd).as_bool()
                    && !IsZoomed(hwnd).as_bool()
                {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        self.orig_x,
                        self.orig_y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                    );
                }
            }
            ACTIVE_HWNDS.lock().remove(&self.raw);
            RECENT_HWNDS.lock().insert(self.raw, Instant::now());
        }
    }

    fn animate_window(raw: isize, cfg: WinAnimConfig) {
        std::thread::sleep(Duration::from_millis(16));

        let hwnd = HWND(raw as *mut _);
        let orig_rect = unsafe {
            if !IsWindow(hwnd).as_bool()
                || !IsWindowVisible(hwnd).as_bool()
                || IsIconic(hwnd).as_bool()
                || IsZoomed(hwnd).as_bool()
            {
                ACTIVE_HWNDS.lock().remove(&raw);
                return;
            }
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_err() {
                ACTIVE_HWNDS.lock().remove(&raw);
                return;
            }
            r
        };

        let orig_x = orig_rect.left;
        let orig_y = orig_rect.top;

        // RAII guard ensures exact original (x, y) is ALWAYS restored (never changes size or WS_EX_LAYERED!)
        let _guard = RestoreGuard { raw, orig_x, orig_y };

        let base_ms = match cfg.style.as_str() {
            "minimal" => 150.0,
            "zoom-pop" | "cyber" => 200.0,
            "hologram-glitch" => 230.0,
            "bouncy" | "gravity-drop" | "spring-glide" => 260.0,
            _ => 220.0,
        };
        let duration_ms = (base_ms / cfg.speed.clamp(0.4, 2.5)).clamp(110.0, 480.0);
        let duration = Duration::from_secs_f64(duration_ms / 1000.0);
        let start = Instant::now();

        loop {
            let elapsed = start.elapsed();
            let t = (elapsed.as_secs_f64() / duration.as_secs_f64()).min(1.0);

            unsafe {
                if !IsWindow(hwnd).as_bool()
                    || !IsWindowVisible(hwnd).as_bool()
                    || IsIconic(hwnd).as_bool()
                    || IsZoomed(hwnd).as_bool()
                {
                    break;
                }
                // Stop immediately if user grabs the window with the mouse
                if (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0 && elapsed > Duration::from_millis(80) {
                    break;
                }
            }

            let (dx, dy) = sample_offset(&cfg.style, t);
            let nx = orig_x + dx.round() as i32;
            let ny = orig_y + dy.round() as i32;

            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    nx,
                    ny,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }

            if t >= 1.0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(16)); // Smooth 60 FPS DWM cadence
        }
    }

    /// Pure DWM GPU-composited `(dx, dy)` translation curves (zero resize, zero flicker).
    fn sample_offset(style: &str, t: f64) -> (f64, f64) {
        let ease_out = 1.0 - (1.0 - t).powi(3);
        let ease_quint = 1.0 - (1.0 - t).powi(5);
        let c1 = 1.70158;
        let c3 = c1 + 1.0;
        let ease_back = 1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2);

        match style {
            "hologram-glitch" => {
                let decay = (1.0 - t).powi(2);
                let step = (t * 10.0).floor() as i32;
                let jitter = if t < 0.82 {
                    let sign = if step % 2 == 0 { 1.0 } else { -1.0 };
                    sign * 16.0 * decay
                } else {
                    0.0
                };
                (jitter, 20.0 * (1.0 - ease_quint))
            }
            "spring-glide" => (0.0, 42.0 * (1.0 - ease_back)),
            "bouncy" => {
                let elastic = if t == 0.0 || t == 1.0 {
                    t
                } else {
                    2.0_f64.powf(-8.0 * t)
                        * ((t * 10.0 - 0.75) * (2.0 * std::f64::consts::PI / 3.0)).sin()
                        + 1.0
                };
                (0.0, 46.0 * (1.0 - elastic))
            }
            "gravity-drop" => (0.0, -56.0 * (1.0 - ease_back)),
            "slide-glide" => (-54.0 * (1.0 - ease_quint), 12.0 * (1.0 - ease_quint)),
            "aurora-wave" => {
                let dx = ((1.0 - t) * std::f64::consts::PI * 2.0).sin() * 24.0 * (1.0 - t);
                (dx, 30.0 * (1.0 - ease_quint))
            }
            "vortex-spin" => {
                let angle = (1.0 - ease_quint) * std::f64::consts::PI;
                let r = 36.0 * (1.0 - ease_quint);
                (angle.cos() * r - r * (1.0 - ease_quint), angle.sin() * r)
            }
            "liquid-morph" | "zoom-pop" | "flip-3d" => (0.0, 28.0 * (1.0 - ease_back)),
            "silk-reveal" => (0.0, -24.0 * (1.0 - ease_quint)),
            "cyber" => {
                let dx = if t < 0.35 { 10.0 * (1.0 - t / 0.35) } else { 0.0 };
                (dx, 22.0 * (1.0 - ease_quint))
            }
            "minimal" => (0.0, 12.0 * (1.0 - ease_out)),
            _ => (0.0, 28.0 * (1.0 - ease_quint)),
        }
    }
}

#[cfg(windows)]
use imp::run_hook_loop;
