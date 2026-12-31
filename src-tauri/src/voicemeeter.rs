use crate::audio::AudioState;
use serde_json::{json, Value};

#[cfg(windows)]
use once_cell::sync::Lazy;
#[cfg(windows)]
use parking_lot::Mutex;
#[cfg(windows)]
use std::ffi::{c_char, CString};
#[cfg(windows)]
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::time::{Duration, Instant};
#[cfg(windows)]
use windows::{
    core::{w, PCSTR, PCWSTR},
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::{
            LibraryLoader::{GetProcAddress, LoadLibraryW},
            Registry::{
                RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
                REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
            },
        },
    },
};

#[cfg(windows)]
type LoginFn = unsafe extern "system" fn() -> i32;
#[cfg(windows)]
type LogoutFn = unsafe extern "system" fn() -> i32;
#[cfg(windows)]
type GetVoicemeeterTypeFn = unsafe extern "system" fn(p_type: *mut i32) -> i32;
#[cfg(windows)]
type IsParametersDirtyFn = unsafe extern "system" fn() -> i32;
#[cfg(windows)]
type GetParameterFloatFn =
    unsafe extern "system" fn(sz_param_name: *const c_char, p_value: *mut f32) -> i32;
#[cfg(windows)]
type SetParameterFloatFn =
    unsafe extern "system" fn(sz_param_name: *const c_char, value: f32) -> i32;
#[cfg(windows)]
type GetParameterStringAFn =
    unsafe extern "system" fn(sz_param_name: *const c_char, sz_string: *mut c_char) -> i32;

#[cfg(windows)]
const DLL_NAME: &str = "VoicemeeterRemote64.dll";
#[cfg(windows)]
const DLL_SCAN_COOLDOWN: Duration = Duration::from_secs(5);

#[cfg(windows)]
struct VmLayout {
    type_name: &'static str,
    bus_names: &'static [&'static str],
    strip_names: &'static [&'static str],
    hw_strips: u32,
}

#[cfg(windows)]
fn layout_for_type(type_id: i32) -> Option<VmLayout> {
    match type_id {
        // 1 = Standard, 5 = Standard x64
        1 | 5 => Some(VmLayout {
            type_name: "Standard",
            bus_names: &["A1", "B1"],
            strip_names: &["Strip 1", "Strip 2", "VAIO"],
            hw_strips: 2,
        }),
        // 2 = Banana, 6 = Banana x64
        2 | 6 => Some(VmLayout {
            type_name: "Banana",
            bus_names: &["A1", "A2", "A3", "B1", "B2"],
            strip_names: &["Strip 1", "Strip 2", "Strip 3", "VAIO", "AUX"],
            hw_strips: 3,
        }),
        // 3 = Potato, 4 = Potato x64
        3 | 4 => Some(VmLayout {
            type_name: "Potato",
            bus_names: &["A1", "A2", "A3", "A4", "A5", "B1", "B2", "B3"],
            strip_names: &[
                "Strip 1", "Strip 2", "Strip 3", "Strip 4", "Strip 5", "VAIO", "AUX", "VAIO3",
            ],
            hw_strips: 5,
        }),
        _ => None,
    }
}

#[inline]
#[cfg(windows)]
fn gain_db_to_pct(gain_db: f32) -> u32 {
    if !gain_db.is_finite() {
        return 0;
    }
    let clamped = gain_db.clamp(-60.0, 0.0);
    (((clamped + 60.0) / 60.0) * 100.0).round().clamp(0.0, 100.0) as u32
}

#[inline]
#[cfg(windows)]
fn pct_to_gain_db(pct: f32) -> f32 {
    let clamped = if pct.is_finite() {
        pct.clamp(0.0, 100.0)
    } else {
        0.0
    };
    -60.0 + (clamped / 100.0) * 60.0
}

#[inline]
#[cfg(windows)]
fn round2(val: f32) -> f64 {
    if !val.is_finite() {
        return 0.0;
    }
    ((val as f64) * 100.0).round() / 100.0
}

#[cfg(windows)]
fn empty_status(installed: bool) -> Value {
    json!({
        "installed": installed,
        "running": false,
        "typeId": 0,
        "typeName": "",
        "buses": [],
        "strips": [],
    })
}

#[cfg(not(windows))]
fn empty_status() -> Value {
    json!({
        "installed": false,
        "running": false,
        "typeId": 0,
        "typeName": "",
        "buses": [],
        "strips": [],
    })
}

#[cfg(windows)]
struct VmClient {
    module: usize,
    logged_in: bool,
    vm_type_id: i32,
    logout: LogoutFn,
    get_type: GetVoicemeeterTypeFn,
    is_dirty: IsParametersDirtyFn,
    get_float: GetParameterFloatFn,
    set_float: SetParameterFloatFn,
    get_string_a: GetParameterStringAFn,
}

#[cfg(windows)]
impl Drop for VmClient {
    fn drop(&mut self) {
        if self.logged_in {
            unsafe {
                let _ = (self.logout)();
            }
            self.logged_in = false;
        }
        if self.module != 0 {
            unsafe {
                let _ = FreeLibrary(HMODULE(self.module as *mut std::ffi::c_void));
            }
            self.module = 0;
        }
    }
}

#[cfg(windows)]
unsafe fn load_sym<T>(module: HMODULE, name: &'static [u8]) -> Option<T> {
    let proc = GetProcAddress(module, PCSTR(name.as_ptr()))?;
    Some(std::mem::transmute_copy::<
        unsafe extern "system" fn() -> isize,
        T,
    >(&proc))
}

#[cfg(windows)]
fn reg_read_string(hkey: HKEY, value_name: PCWSTR) -> Option<String> {
    unsafe {
        let mut kind = REG_VALUE_TYPE::default();
        let mut size: u32 = 0;
        if RegQueryValueExW(hkey, value_name, None, Some(&mut kind), None, Some(&mut size))
            .is_err()
            || size < 2
            || size > 65_536
            || (kind != REG_SZ && kind != REG_EXPAND_SZ)
        {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        if RegQueryValueExW(
            hkey,
            value_name,
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut size),
        )
        .is_err()
        {
            return None;
        }
        let u16_len = (size as usize) / 2;
        let s = String::from_utf16_lossy(&buf[..u16_len.min(buf.len())]);
        let cleaned = s.trim_end_matches('\0').trim().to_string();
        if cleaned.is_empty() {
            return None;
        }
        if kind == REG_EXPAND_SZ {
            let pf86 = std::env::var("ProgramFiles(x86)")
                .unwrap_or_else(|_| r"C:\Program Files (x86)".to_string());
            let pf =
                std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".to_string());
            return Some(
                cleaned
                    .replace("%ProgramFiles(x86)%", &pf86)
                    .replace("%PROGRAMFILES(X86)%", &pf86)
                    .replace("%ProgramFiles%", &pf)
                    .replace("%PROGRAMFILES%", &pf),
            );
        }
        Some(cleaned)
    }
}

#[cfg(windows)]
fn parse_uninstall_dll_path(uninstall_str: &str) -> Option<PathBuf> {
    let trimmed = uninstall_str.trim();
    if trimmed.is_empty() {
        return None;
    }
    let exe_path = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or("").trim()
    } else if let Some(idx) = trimmed.to_ascii_lowercase().find(".exe") {
        trimmed[..idx + 4].trim()
    } else {
        trimmed.split_whitespace().next().unwrap_or("").trim()
    };
    if exe_path.is_empty() {
        return None;
    }
    let parent = Path::new(exe_path).parent()?;
    let candidate = parent.join(DLL_NAME);
    candidate.is_file().then_some(candidate)
}

#[cfg(windows)]
fn find_vm_dll() -> Option<PathBuf> {
    let default_paths = [
        r"C:\Program Files (x86)\VB\Voicemeeter\VoicemeeterRemote64.dll",
        r"C:\Program Files\VB\Voicemeeter\VoicemeeterRemote64.dll",
    ];
    for path in default_paths {
        let p = PathBuf::from(path);
        if p.is_file() {
            return Some(p);
        }
    }

    let reg_keys = [
        w!(r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\VB:Voicemeeter {17359A74-1236-5467}"),
        w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\VB:Voicemeeter {17359A74-1236-5467}"),
    ];
    for subkey in reg_keys {
        unsafe {
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey, 0, KEY_READ, &mut hkey).is_ok() {
                let uninstall = reg_read_string(hkey, w!("UninstallString"));
                let _ = RegCloseKey(hkey);
                if let Some(u) = uninstall {
                    if let Some(dll) = parse_uninstall_dll_path(&u) {
                        return Some(dll);
                    }
                }
            }
        }
    }

    None
}

#[cfg(windows)]
impl VmClient {
    fn load_and_login(dll_path: &Path) -> Option<Self> {
        let wide: Vec<u16> = dll_path
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        unsafe {
            let module = LoadLibraryW(PCWSTR(wide.as_ptr())).ok()?;
            let Some(login) = load_sym::<LoginFn>(module, b"VBVMR_Login\0") else {
                let _ = FreeLibrary(module);
                return None;
            };
            let Some(logout) = load_sym::<LogoutFn>(module, b"VBVMR_Logout\0") else {
                let _ = FreeLibrary(module);
                return None;
            };
            let Some(get_type) =
                load_sym::<GetVoicemeeterTypeFn>(module, b"VBVMR_GetVoicemeeterType\0")
            else {
                let _ = FreeLibrary(module);
                return None;
            };
            let Some(is_dirty) =
                load_sym::<IsParametersDirtyFn>(module, b"VBVMR_IsParametersDirty\0")
            else {
                let _ = FreeLibrary(module);
                return None;
            };
            let Some(get_float) =
                load_sym::<GetParameterFloatFn>(module, b"VBVMR_GetParameterFloat\0")
            else {
                let _ = FreeLibrary(module);
                return None;
            };
            let Some(set_float) =
                load_sym::<SetParameterFloatFn>(module, b"VBVMR_SetParameterFloat\0")
            else {
                let _ = FreeLibrary(module);
                return None;
            };
            let Some(get_string_a) =
                load_sym::<GetParameterStringAFn>(module, b"VBVMR_GetParameterStringA\0")
            else {
                let _ = FreeLibrary(module);
                return None;
            };

            let rc = login();
            // 0 = OK (running), 1 = OK (client not yet launched)
            if rc != 0 && rc != 1 {
                let _ = FreeLibrary(module);
                return None;
            }

            let mut client = Self {
                module: module.0 as usize,
                logged_in: true,
                vm_type_id: 0,
                logout,
                get_type,
                is_dirty,
                get_float,
                set_float,
                get_string_a,
            };

            if rc == 0 {
                client.refresh_type();
            }

            Some(client)
        }
    }

    fn refresh_type(&mut self) -> i32 {
        let mut type_id: i32 = 0;
        let rc = unsafe { (self.get_type)(&mut type_id) };
        if rc == 0 && layout_for_type(type_id).is_some() {
            self.vm_type_id = type_id;
        } else {
            self.vm_type_id = 0;
        }
        self.vm_type_id
    }

    fn poll_running(&mut self) -> Option<(i32, VmLayout)> {
        let dirty = unsafe { (self.is_dirty)() };
        if dirty < 0 {
            self.vm_type_id = 0;
            // Re-check type in case Voicemeeter restarted after a disconnect.
            let t = self.refresh_type();
            if let Some(layout) = layout_for_type(t) {
                return Some((t, layout));
            }
            return None;
        }

        if dirty > 0 || self.vm_type_id == 0 {
            self.refresh_type();
        }
        let layout = layout_for_type(self.vm_type_id)?;
        Some((self.vm_type_id, layout))
    }

    fn get_float(&self, name: &str) -> Option<f32> {
        let cname = CString::new(name).ok()?;
        let mut val: f32 = 0.0;
        let rc = unsafe { (self.get_float)(cname.as_ptr(), &mut val) };
        (rc == 0 && val.is_finite()).then_some(val)
    }

    fn set_float(&self, name: &str, value: f32) -> bool {
        let Ok(cname) = CString::new(name) else {
            return false;
        };
        let rc = unsafe { (self.set_float)(cname.as_ptr(), value) };
        rc == 0
    }

    fn get_string(&self, name: &str) -> String {
        let Ok(cname) = CString::new(name) else {
            return String::new();
        };
        let mut buf = [0u8; 512];
        let rc = unsafe { (self.get_string_a)(cname.as_ptr(), buf.as_mut_ptr() as *mut c_char) };
        if rc != 0 {
            return String::new();
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(&buf[..end]).trim().to_string()
    }
}

#[cfg(windows)]
struct VmState {
    client: Option<VmClient>,
    cached_dll: Option<PathBuf>,
    last_dll_scan: Option<Instant>,
}

#[cfg(windows)]
impl VmState {
    fn resolve_dll(&mut self) -> Option<PathBuf> {
        if let Some(ref p) = self.cached_dll {
            if p.is_file() {
                return Some(p.clone());
            }
            self.cached_dll = None;
        }
        let should_scan = match self.last_dll_scan {
            None => true,
            Some(prev) => prev.elapsed() >= DLL_SCAN_COOLDOWN,
        };
        if should_scan {
            self.last_dll_scan = Some(Instant::now());
            self.cached_dll = find_vm_dll();
        }
        self.cached_dll.clone()
    }

    fn ensure_client(&mut self) -> (bool, Option<&mut VmClient>) {
        if self.client.is_some() {
            return (true, self.client.as_mut());
        }
        let Some(dll_path) = self.resolve_dll() else {
            return (false, None);
        };
        self.client = VmClient::load_and_login(&dll_path);
        (true, self.client.as_mut())
    }
}

#[cfg(windows)]
static VM_CLIENT: Lazy<Mutex<VmState>> = Lazy::new(|| {
    Mutex::new(VmState {
        client: None,
        cached_dll: None,
        last_dll_scan: None,
    })
});

/// Cleanly logs out of Voicemeeter Remote API and unloads `VoicemeeterRemote64.dll`.
pub fn shutdown() {
    #[cfg(windows)]
    {
        let mut guard = VM_CLIENT.lock();
        guard.client.take();
    }
}

/// Returns `true` when Voicemeeter is installed and actively running.
pub fn is_running() -> bool {
    #[cfg(windows)]
    {
        let mut guard = VM_CLIENT.lock();
        let (_, Some(client)) = guard.ensure_client() else {
            return false;
        };
        client.poll_running().is_some()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Returns full Voicemeeter installation, edition, bus, and strip state.
pub fn get_status() -> Value {
    #[cfg(windows)]
    {
        let mut guard = VM_CLIENT.lock();
        let (installed, maybe_client) = guard.ensure_client();
        let Some(client) = maybe_client else {
            return empty_status(installed);
        };
        let Some((type_id, layout)) = client.poll_running() else {
            return empty_status(installed);
        };

        let mut buses = Vec::with_capacity(layout.bus_names.len());
        for (i, bus_name) in layout.bus_names.iter().enumerate() {
            let gain_db = client.get_float(&format!("Bus[{i}].Gain")).unwrap_or(0.0);
            let muted = client.get_float(&format!("Bus[{i}].Mute")).unwrap_or(0.0) >= 0.5;
            let label = client.get_string(&format!("Bus[{i}].Label"));
            buses.push(json!({
                "index": i,
                "name": *bus_name,
                "label": label,
                "gainDb": round2(gain_db),
                "volumePct": gain_db_to_pct(gain_db),
                "muted": muted,
            }));
        }

        let mut strips = Vec::with_capacity(layout.strip_names.len());
        for (i, strip_name) in layout.strip_names.iter().enumerate() {
            let gain_db = client.get_float(&format!("Strip[{i}].Gain")).unwrap_or(0.0);
            let muted = client.get_float(&format!("Strip[{i}].Mute")).unwrap_or(0.0) >= 0.5;
            let label = client.get_string(&format!("Strip[{i}].Label"));
            let a1 = client.get_float(&format!("Strip[{i}].A1")).unwrap_or(0.0) >= 0.5;
            let a2 = client.get_float(&format!("Strip[{i}].A2")).unwrap_or(0.0) >= 0.5;
            let a3 = client.get_float(&format!("Strip[{i}].A3")).unwrap_or(0.0) >= 0.5;
            let b1 = client.get_float(&format!("Strip[{i}].B1")).unwrap_or(0.0) >= 0.5;
            let b2 = client.get_float(&format!("Strip[{i}].B2")).unwrap_or(0.0) >= 0.5;
            strips.push(json!({
                "index": i,
                "name": *strip_name,
                "label": label,
                "isVirtual": (i as u32) >= layout.hw_strips,
                "gainDb": round2(gain_db),
                "volumePct": gain_db_to_pct(gain_db),
                "muted": muted,
                "a1": a1,
                "a2": a2,
                "a3": a3,
                "b1": b1,
                "b2": b2,
            }));
        }

        json!({
            "installed": installed,
            "running": true,
            "typeId": type_id,
            "typeName": layout.type_name,
            "buses": buses,
            "strips": strips,
        })
    }
    #[cfg(not(windows))]
    {
        empty_status()
    }
}

/// Reads a Voicemeeter bus as `AudioState`. If `bus_idx < 0`, reads Bus 0 (`A1`).
pub fn get_bus_audio_state(bus_idx: i32) -> Option<AudioState> {
    #[cfg(windows)]
    {
        let mut guard = VM_CLIENT.lock();
        let (_, client) = guard.ensure_client();
        let client = client?;
        let (_, layout) = client.poll_running()?;
        let bus_count = layout.bus_names.len() as i32;
        let idx = if bus_idx < 0 { 0 } else { bus_idx };
        if idx >= bus_count {
            return None;
        }
        let gain_db = client.get_float(&format!("Bus[{idx}].Gain"))?;
        let muted = client.get_float(&format!("Bus[{idx}].Mute")).unwrap_or(0.0) >= 0.5;
        Some(AudioState {
            volume: gain_db_to_pct(gain_db),
            muted,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = bus_idx;
        None
    }
}

/// Sets a Voicemeeter bus volume (0..=100 mapped to `-60.0..=0.0 dB`).
/// Unmutes when `percent > 0`. If `bus_idx == -1`, updates Buses `0..=2` (bounded by edition).
pub fn set_bus_volume(bus_idx: i32, percent: u32) -> Option<u32> {
    let clamped = percent.min(100);
    #[cfg(windows)]
    {
        let mut guard = VM_CLIENT.lock();
        let (_, client) = guard.ensure_client();
        let client = client?;
        let (_, layout) = client.poll_running()?;
        let bus_count = layout.bus_names.len() as i32;
        let gain_db = pct_to_gain_db(clamped as f32);

        let range = if bus_idx == -1 {
            0..3i32.min(bus_count)
        } else if (0..bus_count).contains(&bus_idx) {
            bus_idx..(bus_idx + 1)
        } else {
            return None;
        };

        let mut updated = false;
        for i in range {
            if client.set_float(&format!("Bus[{i}].Gain"), gain_db) {
                updated = true;
            }
            if clamped > 0 {
                let _ = client.set_float(&format!("Bus[{i}].Mute"), 0.0);
            }
        }
        updated.then_some(clamped)
    }
    #[cfg(not(windows))]
    {
        let _ = (bus_idx, clamped);
        None
    }
}

/// Toggles mute on a Voicemeeter bus. If `bus_idx == -1`, toggles Bus 0 and applies the same
/// mute state across Buses `0..=2` (bounded by edition).
pub fn toggle_bus_mute(bus_idx: i32) -> Option<AudioState> {
    #[cfg(windows)]
    {
        let mut guard = VM_CLIENT.lock();
        let (_, client) = guard.ensure_client();
        let client = client?;
        let (_, layout) = client.poll_running()?;
        let bus_count = layout.bus_names.len() as i32;
        let primary = if bus_idx == -1 { 0 } else { bus_idx };
        if !(0..bus_count).contains(&primary) {
            return None;
        }

        let current_muted = client
            .get_float(&format!("Bus[{primary}].Mute"))
            .unwrap_or(0.0)
            >= 0.5;
        let next_muted = !current_muted;
        let mute_val = if next_muted { 1.0 } else { 0.0 };

        let range = if bus_idx == -1 {
            0..3i32.min(bus_count)
        } else {
            primary..(primary + 1)
        };

        let mut updated = false;
        for i in range {
            if client.set_float(&format!("Bus[{i}].Mute"), mute_val) {
                updated = true;
            }
        }
        if !updated {
            return None;
        }

        let gain_db = client.get_float(&format!("Bus[{primary}].Gain")).unwrap_or(0.0);
        Some(AudioState {
            volume: gain_db_to_pct(gain_db),
            muted: next_muted,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = bus_idx;
        None
    }
}

/// Sets a Voicemeeter bus or strip parameter.
/// Supports `kind`: `"bus"` or `"strip"`.
/// Supports `param`: `"Gain"`, `"Mute"`, `"A1"`..`"A5"`, `"B1"`..`"B3"`, `"Mono"`, `"Solo"`,
/// and convenience `"volumePct"` (`0..=100` mapped to `-60.0..=0.0 dB`, unmuting when `> 0`).
pub fn set_parameter(kind: &str, index: u32, param: &str, value: f32) -> Result<Value, String> {
    #[cfg(windows)]
    {
        if !value.is_finite() {
            return Err("Parameter value must be finite".to_string());
        }

        let kind_norm = kind.trim().to_ascii_lowercase();
        let (kind_prefix, kind_label) = match kind_norm.as_str() {
            "bus" => ("Bus", "bus"),
            "strip" => ("Strip", "strip"),
            _ => return Err(format!("Unsupported Voicemeeter target kind: {kind}")),
        };

        let param_norm = param.trim().to_ascii_lowercase();
        let (canonical_param, is_volume_pct, is_bool) = match param_norm.as_str() {
            "gain" => ("Gain", false, false),
            "volumepct" => ("Gain", true, false),
            "mute" => ("Mute", false, true),
            "a1" => ("A1", false, true),
            "a2" => ("A2", false, true),
            "a3" => ("A3", false, true),
            "a4" => ("A4", false, true),
            "a5" => ("A5", false, true),
            "b1" => ("B1", false, true),
            "b2" => ("B2", false, true),
            "b3" => ("B3", false, true),
            "mono" => ("Mono", false, true),
            "solo" => ("Solo", false, true),
            _ => return Err(format!("Unsupported Voicemeeter parameter: {param}")),
        };

        let mut guard = VM_CLIENT.lock();
        let (installed, maybe_client) = guard.ensure_client();
        if !installed {
            return Err("VoicemeeterRemote64.dll is not installed".to_string());
        }
        let Some(client) = maybe_client else {
            return Err("Failed to initialize Voicemeeter Remote API".to_string());
        };
        let Some((_, layout)) = client.poll_running() else {
            return Err("Voicemeeter is not running".to_string());
        };

        let max_count = if kind_prefix == "Bus" {
            layout.bus_names.len() as u32
        } else {
            layout.strip_names.len() as u32
        };
        if index >= max_count {
            return Err(format!(
                "Voicemeeter {kind_label} index {index} out of range for {} (0..{})",
                layout.type_name, max_count
            ));
        }

        let target = format!("{kind_prefix}[{index}].{canonical_param}");
        let applied_value = if is_volume_pct {
            pct_to_gain_db(value)
        } else if is_bool {
            if value >= 0.5 {
                1.0
            } else {
                0.0
            }
        } else {
            value.clamp(-60.0, 12.0)
        };

        if !client.set_float(&target, applied_value) {
            return Err(format!("Failed to set Voicemeeter parameter {target}"));
        }

        if is_volume_pct && value > 0.0 {
            let _ = client.set_float(&format!("{kind_prefix}[{index}].Mute"), 0.0);
        }

        if canonical_param == "Gain" {
            Ok(json!({
                "ok": true,
                "kind": kind_label,
                "index": index,
                "param": if is_volume_pct { "volumePct" } else { "Gain" },
                "value": round2(applied_value),
                "gainDb": round2(applied_value),
                "volumePct": gain_db_to_pct(applied_value),
            }))
        } else {
            Ok(json!({
                "ok": true,
                "kind": kind_label,
                "index": index,
                "param": canonical_param,
                "value": applied_value,
            }))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (kind, index, param, value);
        Err("Voicemeeter Remote API is only available on Windows".to_string())
    }
}
