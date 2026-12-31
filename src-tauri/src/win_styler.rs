//! Native Windows 11 Global Window Styler for DeskPulse Studio
//!
//! Uses `DwmSetWindowAttribute` directly (zero DLL injection, zero admin required,
//! 100% reversible) to customize titlebar caption color, auto-contrast title text,
//! border color, corner radius preference, dark mode, and system backdrop (Mica,
//! Acrylic, Tabbed) on all external top-level windows.

#[derive(Debug, Clone)]
pub struct WinStyleConfig {
    pub enabled: bool,
    pub caption_mode: String,     // "default" | "theme" | "accent" | "custom"
    pub caption_color: String,    // "#RRGGBB"
    pub border_mode: String,      // "default" | "accent" | "custom" | "none"
    pub border_color: String,     // "#RRGGBB"
    pub corners: String,          // "default" | "round" | "small" | "square"
    pub backdrop: String,         // "default" | "mica" | "acrylic" | "tabbed"
    pub dark_mode: bool,
    pub theme_header_rgb: String, // "R, G, B"
    pub accent_hex: String,       // "#RRGGBB"
}

impl Default for WinStyleConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            caption_mode: "theme".to_string(),
            caption_color: "#1e293b".to_string(),
            border_mode: "accent".to_string(),
            border_color: "#38bdf8".to_string(),
            corners: "round".to_string(),
            backdrop: "default".to_string(),
            dark_mode: true,
            theme_header_rgb: "30, 41, 59".to_string(),
            accent_hex: "#38bdf8".to_string(),
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::WinStyleConfig;
    use once_cell::sync::Lazy;
    use parking_lot::RwLock;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMSBT_AUTO, DWMSBT_MAINWINDOW, DWMSBT_TABBEDWINDOW,
        DWMSBT_TRANSIENTWINDOW, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT,
        DWMWA_COLOR_NONE, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_TEXT_COLOR,
        DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT,
        DWMWCP_DONOTROUND, DWMWCP_ROUND, DWMWCP_ROUNDSMALL,
    };
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, EnumWindows, GetAncestor, GetClassNameW, GetMessageW, GetWindowLongW,
        GetWindowRect, GetWindowThreadProcessId, IsWindow, IsWindowVisible, IsZoomed,
        TranslateMessage, EVENT_OBJECT_CREATE, EVENT_OBJECT_SHOW, GA_ROOT, GWL_EXSTYLE, GWL_STYLE,
        MSG, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WS_CAPTION, WS_CHILD,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    static CONFIG: Lazy<RwLock<WinStyleConfig>> = Lazy::new(|| RwLock::new(WinStyleConfig::default()));
    static STARTED: AtomicBool = AtomicBool::new(false);

    const SKIP_CLASSES: &[&str] = &[
        "DeskPulseDwmAnimOverlay",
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

    pub fn start_window_styler() {
        if STARTED.swap(true, Ordering::SeqCst) {
            return;
        }
        std::thread::Builder::new()
            .name("deskpulse-win-styler-hook".into())
            .spawn(|| {
                run_hook_loop();
            })
            .ok();
    }

    pub fn update_config(cfg: WinStyleConfig) {
        let was_enabled = {
            let mut guard = CONFIG.write();
            let prev = guard.enabled;
            *guard = cfg.clone();
            prev
        };

        if cfg.enabled {
            apply_to_all_windows();
        } else if was_enabled {
            reset_all_windows();
        }
    }

    pub fn apply_to_all_windows() {
        let cfg = CONFIG.read().clone();
        if !cfg.enabled {
            return;
        }
        let cfg_ptr = &cfg as *const WinStyleConfig as isize;
        unsafe {
            let _ = EnumWindows(Some(enum_apply_proc), LPARAM(cfg_ptr));
        }
    }

    pub fn reset_all_windows() {
        unsafe {
            let _ = EnumWindows(Some(enum_reset_proc), LPARAM(0));
        }
    }

    fn run_hook_loop() {
        unsafe {
            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            let h1 = SetWinEventHook(
                EVENT_OBJECT_CREATE,
                EVENT_OBJECT_CREATE,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            );
            let h2 = SetWinEventHook(
                EVENT_OBJECT_SHOW,
                EVENT_OBJECT_SHOW,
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
        }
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
        let cfg = CONFIG.read().clone();
        if !cfg.enabled {
            return;
        }
        let require_visible = event == EVENT_OBJECT_SHOW;
        if is_styleable_window(hwnd, require_visible) {
            apply_style_to_hwnd(hwnd, &cfg);
        }
    }

    unsafe extern "system" fn enum_apply_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if is_styleable_window(hwnd, true) && lparam.0 != 0 {
            let cfg = &*(lparam.0 as *const WinStyleConfig);
            apply_style_to_hwnd(hwnd, cfg);
        }
        BOOL(1)
    }

    unsafe extern "system" fn enum_reset_proc(hwnd: HWND, _lparam: LPARAM) -> BOOL {
        if is_styleable_window(hwnd, true) {
            reset_style_on_hwnd(hwnd);
        }
        BOOL(1)
    }

    fn is_styleable_window(hwnd: HWND, require_visible: bool) -> bool {
        unsafe {
            if !IsWindow(hwnd).as_bool() {
                return false;
            }
            if require_visible && !IsWindowVisible(hwnd).as_bool() {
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

            // Skip borderless fullscreen games / videos.
            if (style & WS_CAPTION.0) == 0 && !IsZoomed(hwnd).as_bool() {
                let mut rect = RECT::default();
                if GetWindowRect(hwnd, &mut rect).is_ok() {
                    let w = rect.right - rect.left;
                    let h = rect.bottom - rect.top;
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
            }

            true
        }
    }

    fn parse_hex_rgb(input: &str) -> Option<(u8, u8, u8)> {
        let s = input.trim().trim_start_matches('#');
        if s.len() != 6 || !s.is_ascii() {
            return None;
        }
        let r = u8::from_str_radix(&s[0..2], 16).ok()?;
        let g = u8::from_str_radix(&s[2..4], 16).ok()?;
        let b = u8::from_str_radix(&s[4..6], 16).ok()?;
        Some((r, g, b))
    }

    fn parse_rgb_triplet(input: &str) -> Option<(u8, u8, u8)> {
        let mut parts = input.split(',').map(|p| p.trim().parse::<u8>().ok());
        let r = parts.next()??;
        let g = parts.next()??;
        let b = parts.next()??;
        Some((r, g, b))
    }

    #[inline]
    fn rgb_to_colorref(r: u8, g: u8, b: u8) -> u32 {
        ((b as u32) << 16) | ((g as u32) << 8) | (r as u32)
    }

    fn contrast_text_colorref(r: u8, g: u8, b: u8) -> u32 {
        let lum = 0.299 * (r as f64) + 0.587 * (g as f64) + 0.114 * (b as f64);
        if lum < 145.0 {
            rgb_to_colorref(0xf8, 0xfa, 0xfc) // #f8fafc
        } else {
            rgb_to_colorref(0x0f, 0x17, 0x2a) // #0f172a
        }
    }

    fn apply_style_to_hwnd(hwnd: HWND, cfg: &WinStyleConfig) {
        unsafe {
            // 1. Dark / light immersive titlebar mode (DWMWA_USE_IMMERSIVE_DARK_MODE = 20)
            let dark: i32 = if cfg.dark_mode { 1 } else { 0 };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark as *const i32 as *const c_void,
                std::mem::size_of::<i32>() as u32,
            );

            // 2. Caption & auto high-contrast text color (35, 36)
            let caption_rgb = match cfg.caption_mode.as_str() {
                "theme" => parse_rgb_triplet(&cfg.theme_header_rgb),
                "accent" => parse_hex_rgb(&cfg.accent_hex),
                "custom" => parse_hex_rgb(&cfg.caption_color),
                _ => None,
            };
            let (caption_val, text_val) = match caption_rgb {
                Some((r, g, b)) => (rgb_to_colorref(r, g, b), contrast_text_colorref(r, g, b)),
                None => (DWMWA_COLOR_DEFAULT, DWMWA_COLOR_DEFAULT),
            };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR,
                &caption_val as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TEXT_COLOR,
                &text_val as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );

            // 3. Border color (34)
            let border_val: u32 = match cfg.border_mode.as_str() {
                "accent" => parse_hex_rgb(&cfg.accent_hex)
                    .map(|(r, g, b)| rgb_to_colorref(r, g, b))
                    .unwrap_or(DWMWA_COLOR_DEFAULT),
                "custom" => parse_hex_rgb(&cfg.border_color)
                    .map(|(r, g, b)| rgb_to_colorref(r, g, b))
                    .unwrap_or(DWMWA_COLOR_DEFAULT),
                "none" => DWMWA_COLOR_NONE,
                _ => DWMWA_COLOR_DEFAULT,
            };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &border_val as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );

            // 4. Corner radius preference (33)
            let corner_pref: i32 = match cfg.corners.as_str() {
                "round" => DWMWCP_ROUND.0,
                "small" => DWMWCP_ROUNDSMALL.0,
                "square" => DWMWCP_DONOTROUND.0,
                _ => DWMWCP_DEFAULT.0,
            };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner_pref as *const i32 as *const c_void,
                std::mem::size_of::<i32>() as u32,
            );

            // 5. System backdrop type (38)
            let backdrop: i32 = match cfg.backdrop.as_str() {
                "mica" => DWMSBT_MAINWINDOW.0,
                "acrylic" => DWMSBT_TRANSIENTWINDOW.0,
                "tabbed" => DWMSBT_TABBEDWINDOW.0,
                _ => DWMSBT_AUTO.0,
            };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &backdrop as *const i32 as *const c_void,
                std::mem::size_of::<i32>() as u32,
            );
        }
    }

    fn reset_style_on_hwnd(hwnd: HWND) {
        unsafe {
            let def_color = DWMWA_COLOR_DEFAULT;
            let def_corner = DWMWCP_DEFAULT.0;
            let def_backdrop = DWMSBT_AUTO.0;

            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &def_color as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR,
                &def_color as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TEXT_COLOR,
                &def_color as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &def_corner as *const i32 as *const c_void,
                std::mem::size_of::<i32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &def_backdrop as *const i32 as *const c_void,
                std::mem::size_of::<i32>() as u32,
            );
        }
    }
}

#[cfg(windows)]
pub fn start_window_styler() {
    imp::start_window_styler();
}

#[cfg(windows)]
pub fn update_config(cfg: WinStyleConfig) {
    imp::update_config(cfg);
}

#[cfg(windows)]
pub fn apply_to_all_windows() {
    imp::apply_to_all_windows();
}

#[cfg(windows)]
pub fn reset_all_windows() {
    imp::reset_all_windows();
}

#[cfg(not(windows))]
pub fn start_window_styler() {}

#[cfg(not(windows))]
pub fn update_config(_cfg: WinStyleConfig) {}

#[cfg(not(windows))]
pub fn apply_to_all_windows() {}

#[cfg(not(windows))]
pub fn reset_all_windows() {}
