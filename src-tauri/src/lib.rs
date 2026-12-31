pub mod ai_tts;
pub mod audio;
pub mod phone_sync;
pub mod portals_rules;
pub mod store;
pub mod telemetry;
pub mod updater;
pub mod voicemeeter;
pub mod wallpapers;
pub mod win32_shell;
pub mod win_anim;
pub mod win_styler;

use chrono::Timelike;
use notify::{RecursiveMode, Watcher};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Position, Size, State, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use crate::ai_tts::{AiContext, AiSettings, AiStats, ChatTurn, DesktopItemInput, FenceInput};
use crate::phone_sync::{
    ConnectedDevice, FsListOpts, FsResolveResult, PhoneNotification, PhoneSyncCallbacks,
    PhoneSyncConfig, PhoneSyncServer, PhoneSyncStatus, ReceivedFileInfo, ScreenPreviewOpts,
    TaskListOpts,
};
use crate::portals_rules::{FenceRule, RuleFence, RuleItemInput};
use crate::store::AppStore;
use crate::telemetry::TelemetryEngine;
use crate::wallpapers::{BrowseOnlineOptions, WallpaperDownloadTarget};

type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

const APP_VERSION: &str = "3.2.1";

pub struct AppState {
    pub store: Arc<AppStore>,
    pub telemetry: Arc<TelemetryEngine>,
    pub phone_sync: Arc<PhoneSyncServer>,
    pub audio_fft: Mutex<Option<audio::WasapiAudioLoop>>,
    pub appbar_guard: Mutex<Option<win32_shell::AppBarGuard>>,
    pub ai_call_active: AtomicBool,
    pub wallpaper_paused: AtomicBool,
    pub fullscreen_active: AtomicBool,
    pub window_picker_hovered: AtomicBool,
    pub snap_target_hwnd: AtomicIsize,
    pub last_external_fg_hwnd: AtomicIsize,
    pub quitting: AtomicBool,
    pub clipboard_history: Mutex<Vec<Value>>,
    pub desktop_sort_undo: Mutex<Option<Value>>,
    pub weather_cache: Mutex<HashMap<String, (Instant, Value)>>,
    pub app_handle: Mutex<Option<AppHandle>>,
    pub hidden_paths: Mutex<HashSet<String>>,
    pub active_sleep_timer: Mutex<Option<u64>>,
    pub popup_last_shown: Mutex<HashMap<String, Instant>>,
    pub dock_repin_gen: AtomicU64,
    pub april_wake_gen: AtomicU64,
}

impl AppState {
    fn emit_all(&self, event: &str, payload: Value) {
        if let Some(app) = self.app_handle.lock().clone() {
            let _ = app.emit(event, payload);
        }
    }

    fn broadcast_state(&self) {
        let enriched = self.store.get_enriched_state();
        self.emit_all("state:changed", enriched);
    }

    fn get_ai_settings(&self, override_val: Option<&Value>) -> AiSettings {
        let state = self.store.get_state();
        let s = &state["settings"];
        let pick = |k: &str| -> Option<String> {
            override_val
                .and_then(|o| o.get(k))
                .and_then(Value::as_str)
                .filter(|v| !v.trim().is_empty())
                .or_else(|| s.get(k).and_then(Value::as_str))
                .map(|v| v.to_string())
        };
        let rate = override_val
            .and_then(|o| o.get("aiTtsRate"))
            .and_then(Value::as_f64)
            .or_else(|| s.get("aiTtsRate").and_then(Value::as_f64));
        AiSettings {
            ai_api_key: pick("aiApiKey"),
            ai_provider: pick("aiProvider"),
            ai_model: pick("aiModel"),
            ai_endpoint: pick("aiEndpoint"),
            ai_base_url: pick("aiBaseUrl"),
            ai_tts_voice: pick("aiTtsVoice"),
            ai_tts_rate: rate,
        }
    }

    fn build_ai_context(&self, extra: Option<&Value>) -> AiContext {
        let state = self.store.get_state();
        let settings = &state["settings"];
        let fences = state["fences"].as_array().cloned().unwrap_or_default();
        let widgets = state["widgets"].as_array().cloned().unwrap_or_default();
        let fence_titles: Vec<String> = fences
            .iter()
            .filter_map(|f| f.get("title").and_then(Value::as_str).map(str::to_string))
            .collect();
        let enabled_widgets = widgets
            .iter()
            .filter(|w| w.get("enabled").and_then(Value::as_bool).unwrap_or(false))
            .count();

        let stats_val = self.telemetry.get_system_stats();
        let ai_stats = AiStats {
            cpu_percent: stats_val.get("cpuPercent").and_then(Value::as_f64),
            mem_percent: stats_val.get("memPercent").and_then(Value::as_f64),
        };

        let mut screen_b64 = extra
            .and_then(|e| e.get("screenImageBase64"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let wants_screen = extra
            .and_then(|e| e.get("includeScreen"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if wants_screen && screen_b64.is_none() {
            if let Some(bytes) = win32_shell::capture_monitor_jpeg(None, 1024, 65) {
                use base64::Engine as _;
                screen_b64 = Some(base64::engine::general_purpose::STANDARD.encode(&bytes));
            }
        }

        let persisted_history = self.store.get_ai_chat_turns(40);
        let history: Vec<ChatTurn> = if !persisted_history.is_empty() {
            persisted_history
        } else {
            extra
                .and_then(|e| e.get("history"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|t| serde_json::from_value::<ChatTurn>(t.clone()).ok())
                        .collect()
                })
                .unwrap_or_default()
        };

        AiContext {
            theme_id: settings
                .get("themeId")
                .and_then(Value::as_str)
                .map(str::to_string),
            fence_count: Some(fences.len()),
            widget_count: Some(enabled_widgets),
            fence_titles,
            un_fenced_count: None,
            gaming_mode: Some(
                self.fullscreen_active.load(Ordering::Relaxed)
                    || settings
                        .get("gamingMode")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
            ),
            stats: Some(ai_stats),
            screen_image_base64: screen_b64,
            history,
            memories: self.store.get_ai_memory_facts(),
        }
    }

    fn persist_ai_exchange(
        &self,
        user_text: &str,
        assistant_text: &str,
        actions: Vec<Value>,
        memories_saved: &[String],
        source: &str,
    ) {
        let user_trimmed = user_text.trim();
        let ans_trimmed = assistant_text.trim();
        if !user_trimmed.is_empty() {
            self.store
                .append_ai_history("user", user_trimmed, Vec::new(), Vec::new(), source);
        }
        let mut any_mem_saved = false;
        for fact in memories_saved {
            let trimmed = fact.trim();
            if !trimmed.is_empty() && self.store.add_ai_memory(trimmed, "auto").is_some() {
                any_mem_saved = true;
            }
        }
        let has_actions = !actions.is_empty();
        if !ans_trimmed.is_empty() || has_actions || !memories_saved.is_empty() {
            self.store.append_ai_history(
                "assistant",
                ans_trimmed,
                actions,
                memories_saved.to_vec(),
                source,
            );
        }
        if !user_trimmed.is_empty()
            || !ans_trimmed.is_empty()
            || has_actions
            || !memories_saved.is_empty()
        {
            self.emit_all(
                "ai:history-updated",
                json!({ "history": self.store.get_ai_history() }),
            );
        }
        if any_mem_saved || !memories_saved.is_empty() {
            self.emit_all(
                "ai:memories-updated",
                json!({ "memories": self.store.get_ai_memories() }),
            );
        }
    }
}

fn collect_ai_actions(
    action: &Option<ai_tts::AiAction>,
    actions: &[ai_tts::AiAction],
) -> Vec<Value> {
    if !actions.is_empty() {
        actions
            .iter()
            .filter_map(|a| serde_json::to_value(a).ok())
            .collect()
    } else if let Some(a) = action {
        serde_json::to_value(a).ok().into_iter().collect()
    } else {
        Vec::new()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn get_hwnd(win: &WebviewWindow) -> Option<isize> {
    #[cfg(windows)]
    {
        win.hwnd().ok().map(|h| h.0 as isize)
    }
    #[cfg(not(windows))]
    {
        let _ = win;
        None
    }
}

fn find_apk_path(app: Option<&AppHandle>) -> Option<String> {
    if let Some(handle) = app {
        if let Ok(res_dir) = handle.path().resource_dir() {
            let p = res_dir.join("build").join("DeskPulse-Mobile.apk");
            if p.exists() {
                return Some(p.to_string_lossy().into_owned());
            }
            let p2 = res_dir.join("DeskPulse-Mobile.apk");
            if p2.exists() {
                return Some(p2.to_string_lossy().into_owned());
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for rel in [
                "build/DeskPulse-Mobile.apk",
                "../build/DeskPulse-Mobile.apk",
                "../../build/DeskPulse-Mobile.apk",
                "../../../build/DeskPulse-Mobile.apk",
                "DeskPulse-Mobile.apk",
            ] {
                let cand = dir.join(rel);
                if cand.exists() {
                    return Some(cand.to_string_lossy().into_owned());
                }
            }
        }
    }
    None
}

fn build_phone_sync_config(store: &AppStore, app: Option<&AppHandle>) -> PhoneSyncConfig {
    let state = store.get_state();
    let s = &state["settings"];
    let port = s
        .get("phoneSyncPort")
        .and_then(Value::as_u64)
        .map(|p| p as u16)
        .filter(|&p| p >= 1024 && p != phone_sync::DISCOVERY_PORT);
    let pair_token = s
        .get("phoneSyncToken")
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty())
        .map(str::to_string);
    let drop_folder = s
        .get("phoneSyncDropFolder")
        .and_then(Value::as_str)
        .filter(|d| !d.trim().is_empty())
        .map(str::to_string);
    let audio_st = audio::get_audio_state();

    PhoneSyncConfig {
        port,
        pair_token,
        pc_name: std::env::var("COMPUTERNAME").ok(),
        drop_folder,
        preferred_ip: None,
        apk_path: find_apk_path(app),
        auto_pair_lan: Some(true),
        clipboard_sync: s.get("phoneSyncClipboard").and_then(Value::as_bool),
        file_drop: s.get("phoneSyncFileDrop").and_then(Value::as_bool),
        remote_control: s.get("phoneSyncRemoteControl").and_then(Value::as_bool),
        notifications: s.get("phoneSyncNotifications").and_then(Value::as_bool),
        features: None,
        volume: Some(audio_st.volume.min(100) as u8),
        allow_port_fallback: Some(true),
    }
}

// ============================================================================
// PhoneSync Callbacks Bridge (Zero PowerShell, Pure Native Rust)
// ============================================================================

struct DeskPulsePhoneCallbacks {
    state: Arc<std::sync::OnceLock<Arc<AppState>>>,
}

impl DeskPulsePhoneCallbacks {
    fn get(&self) -> Option<Arc<AppState>> {
        self.state.get().cloned()
    }
}

impl PhoneSyncCallbacks for DeskPulsePhoneCallbacks {
    fn on_clipboard_from_phone(&self, text: String) {
        if let Ok(mut cb) = arboard::Clipboard::new() {
            let _ = cb.set_text(text.clone());
        }
        if let Some(st) = self.get() {
            push_clipboard_entry(&st, &text);
        }
    }

    fn on_file_from_phone(&self, info: ReceivedFileInfo) {
        if let Some(st) = self.get() {
            st.emit_all(
                "phone-sync:status-changed",
                serde_json::to_value(st.phone_sync.get_status()).unwrap_or_default(),
            );
            let _ = info;
        }
    }

    fn on_media_action(&self, action: String) {
        audio::send_media_key(&action);
    }

    fn on_volume_change(&self, volume: u8) {
        audio::set_master_volume(volume as u32);
    }

    fn on_quick_action(&self, action: String) {
        win32_shell::run_system_action(&action);
    }

    fn on_get_telemetry(&self) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            let Some(s) = st else {
                return json!({ "ok": false });
            };
            let state_now = s.store.get_state();
            let settings = state_now["settings"].clone();
            tokio::task::spawn_blocking(move || {
                let pro = s.telemetry.get_pro_telemetry();
                let audio_st = audio::get_audio_state();
                let media = win32_shell::get_active_media_info();
                let gpu_pct = pro["gpu"]["load"].as_f64();
                let gpu_temp = pro["gpu"]["tempC"].as_f64();
                let down_mbps = pro["net"]["downBps"].as_f64().unwrap_or(0.0) * 8.0 / 1_000_000.0;
                let up_mbps = pro["net"]["upBps"].as_f64().unwrap_or(0.0) * 8.0 / 1_000_000.0;
                json!({
                    "ok": true,
                    "telemetry": {
                        "cpuPercent": pro["cpuPercent"],
                        "gpuPercent": gpu_pct,
                        "gpuTemp": gpu_temp,
                        "memPercent": pro["memPercent"],
                        "memUsedGb": pro["memory"]["usedGb"],
                        "memTotalGb": pro["memory"]["totalGb"],
                        "netDownMbps": (down_mbps * 10.0).round() / 10.0,
                        "netUpMbps": (up_mbps * 10.0).round() / 10.0
                    },
                    "media": media,
                    "audio": {
                        "volume": audio_st.volume,
                        "muted": audio_st.muted
                    },
                    "states": {
                        "fences": settings["fencesVisible"].as_bool().unwrap_or(true),
                        "fencesVisible": settings["fencesVisible"].as_bool().unwrap_or(true),
                        "gamingMode": settings["gamingMode"].as_bool().unwrap_or(false),
                        "liveWallpaper": settings["liveWallpaperEnabled"].as_bool().unwrap_or(false),
                        "liveWallpaperEnabled": settings["liveWallpaperEnabled"].as_bool().unwrap_or(false),
                        "audioReactive": settings["audioVisualizerEnabled"].as_bool().unwrap_or(false),
                        "audioVisualizerEnabled": settings["audioVisualizerEnabled"].as_bool().unwrap_or(false),
                        "dock": settings["dockEnabled"].as_bool().unwrap_or(true),
                        "cleanDesktop": !settings["deskPulseActive"].as_bool().unwrap_or(true),
                        "sleepTimerEndsAt": *s.active_sleep_timer.lock()
                    }
                })
            })
            .await
            .unwrap_or_else(|_| json!({ "ok": false }))
        })
    }

    fn on_get_audio_mixer(&self) -> BoxFuture<Value> {
        Box::pin(async move {
            tokio::task::spawn_blocking(audio::get_audio_mixer_state)
                .await
                .unwrap_or_else(|_| json!({}))
        })
    }

    fn on_set_audio_device(&self, device_id: String) -> BoxFuture<Value> {
        Box::pin(async move {
            let ok = tokio::task::spawn_blocking(move || audio::set_default_audio_device(&device_id))
                .await
                .unwrap_or(false);
            json!({ "ok": ok })
        })
    }

    fn on_set_app_volume(&self, pid: u32, volume: f64) -> BoxFuture<Value> {
        Box::pin(async move {
            let ok = tokio::task::spawn_blocking(move || {
                audio::set_app_volume(pid, volume.round().clamp(0.0, 100.0) as u32)
            })
            .await
            .unwrap_or(false);
            json!({ "ok": ok })
        })
    }

    fn on_set_app_mute(&self, pid: u32, muted: bool) -> BoxFuture<Value> {
        Box::pin(async move {
            let ok = tokio::task::spawn_blocking(move || audio::set_app_mute(pid, muted))
                .await
                .unwrap_or(false);
            json!({ "ok": ok })
        })
    }

    fn on_get_apps_and_windows(&self) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            let pinned = st
                .as_ref()
                .map(|s| s.store.get_state()["dockItems"].clone())
                .unwrap_or_else(|| json!([]));
            let running = tokio::task::spawn_blocking(win32_shell::get_running_apps)
                .await
                .unwrap_or_default();
            json!({ "pinned": pinned, "running": running })
        })
    }

    fn on_launch_app(&self, path: String) -> BoxFuture<Value> {
        Box::pin(async move {
            let ok = tokio::task::spawn_blocking(move || win32_shell::open_path_shell(&path))
                .await
                .unwrap_or(false);
            json!({ "ok": ok })
        })
    }

    fn on_focus_window(&self, hwnd: i64) -> BoxFuture<Value> {
        Box::pin(async move {
            let ok = tokio::task::spawn_blocking(move || win32_shell::focus_window(hwnd as isize))
                .await
                .unwrap_or(false);
            json!({ "ok": ok })
        })
    }

    fn on_close_window(&self, hwnd: i64) -> BoxFuture<Value> {
        Box::pin(async move {
            let ok = tokio::task::spawn_blocking(move || win32_shell::close_window(hwnd as isize))
                .await
                .unwrap_or(false);
            json!({ "ok": ok })
        })
    }

    fn on_mouse_input(&self, payload: Value) {
        let action = payload
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("move")
            .to_string();
        let dx = payload.get("dx").and_then(Value::as_f64).unwrap_or(0.0).round() as i32;
        let dy = payload.get("dy").and_then(Value::as_f64).unwrap_or(0.0).round() as i32;
        let delta = payload.get("delta").and_then(Value::as_i64).unwrap_or(0) as i32;
        let button = payload
            .get("button")
            .and_then(Value::as_str)
            .map(str::to_string);
        let x_norm = payload
            .get("xNorm")
            .or_else(|| payload.get("xRatio"))
            .and_then(Value::as_f64);
        let y_norm = payload
            .get("yNorm")
            .or_else(|| payload.get("yRatio"))
            .and_then(Value::as_f64);
        let display_id = payload
            .get("displayId")
            .and_then(Value::as_str)
            .map(str::to_string);
        let monitor_idx = payload
            .get("monitor")
            .and_then(Value::as_u64)
            .map(|n| n as usize);
        std::thread::spawn(move || {
            let (abs_x, abs_y) = if let (Some(xn), Some(yn)) = (x_norm, y_norm) {
                let mons = win32_shell::get_monitors();
                let m = display_id
                    .as_deref()
                    .and_then(|did| mons.iter().find(|mon| mon.id == did))
                    .or_else(|| monitor_idx.and_then(|idx| mons.get(idx)))
                    .or_else(|| mons.iter().find(|mon| mon.is_primary))
                    .or_else(|| mons.first());
                if let Some(mon) = m {
                    (
                        mon.x + (xn.clamp(0.0, 1.0) * mon.width as f64).round() as i32,
                        mon.y + (yn.clamp(0.0, 1.0) * mon.height as f64).round() as i32,
                    )
                } else {
                    (0, 0)
                }
            } else {
                (0, 0)
            };
            audio::handle_remote_mouse(
                &action,
                dx,
                dy,
                button.as_deref(),
                delta,
                abs_x,
                abs_y,
            );
        });
    }

    fn on_keyboard_input(&self, payload: Value) {
        let text = payload
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string);
        let key_combo = payload
            .get("key")
            .or_else(|| payload.get("combo"))
            .and_then(Value::as_str)
            .map(str::to_string);
        std::thread::spawn(move || {
            audio::handle_remote_keyboard(text.as_deref(), key_combo.as_deref());
        });
    }

    fn on_get_monitors(&self) -> BoxFuture<Value> {
        Box::pin(async move {
            let mons = tokio::task::spawn_blocking(win32_shell::get_monitors)
                .await
                .unwrap_or_default();
            json!({ "ok": true, "monitors": mons })
        })
    }

    fn on_screen_preview(&self, opts: ScreenPreviewOpts) -> BoxFuture<Option<Vec<u8>>> {
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                win32_shell::capture_monitor_jpeg(
                    opts.display_id.as_deref(),
                    opts.width.unwrap_or(960).clamp(320, 1920),
                    opts.quality.unwrap_or(55).clamp(25, 92),
                )
            })
            .await
            .ok()
            .flatten()
        })
    }

    fn on_fs_roots(&self) -> BoxFuture<Value> {
        Box::pin(async move {
            let mut roots = Vec::new();
            for folder in win32_shell::get_quick_user_folders() {
                if let (Some(name), Some(path)) = (
                    folder.get("name").and_then(Value::as_str),
                    folder.get("path").and_then(Value::as_str),
                ) {
                    roots.push(json!({ "name": name, "path": path, "kind": "folder" }));
                }
            }
            for letter in b'C'..=b'Z' {
                let p = format!("{}:\\", letter as char);
                if Path::new(&p).exists() {
                    roots.push(json!({
                        "name": format!("Laufwerk ({}:)", letter as char),
                        "path": p,
                        "kind": "drive"
                    }));
                }
            }
            json!({ "ok": true, "roots": roots })
        })
    }

    fn on_fs_list(&self, dir_path: String, opts: FsListOpts) -> BoxFuture<Value> {
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let p = PathBuf::from(&dir_path);
                if !p.exists() || !p.is_dir() {
                    return json!({ "ok": false, "error": "Ordner existiert nicht.", "entries": [] });
                }
                let limit = 300usize;
                let q = opts.q.trim().to_lowercase();
                let mut entries = Vec::new();
                if let Ok(rd) = std::fs::read_dir(&p) {
                    for ent in rd.flatten() {
                        let name = ent.file_name().to_string_lossy().into_owned();
                        if !q.is_empty() && !name.to_lowercase().contains(&q) {
                            continue;
                        }
                        let meta = ent.metadata().ok();
                        let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
                        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                        let mtime = meta
                            .as_ref()
                            .and_then(|m| m.modified().ok())
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0);
                        entries.push(json!({
                            "name": name,
                            "path": ent.path().to_string_lossy(),
                            "isDirectory": is_dir,
                            "size": size,
                            "mtimeMs": mtime
                        }));
                    }
                }
                entries.sort_by(|a, b| {
                    let ad = a["isDirectory"].as_bool().unwrap_or(false);
                    let bd = b["isDirectory"].as_bool().unwrap_or(false);
                    bd.cmp(&ad).then_with(|| {
                        a["name"]
                            .as_str()
                            .unwrap_or("")
                            .to_lowercase()
                            .cmp(&b["name"].as_str().unwrap_or("").to_lowercase())
                    })
                });
                let total = entries.len();
                entries.truncate(limit);
                let parent = p.parent().map(|pp| pp.to_string_lossy().into_owned());
                json!({
                    "ok": true,
                    "path": p.to_string_lossy(),
                    "parent": parent,
                    "total": total,
                    "entries": entries
                })
            })
            .await
            .unwrap_or_else(|_| json!({ "ok": false, "entries": [] }))
        })
    }

    fn on_fs_resolve_file(&self, req_path: String) -> BoxFuture<FsResolveResult> {
        Box::pin(async move {
            let p = PathBuf::from(&req_path);
            if !p.exists() || !p.is_file() {
                return FsResolveResult::Error {
                    status_code: 404,
                    error: "Datei nicht gefunden.".into(),
                };
            }
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file")
                .to_string();
            FsResolveResult::Found {
                path: p,
                name: Some(name),
                mime_type: None,
            }
        })
    }

    fn on_fs_open_on_pc(&self, path: String, reveal: bool) -> BoxFuture<Value> {
        Box::pin(async move {
            let ok = tokio::task::spawn_blocking(move || {
                if reveal {
                    win32_shell::reveal_in_explorer(&path)
                } else {
                    win32_shell::open_path_shell(&path)
                }
            })
            .await
            .unwrap_or(false);
            json!({ "ok": ok })
        })
    }

    fn on_get_tasks(&self, opts: TaskListOpts) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            if let Some(s) = st {
                tokio::task::spawn_blocking(move || {
                    s.telemetry.get_tasks(&opts.sort, opts.limit, &opts.q)
                })
                .await
                .unwrap_or_else(|_| json!({ "tasks": [] }))
            } else {
                json!({ "tasks": [] })
            }
        })
    }

    fn on_kill_task(&self, pid: u32, force: bool) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            if let Some(s) = st {
                tokio::task::spawn_blocking(move || s.telemetry.kill_task(pid, force))
                    .await
                    .unwrap_or_else(|_| json!({ "ok": false }))
            } else {
                json!({ "ok": false })
            }
        })
    }

    fn on_focus_task(&self, pid: u32, hwnd: i64) -> BoxFuture<Value> {
        Box::pin(async move {
            let ok = tokio::task::spawn_blocking(move || {
                if hwnd != 0 {
                    win32_shell::focus_window(hwnd as isize)
                } else {
                    win32_shell::focus_pid(pid)
                }
            })
            .await
            .unwrap_or(false);
            json!({ "ok": ok })
        })
    }

    fn on_open_url(&self, url: String) -> BoxFuture<Value> {
        Box::pin(async move {
            let ok = tokio::task::spawn_blocking(move || win32_shell::open_external_url(&url))
                .await
                .unwrap_or(false);
            json!({ "ok": ok })
        })
    }

    fn on_deskpulse_toggle(&self, key: String) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            let Some(s) = st else {
                return json!({ "ok": false });
            };
            let current = s.store.get_state();
            let settings = &current["settings"];
            let patch = match key.as_str() {
                "fences" | "fencesVisible" => {
                    let cur = settings["fencesVisible"].as_bool().unwrap_or(true);
                    json!({ "fencesVisible": !cur })
                }
                "gaming" | "gamingMode" => {
                    let cur = settings["gamingMode"].as_bool().unwrap_or(false);
                    json!({ "gamingMode": !cur })
                }
                "liveWallpaper" | "liveWallpaperEnabled" => {
                    let cur = settings["liveWallpaperEnabled"].as_bool().unwrap_or(false);
                    json!({ "liveWallpaperEnabled": !cur })
                }
                "audioReactive" | "liveWallpaperAudioReactive" | "audioVisualizerEnabled" => {
                    let cur = settings["audioVisualizerEnabled"].as_bool().unwrap_or(false);
                    json!({ "audioVisualizerEnabled": !cur })
                }
                "dock" | "dockEnabled" => {
                    let cur = settings["dockEnabled"].as_bool().unwrap_or(true);
                    json!({ "dockEnabled": !cur })
                }
                "cleanDesktop" | "deskPulseActive" | "deskpulseActive" => {
                    let cur = settings["deskPulseActive"].as_bool().unwrap_or(true);
                    json!({ "deskPulseActive": !cur })
                }
                "shelf" => {
                    if let Some(app) = s.app_handle.lock().clone() {
                        let (x, y) = popup_dock_coords(&s, 360.0, 440.0, "right");
                        open_or_toggle_popup(&app, "shelf", "shelf.html", 360.0, 440.0, Some(x), Some(y), true, false);
                    }
                    return json!({ "ok": true });
                }
                "snap" => {
                    if let Some(app) = s.app_handle.lock().clone() {
                        open_snap_overlay(&app, &s);
                    }
                    return json!({ "ok": true });
                }
                _ => return json!({ "ok": false, "error": "Unbekannter Toggle" }),
            };
            let deactivated = patch.get("deskPulseActive").and_then(Value::as_bool) == Some(false);
            s.store.update_settings(patch);
            if let Some(app) = s.app_handle.lock().clone() {
                sync_all_windows(&app, &s);
            }
            if deactivated {
                restore_native_desktop_on_deactivate(&s);
            }
            s.broadcast_state();
            json!({ "ok": true })
        })
    }

    fn on_power_action(&self, action: String) -> BoxFuture<()> {
        Box::pin(async move {
            let _ = tokio::task::spawn_blocking(move || win32_shell::run_system_action(&action))
                .await;
        })
    }

    fn on_sleep_timer(&self, minutes: u32) -> Value {
        if let Some(st) = self.get() {
            if minutes == 0 {
                *st.active_sleep_timer.lock() = None;
                let _ = win32_shell::run_system_action("cancel-shutdown");
                return json!({ "ok": true, "minutes": 0, "cancelled": true });
            }
            let target = now_ms() + (minutes as u64) * 60_000;
            *st.active_sleep_timer.lock() = Some(target);
            let secs = minutes * 60;
            std::thread::spawn(move || {
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    let _ = std::process::Command::new("shutdown")
                        .args(["/s", "/t", &secs.to_string()])
                        .creation_flags(0x0800_0000)
                        .spawn();
                }
            });
            return json!({ "ok": true, "minutes": minutes, "targetMs": target });
        }
        json!({ "ok": false })
    }

    fn on_get_themes_and_wallpapers(&self) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            let state = st
                .as_ref()
                .map(|s| s.store.get_state())
                .unwrap_or_else(|| json!({}));
            let catalog = wallpapers::get_wallpaper_catalog(Some(&store::user_data_dir()));
            json!({
                "ok": true,
                "activeTheme": state["settings"]["themeId"],
                "activeWallpaper": state["settings"]["liveWallpaperId"],
                "themes": store::themes_json(),
                "wallpapers": catalog
            })
        })
    }

    fn on_apply_theme_or_wallpaper(&self, payload: Value) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            let Some(s) = st else {
                return json!({ "ok": false });
            };
            if let Some(theme_id) = payload.get("themeId").and_then(Value::as_str) {
                s.store.apply_theme(theme_id);
            }
            if let Some(wp_id) = payload.get("wallpaperId").and_then(Value::as_str) {
                s.store.update_settings(json!({
                    "liveWallpaperEnabled": true,
                    "liveWallpaperId": wp_id
                }));
            }
            if let Some(app) = s.app_handle.lock().clone() {
                sync_all_windows(&app, &s);
            }
            s.broadcast_state();
            json!({ "ok": true })
        })
    }

    fn on_ai_ask(&self, prompt: String, include_screen: bool) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            let Some(s) = st else {
                return json!({ "ok": false, "answer": "Nicht bereit." });
            };
            let settings = s.get_ai_settings(None);
            let extra = json!({ "includeScreen": include_screen });
            let ctx = s.build_ai_context(Some(&extra));
            let resp = ai_tts::ask_assistant(&prompt, &ctx, &settings).await;
            let actions_vals = collect_ai_actions(&resp.action, &resp.actions);
            s.persist_ai_exchange(
                &prompt,
                &resp.answer,
                actions_vals,
                &resp.memories_saved,
                "mobile",
            );
            serde_json::to_value(resp).unwrap_or_else(|_| json!({ "ok": false }))
        })
    }

    fn on_get_ai_history(&self) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            match st {
                Some(s) => Value::Array(s.store.get_ai_history()),
                None => json!([]),
            }
        })
    }

    fn on_get_ai_memories(&self) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            match st {
                Some(s) => Value::Array(s.store.get_ai_memories()),
                None => json!([]),
            }
        })
    }

    fn on_add_ai_memory(&self, fact: String) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            let Some(s) = st else {
                return json!({ "ok": false });
            };
            let added = s.store.add_ai_memory(fact.trim(), "mobile");
            let memories = s.store.get_ai_memories();
            if added.is_some() {
                s.emit_all("ai:memories-updated", json!({ "memories": memories }));
            }
            json!({
                "ok": added.is_some(),
                "memory": added,
                "memories": memories
            })
        })
    }

    fn on_list_backups(&self) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            match st {
                Some(s) => Value::Array(s.store.list_backups()),
                None => json!([]),
            }
        })
    }

    fn on_restore_backup(&self, id: String) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            let Some(s) = st else {
                return json!({ "ok": false });
            };
            let res = s.store.restore_backup(&id);
            sync_desktop_hidden_items(&s);
            if let Some(app) = s.app_handle.lock().clone() {
                sync_all_windows(&app, &s);
            }
            sync_win_anim_config(&s);
            s.broadcast_state();
            if res.is_ok() {
                let store_arc = Arc::clone(&s.store);
                let bid = id.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(280));
                    let _ = ensure_backup_icon_positions(&store_arc, &bid);
                });
            }
            match res {
                Ok(_) => json!({ "ok": true, "id": id }),
                Err(e) => json!({ "ok": false, "error": e }),
            }
        })
    }

    fn on_get_launcher_apps(&self) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            let Some(s) = st else {
                return json!([]);
            };
            let state = s.store.get_state();
            let mut apps: Vec<Value> = Vec::new();
            let mut seen = std::collections::HashSet::<String>::new();
            let mut push_item = |item: &Value, category: &str| {
                if apps.len() >= 48 {
                    return;
                }
                let path = item["path"]
                    .as_str()
                    .or_else(|| item["target"].as_str())
                    .unwrap_or("")
                    .trim();
                if path.is_empty() {
                    return;
                }
                let key = path.to_lowercase();
                if !seen.insert(key) {
                    return;
                }
                let name = item["name"]
                    .as_str()
                    .or_else(|| item["title"].as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let icon = item["icon"].as_str().unwrap_or("").to_string();
                apps.push(json!({
                    "name": if name.is_empty() {
                        std::path::Path::new(path)
                            .file_stem()
                            .and_then(|v| v.to_str())
                            .unwrap_or(path)
                            .to_string()
                    } else {
                        name
                    },
                    "path": path,
                    "icon": icon,
                    "category": category
                }));
            };
            if let Some(pins) = state["dockPins"].as_array() {
                for pin in pins {
                    push_item(pin, "Taskleiste");
                }
            }
            if let Some(fences) = state["fences"].as_array() {
                for fence in fences {
                    let cat = fence["title"].as_str().unwrap_or("Kachel");
                    if let Some(items) = fence["items"].as_array() {
                        for item in items {
                            push_item(item, cat);
                        }
                    }
                }
            }
            Value::Array(apps)
        })
    }

    fn on_run_macro(&self, macro_id: String) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            let id = macro_id.trim().to_lowercase();
            let ok = match id.as_str() {
                "clip-save" => tokio::task::spawn_blocking(|| {
                    audio::handle_remote_keyboard(None, Some("alt+f10"))
                })
                .await
                .unwrap_or(false),
                "discord-mute" => tokio::task::spawn_blocking(|| {
                    audio::handle_remote_keyboard(None, Some("ctrl+shift+m"))
                })
                .await
                .unwrap_or(false),
                "screenshot" => {
                    tokio::task::spawn_blocking(|| win32_shell::run_system_action("screenshot"))
                        .await
                        .unwrap_or(false)
                }
                "monitor-off" => {
                    tokio::task::spawn_blocking(|| win32_shell::run_system_action("monitor-off"))
                        .await
                        .unwrap_or(false)
                }
                "explorer" => {
                    tokio::task::spawn_blocking(|| win32_shell::run_system_action("explorer"))
                        .await
                        .unwrap_or(false)
                }
                "task-manager" => {
                    tokio::task::spawn_blocking(|| win32_shell::run_system_action("task-manager"))
                        .await
                        .unwrap_or(false)
                }
                "clean-desktop" => {
                    if let Some(s) = st {
                        let cur = s.store.get_state()["settings"]["fencesVisible"]
                            .as_bool()
                            .unwrap_or(true);
                        s.store.update_settings(json!({ "fencesVisible": !cur }));
                        if let Some(app) = s.app_handle.lock().clone() {
                            sync_all_windows(&app, &s);
                        }
                        s.broadcast_state();
                        true
                    } else {
                        false
                    }
                }
                "lock" => tokio::task::spawn_blocking(|| win32_shell::run_system_action("lock"))
                    .await
                    .unwrap_or(false),
                other => {
                    let other_s = other.to_string();
                    tokio::task::spawn_blocking(move || {
                        win32_shell::run_system_action(&other_s)
                            || audio::handle_remote_keyboard(None, Some(&other_s))
                    })
                    .await
                    .unwrap_or(false)
                }
            };
            json!({ "ok": ok, "macro": macro_id })
        })
    }

    fn on_set_brightness(&self, level: i32) -> BoxFuture<Value> {
        Box::pin(async move {
            let clamped = level.clamp(0, 100);
            let supported =
                tokio::task::spawn_blocking(move || win32_shell::set_monitor_brightness(clamped))
                    .await
                    .unwrap_or(false);
            json!({ "ok": true, "supported": supported, "level": clamped })
        })
    }

    fn on_voicemeeter_set(&self, payload: Value) -> BoxFuture<Value> {
        Box::pin(async move {
            let kind = payload["kind"].as_str().unwrap_or("bus").to_string();
            let index = payload["index"].as_u64().unwrap_or(0) as u32;
            let param = payload["param"].as_str().unwrap_or("volumePct").to_string();
            let value = if let Some(b) = payload["value"].as_bool() {
                if b { 1.0 } else { 0.0 }
            } else {
                payload["value"].as_f64().unwrap_or(0.0) as f32
            };
            match tokio::task::spawn_blocking(move || {
                voicemeeter::set_parameter(&kind, index, &param, value)
            })
            .await
            {
                Ok(Ok(val)) => val,
                Ok(Err(err)) => json!({ "ok": false, "error": err }),
                Err(e) => json!({ "ok": false, "error": e.to_string() }),
            }
        })
    }

    fn on_audio_set_routing(&self, payload: Value) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            let Some(s) = st else {
                return json!({ "ok": false });
            };
            let mut patch = serde_json::Map::new();
            if let Some(m) = payload["mode"].as_str() {
                let norm = match m.trim().to_lowercase().as_str() {
                    "windows" | "voicemeeter" | "auto" => m.trim().to_lowercase(),
                    _ => "auto".to_string(),
                };
                patch.insert("audioControlMode".to_string(), json!(norm));
            }
            if let Some(b) = payload["vmBus"].as_i64() {
                patch.insert("audioVoicemeeterBus".to_string(), json!(b.clamp(-1, 7)));
            } else if let Some(bs) = payload["vmBus"].as_str() {
                let mapped = match bs.trim().to_uppercase().as_str() {
                    "ALL" | "-1" => -1,
                    "A1" => 0,
                    "A2" => 1,
                    "A3" => 2,
                    "A4" => 3,
                    "A5" => 4,
                    "B1" => 5,
                    "B2" => 6,
                    "B3" => 7,
                    other => other.parse::<i64>().unwrap_or(0).clamp(-1, 7),
                };
                patch.insert("audioVoicemeeterBus".to_string(), json!(mapped));
            }
            if let Some(d) = payload["masterDeviceId"].as_str() {
                patch.insert("audioMasterDeviceId".to_string(), json!(d.trim()));
            }
            if !patch.is_empty() {
                s.store.update_settings(Value::Object(patch));
            }
            sync_audio_routing_config(&s);
            s.broadcast_state();
            let mixer = tokio::task::spawn_blocking(audio::get_audio_mixer_state)
                .await
                .unwrap_or_else(|_| json!({}));
            json!({
                "ok": true,
                "activeBackend": mixer["activeBackend"],
                "audioControlMode": mixer["audioControlMode"],
                "audioVoicemeeterBus": mixer["audioVoicemeeterBus"],
                "audioMasterDeviceId": mixer["audioMasterDeviceId"]
            })
        })
    }

    fn on_get_design_tokens(&self) -> BoxFuture<Value> {
        let st = self.get();
        Box::pin(async move {
            let Some(s) = st else {
                return json!({ "ok": true, "accentColor": "#38bdf8", "themeId": "glass-dark", "surfaceStyle": "glass", "mode": "dark" });
            };
            let state = s.store.get_state();
            let settings = &state["settings"];
            let theme_id = settings["themeId"].as_str().unwrap_or("glass-dark");
            let theme = &state["themes"][theme_id];
            let accent = settings["accentColor"]
                .as_str()
                .or_else(|| theme["accentColor"].as_str())
                .unwrap_or("#38bdf8");
            let surface_style = settings["surfaceStyle"].as_str().unwrap_or("glass");
            let mode = theme["mode"].as_str().unwrap_or("dark");
            json!({
                "ok": true,
                "accentColor": accent,
                "themeId": theme_id,
                "surfaceStyle": surface_style,
                "mode": mode,
                "glowIntensity": settings["glowIntensity"].as_u64().unwrap_or(50),
                "borderWidth": settings["borderWidth"].as_u64().unwrap_or(1)
            })
        })
    }

    fn on_notify_from_phone(&self, _payload: PhoneNotification) {
        if let Some(st) = self.get() {
            st.emit_all(
                "phone-sync:status-changed",
                serde_json::to_value(st.phone_sync.get_status()).unwrap_or_default(),
            );
        }
    }

    fn on_device_status(&self, _device: ConnectedDevice) {
        if let Some(st) = self.get() {
            st.emit_all(
                "phone-sync:status-changed",
                serde_json::to_value(st.phone_sync.get_status()).unwrap_or_default(),
            );
        }
    }

    fn on_status_change(&self, status: PhoneSyncStatus) {
        if let Some(st) = self.get() {
            st.emit_all(
                "phone-sync:status-changed",
                serde_json::to_value(status).unwrap_or_default(),
            );
        }
    }
}

// ============================================================================
// Clipboard Helper
// ============================================================================

fn push_clipboard_entry(state: &AppState, text: &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let mut hist = state.clipboard_history.lock();
    if let Some(first) = hist.first() {
        if first.get("text").and_then(Value::as_str) == Some(text) {
            return;
        }
    }
    let id = format!("cb-{}", now_ms());
    let pinned_existing = hist
        .iter()
        .find(|e| e.get("text").and_then(Value::as_str) == Some(text))
        .and_then(|e| e.get("pinned").and_then(Value::as_bool))
        .unwrap_or(false);
    hist.retain(|e| e.get("text").and_then(Value::as_str) != Some(text));
    hist.insert(
        0,
        json!({
            "id": id,
            "text": text,
            "pinned": pinned_existing,
            "ts": now_ms(),
            "timestamp": now_ms()
        }),
    );
    if hist.len() > 60 {
        let mut kept: Vec<Value> = Vec::with_capacity(60);
        for item in hist.iter() {
            if item["pinned"].as_bool().unwrap_or(false) || kept.len() < 60 {
                kept.push(item.clone());
            }
        }
        *hist = kept;
    }
    let snapshot = Value::Array(hist.clone());
    drop(hist);
    state.emit_all("clipboard:changed", snapshot);
}

// ============================================================================
// Multi-Window Native Win32 Orchestrator (Dock, Fences, Widgets, Zero-Gap Wallpapers)
// ============================================================================

fn sync_desktop_hidden_items(state: &AppState) {
    let st = state.store.get_state();
    let active = st["settings"]["deskPulseActive"].as_bool().unwrap_or(true);
    let visible = st["settings"]["fencesVisible"].as_bool().unwrap_or(true);
    let gaming = st["settings"]["gamingMode"].as_bool().unwrap_or(false);
    // Keep fenced desktop items hidden even during Clean Mode (`visible == false`) so Clean NEVER dumps icons in a row!
    let hide_desktop = active && !gaming;
    // In Clean Mode (`active && !visible`), hide Explorer's Desktop ListView completely so desktop is 100% clean!
    win32_shell::set_desktop_icons_visible(!active || visible || gaming);

    let mut desired_hidden = HashSet::new();
    if hide_desktop {
        if let Some(fences) = st["fences"].as_array() {
            for f in fences {
                let is_portal = f
                    .get("portalPath")
                    .and_then(Value::as_str)
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false);
                if is_portal {
                    continue;
                }
                if let Some(items) = f["items"].as_array() {
                    for it in items {
                        if let Some(p) = it.get("path").and_then(Value::as_str) {
                            if !p.trim().is_empty() {
                                desired_hidden.insert(p.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    let mut prev = state.hidden_paths.lock();
    // Unhide items no longer in any fence (or when fences hidden)
    let to_unhide: Vec<String> = prev
        .iter()
        .filter(|p| !desired_hidden.contains(*p))
        .cloned()
        .collect();
    let to_hide: Vec<String> = desired_hidden
        .iter()
        .filter(|p| !prev.contains(*p))
        .cloned()
        .collect();
    *prev = desired_hidden;
    drop(prev);

    if !to_unhide.is_empty() || !to_hide.is_empty() {
        std::thread::spawn(move || {
            for p in to_unhide {
                win32_shell::set_path_hidden(&p, false);
            }
            for p in to_hide {
                win32_shell::set_path_hidden(&p, true);
            }
        });
    }
}

fn sync_dock_window(app: &AppHandle, state: &AppState) {
    let st = state.store.get_state();
    let settings = &st["settings"];
    let active = settings["deskPulseActive"].as_bool().unwrap_or(true);
    let dock_enabled = settings["dockEnabled"].as_bool().unwrap_or(true);
    let replace_win = settings["replaceWindowsTaskbar"].as_bool().unwrap_or(true);
    let reserve_space = settings["reserveTaskbarSpace"].as_bool().unwrap_or(true);
    let hide_in_fs = settings["hideDockInFullscreen"].as_bool().unwrap_or(true);
    let is_fullscreen = state.fullscreen_active.load(Ordering::Relaxed);
    let pos_str = settings["dockPosition"].as_str().unwrap_or("bottom");
    let dock_h = settings["dockHeight"].as_i64().unwrap_or(52).clamp(40, 76) as i32;

    let repin_gen = state.dock_repin_gen.fetch_add(1, Ordering::SeqCst) + 1;
    if !active || !dock_enabled {
        if let Some(mut guard) = state.appbar_guard.lock().take() {
            guard.remove();
        }
        if let Some(win) = app.get_webview_window("dock") {
            let _ = win.hide();
        }
        win32_shell::set_win_taskbar_visible(true);
        return;
    }

    let monitors = win32_shell::get_monitors();
    let primary = monitors
        .iter()
        .find(|m| m.is_primary)
        .or_else(|| monitors.first())
        .cloned();

    let Some(mon) = primary else {
        return;
    };

    let win = if let Some(existing) = app.get_webview_window("dock") {
        existing
    } else {
        match WebviewWindowBuilder::new(app, "dock", WebviewUrl::App("dock.html".into()))
            .title("DeskPulse Taskleiste")
            .decorations(false)
            .transparent(true)
            .resizable(false)
            .skip_taskbar(true)
            .always_on_top(true)
            .shadow(false)
            .visible(false)
            .build()
        {
            Ok(w) => w,
            Err(_) => return,
        }
    };

    let reserve_px = ((dock_h as f64) * mon.scale_factor).round() as i32;
    let y = if pos_str == "top" {
        mon.y
    } else {
        mon.y + mon.height - reserve_px
    };

    if is_fullscreen && hide_in_fs {
        let _ = win.hide();
        return;
    }

    if let Some(hwnd) = get_hwnd(&win) {
        if replace_win {
            win32_shell::set_win_taskbar_visible(false);
        } else {
            win32_shell::set_win_taskbar_visible(true);
        }
        if replace_win && reserve_space {
            let mut guard_lock = state.appbar_guard.lock();
            if let Some(ref mut g) = *guard_lock {
                let _ = g.update(pos_str, reserve_px);
            } else if let Ok(g) = win32_shell::AppBarGuard::new(hwnd, pos_str, reserve_px) {
                *guard_lock = Some(g);
            }
        } else if let Some(mut g) = state.appbar_guard.lock().take() {
            g.remove();
        }
        let _ = win.show();
        win32_shell::set_window_bounds_physical(hwnd, mon.x, y, mon.width, reserve_px, true);

        // Guard against delayed Explorer ABN_POSCHANGED shifting the dock upward after toggling on/off
        let app_repin = app.clone();
        let (mx, my, mw, mh) = (mon.x, y, mon.width, reserve_px);
        std::thread::spawn(move || {
            for delay in [160u64, 420] {
                std::thread::sleep(Duration::from_millis(delay));
                if let Some(st_ref) = app_repin.try_state::<Arc<AppState>>() {
                    if st_ref.dock_repin_gen.load(Ordering::SeqCst) != repin_gen {
                        break;
                    }
                    let cur = st_ref.store.get_state();
                    let still_active = cur["settings"]["deskPulseActive"].as_bool().unwrap_or(true);
                    let still_dock = cur["settings"]["dockEnabled"].as_bool().unwrap_or(true);
                    let hide_fs = cur["settings"]["hideDockInFullscreen"].as_bool().unwrap_or(true);
                    let fs = st_ref.fullscreen_active.load(Ordering::Relaxed);
                    if !still_active || !still_dock || (fs && hide_fs) {
                        break;
                    }
                }
                if let Some(w) = app_repin.get_webview_window("dock") {
                    if let Some(h) = get_hwnd(&w) {
                        win32_shell::set_window_bounds_physical(h, mx, my, mw, mh, true);
                    }
                }
            }
        });
    } else {
        let _ = win.show();
    }
}

/// Finds the monitor closest to `(x + w/2, y + h/2)` and clamps `(x, y)` ONLY so the window
/// stays inside that monitor's physical bounds (never jumping across monitors).
fn clamp_to_virtual_monitors(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    monitors: &[win32_shell::MonitorInfo],
) -> (i32, i32) {
    if monitors.is_empty() {
        return (x, y);
    }
    let cx = x + w / 2;
    let cy = y + h / 2;
    let best = monitors
        .iter()
        .min_by_key(|m| {
            let right = m.x + m.width - 1;
            let bottom = m.y + m.height - 1;
            let px = cx.clamp(m.x, right.max(m.x));
            let py = cy.clamp(m.y, bottom.max(m.y));
            let dx = (cx - px) as i64;
            let dy = (cy - py) as i64;
            dx * dx + dy * dy
        })
        .unwrap_or(&monitors[0]);

    let max_x = (best.x + best.width - w).max(best.x);
    let max_y = (best.y + best.height - h).max(best.y);
    (x.clamp(best.x, max_x), y.clamp(best.y, max_y))
}

fn sync_fences_windows(app: &AppHandle, state: &AppState) {
    let st = state.store.get_state();
    let active = st["settings"]["deskPulseActive"].as_bool().unwrap_or(true);
    let visible = st["settings"]["fencesVisible"].as_bool().unwrap_or(true);
    let gaming = st["settings"]["gamingMode"].as_bool().unwrap_or(false);
    let fences = st["fences"].as_array().cloned().unwrap_or_default();
    let monitors = win32_shell::get_monitors();

    let mut expected_labels = HashSet::new();

    if active && visible && !gaming {
        for f in &fences {
            let Some(fid) = f.get("id").and_then(Value::as_str) else {
                continue;
            };
            let label = format!("fence-{fid}");
            expected_labels.insert(label.clone());

            let raw_x = f.get("x").and_then(Value::as_f64).unwrap_or(100.0).round() as i32;
            let raw_y = f.get("y").and_then(Value::as_f64).unwrap_or(100.0).round() as i32;
            let w_i32 = f
                .get("width")
                .and_then(Value::as_f64)
                .unwrap_or(320.0)
                .max(210.0)
                .round() as i32;
            let collapsed = f.get("collapsed").and_then(Value::as_bool).unwrap_or(false)
                || f.get("rollUp").and_then(Value::as_bool).unwrap_or(false);
            let h_i32 = if collapsed {
                48
            } else {
                f.get("height")
                    .and_then(Value::as_f64)
                    .unwrap_or(260.0)
                    .max(150.0)
                    .round() as i32
            };
            let (cx, cy) = clamp_to_virtual_monitors(raw_x, raw_y, w_i32, h_i32, &monitors);

            if let Some(win) = app.get_webview_window(&label) {
                let _ = win.show();
                if let Some(hwnd) = get_hwnd(&win) {
                    win32_shell::set_window_exact_bounds(hwnd, cx, cy, w_i32, h_i32, true);
                } else {
                    let _ = win.set_position(Position::Logical(LogicalPosition::new(
                        cx as f64, cy as f64,
                    )));
                    let _ = win.set_size(Size::Logical(LogicalSize::new(
                        w_i32 as f64,
                        h_i32 as f64,
                    )));
                }
            } else {
                let url = format!("fence.html?id={}", urlencoding_simple(fid));
                if let Ok(win) =
                    WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url.into()))
                        .title(f.get("title").and_then(Value::as_str).unwrap_or("Kachel"))
                        .position(cx as f64, cy as f64)
                        .inner_size(w_i32 as f64, h_i32 as f64)
                        .decorations(false)
                        .transparent(true)
                        .resizable(false)
                        .skip_taskbar(true)
                        .shadow(false)
                        .visible(true)
                        .build()
                {
                    if let Some(hwnd) = get_hwnd(&win) {
                        win32_shell::pin_fence_window(hwnd);
                        win32_shell::set_window_exact_bounds(hwnd, cx, cy, w_i32, h_i32, true);
                    }
                    let fid_owned = fid.to_string();
                    let label_owned = label.clone();
                    let app_c = app.clone();
                    let created_at = Instant::now();
                    win.on_window_event(move |ev| match ev {
                        WindowEvent::Moved(pos) => {
                            if created_at.elapsed() < Duration::from_secs(3)
                                || !win32_shell::is_left_mouse_down()
                            {
                                return;
                            }
                            if let Some(st_ref) = app_c.try_state::<Arc<AppState>>() {
                                let cur_state = st_ref.store.get_state();
                                if cur_state["settings"]["fencesLocked"].as_bool().unwrap_or(false) {
                                    return;
                                }
                                let is_locked = cur_state["fences"]
                                    .as_array()
                                    .and_then(|arr| arr.iter().find(|f| f["id"].as_str() == Some(fid_owned.as_str())))
                                    .and_then(|f| f["locked"].as_bool())
                                    .unwrap_or(false);
                                if is_locked {
                                    return;
                                }
                                let sf = app_c
                                    .get_webview_window(&label_owned)
                                    .and_then(|w| w.scale_factor().ok())
                                    .unwrap_or(1.0);
                                let lx = (pos.x as f64 / sf).round() as i64;
                                let ly = (pos.y as f64 / sf).round() as i64;
                                st_ref
                                    .store
                                    .update_fence(&fid_owned, json!({ "x": lx, "y": ly }));
                            }
                        }
                        WindowEvent::DragDrop(tauri::DragDropEvent::Enter { .. }) => {
                            let _ = app_c.emit_to(&label_owned, "fence:drag-hover", true);
                        }
                        WindowEvent::DragDrop(tauri::DragDropEvent::Leave) => {
                            let _ = app_c.emit_to(&label_owned, "fence:drag-hover", false);
                        }
                        WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) => {
                            let _ = app_c.emit_to(&label_owned, "fence:drag-hover", false);
                            if !paths.is_empty() {
                                if let Some(st_ref) = app_c.try_state::<Arc<AppState>>() {
                                    let is_portal = st_ref.store.get_state()["fences"]
                                        .as_array()
                                        .and_then(|arr| arr.iter().find(|f| f["id"].as_str() == Some(fid_owned.as_str())))
                                        .and_then(|f| f["portalPath"].as_str())
                                        .map(|s| !s.trim().is_empty())
                                        .unwrap_or(false);
                                    if !is_portal {
                                        let items: Vec<Value> = paths
                                            .iter()
                                            .map(|p| {
                                                let ps = p.to_string_lossy().into_owned();
                                                let name = p
                                                    .file_stem()
                                                    .or_else(|| p.file_name())
                                                    .and_then(|n| n.to_str())
                                                    .unwrap_or(&ps)
                                                    .to_string();
                                                json!({
                                                    "name": name,
                                                    "path": ps,
                                                    "originalPath": ps,
                                                    "isDirectory": p.is_dir()
                                                })
                                            })
                                            .collect();
                                        st_ref.store.add_item_to_fence(&fid_owned, Value::Array(items));
                                        sync_desktop_hidden_items(&st_ref);
                                        st_ref.broadcast_state();
                                    }
                                }
                            }
                        }
                        _ => {}
                    });
                }
            }
        }
    }

    // Close/hide removed or hidden fence windows
    for (label, win) in app.webview_windows() {
        if label.starts_with("fence-") && !expected_labels.contains(&label) {
            if !active || !visible || gaming {
                let _ = win.hide();
            } else {
                let _ = win.close();
            }
        }
    }

    sync_desktop_hidden_items(state);
}

fn sync_widgets_windows(app: &AppHandle, state: &AppState) {
    let st = state.store.get_state();
    let active = st["settings"]["deskPulseActive"].as_bool().unwrap_or(true);
    let visible = st["settings"]["fencesVisible"].as_bool().unwrap_or(true);
    let gaming = st["settings"]["gamingMode"].as_bool().unwrap_or(false);
    let widgets = st["widgets"].as_array().cloned().unwrap_or_default();
    let monitors = win32_shell::get_monitors();

    let mut expected_labels = HashSet::new();

    if active && visible && !gaming {
        for w in &widgets {
            let enabled = w.get("enabled").and_then(Value::as_bool).unwrap_or(false);
            let Some(wid) = w.get("id").and_then(Value::as_str) else {
                continue;
            };
            if !enabled {
                continue;
            }
            let label = format!("widget-{wid}");
            expected_labels.insert(label.clone());

            let raw_x = w.get("x").and_then(Value::as_f64).unwrap_or(80.0).round() as i32;
            let raw_y = w.get("y").and_then(Value::as_f64).unwrap_or(80.0).round() as i32;
            let w_i32 = w
                .get("width")
                .and_then(Value::as_f64)
                .unwrap_or(280.0)
                .max(160.0)
                .round() as i32;
            let h_i32 = w
                .get("height")
                .and_then(Value::as_f64)
                .unwrap_or(180.0)
                .max(90.0)
                .round() as i32;
            let (cx, cy) = clamp_to_virtual_monitors(raw_x, raw_y, w_i32, h_i32, &monitors);

            if let Some(win) = app.get_webview_window(&label) {
                let _ = win.show();
                if let Some(hwnd) = get_hwnd(&win) {
                    win32_shell::set_window_exact_bounds(hwnd, cx, cy, w_i32, h_i32, true);
                } else {
                    let _ = win.set_position(Position::Logical(LogicalPosition::new(
                        cx as f64, cy as f64,
                    )));
                    let _ = win.set_size(Size::Logical(LogicalSize::new(
                        w_i32 as f64,
                        h_i32 as f64,
                    )));
                }
            } else {
                let url = format!("widget.html?id={}", urlencoding_simple(wid));
                if let Ok(win) =
                    WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url.into()))
                        .title(wid)
                        .position(cx as f64, cy as f64)
                        .inner_size(w_i32 as f64, h_i32 as f64)
                        .decorations(false)
                        .transparent(true)
                        .resizable(false)
                        .skip_taskbar(true)
                        .shadow(false)
                        .visible(true)
                        .build()
                {
                    if let Some(hwnd) = get_hwnd(&win) {
                        win32_shell::pin_fence_window(hwnd);
                        win32_shell::set_window_exact_bounds(hwnd, cx, cy, w_i32, h_i32, true);
                    }
                    let wid_owned = wid.to_string();
                    let label_w = label.clone();
                    let app_c = app.clone();
                    let created_at = Instant::now();
                    win.on_window_event(move |ev| {
                        if let WindowEvent::Moved(pos) = ev {
                            if created_at.elapsed() < Duration::from_secs(3)
                                || !win32_shell::is_left_mouse_down()
                            {
                                return;
                            }
                            if let Some(st_ref) = app_c.try_state::<Arc<AppState>>() {
                                let cur_state = st_ref.store.get_state();
                                if cur_state["settings"]["fencesLocked"].as_bool().unwrap_or(false) {
                                    return;
                                }
                                let is_locked = cur_state["widgets"]
                                    .as_array()
                                    .and_then(|arr| arr.iter().find(|w| w["id"].as_str() == Some(wid_owned.as_str())))
                                    .and_then(|w| w["locked"].as_bool())
                                    .unwrap_or(false);
                                if is_locked {
                                    return;
                                }
                                let sf = app_c
                                    .get_webview_window(&label_w)
                                    .and_then(|w| w.scale_factor().ok())
                                    .unwrap_or(1.0);
                                let lx = (pos.x as f64 / sf).round() as i64;
                                let ly = (pos.y as f64 / sf).round() as i64;
                                st_ref
                                    .store
                                    .update_widget(&wid_owned, json!({ "x": lx, "y": ly }));
                            }
                        }
                    });
                }
            }
        }
    }

    for (label, win) in app.webview_windows() {
        if label.starts_with("widget-") && !expected_labels.contains(&label) {
            if !active || !visible || gaming {
                let _ = win.hide();
            } else {
                let _ = win.close();
            }
        }
    }
}

fn resolve_wallpaper_id_for_monitor(settings: &Value, mon_id: &str, mon_index: usize) -> String {
    if let Some(id) = settings
        .get("liveWallpaperMonitors")
        .and_then(Value::as_object)
        .and_then(|m| m.get(mon_id))
        .and_then(|c| c.get("wallpaperId"))
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
    {
        return id.to_string();
    }
    if let Some(raw) = settings
        .get("liveWallpaperPerIndexMap")
        .and_then(Value::as_str)
    {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) {
            if let Some(id) = map
                .get(&mon_index.to_string())
                .and_then(Value::as_str)
                .filter(|v| !v.trim().is_empty())
            {
                return id.to_string();
            }
        }
    }
    settings
        .get("liveWallpaperId")
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
        .unwrap_or("shader-aurora-borealis")
        .to_string()
}

fn is_monitor_wallpaper_enabled(settings: &Value, mon: &win32_shell::MonitorInfo) -> bool {
    if let Some(cfg) = settings
        .get("liveWallpaperMonitors")
        .and_then(Value::as_object)
        .and_then(|m| m.get(&mon.id))
    {
        if let Some(en) = cfg.get("enabled").and_then(Value::as_bool) {
            return en;
        }
    }
    true
}

fn build_wallpaper_payload(state: &AppState, mon_id: &str, mon_index: usize) -> Value {
    let st = state.store.get_state();
    let s = &st["settings"];
    let wp_id = resolve_wallpaper_id_for_monitor(s, mon_id, mon_index);
    let item = wallpapers::get_wallpaper_by_id(Some(&store::user_data_dir()), &wp_id)
        .or_else(|| wallpapers::get_wallpaper_by_id(Some(&store::user_data_dir()), "shader-aurora-borealis"));

    let (id, wp_type, shader_id, fallback_shader_id, file_path, video_url, image_url) =
        if let Some(it) = item {
            let fp = it.file_path.clone().unwrap_or_default();
            let v_url = if !fp.is_empty() {
                fp.clone()
            } else {
                it.video_url.clone().unwrap_or_default()
            };
            let i_url = if !fp.is_empty() {
                fp.clone()
            } else {
                it.image_url.clone().unwrap_or_default()
            };
            let fb = it
                .fallback_shader_id
                .clone()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "aurora-borealis".into());
            let sh = it
                .shader_id
                .clone()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| fb.clone());
            (it.id, it.kind, sh, fb, fp, v_url, i_url)
        } else {
            let bare = wp_id.strip_prefix("shader-").unwrap_or(&wp_id).to_string();
            (
                wp_id.clone(),
                "shader".to_string(),
                bare,
                "aurora-borealis".to_string(),
                String::new(),
                String::new(),
                String::new(),
            )
        };

    let theme_id = s["themeId"].as_str().unwrap_or("glass-dark");
    let themes = store::themes_json();
    let accent = s["accentColor"]
        .as_str()
        .filter(|a| !a.is_empty())
        .or_else(|| themes[theme_id]["accentColor"].as_str())
        .unwrap_or("#38bdf8");
    let dim_val = s["liveWallpaperDim"].as_f64().unwrap_or(0.08);
    let viz_enabled = s["audioVisualizerEnabled"]
        .as_bool()
        .or_else(|| s["liveWallpaperAudioReactive"].as_bool())
        .unwrap_or(false);

    json!({
        "id": id,
        "type": wp_type,
        "shaderId": shader_id,
        "fallbackShaderId": fallback_shader_id,
        "filePath": file_path,
        "videoUrl": video_url,
        "imageUrl": image_url,
        "monitorId": mon_id,
        "accentColor": accent,
        "dim": dim_val,
        "dimOpacity": dim_val,
        "visualizerEnabled": viz_enabled,
        "visualizerStyle": s["audioVisualizerStyle"].as_str().unwrap_or("bars"),
        "visualizerPosition": s["audioVisualizerPosition"].as_str().unwrap_or("bottom"),
        "visualizerHeight": s["audioVisualizerHeight"].as_f64().unwrap_or(220.0),
        "visualizerOpacity": s["audioVisualizerOpacity"].as_f64().unwrap_or(0.9),
        "visualizerSensitivity": s["audioVisualizerSensitivity"].as_f64().unwrap_or(1.35),
        "visualizerColorMode": s["audioVisualizerColorMode"].as_str().unwrap_or("accent"),
        "visualizerCustomColor": s["audioVisualizerCustomColor"].as_str().unwrap_or("#38bdf8"),
        "visualizerSmoothing": s["audioVisualizerSmoothing"].as_f64().unwrap_or(0.55),
        "visualizerBarCount": s["audioVisualizerBarCount"].as_u64().unwrap_or(64),
        "visualizerGlow": s["audioVisualizerGlow"].as_f64().unwrap_or(16.0),
        "visualizerMirror": s["audioVisualizerMirror"].as_bool().unwrap_or(false),
        "paused": state.wallpaper_paused.load(Ordering::Relaxed),
        "mediaState": win32_shell::get_active_media_info()
    })
}

fn sync_wallpaper_windows(app: &AppHandle, state: &AppState) {
    let st = state.store.get_state();
    let s = &st["settings"];
    let active = s["deskPulseActive"].as_bool().unwrap_or(true);
    let enabled = active && s["liveWallpaperEnabled"].as_bool().unwrap_or(false);
    let audio_reactive = enabled
        && (s["audioVisualizerEnabled"].as_bool().unwrap_or(false)
            || s["liveWallpaperAudioReactive"].as_bool().unwrap_or(false));

    // Sync Native Rust WASAPI Loopback 32-band FFT thread
    {
        let mut loop_guard = state.audio_fft.lock();
        if audio_reactive && loop_guard.is_none() {
            let app_c = app.clone();
            *loop_guard = Some(audio::WasapiAudioLoop::start(Arc::new(move |payload| {
                let _ = app_c.emit("wallpaper:audio-level", payload);
            })));
        } else if !audio_reactive && loop_guard.is_some() {
            *loop_guard = None; // Drop stops thread cleanly
        }
    }

    if !enabled {
        for (label, win) in app.webview_windows() {
            if label.starts_with("wallpaper-") {
                if let Some(hwnd) = get_hwnd(&win) {
                    win32_shell::unpin_wallpaper_window(hwnd);
                }
                let _ = win.close();
            }
        }
        return;
    }

    let monitors = win32_shell::get_monitors();
    let mut expected_labels = HashSet::new();

    for mon in &monitors {
        if !is_monitor_wallpaper_enabled(s, mon) {
            continue;
        }

        let label = format!("wallpaper-{}", mon.id);
        expected_labels.insert(label.clone());
        let payload = build_wallpaper_payload(state, &mon.id, mon.index);

        if let Some(win) = app.get_webview_window(&label) {
            let _ = app.emit_to(&label, "wallpaper:config", payload);
            if let Some(hwnd) = get_hwnd(&win) {
                let cx = mon.x + mon.width / 2;
                let cy = mon.y + mon.height / 2;
                let _ = win32_shell::pin_wallpaper_window(hwnd, cx, cy);
            }
        } else {
            let url = format!("wallpaper.html?monitor={}", urlencoding_simple(&mon.id));
            if let Ok(win) = WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url.into()))
                .title(format!("DeskPulse Live Wallpaper {}", mon.index + 1))
                .decorations(false)
                .transparent(false)
                .resizable(false)
                .skip_taskbar(true)
                .shadow(false)
                .visible(false)
                .build()
            {
                let _ = win.set_ignore_cursor_events(true);
                if let Some(hwnd) = get_hwnd(&win) {
                    // Place on exact physical monitor bounds before reparenting so WebView2 adopts target DPI
                    win32_shell::set_window_exact_bounds(
                        hwnd, mon.x, mon.y, mon.width, mon.height, false,
                    );
                    let cx = mon.x + mon.width / 2;
                    let cy = mon.y + mon.height / 2;
                    let _ = win32_shell::pin_wallpaper_window(hwnd, cx, cy);
                }
                let _ = win.show();
                let app_c = app.clone();
                let label_c = label.clone();
                let mon_id_c = mon.id.clone();
                let mon_idx_c = mon.index;
                std::thread::spawn(move || {
                    for delay in [250u64, 700, 1500] {
                        std::thread::sleep(Duration::from_millis(delay));
                        if let Some(st_ref) = app_c.try_state::<Arc<AppState>>() {
                            let fresh = build_wallpaper_payload(&st_ref, &mon_id_c, mon_idx_c);
                            let _ = app_c.emit_to(&label_c, "wallpaper:config", fresh);
                        }
                    }
                });
            }
        }
    }

    for (label, win) in app.webview_windows() {
        if label.starts_with("wallpaper-") && !expected_labels.contains(&label) {
            if let Some(hwnd) = get_hwnd(&win) {
                win32_shell::unpin_wallpaper_window(hwnd);
            }
            let _ = win.close();
        }
    }
}

fn sync_win_anim_config(state: &AppState) {
    let st = state.store.get_state();
    let s = &st["settings"];
    let active = s["deskPulseActive"].as_bool().unwrap_or(true);
    let gaming = s["gamingMode"].as_bool().unwrap_or(false);
    let anim_open = s["animWindowOpen"].as_bool().unwrap_or(true);
    let style = s["animationStyle"].as_str().unwrap_or("fluid");
    let speed = s["animationSpeed"].as_f64().unwrap_or(1.0);
    win_anim::update_config(active && !gaming && anim_open, style, speed);
}

fn sync_audio_routing_config(state: &AppState) {
    let st = state.store.get_state();
    let s = &st["settings"];
    let mode = s["audioControlMode"].as_str().unwrap_or("auto");
    let vm_bus = s["audioVoicemeeterBus"].as_i64().unwrap_or(0) as i32;
    let master_dev = s["audioMasterDeviceId"].as_str().unwrap_or("");
    audio::configure_audio_routing(mode, vm_bus, master_dev);
}

fn sync_win_style_config(state: &AppState) {
    let st = state.store.get_state();
    let s = &st["settings"];
    let active = s["deskPulseActive"].as_bool().unwrap_or(true);
    let enabled = active && s["winStyleEnabled"].as_bool().unwrap_or(false);
    let theme_id = s["themeId"].as_str().unwrap_or("glass-dark");
    let theme = &st["themes"][theme_id];
    let dark_mode = theme["mode"].as_str().unwrap_or("dark") != "light";
    let theme_header_rgb = theme["headerBg"].as_str().unwrap_or("30, 41, 59").to_string();
    let accent_hex = s["accentColor"]
        .as_str()
        .or_else(|| theme["accentColor"].as_str())
        .unwrap_or("#38bdf8")
        .to_string();
    win_styler::update_config(win_styler::WinStyleConfig {
        enabled,
        caption_mode: s["winStyleCaptionMode"].as_str().unwrap_or("theme").to_string(),
        caption_color: s["winStyleCaptionColor"].as_str().unwrap_or("#1e293b").to_string(),
        border_mode: s["winStyleBorderMode"].as_str().unwrap_or("accent").to_string(),
        border_color: s["winStyleBorderColor"].as_str().unwrap_or(&accent_hex).to_string(),
        corners: s["winStyleCorners"].as_str().unwrap_or("round").to_string(),
        backdrop: s["winStyleBackdrop"].as_str().unwrap_or("default").to_string(),
        dark_mode,
        theme_header_rgb,
        accent_hex,
    });
}

fn sync_autostart_registry(state: &AppState) {
    let st = state.store.get_state();
    let s = &st["settings"];
    let enabled = s["launchAtStartup"].as_bool().unwrap_or(false);
    let start_in_tray = s["startInTray"].as_bool().unwrap_or(true);
    if let Ok(exe) = std::env::current_exe() {
        let exe_str = exe.to_string_lossy().to_string();
        let _ = win32_shell::set_autostart_enabled(enabled, &exe_str, start_in_tray);
    }
}

fn ensure_backup_icon_positions(store: &store::AppStore, backup_id: &str) -> usize {
    let mut pos: Vec<(String, i32, i32)> = Vec::new();
    let id = backup_id.trim();
    if !id.is_empty() {
        if let Ok(bundle) = store.load_backup(id) {
            pos = extract_icon_positions(&bundle["iconPositions"]);
            let is_orig = id.to_lowercase().contains("original")
                || bundle["meta"]["isOriginal"].as_bool().unwrap_or(false)
                || bundle["meta"]["fenceCount"].as_u64() == Some(0);
            if pos.is_empty() && is_orig {
                pos = load_original_icon_positions(store);
            }
        }
    }
    // Always preserve the saved Recycle Bin ("Papierkorb") position from the original backup
    // if the loaded profile backup does not already specify one.
    let has_recycle = pos
        .iter()
        .any(|(n, _, _)| matches!(n.trim().to_lowercase().as_str(), "papierkorb" | "recycle bin"));
    if !has_recycle {
        let orig = load_original_icon_positions(store);
        for (n, x, y) in orig {
            if matches!(n.trim().to_lowercase().as_str(), "papierkorb" | "recycle bin") {
                pos.push((n, x, y));
                break;
            }
        }
    }
    if pos.is_empty() {
        return 0;
    }
    win32_shell::restore_desktop_icon_positions(&pos)
}

fn sync_all_windows(app: &AppHandle, state: &AppState) {
    sync_audio_routing_config(state);
    sync_win_style_config(state);
    sync_win_anim_config(state);
    sync_wallpaper_windows(app, state);
    sync_fences_windows(app, state);
    sync_widgets_windows(app, state);
    sync_dock_window(app, state);
    let st = state.store.get_state();
    let active = st["settings"]["deskPulseActive"].as_bool().unwrap_or(true);
    if !active {
        if let Some(win) = app.get_webview_window("april-wake") {
            if win.is_visible().unwrap_or(false) {
                hide_april_wake_window(app, state, true);
            }
        }
    }
}

fn hide_sibling_popups(app: &AppHandle, active_label: &str) {
    const EXCLUSIVE_POPUPS: &[&str] = &[
        "start-menu",
        "control-center",
        "tray-overflow",
        "spotlight",
    ];
    if !EXCLUSIVE_POPUPS.contains(&active_label) {
        return;
    }
    for &sibling in EXCLUSIVE_POPUPS {
        if sibling == active_label {
            continue;
        }
        if let Some(w) = app.get_webview_window(sibling) {
            if w.is_visible().unwrap_or(false) {
                let _ = app.emit_to(sibling, "panel:close", json!({}));
                let _ = w.hide();
            }
        }
    }
}

fn open_or_toggle_popup(
    app: &AppHandle,
    label: &str,
    url: &str,
    width: f64,
    height: f64,
    x: Option<f64>,
    y: Option<f64>,
    always_on_top: bool,
    force_close: bool,
) -> bool {
    if let Some(win) = app.get_webview_window(label) {
        let visible = win.is_visible().unwrap_or(false);
        if visible || force_close {
            let _ = app.emit_to(label, "panel:close", json!({}));
            let _ = win.hide();
            return false;
        }
        hide_sibling_popups(app, label);
        if let Some(st) = app.try_state::<Arc<AppState>>() {
            st.popup_last_shown
                .lock()
                .insert(label.to_string(), Instant::now());
        }
        if let (Some(px), Some(py)) = (x, y) {
            let _ = win.set_position(Position::Logical(LogicalPosition::new(px, py)));
        }
        let _ = win.set_size(Size::Logical(LogicalSize::new(width, height)));
        let _ = win.show();
        let _ = win.set_focus();
        let _ = app.emit_to(label, "panel:open", json!({}));
        let _ = app.emit_to(label, "panel:animate-in", json!({}));
        return true;
    }

    if force_close {
        return false;
    }

    hide_sibling_popups(app, label);
    if let Some(st) = app.try_state::<Arc<AppState>>() {
        st.popup_last_shown
            .lock()
            .insert(label.to_string(), Instant::now());
    }

    let mut builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.into()))
        .title(label)
        .inner_size(width, height)
        .decorations(false)
        .transparent(true)
        .resizable(false)
        .skip_taskbar(true)
        .always_on_top(always_on_top)
        .shadow(false)
        .visible(true);

    if let (Some(px), Some(py)) = (x, y) {
        builder = builder.position(px, py);
    } else {
        builder = builder.center();
    }

    if let Ok(win) = builder.build() {
        let _ = win.set_focus();
        if matches!(
            label,
            "start-menu" | "control-center" | "tray-overflow" | "spotlight"
        ) {
            let app_h = app.clone();
            let lbl_blur = label.to_string();
            win.on_window_event(move |ev| {
                if let WindowEvent::Focused(false) = ev {
                    let should_hide = app_h
                        .try_state::<Arc<AppState>>()
                        .map(|st| {
                            let guard = st.popup_last_shown.lock();
                            guard
                                .get(&lbl_blur)
                                .map(|t| t.elapsed().as_millis() > 220)
                                .unwrap_or(true)
                        })
                        .unwrap_or(true);
                    if should_hide {
                        if let Some(w) = app_h.get_webview_window(&lbl_blur) {
                            let _ = app_h.emit_to(&lbl_blur, "panel:close", json!({}));
                            let _ = w.hide();
                        }
                    }
                }
            });
        }
        let app_c = app.clone();
        let lbl = label.to_string();
        std::thread::spawn(move || {
            for delay in [120u64, 420] {
                std::thread::sleep(Duration::from_millis(delay));
                let _ = app_c.emit_to(&lbl, "panel:open", json!({}));
                let _ = app_c.emit_to(&lbl, "panel:animate-in", json!({}));
            }
        });
        true
    } else {
        false
    }
}

fn popup_dock_coords(state: &AppState, width: f64, height: f64, align: &str) -> (f64, f64) {
    let mons = win32_shell::get_monitors();
    let mon = mons
        .iter()
        .find(|m| m.is_primary)
        .or_else(|| mons.first())
        .cloned();
    let Some(m) = mon else {
        return (200.0, 200.0);
    };
    let sf = m.scale_factor.max(1.0);
    let mx = m.x as f64 / sf;
    let my = m.y as f64 / sf;
    let mw = m.width as f64 / sf;
    let mh = m.height as f64 / sf;
    let st = state.store.get_state();
    let dock_pos = st["settings"]["dockPosition"].as_str().unwrap_or("bottom");
    let dock_h = st["settings"]["dockHeight"].as_f64().unwrap_or(52.0);

    let x = match align {
        "left" => mx + 12.0,
        "right" => (mx + mw - width - 12.0).max(mx + 12.0),
        _ => mx + (mw - width) / 2.0,
    };
    let y = if dock_pos == "top" {
        my + dock_h + 10.0
    } else {
        (my + mh - dock_h - height - 10.0).max(my + 12.0)
    };
    (x.round(), y.round())
}

fn april_wake_coords(state: &AppState, width: f64, height: f64) -> (f64, f64) {
    let mons = win32_shell::get_monitors();
    let mon = mons
        .iter()
        .find(|m| m.is_primary)
        .or_else(|| mons.first())
        .cloned();
    let Some(m) = mon else {
        return (400.0, 600.0);
    };
    let sf = m.scale_factor.max(1.0);
    let mx = m.x as f64 / sf;
    let my = m.y as f64 / sf;
    let mw = m.width as f64 / sf;
    let mh = m.height as f64 / sf;
    let st = state.store.get_state();
    let dock_h = st["settings"]["dockHeight"].as_f64().unwrap_or(52.0);
    let x = mx + (mw - width) / 2.0;
    let y = (my + mh - dock_h - height - 20.0).max(my + 12.0);
    (x.round(), y.round())
}

fn schedule_april_wake_autohide(app: &AppHandle, gen: u64, auto_hide_ms: u64) {
    let app_h = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(auto_hide_ms));
        let still_latest = app_h
            .try_state::<Arc<AppState>>()
            .map(|st| st.april_wake_gen.load(Ordering::SeqCst) == gen)
            .unwrap_or(false);
        if !still_latest {
            return;
        }
        let _ = app_h.emit_to("april-wake", "april-wake:state", json!({ "visible": false, "mode": "idle" }));
        std::thread::sleep(Duration::from_millis(180));
        let still_latest_after = app_h
            .try_state::<Arc<AppState>>()
            .map(|st| st.april_wake_gen.load(Ordering::SeqCst) == gen)
            .unwrap_or(false);
        if still_latest_after {
            if let Some(win) = app_h.get_webview_window("april-wake") {
                let _ = win.hide();
            }
        }
    });
}

fn hide_april_wake_window(app: &AppHandle, state: &AppState, immediate: bool) {
    let gen = state.april_wake_gen.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = app.emit_to("april-wake", "april-wake:state", json!({ "visible": false, "mode": "idle" }));
    let _ = app.emit("april-wake:visibility", json!({ "open": false }));
    if immediate {
        if let Some(win) = app.get_webview_window("april-wake") {
            let _ = win.hide();
        }
        return;
    }
    let app_h = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(180));
        let still_latest = app_h
            .try_state::<Arc<AppState>>()
            .map(|st| st.april_wake_gen.load(Ordering::SeqCst) == gen)
            .unwrap_or(false);
        if still_latest {
            if let Some(win) = app_h.get_webview_window("april-wake") {
                let _ = win.hide();
            }
        }
    });
}

fn open_studio_window(app: &AppHandle, tab: Option<&str>) {
    if let Some(win) = app.get_webview_window("studio") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        if let Some(t) = tab {
            if !t.is_empty() {
                let _ = app.emit_to("studio", "studio:navigate", json!(t));
            }
        }
    }
}

fn extract_icon_positions(val: &Value) -> Vec<(String, i32, i32)> {
    let mut out = Vec::new();
    let arr = val
        .as_array()
        .or_else(|| val.get("icons").and_then(Value::as_array));
    if let Some(items) = arr {
        for it in items {
            if let (Some(name), Some(x), Some(y)) = (
                it.get("name").and_then(Value::as_str),
                it.get("x").and_then(Value::as_i64),
                it.get("y").and_then(Value::as_i64),
            ) {
                if !name.trim().is_empty() {
                    out.push((name.to_string(), x as i32, y as i32));
                }
            }
        }
    }
    out
}

fn load_original_icon_positions(store: &store::AppStore) -> Vec<(String, i32, i32)> {
    let st = store.get_state();
    let orig_id = st["settings"]["originalWindowsBackupId"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if !orig_id.is_empty() {
        if let Ok(bundle) = store.load_backup(&orig_id) {
            let pos = extract_icon_positions(&bundle["iconPositions"]);
            if !pos.is_empty() {
                return pos;
            }
        }
    }
    for meta in store.list_backups() {
        let is_orig = meta["isOriginal"].as_bool().unwrap_or(false)
            || meta["id"].as_str().unwrap_or("").to_lowercase().contains("original")
            || meta["fenceCount"].as_u64() == Some(0);
        if is_orig {
            if let Some(id) = meta["id"].as_str() {
                if let Ok(bundle) = store.load_backup(id) {
                    let pos = extract_icon_positions(&bundle["iconPositions"]);
                    if !pos.is_empty() {
                        return pos;
                    }
                }
            }
        }
    }
    let fallback = store.backups_dir().join("desktop-layout-backup.json");
    if let Ok(raw) = std::fs::read_to_string(&fallback) {
        let clean = raw.trim_start_matches('\u{feff}');
        if let Ok(val) = serde_json::from_str::<Value>(clean) {
            let pos = extract_icon_positions(&val);
            if !pos.is_empty() {
                return pos;
            }
        }
    }
    Vec::new()
}

fn unhide_all_fenced_desktop_items(state: &AppState) {
    let mut all_paths: HashSet<String> = state.hidden_paths.lock().drain().collect();
    let st = state.store.get_state();
    if let Some(fences) = st["fences"].as_array() {
        for f in fences {
            let is_portal = f
                .get("portalPath")
                .and_then(Value::as_str)
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
            if is_portal {
                continue;
            }
            if let Some(items) = f["items"].as_array() {
                for it in items {
                    if let Some(p) = it.get("path").and_then(Value::as_str) {
                        if !p.trim().is_empty() {
                            all_paths.insert(p.to_string());
                        }
                    }
                }
            }
        }
    }
    for p in all_paths {
        win32_shell::set_path_hidden(&p, false);
    }
}

fn restore_native_desktop_on_deactivate(state: &AppState) {
    win32_shell::set_desktop_icons_visible(true);
    unhide_all_fenced_desktop_items(state);
    let orig_pos = load_original_icon_positions(&state.store);
    if !orig_pos.is_empty() {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(280));
            let _ = win32_shell::restore_desktop_icon_positions(&orig_pos);
        });
    }
}

fn clean_shutdown(app: &AppHandle, state: &AppState) {
    state.quitting.store(true, Ordering::SeqCst);
    state.phone_sync.stop_sync();
    win_anim::shutdown_window_animator();
    win_styler::reset_all_windows();
    voicemeeter::shutdown();
    let _ = state.store.save();
    *state.audio_fft.lock() = None;
    if let Some(mut guard) = state.appbar_guard.lock().take() {
        guard.remove();
    }
    win32_shell::set_win_taskbar_visible(true);
    win32_shell::set_desktop_icons_visible(true);
    if let Some(win) = app.get_webview_window("april-wake") {
        let _ = win.hide();
    }
    for (label, win) in app.webview_windows() {
        if label.starts_with("wallpaper-") {
            if let Some(hwnd) = get_hwnd(&win) {
                win32_shell::unpin_wallpaper_window(hwnd);
            }
        }
    }
    unhide_all_fenced_desktop_items(state);
    let orig_positions = load_original_icon_positions(&state.store);
    if !orig_positions.is_empty() {
        std::thread::sleep(Duration::from_millis(220));
        let _ = win32_shell::restore_desktop_icon_positions(&orig_positions);
    }
    app.exit(0);
}

fn open_snap_overlay(app: &AppHandle, st: &AppState) -> bool {
    let cur_fg = win32_shell::get_foreground_hwnd();
    let self_pid = std::process::id();
    let fg = if cur_fg != 0 && win32_shell::get_window_pid(cur_fg) != self_pid {
        cur_fg
    } else {
        st.last_external_fg_hwnd.load(Ordering::Relaxed)
    };
    st.snap_target_hwnd.store(fg, Ordering::Relaxed);
    let target_title = win32_shell::get_window_title_by_hwnd(fg);

    let mons = win32_shell::get_monitors();
    let Some(m) = mons.iter().find(|m| m.is_primary).or_else(|| mons.first()) else {
        return false;
    };
    let sf = m.scale_factor.max(1.0);
    let work_x = (m.work_x as f64 / sf).round();
    let work_y = (m.work_y as f64 / sf).round();
    let work_w = (m.work_width as f64 / sf).round();
    let work_h = (m.work_height as f64 / sf).round();

    let open = open_or_toggle_popup(
        app,
        "snap-overlay",
        "snap-overlay.html",
        work_w,
        work_h,
        Some(work_x),
        Some(work_y),
        true,
        false,
    );
    if open {
        let s = st.store.get_state()["settings"].clone();
        let layout_id = s["snapZonesLayoutId"]
            .as_str()
            .or_else(|| s["snapLayoutId"].as_str())
            .unwrap_or("halves")
            .to_string();
        let gap = s["snapZonesGap"].as_i64().unwrap_or(8);
        let mon_label = if m.is_primary {
            format!("Monitor {} (Hauptmonitor)", m.index + 1)
        } else {
            format!("Monitor {}", m.index + 1)
        };
        let payload = json!({
            "hwnd": fg,
            "targetHwnd": fg,
            "title": if target_title.is_empty() { "Aktives Fenster" } else { &target_title },
            "layoutId": layout_id,
            "layouts": portals_rules::get_snap_layouts_map(),
            "workArea": { "x": work_x, "y": work_y, "width": work_w, "height": work_h },
            "gap": gap,
            "monitorLabel": mon_label,
            "monitor": m
        });
        let _ = app.emit_to("snap-overlay", "snap:overlay-data", payload.clone());
        let app_re = app.clone();
        std::thread::spawn(move || {
            for delay in [150u64, 420] {
                std::thread::sleep(Duration::from_millis(delay));
                let _ = app_re.emit_to("snap-overlay", "snap:overlay-data", payload.clone());
            }
        });
    }
    open
}

fn extract_dominant_screen_accent() -> Option<String> {
    let jpg = win32_shell::capture_monitor_jpeg(None, 160, 65)?;
    let img = image::load_from_memory(&jpg).ok()?.to_rgb8();
    let mut best_score = 0.0f64;
    let mut best_rgb = (56u8, 189u8, 248u8);
    let mut r_sum = 0.0f64;
    let mut g_sum = 0.0f64;
    let mut b_sum = 0.0f64;
    let mut weight_sum = 0.0f64;

    for px in img.pixels() {
        let r = px[0] as f64 / 255.0;
        let g = px[1] as f64 / 255.0;
        let b = px[2] as f64 / 255.0;
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let delta = max_c - min_c;
        let l = (max_c + min_c) * 0.5;
        let sat = if delta < 1e-4 {
            0.0
        } else {
            delta / (1.0 - (2.0 * l - 1.0).abs()).max(1e-4)
        };
        if sat > 0.25 && (0.22..=0.82).contains(&l) {
            let w = sat * sat * (1.0 - (l - 0.55).abs());
            r_sum += px[0] as f64 * w;
            g_sum += px[1] as f64 * w;
            b_sum += px[2] as f64 * w;
            weight_sum += w;
            if w > best_score {
                best_score = w;
                best_rgb = (px[0], px[1], px[2]);
            }
        }
    }

    let (r, g, b) = if weight_sum > 0.01 {
        (
            (r_sum / weight_sum).round().clamp(0.0, 255.0) as u8,
            (g_sum / weight_sum).round().clamp(0.0, 255.0) as u8,
            (b_sum / weight_sum).round().clamp(0.0, 255.0) as u8,
        )
    } else if best_score > 0.0 {
        best_rgb
    } else {
        return None;
    };
    Some(format!("#{r:02x}{g:02x}{b:02x}"))
}

fn urlencoding_simple(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

// ============================================================================
// Master IPC Dispatcher (`dp_invoke` & `dp_send` — 100% Parity with preload.js)
// ============================================================================

#[tauri::command]
async fn dp_invoke(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    channel: String,
    args: Vec<Value>,
) -> Result<Value, String> {
    let st = Arc::clone(&*state);
    let arg = |i: usize| -> Value { args.get(i).cloned().unwrap_or(Value::Null) };

    match channel.as_str() {
        // ---- Core State, Settings, Themes & Quick Setups ----
        "state:get" => Ok(st.store.get_enriched_state()),

        "settings:update" => {
            let patch = arg(0);
            let updated = st.store.update_settings(patch.clone());
            // Keep Phone-Sync config synced
            if patch.get("phoneSyncEnabled").is_some()
                || patch.get("phoneSyncPort").is_some()
                || patch.get("phoneSyncClipboard").is_some()
                || patch.get("phoneSyncFileDrop").is_some()
                || patch.get("phoneSyncRemoteControl").is_some()
                || patch.get("phoneSyncNotifications").is_some()
            {
                let cfg = build_phone_sync_config(&st.store, Some(&app));
                let enabled = updated["settings"]["phoneSyncEnabled"]
                    .as_bool()
                    .unwrap_or(true);
                if enabled {
                    let _ = st.phone_sync.start(Some(cfg)).await;
                } else {
                    st.phone_sync.update_config(cfg);
                    let _ = st.phone_sync.stop().await;
                }
            }
            if patch.get("launchAtStartup").is_some() || patch.get("startInTray").is_some() {
                sync_autostart_registry(&st);
            }
            if patch.get("liveWallpaperPauseFullscreen").is_some() {
                let pause_on_fs = updated["settings"]["liveWallpaperPauseFullscreen"]
                    .as_bool()
                    .unwrap_or(true);
                let should_pause = st.fullscreen_active.load(Ordering::Relaxed) && pause_on_fs;
                let prev = st.wallpaper_paused.swap(should_pause, Ordering::Relaxed);
                if prev != should_pause {
                    let _ = app.emit("wallpaper:pause", json!({ "paused": should_pause }));
                }
            }
            sync_all_windows(&app, &st);
            sync_win_anim_config(&st);
            if patch.get("deskPulseActive").and_then(Value::as_bool) == Some(false) {
                restore_native_desktop_on_deactivate(&st);
            }
            st.broadcast_state();
            if patch.get("animationStyle").is_some() || patch.get("animWindowOpen").is_some() {
                let app_c = app.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(90));
                    let _ = app_c.emit("panel:animate-in", json!({}));
                    // Replay animation on visible fences & widgets without waking hidden popups
                    for (lbl, w) in app_c.webview_windows() {
                        if (lbl.starts_with("fence-") || lbl.starts_with("widget-") || lbl == "studio")
                            && w.is_visible().unwrap_or(false)
                        {
                            let _ = app_c.emit_to(&lbl, "panel:open", json!({}));
                        }
                    }
                });
            }
            Ok(updated)
        }

        "theme:apply" => {
            let theme_id = arg(0).as_str().unwrap_or("glass-dark").to_string();
            let updated = st.store.apply_theme(&theme_id);
            sync_all_windows(&app, &st);
            sync_win_anim_config(&st);
            st.broadcast_state();
            Ok(updated)
        }

        "setup:apply" => {
            let setup_id = arg(0).as_str().unwrap_or("clean-workspace").to_string();
            let keep = arg(1).as_bool().unwrap_or(true);
            let updated = st.store.apply_quick_setup_with_options(&setup_id, keep);
            sync_all_windows(&app, &st);
            sync_win_anim_config(&st);
            st.broadcast_state();
            Ok(updated)
        }

        // ---- Fences CRUD, Drag-Out, Move & Auto-Prune ----
        "fence:create" => {
            let fence = st.store.create_fence(arg(0));
            sync_fences_windows(&app, &st);
            st.broadcast_state();
            Ok(fence)
        }

        "fence:create-at-cursor" => {
            let (cx, cy) = win32_shell::get_cursor_pos();
            let fence = st.store.create_fence(json!({
                "title": "Neue Kachel",
                "x": (cx - 140).max(20),
                "y": (cy - 30).max(20),
                "width": 320,
                "height": 260
            }));
            sync_fences_windows(&app, &st);
            st.broadcast_state();
            Ok(fence)
        }

        "fence:update" => {
            let fid = arg(0).as_str().unwrap_or("").to_string();
            let patch = arg(1);
            let updated = st.store.update_fence(&fid, patch);
            sync_fences_windows(&app, &st);
            st.broadcast_state();
            Ok(updated.unwrap_or(Value::Null))
        }

        "fence:delete" => {
            let fid = arg(0).as_str().unwrap_or("").to_string();
            let updated = st.store.delete_fence(&fid);
            sync_fences_windows(&app, &st);
            st.broadcast_state();
            Ok(updated)
        }

        "fence:clear-all" => {
            let updated = st.store.clear_fences();
            sync_fences_windows(&app, &st);
            st.broadcast_state();
            Ok(updated)
        }

        "fence:add-items" => {
            let fid = arg(0).as_str().unwrap_or("").to_string();
            let raw_paths = arg(1).as_array().cloned().unwrap_or_default();
            let items: Vec<Value> = raw_paths
                .iter()
                .filter_map(Value::as_str)
                .filter(|p| !p.trim().is_empty())
                .map(|p| {
                    let path = Path::new(p);
                    let name = path
                        .file_stem()
                        .or_else(|| path.file_name())
                        .and_then(|n| n.to_str())
                        .unwrap_or(p)
                        .to_string();
                    let is_dir = path.is_dir();
                    json!({
                        "name": name,
                        "path": p,
                        "originalPath": p,
                        "isDirectory": is_dir
                    })
                })
                .collect();
            let updated = st.store.add_item_to_fence(&fid, Value::Array(items));
            sync_desktop_hidden_items(&st);
            st.broadcast_state();
            Ok(updated.unwrap_or(Value::Null))
        }

        "fence:remove-item" => {
            let fid = arg(0).as_str().unwrap_or("").to_string();
            let item_id = arg(1).as_str().unwrap_or("").to_string();
            let item_path = st.store.get_fence_item_path(&fid, &item_id);
            let updated = st.store.remove_item_from_fence(&fid, &item_id);
            if let Some(p) = item_path {
                std::thread::spawn(move || {
                    win32_shell::set_path_hidden(&p, false);
                });
            }
            sync_desktop_hidden_items(&st);
            st.broadcast_state();
            Ok(updated.unwrap_or(Value::Null))
        }

        "fence:move-item" => {
            let from_id = arg(0).as_str().unwrap_or("").to_string();
            let to_id = arg(1).as_str().unwrap_or("").to_string();
            let item_id = arg(2).as_str().unwrap_or("").to_string();
            let res = st
                .store
                .move_item_between_fences(&from_id, &to_id, &item_id);
            st.broadcast_state();
            Ok(res.unwrap_or(Value::Null))
        }

        "fence:finish-drag" => {
            let from_id = arg(0).as_str().unwrap_or("").to_string();
            let item_id = arg(1).as_str().unwrap_or("").to_string();
            let file_path = arg(2).as_str().unwrap_or("").to_string();
            let screen_x = arg(3).as_i64().unwrap_or(0);
            let screen_y = arg(4).as_i64().unwrap_or(0);

            if let Some(target_fence_id) = st.store.find_fence_at_point(screen_x, screen_y, &from_id)
            {
                let res = st
                    .store
                    .move_item_between_fences(&from_id, &target_fence_id, &item_id);
                st.broadcast_state();
                Ok(json!({ "ok": true, "action": "moved", "targetFenceId": target_fence_id, "state": res }))
            } else {
                // Dropped onto Windows Desktop -> remove from fence & unhide immediately!
                let path_to_unhide = st
                    .store
                    .get_fence_item_path(&from_id, &item_id)
                    .unwrap_or(file_path);
                st.store.remove_item_from_fence(&from_id, &item_id);
                if !path_to_unhide.is_empty() {
                    let p_clone = path_to_unhide.clone();
                    std::thread::spawn(move || {
                        win32_shell::set_path_hidden(&p_clone, false);
                    });
                }
                sync_desktop_hidden_items(&st);
                st.broadcast_state();
                Ok(json!({ "ok": true, "action": "restored-to-desktop", "path": path_to_unhide }))
            }
        }

        "fence:prune-missing" => {
            let removed = st.store.prune_missing_fence_items();
            if removed > 0 {
                sync_desktop_hidden_items(&st);
                st.broadcast_state();
            }
            Ok(json!({ "ok": true, "removed": removed }))
        }

        "fence:pick-files" => {
            let fid = arg(0).as_str().unwrap_or("").to_string();
            let pick_folders = arg(1).as_bool().unwrap_or(false);
            let (tx, rx) = tokio::sync::oneshot::channel();
            if pick_folders {
                app.dialog().file().pick_folders(move |folders| {
                    let paths: Vec<String> = folders
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(|p| p.into_path().ok())
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect();
                    let _ = tx.send(paths);
                });
            } else {
                app.dialog().file().pick_files(move |files| {
                    let paths: Vec<String> = files
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(|p| p.into_path().ok())
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect();
                    let _ = tx.send(paths);
                });
            }
            let picked = rx.await.unwrap_or_default();
            if !picked.is_empty() {
                let items: Vec<Value> = picked
                    .iter()
                    .map(|p| {
                        let path = Path::new(p);
                        json!({
                            "name": path.file_stem().or_else(|| path.file_name()).and_then(|n| n.to_str()).unwrap_or(p),
                            "path": p,
                            "originalPath": p,
                            "isDirectory": path.is_dir()
                        })
                    })
                    .collect();
                st.store.add_item_to_fence(&fid, Value::Array(items));
                sync_desktop_hidden_items(&st);
                st.broadcast_state();
            }
            Ok(json!({ "ok": true, "added": picked.len() }))
        }

        "fence:import-desktop" => {
            let fid = arg(0).as_str().unwrap_or("").to_string();
            let desktop_items = tokio::task::spawn_blocking(win32_shell::scan_desktop_items)
                .await
                .unwrap_or_default();
            let updated = st
                .store
                .add_item_to_fence(&fid, Value::Array(desktop_items));
            sync_desktop_hidden_items(&st);
            st.broadcast_state();
            Ok(updated.unwrap_or(Value::Null))
        }

        "fences:toggle-visible" => {
            let cur = st.store.get_state()["settings"]["fencesVisible"]
                .as_bool()
                .unwrap_or(true);
            let updated = st.store.update_settings(json!({ "fencesVisible": !cur }));
            sync_fences_windows(&app, &st);
            sync_widgets_windows(&app, &st);
            st.broadcast_state();
            Ok(updated)
        }

        "fence:start-draw" => {
            let mons = win32_shell::get_monitors();
            if let Some(m) = mons.iter().find(|m| m.is_primary).or_else(|| mons.first()) {
                let sf = m.scale_factor.max(1.0);
                open_or_toggle_popup(
                    &app,
                    "draw-overlay",
                    "draw-overlay.html",
                    m.width as f64 / sf,
                    m.height as f64 / sf,
                    Some(m.x as f64 / sf),
                    Some(m.y as f64 / sf),
                    true,
                    false,
                );
            }
            Ok(json!({ "ok": true }))
        }

        "fence:finish-draw" => {
            if let Some(w) = app.get_webview_window("draw-overlay") {
                let _ = w.hide();
            }
            let rect = arg(0);
            let fence = st.store.create_fence(rect);
            sync_fences_windows(&app, &st);
            st.broadcast_state();
            Ok(fence)
        }

        "fence:cancel-draw" => {
            if let Some(w) = app.get_webview_window("draw-overlay") {
                let _ = w.hide();
            }
            Ok(json!({ "ok": true }))
        }

        "fence:set-bounds" => {
            let fid = arg(0).as_str().unwrap_or("").to_string();
            let b = arg(1);
            if let Some(win) = app.get_webview_window(&format!("fence-{fid}")) {
                if let (Some(x), Some(y)) = (b["x"].as_f64(), b["y"].as_f64()) {
                    let _ = win.set_position(Position::Logical(LogicalPosition::new(x, y)));
                }
                if let (Some(w), Some(h)) = (b["width"].as_f64(), b["height"].as_f64()) {
                    let _ = win.set_size(Size::Logical(LogicalSize::new(w, h)));
                }
            }
            st.store.update_fence(&fid, b);
            Ok(json!({ "ok": true }))
        }

        "fence:commit-bounds" => {
            let _ = st.store.save();
            st.broadcast_state();
            Ok(json!({ "ok": true }))
        }

        "fence:set-rollup-expanded" => {
            let fid = arg(0).as_str().unwrap_or("").to_string();
            let expanded = arg(1).as_bool().unwrap_or(false);
            if let Some(win) = app.get_webview_window(&format!("fence-{fid}")) {
                let state_now = st.store.get_state();
                if let Some(f) = state_now["fences"]
                    .as_array()
                    .and_then(|arr| arr.iter().find(|f| f["id"].as_str() == Some(&fid)))
                {
                    let w = f["width"].as_f64().unwrap_or(320.0);
                    let h = if expanded {
                        f["height"].as_f64().unwrap_or(260.0)
                    } else {
                        48.0
                    };
                    let _ = win.set_size(Size::Logical(LogicalSize::new(w, h)));
                }
            }
            Ok(json!({ "ok": true }))
        }

        // ---- Desktop Widgets ----
        "widget:toggle" => {
            let wid = arg(0).as_str().unwrap_or("").to_string();
            let enabled = arg(1).as_bool();
            let res = st.store.toggle_widget(&wid, enabled);
            sync_widgets_windows(&app, &st);
            st.broadcast_state();
            Ok(res.unwrap_or(Value::Null))
        }

        "widget:update" => {
            let wid = arg(0).as_str().unwrap_or("").to_string();
            let res = st.store.update_widget(&wid, arg(1));
            sync_widgets_windows(&app, &st);
            st.broadcast_state();
            Ok(res.unwrap_or(Value::Null))
        }

        "widget:set-bounds" => {
            let wid = arg(0).as_str().unwrap_or("").to_string();
            let b = arg(1);
            if let Some(win) = app.get_webview_window(&format!("widget-{wid}")) {
                if let (Some(x), Some(y)) = (b["x"].as_f64(), b["y"].as_f64()) {
                    let _ = win.set_position(Position::Logical(LogicalPosition::new(x, y)));
                }
                if let (Some(w), Some(h)) = (b["width"].as_f64(), b["height"].as_f64()) {
                    let _ = win.set_size(Size::Logical(LogicalSize::new(w, h)));
                }
            }
            st.store.update_widget(&wid, b);
            Ok(json!({ "ok": true }))
        }

        "widget:commit-bounds" => {
            let _ = st.store.save();
            st.broadcast_state();
            Ok(json!({ "ok": true }))
        }

        "widget:weather" => {
            let city = arg(0).as_str().unwrap_or("Berlin").trim().to_string();
            let q_city = if city.is_empty() { "Berlin".to_string() } else { city };
            let force = arg(1).as_bool().unwrap_or(false);
            let cache_key = q_city.to_lowercase();
            if !force {
                if let Some((ts, val)) = st.weather_cache.lock().get(&cache_key).cloned() {
                    if ts.elapsed() < Duration::from_secs(600) {
                        return Ok(val);
                    }
                }
            }
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(8))
                .user_agent("DeskPulseStudio/3.0")
                .build()
                .unwrap_or_default();
            let wttr_url = format!(
                "https://wttr.in/{}?format=j1&lang=de",
                urlencoding_simple(&q_city)
            );
            let now_hm = chrono::Local::now().format("%H:%M").to_string();
            let mut result = json!({ "ok": false, "city": q_city, "error": "Offline" });
            if let Ok(resp) = client.get(&wttr_url).send().await {
                if let Ok(j) = resp.json::<Value>().await {
                    if let Some(cur) = j["current_condition"].as_array().and_then(|a| a.first()) {
                        let area = j["nearest_area"].as_array().and_then(|a| a.first());
                        let city_name = area
                            .and_then(|a| a["areaName"].as_array())
                            .and_then(|a| a.first())
                            .and_then(|a| a["value"].as_str())
                            .unwrap_or(&q_city)
                            .to_string();
                        let desc = cur["lang_de"]
                            .as_array()
                            .and_then(|a| a.first())
                            .and_then(|v| v["value"].as_str())
                            .or_else(|| {
                                cur["weatherDesc"]
                                    .as_array()
                                    .and_then(|a| a.first())
                                    .and_then(|v| v["value"].as_str())
                            })
                            .unwrap_or("Klar")
                            .to_string();
                        let parse_f = |v: &Value, def: f64| -> f64 {
                            v.as_str()
                                .and_then(|s| s.parse::<f64>().ok())
                                .or_else(|| v.as_f64())
                                .unwrap_or(def)
                        };
                        let temp_c = parse_f(&cur["temp_C"], 0.0);
                        let temp_f = parse_f(&cur["temp_F"], temp_c * 9.0 / 5.0 + 32.0);
                        let feels_c = parse_f(&cur["FeelsLikeC"], temp_c);
                        let feels_f = parse_f(&cur["FeelsLikeF"], temp_f);
                        let humidity = parse_f(&cur["humidity"], 0.0);
                        let wind_kmph = parse_f(&cur["windspeedKmph"], 0.0);
                        let code = cur["weatherCode"].as_str().unwrap_or("113").to_string();
                        let forecast: Vec<Value> = j["weather"]
                            .as_array()
                            .map(|days| {
                                days.iter()
                                    .take(3)
                                    .map(|d| {
                                        let h_code = d["hourly"]
                                            .as_array()
                                            .and_then(|h| h.get(4).or_else(|| h.first()))
                                            .and_then(|x| x["weatherCode"].as_str())
                                            .unwrap_or(&code);
                                        json!({
                                            "date": d["date"].as_str().unwrap_or(""),
                                            "code": h_code,
                                            "minC": parse_f(&d["mintempC"], 0.0),
                                            "maxC": parse_f(&d["maxtempC"], 0.0),
                                            "minF": parse_f(&d["mintempF"], 32.0),
                                            "maxF": parse_f(&d["maxtempF"], 32.0)
                                        })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        result = json!({
                            "ok": true,
                            "city": city_name,
                            "tempC": temp_c,
                            "tempF": temp_f,
                            "feelsLikeC": feels_c,
                            "feelsLikeF": feels_f,
                            "humidity": humidity,
                            "windKmph": wind_kmph,
                            "code": code,
                            "desc": desc,
                            "forecast": forecast,
                            "updatedAt": now_hm
                        });
                    }
                }
            }
            if result["ok"].as_bool().unwrap_or(false) {
                st.weather_cache
                    .lock()
                    .insert(cache_key, (Instant::now(), result.clone()));
            }
            Ok(result)
        }

        // ---- Dock, Start Menu, Control Center, Tray Overflow, Spotlight, AI-Assist ----
        "dock:add-items" => {
            let paths = arg(0).as_array().cloned().unwrap_or_default();
            for pv in paths {
                if let Some(p) = pv.as_str() {
                    let path = Path::new(p);
                    let name = path
                        .file_stem()
                        .or_else(|| path.file_name())
                        .and_then(|n| n.to_str())
                        .unwrap_or(p);
                    st.store.add_dock_item(json!({ "name": name, "path": p }));
                }
            }
            st.broadcast_state();
            Ok(st.store.get_state()["dockItems"].clone())
        }

        "dock:pick-app" => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            app.dialog()
                .file()
                .add_filter("Programme & Verknüpfungen", &["exe", "lnk", "bat", "cmd"])
                .pick_file(move |f| {
                    let p = f
                        .and_then(|fp| fp.into_path().ok())
                        .map(|pb| pb.to_string_lossy().into_owned());
                    let _ = tx.send(p);
                });
            if let Ok(Some(p)) = rx.await {
                let path = Path::new(&p);
                let name = path
                    .file_stem()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&p);
                st.store.add_dock_item(json!({ "name": name, "path": p }));
                st.broadcast_state();
            }
            Ok(st.store.get_state()["dockItems"].clone())
        }

        "dock:remove-item" => {
            let res = st.store.remove_dock_item(arg(0).as_str().unwrap_or(""));
            st.broadcast_state();
            Ok(res)
        }

        "dock:reorder" => {
            let res = st.store.reorder_dock_items(
                arg(0).as_str().unwrap_or(""),
                arg(1).as_str().unwrap_or(""),
            );
            st.broadcast_state();
            Ok(res)
        }

        "dock:import-win-pins" => {
            let pins = tokio::task::spawn_blocking(win32_shell::scan_windows_taskbar_pins)
                .await
                .unwrap_or_default();
            for pin in &pins {
                st.store.add_dock_item(pin.clone());
            }
            st.broadcast_state();
            Ok(json!({ "ok": true, "imported": pins.len(), "dockItems": st.store.get_state()["dockItems"] }))
        }

        "dock:show-app-menu" | "dock:show-taskbar-menu" | "dock:show-winx-menu"
        | "start-menu:app-menu" | "tray-overflow:app-menu" => {
            if channel == "dock:show-winx-menu" {
                win32_shell::run_system_action("win-x");
            }
            Ok(json!({ "ok": true }))
        }

        "start-menu:toggle" => {
            let s = st.store.get_state()["settings"].clone();
            let start_align = s["startMenuAlign"]
                .as_str()
                .or_else(|| s["dockAlign"].as_str())
                .or_else(|| s["dockAlignment"].as_str())
                .unwrap_or("left");
            let align = match start_align {
                "left" => "left",
                "right" => "right",
                _ => "center",
            };
            let (x, y) = popup_dock_coords(&st, 640.0, 680.0, align);
            let open = open_or_toggle_popup(
                &app,
                "start-menu",
                "start-menu.html",
                640.0,
                680.0,
                Some(x),
                Some(y),
                true,
                false,
            );
            Ok(json!({ "open": open }))
        }

        "start-menu:close" => {
            open_or_toggle_popup(&app, "start-menu", "start-menu.html", 640.0, 680.0, None, None, true, true);
            Ok(json!({ "ok": true }))
        }

        "start-menu:data" => {
            let (apps, folders, recent) = tokio::task::spawn_blocking(|| {
                (
                    win32_shell::scan_start_menu_apps(),
                    win32_shell::get_quick_user_folders(),
                    win32_shell::get_recent_files(),
                )
            })
            .await
            .unwrap_or_default();
            let user_name = std::env::var("USERNAME").unwrap_or_else(|_| "Benutzer".into());
            Ok(json!({
                "apps": apps,
                "folders": folders,
                "recent": recent,
                "user": user_name,
                "username": user_name,
                "pinned": st.store.get_state()["dockItems"]
            }))
        }

        "control-center:toggle" => {
            let (x, y) = popup_dock_coords(&st, 380.0, 560.0, "right");
            let open = open_or_toggle_popup(
                &app,
                "control-center",
                "control-center.html",
                380.0,
                560.0,
                Some(x),
                Some(y),
                true,
                false,
            );
            Ok(json!({ "open": open }))
        }

        "control-center:close" => {
            open_or_toggle_popup(&app, "control-center", "control-center.html", 380.0, 560.0, None, None, true, true);
            Ok(json!({ "ok": true }))
        }

        "tray-overflow:toggle" => {
            let anchor_x = arg(0).as_f64();
            let count = tokio::task::spawn_blocking(|| win32_shell::get_tray_apps().len())
                .await
                .unwrap_or(8);
            let width = 312.0;
            let cols = 4usize;
            let rows = ((count.max(1) + cols - 1) / cols).clamp(1, 5) as f64;
            let height = (40.0 + rows * 68.0 + 20.0 + 44.0).clamp(172.0, 444.0);
            let (def_x, y) = popup_dock_coords(&st, width, height, "right");
            let mons = win32_shell::get_monitors();
            let mon = mons.iter().find(|m| m.is_primary).or_else(|| mons.first());
            let (min_x, max_x) = if let Some(m) = mon {
                let sf = m.scale_factor.max(1.0);
                let mx = m.x as f64 / sf;
                let mw = m.width as f64 / sf;
                (mx + 10.0, (mx + mw - width - 10.0).max(mx + 10.0))
            } else {
                (10.0, 1600.0)
            };
            let x = anchor_x
                .map(|ax| (ax - width / 2.0).clamp(min_x, max_x))
                .unwrap_or(def_x);
            let open = open_or_toggle_popup(
                &app,
                "tray-overflow",
                "tray-overflow.html",
                width,
                height,
                Some(x),
                Some(y),
                true,
                false,
            );
            Ok(json!({ "open": open, "count": count }))
        }

        "tray-overflow:close" => {
            open_or_toggle_popup(&app, "tray-overflow", "tray-overflow.html", 312.0, 280.0, None, None, true, true);
            Ok(json!({ "ok": true }))
        }

        "tray-overflow:activate" => {
            let info = arg(0);
            let hwnd = info["hwnd"].as_i64().unwrap_or(0) as isize;
            let pid = info["pid"].as_u64().unwrap_or(0) as u32;
            let path = info["path"].as_str().unwrap_or("").to_string();
            let is_system = info["isSystem"].as_bool().unwrap_or(false);
            let sys_action = info["systemAction"].as_str().unwrap_or("").to_string();
            let ok = tokio::task::spawn_blocking(move || {
                if is_system && !sys_action.is_empty() {
                    if sys_action == "hotplug" {
                        let _ = std::process::Command::new("rundll32.exe")
                            .args(["shell32.dll,Control_RunDLL", "hotplug.dll"])
                            .spawn();
                        return true;
                    }
                    return win32_shell::open_path_shell(&sys_action);
                }
                if hwnd != 0 && win32_shell::focus_window(hwnd) {
                    return true;
                }
                if pid != 0 && win32_shell::focus_pid(pid) {
                    return true;
                }
                if !path.is_empty() {
                    return win32_shell::open_path_shell(&path);
                }
                false
            })
            .await
            .unwrap_or(false);
            Ok(json!({ "ok": ok }))
        }

        "tray-overflow:action" => {
            let action = arg(0).as_str().unwrap_or("").to_string();
            let info = arg(1);
            let path = info["path"].as_str().unwrap_or("").to_string();
            let pid = info["pid"].as_u64().unwrap_or(0) as u32;
            let ok = tokio::task::spawn_blocking(move || match action.as_str() {
                "native" => win32_shell::toggle_native_tray_overflow(),
                "folder" => {
                    if !path.is_empty() {
                        let _ = std::process::Command::new("explorer.exe")
                            .args(["/select,", &path])
                            .spawn();
                        true
                    } else {
                        false
                    }
                }
                "kill" => {
                    if pid != 0 && pid != std::process::id() {
                        std::process::Command::new("taskkill")
                            .args(["/PID", &pid.to_string(), "/F"])
                            .output()
                            .map(|o| o.status.success())
                            .unwrap_or(false)
                    } else {
                        false
                    }
                }
                _ => false,
            })
            .await
            .unwrap_or(false);
            Ok(json!({ "ok": ok }))
        }

        "spotlight:toggle" => {
            let open = open_or_toggle_popup(
                &app,
                "spotlight",
                "spotlight.html",
                660.0,
                480.0,
                None,
                None,
                true,
                false,
            );
            Ok(json!({ "open": open }))
        }

        "spotlight:close" => {
            open_or_toggle_popup(&app, "spotlight", "spotlight.html", 660.0, 480.0, None, None, true, true);
            Ok(json!({ "ok": true }))
        }

        "ai-assist:toggle" => {
            let (x, y) = popup_dock_coords(&st, 430.0, 620.0, "right");
            let open = open_or_toggle_popup(
                &app,
                "ai-assist",
                "ai-assist.html",
                430.0,
                620.0,
                Some(x),
                Some(y),
                true,
                false,
            );
            Ok(json!({ "open": open, "callActive": st.ai_call_active.load(Ordering::Relaxed) }))
        }

        "ai-assist:open" => {
            let (x, y) = popup_dock_coords(&st, 430.0, 620.0, "right");
            if let Some(win) = app.get_webview_window("ai-assist") {
                if win.is_visible().unwrap_or(false) {
                    let _ = win.set_position(Position::Logical(LogicalPosition::new(x, y)));
                    let _ = win.set_focus();
                    let _ = app.emit_to("ai-assist", "panel:open", json!({}));
                    let _ = app.emit_to("ai-assist", "panel:animate-in", json!({}));
                    return Ok(json!({ "open": true, "callActive": st.ai_call_active.load(Ordering::Relaxed) }));
                }
            }
            let open = open_or_toggle_popup(
                &app,
                "ai-assist",
                "ai-assist.html",
                430.0,
                620.0,
                Some(x),
                Some(y),
                true,
                false,
            );
            Ok(json!({ "open": open, "callActive": st.ai_call_active.load(Ordering::Relaxed) }))
        }

        "ai-assist:close" => {
            // Hides window ONLY (WebView stays alive so background voice call NEVER hangs up!)
            if let Some(win) = app.get_webview_window("ai-assist") {
                let _ = win.hide();
            }
            Ok(json!({ "ok": true, "callActive": st.ai_call_active.load(Ordering::Relaxed) }))
        }

        "april-wake:show" => {
            let mut payload = match arg(0) {
                Value::Object(map) => Value::Object(map),
                _ => json!({}),
            };
            if let Some(obj) = payload.as_object_mut() {
                obj.entry("visible".to_string()).or_insert_with(|| json!(true));
                obj.entry("mode".to_string()).or_insert_with(|| json!("listening"));
            }
            let persistent = payload["persistent"].as_bool().unwrap_or(false);
            let auto_hide_ms = if persistent {
                None
            } else {
                payload["autoHideMs"].as_u64().filter(|&ms| ms > 0)
            };
            let width = 560.0;
            let height = 104.0;
            let (x, y) = april_wake_coords(&st, width, height);
            let gen = st.april_wake_gen.fetch_add(1, Ordering::SeqCst) + 1;

            let (win, newly_created) = if let Some(w) = app.get_webview_window("april-wake") {
                (w, false)
            } else {
                let w = WebviewWindowBuilder::new(
                    &app,
                    "april-wake",
                    WebviewUrl::App("april-wake.html".into()),
                )
                .title("Hey April")
                .inner_size(width, height)
                .position(x, y)
                .decorations(false)
                .transparent(true)
                .resizable(false)
                .skip_taskbar(true)
                .always_on_top(true)
                .shadow(false)
                .focused(false)
                .visible(false)
                .build()
                .map_err(|e| e.to_string())?;
                (w, true)
            };

            let _ = win.set_size(Size::Logical(LogicalSize::new(width, height)));
            let _ = win.set_position(Position::Logical(LogicalPosition::new(x, y)));
            let _ = win.show();
            let _ = win.set_always_on_top(true);
            if let Some(hwnd) = get_hwnd(&win) {
                win32_shell::set_window_topmost_noactivate(hwnd);
            }
            let _ = app.emit("april-wake:visibility", json!({ "open": true }));
            let _ = app.emit_to("april-wake", "april-wake:state", payload.clone());

            if newly_created {
                let app_re = app.clone();
                let payload_re = payload.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(150));
                    let still_latest = app_re
                        .try_state::<Arc<AppState>>()
                        .map(|s| s.april_wake_gen.load(Ordering::SeqCst) == gen)
                        .unwrap_or(false);
                    if still_latest {
                        let _ = app_re.emit_to("april-wake", "april-wake:state", payload_re);
                    }
                });
            }

            if let Some(ms) = auto_hide_ms {
                schedule_april_wake_autohide(&app, gen, ms);
            }

            Ok(json!({ "ok": true }))
        }

        "april-wake:update" => {
            let payload = arg(0);
            if let Some(ms) = payload["autoHideMs"].as_u64().filter(|&ms| ms > 0) {
                let gen = st.april_wake_gen.fetch_add(1, Ordering::SeqCst) + 1;
                schedule_april_wake_autohide(&app, gen, ms);
            }
            let _ = app.emit_to("april-wake", "april-wake:state", payload);
            Ok(json!({ "ok": true }))
        }

        "april-wake:hide" => {
            let raw = arg(0);
            let immediate = raw["immediate"].as_bool().or_else(|| raw.as_bool()).unwrap_or(false);
            hide_april_wake_window(&app, &st, immediate);
            Ok(json!({ "ok": true }))
        }

        // ---- Auto-Updater ----
        "updater:version" => Ok(json!({
            "version": APP_VERSION,
            "androidApkVersion": APP_VERSION,
            "engine": "Rust + Tauri v2 (Native)",
            "repo": "bengessert-ui/DeskPulse-Studio"
        })),

        "updater:check" => {
            let res = updater::check_for_updates(APP_VERSION).await;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }

        "updater:install" => {
            let info = arg(0);
            let url = info["downloadUrl"]
                .as_str()
                .or_else(|| info["url"].as_str())
                .unwrap_or("")
                .to_string();
            let file_name = info["fileName"].as_str().map(str::to_string);
            let app_c = app.clone();
            let res = updater::download_and_launch_installer(
                &url,
                file_name.as_deref(),
                Some(APP_VERSION),
                move |prog| {
                    let _ = app_c.emit("updater:progress", prog);
                },
            )
            .await;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }

        "spotlight:open-url" => {
            let url = arg(0).as_str().unwrap_or("").to_string();
            let ok = tokio::task::spawn_blocking(move || win32_shell::open_external_url(&url))
                .await
                .unwrap_or(false);
            Ok(json!({ "ok": ok }))
        }

        "spotlight:copy" => {
            let text = arg(0).as_str().unwrap_or("").to_string();
            if let Ok(mut cb) = arboard::Clipboard::new() {
                let _ = cb.set_text(text.clone());
            }
            push_clipboard_entry(&st, &text);
            st.phone_sync.push_pc_clipboard(&text);
            Ok(json!({ "ok": true }))
        }

        // ---- Studio Window Controls & Kill ----
        "studio:open" => {
            let tab = arg(0).as_str().map(str::to_string);
            open_studio_window(&app, tab.as_deref());
            Ok(json!({ "ok": true }))
        }

        "window:control" => {
            let action = arg(0).as_str().unwrap_or("").to_string();
            if let Some(win) = app.get_webview_window("studio") {
                match action.as_str() {
                    "minimize" => {
                        let _ = win.minimize();
                    }
                    "maximize" => {
                        if win.is_maximized().unwrap_or(false) {
                            let _ = win.unmaximize();
                        } else {
                            let _ = win.maximize();
                        }
                    }
                    "close" | "hide" => {
                        // Never exit on close — minimize cleanly to System Tray!
                        let _ = win.hide();
                    }
                    _ => {}
                }
            }
            Ok(json!({ "ok": true }))
        }

        "app:kill" => {
            clean_shutdown(&app, &st);
            Ok(json!({ "ok": true }))
        }

        // ---- Master Mode & Desktop Layout Backups ----
        "system:toggle-deskpulse-mode" => {
            let cur = st.store.get_state()["settings"]["deskPulseActive"]
                .as_bool()
                .unwrap_or(true);
            let next = arg(0).as_bool().unwrap_or(!cur);
            let updated = st.store.update_settings(json!({ "deskPulseActive": next }));
            sync_all_windows(&app, &st);
            sync_win_anim_config(&st);
            if !next {
                restore_native_desktop_on_deactivate(&st);
            }
            st.broadcast_state();
            Ok(updated)
        }

        "system:backup-desktop" => {
            let items = tokio::task::spawn_blocking(win32_shell::scan_desktop_items)
                .await
                .unwrap_or_default();
            let res = st.store.create_backup("Desktop-Backup", Value::Array(items));
            st.broadcast_state();
            res
        }

        "system:restore-desktop" => {
            if let Some(def_id) = st.store.get_default_backup_id() {
                let res = st.store.restore_backup(&def_id);
                sync_all_windows(&app, &st);
                st.broadcast_state();
                res
            } else {
                Ok(json!({ "ok": false, "error": "Kein Standard-Backup gesetzt." }))
            }
        }

        "backups:list" => Ok(Value::Array(st.store.list_backups())),

        "backups:create" => {
            let name = arg(0).as_str().unwrap_or("Manuelles Backup").to_string();
            let items = tokio::task::spawn_blocking(win32_shell::capture_desktop_icon_positions)
                .await
                .unwrap_or_default();
            let res = st.store.create_backup(&name, Value::Array(items));
            st.broadcast_state();
            res
        }

        "backups:restore" => {
            let id = arg(0).as_str().unwrap_or("").to_string();
            let res = st.store.restore_backup(&id);
            sync_desktop_hidden_items(&st);
            sync_all_windows(&app, &st);
            sync_win_anim_config(&st);
            st.broadcast_state();
            if res.is_ok() {
                let store_arc = Arc::clone(&st.store);
                let bid = id.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(280));
                    let _ = ensure_backup_icon_positions(&store_arc, &bid);
                });
            }
            res
        }

        "backups:delete" => {
            let id = arg(0).as_str().unwrap_or("").to_string();
            let res = st.store.delete_backup(&id).map(Value::Array);
            st.broadcast_state();
            res
        }

        "backups:set-original" => {
            let id = arg(0).as_str().unwrap_or("").to_string();
            let res = st.store.set_default_backup(&id);
            st.broadcast_state();
            res
        }

        // ---- System, Telemetry, Running Windows, Hover Picker, Volume & Media ----
        "system:open-path" => {
            let p = arg(0).as_str().unwrap_or("").to_string();
            let ok = tokio::task::spawn_blocking(move || win32_shell::open_path_shell(&p))
                .await
                .unwrap_or(false);
            Ok(json!({ "ok": ok }))
        }

        "system:show-in-folder" => {
            let p = arg(0).as_str().unwrap_or("").to_string();
            let ok = tokio::task::spawn_blocking(move || win32_shell::reveal_in_explorer(&p))
                .await
                .unwrap_or(false);
            Ok(json!({ "ok": ok }))
        }

        "system:get-icon" => {
            let p = arg(0).as_str().unwrap_or("").to_string();
            let url = tokio::task::spawn_blocking(move || {
                win32_shell::extract_file_icon_data_url(&p)
            })
            .await
            .ok()
            .flatten();
            Ok(url.map(Value::String).unwrap_or(Value::Null))
        }

        "system:stats" => {
            let s = Arc::clone(&st);
            let val = tokio::task::spawn_blocking(move || s.telemetry.get_system_stats())
                .await
                .unwrap_or_else(|_| json!({}));
            Ok(val)
        }

        "system:pro-telemetry" => {
            let s = Arc::clone(&st);
            let val = tokio::task::spawn_blocking(move || s.telemetry.get_pro_telemetry())
                .await
                .unwrap_or_else(|_| json!({}));
            Ok(val)
        }

        "system:net-ping" => {
            let s = Arc::clone(&st);
            let val = tokio::task::spawn_blocking(move || s.telemetry.get_net_ping_stats())
                .await
                .unwrap_or_else(|_| json!({}));
            Ok(val)
        }

        "clipboard:list" => Ok(Value::Array(st.clipboard_history.lock().clone())),

        "clipboard:copy" => {
            let query = arg(0).as_str().unwrap_or("").to_string();
            let text = {
                let hist = st.clipboard_history.lock();
                hist.iter()
                    .find(|e| e["id"].as_str() == Some(&query))
                    .and_then(|e| e["text"].as_str())
                    .map(str::to_string)
                    .unwrap_or(query)
            };
            if let Ok(mut cb) = arboard::Clipboard::new() {
                let _ = cb.set_text(text.clone());
            }
            st.phone_sync.push_pc_clipboard(&text);
            Ok(json!({ "ok": true }))
        }

        "clipboard:pin" => {
            let id = arg(0).as_str().unwrap_or("").to_string();
            let mut hist = st.clipboard_history.lock();
            for e in hist.iter_mut() {
                if e["id"].as_str() == Some(&id) {
                    let next = !e["pinned"].as_bool().unwrap_or(false);
                    e["pinned"] = Value::Bool(next);
                }
            }
            let snap = Value::Array(hist.clone());
            drop(hist);
            st.emit_all("clipboard:changed", snap.clone());
            Ok(snap)
        }

        "clipboard:delete" => {
            let id = arg(0).as_str().unwrap_or("").to_string();
            let mut hist = st.clipboard_history.lock();
            hist.retain(|e| e["id"].as_str() != Some(&id));
            let snap = Value::Array(hist.clone());
            drop(hist);
            st.emit_all("clipboard:changed", snap.clone());
            Ok(snap)
        }

        "clipboard:clear" => {
            let mut hist = st.clipboard_history.lock();
            hist.retain(|e| e["pinned"].as_bool().unwrap_or(false));
            let snap = Value::Array(hist.clone());
            drop(hist);
            st.emit_all("clipboard:changed", snap.clone());
            Ok(snap)
        }

        "system:disk-stats" => {
            let force = arg(0).as_bool().unwrap_or(false);
            let s = Arc::clone(&st);
            let val =
                tokio::task::spawn_blocking(move || s.telemetry.get_disk_stats_with_force(force))
                    .await
                    .unwrap_or_else(|_| json!([]));
            Ok(val)
        }

        "system:media-info" => {
            let info = tokio::task::spawn_blocking(win32_shell::get_active_media_info)
                .await
                .unwrap_or_else(|_| json!({ "active": false, "title": "", "artist": "", "status": "Stopped" }));
            Ok(info)
        }

        "system:tray-apps" => {
            let apps = tokio::task::spawn_blocking(win32_shell::get_tray_apps)
                .await
                .unwrap_or_default();
            Ok(Value::Array(apps))
        }

        "system:tray-status" => {
            let audio_st = audio::get_audio_state();
            Ok(json!({
                "volume": audio_st.volume,
                "muted": audio_st.muted,
                "wifi": true,
                "netConnected": true,
                "netType": "ethernet",
                "battery": null
            }))
        }

        "system:running-apps" => {
            let apps = tokio::task::spawn_blocking(win32_shell::get_running_apps)
                .await
                .unwrap_or_default();
            Ok(Value::Array(apps))
        }

        "system:focus-window" => {
            let hwnd = arg(0).as_i64().unwrap_or(0) as isize;
            let ok = tokio::task::spawn_blocking(move || win32_shell::focus_window(hwnd))
                .await
                .unwrap_or(false);
            Ok(json!({ "ok": ok }))
        }

        "system:toggle-window" => {
            let hwnd = arg(0).as_i64().unwrap_or(0) as isize;
            let last_ext = st.last_external_fg_hwnd.load(Ordering::Relaxed);
            let st_c = Arc::clone(&st);
            let res = tokio::task::spawn_blocking(move || {
                if !win32_shell::is_window_valid(hwnd) {
                    return json!({ "ok": false, "action": "dead" });
                }
                let cur_fg = win32_shell::get_foreground_hwnd();
                let is_active = cur_fg == hwnd || last_ext == hwnd;
                if is_active && !win32_shell::is_window_minimized(hwnd) {
                    let ok = win32_shell::minimize_window(hwnd);
                    st_c.last_external_fg_hwnd.store(0, Ordering::Relaxed);
                    json!({ "ok": ok, "action": "minimized" })
                } else {
                    let ok = win32_shell::focus_window(hwnd);
                    if ok {
                        st_c.last_external_fg_hwnd.store(hwnd, Ordering::Relaxed);
                    }
                    json!({ "ok": ok, "action": "focused" })
                }
            })
            .await
            .unwrap_or_else(|_| json!({ "ok": false }));
            Ok(res)
        }

        "system:close-window" => {
            let hwnd = arg(0).as_i64().unwrap_or(0) as isize;
            let ok = tokio::task::spawn_blocking(move || win32_shell::close_window(hwnd))
                .await
                .unwrap_or(false);
            Ok(json!({ "ok": ok }))
        }

        "window-picker:show" => {
            let payload = arg(0);
            let windows = payload["windows"].as_array().cloned().unwrap_or_default();
            let count = windows.len().clamp(1, 5);
            let width = (count as f64 * 224.0 + 24.0).clamp(248.0, 1140.0);
            let height = 186.0;
            let (_, y) = popup_dock_coords(&st, width, height, "center");
            let anchor_x = payload["anchorX"].as_f64().unwrap_or(500.0);
            let x = (anchor_x - width / 2.0).max(12.0);
            let win = if let Some(w) = app.get_webview_window("window-picker") {
                w
            } else {
                WebviewWindowBuilder::new(
                    &app,
                    "window-picker",
                    WebviewUrl::App("window-picker.html".into()),
                )
                .title("Fenstervorschau")
                .inner_size(width, height)
                .position(x, y)
                .decorations(false)
                .transparent(true)
                .resizable(false)
                .skip_taskbar(true)
                .always_on_top(true)
                .shadow(false)
                .visible(false)
                .build()
                .map_err(|e| e.to_string())?
            };
            let _ = win.set_size(Size::Logical(LogicalSize::new(width, height)));
            let _ = win.set_position(Position::Logical(LogicalPosition::new(x, y)));
            let _ = app.emit_to("window-picker", "window-picker:data", payload.clone());
            let _ = win.show();
            let _ = app.emit_to("dock", "window-picker:state", json!({ "open": true, "appKey": payload["appKey"] }));
            // Re-emit data shortly after first build so newly created WebView2 never misses it
            let app_re = app.clone();
            let payload_re = payload.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(160));
                let _ = app_re.emit_to("window-picker", "window-picker:data", payload_re);
            });
            // Capture real live window thumbnails asynchronously
            let app_th = app.clone();
            tokio::spawn(async move {
                let thumbs = tokio::task::spawn_blocking(move || {
                    let mut map = serde_json::Map::new();
                    for w in &windows {
                        if let Some(h) = w["hwnd"].as_i64() {
                            if let Some(url) = win32_shell::capture_window_thumbnail_jpeg(h as isize, 240, 140) {
                                map.insert(h.to_string(), Value::String(url));
                            }
                        }
                    }
                    Value::Object(map)
                })
                .await
                .unwrap_or_else(|_| json!({}));
                let _ = app_th.emit_to("window-picker", "window-picker:thumbnails", thumbs);
            });
            Ok(json!({ "ok": true }))
        }

        "window-picker:hide" => {
            let immediate = arg(0).as_bool().unwrap_or(false);
            if immediate || !st.window_picker_hovered.load(Ordering::Relaxed) {
                if let Some(win) = app.get_webview_window("window-picker") {
                    let _ = win.hide();
                }
                let _ = app.emit_to("dock", "window-picker:state", json!({ "open": false }));
            }
            Ok(json!({ "ok": true }))
        }

        "window-picker:hover" => {
            st.window_picker_hovered
                .store(arg(0).as_bool().unwrap_or(false), Ordering::Relaxed);
            Ok(json!({ "ok": true }))
        }

        "system:get-volume" => {
            let v = tokio::task::spawn_blocking(|| audio::get_audio_state().volume)
                .await
                .unwrap_or(50);
            Ok(json!(v))
        }

        "system:set-volume" => {
            let pct = arg(0).as_u64().unwrap_or(50).min(100) as u32;
            let v = tokio::task::spawn_blocking(move || audio::set_master_volume(pct))
                .await
                .unwrap_or(pct);
            Ok(json!(v))
        }

        "system:audio-state" => {
            let a = tokio::task::spawn_blocking(audio::get_audio_state)
                .await
                .unwrap_or(audio::AudioState {
                    volume: 50,
                    muted: false,
                });
            Ok(serde_json::to_value(a).unwrap_or_default())
        }

        "system:toggle-mute" => {
            let a = tokio::task::spawn_blocking(audio::toggle_master_mute)
                .await
                .unwrap_or(audio::AudioState {
                    volume: 50,
                    muted: false,
                });
            Ok(serde_json::to_value(a).unwrap_or_default())
        }

        "system:get-brightness" => Ok(json!({ "supported": false, "brightness": 100 })),
        "system:set-brightness" => Ok(json!({ "supported": false, "brightness": arg(0) })),

        "system:media-key" => {
            let action = arg(0).as_str().unwrap_or("play-pause").to_string();
            let ok = tokio::task::spawn_blocking(move || audio::send_media_key(&action))
                .await
                .unwrap_or(false);
            Ok(json!({ "ok": ok }))
        }

        "system:action" => {
            let action = arg(0).as_str().unwrap_or("").to_string();
            let ok = tokio::task::spawn_blocking(move || win32_shell::run_system_action(&action))
                .await
                .unwrap_or(false);
            Ok(json!({ "ok": ok }))
        }

        // ---- 1. Smartphone-Sync ----
        "phone-sync:status" => Ok(serde_json::to_value(st.phone_sync.get_status()).unwrap_or_default()),

        "phone-sync:start" => {
            let cfg = build_phone_sync_config(&st.store, Some(&app));
            let status = st.phone_sync.start(Some(cfg)).await?;
            st.store.update_settings(json!({
                "phoneSyncEnabled": true,
                "phoneSyncToken": status.token
            }));
            Ok(serde_json::to_value(status).unwrap_or_default())
        }

        "phone-sync:stop" => {
            let status = st.phone_sync.stop().await;
            st.store
                .update_settings(json!({ "phoneSyncEnabled": false }));
            Ok(serde_json::to_value(status).unwrap_or_default())
        }

        "phone-sync:regen-token" => {
            let status = st.phone_sync.regenerate_token();
            st.store
                .update_settings(json!({ "phoneSyncToken": status.token }));
            Ok(serde_json::to_value(status).unwrap_or_default())
        }

        "phone-sync:ring" => {
            let msg = arg(0).as_str().map(str::to_string);
            let res = st.phone_sync.ring_phone(msg.as_deref(), None);
            Ok(serde_json::to_value(res).unwrap_or_default())
        }

        "phone-sync:share-file" => {
            let fp = arg(0).as_str().unwrap_or("").to_string();
            match st.phone_sync.share_pc_file(&fp) {
                Ok(file) => Ok(json!({
                    "ok": true,
                    "file": file,
                    "status": st.phone_sync.get_status()
                })),
                Err(e) => Ok(json!({ "ok": false, "error": e })),
            }
        }

        "phone-sync:pick-share-file" => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            app.dialog().file().pick_file(move |f| {
                let p = f
                    .and_then(|fp| fp.into_path().ok())
                    .map(|pb| pb.to_string_lossy().into_owned());
                let _ = tx.send(p);
            });
            if let Ok(Some(p)) = rx.await {
                return match st.phone_sync.share_pc_file(&p) {
                    Ok(file) => Ok(json!({
                        "ok": true,
                        "file": file,
                        "status": st.phone_sync.get_status()
                    })),
                    Err(e) => Ok(json!({ "ok": false, "error": e })),
                };
            }
            Ok(json!({ "ok": false, "cancelled": true }))
        }

        "phone-sync:unshare-file" => {
            let id = arg(0).as_str().unwrap_or("").to_string();
            let res = st.phone_sync.unshare_pc_file(&id);
            Ok(serde_json::to_value(res).unwrap_or_default())
        }

        "phone-sync:push-clipboard" => {
            let mut text = arg(0).as_str().unwrap_or("").to_string();
            if text.trim().is_empty() {
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    if let Ok(t) = cb.get_text() {
                        text = t;
                    }
                }
            }
            let res = st.phone_sync.push_pc_clipboard(&text);
            Ok(serde_json::to_value(res).unwrap_or_default())
        }

        "phone-sync:allow-firewall" => {
            let port = st.phone_sync.get_status().port;
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                let cmd = format!(
                    "netsh advfirewall firewall add rule name=\"DeskPulse Phone Sync\" dir=in action=allow protocol=TCP localport={port} & netsh advfirewall firewall add rule name=\"DeskPulse Phone Discovery\" dir=in action=allow protocol=UDP localport=47822"
                );
                let _ = std::process::Command::new("powershell")
                    .args([
                        "-NoProfile",
                        "-Command",
                        &format!("Start-Process cmd -Verb RunAs -ArgumentList '/c {cmd}'"),
                    ])
                    .creation_flags(0x0800_0000)
                    .spawn();
            }
            Ok(json!({ "ok": true, "port": port }))
        }

        // ---- 2. Smart AI, Native Audio STT, Neural TTS & Desktop Sort Undo ----
        "ai:ask" => {
            let prompt = arg(0).as_str().unwrap_or("").to_string();
            let extra = args.get(1);
            let source = extra
                .and_then(|o| o.get("source"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("assist");
            let settings = st.get_ai_settings(None);
            let ctx = st.build_ai_context(extra);
            let resp = ai_tts::ask_assistant(&prompt, &ctx, &settings).await;
            let actions_vals = collect_ai_actions(&resp.action, &resp.actions);
            st.persist_ai_exchange(
                &prompt,
                &resp.answer,
                actions_vals,
                &resp.memories_saved,
                source,
            );
            Ok(serde_json::to_value(resp).unwrap_or_default())
        }

        "ai:ask-audio" => {
            let audio_b64 = arg(0).as_str().unwrap_or("").to_string();
            let mime = arg(1).as_str().unwrap_or("audio/wav").to_string();
            let extra = args.get(2);
            let source = extra
                .and_then(|o| o.get("source"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("assist");
            let settings = st.get_ai_settings(None);
            let ctx = st.build_ai_context(extra);
            let resp = ai_tts::ask_assistant_with_audio(&audio_b64, &mime, &ctx, &settings).await;
            if !resp.silent {
                let actions_vals = collect_ai_actions(&resp.action, &resp.actions);
                st.persist_ai_exchange(
                    &resp.transcript,
                    &resp.answer,
                    actions_vals,
                    &resp.memories_saved,
                    source,
                );
            }
            Ok(serde_json::to_value(resp).unwrap_or_default())
        }

        "ai:history-get" => Ok(Value::Array(st.store.get_ai_history())),

        "ai:history-clear" => {
            st.store.clear_ai_history();
            let _ = app.emit("ai:history-updated", json!({ "history": [] }));
            Ok(json!({ "ok": true }))
        }

        "ai:memories-get" => Ok(Value::Array(st.store.get_ai_memories())),

        "ai:memories-add" => {
            let raw = arg(0);
            let fact = raw
                .as_str()
                .or_else(|| raw.get("fact").and_then(Value::as_str))
                .or_else(|| raw.get("text").and_then(Value::as_str))
                .unwrap_or("")
                .trim()
                .to_string();
            let category = raw
                .get("category")
                .and_then(Value::as_str)
                .or_else(|| args.get(1).and_then(Value::as_str))
                .filter(|c| !c.trim().is_empty())
                .unwrap_or("manual");
            let added = if !fact.is_empty() {
                st.store.add_ai_memory(&fact, category)
            } else {
                None
            };
            let memories = st.store.get_ai_memories();
            let _ = app.emit("ai:memories-updated", json!({ "memories": memories }));
            Ok(json!({ "ok": !fact.is_empty(), "item": added, "memories": memories }))
        }

        "ai:memories-delete" => {
            let raw = arg(0);
            let id = raw
                .as_str()
                .or_else(|| raw.get("id").and_then(Value::as_str))
                .unwrap_or("");
            let memories = st.store.delete_ai_memory(id);
            let _ = app.emit("ai:memories-updated", json!({ "memories": memories }));
            Ok(json!({ "ok": true, "memories": memories }))
        }

        "ai:memories-clear" => {
            st.store.clear_ai_memories();
            let _ = app.emit("ai:memories-updated", json!({ "memories": [] }));
            Ok(json!({ "ok": true, "memories": [] }))
        }

        "ai:set-call-state" => {
            let active = arg(0).as_bool().unwrap_or(false);
            st.ai_call_active.store(active, Ordering::Relaxed);
            st.emit_all("ai:call-state", json!({ "active": active }));
            Ok(json!({ "ok": true, "active": active }))
        }

        "ai:test-connection" => {
            let settings = st.get_ai_settings(args.first());
            let resp = ai_tts::test_ai_connection(&settings).await;
            Ok(serde_json::to_value(resp).unwrap_or_default())
        }

        "ai:voice-listen" => Ok(json!({ "ok": false, "useWebAudio": true })),

        "ai:tts-voices" => Ok(json!({
            "ok": true,
            "voices": ai_tts::NEURAL_VOICES
        })),

        "ai:tts-speak" => {
            let text = arg(0).as_str().unwrap_or("").to_string();
            let opts = arg(1);
            let voice = opts.get("voiceId").and_then(Value::as_str);
            let rate = opts.get("rate").and_then(Value::as_f64);
            let settings = st.get_ai_settings(None);
            let res = ai_tts::synthesize_speech(&text, voice, rate, &settings).await;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }

        "ai:classify-desktop" => {
            let state_now = st.store.get_state();
            let desktop = tokio::task::spawn_blocking(win32_shell::scan_desktop_items)
                .await
                .unwrap_or_default();
            let items: Vec<DesktopItemInput> = desktop
                .iter()
                .filter_map(|v| serde_json::from_value::<DesktopItemInput>(v.clone()).ok())
                .collect();
            let fences: Vec<FenceInput> = state_now["fences"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|f| serde_json::from_value::<FenceInput>(f.clone()).ok())
                        .collect()
                })
                .unwrap_or_default();
            let res = ai_tts::classify_desktop_items(&items, &fences);
            Ok(serde_json::to_value(res).unwrap_or_default())
        }

        "ai:apply-sort-plan" => {
            let assignments = arg(0).as_array().cloned().unwrap_or_default();
            let before_fences = st.store.get_state()["fences"].clone();
            let mut moved_paths = Vec::new();
            let mut created_by_title: HashMap<String, String> = HashMap::new();
            for entry in &assignments {
                let target_id = entry["targetFenceId"]
                    .as_str()
                    .or_else(|| entry["fenceId"].as_str())
                    .unwrap_or("");
                let target_title = entry["targetFenceTitle"]
                    .as_str()
                    .or_else(|| entry["category"].as_str())
                    .unwrap_or("Sortiert");
                let path = entry["path"]
                    .as_str()
                    .or_else(|| entry["item"]["path"].as_str())
                    .unwrap_or("");
                if path.is_empty() {
                    continue;
                }
                let fid = if !target_id.is_empty() {
                    target_id.to_string()
                } else {
                    let key = target_title.to_lowercase();
                    if let Some(existing_id) = created_by_title.get(&key) {
                        existing_id.clone()
                    } else {
                        let created = st.store.create_fence(json!({ "title": target_title }));
                        let new_id = created["id"].as_str().unwrap_or("").to_string();
                        if !new_id.is_empty() {
                            created_by_title.insert(key, new_id.clone());
                        }
                        new_id
                    }
                };
                if !fid.is_empty() {
                    let p = Path::new(path);
                    let name = entry["name"]
                        .as_str()
                        .or_else(|| entry["item"]["name"].as_str())
                        .map(str::to_string)
                        .unwrap_or_else(|| {
                            p.file_stem()
                                .and_then(|n| n.to_str())
                                .unwrap_or(path)
                                .to_string()
                        });
                    st.store.add_item_to_fence(
                        &fid,
                        json!({
                            "name": name,
                            "path": path,
                            "originalPath": path,
                            "isDirectory": p.is_dir()
                        }),
                    );
                    moved_paths.push(path.to_string());
                }
            }
            let moved_count = moved_paths.len();
            *st.desktop_sort_undo.lock() = Some(json!({
                "fences": before_fences,
                "paths": moved_paths,
                "label": format!("KI-Sortierung ({moved_count} Elemente)"),
                "timestamp": now_ms()
            }));
            sync_fences_windows(&app, &st);
            st.broadcast_state();
            Ok(json!({ "ok": true, "canUndo": true, "moved": moved_count }))
        }

        "ai:can-undo-sort" => {
            let undo = st.desktop_sort_undo.lock();
            let label = undo
                .as_ref()
                .and_then(|u| u.get("label"))
                .and_then(Value::as_str)
                .unwrap_or("");
            Ok(json!({ "canUndo": undo.is_some(), "label": label }))
        }

        "ai:undo-sort" => {
            let snap = st.desktop_sort_undo.lock().take();
            if let Some(s) = snap {
                let undone_label = s["label"]
                    .as_str()
                    .unwrap_or("Letzte Sortierung")
                    .to_string();
                if let Some(fences) = s["fences"].as_array() {
                    // Restore fences list cleanly
                    st.store.clear_fences();
                    for f in fences {
                        st.store.create_fence(f.clone());
                    }
                }
                if let Some(paths) = s["paths"].as_array() {
                    let list: Vec<String> = paths
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect();
                    std::thread::spawn(move || {
                        for p in list {
                            win32_shell::set_path_hidden(&p, false);
                        }
                    });
                }
                sync_fences_windows(&app, &st);
                st.broadcast_state();
                Ok(json!({ "ok": true, "undone": true, "undoneLabel": undone_label }))
            } else {
                Ok(json!({ "ok": false, "error": "Keine Sortierung zum Rückgängigmachen vorhanden." }))
            }
        }

        "ai:context-suggestions" => {
            let state_now = st.store.get_state();
            let desktop = tokio::task::spawn_blocking(win32_shell::scan_desktop_items)
                .await
                .unwrap_or_default();
            let items: Vec<DesktopItemInput> = desktop
                .iter()
                .filter_map(|v| serde_json::from_value::<DesktopItemInput>(v.clone()).ok())
                .collect();
            let fences: Vec<FenceInput> = state_now["fences"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|f| serde_json::from_value::<FenceInput>(f.clone()).ok())
                        .collect()
                })
                .unwrap_or_default();
            let dock_items = state_now["dockItems"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let res = ai_tts::get_context_suggestions(&items, &fences, &dock_items, None);
            Ok(serde_json::to_value(res).unwrap_or_default())
        }

        // ---- 3. Live Wallpapers, Multi-Monitor, Online Library & History ----
        "wallpaper:catalog" => {
            let catalog = wallpapers::get_wallpaper_catalog(Some(&store::user_data_dir()));
            Ok(json!({ "items": catalog }))
        }

        "wallpaper:monitors" => {
            let mons = tokio::task::spawn_blocking(win32_shell::get_monitors)
                .await
                .unwrap_or_default();
            let s = st.store.get_state()["settings"].clone();
            let user_dir = store::user_data_dir();
            let enriched: Vec<Value> = mons
                .iter()
                .map(|m| {
                    let wp_id = resolve_wallpaper_id_for_monitor(&s, &m.id, m.index);
                    let wp_name = wallpapers::get_wallpaper_by_id(Some(&user_dir), &wp_id)
                        .map(|w| w.name)
                        .unwrap_or_else(|| wp_id.clone());
                    let label = if m.is_primary {
                        format!("Monitor {} (Hauptmonitor)", m.index + 1)
                    } else {
                        format!("Monitor {}", m.index + 1)
                    };
                    json!({
                        "id": m.id,
                        "index": m.index + 1,
                        "isPrimary": m.is_primary,
                        "label": label,
                        "width": m.width,
                        "height": m.height,
                        "enabled": is_monitor_wallpaper_enabled(&s, m),
                        "wallpaperId": wp_id,
                        "wallpaperName": wp_name
                    })
                })
                .collect();
            Ok(Value::Array(enriched))
        }

        "wallpaper:history" => Ok(st.store.get_state()["wallpaperHistory"].clone()),

        "wallpaper:clear-history" => {
            let res = st.store.clear_wallpaper_history();
            st.broadcast_state();
            Ok(res)
        }

        "wallpaper:browse-online" => {
            let opts: BrowseOnlineOptions =
                serde_json::from_value(arg(0)).unwrap_or_default();
            let res = wallpapers::browse_online_wallpapers(opts).await;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }

        "wallpaper:select" => {
            let item_or_id = arg(0);
            let target_mon = arg(1).as_str().unwrap_or("all").to_string();
            let (wp_id, mut wp_item_val) = if let Some(s) = item_or_id.as_str() {
                let found = wallpapers::get_wallpaper_by_id(Some(&store::user_data_dir()), s)
                    .and_then(|w| serde_json::to_value(w).ok())
                    .unwrap_or_else(|| json!({ "id": s, "name": s, "type": "shader", "shaderId": s }));
                (s.to_string(), found)
            } else {
                let id = item_or_id["id"].as_str().unwrap_or("aurora-borealis").to_string();
                (id, item_or_id.clone())
            };

            // If it's an uncached online video/image, download it first so it plays locally with 0 lag!
            let is_online = wp_item_val["type"].as_str().unwrap_or("").starts_with("online");
            let has_local = wp_item_val["filePath"]
                .as_str()
                .map(|p| !p.is_empty() && Path::new(p).exists())
                .unwrap_or(false);
            if is_online && !has_local {
                let target = serde_json::from_value::<wallpapers::WallpaperItem>(wp_item_val.clone())
                    .map(|it| WallpaperDownloadTarget::Item(Box::new(it)))
                    .unwrap_or_else(|_| WallpaperDownloadTarget::Id(wp_id.clone()));
                let app_c = app.clone();
                let dl = wallpapers::download_online_wallpaper(
                    Some(&store::user_data_dir()),
                    target,
                    move |prog| {
                        let _ = app_c.emit("wallpaper:download-progress", prog);
                    },
                )
                .await;
                if dl.ok {
                    if let Some(it) = dl.item {
                        wp_item_val = serde_json::to_value(it).unwrap_or(wp_item_val);
                    }
                }
            }

            let state_now = st.store.get_state();
            let mut monitors_map = state_now["settings"]["liveWallpaperMonitors"]
                .as_object()
                .cloned()
                .unwrap_or_default();
            let mut per_index_map: serde_json::Map<String, Value> = state_now["settings"]
                ["liveWallpaperPerIndexMap"]
                .as_str()
                .and_then(|r| serde_json::from_str::<Value>(r).ok())
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();

            let all_mons = win32_shell::get_monitors();
            // Seed every monitor with its currently resolved wallpaper so changing 1 monitor NEVER alters others
            for m in &all_mons {
                let prev_id = resolve_wallpaper_id_for_monitor(&state_now["settings"], &m.id, m.index);
                let mut entry = monitors_map
                    .get(&m.id)
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                entry
                    .entry("wallpaperId".to_string())
                    .or_insert_with(|| Value::String(prev_id.clone()));
                entry
                    .entry("enabled".to_string())
                    .or_insert_with(|| Value::Bool(is_monitor_wallpaper_enabled(&state_now["settings"], m)));
                monitors_map.insert(m.id.clone(), Value::Object(entry));
                per_index_map
                    .entry(m.index.to_string())
                    .or_insert_with(|| Value::String(prev_id));
            }

            let is_all_targets = target_mon == "all" || target_mon.is_empty();
            let mon_label = if is_all_targets {
                for m in &all_mons {
                    let mut entry = monitors_map
                        .get(&m.id)
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    entry.insert("enabled".into(), Value::Bool(true));
                    entry.insert("wallpaperId".into(), Value::String(wp_id.clone()));
                    monitors_map.insert(m.id.clone(), Value::Object(entry));
                    per_index_map.insert(m.index.to_string(), Value::String(wp_id.clone()));
                }
                "Alle Monitore".to_string()
            } else {
                let mut entry = monitors_map
                    .get(&target_mon)
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                entry.insert("enabled".into(), Value::Bool(true));
                entry.insert("wallpaperId".into(), Value::String(wp_id.clone()));
                monitors_map.insert(target_mon.clone(), Value::Object(entry));
                if let Some(m) = all_mons.iter().find(|m| m.id == target_mon) {
                    per_index_map.insert(m.index.to_string(), Value::String(wp_id.clone()));
                    format!("Monitor {}", m.index + 1)
                } else {
                    target_mon.clone()
                }
            };

            let per_idx_str = serde_json::to_string(&Value::Object(per_index_map))
                .unwrap_or_else(|_| "{}".into());

            let mut patch = json!({
                "liveWallpaperEnabled": true,
                "liveWallpaperMonitors": Value::Object(monitors_map),
                "liveWallpaperPerIndexMap": per_idx_str
            });
            if is_all_targets {
                patch["liveWallpaperId"] = Value::String(wp_id.clone());
            }
            st.store.update_settings(patch);
            st.store.record_wallpaper_history(wp_item_val.clone(), &mon_label);
            sync_wallpaper_windows(&app, &st);
            st.broadcast_state();
            Ok(json!({ "ok": true, "wallpaperId": wp_id, "item": wp_item_val }))
        }

        "wallpaper:toggle-monitor" => {
            let mon_id = arg(0).as_str().unwrap_or("display-0").to_string();
            let enabled = arg(1).as_bool().unwrap_or(true);
            let state_now = st.store.get_state();
            let mut monitors_map = state_now["settings"]["liveWallpaperMonitors"]
                .as_object()
                .cloned()
                .unwrap_or_default();
            let mut entry = monitors_map
                .get(&mon_id)
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            entry.insert("enabled".into(), Value::Bool(enabled));
            monitors_map.insert(mon_id, Value::Object(entry));
            st.store
                .update_settings(json!({ "liveWallpaperMonitors": Value::Object(monitors_map) }));
            sync_wallpaper_windows(&app, &st);
            st.broadcast_state();
            Ok(json!({ "ok": true }))
        }

        "wallpaper:import-custom" => {
            let target_mon = arg(0).as_str().unwrap_or("all").to_string();
            let (tx, rx) = tokio::sync::oneshot::channel();
            app.dialog()
                .file()
                .add_filter(
                    "Wallpaper (Video & Bilder)",
                    &["mp4", "webm", "mkv", "mov", "jpg", "jpeg", "png", "webp", "gif"],
                )
                .pick_file(move |f| {
                    let p = f
                        .and_then(|fp| fp.into_path().ok())
                        .map(|pb| pb.to_string_lossy().into_owned());
                    let _ = tx.send(p);
                });
            if let Ok(Some(src)) = rx.await {
                let imported = wallpapers::import_custom_wallpaper(
                    Some(&store::user_data_dir()),
                    Path::new(&src),
                    None,
                )?;
                let id = imported.id.clone();
                let item_val = serde_json::to_value(&imported).unwrap_or_default();
                let state_now = st.store.get_state();
                let mut monitors_map = state_now["settings"]["liveWallpaperMonitors"]
                    .as_object()
                    .cloned()
                    .unwrap_or_default();
                let mut per_index_map: serde_json::Map<String, Value> = state_now["settings"]
                    ["liveWallpaperPerIndexMap"]
                    .as_str()
                    .and_then(|r| serde_json::from_str::<Value>(r).ok())
                    .and_then(|v| v.as_object().cloned())
                    .unwrap_or_default();
                let all_mons = win32_shell::get_monitors();
                let is_all = target_mon == "all" || target_mon.is_empty();
                let mon_label = if is_all {
                    for m in &all_mons {
                        let mut entry = monitors_map
                            .get(&m.id)
                            .and_then(Value::as_object)
                            .cloned()
                            .unwrap_or_default();
                        entry.insert("enabled".into(), Value::Bool(true));
                        entry.insert("wallpaperId".into(), Value::String(id.clone()));
                        monitors_map.insert(m.id.clone(), Value::Object(entry));
                        per_index_map.insert(m.index.to_string(), Value::String(id.clone()));
                    }
                    "Alle Monitore".to_string()
                } else {
                    let mut entry = monitors_map
                        .get(&target_mon)
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    entry.insert("enabled".into(), Value::Bool(true));
                    entry.insert("wallpaperId".into(), Value::String(id.clone()));
                    monitors_map.insert(target_mon.clone(), Value::Object(entry));
                    if let Some(m) = all_mons.iter().find(|m| m.id == target_mon) {
                        per_index_map.insert(m.index.to_string(), Value::String(id.clone()));
                        format!("Monitor {}", m.index + 1)
                    } else {
                        target_mon.clone()
                    }
                };
                let per_idx_str = serde_json::to_string(&Value::Object(per_index_map))
                    .unwrap_or_else(|_| "{}".into());
                let mut patch = json!({
                    "liveWallpaperEnabled": true,
                    "liveWallpaperMonitors": Value::Object(monitors_map),
                    "liveWallpaperPerIndexMap": per_idx_str
                });
                if is_all {
                    patch["liveWallpaperId"] = Value::String(id);
                }
                st.store.update_settings(patch);
                st.store.record_wallpaper_history(item_val.clone(), &mon_label);
                sync_wallpaper_windows(&app, &st);
                st.broadcast_state();
                return Ok(json!({ "ok": true, "item": item_val }));
            }
            Ok(json!({ "ok": false, "cancelled": true }))
        }

        "wallpaper:delete-custom" => {
            let id = arg(0).as_str().unwrap_or("").to_string();
            let res = wallpapers::delete_custom_wallpaper(Some(&store::user_data_dir()), &id);
            st.broadcast_state();
            Ok(serde_json::to_value(res).unwrap_or_default())
        }

        "wallpaper:download" => {
            let target_val = arg(0);
            let target = if let Some(id) = target_val.as_str() {
                WallpaperDownloadTarget::Id(id.to_string())
            } else if let Ok(item) = serde_json::from_value::<wallpapers::WallpaperItem>(target_val) {
                WallpaperDownloadTarget::Item(Box::new(item))
            } else {
                return Ok(json!({ "ok": false, "error": "Ungültiges Wallpaper" }));
            };
            let app_c = app.clone();
            let res = wallpapers::download_online_wallpaper(
                Some(&store::user_data_dir()),
                target,
                move |prog| {
                    let _ = app_c.emit("wallpaper:download-progress", prog);
                },
            )
            .await;
            Ok(serde_json::to_value(res).unwrap_or_default())
        }

        "wallpaper:clear-cache" => {
            let res = wallpapers::clear_wallpaper_cache(Some(&store::user_data_dir()));
            Ok(serde_json::to_value(res).unwrap_or_default())
        }

        // ---- 4. Dynamic Auto-Themes ----
        "auto-theme:extract-now" => {
            let accent = tokio::task::spawn_blocking(extract_dominant_screen_accent)
                .await
                .ok()
                .flatten();
            if let Some(hex) = accent {
                st.store.update_settings(json!({ "accentColor": hex }));
                sync_all_windows(&app, &st);
                st.broadcast_state();
                Ok(json!({ "ok": true, "accentColor": hex }))
            } else {
                Ok(json!({ "ok": false, "error": "Keine Wallpaper-Farbe gefunden" }))
            }
        }

        "auto-theme:evaluate-now" => {
            let hour = chrono::Local::now().hour();
            let s = st.store.get_state()["settings"].clone();
            let day_hour = s["autoThemeDayHour"].as_u64().unwrap_or(7).min(23) as u32;
            let night_hour = s["autoThemeNightHour"].as_u64().unwrap_or(19).min(23) as u32;
            let day_theme = s["autoThemeDayThemeId"]
                .as_str()
                .or_else(|| s["autoThemeDayId"].as_str())
                .unwrap_or("nordic-light");
            let night_theme = s["autoThemeNightThemeId"]
                .as_str()
                .or_else(|| s["autoThemeNightId"].as_str())
                .unwrap_or("obsidian-oled");
            let is_day = if day_hour < night_hour {
                hour >= day_hour && hour < night_hour
            } else {
                hour >= day_hour || hour < night_hour
            };
            let next_theme = if is_day { day_theme } else { night_theme };
            let sched_enabled = s["autoThemeScheduleEnabled"]
                .as_bool()
                .or_else(|| s["autoThemeEnabled"].as_bool())
                .unwrap_or(false);
            if sched_enabled {
                st.store.apply_theme(next_theme);
                sync_all_windows(&app, &st);
                st.broadcast_state();
            }
            Ok(json!({ "ok": true, "themeId": next_theme, "applied": sched_enabled }))
        }

        // ---- 5. Live Folder Portals & Auto-Sort Rules ----
        "portal:presets" => Ok(serde_json::to_value(portals_rules::get_portal_presets()).unwrap_or_default()),

        "portal:create" => {
            let opts = arg(0);
            let raw_path = opts["portalPath"]
                .as_str()
                .or_else(|| opts["folderPath"].as_str())
                .or_else(|| opts["path"].as_str())
                .unwrap_or("");
            let Some(resolved) = portals_rules::resolve_portal_path(raw_path) else {
                return Ok(json!({ "ok": false, "error": "Ordner existiert nicht." }));
            };
            if !resolved.is_dir() {
                return Ok(json!({ "ok": false, "error": "Ordner existiert nicht." }));
            }
            let path_str = resolved.to_string_lossy().into_owned();
            let title = opts["title"]
                .as_str()
                .filter(|t| !t.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    resolved
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Ordner-Portal")
                        .to_string()
                });
            let items = portals_rules::scan_portal_items(&path_str, None);
            let fence = st.store.create_fence(json!({
                "title": title,
                "portalPath": path_str,
                "items": items
            }));
            sync_fences_windows(&app, &st);
            st.broadcast_state();
            Ok(json!({
                "ok": true,
                "id": fence["id"],
                "fence": fence
            }))
        }

        "portal:pick-folder" => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            app.dialog().file().pick_folder(move |f| {
                let p = f
                    .and_then(|fp| fp.into_path().ok())
                    .map(|pb| pb.to_string_lossy().into_owned());
                let _ = tx.send(p);
            });
            if let Ok(Some(path_str)) = rx.await {
                let name = Path::new(&path_str)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&path_str)
                    .to_string();
                Ok(json!({ "ok": true, "path": path_str, "name": name }))
            } else {
                Ok(json!({ "ok": false, "cancelled": true }))
            }
        }

        "portal:refresh" => {
            let fid = arg(0).as_str().unwrap_or("").to_string();
            let state_now = st.store.get_state();
            if let Some(portal_path) = state_now["fences"]
                .as_array()
                .and_then(|arr| arr.iter().find(|f| f["id"].as_str() == Some(&fid)))
                .and_then(|f| f["portalPath"].as_str())
                .map(str::to_string)
            {
                let items = portals_rules::scan_portal_items(&portal_path, None);
                st.store
                    .update_fence(&fid, json!({ "items": items }));
                st.broadcast_state();
                return Ok(json!({ "ok": true, "count": items.len() }));
            }
            Ok(json!({ "ok": false }))
        }

        "rules:presets" => Ok(serde_json::to_value(portals_rules::get_rule_presets()).unwrap_or_default()),

        "rules:save" => {
            let saved = st.store.set_fence_rules(arg(0));
            st.broadcast_state();
            Ok(saved)
        }

        "rules:run-now" => {
            let state_now = st.store.get_state();
            let rules: Vec<FenceRule> = serde_json::from_value(state_now["fenceRules"].clone())
                .unwrap_or_default();
            let fences: Vec<RuleFence> =
                serde_json::from_value(state_now["fences"].clone()).unwrap_or_default();
            let desktop = tokio::task::spawn_blocking(win32_shell::scan_desktop_items)
                .await
                .unwrap_or_default();
            let items: Vec<RuleItemInput> = desktop
                .iter()
                .filter_map(|v| serde_json::from_value::<RuleItemInput>(v.clone()).ok())
                .collect();
            let matches = portals_rules::evaluate_fence_rules_with_options(
                &items, &rules, &fences, true, true,
            );
            let before_fences = state_now["fences"].clone();
            let mut moved = Vec::new();
            for m in &matches {
                let p = Path::new(&m.file_path);
                st.store.add_item_to_fence(
                    &m.target_fence_id,
                    json!({
                        "name": p.file_stem().and_then(|n| n.to_str()).unwrap_or(&m.file_path),
                        "path": m.file_path,
                        "originalPath": m.file_path,
                        "isDirectory": p.is_dir()
                    }),
                );
                moved.push(m.file_path.clone());
            }
            let moved_count = moved.len();
            if moved_count > 0 {
                *st.desktop_sort_undo.lock() = Some(json!({
                    "fences": before_fences,
                    "paths": moved,
                    "label": format!("Regel-Sortierung ({moved_count} Dateien)"),
                    "timestamp": now_ms()
                }));
                sync_fences_windows(&app, &st);
                st.broadcast_state();
            }
            Ok(json!({ "ok": true, "matched": matches.len(), "moved": moved_count }))
        }

        // ---- 6. Per-App Audio Mixer & Output Device Switcher ----
        "audio:mixer-state" => {
            let val = tokio::task::spawn_blocking(audio::get_audio_mixer_state)
                .await
                .unwrap_or_else(|_| json!({}));
            Ok(val)
        }

        "audio:set-device" => {
            let id = arg(0).as_str().unwrap_or("").to_string();
            let ok = tokio::task::spawn_blocking(move || audio::set_default_audio_device(&id))
                .await
                .unwrap_or(false);
            Ok(json!({ "ok": ok }))
        }

        "audio:set-app-volume" => {
            let pid = arg(0).as_u64().unwrap_or(0) as u32;
            let pct = arg(1).as_u64().unwrap_or(100).min(100) as u32;
            let ok = tokio::task::spawn_blocking(move || audio::set_app_volume(pid, pct))
                .await
                .unwrap_or(false);
            Ok(json!({ "ok": ok }))
        }

        "audio:set-app-mute" => {
            let pid = arg(0).as_u64().unwrap_or(0) as u32;
            let muted = arg(1).as_bool().unwrap_or(false);
            let ok = tokio::task::spawn_blocking(move || audio::set_app_mute(pid, muted))
                .await
                .unwrap_or(false);
            Ok(json!({ "ok": ok }))
        }

        "audio:voicemeeter-set" => {
            let payload = arg(0);
            let kind = payload["kind"].as_str().unwrap_or("bus").to_string();
            let index = payload["index"].as_u64().unwrap_or(0) as u32;
            let param = payload["param"].as_str().unwrap_or("volumePct").to_string();
            let value = if let Some(b) = payload["value"].as_bool() {
                if b { 1.0 } else { 0.0 }
            } else {
                payload["value"].as_f64().unwrap_or(0.0) as f32
            };
            let res = tokio::task::spawn_blocking(move || {
                voicemeeter::set_parameter(&kind, index, &param, value)
            })
            .await
            .map_err(|e| e.to_string())??;
            Ok(res)
        }

        "audio:set-routing" => {
            let payload = arg(0);
            let mut patch = serde_json::Map::new();
            if let Some(m) = payload["mode"].as_str() {
                let norm = match m.trim().to_lowercase().as_str() {
                    "windows" | "voicemeeter" | "auto" => m.trim().to_lowercase(),
                    _ => "auto".to_string(),
                };
                patch.insert("audioControlMode".to_string(), json!(norm));
            }
            if let Some(b) = payload["vmBus"].as_i64() {
                patch.insert("audioVoicemeeterBus".to_string(), json!(b.clamp(-1, 7)));
            }
            if let Some(d) = payload["masterDeviceId"].as_str() {
                patch.insert("audioMasterDeviceId".to_string(), json!(d.trim()));
            }
            if !patch.is_empty() {
                st.store.update_settings(Value::Object(patch));
            }
            sync_audio_routing_config(&st);
            st.broadcast_state();
            let mixer = tokio::task::spawn_blocking(audio::get_audio_mixer_state)
                .await
                .unwrap_or_else(|_| json!({}));
            Ok(json!({ "ok": true, "mixer": mixer }))
        }

        "win-style:reset" => {
            st.store.update_settings(json!({ "winStyleEnabled": false }));
            tokio::task::spawn_blocking(win_styler::reset_all_windows)
                .await
                .ok();
            st.broadcast_state();
            Ok(json!({ "ok": true }))
        }

        // ---- 7. Dynamic Shelf ----
        "shelf:toggle" => {
            let (x, y) = popup_dock_coords(&st, 360.0, 440.0, "right");
            let open = open_or_toggle_popup(
                &app,
                "shelf",
                "shelf.html",
                360.0,
                440.0,
                Some(x),
                Some(y),
                true,
                false,
            );
            Ok(json!({ "open": open }))
        }

        "shelf:close" => {
            open_or_toggle_popup(&app, "shelf", "shelf.html", 360.0, 440.0, None, None, true, true);
            Ok(json!({ "ok": true }))
        }

        "shelf:get-items" => Ok(st.store.get_state()["shelfItems"].clone()),

        "shelf:add-items" => {
            let paths = arg(0).as_array().cloned().unwrap_or_default();
            let mut items = st.store.get_state()["shelfItems"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let base_ts = now_ms();
            for (idx, pv) in paths.into_iter().enumerate() {
                if let Some(p) = pv.as_str() {
                    if p.trim().is_empty() {
                        continue;
                    }
                    let path = Path::new(p);
                    items.insert(
                        0,
                        json!({
                            "id": format!("shelf-{base_ts}-{idx}"),
                            "kind": "file",
                            "name": path.file_name().and_then(|n| n.to_str()).unwrap_or(p),
                            "path": p,
                            "addedAt": base_ts
                        }),
                    );
                }
            }
            let saved = st.store.set_shelf_items(Value::Array(items));
            st.emit_all("shelf:changed", saved.clone());
            Ok(saved)
        }

        "shelf:add-text" => {
            let mut text = arg(0).as_str().unwrap_or("").to_string();
            let mut image_url = arg(1).as_str().unwrap_or("").to_string();
            if image_url.is_empty() && text.starts_with("data:image/") {
                image_url = text;
                text = "Bild".to_string();
            }
            if text.trim().is_empty() && image_url.is_empty() {
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    if let Ok(clip_txt) = cb.get_text() {
                        text = clip_txt.trim().to_string();
                    }
                }
            }
            let mut items = st.store.get_state()["shelfItems"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if !text.trim().is_empty() || !image_url.is_empty() {
                let ts = now_ms();
                items.insert(
                    0,
                    json!({
                        "id": format!("shelf-{ts}"),
                        "kind": if image_url.is_empty() { "text" } else { "image" },
                        "name": if image_url.is_empty() {
                            text.chars().take(48).collect::<String>()
                        } else {
                            "Zwischenablage-Bild".to_string()
                        },
                        "text": if image_url.is_empty() { text } else { String::new() },
                        "imageDataUrl": image_url,
                        "addedAt": ts
                    }),
                );
            }
            let saved = st.store.set_shelf_items(Value::Array(items));
            st.emit_all("shelf:changed", saved.clone());
            Ok(saved)
        }

        "shelf:pick-files" => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            app.dialog().file().pick_files(move |files| {
                let paths: Vec<String> = files
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|p| p.into_path().ok())
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                let _ = tx.send(paths);
            });
            let picked = rx.await.unwrap_or_default();
            let mut items = st.store.get_state()["shelfItems"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let base_ts = now_ms();
            for (idx, p) in picked.into_iter().enumerate() {
                let path = Path::new(&p);
                items.insert(
                    0,
                    json!({
                        "id": format!("shelf-{base_ts}-{idx}"),
                        "kind": "file",
                        "name": path.file_name().and_then(|n| n.to_str()).unwrap_or(&p),
                        "path": p,
                        "addedAt": base_ts
                    }),
                );
            }
            let saved = st.store.set_shelf_items(Value::Array(items));
            st.emit_all("shelf:changed", saved.clone());
            Ok(saved)
        }

        "shelf:remove-item" => {
            let id = arg(0).as_str().unwrap_or("").to_string();
            let mut items = st.store.get_state()["shelfItems"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            items.retain(|i| i["id"].as_str() != Some(id.as_str()));
            let saved = st.store.set_shelf_items(Value::Array(items));
            st.emit_all("shelf:changed", saved.clone());
            Ok(saved)
        }

        "shelf:clear" => {
            let saved = st.store.set_shelf_items(Value::Array(Vec::new()));
            st.emit_all("shelf:changed", saved.clone());
            Ok(saved)
        }

        "shelf:set-pinned" => {
            let pinned = arg(0).as_bool().unwrap_or(false);
            st.store
                .update_settings(json!({ "dynamicShelfPinned": pinned }));
            if let Some(w) = app.get_webview_window("shelf") {
                let _ = w.set_always_on_top(pinned);
            }
            Ok(json!({ "ok": true, "pinned": pinned }))
        }

        // ---- 8. Multi-Monitor Window Snap Zones ----
        "snap:open" => {
            let open = open_snap_overlay(&app, &st);
            Ok(json!({ "ok": true, "open": open }))
        }

        "snap:close" => {
            if let Some(w) = app.get_webview_window("snap-overlay") {
                let _ = w.hide();
            }
            Ok(json!({ "ok": true }))
        }

        "snap:layouts" => Ok(serde_json::to_value(portals_rules::get_snap_layouts_map()).unwrap_or_default()),

        "snap:select-zone" => {
            if let Some(w) = app.get_webview_window("snap-overlay") {
                let _ = w.hide();
            }
            let payload = arg(0);
            let hwnd = payload["hwnd"]
                .as_i64()
                .map(|h| h as isize)
                .filter(|&h| h != 0)
                .unwrap_or_else(|| st.snap_target_hwnd.load(Ordering::Relaxed));

            let mons = win32_shell::get_monitors();
            let primary = mons.iter().find(|m| m.is_primary).or_else(|| mons.first());
            let sf = primary.map(|m| m.scale_factor.max(1.0)).unwrap_or(1.0);

            let (x, y, w, h) = if let (Some(m), Some(layout_id), Some(zone_idx)) = (
                primary,
                payload["layoutId"].as_str(),
                payload["zoneIndex"].as_u64().filter(|&n| n >= 1),
            ) {
                let gap = st.store.get_state()["settings"]["snapZonesGap"]
                    .as_i64()
                    .unwrap_or(8) as i32;
                let phys_gap = ((gap as f64) * sf).round() as i32;
                let rects = portals_rules::compute_zone_rects(
                    portals_rules::WorkArea {
                        x: m.work_x,
                        y: m.work_y,
                        width: m.work_width,
                        height: m.work_height,
                    },
                    layout_id,
                    phys_gap,
                );
                if let Some(z) = rects.get((zone_idx as usize).saturating_sub(1)) {
                    (z.x, z.y, z.width, z.height)
                } else {
                    let z = if payload["zone"].is_object() { &payload["zone"] } else { &payload };
                    (
                        (z["x"].as_f64().unwrap_or(0.0) * sf).round() as i32,
                        (z["y"].as_f64().unwrap_or(0.0) * sf).round() as i32,
                        (z["width"].as_f64().unwrap_or(800.0) * sf).round() as i32,
                        (z["height"].as_f64().unwrap_or(600.0) * sf).round() as i32,
                    )
                }
            } else {
                let z = if payload["zone"].is_object() { &payload["zone"] } else { &payload };
                (
                    (z["x"].as_f64().unwrap_or(0.0) * sf).round() as i32,
                    (z["y"].as_f64().unwrap_or(0.0) * sf).round() as i32,
                    (z["width"].as_f64().unwrap_or(800.0) * sf).round() as i32,
                    (z["height"].as_f64().unwrap_or(600.0) * sf).round() as i32,
                )
            };

            let ok = tokio::task::spawn_blocking(move || win32_shell::snap_window(hwnd, x, y, w, h))
                .await
                .unwrap_or(false);
            Ok(json!({ "ok": ok }))
        }

        "snap:set-layout" => {
            let layout_id = arg(0).as_str().unwrap_or("halves").to_string();
            st.store.update_settings(json!({
                "snapZonesLayoutId": layout_id,
                "snapLayoutId": layout_id
            }));
            st.broadcast_state();
            Ok(json!({ "ok": true, "layoutId": layout_id }))
        }

        // ---- 9. Screenshot & NVIDIA Clip Hub ----
        "screenshots:scan" => {
            let limit = arg(0).as_u64().map(|n| n as usize);
            let s = st.store.get_state()["settings"].clone();
            let custom_dirs: Vec<String> = s["screenshotCustomDirs"]
                .as_str()
                .or_else(|| s["screenshotCustomDir"].as_str())
                .unwrap_or("")
                .split(|c| c == ';' || c == '\n')
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(str::to_string)
                .collect();
            let res = tokio::task::spawn_blocking(move || {
                portals_rules::scan_media_captures(&custom_dirs, limit)
            })
            .await
            .map(|r| serde_json::to_value(r).unwrap_or_default())
            .unwrap_or_else(|_| json!({ "items": [], "folders": [] }));
            Ok(res)
        }

        "screenshots:folders" => {
            let s = st.store.get_state()["settings"].clone();
            let custom_dirs: Vec<String> = s["screenshotCustomDirs"]
                .as_str()
                .or_else(|| s["screenshotCustomDir"].as_str())
                .unwrap_or("")
                .split(|c| c == ';' || c == '\n')
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(str::to_string)
                .collect();
            let folders: Vec<Value> = portals_rules::discover_capture_folders(&custom_dirs)
                .into_iter()
                .map(|f| {
                    let label = Path::new(&f)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&f)
                        .to_string();
                    json!({ "path": f, "label": label })
                })
                .collect();
            Ok(Value::Array(folders))
        }

        "screenshots:copy-image" => {
            let fp = arg(0).as_str().unwrap_or("").to_string();
            let res = tokio::task::spawn_blocking(move || {
                portals_rules::copy_image_to_clipboard(&fp)
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            match res {
                Ok(()) => Ok(json!({ "ok": true })),
                Err(e) => Ok(json!({ "ok": false, "error": e })),
            }
        }

        "screenshots:clear-cache" => {
            portals_rules::clear_thumbnail_cache();
            Ok(json!({ "ok": true }))
        }

        "screenshots:pick-dir" => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            app.dialog().file().pick_folder(move |f| {
                let p = f
                    .and_then(|fp| fp.into_path().ok())
                    .map(|pb| pb.to_string_lossy().into_owned());
                let _ = tx.send(p);
            });
            if let Ok(Some(dir)) = rx.await {
                st.store.update_settings(json!({
                    "screenshotCustomDirs": dir,
                    "screenshotCustomDir": dir
                }));
                st.broadcast_state();
                return Ok(json!({ "ok": true, "dir": dir }));
            }
            Ok(json!({ "ok": false }))
        }

        _ => Ok(json!({ "ok": false, "error": format!("Unbekannter Kanal: {channel}") })),
    }
}

#[tauri::command]
fn dp_send(app: AppHandle, state: State<'_, Arc<AppState>>, channel: String, args: Vec<Value>) {
    let _ = (app, state, channel, args);
}

// ============================================================================
// Tauri v2 Application Entry Point
// ============================================================================

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    win32_shell::ensure_dpi_aware();

    let app_store = Arc::new(AppStore::new());
    app_store.load();
    // Automatically prune any uninstalled/deleted programs from fences on startup
    let _ = app_store.prune_missing_fence_items();

    let telemetry = Arc::new(TelemetryEngine::new());
    let cb_slot: Arc<std::sync::OnceLock<Arc<AppState>>> = Arc::new(std::sync::OnceLock::new());
    let callbacks = Arc::new(DeskPulsePhoneCallbacks {
        state: Arc::clone(&cb_slot),
    });

    let initial_phone_cfg = build_phone_sync_config(&app_store, None);
    let phone_sync = Arc::new(PhoneSyncServer::new(initial_phone_cfg, callbacks));

    let app_state = Arc::new(AppState {
        store: app_store,
        telemetry,
        phone_sync,
        audio_fft: Mutex::new(None),
        appbar_guard: Mutex::new(None),
        ai_call_active: AtomicBool::new(false),
        wallpaper_paused: AtomicBool::new(false),
        fullscreen_active: AtomicBool::new(false),
        window_picker_hovered: AtomicBool::new(false),
        snap_target_hwnd: AtomicIsize::new(0),
        last_external_fg_hwnd: AtomicIsize::new(0),
        quitting: AtomicBool::new(false),
        clipboard_history: Mutex::new(Vec::new()),
        desktop_sort_undo: Mutex::new(None),
        weather_cache: Mutex::new(HashMap::new()),
        app_handle: Mutex::new(None),
        hidden_paths: Mutex::new(HashSet::new()),
        active_sleep_timer: Mutex::new(None),
        popup_last_shown: Mutex::new(HashMap::new()),
        dock_repin_gen: AtomicU64::new(0),
        april_wake_gen: AtomicU64::new(0),
    });
    let _ = cb_slot.set(Arc::clone(&app_state));

    let state_for_setup = Arc::clone(&app_state);
    let state_for_win = Arc::clone(&app_state);

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, shortcut, event| {
                    if event.state != ShortcutState::Pressed {
                        return;
                    }
                    let Some(st) = app.try_state::<Arc<AppState>>() else {
                        return;
                    };
                    let s = shortcut.to_string().to_lowercase();
                    if s.contains("alt") && s.contains("space") {
                        open_or_toggle_popup(
                            app,
                            "spotlight",
                            "spotlight.html",
                            660.0,
                            480.0,
                            None,
                            None,
                            true,
                            false,
                        );
                    } else if s.contains("alt") && s.contains("keyd") {
                        let cur = st.store.get_state()["settings"]["fencesVisible"]
                            .as_bool()
                            .unwrap_or(true);
                        st.store.update_settings(json!({ "fencesVisible": !cur }));
                        sync_fences_windows(app, &st);
                        sync_widgets_windows(app, &st);
                        st.broadcast_state();
                    } else if s.contains("alt") && s.contains("keyc") {
                        let (x, y) = popup_dock_coords(&st, 380.0, 560.0, "right");
                        open_or_toggle_popup(
                            app,
                            "control-center",
                            "control-center.html",
                            380.0,
                            560.0,
                            Some(x),
                            Some(y),
                            true,
                            false,
                        );
                    } else if s.contains("alt") && s.contains("keys") {
                        let (x, y) = popup_dock_coords(&st, 360.0, 440.0, "right");
                        open_or_toggle_popup(
                            app,
                            "shelf",
                            "shelf.html",
                            360.0,
                            440.0,
                            Some(x),
                            Some(y),
                            true,
                            false,
                        );
                    } else if s.contains("alt") && s.contains("keya") {
                        let (x, y) = popup_dock_coords(&st, 430.0, 620.0, "right");
                        open_or_toggle_popup(
                            app,
                            "ai-assist",
                            "ai-assist.html",
                            430.0,
                            620.0,
                            Some(x),
                            Some(y),
                            true,
                            false,
                        );
                    } else if s.contains("alt") && s.contains("keyn") {
                        let (cx, cy) = win32_shell::get_cursor_pos();
                        st.store.create_fence(json!({
                            "title": "Neue Kachel",
                            "x": (cx - 140).max(20),
                            "y": (cy - 30).max(20),
                            "width": 320,
                            "height": 260
                        }));
                        sync_fences_windows(app, &st);
                        st.broadcast_state();
                    } else if s.contains("alt") && s.contains("keyz") {
                        open_snap_overlay(app, &st);
                    }
                })
                .build(),
        )
        .manage(Arc::clone(&app_state))
        .invoke_handler(tauri::generate_handler![dp_invoke, dp_send])
        .on_window_event(move |window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let label = window.label();
                if !state_for_win.quitting.load(Ordering::Relaxed)
                    && (label == "studio" || label == "ai-assist")
                {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            *state_for_setup.app_handle.lock() = Some(handle.clone());

            // 1. System Tray (Never quit on close; explicit Kill button in Tray & Studio)
            let show_studio = MenuItem::with_id(app, "tray_studio", "DeskPulse Studio öffnen", true, None::<&str>)?;
            let toggle_fences = MenuItem::with_id(app, "tray_fences", "Kacheln ein-/ausblenden (Alt+D)", true, None::<&str>)?;
            let toggle_ai = MenuItem::with_id(app, "tray_ai", "KI-Assistent öffnen (Alt+A)", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let kill_app = MenuItem::with_id(app, "tray_kill", "DeskPulse komplett beenden (Kill)", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_studio, &toggle_fences, &toggle_ai, &sep, &kill_app])?;

            let st_tray = Arc::clone(&state_for_setup);
            let mut tray_builder = TrayIconBuilder::with_id("deskpulse-tray")
                .menu(&menu)
                .tooltip("DeskPulse Studio v3.0 (Rust)")
                .on_menu_event(move |app, ev| match ev.id.as_ref() {
                    "tray_studio" => open_studio_window(app, None),
                    "tray_fences" => {
                        let cur = st_tray.store.get_state()["settings"]["fencesVisible"]
                            .as_bool()
                            .unwrap_or(true);
                        st_tray.store.update_settings(json!({ "fencesVisible": !cur }));
                        sync_fences_windows(app, &st_tray);
                        sync_widgets_windows(app, &st_tray);
                        st_tray.broadcast_state();
                    }
                    "tray_ai" => {
                        let (x, y) = popup_dock_coords(&st_tray, 430.0, 620.0, "right");
                        open_or_toggle_popup(app, "ai-assist", "ai-assist.html", 430.0, 620.0, Some(x), Some(y), true, false);
                    }
                    "tray_kill" => clean_shutdown(app, &st_tray),
                    _ => {}
                })
                .on_tray_icon_event(|tray, ev| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = ev
                    {
                        open_studio_window(tray.app_handle(), None);
                    }
                });
            if let Some(icon) = app.default_window_icon().cloned() {
                tray_builder = tray_builder.icon(icon);
            }
            let _ = tray_builder.build(app);

            // 2. Register Global Shortcuts (best-effort)
            for combo in ["Alt+D", "Alt+N", "Alt+C", "Alt+Space", "Alt+S", "Alt+A", "Alt+Z"] {
                let _ = app.global_shortcut().register(combo);
            }

            // 3. Start Phone-Sync LAN Server (with Instant Auto-Pair + Zero-Logout)
            let st_phone = Arc::clone(&state_for_setup);
            let handle_phone = handle.clone();
            tauri::async_runtime::spawn(async move {
                let st_now = st_phone.store.get_state();
                let enabled = st_now["settings"]["phoneSyncEnabled"]
                    .as_bool()
                    .unwrap_or(true);
                let had_collision_port = st_now["settings"]["phoneSyncPort"].as_u64()
                    == Some(phone_sync::DISCOVERY_PORT as u64);
                if enabled {
                    let cfg = build_phone_sync_config(&st_phone.store, Some(&handle_phone));
                    if let Ok(status) = st_phone.phone_sync.start(Some(cfg)).await {
                        if had_collision_port && status.port == phone_sync::DEFAULT_PORT {
                            st_phone.store.update_settings(json!({
                                "phoneSyncToken": status.token,
                                "phoneSyncPort": phone_sync::DEFAULT_PORT
                            }));
                        } else {
                            st_phone.store.update_settings(json!({
                                "phoneSyncToken": status.token
                            }));
                        }
                    }
                }
            });

            // 4. Spawn all desktop windows (Wallpapers, Fences, Widgets, Taskbar/Dock) + Show Studio
            sync_autostart_registry(&state_for_setup);
            sync_all_windows(&handle, &state_for_setup);
            sync_audio_routing_config(&state_for_setup);
            win_styler::start_window_styler();
            sync_win_style_config(&state_for_setup);
            sync_win_anim_config(&state_for_setup);
            win_anim::start_window_animator();

            let launched_by_autostart =
                std::env::args().any(|a| a.eq_ignore_ascii_case("--autostart"));
            let start_in_tray = state_for_setup.store.get_state()["settings"]["startInTray"]
                .as_bool()
                .unwrap_or(true);
            if !(launched_by_autostart && start_in_tray) {
                open_studio_window(&handle, None);
            }

            // Re-apply last restored backup / Papierkorb desktop icon positions once Explorer is ready after boot
            {
                let store_boot = Arc::clone(&state_for_setup.store);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(2200));
                    let st_boot = store_boot.get_state();
                    let active = st_boot["settings"]["deskPulseActive"].as_bool().unwrap_or(true);
                    if !active {
                        return;
                    }
                    let fences_empty = st_boot["fences"]
                        .as_array()
                        .map(|a| a.is_empty())
                        .unwrap_or(true);
                    let last_id = st_boot["settings"]["lastRestoredBackupId"]
                        .as_str()
                        .unwrap_or("")
                        .to_string();
                    let orig_id = st_boot["settings"]["originalWindowsBackupId"]
                        .as_str()
                        .unwrap_or("")
                        .to_string();
                    let target_id = if !last_id.is_empty() {
                        last_id
                    } else if fences_empty {
                        orig_id
                    } else {
                        String::new()
                    };
                    let restored = ensure_backup_icon_positions(&store_boot, &target_id);
                    if restored == 0 {
                        std::thread::sleep(Duration::from_millis(3000));
                        let _ = ensure_backup_icon_positions(&store_boot, &target_id);
                    }
                });
            }

            // 5. Fullscreen / Gaming Detector + Foreground Tracker + Auto-Prune Background Thread
            let st_bg = Arc::clone(&state_for_setup);
            let handle_bg = handle.clone();
            std::thread::Builder::new()
                .name("deskpulse-bg-monitor".into())
                .spawn(move || {
                    let self_pid = std::process::id();
                    let mut last_fg: isize = 0;
                    let mut last_clip = String::new();
                    let mut last_media_sig = String::new();
                    let mut tick: u64 = 0;
                    loop {
                        std::thread::sleep(Duration::from_millis(180));
                        if st_bg.quitting.load(Ordering::Relaxed) {
                            break;
                        }
                        tick += 1;

                        // Foreground window tracking (saves last non-DeskPulse HWND so Taskbar click reliably minimizes!)
                        let fg = win32_shell::get_foreground_hwnd();
                        if fg != 0 && win32_shell::get_window_pid(fg) != self_pid {
                            st_bg.last_external_fg_hwnd.store(fg, Ordering::Relaxed);
                        }
                        if fg != last_fg {
                            last_fg = fg;
                            let _ = handle_bg.emit("system:fg-changed", json!({ "hwnd": fg }));
                        }

                        // Fullscreen detection every ~360ms
                        if tick % 2 == 0 {
                            let fs = win32_shell::is_foreground_fullscreen();
                            let prev_fs = st_bg.fullscreen_active.swap(fs, Ordering::Relaxed);
                            if fs != prev_fs {
                                let pause_on_fs = st_bg.store.get_state()["settings"]
                                    ["liveWallpaperPauseFullscreen"]
                                    .as_bool()
                                    .unwrap_or(true);
                                let should_pause = fs && pause_on_fs;
                                let prev_paused =
                                    st_bg.wallpaper_paused.swap(should_pause, Ordering::Relaxed);
                                if prev_paused != should_pause {
                                    let _ = handle_bg
                                        .emit("wallpaper:pause", json!({ "paused": should_pause }));
                                }
                                sync_dock_window(&handle_bg, &st_bg);
                            }
                        }

                        // Media & Clipboard sync every ~1s
                        if tick % 6 == 0 {
                            let media = win32_shell::get_active_media_info();
                            let sig = format!(
                                "{}|{}|{}",
                                media["status"].as_str().unwrap_or(""),
                                media["title"].as_str().unwrap_or(""),
                                media["artist"].as_str().unwrap_or("")
                            );
                            if sig != last_media_sig {
                                last_media_sig = sig;
                                let _ = handle_bg.emit("media:changed", media);
                            }

                            if let Ok(mut cb) = arboard::Clipboard::new() {
                                if let Ok(txt) = cb.get_text() {
                                    if !txt.is_empty() && txt != last_clip {
                                        last_clip = txt.clone();
                                        push_clipboard_entry(&st_bg, &txt);
                                        st_bg.phone_sync.push_pc_clipboard(&txt);
                                    }
                                }
                            }
                        }

                        // Periodic auto-prune of deleted/uninstalled programs every ~15s
                        if tick % 80 == 0 {
                            let removed = st_bg.store.prune_missing_fence_items();
                            if removed > 0 {
                                sync_desktop_hidden_items(&st_bg);
                                st_bg.broadcast_state();
                            }
                        }
                    }
                })
                .ok();

            // 6. Live Desktop File-System Watcher (instant auto-prune when apps are uninstalled!)
            let st_watch = Arc::clone(&state_for_setup);
            std::thread::Builder::new()
                .name("deskpulse-desktop-watcher".into())
                .spawn(move || {
                    let st_cb = Arc::clone(&st_watch);
                    let Ok(mut watcher) =
                        notify::recommended_watcher(move |res: Result<notify::Event, _>| {
                            if let Ok(ev) = res {
                                if matches!(
                                    ev.kind,
                                    notify::EventKind::Remove(_) | notify::EventKind::Modify(_)
                                ) {
                                    let removed = st_cb.store.prune_missing_fence_items();
                                    if removed > 0 {
                                        sync_desktop_hidden_items(&st_cb);
                                        st_cb.broadcast_state();
                                    }
                                }
                            }
                        })
                    else {
                        return;
                    };

                    if let Ok(profile) = std::env::var("USERPROFILE") {
                        let user_desktop = PathBuf::from(profile).join("Desktop");
                        if user_desktop.exists() {
                            let _ = watcher.watch(&user_desktop, RecursiveMode::NonRecursive);
                        }
                    }
                    let pub_desktop = PathBuf::from(r"C:\Users\Public\Desktop");
                    if pub_desktop.exists() {
                        let _ = watcher.watch(&pub_desktop, RecursiveMode::NonRecursive);
                    }

                    loop {
                        std::thread::sleep(Duration::from_secs(10));
                        if st_watch.quitting.load(Ordering::Relaxed) {
                            break;
                        }
                    }
                })
                .ok();

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building DeskPulse Studio v3.0");

    let state_for_exit = Arc::clone(&app_state);
    app.run(move |_app_handle, event| {
        if matches!(
            event,
            tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
        ) {
            state_for_exit.phone_sync.stop_sync();
            let _ = state_for_exit.store.save();
        }
    });
}
