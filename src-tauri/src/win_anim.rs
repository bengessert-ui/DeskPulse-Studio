//! Native Rust Win32 DWM Live Thumbnail GPU Overlay Animator for DeskPulse Studio
//!
//! 100% GPU-composited, zero-flicker, zero-lag external window animations:
//! - Works seamlessly on BOTH maximized (`IsZoomed`) AND normal windows (Opera GX, Chrome,
//!   Discord, Explorer, Spotify, VS Code, etc.).
//! - NEVER modifies `WS_EX_LAYERED` on external windows and NEVER resizes them (`SetWindowPos`
//!   is never called on external windows!), so Chromium / DirectComposition apps have 0ms lag
//!   and 0 flicker.
//! - Uses a single reusable, hidden, borderless, click-through, topmost transparent glass
//!   overlay (`DwmExtendFrameIntoClientArea(-1)` + `BLACK_BRUSH`) with `DwmRegisterThumbnail`
//!   and `DwmUpdateThumbnailProperties` at 60–120 FPS.
//! - Hooks `EVENT_OBJECT_SHOW`, `EVENT_SYSTEM_MINIMIZEEND`, `EVENT_OBJECT_UNCLOAKED`, and
//!   `EVENT_SYSTEM_FOREGROUND`.
//! - Strict RAII `OverlayGuard` guarantees `DwmUnregisterThumbnail` + `ShowWindow(SW_HIDE)`
//!   always run on completion, cancellation, or early exit.

use once_cell::sync::Lazy;
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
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
static RECENT_HWNDS: Lazy<Mutex<HashMap<isize, Instant>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static ANIM_GEN: AtomicU64 = AtomicU64::new(0);
static OVERLAY_HWND: AtomicIsize = AtomicIsize::new(0);

pub fn update_config(enabled: bool, style: &str, speed: f64) {
    let active = enabled && style != "off";
    let mut cfg = CONFIG.write();
    cfg.enabled = active;
    cfg.style = style.to_string();
    cfg.speed = speed.clamp(0.4, 2.5);
    if !active {
        ANIM_GEN.fetch_add(1, Ordering::SeqCst);
    }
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
    use std::sync::mpsc::{self, Sender};
    use windows::core::w;
    use windows::Win32::Foundation::{BOOL, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Dwm::{
        DwmExtendFrameIntoClientArea, DwmGetWindowAttribute, DwmRegisterThumbnail,
        DwmSetWindowAttribute, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties, DWMWA_CLOAKED,
        DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_TRANSITIONS_FORCEDISABLED, DWM_THUMBNAIL_PROPERTIES,
        DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
    };
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, EndPaint, FillRect, GetMonitorInfoW, GetStockObject, MonitorFromWindow,
        BLACK_BRUSH, HBRUSH, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
    use windows::Win32::UI::Controls::MARGINS;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetAncestor,
        GetClassNameW, GetMessageW, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
        IsIconic, IsWindow, IsWindowVisible, IsZoomed, RegisterClassW, SetWindowPos, ShowWindow,
        TranslateMessage, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND,
        EVENT_SYSTEM_MINIMIZEEND, GA_ROOT, GWL_EXSTYLE, GWL_STYLE, HTTRANSPARENT, HWND_TOPMOST,
        MA_NOACTIVATE, MSG, OBJID_WINDOW, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SW_HIDE,
        SW_SHOWNOACTIVATE, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_ERASEBKGND,
        WM_MOUSEACTIVATE, WM_NCHITTEST, WM_PAINT, WNDCLASSW, WS_CAPTION, WS_CHILD,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    const OVERLAY_CLASS_NAME: &str = "DeskPulseDwmAnimOverlay";

    const SKIP_CLASSES: &[&str] = &[
        OVERLAY_CLASS_NAME,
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

    struct AnimRequest {
        target_raw: isize,
        gen: u64,
        cfg: WinAnimConfig,
    }

    static ANIM_TX: Lazy<Mutex<Option<Sender<AnimRequest>>>> = Lazy::new(|| Mutex::new(None));

    unsafe extern "system" fn overlay_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                if !hdc.0.is_null() {
                    let black = HBRUSH(GetStockObject(BLACK_BRUSH).0);
                    let _ = FillRect(hdc, &ps.rcPaint, black);
                }
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn create_overlay_window() -> Option<HWND> {
        unsafe {
            let hmod = GetModuleHandleW(None).ok()?;
            let hinstance = HINSTANCE(hmod.0);
            let class_name = w!("DeskPulseDwmAnimOverlay");
            let black_brush = HBRUSH(GetStockObject(BLACK_BRUSH).0);

            let wc = WNDCLASSW {
                lpfnWndProc: Some(overlay_wnd_proc),
                hInstance: hinstance,
                hbrBackground: black_brush,
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let ex_style =
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE;

            let hwnd = CreateWindowExW(
                ex_style,
                class_name,
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                hinstance,
                None,
            )
            .ok()?;

            // Extend DWM glass frame across entire client area so BLACK_BRUSH renders 100% transparent
            // outside the DWM thumbnail's rcDestination while preserving crisp GPU thumbnail opacity.
            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

            // Disable Windows' own DWM show/hide fade transitions on the overlay for instant 0-ghosting handoff.
            let disable_transitions: u32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                &disable_transitions as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );

            let _ = ShowWindow(hwnd, SW_HIDE);
            Some(hwnd)
        }
    }

    pub fn run_hook_loop() {
        let overlay = match create_overlay_window() {
            Some(h) => h,
            None => return,
        };
        OVERLAY_HWND.store(overlay.0 as isize, Ordering::SeqCst);

        let (tx, rx) = mpsc::channel::<AnimRequest>();
        *ANIM_TX.lock() = Some(tx);

        // Single dedicated GPU animation worker thread owns the overlay lifecycle exclusively
        // so concurrent events never race and rapid app switches cancel cleanly in <8ms.
        let _ = std::thread::Builder::new()
            .name("deskpulse-win-anim-worker".into())
            .spawn(move || {
                while let Ok(mut req) = rx.recv() {
                    // Drain any superseded requests queued before we start
                    while let Ok(newer) = rx.try_recv() {
                        req = newer;
                    }
                    if ANIM_GEN.load(Ordering::Acquire) != req.gen {
                        continue;
                    }
                    animate_window_dwm(req);
                }
            });

        unsafe {
            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            let h1 = SetWinEventHook(
                EVENT_OBJECT_SHOW,
                EVENT_OBJECT_SHOW,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            );
            let h2 = SetWinEventHook(
                EVENT_SYSTEM_MINIMIZEEND,
                EVENT_SYSTEM_MINIMIZEEND,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            );
            let h3 = SetWinEventHook(
                EVENT_OBJECT_UNCLOAKED,
                EVENT_OBJECT_UNCLOAKED,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            );
            let h4 = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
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
            if !h4.is_invalid() {
                let _ = UnhookWinEvent(h4);
            }

            *ANIM_TX.lock() = None;
            OVERLAY_HWND.store(0, Ordering::SeqCst);
            let _ = DestroyWindow(overlay);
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
        if raw == OVERLAY_HWND.load(Ordering::Relaxed) {
            return;
        }

        {
            let mut rec = RECENT_HWNDS.lock();
            if rec.len() > 256 {
                let now = Instant::now();
                rec.retain(|_, t| now.duration_since(*t) < Duration::from_secs(5));
            }
            if let Some(prev) = rec.get(&raw) {
                if prev.elapsed() < Duration::from_millis(900) {
                    return;
                }
            }
        }

        if !is_animatable_window(hwnd) {
            return;
        }

        RECENT_HWNDS.lock().insert(raw, Instant::now());

        let gen = ANIM_GEN.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(tx) = ANIM_TX.lock().as_ref() {
            let _ = tx.send(AnimRequest {
                target_raw: raw,
                gen,
                cfg,
            });
        }
    }

    fn get_visible_window_rect(hwnd: HWND) -> Option<RECT> {
        unsafe {
            let mut rect = RECT::default();
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut rect as *mut RECT as *mut _,
                std::mem::size_of::<RECT>() as u32,
            )
            .is_ok()
                && rect.right > rect.left
                && rect.bottom > rect.top
            {
                return Some(rect);
            }
            if GetWindowRect(hwnd, &mut rect).is_ok()
                && rect.right > rect.left
                && rect.bottom > rect.top
            {
                return Some(rect);
            }
            None
        }
    }

    fn is_animatable_window(hwnd: HWND) -> bool {
        unsafe {
            // Note: Do NOT skip IsZoomed — maximized windows (Opera GX, Discord, Explorer,
            // Chrome, Spotify, etc.) are fully animated via the GPU DWM live thumbnail overlay!
            if !IsWindow(hwnd).as_bool()
                || !IsWindowVisible(hwnd).as_bool()
                || IsIconic(hwnd).as_bool()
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

            let rect = match get_visible_window_rect(hwnd) {
                Some(r) => r,
                None => return false,
            };
            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            if w < 300 || h < 200 {
                return false;
            }

            // Skip borderless fullscreen games / videos (no WS_CAPTION AND !IsZoomed AND covers full monitor)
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

    /// Strict RAII guard: ALWAYS unregisters the DWM thumbnail and hides the overlay window
    /// on completion, cancellation, error, or panic so the overlay can never get stuck on screen.
    struct OverlayGuard {
        overlay: HWND,
        thumb: isize,
        target_raw: isize,
    }

    impl Drop for OverlayGuard {
        fn drop(&mut self) {
            unsafe {
                if self.thumb != 0 {
                    let _ = DwmUnregisterThumbnail(self.thumb);
                }
                let _ = ShowWindow(self.overlay, SW_HIDE);
            }
            RECENT_HWNDS.lock().insert(self.target_raw, Instant::now());
        }
    }

    fn animate_window_dwm(req: AnimRequest) {
        let overlay_raw = OVERLAY_HWND.load(Ordering::Acquire);
        if overlay_raw == 0 {
            return;
        }
        let overlay = HWND(overlay_raw as *mut _);
        let target = HWND(req.target_raw as *mut _);

        let (mon_rect, target_rect) = unsafe {
            if !IsWindow(target).as_bool()
                || !IsWindowVisible(target).as_bool()
                || IsIconic(target).as_bool()
            {
                return;
            }
            let mut tr = match get_visible_window_rect(target) {
                Some(r) => r,
                None => return,
            };

            let hmon = MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
                return;
            }
            let mr = mi.rcMonitor;

            // Clamp maximized windows to monitor bounds so DWM frame overshoot doesn't shift center
            if IsZoomed(target).as_bool() {
                tr.left = tr.left.max(mr.left);
                tr.top = tr.top.max(mr.top);
                tr.right = tr.right.min(mr.right);
                tr.bottom = tr.bottom.min(mr.bottom);
            }
            if tr.right <= tr.left || tr.bottom <= tr.top {
                return;
            }
            (mr, tr)
        };

        let mon_w = mon_rect.right - mon_rect.left;
        let mon_h = mon_rect.bottom - mon_rect.top;
        if mon_w <= 0 || mon_h <= 0 {
            return;
        }

        // Position overlay over the target window's monitor while still hidden
        unsafe {
            let _ = SetWindowPos(
                overlay,
                HWND_TOPMOST,
                mon_rect.left,
                mon_rect.top,
                mon_w,
                mon_h,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }

        let thumb = match unsafe { DwmRegisterThumbnail(overlay, target) } {
            Ok(t) if t != 0 => t,
            _ => return,
        };

        let _guard = OverlayGuard {
            overlay,
            thumb,
            target_raw: req.target_raw,
        };

        let base_left = (target_rect.left - mon_rect.left) as f64;
        let base_top = (target_rect.top - mon_rect.top) as f64;
        let base_w = (target_rect.right - target_rect.left) as f64;
        let base_h = (target_rect.bottom - target_rect.top) as f64;
        let cx = base_left + base_w * 0.5;
        let cy = base_top + base_h * 0.5;

        let base_ms = match req.cfg.style.as_str() {
            "minimal" => 170.0,
            "zoom-pop" | "cyber" => 220.0,
            "hologram-glitch" | "flip-3d" => 250.0,
            "bouncy" | "gravity-drop" | "spring-glide" | "vortex-spin" => 290.0,
            _ => 240.0,
        };
        let duration_ms = (base_ms / req.cfg.speed.clamp(0.4, 2.5)).clamp(110.0, 520.0);
        let duration = Duration::from_secs_f64(duration_ms / 1000.0);

        let update_frame = |t: f64| -> bool {
            let (sx, sy, dx, dy, opacity) = sample_transform(&req.cfg.style, t);
            let cur_w = (base_w * sx).max(8.0);
            let cur_h = (base_h * sy).max(8.0);
            let rc_dest = RECT {
                left: (cx - cur_w * 0.5 + dx).round() as i32,
                top: (cy - cur_h * 0.5 + dy).round() as i32,
                right: (cx + cur_w * 0.5 + dx).round() as i32,
                bottom: (cy + cur_h * 0.5 + dy).round() as i32,
            };

            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION
                    | DWM_TNP_OPACITY
                    | DWM_TNP_VISIBLE
                    | DWM_TNP_SOURCECLIENTAREAONLY,
                rcDestination: rc_dest,
                rcSource: RECT::default(),
                opacity,
                fVisible: BOOL(1),
                fSourceClientAreaOnly: BOOL(0),
            };
            unsafe { DwmUpdateThumbnailProperties(thumb, &props).is_ok() }
        };

        // Prime frame 0 before revealing the overlay to guarantee zero flash
        if !update_frame(0.0) {
            return;
        }
        unsafe {
            let _ = ShowWindow(overlay, SW_SHOWNOACTIVATE);
        }

        let start = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(8)); // 60–120 FPS DWM GPU cadence

            // Abort cleanly in <8ms if user switched to another window or disabled animations
            if ANIM_GEN.load(Ordering::Acquire) != req.gen {
                break;
            }
            unsafe {
                if !IsWindow(target).as_bool()
                    || !IsWindowVisible(target).as_bool()
                    || IsIconic(target).as_bool()
                {
                    break;
                }
            }

            let t = (start.elapsed().as_secs_f64() / duration.as_secs_f64()).min(1.0);
            if !update_frame(t) {
                break;
            }
            if t >= 1.0 {
                break;
            }
        }
    }

    /// Returns `(scale_x, scale_y, dx, dy, opacity_0_255)` for all 16 DeskPulse animation styles.
    /// Every curve converges cleanly to `(1.0, 1.0, 0.0, 0.0, 255)` at `t = 1.0`.
    fn sample_transform(style: &str, t: f64) -> (f64, f64, f64, f64, u8) {
        let t = t.clamp(0.0, 1.0);
        let ease_out = 1.0 - (1.0 - t).powi(3);
        let ease_quint = 1.0 - (1.0 - t).powi(5);
        let c1 = 1.70158;
        let c3 = c1 + 1.0;
        let ease_back = 1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2);

        let lerp = |a: f64, b: f64, k: f64| a + (b - a) * k;
        let op = |v: f64| v.clamp(0.0, 255.0).round() as u8;

        match style {
            "fluid" => {
                let s = lerp(0.90, 1.0, ease_quint);
                let dy = 38.0 * (1.0 - ease_quint);
                (s, s, 0.0, dy, op(lerp(20.0, 255.0, ease_out)))
            }
            "spring-glide" => {
                let s = lerp(0.86, 1.0, ease_back);
                let dy = 74.0 * (1.0 - ease_back);
                (s, s, 0.0, dy, op(lerp(45.0, 255.0, ease_out)))
            }
            "bouncy" => {
                let elastic = if t <= 0.0 || t >= 1.0 {
                    t
                } else {
                    2.0_f64.powf(-8.5 * t)
                        * ((t * 10.0 - 0.75) * (2.0 * std::f64::consts::PI / 3.0)).sin()
                        + 1.0
                };
                let squash = (1.0 - t).powi(2) * (t * std::f64::consts::PI * 3.0).sin() * 0.07;
                let sx = lerp(0.84, 1.0, elastic) + squash;
                let sy = lerp(0.84, 1.0, elastic) - squash;
                let dy = 70.0 * (1.0 - elastic);
                (sx, sy, 0.0, dy, op(lerp(55.0, 255.0, ease_out)))
            }
            "liquid-morph" => {
                let wave = (t * std::f64::consts::PI * 2.0).sin() * (1.0 - t).powi(2);
                let sx = lerp(1.12, 1.0, ease_quint) - wave * 0.08;
                let sy = lerp(0.76, 1.0, ease_quint) + wave * 0.10;
                let dy = 34.0 * (1.0 - ease_quint);
                (sx, sy, 0.0, dy, op(lerp(30.0, 255.0, ease_out)))
            }
            "glass-bloom" => {
                let s = lerp(0.82, 1.0, ease_quint);
                let dy = 20.0 * (1.0 - ease_quint);
                (s, s, 0.0, dy, op(lerp(0.0, 255.0, ease_out)))
            }
            "gravity-drop" => {
                let dy = -115.0 * (1.0 - ease_back);
                let impact = if t > 0.55 && t < 0.95 {
                    ((t - 0.55) / 0.40 * std::f64::consts::PI).sin() * 0.055
                } else {
                    0.0
                };
                let sx = lerp(0.95, 1.0, ease_out) + impact;
                let sy = lerp(1.06, 1.0, ease_out) - impact;
                (sx, sy, 0.0, dy, op(lerp(50.0, 255.0, ease_out)))
            }
            "flip-3d" => {
                let sx = lerp(0.08, 1.0, ease_quint);
                let sy = lerp(0.86, 1.0, ease_out);
                let dy = 28.0 * (1.0 - ease_quint);
                (sx, sy, 0.0, dy, op(lerp(30.0, 255.0, ease_out)))
            }
            "vortex-spin" => {
                let rem = 1.0 - ease_quint;
                let angle = rem * std::f64::consts::PI * 1.5;
                let radius = 64.0 * rem;
                let dx = angle.cos() * radius - radius * rem;
                let dy = angle.sin() * radius;
                let twist = (angle * 2.0).sin() * 0.08 * rem;
                let s = lerp(0.64, 1.0, ease_quint);
                (s + twist, s - twist, dx, dy, op(lerp(20.0, 255.0, ease_out)))
            }
            "silk-reveal" => {
                let sx = lerp(0.94, 1.0, ease_quint);
                let sy = lerp(0.66, 1.0, ease_quint);
                let dy = -46.0 * (1.0 - ease_quint);
                (sx, sy, 0.0, dy, op(lerp(0.0, 255.0, ease_out)))
            }
            "hologram-glitch" => {
                let decay = (1.0 - t).powi(2);
                let step = (t * 14.0).floor() as i32;
                let (jitter_x, jitter_s, flick_op) = if t < 0.82 {
                    let sign = if step % 2 == 0 { 1.0 } else { -1.0 };
                    let jx = sign * 28.0 * decay;
                    let js = sign * 0.04 * decay;
                    let fo = if step % 3 == 0 { 135.0 } else { 230.0 };
                    (jx, js, fo)
                } else {
                    (0.0, 0.0, 255.0)
                };
                let sx = lerp(0.92, 1.0, ease_quint) + jitter_s;
                let sy = lerp(0.88, 1.0, ease_quint) - jitter_s;
                let dy = 24.0 * (1.0 - ease_quint);
                (sx, sy, jitter_x, dy, op(lerp(flick_op, 255.0, t)))
            }
            "aurora-wave" => {
                let rem = 1.0 - t;
                let wave = (rem * std::f64::consts::PI * 2.0).sin();
                let dx = wave * 54.0 * rem;
                let dy = 48.0 * (1.0 - ease_quint);
                let sx = lerp(0.88, 1.0, ease_quint) + wave * 0.04 * rem;
                let sy = lerp(0.88, 1.0, ease_quint) - wave * 0.04 * rem;
                (sx, sy, dx, dy, op(lerp(25.0, 255.0, ease_out)))
            }
            "zoom-pop" => {
                let s = lerp(0.76, 1.0, ease_back);
                (s, s, 0.0, 0.0, op(lerp(40.0, 255.0, ease_out)))
            }
            "slide-glide" => {
                let dx = -124.0 * (1.0 - ease_quint);
                let dy = 22.0 * (1.0 - ease_quint);
                let s = lerp(0.93, 1.0, ease_quint);
                (s, s, dx, dy, op(lerp(35.0, 255.0, ease_out)))
            }
            "cyber" => {
                let snap = if t < 0.30 {
                    1.0 - (t / 0.30)
                } else {
                    0.0
                };
                let dx = 76.0 * (1.0 - ease_quint) + snap * 14.0;
                let sx = lerp(1.08, 1.0, ease_quint);
                let sy = lerp(0.78, 1.0, ease_quint);
                (sx, sy, dx, 0.0, op(lerp(80.0, 255.0, ease_out)))
            }
            "minimal" => {
                let s = lerp(0.96, 1.0, ease_out);
                let dy = 14.0 * (1.0 - ease_out);
                (s, s, 0.0, dy, op(lerp(50.0, 255.0, ease_out)))
            }
            _ => {
                let s = lerp(0.90, 1.0, ease_quint);
                let dy = 36.0 * (1.0 - ease_quint);
                (s, s, 0.0, dy, op(lerp(25.0, 255.0, ease_out)))
            }
        }
    }
}

#[cfg(windows)]
use imp::run_hook_loop;
