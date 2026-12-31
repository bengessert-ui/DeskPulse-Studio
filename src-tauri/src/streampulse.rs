use parking_lot::Mutex;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const STREAMPULSE_RELEASE_URL: &str =
    "https://github.com/bengessert-ui/streampulse-studio/releases/latest";
const PROBE_PORTS: [u16; 4] = [3333, 3334, 3335, 3336];
const PROBE_TIMEOUT_MS: u64 = 350;
const DATA_TIMEOUT_MS: u64 = 400;
const FOCUS_TIMEOUT_MS: u64 = 800;
const ACTION_TIMEOUT_MS: u64 = 1800;
const EXE_CACHE_TTL: Duration = Duration::from_secs(15);

struct ExeCacheEntry {
    path: Option<PathBuf>,
    checked_at: Instant,
}

static CACHED_PORT: OnceLock<Mutex<Option<u16>>> = OnceLock::new();
static CACHED_EXE: OnceLock<Mutex<Option<ExeCacheEntry>>> = OnceLock::new();
static HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

fn cached_port_lock() -> &'static Mutex<Option<u16>> {
    CACHED_PORT.get_or_init(|| Mutex::new(None))
}

fn cached_exe_lock() -> &'static Mutex<Option<ExeCacheEntry>> {
    CACHED_EXE.get_or_init(|| Mutex::new(None))
}

fn http_client() -> &'static reqwest::Client {
    HTTP_CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_millis(PROBE_TIMEOUT_MS))
            .pool_idle_timeout(Duration::from_secs(20))
            .user_agent("DeskPulseStudio/3.5")
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

fn parse_registry_exe_candidate(raw: &str, exe_filename: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Handle quoted paths like `"C:\Path\StreamPulse Studio.exe",0` or `"C:\Path\Uninstall.exe" /S`
    let extracted = if let Some(after_quote) = trimmed.strip_prefix('"') {
        after_quote.split('"').next().unwrap_or("").trim()
    } else if let Some((left, right)) = trimmed.rsplit_once(',') {
        // Handle unquoted `DisplayIcon` with `,0` or `,-101`
        let right_trim = right.trim();
        if !right_trim.is_empty()
            && right_trim
                .trim_start_matches('-')
                .chars()
                .all(|c| c.is_ascii_digit())
        {
            left.trim()
        } else {
            trimmed
        }
    } else {
        trimmed
    };

    if extracted.is_empty() {
        return None;
    }

    let candidate = PathBuf::from(extracted);
    if candidate.is_file() {
        let lower_name = candidate
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_lowercase();
        if lower_name == exe_filename.to_lowercase() {
            return Some(candidate);
        }
        if let Some(parent) = candidate.parent() {
            let sibling = parent.join(exe_filename);
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    } else if candidate.is_dir() {
        let inside = candidate.join(exe_filename);
        if inside.is_file() {
            return Some(inside);
        }
    }

    None
}

#[cfg(windows)]
fn expand_env_vars(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after_start = &rest[start + 1..];
        if let Some(end) = after_start.find('%') {
            let var_name = &after_start[..end];
            if !var_name.is_empty() {
                if let Ok(val) = std::env::var(var_name) {
                    out.push_str(&val);
                    rest = &after_start[end + 1..];
                    continue;
                }
            }
            out.push('%');
            out.push_str(var_name);
            out.push('%');
            rest = &after_start[end + 1..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
        }
    }
    out.push_str(rest);
    out
}

#[cfg(windows)]
fn detect_exe_from_registry() -> Option<PathBuf> {
    use windows::core::{w, PCWSTR, PWSTR};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_READ, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    };

    fn reg_read_string(hkey: HKEY, name: PCWSTR) -> Option<String> {
        unsafe {
            let mut kind = REG_VALUE_TYPE::default();
            let mut size: u32 = 0;
            if RegQueryValueExW(hkey, name, None, Some(&mut kind), None, Some(&mut size)).is_err()
                || size == 0
                || size > 8192
                || (kind != REG_SZ && kind != REG_EXPAND_SZ)
            {
                return None;
            }
            let mut buf = vec![0u8; size as usize];
            if RegQueryValueExW(
                hkey,
                name,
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
            if s.is_empty() {
                None
            } else if kind == REG_EXPAND_SZ {
                Some(expand_env_vars(&s))
            } else {
                Some(s)
            }
        }
    }

    const EXE_NAME: &str = "StreamPulse Studio.exe";
    let mut found: Option<PathBuf> = None;

    unsafe {
        let mut root_key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
            0,
            KEY_READ,
            &mut root_key,
        )
        .is_err()
        {
            return None;
        }

        let mut idx: u32 = 0;
        let mut name_buf = [0u16; 256];
        loop {
            let mut name_len: u32 = name_buf.len() as u32;
            let status = RegEnumKeyExW(
                root_key,
                idx,
                PWSTR(name_buf.as_mut_ptr()),
                &mut name_len,
                None,
                PWSTR::null(),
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
            if RegOpenKeyExW(root_key, PCWSTR(sub_wide.as_ptr()), 0, KEY_READ, &mut sub_key)
                .is_err()
            {
                continue;
            }

            let display_name = reg_read_string(sub_key, w!("DisplayName")).unwrap_or_default();
            if display_name.to_lowercase().contains("streampulse") {
                for value_name in [w!("DisplayIcon"), w!("InstallLocation"), w!("UninstallString")]
                {
                    if let Some(raw) = reg_read_string(sub_key, value_name) {
                        if let Some(path) = parse_registry_exe_candidate(&raw, EXE_NAME) {
                            found = Some(path);
                            break;
                        }
                    }
                }
            }

            let _ = RegCloseKey(sub_key);
            if found.is_some() {
                break;
            }
        }

        let _ = RegCloseKey(root_key);
    }

    found
}

#[cfg(not(windows))]
fn detect_exe_from_registry() -> Option<PathBuf> {
    None
}

fn scan_exe_path() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::with_capacity(3);
    if let Some(local_app) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local_app);
        candidates.push(
            base.join("Programs")
                .join("StreamPulse Studio")
                .join("StreamPulse Studio.exe"),
        );
        candidates.push(base.join("StreamPulse Studio").join("StreamPulse Studio.exe"));
    }
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        candidates.push(
            PathBuf::from(pf)
                .join("StreamPulse Studio")
                .join("StreamPulse Studio.exe"),
        );
    }

    for path in candidates {
        if path.is_file() {
            return Some(path);
        }
    }

    detect_exe_from_registry()
}

pub fn detect_exe_path() -> Option<PathBuf> {
    {
        let guard = cached_exe_lock().lock();
        if let Some(entry) = guard.as_ref() {
            if entry.checked_at.elapsed() < EXE_CACHE_TTL {
                return entry.path.clone();
            }
        }
    }

    let path = scan_exe_path();
    *cached_exe_lock().lock() = Some(ExeCacheEntry {
        path: path.clone(),
        checked_at: Instant::now(),
    });
    path
}

fn is_streampulse_status(val: &Value) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    obj.get("version").and_then(Value::as_str).is_some()
        || obj.get("connected").and_then(Value::as_bool).is_some()
        || obj.get("status").is_some()
}

async fn probe_port(client: &reqwest::Client, port: u16) -> Option<(u16, String, Value)> {
    let base_url = format!("http://127.0.0.1:{port}");
    let url = format!("{base_url}/api/status");
    let resp = client
        .get(&url)
        .timeout(Duration::from_millis(PROBE_TIMEOUT_MS))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val = resp.json::<Value>().await.ok()?;
    if is_streampulse_status(&val) {
        Some((port, base_url, val))
    } else {
        None
    }
}

pub async fn find_live_base_url(client: &reqwest::Client) -> Option<(u16, String, Value)> {
    let cached = *cached_port_lock().lock();
    if let Some(port) = cached {
        if let Some(found) = probe_port(client, port).await {
            return Some(found);
        }
        *cached_port_lock().lock() = None;
    }

    for port in PROBE_PORTS {
        if Some(port) == cached {
            continue;
        }
        if let Some(found) = probe_port(client, port).await {
            *cached_port_lock().lock() = Some(port);
            return Some(found);
        }
    }

    None
}

async fn fetch_json(client: &reqwest::Client, url: &str, timeout_ms: u64) -> Option<Value> {
    let resp = client
        .get(url)
        .timeout(Duration::from_millis(timeout_ms))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().await.ok()
}

async fn post_json(
    client: &reqwest::Client,
    url: &str,
    body: &Value,
    timeout_ms: u64,
) -> Result<Value, String> {
    let resp = client
        .post(url)
        .timeout(Duration::from_millis(timeout_ms))
        .json(body)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(if text.trim().is_empty() {
            format!("HTTP {}", status.as_u16())
        } else {
            format!("HTTP {}: {}", status.as_u16(), text.trim())
        });
    }
    if text.trim().is_empty() {
        Ok(json!({ "ok": true }))
    } else {
        Ok(serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({ "ok": true })))
    }
}

fn str_field(v: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(s) = v.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn bool_field(v: &Value, keys: &[&str]) -> Option<bool> {
    for key in keys {
        if let Some(b) = v.get(*key).and_then(Value::as_bool) {
            return Some(b);
        }
    }
    None
}

fn f64_field(v: &Value, keys: &[&str]) -> Option<f64> {
    for key in keys {
        if let Some(n) = v.get(*key).and_then(Value::as_f64) {
            return Some(n);
        }
    }
    None
}

fn u64_field(v: &Value, keys: &[&str]) -> Option<u64> {
    for key in keys {
        if let Some(n) = v.get(*key).and_then(Value::as_u64) {
            return Some(n);
        }
        if let Some(n) = v.get(*key).and_then(Value::as_f64) {
            if n.is_finite() && n >= 0.0 {
                return Some(n.round() as u64);
            }
        }
    }
    None
}

fn parse_u64_value(v: &Value) -> Option<u64> {
    if let Some(n) = v.as_u64() {
        return Some(n);
    }
    if let Some(n) = v.as_f64() {
        if n.is_finite() && n >= 0.0 && (n - n.round()).abs() < 1e-6 {
            return Some(n.round() as u64);
        }
    }
    if let Some(s) = v.as_str() {
        let t = s.trim();
        if let Ok(n) = t.parse::<u64>() {
            return Some(n);
        }
    }
    None
}

fn parse_ratio_str(raw: &str) -> Option<(String, Option<u64>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((left, right)) = trimmed.split_once('/') {
        let s = left.trim().parse::<u64>().ok()?;
        let t = right.trim().parse::<u64>().ok()?;
        if t > 0 {
            return Some((format!("{s}/{t}"), Some(t)));
        }
    }
    None
}

fn format_numeric_score(v: &Value) -> Option<Value> {
    if let Some(n) = v.as_u64() {
        return Some(json!(n));
    }
    if let Some(n) = v.as_i64() {
        if n >= 0 {
            return Some(json!(n));
        }
    }
    if let Some(n) = v.as_f64() {
        if n.is_finite() && n >= 0.0 {
            if (n - n.round()).abs() < 1e-6 {
                return Some(json!(n.round() as u64));
            }
            return Some(json!((n * 10.0).round() / 10.0));
        }
    }
    if let Some(s) = v.as_str() {
        let t = s.trim();
        if let Ok(n) = t.parse::<u64>() {
            return Some(json!(n));
        }
        if let Ok(n) = t.parse::<f64>() {
            if n.is_finite() && n >= 0.0 {
                return Some(json!((n * 10.0).round() / 10.0));
            }
        }
    }
    None
}

pub fn parse_health_score(health: &Value, status: &Value) -> (Value, Option<u64>) {
    let total_opt = ["total", "max", "healthTotal"]
        .iter()
        .find_map(|k| health.get(*k).and_then(parse_u64_value))
        .or_else(|| {
            ["healthTotal", "total"]
                .iter()
                .find_map(|k| status.get(*k).and_then(parse_u64_value))
        })
        .filter(|&t| t > 0);

    let raw_score = ["score", "healthScore", "overall"]
        .iter()
        .find_map(|k| health.get(*k).filter(|v| !v.is_null()))
        .or_else(|| {
            ["healthScore", "score"]
                .iter()
                .find_map(|k| status.get(*k).filter(|v| !v.is_null()))
        });

    let Some(score_val) = raw_score else {
        return (Value::Null, total_opt);
    };

    if let Some(s) = score_val.as_str() {
        if let Some((ratio, parsed_total)) = parse_ratio_str(s) {
            return (json!(ratio), total_opt.or(parsed_total));
        }
    }

    if let Some(total) = total_opt {
        if let Some(score_u) = parse_u64_value(score_val) {
            return (json!(format!("{score_u}/{total}")), Some(total));
        }
        if let Some(score_f) = score_val.as_f64().filter(|n| n.is_finite() && *n >= 0.0) {
            let rounded = (score_f * 10.0).round() / 10.0;
            return (json!(format!("{rounded}/{total}")), Some(total));
        }
    }

    if let Some(num) = format_numeric_score(score_val) {
        return (num, total_opt);
    }

    if let Some(s) = score_val.as_str() {
        let t = s.trim();
        if !t.is_empty() {
            return (json!(t), total_opt);
        }
    }

    (Value::Null, total_opt)
}

fn extract_sounds_slice(v: &Value) -> &[Value] {
    if let Some(arr) = v.as_array() {
        return arr.as_slice();
    }
    if let Some(arr) = v.get("sounds").and_then(Value::as_array) {
        return arr.as_slice();
    }
    if let Some(arr) = v.get("data").and_then(Value::as_array) {
        return arr.as_slice();
    }
    &[]
}

fn extract_top_sounds(v: Option<&Value>) -> Vec<Value> {
    let Some(val) = v else {
        return Vec::new();
    };
    extract_sounds_slice(val)
        .iter()
        .take(8)
        .filter_map(|s| {
            let id = s
                .get("id")
                .and_then(|x| {
                    x.as_str()
                        .map(str::to_string)
                        .or_else(|| x.as_i64().map(|n| n.to_string()))
                })
                .or_else(|| str_field(s, &["name"]))?;
            let name = str_field(s, &["name", "label"]).unwrap_or_else(|| id.clone());
            let icon = str_field(s, &["icon", "emoji"]).unwrap_or_default();
            Some(json!({
                "id": id,
                "name": name,
                "icon": icon,
            }))
        })
        .collect()
}

fn extract_obs_scenes(v: &Value) -> Vec<String> {
    let arr = v
        .get("scenes")
        .or_else(|| v.get("obsScenes"))
        .and_then(Value::as_array);
    let Some(list) = arr else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            if let Some(s) = item.as_str() {
                let t = s.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
            str_field(item, &["sceneName", "name"])
        })
        .collect()
}

pub async fn get_status() -> Value {
    let exe_path = detect_exe_path();
    let exe_path_str = exe_path.as_ref().map(|p| p.to_string_lossy().to_string());
    let client = http_client();

    let Some((port, base_url, status)) = find_live_base_url(client).await else {
        return if let Some(path_str) = exe_path_str {
            json!({
                "installed": true,
                "running": false,
                "exePath": path_str,
                "url": STREAMPULSE_RELEASE_URL,
            })
        } else {
            json!({
                "installed": false,
                "running": false,
                "url": STREAMPULSE_RELEASE_URL,
            })
        };
    };

    let obs_url = format!("{base_url}/api/obs/status");
    let stats_url = format!("{base_url}/api/stats");
    let health_url = format!("{base_url}/api/health/unified");
    let sounds_url = format!("{base_url}/api/soundboard/sounds");

    let (obs_opt, stats_opt, health_opt, sounds_opt) = tokio::join!(
        fetch_json(client, &obs_url, DATA_TIMEOUT_MS),
        fetch_json(client, &stats_url, DATA_TIMEOUT_MS),
        fetch_json(client, &health_url, DATA_TIMEOUT_MS),
        fetch_json(client, &sounds_url, DATA_TIMEOUT_MS),
    );

    let obs = obs_opt.unwrap_or(Value::Null);
    let stats = stats_opt.unwrap_or(Value::Null);
    let health = health_opt.unwrap_or(Value::Null);

    let version = str_field(&status, &["version"]).unwrap_or_default();
    let channel = str_field(&status, &["channel", "twitchChannel"]).unwrap_or_default();
    let auth_username = str_field(&status, &["authUsername", "username"])
        .or_else(|| {
            status
                .get("auth")
                .and_then(|a| str_field(a, &["username", "login"]))
        })
        .unwrap_or_default();
    let twitch_connected =
        bool_field(&status, &["twitchConnected", "connected"]).unwrap_or(false);
    let overlay_open = bool_field(&status, &["overlayOpen", "overlayActive"]).unwrap_or(false);

    let obs_connected = bool_field(&obs, &["connected", "obsConnected"]).unwrap_or(false);
    let obs_scene = str_field(&obs, &["currentScene", "scene", "obsScene"]).unwrap_or_default();
    let obs_streaming = bool_field(&obs, &["streaming", "isStreaming", "obsStreaming"])
        .unwrap_or(false);
    let obs_recording = bool_field(&obs, &["recording", "isRecording", "obsRecording"])
        .unwrap_or(false);
    let obs_scenes = extract_obs_scenes(&obs);

    let hype_score = f64_field(&stats, &["hypeScore", "hype"])
        .or_else(|| f64_field(&status, &["hypeScore", "hype"]))
        .unwrap_or(0.0);
    let total_messages = u64_field(&stats, &["totalMessages", "messages"])
        .or_else(|| u64_field(&status, &["totalMessages"]))
        .unwrap_or(0);
    let (health_score, health_total) = parse_health_score(&health, &status);
    let top_sounds = extract_top_sounds(sounds_opt.as_ref());

    json!({
        "installed": true,
        "running": true,
        "exePath": exe_path_str,
        "port": port,
        "baseUrl": base_url,
        "version": version,
        "channel": channel,
        "authUsername": auth_username,
        "twitchConnected": twitch_connected,
        "overlayOpen": overlay_open,
        "obsConnected": obs_connected,
        "obsScene": obs_scene,
        "obsStreaming": obs_streaming,
        "obsRecording": obs_recording,
        "obsScenes": obs_scenes,
        "hypeScore": hype_score,
        "totalMessages": total_messages,
        "topSounds": top_sounds,
        "healthScore": health_score,
        "healthTotal": health_total,
        "url": STREAMPULSE_RELEASE_URL,
    })
}

fn spawn_gui_exe(exe: &Path) -> Result<(), String> {
    let mut cmd = Command::new(exe);
    if let Some(parent) = exe.parent() {
        cmd.current_dir(parent);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Start fehlgeschlagen: {e}"))
}

fn try_focus_streampulse_window() -> bool {
    let apps = crate::win32_shell::get_running_apps();
    for app in apps {
        let title = app
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let name = app
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        if title.contains("streampulse studio")
            || (name.contains("streampulse") && !name.contains("deskpulse"))
        {
            if let Some(hwnd) = app.get("hwnd").and_then(Value::as_i64) {
                if hwnd != 0 && crate::win32_shell::focus_window(hwnd as isize) {
                    return true;
                }
            }
        }
    }
    false
}

pub async fn launch_or_focus() -> Value {
    let client = http_client();
    if let Some((_port, base_url, _status)) = find_live_base_url(client).await {
        let focus_url = format!("{base_url}/api/pulse-suite/focus");
        if post_json(client, &focus_url, &json!({}), FOCUS_TIMEOUT_MS)
            .await
            .is_ok()
        {
            return json!({
                "ok": true,
                "action": "focus",
                "message": "StreamPulse Studio fokussiert",
                "pill": "StreamPulse fokussiert",
            });
        }

        if try_focus_streampulse_window() {
            return json!({
                "ok": true,
                "action": "focus",
                "message": "StreamPulse Studio fokussiert",
                "pill": "StreamPulse fokussiert",
            });
        }

        // StreamPulse uses requestSingleInstanceLock(), so spawning focuses the running instance
        if let Some(exe) = detect_exe_path() {
            if spawn_gui_exe(&exe).is_ok() {
                return json!({
                    "ok": true,
                    "action": "focus",
                    "message": "StreamPulse Studio nach vorn geholt",
                    "pill": "StreamPulse fokussiert",
                });
            }
        }

        return json!({
            "ok": false,
            "action": "focus",
            "error": "StreamPulse Studio konnte nicht fokussiert werden.",
            "pill": "Fokus fehlgeschlagen",
        });
    }

    let Some(exe) = detect_exe_path() else {
        return json!({
            "ok": false,
            "action": "launch",
            "error": "StreamPulse Studio ist nicht installiert.",
            "pill": "Nicht installiert",
            "url": STREAMPULSE_RELEASE_URL,
        });
    };

    match spawn_gui_exe(&exe) {
        Ok(()) => json!({
            "ok": true,
            "action": "launch",
            "message": "StreamPulse Studio wird gestartet …",
            "pill": "StreamPulse gestartet",
        }),
        Err(err) => json!({
            "ok": false,
            "action": "launch",
            "error": err,
            "pill": "Start fehlgeschlagen",
        }),
    }
}

pub fn normalize_action(action: &str) -> String {
    action.trim().to_lowercase().replace('-', "_")
}

fn payload_text(payload: &Value, keys: &[&str]) -> Option<String> {
    if let Some(s) = payload.as_str() {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    for key in keys {
        if let Some(s) = payload.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn compact_alnum(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub fn match_sound_id(query: &str, sounds: &[Value]) -> Option<(String, String)> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    let q_compact = compact_alnum(&q);

    let mut best: Option<(u32, usize, String, String)> = None;

    for sound in sounds {
        let id = sound
            .get("id")
            .and_then(|x| {
                x.as_str()
                    .map(str::to_string)
                    .or_else(|| x.as_i64().map(|n| n.to_string()))
            })
            .or_else(|| str_field(sound, &["name"]));
        let Some(id) = id else {
            continue;
        };
        let label = str_field(sound, &["name", "label"]).unwrap_or_else(|| id.clone());
        let id_l = id.to_lowercase();
        let label_l = label.to_lowercase();
        let id_c = compact_alnum(&id_l);
        let label_c = compact_alnum(&label_l);

        let triggers: Vec<String> = sound
            .get("triggers")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(|t| t.trim().to_lowercase())
                    .filter(|t| !t.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        let mut score: u32 = 0;
        if id_l == q {
            score = 100;
        } else if label_l == q {
            score = 95;
        } else if triggers.iter().any(|t| t == &q) {
            score = 90;
        } else if id_l.contains(&q) || label_l.contains(&q) || triggers.iter().any(|t| t.contains(&q))
        {
            score = 75;
        } else if !q_compact.is_empty() && (id_c == q_compact || label_c == q_compact) {
            score = 70;
        } else if (!id_l.is_empty() && q.contains(&id_l))
            || (!label_l.is_empty() && q.contains(&label_l))
            || triggers.iter().any(|t| q.contains(t.as_str()))
        {
            score = 60;
        } else if !q_compact.is_empty() && (id_c.contains(&q_compact) || label_c.contains(&q_compact))
        {
            score = 55;
        }

        if score == 0 {
            continue;
        }

        let len_penalty = label.chars().count();
        let replace = match best.as_ref() {
            None => true,
            Some((best_score, best_len, _, _)) => {
                score > *best_score || (score == *best_score && len_penalty < *best_len)
            }
        };
        if replace {
            best = Some((score, len_penalty, id, label));
        }
    }

    best.map(|(_, _, id, label)| (id, label))
}

fn action_ok(action: &str, pill: impl Into<String>, data: Option<Value>) -> Value {
    let mut obj = json!({
        "ok": true,
        "action": action,
        "pill": pill.into(),
    });
    if let Some(d) = data {
        obj["data"] = d;
    }
    obj
}

fn action_err(action: &str, error: impl Into<String>, pill: impl Into<String>) -> Value {
    json!({
        "ok": false,
        "action": action,
        "error": error.into(),
        "pill": pill.into(),
    })
}

pub async fn execute_action(action: &str, payload: &Value) -> Value {
    let norm = normalize_action(action);
    let key = norm.strip_prefix("streampulse_").unwrap_or(&norm);

    if matches!(key, "focus" | "launch") {
        return launch_or_focus().await;
    }

    let client = http_client();
    let Some((_port, base_url, status)) = find_live_base_url(client).await else {
        return action_err(
            &norm,
            "StreamPulse Studio läuft aktuell nicht.",
            "StreamPulse nicht gestartet",
        );
    };

    match key {
        "tts_stop" | "emergency_stop" => {
            let url = format!("{base_url}/api/tts/emergency-stop");
            match post_json(client, &url, &json!({}), ACTION_TIMEOUT_MS).await {
                Ok(data) => action_ok(&norm, "TTS gestoppt", Some(data)),
                Err(e) => action_err(&norm, e, "TTS-Stop fehlgeschlagen"),
            }
        }
        "tts_say" | "say" => {
            let Some(text) = payload_text(payload, &["text", "value", "message"]) else {
                return action_err(&norm, "Kein TTS-Text angegeben.", "Kein Text");
            };
            let primary_url = format!("{base_url}/api/pulse-suite/say");
            let body = json!({ "text": text });
            match post_json(client, &primary_url, &body, ACTION_TIMEOUT_MS).await {
                Ok(data) => action_ok(&norm, "TTS gesendet", Some(data)),
                Err(_) => {
                    let fallback_url = format!("{base_url}/api/popup/test");
                    match post_json(client, &fallback_url, &body, ACTION_TIMEOUT_MS).await {
                        Ok(data) => action_ok(&norm, "TTS über Popup gesendet", Some(data)),
                        Err(e) => action_err(&norm, e, "TTS fehlgeschlagen"),
                    }
                }
            }
        }
        "sound_play" | "sound" => {
            let Some(query) = payload_text(payload, &["id", "soundId", "name", "value"]) else {
                return action_err(&norm, "Kein Sound angegeben.", "Kein Sound");
            };
            let sounds_url = format!("{base_url}/api/soundboard/sounds");
            let (sound_id, label) = match fetch_json(client, &sounds_url, DATA_TIMEOUT_MS).await {
                Some(ref val) => {
                    let list = extract_sounds_slice(val);
                    if list.is_empty() {
                        (query.clone(), query.clone())
                    } else if let Some(matched) = match_sound_id(&query, list) {
                        matched
                    } else {
                        return action_err(
                            &norm,
                            format!("Sound \"{query}\" nicht gefunden."),
                            "Sound nicht gefunden",
                        );
                    }
                }
                None => (query.clone(), query.clone()),
            };

            let play_url = format!("{base_url}/api/soundboard/play");
            let body = json!({ "id": sound_id, "soundId": sound_id });
            match post_json(client, &play_url, &body, ACTION_TIMEOUT_MS).await {
                Ok(data) => action_ok(&norm, format!("Sound: {label}"), Some(data)),
                Err(e) => action_err(&norm, e, "Sound fehlgeschlagen"),
            }
        }
        "sound_stop" => {
            let url = format!("{base_url}/api/soundboard/stop");
            match post_json(client, &url, &json!({}), ACTION_TIMEOUT_MS).await {
                Ok(data) => action_ok(&norm, "Sound gestoppt", Some(data)),
                Err(e) => action_err(&norm, e, "Sound-Stop fehlgeschlagen"),
            }
        }
        "obs_scene" => {
            let Some(scene_name) = payload_text(payload, &["sceneName", "scene", "value"]) else {
                return action_err(&norm, "Kein OBS-Szenenname angegeben.", "Keine Szene");
            };
            let url = format!("{base_url}/api/obs/scene");
            match post_json(
                client,
                &url,
                &json!({ "sceneName": scene_name }),
                ACTION_TIMEOUT_MS,
            )
            .await
            {
                Ok(data) => action_ok(&norm, format!("OBS: {scene_name}"), Some(data)),
                Err(e) => action_err(&norm, e, "OBS-Szene fehlgeschlagen"),
            }
        }
        "obs_stream" => {
            let url = format!("{base_url}/api/obs/stream");
            let body = if payload.is_object() {
                payload.clone()
            } else {
                json!({})
            };
            match post_json(client, &url, &body, ACTION_TIMEOUT_MS).await {
                Ok(data) => action_ok(&norm, "OBS Stream umgeschaltet", Some(data)),
                Err(e) => action_err(&norm, e, "OBS Stream fehlgeschlagen"),
            }
        }
        "obs_record" => {
            let url = format!("{base_url}/api/obs/record");
            let body = if payload.is_object() {
                payload.clone()
            } else {
                json!({})
            };
            match post_json(client, &url, &body, ACTION_TIMEOUT_MS).await {
                Ok(data) => action_ok(&norm, "OBS Aufnahme umgeschaltet", Some(data)),
                Err(e) => action_err(&norm, e, "OBS Aufnahme fehlgeschlagen"),
            }
        }
        "obs_vcam" => {
            let url = format!("{base_url}/api/obs/virtual-cam");
            let body = if payload.is_object() {
                payload.clone()
            } else {
                json!({})
            };
            match post_json(client, &url, &body, ACTION_TIMEOUT_MS).await {
                Ok(data) => action_ok(&norm, "OBS Virtual-Cam", Some(data)),
                Err(e) => action_err(&norm, e, "OBS Virtual-Cam fehlgeschlagen"),
            }
        }
        "chat_send" => {
            let Some(message) = payload_text(payload, &["message", "text", "value"]) else {
                return action_err(&norm, "Keine Chat-Nachricht angegeben.", "Leere Nachricht");
            };
            let channel = payload_text(payload, &["channel"])
                .or_else(|| str_field(&status, &["channel", "twitchChannel"]))
                .unwrap_or_default();
            let url = format!("{base_url}/api/chat/send");
            let body = json!({ "message": message, "channel": channel });
            match post_json(client, &url, &body, ACTION_TIMEOUT_MS).await {
                Ok(data) => action_ok(&norm, "Chat gesendet", Some(data)),
                Err(e) => action_err(&norm, e, "Chat-Versand fehlgeschlagen"),
            }
        }
        "chat_summarize" => {
            let url = format!("{base_url}/api/chat/summarize");
            match post_json(client, &url, &json!({}), ACTION_TIMEOUT_MS).await {
                Ok(data) => action_ok(&norm, "Chat zusammengefasst", Some(data)),
                Err(e) => action_err(&norm, e, "Zusammenfassung fehlgeschlagen"),
            }
        }
        "overlay_toggle" => {
            let url = format!("{base_url}/api/pulse-suite/overlay-toggle");
            match post_json(client, &url, &json!({}), ACTION_TIMEOUT_MS).await {
                Ok(data) => action_ok(&norm, "Overlay umgeschaltet", Some(data)),
                Err(e) => action_err(&norm, e, "Overlay-Fehler"),
            }
        }
        "vcam_start" => {
            let url = format!("{base_url}/api/virtual-cam/start");
            match post_json(client, &url, &json!({}), ACTION_TIMEOUT_MS).await {
                Ok(data) => action_ok(&norm, "Virtual-Cam gestartet", Some(data)),
                Err(e) => action_err(&norm, e, "Virtual-Cam Start fehlgeschlagen"),
            }
        }
        "vcam_stop" => {
            let url = format!("{base_url}/api/virtual-cam/stop");
            match post_json(client, &url, &json!({}), ACTION_TIMEOUT_MS).await {
                Ok(data) => action_ok(&norm, "Virtual-Cam gestoppt", Some(data)),
                Err(e) => action_err(&norm, e, "Virtual-Cam Stop fehlgeschlagen"),
            }
        }
        "popup_test" => {
            let url = format!("{base_url}/api/popup/test");
            let body = if let Some(text) = payload_text(payload, &["text", "value", "message"]) {
                json!({ "text": text })
            } else if payload.is_object() {
                payload.clone()
            } else {
                json!({})
            };
            match post_json(client, &url, &body, ACTION_TIMEOUT_MS).await {
                Ok(data) => action_ok(&norm, "Popup getestet", Some(data)),
                Err(e) => action_err(&norm, e, "Popup-Test fehlgeschlagen"),
            }
        }
        _ => action_err(
            &norm,
            format!("Unbekannte StreamPulse-Aktion: {norm}"),
            "Unbekannte Aktion",
        ),
    }
}

pub async fn get_automations() -> Value {
    let client = http_client();
    let Some((_port, base_url, _status)) = find_live_base_url(client).await else {
        return json!({
            "ok": false,
            "error": "StreamPulse läuft nicht."
        });
    };
    let url = format!("{base_url}/api/deskpulse/automations");
    match fetch_json(client, &url, ACTION_TIMEOUT_MS).await {
        Some(data) => {
            if let Some(obj) = data.as_object() {
                if obj.contains_key("ok") {
                    return data;
                }
            }
            json!({
                "ok": true,
                "automations": data
            })
        }
        None => json!({
            "ok": false,
            "error": "Automationen konnten nicht geladen werden."
        }),
    }
}

pub async fn set_automations(payload: &Value) -> Value {
    let client = http_client();
    let Some((_port, base_url, _status)) = find_live_base_url(client).await else {
        return json!({
            "ok": false,
            "error": "StreamPulse läuft nicht."
        });
    };
    let url = format!("{base_url}/api/deskpulse/automations");
    let body = if payload.is_object() {
        payload.clone()
    } else {
        json!({})
    };
    match post_json(client, &url, &body, ACTION_TIMEOUT_MS).await {
        Ok(data) => data,
        Err(e) => json!({
            "ok": false,
            "error": e
        }),
    }
}

pub async fn send_chat_promo(custom_text: Option<&str>) -> Value {
    let client = http_client();
    let Some((_port, base_url, _status)) = find_live_base_url(client).await else {
        return json!({
            "ok": false,
            "error": "StreamPulse läuft nicht."
        });
    };
    let url = format!("{base_url}/api/pulse-suite/chat-promo");
    let body = match custom_text.map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => json!({ "text": text }),
        None => json!({}),
    };
    match post_json(client, &url, &body, ACTION_TIMEOUT_MS).await {
        Ok(data) => data,
        Err(e) => json!({
            "ok": false,
            "error": e
        }),
    }
}

pub async fn build_ai_context_summary() -> String {
    let status = get_status().await;
    if status.get("installed").and_then(Value::as_bool) != Some(true) {
        return String::new();
    }
    if status.get("running").and_then(Value::as_bool) != Some(true) {
        return "StreamPulse Studio ist installiert (aktuell geschlossen — kann mit streampulse_launch gestartet werden).".to_string();
    }

    let version = str_field(&status, &["version"]).unwrap_or_else(|| "?".to_string());
    let auth_user = str_field(&status, &["authUsername"]);
    let channel = str_field(&status, &["channel"]);
    let twitch_connected = status
        .get("twitchConnected")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let twitch_part = match (auth_user, channel) {
        (Some(u), Some(c)) => format!("@{u} in #{c}"),
        (Some(u), None) => format!("@{u}"),
        (None, Some(c)) => format!("#{c}"),
        (None, None) => {
            if twitch_connected {
                "verbunden".to_string()
            } else {
                "getrennt".to_string()
            }
        }
    };

    let obs_connected = status
        .get("obsConnected")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let obs_scene = str_field(&status, &["obsScene"]);
    let obs_streaming = status
        .get("obsStreaming")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let obs_recording = status
        .get("obsRecording")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let obs_part = if obs_connected {
        let mut flags = Vec::new();
        if let Some(scene) = obs_scene {
            flags.push(scene);
        } else {
            flags.push("verbunden".to_string());
        }
        if obs_streaming {
            flags.push("LIVE".to_string());
        }
        if obs_recording {
            flags.push("REC".to_string());
        }
        flags.join(" · ")
    } else {
        "getrennt".to_string()
    };

    let overlay_part = if status
        .get("overlayOpen")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        "an"
    } else {
        "aus"
    };

    let hype = status
        .get("hypeScore")
        .and_then(Value::as_f64)
        .map(|h| format!("{}%", h.round() as i64))
        .unwrap_or_else(|| "0%".to_string());

    let top_sounds = status
        .get("topSounds")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|s| str_field(s, &["id", "name"]))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();

    let mut details = vec![
        format!("Twitch: {twitch_part}"),
        format!("OBS: {obs_part}"),
        format!("Overlay: {overlay_part}"),
        format!("Hype: {hype}"),
    ];
    if !top_sounds.is_empty() {
        details.push(format!("Top-Sounds: {top_sounds}"));
    }

    format!(
        "StreamPulse Studio v{version} LÄUFT ({})",
        details.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_action_handles_case_whitespace_and_hyphens() {
        assert_eq!(normalize_action("  OBS-Scene  "), "obs_scene");
        assert_eq!(normalize_action("tts-stop"), "tts_stop");
        assert_eq!(normalize_action("overlay-Toggle"), "overlay_toggle");
        assert_eq!(normalize_action("sound_play"), "sound_play");
    }

    #[test]
    fn match_sound_id_prefers_exact_then_trigger_then_fuzzy() {
        let sounds = vec![
            json!({ "id": "airhorn", "name": "Airhorn Classic", "triggers": ["horn", "tröte"] }),
            json!({ "id": "bruh", "name": "Bruh Moment", "triggers": ["bro"] }),
            json!({ "id": "airhorn_remix", "name": "Airhorn Remix", "triggers": [] }),
        ];

        assert_eq!(
            match_sound_id("airhorn", &sounds),
            Some(("airhorn".into(), "Airhorn Classic".into()))
        );
        assert_eq!(
            match_sound_id("Bruh Moment", &sounds),
            Some(("bruh".into(), "Bruh Moment".into()))
        );
        assert_eq!(
            match_sound_id("tröte", &sounds),
            Some(("airhorn".into(), "Airhorn Classic".into()))
        );
        assert_eq!(
            match_sound_id("spiel mal bruh sound", &sounds),
            Some(("bruh".into(), "Bruh Moment".into()))
        );
        assert_eq!(
            match_sound_id("remix", &sounds),
            Some(("airhorn_remix".into(), "Airhorn Remix".into()))
        );
        assert_eq!(match_sound_id("unbekanntxyz", &sounds), None);
        assert_eq!(match_sound_id("   ", &sounds), None);
    }

    #[test]
    fn is_streampulse_status_validates_expected_fields() {
        assert!(is_streampulse_status(&json!({ "version": "2.4.0" })));
        assert!(is_streampulse_status(&json!({ "connected": true })));
        assert!(is_streampulse_status(&json!({ "status": "ok" })));
        assert!(!is_streampulse_status(&json!({ "error": "not found" })));
        assert!(!is_streampulse_status(&json!("ok")));
    }

    #[test]
    fn extract_top_sounds_caps_at_eight() {
        let arr: Vec<Value> = (0..12)
            .map(|i| json!({ "id": format!("s{i}"), "name": format!("Sound {i}"), "icon": "🔊" }))
            .collect();
        let val = json!({ "sounds": arr });
        let top = extract_top_sounds(Some(&val));
        assert_eq!(top.len(), 8);
        assert_eq!(top[0]["id"], "s0");
        assert_eq!(top[7]["name"], "Sound 7");
        assert_eq!(top[0]["icon"], "🔊");
    }

    #[test]
    fn parse_registry_exe_candidate_returns_none_for_missing_path() {
        assert_eq!(parse_registry_exe_candidate("", "StreamPulse Studio.exe"), None);
        assert_eq!(
            parse_registry_exe_candidate(
                "\"C:\\nonexistent_dir_12345\\StreamPulse Studio.exe\",0",
                "StreamPulse Studio.exe"
            ),
            None
        );
    }

    #[test]
    fn parse_health_score_formats_ratio_and_numeric_values() {
        assert_eq!(
            parse_health_score(&json!({ "score": 5, "total": 6 }), &Value::Null),
            (json!("5/6"), Some(6))
        );
        assert_eq!(
            parse_health_score(&json!({ "score": 6.0, "total": 6.0 }), &Value::Null),
            (json!("6/6"), Some(6))
        );
        assert_eq!(
            parse_health_score(&json!({ "score": "4/6" }), &Value::Null),
            (json!("4/6"), Some(6))
        );
        assert_eq!(
            parse_health_score(&json!({ "score": 87 }), &Value::Null),
            (json!(87), None)
        );
        assert_eq!(
            parse_health_score(&json!({ "score": 92.5 }), &Value::Null),
            (json!(92.5), None)
        );
        assert_eq!(
            parse_health_score(&Value::Null, &json!({ "healthScore": "3/5" })),
            (json!("3/5"), Some(5))
        );
        assert_eq!(
            parse_health_score(&Value::Null, &Value::Null),
            (Value::Null, None)
        );
    }
}
