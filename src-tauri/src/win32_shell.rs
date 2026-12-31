use image::{codecs::jpeg::JpegEncoder, imageops::FilterType, RgbImage};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
use windows::{
    core::{w, PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, BOOL, COLORREF, HWND, LPARAM, POINT, RECT, WPARAM},
        Graphics::{
            Dwm::{
                DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWCP_DONOTROUND, DWMWA_BORDER_COLOR,
                DWMWA_CLOAKED, DWMWA_COLOR_NONE, DWMWA_EXTENDED_FRAME_BOUNDS,
                DWMWA_WINDOW_CORNER_PREFERENCE,
            },
            Gdi::{
                BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
                GetDIBits, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, RedrawWindow,
                ReleaseDC, ScreenToClient, SelectObject, EnumDisplayMonitors, BITMAPINFO,
                BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HDC, HMONITOR,
                MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
                RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RDW_UPDATENOW, SRCCOPY,
            },
        },
        Storage::FileSystem::{
            GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM,
            FILE_FLAGS_AND_ATTRIBUTES, INVALID_FILE_ATTRIBUTES,
        },
        System::{
            Com::CoTaskMemFree,
            Power::SetSuspendState,
            Shutdown::{ExitWindowsEx, LockWorkStation, EWX_LOGOFF, SHTDN_REASON_MAJOR_OTHER},
            Threading::{
                AttachThreadInput, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW,
                PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::{
            HiDpi::{
                GetDpiForMonitor, SetProcessDpiAwarenessContext,
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
            },
            Input::KeyboardAndMouse::{GetAsyncKeyState, IsWindowEnabled, VK_LBUTTON},
            Shell::{
                FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Pictures,
                FOLDERID_Profile, FOLDERID_PublicDesktop, FOLDERID_Videos, SHAppBarMessage,
                SHChangeNotify, SHGetKnownFolderPath, SHQueryUserNotificationState, ShellExecuteW,
                ABE_BOTTOM, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA,
                KF_FLAG_DEFAULT, QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, SHCNE_ATTRIBUTES,
                SHCNE_UPDATEDIR, SHCNF_FLUSHNOWAIT, SHCNF_PATHW,
            },
            WindowsAndMessaging::{
                AllowSetForegroundWindow, BringWindowToTop, EnumChildWindows, EnumWindows,
                FindWindowExW, FindWindowW, GetAncestor, GetClassNameW, GetForegroundWindow,
                GetLastActivePopup, GetParent, GetWindow, GetWindowLongW, GetWindowRect,
                GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
                IsWindow, IsWindowVisible, IsZoomed, PostMessageW,
                SendMessageTimeoutW, SetForegroundWindow, SetLayeredWindowAttributes, SetParent,
                SetProcessDPIAware, SetWindowLongPtrW, SetWindowLongW, SetWindowPos, ShowWindow,
                ShowWindowAsync, SwitchToThisWindow, ASFW_ANY, GA_ROOTOWNER, GWLP_HWNDPARENT,
                GWL_EXSTYLE, GWL_STYLE, GW_OWNER, HWND_BOTTOM, HWND_BROADCAST, HWND_NOTOPMOST,
                HWND_TOP, HWND_TOPMOST, LWA_ALPHA, SMTO_NORMAL, SWP_FRAMECHANGED, SWP_NOACTIVATE,
                SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER,
                SWP_SHOWWINDOW, SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE,
                SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, WM_CLOSE, WM_SYSCOMMAND, WS_BORDER, WS_CAPTION,
                WS_CHILD,
                WS_CLIPSIBLINGS, WS_DLGFRAME, WS_EX_APPWINDOW, WS_EX_CLIENTEDGE,
                WS_EX_DLGMODALFRAME, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
                WS_EX_STATICEDGE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
                WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_THICKFRAME,
                WS_VISIBLE,
            },
        },
    },
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

static DPI_INIT: Once = Once::new();
static REGISTERED_APPBARS: Lazy<Mutex<HashSet<isize>>> = Lazy::new(|| Mutex::new(HashSet::new()));

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    pub id: String,
    pub name: String,
    pub index: usize,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub work_x: i32,
    pub work_y: i32,
    pub work_width: i32,
    pub work_height: i32,
    pub is_primary: bool,
    pub scale_factor: f64,
}

/// Enables Per-Monitor V2 DPI awareness for crisp physical coordinates.
pub fn ensure_dpi_aware() {
    #[cfg(windows)]
    DPI_INIT.call_once(|| unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_err() {
            let _ = SetProcessDPIAware();
        }
    });
}

#[cfg(windows)]
fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
unsafe fn get_window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = GetClassNameW(hwnd, &mut buf);
    if len > 0 {
        String::from_utf16_lossy(&buf[..len as usize])
    } else {
        String::new()
    }
}

#[cfg(windows)]
unsafe fn get_window_title(hwnd: HWND) -> String {
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    let read = GetWindowTextW(hwnd, &mut buf);
    if read > 0 {
        String::from_utf16_lossy(&buf[..read as usize])
            .trim()
            .to_string()
    } else {
        String::new()
    }
}

#[cfg(windows)]
fn query_proc_meta(pid: u32) -> (String, String) {
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return (String::new(), String::new());
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);

        if ok && len > 0 {
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            let name = Path::new(&path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            (name, path)
        } else {
            (String::new(), String::new())
        }
    }
}

// ============================================================================
// DPI & Monitors
// ============================================================================

/// Enumerates all attached display monitors with exact physical bounds, work areas & scale factors.
pub fn get_monitors() -> Vec<MonitorInfo> {
    ensure_dpi_aware();
    #[cfg(windows)]
    {
        unsafe extern "system" fn enum_proc(
            hmon: HMONITOR,
            _hdc: HDC,
            _rc: *mut RECT,
            lparam: LPARAM,
        ) -> BOOL {
            let list = &mut *(lparam.0 as *mut Vec<MonitorInfo>);
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut MONITORINFO).as_bool() {
                let rc = info.monitorInfo.rcMonitor;
                let wk = info.monitorInfo.rcWork;
                let is_primary = (info.monitorInfo.dwFlags & 1) != 0; // MONITORINFOF_PRIMARY

                let name_len = info
                    .szDevice
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(info.szDevice.len());
                let device_name = String::from_utf16_lossy(&info.szDevice[..name_len]);

                let mut dpi_x: u32 = 96;
                let mut dpi_y: u32 = 96;
                let scale_factor =
                    if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
                        && dpi_x > 0
                    {
                        (dpi_x as f64) / 96.0
                    } else {
                        1.0
                    };

                let idx = list.len();
                list.push(MonitorInfo {
                    id: format!("display-{}", idx),
                    name: if device_name.is_empty() {
                        format!("Display {}", idx + 1)
                    } else {
                        device_name
                    },
                    index: idx,
                    x: rc.left,
                    y: rc.top,
                    width: rc.right - rc.left,
                    height: rc.bottom - rc.top,
                    work_x: wk.left,
                    work_y: wk.top,
                    work_width: wk.right - wk.left,
                    work_height: wk.bottom - wk.top,
                    is_primary,
                    scale_factor,
                });
            }
            BOOL::from(true)
        }

        let mut monitors: Vec<MonitorInfo> = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(
                HDC::default(),
                None,
                Some(enum_proc),
                LPARAM(&mut monitors as *mut Vec<MonitorInfo> as isize),
            );
        }
        // Deterministically sort monitors so IDs & indices never swap across restarts:
        // Primary monitor is ALWAYS index 0 (`display-0`), followed by remaining monitors
        // sorted strictly by `(x asc, y asc, name asc)`.
        monitors.sort_by(|a, b| {
            b.is_primary
                .cmp(&a.is_primary)
                .then_with(|| a.x.cmp(&b.x))
                .then_with(|| a.y.cmp(&b.y))
                .then_with(|| a.name.cmp(&b.name))
        });
        for (idx, mon) in monitors.iter_mut().enumerate() {
            mon.index = idx;
            mon.id = format!("display-{}", idx);
        }
        monitors
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

// ============================================================================
// AppBar & Windows Taskbar Control
// ============================================================================

/// Shows or hides the native Windows Taskbar (`Shell_TrayWnd` and secondary `Shell_SecondaryTrayWnd`).
/// Toggles the real native Windows 11 Hidden Icons Tray Flyout (`TopLevelWindowForOverflowXamlIsland`).
/// Briefly unhides `Shell_TrayWnd` BEHIND our DeskPulse Taskbar so Explorer wakes its XAML chevron,
/// triggers `Win+B` + `Enter`, and immediately re-hides `Shell_TrayWnd` while the native flyout stays open.
pub fn toggle_native_tray_overflow() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            keybd_event, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VK_B, VK_LWIN, VK_RETURN,
        };

        struct TrayHideGuard {
            tray: HWND,
            restore_hide: bool,
        }
        impl Drop for TrayHideGuard {
            fn drop(&mut self) {
                if self.restore_hide && !self.tray.is_invalid() {
                    unsafe {
                        let _ = ShowWindow(self.tray, SW_HIDE);
                    }
                }
            }
        }

        let find_overflow = || -> HWND {
            let mut wnd =
                FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), PCWSTR::null())
                    .unwrap_or_default();
            if wnd.is_invalid() {
                wnd = FindWindowW(w!("NotifyIconOverflowWindow"), PCWSTR::null())
                    .unwrap_or_default();
            }
            wnd
        };

        let target = find_overflow();
        if !target.is_invalid() && IsWindowVisible(target).as_bool() {
            let _ = ShowWindow(target, SW_HIDE);
            return true;
        }

        let tray = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).unwrap_or_default();
        if tray.is_invalid() {
            return false;
        }
        let dock = FindWindowW(PCWSTR::null(), w!("DeskPulse Taskleiste")).unwrap_or_default();
        let was_hidden = !IsWindowVisible(tray).as_bool();
        let _hide_guard = TrayHideGuard {
            tray,
            restore_hide: was_hidden,
        };

        if was_hidden {
            let insert_after = if !dock.is_invalid() { dock } else { HWND_BOTTOM };
            let _ = SetWindowPos(
                tray,
                insert_after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            std::thread::sleep(Duration::from_millis(50));
        }

        let mut tray_pid: u32 = 0;
        GetWindowThreadProcessId(tray, Some(&mut tray_pid));

        // Send Win+B to focus Explorer's notification area chevron without flashing Shell_TrayWnd above dock
        keybd_event(VK_LWIN.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
        keybd_event(VK_B.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
        keybd_event(VK_B.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        keybd_event(VK_LWIN.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        std::thread::sleep(Duration::from_millis(90));

        // Safety guard: only press Enter if Explorer's tray/overflow actually received focus,
        // preventing stray Enter keystrokes in unrelated foreground apps.
        let is_tray_focused = || -> bool {
            let fg = GetForegroundWindow();
            if fg == tray {
                return true;
            }
            if !fg.is_invalid() && tray_pid != 0 {
                let mut fg_pid: u32 = 0;
                GetWindowThreadProcessId(fg, Some(&mut fg_pid));
                if fg_pid == tray_pid {
                    let cls = get_window_class(fg);
                    if cls == "Shell_TrayWnd"
                        || cls == "TopLevelWindowForOverflowXamlIsland"
                        || cls == "NotifyIconOverflowWindow"
                    {
                        return true;
                    }
                }
            }
            false
        };

        let mut focused = is_tray_focused();
        if !focused {
            for _ in 0..3 {
                std::thread::sleep(Duration::from_millis(25));
                if is_tray_focused() {
                    focused = true;
                    break;
                }
            }
        }

        if focused {
            keybd_event(VK_RETURN.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
            keybd_event(VK_RETURN.0 as u8, 0, KEYEVENTF_KEYUP, 0);
            std::thread::sleep(Duration::from_millis(160));
        }

        // `_hide_guard` guarantees `ShowWindow(tray, SW_HIDE)` on drop whenever `was_hidden` is true.
        focused
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
unsafe fn find_desktop_listview() -> HWND {
    let mut def_view = HWND::default();
    if let Ok(progman) = FindWindowW(w!("Progman"), PCWSTR::null()) {
        if !progman.is_invalid() {
            def_view =
                FindWindowExW(progman, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null())
                    .unwrap_or_default();
        }
    }
    if def_view.is_invalid() {
        unsafe extern "system" fn find_dv(top: HWND, lparam: LPARAM) -> BOOL {
            if let Ok(dv) =
                FindWindowExW(top, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null())
            {
                if !dv.is_invalid() {
                    *(lparam.0 as *mut HWND) = dv;
                    return BOOL::from(false);
                }
            }
            BOOL::from(true)
        }
        let _ = EnumWindows(Some(find_dv), LPARAM(&mut def_view as *mut HWND as isize));
    }
    if def_view.is_invalid() {
        return HWND::default();
    }
    FindWindowExW(def_view, HWND::default(), w!("SysListView32"), PCWSTR::null())
        .unwrap_or_default()
}

#[cfg(windows)]
struct ProcessHandleGuard(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for ProcessHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
struct RemoteMemGuard {
    hproc: windows::Win32::Foundation::HANDLE,
    ptr: *mut c_void,
}

#[cfg(windows)]
impl Drop for RemoteMemGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() && !self.hproc.is_invalid() {
            unsafe {
                let _ = windows::Win32::System::Memory::VirtualFreeEx(
                    self.hproc,
                    self.ptr,
                    0,
                    windows::Win32::System::Memory::MEM_RELEASE,
                );
            }
        }
    }
}

/// Restores saved Windows Desktop icon `(x, y)` positions directly on Explorer's `SysListView32`.
/// Matches icon labels case-insensitively (ignoring `.lnk`/`.url`/`.exe` extensions).
pub fn restore_desktop_icon_positions(positions: &[(String, i32, i32)]) -> usize {
    if positions.is_empty() {
        return 0;
    }
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow};
        use windows::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
        use windows::Win32::System::Memory::{
            VirtualAllocEx, MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE,
        };
        use windows::Win32::System::Threading::{
            OpenProcess, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
        };
        use windows::Win32::UI::WindowsAndMessaging::SendMessageW;

        let lv = find_desktop_listview();
        if lv.is_invalid() {
            return 0;
        }

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(lv, Some(&mut pid));
        if pid == 0 {
            return 0;
        }

        let Ok(hproc) = OpenProcess(
            PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_VM_WRITE,
            false,
            pid,
        ) else {
            return 0;
        };
        let _proc_guard = ProcessHandleGuard(hproc);

        const LVM_GETITEMCOUNT: u32 = 0x1004;
        const LVM_SETITEMPOSITION: u32 = 0x100F;
        const LVM_GETITEMTEXTW: u32 = 0x1073;
        const LVIF_TEXT: u32 = 0x0001;

        #[repr(C)]
        struct LvItemW64 {
            mask: u32,
            i_item: i32,
            i_sub_item: i32,
            state: u32,
            state_mask: u32,
            _pad1: u32,
            psz_text: u64,
            cch_text_max: i32,
            i_image: i32,
            lparam: isize,
            i_indent: i32,
            i_group_id: i32,
            c_columns: u32,
            _pad2: u32,
            pu_columns: u64,
            pi_col_fmt: u64,
            i_group: i32,
            _pad3: u32,
        }

        let count = SendMessageW(lv, LVM_GETITEMCOUNT, WPARAM(0), LPARAM(0)).0 as i32;
        if count <= 0 || count > 2000 {
            return 0;
        }

        let mut lookup: HashMap<String, (i32, i32)> = HashMap::new();
        for (name, x, y) in positions {
            let clean = name.trim().to_lowercase();
            if clean.is_empty() {
                continue;
            }
            lookup.insert(clean.clone(), (*x, *y));
            if clean == "papierkorb" {
                lookup.entry("recycle bin".to_string()).or_insert((*x, *y));
            } else if clean == "recycle bin" {
                lookup.entry("papierkorb".to_string()).or_insert((*x, *y));
            }
            for ext in [".lnk", ".url", ".exe"] {
                if let Some(stripped) = clean.strip_suffix(ext) {
                    lookup.entry(stripped.to_string()).or_insert((*x, *y));
                }
            }
        }
        if lookup.is_empty() {
            return 0;
        }

        let struct_size = std::mem::size_of::<LvItemW64>();
        let text_bytes = 520usize;
        let remote = VirtualAllocEx(
            hproc,
            None,
            struct_size + text_bytes,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        );
        if remote.is_null() {
            return 0;
        }
        let _mem_guard = RemoteMemGuard { hproc, ptr: remote };
        let remote_text = (remote as usize + struct_size) as *mut c_void;

        const WM_SETREDRAW: u32 = 0x000B;
        let _ = SendMessageW(lv, WM_SETREDRAW, WPARAM(0), LPARAM(0));
        let mut restored = 0usize;
        let mut text_buf = [0u16; 260];

        for idx in 0..count {
            let item = LvItemW64 {
                mask: LVIF_TEXT,
                i_item: idx,
                i_sub_item: 0,
                state: 0,
                state_mask: 0,
                _pad1: 0,
                psz_text: remote_text as u64,
                cch_text_max: 256,
                i_image: 0,
                lparam: 0,
                i_indent: 0,
                i_group_id: 0,
                c_columns: 0,
                _pad2: 0,
                pu_columns: 0,
                pi_col_fmt: 0,
                i_group: 0,
                _pad3: 0,
            };
            if WriteProcessMemory(
                hproc,
                remote,
                &item as *const LvItemW64 as *const c_void,
                struct_size,
                None,
            )
            .is_err()
            {
                continue;
            }
            let len = SendMessageW(lv, LVM_GETITEMTEXTW, WPARAM(idx as usize), LPARAM(remote as isize)).0 as usize;
            if len > 0 && len < 260 {
                text_buf.fill(0);
                if ReadProcessMemory(
                    hproc,
                    remote_text,
                    text_buf.as_mut_ptr() as *mut c_void,
                    (len + 1) * 2,
                    None,
                )
                .is_ok()
                {
                    let actual_len = text_buf[..len].iter().position(|&c| c == 0).unwrap_or(len);
                    let label = String::from_utf16_lossy(&text_buf[..actual_len])
                        .trim()
                        .to_lowercase();
                    if !label.is_empty() {
                        if let Some(&(x, y)) = lookup.get(&label) {
                            let lp = ((y as u32 & 0xFFFF) << 16) | (x as u32 & 0xFFFF);
                            let _ = SendMessageW(
                                lv,
                                LVM_SETITEMPOSITION,
                                WPARAM(idx as usize),
                                LPARAM(lp as isize),
                            );
                            restored += 1;
                        }
                    }
                }
            }
        }

        let _ = SendMessageW(lv, WM_SETREDRAW, WPARAM(1), LPARAM(0));
        let _ = InvalidateRect(lv, None, true);
        let _ = UpdateWindow(lv);
        restored
    }
    #[cfg(not(windows))]
    {
        let _ = positions;
        0
    }
}

/// Captures the real live `(name, x, y)` pixel coordinates of every icon on Explorer's Desktop `SysListView32`.
pub fn capture_desktop_icon_positions() -> Vec<Value> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
        use windows::Win32::System::Memory::{
            VirtualAllocEx, MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE,
        };
        use windows::Win32::System::Threading::{
            OpenProcess, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
        };
        use windows::Win32::UI::WindowsAndMessaging::SendMessageW;

        let lv = find_desktop_listview();
        if lv.is_invalid() {
            return Vec::new();
        }

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(lv, Some(&mut pid));
        if pid == 0 {
            return Vec::new();
        }
        let Ok(hproc) = OpenProcess(
            PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_VM_WRITE,
            false,
            pid,
        ) else {
            return Vec::new();
        };
        let _proc_guard = ProcessHandleGuard(hproc);

        const LVM_GETITEMCOUNT: u32 = 0x1004;
        const LVM_GETITEMPOSITION: u32 = 0x1010;
        const LVM_GETITEMTEXTW: u32 = 0x1073;
        const LVIF_TEXT: u32 = 0x0001;

        #[repr(C)]
        struct LvItemW64 {
            mask: u32,
            i_item: i32,
            i_sub_item: i32,
            state: u32,
            state_mask: u32,
            _pad1: u32,
            psz_text: u64,
            cch_text_max: i32,
            i_image: i32,
            lparam: isize,
            i_indent: i32,
            i_group_id: i32,
            c_columns: u32,
            _pad2: u32,
            pu_columns: u64,
            pi_col_fmt: u64,
            i_group: i32,
            _pad3: u32,
        }

        let count = SendMessageW(lv, LVM_GETITEMCOUNT, WPARAM(0), LPARAM(0)).0 as i32;
        if count <= 0 || count > 2000 {
            return Vec::new();
        }

        let struct_size = std::mem::size_of::<LvItemW64>();
        let text_bytes = 520usize;
        let pt_bytes = std::mem::size_of::<POINT>();
        let remote = VirtualAllocEx(
            hproc,
            None,
            struct_size + text_bytes + pt_bytes,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        );
        if remote.is_null() {
            return Vec::new();
        }
        let _mem_guard = RemoteMemGuard { hproc, ptr: remote };
        let remote_text = (remote as usize + struct_size) as *mut c_void;
        let remote_pt = (remote as usize + struct_size + text_bytes) as *mut c_void;

        let mut out = Vec::with_capacity(count as usize);
        let mut text_buf = [0u16; 260];

        for idx in 0..count {
            let item = LvItemW64 {
                mask: LVIF_TEXT,
                i_item: idx,
                i_sub_item: 0,
                state: 0,
                state_mask: 0,
                _pad1: 0,
                psz_text: remote_text as u64,
                cch_text_max: 256,
                i_image: 0,
                lparam: 0,
                i_indent: 0,
                i_group_id: 0,
                c_columns: 0,
                _pad2: 0,
                pu_columns: 0,
                pi_col_fmt: 0,
                i_group: 0,
                _pad3: 0,
            };
            if WriteProcessMemory(
                hproc,
                remote,
                &item as *const LvItemW64 as *const c_void,
                struct_size,
                None,
            )
            .is_err()
            {
                continue;
            }
            let len = SendMessageW(lv, LVM_GETITEMTEXTW, WPARAM(idx as usize), LPARAM(remote as isize)).0 as usize;
            let got_pos = SendMessageW(lv, LVM_GETITEMPOSITION, WPARAM(idx as usize), LPARAM(remote_pt as isize)).0 != 0;
            if len > 0 && len < 260 && got_pos {
                text_buf.fill(0);
                let mut pt = POINT::default();
                let ok_txt = ReadProcessMemory(
                    hproc,
                    remote_text,
                    text_buf.as_mut_ptr() as *mut c_void,
                    (len + 1) * 2,
                    None,
                )
                .is_ok();
                let ok_pt = ReadProcessMemory(
                    hproc,
                    remote_pt,
                    &mut pt as *mut POINT as *mut c_void,
                    pt_bytes,
                    None,
                )
                .is_ok();
                if ok_txt && ok_pt {
                    let actual_len = text_buf[..len].iter().position(|&c| c == 0).unwrap_or(len);
                    let name = String::from_utf16_lossy(&text_buf[..actual_len])
                        .trim()
                        .to_string();
                    if !name.is_empty() {
                        out.push(json!({ "name": name, "x": pt.x, "y": pt.y }));
                    }
                }
            }
        }

        out
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Instant, 0-flicker visibility toggle for Windows Explorer's Desktop `SysListView32` (used by Clean Desktop mode).
/// Never modifies file attributes or icon coordinates!
pub fn set_desktop_icons_visible(visible: bool) -> bool {
    #[cfg(windows)]
    unsafe {
        let lv = find_desktop_listview();
        if lv.is_invalid() {
            return false;
        }
        let _ = ShowWindow(lv, if visible { SW_SHOW } else { SW_HIDE });
        true
    }
    #[cfg(not(windows))]
    {
        let _ = visible;
        false
    }
}

pub fn set_win_taskbar_visible(visible: bool) -> bool {
    #[cfg(windows)]
    unsafe {
        let cmd = if visible { SW_SHOW } else { SW_HIDE };
        let mut touched = false;
        if let Ok(tray) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) {
            if !tray.is_invalid() {
                let _ = ShowWindow(tray, cmd);
                touched = true;
            }
        }
        let mut sec = HWND::default();
        while let Ok(next) = FindWindowExW(
            HWND::default(),
            sec,
            w!("Shell_SecondaryTrayWnd"),
            PCWSTR::null(),
        ) {
            if next.is_invalid() {
                break;
            }
            let _ = ShowWindow(next, cmd);
            sec = next;
            touched = true;
        }
        touched
    }
    #[cfg(not(windows))]
    {
        let _ = visible;
        false
    }
}

/// RAII guard for a Windows Shell AppBar reservation (automatically calls `ABM_REMOVE` on drop).
pub struct AppBarGuard {
    hwnd: isize,
    active: bool,
}

impl AppBarGuard {
    pub fn new(hwnd: isize, pos: &str, reserve_px: i32) -> Result<Self, String> {
        reserve_appbar(hwnd, pos, reserve_px)?;
        Ok(Self {
            hwnd,
            active: reserve_px > 0,
        })
    }

    pub fn update(&mut self, pos: &str, reserve_px: i32) -> Result<Value, String> {
        let res = reserve_appbar(self.hwnd, pos, reserve_px)?;
        self.active = reserve_px > 0;
        Ok(res)
    }

    pub fn remove(&mut self) {
        if self.active {
            remove_appbar(self.hwnd);
            self.active = false;
        }
    }
}

impl Drop for AppBarGuard {
    fn drop(&mut self) {
        self.remove();
    }
}

/// Unregisters an AppBar window (`ABM_REMOVE`) and restores the Windows desktop work area.
pub fn remove_appbar(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: HWND(hwnd as *mut c_void),
            ..Default::default()
        };
        SHAppBarMessage(ABM_REMOVE, &mut abd);
        REGISTERED_APPBARS.lock().remove(&hwnd);
        true
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

/// Reserves desktop work-area space on the primary monitor via `SHAppBarMessage` (`ABM_NEW`/`ABM_QUERYPOS`/`ABM_SETPOS`).
/// Pass `reserve_px <= 0` to release (`ABM_REMOVE`).
pub fn reserve_appbar(hwnd: isize, pos: &str, reserve_px: i32) -> Result<Value, String> {
    ensure_dpi_aware();
    if hwnd == 0 {
        return Err("invalid_hwnd".to_string());
    }
    if reserve_px <= 0 {
        remove_appbar(hwnd);
        return Ok(json!({ "applied": false, "removed": true }));
    }

    #[cfg(windows)]
    unsafe {
        let h = HWND(hwnd as *mut c_void);
        if !IsWindow(h).as_bool() {
            return Err("window_not_found".to_string());
        }

        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return Err("monitor_info_failed".to_string());
        }

        let max_reserve = (mi.rcMonitor.bottom - mi.rcMonitor.top) / 3;
        let px = reserve_px.clamp(1, max_reserve.max(1));
        let is_top = pos.eq_ignore_ascii_case("top");

        {
            let mut reg = REGISTERED_APPBARS.lock();
            if !reg.contains(&hwnd) {
                let mut abd_new = APPBARDATA {
                    cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                    hWnd: h,
                    uCallbackMessage: 0x0400 + 0x55, // WM_USER + 0x55
                    ..Default::default()
                };
                if SHAppBarMessage(ABM_NEW, &mut abd_new) != 0 {
                    reg.insert(hwnd);
                }
            }
        }

        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: h,
            uEdge: if is_top { ABE_TOP } else { ABE_BOTTOM },
            rc: RECT {
                left: mi.rcMonitor.left,
                right: mi.rcMonitor.right,
                top: if is_top {
                    mi.rcMonitor.top
                } else {
                    mi.rcMonitor.bottom - px
                },
                bottom: if is_top {
                    mi.rcMonitor.top + px
                } else {
                    mi.rcMonitor.bottom
                },
            },
            ..Default::default()
        };

        SHAppBarMessage(ABM_QUERYPOS, &mut abd);
        // Always pin directly to the physical monitor edge (never stack 48px above hidden Shell_TrayWnd)
        abd.rc.left = mi.rcMonitor.left;
        abd.rc.right = mi.rcMonitor.right;
        if is_top {
            abd.rc.top = mi.rcMonitor.top;
            abd.rc.bottom = mi.rcMonitor.top + px;
        } else {
            abd.rc.bottom = mi.rcMonitor.bottom;
            abd.rc.top = mi.rcMonitor.bottom - px;
        }
        SHAppBarMessage(ABM_SETPOS, &mut abd);

        let mut after = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(mon, &mut after);

        Ok(json!({
            "applied": true,
            "position": if is_top { "top" } else { "bottom" },
            "reservePx": px,
            "appBarTop": abd.rc.top,
            "appBarBottom": abd.rc.bottom,
            "workTop": after.rcWork.top,
            "workBottom": after.rcWork.bottom,
        }))
    }
    #[cfg(not(windows))]
    {
        let _ = (pos, reserve_px);
        Err("windows_only".to_string())
    }
}

// ============================================================================
// Desktop Wallpaper & Fence Pinning (Win11 24H2/25H2+ Raised Desktop ready!)
// ============================================================================

/// Pins a live wallpaper window strictly behind `SHELLDLL_DefView` (Desktop Icons),
/// supporting both Win11 24H2/25H2+ Raised Desktop (`Progman` + `WS_EX_NOREDIRECTIONBITMAP`)
/// and legacy `WorkerW`, resolving exact native `MONITORINFO.rcMonitor` bounds (zero side gaps!).
pub fn pin_wallpaper_window(hwnd: isize, center_x: i32, center_y: i32) -> Result<Value, String> {
    ensure_dpi_aware();
    if hwnd == 0 {
        return Err("invalid_hwnd".to_string());
    }

    #[cfg(windows)]
    unsafe {
        let h = HWND(hwnd as *mut c_void);
        if !IsWindow(h).as_bool() {
            return Err("invalid_hwnd".to_string());
        }

        let progman = FindWindowW(w!("Progman"), PCWSTR::null())
            .map_err(|_| "no_progman".to_string())?;
        if progman.is_invalid() {
            return Err("no_progman".to_string());
        }

        // Spawn/refresh desktop wallpaper layer
        let mut msg_res: usize = 0;
        let _ = SendMessageTimeoutW(
            progman,
            0x052C,
            WPARAM(0x0D),
            LPARAM(0x01),
            SMTO_NORMAL,
            1000,
            Some(&mut msg_res),
        );

        let prog_ex = GetWindowLongW(progman, GWL_EXSTYLE) as u32;
        let prog_def_view =
            FindWindowExW(progman, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null())
                .unwrap_or_default();
        let is_raised =
            (prog_ex & WS_EX_NOREDIRECTIONBITMAP.0) != 0 && !prog_def_view.is_invalid();

        let (target_parent, insert_after, mode) = if is_raised {
            (progman, prog_def_view, "raised-progman")
        } else {
            unsafe extern "system" fn find_worker_proc(top: HWND, lparam: LPARAM) -> BOOL {
                let def =
                    FindWindowExW(top, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null())
                        .unwrap_or_default();
                if !def.is_invalid() {
                    if let Ok(worker) =
                        FindWindowExW(HWND::default(), top, w!("WorkerW"), PCWSTR::null())
                    {
                        if !worker.is_invalid() {
                            *(lparam.0 as *mut HWND) = worker;
                            return BOOL::from(false);
                        }
                    }
                }
                BOOL::from(true)
            }

            let mut legacy_worker = HWND::default();
            let _ = EnumWindows(
                Some(find_worker_proc),
                LPARAM(&mut legacy_worker as *mut HWND as isize),
            );

            if !legacy_worker.is_invalid() {
                (legacy_worker, HWND::default(), "legacy-workerw")
            } else if !prog_def_view.is_invalid() {
                (progman, prog_def_view, "progman-fallback")
            } else {
                return Err("no_desktop_layer".to_string());
            }
        };

        // Resolve exact physical monitor bounds from center point
        let hmon = MonitorFromPoint(
            POINT {
                x: center_x,
                y: center_y,
            },
            MONITOR_DEFAULTTONEAREST,
        );
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return Err("monitor_info_failed".to_string());
        }
        let mon_x = mi.rcMonitor.left;
        let mon_y = mi.rcMonitor.top;
        let mon_w = (mi.rcMonitor.right - mi.rcMonitor.left).max(1);
        let mon_h = (mi.rcMonitor.bottom - mi.rcMonitor.top).max(1);

        // Configure child + click-through + layered styles
        let mut style = GetWindowLongW(h, GWL_STYLE) as u32;
        style &= !(WS_POPUP.0
            | WS_CAPTION.0
            | WS_THICKFRAME.0
            | WS_BORDER.0
            | WS_DLGFRAME.0
            | WS_MINIMIZEBOX.0
            | WS_MAXIMIZEBOX.0);
        style |= WS_CHILD.0 | WS_VISIBLE.0 | WS_CLIPSIBLINGS.0;
        SetWindowLongW(h, GWL_STYLE, style as i32);

        let mut ex_style = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        ex_style &= !(WS_EX_APPWINDOW.0
            | WS_EX_WINDOWEDGE.0
            | WS_EX_CLIENTEDGE.0
            | WS_EX_DLGMODALFRAME.0
            | WS_EX_STATICEDGE.0);
        ex_style |=
            WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0;
        SetWindowLongW(h, GWL_EXSTYLE, ex_style as i32);

        let _ = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA);

        // Disable Win11 DWM rounded corners & border insets so zero edge gap can appear
        let corner_pref: u32 = DWMWCP_DONOTROUND.0 as u32;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner_pref as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let border_none: u32 = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_BORDER_COLOR,
            &border_none as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );

        let _ = SetParent(h, target_parent);

        let mut pt = POINT { x: mon_x, y: mon_y };
        let _ = ScreenToClient(target_parent, &mut pt);

        // Exact physical monitor pixels (0px overscan so adjacent monitors NEVER bleed 2px across seams)
        let bleed_x = pt.x;
        let bleed_y = pt.y;
        let bleed_w = mon_w;
        let bleed_h = mon_h;

        let ok = SetWindowPos(
            h,
            insert_after,
            bleed_x,
            bleed_y,
            bleed_w,
            bleed_h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
        )
        .is_ok();

        // Resize any immediate child WebView2 host windows so viewport fills 100% of physical monitor
        struct ChildResizeCtx {
            parent: HWND,
            w: i32,
            h: i32,
        }
        unsafe extern "system" fn resize_child_proc(child: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &*(lparam.0 as *const ChildResizeCtx);
            if GetParent(child).ok() == Some(ctx.parent) {
                let _ = SetWindowPos(
                    child,
                    HWND::default(),
                    0,
                    0,
                    ctx.w,
                    ctx.h,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
            BOOL::from(true)
        }
        let child_ctx = ChildResizeCtx {
            parent: h,
            w: bleed_w,
            h: bleed_h,
        };
        let _ = EnumChildWindows(
            h,
            Some(resize_child_proc),
            LPARAM(&child_ctx as *const ChildResizeCtx as isize),
        );

        Ok(json!({
            "ok": ok,
            "mode": mode,
            "relX": bleed_x,
            "relY": bleed_y,
            "monX": mon_x,
            "monY": mon_y,
            "monW": mon_w,
            "monH": mon_h,
            "bleedW": bleed_w,
            "bleedH": bleed_h,
        }))
    }
    #[cfg(not(windows))]
    {
        let _ = (center_x, center_y);
        Err("windows_only".to_string())
    }
}

/// Detaches a pinned wallpaper window cleanly and forces a desktop redraw.
pub fn unpin_wallpaper_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        let h = HWND(hwnd as *mut c_void);
        if IsWindow(h).as_bool() {
            let _ = ShowWindow(h, SW_HIDE);
            let _ = SetParent(h, HWND::default());
            let mut style = GetWindowLongW(h, GWL_STYLE) as u32;
            style &= !WS_CHILD.0;
            style |= WS_POPUP.0;
            SetWindowLongW(h, GWL_STYLE, style as i32);
        }
        if let Ok(progman) = FindWindowW(w!("Progman"), PCWSTR::null()) {
            if !progman.is_invalid() {
                let _ = RedrawWindow(
                    progman,
                    None,
                    None,
                    RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
                );
            }
        }
        true
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Pins a DeskPulse Fence or Widget window to the Windows Desktop layer so it stays behind
/// normal apps, remains clickable/draggable, and survives `Win+D`.
pub fn pin_fence_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        let h = HWND(hwnd as *mut c_void);
        if !IsWindow(h).as_bool() {
            return false;
        }
        let progman = FindWindowW(w!("Progman"), PCWSTR::null()).unwrap_or_default();
        let mut owner = progman;

        let has_progman_def = !progman.is_invalid()
            && FindWindowExW(progman, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null())
                .map(|d| !d.is_invalid())
                .unwrap_or(false);

        if !has_progman_def {
            let mut worker = HWND::default();
            while let Ok(next) =
                FindWindowExW(HWND::default(), worker, w!("WorkerW"), PCWSTR::null())
            {
                if next.is_invalid() {
                    break;
                }
                if FindWindowExW(next, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null())
                    .map(|d| !d.is_invalid())
                    .unwrap_or(false)
                {
                    owner = next;
                    break;
                }
                worker = next;
            }
        }

        if !owner.is_invalid() {
            SetWindowLongPtrW(h, GWLP_HWNDPARENT, owner.0 as isize);
        }
        SetWindowPos(
            h,
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
        .is_ok()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Sends a window to the bottom of the Z-order without activating it.
pub fn send_window_to_bottom(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        let h = HWND(hwnd as *mut c_void);
        if !IsWindow(h).as_bool() {
            return false;
        }
        SetWindowPos(
            h,
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
        .is_ok()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Returns `true` if the physical left mouse button is currently pressed.
/// Used to ensure `WindowEvent::Moved` only persists user-initiated drags, never startup/DPI jitter.
pub fn is_left_mouse_down() -> bool {
    #[cfg(windows)]
    unsafe {
        (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Places a window at exact physical `(x, y, w, h)` bounds using `SetWindowPos`
/// with `SWP_NOACTIVATE | SWP_NOSENDCHANGING | SWP_NOOWNERZORDER`.
/// When `send_to_bottom` is `true`, pins at `HWND_BOTTOM`; otherwise preserves Z-order (`SWP_NOZORDER`).
pub fn set_window_exact_bounds(
    hwnd: isize,
    x: i32,
    y: i32,
    w: i32,
    h_px: i32,
    send_to_bottom: bool,
) -> bool {
    ensure_dpi_aware();
    if hwnd == 0 || w <= 0 || h_px <= 0 {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        let h = HWND(hwnd as *mut c_void);
        if !IsWindow(h).as_bool() {
            return false;
        }
        let mut flags = SWP_NOACTIVATE | SWP_NOSENDCHANGING | SWP_NOOWNERZORDER;
        let insert_after = if send_to_bottom {
            HWND_BOTTOM
        } else {
            flags |= SWP_NOZORDER;
            HWND::default()
        };
        SetWindowPos(h, insert_after, x, y, w, h_px, flags).is_ok()
    }
    #[cfg(not(windows))]
    {
        let _ = (x, y, w, h_px, send_to_bottom);
        false
    }
}

/// Places a window at exact physical coordinates (bypassing work-area clamping).
pub fn set_window_bounds_physical(
    hwnd: isize,
    x: i32,
    y: i32,
    w: i32,
    h_px: i32,
    topmost: bool,
) -> bool {
    ensure_dpi_aware();
    if hwnd == 0 || w <= 0 || h_px <= 0 {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        let h = HWND(hwnd as *mut c_void);
        if !IsWindow(h).as_bool() {
            return false;
        }
        let after = if topmost { HWND_TOPMOST } else { HWND_TOP };
        SetWindowPos(h, after, x, y, w, h_px, SWP_NOACTIVATE).is_ok()
    }
    #[cfg(not(windows))]
    {
        let _ = (x, y, w, h_px, topmost);
        false
    }
}

// ============================================================================
// Running Windows, Focus, Close, DWM Snap & Fullscreen Detector
// ============================================================================

#[cfg(windows)]
unsafe fn unwrap_uwp_child_pid(frame_hwnd: HWND, host_pid: u32) -> u32 {
    struct Ctx {
        host_pid: u32,
        found_pid: u32,
    }
    unsafe extern "system" fn child_proc(ch: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut Ctx);
        let mut cpid: u32 = 0;
        GetWindowThreadProcessId(ch, Some(&mut cpid));
        if cpid != 0 && cpid != ctx.host_pid {
            let cls = get_window_class(ch);
            if cls == "Windows.UI.Core.CoreWindow" || ctx.found_pid == 0 {
                ctx.found_pid = cpid;
                if cls == "Windows.UI.Core.CoreWindow" {
                    return BOOL::from(false);
                }
            }
        }
        BOOL::from(true)
    }

    let mut ctx = Ctx {
        host_pid,
        found_pid: 0,
    };
    let _ = EnumChildWindows(
        frame_hwnd,
        Some(child_proc),
        LPARAM(&mut ctx as *mut Ctx as isize),
    );
    ctx.found_pid
}

/// Lists all visible, non-cloaked top-level application windows (unwrapping UWP `ApplicationFrameHost`).
pub fn get_running_apps() -> Vec<Value> {
    #[cfg(windows)]
    {
        struct EnumCtx {
            self_pid: u32,
            fg_hwnd: HWND,
            proc_cache: HashMap<u32, (String, String)>,
            items: Vec<Value>,
        }

        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam.0 as *mut EnumCtx);
            if !IsWindowVisible(hwnd).as_bool() {
                return BOOL::from(true);
            }
            if GetWindowTextLengthW(hwnd) <= 0 {
                return BOOL::from(true);
            }

            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let is_app_win = (ex & WS_EX_APPWINDOW.0) != 0;
            if (ex & WS_EX_TOOLWINDOW.0) != 0 {
                return BOOL::from(true);
            }
            if (ex & WS_EX_NOACTIVATE.0) != 0 && !is_app_win {
                return BOOL::from(true);
            }
            if (ex & (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0))
                == (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0)
                && !is_app_win
            {
                return BOOL::from(true);
            }
            if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
                if !owner.is_invalid() && !is_app_win {
                    return BOOL::from(true);
                }
            }

            let iconic = IsIconic(hwnd).as_bool();
            if !iconic {
                let mut wr = RECT::default();
                if GetWindowRect(hwnd, &mut wr).is_ok()
                    && ((wr.right - wr.left) <= 1 || (wr.bottom - wr.top) <= 1)
                {
                    return BOOL::from(true);
                }
            }

            let mut cloaked: u32 = 0;
            let _ = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut c_void,
                std::mem::size_of::<u32>() as u32,
            );
            if cloaked != 0 {
                return BOOL::from(true);
            }

            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == ctx.self_pid {
                return BOOL::from(true);
            }

            let title = get_window_title(hwnd);
            if title.is_empty() || title == "Program Manager" {
                return BOOL::from(true);
            }

            let cls = get_window_class(hwnd);
            let mut eff_pid = pid;
            let (mut proc_name, mut proc_path) = ctx
                .proc_cache
                .entry(eff_pid)
                .or_insert_with(|| query_proc_meta(eff_pid))
                .clone();

            if proc_name.eq_ignore_ascii_case("ApplicationFrameHost") {
                let child_pid = unwrap_uwp_child_pid(hwnd, eff_pid);
                if child_pid > 0 {
                    eff_pid = child_pid;
                    let pair = ctx
                        .proc_cache
                        .entry(eff_pid)
                        .or_insert_with(|| query_proc_meta(eff_pid))
                        .clone();
                    proc_name = pair.0;
                    proc_path = pair.1;
                }
            }

            if proc_name.is_empty() {
                return BOOL::from(true);
            }

            let lower_name = proc_name.to_lowercase();
            if matches!(
                lower_name.as_str(),
                "textinputhost"
                    | "nvidia overlay"
                    | "shellexperiencehost"
                    | "searchhost"
                    | "startmenuexperiencehost"
                    | "lockapp"
                    | "deskpulse studio"
                    | "deskpulse-studio"
            ) {
                return BOOL::from(true);
            }
            if lower_name == "explorer"
                && cls != "CabinetWClass"
                && cls != "ExploreWClass"
                && cls != "#32770"
            {
                return BOOL::from(true);
            }

            let is_active = !iconic
                && !ctx.fg_hwnd.is_invalid()
                && (hwnd == ctx.fg_hwnd || GetAncestor(ctx.fg_hwnd, GA_ROOTOWNER) == hwnd);

            ctx.items.push(json!({
                "hwnd": hwnd.0 as isize,
                "pid": eff_pid,
                "name": proc_name,
                "title": title,
                "path": proc_path,
                "minimized": iconic,
                "active": is_active,
            }));

            BOOL::from(true)
        }

        let mut ctx = EnumCtx {
            self_pid: std::process::id(),
            fg_hwnd: unsafe { GetForegroundWindow() },
            proc_cache: HashMap::new(),
            items: Vec::new(),
        };

        unsafe {
            let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut EnumCtx as isize));
        }
        ctx.items
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Enumerates ALL active Windows 11 System Tray / Hidden Icons from
/// `HKCU\Control Panel\NotifyIconSettings` matched against live running processes,
/// complete with their native PNG `IconSnapshot` data URLs, friendly labels, and live window HWNDs.
pub fn get_tray_apps() -> Vec<Value> {
    #[cfg(windows)]
    {
        use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System, UpdateKind};
        use windows::Win32::System::Registry::{
            RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
            KEY_READ, REG_BINARY, REG_DWORD, REG_SZ, REG_VALUE_TYPE,
        };

        fn resolve_known_folder(raw: &str) -> String {
            let trimmed = raw.trim();
            let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
            let pf86 = std::env::var("ProgramFiles(x86)")
                .unwrap_or_else(|_| r"C:\Program Files (x86)".into());
            let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
            let sys32 = format!(r"{sys_root}\System32");
            let local_app = std::env::var("LOCALAPPDATA").unwrap_or_default();
            let roaming_app = std::env::var("APPDATA").unwrap_or_default();
            let mappings = [
                ("{6D809377-6AF0-444B-8957-A3773F02200E}", pf.as_str()),
                ("{7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}", pf86.as_str()),
                ("{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}", sys32.as_str()),
                ("{F38BF404-1D43-42F2-9305-67DE0B28FC23}", sys_root.as_str()),
                ("{F1B32785-6FBA-4FCF-9D55-7B8E7F157091}", local_app.as_str()),
                ("{3EB685DB-65F9-4CF6-A03A-E3EF65729F3D}", roaming_app.as_str()),
            ];
            let upper = trimmed.to_ascii_uppercase();
            for (guid, target) in mappings {
                if !target.is_empty() && upper.starts_with(guid) {
                    return format!("{target}{}", &trimmed[guid.len()..]);
                }
            }
            trimmed.to_string()
        }

        fn reg_read_string(hkey: HKEY, name: &windows::core::PCWSTR) -> Option<String> {
            unsafe {
                let mut kind = REG_VALUE_TYPE::default();
                let mut size: u32 = 0;
                if RegQueryValueExW(hkey, *name, None, Some(&mut kind), None, Some(&mut size))
                    .is_err()
                    || size == 0
                    || size > 8192
                    || kind != REG_SZ
                {
                    return None;
                }
                let mut buf = vec![0u8; size as usize];
                if RegQueryValueExW(
                    hkey,
                    *name,
                    None,
                    Some(&mut kind),
                    Some(buf.as_mut_ptr()),
                    Some(&mut size),
                )
                .is_err()
                {
                    return None;
                }
                let u16s: Vec<u16> = buf[..(size as usize).min(buf.len())]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .take_while(|&v| v != 0)
                    .collect();
                let s = String::from_utf16_lossy(&u16s).trim().to_string();
                if s.is_empty() { None } else { Some(s) }
            }
        }

        fn reg_read_dword(hkey: HKEY, name: &windows::core::PCWSTR) -> Option<u32> {
            unsafe {
                let mut kind = REG_VALUE_TYPE::default();
                let mut val: u32 = 0;
                let mut size: u32 = std::mem::size_of::<u32>() as u32;
                if RegQueryValueExW(
                    hkey,
                    *name,
                    None,
                    Some(&mut kind),
                    Some(&mut val as *mut u32 as *mut u8),
                    Some(&mut size),
                )
                .is_ok()
                    && kind == REG_DWORD
                {
                    Some(val)
                } else {
                    None
                }
            }
        }

        fn reg_read_binary(hkey: HKEY, name: &windows::core::PCWSTR) -> Option<Vec<u8>> {
            unsafe {
                let mut kind = REG_VALUE_TYPE::default();
                let mut size: u32 = 0;
                if RegQueryValueExW(hkey, *name, None, Some(&mut kind), None, Some(&mut size))
                    .is_err()
                    || size == 0
                    || size > 262_144
                    || kind != REG_BINARY
                {
                    return None;
                }
                let mut buf = vec![0u8; size as usize];
                if RegQueryValueExW(
                    hkey,
                    *name,
                    None,
                    Some(&mut kind),
                    Some(buf.as_mut_ptr()),
                    Some(&mut size),
                )
                .is_err()
                {
                    return None;
                }
                buf.truncate(size as usize);
                Some(buf)
            }
        }

        fn clean_tray_name(raw_tip: &str, exe_path: &str, icon_guid: &str) -> (String, bool, &'static str) {
            let exe_lower = exe_path.to_lowercase();
            let file_stem = Path::new(exe_path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("App")
                .trim();
            let guid_upper = icon_guid.trim().to_ascii_uppercase();

            if exe_lower.ends_with(r"\securityhealthsystray.exe") {
                return ("Windows-Sicherheit".into(), true, "windowsdefender:");
            }
            if exe_lower.ends_with(r"\explorer.exe") {
                if guid_upper == "{6DA68F06-00F1-4E6E-8158-7F1FFD4F9DB9}" {
                    return ("Bluetooth".into(), true, "ms-settings:bluetooth");
                }
                if guid_upper == "{7820AE78-23E3-4229-82C1-E41CB67D5B9C}" {
                    return ("USB / Hardware".into(), true, "hotplug");
                }
                return ("Explorer".into(), true, "");
            }

            let tip_first = raw_tip
                .lines()
                .next()
                .unwrap_or("")
                .trim();
            let tip_l = tip_first.to_lowercase();

            if exe_lower.contains("jucheck") || exe_lower.contains("jusched") || tip_l.contains("java-update") || tip_l.contains("java update") {
                return ("Java Update".into(), false, "");
            }
            if exe_lower.contains("nvcontainer") || tip_l.contains("nvidia einstellungen") {
                return ("NVIDIA".into(), false, "");
            }
            if exe_lower.contains("voicemeeter") || tip_l.contains("voicemeeter") {
                return ("Voicemeeter".into(), false, "");
            }
            if exe_lower.contains("whatsapp") || file_stem.eq_ignore_ascii_case("whatsapp.root") {
                return ("WhatsApp".into(), false, "");
            }
            if exe_lower.contains("opera gx") {
                return ("Opera GX".into(), false, "");
            }
            if exe_lower.contains("deskpulse") {
                return ("DeskPulse".into(), false, "");
            }
            if exe_lower.contains("streampulse") {
                return ("StreamPulse".into(), false, "");
            }
            if exe_lower.contains("fxsound") {
                return ("FxSound".into(), false, "");
            }
            if exe_lower.contains("roccat_swarm") || tip_l.contains("roccat swarm") {
                return ("Swarm".into(), false, "");
            }
            if exe_lower.contains("ubisoft") || exe_lower.contains("upc.exe") {
                return ("Ubisoft".into(), false, "");
            }
            if !tip_first.is_empty() && tip_first.chars().count() <= 24 {
                return (tip_first.to_string(), false, "");
            }
            (file_stem.to_string(), false, "")
        }

        // 1. Live running process executable paths -> PID
        let mut sys = System::new_with_specifics(
            RefreshKind::nothing()
                .with_processes(ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet)),
        );
        sys.refresh_processes(ProcessesToUpdate::All, true);
        let mut proc_by_path: HashMap<String, u32> = HashMap::new();
        for (pid, proc_info) in sys.processes() {
            if let Some(exe) = proc_info.exe() {
                let key = exe.to_string_lossy().to_lowercase();
                proc_by_path.entry(key).or_insert(pid.as_u32());
            }
        }

        // 2. Map live visible window HWNDs by PID & executable path
        let running_wins = get_running_apps();
        let mut hwnd_by_pid: HashMap<u32, isize> = HashMap::new();
        let mut hwnd_by_path: HashMap<String, isize> = HashMap::new();
        for w in &running_wins {
            let hwnd = w["hwnd"].as_i64().unwrap_or(0) as isize;
            if hwnd == 0 {
                continue;
            }
            if let Some(pid) = w["pid"].as_u64() {
                hwnd_by_pid.entry(pid as u32).or_insert(hwnd);
            }
            if let Some(p) = w["path"].as_str() {
                hwnd_by_path.entry(p.to_lowercase()).or_insert(hwnd);
            }
        }

        // 3. Read HKCU\Control Panel\NotifyIconSettings
        let mut dedup: HashMap<String, (usize, Value)> = HashMap::new();
        unsafe {
            let mut root_key = HKEY::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                w!("Control Panel\\NotifyIconSettings"),
                0,
                KEY_READ,
                &mut root_key,
            )
            .is_ok()
            {
                let mut idx: u32 = 0;
                let mut name_buf = [0u16; 256];
                loop {
                    let mut name_len: u32 = name_buf.len() as u32;
                    let status = RegEnumKeyExW(
                        root_key,
                        idx,
                        windows::core::PWSTR(name_buf.as_mut_ptr()),
                        &mut name_len,
                        None,
                        windows::core::PWSTR::null(),
                        None,
                        None,
                    );
                    if status.is_err() {
                        break;
                    }
                    idx += 1;
                    let sub_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
                    let mut sub_wide: Vec<u16> = sub_name.encode_utf16().collect();
                    sub_wide.push(0);
                    let mut sub_key = HKEY::default();
                    if RegOpenKeyExW(
                        root_key,
                        windows::core::PCWSTR(sub_wide.as_ptr()),
                        0,
                        KEY_READ,
                        &mut sub_key,
                    )
                    .is_err()
                    {
                        continue;
                    }

                    let promoted = reg_read_dword(sub_key, &w!("IsPromoted")).unwrap_or(0);
                    let raw_exe = reg_read_string(sub_key, &w!("ExecutablePath"));
                    let raw_tip = reg_read_string(sub_key, &w!("InitialTooltip")).unwrap_or_default();
                    let icon_guid = reg_read_string(sub_key, &w!("IconGuid")).unwrap_or_default();
                    let snap_bytes = reg_read_binary(sub_key, &w!("IconSnapshot"));
                    let _ = RegCloseKey(sub_key);

                    // Skip promoted icons already pinned on the native taskbar
                    if promoted == 1 {
                        continue;
                    }
                    let Some(raw_exe) = raw_exe else {
                        continue;
                    };
                    let exe_path = resolve_known_folder(&raw_exe);
                    let exe_lower = exe_path.to_lowercase();
                    let Some(&pid) = proc_by_path.get(&exe_lower) else {
                        continue;
                    };

                    // Skip blank internal explorer.exe stub (no IconGuid and no Tooltip)
                    if exe_lower.ends_with(r"\explorer.exe")
                        && icon_guid.trim().is_empty()
                        && raw_tip.trim().is_empty()
                    {
                        continue;
                    }

                    let (friendly_name, is_system, system_action) =
                        clean_tray_name(&raw_tip, &exe_path, &icon_guid);

                    let mut snap_url: Option<String> = None;
                    let mut snap_len = 0usize;
                    if let Some(ref bytes) = snap_bytes {
                        // Verify PNG magic signature before emitting data URL
                        if bytes.len() > 16
                            && bytes[0] == 0x89
                            && bytes[1] == 0x50
                            && bytes[2] == 0x4E
                            && bytes[3] == 0x47
                        {
                            snap_len = bytes.len();
                            snap_url = Some(format!("data:image/png;base64,{}", B64.encode(bytes)));
                        }
                    }

                    // Match live window HWND (handle Opera GX assistant -> main opera.exe too)
                    let mut hwnd = hwnd_by_pid
                        .get(&pid)
                        .or_else(|| hwnd_by_path.get(&exe_lower))
                        .copied()
                        .unwrap_or(0);
                    if hwnd == 0 && exe_lower.contains("opera gx") {
                        hwnd = running_wins
                            .iter()
                            .find(|w| {
                                w["path"]
                                    .as_str()
                                    .map(|p| p.to_lowercase().contains("opera"))
                                    .unwrap_or(false)
                            })
                            .and_then(|w| w["hwnd"].as_i64())
                            .unwrap_or(0) as isize;
                    }

                    let tooltip = if !raw_tip.trim().is_empty() {
                        raw_tip.trim().to_string()
                    } else {
                        friendly_name.clone()
                    };

                    let launch_path = if exe_lower.contains("opera gx") && exe_lower.contains("assistant") {
                        Path::new(&exe_path)
                            .parent()
                            .and_then(|p| p.parent())
                            .map(|p| p.join("opera.exe"))
                            .filter(|p| p.exists())
                            .map(|p| p.to_string_lossy().to_string())
                            .unwrap_or_else(|| exe_path.clone())
                    } else {
                        exe_path.clone()
                    };

                    let dedup_key = if is_system {
                        format!("sys:{}", friendly_name.to_lowercase())
                    } else {
                        format!("app:{}", friendly_name.to_lowercase())
                    };

                    let item = json!({
                        "id": sub_name,
                        "name": friendly_name,
                        "tooltip": tooltip,
                        "title": tooltip,
                        "path": launch_path,
                        "pid": pid,
                        "hwnd": hwnd,
                        "isSystem": is_system,
                        "systemAction": system_action,
                        "iconSnapshot": snap_url.unwrap_or_default(),
                    });

                    match dedup.get(&dedup_key) {
                        Some((existing_len, _)) if *existing_len >= snap_len => {}
                        _ => {
                            dedup.insert(dedup_key, (snap_len, item));
                        }
                    }
                }
                let _ = RegCloseKey(root_key);
            }
        }

        // Fallback if NotifyIconSettings yielded nothing: return running apps
        if dedup.is_empty() {
            return running_wins;
        }

        let mut list: Vec<Value> = dedup.into_values().map(|(_, v)| v).collect();
        list.sort_by(|a, b| {
            let sa = a["isSystem"].as_bool().unwrap_or(false);
            let sb = b["isSystem"].as_bool().unwrap_or(false);
            sa.cmp(&sb).then_with(|| {
                let na = a["name"].as_str().unwrap_or("").to_lowercase();
                let nb = b["name"].as_str().unwrap_or("").to_lowercase();
                na.cmp(&nb)
            })
        });
        list
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Reliably restores and focuses a target window using thread-input attachment & topmost nudge.
pub fn focus_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        let root = HWND(hwnd as *mut c_void);
        if !IsWindow(root).as_bool() {
            return false;
        }

        if IsIconic(root).as_bool() {
            let _ = ShowWindowAsync(root, SW_RESTORE);
        } else if !IsWindowVisible(root).as_bool() {
            let _ = ShowWindowAsync(root, SW_SHOW);
        }

        let mut target = root;
        let popup = GetLastActivePopup(root);
        if !popup.is_invalid()
            && popup != root
            && IsWindowVisible(popup).as_bool()
            && IsWindowEnabled(popup).as_bool()
        {
            target = popup;
        }

        let fg = GetForegroundWindow();
        let fg_thread = if !fg.is_invalid() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let target_thread = GetWindowThreadProcessId(target, None);
        let cur_thread = GetCurrentThreadId();

        let attached_fg = fg_thread != 0
            && fg_thread != cur_thread
            && AttachThreadInput(cur_thread, fg_thread, true).as_bool();
        let attached_target = target_thread != 0
            && target_thread != cur_thread
            && target_thread != fg_thread
            && AttachThreadInput(cur_thread, target_thread, true).as_bool();

        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let _ = BringWindowToTop(target);
        let _ = SetForegroundWindow(target);

        if GetForegroundWindow() != target || IsIconic(root).as_bool() {
            let was_topmost = (GetWindowLongW(target, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0) != 0;
            if !was_topmost {
                let _ = SetWindowPos(target, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
                let _ = SetWindowPos(target, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            }
            SwitchToThisWindow(target, true);
            let _ = SetForegroundWindow(target);
        }

        let after_fg = GetForegroundWindow();
        let focused =
            after_fg == target || after_fg == root || GetAncestor(after_fg, GA_ROOTOWNER) == root;

        if attached_target {
            let _ = AttachThreadInput(cur_thread, target_thread, false);
        }
        if attached_fg {
            let _ = AttachThreadInput(cur_thread, fg_thread, false);
        }
        focused
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Minimizes a target window asynchronously (`ShowWindowAsync(SW_MINIMIZE)`).
pub fn minimize_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        let h = HWND(hwnd as *mut c_void);
        if !IsWindow(h).as_bool() {
            return false;
        }
        ShowWindowAsync(h, SW_MINIMIZE).as_bool()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Maximizes a target window (`ShowWindow(SW_MAXIMIZE)`).
pub fn maximize_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        let h = HWND(hwnd as *mut c_void);
        if !IsWindow(h).as_bool() {
            return false;
        }
        let _ = ShowWindow(h, SW_MAXIMIZE);
        true
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Sends `WM_CLOSE` to a target window cleanly.
pub fn close_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        let h = HWND(hwnd as *mut c_void);
        if !IsWindow(h).as_bool() {
            return false;
        }
        PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Finds the primary top-level window for a given process ID and focuses it.
pub fn focus_pid(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(windows)]
    {
        struct FindCtx {
            target_pid: u32,
            best_hwnd: HWND,
            fallback_hwnd: HWND,
        }

        unsafe extern "system" fn find_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam.0 as *mut FindCtx);
            let mut wpid: u32 = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut wpid));
            if wpid != ctx.target_pid {
                return BOOL::from(true);
            }
            if !IsWindowVisible(hwnd).as_bool() {
                return BOOL::from(true);
            }
            if ctx.fallback_hwnd.is_invalid() {
                ctx.fallback_hwnd = hwnd;
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let has_owner = GetWindow(hwnd, GW_OWNER)
                .map(|o| !o.is_invalid())
                .unwrap_or(false);
            if (ex & WS_EX_TOOLWINDOW.0) == 0 && !has_owner && GetWindowTextLengthW(hwnd) > 0 {
                ctx.best_hwnd = hwnd;
                return BOOL::from(false);
            }
            BOOL::from(true)
        }

        let mut ctx = FindCtx {
            target_pid: pid,
            best_hwnd: HWND::default(),
            fallback_hwnd: HWND::default(),
        };
        unsafe {
            let _ = EnumWindows(Some(find_proc), LPARAM(&mut ctx as *mut FindCtx as isize));
        }

        let target = if !ctx.best_hwnd.is_invalid() {
            ctx.best_hwnd
        } else {
            ctx.fallback_hwnd
        };
        if !target.is_invalid() {
            return focus_window(target.0 as isize);
        }
        false
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
unsafe fn measure_dwm_frame_pads(hwnd: HWND) -> (i32, i32, i32, i32) {
    let mut wr = RECT::default();
    let mut er = RECT::default();
    if GetWindowRect(hwnd, &mut wr).is_ok()
        && DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut er as *mut RECT as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
    {
        let l = (er.left - wr.left).clamp(0, 40);
        let t = (er.top - wr.top).clamp(0, 40);
        let r = (wr.right - er.right).clamp(0, 40);
        let b = (wr.bottom - er.bottom).clamp(0, 40);
        return (l, t, r, b);
    }
    (0, 0, 0, 0)
}

/// Snaps a window to exact visual screen coordinates with DWM extended frame border compensation.
pub fn snap_window(hwnd: isize, x: i32, y: i32, w: i32, h_px: i32) -> bool {
    ensure_dpi_aware();
    if hwnd == 0 || w < 80 || h_px < 60 {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        let h = HWND(hwnd as *mut c_void);
        if !IsWindow(h).as_bool() {
            return false;
        }

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return false;
        }

        let cls = get_window_class(h);
        if matches!(
            cls.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return false;
        }

        if IsZoomed(h).as_bool() || IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
            let mut waited = 0;
            while waited < 60 && (IsZoomed(h).as_bool() || IsIconic(h).as_bool()) {
                thread::sleep(Duration::from_millis(2));
                waited += 2;
            }
        }

        let (pad_l, pad_t, pad_r, pad_b) = measure_dwm_frame_pads(h);
        let ok = SetWindowPos(
            h,
            HWND_TOP,
            x - pad_l,
            y - pad_t,
            w + pad_l + pad_r,
            h_px + pad_t + pad_b,
            SWP_SHOWWINDOW | SWP_FRAMECHANGED,
        )
        .is_ok();

        if ok {
            // Single-pass post-move DPI/frame verification & correction
            let mut after_er = RECT::default();
            if DwmGetWindowAttribute(
                h,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut after_er as *mut RECT as *mut c_void,
                std::mem::size_of::<RECT>() as u32,
            )
            .is_ok()
            {
                let dx = (after_er.left - x).abs();
                let dy = (after_er.top - y).abs();
                let dw = ((after_er.right - after_er.left) - w).abs();
                let dh = ((after_er.bottom - after_er.top) - h_px).abs();
                if dx > 1 || dy > 1 || dw > 1 || dh > 1 {
                    let (pl2, pt2, pr2, pb2) = measure_dwm_frame_pads(h);
                    let _ = SetWindowPos(
                        h,
                        HWND_TOP,
                        x - pl2,
                        y - pt2,
                        w + pl2 + pr2,
                        h_px + pt2 + pb2,
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                }
            }

            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let _ = BringWindowToTop(h);
            let _ = SetForegroundWindow(h);
        }

        ok
    }
    #[cfg(not(windows))]
    {
        let _ = (x, y, w, h_px);
        false
    }
}

/// Snaps a window to a monitor work-area preset: `"left"`, `"right"`, `"center"`, `"top"`, `"bottom"`.
pub fn snap_window_preset(hwnd: isize, preset: &str) -> bool {
    ensure_dpi_aware();
    if hwnd == 0 {
        return false;
    }
    let work = {
        #[cfg(windows)]
        unsafe {
            let h = HWND(hwnd as *mut c_void);
            if !IsWindow(h).as_bool() {
                return false;
            }
            let hmon = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO::default();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(hmon, &mut info).as_bool() {
                let wk = info.rcWork;
                Some((wk.left, wk.top, wk.right - wk.left, wk.bottom - wk.top))
            } else {
                None
            }
        }
        #[cfg(not(windows))]
        {
            None::<(i32, i32, i32, i32)>
        }
    }
    .or_else(|| {
        let mons = get_monitors();
        mons.iter()
            .find(|m| m.is_primary)
            .or_else(|| mons.first())
            .map(|m| (m.work_x, m.work_y, m.work_width, m.work_height))
    });

    let Some((wx, wy, ww, wh)) = work else {
        return false;
    };
    if ww < 160 || wh < 120 {
        return false;
    }

    let key = preset.trim().to_lowercase();
    let (x, y, w, h_px) = match key.as_str() {
        "left" | "snap_left" | "snap-left" => (wx, wy, ww / 2, wh),
        "right" | "snap_right" | "snap-right" => {
            let half = ww / 2;
            (wx + half, wy, ww - half, wh)
        }
        "top" | "snap_top" | "snap-top" => (wx, wy, ww, wh / 2),
        "bottom" | "snap_bottom" | "snap-bottom" => {
            let half = wh / 2;
            (wx, wy + half, ww, wh - half)
        }
        "center" | "snap_center" | "snap-center" => {
            let cw = ((ww as f64) * 0.70).round() as i32;
            let ch = ((wh as f64) * 0.78).round() as i32;
            (wx + (ww - cw) / 2, wy + (wh - ch) / 2, cw, ch)
        }
        _ => return false,
    };

    snap_window(hwnd, x, y, w, h_px)
}

/// Detects whether a genuine third-party application is running fullscreen on the primary monitor
/// (ignores DeskPulse windows, Progman, WorkerW, Shell_TrayWnd, and system shell overlays).
pub fn is_foreground_fullscreen() -> bool {
    ensure_dpi_aware();
    #[cfg(windows)]
    unsafe {
        let self_pid = std::process::id();

        let is_excluded_class = |cls: &str| -> bool {
            matches!(
                cls,
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "NotifyIconOverflowWindow"
                    | "DV2ControlHost"
                    | "SysShadow"
                    | "XamlExplorerHostIslandWindow"
                    | "TopLevelWindowForOverflowXamlIsland"
                    | "Shell_InputSwitchTopLevelWindow"
                    | "ApplicationManager_ImmersiveShellWindow"
                    | "Windows.UI.Input.InputSite.WindowClass"
                    | "CEF-OSC-WIDGET"
                    | "EdgeUiInputTopWndClass"
                    | "NativeHWNDHost"
            )
        };

        let is_excluded_proc = |name: &str| -> bool {
            let lower = name.to_lowercase();
            matches!(
                lower.as_str(),
                "shellexperiencehost"
                    | "startmenuexperiencehost"
                    | "searchhost"
                    | "textinputhost"
                    | "lockapp"
                    | "nvidia overlay"
                    | "nvidia share"
                    | "gamebar"
                    | "rtss"
            )
        };

        // 1. Instant false if Windows Start/Search/Taskbar or DeskPulse UI is foreground
        let fg = GetForegroundWindow();
        if !fg.is_invalid()
            && IsWindow(fg).as_bool()
            && IsWindowVisible(fg).as_bool()
            && !IsIconic(fg).as_bool()
        {
            let mut fg_pid: u32 = 0;
            GetWindowThreadProcessId(fg, Some(&mut fg_pid));
            if fg_pid == self_pid {
                let title = get_window_title(fg);
                if title != "DeskPulse Fence" && title != "DeskPulse Widget" {
                    return false;
                }
            }
            let fg_cls = get_window_class(fg);
            if matches!(
                fg_cls.as_str(),
                "Shell_TrayWnd"
                    | "XamlExplorerHostIslandWindow"
                    | "TopLevelWindowForOverflowXamlIsland"
                    | "MultitaskingViewFrame"
            ) {
                return false;
            }
            let (fg_proc, _) = query_proc_meta(fg_pid);
            let fg_proc_l = fg_proc.to_lowercase();
            if matches!(
                fg_proc_l.as_str(),
                "startmenuexperiencehost" | "searchhost" | "shellexperiencehost"
            ) {
                return false;
            }
        }

        // 2. Primary monitor geometry & D3D notification state
        let h_primary = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(h_primary, &mut mi).as_bool() {
            return false;
        }
        let m = mi.rcMonitor;
        let w = mi.rcWork;
        let has_reserved_work =
            w.top != m.top || w.bottom != m.bottom || w.left != m.left || w.right != m.right;

        let quns = SHQueryUserNotificationState().ok();
        let is_d3d_full = quns == Some(QUNS_RUNNING_D3D_FULL_SCREEN);
        let is_quns_busy = quns == Some(QUNS_BUSY);

        struct FsCtx<'a> {
            self_pid: u32,
            h_primary: HMONITOR,
            m: RECT,
            has_reserved_work: bool,
            is_d3d_full: bool,
            is_quns_busy: bool,
            found_top_app: bool,
            top_is_fullscreen: bool,
            is_excluded_class: &'a dyn Fn(&str) -> bool,
            is_excluded_proc: &'a dyn Fn(&str) -> bool,
        }

        unsafe extern "system" fn fs_enum(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam.0 as *mut FsCtx);
            if hwnd.is_invalid()
                || !IsWindow(hwnd).as_bool()
                || !IsWindowVisible(hwnd).as_bool()
                || IsIconic(hwnd).as_bool()
            {
                return BOOL::from(true);
            }

            let mut cloaked: u32 = 0;
            let _ = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut c_void,
                std::mem::size_of::<u32>() as u32,
            );
            if cloaked != 0 {
                return BOOL::from(true);
            }

            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == ctx.self_pid {
                return BOOL::from(true);
            }

            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if (ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0)) != 0 {
                return BOOL::from(true);
            }

            let cls = get_window_class(hwnd);
            if (ctx.is_excluded_class)(&cls) {
                return BOOL::from(true);
            }

            let (proc_name, _) = query_proc_meta(pid);
            if (ctx.is_excluded_proc)(&proc_name) {
                return BOOL::from(true);
            }

            if MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) != ctx.h_primary {
                return BOOL::from(true);
            }

            let mut r = RECT::default();
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut r as *mut RECT as *mut c_void,
                std::mem::size_of::<RECT>() as u32,
            )
            .is_err()
                && GetWindowRect(hwnd, &mut r).is_err()
            {
                return BOOL::from(true);
            }

            if (r.right - r.left) < 200 || (r.bottom - r.top) < 150 {
                return BOOL::from(true);
            }

            ctx.found_top_app = true;
            let covers_monitor = r.left <= ctx.m.left + 4
                && r.top <= ctx.m.top + 4
                && r.right >= ctx.m.right - 4
                && r.bottom >= ctx.m.bottom - 4;

            if !covers_monitor {
                ctx.top_is_fullscreen = false;
                return BOOL::from(false);
            }

            if ctx.is_d3d_full || ctx.has_reserved_work {
                ctx.top_is_fullscreen = true;
                return BOOL::from(false);
            }

            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            let has_caption = (style & WS_CAPTION.0) == WS_CAPTION.0;
            let has_thick = (style & WS_THICKFRAME.0) == WS_THICKFRAME.0;
            let zoomed = IsZoomed(hwnd).as_bool();
            ctx.top_is_fullscreen = !has_caption || !has_thick || (!zoomed && ctx.is_quns_busy);
            BOOL::from(false)
        }

        let mut ctx = FsCtx {
            self_pid,
            h_primary,
            m,
            has_reserved_work,
            is_d3d_full,
            is_quns_busy,
            found_top_app: false,
            top_is_fullscreen: false,
            is_excluded_class: &is_excluded_class,
            is_excluded_proc: &is_excluded_proc,
        };
        let _ = EnumWindows(Some(fs_enum), LPARAM(&mut ctx as *mut FsCtx as isize));
        ctx.found_top_app && ctx.top_is_fullscreen
    }
    #[cfg(not(windows))]
    {
        false
    }
}

// ============================================================================
// Native GDI Screen Capture (15 FPS Remote Desktop & AI Screen Vision)
// ============================================================================

/// Captures a monitor via native Win32 GDI `BitBlt` + `GetDIBits` and encodes a JPEG byte buffer.
pub fn capture_monitor_jpeg(
    display_id: Option<&str>,
    target_w: u32,
    quality: u8,
) -> Option<Vec<u8>> {
    ensure_dpi_aware();
    #[cfg(windows)]
    {
        let monitors = get_monitors();
        let chosen = if let Some(req) = display_id.map(|s| s.trim()).filter(|s| !s.is_empty()) {
            monitors
                .iter()
                .find(|m| {
                    m.id.eq_ignore_ascii_case(req)
                        || m.name.eq_ignore_ascii_case(req)
                        || m.index.to_string() == req
                })
                .or_else(|| monitors.iter().find(|m| m.is_primary))
                .or_else(|| monitors.first())
        } else {
            monitors
                .iter()
                .find(|m| m.is_primary)
                .or_else(|| monitors.first())
        }?;

        let src_x = chosen.x;
        let src_y = chosen.y;
        let src_w = chosen.width;
        let src_h = chosen.height;
        if src_w <= 0 || src_h <= 0 {
            return None;
        }

        let dst_w = if target_w > 0 && target_w < (src_w as u32) {
            target_w as i32
        } else {
            src_w
        };
        let dst_h = if dst_w < src_w {
            (((src_h as f64) * (dst_w as f64) / (src_w as f64)).round() as i32).max(1)
        } else {
            src_h
        };

        let bgra = unsafe {
            use windows::Win32::Graphics::Gdi::{
                SetBrushOrgEx, SetStretchBltMode, StretchBlt, HALFTONE,
            };
            let hdc_screen = GetDC(HWND::default());
            if hdc_screen.is_invalid() {
                return None;
            }
            let hdc_mem = CreateCompatibleDC(hdc_screen);
            if hdc_mem.is_invalid() {
                ReleaseDC(HWND::default(), hdc_screen);
                return None;
            }
            let hbmp = CreateCompatibleBitmap(hdc_screen, dst_w, dst_h);
            if hbmp.is_invalid() {
                let _ = DeleteDC(hdc_mem);
                ReleaseDC(HWND::default(), hdc_screen);
                return None;
            }

            let old_obj = SelectObject(hdc_mem, hbmp);
            let blt_ok = if dst_w == src_w && dst_h == src_h {
                BitBlt(hdc_mem, 0, 0, dst_w, dst_h, hdc_screen, src_x, src_y, SRCCOPY).is_ok()
            } else {
                let _ = SetStretchBltMode(hdc_mem, HALFTONE);
                let _ = SetBrushOrgEx(hdc_mem, 0, 0, None);
                StretchBlt(
                    hdc_mem,
                    0,
                    0,
                    dst_w,
                    dst_h,
                    hdc_screen,
                    src_x,
                    src_y,
                    src_w,
                    src_h,
                    SRCCOPY,
                )
                .as_bool()
            };

            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: dst_w,
                    biHeight: -dst_h, // Top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let byte_len = (dst_w as usize) * (dst_h as usize) * 4;
            let mut pixels = vec![0u8; byte_len];
            let lines = if blt_ok {
                GetDIBits(
                    hdc_mem,
                    hbmp,
                    0,
                    dst_h as u32,
                    Some(pixels.as_mut_ptr() as *mut c_void),
                    &mut bmi,
                    DIB_RGB_COLORS,
                )
            } else {
                0
            };

            SelectObject(hdc_mem, old_obj);
            let _ = DeleteObject(hbmp);
            let _ = DeleteDC(hdc_mem);
            ReleaseDC(HWND::default(), hdc_screen);

            if lines == 0 {
                return None;
            }
            pixels
        };

        // Fast BGRA -> RGB conversion directly at target resolution (zero CPU resize!)
        let pixel_count = (dst_w as usize) * (dst_h as usize);
        let mut rgb = Vec::with_capacity(pixel_count * 3);
        for chunk in bgra.chunks_exact(4) {
            rgb.push(chunk[2]); // R
            rgb.push(chunk[1]); // G
            rgb.push(chunk[0]); // B
        }

        let final_img = RgbImage::from_raw(dst_w as u32, dst_h as u32, rgb)?;

        let mut jpeg_buf = Vec::with_capacity(64 * 1024);
        let mut enc = JpegEncoder::new_with_quality(&mut jpeg_buf, quality.clamp(10, 100));
        enc.encode(
            final_img.as_raw(),
            final_img.width(),
            final_img.height(),
            image::ExtendedColorType::Rgb8,
        )
        .ok()?;

        Some(jpeg_buf)
    }
    #[cfg(not(windows))]
    {
        let _ = (display_id, target_w, quality);
        None
    }
}

// ============================================================================
// Desktop Items, Hidden Attributes, Pins, Start Menu & System Actions
// ============================================================================

#[cfg(windows)]
fn known_folder_path(folder_id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let pwstr = SHGetKnownFolderPath(folder_id, KF_FLAG_DEFAULT, None).ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const c_void));
        s.filter(|p| !p.is_empty()).map(PathBuf::from)
    }
}

fn user_desktop_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(p) = known_folder_path(&FOLDERID_Desktop) {
        return p;
    }
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\Users\\Default".to_string());
    PathBuf::from(home).join("Desktop")
}

fn public_desktop_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(p) = known_folder_path(&FOLDERID_PublicDesktop) {
        return p;
    }
    let pub_dir = std::env::var("PUBLIC").unwrap_or_else(|_| "C:\\Users\\Public".to_string());
    PathBuf::from(pub_dir).join("Desktop")
}

fn describe_desktop_path(path: &Path) -> Value {
    let is_dir = fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false);
    let raw_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    let ext = if is_dir {
        String::new()
    } else {
        path.extension()
            .and_then(|s| s.to_str())
            .map(|e| format!(".{}", e.to_lowercase()))
            .unwrap_or_default()
    };

    let display_name = if !is_dir && matches!(ext.as_str(), ".lnk" | ".exe" | ".url") {
        raw_name[..raw_name.len().saturating_sub(ext.len())].to_string()
    } else {
        raw_name
    };

    json!({
        "name": if display_name.is_empty() { path.to_string_lossy().to_string() } else { display_name },
        "path": path.to_string_lossy().to_string(),
        "isDirectory": is_dir,
        "ext": ext,
    })
}

/// Scans both the current user's Desktop and the Public Desktop for files and folders.
pub fn scan_desktop_items() -> Vec<Value> {
    let dirs = [user_desktop_dir(), public_desktop_dir()];
    let mut seen: HashSet<String> = HashSet::new();
    let mut items = Vec::new();

    for dir in dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name().to_string_lossy().to_string();
            if file_name.eq_ignore_ascii_case("desktop.ini")
                || file_name.eq_ignore_ascii_case("thumbs.db")
            {
                continue;
            }
            let full = entry.path();
            let key = full.to_string_lossy().to_lowercase();
            if seen.insert(key) {
                items.push(describe_desktop_path(&full));
            }
        }
    }
    items
}

/// Sets or clears `FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM` on a file or folder
/// and notifies Explorer immediately (attributes + directory + association refresh).
pub fn set_path_hidden(path: &str, hidden: bool) -> bool {
    if path.trim().is_empty() {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        let wide = to_wide_null(path);
        let cur = GetFileAttributesW(PCWSTR(wide.as_ptr()));
        if cur == INVALID_FILE_ATTRIBUTES {
            return false;
        }
        let mask = FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0;
        let next = if hidden { cur | mask } else { cur & !mask };
        if next != cur
            && SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(next)).is_err()
        {
            return false;
        }
        SHChangeNotify(
            SHCNE_ATTRIBUTES,
            SHCNF_PATHW | SHCNF_FLUSHNOWAIT,
            Some(wide.as_ptr() as *const c_void),
            None,
        );
        if let Some(parent) = Path::new(path).parent() {
            let parent_wide = to_wide_null(&parent.to_string_lossy());
            SHChangeNotify(
                SHCNE_UPDATEDIR,
                SHCNF_PATHW | SHCNF_FLUSHNOWAIT,
                Some(parent_wide.as_ptr() as *const c_void),
                None,
            );
        }
        true
    }
    #[cfg(not(windows))]
    {
        let _ = (path, hidden);
        false
    }
}

fn stable_pin_id(prefix: &str, key: &str) -> String {
    // FNV-1a 64-bit hash for deterministic pin IDs without extra dependencies
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in key.to_lowercase().as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{}-{:012x}", prefix, hash & 0xffff_ffff_ffff)
}

/// Scans `%APPDATA%\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar` for `.lnk` pins.
pub fn scan_windows_taskbar_pins() -> Vec<Value> {
    let appdata = match std::env::var("APPDATA") {
        Ok(v) if !v.is_empty() => v,
        _ => return Vec::new(),
    };
    let pinned_dir = PathBuf::from(appdata)
        .join("Microsoft")
        .join("Internet Explorer")
        .join("Quick Launch")
        .join("User Pinned")
        .join("TaskBar");

    let Ok(entries) = fs::read_dir(&pinned_dir) else {
        return Vec::new();
    };

    let mut items = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let is_lnk = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("lnk"))
            .unwrap_or(false);
        if !is_lnk {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let full_str = path.to_string_lossy().to_string();
        items.push(json!({
            "id": stable_pin_id("winpin", &full_str),
            "name": name,
            "path": full_str,
        }));
    }
    items
}

fn walk_start_menu_dir(
    dir: &Path,
    depth: usize,
    seen: &mut HashSet<String>,
    out: &mut Vec<Value>,
) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_start_menu_dir(&path, depth + 1, seen, out);
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase())
            .unwrap_or_default();
        if ext != "lnk" && ext != "url" {
            continue;
        }
        let clean_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if clean_name.is_empty() {
            continue;
        }
        let lower = clean_name.to_lowercase();
        if lower.contains("uninstall")
            || lower.contains("deinstall")
            || lower == "readme"
            || lower == "about java"
        {
            continue;
        }
        if seen.insert(lower) {
            out.push(json!({
                "name": clean_name,
                "path": path.to_string_lossy().to_string(),
                "isUwp": false,
            }));
        }
    }
}

/// Scans Start Menu Programs directories (System + User) for `.lnk` and `.url` app shortcuts.
pub fn scan_start_menu_apps() -> Vec<Value> {
    let prog_data = std::env::var("PROGRAMDATA").unwrap_or_else(|_| "C:\\ProgramData".to_string());
    let app_data = std::env::var("APPDATA").unwrap_or_default();

    let mut roots = vec![PathBuf::from(prog_data)
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")];
    if !app_data.is_empty() {
        roots.push(
            PathBuf::from(app_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut results: Vec<Value> = Vec::new();
    for root in roots {
        walk_start_menu_dir(&root, 0, &mut seen, &mut results);
    }

    results.sort_by(|a, b| {
        let na = a["name"].as_str().unwrap_or("").to_lowercase();
        let nb = b["name"].as_str().unwrap_or("").to_lowercase();
        na.cmp(&nb)
    });
    results
}

/// Returns the user's primary quick-access folders (Desktop, Downloads, Documents, Pictures, Videos, Home).
pub fn get_quick_user_folders() -> Vec<Value> {
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\Users\\Default".to_string());
    let home_path = PathBuf::from(&home);

    #[cfg(windows)]
    let (desktop, downloads, documents, pictures, videos, profile) = (
        known_folder_path(&FOLDERID_Desktop).unwrap_or_else(|| home_path.join("Desktop")),
        known_folder_path(&FOLDERID_Downloads).unwrap_or_else(|| home_path.join("Downloads")),
        known_folder_path(&FOLDERID_Documents).unwrap_or_else(|| home_path.join("Documents")),
        known_folder_path(&FOLDERID_Pictures).unwrap_or_else(|| home_path.join("Pictures")),
        known_folder_path(&FOLDERID_Videos).unwrap_or_else(|| home_path.join("Videos")),
        known_folder_path(&FOLDERID_Profile).unwrap_or_else(|| home_path.clone()),
    );

    #[cfg(not(windows))]
    let (desktop, downloads, documents, pictures, videos, profile) = (
        home_path.join("Desktop"),
        home_path.join("Downloads"),
        home_path.join("Documents"),
        home_path.join("Pictures"),
        home_path.join("Videos"),
        home_path,
    );

    vec![
        json!({ "name": "Desktop", "path": desktop.to_string_lossy() }),
        json!({ "name": "Downloads", "path": downloads.to_string_lossy() }),
        json!({ "name": "Dokumente", "path": documents.to_string_lossy() }),
        json!({ "name": "Bilder", "path": pictures.to_string_lossy() }),
        json!({ "name": "Videos", "path": videos.to_string_lossy() }),
        json!({ "name": "Benutzerordner", "path": profile.to_string_lossy() }),
    ]
}

/// Fast 2-level case-insensitive substring file search across Desktop, Downloads, Documents, Pictures, Videos.
pub fn find_user_files(query: &str, limit: usize) -> Vec<Value> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() || limit == 0 {
        return Vec::new();
    }

    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\Users\\Default".to_string());
    let home_path = PathBuf::from(&home);

    #[cfg(windows)]
    let roots: Vec<(&str, PathBuf)> = vec![
        (
            "Desktop",
            known_folder_path(&FOLDERID_Desktop).unwrap_or_else(|| home_path.join("Desktop")),
        ),
        (
            "Downloads",
            known_folder_path(&FOLDERID_Downloads).unwrap_or_else(|| home_path.join("Downloads")),
        ),
        (
            "Dokumente",
            known_folder_path(&FOLDERID_Documents).unwrap_or_else(|| home_path.join("Documents")),
        ),
        (
            "Bilder",
            known_folder_path(&FOLDERID_Pictures).unwrap_or_else(|| home_path.join("Pictures")),
        ),
        (
            "Videos",
            known_folder_path(&FOLDERID_Videos).unwrap_or_else(|| home_path.join("Videos")),
        ),
    ];

    #[cfg(not(windows))]
    let roots: Vec<(&str, PathBuf)> = vec![
        ("Desktop", home_path.join("Desktop")),
        ("Downloads", home_path.join("Downloads")),
        ("Dokumente", home_path.join("Documents")),
        ("Bilder", home_path.join("Pictures")),
        ("Videos", home_path.join("Videos")),
    ];

    let should_skip = |name_lower: &str| -> bool {
        if name_lower.starts_with('.') {
            return true;
        }
        matches!(
            name_lower,
            "node_modules"
                | ".git"
                | "target"
                | "dist"
                | "build"
                | "__pycache__"
                | "$recycle.bin"
                | "system volume information"
                | "desktop.ini"
                | "thumbs.db"
        )
    };

    let mut results: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for (folder_label, root_path) in roots {
        if results.len() >= limit {
            break;
        }
        let Ok(entries) = fs::read_dir(&root_path) else {
            continue;
        };
        let mut subdirs: Vec<PathBuf> = Vec::new();

        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let lower = name.to_lowercase();
            if should_skip(&lower) {
                continue;
            }
            let path = entry.path();
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if lower.contains(&needle) {
                let path_str = path.to_string_lossy().to_string();
                let key = path_str.to_lowercase();
                if seen.insert(key) {
                    results.push(json!({
                        "name": name,
                        "path": path_str,
                        "folder": folder_label,
                        "isDir": is_dir
                    }));
                    if results.len() >= limit {
                        return results;
                    }
                }
            }
            if is_dir && subdirs.len() < 80 {
                subdirs.push(path);
            }
        }

        for sub in subdirs {
            if results.len() >= limit {
                break;
            }
            let Ok(sub_entries) = fs::read_dir(&sub) else {
                continue;
            };
            let sub_folder = sub
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| format!("{folder_label}\\{s}"))
                .unwrap_or_else(|| folder_label.to_string());
            for entry in sub_entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                let lower = name.to_lowercase();
                if should_skip(&lower) {
                    continue;
                }
                if lower.contains(&needle) {
                    let path = entry.path();
                    let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                    let path_str = path.to_string_lossy().to_string();
                    let key = path_str.to_lowercase();
                    if seen.insert(key) {
                        results.push(json!({
                            "name": name,
                            "path": path_str,
                            "folder": sub_folder,
                            "isDir": is_dir
                        }));
                        if results.len() >= limit {
                            return results;
                        }
                    }
                }
            }
        }
    }

    results
}

/// Returns the most recently used Windows files from `%APPDATA%\Microsoft\Windows\Recent`.
pub fn get_recent_files() -> Vec<Value> {
    let appdata = match std::env::var("APPDATA") {
        Ok(v) if !v.is_empty() => v,
        _ => return Vec::new(),
    };
    let recent_dir = PathBuf::from(appdata)
        .join("Microsoft")
        .join("Windows")
        .join("Recent");
    let Ok(entries) = fs::read_dir(&recent_dir) else {
        return Vec::new();
    };

    const JUNK_PREFIXES: &[&str] = &[
        "ms-gamingoverlay",
        "ms-screenclip",
        "ms-gamebar",
        "ms-settings",
        "ms-windows-store",
        "ms-actioncenter",
        "ms-availablenetworks",
        "ms-contact-support",
        "ms-people",
        "ms-photos",
        "ms-clock",
        "desktop.ini",
        "thumbs.db",
    ];

    let mut items: Vec<(String, String, u64)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let is_lnk = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("lnk"))
            .unwrap_or(false);
        if !is_lnk {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if name.is_empty() {
            continue;
        }
        let lower = name.to_lowercase();
        if JUNK_PREFIXES.iter().any(|p| lower.starts_with(p)) {
            continue;
        }
        let mtime = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        items.push((name, path.to_string_lossy().to_string(), mtime));
    }

    items.sort_by(|a, b| b.2.cmp(&a.2));
    items
        .into_iter()
        .take(12)
        .map(|(name, path, mtime)| {
            json!({
                "name": name,
                "path": path,
                "mtime": mtime,
            })
        })
        .collect()
}

/// Opens a file, folder, shortcut, or shell URI using native Win32 `ShellExecuteW`.
pub fn open_path_shell(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        let target = to_wide_null(trimmed);
        let res = ShellExecuteW(
            HWND::default(),
            w!("open"),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        (res.0 as isize) > 32
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
fn shell_exec_with_args(file: &str, args: &str) -> bool {
    unsafe {
        let f_w = to_wide_null(file);
        let a_w = to_wide_null(args);
        let res = ShellExecuteW(
            HWND::default(),
            w!("open"),
            PCWSTR(f_w.as_ptr()),
            PCWSTR(a_w.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        (res.0 as isize) > 32
    }
}

/// Reveals and selects a file or directory inside Windows Explorer.
pub fn reveal_in_explorer(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return false;
    }
    #[cfg(windows)]
    {
        let arg = format!("/select,\"{}\"", trimmed.replace('"', ""));
        shell_exec_with_args("explorer.exe", &arg)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Opens an external URL or Windows URI scheme (`https://`, `ms-settings:`, `ms-screenclip:`, etc.).
pub fn open_external_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_lowercase();
    let allowed = lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("ms-settings:")
        || lower.starts_with("ms-screenclip:")
        || lower.starts_with("ms-calculator:")
        || lower.starts_with("windowsdefender:")
        || lower.starts_with("shell:");
    if !allowed {
        return false;
    }
    open_path_shell(trimmed)
}

#[cfg(windows)]
fn spawn_hidden(exe: &str, args: &[&str]) -> bool {
    Command::new(exe)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .is_ok()
}

/// Executes a Windows system action natively (lock, sleep, restart, shutdown, screenshot,
/// task-manager, settings, explorer, Win11 hotkeys, control panel tools, etc.).
pub fn run_system_action(action: &str) -> bool {
    let act = action.trim().to_lowercase();
    match act.as_str() {
        // Power & session
        "lock" | "lock-pc" => {
            #[cfg(windows)]
            unsafe {
                LockWorkStation().is_ok()
            }
            #[cfg(not(windows))]
            {
                false
            }
        }
        "sleep" | "sleep-pc" => {
            #[cfg(windows)]
            unsafe {
                SetSuspendState(false, false, false).as_bool()
            }
            #[cfg(not(windows))]
            {
                false
            }
        }
        "hibernate" | "hibernate-pc" => {
            #[cfg(windows)]
            {
                let ok = unsafe { SetSuspendState(true, false, false).as_bool() };
                if ok {
                    true
                } else {
                    spawn_hidden("shutdown.exe", &["/h"])
                }
            }
            #[cfg(not(windows))]
            {
                false
            }
        }
        "signout" | "signout-pc" | "logout" => {
            #[cfg(windows)]
            unsafe {
                ExitWindowsEx(EWX_LOGOFF, SHTDN_REASON_MAJOR_OTHER).is_ok()
            }
            #[cfg(not(windows))]
            {
                false
            }
        }
        "restart" | "restart-pc" => {
            #[cfg(windows)]
            {
                spawn_hidden("shutdown.exe", &["/r", "/t", "0"])
            }
            #[cfg(not(windows))]
            {
                false
            }
        }
        "shutdown" | "shutdown-pc" => {
            #[cfg(windows)]
            {
                spawn_hidden("shutdown.exe", &["/s", "/t", "0"])
            }
            #[cfg(not(windows))]
            {
                false
            }
        }
        "monitor-off" => {
            #[cfg(windows)]
            unsafe {
                PostMessageW(HWND_BROADCAST, WM_SYSCOMMAND, WPARAM(0xF170), LPARAM(2)).is_ok()
            }
            #[cfg(not(windows))]
            {
                false
            }
        }

        // Core Windows tools
        "screenshot" | "snipping-tool" => open_external_url("ms-screenclip:"),
        "task-manager" => open_path_shell("Taskmgr.exe"),
        "settings" | "windows-settings" => open_external_url("ms-settings:"),
        "explorer" => open_path_shell("explorer.exe"),
        "recycle-bin" => {
            #[cfg(windows)]
            {
                shell_exec_with_args("explorer.exe", "shell:RecycleBinFolder")
            }
            #[cfg(not(windows))]
            {
                false
            }
        }
        "terminal" => open_path_shell("wt.exe") || open_path_shell("powershell.exe"),
        "control-panel" => open_path_shell("control.exe"),
        "device-manager" => open_path_shell("devmgmt.msc"),
        "disk-management" => open_path_shell("diskmgmt.msc"),
        "services" => open_path_shell("services.msc"),
        "sound-devices" => {
            #[cfg(windows)]
            {
                shell_exec_with_args("control.exe", "mmsys.cpl")
            }
            #[cfg(not(windows))]
            {
                false
            }
        }
        "calculator" => open_external_url("ms-calculator:") || open_path_shell("calc.exe"),

        // Windows 11 Settings URIs
        "taskbar-settings" => open_external_url("ms-settings:taskbar"),
        "display-settings" => open_external_url("ms-settings:display"),
        "night-light" => open_external_url("ms-settings:nightlight"),
        "sound-settings" => open_external_url("ms-settings:sound"),
        "sound-mixer" => open_external_url("ms-settings:apps-volume"),
        "wifi-settings" => open_external_url("ms-settings:network-wifi"),
        "bluetooth-settings" => open_external_url("ms-settings:bluetooth"),
        "vpn-settings" => open_external_url("ms-settings:network-vpn"),
        "network-settings" => open_external_url("ms-settings:network-status"),
        "mic-settings" => open_external_url("ms-settings:privacy-microphone"),
        "airplane-mode" => open_external_url("ms-settings:network-airplanemode"),
        "focus-settings" => open_external_url("ms-settings:quiethours"),
        "windows-update" => open_external_url("ms-settings:windowsupdate"),
        "installed-apps" => open_external_url("ms-settings:appsfeatures"),
        "startup-apps" => open_external_url("ms-settings:startupapps"),
        "storage-settings" => open_external_url("ms-settings:storagesense"),
        "power-settings" => open_external_url("ms-settings:powersleep"),
        "system-info" => open_external_url("ms-settings:about"),
        "personalization" => open_external_url("ms-settings:personalization"),
        "account-settings" => open_external_url("ms-settings:yourinfo"),
        "windows-security" => open_external_url("windowsdefender:"),

        // Windows 11 Native Keyboard Shortcuts via SendInput
        "start-menu" => crate::audio::handle_remote_keyboard(None, Some("win")),
        "win-search" => crate::audio::handle_remote_keyboard(None, Some("win+s")),
        "win-run" => crate::audio::handle_remote_keyboard(None, Some("win+r")),
        "clipboard" => crate::audio::handle_remote_keyboard(None, Some("win+v")),
        "task-view" => crate::audio::handle_remote_keyboard(None, Some("win+tab")),
        "notifications" => crate::audio::handle_remote_keyboard(None, Some("win+n")),
        "emoji" => crate::audio::handle_remote_keyboard(None, Some("win+.")),
        "project" => crate::audio::handle_remote_keyboard(None, Some("win+p")),
        "quick-settings" => crate::audio::handle_remote_keyboard(None, Some("win+a")),
        "win-x" => crate::audio::handle_remote_keyboard(None, Some("win+x")),
        "show-desktop" => crate::audio::handle_remote_keyboard(None, Some("win+d")),

        _ => false,
    }
}

/// Pins a floating overlay window to HWND_TOPMOST without stealing focus.
pub fn set_window_topmost_noactivate(hwnd: isize) -> bool {
    #[cfg(windows)]
    unsafe {
        if hwnd == 0 {
            return false;
        }
        SetWindowPos(
            HWND(hwnd as *mut c_void),
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
        .is_ok()
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

/// Sets monitor brightness (0..=100) via WMI on supported internal/laptop displays.
pub fn set_monitor_brightness(level: i32) -> bool {
    #[cfg(windows)]
    {
        let clamped = level.clamp(0, 100);
        let script = format!(
            "$m = Get-WmiObject -Namespace root/WMI -Class WmiMonitorBrightnessMethods -ErrorAction SilentlyContinue; if ($m) {{ $m.WmiSetBrightness(1, {clamped}) | Out-Null; exit 0 }} else {{ exit 1 }}"
        );
        Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        let _ = level;
        false
    }
}

// ============================================================================
// Native Win32 File Icon Extractor, Cursor Position & Window Thumbnails
// ============================================================================

static ICON_DATA_URL_CACHE: Lazy<Mutex<HashMap<String, String>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

pub fn get_cursor_pos() -> (i32, i32) {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            return (pt.x, pt.y);
        }
    }
    (200, 200)
}

pub fn get_foreground_hwnd() -> isize {
    #[cfg(windows)]
    unsafe {
        GetForegroundWindow().0 as isize
    }
    #[cfg(not(windows))]
    {
        0
    }
}

pub fn is_window_minimized(hwnd: isize) -> bool {
    #[cfg(windows)]
    unsafe {
        if hwnd == 0 {
            return false;
        }
        IsIconic(HWND(hwnd as *mut c_void)).as_bool()
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

pub fn get_window_pid(hwnd: isize) -> u32 {
    #[cfg(windows)]
    unsafe {
        if hwnd == 0 {
            return 0;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(HWND(hwnd as *mut c_void), Some(&mut pid));
        pid
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        0
    }
}

pub fn is_window_valid(hwnd: isize) -> bool {
    #[cfg(windows)]
    unsafe {
        hwnd != 0 && IsWindow(HWND(hwnd as *mut c_void)).as_bool()
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

pub fn get_window_title_by_hwnd(hwnd: isize) -> String {
    #[cfg(windows)]
    unsafe {
        if hwnd == 0 {
            return String::new();
        }
        let h = HWND(hwnd as *mut c_void);
        if !IsWindow(h).as_bool() {
            return String::new();
        }
        get_window_title(h)
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        String::new()
    }
}

/// Fast native Win32 active media detector (~0.2ms, zero PowerShell) for the Media Widget.
pub fn get_active_media_info() -> Value {
    let apps = get_running_apps();
    for app in &apps {
        let title = app["title"].as_str().unwrap_or("");
        let proc_name = app["processName"].as_str().unwrap_or("").to_lowercase();
        if title.is_empty() {
            continue;
        }
        // Spotify: "Artist - Song" (when paused it just says "Spotify" or "Spotify Premium")
        if proc_name.contains("spotify") && !title.eq_ignore_ascii_case("spotify") && !title.eq_ignore_ascii_case("spotify premium") && !title.eq_ignore_ascii_case("spotify free") {
            let mut parts = title.splitn(2, " - ");
            let artist = parts.next().unwrap_or("").trim();
            let song = parts.next().unwrap_or(title).trim();
            return json!({
                "active": true,
                "status": "Playing",
                "title": if song.is_empty() { title } else { song },
                "artist": if song.is_empty() { "Spotify" } else { artist },
                "app": "Spotify"
            });
        }
        // YouTube / YouTube Music / Twitch / SoundCloud / Netflix in browsers
        for suffix in [
            " - YouTube Music",
            " - YouTube",
            " - Twitch",
            " - SoundCloud",
            " - VLC media player",
        ] {
            if let Some(idx) = title.find(suffix) {
                let clean_title = title[..idx].trim();
                let source = suffix.trim_start_matches(" - ");
                if !clean_title.is_empty() {
                    return json!({
                        "active": true,
                        "status": "Playing",
                        "title": clean_title,
                        "artist": source,
                        "app": source
                    });
                }
            }
        }
    }
    json!({
        "active": false,
        "status": "Stopped",
        "title": "",
        "artist": "",
        "app": ""
    })
}

/// Pure-Rust MD5 (RFC 1321) matching Electron's `%APPDATA%\DeskPulse Studio\icon-cache-v2\<md5>.png`.
fn md5_hex(input: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];
    let mut msg = input.to_vec();
    let bit_len = (msg.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = u32::from_le_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = String::with_capacity(32);
    for w in [a0, b0, c0, d0] {
        for b in w.to_le_bytes() {
            out.push_str(&format!("{b:02x}"));
        }
    }
    out
}

fn read_disk_icon_cache(key: &str) -> Option<String> {
    use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
    let hash = md5_hex(key.as_bytes());
    let base = crate::store::user_data_dir();
    for dir_name in ["icon-cache-v2", "icon-cache"] {
        let p = base.join(dir_name).join(format!("{hash}.png"));
        if let Ok(bytes) = fs::read(&p) {
            if bytes.len() > 100 {
                return Some(format!("data:image/png;base64,{}", B64.encode(&bytes)));
            }
        }
    }
    None
}

fn parse_url_icon_file(url_path: &str) -> Option<String> {
    let bytes = fs::read(url_path).ok()?;
    let text = if bytes.len() >= 2 && ((bytes[0] == 0xFF && bytes[1] == 0xFE) || bytes[1] == 0) {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed
            .strip_prefix("IconFile=")
            .or_else(|| trimmed.strip_prefix("iconfile="))
            .or_else(|| trimmed.strip_prefix("ICONFILE="))
        {
            let clean = rest
                .trim()
                .trim_matches('"')
                .split(',')
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            if !clean.is_empty() && Path::new(&clean).exists() {
                return Some(clean);
            }
        }
    }
    None
}

/// Extracts a crisp RGBA PNG data-URL icon for any file, UWP app, `.url`, `.lnk`, `.exe`, or folder.
/// Uses the existing `%APPDATA%\DeskPulse Studio\icon-cache-v2` (including UWP/MSIX/Steam icons)
/// first, then native Win32 `SHGetFileInfoW` + `hbmMask` alpha blending.
pub fn extract_file_icon_data_url(file_path: &str) -> Option<String> {
    let trimmed = file_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let key = trimmed.to_lowercase();
    if let Some(cached) = ICON_DATA_URL_CACHE.lock().get(&key).cloned() {
        return Some(cached);
    }

    // 1. Check disk icon cache (instant 0.05ms hit for all UWP, MSIX, WindowsApps, Steam, & Desktop icons!)
    if let Some(disk_url) = read_disk_icon_cache(&key) {
        ICON_DATA_URL_CACHE.lock().insert(key, disk_url.clone());
        return Some(disk_url);
    }

    // 2. Directories -> crisp Win11 folder SVG
    if Path::new(trimmed).is_dir() {
        let folder_svg = "data:image/svg+xml;utf8,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20viewBox%3D%220%200%2048%2048%22%3E%3Cpath%20fill%3D%22%23f59e0b%22%20d%3D%22M6%2012a4%204%200%200%201%204-4h10l4%204h14a4%204%200%200%201%204%204v20a4%204%200%200%201-4%204H10a4%204%200%200%201-4-4V12z%22%2F%3E%3Cpath%20fill%3D%22%23fbbf24%22%20d%3D%22M6%2018h36v18a4%204%200%200%201-4%204H10a4%204%200%200%201-4-4V18z%22%2F%3E%3C%2Fsvg%3E".to_string();
        ICON_DATA_URL_CACHE.lock().insert(key, folder_svg.clone());
        return Some(folder_svg);
    }

    // 3. Resolve `.url` IconFile= if present
    let effective_path = if key.ends_with(".url") {
        parse_url_icon_file(trimmed).unwrap_or_else(|| trimmed.to_string())
    } else {
        trimmed.to_string()
    };

    // 4. Direct image files (.png / .jpg / .jpeg)
    let eff_lower = effective_path.to_lowercase();
    if eff_lower.ends_with(".png") || eff_lower.ends_with(".jpg") || eff_lower.ends_with(".jpeg") {
        if let Ok(bytes) = fs::read(&effective_path) {
            use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
            let mime = if eff_lower.ends_with(".png") {
                "image/png"
            } else {
                "image/jpeg"
            };
            let url = format!("data:{mime};base64,{}", B64.encode(&bytes));
            ICON_DATA_URL_CACHE.lock().insert(key, url.clone());
            return Some(url);
        }
    }

    #[cfg(windows)]
    {
        use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
        use image::{codecs::png::PngEncoder, ColorType, ImageEncoder};
        use windows::Win32::Graphics::Gdi::{GetObjectW, BITMAP};
        use windows::Win32::UI::Shell::{
            SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES,
        };
        use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};

        let wide = to_wide_null(&effective_path);
        let mut shfi = SHFILEINFOW::default();
        let exists = Path::new(&effective_path).exists();
        let flags = if exists {
            SHGFI_ICON | SHGFI_LARGEICON
        } else {
            SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES
        };

        let res = unsafe {
            SHGetFileInfoW(
                PCWSTR(wide.as_ptr()),
                windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(0x80),
                Some(&mut shfi),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                flags,
            )
        };

        if res == 0 || shfi.hIcon.is_invalid() {
            return None;
        }

        let png_data_url = unsafe {
            let mut icon_info = ICONINFO::default();
            let mut out: Option<String> = None;
            if GetIconInfo(shfi.hIcon, &mut icon_info).is_ok() {
                let hbmp = if !icon_info.hbmColor.is_invalid() {
                    icon_info.hbmColor
                } else {
                    icon_info.hbmMask
                };
                if !hbmp.is_invalid() {
                    let mut bmp = BITMAP::default();
                    let got = GetObjectW(
                        hbmp,
                        std::mem::size_of::<BITMAP>() as i32,
                        Some(&mut bmp as *mut _ as *mut c_void),
                    );
                    if got > 0 && bmp.bmWidth > 0 && bmp.bmHeight > 0 {
                        let w = bmp.bmWidth as usize;
                        let h = bmp.bmHeight.unsigned_abs() as usize;
                        let screen_dc = GetDC(HWND::default());
                        let mem_dc = CreateCompatibleDC(screen_dc);
                        let mut bmi = BITMAPINFO::default();
                        bmi.bmiHeader = BITMAPINFOHEADER {
                            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: w as i32,
                            biHeight: -(h as i32), // top-down
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB.0,
                            ..Default::default()
                        };
                        let mut bgra = vec![0u8; w * h * 4];
                        let lines = GetDIBits(
                            mem_dc,
                            hbmp,
                            0,
                            h as u32,
                            Some(bgra.as_mut_ptr() as *mut c_void),
                            &mut bmi,
                            DIB_RGB_COLORS,
                        );
                        // Also read hbmMask if alpha channel is empty so legacy icons stay transparent!
                        let has_alpha = bgra.chunks_exact(4).any(|px| px[3] != 0);
                        let mut mask_bgra = Vec::new();
                        if !has_alpha && !icon_info.hbmMask.is_invalid() && !icon_info.hbmColor.is_invalid() {
                            mask_bgra.resize(w * h * 4, 0u8);
                            let _ = GetDIBits(
                                mem_dc,
                                icon_info.hbmMask,
                                0,
                                h as u32,
                                Some(mask_bgra.as_mut_ptr() as *mut c_void),
                                &mut bmi,
                                DIB_RGB_COLORS,
                            );
                        }
                        let _ = DeleteDC(mem_dc);
                        let _ = ReleaseDC(HWND::default(), screen_dc);

                        if lines > 0 {
                            let mut rgba = Vec::with_capacity(w * h * 4);
                            for (idx, px) in bgra.chunks_exact(4).enumerate() {
                                let alpha = if has_alpha {
                                    px[3]
                                } else if !mask_bgra.is_empty() {
                                    if mask_bgra[idx * 4] > 127 { 0 } else { 255 }
                                } else {
                                    255
                                };
                                rgba.push(px[2]);
                                rgba.push(px[1]);
                                rgba.push(px[0]);
                                rgba.push(alpha);
                            }
                            let mut png_bytes = Vec::new();
                            if PngEncoder::new(&mut png_bytes)
                                .write_image(&rgba, w as u32, h as u32, ColorType::Rgba8.into())
                                .is_ok()
                            {
                                out = Some(format!(
                                    "data:image/png;base64,{}",
                                    B64.encode(&png_bytes)
                                ));
                            }
                        }
                    }
                }
                if !icon_info.hbmColor.is_invalid() {
                    let _ = DeleteObject(icon_info.hbmColor);
                }
                if !icon_info.hbmMask.is_invalid() {
                    let _ = DeleteObject(icon_info.hbmMask);
                }
            }
            let _ = DestroyIcon(shfi.hIcon);
            out
        };

        if let Some(ref url) = png_data_url {
            let mut cache = ICON_DATA_URL_CACHE.lock();
            if cache.len() > 600 {
                cache.clear();
            }
            cache.insert(key, url.clone());
        }
        png_data_url
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Captures a live window preview thumbnail as a JPEG data-URL for the Win11 Hover Picker.
pub fn capture_window_thumbnail_jpeg(hwnd: isize, max_w: u32, max_h: u32) -> Option<String> {
    #[cfg(windows)]
    unsafe {
        use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
        if hwnd == 0 {
            return None;
        }
        let h = HWND(hwnd as *mut c_void);
        if !IsWindow(h).as_bool() || !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
            return None;
        }
        let mut rect = RECT::default();
        if DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut _ as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_err()
        {
            if GetWindowRect(h, &mut rect).is_err() {
                return None;
            }
        }
        let src_w = (rect.right - rect.left).max(0);
        let src_h = (rect.bottom - rect.top).max(0);
        if src_w < 32 || src_h < 32 {
            return None;
        }

        let screen_dc = GetDC(HWND::default());
        if screen_dc.is_invalid() {
            return None;
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        let bmp = CreateCompatibleBitmap(screen_dc, src_w, src_h);
        if mem_dc.is_invalid() || bmp.is_invalid() {
            if !bmp.is_invalid() {
                let _ = DeleteObject(bmp);
            }
            if !mem_dc.is_invalid() {
                let _ = DeleteDC(mem_dc);
            }
            let _ = ReleaseDC(HWND::default(), screen_dc);
            return None;
        }
        let old = SelectObject(mem_dc, bmp);
        let ok = BitBlt(
            mem_dc,
            0,
            0,
            src_w,
            src_h,
            screen_dc,
            rect.left,
            rect.top,
            SRCCOPY | CAPTUREBLT,
        )
        .is_ok();

        let mut out = None;
        if ok {
            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: src_w,
                biHeight: -src_h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };
            let mut bgra = vec![0u8; (src_w as usize) * (src_h as usize) * 4];
            let lines = GetDIBits(
                mem_dc,
                bmp,
                0,
                src_h as u32,
                Some(bgra.as_mut_ptr() as *mut c_void),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            if lines > 0 {
                let mut rgb = Vec::with_capacity((src_w as usize) * (src_h as usize) * 3);
                for px in bgra.chunks_exact(4) {
                    rgb.push(px[2]);
                    rgb.push(px[1]);
                    rgb.push(px[0]);
                }
                if let Some(img) = RgbImage::from_raw(src_w as u32, src_h as u32, rgb) {
                    let scale = (max_w as f32 / src_w as f32)
                        .min(max_h as f32 / src_h as f32)
                        .min(1.0);
                    let tw = ((src_w as f32 * scale).round() as u32).max(1);
                    let th = ((src_h as f32 * scale).round() as u32).max(1);
                    let resized = image::imageops::resize(&img, tw, th, FilterType::Triangle);
                    let mut jpg = Vec::new();
                    let mut enc = JpegEncoder::new_with_quality(&mut jpg, 72);
                    if enc.encode_image(&resized).is_ok() {
                        out = Some(format!("data:image/jpeg;base64,{}", B64.encode(&jpg)));
                    }
                }
            }
        }
        let _ = SelectObject(mem_dc, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(HWND::default(), screen_dc);
        out
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, max_w, max_h);
        None
    }
}

/// Writes or removes the Windows Run autostart registry entry for DeskPulse Studio.
/// Uses `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\DeskPulse Studio`.
pub fn set_autostart_enabled(enabled: bool, exe_path: &str, start_in_tray: bool) -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Registry::{
            RegCloseKey, RegCreateKeyW, RegDeleteValueW, RegSetValueExW, HKEY,
            HKEY_CURRENT_USER, REG_SZ,
        };
        let to_w = |s: &str| -> Vec<u16> {
            s.encode_utf16().chain(std::iter::once(0)).collect()
        };
        let subkey = to_w("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        let value_name = to_w("DeskPulse Studio");
        let mut hkey = HKEY::default();
        let rc = RegCreateKeyW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), &mut hkey);
        if rc.is_err() {
            return false;
        }
        let ok = if enabled {
            let trimmed = exe_path.trim().trim_matches('"');
            if trimmed.is_empty() {
                false
            } else {
                let cmd = if start_in_tray {
                    format!("\"{trimmed}\" --autostart")
                } else {
                    format!("\"{trimmed}\"")
                };
                let wide = to_w(&cmd);
                let byte_len = wide.len() * 2;
                RegSetValueExW(
                    hkey,
                    PCWSTR(value_name.as_ptr()),
                    0,
                    REG_SZ,
                    Some(std::slice::from_raw_parts(wide.as_ptr() as *const u8, byte_len)),
                )
                .is_ok()
            }
        } else {
            // Deleting an already-absent value counts as success.
            let _ = RegDeleteValueW(hkey, PCWSTR(value_name.as_ptr()));
            true
        };
        let _ = RegCloseKey(hkey);
        ok
    }
    #[cfg(not(windows))]
    {
        let _ = (enabled, exe_path, start_in_tray);
        false
    }
}
