use once_cell::sync::Lazy;
use parking_lot::RwLock;
use rustfft::{num_complex::Complex, FftPlanner};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[cfg(windows)]
use windows::{
    core::{Interface, GUID, HRESULT, PCWSTR, PWSTR},
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::{CloseHandle, BOOL, RPC_E_CHANGED_MODE, S_FALSE, S_OK},
        Media::Audio::{
            eCommunications, eConsole, eMultimedia, eRender,
            Endpoints::{IAudioEndpointVolume, IAudioMeterInformation},
            IAudioCaptureClient, IAudioClient, IAudioSessionControl2, IAudioSessionEnumerator,
            IAudioSessionManager2, IMMDevice, IMMDeviceCollection, IMMDeviceEnumerator,
            ISimpleAudioVolume, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT,
            AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, DEVICE_STATE_ACTIVE,
            WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
        },
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
                COINIT_MULTITHREADED, STGM_READ,
            },
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::{
            HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
            Input::KeyboardAndMouse::{
                MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
                KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
                MAPVK_VK_TO_VSC, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
                MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
                MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT,
                MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
            },
            WindowsAndMessaging::{SetCursorPos, SetProcessDPIAware},
        },
    },
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioState {
    pub volume: u32,
    pub muted: bool,
}

impl Default for AudioState {
    fn default() -> Self {
        Self {
            volume: 50,
            muted: false,
        }
    }
}

#[cfg(windows)]
struct ComGuard {
    should_uninit: bool,
}

#[cfg(windows)]
impl ComGuard {
    fn new_mta() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let should_uninit = hr == S_OK || hr == S_FALSE;
        // RPC_E_CHANGED_MODE means COM is already initialized on this thread (e.g. STA);
        // CoreAudio interfaces still work fine, we just must not call CoUninitialize.
        let _ = hr == RPC_E_CHANGED_MODE;
        Self { should_uninit }
    }
}

#[cfg(windows)]
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

static DPI_INIT: Once = Once::new();

#[cfg(windows)]
fn ensure_dpi_aware() {
    DPI_INIT.call_once(|| unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_err() {
            let _ = SetProcessDPIAware();
        }
    });
}

#[cfg(windows)]
unsafe fn pwstr_to_string_and_free(ptr: PWSTR) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let s = ptr.to_string().unwrap_or_default();
    CoTaskMemFree(Some(ptr.0 as *const c_void));
    s
}

#[derive(Debug, Clone)]
struct AudioRoutingConfig {
    mode: String,
    vm_bus: i32,
    master_device_id: String,
}

impl Default for AudioRoutingConfig {
    fn default() -> Self {
        Self {
            mode: "auto".to_string(),
            vm_bus: 0,
            master_device_id: String::new(),
        }
    }
}

static AUDIO_ROUTING: Lazy<RwLock<AudioRoutingConfig>> =
    Lazy::new(|| RwLock::new(AudioRoutingConfig::default()));

/// Configures universal audio routing (`"auto"`, `"windows"`, or `"voicemeeter"`),
/// target Voicemeeter bus (`-1` = A1..A3, `0..=7` = specific bus), and optional Windows endpoint ID.
pub fn configure_audio_routing(mode: &str, vm_bus: i32, master_device_id: &str) {
    let norm_mode = match mode.trim().to_ascii_lowercase().as_str() {
        "windows" => "windows",
        "voicemeeter" => "voicemeeter",
        _ => "auto",
    };
    let mut cfg = AUDIO_ROUTING.write();
    cfg.mode = norm_mode.to_string();
    cfg.vm_bus = vm_bus.clamp(-1, 7);
    cfg.master_device_id = master_device_id.trim().to_string();
}

fn is_voicemeeter_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("voicemeeter") || lower.contains("vb-audio")
}

/// Returns `true` when the default Windows render endpoint belongs to Voicemeeter / VB-Audio.
pub fn is_default_device_voicemeeter() -> bool {
    #[cfg(windows)]
    {
        let _com = ComGuard::new_mta();
        unsafe {
            let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return false;
            };
            let Ok(device) = enumerator
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eConsole))
            else {
                return false;
            };
            let name = get_device_friendly_name(&device);
            is_voicemeeter_name(&name)
        }
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Returns `true` when master audio calls should route through Voicemeeter Remote API.
pub fn should_use_voicemeeter() -> bool {
    let mode = AUDIO_ROUTING.read().mode.clone();
    match mode.as_str() {
        "voicemeeter" => crate::voicemeeter::is_running(),
        "windows" => false,
        _ => crate::voicemeeter::is_running() && is_default_device_voicemeeter(),
    }
}

#[cfg(windows)]
unsafe fn open_configured_endpoint_volume(device_id: &str) -> Option<IAudioEndpointVolume> {
    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
    if !device_id.is_empty() {
        let h_id = windows::core::HSTRING::from(device_id);
        if let Ok(device) = enumerator.GetDevice(&h_id) {
            if let Ok(vol) = device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) {
                return Some(vol);
            }
        }
    }
    let device = enumerator
        .GetDefaultAudioEndpoint(eRender, eMultimedia)
        .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eConsole))
        .ok()?;
    device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
}

/// Reads master output volume (0..=100) and mute flag via Voicemeeter or native CoreAudio COM (<1ms).
pub fn get_audio_state() -> AudioState {
    let cfg = AUDIO_ROUTING.read().clone();
    let use_vm = match cfg.mode.as_str() {
        "voicemeeter" => crate::voicemeeter::is_running(),
        "windows" => false,
        _ => crate::voicemeeter::is_running() && is_default_device_voicemeeter(),
    };
    if use_vm {
        if let Some(state) = crate::voicemeeter::get_bus_audio_state(cfg.vm_bus) {
            return state;
        }
    }
    #[cfg(windows)]
    {
        let _com = ComGuard::new_mta();
        unsafe {
            let Some(vol) = open_configured_endpoint_volume(&cfg.master_device_id) else {
                return AudioState::default();
            };
            let scalar = vol.GetMasterVolumeLevelScalar().unwrap_or(0.5);
            let muted = vol.GetMute().map(|b| b.as_bool()).unwrap_or(false);
            let pct = (scalar * 100.0).round().clamp(0.0, 100.0) as u32;
            return AudioState { volume: pct, muted };
        }
    }
    #[cfg(not(windows))]
    {
        AudioState::default()
    }
}

/// Sets master output volume (0..=100). Automatically unmutes if `percent > 0`.
pub fn set_master_volume(percent: u32) -> u32 {
    let clamped = percent.min(100);
    let cfg = AUDIO_ROUTING.read().clone();
    let use_vm = match cfg.mode.as_str() {
        "voicemeeter" => crate::voicemeeter::is_running(),
        "windows" => false,
        _ => crate::voicemeeter::is_running() && is_default_device_voicemeeter(),
    };
    if use_vm {
        if let Some(actual) = crate::voicemeeter::set_bus_volume(cfg.vm_bus, clamped) {
            return actual;
        }
    }
    #[cfg(windows)]
    {
        let _com = ComGuard::new_mta();
        unsafe {
            let Some(vol) = open_configured_endpoint_volume(&cfg.master_device_id) else {
                return clamped;
            };
            let scalar = (clamped as f32) / 100.0;
            let ctx = GUID::zeroed();
            let _ = vol.SetMasterVolumeLevelScalar(scalar, &ctx);
            if clamped > 0 {
                let _ = vol.SetMute(BOOL::from(false), &ctx);
            }
            if let Ok(actual) = vol.GetMasterVolumeLevelScalar() {
                return (actual * 100.0).round().clamp(0.0, 100.0) as u32;
            }
        }
    }
    clamped
}

/// Toggles master mute and returns the updated `AudioState`.
pub fn toggle_master_mute() -> AudioState {
    let cfg = AUDIO_ROUTING.read().clone();
    let use_vm = match cfg.mode.as_str() {
        "voicemeeter" => crate::voicemeeter::is_running(),
        "windows" => false,
        _ => crate::voicemeeter::is_running() && is_default_device_voicemeeter(),
    };
    if use_vm {
        if let Some(state) = crate::voicemeeter::toggle_bus_mute(cfg.vm_bus) {
            return state;
        }
    }
    #[cfg(windows)]
    {
        let _com = ComGuard::new_mta();
        unsafe {
            let Some(vol) = open_configured_endpoint_volume(&cfg.master_device_id) else {
                return AudioState::default();
            };
            let current = vol.GetMute().map(|b| b.as_bool()).unwrap_or(false);
            let ctx = GUID::zeroed();
            let _ = vol.SetMute(BOOL::from(!current), &ctx);
            let next_muted = vol.GetMute().map(|b| b.as_bool()).unwrap_or(!current);
            let scalar = vol.GetMasterVolumeLevelScalar().unwrap_or(0.5);
            let pct = (scalar * 100.0).round().clamp(0.0, 100.0) as u32;
            return AudioState {
                volume: pct,
                muted: next_muted,
            };
        }
    }
    #[cfg(not(windows))]
    {
        AudioState::default()
    }
}

// ============================================================================
// Per-App Audio Mixer & Output Devices
// ============================================================================

#[cfg(windows)]
#[derive(Debug, Clone)]
struct MixerSession {
    pid: u32,
    name: String,
    process_name: String,
    exe_path: String,
    volume: u32,
    muted: bool,
    state: i32,
    from_default: bool,
}

#[cfg(windows)]
unsafe fn get_device_friendly_name(device: &IMMDevice) -> String {
    let Ok(store) = device.OpenPropertyStore(STGM_READ) else {
        return String::new();
    };
    let Ok(pv) = store.GetValue(&PKEY_Device_FriendlyName) else {
        return String::new();
    };
    pv.to_string().trim().to_string()
}

#[cfg(windows)]
fn query_process_info(pid: u32) -> (bool, String, String) {
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return (false, String::new(), String::new());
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
            let exe_path = String::from_utf16_lossy(&buf[..len as usize]);
            let proc_name = Path::new(&exe_path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            (true, proc_name, exe_path)
        } else {
            (true, String::new(), String::new())
        }
    }
}

#[cfg(windows)]
fn resolve_friendly_app_name(
    pid: u32,
    process_name: &str,
    exe_path: &str,
    session_display_name: &str,
) -> String {
    let lower_proc = process_name.to_lowercase();
    let lower_path = exe_path.to_lowercase();

    match lower_proc.as_str() {
        "chrome" => return "Google Chrome".to_string(),
        "msedge" => return "Microsoft Edge".to_string(),
        "firefox" => return "Firefox".to_string(),
        "brave" => return "Brave".to_string(),
        "vivaldi" => return "Vivaldi".to_string(),
        "opera" => {
            if lower_path.contains("opera gx") {
                return "Opera GX".to_string();
            }
            return "Opera".to_string();
        }
        "discord" | "discordptb" | "discordcanary" => return "Discord".to_string(),
        "spotify" => return "Spotify".to_string(),
        "vlc" => return "VLC".to_string(),
        "code" => return "Visual Studio Code".to_string(),
        "steam" | "steamwebhelper" => return "Steam".to_string(),
        "teams" | "ms-teams" => return "Microsoft Teams".to_string(),
        "obs64" | "obs32" => return "OBS Studio".to_string(),
        "foobar2000" => return "foobar2000".to_string(),
        "tidal" => return "TIDAL".to_string(),
        "applemusic" => return "Apple Music".to_string(),
        "itunes" => return "iTunes".to_string(),
        "slack" => return "Slack".to_string(),
        "telegram" => return "Telegram".to_string(),
        "whatsapp" => return "WhatsApp".to_string(),
        "zoom" => return "Zoom".to_string(),
        "audacity" => return "Audacity".to_string(),
        "microsoft.media.player" => return "Media Player".to_string(),
        _ => {}
    }

    let cleaned_disp = session_display_name.trim();
    if !cleaned_disp.is_empty() && !cleaned_disp.starts_with('@') && !cleaned_disp.starts_with('%') {
        return cleaned_disp.to_string();
    }

    if !process_name.is_empty() {
        if process_name.len() > 1 && process_name == lower_proc {
            let mut chars = process_name.chars();
            if let Some(first) = chars.next() {
                return format!("{}{}", first.to_uppercase(), chars.as_str());
            }
        }
        return process_name.to_string();
    }

    format!("App {}", pid)
}

#[cfg(windows)]
unsafe fn collect_sessions_from_device(
    device: &IMMDevice,
    is_default: bool,
    by_pid: &mut HashMap<u32, MixerSession>,
) {
    let Ok(mgr) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
        return;
    };
    let Ok(enumerator): windows::core::Result<IAudioSessionEnumerator> =
        mgr.GetSessionEnumerator()
    else {
        return;
    };
    let Ok(count) = enumerator.GetCount() else {
        return;
    };

    for i in 0..count {
        let Ok(ctl) = enumerator.GetSession(i) else {
            continue;
        };
        let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else {
            continue;
        };
        let Ok(simple_vol) = ctl.cast::<ISimpleAudioVolume>() else {
            continue;
        };

        // Skip Windows System Sounds session
        if ctl2.IsSystemSoundsSession() == S_OK {
            continue;
        }

        let Ok(pid) = ctl2.GetProcessId() else {
            continue;
        };
        if pid == 0 {
            continue;
        }

        let Ok(state_enum) = ctl2.GetState() else {
            continue;
        };
        let state = state_enum.0;
        // 0 = AudioSessionStateInactive, 1 = AudioSessionStateActive
        if state != 0 && state != 1 {
            continue;
        }

        let level = simple_vol.GetMasterVolume().unwrap_or(1.0);
        let vol_pct = (level * 100.0).round().clamp(0.0, 100.0) as u32;
        let muted = simple_vol.GetMute().map(|b| b.as_bool()).unwrap_or(false);

        let disp_name = ctl2
            .GetDisplayName()
            .map(|p| pwstr_to_string_and_free(p))
            .unwrap_or_default();

        if let Some(existing) = by_pid.get_mut(&pid) {
            let replace = if state > existing.state {
                true
            } else if state == existing.state {
                if is_default && !existing.from_default {
                    true
                } else {
                    is_default == existing.from_default && vol_pct > existing.volume
                }
            } else {
                false
            };

            if replace {
                existing.state = state;
                existing.volume = vol_pct;
                existing.muted = muted;
                existing.from_default = is_default;
            }
            continue;
        }

        let (alive, proc_name, exe_path) = query_process_info(pid);
        if !alive && state == 0 {
            continue;
        }

        let name = resolve_friendly_app_name(pid, &proc_name, &exe_path, &disp_name);
        by_pid.insert(
            pid,
            MixerSession {
                pid,
                name,
                process_name: proc_name,
                exe_path,
                volume: vol_pct,
                muted,
                state,
                from_default: is_default,
            },
        );
    }
}

/// Enumerates active audio output devices, per-application audio sessions, and Voicemeeter state.
pub fn get_audio_mixer_state() -> Value {
    let cfg = AUDIO_ROUTING.read().clone();
    let vm_status = crate::voicemeeter::get_status();
    let vm_running = vm_status["running"].as_bool().unwrap_or(false);

    #[cfg(windows)]
    {
        let _com = ComGuard::new_mta();
        unsafe {
            let Ok(dev_enum): windows::core::Result<IMMDeviceEnumerator> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                let active_backend = if cfg.mode == "voicemeeter" && vm_running {
                    "voicemeeter"
                } else {
                    "windows"
                };
                return json!({
                    "devices": [],
                    "sessions": [],
                    "voicemeeter": vm_status,
                    "audioControlMode": cfg.mode,
                    "audioVoicemeeterBus": cfg.vm_bus,
                    "audioMasterDeviceId": cfg.master_device_id,
                    "activeBackend": active_backend,
                });
            };

            let default_dev = dev_enum
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
                .or_else(|_| dev_enum.GetDefaultAudioEndpoint(eRender, eConsole))
                .ok();

            let default_is_vm = default_dev
                .as_ref()
                .map(|d| is_voicemeeter_name(&get_device_friendly_name(d)))
                .unwrap_or(false);

            let active_backend = match cfg.mode.as_str() {
                "voicemeeter" if vm_running => "voicemeeter",
                "windows" => "windows",
                _ if vm_running && default_is_vm => "voicemeeter",
                _ => "windows",
            };

            let default_id = default_dev
                .as_ref()
                .and_then(|d| d.GetId().ok())
                .map(|p| pwstr_to_string_and_free(p))
                .unwrap_or_default();

            let mut by_pid: HashMap<u32, MixerSession> = HashMap::new();
            if let Some(ref def) = default_dev {
                collect_sessions_from_device(def, true, &mut by_pid);
            }

            let mut devices_json: Vec<Value> = Vec::new();
            let mut non_default_devices: Vec<IMMDevice> = Vec::new();

            if let Ok(col) = dev_enum.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
                if let Ok(count) = col.GetCount() {
                    for i in 0..count {
                        let Ok(dev) = col.Item(i) else {
                            continue;
                        };
                        let dev_id = dev
                            .GetId()
                            .ok()
                            .map(|p| pwstr_to_string_and_free(p))
                            .unwrap_or_default();
                        let mut friendly = get_device_friendly_name(&dev);
                        if friendly.is_empty() {
                            friendly = dev_id.clone();
                        }
                        let is_def =
                            !default_id.is_empty() && dev_id.eq_ignore_ascii_case(&default_id);

                        devices_json.push(json!({
                            "id": dev_id,
                            "name": friendly,
                            "isDefault": is_def,
                        }));

                        if !is_def {
                            non_default_devices.push(dev);
                        }
                    }
                }
            }

            for dev in &non_default_devices {
                collect_sessions_from_device(dev, false, &mut by_pid);
            }

            let mut sessions: Vec<MixerSession> = by_pid.into_values().collect();
            sessions.sort_by(|a, b| {
                b.state
                    .cmp(&a.state)
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            });

            let sessions_json: Vec<Value> = sessions
                .into_iter()
                .map(|s| {
                    json!({
                        "pid": s.pid,
                        "name": s.name,
                        "processName": s.process_name,
                        "exePath": s.exe_path,
                        "volume": s.volume,
                        "muted": s.muted,
                        "state": s.state,
                    })
                })
                .collect();

            return json!({
                "devices": devices_json,
                "sessions": sessions_json,
                "voicemeeter": vm_status,
                "audioControlMode": cfg.mode,
                "audioVoicemeeterBus": cfg.vm_bus,
                "audioMasterDeviceId": cfg.master_device_id,
                "activeBackend": active_backend,
            });
        }
    }
    #[cfg(not(windows))]
    {
        let _ = vm_running;
        json!({
            "devices": [],
            "sessions": [],
            "voicemeeter": vm_status,
            "audioControlMode": cfg.mode,
            "audioVoicemeeterBus": cfg.vm_bus,
            "audioMasterDeviceId": cfg.master_device_id,
            "activeBackend": "windows",
        })
    }
}

#[cfg(windows)]
fn modify_app_sessions(pid: u32, volume: Option<u32>, muted: Option<bool>) -> bool {
    if pid == 0 {
        return false;
    }
    let _com = ComGuard::new_mta();
    let mut updated = false;
    unsafe {
        let Ok(dev_enum): windows::core::Result<IMMDeviceEnumerator> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return false;
        };
        let Ok(col) = dev_enum.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
            return false;
        };
        let Ok(dev_count) = col.GetCount() else {
            return false;
        };

        let ctx = GUID::zeroed();
        for d in 0..dev_count {
            let Ok(dev) = col.Item(d) else { continue };
            let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(enumerator) = mgr.GetSessionEnumerator() else {
                continue;
            };
            let Ok(count) = enumerator.GetCount() else {
                continue;
            };

            for i in 0..count {
                let Ok(ctl) = enumerator.GetSession(i) else {
                    continue;
                };
                let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                let Ok(simple_vol) = ctl.cast::<ISimpleAudioVolume>() else {
                    continue;
                };
                if let Ok(sess_pid) = ctl2.GetProcessId() {
                    if sess_pid == pid {
                        if let Some(pct) = volume {
                            let level = (pct.min(100) as f32) / 100.0;
                            if simple_vol.SetMasterVolume(level, &ctx).is_ok() {
                                updated = true;
                            }
                        }
                        if let Some(m) = muted {
                            if simple_vol.SetMute(BOOL::from(m), &ctx).is_ok() {
                                updated = true;
                            }
                        }
                    }
                }
            }
        }
    }
    updated
}

/// Sets per-application volume (0..=100) across all active output devices.
pub fn set_app_volume(pid: u32, percent: u32) -> bool {
    #[cfg(windows)]
    {
        modify_app_sessions(pid, Some(percent.min(100)), None)
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, percent);
        false
    }
}

/// Sets per-application mute flag across all active output devices.
pub fn set_app_mute(pid: u32, muted: bool) -> bool {
    #[cfg(windows)]
    {
        modify_app_sessions(pid, None, Some(muted))
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, muted);
        false
    }
}

/// Switches the default Windows playback device using COM `IPolicyConfig` (`{870af99c-171d-4f9e-af0d-e63df40c2bc9}`).
pub fn set_default_audio_device(device_id: &str) -> bool {
    if device_id.trim().is_empty() {
        return false;
    }
    #[cfg(windows)]
    {
        let _com = ComGuard::new_mta();
        // CLSID_PolicyConfigClient = {870af99c-171d-4f9e-af0d-e63df40c2bc9}
        const CLSID_POLICY_CONFIG_CLIENT: GUID =
            GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
        // IID_IPolicyConfig (Win7/10/11) = {f8679f50-850a-41cf-9c72-430f290290c8}
        const IID_POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
        // IID_IPolicyConfigVista (fallback) = {568b9108-44bf-40b4-9006-86afe5b5a620}
        const IID_POLICY_CONFIG_VISTA: GUID =
            GUID::from_u128(0x568b9108_44bf_40b4_9006_86afe5b5a620);

        type SetDefaultEndpointFn =
            unsafe extern "system" fn(this: *mut c_void, device_id: PCWSTR, role: i32) -> HRESULT;
        type ReleaseFn = unsafe extern "system" fn(this: *mut c_void) -> u32;

        let wide_id: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();

        unsafe {
            let Ok(unk): windows::core::Result<windows::core::IUnknown> =
                CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)
            else {
                return false;
            };

            let mut raw_ptr: *mut c_void = std::ptr::null_mut();
            let mut qi_hr = unk.query(&IID_POLICY_CONFIG, &mut raw_ptr);
            if qi_hr.is_err() || raw_ptr.is_null() {
                raw_ptr = std::ptr::null_mut();
                qi_hr = unk.query(&IID_POLICY_CONFIG_VISTA, &mut raw_ptr);
            }
            if qi_hr.is_err() || raw_ptr.is_null() {
                return false;
            }

            // Vtable layout for IPolicyConfig & IPolicyConfigVista:
            // 0: QI, 1: AddRef, 2: Release, 3..12: format/period/share/property methods,
            // 13: SetDefaultEndpoint(PCWSTR wszDeviceId, ERole role)
            let vtable = *(raw_ptr as *const *const usize);
            let set_default_ep: SetDefaultEndpointFn = std::mem::transmute(*vtable.add(13));
            let release: ReleaseFn = std::mem::transmute(*vtable.add(2));

            let pcw = PCWSTR(wide_id.as_ptr());
            let hr0 = set_default_ep(raw_ptr, pcw, eConsole.0);
            let hr1 = set_default_ep(raw_ptr, pcw, eMultimedia.0);
            let hr2 = set_default_ep(raw_ptr, pcw, eCommunications.0);

            release(raw_ptr);
            return hr0.is_ok() || hr1.is_ok() || hr2.is_ok();
        }
    }
    #[cfg(not(windows))]
    {
        let _ = device_id;
        false
    }
}

// ============================================================================
// Win32 SendInput Media Keys, Remote Mouse & Remote Keyboard
// ============================================================================

#[cfg(windows)]
fn is_extended_vk(vk: u16) -> bool {
    (0x21..=0x28).contains(&vk)
        || vk == 0x2D
        || vk == 0x2E
        || vk == 0x5B
        || vk == 0x5C
        || vk == 0x6F
        || (0xA6..=0xB3).contains(&vk)
}

#[cfg(windows)]
fn send_vk(vk: u16, key_up: bool) -> u32 {
    unsafe {
        let scan = MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16;
        let mut flags = KEYBD_EVENT_FLAGS(0);
        if is_extended_vk(vk) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if key_up {
            flags |= KEYEVENTF_KEYUP;
        }
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32)
    }
}

#[cfg(windows)]
fn send_mouse_event(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, wheel_data: i32) -> u32 {
    unsafe {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: wheel_data as u32,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32)
    }
}

#[cfg(windows)]
fn send_mouse_button(button: &str, down: bool) {
    match button.trim().to_lowercase().as_str() {
        "right" => {
            send_mouse_event(
                if down {
                    MOUSEEVENTF_RIGHTDOWN
                } else {
                    MOUSEEVENTF_RIGHTUP
                },
                0,
                0,
                0,
            );
        }
        "middle" => {
            send_mouse_event(
                if down {
                    MOUSEEVENTF_MIDDLEDOWN
                } else {
                    MOUSEEVENTF_MIDDLEUP
                },
                0,
                0,
                0,
            );
        }
        _ => {
            send_mouse_event(
                if down {
                    MOUSEEVENTF_LEFTDOWN
                } else {
                    MOUSEEVENTF_LEFTUP
                },
                0,
                0,
                0,
            );
        }
    }
}

#[cfg(windows)]
fn send_mouse_click(button: &str) {
    match button.trim().to_lowercase().as_str() {
        "right" => {
            send_mouse_event(MOUSEEVENTF_RIGHTDOWN, 0, 0, 0);
            send_mouse_event(MOUSEEVENTF_RIGHTUP, 0, 0, 0);
        }
        "middle" => {
            send_mouse_event(MOUSEEVENTF_MIDDLEDOWN, 0, 0, 0);
            send_mouse_event(MOUSEEVENTF_MIDDLEUP, 0, 0, 0);
        }
        "double" => {
            send_mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0);
            send_mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0);
            thread::sleep(Duration::from_millis(45));
            send_mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0);
            send_mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0);
        }
        _ => {
            send_mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0);
            send_mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0);
        }
    }
}

/// Sends a global Windows media/volume virtual key via `SendInput` with `KEYEVENTF_EXTENDEDKEY`.
pub fn send_media_key(action: &str) -> bool {
    let norm: String = action
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| !matches!(c, ' ' | '_' | '-'))
        .collect();

    let vk: u16 = match norm.as_str() {
        "playpause" | "play" | "pause" | "toggle" => 0xB3, // VK_MEDIA_PLAY_PAUSE
        "next" | "skipnext" => 0xB0,                       // VK_MEDIA_NEXT_TRACK
        "prev" | "previous" | "back" => 0xB1,              // VK_MEDIA_PREV_TRACK
        "stop" => 0xB2,                                    // VK_MEDIA_STOP
        "mute" | "togglemute" => 0xAD,                     // VK_VOLUME_MUTE
        "volup" | "volumeup" => 0xAF,                      // VK_VOLUME_UP
        "voldown" | "volumedown" => 0xAE,                  // VK_VOLUME_DOWN
        _ => return false,
    };

    #[cfg(windows)]
    {
        let s1 = send_vk(vk, false);
        thread::sleep(Duration::from_millis(15));
        let s2 = send_vk(vk, true);
        (s1 + s2) > 0
    }
    #[cfg(not(windows))]
    {
        let _ = vk;
        false
    }
}

/// Handles relative & absolute Per-Monitor DPI-aware mouse input via Win32 `SendInput` / `SetCursorPos`.
pub fn handle_remote_mouse(
    action: &str,
    dx: i32,
    dy: i32,
    button: Option<&str>,
    delta: i32,
    abs_x: i32,
    abs_y: i32,
) -> bool {
    #[cfg(windows)]
    {
        ensure_dpi_aware();
        let btn = button.unwrap_or("left");
        let act = action.trim().to_lowercase();
        match act.as_str() {
            "move" => {
                send_mouse_event(MOUSEEVENTF_MOVE, dx, dy, 0);
                true
            }
            "click" => {
                send_mouse_click(btn);
                true
            }
            "down" | "mousedown" => {
                send_mouse_button(btn, true);
                true
            }
            "up" | "mouseup" => {
                send_mouse_button(btn, false);
                true
            }
            "abs-move" | "absmove" => {
                unsafe {
                    let _ = SetCursorPos(abs_x, abs_y);
                }
                true
            }
            "abs-click" | "absclick" => {
                unsafe {
                    let _ = SetCursorPos(abs_x, abs_y);
                }
                thread::sleep(Duration::from_millis(12));
                send_mouse_click(btn);
                true
            }
            "abs-down" | "absdown" => {
                unsafe {
                    let _ = SetCursorPos(abs_x, abs_y);
                }
                thread::sleep(Duration::from_millis(8));
                send_mouse_button(btn, true);
                true
            }
            "abs-up" | "absup" => {
                unsafe {
                    let _ = SetCursorPos(abs_x, abs_y);
                }
                thread::sleep(Duration::from_millis(8));
                send_mouse_button(btn, false);
                true
            }
            "abs-scroll" | "absscroll" => {
                unsafe {
                    let _ = SetCursorPos(abs_x, abs_y);
                }
                thread::sleep(Duration::from_millis(8));
                send_mouse_event(MOUSEEVENTF_WHEEL, 0, 0, delta);
                true
            }
            "scroll" => {
                send_mouse_event(MOUSEEVENTF_WHEEL, 0, 0, delta);
                true
            }
            "hscroll" => {
                send_mouse_event(MOUSEEVENTF_HWHEEL, 0, 0, delta);
                true
            }
            _ => false,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (action, dx, dy, button, delta, abs_x, abs_y);
        false
    }
}

fn resolve_key_vk(token: &str) -> Option<u16> {
    let t = token.trim().to_lowercase();
    if t.is_empty() {
        return None;
    }

    if t.len() == 1 {
        let b = t.as_bytes()[0];
        if b.is_ascii_lowercase() {
            return Some((b'A' + (b - b'a')) as u16);
        }
        if b.is_ascii_digit() {
            return Some(b as u16);
        }
        if b == b'.' {
            return Some(0xBE);
        }
    }

    if let Some(rest) = t.strip_prefix('f') {
        if let Ok(num) = rest.parse::<u16>() {
            if (1..=12).contains(&num) {
                return Some(0x6F + num);
            }
        }
    }

    if let Some(rest) = t.strip_prefix("num") {
        if rest.len() == 1 {
            let b = rest.as_bytes()[0];
            if b.is_ascii_digit() {
                return Some(0x60 + (b - b'0') as u16);
            }
        }
    }

    let vk = match t.as_str() {
        "ctrl" | "strg" | "control" => 0x11,
        "alt" | "menu" => 0x12,
        "shift" => 0x10,
        "win" | "meta" | "lwin" => 0x5B,
        "rwin" => 0x5C,
        "nummul" => 0x6A,
        "numadd" => 0x6B,
        "numsub" => 0x6D,
        "numdec" => 0x6E,
        "numdiv" => 0x6F,
        "numlock" => 0x90,
        "enter" | "return" => 0x0D,
        "backspace" | "back" => 0x08,
        "tab" => 0x09,
        "esc" | "escape" => 0x1B,
        "space" => 0x20,
        "pageup" | "pgup" => 0x21,
        "pagedown" | "pgdn" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "prtsc" | "printscreen" => 0x2C,
        "ins" | "insert" => 0x2D,
        "del" | "delete" => 0x2E,
        "plus" => 0xBB,
        "comma" => 0xBC,
        "minus" => 0xBD,
        "period" => 0xBE,
        "slash" => 0xBF,
        "browserback" => 0xA6,
        "browserforward" => 0xA7,
        "browserrefresh" => 0xA8,
        "volmute" => 0xAD,
        "voldown" => 0xAE,
        "volup" => 0xAF,
        "medianext" => 0xB0,
        "mediaprev" => 0xB1,
        "mediastop" => 0xB2,
        "mediaplay" => 0xB3,
        _ => return None,
    };
    Some(vk)
}

#[cfg(windows)]
fn send_unicode_text(text: &str) {
    for unit in text.encode_utf16() {
        if unit == b'\r' as u16 {
            continue;
        }
        if unit == b'\n' as u16 {
            send_vk(0x0D, false);
            send_vk(0x0D, true);
            continue;
        }
        let inputs = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
        ];
        unsafe {
            SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    }
}

/// Sends Unicode text typing (`KEYEVENTF_UNICODE`) and/or multi-modifier key combos (e.g. `ctrl+win+left`).
pub fn handle_remote_keyboard(text: Option<&str>, key_combo: Option<&str>) -> bool {
    #[cfg(windows)]
    {
        ensure_dpi_aware();
        let mut handled = false;

        if let Some(txt) = text {
            if !txt.is_empty() {
                send_unicode_text(txt);
                handled = true;
            }
        }

        if let Some(combo) = key_combo {
            let trimmed = combo.trim();
            if !trimmed.is_empty() {
                let mut vks = Vec::new();
                let mut all_valid = true;
                for part in trimmed.split('+').filter(|s| !s.trim().is_empty()) {
                    if let Some(vk) = resolve_key_vk(part) {
                        vks.push(vk);
                    } else {
                        all_valid = false;
                        break;
                    }
                }
                if all_valid && !vks.is_empty() {
                    for &vk in &vks {
                        send_vk(vk, false);
                    }
                    if vks.len() > 1 {
                        thread::sleep(Duration::from_millis(15));
                    }
                    for &vk in vks.iter().rev() {
                        send_vk(vk, true);
                    }
                    handled = true;
                }
            }
        }
        handled
    }
    #[cfg(not(windows))]
    {
        let _ = (text, key_combo);
        false
    }
}

// ============================================================================
// Native Rust WASAPI Loopback 32-Band Real-Time FFT Thread
// ============================================================================

const FFT_N: usize = 1024;
const NUM_BANDS: usize = 32;

/// Handle for a running native WASAPI loopback FFT capture loop.
pub struct WasapiAudioLoop {
    stop_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl WasapiAudioLoop {
    pub fn start(on_level: Arc<dyn Fn(Value) + Send + Sync>) -> Self {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let handle = start_audio_fft_loop(Arc::clone(&stop_flag), on_level);
        Self {
            stop_flag,
            handle: Some(handle),
        }
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for WasapiAudioLoop {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
#[derive(Default)]
struct EndpointScan {
    active_count: usize,
    default_id: String,
    loudest_id: String,
    max_peak: f32,
    max_left: f32,
    max_right: f32,
}

#[cfg(windows)]
struct LoopbackSession {
    device_id: String,
    client: IAudioClient,
    capture: IAudioCaptureClient,
    channels: usize,
    sample_rate: u32,
    bits_per_sample: u16,
    is_float: bool,
    block_align: usize,
}

#[cfg(windows)]
impl Drop for LoopbackSession {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

#[cfg(windows)]
unsafe fn scan_active_endpoints() -> EndpointScan {
    let mut res = EndpointScan::default();
    let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
    else {
        return res;
    };

    if let Ok(def_dev) = enumerator
        .GetDefaultAudioEndpoint(eRender, eMultimedia)
        .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eConsole))
    {
        if let Ok(id_ptr) = def_dev.GetId() {
            res.default_id = pwstr_to_string_and_free(id_ptr);
        }
    }

    let Ok(col): windows::core::Result<IMMDeviceCollection> =
        enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
    else {
        return res;
    };
    let Ok(count) = col.GetCount() else {
        return res;
    };
    res.active_count = count as usize;

    for i in 0..count {
        let Ok(dev) = col.Item(i) else { continue };
        let id = dev
            .GetId()
            .ok()
            .map(|p| pwstr_to_string_and_free(p))
            .unwrap_or_default();
        let Ok(meter) = dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None) else {
            continue;
        };
        let Ok(peak) = meter.GetPeakValue() else {
            continue;
        };
        if peak > res.max_peak {
            res.max_peak = peak;
            res.loudest_id = id;
            let ch_count = meter.GetMeteringChannelCount().unwrap_or(0) as usize;
            if (2..=16).contains(&ch_count) {
                let mut peaks = vec![0.0f32; ch_count];
                if meter.GetChannelsPeakValues(&mut peaks).is_ok() {
                    res.max_left = peaks[0];
                    res.max_right = peaks[1];
                } else {
                    res.max_left = peak;
                    res.max_right = peak;
                }
            } else {
                res.max_left = peak;
                res.max_right = peak;
            }
        }
    }

    res
}

#[cfg(windows)]
unsafe fn open_loopback(target_device_id: &str) -> Option<LoopbackSession> {
    const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
        GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
    const KSDATAFORMAT_SUBTYPE_PCM: GUID =
        GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);

    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;

    let device = if !target_device_id.is_empty() {
        let wide: Vec<u16> = target_device_id
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        enumerator
            .GetDevice(PCWSTR(wide.as_ptr()))
            .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia))
            .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eConsole))
            .ok()?
    } else {
        enumerator
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eConsole))
            .ok()?
    };

    let actual_id = device
        .GetId()
        .ok()
        .map(|p| pwstr_to_string_and_free(p))
        .unwrap_or_default();

    let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
    let fmt_ptr: *mut WAVEFORMATEX = client.GetMixFormat().ok()?;
    if fmt_ptr.is_null() {
        return None;
    }

    let fmt = std::ptr::read_unaligned(fmt_ptr);
    let format_tag = fmt.wFormatTag;
    let channels = fmt.nChannels as usize;
    let sample_rate = fmt.nSamplesPerSec;
    let block_align = fmt.nBlockAlign as usize;
    let bits_per_sample = fmt.wBitsPerSample;

    let is_float = if format_tag == 0xFFFE {
        let ext = std::ptr::read_unaligned(fmt_ptr as *const WAVEFORMATEXTENSIBLE);
        let sub = ext.SubFormat;
        if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
            true
        } else if sub == KSDATAFORMAT_SUBTYPE_PCM {
            false
        } else {
            CoTaskMemFree(Some(fmt_ptr as *const c_void));
            return None;
        }
    } else if format_tag == 3 {
        true
    } else if format_tag == 1 {
        false
    } else {
        CoTaskMemFree(Some(fmt_ptr as *const c_void));
        return None;
    };

    if channels == 0 || sample_rate == 0 || block_align == 0 {
        CoTaskMemFree(Some(fmt_ptr as *const c_void));
        return None;
    }

    // 100ms shared-mode loopback buffer (1,000,000 * 100ns units)
    let init_res = client.Initialize(
        AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_LOOPBACK,
        1_000_000,
        0,
        fmt_ptr,
        None,
    );
    CoTaskMemFree(Some(fmt_ptr as *const c_void));
    init_res.ok()?;

    let capture: IAudioCaptureClient = client.GetService().ok()?;
    client.Start().ok()?;

    Some(LoopbackSession {
        device_id: actual_id,
        client,
        capture,
        channels,
        sample_rate,
        bits_per_sample,
        is_float,
        block_align,
    })
}

#[inline]
fn round3(v: f64) -> f64 {
    let c = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    (c * 1000.0).round() / 1000.0
}

#[inline]
fn round2(v: f64) -> f64 {
    let c = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    (c * 100.0).round() / 100.0
}

/// Spawns a dedicated Rust thread running native WASAPI Loopback + 1024-sample Hann FFT (~30 Hz)
/// with Adaptive Auto-Gain Control (AGC), Smart Multi-Device Auto-Switch, and Peak fallback.
pub fn start_audio_fft_loop(
    stop_flag: Arc<AtomicBool>,
    on_level: Arc<dyn Fn(Value) + Send + Sync>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("deskpulse-wasapi-fft".to_string())
        .spawn(move || {
            #[cfg(windows)]
            {
                let _com = ComGuard::new_mta();

                let mut planner = FftPlanner::<f32>::new();
                let fft = planner.plan_fft_forward(FFT_N);

                let mut hann = [0.0f32; FFT_N];
                for (i, h) in hann.iter_mut().enumerate() {
                    let phase = 2.0 * std::f32::consts::PI * (i as f32) / ((FFT_N - 1) as f32);
                    *h = 0.5 * (1.0 - phase.cos());
                }

                let mut ring = [0.0f32; FFT_N];
                let mut ring_pos: usize = 0;
                let mut fft_buf = vec![Complex::new(0.0f32, 0.0f32); FFT_N];
                let mut smooth_bands = [0.0f64; NUM_BANDS];

                let mut last_scan = unsafe { scan_active_endpoints() };
                let initial_target =
                    if !last_scan.loudest_id.is_empty() && last_scan.max_peak > 0.002 {
                        last_scan.loudest_id.clone()
                    } else {
                        last_scan.default_id.clone()
                    };
                let mut session = unsafe { open_loopback(&initial_target) };

                let mut tick: u64 = 0;
                let mut silent_ticks: u32 = 0;
                let mut agc_ceiling: f64 = 0.06;
                let mut smooth_peak: f64 = 0.0;
                let mut prev_bass: f64 = 0.0;

                while !stop_flag.load(Ordering::Relaxed) {
                    tick = tick.wrapping_add(1);

                    // Smart Multi-Device Auto-Switch (~1.5s, or faster when silent/disconnected)
                    let should_scan = (tick % 45 == 0)
                        || (session.is_none() && tick % 25 == 0)
                        || (silent_ticks >= 24 && tick % 18 == 0);

                    if should_scan {
                        last_scan = unsafe { scan_active_endpoints() };
                        let desired =
                            if !last_scan.loudest_id.is_empty() && last_scan.max_peak > 0.002 {
                                last_scan.loudest_id.as_str()
                            } else {
                                last_scan.default_id.as_str()
                            };

                        let need_switch = match &session {
                            None => true,
                            Some(s) => {
                                !desired.is_empty()
                                    && desired != s.device_id
                                    && (silent_ticks >= 15 || last_scan.max_peak > 0.008)
                            }
                        };

                        if need_switch {
                            drop(session.take());
                            ring.fill(0.0);
                            session = unsafe { open_loopback(desired) };
                            silent_ticks = 0;
                        }
                    }

                    let mut peak_l: f64 = 0.0;
                    let mut peak_r: f64 = 0.0;
                    let mut got_fft_audio = false;

                    if let Some(ref sess) = session {
                        let mut failed = false;
                        unsafe {
                            for _ in 0..32 {
                                let packet_frames = match sess.capture.GetNextPacketSize() {
                                    Ok(n) => n,
                                    Err(_) => {
                                        failed = true;
                                        break;
                                    }
                                };
                                if packet_frames == 0 {
                                    break;
                                }

                                let mut data_ptr: *mut u8 = std::ptr::null_mut();
                                let mut frames_avail: u32 = 0;
                                let mut flags: u32 = 0;
                                if sess
                                    .capture
                                    .GetBuffer(
                                        &mut data_ptr,
                                        &mut frames_avail,
                                        &mut flags,
                                        None,
                                        None,
                                    )
                                    .is_err()
                                {
                                    failed = true;
                                    break;
                                }

                                let is_silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32))
                                    != 0
                                    || data_ptr.is_null()
                                    || frames_avail == 0;

                                if is_silent {
                                    let z_count = (frames_avail as usize).min(FFT_N);
                                    for _ in 0..z_count {
                                        ring[ring_pos] = 0.0;
                                        ring_pos = (ring_pos + 1) & (FFT_N - 1);
                                    }
                                } else {
                                    let total_bytes =
                                        (frames_avail as usize).saturating_mul(sess.block_align);
                                    let slice = std::slice::from_raw_parts(data_ptr, total_bytes);
                                    let ch = sess.channels;
                                    let ba = sess.block_align;

                                    if sess.is_float && sess.bits_per_sample == 32 && ba >= 4 {
                                        for f in 0..(frames_avail as usize) {
                                            let off = f * ba;
                                            let s_l = f32::from_le_bytes([
                                                slice[off],
                                                slice[off + 1],
                                                slice[off + 2],
                                                slice[off + 3],
                                            ]);
                                            let s_r = if ch >= 2 && off + 8 <= total_bytes {
                                                f32::from_le_bytes([
                                                    slice[off + 4],
                                                    slice[off + 5],
                                                    slice[off + 6],
                                                    slice[off + 7],
                                                ])
                                            } else {
                                                s_l
                                            };
                                            let mut mono = 0.5 * (s_l + s_r);
                                            if ch > 2 {
                                                let extra_ch = ch.min(8);
                                                for c in 2..extra_ch {
                                                    let coff = off + c * 4;
                                                    if coff + 4 <= total_bytes {
                                                        let sc = f32::from_le_bytes([
                                                            slice[coff],
                                                            slice[coff + 1],
                                                            slice[coff + 2],
                                                            slice[coff + 3],
                                                        ]);
                                                        mono += 0.25 * sc;
                                                    }
                                                }
                                            }
                                            let a_l = (s_l as f64).abs();
                                            let a_r = (s_r as f64).abs();
                                            if a_l > peak_l {
                                                peak_l = a_l;
                                            }
                                            if a_r > peak_r {
                                                peak_r = a_r;
                                            }
                                            ring[ring_pos] = mono;
                                            ring_pos = (ring_pos + 1) & (FFT_N - 1);
                                        }
                                        got_fft_audio = true;
                                    } else if !sess.is_float
                                        && sess.bits_per_sample == 16
                                        && ba >= 2
                                    {
                                        for f in 0..(frames_avail as usize) {
                                            let off = f * ba;
                                            let s_l = i16::from_le_bytes([
                                                slice[off],
                                                slice[off + 1],
                                            ]) as f32
                                                / 32768.0;
                                            let s_r = if ch >= 2 && off + 4 <= total_bytes {
                                                i16::from_le_bytes([
                                                    slice[off + 2],
                                                    slice[off + 3],
                                                ]) as f32
                                                    / 32768.0
                                            } else {
                                                s_l
                                            };
                                            let mono = 0.5 * (s_l + s_r);
                                            let a_l = (s_l as f64).abs();
                                            let a_r = (s_r as f64).abs();
                                            if a_l > peak_l {
                                                peak_l = a_l;
                                            }
                                            if a_r > peak_r {
                                                peak_r = a_r;
                                            }
                                            ring[ring_pos] = mono;
                                            ring_pos = (ring_pos + 1) & (FFT_N - 1);
                                        }
                                        got_fft_audio = true;
                                    }
                                }

                                let _ = sess.capture.ReleaseBuffer(frames_avail);
                            }
                        }

                        if failed {
                            session = None;
                        }
                    }

                    let mut raw_peak = peak_l.max(peak_r);
                    if got_fft_audio && raw_peak > 0.0006 {
                        silent_ticks = 0;
                    } else {
                        silent_ticks = silent_ticks.saturating_add(1);
                        for s in ring.iter_mut() {
                            *s *= 0.72;
                        }
                    }

                    let mut bass = 0.0f64;
                    let mut mid = 0.0f64;
                    let mut high = 0.0f64;
                    let mode: &str;

                    if let Some(ref sess) = session {
                        mode = "fft";
                        for i in 0..FFT_N {
                            let idx = (ring_pos + i) & (FFT_N - 1);
                            fft_buf[i] = Complex::new(ring[idx] * hann[i], 0.0);
                        }
                        fft.process(&mut fft_buf);

                        // Adaptive Auto-Gain Control (AGC)
                        if raw_peak > agc_ceiling {
                            agc_ceiling = agc_ceiling * 0.78 + raw_peak * 0.22;
                        } else {
                            agc_ceiling = (agc_ceiling * 0.992).max(0.035);
                        }
                        let agc_gain = (0.85 / agc_ceiling.max(0.035)).min(14.0);

                        let sr = if sess.sample_rate > 0 {
                            sess.sample_rate as f64
                        } else {
                            48000.0
                        };
                        let min_freq = 28.0f64;
                        let max_freq = (sr * 0.45).min(16000.0).max(min_freq + 100.0);
                        let log_ratio = (max_freq / min_freq).ln();
                        let half_n = FFT_N / 2;

                        for b in 0..NUM_BANDS {
                            let f0 = min_freq * (log_ratio * (b as f64) / (NUM_BANDS as f64)).exp();
                            let f1 =
                                min_freq * (log_ratio * ((b + 1) as f64) / (NUM_BANDS as f64)).exp();
                            let k0 = ((f0 * (FFT_N as f64) / sr).floor() as usize)
                                .clamp(1, half_n - 1);
                            let k1 = ((f1 * (FFT_N as f64) / sr).ceil() as usize)
                                .max(k0)
                                .min(half_n - 1);

                            let mut mag_sum = 0.0f64;
                            let mut mag_max = 0.0f64;
                            let mut cnt = 0usize;
                            for c in &fft_buf[k0..=k1] {
                                let m = ((c.re as f64).hypot(c.im as f64)) / ((FFT_N as f64) * 0.25);
                                mag_sum += m;
                                if m > mag_max {
                                    mag_max = m;
                                }
                                cnt += 1;
                            }
                            let mag = if cnt > 0 {
                                (mag_sum / (cnt as f64)) * 0.55 + mag_max * 0.45
                            } else {
                                0.0
                            };
                            let tilt = 1.0 + 1.35 * ((b as f64) / ((NUM_BANDS - 1) as f64));
                            let mut val = (mag * agc_gain * tilt * 2.2).min(1.0).powf(0.74);
                            if raw_peak < 0.0005 {
                                val *= 0.35;
                            }
                            smooth_bands[b] = if val > smooth_bands[b] {
                                smooth_bands[b] * 0.35 + val * 0.65
                            } else {
                                smooth_bands[b] * 0.74 + val * 0.26
                            };
                        }

                        for v in &smooth_bands[0..7] {
                            bass += *v;
                        }
                        bass /= 7.0;
                        for v in &smooth_bands[7..20] {
                            mid += *v;
                        }
                        mid /= 13.0;
                        for v in &smooth_bands[20..NUM_BANDS] {
                            high += *v;
                        }
                        high /= (NUM_BANDS - 20) as f64;
                    } else {
                        // Graceful multi-device peak fallback if WASAPI loopback unavailable
                        mode = "peak";
                        let fb = unsafe { scan_active_endpoints() };
                        raw_peak = fb.max_peak as f64;
                        peak_l = fb.max_left as f64;
                        peak_r = fb.max_right as f64;
                        last_scan = fb;

                        let norm_p = (raw_peak.max(0.0).powf(0.68) * 1.45).min(1.0);
                        for (b, slot) in smooth_bands.iter_mut().enumerate() {
                            let u = (b as f64) / ((NUM_BANDS - 1) as f64);
                            let shape = (-u * 1.8).exp() * 0.75
                                + 0.25 * ((tick as f64) * 0.24 + (b as f64) * 0.45).sin().abs();
                            let val = (norm_p * shape).min(1.0);
                            *slot = *slot * 0.6 + val * 0.4;
                        }
                        bass = norm_p;
                        mid = norm_p * 0.78;
                        high = norm_p * 0.55;
                    }

                    let mut norm_peak = (raw_peak * (0.85 / agc_ceiling.max(0.035))).min(1.0);
                    if raw_peak < 0.0005 {
                        norm_peak = 0.0;
                    }
                    smooth_peak = smooth_peak * 0.62 + norm_peak * 0.38;
                    let beat = if bass - prev_bass > 0.09 && bass > 0.16 {
                        ((bass - prev_bass) * 3.8).min(1.0)
                    } else {
                        0.0
                    };
                    prev_bass = bass;

                    let bands_vec: Vec<f64> = smooth_bands.iter().map(|&v| round2(v)).collect();
                    let payload = json!({
                        "p": round3(norm_peak),
                        "s": round3(smooth_peak),
                        "l": round3((peak_l * 3.0).min(1.0)),
                        "r": round3((peak_r * 3.0).min(1.0)),
                        "bass": round3(bass),
                        "mid": round3(mid),
                        "high": round3(high),
                        "b": round3(beat),
                        "n": last_scan.active_count,
                        "mode": mode,
                        "bands": bands_vec,
                    });

                    on_level(payload);
                    thread::sleep(Duration::from_millis(33));
                }
            }
            #[cfg(not(windows))]
            {
                let _ = (stop_flag, on_level);
            }
        })
        .expect("Failed to spawn deskpulse-wasapi-fft thread")
}
