//! Native Rust Win32 0-Double Layered DIB Window Animator for DeskPulse Studio
//!
//! Eliminates BOTH missing triggers AND double-window ghost animations:
//! - Suppresses Windows' stock minimize/restore animation via `SPI_SETANIMATION`
//!   while active, and always restores the original `iMinAnimate` value when
//!   disabled or on `shutdown_window_animator()`.
//! - Hooks `EVENT_OBJECT_SHOW`, `EVENT_SYSTEM_MINIMIZEEND`, `EVENT_OBJECT_UNCLOAKED`,
//!   and `EVENT_SYSTEM_MINIMIZESTART` (keeps `EVENT_SYSTEM_FOREGROUND` unhooked so
//!   plain focus switches never animate).
//! - Clears `RECENT_HWNDS` immediately on `EVENT_SYSTEM_MINIMIZESTART` and uses a
//!   350ms debounce so rapid minimize/restore cycles always animate.
//! - Polls candidate windows up to 80ms (every 4ms) on the worker thread until
//!   `!IsIconic && !cloaked && rect.w >= 300 && rect.left > -20000`.
//! - Captures a crisp 1-frame 32-bit DIB snapshot via `PrintWindow(PW_RENDERFULLCONTENT)`
//!   (with `BitBlt` fallback from `GetWindowDC`), forces opaque alpha = 255, hides the
//!   real target solely via `WS_EX_LAYERED` + `LWA_ALPHA = 0` guarded by a panic-safe
//!   RAII `TargetHideGuard` (never `SW_HIDE`, never resizing, aborts cleanly if access
//!   is denied e.g. elevated windows), and renders all 16 styles at 60–120 FPS onto a
//!   topmost click-through layered overlay via `UpdateLayeredWindow` + `HALFTONE` `StretchBlt`.

use once_cell::sync::Lazy;
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, AtomicU64, Ordering};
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
static CURRENT_ANIM_HWND: AtomicIsize = AtomicIsize::new(0);
static HOOK_THREAD_ID: AtomicU32 = AtomicU32::new(0);
static ORIG_MIN_ANIMATE: AtomicI32 = AtomicI32::new(-1);
static STOCK_SUPPRESSED: AtomicBool = AtomicBool::new(false);

pub fn update_config(enabled: bool, style: &str, speed: f64) {
    let active = enabled && style != "off";
    {
        let mut cfg = CONFIG.write();
        cfg.enabled = active;
        cfg.style = style.to_string();
        cfg.speed = speed.clamp(0.4, 2.5);
    }
    if !active {
        ANIM_GEN.fetch_add(1, Ordering::SeqCst);
        #[cfg(windows)]
        imp::restore_stock_min_animate();
    } else {
        #[cfg(windows)]
        imp::suppress_stock_min_animate();
    }
}

#[cfg(windows)]
pub fn start_window_animator() {
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    if CONFIG.read().enabled {
        imp::suppress_stock_min_animate();
    }
    std::thread::Builder::new()
        .name("deskpulse-win-anim-hook".into())
        .spawn(|| {
            imp::run_hook_loop();
        })
        .ok();
}

#[cfg(not(windows))]
pub fn start_window_animator() {}

#[cfg(windows)]
pub fn shutdown_window_animator() {
    ANIM_GEN.fetch_add(1, Ordering::SeqCst);
    imp::restore_stock_min_animate();
    let tid = HOOK_THREAD_ID.load(Ordering::SeqCst);
    if tid != 0 {
        imp::post_quit_to_hook(tid);
    }
}

#[cfg(not(windows))]
pub fn shutdown_window_animator() {}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use std::sync::mpsc::{self, Sender};
    use windows::core::w;
    use windows::Win32::Foundation::{
        GetLastError, SetLastError, BOOL, COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
        POINT, RECT, SIZE, WIN32_ERROR, WPARAM,
    };
    use windows::Win32::Graphics::Dwm::{
        DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
        DWMWA_TRANSITIONS_FORCEDISABLED,
    };
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC,
        GetMonitorInfoW, GetWindowDC, MonitorFromWindow, ReleaseDC, SelectObject, SetBrushOrgEx,
        SetStretchBltMode, StretchBlt, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER,
        BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HALFTONE, HBITMAP, HDC, HGDIOBJ, MONITORINFO,
        MONITOR_DEFAULTTONEAREST, SRCCOPY,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetAncestor,
        GetClassNameW, GetLayeredWindowAttributes, GetMessageW, GetWindowLongW, GetWindowRect,
        GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed, PostThreadMessageW,
        RegisterClassW, SetLayeredWindowAttributes, SetWindowLongW, ShowWindow,
        SystemParametersInfoW, TranslateMessage, UpdateLayeredWindow, ANIMATIONINFO,
        EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_MINIMIZEEND,
        EVENT_SYSTEM_MINIMIZESTART, GA_ROOT, GWL_EXSTYLE, GWL_STYLE, HTTRANSPARENT,
        LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, MA_NOACTIVATE, MSG, OBJID_WINDOW,
        SPI_GETANIMATION, SPI_SETANIMATION, SW_HIDE, SW_SHOWNOACTIVATE,
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, ULW_ALPHA, WINEVENT_OUTOFCONTEXT,
        WINEVENT_SKIPOWNPROCESS, WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_QUIT,
        WNDCLASSW, WS_CAPTION, WS_CHILD, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    // PrintWindow lives in user32.dll (Win32_Storage_Xps is not enabled in Cargo.toml).
    #[link(name = "user32")]
    extern "system" {
        fn PrintWindow(hwnd: HWND, hdcblt: HDC, nflags: u32) -> BOOL;
    }

    const PW_RENDERFULLCONTENT: u32 = 0x0000_0002;
    const DEBOUNCE_DURATION: Duration = Duration::from_millis(350);
    const POLL_MAX_WAIT: Duration = Duration::from_millis(80);
    const POLL_INTERVAL: Duration = Duration::from_millis(4);
    const MAX_CAPTURE_DIM: i32 = 8192;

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

    pub fn post_quit_to_hook(tid: u32) {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }

    fn ensure_orig_min_animate() {
        if ORIG_MIN_ANIMATE.load(Ordering::SeqCst) >= 0 {
            return;
        }
        unsafe {
            let mut ai = ANIMATIONINFO {
                cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32,
                iMinAnimate: 0,
            };
            if SystemParametersInfoW(
                SPI_GETANIMATION,
                ai.cbSize,
                Some(&mut ai as *mut ANIMATIONINFO as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
            {
                let _ = ORIG_MIN_ANIMATE.compare_exchange(
                    -1,
                    ai.iMinAnimate,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                );
            }
        }
    }

    pub fn suppress_stock_min_animate() {
        ensure_orig_min_animate();
        if STOCK_SUPPRESSED.swap(true, Ordering::SeqCst) {
            return;
        }
        unsafe {
            let mut ai = ANIMATIONINFO {
                cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32,
                iMinAnimate: 0,
            };
            let _ = SystemParametersInfoW(
                SPI_SETANIMATION,
                ai.cbSize,
                Some(&mut ai as *mut ANIMATIONINFO as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
    }

    pub fn restore_stock_min_animate() {
        if !STOCK_SUPPRESSED.swap(false, Ordering::SeqCst) {
            return;
        }
        let orig = ORIG_MIN_ANIMATE.load(Ordering::SeqCst);
        if orig < 0 {
            return;
        }
        unsafe {
            let mut ai = ANIMATIONINFO {
                cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32,
                iMinAnimate: orig,
            };
            let _ = SystemParametersInfoW(
                SPI_SETANIMATION,
                ai.cbSize,
                Some(&mut ai as *mut ANIMATIONINFO as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
    }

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
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn create_overlay_window() -> Option<HWND> {
        unsafe {
            let hmod = GetModuleHandleW(None).ok()?;
            let hinstance = HINSTANCE(hmod.0);
            let class_name = w!("DeskPulseDwmAnimOverlay");

            let wc = WNDCLASSW {
                lpfnWndProc: Some(overlay_wnd_proc),
                hInstance: hinstance,
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let ex_style = WS_EX_LAYERED
                | WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST
                | WS_EX_TRANSPARENT
                | WS_EX_NOACTIVATE;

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

            // Disable Windows' own DWM show/hide fade transitions on the overlay for instant 0-ghosting handoff.
            let disable_transitions: u32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                &disable_transitions as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );

            let _ = ShowWindow(hwnd, SW_HIDE);
            Some(hwnd)
        }
    }

    pub fn run_hook_loop() {
        let tid = unsafe { GetCurrentThreadId() };
        HOOK_THREAD_ID.store(tid, Ordering::SeqCst);

        let overlay = match create_overlay_window() {
            Some(h) => h,
            None => {
                HOOK_THREAD_ID.store(0, Ordering::SeqCst);
                restore_stock_min_animate();
                STARTED.store(false, Ordering::SeqCst);
                return;
            }
        };
        OVERLAY_HWND.store(overlay.0 as isize, Ordering::SeqCst);

        let (tx, rx) = mpsc::channel::<AnimRequest>();
        *ANIM_TX.lock() = Some(tx);

        // Single dedicated animation worker thread owns the overlay & destination DIB exclusively
        // so concurrent events never race and rapid app switches cancel cleanly in <8ms.
        let _ = std::thread::Builder::new()
            .name("deskpulse-win-anim-worker".into())
            .spawn(move || {
                let mut dst_surface: Option<DibSurface> = None;
                let mut last_dirty: Option<(i32, i32, i32, i32)> = None;
                while let Ok(mut req) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        req = newer;
                    }
                    if ANIM_GEN.load(Ordering::Acquire) != req.gen {
                        continue;
                    }
                    animate_window_layered(req, &mut dst_surface, &mut last_dirty);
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
                EVENT_SYSTEM_MINIMIZESTART,
                EVENT_SYSTEM_MINIMIZESTART,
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

            for h in [h1, h2, h3, h4] {
                if !h.is_invalid() {
                    let _ = UnhookWinEvent(h);
                }
            }

            *ANIM_TX.lock() = None;
            OVERLAY_HWND.store(0, Ordering::SeqCst);
            let _ = DestroyWindow(overlay);
        }

        restore_stock_min_animate();
        HOOK_THREAD_ID.store(0, Ordering::SeqCst);
        STARTED.store(false, Ordering::SeqCst);
    }

    unsafe extern "system" fn win_event_proc(
        _hook: HWINEVENTHOOK,
        event: u32,
        hwnd: HWND,
        id_object: i32,
        id_child: i32,
        _event_thread: u32,
        _event_time: u32,
    ) {
        if id_object != OBJID_WINDOW.0 || id_child != 0 || hwnd.0.is_null() {
            return;
        }
        let raw = hwnd.0 as isize;
        if raw == OVERLAY_HWND.load(Ordering::Relaxed) {
            return;
        }

        // Immediately clear debounce on minimize start so restoring even 150ms later ALWAYS animates.
        if event == EVENT_SYSTEM_MINIMIZESTART {
            RECENT_HWNDS.lock().remove(&raw);
            return;
        }

        let cfg = CONFIG.read().clone();
        if !cfg.enabled || cfg.style == "off" {
            return;
        }

        // Avoid cancelling or duplicating an animation already playing for this exact window.
        if raw == CURRENT_ANIM_HWND.load(Ordering::Relaxed) {
            return;
        }

        {
            let mut rec = RECENT_HWNDS.lock();
            if rec.len() > 256 {
                let now = Instant::now();
                rec.retain(|_, t| now.duration_since(*t) < Duration::from_secs(5));
            }
            if let Some(prev) = rec.get(&raw) {
                if prev.elapsed() < DEBOUNCE_DURATION {
                    return;
                }
            }
        }

        if !is_candidate_window(hwnd) {
            return;
        }

        // Do NOT reject transiently iconic, cloaked, or off-screen (-32000) windows here;
        // the worker thread polls up to 80ms for them to settle. However, if a window is
        // already visible, uncloaked, not iconic, and on-screen but smaller than 300x200
        // (e.g. a tooltip/dropdown), skip it so it doesn't abort a running animation.
        if IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() && !is_cloaked(hwnd) {
            if let Some(r) = get_visible_window_rect(hwnd) {
                let w = r.right - r.left;
                let h = r.bottom - r.top;
                if r.left > -20000 && (w < 300 || h < 200) {
                    return;
                }
            }
        }

        let gen = ANIM_GEN.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(tx) = ANIM_TX.lock().as_ref() {
            let _ = tx.send(AnimRequest {
                target_raw: raw,
                gen,
                cfg,
            });
        }
    }

    fn is_cloaked(hwnd: HWND) -> bool {
        unsafe {
            let mut cloaked: u32 = 0;
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut c_void,
                std::mem::size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
        }
    }

    fn get_visible_window_rect(hwnd: HWND) -> Option<RECT> {
        unsafe {
            let mut rect = RECT::default();
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut rect as *mut RECT as *mut c_void,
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

    /// Fast, non-transient window eligibility check safe to run inside `win_event_proc`.
    fn is_candidate_window(hwnd: HWND) -> bool {
        unsafe {
            if !IsWindow(hwnd).as_bool() {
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

            true
        }
    }

    fn is_borderless_fullscreen(hwnd: HWND, rect: RECT) -> bool {
        unsafe {
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            if (style & WS_CAPTION.0) != 0 || IsZoomed(hwnd).as_bool() {
                return false;
            }
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                let w = rect.right - rect.left;
                let h = rect.bottom - rect.top;
                let mw = mi.rcMonitor.right - mi.rcMonitor.left;
                let mh = mi.rcMonitor.bottom - mi.rcMonitor.top;
                return w >= mw - 4 && h >= mh - 4;
            }
            false
        }
    }

    /// Top-down 32-bit BGRA DIB section owned via RAII.
    struct DibSurface {
        hdc: HDC,
        hbmp: HBITMAP,
        old_obj: HGDIOBJ,
        bits: *mut u32,
        w: i32,
        h: i32,
    }

    impl DibSurface {
        fn new(w: i32, h: i32) -> Option<Self> {
            if w <= 0 || h <= 0 || w > MAX_CAPTURE_DIM || h > MAX_CAPTURE_DIM {
                return None;
            }
            let _ = (w as usize).checked_mul(h as usize)?;
            unsafe {
                let screen_dc = GetDC(HWND::default());
                if screen_dc.0.is_null() {
                    return None;
                }
                let hdc = CreateCompatibleDC(screen_dc);
                if hdc.0.is_null() {
                    let _ = ReleaseDC(HWND::default(), screen_dc);
                    return None;
                }

                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w,
                        biHeight: -h, // top-down DIB
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };

                let mut raw_bits: *mut c_void = std::ptr::null_mut();
                let hbmp = match CreateDIBSection(
                    screen_dc,
                    &bmi,
                    DIB_RGB_COLORS,
                    &mut raw_bits,
                    HANDLE::default(),
                    0,
                ) {
                    Ok(b) if !b.0.is_null() && !raw_bits.is_null() => b,
                    _ => {
                        let _ = DeleteDC(hdc);
                        let _ = ReleaseDC(HWND::default(), screen_dc);
                        return None;
                    }
                };
                let _ = ReleaseDC(HWND::default(), screen_dc);

                let old_obj = SelectObject(hdc, HGDIOBJ(hbmp.0));
                Some(Self {
                    hdc,
                    hbmp,
                    old_obj,
                    bits: raw_bits as *mut u32,
                    w,
                    h,
                })
            }
        }

        fn clear_rect(&mut self, rect: (i32, i32, i32, i32)) {
            let x0 = rect.0.clamp(0, self.w) as usize;
            let y0 = rect.1.clamp(0, self.h) as usize;
            let x1 = rect.2.clamp(0, self.w) as usize;
            let y1 = rect.3.clamp(0, self.h) as usize;
            if x1 <= x0 || y1 <= y0 {
                return;
            }
            let stride = self.w as usize;
            let span = x1 - x0;
            unsafe {
                let slice = std::slice::from_raw_parts_mut(self.bits, stride * (self.h as usize));
                for y in y0..y1 {
                    let start = y * stride + x0;
                    slice[start..start + span].fill(0);
                }
            }
        }

        fn force_alpha_opaque_rect(&mut self, rect: (i32, i32, i32, i32)) {
            let x0 = rect.0.clamp(0, self.w) as usize;
            let y0 = rect.1.clamp(0, self.h) as usize;
            let x1 = rect.2.clamp(0, self.w) as usize;
            let y1 = rect.3.clamp(0, self.h) as usize;
            if x1 <= x0 || y1 <= y0 {
                return;
            }
            let stride = self.w as usize;
            unsafe {
                let slice = std::slice::from_raw_parts_mut(self.bits, stride * (self.h as usize));
                for y in y0..y1 {
                    let row = y * stride;
                    for px in &mut slice[row + x0..row + x1] {
                        *px |= 0xFF00_0000;
                    }
                }
            }
        }

        fn force_all_opaque(&mut self) {
            let len = (self.w as usize) * (self.h as usize);
            unsafe {
                let slice = std::slice::from_raw_parts_mut(self.bits, len);
                for px in slice {
                    *px |= 0xFF00_0000;
                }
            }
        }
    }

    impl Drop for DibSurface {
        fn drop(&mut self) {
            unsafe {
                if !self.old_obj.0.is_null() {
                    let _ = SelectObject(self.hdc, self.old_obj);
                }
                if !self.hbmp.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(self.hbmp.0));
                }
                if !self.hdc.0.is_null() {
                    let _ = DeleteDC(self.hdc);
                }
            }
        }
    }

    struct CapturedWindow {
        surface: DibSurface,
        crop_x: i32,
        crop_y: i32,
        crop_w: i32,
        crop_h: i32,
    }

    fn capture_window_dib(target: HWND, visible_rect: RECT) -> Option<CapturedWindow> {
        unsafe {
            let mut wr = RECT::default();
            let wr_ok = GetWindowRect(target, &mut wr).is_ok()
                && wr.right > wr.left
                && wr.bottom > wr.top;
            let cap_rect = if wr_ok { wr } else { visible_rect };
            let cap_w = cap_rect.right - cap_rect.left;
            let cap_h = cap_rect.bottom - cap_rect.top;
            let mut surface = DibSurface::new(cap_w, cap_h)?;

            let mut captured = PrintWindow(target, surface.hdc, PW_RENDERFULLCONTENT).as_bool();
            if !captured {
                let win_dc = GetWindowDC(target);
                if !win_dc.0.is_null() {
                    captured = BitBlt(surface.hdc, 0, 0, cap_w, cap_h, win_dc, 0, 0, SRCCOPY).is_ok();
                    let _ = ReleaseDC(target, win_dc);
                }
            }
            if !captured {
                return None;
            }

            // Chromium / DirectComposition windows sometimes leave alpha = 0 in PrintWindow DIBs.
            surface.force_all_opaque();

            // Crop to DWMWA_EXTENDED_FRAME_BOUNDS so the snapshot aligns pixel-for-pixel with the real window.
            let (crop_x, crop_y, crop_w, crop_h) = if wr_ok
                && visible_rect.left >= wr.left
                && visible_rect.top >= wr.top
                && visible_rect.right <= wr.right
                && visible_rect.bottom <= wr.bottom
            {
                (
                    visible_rect.left - wr.left,
                    visible_rect.top - wr.top,
                    visible_rect.right - visible_rect.left,
                    visible_rect.bottom - visible_rect.top,
                )
            } else {
                (0, 0, cap_w, cap_h)
            };

            if crop_w <= 0 || crop_h <= 0 {
                return None;
            }

            Some(CapturedWindow {
                surface,
                crop_x,
                crop_y,
                crop_w,
                crop_h,
            })
        }
    }

    /// Strict panic-safe RAII guard for the real target window's temporary transparency.
    /// Always restores alpha = 255 (or prior layered attributes) and original `GWL_EXSTYLE`.
    struct TargetHideGuard {
        target: HWND,
        orig_ex_style: i32,
        had_layered: bool,
        orig_cr: COLORREF,
        orig_alpha: u8,
        orig_flags: LAYERED_WINDOW_ATTRIBUTES_FLAGS,
    }

    impl TargetHideGuard {
        fn hide(target: HWND) -> Option<Self> {
            unsafe {
                let orig_ex_style = GetWindowLongW(target, GWL_EXSTYLE);
                let had_layered = (orig_ex_style as u32 & WS_EX_LAYERED.0) != 0;

                let mut orig_cr = COLORREF(0);
                let mut orig_alpha = 255u8;
                let mut orig_flags = LWA_ALPHA;

                if had_layered {
                    // If the window uses UpdateLayeredWindow rather than SetLayeredWindowAttributes,
                    // GetLayeredWindowAttributes fails — abort safely without touching it.
                    if GetLayeredWindowAttributes(
                        target,
                        Some(&mut orig_cr),
                        Some(&mut orig_alpha),
                        Some(&mut orig_flags),
                    )
                    .is_err()
                    {
                        return None;
                    }
                } else {
                    SetLastError(WIN32_ERROR(0));
                    let prev = SetWindowLongW(
                        target,
                        GWL_EXSTYLE,
                        orig_ex_style | WS_EX_LAYERED.0 as i32,
                    );
                    if prev == 0 && GetLastError().0 != 0 {
                        return None;
                    }
                }

                if SetLayeredWindowAttributes(target, COLORREF(0), 0, LWA_ALPHA).is_err() {
                    if !had_layered {
                        let _ = SetWindowLongW(target, GWL_EXSTYLE, orig_ex_style);
                    }
                    return None;
                }

                Some(Self {
                    target,
                    orig_ex_style,
                    had_layered,
                    orig_cr,
                    orig_alpha,
                    orig_flags,
                })
            }
        }
    }

    impl Drop for TargetHideGuard {
        fn drop(&mut self) {
            unsafe {
                if IsWindow(self.target).as_bool() {
                    if self.had_layered {
                        let _ = SetLayeredWindowAttributes(
                            self.target,
                            self.orig_cr,
                            self.orig_alpha,
                            self.orig_flags,
                        );
                    } else {
                        let _ = SetLayeredWindowAttributes(self.target, COLORREF(0), 255, LWA_ALPHA);
                        let _ = SetWindowLongW(self.target, GWL_EXSTYLE, self.orig_ex_style);
                    }
                }
            }
        }
    }

    /// Strict RAII guard: always hides the overlay and clears CURRENT_ANIM_HWND on exit/panic.
    struct OverlayGuard {
        overlay: HWND,
        target_raw: isize,
    }

    impl Drop for OverlayGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = ShowWindow(self.overlay, SW_HIDE);
            }
            CURRENT_ANIM_HWND.compare_exchange(
                self.target_raw,
                0,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ).ok();
            RECENT_HWNDS.lock().insert(self.target_raw, Instant::now());
        }
    }

    fn poll_window_ready(req: &AnimRequest, target: HWND) -> Option<RECT> {
        let deadline = Instant::now() + POLL_MAX_WAIT;
        loop {
            if ANIM_GEN.load(Ordering::Acquire) != req.gen {
                return None;
            }
            unsafe {
                if !IsWindow(target).as_bool() {
                    return None;
                }
                if IsWindowVisible(target).as_bool()
                    && !IsIconic(target).as_bool()
                    && !is_cloaked(target)
                {
                    if let Some(rect) = get_visible_window_rect(target) {
                        let w = rect.right - rect.left;
                        let h = rect.bottom - rect.top;
                        if w >= 300 && h >= 200 && rect.left > -20000 {
                            return Some(rect);
                        }
                    }
                }
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    fn animate_window_layered(
        req: AnimRequest,
        dst_surface_slot: &mut Option<DibSurface>,
        last_dirty: &mut Option<(i32, i32, i32, i32)>,
    ) {
        let overlay_raw = OVERLAY_HWND.load(Ordering::Acquire);
        if overlay_raw == 0 {
            return;
        }
        let overlay = HWND(overlay_raw as *mut c_void);
        let target = HWND(req.target_raw as *mut c_void);

        let mut target_rect = match poll_window_ready(&req, target) {
            Some(r) => r,
            None => return,
        };

        // Re-check debounce after polling so back-to-back events for the same window stay coalesced.
        {
            let rec = RECENT_HWNDS.lock();
            if let Some(prev) = rec.get(&req.target_raw) {
                if prev.elapsed() < DEBOUNCE_DURATION {
                    return;
                }
            }
        }

        if is_borderless_fullscreen(target, target_rect) {
            return;
        }

        let mon_rect = unsafe {
            let hmon = MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
                return;
            }
            let mr = mi.rcMonitor;

            // Clamp maximized windows to monitor bounds so DWM frame overshoot doesn't shift center.
            if IsZoomed(target).as_bool() {
                target_rect.left = target_rect.left.max(mr.left);
                target_rect.top = target_rect.top.max(mr.top);
                target_rect.right = target_rect.right.min(mr.right);
                target_rect.bottom = target_rect.bottom.min(mr.bottom);
            }
            if target_rect.right <= target_rect.left || target_rect.bottom <= target_rect.top {
                return;
            }
            mr
        };

        let mon_w = mon_rect.right - mon_rect.left;
        let mon_h = mon_rect.bottom - mon_rect.top;
        if mon_w <= 0 || mon_h <= 0 {
            return;
        }

        // Capture a crisp 1-frame 32-bit DIB of the real window before hiding it.
        let captured = match capture_window_dib(target, target_rect) {
            Some(c) => c,
            None => return,
        };

        // Abort before hiding if a newer request arrived during capture.
        if ANIM_GEN.load(Ordering::Acquire) != req.gen {
            return;
        }

        // Ensure reusable monitor-sized destination DIB exists.
        let need_alloc = match dst_surface_slot.as_ref() {
            Some(s) => s.w != mon_w || s.h != mon_h,
            None => true,
        };
        if need_alloc {
            *dst_surface_slot = DibSurface::new(mon_w, mon_h);
            *last_dirty = None;
        }
        let dst = match dst_surface_slot.as_mut() {
            Some(s) => s,
            None => return,
        };

        CURRENT_ANIM_HWND.store(req.target_raw, Ordering::SeqCst);
        RECENT_HWNDS.lock().insert(req.target_raw, Instant::now());

        // Declare OverlayGuard BEFORE TargetHideGuard so Rust drops TargetHideGuard FIRST
        // (reveals real window at 100% alpha), then drops OverlayGuard (hides overlay).
        let overlay_guard = OverlayGuard {
            overlay,
            target_raw: req.target_raw,
        };

        // Hide real target safely; abort cleanly without ghosting if SetWindowLongW/LWA fails (e.g. Admin window).
        let target_guard = match TargetHideGuard::hide(target) {
            Some(g) => g,
            None => return,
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

        let pt_dst = POINT {
            x: mon_rect.left,
            y: mon_rect.top,
        };
        let pt_src = POINT { x: 0, y: 0 };
        let win_size = SIZE {
            cx: mon_w,
            cy: mon_h,
        };

        let mut render_frame = |t: f64| -> bool {
            let (sx, sy, dx, dy, opacity) = sample_transform(&req.cfg.style, t);
            let cur_w = (base_w * sx).max(8.0).round() as i32;
            let cur_h = (base_h * sy).max(8.0).round() as i32;
            let dst_x = (cx - cur_w as f64 * 0.5 + dx).round() as i32;
            let dst_y = (cy - cur_h as f64 * 0.5 + dy).round() as i32;

            if let Some(prev) = last_dirty.take() {
                dst.clear_rect(prev);
            }

            let clamped = (
                dst_x.max(0),
                dst_y.max(0),
                (dst_x + cur_w).min(mon_w),
                (dst_y + cur_h).min(mon_h),
            );

            unsafe {
                let _ = SetStretchBltMode(dst.hdc, HALFTONE);
                let _ = SetBrushOrgEx(dst.hdc, 0, 0, None);
                let ok = StretchBlt(
                    dst.hdc,
                    dst_x,
                    dst_y,
                    cur_w,
                    cur_h,
                    captured.surface.hdc,
                    captured.crop_x,
                    captured.crop_y,
                    captured.crop_w,
                    captured.crop_h,
                    SRCCOPY,
                )
                .as_bool();
                if !ok {
                    return false;
                }
            }

            // GDI StretchBlt(HALFTONE) may clear alpha bytes — re-stamp opaque alpha inside drawn rect
            // so SourceConstantAlpha drives exact hardware premultiplied fading in UpdateLayeredWindow.
            dst.force_alpha_opaque_rect(clamped);
            *last_dirty = Some(clamped);

            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: opacity,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };

            unsafe {
                UpdateLayeredWindow(
                    overlay,
                    HDC::default(),
                    Some(&pt_dst),
                    Some(&win_size),
                    dst.hdc,
                    Some(&pt_src),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                )
                .is_ok()
            }
        };

        // Prime frame 0 before showing overlay to guarantee zero flash.
        if !render_frame(0.0) {
            drop(target_guard);
            drop(overlay_guard);
            return;
        }
        unsafe {
            let _ = ShowWindow(overlay, SW_SHOWNOACTIVATE);
        }

        let start = Instant::now();
        let mut completed = false;
        loop {
            std::thread::sleep(Duration::from_millis(8)); // 60–120 FPS tight cadence

            // Abort cleanly in <8ms if user switched to another window or disabled animations.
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
            if !render_frame(t) {
                break;
            }
            if t >= 1.0 {
                completed = true;
                break;
            }
        }

        if completed {
            let _ = render_frame(1.0);
        }

        // Exact handoff order: reveal real target at 100% alpha FIRST, then hide overlay.
        drop(target_guard);
        drop(overlay_guard);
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
