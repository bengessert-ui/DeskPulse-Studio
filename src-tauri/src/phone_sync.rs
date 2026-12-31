//! DeskPulse Studio v3.1 — Native Rust Axum Phone-Sync Server & UDP LAN Discovery
//!
//! Full 1:1 native port of `src/phone-sync.js` + v3.1 Obsidian-Glass Command Deck:
//! - Axum 0.8 HTTP/SSE/MJPEG server on `0.0.0.0:47821` (with automatic port fallback)
//! - 6-digit pairing token authentication (`?token=`, `X-DP-Token`, or `Authorization: Bearer`)
//! - Full 6-tab Obsidian-Glass Mobile Command Deck HTML UI with April KI & injected `BOOT` JSON
//! - Unauthenticated Android companion APK download (`/download/deskpulse-mobile.apk`)
//! - Real-time Server-Sent Events (`/api/events`: `init`, `clipboard`, `pc-files`, `config`, `ring`, `shutdown`)
//! - Raw binary stream & JSON base64 (single + chunked) file uploads up to 50 MB
//! - Sequential MJPEG live remote desktop streaming (`/api/screen-stream`, max 2 concurrent streams)
//! - Streaming file explorer downloads with HTTP 206 Partial Content byte-range support
//! - Tokio UDP LAN auto-discovery responder on `0.0.0.0:47822` (`DESKPULSE_DISCOVER`)
//! - Pure-Rust ISO/IEC 18004 QR SVG generator via `qrcode` crate

#![allow(dead_code)]

use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::net::{SocketAddr, UdpSocket as StdUdpSocket};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use parking_lot::{Mutex, RwLock};
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use qrcode::{Color, EcLevel, QrCode};
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_stream::wrappers::{ReceiverStream, UnboundedReceiverStream};

pub const DEFAULT_PORT: u16 = 47821;
pub const DISCOVERY_PORT: u16 = 47822;
pub const DESKTOP_VERSION: &str = "3.5.0";
pub const MOBILE_APP_VERSION_NAME: &str = "3.5.0";
pub const MOBILE_APP_VERSION_CODE: u32 = 12;

const MAX_UPLOAD_BYTES: usize = 50 * 1024 * 1024; // 50 MB
const MAX_JSON_BODY_BYTES: usize = 70 * 1024 * 1024; // ~50 MB raw + base64 overhead
const MAX_RECENT_EVENTS: usize = 50;
const MAX_SHARED_FILES: usize = 50;
const CHUNK_SESSION_TTL_MS: u64 = 15 * 60 * 1000;
const MAX_CONCURRENT_MJPEG: usize = 2;

const URI_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

// ============================================================================
// Public Data Models (camelCase JSON matching DeskPulse Studio UI & Android APK)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneSyncFeatures {
    pub clipboard_sync: bool,
    pub file_drop: bool,
    pub remote_control: bool,
    pub notifications: bool,
}

impl Default for PhoneSyncFeatures {
    fn default() -> Self {
        Self {
            clipboard_sync: true,
            file_drop: true,
            remote_control: true,
            notifications: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneSyncConfig {
    pub port: Option<u16>,
    pub allow_port_fallback: Option<bool>,
    pub preferred_ip: Option<String>,
    pub pair_token: Option<String>,
    pub pc_name: Option<String>,
    pub drop_folder: Option<String>,
    pub volume: Option<u8>,
    pub apk_path: Option<String>,
    pub auto_pair_lan: Option<bool>,
    pub features: Option<PhoneSyncFeatures>,
    pub clipboard_sync: Option<bool>,
    pub file_drop: Option<bool>,
    pub remote_control: Option<bool>,
    pub notifications: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneBattery {
    pub level: u8,
    pub charging: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastPhoneBattery {
    pub level: u8,
    pub charging: bool,
    pub device_name: String,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedDevice {
    pub id: String,
    pub name: String,
    pub ip: String,
    pub connected_at: u64,
    pub last_seen: u64,
    pub battery: Option<PhoneBattery>,
    pub online: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentEvent {
    pub id: String,
    #[serde(rename = "type")]
    pub event_type: String,
    pub title: String,
    pub detail: String,
    pub timestamp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicPcFile {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub ext: String,
    pub shared_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedFileResponse {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub ext: String,
    pub shared_at: u64,
    pub download_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushResult {
    pub ok: bool,
    pub clients_notified: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceivedFileInfo {
    pub name: String,
    pub saved_path: String,
    pub size: u64,
    pub device_name: String,
    pub ip: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneNotification {
    pub title: String,
    pub message: String,
    pub device_name: String,
    pub ip: String,
    pub timestamp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneSyncStatus {
    pub running: bool,
    pub url: String,
    pub qr_svg: String,
    pub ip: String,
    pub port: u16,
    pub token: String,
    pub connected_devices: Vec<ConnectedDevice>,
    pub recent_events: Vec<RecentEvent>,
    pub last_phone_battery: Option<LastPhoneBattery>,
    pub features: PhoneSyncFeatures,
    pub drop_folder: String,
    pub shared_files_count: usize,
    pub auto_pair_lan: bool,
    pub apk_available: bool,
    pub apk_download_url: String,
}

#[derive(Debug, Clone, Default)]
pub struct ScreenPreviewOpts {
    pub display_id: Option<String>,
    pub width: Option<u32>,
    pub quality: Option<u8>,
}

#[derive(Debug, Clone)]
pub struct FsListOpts {
    pub sort: String,
    pub q: String,
    pub show_hidden: bool,
}

#[derive(Debug, Clone)]
pub struct TaskListOpts {
    pub sort: String,
    pub limit: usize,
    pub q: String,
}

#[derive(Debug, Clone)]
pub enum FsResolveResult {
    Found {
        path: PathBuf,
        name: Option<String>,
        mime_type: Option<String>,
    },
    Error {
        status_code: u16,
        error: String,
    },
}

// ============================================================================
// PhoneSyncCallbacks Trait (Clean wiring point for lib.rs)
// ============================================================================

/// Callback interface wired by `lib.rs` to connect the Phone-Sync server
/// to Windows APIs, DeskPulse state, AI engine, Audio Mixer, and File Explorer.
/// Every method has a safe default no-op implementation.
pub trait PhoneSyncCallbacks: Send + Sync + 'static {
    fn on_clipboard_from_phone(&self, _text: String) {}
    fn on_file_from_phone(&self, _info: ReceivedFileInfo) {}
    fn on_media_action(&self, _action: String) {}
    fn on_volume_change(&self, _volume: u8) {}
    fn on_quick_action(&self, _action: String) {}

    fn on_get_telemetry(&self) -> BoxFuture<Value> {
        Box::pin(async { json!({}) })
    }
    fn on_get_audio_mixer(&self) -> BoxFuture<Value> {
        Box::pin(async { json!({ "devices": [], "sessions": [] }) })
    }
    fn on_set_audio_device(&self, _device_id: String) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false }) })
    }
    fn on_set_app_volume(&self, _pid: u32, _volume: f64) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false }) })
    }
    fn on_set_app_mute(&self, _pid: u32, _muted: bool) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false }) })
    }
    fn on_voicemeeter_set(&self, _payload: Value) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false, "error": "Voicemeeter nicht verfügbar." }) })
    }
    fn on_audio_set_routing(&self, _payload: Value) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false }) })
    }
    fn on_get_design_tokens(&self) -> BoxFuture<Value> {
        Box::pin(async {
            json!({
                "ok": true,
                "accentColor": "#38bdf8",
                "themeId": "glass-dark",
                "surfaceStyle": "glass",
                "mode": "dark"
            })
        })
    }

    fn on_get_apps_and_windows(&self) -> BoxFuture<Value> {
        Box::pin(async { json!({ "pinned": [], "windows": [] }) })
    }
    fn on_launch_app(&self, _path: String) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false }) })
    }
    fn on_focus_window(&self, _hwnd: i64) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false }) })
    }
    fn on_close_window(&self, _hwnd: i64) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false }) })
    }

    fn on_mouse_input(&self, _payload: Value) {}
    fn on_keyboard_input(&self, _payload: Value) {}

    fn on_get_monitors(&self) -> BoxFuture<Value> {
        Box::pin(async { json!({ "monitors": [] }) })
    }
    fn on_screen_preview(&self, _opts: ScreenPreviewOpts) -> BoxFuture<Option<Vec<u8>>> {
        Box::pin(async { None })
    }

    fn on_fs_roots(&self) -> BoxFuture<Value> {
        Box::pin(async { json!({ "quick": [], "drives": [] }) })
    }
    fn on_fs_list(&self, _dir_path: String, _opts: FsListOpts) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false, "error": "Datei-Explorer nicht verfügbar." }) })
    }
    fn on_fs_resolve_file(&self, _req_path: String) -> BoxFuture<FsResolveResult> {
        Box::pin(async {
            FsResolveResult::Error {
                status_code: 404,
                error: "Datei nicht gefunden oder nicht freigegeben.".to_string(),
            }
        })
    }
    fn on_fs_open_on_pc(&self, _path: String, _reveal: bool) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false, "error": "Öffnen am PC nicht verfügbar." }) })
    }

    fn on_get_tasks(&self, _opts: TaskListOpts) -> BoxFuture<Value> {
        Box::pin(async { json!({ "tasks": [] }) })
    }
    fn on_kill_task(&self, _pid: u32, _force: bool) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false, "error": "Task-Manager nicht verfügbar." }) })
    }
    fn on_focus_task(&self, _pid: u32, _hwnd: i64) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false }) })
    }
    fn on_open_url(&self, _url: String) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false, "error": "URL-Öffner nicht verfügbar." }) })
    }

    fn on_deskpulse_toggle(&self, _key: String) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false }) })
    }
    fn on_power_action(&self, _action: String) -> BoxFuture<()> {
        Box::pin(async {})
    }
    fn on_sleep_timer(&self, _minutes: u32) -> Value {
        json!({ "active": false })
    }

    fn on_get_themes_and_wallpapers(&self) -> BoxFuture<Value> {
        Box::pin(async { json!({ "themes": [], "wallpapers": [] }) })
    }
    fn on_apply_theme_or_wallpaper(&self, _payload: Value) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false }) })
    }
    fn on_ai_ask(&self, _prompt: String, _include_screen: bool) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false, "answer": "KI nicht verfügbar." }) })
    }
    fn on_get_ai_history(&self) -> BoxFuture<Value> {
        Box::pin(async { json!([]) })
    }
    fn on_get_ai_memories(&self) -> BoxFuture<Value> {
        Box::pin(async { json!([]) })
    }
    fn on_add_ai_memory(&self, _fact: String) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false }) })
    }
    fn on_list_backups(&self) -> BoxFuture<Value> {
        Box::pin(async { json!([]) })
    }
    fn on_restore_backup(&self, _id: String) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false }) })
    }
    fn on_get_launcher_apps(&self) -> BoxFuture<Value> {
        Box::pin(async { json!([]) })
    }
    fn on_run_macro(&self, _macro_id: String) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false }) })
    }
    fn on_set_brightness(&self, _level: i32) -> BoxFuture<Value> {
        Box::pin(async { json!({ "ok": false }) })
    }

    fn on_notify_from_phone(&self, _payload: PhoneNotification) {}
    fn on_pulse_suite_event(&self, _event_type: String, _title: String, _message: String) {}
    fn on_device_status(&self, _device: ConnectedDevice) {}
    fn on_status_change(&self, _status: PhoneSyncStatus) {}
}

/// Default no-op callback implementation for standalone testing or incremental wiring.
pub struct NoopPhoneSyncCallbacks;
impl PhoneSyncCallbacks for NoopPhoneSyncCallbacks {}

// ============================================================================
// Pure-Rust QR SVG Generator (via `qrcode` crate)
// ============================================================================

/// Generates a crisp, scannable ISO/IEC 18004 SVG QR code using the `qrcode` crate
/// with horizontally merged SVG `<path>` runs.
pub fn generate_qr_svg(text: &str, size: Option<u32>) -> Result<String, String> {
    let qr = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M)
        .or_else(|_| QrCode::with_error_correction_level(text.as_bytes(), EcLevel::L))
        .map_err(|e| format!("QR encode error: {e}"))?;

    let width = qr.width();
    let colors = qr.to_colors();
    let quiet_zone: usize = 4;
    let dim = width + quiet_zone * 2;

    let mut path_data = String::with_capacity(width * width);
    for r in 0..width {
        let mut c = 0;
        while c < width {
            if colors[r * width + c] == Color::Dark {
                let start = c;
                while c < width && colors[r * width + c] == Color::Dark {
                    c += 1;
                }
                let len = c - start;
                use std::fmt::Write as _;
                let _ = write!(
                    path_data,
                    "M{} {}h{}v1h-{}z",
                    start + quiet_zone,
                    r + quiet_zone,
                    len,
                    len
                );
            } else {
                c += 1;
            }
        }
    }

    let size_attr = match size {
        Some(s) if s > 0 => format!(r#" width="{s}" height="{s}""#),
        _ => String::new(),
    };

    Ok(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {dim} {dim}"{size_attr} shape-rendering="crispEdges" role="img" aria-label="DeskPulse QR-Code"><rect width="{dim}" height="{dim}" fill="#ffffff"/><path d="{path_data}" fill="#0f172a"/></svg>"##
    ))
}

// ============================================================================
// Network, Security & Filesystem Helpers
// ============================================================================

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn random_hex(bytes_len: usize) -> String {
    let mut rng = rand::thread_rng();
    let mut s = String::with_capacity(bytes_len * 2);
    for _ in 0..bytes_len {
        let b: u8 = rng.gen();
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
    }
    s
}

pub fn generate_pair_token() -> String {
    let mut rng = rand::thread_rng();
    rng.gen_range(100_000..1_000_000).to_string()
}

fn normalize_token(token: Option<&str>) -> Option<String> {
    let trimmed = token?.trim();
    if trimmed.len() >= 4 {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn safe_token_eq(provided: &str, expected: &str) -> bool {
    let a = provided.as_bytes();
    let b = expected.as_bytes();
    if a.is_empty() || a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn is_valid_ipv4(ip: &str) -> bool {
    ip.parse::<std::net::Ipv4Addr>().is_ok()
}

/// Detects the best non-loopback LAN IPv4 address using the OS routing table
/// (UDP connect does not transmit any packets).
pub fn detect_best_lan_ip(preferred: Option<&str>) -> String {
    if let Some(pref) = preferred {
        let trimmed = pref.trim();
        if is_valid_ipv4(trimmed) {
            return trimmed.to_string();
        }
    }

    const PROBE_TARGETS: &[&str] = &[
        "8.8.8.8:80",
        "1.1.1.1:80",
        "192.168.1.1:80",
        "192.168.0.1:80",
        "10.0.0.1:80",
        "172.16.0.1:80",
    ];

    for target in PROBE_TARGETS {
        if let Ok(sock) = StdUdpSocket::bind("0.0.0.0:0") {
            if sock.connect(target).is_ok() {
                if let Ok(SocketAddr::V4(v4)) = sock.local_addr() {
                    let ip = v4.ip();
                    if !ip.is_loopback() && !ip.is_unspecified() && !ip.is_link_local() {
                        return ip.to_string();
                    }
                }
            }
        }
    }

    "127.0.0.1".to_string()
}

fn default_pc_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "DeskPulse-PC".to_string())
}

fn default_drop_folder() -> PathBuf {
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map(|h| PathBuf::from(h).join("Desktop"))
        .unwrap_or_else(|_| std::env::temp_dir())
}

fn is_reserved_windows_name(stem: &str) -> bool {
    let lower = stem.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}

fn sanitize_filename(raw_name: &str) -> String {
    let decoded = percent_decode_str(raw_name.trim())
        .decode_utf8()
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| raw_name.trim().to_string());

    let base_segment = decoded
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_string();

    let mut cleaned = String::with_capacity(base_segment.len());
    for ch in base_segment.chars() {
        let code = ch as u32;
        if code <= 0x1f
            || code == 0x7f
            || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        {
            cleaned.push('_');
        } else {
            cleaned.push(ch);
        }
    }

    // Collapse whitespace & trim leading/trailing dots and spaces
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim_matches(|c: char| c == '.' || c.is_whitespace());

    let candidate = if trimmed.is_empty() {
        format!("upload_{}.bin", now_ms())
    } else {
        trimmed.to_string()
    };

    let p = Path::new(&candidate);
    let mut stem = p
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("datei")
        .to_string();
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", e.chars().take(19).collect::<String>()))
        .unwrap_or_default();

    if stem.is_empty() {
        stem = "datei".to_string();
    }
    if is_reserved_windows_name(&stem) {
        stem = format!("_{stem}");
    }
    if stem.chars().count() > 140 {
        stem = stem.chars().take(140).collect();
    }

    format!("{stem}{ext}")
}

fn get_unique_file_path(target_dir: &Path, safe_name: &str) -> Result<PathBuf, String> {
    let p = Path::new(safe_name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("datei");
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();

    let mut candidate = target_dir.join(safe_name);
    let mut counter: u32 = 1;
    while candidate.exists() {
        if counter > 9999 {
            candidate = target_dir.join(format!("{stem}_{}{ext}", now_ms()));
            break;
        }
        candidate = target_dir.join(format!("{stem} ({counter}){ext}"));
        counter += 1;
    }

    // Path traversal guard: ensure parent matches target_dir
    if candidate.parent() != Some(target_dir) {
        return Err("Ungültiger Zielpfad".to_string());
    }
    Ok(candidate)
}

fn get_mime_type(file_path: &Path) -> &'static str {
    let ext = file_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" => "text/plain; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "zip" => "application/zip",
        "7z" => "application/x-7z-compressed",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "apk" => "application/vnd.android.package-archive",
        _ => "application/octet-stream",
    }
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn ascii_safe_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii() && (c as u8) >= 0x20 && (c as u8) <= 0x7e && c != '"' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn encode_uri_component(s: &str) -> String {
    utf8_percent_encode(s, URI_ENCODE_SET).to_string()
}

fn normalize_client_ip(addr: Option<SocketAddr>) -> String {
    match addr {
        Some(SocketAddr::V4(v4)) => v4.ip().to_string(),
        Some(SocketAddr::V6(v6)) => {
            if let Some(mapped) = v6.ip().to_ipv4_mapped() {
                mapped.to_string()
            } else {
                v6.ip().to_string()
            }
        }
        None => "unknown".to_string(),
    }
}

fn is_private_lan_addr(addr: SocketAddr) -> bool {
    match addr {
        SocketAddr::V4(v4) => {
            let ip = v4.ip();
            ip.is_private() || ip.is_loopback() || ip.is_link_local()
        }
        SocketAddr::V6(v6) => {
            let ip = v6.ip();
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return mapped.is_private() || mapped.is_loopback() || mapped.is_link_local();
            }
            if ip.is_loopback() {
                return true;
            }
            let seg0 = ip.segments()[0];
            // Unique Local Address (fc00::/7) or Link-Local (fe80::/10)
            (seg0 & 0xfe00) == 0xfc00 || (seg0 & 0xffc0) == 0xfe80
        }
    }
}

fn resolve_apk_path(override_path: Option<&str>) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = override_path {
        if !p.trim().is_empty() {
            candidates.push(PathBuf::from(p));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("build").join("DeskPulse-Mobile.apk"));
            candidates.push(dir.join("resources").join("build").join("DeskPulse-Mobile.apk"));
            candidates.push(dir.join("DeskPulse-Mobile.apk"));
            // Dev mode: target/debug/deskpulse-studio.exe -> ../../.. -> repo root
            if let Some(p1) = dir.parent() {
                candidates.push(p1.join("build").join("DeskPulse-Mobile.apk"));
                if let Some(p2) = p1.parent() {
                    candidates.push(p2.join("build").join("DeskPulse-Mobile.apk"));
                    if let Some(p3) = p2.parent() {
                        candidates.push(p3.join("build").join("DeskPulse-Mobile.apk"));
                    }
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("build").join("DeskPulse-Mobile.apk"));
        if let Some(parent) = cwd.parent() {
            candidates.push(parent.join("build").join("DeskPulse-Mobile.apk"));
        }
    }

    for candidate in candidates {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn merge_ok(val: Value) -> Value {
    match val {
        Value::Object(mut map) => {
            map.entry("ok".to_string()).or_insert(Value::Bool(true));
            Value::Object(map)
        }
        _ => json!({ "ok": true }),
    }
}

fn json_response(status: StatusCode, body: Value) -> Response {
    let mut resp = (status, Json(body)).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

// ============================================================================
// Internal Shared State
// ============================================================================

struct SharedPcFileEntry {
    id: String,
    name: String,
    file_path: PathBuf,
    size: u64,
    ext: String,
    mime_type: String,
    shared_at: u64,
}

struct ChunkSession {
    tmp_path: PathBuf,
    name: String,
    total_chunks: usize,
    received_chunks: usize,
    size: usize,
    created_at: u64,
}

struct SseClientEntry {
    tx: mpsc::UnboundedSender<Result<Event, Infallible>>,
    device_id: String,
    #[allow(dead_code)]
    name: String,
    #[allow(dead_code)]
    ip: String,
    #[allow(dead_code)]
    connected_at: u64,
}

struct MjpegClientEntry {
    seq: u64,
    cancel_tx: Option<oneshot::Sender<()>>,
}

struct RuntimeHandles {
    http_shutdown_tx: Option<oneshot::Sender<()>>,
    http_task: Option<JoinHandle<()>>,
    udp_shutdown_tx: Option<oneshot::Sender<()>>,
    udp_task: Option<JoinHandle<()>>,
    cleanup_shutdown_tx: Option<oneshot::Sender<()>>,
    cleanup_task: Option<JoinHandle<()>>,
}

struct ServerState {
    running: bool,
    ip: String,
    port: u16,
    pair_token: String,
    pc_name: String,
    drop_folder: PathBuf,
    apk_path_override: Option<String>,
    auto_pair_lan: bool,
    features: PhoneSyncFeatures,
    volume: u8,
    url: String,
    qr_svg: String,
    pc_clipboard: String,
    pc_clipboard_updated_at: Option<u64>,
    last_phone_battery: Option<LastPhoneBattery>,
    connected_devices: HashMap<String, ConnectedDevice>,
    shared_pc_files: Vec<SharedPcFileEntry>,
    recent_events: Vec<RecentEvent>,
    chunk_sessions: HashMap<String, ChunkSession>,
}

struct PhoneSyncInner {
    state: RwLock<ServerState>,
    sse_clients: Mutex<HashMap<String, SseClientEntry>>,
    mjpeg_clients: Mutex<HashMap<String, MjpegClientEntry>>,
    mjpeg_seq: AtomicU64,
    handles: Mutex<RuntimeHandles>,
    lifecycle_lock: tokio::sync::Mutex<()>,
    callbacks: Arc<dyn PhoneSyncCallbacks>,
}

impl PhoneSyncInner {
    fn refresh_url_and_qr(st: &mut ServerState) {
        if !st.running {
            st.url.clear();
            st.qr_svg.clear();
            return;
        }
        st.url = format!(
            "http://{}:{}/?token={}",
            st.ip,
            st.port,
            encode_uri_component(&st.pair_token)
        );
        st.qr_svg = generate_qr_svg(&st.url, Some(220)).unwrap_or_default();
    }

    fn build_status(st: &ServerState) -> PhoneSyncStatus {
        let mut devices: Vec<ConnectedDevice> = st.connected_devices.values().cloned().collect();
        devices.sort_by(|a, b| {
            b.online
                .cmp(&a.online)
                .then_with(|| b.last_seen.cmp(&a.last_seen))
        });

        let apk_available = resolve_apk_path(st.apk_path_override.as_deref()).is_some();
        let apk_download_url = if st.running {
            format!("http://{}:{}/download/deskpulse-mobile.apk", st.ip, st.port)
        } else {
            String::new()
        };

        PhoneSyncStatus {
            running: st.running,
            url: st.url.clone(),
            qr_svg: st.qr_svg.clone(),
            ip: st.ip.clone(),
            port: st.port,
            token: st.pair_token.clone(),
            connected_devices: devices,
            recent_events: st.recent_events.clone(),
            last_phone_battery: st.last_phone_battery.clone(),
            features: st.features.clone(),
            drop_folder: st.drop_folder.to_string_lossy().into_owned(),
            shared_files_count: st.shared_pc_files.len(),
            auto_pair_lan: st.auto_pair_lan,
            apk_available,
            apk_download_url,
        }
    }

    fn status_snapshot(&self) -> PhoneSyncStatus {
        let st = self.state.read();
        Self::build_status(&st)
    }

    fn notify_status_change(&self) {
        let status = self.status_snapshot();
        self.callbacks.on_status_change(status);
    }

    fn record_event(&self, event_type: &str, title: impl Into<String>, detail: impl Into<String>) {
        {
            let mut st = self.state.write();
            let entry = RecentEvent {
                id: random_hex(6),
                event_type: event_type.to_string(),
                title: title.into(),
                detail: detail.into(),
                timestamp: now_ms(),
            };
            st.recent_events.insert(0, entry);
            if st.recent_events.len() > MAX_RECENT_EVENTS {
                st.recent_events.truncate(MAX_RECENT_EVENTS);
            }
        }
        self.notify_status_change();
    }

    fn broadcast_sse(&self, event_name: &str, payload: &Value) -> usize {
        let data = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
        let mut clients = self.sse_clients.lock();
        let mut sent = 0usize;
        let mut dead: Vec<String> = Vec::new();
        for (cid, client) in clients.iter() {
            let ev = Event::default().event(event_name).data(data.clone());
            if client.tx.send(Ok(ev)).is_ok() {
                sent += 1;
            } else {
                dead.push(cid.clone());
            }
        }
        for cid in dead {
            clients.remove(&cid);
        }
        sent
    }

    fn upsert_device(
        &self,
        device_id: &str,
        device_name: Option<&str>,
        ip: &str,
        battery: Option<PhoneBattery>,
        online: Option<bool>,
    ) -> ConnectedDevice {
        let id: String = if device_id.trim().is_empty() {
            ip.chars().take(64).collect()
        } else {
            device_id.chars().take(64).collect()
        };
        let now = now_ms();
        let mut st = self.state.write();
        let prev = st.connected_devices.get(&id).cloned().unwrap_or(ConnectedDevice {
            id: id.clone(),
            name: "Smartphone".to_string(),
            ip: ip.to_string(),
            connected_at: now,
            last_seen: now,
            battery: None,
            online: true,
        });

        let resolved_name = device_name
            .map(|n| n.trim())
            .filter(|n| !n.is_empty())
            .map(|n| n.chars().take(48).collect::<String>())
            .unwrap_or_else(|| prev.name.clone());

        let mut next = ConnectedDevice {
            id: id.clone(),
            name: resolved_name,
            ip: if ip.is_empty() { prev.ip } else { ip.to_string() },
            connected_at: prev.connected_at,
            last_seen: now,
            battery: prev.battery,
            online: online.unwrap_or(prev.online),
        };

        if let Some(bat) = battery {
            let clamped = PhoneBattery {
                level: bat.level.min(100),
                charging: bat.charging,
            };
            st.last_phone_battery = Some(LastPhoneBattery {
                level: clamped.level,
                charging: clamped.charging,
                device_name: next.name.clone(),
                updated_at: now,
            });
            next.battery = Some(clamped);
        }

        st.connected_devices.insert(id, next.clone());
        next
    }

    fn public_pc_files(&self) -> Vec<PublicPcFile> {
        let mut st = self.state.write();
        st.shared_pc_files.retain(|f| f.file_path.exists());
        st.shared_pc_files
            .iter()
            .map(|f| PublicPcFile {
                id: f.id.clone(),
                name: f.name.clone(),
                size: f.size,
                ext: f.ext.clone(),
                shared_at: f.shared_at,
            })
            .collect()
    }

    fn finalize_received_file(&self, info: ReceivedFileInfo) {
        let kb = (info.size as f64 / 1024.0).round() as u64;
        self.record_event(
            "file-in",
            format!("Datei empfangen: {}", info.name),
            format!("{kb} KB von {}", if info.device_name.is_empty() { "Handy" } else { &info.device_name }),
        );
        self.callbacks.on_file_from_phone(info);
    }

    fn extract_token(&self, headers: &HeaderMap, query: &HashMap<String, String>) -> String {
        if let Some(t) = query.get("token") {
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        if let Some(val) = headers.get("x-dp-token").and_then(|v| v.to_str().ok()) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        if let Some(auth) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
            if auth.len() > 7 && auth[..7].eq_ignore_ascii_case("bearer ") {
                return auth[7..].trim().to_string();
            }
        }
        String::new()
    }

    fn is_authorized(&self, headers: &HeaderMap, query: &HashMap<String, String>) -> bool {
        let provided = self.extract_token(headers, query);
        let expected = self.state.read().pair_token.clone();
        safe_token_eq(&provided, &expected)
    }

    fn require_auth(&self, headers: &HeaderMap, query: &HashMap<String, String>) -> Result<(), Response> {
        if self.is_authorized(headers, query) {
            Ok(())
        } else {
            Err(json_response(
                StatusCode::UNAUTHORIZED,
                json!({
                    "ok": false,
                    "error": "Ungültiger oder fehlender Kopplungs-Code (Token)."
                }),
            ))
        }
    }

    fn require_feature(&self, feature_name: &str) -> Result<(), Response> {
        let enabled = {
            let st = self.state.read();
            match feature_name {
                "clipboardSync" => st.features.clipboard_sync,
                "fileDrop" => st.features.file_drop,
                "remoteControl" => st.features.remote_control,
                "notifications" => st.features.notifications,
                _ => false,
            }
        };
        if enabled {
            Ok(())
        } else {
            Err(json_response(
                StatusCode::FORBIDDEN,
                json!({
                    "ok": false,
                    "error": format!("Die Funktion \"{feature_name}\" ist in DeskPulse Studio deaktiviert."),
                    "feature": feature_name,
                }),
            ))
        }
    }
}

// ============================================================================
// Public PhoneSyncServer Handle
// ============================================================================

#[derive(Clone)]
pub struct PhoneSyncServer {
    inner: Arc<PhoneSyncInner>,
}

impl PhoneSyncServer {
    pub fn new(config: PhoneSyncConfig, callbacks: Arc<dyn PhoneSyncCallbacks>) -> Self {
        let mut features = PhoneSyncFeatures::default();
        apply_features(&mut features, &config);

        let ip = detect_best_lan_ip(config.preferred_ip.as_deref());
        let port = config.port.unwrap_or(DEFAULT_PORT);
        let pair_token = normalize_token(config.pair_token.as_deref()).unwrap_or_else(generate_pair_token);
        let pc_name = config
            .pc_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(default_pc_name);
        let drop_folder = config
            .drop_folder
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(default_drop_folder);
        let volume = config.volume.unwrap_or(50).min(100);
        let auto_pair_lan = config.auto_pair_lan.unwrap_or(true);

        let state = ServerState {
            running: false,
            ip,
            port,
            pair_token,
            pc_name,
            drop_folder,
            apk_path_override: config.apk_path,
            auto_pair_lan,
            features,
            volume,
            url: String::new(),
            qr_svg: String::new(),
            pc_clipboard: String::new(),
            pc_clipboard_updated_at: None,
            last_phone_battery: None,
            connected_devices: HashMap::new(),
            shared_pc_files: Vec::new(),
            recent_events: Vec::new(),
            chunk_sessions: HashMap::new(),
        };

        Self {
            inner: Arc::new(PhoneSyncInner {
                state: RwLock::new(state),
                sse_clients: Mutex::new(HashMap::new()),
                mjpeg_clients: Mutex::new(HashMap::new()),
                mjpeg_seq: AtomicU64::new(1),
                handles: Mutex::new(RuntimeHandles {
                    http_shutdown_tx: None,
                    http_task: None,
                    udp_shutdown_tx: None,
                    udp_task: None,
                    cleanup_shutdown_tx: None,
                    cleanup_task: None,
                }),
                lifecycle_lock: tokio::sync::Mutex::new(()),
                callbacks,
            }),
        }
    }

    /// Starts the Axum HTTP/SSE/MJPEG server and UDP 47822 LAN discovery responder.
    pub async fn start(&self, config: Option<PhoneSyncConfig>) -> Result<PhoneSyncStatus, String> {
        let _lifecycle = self.inner.lifecycle_lock.lock().await;
        let mut desired_port = self.inner.state.read().port;
        let mut allow_fallback = true;
        let mut preferred_ip: Option<String> = None;

        if let Some(cfg) = config {
            if let Some(p) = cfg.port {
                desired_port = p;
            }
            if let Some(fb) = cfg.allow_port_fallback {
                allow_fallback = fb;
            }
            preferred_ip = cfg.preferred_ip.clone();
            let mut st = self.inner.state.write();
            apply_config_fields(&mut st, &cfg);
        }

        let already_running = {
            let st = self.inner.state.read();
            (st.running, st.port)
        };

        if already_running.0 {
            if desired_port != 0 && desired_port != already_running.1 {
                self.stop_locked().await;
            } else {
                let features = {
                    let mut st = self.inner.state.write();
                    st.ip = detect_best_lan_ip(preferred_ip.as_deref());
                    PhoneSyncInner::refresh_url_and_qr(&mut st);
                    st.features.clone()
                };
                self.inner.broadcast_sse("config", &json!({ "features": features }));
                return Ok(self.get_status());
            }
        }

        let ip = detect_best_lan_ip(preferred_ip.as_deref());
        let base_port = if desired_port > 0 { desired_port } else { DEFAULT_PORT };

        let mut bound_listener: Option<TcpListener> = None;
        let mut last_err = String::new();

        // Retry primary desired port briefly in case a previous instance is still releasing it
        for retry_ms in [0u64, 150, 300] {
            if retry_ms > 0 {
                tokio::time::sleep(Duration::from_millis(retry_ms)).await;
            }
            match TcpListener::bind(("0.0.0.0", base_port)).await {
                Ok(listener) => {
                    bound_listener = Some(listener);
                    break;
                }
                Err(e) => {
                    last_err = format!("Port {base_port} konnte nicht gebunden werden: {e}");
                    if e.kind() != std::io::ErrorKind::AddrInUse {
                        return Err(last_err);
                    }
                }
            }
        }

        if bound_listener.is_none() && allow_fallback && desired_port > 0 {
            for offset in 1u16..=11 {
                let try_port = if offset == 11 {
                    0
                } else {
                    let p = base_port.saturating_add(offset);
                    if p == DISCOVERY_PORT {
                        continue;
                    }
                    p
                };
                match TcpListener::bind(("0.0.0.0", try_port)).await {
                    Ok(listener) => {
                        bound_listener = Some(listener);
                        break;
                    }
                    Err(e) => {
                        last_err = format!("Port {try_port} konnte nicht gebunden werden: {e}");
                        if e.kind() != std::io::ErrorKind::AddrInUse || offset == 11 {
                            return Err(last_err);
                        }
                    }
                }
            }
        }

        let listener = bound_listener.ok_or_else(|| {
            if last_err.is_empty() {
                "Konnte keinen freien Port binden.".to_string()
            } else {
                last_err
            }
        })?;
        let actual_port = listener
            .local_addr()
            .map(|a| a.port())
            .unwrap_or(base_port);

        {
            let mut st = self.inner.state.write();
            st.ip = ip.clone();
            st.port = actual_port;
            st.running = true;
            PhoneSyncInner::refresh_url_and_qr(&mut st);
        }

        // Build Axum 0.8 router
        let app = build_router(self.inner.clone());
        let (http_tx, http_rx) = oneshot::channel::<()>();
        let http_task = tokio::spawn(async move {
            let make_svc = app.into_make_service_with_connect_info::<SocketAddr>();
            let _ = axum::serve(listener, make_svc)
                .with_graceful_shutdown(async move {
                    let _ = http_rx.await;
                })
                .await;
        });

        // Start UDP 47822 LAN Auto-Discovery Responder
        let (udp_tx, udp_rx) = oneshot::channel::<()>();
        let udp_inner = self.inner.clone();
        let udp_task = tokio::spawn(async move {
            run_udp_discovery(udp_inner, udp_rx).await;
        });

        // Start Chunk Session TTL Cleanup Task
        let (cleanup_tx, mut cleanup_rx) = oneshot::channel::<()>();
        let cleanup_inner = self.inner.clone();
        let cleanup_task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(300));
            interval.tick().await;
            loop {
                tokio::select! {
                    _ = &mut cleanup_rx => break,
                    _ = interval.tick() => {
                        let now = now_ms();
                        let stale_paths: Vec<PathBuf> = {
                            let mut st = cleanup_inner.state.write();
                            let mut expired_keys = Vec::new();
                            let mut paths = Vec::new();
                            for (k, sess) in st.chunk_sessions.iter() {
                                if now.saturating_sub(sess.created_at) > CHUNK_SESSION_TTL_MS {
                                    expired_keys.push(k.clone());
                                    paths.push(sess.tmp_path.clone());
                                }
                            }
                            for k in expired_keys {
                                st.chunk_sessions.remove(&k);
                            }
                            paths
                        };
                        for path in stale_paths {
                            let _ = tokio::fs::remove_file(path).await;
                        }
                    }
                }
            }
        });

        {
            let mut h = self.inner.handles.lock();
            h.http_shutdown_tx = Some(http_tx);
            h.http_task = Some(http_task);
            h.udp_shutdown_tx = Some(udp_tx);
            h.udp_task = Some(udp_task);
            h.cleanup_shutdown_tx = Some(cleanup_tx);
            h.cleanup_task = Some(cleanup_task);
        }

        self.inner
            .record_event("server", "Phone-Sync gestartet", format!("{ip}:{actual_port}"));
        Ok(self.get_status())
    }

    /// Gracefully stops the HTTP/SSE/MJPEG server and UDP discovery responder.
    pub async fn stop(&self) -> PhoneSyncStatus {
        let _lifecycle = self.inner.lifecycle_lock.lock().await;
        self.stop_locked().await
    }

    /// Non-blocking synchronous shutdown signal for app exit paths (safe from any thread).
    pub fn stop_sync(&self) {
        self.inner
            .broadcast_sse("shutdown", &json!({ "reason": "Server gestoppt" }));
        self.inner.sse_clients.lock().clear();
        {
            let mut mjpeg = self.inner.mjpeg_clients.lock();
            for (_, mut entry) in mjpeg.drain() {
                if let Some(tx) = entry.cancel_tx.take() {
                    let _ = tx.send(());
                }
            }
        }
        {
            let mut st = self.inner.state.write();
            for dev in st.connected_devices.values_mut() {
                dev.online = false;
            }
            st.running = false;
            PhoneSyncInner::refresh_url_and_qr(&mut st);
        }
        let mut h = self.inner.handles.lock();
        if let Some(tx) = h.http_shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(tx) = h.udp_shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(tx) = h.cleanup_shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(t) = h.http_task.take() {
            t.abort();
        }
        if let Some(t) = h.udp_task.take() {
            t.abort();
        }
        if let Some(t) = h.cleanup_task.take() {
            t.abort();
        }
    }

    async fn stop_locked(&self) -> PhoneSyncStatus {
        self.inner
            .broadcast_sse("shutdown", &json!({ "reason": "Server gestoppt" }));
        self.inner.sse_clients.lock().clear();

        {
            let mut mjpeg = self.inner.mjpeg_clients.lock();
            for (_, mut entry) in mjpeg.drain() {
                if let Some(tx) = entry.cancel_tx.take() {
                    let _ = tx.send(());
                }
            }
        }

        let stale_chunks: Vec<PathBuf> = {
            let mut st = self.inner.state.write();
            for dev in st.connected_devices.values_mut() {
                dev.online = false;
            }
            let paths = st
                .chunk_sessions
                .drain()
                .map(|(_, s)| s.tmp_path)
                .collect();
            st.running = false;
            PhoneSyncInner::refresh_url_and_qr(&mut st);
            paths
        };

        for p in stale_chunks {
            let _ = tokio::fs::remove_file(p).await;
        }

        let (http_task, udp_task, cleanup_task) = {
            let mut h = self.inner.handles.lock();
            if let Some(tx) = h.http_shutdown_tx.take() {
                let _ = tx.send(());
            }
            if let Some(tx) = h.udp_shutdown_tx.take() {
                let _ = tx.send(());
            }
            if let Some(tx) = h.cleanup_shutdown_tx.take() {
                let _ = tx.send(());
            }
            (h.http_task.take(), h.udp_task.take(), h.cleanup_task.take())
        };

        if let Some(t) = udp_task {
            let _ = tokio::time::timeout(Duration::from_millis(500), t).await;
        }
        if let Some(t) = cleanup_task {
            let _ = tokio::time::timeout(Duration::from_millis(500), t).await;
        }
        if let Some(t) = http_task {
            let _ = tokio::time::timeout(Duration::from_secs(2), t).await;
        }

        self.inner.notify_status_change();
        self.get_status()
    }

    pub fn update_config(&self, config: PhoneSyncConfig) -> PhoneSyncStatus {
        let (running, features) = {
            let mut st = self.inner.state.write();
            apply_config_fields(&mut st, &config);
            if let Some(pref) = config.preferred_ip.as_deref() {
                st.ip = detect_best_lan_ip(Some(pref));
            }
            PhoneSyncInner::refresh_url_and_qr(&mut st);
            (st.running, st.features.clone())
        };

        if running {
            self.inner.broadcast_sse("config", &json!({ "features": features }));
        }
        self.inner.notify_status_change();
        self.get_status()
    }

    pub fn regenerate_token(&self) -> PhoneSyncStatus {
        {
            let mut st = self.inner.state.write();
            st.pair_token = generate_pair_token();
            PhoneSyncInner::refresh_url_and_qr(&mut st);
        }
        self.inner
            .record_event("security", "Neuer Kopplungs-Code erzeugt", "");
        self.get_status()
    }

    pub fn push_pc_clipboard(&self, text: &str) -> PushResult {
        let (should_broadcast, updated_at) = {
            let mut st = self.inner.state.write();
            if st.pc_clipboard == text && st.pc_clipboard_updated_at.is_some() {
                return PushResult {
                    ok: true,
                    clients_notified: 0,
                };
            }
            let now = now_ms();
            st.pc_clipboard = text.to_string();
            st.pc_clipboard_updated_at = Some(now);
            (st.running && st.features.clipboard_sync, now)
        };

        if !should_broadcast {
            return PushResult {
                ok: true,
                clients_notified: 0,
            };
        }

        let clients_notified = self.inner.broadcast_sse(
            "clipboard",
            &json!({
                "text": text,
                "updatedAt": updated_at,
                "source": "pc",
            }),
        );
        PushResult {
            ok: true,
            clients_notified,
        }
    }

    pub fn ring_phone(&self, message: Option<&str>, duration_ms: Option<u64>) -> PushResult {
        if !self.inner.state.read().running {
            return PushResult {
                ok: false,
                clients_notified: 0,
            };
        }
        let msg = message
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("DeskPulse Studio klingelt dein Handy an!");
        let dur = duration_ms.unwrap_or(10_000);
        let clients_notified = self.inner.broadcast_sse(
            "ring",
            &json!({
                "message": msg,
                "durationMs": dur,
                "timestamp": now_ms(),
            }),
        );
        self.inner.record_event(
            "ring",
            "Handy angeklingelt",
            format!("{clients_notified} Gerät(e) erreicht"),
        );
        PushResult {
            ok: true,
            clients_notified,
        }
    }

    pub fn share_pc_file(&self, file_path: &str) -> Result<SharedFileResponse, String> {
        let resolved = std::fs::canonicalize(file_path)
            .unwrap_or_else(|_| PathBuf::from(file_path));
        let meta = std::fs::metadata(&resolved)
            .map_err(|e| format!("Datei konnte nicht gelesen werden: {e}"))?;
        if !meta.is_file() {
            return Err("Nur reguläre Dateien können geteilt werden.".to_string());
        }
        let file_size = meta.len();
        let now = now_ms();

        let (resp, should_broadcast, is_new, file_name) = {
            let mut st = self.inner.state.write();
            if let Some(pos) = st.shared_pc_files.iter().position(|f| f.file_path == resolved) {
                let mut existing = st.shared_pc_files.remove(pos);
                existing.size = file_size;
                existing.shared_at = now;
                let dl = if st.running {
                    format!(
                        "http://{}:{}/api/download/{}?token={}",
                        st.ip,
                        st.port,
                        existing.id,
                        encode_uri_component(&st.pair_token)
                    )
                } else {
                    String::new()
                };
                let resp = SharedFileResponse {
                    id: existing.id.clone(),
                    name: existing.name.clone(),
                    size: existing.size,
                    ext: existing.ext.clone(),
                    shared_at: existing.shared_at,
                    download_url: dl,
                };
                let name = existing.name.clone();
                st.shared_pc_files.insert(0, existing);
                (resp, st.running && st.features.file_drop, false, name)
            } else {
                let id = random_hex(8);
                let name = resolved
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("datei")
                    .to_string();
                let ext = resolved
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| format!(".{}", e.to_ascii_lowercase()))
                    .unwrap_or_default();
                let mime_type = get_mime_type(&resolved).to_string();
                let dl = if st.running {
                    format!(
                        "http://{}:{}/api/download/{}?token={}",
                        st.ip,
                        st.port,
                        id,
                        encode_uri_component(&st.pair_token)
                    )
                } else {
                    String::new()
                };
                let resp = SharedFileResponse {
                    id: id.clone(),
                    name: name.clone(),
                    size: file_size,
                    ext: ext.clone(),
                    shared_at: now,
                    download_url: dl,
                };
                st.shared_pc_files.insert(
                    0,
                    SharedPcFileEntry {
                        id,
                        name: name.clone(),
                        file_path: resolved,
                        size: file_size,
                        ext,
                        mime_type,
                        shared_at: now,
                    },
                );
                if st.shared_pc_files.len() > MAX_SHARED_FILES {
                    st.shared_pc_files.truncate(MAX_SHARED_FILES);
                }
                (resp, st.running && st.features.file_drop, true, name)
            }
        };

        if is_new {
            let kb = (file_size as f64 / 1024.0).round() as u64;
            self.inner
                .record_event("share", format!("Datei freigegeben: {file_name}"), format!("{kb} KB"));
        }
        if should_broadcast {
            let files = self.inner.public_pc_files();
            self.inner.broadcast_sse("pc-files", &json!({ "files": files }));
        }
        Ok(resp)
    }

    pub fn unshare_pc_file(&self, id: &str) -> bool {
        let (removed, should_broadcast) = {
            let mut st = self.inner.state.write();
            let before = st.shared_pc_files.len();
            st.shared_pc_files.retain(|f| f.id != id);
            (st.shared_pc_files.len() < before, st.running && st.features.file_drop)
        };
        if removed && should_broadcast {
            let files = self.inner.public_pc_files();
            self.inner.broadcast_sse("pc-files", &json!({ "files": files }));
        }
        removed
    }

    pub fn get_status(&self) -> PhoneSyncStatus {
        self.inner.status_snapshot()
    }
}

fn apply_features(features: &mut PhoneSyncFeatures, cfg: &PhoneSyncConfig) {
    if let Some(ref f) = cfg.features {
        *features = f.clone();
    }
    if let Some(v) = cfg.clipboard_sync {
        features.clipboard_sync = v;
    }
    if let Some(v) = cfg.file_drop {
        features.file_drop = v;
    }
    if let Some(v) = cfg.remote_control {
        features.remote_control = v;
    }
    if let Some(v) = cfg.notifications {
        features.notifications = v;
    }
}

fn apply_config_fields(st: &mut ServerState, cfg: &PhoneSyncConfig) {
    if let Some(tok) = normalize_token(cfg.pair_token.as_deref()) {
        st.pair_token = tok;
    }
    if let Some(ref folder) = cfg.drop_folder {
        if !folder.trim().is_empty() {
            st.drop_folder = PathBuf::from(folder);
        }
    }
    if let Some(ref name) = cfg.pc_name {
        if !name.trim().is_empty() {
            st.pc_name = name.clone();
        }
    }
    if let Some(vol) = cfg.volume {
        st.volume = vol.min(100);
    }
    if let Some(ref apk) = cfg.apk_path {
        st.apk_path_override = Some(apk.clone());
    }
    if let Some(auto_pair) = cfg.auto_pair_lan {
        st.auto_pair_lan = auto_pair;
    }
    apply_features(&mut st.features, cfg);
}

// ============================================================================
// UDP LAN Auto-Discovery Responder (0.0.0.0:47822)
// ============================================================================

async fn run_udp_discovery(inner: Arc<PhoneSyncInner>, mut shutdown_rx: oneshot::Receiver<()>) {
    let sock = match UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT)).await {
        Ok(s) => s,
        Err(_) => return,
    };
    let _ = sock.set_broadcast(true);
    let mut buf = [0u8; 512];

    loop {
        tokio::select! {
            _ = &mut shutdown_rx => break,
            recv = sock.recv_from(&mut buf) => {
                match recv {
                    Ok((len, peer)) => {
                        let text = String::from_utf8_lossy(&buf[..len]);
                        if text.trim() != "DESKPULSE_DISCOVER" {
                            continue;
                        }
                        let reply = {
                            let st = inner.state.read();
                            let allow_token = st.auto_pair_lan && is_private_lan_addr(peer);
                            let mut obj = json!({
                                "type": "deskpulse-pc",
                                "pcName": st.pc_name,
                                "ip": st.ip,
                                "port": st.port,
                                "version": DESKTOP_VERSION,
                                "autoPairLan": allow_token,
                            });
                            if allow_token {
                                if let Some(map) = obj.as_object_mut() {
                                    map.insert("token".to_string(), Value::String(st.pair_token.clone()));
                                }
                            }
                            obj
                        };
                        if let Ok(payload) = serde_json::to_vec(&reply) {
                            let _ = sock.send_to(&payload, peer).await;
                        }
                    }
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
        }
    }
}

// ============================================================================
// Axum 0.8 Router
// ============================================================================

fn build_router(state: Arc<PhoneSyncInner>) -> Router {
    Router::new()
        .route("/", get(route_root))
        .route("/download/deskpulse-mobile.apk", get(route_download_apk))
        .route(
            "/api/lan-autopair",
            get(route_lan_autopair).post(route_lan_autopair),
        )
        .route("/api/app-version", get(route_app_version))
        .route("/api/events", get(route_events))
        .route(
            "/api/clipboard",
            get(route_clipboard_get).post(route_clipboard_post),
        )
        .route("/api/upload", post(route_upload))
        .route("/api/pc-files", get(route_pc_files))
        .route("/api/download/{id}", get(route_download_shared))
        .route("/api/media", post(route_media))
        .route("/api/volume", post(route_volume))
        .route("/api/action", post(route_action))
        .route("/api/status", post(route_status))
        .route("/api/notify", post(route_notify))
        .route("/api/telemetry", get(route_telemetry))
        .route("/api/audio-mixer", get(route_audio_mixer))
        .route("/api/audio-device", post(route_audio_device))
        .route("/api/app-volume", post(route_app_volume))
        .route("/api/app-mute", post(route_app_mute))
        .route("/api/voicemeeter/set", post(route_voicemeeter_set))
        .route("/api/audio/routing", post(route_audio_routing))
        .route("/api/design", get(route_design))
        .route("/api/apps", get(route_apps))
        .route("/api/launch-app", post(route_launch_app))
        .route("/api/focus-window", post(route_focus_window))
        .route("/api/close-window", post(route_close_window))
        .route("/api/monitors", get(route_monitors))
        .route("/api/screen-preview", get(route_screen_preview))
        .route("/api/screen-stream", get(route_screen_stream))
        .route("/api/mouse", post(route_mouse))
        .route("/api/keyboard", post(route_keyboard))
        .route("/api/fs/roots", get(route_fs_roots))
        .route("/api/fs/list", get(route_fs_list))
        .route("/api/fs/download", get(route_fs_download))
        .route("/api/fs/open", post(route_fs_open))
        .route("/api/tasks", get(route_tasks))
        .route("/api/tasks/kill", post(route_tasks_kill))
        .route("/api/tasks/focus", post(route_tasks_focus))
        .route("/api/open-url", post(route_open_url))
        .route("/api/deskpulse-toggle", post(route_deskpulse_toggle))
        .route("/api/streampulse/status", get(route_streampulse_status))
        .route("/api/streampulse/launch", post(route_streampulse_launch))
        .route("/api/streampulse/action", post(route_streampulse_action))
        .route(
            "/api/streampulse/automations",
            get(route_streampulse_automations_get).post(route_streampulse_automations_set),
        )
        .route("/api/streampulse/chat-promo", post(route_streampulse_chat_promo))
        .route("/api/pulse-suite/focus", post(route_pulse_suite_focus))
        .route("/api/pulse-suite/event", post(route_pulse_suite_event))
        .route("/api/power", post(route_power))
        .route("/api/sleep-timer", post(route_sleep_timer))
        .route("/api/themes-wallpapers", get(route_themes_wallpapers))
        .route(
            "/api/apply-theme-wallpaper",
            post(route_apply_theme_wallpaper),
        )
        .route("/api/ai", post(route_ai))
        .route("/api/ai/history", get(route_ai_history))
        .route("/api/ai/memories", get(route_ai_memories))
        .route("/api/ai/memory", post(route_ai_memory))
        .route("/api/backups", get(route_backups))
        .route("/api/backups/restore", post(route_backups_restore))
        .route("/api/launcher", get(route_launcher))
        .route("/api/launcher/open", post(route_launcher_open))
        .route("/api/macro", post(route_macro))
        .route("/api/brightness", post(route_brightness))
        .fallback(route_fallback)
        .layer(DefaultBodyLimit::max(MAX_JSON_BODY_BYTES))
        .with_state(state)
}

// ============================================================================
// Route Handlers
// ============================================================================

async fn route_root(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let provided = inner.extract_token(&headers, &query);
    let mut authorized = inner.is_authorized(&headers, &query);

    // Trusted local LAN auto-pair: zero repeated PIN prompts on the same Wi-Fi
    if !authorized {
        let auto_pair = inner.state.read().auto_pair_lan;
        if auto_pair && is_private_lan_addr(peer) {
            authorized = true;
        }
    }

    if !authorized {
        let pc_name = inner.state.read().pc_name.clone();
        let html = render_pairing_html(&pc_name, !provided.is_empty());
        let mut resp = (StatusCode::UNAUTHORIZED, Html(html)).into_response();
        resp.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        resp.headers_mut().insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        return resp;
    }

    let html = {
        let st = inner.state.read();
        render_mobile_app_html(&st.pc_name, &st.pair_token, &st.features, st.volume)
    };
    let mut resp = (StatusCode::OK, Html(html)).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

async fn route_lan_autopair(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
) -> Response {
    let (allowed, payload) = {
        let st = inner.state.read();
        let ok = st.auto_pair_lan && is_private_lan_addr(peer);
        let data = json!({
            "ok": true,
            "pcName": st.pc_name,
            "ip": st.ip,
            "port": st.port,
            "token": st.pair_token,
            "version": DESKTOP_VERSION,
            "autoPairLan": true,
        });
        (ok, data)
    };

    if !allowed {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({
                "ok": false,
                "error": "LAN Auto-Pair ist deaktiviert oder außerhalb des lokalen Netzwerks."
            }),
        );
    }

    json_response(StatusCode::OK, payload)
}

async fn route_download_apk(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
) -> Response {
    let override_path = inner.state.read().apk_path_override.clone();
    let Some(apk_path) = resolve_apk_path(override_path.as_deref()) else {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({ "ok": false, "error": "DeskPulse-Mobile.apk nicht gefunden." }),
        );
    };
    let Ok(meta) = tokio::fs::metadata(&apk_path).await else {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({ "ok": false, "error": "DeskPulse-Mobile.apk konnte nicht gelesen werden." }),
        );
    };
    let total_size = meta.len();

    let builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/vnd.android.package-archive")
        .header(
            header::CONTENT_DISPOSITION,
            r#"attachment; filename="DeskPulse-Mobile.apk""#,
        )
        .header(header::CONTENT_LENGTH, total_size.to_string())
        .header(header::CACHE_CONTROL, "no-cache");

    if method == Method::HEAD {
        return builder.body(Body::empty()).unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    let client_ip = normalize_client_ip(Some(peer));
    inner.record_event(
        "file-out",
        "Android-App heruntergeladen (DeskPulse-Mobile.apk)",
        client_ip,
    );

    let body = stream_file_range(apk_path, 0, total_size);
    builder
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn route_app_version(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    let override_path = inner.state.read().apk_path_override.clone();
    json_response(
        StatusCode::OK,
        json!({
            "ok": true,
            "versionName": MOBILE_APP_VERSION_NAME,
            "versionCode": MOBILE_APP_VERSION_CODE,
            "desktopVersion": DESKTOP_VERSION,
            "apkAvailable": resolve_apk_path(override_path.as_deref()).is_some(),
            "apkUrl": "/download/deskpulse-mobile.apk",
        }),
    )
}

// SSE stream wrapper with Drop guard to mark device offline cleanly on disconnect
struct SseGuardStream {
    rx: UnboundedReceiverStream<Result<Event, Infallible>>,
    inner: Arc<PhoneSyncInner>,
    client_id: String,
    device_id: String,
}

impl Stream for SseGuardStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_next(cx)
    }
}

impl Drop for SseGuardStream {
    fn drop(&mut self) {
        let still_online = {
            let mut clients = self.inner.sse_clients.lock();
            clients.remove(&self.client_id);
            clients.values().any(|c| c.device_id == self.device_id)
        };
        if !still_online {
            let changed = {
                let mut st = self.inner.state.write();
                if let Some(dev) = st.connected_devices.get_mut(&self.device_id) {
                    dev.online = false;
                    dev.last_seen = now_ms();
                    true
                } else {
                    false
                }
            };
            if changed {
                self.inner.notify_status_change();
            }
        }
    }
}

async fn route_events(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }

    let client_ip = normalize_client_ip(Some(peer));
    let device_id: String = query
        .get("deviceId")
        .map(|s| s.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.chars().take(64).collect())
        .unwrap_or_else(|| format!("sse_{client_ip}"));
    let device_name: String = query
        .get("deviceName")
        .map(|s| s.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.chars().take(48).collect())
        .unwrap_or_else(|| "Smartphone".to_string());
    let client_id = random_hex(8);

    let (tx, rx) = mpsc::unbounded_channel::<Result<Event, Infallible>>();

    {
        let mut clients = inner.sse_clients.lock();
        clients.insert(
            client_id.clone(),
            SseClientEntry {
                tx: tx.clone(),
                device_id: device_id.clone(),
                name: device_name.clone(),
                ip: client_ip.clone(),
                connected_at: now_ms(),
            },
        );
    }

    let dev = inner.upsert_device(&device_id, Some(&device_name), &client_ip, None, Some(true));
    inner.record_event("connect", format!("{} verbunden", dev.name), &client_ip);

    let pc_files = {
        let allow_drop = inner.state.read().features.file_drop;
        if allow_drop {
            inner.public_pc_files()
        } else {
            Vec::new()
        }
    };
    let init_payload = {
        let st = inner.state.read();
        json!({
            "pcName": st.pc_name,
            "features": st.features,
            "volume": st.volume,
            "clipboard": if st.features.clipboard_sync { st.pc_clipboard.as_str() } else { "" },
            "clipboardUpdatedAt": st.pc_clipboard_updated_at,
            "pcFiles": pc_files,
        })
    };

    let _ = tx.send(Ok(Event::default().comment("connected")));
    if let Ok(data) = serde_json::to_string(&init_payload) {
        let _ = tx.send(Ok(Event::default().event("init").data(data)));
    }

    let stream = SseGuardStream {
        rx: UnboundedReceiverStream::new(rx),
        inner,
        client_id,
        device_id,
    };

    let mut resp = Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(20)).text("ping"))
        .into_response();
    resp.headers_mut().insert(
        header::HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    resp
}

async fn route_clipboard_get(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("clipboardSync") {
        return r;
    }
    let st = inner.state.read();
    json_response(
        StatusCode::OK,
        json!({
            "ok": true,
            "text": st.pc_clipboard,
            "updatedAt": st.pc_clipboard_updated_at,
        }),
    )
}

async fn route_clipboard_post(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("clipboardSync") {
        return r;
    }
    if body_bytes.len() > 2 * 1024 * 1024 {
        return json_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({ "ok": false, "error": "Zwischenablage zu groß (max. 2 MB)." }),
        );
    }
    let body = parse_json_or_empty(&body_bytes);
    let text = body
        .get("text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let updated_at = now_ms();
    {
        let mut st = inner.state.write();
        st.pc_clipboard = text.clone();
        st.pc_clipboard_updated_at = Some(updated_at);
    }

    let preview: String = text.chars().take(60).collect();
    inner.record_event("clipboard-in", "Zwischenablage vom Handy", preview);
    inner.broadcast_sse(
        "clipboard",
        &json!({ "text": text, "updatedAt": updated_at, "source": "phone" }),
    );
    inner.callbacks.on_clipboard_from_phone(text);
    json_response(StatusCode::OK, json!({ "ok": true }))
}

async fn route_upload(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Body,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("fileDrop") {
        return r;
    }

    let client_ip = normalize_client_ip(Some(peer));
    let target_dir = inner.state.read().drop_folder.clone();
    if let Err(e) = tokio::fs::create_dir_all(&target_dir).await {
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "ok": false, "error": format!("Zielordner konnte nicht erstellt werden: {e}") }),
        );
    }

    let header_device_name = headers
        .get("x-device-name")
        .and_then(|v| v.to_str().ok())
        .map(|raw| {
            percent_decode_str(raw)
                .decode_utf8()
                .map(|c| c.into_owned())
                .unwrap_or_else(|_| raw.to_string())
                .chars()
                .take(48)
                .collect::<String>()
        })
        .unwrap_or_else(|| "Smartphone".to_string());

    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    // Mode 1: JSON base64 (single or chunked)
    if content_type.contains("application/json") {
        let bytes = match axum::body::to_bytes(body, MAX_JSON_BODY_BYTES).await {
            Ok(b) => b,
            Err(_) => {
                return json_response(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    json!({ "ok": false, "error": "Anfrage zu groß (max. 50 MB)." }),
                );
            }
        };
        let payload: Value = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(_) => {
                return json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "ok": false, "error": "Ungültiges JSON-Format." }),
                );
            }
        };

        let fallback_name = format!("upload_{}.bin", now_ms());
        let raw_name = payload
            .get("name")
            .and_then(|v| v.as_str())
            .or_else(|| query.get("name").map(|s| s.as_str()))
            .unwrap_or(&fallback_name);
        let safe_name = sanitize_filename(raw_name);

        let b64_raw = payload.get("data").and_then(|v| v.as_str()).unwrap_or("");
        let b64_clean = if let Some(idx) = b64_raw.find(";base64,") {
            &b64_raw[idx + 8..]
        } else {
            b64_raw
        };
        let chunk_buf = match BASE64_STANDARD.decode(b64_clean.trim()) {
            Ok(b) => b,
            Err(_) => {
                return json_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "ok": false, "error": "Ungültige Base64-Daten." }),
                );
            }
        };

        let device_name = payload
            .get("deviceName")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(48).collect::<String>())
            .unwrap_or(header_device_name);

        let total_chunks = payload
            .get("totalChunks")
            .and_then(|v| v.as_u64())
            .unwrap_or(1) as usize;
        if let Some(raw_uid) = payload.get("uploadId").and_then(|v| v.as_str()) {
            if total_chunks > 1 {
                let upload_id: String = raw_uid
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                    .take(64)
                    .collect();
                let chunk_index = payload
                    .get("chunkIndex")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize);
                if upload_id.is_empty() || chunk_index.map_or(true, |idx| idx >= total_chunks) {
                    return json_response(
                        StatusCode::BAD_REQUEST,
                        json!({ "ok": false, "error": "Ungültige Chunk-Parameter." }),
                    );
                }

                let (tmp_path, exceeds_limit) = {
                    let mut st = inner.state.write();
                    let sess = st.chunk_sessions.entry(upload_id.clone()).or_insert_with(|| {
                        let tmp = std::env::temp_dir()
                            .join(format!("dp_chunk_{upload_id}_{}.part", now_ms()));
                        ChunkSession {
                            tmp_path: tmp,
                            name: safe_name.clone(),
                            total_chunks,
                            received_chunks: 0,
                            size: 0,
                            created_at: now_ms(),
                        }
                    });
                    if sess.size + chunk_buf.len() > MAX_UPLOAD_BYTES {
                        let tmp = sess.tmp_path.clone();
                        st.chunk_sessions.remove(&upload_id);
                        (tmp, true)
                    } else {
                        (sess.tmp_path.clone(), false)
                    }
                };

                if exceeds_limit {
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    return json_response(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        json!({ "ok": false, "error": "Datei überschreitet das Limit von 50 MB." }),
                    );
                }

                let append_res = async {
                    let mut f = tokio::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&tmp_path)
                        .await?;
                    f.write_all(&chunk_buf).await?;
                    f.flush().await
                }
                .await;

                if let Err(e) = append_res {
                    return json_response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        json!({ "ok": false, "error": format!("Chunk-Schreibfehler: {e}") }),
                    );
                }

                let finished_session = {
                    let mut st = inner.state.write();
                    if let Some(sess) = st.chunk_sessions.get_mut(&upload_id) {
                        sess.size += chunk_buf.len();
                        sess.received_chunks += 1;
                        if sess.received_chunks < sess.total_chunks {
                            return json_response(
                                StatusCode::OK,
                                json!({
                                    "ok": true,
                                    "partial": true,
                                    "receivedChunks": sess.received_chunks,
                                    "totalChunks": sess.total_chunks,
                                }),
                            );
                        }
                    }
                    st.chunk_sessions.remove(&upload_id)
                };

                let Some(sess) = finished_session else {
                    return json_response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        json!({ "ok": false, "error": "Upload-Sitzung nicht gefunden." }),
                    );
                };

                let saved_path = match get_unique_file_path(&target_dir, &sess.name) {
                    Ok(p) => p,
                    Err(e) => {
                        let _ = tokio::fs::remove_file(&sess.tmp_path).await;
                        return json_response(
                            StatusCode::BAD_REQUEST,
                            json!({ "ok": false, "error": e }),
                        );
                    }
                };
                if tokio::fs::rename(&sess.tmp_path, &saved_path).await.is_err() {
                    if let Err(e) = tokio::fs::copy(&sess.tmp_path, &saved_path).await {
                        let _ = tokio::fs::remove_file(&sess.tmp_path).await;
                        return json_response(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            json!({ "ok": false, "error": format!("Finalisierungsfehler: {e}") }),
                        );
                    }
                    let _ = tokio::fs::remove_file(&sess.tmp_path).await;
                }

                let final_name = saved_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&sess.name)
                    .to_string();
                let saved_str = saved_path.to_string_lossy().into_owned();
                inner.finalize_received_file(ReceivedFileInfo {
                    name: final_name.clone(),
                    saved_path: saved_str.clone(),
                    size: sess.size as u64,
                    device_name,
                    ip: client_ip,
                });
                return json_response(
                    StatusCode::OK,
                    json!({
                        "ok": true,
                        "file": {
                            "name": final_name,
                            "savedPath": saved_str,
                            "size": sess.size,
                        }
                    }),
                );
            }
        }

        // Single JSON base64 upload
        if chunk_buf.len() > MAX_UPLOAD_BYTES {
            return json_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({ "ok": false, "error": "Datei überschreitet das Limit von 50 MB." }),
            );
        }
        let saved_path = match get_unique_file_path(&target_dir, &safe_name) {
            Ok(p) => p,
            Err(e) => return json_response(StatusCode::BAD_REQUEST, json!({ "ok": false, "error": e })),
        };
        if let Err(e) = tokio::fs::write(&saved_path, &chunk_buf).await {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "ok": false, "error": format!("Datei konnte nicht gespeichert werden: {e}") }),
            );
        }
        let final_name = saved_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&safe_name)
            .to_string();
        let saved_str = saved_path.to_string_lossy().into_owned();
        inner.finalize_received_file(ReceivedFileInfo {
            name: final_name.clone(),
            saved_path: saved_str.clone(),
            size: chunk_buf.len() as u64,
            device_name,
            ip: client_ip,
        });
        return json_response(
            StatusCode::OK,
            json!({
                "ok": true,
                "file": {
                    "name": final_name,
                    "savedPath": saved_str,
                    "size": chunk_buf.len(),
                }
            }),
        );
    }

    // Mode 2: Raw binary stream upload
    if let Some(len_hdr) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<usize>().ok())
    {
        if len_hdr > MAX_UPLOAD_BYTES {
            return json_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({ "ok": false, "error": "Datei überschreitet das Limit von 50 MB." }),
            );
        }
    }

    let fallback_name = format!("foto_{}.bin", now_ms());
    let raw_name = headers
        .get("x-file-name")
        .and_then(|v| v.to_str().ok())
        .or_else(|| query.get("name").map(|s| s.as_str()))
        .unwrap_or(&fallback_name);
    let safe_name = sanitize_filename(raw_name);
    let saved_path = match get_unique_file_path(&target_dir, &safe_name) {
        Ok(p) => p,
        Err(e) => return json_response(StatusCode::BAD_REQUEST, json!({ "ok": false, "error": e })),
    };
    let tmp_path = PathBuf::from(format!(
        "{}.dp_uploading_{}",
        saved_path.to_string_lossy(),
        random_hex(4)
    ));

    let mut file = match tokio::fs::File::create(&tmp_path).await {
        Ok(f) => f,
        Err(e) => {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "ok": false, "error": format!("Datei konnte nicht erstellt werden: {e}") }),
            );
        }
    };

    let mut written: usize = 0;
    let mut stream = body.into_data_stream();
    while let Some(chunk_res) = stream.next().await {
        let chunk = match chunk_res {
            Ok(c) => c,
            Err(_) => {
                drop(file);
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return json_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({ "ok": false, "error": "Fehler beim Empfangen der Datei." }),
                );
            }
        };
        written = written.saturating_add(chunk.len());
        if written > MAX_UPLOAD_BYTES {
            drop(file);
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return json_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({ "ok": false, "error": "Datei überschreitet das Limit von 50 MB." }),
            );
        }
        if file.write_all(&chunk).await.is_err() {
            drop(file);
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "ok": false, "error": "Datei konnte nicht gespeichert werden." }),
            );
        }
    }

    let _ = file.flush().await;
    drop(file);

    if tokio::fs::rename(&tmp_path, &saved_path).await.is_err() {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "ok": false, "error": "Datei konnte nicht finalisiert werden." }),
        );
    }

    let final_name = saved_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&safe_name)
        .to_string();
    let saved_str = saved_path.to_string_lossy().into_owned();
    inner.finalize_received_file(ReceivedFileInfo {
        name: final_name.clone(),
        saved_path: saved_str.clone(),
        size: written as u64,
        device_name: header_device_name,
        ip: client_ip,
    });

    json_response(
        StatusCode::OK,
        json!({
            "ok": true,
            "file": {
                "name": final_name,
                "savedPath": saved_str,
                "size": written,
            }
        }),
    )
}

async fn route_pc_files(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("fileDrop") {
        return r;
    }
    let files = inner.public_pc_files();
    json_response(StatusCode::OK, json!({ "ok": true, "files": files }))
}

async fn route_download_shared(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("fileDrop") {
        return r;
    }

    let entry = {
        let st = inner.state.read();
        st.shared_pc_files
            .iter()
            .find(|f| f.id == id)
            .map(|f| (f.name.clone(), f.file_path.clone(), f.mime_type.clone()))
    };

    let Some((name, file_path, mime_type)) = entry else {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({ "ok": false, "error": "Datei nicht gefunden." }),
        );
    };

    let Ok(meta) = tokio::fs::metadata(&file_path).await else {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({ "ok": false, "error": "Datei nicht gefunden." }),
        );
    };

    let ascii_name = ascii_safe_filename(&name);
    let disp = format!(
        r#"attachment; filename="{ascii_name}"; filename*=UTF-8''{}"#,
        encode_uri_component(&name)
    );
    let client_ip = normalize_client_ip(Some(peer));
    inner.record_event("file-out", format!("Heruntergeladen: {name}"), client_ip);

    let body = stream_file_range(file_path, 0, meta.len());
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime_type)
        .header(header::CONTENT_LENGTH, meta.len().to_string())
        .header(header::CONTENT_DISPOSITION, disp)
        .header(header::CACHE_CONTROL, "no-store")
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn route_media(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let action = body
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if !matches!(
        action.as_str(),
        "play-pause" | "play" | "pause" | "prev" | "next" | "mute" | "stop"
    ) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Unbekannte Medienaktion." }),
        );
    }
    let detail = body
        .get("deviceName")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| normalize_client_ip(Some(peer)));
    inner.record_event("remote", format!("Medien: {action}"), detail);
    inner.callbacks.on_media_action(action.clone());
    json_response(StatusCode::OK, json!({ "ok": true, "action": action }))
}

async fn route_volume(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let Some(raw_vol) = body.get("volume").and_then(|v| v.as_f64()) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Ungültiger Lautstärkewert." }),
        );
    };
    if !raw_vol.is_finite() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Ungültiger Lautstärkewert." }),
        );
    }
    let vol = raw_vol.round().clamp(0.0, 100.0) as u8;
    inner.state.write().volume = vol;
    inner.callbacks.on_volume_change(vol);
    json_response(StatusCode::OK, json!({ "ok": true, "volume": vol }))
}

async fn route_action(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let action = body
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if !matches!(action.as_str(), "lock" | "clean-desktop" | "screenshot") {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Unbekannte Schnellaktion." }),
        );
    }
    let detail = body
        .get("deviceName")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| normalize_client_ip(Some(peer)));
    inner.record_event("action", format!("Aktion: {action}"), detail);
    inner.callbacks.on_quick_action(action.clone());
    json_response(StatusCode::OK, json!({ "ok": true, "action": action }))
}

async fn route_status(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    let client_ip = normalize_client_ip(Some(peer));
    let body = parse_json_or_empty(&body_bytes);
    let device_id = body
        .get("deviceId")
        .and_then(|v| v.as_str())
        .unwrap_or(&client_ip);
    let device_name = body.get("deviceName").and_then(|v| v.as_str());
    let battery = body.get("battery").and_then(|b| {
        let lvl = b.get("level").and_then(|v| v.as_f64())?;
        if !lvl.is_finite() {
            return None;
        }
        Some(PhoneBattery {
            level: lvl.round().clamp(0.0, 100.0) as u8,
            charging: b.get("charging").and_then(|v| v.as_bool()).unwrap_or(false),
        })
    });

    let dev = inner.upsert_device(device_id, device_name, &client_ip, battery, Some(true));
    inner.callbacks.on_device_status(dev.clone());
    inner.notify_status_change();
    json_response(StatusCode::OK, json!({ "ok": true, "device": dev }))
}

async fn route_notify(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("notifications") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let message: String = body
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .chars()
        .take(1000)
        .collect();
    if message.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Nachricht darf nicht leer sein." }),
        );
    }
    let device_name: String = body
        .get("deviceName")
        .and_then(|v| v.as_str())
        .unwrap_or("Smartphone")
        .chars()
        .take(48)
        .collect();
    let title: String = body
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or(&device_name)
        .chars()
        .take(120)
        .collect();

    let payload = PhoneNotification {
        title: title.clone(),
        message: message.clone(),
        device_name,
        ip: normalize_client_ip(Some(peer)),
        timestamp: now_ms(),
    };
    let preview: String = message.chars().take(80).collect();
    inner.record_event("notify", title, preview);
    inner.callbacks.on_notify_from_phone(payload);
    json_response(StatusCode::OK, json!({ "ok": true }))
}

async fn route_telemetry(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    let data = inner.callbacks.on_get_telemetry().await;
    json_response(StatusCode::OK, merge_ok(data))
}

async fn route_audio_mixer(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let data = inner.callbacks.on_get_audio_mixer().await;
    json_response(StatusCode::OK, merge_ok(data))
}

async fn route_audio_device(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let device_id = body
        .get("deviceId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let res = inner.callbacks.on_set_audio_device(device_id).await;
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_app_volume(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let pid = body.get("pid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let volume = body.get("volume").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let res = inner.callbacks.on_set_app_volume(pid, volume).await;
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_app_mute(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let pid = body.get("pid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let muted = body.get("muted").and_then(|v| v.as_bool()).unwrap_or(false);
    let res = inner.callbacks.on_set_app_mute(pid, muted).await;
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_voicemeeter_set(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let res = inner.callbacks.on_voicemeeter_set(body).await;
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_audio_routing(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let res = inner.callbacks.on_audio_set_routing(body).await;
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_design(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    let data = inner.callbacks.on_get_design_tokens().await;
    json_response(StatusCode::OK, merge_ok(data))
}

async fn route_apps(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let data = inner.callbacks.on_get_apps_and_windows().await;
    json_response(StatusCode::OK, merge_ok(data))
}

async fn route_launch_app(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let target = body
        .get("path")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let base = Path::new(&target)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&target)
        .to_string();
    let res = inner.callbacks.on_launch_app(target).await;
    inner.record_event("remote", "App gestartet", base);
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_focus_window(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let hwnd = body.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0);
    let res = inner.callbacks.on_focus_window(hwnd).await;
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_close_window(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let hwnd = body.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0);
    let res = inner.callbacks.on_close_window(hwnd).await;
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_mouse(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    inner.callbacks.on_mouse_input(body);
    json_response(StatusCode::OK, json!({ "ok": true }))
}

async fn route_keyboard(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    inner.callbacks.on_keyboard_input(body);
    json_response(StatusCode::OK, json!({ "ok": true }))
}

async fn route_monitors(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let data = inner.callbacks.on_get_monitors().await;
    let payload = if data.is_array() {
        json!({ "ok": true, "monitors": data })
    } else {
        merge_ok(data)
    };
    json_response(StatusCode::OK, payload)
}

async fn route_screen_preview(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }

    let display_id = query.get("displayId").cloned().filter(|s| !s.is_empty());
    let width = query
        .get("width")
        .or_else(|| query.get("w"))
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|n| n.is_finite())
        .map(|n| n.round().clamp(320.0, 1920.0) as u32);
    let quality = query
        .get("quality")
        .or_else(|| query.get("q"))
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|n| n.is_finite())
        .map(|n| n.round().clamp(25.0, 95.0) as u8);

    let jpg = inner
        .callbacks
        .on_screen_preview(ScreenPreviewOpts {
            display_id,
            width,
            quality,
        })
        .await;

    let Some(jpg_buf) = jpg.filter(|b| !b.is_empty()) else {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "ok": false, "error": "Bildschirmvorschau nicht verfügbar." }),
        );
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/jpeg")
        .header(header::CONTENT_LENGTH, jpg_buf.len().to_string())
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(jpg_buf))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn route_screen_stream(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }

    let display_id = query.get("displayId").cloned().filter(|s| !s.is_empty());
    let fps = query
        .get("fps")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|n| n.is_finite())
        .map(|n| n.round().clamp(1.0, 30.0) as u64)
        .unwrap_or(15);
    let width = query
        .get("w")
        .or_else(|| query.get("width"))
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|n| n.is_finite())
        .map(|n| n.round().clamp(480.0, 1600.0) as u32)
        .unwrap_or(960);
    let quality = query
        .get("q")
        .or_else(|| query.get("quality"))
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|n| n.is_finite())
        .map(|n| n.round().clamp(30.0, 85.0) as u8)
        .unwrap_or(55);
    let client_id: String = query
        .get("clientId")
        .map(|s| s.chars().take(64).collect())
        .filter(|s: &String| !s.is_empty())
        .unwrap_or_else(|| random_hex(6));

    let seq = inner.mjpeg_seq.fetch_add(1, Ordering::Relaxed);
    let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();

    // Replace existing stream for same clientId and enforce max 2 concurrent streams
    {
        let mut clients = inner.mjpeg_clients.lock();
        if let Some(mut existing) = clients.remove(&client_id) {
            if let Some(tx) = existing.cancel_tx.take() {
                let _ = tx.send(());
            }
        }
        while clients.len() >= MAX_CONCURRENT_MJPEG {
            let oldest_key = clients
                .iter()
                .min_by_key(|(_, entry)| entry.seq)
                .map(|(k, _)| k.clone());
            if let Some(key) = oldest_key {
                if let Some(mut oldest) = clients.remove(&key) {
                    if let Some(tx) = oldest.cancel_tx.take() {
                        let _ = tx.send(());
                    }
                }
            } else {
                break;
            }
        }
        clients.insert(
            client_id.clone(),
            MjpegClientEntry {
                seq,
                cancel_tx: Some(cancel_tx),
            },
        );
    }

    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(1);
    let task_inner = inner.clone();
    let frame_interval = Duration::from_millis(1000 / fps.max(1));

    tokio::spawn(async move {
        loop {
            if !task_inner.state.read().running || tx.is_closed() || cancel_rx.try_recv().is_ok() {
                break;
            }
            let t0 = Instant::now();
            let frame_opt = tokio::select! {
                _ = &mut cancel_rx => break,
                res = task_inner.callbacks.on_screen_preview(ScreenPreviewOpts {
                    display_id: display_id.clone(),
                    width: Some(width),
                    quality: Some(quality),
                }) => res,
            };

            if tx.is_closed() {
                break;
            }

            if let Some(jpg) = frame_opt {
                if !jpg.is_empty() {
                    let header_str = format!(
                        "--dpframe\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                        jpg.len()
                    );
                    let mut frame = Vec::with_capacity(header_str.len() + jpg.len() + 2);
                    frame.extend_from_slice(header_str.as_bytes());
                    frame.extend_from_slice(&jpg);
                    frame.extend_from_slice(b"\r\n");

                    let send_ok = tokio::select! {
                        _ = &mut cancel_rx => false,
                        r = tx.send(Ok(Bytes::from(frame))) => r.is_ok(),
                    };
                    if !send_ok {
                        break;
                    }
                }
            }

            let elapsed = t0.elapsed();
            let wait = frame_interval
                .saturating_sub(elapsed)
                .max(Duration::from_millis(8));
            tokio::select! {
                _ = &mut cancel_rx => break,
                _ = tokio::time::sleep(wait) => {}
            }
        }

        let mut clients = task_inner.mjpeg_clients.lock();
        if clients.get(&client_id).map(|e| e.seq) == Some(seq) {
            clients.remove(&client_id);
        }
    });

    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            "multipart/x-mixed-replace; boundary=dpframe",
        )
        .header(header::CACHE_CONTROL, "no-store, no-cache, must-revalidate")
        .header(header::PRAGMA, "no-cache")
        .header(header::HeaderName::from_static("x-accel-buffering"), "no")
        .body(Body::from_stream(ReceiverStream::new(rx)))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn route_fs_roots(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("fileDrop") {
        return r;
    }
    let data = inner.callbacks.on_fs_roots().await;
    json_response(StatusCode::OK, merge_ok(data))
}

async fn route_fs_list(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("fileDrop") {
        return r;
    }
    let dir_path = query.get("path").cloned().unwrap_or_default();
    let sort = query
        .get("sort")
        .cloned()
        .unwrap_or_else(|| "name".to_string());
    let q = query.get("q").cloned().unwrap_or_default();
    let show_hidden = matches!(
        query.get("showHidden").map(|s| s.as_str()),
        Some("1") | Some("true")
    );

    let data = inner
        .callbacks
        .on_fs_list(
            dir_path,
            FsListOpts {
                sort,
                q,
                show_hidden,
            },
        )
        .await;

    if data.get("ok").and_then(|v| v.as_bool()) == Some(false) {
        let code = data
            .get("statusCode")
            .and_then(|v| v.as_u64())
            .and_then(|c| StatusCode::from_u16(c as u16).ok())
            .unwrap_or(StatusCode::BAD_REQUEST);
        return json_response(code, data);
    }
    json_response(StatusCode::OK, merge_ok(data))
}

async fn route_fs_download(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("fileDrop") {
        return r;
    }

    let req_path = query.get("path").cloned().unwrap_or_default();
    let inline = matches!(
        query.get("inline").map(|s| s.as_str()),
        Some("1") | Some("true")
    );

    let (target_path, resolved_name, resolved_mime) = match inner
        .callbacks
        .on_fs_resolve_file(req_path)
        .await
    {
        FsResolveResult::Found {
            path,
            name,
            mime_type,
        } => (path, name, mime_type),
        FsResolveResult::Error { status_code, error } => {
            let status = StatusCode::from_u16(status_code).unwrap_or(StatusCode::NOT_FOUND);
            return json_response(status, json!({ "ok": false, "error": error }));
        }
    };

    let Ok(meta) = tokio::fs::metadata(&target_path).await else {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({ "ok": false, "error": "Datei nicht gefunden." }),
        );
    };
    if !meta.is_file() {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({ "ok": false, "error": "Datei nicht gefunden." }),
        );
    }

    let file_name = resolved_name.unwrap_or_else(|| {
        target_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("datei")
            .to_string()
    });
    let mime_type = resolved_mime.unwrap_or_else(|| get_mime_type(&target_path).to_string());
    let ascii_name = ascii_safe_filename(&file_name);
    let disp_type = if inline { "inline" } else { "attachment" };
    let disp_header = format!(
        r#"{disp_type}; filename="{ascii_name}"; filename*=UTF-8''{}"#,
        encode_uri_component(&file_name)
    );
    let total_size = meta.len();

    // HTTP 206 Partial Content byte-range support
    if let Some(range_str) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        let trimmed = range_str.trim();
        if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("bytes=") {
            match parse_byte_range(&trimmed[6..], total_size) {
                Some((start, end)) => {
                    let chunk_len = end - start + 1;
                    let builder = Response::builder()
                        .status(StatusCode::PARTIAL_CONTENT)
                        .header(header::CONTENT_TYPE, &mime_type)
                        .header(header::CONTENT_LENGTH, chunk_len.to_string())
                        .header(
                            header::CONTENT_RANGE,
                            format!("bytes {start}-{end}/{total_size}"),
                        )
                        .header(header::ACCEPT_RANGES, "bytes")
                        .header(header::CONTENT_DISPOSITION, &disp_header)
                        .header(header::CACHE_CONTROL, "no-store");
                    let body = if method == Method::HEAD {
                        Body::empty()
                    } else {
                        stream_file_range(target_path, start, chunk_len)
                    };
                    return builder
                        .body(body)
                        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
                }
                None => {
                    return Response::builder()
                        .status(StatusCode::RANGE_NOT_SATISFIABLE)
                        .header(header::CONTENT_RANGE, format!("bytes */{total_size}"))
                        .body(Body::empty())
                        .unwrap_or_else(|_| StatusCode::RANGE_NOT_SATISFIABLE.into_response());
                }
            }
        }
    }

    let builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, &mime_type)
        .header(header::CONTENT_LENGTH, total_size.to_string())
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_DISPOSITION, &disp_header)
        .header(header::CACHE_CONTROL, "no-store");

    if method == Method::HEAD {
        return builder
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    if !inline {
        inner.record_event(
            "file-out",
            format!("Explorer-Download: {file_name}"),
            normalize_client_ip(Some(peer)),
        );
    }

    builder
        .body(stream_file_range(target_path, 0, total_size))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn parse_byte_range(spec: &str, total_size: u64) -> Option<(u64, u64)> {
    if total_size == 0 || spec.contains(',') {
        return None;
    }
    let (start_s, end_s) = spec.split_once('-')?;
    let start_s = start_s.trim();
    let end_s = end_s.trim();

    if start_s.is_empty() && end_s.is_empty() {
        return None;
    }

    let (start, end) = if start_s.is_empty() {
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        (total_size.saturating_sub(suffix), total_size - 1)
    } else {
        let start: u64 = start_s.parse().ok()?;
        let end: u64 = if end_s.is_empty() {
            total_size - 1
        } else {
            end_s.parse().ok()?
        };
        (start, end.min(total_size - 1))
    };

    if start > end || start >= total_size {
        return None;
    }
    Some((start, end))
}

async fn route_fs_open(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("fileDrop") {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let target = body
        .get("path")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let reveal = body.get("reveal").and_then(|v| v.as_bool()).unwrap_or(false);
    let base = Path::new(&target)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&target)
        .to_string();

    let res = inner.callbacks.on_fs_open_on_pc(target, reveal).await;
    if res.get("ok").and_then(|v| v.as_bool()) == Some(false) {
        let code = res
            .get("statusCode")
            .and_then(|v| v.as_u64())
            .and_then(|c| StatusCode::from_u16(c as u16).ok())
            .unwrap_or(StatusCode::BAD_REQUEST);
        return json_response(code, res);
    }
    inner.record_event("remote", "Datei am PC geöffnet", base);
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_tasks(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let sort = query
        .get("sort")
        .cloned()
        .unwrap_or_else(|| "cpu".to_string());
    let limit = query
        .get("limit")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|n| n.is_finite())
        .map(|n| n.round().clamp(5.0, 200.0) as usize)
        .unwrap_or(50);
    let q = query.get("q").cloned().unwrap_or_default();

    let data = inner
        .callbacks
        .on_get_tasks(TaskListOpts { sort, limit, q })
        .await;
    let payload = if data.is_array() {
        json!({ "ok": true, "tasks": data })
    } else {
        merge_ok(data)
    };
    json_response(StatusCode::OK, payload)
}

async fn route_tasks_kill(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let pid = body.get("pid").and_then(|v| v.as_u64()).unwrap_or(0);
    if pid == 0 || pid > u32::MAX as u64 {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Ungültige Prozess-ID (PID)." }),
        );
    }
    let force = body.get("force").and_then(|v| v.as_bool()).unwrap_or(true);
    let res = inner.callbacks.on_kill_task(pid as u32, force).await;
    if res.get("ok").and_then(|v| v.as_bool()) == Some(false) {
        let code = res
            .get("statusCode")
            .and_then(|v| v.as_u64())
            .and_then(|c| StatusCode::from_u16(c as u16).ok())
            .unwrap_or(StatusCode::BAD_REQUEST);
        return json_response(code, res);
    }
    inner.record_event("remote", "Prozess beendet", format!("PID {pid}"));
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_tasks_focus(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let pid = body.get("pid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let hwnd = body.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0);
    let res = inner.callbacks.on_focus_task(pid, hwnd).await;
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_open_url(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let url = body
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let lower = url.to_ascii_lowercase();
    if (!lower.starts_with("http://") && !lower.starts_with("https://")) || url.len() > 2048 {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Ungültige URL (muss mit http:// oder https:// beginnen)." }),
        );
    }
    let preview: String = url.chars().take(80).collect();
    let res = inner.callbacks.on_open_url(url).await;
    if res.get("ok").and_then(|v| v.as_bool()) == Some(false) {
        let code = res
            .get("statusCode")
            .and_then(|v| v.as_u64())
            .and_then(|c| StatusCode::from_u16(c as u16).ok())
            .unwrap_or(StatusCode::BAD_REQUEST);
        return json_response(code, res);
    }
    inner.record_event("remote", "URL am PC geöffnet", preview);
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_deskpulse_toggle(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let raw_key = body
        .get("key")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let mapped_key = match raw_key.as_str() {
        "clean" => "fencesVisible".to_string(),
        "wallpaper" => "liveWallpaperEnabled".to_string(),
        "visualizer" => "audioVisualizerEnabled".to_string(),
        _ => raw_key.clone(),
    };
    let res = if mapped_key == "screenshot" {
        inner.callbacks.on_quick_action("screenshot".to_string());
        json!({ "ok": true, "key": "screenshot" })
    } else {
        inner.callbacks.on_deskpulse_toggle(mapped_key.clone()).await
    };
    if res.get("ok").and_then(|v| v.as_bool()) == Some(false) {
        return json_response(StatusCode::BAD_REQUEST, res);
    }
    inner.record_event(
        "remote",
        format!("Deck-Aktion: {raw_key}"),
        normalize_client_ip(Some(peer)),
    );
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_streampulse_status(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    let status = crate::streampulse::get_status().await;
    json_response(StatusCode::OK, status)
}

async fn route_streampulse_launch(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let res = crate::streampulse::launch_or_focus().await;
    inner.record_event(
        "remote",
        "StreamPulse Launch / Fokus",
        normalize_client_ip(Some(peer)),
    );
    json_response(StatusCode::OK, res)
}

async fn route_streampulse_action(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let action = body
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if action.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Keine StreamPulse-Aktion angegeben." }),
        );
    }
    let payload = match body.get("payload") {
        Some(p) if !p.is_null() => p.clone(),
        _ => body.clone(),
    };
    let res = crate::streampulse::execute_action(&action, &payload).await;
    inner.record_event(
        "remote",
        format!("StreamPulse: {action}"),
        normalize_client_ip(Some(peer)),
    );
    json_response(StatusCode::OK, res)
}

async fn route_streampulse_automations_get(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    let res = crate::streampulse::get_automations().await;
    json_response(StatusCode::OK, res)
}

async fn route_streampulse_automations_set(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let res = crate::streampulse::set_automations(&body).await;
    inner.record_event(
        "remote",
        "StreamPulse Automationen aktualisiert",
        normalize_client_ip(Some(peer)),
    );
    json_response(StatusCode::OK, res)
}

async fn route_streampulse_chat_promo(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let text = body
        .get("text")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let res = crate::streampulse::send_chat_promo(text.as_deref()).await;
    inner.record_event(
        "remote",
        "StreamPulse Chat-Promo (!pulsesuite)",
        normalize_client_ip(Some(peer)),
    );
    json_response(StatusCode::OK, res)
}

async fn route_pulse_suite_event(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let event_type = body
        .get("eventType")
        .or_else(|| body.get("event_type"))
        .and_then(|v| v.as_str())
        .unwrap_or("event")
        .trim()
        .to_string();
    let title = body
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Pulse Suite")
        .trim()
        .to_string();
    let message = body
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    inner
        .callbacks
        .on_pulse_suite_event(event_type.clone(), title.clone(), message.clone());

    let detail = if message.is_empty() {
        normalize_client_ip(Some(peer))
    } else {
        message.clone()
    };
    inner.record_event("pulse_suite", title.clone(), detail);

    inner.broadcast_sse(
        "pulse_suite_event",
        &json!({
            "eventType": event_type,
            "title": title,
            "message": message,
            "timestamp": now_ms()
        }),
    );

    json_response(StatusCode::OK, json!({ "ok": true }))
}

async fn route_pulse_suite_focus(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    let ok = tokio::task::spawn_blocking(|| {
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
            if title.contains("deskpulse studio")
                || (name.contains("deskpulse") && !name.contains("streampulse"))
            {
                if let Some(hwnd) = app.get("hwnd").and_then(Value::as_i64) {
                    if hwnd != 0 && crate::win32_shell::focus_window(hwnd as isize) {
                        return true;
                    }
                }
            }
        }
        crate::win32_shell::focus_pid(std::process::id())
    })
    .await
    .unwrap_or(false);
    inner.record_event(
        "remote",
        "DeskPulse Studio fokussiert",
        normalize_client_ip(Some(peer)),
    );
    if ok {
        json_response(StatusCode::OK, json!({ "ok": true, "action": "focus" }))
    } else {
        json_response(
            StatusCode::OK,
            json!({
                "ok": false,
                "action": "focus",
                "error": "DeskPulse Studio Fenster nicht gefunden."
            }),
        )
    }
}

async fn route_power(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let act = body
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if !matches!(act.as_str(), "lock" | "sleep" | "restart" | "shutdown") {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Unbekannte Power-Aktion." }),
        );
    }
    inner.record_event("action", format!("Power: {act}"), normalize_client_ip(Some(peer)));
    inner.callbacks.on_power_action(act.clone()).await;
    json_response(StatusCode::OK, json!({ "ok": true, "action": act }))
}

async fn route_sleep_timer(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let minutes = body
        .get("minutes")
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
        .min(1440) as u32;
    let res = inner.callbacks.on_sleep_timer(minutes);
    let title = if minutes > 0 {
        format!("Sleep-Timer: {minutes} Min")
    } else {
        "Sleep-Timer aus".to_string()
    };
    inner.record_event("action", title, normalize_client_ip(Some(peer)));
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_themes_wallpapers(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let data = inner.callbacks.on_get_themes_and_wallpapers().await;
    json_response(StatusCode::OK, merge_ok(data))
}

async fn route_apply_theme_wallpaper(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let label = if let Some(tid) = body.get("themeId").and_then(|v| v.as_str()) {
        format!("Theme: {tid}")
    } else {
        let wid = body.get("wallpaperId").and_then(|v| v.as_str()).unwrap_or("");
        format!("Wallpaper: {wid}")
    };
    let res = inner.callbacks.on_apply_theme_or_wallpaper(body).await;
    inner.record_event("remote", label, normalize_client_ip(Some(peer)));
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_ai(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let prompt: String = body
        .get("prompt")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .chars()
        .take(1200)
        .collect();
    if prompt.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Leere Anfrage." }),
        );
    }
    let include_screen = body
        .get("includeScreen")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let res = inner.callbacks.on_ai_ask(prompt, include_screen).await;
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_ai_history(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    let data = inner.callbacks.on_get_ai_history().await;
    let payload = if data.is_array() {
        json!({ "ok": true, "history": data })
    } else {
        merge_ok(data)
    };
    json_response(StatusCode::OK, payload)
}

async fn route_ai_memories(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    let data = inner.callbacks.on_get_ai_memories().await;
    let payload = if data.is_array() {
        json!({ "ok": true, "memories": data })
    } else {
        merge_ok(data)
    };
    json_response(StatusCode::OK, payload)
}

async fn route_ai_memory(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let fact: String = body
        .get("fact")
        .or_else(|| body.get("text"))
        .or_else(|| body.get("memory"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .chars()
        .take(500)
        .collect();
    if fact.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Erinnerung darf nicht leer sein." }),
        );
    }
    let preview: String = fact.chars().take(60).collect();
    let res = inner.callbacks.on_add_ai_memory(fact).await;
    if res.get("ok").and_then(|v| v.as_bool()) != Some(false) {
        inner.record_event("ai", "April Erinnerung gemerkt", preview);
    }
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_backups(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    let data = inner.callbacks.on_list_backups().await;
    let payload = if data.is_array() {
        json!({ "ok": true, "backups": data })
    } else {
        merge_ok(data)
    };
    json_response(StatusCode::OK, payload)
}

async fn route_backups_restore(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let id: String = body
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .chars()
        .take(128)
        .collect();
    if id.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Fehlende Backup-/Profil-ID." }),
        );
    }
    let res = inner.callbacks.on_restore_backup(id.clone()).await;
    if res.get("ok").and_then(|v| v.as_bool()) != Some(false) {
        inner.record_event(
            "remote",
            format!("PC-Profil geladen: {id}"),
            normalize_client_ip(Some(peer)),
        );
    }
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_launcher(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let data = inner.callbacks.on_get_launcher_apps().await;
    let payload = if let Some(arr) = data.as_array() {
        if !arr.is_empty() {
            json!({ "ok": true, "apps": arr })
        } else {
            let fallback = inner.callbacks.on_get_apps_and_windows().await;
            let pinned = fallback
                .get("pinned")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            json!({ "ok": true, "apps": pinned })
        }
    } else {
        merge_ok(data)
    };
    json_response(StatusCode::OK, payload)
}

async fn route_launcher_open(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let target = body
        .get("path")
        .or_else(|| body.get("target"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if target.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Fehlender App-Pfad." }),
        );
    }
    let base = Path::new(&target)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&target)
        .to_string();
    let res = inner.callbacks.on_launch_app(target).await;
    inner.record_event("remote", "App gestartet", base);
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_macro(
    State(inner): State<Arc<PhoneSyncInner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let macro_id: String = body
        .get("id")
        .or_else(|| body.get("macroId"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .chars()
        .take(80)
        .collect();
    if macro_id.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Fehlende Makro-ID." }),
        );
    }
    let res = inner.callbacks.on_run_macro(macro_id.clone()).await;
    if res.get("ok").and_then(|v| v.as_bool()) != Some(false) {
        inner.record_event(
            "remote",
            format!("Makro: {macro_id}"),
            normalize_client_ip(Some(peer)),
        );
    }
    json_response(StatusCode::OK, merge_ok(res))
}

async fn route_brightness(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body_bytes: Bytes,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    if let Err(r) = inner.require_feature("remoteControl") {
        return r;
    }
    let body = parse_json_or_empty(&body_bytes);
    let Some(raw) = body.get("level").and_then(|v| v.as_f64()) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Ungültiger Helligkeitswert." }),
        );
    };
    if !raw.is_finite() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "Ungültiger Helligkeitswert." }),
        );
    }
    let level = raw.round().clamp(0.0, 100.0) as i32;
    let res = inner.callbacks.on_set_brightness(level).await;
    let mut out = merge_ok(res);
    if let Some(map) = out.as_object_mut() {
        map.entry("level".to_string()).or_insert(json!(level));
    }
    json_response(StatusCode::OK, out)
}

async fn route_fallback(
    State(inner): State<Arc<PhoneSyncInner>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = inner.require_auth(&headers, &query) {
        return r;
    }
    json_response(
        StatusCode::NOT_FOUND,
        json!({ "ok": false, "error": "Endpunkt nicht gefunden." }),
    )
}

// ============================================================================
// Streaming & Body Helpers
// ============================================================================

fn parse_json_or_empty(bytes: &[u8]) -> Value {
    if bytes.is_empty() {
        return json!({});
    }
    serde_json::from_slice(bytes).unwrap_or_else(|_| json!({}))
}

fn stream_file_range(path: PathBuf, start: u64, mut remaining: u64) -> Body {
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(8);
    tokio::spawn(async move {
        let mut file = match tokio::fs::File::open(&path).await {
            Ok(f) => f,
            Err(e) => {
                let _ = tx.send(Err(e)).await;
                return;
            }
        };
        if start > 0 {
            if let Err(e) = file.seek(std::io::SeekFrom::Start(start)).await {
                let _ = tx.send(Err(e)).await;
                return;
            }
        }
        let mut buf = vec![0u8; 64 * 1024];
        while remaining > 0 {
            let to_read = (remaining as usize).min(buf.len());
            match file.read(&mut buf[..to_read]).await {
                Ok(0) => break,
                Ok(n) => {
                    remaining -= n as u64;
                    if tx.send(Ok(Bytes::copy_from_slice(&buf[..n]))).await.is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e)).await;
                    break;
                }
            }
        }
    });
    Body::from_stream(ReceiverStream::new(rx))
}

// ============================================================================
// Mobile Web-App HTML Templates (Dark-Glass German UI, Zero External Assets)
// ============================================================================

fn render_pairing_html(pc_name: &str, invalid_attempt: bool) -> String {
    let safe_pc = escape_html(pc_name);
    let err_banner = if invalid_attempt {
        r#"<div class="err">Ungültiger Kopplungs-Code. Bitte erneut versuchen.</div>"#
    } else {
        ""
    };
    format!(
        r##"<!DOCTYPE html>
<html lang="de">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<meta name="theme-color" content="#060913">
<title>DeskPulse Mobile v3.5 – Koppeln</title>
<style>
  :root{{--bg:#060913;--card:rgba(15,23,42,.74);--border:rgba(255,255,255,.11);--accent:#38bdf8;--accent2:#818cf8;--text:#f8fafc;--muted:#94a3b8;--danger:#f87171}}
  *{{box-sizing:border-box}}
  body{{margin:0;min-height:100dvh;display:flex;align-items:center;justify-content:center;padding:20px;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;background:radial-gradient(circle at 18% 0%,rgba(56,189,248,.20),transparent 46%),radial-gradient(circle at 82% 100%,rgba(129,140,248,.18),transparent 48%),var(--bg);color:var(--text)}}
  .card{{width:100%;max-width:380px;background:var(--card);backdrop-filter:blur(24px);-webkit-backdrop-filter:blur(24px);border:1px solid var(--border);border-radius:22px;padding:30px 24px;box-shadow:0 24px 60px rgba(0,0,0,.62),inset 0 1px 0 rgba(255,255,255,.10);text-align:center}}
  .logo{{width:56px;height:56px;margin:0 auto 14px;border-radius:17px;background:linear-gradient(135deg,#38bdf8,#818cf8,#c084fc);display:flex;align-items:center;justify-content:center;font-weight:800;font-size:22px;color:#051526;box-shadow:0 10px 28px rgba(56,189,248,.32)}}
  h1{{margin:0 0 6px;font-size:20px;font-weight:800;letter-spacing:-.02em}}
  .ver{{display:inline-block;margin-bottom:10px;padding:3px 9px;border-radius:999px;font-size:11px;font-weight:700;background:rgba(56,189,248,.14);border:1px solid rgba(56,189,248,.32);color:#7dd3fc}}
  p{{margin:0 0 20px;font-size:13.5px;color:var(--muted);line-height:1.5}}
  input{{width:100%;padding:14px 16px;font-size:24px;letter-spacing:8px;text-align:center;font-weight:700;color:var(--text);background:rgba(3,7,18,.52);border:1px solid var(--border);border-radius:14px;outline:none;margin-bottom:14px}}
  input:focus{{border-color:var(--accent);box-shadow:0 0 0 3px rgba(56,189,248,.22)}}
  button{{width:100%;padding:14px;border:0;border-radius:14px;font-size:15px;font-weight:700;background:linear-gradient(135deg,#38bdf8,#6366f1);color:#fff;cursor:pointer;box-shadow:0 8px 24px rgba(56,189,248,.28)}}
  button:active{{transform:scale(.98)}}
  .err{{margin-bottom:14px;padding:10px 12px;border-radius:12px;background:rgba(248,113,113,.14);border:1px solid rgba(248,113,113,.35);color:var(--danger);font-size:13px}}
</style>
</head>
<body>
  <div class="card">
    <div class="logo">DP</div>
    <h1>DeskPulse Mobile</h1>
    <div class="ver">v3.5 Obsidian Deck</div>
    <p>Bitte gib den 6-stelligen Kopplungs-Code von <strong>{safe_pc}</strong> ein oder scanne den QR-Code in DeskPulse Studio.</p>
    {err_banner}
    <form method="GET" action="/">
      <input name="token" type="tel" inputmode="numeric" pattern="[0-9]{{6}}" maxlength="6" placeholder="000000" autocomplete="one-time-code" required autofocus>
      <button type="submit">Mit PC verbinden</button>
    </form>
  </div>
</body>
</html>"##
    )
}

fn render_mobile_app_html(
    pc_name: &str,
    token: &str,
    features: &PhoneSyncFeatures,
    volume: u8,
) -> String {
    let safe_pc = escape_html(pc_name);
    let boot_json = serde_json::to_string(&json!({
        "pcName": pc_name,
        "token": token,
        "features": features,
        "volume": volume,
    }))
    .unwrap_or_else(|_| "{}".to_string())
    .replace('<', r"\u003c");

    MOBILE_APP_HTML_TEMPLATE
        .replace("__DP_PC_NAME__", &safe_pc)
        .replace("__DP_BOOT_JSON__", &boot_json)
}

const MOBILE_APP_HTML_TEMPLATE: &str = r###"<!DOCTYPE html>
<html lang="de">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no,viewport-fit=cover">
<meta name="theme-color" content="#060913">
<meta name="apple-mobile-web-app-capable" content="yes">
<meta name="apple-mobile-web-app-status-bar-style" content="black-translucent">
<title>DeskPulse Mobile v3.5 – __DP_PC_NAME__</title>
<style>
  :root{
    --bg:#060913;--surface:rgba(15,23,42,.72);--surface-2:rgba(24,35,62,.68);
    --border:rgba(255,255,255,.10);--border-hi:rgba(255,255,255,.16);
    --accent:#38bdf8;--accent-rgb:56,189,248;--accent-2:#818cf8;--accent-3:#c084fc;
    --on-accent:#051526;--text:#f8fafc;--muted:#94a3b8;
    --success:#4ade80;--warn:#fbbf24;--danger:#f87171;--radius:18px;
  }
  *{box-sizing:border-box;-webkit-tap-highlight-color:transparent}
  html,body{margin:0;padding:0;min-height:100dvh;background:var(--bg);color:var(--text);font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Helvetica,Arial,sans-serif;overscroll-behavior:none}
  body{
    background:
      radial-gradient(circle at 12% 0%,rgba(var(--accent-rgb),.19),transparent 44%),
      radial-gradient(circle at 88% 14%,rgba(129,140,248,.18),transparent 42%),
      radial-gradient(circle at 50% 96%,rgba(168,85,247,.11),transparent 48%),
      var(--bg);
    padding-bottom:calc(98px + env(safe-area-inset-bottom,0px));
  }
  .topbar{
    position:sticky;top:0;z-index:20;display:flex;align-items:center;justify-content:space-between;gap:10px;
    padding:calc(12px + env(safe-area-inset-top,0px)) 14px 12px;
    background:rgba(6,9,19,.80);backdrop-filter:blur(24px);-webkit-backdrop-filter:blur(24px);
    border-bottom:1px solid rgba(255,255,255,.08);
  }
  .brand{display:flex;align-items:center;gap:10px;min-width:0}
  .brand-icon{width:35px;height:35px;border-radius:11px;background:linear-gradient(135deg,var(--accent),var(--accent-2),var(--accent-3));color:var(--on-accent);font-weight:800;font-size:14px;display:flex;align-items:center;justify-content:center;flex-shrink:0;box-shadow:0 6px 20px rgba(var(--accent-rgb),.32),inset 0 1px 0 rgba(255,255,255,.45)}
  .brand-title{font-size:14.5px;font-weight:800;line-height:1.15;display:flex;align-items:center;gap:6px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;letter-spacing:-.01em}
  .ver-tag{font-size:10px;font-weight:800;padding:2px 7px;border-radius:999px;background:linear-gradient(135deg,rgba(var(--accent-rgb),.22),rgba(129,140,248,.24));border:1px solid rgba(var(--accent-rgb),.40);color:var(--accent);flex-shrink:0}
  .brand-sub{font-size:11px;color:var(--muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;margin-top:1px}
  .topbar-right{display:flex;align-items:center;gap:7px;flex-shrink:0}
  .native-switch-btn{
    display:none;align-items:center;gap:4px;padding:5px 10px;border-radius:999px;
    border:1px solid rgba(var(--accent-rgb),.36);background:rgba(var(--accent-rgb),.14);color:var(--accent);
    font-size:11px;font-weight:700;cursor:pointer;flex-shrink:0;white-space:nowrap;
  }
  .native-switch-btn:active{transform:scale(.96)}
  .fold-all-btn{
    display:inline-flex;align-items:center;gap:4px;padding:4px 9px;border-radius:999px;
    border:1px solid var(--border);background:rgba(255,255,255,.06);color:var(--muted);
    font-size:10.5px;font-weight:700;cursor:pointer;flex-shrink:0;white-space:nowrap;
  }
  .fold-all-btn:active{transform:scale(.95);border-color:rgba(var(--accent-rgb),.45);color:var(--text)}
  .top-update-banner{
    display:none;align-items:center;justify-content:space-between;gap:10px;
    margin:10px 14px 0;padding:10px 13px;border-radius:15px;
    background:linear-gradient(135deg,rgba(16,185,129,.22),rgba(56,189,248,.18));
    border:1px solid rgba(74,222,128,.52);
    box-shadow:0 10px 28px rgba(0,0,0,.42),0 0 18px rgba(74,222,128,.16),inset 0 1px 0 rgba(255,255,255,.14);
    backdrop-filter:blur(18px);-webkit-backdrop-filter:blur(18px);
    position:sticky;top:64px;z-index:48;
  }
  .top-update-banner.show{display:flex}
  .top-update-meta{min-width:0;flex:1}
  .top-update-title{font-size:12.5px;font-weight:800;color:#d1fae5;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .top-update-sub{font-size:10.5px;color:#a7f3d0;opacity:.88;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .top-update-btn{
    padding:7px 12px;border-radius:999px;border:0;cursor:pointer;flex-shrink:0;
    background:linear-gradient(135deg,#22c55e,#10b981);color:#042f1e;
    font-size:11.5px;font-weight:800;box-shadow:0 6px 16px rgba(34,197,94,.32);
  }
  .top-update-btn:active{transform:scale(.95)}
  .perm-hint{
    margin:4px 0 6px;padding:7px 10px;border-radius:11px;font-size:11px;line-height:1.38;
    color:#fde68a;background:rgba(251,191,36,.12);border:1px solid rgba(251,191,36,.34);display:none;
  }
  .perm-hint.show{display:block}
  .conn-pill{display:inline-flex;align-items:center;gap:6px;padding:5px 10px;border-radius:999px;font-size:11.5px;font-weight:600;background:rgba(15,23,42,.72);border:1px solid var(--border);box-shadow:inset 0 1px 0 rgba(255,255,255,.07);flex-shrink:0}
  .dot{width:7px;height:7px;border-radius:50%;background:var(--warn);box-shadow:0 0 9px var(--warn)}
  .conn-pill.ok .dot{background:var(--success);box-shadow:0 0 10px var(--success)}
  .conn-pill.err .dot{background:var(--danger);box-shadow:0 0 10px var(--danger)}

  .container{max-width:620px;margin:0 auto;padding:14px}
  .apk-banner{
    position:relative;margin-bottom:14px;padding:14px 16px;border-radius:var(--radius);
    background:linear-gradient(135deg,rgba(var(--accent-rgb),.18),rgba(129,140,248,.16),rgba(192,132,252,.10)),var(--surface);
    backdrop-filter:blur(22px);-webkit-backdrop-filter:blur(22px);
    border:1px solid rgba(var(--accent-rgb),.34);box-shadow:0 12px 32px rgba(0,0,0,.4),inset 0 1px 0 rgba(255,255,255,.12);
  }
  .apk-banner-head{display:flex;align-items:flex-start;justify-content:space-between;gap:10px;margin-bottom:10px}
  .apk-banner-title{font-size:14.5px;font-weight:800;color:var(--text);margin:0 0 3px}
  .apk-banner-sub{font-size:12px;color:var(--muted);line-height:1.45;margin:0}
  .apk-dismiss{
    width:28px;height:28px;border-radius:999px;border:1px solid var(--border);
    background:rgba(255,255,255,.06);color:var(--muted);font-size:17px;line-height:1;
    display:inline-flex;align-items:center;justify-content:center;cursor:pointer;flex-shrink:0;
  }
  .tab-panel{display:none;flex-direction:column;gap:12px;animation:fadeUp .22s cubic-bezier(.22,1,.36,1)}
  .tab-panel.active{display:flex}
  @keyframes fadeUp{from{opacity:0;transform:translateY(8px)}to{opacity:1;transform:translateY(0)}}

  .card{
    background:linear-gradient(165deg,rgba(17,26,48,.76),rgba(10,16,32,.70));
    backdrop-filter:blur(22px);-webkit-backdrop-filter:blur(22px);
    border:1px solid var(--border);border-radius:var(--radius);padding:14px;
    box-shadow:0 12px 34px rgba(0,0,0,.42),inset 0 1px 0 rgba(255,255,255,.09);
  }
  .card-head{display:flex;align-items:center;justify-content:space-between;gap:10px;margin-bottom:10px}
  .card.dp-collapsible{transition:padding .18s ease}
  .dp-fold-head{cursor:pointer;user-select:none;-webkit-user-select:none}
  .dp-fold-head:active{opacity:.86}
  .dp-fold-chev{
    display:inline-flex;align-items:center;justify-content:center;
    width:24px;height:24px;border-radius:8px;flex-shrink:0;
    background:rgba(255,255,255,.05);border:1px solid rgba(255,255,255,.10);
    color:var(--muted);font-size:12px;line-height:1;
    transition:transform .2s cubic-bezier(.22,1,.36,1),color .15s,border-color .15s;
  }
  .dp-fold-body{display:block}
  .card.is-collapsed{padding-bottom:12px}
  .card.is-collapsed .dp-fold-head{margin-bottom:0}
  .card.is-collapsed .dp-fold-body{display:none}
  .card.is-collapsed .dp-fold-chev{transform:rotate(-90deg);color:var(--accent);border-color:rgba(var(--accent-rgb),.36)}
  .card-title{font-size:14.5px;font-weight:800;display:flex;align-items:center;gap:7px;margin:0;letter-spacing:-.01em}
  .badge{font-size:10.5px;font-weight:700;padding:3px 9px;border-radius:999px;background:rgba(var(--accent-rgb),.14);color:var(--accent);border:1px solid rgba(var(--accent-rgb),.28)}
  .badge.ok{background:rgba(74,222,128,.14);color:var(--success);border-color:rgba(74,222,128,.32)}
  .badge.purple{background:rgba(167,139,250,.16);color:#ddd6fe;border-color:rgba(167,139,250,.36)}
  .muted{color:var(--muted);font-size:12.5px}

  .tel-grid{display:grid;grid-template-columns:repeat(4,1fr);gap:8px}
  .tel-box{
    padding:10px 8px 9px;border-radius:14px;
    background:linear-gradient(180deg,rgba(4,8,18,.58),rgba(9,14,28,.45));
    border:1px solid rgba(255,255,255,.09);box-shadow:inset 0 1px 0 rgba(255,255,255,.06);
    text-align:center;
  }
  .tel-lbl{font-size:10px;font-weight:700;color:var(--muted);text-transform:uppercase;letter-spacing:.5px}
  .tel-val{font-size:16px;font-weight:800;margin-top:3px;color:var(--text);font-variant-numeric:tabular-nums}
  .tel-bar{height:4px;border-radius:999px;background:rgba(255,255,255,.08);overflow:hidden;margin:6px 2px 4px}
  .tel-bar-fill{height:100%;width:0%;border-radius:999px;background:linear-gradient(90deg,#38bdf8,#818cf8);transition:width .45s cubic-bezier(.22,1,.36,1),background .3s}
  .tel-bar-fill.warn{background:linear-gradient(90deg,#fbbf24,#f97316)}
  .tel-bar-fill.hot{background:linear-gradient(90deg,#f97316,#ef4444)}
  .tel-sub{font-size:10px;color:#7dd3fc;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}

  .now-playing{
    display:flex;align-items:center;justify-content:space-between;gap:10px;
    padding:10px 12px;border-radius:14px;background:rgba(4,8,18,.48);border:1px solid var(--border);margin-bottom:12px;
  }
  .np-meta{min-width:0;flex:1}
  .np-title{font-size:13.5px;font-weight:700;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .np-artist{font-size:11.5px;color:var(--muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;margin-top:2px}

  .media-controls{display:flex;align-items:center;justify-content:center;gap:14px;margin:6px 0 14px}
  .media-btn{
    width:50px;height:50px;border-radius:50%;border:1px solid var(--border-hi);
    background:rgba(255,255,255,.06);color:var(--text);display:flex;align-items:center;justify-content:center;
    cursor:pointer;transition:transform .12s,background .15s;box-shadow:inset 0 1px 0 rgba(255,255,255,.08);
  }
  .media-btn:active{transform:scale(.92)}
  .media-btn.play{width:64px;height:64px;background:linear-gradient(135deg,var(--accent),var(--accent-2));color:var(--on-accent);border:none;box-shadow:0 8px 26px rgba(var(--accent-rgb),.38),inset 0 1px 0 rgba(255,255,255,.45)}

  .vol-row{display:flex;align-items:center;gap:10px;padding:9px 12px;border-radius:14px;background:rgba(4,8,18,.48);border:1px solid var(--border)}
  .vol-row + .vol-row{margin-top:8px}
  .slider-ico{width:38px;height:38px;border-radius:50%;border:1px solid var(--border);background:rgba(255,255,255,.06);display:flex;align-items:center;justify-content:center;font-size:17px;flex-shrink:0}
  input[type="range"]{flex:1;accent-color:var(--accent);height:6px;cursor:pointer}
  .vol-val{min-width:42px;text-align:right;font-size:13px;font-weight:700;color:var(--accent);font-variant-numeric:tabular-nums}

  .deck-grid{display:grid;grid-template-columns:repeat(4,1fr);gap:8px}
  .deck-tile{
    display:flex;flex-direction:column;align-items:center;justify-content:center;gap:4px;
    padding:11px 5px;border-radius:15px;border:1px solid var(--border);
    background:linear-gradient(160deg,rgba(255,255,255,.07),rgba(255,255,255,.025));
    box-shadow:inset 0 1px 0 rgba(255,255,255,.08);
    color:var(--text);font-size:11px;font-weight:700;text-align:center;cursor:pointer;min-height:76px;
    transition:transform .12s,background .18s,border-color .18s,box-shadow .18s;
  }
  .deck-tile:active{transform:scale(.94)}
  .deck-tile.on{
    background:linear-gradient(145deg,rgba(var(--accent-rgb),.26),rgba(129,140,248,.22));
    border-color:rgba(var(--accent-rgb),.58);color:#f0f9ff;
    box-shadow:0 6px 20px rgba(var(--accent-rgb),.22),inset 0 1px 0 rgba(255,255,255,.18);
  }
  .deck-tile .ico{font-size:20px;line-height:1}
  .deck-tile .sub{font-size:9.5px;font-weight:600;color:var(--muted);line-height:1.1}

  .sp-card{border-color:rgba(167,139,250,.28);background:linear-gradient(165deg,rgba(28,18,52,.72),rgba(10,16,32,.74))}
  .sp-section-lbl{font-size:11px;font-weight:700;color:var(--muted);text-transform:uppercase;letter-spacing:.04em;margin:10px 0 6px}
  .sp-pad-grid{display:grid;grid-template-columns:repeat(3,1fr);gap:7px}
  .sp-pad-btn{
    display:flex;align-items:center;justify-content:center;gap:5px;min-width:0;
    padding:9px 8px;border-radius:12px;border:1px solid rgba(167,139,250,.28);
    background:linear-gradient(145deg,rgba(167,139,250,.14),rgba(15,23,42,.54));
    color:#ede9fe;font-size:11.5px;font-weight:700;cursor:pointer;
    transition:transform .12s,border-color .16s,background .16s;
  }
  .sp-pad-btn:active{transform:scale(.95);border-color:rgba(192,132,252,.6);background:rgba(167,139,250,.26)}
  .sp-pad-label{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .sp-btn-live{background:rgba(248,113,113,.18)!important;border-color:rgba(248,113,113,.50)!important;color:#fecaca!important}
  .sp-hype-wrap{margin-top:10px;padding:9px 11px;border-radius:13px;background:rgba(6,9,19,.46);border:1px solid rgba(167,139,250,.22)}
  .sp-hype-head{display:flex;align-items:center;justify-content:space-between;font-size:11px;font-weight:700;color:#e9d5ff;margin-bottom:6px}
  .sp-hype-bar{height:8px;border-radius:999px;background:rgba(255,255,255,.09);overflow:hidden;position:relative}
  .sp-hype-fill{height:100%;width:0%;border-radius:999px;background:linear-gradient(90deg,#38bdf8,#a855f7 55%,#f43f5e);box-shadow:0 0 12px rgba(168,85,247,.55);transition:width .45s cubic-bezier(.22,1,.36,1)}
  .sp-hype-fill.hot{background:linear-gradient(90deg,#f59e0b,#ec4899 55%,#ef4444);box-shadow:0 0 16px rgba(244,63,94,.75)}
  .sp-promo-btn{width:100%;margin-top:9px;display:flex;align-items:center;justify-content:center;gap:7px;padding:10px 12px;border-radius:12px;border:1px solid rgba(56,189,248,.42);background:linear-gradient(135deg,rgba(56,189,248,.18),rgba(168,85,247,.26));color:#f0f9ff;font-size:12.5px;font-weight:800;cursor:pointer;transition:transform .12s,box-shadow .16s}
  .sp-promo-btn:active{transform:scale(.97);box-shadow:0 0 16px rgba(56,189,248,.38)}
  .sp-auto-row{display:flex;gap:7px;flex-wrap:wrap;margin-top:9px}
  .sp-auto-pill{flex:1;min-width:130px;display:inline-flex;align-items:center;justify-content:center;gap:6px;padding:7px 10px;border-radius:999px;border:1px solid rgba(148,163,184,.22);background:rgba(15,23,42,.55);color:var(--muted);font-size:11.5px;font-weight:700;cursor:pointer;transition:all .16s ease}
  .sp-auto-pill.active{border-color:rgba(168,85,247,.62);background:linear-gradient(135deg,rgba(168,85,247,.28),rgba(56,189,248,.20));color:#f5f3ff;box-shadow:0 0 14px rgba(168,85,247,.28)}
  .sp-auto-pill:active{transform:scale(.96)}
  .pulse-promo-card{border-color:rgba(168,85,247,.34);background:linear-gradient(155deg,rgba(30,20,58,.78),rgba(10,16,32,.78))}
  .pulse-promo-link{display:inline-flex;align-items:center;justify-content:center;gap:6px;width:100%;margin-top:10px;padding:10px 14px;border-radius:12px;text-decoration:none;font-size:12.5px;font-weight:800;color:#fff;background:linear-gradient(135deg,#7c3aed,#0ea5e9);box-shadow:0 8px 22px rgba(124,58,237,.32)}
  .launcher-grid{display:grid;grid-template-columns:repeat(2,1fr);gap:8px}
  .launcher-tile{
    display:flex;align-items:center;gap:10px;padding:10px 11px;border-radius:14px;
    border:1px solid var(--border);
    background:linear-gradient(145deg,rgba(255,255,255,.065),rgba(15,23,42,.45));
    box-shadow:inset 0 1px 0 rgba(255,255,255,.08);
    color:var(--text);font-size:13px;font-weight:700;cursor:pointer;text-align:left;min-width:0;
    transition:transform .12s,border-color .16s,background .16s;
  }
  .launcher-tile:active{transform:scale(.96);border-color:rgba(var(--accent-rgb),.5);background:rgba(var(--accent-rgb),.16)}
  .launcher-ico{width:32px;height:32px;border-radius:10px;background:linear-gradient(135deg,rgba(var(--accent-rgb),.18),rgba(129,140,248,.18));border:1px solid rgba(255,255,255,.10);display:flex;align-items:center;justify-content:center;font-size:16px;flex-shrink:0}
  .launcher-name{flex:1;min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}

  .chip-row{display:flex;gap:7px;flex-wrap:wrap}
  .chip{
    display:inline-flex;align-items:center;gap:5px;
    padding:7px 11px;border-radius:999px;border:1px solid var(--border);
    background:rgba(255,255,255,.055);color:var(--text);font-size:12px;font-weight:600;cursor:pointer;
    transition:transform .12s,background .16s,border-color .16s,box-shadow .16s;
  }
  .chip:active{transform:scale(.95)}
  .chip.active{
    background:linear-gradient(135deg,rgba(var(--accent-rgb),.26),rgba(129,140,248,.24));
    border-color:rgba(var(--accent-rgb),.56);color:#f0f9ff;
    box-shadow:0 4px 14px rgba(var(--accent-rgb),.18),inset 0 1px 0 rgba(255,255,255,.14);
  }
  .chip.danger{background:rgba(248,113,113,.14);border-color:rgba(248,113,113,.38);color:#fecaca}
  .theme-dot{width:9px;height:9px;border-radius:50%;flex-shrink:0;box-shadow:0 0 8px currentColor}

  .audio-backend-pill{
    display:inline-flex;align-items:center;gap:4px;white-space:nowrap;
    padding:3px 9px;border-radius:999px;font-size:10.5px;font-weight:700;
    background:rgba(148,163,184,.14);border:1px solid rgba(148,163,184,.28);color:#cbd5e1;
  }
  .audio-backend-pill.vm-active{
    background:linear-gradient(135deg,rgba(var(--accent-rgb),.22),rgba(129,140,248,.22));
    border-color:rgba(var(--accent-rgb),.52);color:var(--accent);
    box-shadow:0 0 14px rgba(var(--accent-rgb),.18);
  }
  .vm-routing-panel{
    display:flex;flex-direction:column;gap:8px;padding:10px 11px;margin-bottom:10px;border-radius:14px;
    background:rgba(4,8,18,.52);border:1px solid rgba(var(--accent-rgb),.24);
  }
  .vm-routing-row{display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap}
  .vm-lbl{font-size:11px;font-weight:700;color:var(--muted);text-transform:uppercase;letter-spacing:.04em}
  .vm-routing-panel .chip{padding:5px 10px;font-size:11.5px}
  .vm-section{margin-bottom:10px}
  .vm-section-title{
    font-size:11px;font-weight:800;letter-spacing:.04em;text-transform:uppercase;
    color:var(--accent);margin:4px 0 7px;display:flex;align-items:center;gap:6px;
  }
  .vm-row{
    display:flex;flex-direction:column;gap:8px;padding:10px 12px;border-radius:14px;
    background:linear-gradient(145deg,rgba(var(--accent-rgb),.08),rgba(4,8,18,.55));
    border:1px solid rgba(var(--accent-rgb),.20);margin-bottom:8px;
  }
  .vm-row.muted{opacity:.72;border-color:rgba(248,113,113,.30);background:rgba(248,113,113,.06)}
  .vm-row-top{display:flex;align-items:center;justify-content:space-between;gap:8px}
  .vm-chan-name{font-size:12.5px;font-weight:700;color:var(--text);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .vm-chan-tag{font-size:10px;font-weight:700;padding:1.5px 6px;border-radius:999px;background:rgba(255,255,255,.07);color:var(--muted);margin-right:5px}
  .vm-row-ctrl{display:flex;align-items:center;gap:10px}
  .vm-fader{flex:1;height:28px;accent-color:var(--accent);cursor:pointer;touch-action:pan-y}
  .vm-db{min-width:54px;text-align:right;font-size:11.5px;font-weight:700;color:var(--accent);font-variant-numeric:tabular-nums}
  .vm-mute-btn{
    padding:5px 10px;border-radius:999px;border:1px solid var(--border);
    background:rgba(255,255,255,.07);color:var(--text);font-size:11px;font-weight:700;cursor:pointer;flex-shrink:0;
  }
  .vm-mute-btn.danger{background:rgba(248,113,113,.18);border-color:rgba(248,113,113,.45);color:#fecaca}

  .mixer-row{
    display:flex;flex-direction:column;gap:6px;padding:9px 11px;border-radius:13px;
    background:rgba(4,8,18,.44);border:1px solid rgba(255,255,255,.08);margin-bottom:7px;
  }
  .mixer-top{display:flex;align-items:center;justify-content:space-between;gap:8px;font-size:12.5px;font-weight:600}

  .screen-preview-box{
    position:relative;border-radius:14px;overflow:hidden;background:#020617;border:1px solid var(--border);
    aspect-ratio:16/9;display:flex;align-items:center;justify-content:center;margin-bottom:10px;
  }
  .screen-preview-box img{width:100%;height:100%;object-fit:contain;display:block}
  .touchpad{
    position:relative;width:100%;height:210px;border-radius:16px;
    background:linear-gradient(145deg,rgba(12,20,38,.92),rgba(24,35,62,.76));
    border:1.5px solid rgba(var(--accent-rgb),.34);touch-action:none;user-select:none;
    display:flex;flex-direction:column;align-items:center;justify-content:center;gap:6px;
    box-shadow:inset 0 0 38px rgba(var(--accent-rgb),.09);
  }
  .touchpad.active{border-color:var(--accent);box-shadow:inset 0 0 44px rgba(var(--accent-rgb),.22)}
  .tp-hint{font-size:12.5px;color:var(--muted);pointer-events:none;text-align:center;padding:0 16px}
  .key-grid{display:grid;grid-template-columns:repeat(4,1fr);gap:7px;margin-top:10px}
  .key-btn{
    padding:10px 6px;border-radius:12px;border:1px solid var(--border);background:rgba(255,255,255,.065);
    color:var(--text);font-size:12px;font-weight:700;cursor:pointer;text-align:center;
    box-shadow:inset 0 1px 0 rgba(255,255,255,.06);
  }
  .key-btn:active{transform:scale(.95);background:rgba(var(--accent-rgb),.22)}

  .app-grid{display:grid;grid-template-columns:repeat(2,1fr);gap:8px}
  .app-tile{
    display:flex;align-items:center;gap:9px;padding:11px 12px;border-radius:14px;
    border:1px solid var(--border);background:rgba(255,255,255,.055);color:var(--text);
    font-size:13px;font-weight:600;cursor:pointer;text-align:left;min-width:0;
  }
  .app-tile:active{transform:scale(.97);background:rgba(56,189,248,.16)}
  .app-tile span{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}

  .clip-box{
    background:rgba(4,8,18,.52);border:1px solid var(--border);border-radius:13px;padding:11px;
    min-height:66px;max-height:160px;overflow:auto;font-size:13px;line-height:1.45;
    white-space:pre-wrap;word-break:break-word;color:var(--text);margin-bottom:10px;
  }
  .clip-box.empty{color:var(--muted);font-style:italic}

  textarea,input[type="text"]{
    width:100%;background:rgba(4,8,18,.54);border:1px solid var(--border);border-radius:13px;
    color:var(--text);padding:11px 12px;font:inherit;font-size:14px;outline:none;resize:vertical;
  }
  textarea:focus,input[type="text"]:focus{border-color:var(--accent);box-shadow:0 0 0 3px rgba(56,189,248,.18)}

  .btn-row{display:flex;gap:8px;flex-wrap:wrap;margin-top:10px}
  .btn{
    flex:1;min-height:42px;display:inline-flex;align-items:center;justify-content:center;gap:7px;
    padding:9px 12px;border-radius:13px;border:1px solid var(--border);
    background:rgba(255,255,255,.065);color:var(--text);font-size:13.5px;font-weight:700;
    cursor:pointer;transition:transform .12s,background .15s,box-shadow .15s;text-decoration:none;
  }
  .btn:active{transform:scale(.96)}
  .btn.primary{background:linear-gradient(135deg,#38bdf8,#6366f1);color:#fff;border-color:transparent;box-shadow:0 6px 20px rgba(56,189,248,.28),inset 0 1px 0 rgba(255,255,255,.26)}
  .btn.subtle{background:rgba(255,255,255,.05);color:var(--text)}
  .btn.danger{background:rgba(248,113,113,.15);border-color:rgba(248,113,113,.38);color:#fecaca}
  .btn.sm{min-height:34px;padding:6px 10px;font-size:12px}

  .drop-zone{
    border:1.5px dashed rgba(56,189,248,.42);border-radius:15px;padding:18px 12px;text-align:center;
    background:rgba(56,189,248,.05);
  }
  .progress-wrap{margin-top:10px;display:none}
  .progress-wrap.show{display:block}
  .progress-bar{height:8px;border-radius:999px;background:rgba(255,255,255,.1);overflow:hidden;margin-top:5px}
  .progress-fill{height:100%;width:0%;background:linear-gradient(90deg,var(--accent),var(--accent-2));transition:width .12s linear}

  .file-list{display:flex;flex-direction:column;gap:7px}
  .file-item{
    display:flex;align-items:center;justify-content:space-between;gap:8px;
    padding:10px 11px;border-radius:13px;background:rgba(255,255,255,.045);border:1px solid rgba(255,255,255,.08);
  }
  .file-meta{min-width:0;flex:1}
  .file-name{font-size:13px;font-weight:700;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .file-sub{font-size:11px;color:var(--muted);margin-top:2px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .btn-mini{
    padding:7px 11px;border-radius:10px;border:1px solid rgba(56,189,248,.38);
    background:linear-gradient(135deg,rgba(56,189,248,.18),rgba(129,140,248,.14));color:#bae6fd;font-size:12px;font-weight:700;
    text-decoration:none;flex-shrink:0;cursor:pointer;
  }
  .btn-mini:active{transform:scale(.95)}
  .btn-mini.danger{border-color:rgba(248,113,113,.4);background:rgba(248,113,113,.15);color:#fecaca}

  .toggle-row{
    display:flex;align-items:center;justify-content:space-between;gap:10px;
    padding:10px 12px;border-radius:13px;background:rgba(4,8,18,.44);border:1px solid var(--border);margin-bottom:8px;
  }

  /* v3.1 Dedicated April KI Tab */
  .april-card{
    display:flex;flex-direction:column;gap:10px;
    min-height:calc(100dvh - 178px);
    background:linear-gradient(170deg,rgba(20,28,56,.82),rgba(11,15,34,.78));
    border-color:rgba(167,139,250,.22);
    box-shadow:0 16px 42px rgba(0,0,0,.48),0 0 28px rgba(129,140,248,.08),inset 0 1px 0 rgba(255,255,255,.11);
  }
  .april-hero{display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap}
  .april-id{display:flex;align-items:center;gap:10px;min-width:0}
  .april-orb{
    width:40px;height:40px;border-radius:14px;flex-shrink:0;
    background:linear-gradient(135deg,#38bdf8,#818cf8,#c084fc);
    display:flex;align-items:center;justify-content:center;font-size:19px;
    box-shadow:0 0 24px rgba(139,92,246,.42),inset 0 1px 0 rgba(255,255,255,.5);
    animation:aprilPulse 3.4s ease-in-out infinite;
  }
  @keyframes aprilPulse{0%,100%{box-shadow:0 0 20px rgba(139,92,246,.36)}50%{box-shadow:0 0 30px rgba(56,189,248,.52)}}
  .april-actions{display:flex;align-items:center;gap:6px;flex-wrap:wrap}
  .april-mem-pill{
    display:inline-flex;align-items:center;gap:5px;padding:6px 10px;border-radius:999px;
    border:1px solid rgba(167,139,250,.42);background:linear-gradient(135deg,rgba(129,140,248,.20),rgba(192,132,252,.18));
    color:#e9d5ff;font-size:11.5px;font-weight:700;cursor:pointer;
  }
  .april-mem-pill:active{transform:scale(.95)}
  .april-mem-drawer{
    display:none;flex-direction:column;gap:8px;padding:11px;border-radius:15px;
    background:rgba(4,8,20,.64);border:1px solid rgba(167,139,250,.28);
    animation:fadeUp .18s ease;
  }
  .april-mem-drawer.open{display:flex}
  .april-mem-list{display:flex;flex-direction:column;gap:6px;max-height:175px;overflow-y:auto}
  .april-mem-item{
    display:flex;align-items:flex-start;gap:8px;padding:8px 10px;border-radius:11px;
    background:rgba(129,140,248,.10);border:1px solid rgba(167,139,250,.20);font-size:12.5px;line-height:1.4;
  }
  .april-chips{display:grid;grid-template-columns:repeat(3,1fr);gap:6px}
  .april-chip{
    padding:8px 6px;border-radius:12px;border:1px solid rgba(255,255,255,.10);
    background:linear-gradient(145deg,rgba(255,255,255,.065),rgba(15,23,42,.45));
    color:#e2e8f0;font-size:11.5px;font-weight:700;cursor:pointer;text-align:center;
    white-space:nowrap;overflow:hidden;text-overflow:ellipsis;
    transition:transform .12s,border-color .15s,background .15s;
  }
  .april-chip:active{transform:scale(.95);border-color:rgba(56,189,248,.5);background:rgba(56,189,248,.18)}
  .ai-log{
    flex:1;min-height:220px;max-height:48dvh;overflow-y:auto;
    display:flex;flex-direction:column;gap:9px;padding:6px 2px;
  }
  .ai-msg{padding:10px 13px;border-radius:16px;font-size:13.5px;line-height:1.48;word-break:break-word}
  .ai-msg.user{
    background:linear-gradient(135deg,rgba(56,189,248,.30),rgba(99,102,241,.34));
    border:1px solid rgba(56,189,248,.42);color:#f8fafc;
    align-self:flex-end;max-width:86%;border-bottom-right-radius:5px;
    box-shadow:0 6px 18px rgba(14,165,233,.16);
  }
  .ai-msg.bot{
    background:linear-gradient(145deg,rgba(30,41,59,.80),rgba(23,23,48,.76));
    border:1px solid rgba(167,139,250,.26);color:#f1f5f9;
    align-self:flex-start;max-width:92%;border-bottom-left-radius:5px;
    box-shadow:0 6px 18px rgba(0,0,0,.28);
  }
  .ai-msg-meta{font-size:10px;font-weight:700;color:#a5b4fc;margin-bottom:4px;display:flex;align-items:center;gap:6px}
  .ai-msg.user .ai-msg-meta{color:#bae6fd;justify-content:flex-end}
  .ai-msg code{background:rgba(0,0,0,.38);padding:1px 5px;border-radius:5px;font-family:ui-monospace,Consolas,monospace;font-size:12px;color:#7dd3fc}
  .april-action-pills{display:flex;flex-wrap:wrap;gap:6px;margin-top:8px}
  .april-action-pill{
    display:inline-flex;align-items:center;gap:5px;padding:4px 10px;border-radius:999px;
    font-size:11px;font-weight:750;letter-spacing:.01em;color:#e0f2fe;
    background:linear-gradient(135deg,rgba(56,189,248,.18),rgba(99,102,241,.24));
    border:1px solid rgba(56,189,248,.46);
    box-shadow:0 0 14px rgba(56,189,248,.22),inset 0 1px 0 rgba(255,255,255,.16);
  }
  .april-action-pill.end-call{
    color:#ffe4e6;
    background:linear-gradient(135deg,rgba(244,63,94,.24),rgba(190,24,93,.22));
    border-color:rgba(251,113,133,.52);
    box-shadow:0 0 14px rgba(244,63,94,.24),inset 0 1px 0 rgba(255,255,255,.14);
  }
  .april-action-pill.err{
    color:#fecaca;
    background:rgba(239,68,68,.16);
    border-color:rgba(248,113,113,.45);
    box-shadow:0 0 12px rgba(239,68,68,.18);
  }
  .april-composer{
    display:flex;align-items:center;gap:7px;padding:6px;border-radius:16px;
    background:rgba(4,8,18,.68);border:1px solid rgba(255,255,255,.12);
  }
  .april-composer input[type="text"]{border:0;background:transparent;padding:8px 6px;box-shadow:none}
  .april-composer input[type="text"]:focus{box-shadow:none}
  .voice-btn{
    width:40px;height:40px;border-radius:12px;border:1px solid var(--border);
    background:rgba(255,255,255,.07);color:var(--text);font-size:17px;
    display:flex;align-items:center;justify-content:center;cursor:pointer;flex-shrink:0;
    transition:transform .12s,background .18s,border-color .18s;
  }
  .voice-btn:active{transform:scale(.93)}
  .voice-btn.listening{
    background:linear-gradient(135deg,rgba(244,63,94,.34),rgba(168,85,247,.34));
    border-color:#fb7185;color:#fff;animation:voicePulse 1s infinite;
  }
  @keyframes voicePulse{0%,100%{box-shadow:0 0 0 0 rgba(244,63,94,.5)}50%{box-shadow:0 0 0 8px rgba(244,63,94,0)}}
  .april-send-btn{
    width:42px;height:40px;border-radius:12px;border:0;flex-shrink:0;cursor:pointer;
    background:linear-gradient(135deg,#38bdf8,#818cf8);color:#fff;font-size:16px;font-weight:800;
    display:flex;align-items:center;justify-content:center;
    box-shadow:0 6px 18px rgba(56,189,248,.32);
  }
  .april-send-btn:active{transform:scale(.93)}

  .stat-grid{display:grid;grid-template-columns:1fr 1fr;gap:8px;margin-bottom:10px}
  .stat-box{padding:10px;border-radius:13px;background:rgba(4,8,18,.48);border:1px solid var(--border)}
  .stat-label{font-size:11px;color:var(--muted);margin-bottom:3px}
  .stat-value{font-size:17px;font-weight:700}

  .bottom-nav{
    position:fixed;left:10px;right:10px;bottom:calc(10px + env(safe-area-inset-bottom,0px));
    max-width:600px;margin:0 auto;z-index:25;
    display:grid;grid-template-columns:repeat(6,1fr);gap:3px;
    padding:6px;border-radius:22px;
    background:rgba(8,13,26,.86);backdrop-filter:blur(26px);-webkit-backdrop-filter:blur(26px);
    border:1px solid rgba(255,255,255,.12);
    box-shadow:0 16px 42px rgba(0,0,0,.64),inset 0 1px 0 rgba(255,255,255,.10);
  }
  .nav-btn{
    display:flex;flex-direction:column;align-items:center;justify-content:center;gap:3px;
    padding:7px 2px;border-radius:16px;border:1px solid transparent;background:transparent;color:var(--muted);
    font-size:9.8px;font-weight:700;cursor:pointer;
    transition:background .18s,color .18s,transform .12s,border-color .18s,box-shadow .18s;
  }
  .nav-btn:active{transform:scale(.94)}
  .nav-btn.active{
    color:#f0f9ff;
    background:linear-gradient(135deg,rgba(56,189,248,.24),rgba(129,140,248,.22));
    border-color:rgba(56,189,248,.42);
    box-shadow:0 4px 16px rgba(56,189,248,.22),inset 0 1px 0 rgba(255,255,255,.16);
  }
  .nav-btn.april-nav{color:#c4b5fd}
  .nav-btn.april-nav.active{
    color:#f5f3ff;
    background:linear-gradient(135deg,rgba(56,189,248,.28),rgba(168,85,247,.34));
    border-color:rgba(167,139,250,.58);
    box-shadow:0 4px 18px rgba(139,92,246,.34),inset 0 1px 0 rgba(255,255,255,.20);
  }

  .toast{
    position:fixed;left:50%;bottom:calc(92px + env(safe-area-inset-bottom,0px));transform:translate(-50%,16px);
    z-index:50;padding:9px 16px;border-radius:999px;font-size:12.5px;font-weight:700;
    background:rgba(10,16,32,.95);backdrop-filter:blur(16px);-webkit-backdrop-filter:blur(16px);
    border:1px solid rgba(56,189,248,.46);color:var(--text);
    box-shadow:0 12px 34px rgba(0,0,0,.58);opacity:0;pointer-events:none;transition:opacity .2s,transform .2s;
    max-width:92vw;text-align:center;
  }
  .toast.show{opacity:1;transform:translate(-50%,0)}
  .toast.err{border-color:rgba(248,113,113,.55);color:#fecaca}
  .toast.pulse-live{
    border-color:rgba(192,132,252,.78);color:#faf5ff;
    background:linear-gradient(135deg,rgba(46,16,101,.96),rgba(14,34,68,.96));
    box-shadow:0 0 28px rgba(168,85,247,.55),0 12px 34px rgba(0,0,0,.64);
    border-radius:16px;padding:11px 16px;
  }

  .ring-overlay{
    position:fixed;inset:0;z-index:100;display:none;align-items:center;justify-content:center;padding:24px;
    background:rgba(11,17,32,.92);
  }
  .ring-overlay.show{display:flex}
  .ring-card{
    width:100%;max-width:340px;text-align:center;padding:28px 20px;border-radius:24px;
    background:linear-gradient(160deg,rgba(56,189,248,.22),rgba(15,23,42,.95));
    border:1px solid rgba(56,189,248,.5);box-shadow:0 0 50px rgba(56,189,248,.35);
    animation:pulseRing 1.1s infinite;
  }
  @keyframes pulseRing{0%,100%{transform:scale(1)}50%{transform:scale(1.03)}}
  .ring-icon{width:68px;height:68px;margin:0 auto 14px;border-radius:50%;background:var(--accent);color:var(--on-accent);display:flex;align-items:center;justify-content:center}

  /* v2.4 Monect + AnyDesk Remote, Macro Pad, Task-Manager & File Explorer */
  .seg-tabs{display:grid;grid-template-columns:repeat(5,1fr);gap:5px;padding:4px;border-radius:13px;background:rgba(0,0,0,.32);border:1px solid var(--border);margin-bottom:12px}
  .seg-tab{padding:8px 3px;border-radius:9px;border:0;background:transparent;color:var(--muted);font-size:11px;font-weight:700;cursor:pointer;text-align:center;line-height:1.25;transition:background .15s,color .15s}
  .seg-tab.active{background:rgba(var(--accent-rgb),.22);color:var(--accent);box-shadow:inset 0 0 0 1px rgba(var(--accent-rgb),.42)}
  .macro-pane{display:none;flex-direction:column;gap:9px}
  .macro-pane.active{display:flex}
  .macro-sec-lbl{font-size:11px;font-weight:700;text-transform:uppercase;letter-spacing:.45px;color:var(--muted);margin:2px 0 -3px}
  .pres-big-grid{display:grid;grid-template-columns:1fr 1fr;gap:10px}
  .pres-big-btn{min-height:86px;border-radius:16px;border:1px solid rgba(56,189,248,.4);background:linear-gradient(145deg,rgba(56,189,248,.22),rgba(129,140,248,.16));color:var(--text);font-size:17px;font-weight:800;cursor:pointer;display:flex;align-items:center;justify-content:center;gap:8px}
  .pres-big-btn:active{transform:scale(.96);background:rgba(56,189,248,.34)}
  .pres-timer-row{display:flex;align-items:center;justify-content:space-between;gap:8px;padding:9px 12px;border-radius:12px;background:rgba(0,0,0,.28);border:1px solid var(--border)}
  .pres-timer-val{font-family:ui-monospace,SFMono-Regular,Consolas,monospace;font-size:20px;font-weight:800;color:var(--accent)}
  .numpad-grid{display:grid;grid-template-columns:repeat(4,1fr);gap:7px}
  .num-btn{min-height:46px;border-radius:12px;border:1px solid var(--border);background:rgba(255,255,255,.075);color:var(--text);font-size:15px;font-weight:800;cursor:pointer;display:flex;align-items:center;justify-content:center}
  .num-btn:active{transform:scale(.94);background:rgba(56,189,248,.24)}
  .num-btn.op{background:rgba(56,189,248,.13);border-color:rgba(56,189,248,.3);color:#bae6fd;font-size:13.5px}
  .num-btn.accent{background:linear-gradient(135deg,var(--accent),var(--accent-2));color:var(--on-accent);border-color:transparent}
  .num-btn.span2{grid-column:span 2}
  .key-grid-3{display:grid;grid-template-columns:repeat(3,1fr);gap:7px}
  .key-grid-5{display:grid;grid-template-columns:repeat(5,1fr);gap:6px}

  /* AnyDesk Fullscreen Landscape Remote Desktop Overlay */
  .rd-overlay{position:fixed;inset:0;z-index:90;background:#000;display:none;overflow:hidden;touch-action:none;user-select:none}
  .rd-overlay.show{display:block}
  .rd-stage{position:absolute;inset:0;display:flex;align-items:center;justify-content:center;overflow:hidden;touch-action:none}
  .rd-img{width:100%;height:100%;object-fit:contain;display:block;transform-origin:center center;will-change:transform;pointer-events:none}
  .rd-tap-dot{position:fixed;width:26px;height:26px;border-radius:50%;border:2px solid #38bdf8;background:rgba(56,189,248,.38);transform:translate(-50%,-50%) scale(.4);opacity:0;pointer-events:none;z-index:93;transition:transform .22s ease,opacity .22s ease}
  .rd-hud-wrap{position:fixed;top:calc(8px + env(safe-area-inset-top,0px));left:8px;right:8px;z-index:92;display:flex;flex-direction:column;align-items:center;gap:6px;pointer-events:none}
  .rd-hud-toggle{pointer-events:auto;padding:5px 12px;border-radius:999px;border:1px solid rgba(56,189,248,.48);background:rgba(2,6,23,.78);backdrop-filter:blur(12px);color:#e0f2fe;font-size:11.5px;font-weight:700;cursor:pointer;box-shadow:0 6px 20px rgba(0,0,0,.5)}
  .rd-hud-bar{pointer-events:auto;display:flex;align-items:center;gap:5px;flex-wrap:wrap;justify-content:center;max-width:100%;padding:7px 9px;border-radius:14px;background:rgba(2,6,23,.84);backdrop-filter:blur(16px);border:1px solid rgba(255,255,255,.16);box-shadow:0 12px 34px rgba(0,0,0,.65)}
  .rd-hud-bar.collapsed{display:none}
  .rd-hbtn{padding:6px 9px;border-radius:9px;border:1px solid rgba(255,255,255,.15);background:rgba(255,255,255,.08);color:#f8fafc;font-size:11.5px;font-weight:700;cursor:pointer;white-space:nowrap}
  .rd-hbtn:active{transform:scale(.94);background:rgba(56,189,248,.25)}
  .rd-hbtn.active{background:rgba(56,189,248,.26);border-color:#38bdf8;color:#e0f2fe}
  .rd-hbtn.danger{background:rgba(248,113,113,.22);border-color:rgba(248,113,113,.5);color:#fecaca}
  .rd-kb-bar{pointer-events:auto;display:none;align-items:center;gap:6px;width:min(520px,96vw);padding:7px 8px;border-radius:13px;background:rgba(2,6,23,.92);border:1px solid rgba(56,189,248,.42);box-shadow:0 10px 28px rgba(0,0,0,.7)}
  .rd-kb-bar.show{display:flex}
  .rd-kb-bar input{flex:1;padding:8px 10px;font-size:13.5px;border-radius:9px}

  /* Task Manager & File Explorer */
  .task-badges{display:flex;gap:5px;align-items:center;flex-wrap:wrap;margin-top:3px}
  .t-pill{font-size:10.5px;font-weight:700;padding:2px 6px;border-radius:6px;background:rgba(56,189,248,.14);color:#bae6fd;border:1px solid rgba(56,189,248,.25)}
  .t-pill.ram{background:rgba(129,140,248,.16);color:#c7d2fe;border-color:rgba(129,140,248,.28)}
  .t-pill.hot{background:rgba(251,191,36,.18);color:#fde68a;border-color:rgba(251,191,36,.38)}
  .btn-mini:disabled{opacity:.42;cursor:not-allowed}
  .fs-toolbar{display:flex;align-items:center;gap:7px;margin:8px 0}
  .fs-crumbs{flex:1;min-width:0;display:flex;align-items:center;gap:4px;overflow-x:auto;padding:6px 9px;border-radius:10px;background:rgba(0,0,0,.3);border:1px solid var(--border);font-size:12px;white-space:nowrap}
  .fs-crumb{border:0;background:transparent;color:#bae6fd;font:inherit;font-weight:600;padding:2px 4px;border-radius:6px;cursor:pointer;flex-shrink:0}
  .fs-crumb:active{background:rgba(56,189,248,.2)}
  .fs-sep{color:var(--muted);font-size:11px}
  .fs-row-dir{cursor:pointer}
  .fs-row-dir:active{background:rgba(56,189,248,.14)}
  .fs-actions{display:flex;gap:5px;flex-shrink:0;align-items:center}

  /* Image Lightbox */
  .img-lightbox{position:fixed;inset:0;z-index:95;background:rgba(2,6,23,.94);backdrop-filter:blur(12px);display:none;flex-direction:column;align-items:center;justify-content:center;padding:16px;gap:12px}
  .img-lightbox.show{display:flex}
  .img-lb-top{width:100%;max-width:680px;display:flex;align-items:center;justify-content:space-between;gap:10px}
  .img-lb-name{font-size:13.5px;font-weight:700;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;flex:1}
  .img-lb-img{max-width:100%;max-height:78dvh;object-fit:contain;border-radius:12px;border:1px solid var(--border);background:#020617}
</style>
</head>
<body>
  <header class="topbar">
    <div class="brand">
      <div class="brand-icon">DP</div>
      <div style="min-width:0">
        <div class="brand-title">DeskPulse Mobile <span class="ver-tag">v3.5</span></div>
        <div class="brand-sub" id="pcNameLabel">__DP_PC_NAME__</div>
      </div>
    </div>
    <div class="topbar-right">
      <button class="fold-all-btn" id="btnToggleAllFold" type="button" title="Alle Bereiche auf-/zuklappen">⇅ Alle auf/zu</button>
      <button class="native-switch-btn" id="btnSwitchPc" type="button">📱 PC</button>
      <div class="conn-pill" id="connPill"><span class="dot"></span><span id="connText">Verbindet…</span></div>
    </div>
  </header>

  <div class="top-update-banner" id="topAutoUpdateBanner" role="status" aria-live="polite">
    <div class="top-update-meta">
      <div class="top-update-title" id="topAutoUpdateTitle">⬆️ Neues App-Update verfügbar</div>
      <div class="top-update-sub" id="topAutoUpdateSub">Tippe für direktes In-App-Update</div>
    </div>
    <button class="top-update-btn" id="btnTopAutoUpdate" type="button">⬆️ Jetzt updaten</button>
  </div>

  <main class="container">
    <div class="apk-banner" id="apkBanner">
      <div class="apk-banner-head">
        <div>
          <div class="apk-banner-title">DeskPulse Mobile v3.5 (.apk)</div>
          <p class="apk-banner-sub">Voicemeeter-Mixer, Live-Accent-Sync, April KI, PC Schnell-Starter, Makro-Deck &amp; AnyDesk Vollbild-Remote.</p>
        </div>
        <button class="apk-dismiss" id="btnDismissApkBanner" type="button" aria-label="Banner schließen">&times;</button>
      </div>
      <div class="btn-row" style="margin-top:0">
        <a class="btn primary" href="/download/deskpulse-mobile.apk" download="DeskPulse-Mobile.apk">📲 APK herunterladen</a>
        <a class="btn subtle" id="openInAppLink" href="#">⚡ In App öffnen</a>
      </div>
    </div>

    <!-- TAB 1: COMMAND DECK (TELEMETRY, AUDIO & DISPLAY, STREAM-DECK, LAUNCHER, MACROS, PROFILES, THEMES, MIXER, POWER) -->
    <section class="tab-panel active" id="tab-deck">
      <div class="card">
        <div class="card-head">
          <h2 class="card-title">📊 Live PC-Telemetrie</h2>
          <span class="badge ok" id="telStatusBadge">Live</span>
        </div>
        <div class="tel-grid">
          <div class="tel-box"><div class="tel-lbl">CPU</div><div class="tel-val" id="telCpu">–%</div><div class="tel-bar"><div class="tel-bar-fill" id="telCpuBar"></div></div><div class="tel-sub" id="telCpuSub">Last</div></div>
          <div class="tel-box"><div class="tel-lbl">GPU</div><div class="tel-val" id="telGpu">–%</div><div class="tel-bar"><div class="tel-bar-fill" id="telGpuBar"></div></div><div class="tel-sub" id="telGpuTemp">–°C</div></div>
          <div class="tel-box"><div class="tel-lbl">RAM</div><div class="tel-val" id="telRam">–%</div><div class="tel-bar"><div class="tel-bar-fill" id="telRamBar"></div></div><div class="tel-sub" id="telRamSub">– GB</div></div>
          <div class="tel-box"><div class="tel-lbl">Netz</div><div class="tel-val" id="telNet">–</div><div class="tel-bar"><div class="tel-bar-fill" id="telNetBar"></div></div><div class="tel-sub">Mbps</div></div>
        </div>
      </div>

      <div class="card" id="remoteMediaCard">
        <div class="card-head">
          <h2 class="card-title">🎵 Audio &amp; Display</h2>
          <div style="display:flex;align-items:center;gap:6px;flex-shrink:0">
            <span class="audio-backend-pill" id="npBackendPill">🔊 Windows Audio</span>
            <span class="badge" id="npBadge">Bereit</span>
          </div>
        </div>
        <div class="now-playing">
          <div class="np-meta">
            <div class="np-title" id="npTitle">Keine aktive Medienwiedergabe</div>
            <div class="np-artist" id="npArtist">Spotify, YouTube oder Browser-Audio</div>
          </div>
        </div>
        <div class="media-controls">
          <button class="media-btn" data-media="prev" aria-label="Zurück"><svg width="22" height="22" viewBox="0 0 24 24" fill="currentColor"><path d="M6 6h2v12H6zm3.5 6l8.5 6V6z"/></svg></button>
          <button class="media-btn play" data-media="play-pause" aria-label="Play/Pause"><svg width="26" height="26" viewBox="0 0 24 24" fill="currentColor"><path d="M6 5l9 7-9 7V5zm10 0h2v14h-2z"/></svg></button>
          <button class="media-btn" data-media="next" aria-label="Weiter"><svg width="22" height="22" viewBox="0 0 24 24" fill="currentColor"><path d="M6 18l8.5-6L6 6v12zM16 6v12h2V6h-2z"/></svg></button>
        </div>
        <div class="vol-row">
          <button class="media-btn" data-media="mute" aria-label="Stumm" style="width:38px;height:38px;flex-shrink:0"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M11 5L6 9H2v6h4l5 4V5z"/><line x1="23" y1="9" x2="17" y2="15"/><line x1="17" y1="9" x2="23" y2="15"/></svg></button>
          <input type="range" id="volSlider" min="0" max="100" value="50" aria-label="PC Lautstärke">
          <span class="vol-val" id="volValue">50%</span>
        </div>
        <div class="vol-row">
          <div class="slider-ico" title="Monitor-Helligkeit">☀️</div>
          <input type="range" id="brightnessSlider" min="0" max="100" value="80" aria-label="Monitor-Helligkeit">
          <span class="vol-val" id="brightnessValue">80%</span>
        </div>
      </div>

      <div class="card" id="remoteDeckCard">
        <div class="card-head">
          <h2 class="card-title">⚡ DeskPulse Stream-Deck</h2>
          <span class="badge">1-Tap</span>
        </div>
        <div class="deck-grid">
          <button class="deck-tile" data-dp-toggle="clean" id="dt-clean"><span class="ico">🧹</span><span>Clean Mode</span></button>
          <button class="deck-tile" data-dp-toggle="gaming" id="dt-gaming"><span class="ico">🎮</span><span>Gaming</span></button>
          <button class="deck-tile" data-dp-toggle="wallpaper" id="dt-wallpaper"><span class="ico">🌌</span><span>Wallpaper</span></button>
          <button class="deck-tile" data-dp-toggle="visualizer" id="dt-visualizer"><span class="ico">🎵</span><span>Visualizer</span></button>
          <button class="deck-tile" data-dp-toggle="snap"><span class="ico">📐</span><span>Snap-Zonen</span></button>
          <button class="deck-tile" data-dp-toggle="shelf"><span class="ico">📂</span><span>Shelf</span></button>
          <button class="deck-tile" data-dp-toggle="screenshot"><span class="ico">📸</span><span>Screenshot</span></button>
          <button class="deck-tile" data-power="lock"><span class="ico">🔒</span><span>Sperren</span></button>
        </div>
      </div>

      <div class="card sp-card" id="mobileStreamPulseCard" data-fold-id="streampulse" style="display:none;">
        <div class="card-head">
          <h2 class="card-title">🎙️ StreamPulse Studio</h2>
          <span class="badge purple" id="spStatusBadge">Installiert</span>
        </div>
        <div class="deck-grid">
          <button class="deck-tile" type="button" id="spBtnLaunch"><span class="ico">🚀</span><span>Fokus / Start</span></button>
          <button class="deck-tile" type="button" data-sp-action="tts_stop"><span class="ico">🔇</span><span>TTS Stopp</span></button>
          <button class="deck-tile" type="button" data-sp-action="overlay_toggle"><span class="ico">🖥️</span><span>Overlay</span></button>
          <button class="deck-tile" type="button" data-sp-action="sound_stop"><span class="ico">🛑</span><span>Sound Stopp</span></button>
        </div>
        <div class="sp-hype-wrap" id="spHypeWrap">
          <div class="sp-hype-head"><span>🔥 Hype-Meter</span><span id="spHypeVal">0%</span></div>
          <div class="sp-hype-bar"><div class="sp-hype-fill" id="spHypeFill" style="width:0%"></div></div>
        </div>
        <button class="sp-promo-btn" type="button" id="spBtnChatPromo">📣 !pulsesuite Chat-Promo senden</button>
        <div class="sp-auto-row" id="spAutoRow">
          <button class="sp-auto-pill" type="button" id="spAutoObsGaming" data-sp-auto="obsAutoGaming">🎮 OBS Auto-Gaming</button>
          <button class="sp-auto-pill" type="button" id="spAutoHypeAlerts" data-sp-auto="hypeAlerts">🔥 Hype-Alerts</button>
        </div>
        <div id="spObsSection" style="display:none;">
          <div class="sp-section-lbl">OBS Steuerung</div>
          <div class="btn-row" style="margin-top:0;margin-bottom:8px">
            <button class="btn subtle sm" type="button" id="spBtnObsStream">🎬 Stream</button>
            <button class="btn subtle sm" type="button" id="spBtnObsRecord">⏺️ Rec</button>
          </div>
          <div class="chip-row" id="spObsSceneChips"></div>
        </div>
        <div id="spSoundsSection" style="display:none;">
          <div class="sp-section-lbl">Soundboard</div>
          <div class="sp-pad-grid" id="spSoundPads"></div>
        </div>
      </div>

      <div class="card" id="deckLauncherCard">
        <div class="card-head">
          <h2 class="card-title">🚀 PC Schnell-Starter</h2>
          <button class="btn subtle sm" id="btnRefreshLauncher" style="flex:0" title="Neu laden">↻</button>
        </div>
        <div class="launcher-grid" id="deckLauncherGrid">
          <div class="muted" style="grid-column:1/-1;text-align:center;padding:8px 0">Lade PC-Apps…</div>
        </div>
      </div>

      <div class="card" id="deckMacroCard">
        <div class="card-head">
          <h2 class="card-title">⚡ Custom PC-Makro-Deck</h2>
          <span class="badge purple">Pro Makros</span>
        </div>
        <div class="deck-grid">
          <button class="deck-tile" data-macro="clip-save"><span class="ico">🎬</span><span>Clip</span><span class="sub">Alt+F10</span></button>
          <button class="deck-tile" data-macro="discord-mute"><span class="ico">🔇</span><span>Discord</span><span class="sub">Mute</span></button>
          <button class="deck-tile" data-macro="screenshot"><span class="ico">📸</span><span>Screenshot</span><span class="sub">Foto</span></button>
          <button class="deck-tile" data-macro="monitor-off"><span class="ico">🖥️</span><span>Monitor</span><span class="sub">Aus</span></button>
          <button class="deck-tile" data-macro="explorer"><span class="ico">📂</span><span>Explorer</span><span class="sub">Win+E</span></button>
          <button class="deck-tile" data-macro="task-manager"><span class="ico">⚙️</span><span>Tasks</span><span class="sub">Manager</span></button>
          <button class="deck-tile" data-macro="clean-desktop"><span class="ico">🧹</span><span>Desktop</span><span class="sub">Clean</span></button>
          <button class="deck-tile" data-macro="lock"><span class="ico">🔒</span><span>Sperren</span><span class="sub">Win+L</span></button>
        </div>
      </div>

      <div class="card" id="deckBackupsCard">
        <div class="card-head">
          <h2 class="card-title">📂 PC-Profile &amp; Backups</h2>
          <button class="btn subtle sm" id="btnRefreshBackups" style="flex:0" title="Neu laden">↻</button>
        </div>
        <div class="file-list" id="deckBackupsList">
          <div class="muted" style="text-align:center;padding:8px 0">Lade gespeicherte PC-Profile…</div>
        </div>
      </div>

      <div class="card" id="remoteThemeCard">
        <div class="card-head">
          <h2 class="card-title">🎨 Themes &amp; Live-Wallpaper</h2>
          <button class="btn subtle sm" id="btnRefreshThemes" style="flex:0" title="Neu laden">↻</button>
        </div>
        <div class="muted" style="font-size:11.5px;margin-bottom:6px">Desktop-Theme</div>
        <div class="chip-row" id="mobileThemeChips" style="margin-bottom:10px">
          <span class="muted">Lade Designs…</span>
        </div>
        <div class="muted" style="font-size:11.5px;margin-bottom:6px">Live-Wallpaper</div>
        <div class="chip-row" id="mobileWpChips"></div>
      </div>

      <div class="card" id="remoteMixerCard">
        <div class="card-head">
          <h2 class="card-title">🎛️ Audio-Geräte &amp; App-Mixer</h2>
          <div style="display:flex;align-items:center;gap:6px;flex-shrink:0">
            <span class="audio-backend-pill" id="audioBackendPill">🔊 Windows Audio</span>
            <button class="btn subtle sm" id="btnRefreshMixer" style="flex:0" title="Neu laden">↻</button>
          </div>
        </div>
        <div id="vmRoutingPanel" class="vm-routing-panel" style="display:none">
          <div class="vm-routing-row">
            <span class="vm-lbl">Steuerung</span>
            <div class="chip-row" id="vmModeChips"></div>
          </div>
          <div class="vm-routing-row">
            <span class="vm-lbl">Bus-Ziel</span>
            <div class="chip-row" id="vmBusChips"></div>
          </div>
        </div>
        <div id="vmMixerWrap" style="display:none">
          <div id="vmBusList"></div>
          <div id="vmStripList"></div>
        </div>
        <div class="chip-row" id="audioDeviceChips" style="margin-bottom:10px">
          <span class="muted">Lade Audio-Geräte…</span>
        </div>
        <div id="audioSessionList"></div>
      </div>

      <div class="card" id="remotePowerCard">
        <div class="card-head">
          <h2 class="card-title">🌙 PC Power &amp; Sleep-Timer</h2>
          <span class="badge" id="sleepTimerBadge">Aus</span>
        </div>
        <div class="chip-row" style="margin-bottom:10px">
          <button class="chip" data-sleep-min="15">⏱️ 15 Min</button>
          <button class="chip" data-sleep-min="30">⏱️ 30 Min</button>
          <button class="chip" data-sleep-min="60">⏱️ 60 Min</button>
          <button class="chip" data-sleep-min="120">⏱️ 2 Std</button>
          <button class="chip danger" data-sleep-min="0">✕ Timer aus</button>
        </div>
        <div class="btn-row" style="margin-top:0">
          <button class="btn subtle sm" data-power-confirm="sleep">💤 Standby</button>
          <button class="btn subtle sm" data-power-confirm="restart">🔄 Neustart</button>
          <button class="btn danger sm" data-power-confirm="shutdown">⏻ Aus</button>
        </div>
      </div>
    </section>

    <!-- TAB 2: DEDICATED APRIL KI ASSISTANT (PERMANENT HISTORY + MEMORY DRAWER + SCREEN VISION + VOICE) -->
    <section class="tab-panel" id="tab-april">
      <div class="card april-card" id="aiMobileCard">
        <div class="april-hero">
          <div class="april-id">
            <div class="april-orb">✨</div>
            <div style="min-width:0">
              <div style="font-size:15.5px;font-weight:800;letter-spacing:-.01em">April KI</div>
              <div class="muted" style="font-size:11px">Synchronisiert · Vergisst nichts</div>
            </div>
          </div>
          <div class="april-actions">
            <button class="april-mem-pill" id="btnAprilMemToggle" type="button">🧠 0 Erinnerungen</button>
            <button class="chip active" id="btnAiScreenVision" type="button" style="padding:5px 10px;font-size:11.5px">👁️ Screen</button>
            <button class="btn subtle sm" id="btnAprilRefresh" type="button" style="flex:0;min-height:30px;padding:4px 9px" title="Verlauf &amp; Erinnerungen synchronisieren">↻</button>
          </div>
        </div>

        <div class="april-mem-drawer" id="aprilMemDrawer">
          <div style="display:flex;align-items:center;justify-content:space-between;gap:8px">
            <span style="font-size:12.5px;font-weight:800;color:#e9d5ff">🧠 Aprils Langzeit-Gedächtnis</span>
            <span class="badge purple" id="aprilMemCountBadge">0</span>
          </div>
          <div style="display:flex;gap:7px">
            <input type="text" id="aprilMemInput" placeholder="Neuen Fakt merken (z. B. Lieblingsspiel, Name…)" maxlength="300" style="padding:8px 10px;font-size:13px">
            <button class="btn primary sm" id="btnAprilMemAdd" type="button" style="flex:0 0 auto;min-width:86px">+ Merken</button>
          </div>
          <div class="april-mem-list" id="aprilMemList">
            <div class="muted" style="text-align:center;padding:8px 0">Noch keine Erinnerungen gespeichert.</div>
          </div>
        </div>

        <div class="april-chips" id="aprilSmartChips">
          <button class="april-chip" type="button" data-april-screen="1" data-april-chip="Schau dir meinen aktuellen PC-Bildschirm an und sag mir kurz, was du siehst.">👁️ Bildschirm</button>
          <button class="april-chip" type="button" data-april-chip="Stelle einen Timer auf 5 Minuten.">⏱️ Timer 5m</button>
          <button class="april-chip" type="button" data-april-chip="Gib mir einen schnellen Überblick über meinen aktuellen PC-Status (CPU, GPU, RAM).">📊 PC-Status</button>
          <button class="april-chip" type="button" data-april-chip="Was läuft gerade für Musik auf meinem PC?">🎵 Was läuft?</button>
          <button class="april-chip" type="button" data-april-chip="Erstelle bitte einen Highlight-Clip von den letzten Sekunden.">🎬 Clip</button>
          <button class="april-chip" type="button" data-april-chip="Räum meinen Desktop auf und sortiere meine Dateien sinnvoll in Kategorien.">🧹 Clean</button>
        </div>

        <div class="ai-log" id="aiLog">
          <div class="ai-msg bot">
            <div class="ai-msg-meta">✨ April</div>
            <div>Lade deinen synchronisierten Gesprächsverlauf…</div>
          </div>
        </div>

        <div class="april-composer">
          <button class="voice-btn" id="btnAiVoice" type="button" title="Spracheingabe (Deutsch)" aria-label="Spracheingabe">🎙️</button>
          <input type="text" id="aiPromptInput" placeholder="Frag April oder gib einen PC-Befehl…" autocomplete="off">
          <button class="april-send-btn" id="btnAiSend" type="button" aria-label="Senden">➤</button>
        </div>
      </div>
    </section>

    <!-- TAB 2: MULTI-MONITOR REMOTE DESKTOP, TOUCHPAD, MONECT MACRO PADS & KEYBOARD -->
    <section class="tab-panel" id="tab-mouse">
      <div class="card" id="mouseCard">
        <div class="card-head" style="flex-wrap:wrap">
          <h2 class="card-title">🖥️ Live Remote Desktop</h2>
          <div style="display:flex;gap:5px;flex-wrap:wrap">
            <button class="btn subtle sm" id="btnScreenLive" style="flex:0">▶ Live Stream</button>
            <button class="btn subtle sm" id="btnScreenSnap" style="flex:0">📷 Foto</button>
            <button class="chip" id="btnScreenQuality" type="button" style="padding:5px 9px;font-size:11.5px">SD</button>
            <button class="btn primary sm" id="btnScreenFullscreen" style="flex:0">⛶ Vollbild</button>
          </div>
        </div>
        <div class="chip-row" id="monitorChips" style="margin-bottom:9px"></div>
        <div class="screen-preview-box" id="screenPreviewWrap" style="display:none;cursor:crosshair;touch-action:none">
          <img id="screenPreviewImg" alt="PC Bildschirmvorschau" style="cursor:crosshair;pointer-events:none">
          <div id="screenModeBadge" style="position:absolute;right:8px;top:8px;padding:3px 8px;border-radius:999px;background:rgba(2,6,23,.78);border:1px solid rgba(56,189,248,.4);font-size:10.5px;font-weight:700;color:#bae6fd;pointer-events:none">Foto</div>
          <div id="screenTapHint" style="position:absolute;left:8px;bottom:8px;padding:3px 8px;border-radius:999px;background:rgba(2,6,23,.78);border:1px solid rgba(56,189,248,.4);font-size:10.5px;color:#bae6fd;pointer-events:none">👆 Tippen=Links · 2×=Doppel · Halten=Rechts</div>
          <div id="screenTapDot" style="position:absolute;width:22px;height:22px;border-radius:50%;border:2px solid #38bdf8;background:rgba(56,189,248,.35);transform:translate(-50%,-50%) scale(.4);opacity:0;pointer-events:none;transition:transform .24s ease,opacity .24s ease"></div>
        </div>
        <div class="touchpad" id="touchpad">
          <div style="font-size:26px;opacity:.55;pointer-events:none">🖱️</div>
          <div class="tp-hint">1 Finger: Bewegen / Tippen = Linksklick<br>2 Finger: Tippen = Rechtsklick · Ziehen = Scrollen</div>
        </div>
        <div class="btn-row">
          <button class="btn subtle sm" data-click="left">Links</button>
          <button class="btn subtle sm" data-click="double">Doppel</button>
          <button class="btn subtle sm" data-click="right">Rechts</button>
          <button class="btn subtle sm" data-scroll="360">▲</button>
          <button class="btn subtle sm" data-scroll="-360">▼</button>
        </div>
        <div class="vol-row" style="margin-top:10px">
          <span class="muted" style="font-size:11.5px;white-space:nowrap">Tempo</span>
          <input type="range" id="tpSens" min="8" max="32" value="17">
          <span class="vol-val" id="tpSensVal">1.7×</span>
        </div>
      </div>

      <div class="card" id="macroPadCard">
        <div class="card-head">
          <h2 class="card-title">🎮 Monect Macro-Pad</h2>
          <span class="badge" id="macroModeBadge">Medien</span>
        </div>
        <div class="seg-tabs" id="macroSegTabs">
          <button class="seg-tab active" data-macro-tab="media" type="button">🎬<br>Medien</button>
          <button class="seg-tab" data-macro-tab="pres" type="button">📊<br>Präsi</button>
          <button class="seg-tab" data-macro-tab="browser" type="button">🌐<br>Browser</button>
          <button class="seg-tab" data-macro-tab="numpad" type="button">🔢<br>Numpad</button>
          <button class="seg-tab" data-macro-tab="desktops" type="button">🖥️<br>Desktops</button>
        </div>

        <!-- Macro 1: Medien -->
        <div class="macro-pane active" id="macro-media">
          <div class="key-grid-3">
            <button class="key-btn" data-media="prev">⏮ Zurück</button>
            <button class="key-btn" data-media="play-pause" style="background:rgba(56,189,248,.22);border-color:rgba(56,189,248,.45);color:#e0f2fe">⏯ Play/Pause</button>
            <button class="key-btn" data-media="next">⏭ Weiter</button>
            <button class="key-btn" data-key="left">⏪ -10s</button>
            <button class="key-btn" data-key="volmute">🔇 Stumm</button>
            <button class="key-btn" data-key="right">+10s ⏩</button>
            <button class="key-btn" data-key="voldown">🔉 Vol −</button>
            <button class="key-btn" data-key="f">⛶ Vollbild (F)</button>
            <button class="key-btn" data-key="volup">🔊 Vol +</button>
          </div>
          <div class="btn-row" style="margin-top:0">
            <button class="btn subtle sm" data-key="c">💬 Untertitel (C)</button>
            <button class="btn subtle sm" data-key="space">␣ Pause (Space)</button>
          </div>
        </div>

        <!-- Macro 2: Präsentation -->
        <div class="macro-pane" id="macro-pres">
          <div class="key-grid-5">
            <button class="key-btn" data-key="f5" style="color:#bae6fd">▶ F5</button>
            <button class="key-btn" data-key="shift+f5">Ab Folie</button>
            <button class="key-btn" data-key="b">⬛ B</button>
            <button class="key-btn" data-key="w">⬜ W</button>
            <button class="key-btn" data-key="esc" style="color:#fecaca">Esc</button>
          </div>
          <div class="pres-big-grid">
            <button class="pres-big-btn" data-key="left">◀ Zurück</button>
            <button class="pres-big-btn" data-key="right">Weiter ▶</button>
          </div>
          <div class="pres-timer-row">
            <div>
              <div class="muted" style="font-size:10.5px">Präsi-Timer</div>
              <div class="pres-timer-val" id="presTimerVal">00:00</div>
            </div>
            <div style="display:flex;gap:6px">
              <button class="chip active" id="btnPresTimerToggle" type="button">▶ Start</button>
              <button class="chip" id="btnPresTimerReset" type="button">↺ Reset</button>
            </div>
          </div>
          <div class="toggle-row" id="presVolKeyRow" style="margin-bottom:0">
            <div>
              <div style="font-size:12.5px;font-weight:700">🔊 Lautstärketasten = Folien</div>
              <div class="muted" style="font-size:11px">Lauter → Weiter · Leiser → Zurück</div>
            </div>
            <button class="chip" id="btnPresVolKeys" type="button">Aus</button>
          </div>
        </div>

        <!-- Macro 3: Browser -->
        <div class="macro-pane" id="macro-browser">
          <div style="display:flex;gap:7px">
            <input type="text" id="browserUrlInput" placeholder="https://youtube.com oder URL eingeben…" autocomplete="off" inputmode="url">
            <button class="btn primary sm" id="btnOpenBrowserUrl" style="flex:0 0 auto;min-width:78px">Öffnen</button>
          </div>
          <div class="key-grid">
            <button class="key-btn" data-key="browserback">◀ Zurück</button>
            <button class="key-btn" data-key="browserforward">Vor ▶</button>
            <button class="key-btn" data-key="ctrl+r">↻ Reload</button>
            <button class="key-btn" data-key="ctrl+f">🔍 Suche</button>
            <button class="key-btn" data-key="ctrl+t">➕ Tab</button>
            <button class="key-btn" data-key="ctrl+w" style="color:#fecaca">✕ Tab zu</button>
            <button class="key-btn" data-key="ctrl+shift+t">↩ Öffnen</button>
            <button class="key-btn" data-key="f11">⛶ F11</button>
            <button class="key-btn" data-key="ctrl+shift+tab">⇤ Tab −</button>
            <button class="key-btn" data-key="ctrl+tab">Tab + ⇥</button>
            <button class="key-btn" data-key="ctrl+minus">➖ Zoom</button>
            <button class="key-btn" data-key="ctrl+plus">➕ Zoom</button>
          </div>
          <div class="btn-row" style="margin-top:0">
            <button class="btn subtle sm" data-key="ctrl+0">Zoom 100%</button>
            <button class="btn subtle sm" data-key="ctrl+l">Adressleiste</button>
          </div>
        </div>

        <!-- Macro 4: Numpad -->
        <div class="macro-pane" id="macro-numpad">
          <div class="numpad-grid">
            <button class="num-btn op" data-key="numlock">Num</button>
            <button class="num-btn op" data-key="numdiv">/</button>
            <button class="num-btn op" data-key="nummul">*</button>
            <button class="num-btn op" data-key="backspace">⌫</button>
            <button class="num-btn" data-key="num7">7</button>
            <button class="num-btn" data-key="num8">8</button>
            <button class="num-btn" data-key="num9">9</button>
            <button class="num-btn op" data-key="numsub">−</button>
            <button class="num-btn" data-key="num4">4</button>
            <button class="num-btn" data-key="num5">5</button>
            <button class="num-btn" data-key="num6">6</button>
            <button class="num-btn op" data-key="numadd">+</button>
            <button class="num-btn" data-key="num1">1</button>
            <button class="num-btn" data-key="num2">2</button>
            <button class="num-btn" data-key="num3">3</button>
            <button class="num-btn op" data-key="del" style="color:#fecaca">Del</button>
            <button class="num-btn span2" data-key="num0">0</button>
            <button class="num-btn" data-key="numdec">.</button>
            <button class="num-btn accent" data-key="enter">↵</button>
          </div>
          <div class="macro-sec-lbl">Pfeile &amp; Navigation</div>
          <div class="key-grid">
            <button class="key-btn" data-key="home">Home</button>
            <button class="key-btn" data-key="up">▲</button>
            <button class="key-btn" data-key="pgup">PgUp</button>
            <button class="key-btn" data-key="end">End</button>
            <button class="key-btn" data-key="left">◀</button>
            <button class="key-btn" data-key="down">▼</button>
            <button class="key-btn" data-key="right">▶</button>
            <button class="key-btn" data-key="pgdn">PgDn</button>
          </div>
        </div>

        <!-- Macro 5: Virtuelle Desktops, Snap & System -->
        <div class="macro-pane" id="macro-desktops">
          <div class="macro-sec-lbl">Virtuelle Desktops</div>
          <div class="key-grid-5">
            <button class="key-btn" data-key="win+tab">Übers.</button>
            <button class="key-btn" data-key="ctrl+win+left">◀ Desk</button>
            <button class="key-btn" data-key="ctrl+win+right">Desk ▶</button>
            <button class="key-btn" data-key="ctrl+win+d">➕ Neu</button>
            <button class="key-btn" data-key="ctrl+win+f4" style="color:#fecaca">✕ Zu</button>
          </div>
          <div class="macro-sec-lbl">Fenster-Snap</div>
          <div class="key-grid-5">
            <button class="key-btn" data-key="win+left">◧ Links</button>
            <button class="key-btn" data-key="win+right">◨ Rechts</button>
            <button class="key-btn" data-key="win+up">⬆ Max</button>
            <button class="key-btn" data-key="win+down">⬇ Min</button>
            <button class="key-btn" data-key="win+d">Desktop</button>
          </div>
          <div class="macro-sec-lbl">Windows System</div>
          <div class="key-grid-5">
            <button class="key-btn" data-key="ctrl+shift+esc">Tasks</button>
            <button class="key-btn" data-key="win+shift+s">Snip</button>
            <button class="key-btn" data-key="win+v">Clip</button>
            <button class="key-btn" data-key="win+e">Explorer</button>
            <button class="key-btn" data-key="win+p">Display</button>
          </div>
        </div>
      </div>

      <div class="card" id="keyboardCard">
        <div class="card-head">
          <h2 class="card-title">⌨️ Funk-Tastatur &amp; Hotkeys</h2>
        </div>
        <div style="display:flex;gap:8px">
          <input type="text" id="kbTextInput" placeholder="Text direkt am PC tippen…" autocomplete="off">
          <button class="btn primary" id="btnKbSend" style="flex:0 0 auto;min-width:86px">Tippen</button>
        </div>
        <div class="key-grid">
          <button class="key-btn" data-key="enter">↵ Enter</button>
          <button class="key-btn" data-key="backspace">⌫ Back</button>
          <button class="key-btn" data-key="space">␣ Space</button>
          <button class="key-btn" data-key="esc">Esc</button>
          <button class="key-btn" data-key="alt+tab">Alt+Tab</button>
          <button class="key-btn" data-key="win+d">Win+D</button>
          <button class="key-btn" data-key="f11">F11 Voll</button>
          <button class="key-btn" data-key="alt+f4" style="color:#fecaca">Alt+F4</button>
          <button class="key-btn" data-key="ctrl+c">Strg+C</button>
          <button class="key-btn" data-key="ctrl+v">Strg+V</button>
          <button class="key-btn" data-key="ctrl+z">Strg+Z</button>
          <button class="key-btn" data-key="tab">Tab ⇥</button>
        </div>
      </div>
    </section>

    <!-- TAB 3: PC APP LAUNCHER, WINDOW MANAGER & REMOTE TASK-MANAGER -->
    <section class="tab-panel" id="tab-apps">
      <div class="card" id="appsPinnedCard">
        <div class="card-head">
          <h2 class="card-title">🚀 PC-Apps starten</h2>
          <button class="btn subtle sm" id="btnRefreshApps" style="flex:0">Aktualisieren</button>
        </div>
        <div class="app-grid" id="pinnedAppsGrid">
          <div class="muted" style="grid-column:1/-1;text-align:center;padding:12px 0">Lade angeheftete Apps…</div>
        </div>
      </div>

      <div class="card" id="appsWindowsCard">
        <div class="card-head">
          <h2 class="card-title">🪟 Geöffnete PC-Fenster</h2>
          <span class="badge" id="winCountBadge">0</span>
        </div>
        <div class="file-list" id="runningWinList">
          <div class="muted" style="text-align:center;padding:12px 0">Noch keine Fenster geladen.</div>
        </div>
      </div>

      <div class="card" id="taskManagerCard">
        <div class="card-head" style="flex-wrap:wrap">
          <h2 class="card-title">⚙️ Remote PC Task-Manager</h2>
          <div style="display:flex;gap:5px;align-items:center">
            <span class="badge" id="taskCountBadge">0</span>
            <button class="chip" id="btnTaskAutoRefresh" type="button" style="padding:4px 8px;font-size:11px">🔄 Auto</button>
            <button class="btn subtle sm" id="btnRefreshTasks" style="flex:0">Neu</button>
          </div>
        </div>
        <input type="text" id="taskSearchInput" placeholder="Prozess suchen (z. B. chrome, discord, code)…" autocomplete="off" style="margin-bottom:8px">
        <div class="chip-row" id="taskSortChips" style="margin-bottom:10px">
          <button class="chip active" data-task-sort="cpu" type="button">CPU %</button>
          <button class="chip" data-task-sort="ram" type="button">RAM</button>
          <button class="chip" data-task-sort="name" type="button">Name</button>
        </div>
        <div class="file-list" id="taskList">
          <div class="muted" style="text-align:center;padding:12px 0">Lade Prozesse…</div>
        </div>
      </div>
    </section>

    <!-- TAB 4: REMOTE PC FILE EXPLORER, CLIPBOARD & FILE DROP -->
    <section class="tab-panel" id="tab-files">
      <div class="card" id="fsExplorerCard">
        <div class="card-head">
          <h2 class="card-title">📁 Remote PC Datei-Explorer</h2>
          <div style="display:flex;gap:6px;align-items:center">
            <span class="badge" id="fsCountBadge">0</span>
            <button class="btn subtle sm" id="btnFsRefresh" style="flex:0">Neu</button>
          </div>
        </div>
        <div class="chip-row" id="fsQuickChips" style="margin-bottom:6px"></div>
        <div class="chip-row" id="fsDriveChips" style="margin-bottom:4px"></div>
        <div class="fs-toolbar">
          <button class="btn subtle sm" id="btnFsUp" style="flex:0 0 auto" disabled>⬆ Hoch</button>
          <div class="fs-crumbs" id="fsBreadcrumb"><span class="muted">Lade Ordner…</span></div>
        </div>
        <div style="display:flex;gap:7px;margin-bottom:8px">
          <input type="text" id="fsFilterInput" placeholder="In diesem Ordner filtern…" autocomplete="off" style="flex:1">
        </div>
        <div class="chip-row" id="fsSortChips" style="margin-bottom:10px">
          <button class="chip active" data-fs-sort="name" type="button">Name</button>
          <button class="chip" data-fs-sort="mtime" type="button">Datum</button>
          <button class="chip" data-fs-sort="size" type="button">Größe</button>
        </div>
        <div class="file-list" id="fsEntryList">
          <div class="muted" style="text-align:center;padding:12px 0">Wähle einen Schnellordner oder ein Laufwerk…</div>
        </div>
      </div>

      <div class="card" id="clipboardCard">
        <div class="card-head">
          <h2 class="card-title">📋 PC-Zwischenablage</h2>
          <span class="badge" id="clipUpdated">Live</span>
        </div>
        <div class="clip-box empty" id="pcClipBox">Noch kein Inhalt vom PC empfangen…</div>
        <div class="btn-row">
          <button class="btn primary sm" id="btnCopyPcClip">1-Tap Kopieren</button>
          <button class="btn subtle sm" id="btnRefreshClip" style="flex:0 0 auto">Neu</button>
        </div>
        <textarea id="phoneClipInput" rows="2" placeholder="Text oder Link an PC-Zwischenablage senden…" style="margin-top:10px"></textarea>
        <div class="btn-row">
          <button class="btn subtle sm" id="btnPastePhone">Einfügen</button>
          <button class="btn primary sm" id="btnSendClip">An PC senden</button>
        </div>
      </div>

      <div class="card" id="fileDropCard">
        <div class="card-head">
          <h2 class="card-title">📤 Datei- &amp; Foto-Drop</h2>
          <span class="badge">bis 50 MB</span>
        </div>
        <div class="drop-zone" id="dropZone">
          <div style="font-size:14px;font-weight:700;margin-bottom:4px">Fotos &amp; Dateien kabellos an PC</div>
          <div class="muted" style="margin-bottom:12px">Tipp: In Android-App auch direkt über „Teilen → DeskPulse“!</div>
          <div class="btn-row" style="margin-top:0">
            <button class="btn primary sm" id="btnPickFiles">Dateien wählen</button>
            <button class="btn subtle sm" id="btnTakePhoto">Foto aufnehmen</button>
          </div>
          <input type="file" id="inputFiles" multiple hidden>
          <input type="file" id="inputCamera" accept="image/*" capture="environment" hidden>
        </div>
        <div class="progress-wrap" id="uploadProgressWrap">
          <div style="display:flex;justify-content:space-between;font-size:12px">
            <span id="uploadProgressLabel">Sende…</span>
            <span id="uploadProgressPct">0%</span>
          </div>
          <div class="progress-bar"><div class="progress-fill" id="uploadProgressFill"></div></div>
        </div>
        <div class="file-list" id="uploadedList" style="margin-top:10px"></div>
      </div>

      <div class="card" id="pcFilesCard">
        <div class="card-head">
          <h2 class="card-title">📥 Vom PC geteilt</h2>
          <button class="btn subtle sm" id="btnRefreshFiles" style="flex:0">Neu</button>
        </div>
        <div class="file-list" id="pcFilesList">
          <div class="muted" style="text-align:center;padding:10px 0">Keine Dateien vom PC freigegeben.</div>
        </div>
      </div>
    </section>

    <!-- TAB 6: NOTIFY & NATIVE APP SETTINGS -->
    <section class="tab-panel" id="tab-more">
      <div class="card" id="notifyCard">
        <div class="card-head">
          <h2 class="card-title">💬 Nachricht an PC-Desktop</h2>
        </div>
        <input type="text" id="notifyTitle" maxlength="80" placeholder="Titel (optional)" style="margin-bottom:8px">
        <textarea id="notifyMessage" rows="2" placeholder="Nachricht auf dem PC-Monitor anzeigen…"></textarea>
        <div class="btn-row">
          <button class="btn primary sm" id="btnSendNotify">Nachricht senden</button>
        </div>
      </div>

      <div class="card">
        <div class="card-head">
          <h2 class="card-title">📱 Gerät &amp; App-Optionen</h2>
          <span class="badge" id="audioReadyBadge">Audio bereit</span>
        </div>
        <div id="nativeOptsWrap" style="display:none">
          <div id="androidUpdateBanner" class="toggle-row" style="display:none;border-color:rgba(74,222,128,.5);background:rgba(74,222,128,.12)">
            <div><div style="font-size:13px;font-weight:700;color:#bbf7d0" id="androidUpdateTitle">⬆️ App-Update verfügbar</div><div class="muted" style="font-size:11px">Direkt in der App installieren – ohne Browser</div></div>
            <button class="chip active" id="btnAndroidInstallUpdate" type="button">Updaten</button>
          </div>
          <div class="toggle-row">
            <div><div style="font-size:13px;font-weight:700">🔄 Android-App Update</div><div class="muted" style="font-size:11px" id="androidVerInfo">Version 3.5.0 · UI lädt immer live vom PC</div></div>
            <button class="chip" id="btnCheckAndroidUpdate" type="button">Prüfen</button>
          </div>
          <div class="toggle-row">
            <div><div style="font-size:13px;font-weight:700">⚡ Auto-Update (APK)</div><div class="muted" style="font-size:11px">Lädt neue App-Versionen automatisch</div></div>
            <button class="chip active" id="btnToggleAutoUpdate" type="button">Aktiv</button>
          </div>
          <div class="perm-hint" id="androidInstallPermHint">⚠️ Berechtigung fehlt: Bitte „Aus dieser Quelle zulassen“ aktivieren, damit Auto-Updates installiert werden können.</div>
          <div class="toggle-row">
            <div><div style="font-size:13px;font-weight:700">🔊 Lautstärketasten → PC</div><div class="muted" style="font-size:11px">Handy-Tasten regeln PC-Master-Volume</div></div>
            <button class="chip" id="btnToggleVolRocker" type="button">Aus</button>
          </div>
          <div class="toggle-row">
            <div><div style="font-size:13px;font-weight:700">💡 Bildschirm aktiv halten</div><div class="muted" style="font-size:11px">Ideal als permanentes Stream-Deck</div></div>
            <button class="chip" id="btnToggleKeepAwake" type="button">Aus</button>
          </div>
        </div>
        <div class="stat-grid">
          <div class="stat-box"><div class="stat-label">Handy-Akku</div><div class="stat-value" id="batteryValue">–</div></div>
          <div class="stat-box"><div class="stat-label">Ladestatus</div><div class="stat-value" id="chargingValue">–</div></div>
        </div>
        <input type="text" id="deviceNameInput" maxlength="40" placeholder="Gerätename (sichtbar am PC)">
        <div class="btn-row">
          <button class="btn primary sm" id="btnSaveStatus">Speichern</button>
          <button class="btn subtle sm" id="btnTestRing">🔔 Test-Ping</button>
        </div>
      </div>

      <div class="card pulse-promo-card" id="pulsePromoCard" data-fold-id="pulse-promo" style="display:none;">
        <div class="card-head">
          <h2 class="card-title">⚡ Pulse Suite · StreamPulse entdecken</h2>
          <span class="badge purple">Companion</span>
        </div>
        <p class="muted" style="margin:0;font-size:12px;line-height:1.48">Erweitere DeskPulse Mobile um Live-Hype-Meter, OBS-Szenensteuerung, Soundboard, Twitch-Chat-Promo &amp; Echtzeit-Stream-Alerts.</p>
        <a class="pulse-promo-link" href="https://github.com/bengessert-ui/streampulse-studio/releases/latest" target="_blank" rel="noopener noreferrer">⬇️ StreamPulse Studio öffnen</a>
      </div>
    </section>
  </main>

  <nav class="bottom-nav">
    <button class="nav-btn active" data-tab="deck">
      <svg width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/></svg>
      <span>Deck</span>
    </button>
    <button class="nav-btn april-nav" data-tab="april">
      <svg width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M12 3l2.2 6.2L20.5 11l-6.3 1.8L12 19l-2.2-6.2L3.5 11l6.3-1.8L12 3z"/><path d="M19 3l.8 2.2L22 6l-2.2.8L19 9l-.8-2.2L16 6l2.2-.8L19 3z"/></svg>
      <span>✨ April</span>
    </button>
    <button class="nav-btn" data-tab="mouse">
      <svg width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="2" y="3" width="20" height="14" rx="2"/><line x1="8" y1="21" x2="16" y2="21"/><line x1="12" y1="17" x2="12" y2="21"/></svg>
      <span>Remote</span>
    </button>
    <button class="nav-btn" data-tab="apps">
      <svg width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"/></svg>
      <span>Apps</span>
    </button>
    <button class="nav-btn" data-tab="files">
      <svg width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" y1="3" x2="12" y2="15"/></svg>
      <span>Dateien</span>
    </button>
    <button class="nav-btn" data-tab="more">
      <svg width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.6.85 1 1.51 1H21a2 2 0 1 1 0 4h-.09c-.66 0-1.25.4-1.51 1z"/></svg>
      <span>Mehr</span>
    </button>
  </nav>

  <div class="toast" id="toast"></div>

  <!-- ANYDESK FULLSCREEN LANDSCAPE REMOTE DESKTOP OVERLAY -->
  <div class="rd-overlay" id="rdOverlay">
    <div class="rd-stage" id="rdStage">
      <img class="rd-img" id="rdImg" alt="Live PC Remote Desktop">
    </div>
    <div class="rd-tap-dot" id="rdTapDot"></div>
    <div class="rd-hud-wrap">
      <button class="rd-hud-toggle" id="rdHudToggle" type="button">☰ Remote HUD</button>
      <div class="rd-hud-bar" id="rdHudBar">
        <button class="rd-hbtn" id="rdMonBtn" type="button">🖥️ M1</button>
        <button class="rd-hbtn active" id="rdModeBtn" type="button">✋ Drag</button>
        <button class="rd-hbtn" id="rdZoomResetBtn" type="button">1×</button>
        <button class="rd-hbtn" id="rdQualBtn" type="button">SD</button>
        <button class="rd-hbtn" id="rdKbToggleBtn" type="button">⌨️</button>
        <button class="rd-hbtn" data-rd-key="esc" type="button">Esc</button>
        <button class="rd-hbtn" data-rd-key="win" type="button">Win</button>
        <button class="rd-hbtn" data-rd-key="alt+tab" type="button">Alt+Tab</button>
        <button class="rd-hbtn" data-rd-key="ctrl+c" type="button">Strg+C</button>
        <button class="rd-hbtn" data-rd-key="ctrl+v" type="button">Strg+V</button>
        <button class="rd-hbtn" data-rd-key="enter" type="button">Enter</button>
        <button class="rd-hbtn" data-rd-key="backspace" type="button">⌫</button>
        <button class="rd-hbtn" data-rd-key="ctrl+shift+esc" type="button">Task-Mgr</button>
        <button class="rd-hbtn danger" data-rd-key="alt+f4" type="button">Alt+F4</button>
        <button class="rd-hbtn danger" id="rdCloseBtn" type="button">✕ Beenden</button>
      </div>
      <div class="rd-kb-bar" id="rdKbBar">
        <input type="text" id="rdKbInput" placeholder="Text an Remote-PC senden…" autocomplete="off">
        <button class="rd-hbtn active" id="rdKbSendBtn" type="button">Tippen</button>
        <button class="rd-hbtn" id="rdKbEnterBtn" type="button">↵</button>
        <button class="rd-hbtn" id="rdKbCloseBtn" type="button">✕</button>
      </div>
    </div>
  </div>

  <!-- IMAGE LIGHTBOX FOR REMOTE PC FILE EXPLORER -->
  <div class="img-lightbox" id="imgLightbox">
    <div class="img-lb-top">
      <div class="img-lb-name" id="imgLbName">Vorschau</div>
      <button class="btn-mini" id="imgLbDownload" type="button">⬇ Laden</button>
      <button class="btn-mini danger" id="imgLbClose" type="button">✕</button>
    </div>
    <img class="img-lb-img" id="imgLbImg" alt="Bildvorschau">
  </div>

  <div class="ring-overlay" id="ringOverlay">
    <div class="ring-card">
      <div class="ring-icon">
        <svg width="34" height="34" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2"><path d="M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.73 21a2 2 0 0 1-3.46 0"/></svg>
      </div>
      <h2 style="margin:0 0 8px;font-size:20px">Handy wird angeklingelt!</h2>
      <p id="ringMessage" style="margin:0 0 20px;color:#cbd5e1;font-size:13.5px">DeskPulse Studio ruft dein Gerät an.</p>
      <button class="btn primary" id="btnStopRing" style="width:100%">Stumm schalten</button>
    </div>
  </div>

<script>
(() => {
  const BOOT = __DP_BOOT_JSON__;
  let TOKEN = BOOT.token;
  try { if (TOKEN) localStorage.setItem('dp_sync_token', TOKEN); } catch {}
  let autoPairInFlight = null;
  async function tryLanAutoPair() {
    if (autoPairInFlight) return autoPairInFlight;
    autoPairInFlight = (async () => {
      try {
        const r = await fetch('/api/lan-autopair', { cache: 'no-store' });
        if (!r.ok) return false;
        const d = await r.json();
        if (d && d.ok && d.token) {
          TOKEN = String(d.token);
          try { localStorage.setItem('dp_sync_token', TOKEN); } catch {}
          try {
            if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.onTokenRefreshed === 'function') {
              window.DeskPulseAndroid.onTokenRefreshed(TOKEN);
            }
          } catch {}
          return true;
        }
      } catch {}
      return false;
    })().finally(() => { autoPairInFlight = null; });
    return autoPairInFlight;
  }
  let features = Object.assign({ clipboardSync:true, fileDrop:true, remoteControl:true, notifications:true }, BOOT.features || {});
  let currentPcClipboard = '';
  let audioCtx = null;
  let ringInterval = null;
  let ringTimeout = null;
  let batteryObj = null;
  let activeTab = 'deck';
  let sleepEndsAt = null;
  let pendingPower = null;
  let pendingPowerTimer = null;

  const deviceId = (() => {
    let id = localStorage.getItem('dp_sync_device_id');
    if (!id) {
      id = 'dev_' + Math.random().toString(36).slice(2, 10) + Date.now().toString(36);
      localStorage.setItem('dp_sync_device_id', id);
    }
    return id;
  })();

  const defaultDeviceName = () => {
    const ua = navigator.userAgent || '';
    if (/iPhone/i.test(ua)) return 'iPhone';
    if (/iPad/i.test(ua)) return 'iPad';
    if (/Samsung|SM-/i.test(ua)) return 'Samsung Galaxy';
    if (/Pixel/i.test(ua)) return 'Google Pixel';
    if (/Android/i.test(ua)) return 'Android-Handy';
    return 'Smartphone';
  };

  const deviceNameInput = document.getElementById('deviceNameInput');
  deviceNameInput.value = localStorage.getItem('dp_sync_device_name') || defaultDeviceName();

  let toastTimer = null;
  function showToast(msg, isErr) {
    const el = document.getElementById('toast');
    el.textContent = msg;
    el.className = 'toast show' + (isErr ? ' err' : '');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.remove('show'), 2500);
  }

  function showPulseLiveToast(title, message) {
    const el = document.getElementById('toast');
    if (!el) return;
    const t = String(title || 'Pulse Suite').trim();
    const m = String(message || '').trim();
    el.textContent = m ? ('🔥 ' + t + ' — ' + m) : ('🔥 ' + t);
    el.className = 'toast show pulse-live';
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.remove('show', 'pulse-live'), 4500);
  }

  function vibrate(pattern) {
    try { if (navigator.vibrate) navigator.vibrate(pattern); } catch {}
    try {
      if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.vibrate === 'function') {
        const ms = Array.isArray(pattern) ? Number(pattern[0]) : Number(pattern);
        if (Number.isFinite(ms) && ms > 0) window.DeskPulseAndroid.vibrate(ms);
      }
    } catch {}
  }

  const isNativeAndroidApp = (() => {
    try { return Boolean(window.DeskPulseAndroid && typeof window.DeskPulseAndroid.isNativeApp === 'function' && window.DeskPulseAndroid.isNativeApp()); }
    catch { return false; }
  })();

  const apkBanner = document.getElementById('apkBanner');
  const openInAppLink = document.getElementById('openInAppLink');
  const btnDismissApkBanner = document.getElementById('btnDismissApkBanner');
  const btnSwitchPc = document.getElementById('btnSwitchPc');
  const nativeOptsWrap = document.getElementById('nativeOptsWrap');

  if (openInAppLink) openInAppLink.href = 'deskpulse://connect?url=' + encodeURIComponent(location.href);

  if (isNativeAndroidApp) {
    if (apkBanner) apkBanner.style.display = 'none';
    if (btnSwitchPc) {
      btnSwitchPc.style.display = 'inline-flex';
      btnSwitchPc.addEventListener('click', () => {
        try { window.DeskPulseAndroid.openServerSettings(); } catch {}
      });
    }
    if (nativeOptsWrap) {
      nativeOptsWrap.style.display = 'block';
      const btnVol = document.getElementById('btnToggleVolRocker');
      const btnAwake = document.getElementById('btnToggleKeepAwake');
      const syncNativeBtns = () => {
        try {
          const v = window.DeskPulseAndroid.getVolumeRockerPc && window.DeskPulseAndroid.getVolumeRockerPc();
          btnVol.textContent = v ? 'Aktiv' : 'Aus';
          btnVol.classList.toggle('active', !!v);
        } catch {}
        try {
          const a = window.DeskPulseAndroid.getKeepAwake && window.DeskPulseAndroid.getKeepAwake();
          btnAwake.textContent = a ? 'Aktiv' : 'Aus';
          btnAwake.classList.toggle('active', !!a);
        } catch {}
      };
      syncNativeBtns();
      btnVol.addEventListener('click', () => {
        try {
          const next = !window.DeskPulseAndroid.getVolumeRockerPc();
          window.DeskPulseAndroid.setVolumeRockerPc(next);
          syncNativeBtns();
          showToast(next ? 'Handy-Tasten regeln jetzt PC-Lautstärke' : 'Standard-Handylautstärke wiederhergestellt');
        } catch {}
      });
      btnAwake.addEventListener('click', () => {
        try {
          const next = !window.DeskPulseAndroid.getKeepAwake();
          window.DeskPulseAndroid.setKeepAwake(next);
          syncNativeBtns();
          showToast(next ? 'Bildschirm bleibt aktiv' : 'Normaler Bildschirm-Timeout');
        } catch {}
      });
      let pendingApkUrl = '/download/deskpulse-mobile.apk';
      const btnToggleAutoUpdate = document.getElementById('btnToggleAutoUpdate');
      const androidInstallPermHint = document.getElementById('androidInstallPermHint');
      const topUpdateBanner = document.getElementById('topAutoUpdateBanner');
      const topUpdateTitle = document.getElementById('topAutoUpdateTitle');
      const topUpdateSub = document.getElementById('topAutoUpdateSub');
      const btnTopAutoUpdate = document.getElementById('btnTopAutoUpdate');

      const isAutoUpdateEnabled = () => {
        try { return localStorage.getItem('dp_auto_update_apk') !== '0'; } catch { return true; }
      };
      const syncAutoUpdateUi = () => {
        const enabled = isAutoUpdateEnabled();
        if (btnToggleAutoUpdate) {
          btnToggleAutoUpdate.textContent = enabled ? 'Aktiv' : 'Aus';
          btnToggleAutoUpdate.classList.toggle('active', enabled);
        }
        if (androidInstallPermHint) {
          let canInstall = true;
          try {
            if (typeof window.DeskPulseAndroid.canInstallUpdates === 'function') {
              canInstall = Boolean(window.DeskPulseAndroid.canInstallUpdates());
            }
          } catch {}
          androidInstallPermHint.classList.toggle('show', !canInstall);
        }
      };
      syncAutoUpdateUi();
      if (btnToggleAutoUpdate) {
        btnToggleAutoUpdate.addEventListener('click', () => {
          const next = !isAutoUpdateEnabled();
          try { localStorage.setItem('dp_auto_update_apk', next ? '1' : '0'); } catch {}
          syncAutoUpdateUi();
          showToast(next ? 'Auto-Update aktiviert' : 'Auto-Update pausiert');
        });
      }

      const triggerApkInstall = () => {
        try {
          if (window.DeskPulseAndroid.installApkUpdate) window.DeskPulseAndroid.installApkUpdate(pendingApkUrl);
        } catch { showToast('Bitte APK manuell laden', true); }
      };

      async function checkAndroidAppUpdate(manual) {
        syncAutoUpdateUi();
        try {
          const v = await api('/api/app-version');
          const curCode = (window.DeskPulseAndroid.getVersionCode && window.DeskPulseAndroid.getVersionCode()) || 0;
          const curName = (window.DeskPulseAndroid.getAppVersion && window.DeskPulseAndroid.getAppVersion()) || '3.5.0';
          const infoEl = document.getElementById('androidVerInfo');
          const ban = document.getElementById('androidUpdateBanner');
          if (infoEl) infoEl.textContent = 'Installiert: v' + curName + ' · PC-Server: v' + (v.versionName || curName);
          if (v && Number(v.versionCode) > Number(curCode)) {
            pendingApkUrl = v.apkUrl || '/download/deskpulse-mobile.apk';
            document.getElementById('androidUpdateTitle').textContent = '⬆️ Update v' + v.versionName + ' verfügbar';
            if (ban) ban.style.display = 'flex';
            if (topUpdateTitle) topUpdateTitle.textContent = '⬆️ Update v' + v.versionName + ' verfügbar';
            if (topUpdateSub) topUpdateSub.textContent = 'Installiert: v' + curName + ' → Neu: v' + v.versionName;
            if (topUpdateBanner) topUpdateBanner.classList.add('show');

            const vCodeStr = String(v.versionCode);
            let alreadyAutoTried = false;
            try { alreadyAutoTried = localStorage.getItem('dp_auto_updated_code') === vCodeStr; } catch {}
            if (isAutoUpdateEnabled() && !alreadyAutoTried && !manual) {
              try { localStorage.setItem('dp_auto_updated_code', vCodeStr); } catch {}
              showToast('🔄 App-Update v' + v.versionName + ' wird automatisch geladen…');
              triggerApkInstall();
            } else if (manual) {
              showToast('Update v' + v.versionName + ' bereit zum Installieren!');
            }
          } else {
            if (ban) ban.style.display = 'none';
            if (topUpdateBanner) topUpdateBanner.classList.remove('show');
            if (manual) showToast('✓ Android-App ist aktuell (v' + curName + ')');
          }
        } catch {
          if (manual) showToast('Update-Prüfung fehlgeschlagen', true);
        }
      }
      window.__dpCheckAutoUpdate = () => checkAndroidAppUpdate(false);
      document.getElementById('btnCheckAndroidUpdate').addEventListener('click', () => checkAndroidAppUpdate(true));
      document.getElementById('btnAndroidInstallUpdate').addEventListener('click', triggerApkInstall);
      if (btnTopAutoUpdate) btnTopAutoUpdate.addEventListener('click', triggerApkInstall);
      setTimeout(() => checkAndroidAppUpdate(false), 1800);
    }
  } else {
    try { if (apkBanner && localStorage.getItem('dp_sync_apk_banner_dismissed') === '1') apkBanner.style.display = 'none'; } catch {}
    if (btnDismissApkBanner && apkBanner) {
      btnDismissApkBanner.addEventListener('click', () => {
        apkBanner.style.display = 'none';
        try { localStorage.setItem('dp_sync_apk_banner_dismissed', '1'); } catch {}
      });
    }
  }

  async function api(p, opts = {}, _retried = false) {
    const headers = Object.assign({ 'X-DP-Token': TOKEN }, opts.headers || {});
    const res = await fetch(p, Object.assign({}, opts, { headers }));
    if (res.status === 401 && !_retried) {
      const refreshed = await tryLanAutoPair();
      if (refreshed) return api(p, opts, true);
    }
    let data = null;
    try { data = await res.json(); } catch {}
    if (!res.ok) throw new Error((data && data.error) || ('HTTP ' + res.status));
    return data;
  }

  function ensureAudio() {
    try {
      const AC = window.AudioContext || window.webkitAudioContext;
      if (!AC) return null;
      if (!audioCtx) audioCtx = new AC();
      if (audioCtx.state === 'suspended') audioCtx.resume();
      const badge = document.getElementById('audioReadyBadge');
      if (badge) badge.textContent = 'Audio aktiv';
      return audioCtx;
    } catch { return null; }
  }
  window.addEventListener('pointerdown', ensureAudio, { once: true });

  document.querySelectorAll('.nav-btn').forEach(btn => {
    btn.addEventListener('click', () => {
      ensureAudio();
      activeTab = btn.dataset.tab;
      document.querySelectorAll('.nav-btn').forEach(b => b.classList.toggle('active', b === btn));
      document.querySelectorAll('.tab-panel').forEach(p => p.classList.toggle('active', p.id === 'tab-' + activeTab));
      if (activeTab === 'apps') { loadAppsAndWindows(); loadTasks(true); }
      if (activeTab === 'april') { loadAprilHistory(); loadAprilMemories(); }
      if (activeTab === 'deck') pollTelemetry();
      if (activeTab === 'mouse') loadMonitors();
      if (activeTab === 'files') { ensureFsLoaded(); refreshClipboard(); refreshPcFiles(); }
      if (activeTab !== 'mouse') {
        stopInlineScreenStream(true);
      }
    });
  });

  function applyFeatureFlags() {
    const toggleCard = (id, enabled) => {
      const el = document.getElementById(id);
      if (!el) return;
      el.style.opacity = enabled ? '1' : '0.45';
      el.style.pointerEvents = enabled ? 'auto' : 'none';
    };
    toggleCard('fsExplorerCard', features.fileDrop);
    toggleCard('clipboardCard', features.clipboardSync);
    toggleCard('fileDropCard', features.fileDrop);
    toggleCard('pcFilesCard', features.fileDrop);
    toggleCard('remoteMediaCard', features.remoteControl);
    toggleCard('remoteDeckCard', features.remoteControl);
    toggleCard('remoteMixerCard', features.remoteControl);
    toggleCard('remotePowerCard', features.remoteControl);
    toggleCard('mouseCard', features.remoteControl);
    toggleCard('macroPadCard', features.remoteControl);
    toggleCard('keyboardCard', features.remoteControl);
    toggleCard('taskManagerCard', features.remoteControl);
    toggleCard('notifyCard', features.notifications);
  }
  applyFeatureFlags();

  // ---- VOLUME + ANDROID HARDWARE ROCKER HOOK ----
  const volSlider = document.getElementById('volSlider');
  const volValue = document.getElementById('volValue');
  volSlider.value = BOOT.volume;
  volValue.textContent = BOOT.volume + '%';
  let volTimer = null;
  function sendVolume(val) {
    const v = Math.max(0, Math.min(100, Math.round(Number(val) || 0)));
    volSlider.value = v;
    volValue.textContent = v + '%';
    clearTimeout(volTimer);
    volTimer = setTimeout(async () => {
      try {
        await api('/api/volume', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ volume: v, deviceId, deviceName: deviceNameInput.value.trim() }),
        });
      } catch (e) { showToast(e.message, true); }
    }, 60);
  }
  volSlider.addEventListener('input', () => sendVolume(volSlider.value));
  window.__dpStepVolume = (delta) => {
    const cur = Number(volSlider.value) || 0;
    const next = Math.max(0, Math.min(100, cur + Number(delta || 0)));
    vibrate(12);
    sendVolume(next);
    showToast('PC-Lautstärke: ' + next + '%');
  };

  // ---- LIVE PC TELEMETRY & DECK STATE ----
  function updateSleepBadge() {
    const b = document.getElementById('sleepTimerBadge');
    if (!b) return;
    if (!sleepEndsAt || sleepEndsAt <= Date.now()) {
      sleepEndsAt = null;
      b.textContent = 'Aus';
      return;
    }
    const remSec = Math.max(0, Math.round((sleepEndsAt - Date.now()) / 1000));
    const m = Math.floor(remSec / 60);
    const s = String(remSec % 60).padStart(2, '0');
    b.textContent = 'Aus in ' + m + ':' + s;
  }

  async function pollTelemetry() {
    if (document.hidden) return;
    try {
      const d = await api('/api/telemetry');
      const t = d.telemetry || {};
      const cpu = typeof t.cpuPercent === 'number' ? Math.round(t.cpuPercent) : (typeof t.cpu === 'number' ? Math.round(t.cpu) : null);
      const gpu = typeof t.gpuPercent === 'number' ? Math.round(t.gpuPercent) : (typeof t.gpu === 'number' ? Math.round(t.gpu) : null);
      const gpuTemp = typeof t.gpuTemp === 'number' && t.gpuTemp > 0 ? Math.round(t.gpuTemp) : null;
      const ram = typeof t.memPercent === 'number' ? Math.round(t.memPercent) : (typeof t.ramPercent === 'number' ? Math.round(t.ramPercent) : null);
      const down = typeof t.netDownMbps === 'number' ? t.netDownMbps : (typeof t.downMbps === 'number' ? t.downMbps : 0);

      if (cpu !== null) document.getElementById('telCpu').textContent = cpu + '%';
      document.getElementById('telGpu').textContent = gpu !== null ? (gpu + '%') : '–';
      document.getElementById('telGpuTemp').textContent = gpuTemp !== null ? (gpuTemp + ' °C') : 'GPU';
      if (ram !== null) document.getElementById('telRam').textContent = ram + '%';
      if (t.memUsedGb && t.memTotalGb) document.getElementById('telRamSub').textContent = t.memUsedGb + '/' + t.memTotalGb + 'G';
      document.getElementById('telNet').textContent = Number(down || 0).toFixed(1);

      const m = d.media || {};
      if (m.title) {
        document.getElementById('npTitle').textContent = m.title;
        document.getElementById('npArtist').textContent = m.artist || m.app || 'Aktiv';
        document.getElementById('npBadge').textContent = m.status === 'Playing' ? '▶ Läuft' : '⏸ Pause';
      } else {
        document.getElementById('npTitle').textContent = 'Keine aktive Wiedergabe';
        document.getElementById('npArtist').textContent = 'Spotify, YouTube oder Browser-Audio';
        document.getElementById('npBadge').textContent = 'Bereit';
      }
      if (d.audio && typeof d.audio.volume === 'number' && !volTimer) {
        volSlider.value = d.audio.volume;
        volValue.textContent = d.audio.volume + '%';
      }
      if (d.audio && (d.audio.activeBackend || d.audio.backend)) {
        updateAudioBackendPills(d.audio.activeBackend || d.audio.backend, d.audio.voicemeeter || null, d.audio.audioVoicemeeterBus || d.audio.bus || '');
      }
      const st = d.states || {};
      const setOn = (id, on) => { const el = document.getElementById(id); if (el) el.classList.toggle('on', !!on); };
      const fencesVis = typeof st.fencesVisible === 'boolean' ? st.fencesVisible : (typeof st.fences === 'boolean' ? st.fences : true);
      const wpOn = typeof st.liveWallpaperEnabled === 'boolean' ? st.liveWallpaperEnabled : !!st.liveWallpaper;
      const vizOn = typeof st.audioVisualizerEnabled === 'boolean' ? st.audioVisualizerEnabled : !!st.audioReactive;
      setOn('dt-clean', !fencesVis);
      setOn('dt-gaming', !!st.gamingMode);
      setOn('dt-wallpaper', wpOn);
      setOn('dt-visualizer', vizOn);
      sleepEndsAt = st.sleepTimerEndsAt || st.targetMs || null;
      updateSleepBadge();
    } catch {}
  }

  // ---- MEDIA, STREAM-DECK, MIXER, POWER ----
  document.querySelectorAll('[data-media]').forEach(btn => {
    btn.addEventListener('click', async () => {
      vibrate(15);
      try {
        await api('/api/media', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ action: btn.dataset.media, deviceId, deviceName: deviceNameInput.value.trim() }),
        });
        setTimeout(pollTelemetry, 350);
      } catch (e) { showToast(e.message, true); }
    });
  });

  document.querySelectorAll('[data-dp-toggle]').forEach(btn => {
    btn.addEventListener('click', async () => {
      const key = btn.dataset.dpToggle;
      vibrate(20);
      try {
        await api('/api/deskpulse-toggle', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ key }),
        });
        showToast('Ausgeführt: ' + btn.textContent.trim());
        setTimeout(pollTelemetry, 350);
      } catch (e) { showToast(e.message, true); }
    });
  });

  document.querySelectorAll('[data-power]').forEach(btn => {
    btn.addEventListener('click', async () => {
      vibrate(25);
      try {
        await api('/api/power', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ action: btn.dataset.power }) });
        showToast('PC wird gesperrt');
      } catch (e) { showToast(e.message, true); }
    });
  });

  document.querySelectorAll('[data-power-confirm]').forEach(btn => {
    btn.addEventListener('click', async () => {
      const act = btn.dataset.powerConfirm;
      if (pendingPower !== act) {
        pendingPower = act;
        clearTimeout(pendingPowerTimer);
        pendingPowerTimer = setTimeout(() => { pendingPower = null; }, 4000);
        vibrate(25);
        return showToast('Nochmal tippen zum Bestätigen: ' + btn.textContent.trim(), true);
      }
      pendingPower = null;
      try {
        await api('/api/power', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ action: act }) });
        showToast('Befehl gesendet: ' + act);
      } catch (e) { showToast(e.message, true); }
    });
  });

  document.querySelectorAll('[data-sleep-min]').forEach(btn => {
    btn.addEventListener('click', async () => {
      const minutes = Number(btn.dataset.sleepMin);
      vibrate(20);
      try {
        const res = await api('/api/sleep-timer', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ minutes }) });
        sleepEndsAt = res.endsAt || res.targetMs || null;
        updateSleepBadge();
        showToast(minutes > 0 ? ('Sleep-Timer: PC fährt in ' + minutes + ' Min herunter') : 'Sleep-Timer abgebrochen');
      } catch (e) { showToast(e.message, true); }
    });
  });

  // ---- DESIGN TOKEN & ACCENT SYNC ----
  function normalizeHexColor(raw) {
    if (typeof raw !== 'string') return null;
    const s = raw.trim();
    if (/^#[0-9a-fA-F]{6}$/.test(s)) return s.toLowerCase();
    const m3 = s.match(/^#([0-9a-fA-F])([0-9a-fA-F])([0-9a-fA-F])$/);
    if (m3) return ('#' + m3[1] + m3[1] + m3[2] + m3[2] + m3[3] + m3[3]).toLowerCase();
    return null;
  }
  function hexToRgbTriplet(hex) {
    const clean = normalizeHexColor(hex);
    if (!clean) return null;
    const r = parseInt(clean.slice(1, 3), 16);
    const g = parseInt(clean.slice(3, 5), 16);
    const b = parseInt(clean.slice(5, 7), 16);
    return { r, g, b, css: r + ',' + g + ',' + b };
  }
  function applyDesignTokens(tokens) {
    if (!tokens || typeof tokens !== 'object') return;
    const root = document.documentElement;
    const hex = normalizeHexColor(tokens.accentColor || tokens.accent);
    if (hex) {
      const rgb = hexToRgbTriplet(hex);
      root.style.setProperty('--accent', hex);
      if (rgb) {
        root.style.setProperty('--accent-rgb', rgb.css);
        const lum = (0.299 * rgb.r + 0.587 * rgb.g + 0.114 * rgb.b) / 255;
        root.style.setProperty('--on-accent', lum > 0.56 ? '#051526' : '#f8fafc');
      }
      try { localStorage.setItem('dp_mobile_accent', hex); } catch {}
    }
    if (tokens.themeId) root.dataset.themeId = String(tokens.themeId);
    if (tokens.surfaceStyle) root.dataset.surfaceStyle = String(tokens.surfaceStyle);
    if (tokens.mode) root.dataset.mode = String(tokens.mode);
  }
  try {
    const cachedAccent = localStorage.getItem('dp_mobile_accent');
    if (cachedAccent) applyDesignTokens({ accentColor: cachedAccent });
  } catch {}
  async function syncDesignTokens() {
    try {
      const res = await api('/api/design');
      if (res && res.ok !== false) applyDesignTokens(res);
    } catch {}
  }

  function normalizeVmBusIndex(raw) {
    if (typeof raw === 'number' && Number.isFinite(raw)) return Math.max(0, Math.min(7, Math.round(raw)));
    const s = String(raw || '').trim().toUpperCase();
    const m = s.match(/^A(\d+)$/);
    if (m) return Math.max(0, parseInt(m[1], 10) - 1);
    const n = parseInt(s, 10);
    if (!Number.isNaN(n) && n >= 0 && n <= 7) return n;
    return 0;
  }
  function formatVmBusLabel(raw) {
    if (typeof raw === 'string' && /^A\d+$/i.test(raw.trim())) return raw.trim().toUpperCase();
    if (raw === undefined || raw === null || raw === '') return '';
    return 'A' + (normalizeVmBusIndex(raw) + 1);
  }
  function updateAudioBackendPills(activeBackend, vm, bus) {
    const isVm = String(activeBackend || '').toLowerCase().includes('voicemeeter');
    const vmType = vm && vm.type ? (' ' + String(vm.type)) : '';
    const busLbl = formatVmBusLabel(bus);
    const busSuffix = busLbl ? (' · ' + busLbl) : '';
    const label = isVm ? ('🎛️ Voicemeeter' + vmType + busSuffix) : '🔊 Windows Audio';
    ['audioBackendPill', 'npBackendPill'].forEach(id => {
      const el = document.getElementById(id);
      if (!el) return;
      el.textContent = label;
      el.classList.toggle('vm-active', isVm);
    });
  }

  function formatVmGain(val, isDb) {
    if (isDb) return (val > 0 ? '+' : '') + Number(val).toFixed(1) + ' dB';
    return Math.round(Number(val)) + '%';
  }

  function buildVmChannelRow(ch, kind) {
    const idx = typeof ch.index === 'number' ? ch.index : 0;
    const tagPrefix = kind === 'bus' ? 'BUS' : 'IN';
    const rawLabel = ch.label || ch.name || (kind === 'bus' ? ('A' + (idx + 1)) : ('Strip ' + (idx + 1)));
    const isDb = (typeof ch.gain === 'number') || (typeof ch.gainDb === 'number');
    const rawVal = typeof ch.gainDb === 'number'
      ? ch.gainDb
      : (typeof ch.gain === 'number' ? ch.gain : (typeof ch.volume === 'number' ? ch.volume : (typeof ch.percent === 'number' ? ch.percent : 0)));
    let isMuted = !!(ch.mute || ch.muted);

    const row = document.createElement('div');
    row.className = 'vm-row' + (isMuted ? ' muted' : '');

    const top = document.createElement('div');
    top.className = 'vm-row-top';

    const nameWrap = document.createElement('div');
    nameWrap.style.minWidth = '0';
    nameWrap.style.display = 'flex';
    nameWrap.style.alignItems = 'center';
    const tag = document.createElement('span');
    tag.className = 'vm-chan-tag';
    tag.textContent = tagPrefix + ' ' + (idx + 1);
    const nm = document.createElement('span');
    nm.className = 'vm-chan-name';
    nm.textContent = rawLabel;
    nameWrap.appendChild(tag);
    nameWrap.appendChild(nm);

    const mBtn = document.createElement('button');
    mBtn.type = 'button';
    mBtn.className = 'vm-mute-btn' + (isMuted ? ' danger' : '');
    mBtn.textContent = isMuted ? '🔇 Stumm' : '🔊 Aktiv';

    top.appendChild(nameWrap);
    top.appendChild(mBtn);

    const ctrl = document.createElement('div');
    ctrl.className = 'vm-row-ctrl';
    const slider = document.createElement('input');
    slider.type = 'range';
    slider.className = 'vm-fader';
    if (isDb) {
      slider.min = '-60'; slider.max = '12'; slider.step = '0.5';
    } else {
      slider.min = '0'; slider.max = '100'; slider.step = '1';
    }
    slider.value = String(rawVal);

    const dbVal = document.createElement('span');
    dbVal.className = 'vm-db';
    dbVal.textContent = formatVmGain(rawVal, isDb);

    mBtn.addEventListener('click', async () => {
      vibrate(14);
      isMuted = !isMuted;
      row.classList.toggle('muted', isMuted);
      mBtn.className = 'vm-mute-btn' + (isMuted ? ' danger' : '');
      mBtn.textContent = isMuted ? '🔇 Stumm' : '🔊 Aktiv';
      try {
        await api('/api/voicemeeter/set', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ target: kind, kind, index: idx, param: 'mute', value: isMuted, mute: isMuted, muted: isMuted }),
        });
      } catch (e) { showToast(e.message, true); }
    });

    let tmr = null;
    slider.addEventListener('input', () => {
      const nextVal = Number(slider.value);
      dbVal.textContent = formatVmGain(nextVal, isDb);
      clearTimeout(tmr);
      tmr = setTimeout(() => {
        const body = isDb
          ? { target: kind, kind, index: idx, param: 'gain', value: nextVal, gain: nextVal, gainDb: nextVal }
          : { target: kind, kind, index: idx, param: 'volume', value: nextVal, volume: nextVal };
        api('/api/voicemeeter/set', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(body),
        }).catch(() => {});
      }, 65);
    });

    ctrl.appendChild(slider);
    ctrl.appendChild(dbVal);
    row.appendChild(top);
    row.appendChild(ctrl);
    return row;
  }

  async function loadAudioMixer() {
    const devWrap = document.getElementById('audioDeviceChips');
    const sesWrap = document.getElementById('audioSessionList');
    const routingPanel = document.getElementById('vmRoutingPanel');
    const modeWrap = document.getElementById('vmModeChips');
    const busWrap = document.getElementById('vmBusChips');
    const vmWrap = document.getElementById('vmMixerWrap');
    const vmBusList = document.getElementById('vmBusList');
    const vmStripList = document.getElementById('vmStripList');
    devWrap.innerHTML = '<span class="muted">Lade Audio-Geräte…</span>';
    try {
      const res = await api('/api/audio-mixer');
      const vm = res.voicemeeter || {};
      const activeMode = String(res.audioControlMode || 'auto').toLowerCase();
      const activeBusIdx = normalizeVmBusIndex(res.audioVoicemeeterBus);
      const activeBusLbl = 'A' + (activeBusIdx + 1);
      const activeBackend = res.activeBackend || ((vm.running && (activeMode === 'voicemeeter' || activeMode === 'auto')) ? 'voicemeeter' : 'windows');

      updateAudioBackendPills(activeBackend, vm, activeBusLbl);

      // Voicemeeter 1-tap routing pills (only when installed)
      if (routingPanel && modeWrap && busWrap) {
        if (vm.installed) {
          routingPanel.style.display = 'flex';
          modeWrap.innerHTML = '';
          [
            { id: 'auto', label: 'Auto' },
            { id: 'voicemeeter', label: 'Voicemeeter' },
            { id: 'windows', label: 'Windows' },
          ].forEach(m => {
            const b = document.createElement('button');
            b.type = 'button';
            b.className = 'chip' + (activeMode === m.id ? ' active' : '');
            b.textContent = m.label;
            b.addEventListener('click', async () => {
              vibrate(14);
              try {
                await api('/api/audio/routing', {
                  method: 'POST',
                  headers: { 'Content-Type': 'application/json' },
                  body: JSON.stringify({ mode: m.id, audioControlMode: m.id }),
                });
                showToast('Audio-Steuerung: ' + m.label);
                loadAudioMixer();
              } catch (e) { showToast(e.message, true); }
            });
            modeWrap.appendChild(b);
          });

          busWrap.innerHTML = '';
          [0, 1, 2].forEach(busIdx => {
            const busId = 'A' + (busIdx + 1);
            const b = document.createElement('button');
            b.type = 'button';
            b.className = 'chip' + (activeBusIdx === busIdx ? ' active' : '');
            b.textContent = busId;
            b.addEventListener('click', async () => {
              vibrate(14);
              try {
                await api('/api/audio/routing', {
                  method: 'POST',
                  headers: { 'Content-Type': 'application/json' },
                  body: JSON.stringify({ bus: busIdx, audioVoicemeeterBus: busIdx, busName: busId }),
                });
                showToast('Ziel-Bus: ' + busId);
                loadAudioMixer();
              } catch (e) { showToast(e.message, true); }
            });
            busWrap.appendChild(b);
          });
        } else {
          routingPanel.style.display = 'none';
        }
      }

      // Sleek touch-friendly Voicemeeter Bus & Strip faders (hidden when not running)
      if (vmWrap && vmBusList && vmStripList) {
        const buses = Array.isArray(vm.buses) ? vm.buses : [];
        const strips = Array.isArray(vm.strips) ? vm.strips : [];
        if (vm.running && (buses.length || strips.length)) {
          vmWrap.style.display = 'block';
          vmBusList.innerHTML = '';
          if (buses.length) {
            const sec = document.createElement('div');
            sec.className = 'vm-section';
            const title = document.createElement('div');
            title.className = 'vm-section-title';
            title.textContent = '🎛️ Voicemeeter Ausgänge (Buses)';
            sec.appendChild(title);
            buses.forEach((b, i) => sec.appendChild(buildVmChannelRow(Object.assign({ index: i }, b), 'bus')));
            vmBusList.appendChild(sec);
          }
          vmStripList.innerHTML = '';
          if (strips.length) {
            const sec = document.createElement('div');
            sec.className = 'vm-section';
            const title = document.createElement('div');
            title.className = 'vm-section-title';
            title.textContent = '🎚️ Voicemeeter Eingänge (Strips)';
            sec.appendChild(title);
            strips.forEach((s, i) => sec.appendChild(buildVmChannelRow(Object.assign({ index: i }, s), 'strip')));
            vmStripList.appendChild(sec);
          }
        } else {
          vmWrap.style.display = 'none';
          vmBusList.innerHTML = '';
          vmStripList.innerHTML = '';
        }
      }

      devWrap.innerHTML = '';
      (res.devices || []).forEach(dev => {
        const c = document.createElement('button');
        c.className = 'chip' + (dev.isDefault ? ' active' : '');
        c.textContent = (dev.isDefault ? '🔊 ' : '') + dev.name;
        c.addEventListener('click', async () => {
          vibrate(15);
          await api('/api/audio-device', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ deviceId: dev.id }) });
          showToast('Ausgabe: ' + dev.name);
          loadAudioMixer();
        });
        devWrap.appendChild(c);
      });
      if (!devWrap.children.length) devWrap.innerHTML = '<span class="muted">Keine Ausgabegeräte gefunden.</span>';

      sesWrap.innerHTML = '';
      (res.sessions || []).forEach(ses => {
        const row = document.createElement('div');
        row.className = 'mixer-row';
        const top = document.createElement('div');
        top.className = 'mixer-top';
        const nm = document.createElement('span');
        nm.textContent = ses.name || ('PID ' + ses.pid);
        const mBtn = document.createElement('button');
        mBtn.className = 'btn-mini' + (ses.muted ? ' danger' : '');
        mBtn.textContent = ses.muted ? '🔇 Stumm' : (Math.round(ses.volume) + '%');
        let isMuted = !!ses.muted;
        mBtn.addEventListener('click', async () => {
          isMuted = !isMuted;
          await api('/api/app-mute', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ pid: ses.pid, muted: isMuted }) });
          mBtn.className = 'btn-mini' + (isMuted ? ' danger' : '');
          mBtn.textContent = isMuted ? '🔇 Stumm' : (slider.value + '%');
        });
        top.appendChild(nm);
        top.appendChild(mBtn);
        const slider = document.createElement('input');
        slider.type = 'range'; slider.min = '0'; slider.max = '100'; slider.value = String(Math.round(ses.volume));
        let tmr = null;
        slider.addEventListener('input', () => {
          if (!isMuted) mBtn.textContent = slider.value + '%';
          clearTimeout(tmr);
          tmr = setTimeout(() => {
            api('/api/app-volume', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ pid: ses.pid, volume: Number(slider.value) }) }).catch(() => {});
          }, 80);
        });
        row.appendChild(top);
        row.appendChild(slider);
        sesWrap.appendChild(row);
      });
    } catch (e) {
      devWrap.innerHTML = '<span class="muted">Fehler: ' + e.message + '</span>';
    }
  }
  document.getElementById('btnRefreshMixer').addEventListener('click', loadAudioMixer);

  // ---- MOBILE THEME & LIVE-WALLPAPER SWITCHER ----
  async function loadThemesAndWallpapers() {
    const tWrap = document.getElementById('mobileThemeChips');
    const wWrap = document.getElementById('mobileWpChips');
    if (!tWrap || !wWrap) return;
    tWrap.innerHTML = '<span class="muted">Lade Designs…</span>';
    try {
      const res = await api('/api/themes-wallpapers');
      const themeList = Array.isArray(res.themes) ? res.themes : Object.values(res.themes || {});
      const activeThemeId = res.activeThemeId || res.activeTheme || '';
      const activeWallpaperId = res.activeWallpaperId || res.activeWallpaper || '';
      tWrap.innerHTML = '';
      if (res.accentColor) applyDesignTokens(res);
      themeList.forEach(th => {
        const b = document.createElement('button');
        b.className = 'chip' + (activeThemeId === th.id ? ' active' : '');
        b.textContent = th.name || th.id;
        b.addEventListener('click', async () => {
          vibrate(14);
          const applyRes = await api('/api/apply-theme-wallpaper', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ themeId: th.id }) });
          if (applyRes && applyRes.accentColor) applyDesignTokens(applyRes);
          else if (th.accentColor) applyDesignTokens({ accentColor: th.accentColor, themeId: th.id });
          showToast('Theme: ' + (th.name || th.id));
          loadThemesAndWallpapers();
          setTimeout(syncDesignTokens, 180);
        });
        tWrap.appendChild(b);
      });
      wWrap.innerHTML = '';
      (res.wallpapers || []).forEach(wp => {
        const b = document.createElement('button');
        b.className = 'chip' + (activeWallpaperId === wp.id ? ' active' : '');
        b.textContent = (wp.type && String(wp.type).includes('video') ? '🎬 ' : '✨ ') + (wp.name || wp.id);
        b.addEventListener('click', async () => {
          vibrate(14);
          await api('/api/apply-theme-wallpaper', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ wallpaperId: wp.id }) });
          showToast('Wallpaper: ' + (wp.name || wp.id));
          loadThemesAndWallpapers();
          setTimeout(pollTelemetry, 350);
        });
        wWrap.appendChild(b);
      });
      if (!wWrap.children.length) wWrap.innerHTML = '<span class="muted">Keine Wallpaper verfügbar.</span>';
    } catch (e) {
      tWrap.innerHTML = '<span class="muted">Fehler: ' + e.message + '</span>';
    }
  }
  const btnRefreshThemes = document.getElementById('btnRefreshThemes');
  if (btnRefreshThemes) btnRefreshThemes.addEventListener('click', loadThemesAndWallpapers);

  // ---- TOUCHPAD, SCREEN PREVIEW & KEYBOARD ----
  const touchpad = document.getElementById('touchpad');
  const tpSens = document.getElementById('tpSens');
  const tpSensVal = document.getElementById('tpSensVal');
  tpSens.addEventListener('input', () => { tpSensVal.textContent = (Number(tpSens.value) / 10).toFixed(1) + '×'; });

  let tpActive = false;
  let tpStartTime = 0;
  let tpMovedDist = 0;
  let tpMaxFingers = 0;
  let tpLastX = 0, tpLastY = 0;
  let pendingDx = 0, pendingDy = 0, pendingScroll = 0;
  let tpFlushTimer = null;

  function flushMouseQueue() {
    tpFlushTimer = null;
    if (pendingDx !== 0 || pendingDy !== 0) {
      const dx = Math.round(pendingDx), dy = Math.round(pendingDy);
      pendingDx = 0; pendingDy = 0;
      api('/api/mouse', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ action: 'move', dx, dy }) }).catch(() => {});
    }
    if (pendingScroll !== 0) {
      const delta = Math.round(pendingScroll);
      pendingScroll = 0;
      api('/api/mouse', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ action: 'scroll', delta }) }).catch(() => {});
    }
  }

  touchpad.addEventListener('touchstart', (e) => {
    e.preventDefault();
    touchpad.classList.add('active');
    tpActive = true;
    tpMaxFingers = Math.max(tpMaxFingers, e.touches.length);
    if (e.touches.length === 1) {
      tpStartTime = Date.now();
      tpMovedDist = 0;
      tpLastX = e.touches[0].clientX;
      tpLastY = e.touches[0].clientY;
    } else if (e.touches.length >= 2) {
      tpLastY = (e.touches[0].clientY + e.touches[1].clientY) / 2;
    }
  }, { passive: false });

  touchpad.addEventListener('touchmove', (e) => {
    e.preventDefault();
    if (!tpActive) return;
    const sens = Number(tpSens.value) / 10;
    if (e.touches.length === 1 && tpMaxFingers === 1) {
      const dx = (e.touches[0].clientX - tpLastX) * sens * 1.4;
      const dy = (e.touches[0].clientY - tpLastY) * sens * 1.4;
      tpLastX = e.touches[0].clientX;
      tpLastY = e.touches[0].clientY;
      tpMovedDist += Math.hypot(dx, dy);
      pendingDx += dx;
      pendingDy += dy;
    } else if (e.touches.length >= 2) {
      const midY = (e.touches[0].clientY + e.touches[1].clientY) / 2;
      const dy = midY - tpLastY;
      tpLastY = midY;
      tpMovedDist += Math.abs(dy);
      pendingScroll += dy * 6;
    }
    if (!tpFlushTimer) tpFlushTimer = setTimeout(flushMouseQueue, 26);
  }, { passive: false });

  touchpad.addEventListener('touchend', (e) => {
    e.preventDefault();
    if (e.touches.length === 0) {
      touchpad.classList.remove('active');
      const dur = Date.now() - tpStartTime;
      if (tpMovedDist < 14 && dur < 260) {
        const button = tpMaxFingers >= 2 ? 'right' : 'left';
        vibrate(14);
        api('/api/mouse', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ action: 'click', button }) }).catch(() => {});
      }
      tpActive = false;
      tpMaxFingers = 0;
    }
  }, { passive: false });

  document.querySelectorAll('[data-click]').forEach(btn => {
    btn.addEventListener('click', () => {
      vibrate(14);
      api('/api/mouse', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ action: 'click', button: btn.dataset.click }) }).catch(e => showToast(e.message, true));
    });
  });
  document.querySelectorAll('[data-scroll]').forEach(btn => {
    btn.addEventListener('click', () => {
      vibrate(10);
      api('/api/mouse', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ action: 'scroll', delta: Number(btn.dataset.scroll) }) }).catch(() => {});
    });
  });

  // ---- MULTI-MONITOR LIVE REMOTE DESKTOP (INLINE + ANYDESK LANDSCAPE FULLSCREEN) ----
  const mjpegClientId = 'mjpeg_' + deviceId;
  let monitorsList = [];
  let selectedDisplayId = '';
  let screenQuality = 'sd';
  let screenLiveActive = false;
  let rdOpen = false;
  let rdMode = 'drag';
  let rdZoom = 1;
  let rdPanX = 0;
  let rdPanY = 0;

  const BLANK_IMG = 'data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7';
  function getMonitorShortLabel(mon, idx) {
    return 'M' + (idx + 1);
  }
  function getSelectedMonitorLabel() {
    if (!monitorsList.length) return 'M1';
    const idx = monitorsList.findIndex(m => String(m.id) === String(selectedDisplayId));
    const i = idx >= 0 ? idx : 0;
    return getMonitorShortLabel(monitorsList[i], i);
  }
  function syncQualityButtons() {
    const label = screenQuality === 'hd' ? 'HD' : 'SD';
    const b1 = document.getElementById('btnScreenQuality');
    const b2 = document.getElementById('rdQualBtn');
    if (b1) { b1.textContent = label; b1.classList.toggle('active', screenQuality === 'hd'); }
    if (b2) { b2.textContent = label; b2.classList.toggle('active', screenQuality === 'hd'); }
  }
  function syncMonitorChipsUi() {
    const wrap = document.getElementById('monitorChips');
    const rdBtn = document.getElementById('rdMonBtn');
    if (rdBtn) rdBtn.textContent = '🖥️ ' + getSelectedMonitorLabel();
    if (!wrap) return;
    wrap.innerHTML = '';
    if (!monitorsList.length) return;
    monitorsList.forEach((m, idx) => {
      const idStr = String(m.id);
      const chip = document.createElement('button');
      chip.type = 'button';
      chip.className = 'chip' + (idStr === String(selectedDisplayId) ? ' active' : '');
      const lbl = getMonitorShortLabel(m, idx);
      const resTxt = (m.width && m.height) ? (' · ' + m.width + '×' + m.height) : '';
      chip.textContent = lbl + (m.primary || m.isPrimary ? ' ★' : '') + (monitorsList.length <= 3 ? resTxt : '');
      chip.addEventListener('click', () => {
        vibrate(12);
        selectedDisplayId = idStr;
        syncMonitorChipsUi();
        if (rdOpen) {
          startRdStream();
        } else if (screenLiveActive) {
          startInlineScreenStream();
        } else if (document.getElementById('screenPreviewWrap').style.display !== 'none') {
          refreshScreenPreview();
        }
      });
      wrap.appendChild(chip);
    });
  }
  async function loadMonitors() {
    if (!features.remoteControl) return;
    try {
      const res = await api('/api/monitors');
      const list = Array.isArray(res.monitors) ? res.monitors : (Array.isArray(res.displays) ? res.displays : []);
      monitorsList = list;
      if (list.length) {
        const exists = list.some(m => String(m.id) === String(selectedDisplayId));
        if (!exists) {
          const prim = list.find(m => m.primary || m.isPrimary) || list[0];
          selectedDisplayId = String(prim.id);
        }
      }
      syncMonitorChipsUi();
    } catch {}
  }

  function buildPreviewUrl(isFullscreen) {
    const w = isFullscreen ? (screenQuality === 'hd' ? 1440 : 960) : (screenQuality === 'hd' ? 1200 : 854);
    const q = screenQuality === 'hd' ? 76 : 62;
    const params = new URLSearchParams({ token: TOKEN, width: String(w), quality: String(q), t: String(Date.now()) });
    if (selectedDisplayId) params.set('displayId', selectedDisplayId);
    return '/api/screen-preview?' + params.toString();
  }
  function buildStreamUrl(isFullscreen) {
    const w = isFullscreen ? (screenQuality === 'hd' ? 1280 : 960) : (screenQuality === 'hd' ? 1080 : 800);
    const q = screenQuality === 'hd' ? 66 : 52;
    const fps = isFullscreen ? (screenQuality === 'hd' ? 15 : 20) : (screenQuality === 'hd' ? 14 : 18);
    const params = new URLSearchParams({
      token: TOKEN,
      fps: String(fps),
      w: String(w),
      q: String(q),
      clientId: mjpegClientId,
      t: String(Date.now()),
    });
    if (selectedDisplayId) params.set('displayId', selectedDisplayId);
    return '/api/screen-stream?' + params.toString();
  }

  function computeImageRatio(imgEl, clientX, clientY) {
    const rect = imgEl.getBoundingClientRect();
    if (!rect.width || !rect.height) return null;
    const natW = imgEl.naturalWidth || rect.width;
    const natH = imgEl.naturalHeight || rect.height;
    const boxRatio = rect.width / rect.height;
    const imgRatio = natW / natH;
    let renderW = rect.width, renderH = rect.height, offX = 0, offY = 0;
    if (imgRatio > boxRatio) {
      renderH = rect.width / imgRatio;
      offY = (rect.height - renderH) / 2;
    } else {
      renderW = rect.height * imgRatio;
      offX = (rect.width - renderW) / 2;
    }
    const xRatio = Math.max(0, Math.min(1, (clientX - rect.left - offX) / renderW));
    const yRatio = Math.max(0, Math.min(1, (clientY - rect.top - offY) / renderH));
    return { xRatio, yRatio, rect };
  }

  function sendAbsMouse(action, extra) {
    const payload = Object.assign({ action }, extra || {});
    if (typeof payload.xRatio === 'number' && typeof payload.xNorm !== 'number') payload.xNorm = payload.xRatio;
    if (typeof payload.yRatio === 'number' && typeof payload.yNorm !== 'number') payload.yNorm = payload.yRatio;
    if (selectedDisplayId) {
      payload.displayId = selectedDisplayId;
      const mIdx = monitorsList.findIndex(m => String(m.id) === String(selectedDisplayId));
      if (mIdx >= 0) payload.monitor = mIdx;
    }
    return api('/api/mouse', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload),
    });
  }

  function flashDot(dotEl, x, y, isRight) {
    if (!dotEl) return;
    dotEl.style.left = x + 'px';
    dotEl.style.top = y + 'px';
    dotEl.style.borderColor = isRight ? '#fbbf24' : '#38bdf8';
    dotEl.style.background = isRight ? 'rgba(251,191,36,.35)' : 'rgba(56,189,248,.35)';
    dotEl.style.opacity = '1';
    dotEl.style.transform = 'translate(-50%,-50%) scale(1.18)';
    setTimeout(() => {
      dotEl.style.opacity = '0';
      dotEl.style.transform = 'translate(-50%,-50%) scale(.4)';
    }, 260);
  }

  function refreshScreenPreview() {
    const wrap = document.getElementById('screenPreviewWrap');
    const img = document.getElementById('screenPreviewImg');
    const badge = document.getElementById('screenModeBadge');
    wrap.style.display = 'flex';
    img.src = buildPreviewUrl(false);
    if (badge) badge.textContent = 'Foto · ' + getSelectedMonitorLabel();
  }
  function startInlineScreenStream() {
    const wrap = document.getElementById('screenPreviewWrap');
    const img = document.getElementById('screenPreviewImg');
    const btn = document.getElementById('btnScreenLive');
    const badge = document.getElementById('screenModeBadge');
    screenLiveActive = true;
    wrap.style.display = 'flex';
    img.src = buildStreamUrl(false);
    if (btn) { btn.textContent = '⏹ Stopp'; btn.classList.add('primary'); btn.classList.remove('subtle'); }
    if (badge) badge.textContent = '● Live · ' + getSelectedMonitorLabel();
  }
  function stopInlineScreenStream(clearSrc) {
    const img = document.getElementById('screenPreviewImg');
    const btn = document.getElementById('btnScreenLive');
    const badge = document.getElementById('screenModeBadge');
    const wasLive = screenLiveActive;
    screenLiveActive = false;
    if (btn) { btn.textContent = '▶ Live Stream'; btn.classList.remove('primary'); btn.classList.add('subtle'); }
    if (wasLive && img) {
      if (clearSrc) {
        img.src = BLANK_IMG;
      } else {
        img.src = buildPreviewUrl(false);
        if (badge) badge.textContent = 'Foto · ' + getSelectedMonitorLabel();
      }
    }
  }

  document.getElementById('btnScreenSnap').addEventListener('click', () => {
    vibrate(12);
    stopInlineScreenStream(true);
    refreshScreenPreview();
  });
  document.getElementById('btnScreenLive').addEventListener('click', () => {
    vibrate(14);
    if (screenLiveActive) stopInlineScreenStream(false);
    else startInlineScreenStream();
  });
  document.getElementById('btnScreenQuality').addEventListener('click', () => {
    vibrate(10);
    screenQuality = screenQuality === 'sd' ? 'hd' : 'sd';
    syncQualityButtons();
    if (screenLiveActive) startInlineScreenStream();
    else if (document.getElementById('screenPreviewWrap').style.display !== 'none') refreshScreenPreview();
    showToast('Qualität: ' + screenQuality.toUpperCase());
  });

  // Inline Screen Preview Tap / Double-Tap / Long-Press
  const screenPreviewWrap = document.getElementById('screenPreviewWrap');
  const screenImg = document.getElementById('screenPreviewImg');
  if (screenPreviewWrap && screenImg) {
    let inlineLongTimer = null;
    let inlineLongFired = false;
    let inlineStartX = 0, inlineStartY = 0;
    let inlineMoved = false;
    let inlineLastTap = null;
    let inlineTapTimer = null;
    let inlineLastTouchAt = 0;

    function fireInlineClick(clientX, clientY, button) {
      const r = computeImageRatio(screenImg, clientX, clientY);
      if (!r) return;
      const boxRect = screenPreviewWrap.getBoundingClientRect();
      flashDot(document.getElementById('screenTapDot'), clientX - boxRect.left, clientY - boxRect.top, button === 'right');
      vibrate(button === 'right' ? 28 : 14);
      sendAbsMouse('abs-click', { xRatio: r.xRatio, yRatio: r.yRatio, button }).then(() => {
        if (!screenLiveActive) setTimeout(refreshScreenPreview, 360);
      }).catch(err => showToast(err.message, true));
    }

    screenPreviewWrap.addEventListener('touchstart', (e) => {
      if (e.touches.length !== 1) return;
      e.preventDefault();
      inlineLastTouchAt = Date.now();
      const t = e.touches[0];
      inlineStartX = t.clientX;
      inlineStartY = t.clientY;
      inlineMoved = false;
      inlineLongFired = false;
      clearTimeout(inlineLongTimer);
      inlineLongTimer = setTimeout(() => {
        if (!inlineMoved) {
          inlineLongFired = true;
          clearTimeout(inlineTapTimer);
          inlineLastTap = null;
          fireInlineClick(inlineStartX, inlineStartY, 'right');
        }
      }, 440);
    }, { passive: false });

    screenPreviewWrap.addEventListener('touchmove', (e) => {
      if (e.touches.length !== 1) return;
      const t = e.touches[0];
      if (Math.hypot(t.clientX - inlineStartX, t.clientY - inlineStartY) > 12) {
        inlineMoved = true;
        clearTimeout(inlineLongTimer);
      }
    }, { passive: true });

    screenPreviewWrap.addEventListener('touchend', (e) => {
      e.preventDefault();
      clearTimeout(inlineLongTimer);
      if (inlineLongFired || inlineMoved) return;
      const now = Date.now();
      const cx = inlineStartX, cy = inlineStartY;
      if (inlineLastTap && (now - inlineLastTap.t) < 260 && Math.hypot(cx - inlineLastTap.x, cy - inlineLastTap.y) < 32) {
        clearTimeout(inlineTapTimer);
        inlineLastTap = null;
        fireInlineClick(cx, cy, 'double');
      } else {
        inlineLastTap = { x: cx, y: cy, t: now };
        clearTimeout(inlineTapTimer);
        inlineTapTimer = setTimeout(() => {
          inlineLastTap = null;
          fireInlineClick(cx, cy, 'left');
        }, 215);
      }
    }, { passive: false });

    screenPreviewWrap.addEventListener('click', (e) => {
      if (Date.now() - inlineLastTouchAt < 700) return;
      fireInlineClick(e.clientX, e.clientY, 'left');
    });
  }

  // ---- FULLSCREEN ANYDESK LANDSCAPE OVERLAY ----
  const rdOverlay = document.getElementById('rdOverlay');
  const rdStage = document.getElementById('rdStage');
  const rdImg = document.getElementById('rdImg');
  const rdHudBar = document.getElementById('rdHudBar');
  const rdKbBar = document.getElementById('rdKbBar');
  const rdKbInput = document.getElementById('rdKbInput');

  function applyRdTransform() {
    if (!rdImg) return;
    if (rdZoom <= 1.001) {
      rdZoom = 1; rdPanX = 0; rdPanY = 0;
    } else {
      const maxX = (window.innerWidth * (rdZoom - 1)) / 2;
      const maxY = (window.innerHeight * (rdZoom - 1)) / 2;
      rdPanX = Math.max(-maxX, Math.min(maxX, rdPanX));
      rdPanY = Math.max(-maxY, Math.min(maxY, rdPanY));
    }
    rdImg.style.transform = 'translate3d(' + rdPanX.toFixed(1) + 'px,' + rdPanY.toFixed(1) + 'px,0) scale(' + rdZoom.toFixed(3) + ')';
    const zb = document.getElementById('rdZoomResetBtn');
    if (zb) zb.textContent = rdZoom <= 1.02 ? '1×' : (rdZoom.toFixed(1) + '×');
  }

  function startRdStream() {
    if (!rdImg) return;
    rdImg.src = buildStreamUrl(true);
    syncMonitorChipsUi();
  }

  function openRdOverlay() {
    if (!features.remoteControl) return showToast('Fernsteuerung ist deaktiviert', true);
    stopInlineScreenStream(true);
    rdOpen = true;
    rdZoom = 1; rdPanX = 0; rdPanY = 0;
    applyRdTransform();
    if (rdHudBar) rdHudBar.classList.remove('collapsed');
    if (rdKbBar) rdKbBar.classList.remove('show');
    if (rdOverlay) rdOverlay.classList.add('show');
    syncQualityButtons();
    if (!monitorsList.length) loadMonitors();
    startRdStream();
    try {
      if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.setFullscreenLandscape === 'function') {
        window.DeskPulseAndroid.setFullscreenLandscape(true);
      } else {
        if (document.documentElement.requestFullscreen) document.documentElement.requestFullscreen().catch(() => {});
        if (screen.orientation && screen.orientation.lock) screen.orientation.lock('landscape').catch(() => {});
      }
    } catch {}
  }

  function closeRdOverlay() {
    if (!rdOpen) return;
    rdOpen = false;
    if (rdImg) rdImg.src = BLANK_IMG;
    if (rdKbBar) rdKbBar.classList.remove('show');
    if (rdOverlay) rdOverlay.classList.remove('show');
    try {
      if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.setFullscreenLandscape === 'function') {
        window.DeskPulseAndroid.setFullscreenLandscape(false);
      } else {
        if (document.fullscreenElement && document.exitFullscreen) document.exitFullscreen().catch(() => {});
        if (screen.orientation && screen.orientation.unlock) screen.orientation.unlock();
      }
    } catch {}
  }

  document.getElementById('btnScreenFullscreen').addEventListener('click', () => { vibrate(16); openRdOverlay(); });
  document.getElementById('rdCloseBtn').addEventListener('click', () => { vibrate(14); closeRdOverlay(); });
  document.getElementById('rdHudToggle').addEventListener('click', () => {
    if (rdHudBar) rdHudBar.classList.toggle('collapsed');
  });
  document.getElementById('rdMonBtn').addEventListener('click', () => {
    vibrate(12);
    if (monitorsList.length > 1) {
      const curIdx = monitorsList.findIndex(m => String(m.id) === String(selectedDisplayId));
      const next = monitorsList[(curIdx + 1) % monitorsList.length];
      selectedDisplayId = String(next.id);
      startRdStream();
      showToast('Monitor: ' + getSelectedMonitorLabel());
    } else {
      loadMonitors();
      showToast('Nur 1 Monitor erkannt');
    }
  });
  document.getElementById('rdModeBtn').addEventListener('click', () => {
    vibrate(12);
    rdMode = rdMode === 'drag' ? 'pan' : 'drag';
    const b = document.getElementById('rdModeBtn');
    if (b) {
      b.textContent = rdMode === 'drag' ? '✋ Drag' : '🔍 Pan';
      b.classList.toggle('active', rdMode === 'drag');
    }
    showToast(rdMode === 'drag' ? '1-Finger Ziehen = Maus-Drag' : '1-Finger Ziehen = Bild verschieben');
  });
  document.getElementById('rdZoomResetBtn').addEventListener('click', () => {
    vibrate(10);
    rdZoom = 1; rdPanX = 0; rdPanY = 0;
    applyRdTransform();
  });
  document.getElementById('rdQualBtn').addEventListener('click', () => {
    vibrate(10);
    screenQuality = screenQuality === 'sd' ? 'hd' : 'sd';
    syncQualityButtons();
    if (rdOpen) startRdStream();
  });
  document.getElementById('rdKbToggleBtn').addEventListener('click', () => {
    if (!rdKbBar) return;
    const willShow = !rdKbBar.classList.contains('show');
    rdKbBar.classList.toggle('show', willShow);
    if (willShow && rdKbInput) setTimeout(() => rdKbInput.focus(), 50);
  });
  document.getElementById('rdKbCloseBtn').addEventListener('click', () => {
    if (rdKbBar) rdKbBar.classList.remove('show');
  });
  async function sendRdKbText() {
    if (!rdKbInput) return;
    const text = rdKbInput.value;
    if (!text) return;
    try {
      await api('/api/keyboard', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ text }) });
      rdKbInput.value = '';
      vibrate(12);
    } catch (e) { showToast(e.message, true); }
  }
  document.getElementById('rdKbSendBtn').addEventListener('click', sendRdKbText);
  if (rdKbInput) rdKbInput.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); sendRdKbText(); } });
  document.getElementById('rdKbEnterBtn').addEventListener('click', () => {
    vibrate(12);
    api('/api/keyboard', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ key: 'enter' }) }).catch(() => {});
  });
  document.querySelectorAll('[data-rd-key]').forEach(btn => {
    btn.addEventListener('click', () => {
      vibrate(12);
      api('/api/keyboard', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ key: btn.dataset.rdKey }) }).catch(e => showToast(e.message, true));
    });
  });

  if (rdStage && rdImg) {
    let rdStartX = 0, rdStartY = 0, rdLastX = 0, rdLastY = 0, rdStartTime = 0;
    let rdMovedDist = 0, rdLongFired = false, rdLongTimer = null;
    let rdDraggingRemote = false, rdDragMoveTimer = null, rdPendingMove = null;
    let rdLastTap = null, rdTapTimer = null;
    let rdTwoActive = false, rdPinchStartDist = 0, rdPinchStartZoom = 1;
    let rdTwoLastDist = 0, rdTwoLastMidX = 0, rdTwoLastMidY = 0;
    let rdScrollAccum = 0, rdScrollTimer = null, rdScrollPoint = null;
    let rdLastTouchAt = 0;

    function flushRdMove() {
      rdDragMoveTimer = null;
      if (rdPendingMove) {
        const pt = rdPendingMove;
        rdPendingMove = null;
        sendAbsMouse('abs-move', { xRatio: pt.xRatio, yRatio: pt.yRatio }).catch(() => {});
      }
    }
    function flushRdScroll() {
      rdScrollTimer = null;
      if (rdScrollAccum !== 0 && rdScrollPoint) {
        const delta = Math.round(rdScrollAccum);
        const pt = rdScrollPoint;
        rdScrollAccum = 0;
        sendAbsMouse('abs-scroll', { xRatio: pt.xRatio, yRatio: pt.yRatio, delta }).catch(() => {});
      }
    }
    function fireRdClick(cx, cy, button) {
      const r = computeImageRatio(rdImg, cx, cy);
      if (!r) return;
      flashDot(document.getElementById('rdTapDot'), cx, cy, button === 'right');
      vibrate(button === 'right' ? 28 : 14);
      sendAbsMouse('abs-click', { xRatio: r.xRatio, yRatio: r.yRatio, button }).catch(() => {});
    }

    rdStage.addEventListener('touchstart', (e) => {
      e.preventDefault();
      rdLastTouchAt = Date.now();
      if (e.touches.length === 1) {
        rdTwoActive = false;
        const t = e.touches[0];
        rdStartX = rdLastX = t.clientX;
        rdStartY = rdLastY = t.clientY;
        rdStartTime = Date.now();
        rdMovedDist = 0;
        rdLongFired = false;
        rdDraggingRemote = false;
        clearTimeout(rdLongTimer);
        rdLongTimer = setTimeout(() => {
          if (rdMovedDist < 12 && !rdTwoActive) {
            rdLongFired = true;
            clearTimeout(rdTapTimer);
            rdLastTap = null;
            fireRdClick(rdStartX, rdStartY, 'right');
          }
        }, 440);
      } else if (e.touches.length >= 2) {
        clearTimeout(rdLongTimer);
        if (rdDraggingRemote) {
          rdDraggingRemote = false;
          const r = computeImageRatio(rdImg, rdLastX, rdLastY);
          if (r) sendAbsMouse('abs-up', { xRatio: r.xRatio, yRatio: r.yRatio, button: 'left' }).catch(() => {});
        }
        rdTwoActive = true;
        const t0 = e.touches[0], t1 = e.touches[1];
        rdPinchStartDist = rdTwoLastDist = Math.hypot(t1.clientX - t0.clientX, t1.clientY - t0.clientY) || 1;
        rdPinchStartZoom = rdZoom;
        rdTwoLastMidX = (t0.clientX + t1.clientX) / 2;
        rdTwoLastMidY = (t0.clientY + t1.clientY) / 2;
      }
    }, { passive: false });

    rdStage.addEventListener('touchmove', (e) => {
      e.preventDefault();
      if (e.touches.length === 1 && !rdTwoActive) {
        const t = e.touches[0];
        const dx = t.clientX - rdLastX;
        const dy = t.clientY - rdLastY;
        rdLastX = t.clientX;
        rdLastY = t.clientY;
        rdMovedDist += Math.hypot(dx, dy);
        if (rdMovedDist > 10) clearTimeout(rdLongTimer);
        if (rdLongFired) return;

        const useRemoteDrag = (rdMode === 'drag') || (rdZoom <= 1.05 && rdMode !== 'pan');
        if (useRemoteDrag) {
          if (rdMovedDist > 10) {
            if (!rdDraggingRemote) {
              rdDraggingRemote = true;
              const r0 = computeImageRatio(rdImg, rdStartX, rdStartY);
              if (r0) sendAbsMouse('abs-down', { xRatio: r0.xRatio, yRatio: r0.yRatio, button: 'left' }).catch(() => {});
            }
            const r = computeImageRatio(rdImg, t.clientX, t.clientY);
            if (r) {
              rdPendingMove = r;
              if (!rdDragMoveTimer) rdDragMoveTimer = setTimeout(flushRdMove, 32);
            }
          }
        } else if (rdZoom > 1.02) {
          rdPanX += dx;
          rdPanY += dy;
          applyRdTransform();
        }
      } else if (e.touches.length >= 2) {
        const t0 = e.touches[0], t1 = e.touches[1];
        const dist = Math.hypot(t1.clientX - t0.clientX, t1.clientY - t0.clientY) || 1;
        const midX = (t0.clientX + t1.clientX) / 2;
        const midY = (t0.clientY + t1.clientY) / 2;
        const distStep = Math.abs(dist - rdTwoLastDist);
        const totalScaleDelta = Math.abs(dist / rdPinchStartDist - 1);
        const dMidX = midX - rdTwoLastMidX;
        const dMidY = midY - rdTwoLastMidY;
        rdTwoLastDist = dist;
        rdTwoLastMidX = midX;
        rdTwoLastMidY = midY;

        if (totalScaleDelta > 0.08 || distStep > 7) {
          rdZoom = Math.max(1, Math.min(4, rdPinchStartZoom * (dist / rdPinchStartDist)));
          rdPanX += dMidX;
          rdPanY += dMidY;
          applyRdTransform();
        } else if (Math.abs(dMidY) > 2) {
          const r = computeImageRatio(rdImg, midX, midY);
          if (r) {
            rdScrollPoint = r;
            rdScrollAccum += dMidY * 5.5;
            if (!rdScrollTimer) rdScrollTimer = setTimeout(flushRdScroll, 38);
          }
        }
      }
    }, { passive: false });

    rdStage.addEventListener('touchend', (e) => {
      e.preventDefault();
      clearTimeout(rdLongTimer);
      if (e.touches.length === 0) {
        if (rdDraggingRemote) {
          rdDraggingRemote = false;
          if (rdDragMoveTimer) { clearTimeout(rdDragMoveTimer); rdDragMoveTimer = null; }
          rdPendingMove = null;
          const r = computeImageRatio(rdImg, rdLastX, rdLastY);
          if (r) sendAbsMouse('abs-up', { xRatio: r.xRatio, yRatio: r.yRatio, button: 'left' }).catch(() => {});
        } else if (!rdTwoActive && !rdLongFired && rdMovedDist < 12 && (Date.now() - rdStartTime) < 380) {
          const now = Date.now();
          const cx = rdStartX, cy = rdStartY;
          if (rdLastTap && (now - rdLastTap.t) < 260 && Math.hypot(cx - rdLastTap.x, cy - rdLastTap.y) < 34) {
            clearTimeout(rdTapTimer);
            rdLastTap = null;
            fireRdClick(cx, cy, 'double');
          } else {
            rdLastTap = { x: cx, y: cy, t: now };
            clearTimeout(rdTapTimer);
            rdTapTimer = setTimeout(() => {
              rdLastTap = null;
              fireRdClick(cx, cy, 'left');
            }, 215);
          }
        }
        rdTwoActive = false;
      }
    }, { passive: false });

    rdStage.addEventListener('click', (e) => {
      if (Date.now() - rdLastTouchAt < 700) return;
      fireRdClick(e.clientX, e.clientY, 'left');
    });
  }

  // ---- MONECT-STYLE MACRO PAD (MEDIEN, PRÄSI, BROWSER, NUMPAD, DESKTOPS) ----
  let activeMacroTab = 'media';
  const macroNames = { media: 'Medien', pres: 'Präsentation', browser: 'Browser', numpad: 'Numpad', desktops: 'Desktops' };
  document.querySelectorAll('[data-macro-tab]').forEach(btn => {
    btn.addEventListener('click', () => {
      vibrate(10);
      activeMacroTab = btn.dataset.macroTab;
      document.querySelectorAll('[data-macro-tab]').forEach(b => b.classList.toggle('active', b === btn));
      document.querySelectorAll('.macro-pane').forEach(p => p.classList.toggle('active', p.id === 'macro-' + activeMacroTab));
      const badge = document.getElementById('macroModeBadge');
      if (badge) badge.textContent = macroNames[activeMacroTab] || activeMacroTab;
    });
  });

  // Präsi Timer & Hardware Volume Keys for Slides
  let presSeconds = 0;
  let presTimerInt = null;
  let presVolKeysActive = false;
  function renderPresTimer() {
    const el = document.getElementById('presTimerVal');
    if (!el) return;
    const m = String(Math.floor(presSeconds / 60)).padStart(2, '0');
    const s = String(presSeconds % 60).padStart(2, '0');
    el.textContent = m + ':' + s;
  }
  const btnPresTimerToggle = document.getElementById('btnPresTimerToggle');
  if (btnPresTimerToggle) {
    btnPresTimerToggle.addEventListener('click', () => {
      vibrate(12);
      if (presTimerInt) {
        clearInterval(presTimerInt);
        presTimerInt = null;
        btnPresTimerToggle.textContent = '▶ Start';
      } else {
        presTimerInt = setInterval(() => { presSeconds++; renderPresTimer(); }, 1000);
        btnPresTimerToggle.textContent = '⏸ Pause';
      }
    });
  }
  const btnPresTimerReset = document.getElementById('btnPresTimerReset');
  if (btnPresTimerReset) {
    btnPresTimerReset.addEventListener('click', () => {
      vibrate(10);
      if (presTimerInt) { clearInterval(presTimerInt); presTimerInt = null; }
      presSeconds = 0;
      renderPresTimer();
      if (btnPresTimerToggle) btnPresTimerToggle.textContent = '▶ Start';
    });
  }
  const btnPresVolKeys = document.getElementById('btnPresVolKeys');
  if (btnPresVolKeys) {
    if (!isNativeAndroidApp) {
      const row = document.getElementById('presVolKeyRow');
      if (row) row.style.display = 'none';
    }
    btnPresVolKeys.addEventListener('click', () => {
      vibrate(14);
      presVolKeysActive = !presVolKeysActive;
      btnPresVolKeys.textContent = presVolKeysActive ? 'Aktiv' : 'Aus';
      btnPresVolKeys.classList.toggle('active', presVolKeysActive);
      try {
        if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.setVolumeKeyMode === 'function') {
          if (presVolKeysActive) {
            window.DeskPulseAndroid.setVolumeKeyMode('slides');
          } else {
            const pcVol = window.DeskPulseAndroid.getVolumeRockerPc && window.DeskPulseAndroid.getVolumeRockerPc();
            window.DeskPulseAndroid.setVolumeKeyMode(pcVol ? 'pc-volume' : 'off');
          }
        }
      } catch {}
      showToast(presVolKeysActive ? 'Lautstärketasten steuern jetzt Folien' : 'Folien-Tasten deaktiviert');
    });
  }

  // Browser Quick URL Opener
  const browserUrlInput = document.getElementById('browserUrlInput');
  async function openRemoteBrowserUrl() {
    if (!browserUrlInput) return;
    let url = browserUrlInput.value.trim();
    if (!url) return showToast('Bitte URL eingeben', true);
    if (!new RegExp('^https?://', 'i').test(url)) url = 'https://' + url;
    try {
      await api('/api/open-url', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ url }),
      });
      browserUrlInput.value = '';
      vibrate(16);
      showToast('URL am PC geöffnet');
    } catch (e) { showToast(e.message, true); }
  }
  const btnOpenBrowserUrl = document.getElementById('btnOpenBrowserUrl');
  if (btnOpenBrowserUrl) btnOpenBrowserUrl.addEventListener('click', openRemoteBrowserUrl);
  if (browserUrlInput) browserUrlInput.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); openRemoteBrowserUrl(); } });

  const kbTextInput = document.getElementById('kbTextInput');
  async function sendKbText() {
    const text = kbTextInput.value;
    if (!text) return;
    try {
      await api('/api/keyboard', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ text }) });
      kbTextInput.value = '';
      vibrate(15);
    } catch (e) { showToast(e.message, true); }
  }
  document.getElementById('btnKbSend').addEventListener('click', sendKbText);
  kbTextInput.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); sendKbText(); } });
  document.querySelectorAll('[data-key]').forEach(btn => {
    btn.addEventListener('click', () => {
      vibrate(12);
      api('/api/keyboard', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ key: btn.dataset.key }) }).catch(e => showToast(e.message, true));
    });
  });

  // ---- APPS & WINDOWS ----
  async function loadAppsAndWindows() {
    try {
      const d = await api('/api/apps');
      const grid = document.getElementById('pinnedAppsGrid');
      grid.innerHTML = '';
      (d.pinned || []).forEach(app => {
        const b = document.createElement('button');
        b.className = 'app-tile';
        b.innerHTML = '<span>🚀</span><span></span>';
        b.children[1].textContent = app.name;
        b.addEventListener('click', async () => {
          vibrate(18);
          await api('/api/launch-app', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ path: app.path }) });
          showToast('Starte ' + app.name);
          setTimeout(loadAppsAndWindows, 1200);
        });
        grid.appendChild(b);
      });
      if (!grid.children.length) grid.innerHTML = '<div class="muted" style="grid-column:1/-1;text-align:center">Keine angehefteten Apps.</div>';

      const wList = document.getElementById('runningWinList');
      const wins = Array.isArray(d.windows) ? d.windows : (Array.isArray(d.running) ? d.running : []);
      document.getElementById('winCountBadge').textContent = String(wins.length);
      wList.innerHTML = '';
      wins.forEach(w => {
        const row = document.createElement('div');
        row.className = 'file-item';
        const meta = document.createElement('div');
        meta.className = 'file-meta';
        meta.innerHTML = '<div class="file-name"></div><div class="file-sub"></div>';
        meta.querySelector('.file-name').textContent = w.title;
        meta.querySelector('.file-sub').textContent = w.name;
        const fBtn = document.createElement('button');
        fBtn.className = 'btn-mini'; fBtn.textContent = 'Fokus';
        fBtn.addEventListener('click', async () => {
          vibrate(14);
          await api('/api/focus-window', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ hwnd: w.hwnd }) });
          showToast('Aktiviert: ' + w.name);
        });
        const cBtn = document.createElement('button');
        cBtn.className = 'btn-mini danger'; cBtn.textContent = '×';
        cBtn.addEventListener('click', async () => {
          vibrate(18);
          await api('/api/close-window', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ hwnd: w.hwnd }) });
          row.remove();
          showToast('Geschlossen: ' + w.name);
        });
        row.appendChild(meta); row.appendChild(fBtn); row.appendChild(cBtn);
        wList.appendChild(row);
      });
      if (!wins.length) wList.innerHTML = '<div class="muted" style="text-align:center;padding:10px 0">Keine offenen Fenster erkannt.</div>';
    } catch (e) { showToast(e.message, true); }
  }
  document.getElementById('btnRefreshApps').addEventListener('click', loadAppsAndWindows);

  // ---- REMOTE PC TASK-MANAGER ----
  let taskSort = 'cpu';
  let taskAutoRefresh = false;
  let taskSearchTimer = null;
  let pendingKillPid = 0;
  let pendingKillTimer = null;

  async function loadTasks(silent) {
    if (!features.remoteControl) return;
    const listEl = document.getElementById('taskList');
    const badgeEl = document.getElementById('taskCountBadge');
    const searchEl = document.getElementById('taskSearchInput');
    if (!listEl) return;
    const q = searchEl ? searchEl.value.trim() : '';
    try {
      const params = new URLSearchParams({ sort: taskSort, limit: '60' });
      if (q) params.set('q', q);
      const res = await api('/api/tasks?' + params.toString());
      const tasks = Array.isArray(res.tasks) ? res.tasks : (Array.isArray(res.processes) ? res.processes : []);
      if (badgeEl) badgeEl.textContent = String(tasks.length);
      listEl.innerHTML = '';
      if (!tasks.length) {
        listEl.innerHTML = '<div class="muted" style="text-align:center;padding:10px 0">Keine Prozesse gefunden.</div>';
        return;
      }
      tasks.forEach(t => {
        const pid = Number(t.pid) || 0;
        const cpuVal = typeof t.cpuPercent === 'number' ? t.cpuPercent : (typeof t.cpu === 'number' ? t.cpu : 0);
        const ramVal = typeof t.ramMb === 'number' ? t.ramMb : (typeof t.memMb === 'number' ? t.memMb : (typeof t.memoryMb === 'number' ? t.memoryMb : (typeof t.workingSetMb === 'number' ? t.workingSetMb : 0)));
        const winTitle = t.windowTitle || t.title || '';
        const hasWin = Boolean(t.hasWindow || t.hwnd || winTitle);
        const isProtected = Boolean(t.protected || t.isSystem);

        const row = document.createElement('div');
        row.className = 'file-item';
        const meta = document.createElement('div');
        meta.className = 'file-meta';
        const nm = document.createElement('div');
        nm.className = 'file-name';
        nm.textContent = t.name || ('PID ' + pid);
        const sub = document.createElement('div');
        sub.className = 'file-sub';
        sub.textContent = 'PID ' + pid + (winTitle ? (' · ' + winTitle) : '');
        const badges = document.createElement('div');
        badges.className = 'task-badges';
        const cpuPill = document.createElement('span');
        cpuPill.className = 't-pill' + (cpuVal >= 25 ? ' hot' : '');
        cpuPill.textContent = 'CPU ' + Number(cpuVal || 0).toFixed(1) + '%';
        const ramPill = document.createElement('span');
        ramPill.className = 't-pill ram';
        ramPill.textContent = Math.round(Number(ramVal || 0)) + ' MB';
        badges.appendChild(cpuPill);
        badges.appendChild(ramPill);
        meta.appendChild(nm);
        meta.appendChild(sub);
        meta.appendChild(badges);
        row.appendChild(meta);

        const acts = document.createElement('div');
        acts.className = 'fs-actions';
        if (hasWin) {
          const fBtn = document.createElement('button');
          fBtn.type = 'button';
          fBtn.className = 'btn-mini';
          fBtn.textContent = 'Fokus';
          fBtn.addEventListener('click', async () => {
            vibrate(14);
            try {
              await api('/api/tasks/focus', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ pid, hwnd: Number(t.hwnd) || 0 }),
              });
              showToast('Fokus: ' + (t.name || pid));
            } catch (e) { showToast(e.message, true); }
          });
          acts.appendChild(fBtn);
        }

        const kBtn = document.createElement('button');
        kBtn.type = 'button';
        kBtn.className = 'btn-mini danger';
        if (isProtected) {
          kBtn.disabled = true;
          kBtn.textContent = '🛡️';
          kBtn.title = 'Geschützter Systemprozess';
        } else {
          kBtn.textContent = (pendingKillPid === pid) ? 'Sicher?' : 'Beenden';
          kBtn.addEventListener('click', async () => {
            if (pendingKillPid !== pid) {
              pendingKillPid = pid;
              clearTimeout(pendingKillTimer);
              kBtn.textContent = 'Sicher?';
              vibrate(20);
              showToast('Nochmal tippen zum Beenden: ' + (t.name || pid), true);
              pendingKillTimer = setTimeout(() => {
                if (pendingKillPid === pid) {
                  pendingKillPid = 0;
                  kBtn.textContent = 'Beenden';
                }
              }, 3500);
              return;
            }
            pendingKillPid = 0;
            clearTimeout(pendingKillTimer);
            vibrate(28);
            try {
              await api('/api/tasks/kill', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ pid, force: true }),
              });
              row.remove();
              showToast('Beendet: ' + (t.name || ('PID ' + pid)));
              setTimeout(() => loadTasks(true), 600);
            } catch (e) {
              kBtn.textContent = 'Beenden';
              showToast(e.message, true);
            }
          });
        }
        acts.appendChild(kBtn);
        row.appendChild(acts);
        listEl.appendChild(row);
      });
    } catch (e) {
      if (!silent) showToast(e.message, true);
      listEl.innerHTML = '<div class="muted" style="text-align:center;padding:10px 0">Fehler beim Laden: ' + e.message + '</div>';
    }
  }
  const btnRefreshTasks = document.getElementById('btnRefreshTasks');
  if (btnRefreshTasks) btnRefreshTasks.addEventListener('click', () => { vibrate(12); loadTasks(false); });
  const btnTaskAutoRefresh = document.getElementById('btnTaskAutoRefresh');
  if (btnTaskAutoRefresh) {
    btnTaskAutoRefresh.addEventListener('click', () => {
      vibrate(10);
      taskAutoRefresh = !taskAutoRefresh;
      btnTaskAutoRefresh.classList.toggle('active', taskAutoRefresh);
      btnTaskAutoRefresh.textContent = taskAutoRefresh ? '🔄 Auto An' : '🔄 Auto';
      if (taskAutoRefresh) loadTasks(true);
    });
  }
  document.querySelectorAll('[data-task-sort]').forEach(btn => {
    btn.addEventListener('click', () => {
      vibrate(10);
      taskSort = btn.dataset.taskSort;
      document.querySelectorAll('[data-task-sort]').forEach(b => b.classList.toggle('active', b === btn));
      loadTasks(false);
    });
  });
  const taskSearchInput = document.getElementById('taskSearchInput');
  if (taskSearchInput) {
    taskSearchInput.addEventListener('input', () => {
      clearTimeout(taskSearchTimer);
      taskSearchTimer = setTimeout(() => loadTasks(true), 280);
    });
  }
  setInterval(() => {
    if (taskAutoRefresh && activeTab === 'apps' && !document.hidden) loadTasks(true);
  }, 4000);

  // ---- REMOTE PC FILE EXPLORER & IMAGE LIGHTBOX ----
  let fsRootsLoaded = false;
  let fsCurrentPath = '';
  let fsParentPath = '';
  let fsSort = 'name';
  let fsFilterTimer = null;
  let lbDownloadUrl = '';
  let lbDownloadName = '';
  let lbDownloadMime = '';

  const imgLightbox = document.getElementById('imgLightbox');
  const imgLbImg = document.getElementById('imgLbImg');
  const imgLbName = document.getElementById('imgLbName');

  function triggerFileDownload(relUrl, fileName, mimeType) {
    try {
      if (isNativeAndroidApp && window.DeskPulseAndroid && typeof window.DeskPulseAndroid.downloadFile === 'function') {
        window.DeskPulseAndroid.downloadFile(relUrl, fileName || 'datei', mimeType || 'application/octet-stream');
        showToast('Download gestartet: ' + (fileName || 'Datei'));
        return;
      }
    } catch {}
    const a = document.createElement('a');
    a.href = relUrl;
    if (fileName) a.setAttribute('download', fileName);
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
  }

  function openImageLightbox(urlInline, urlDownload, fileName, mimeType) {
    if (!imgLightbox || !imgLbImg) return;
    lbDownloadUrl = urlDownload;
    lbDownloadName = fileName || 'bild.jpg';
    lbDownloadMime = mimeType || 'image/jpeg';
    if (imgLbName) imgLbName.textContent = lbDownloadName;
    imgLbImg.src = urlInline;
    imgLightbox.classList.add('show');
  }
  function closeImageLightbox() {
    if (!imgLightbox) return;
    imgLightbox.classList.remove('show');
    if (imgLbImg) imgLbImg.src = '';
  }
  const imgLbClose = document.getElementById('imgLbClose');
  if (imgLbClose) imgLbClose.addEventListener('click', closeImageLightbox);
  const imgLbDownload = document.getElementById('imgLbDownload');
  if (imgLbDownload) imgLbDownload.addEventListener('click', () => { vibrate(14); triggerFileDownload(lbDownloadUrl, lbDownloadName, lbDownloadMime); });
  if (imgLightbox) imgLightbox.addEventListener('click', (e) => { if (e.target === imgLightbox) closeImageLightbox(); });

  function isImageFilename(name) {
    const lower = String(name || '').toLowerCase();
    return lower.endsWith('.png') || lower.endsWith('.jpg') || lower.endsWith('.jpeg') || lower.endsWith('.gif') || lower.endsWith('.webp') || lower.endsWith('.bmp') || lower.endsWith('.svg');
  }
  function getFileIcon(name) {
    const l = String(name || '').toLowerCase();
    if (isImageFilename(l)) return '🖼️';
    if (l.endsWith('.mp4') || l.endsWith('.mkv') || l.endsWith('.mov') || l.endsWith('.webm') || l.endsWith('.avi')) return '🎬';
    if (l.endsWith('.mp3') || l.endsWith('.wav') || l.endsWith('.flac') || l.endsWith('.ogg')) return '🎵';
    if (l.endsWith('.zip') || l.endsWith('.rar') || l.endsWith('.7z') || l.endsWith('.tar') || l.endsWith('.gz')) return '📦';
    if (l.endsWith('.pdf')) return '📕';
    if (l.endsWith('.doc') || l.endsWith('.docx') || l.endsWith('.txt') || l.endsWith('.md')) return '📝';
    if (l.endsWith('.xls') || l.endsWith('.xlsx') || l.endsWith('.csv')) return '📊';
    if (l.endsWith('.ppt') || l.endsWith('.pptx')) return '📽️';
    if (l.endsWith('.exe') || l.endsWith('.msi')) return '⚙️';
    return '📄';
  }

  function renderFsBreadcrumbs(curPath) {
    const wrap = document.getElementById('fsBreadcrumb');
    if (!wrap) return;
    wrap.innerHTML = '';
    if (!curPath) {
      wrap.innerHTML = '<span class="muted">Kein Ordner gewählt</span>';
      return;
    }
    const bs = String.fromCharCode(92);
    const norm = curPath.replace(new RegExp('/', 'g'), bs);
    const rawParts = norm.split(bs).filter(Boolean);
    let acc = '';
    rawParts.forEach((part, idx) => {
      if (idx === 0 && part.endsWith(':')) {
        acc = part + bs;
      } else if (idx === 0) {
        acc = part;
      } else {
        acc = acc.endsWith(bs) ? (acc + part) : (acc + bs + part);
      }
      if (idx > 0) {
        const sep = document.createElement('span');
        sep.className = 'fs-sep';
        sep.textContent = '›';
        wrap.appendChild(sep);
      }
      const target = acc;
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'fs-crumb';
      b.textContent = part;
      b.addEventListener('click', () => { vibrate(10); loadFsList(target); });
      wrap.appendChild(b);
    });
    wrap.scrollLeft = wrap.scrollWidth;
  }

  async function loadFsRoots() {
    if (!features.fileDrop) return;
    const qWrap = document.getElementById('fsQuickChips');
    const dWrap = document.getElementById('fsDriveChips');
    if (!qWrap || !dWrap) return;
    try {
      const res = await api('/api/fs/roots');
      const allRoots = Array.isArray(res.roots) ? res.roots : [];
      const quick = Array.isArray(res.quick) ? res.quick : (Array.isArray(res.folders) ? res.folders : (Array.isArray(res.shortcuts) ? res.shortcuts : allRoots.filter(r => r.kind !== 'drive')));
      const drives = Array.isArray(res.drives) ? res.drives : allRoots.filter(r => r.kind === 'drive');
      qWrap.innerHTML = '';
      quick.forEach(item => {
        const b = document.createElement('button');
        b.type = 'button';
        b.className = 'chip' + (fsCurrentPath && item.path && fsCurrentPath.toLowerCase() === item.path.toLowerCase() ? ' active' : '');
        b.textContent = (item.icon ? (item.icon + ' ') : '📁 ') + (item.label || item.name || item.id);
        b.addEventListener('click', () => { vibrate(12); loadFsList(item.path); });
        qWrap.appendChild(b);
      });
      dWrap.innerHTML = '';
      drives.forEach(drv => {
        const b = document.createElement('button');
        b.type = 'button';
        const dPath = drv.path || (drv.letter ? (drv.letter + ':' + String.fromCharCode(92)) : '');
        b.className = 'chip' + (fsCurrentPath && dPath && fsCurrentPath.toLowerCase() === dPath.toLowerCase() ? ' active' : '');
        let freeTxt = '';
        if (typeof drv.freeGb === 'number') freeTxt = ' · ' + drv.freeGb.toFixed(0) + ' GB frei';
        else if (typeof drv.freeBytes === 'number' && drv.freeBytes > 0) freeTxt = ' · ' + Math.round(drv.freeBytes / 1073741824) + ' GB frei';
        b.textContent = '💾 ' + (drv.label || drv.name || drv.letter || dPath) + freeTxt;
        b.addEventListener('click', () => { vibrate(12); loadFsList(dPath); });
        dWrap.appendChild(b);
      });
      fsRootsLoaded = true;
      if (!fsCurrentPath && quick.length && quick[0].path) {
        loadFsList(quick[0].path);
      } else if (!fsCurrentPath && drives.length) {
        const firstDrv = drives[0].path || (drives[0].letter ? (drives[0].letter + ':' + String.fromCharCode(92)) : '');
        if (firstDrv) loadFsList(firstDrv);
      }
    } catch (e) {
      qWrap.innerHTML = '<span class="muted">Roots Fehler: ' + e.message + '</span>';
    }
  }

  async function loadFsList(dirPath) {
    if (!features.fileDrop) return;
    const listEl = document.getElementById('fsEntryList');
    const upBtn = document.getElementById('btnFsUp');
    const countBadge = document.getElementById('fsCountBadge');
    const filterEl = document.getElementById('fsFilterInput');
    if (!listEl) return;
    const q = filterEl ? filterEl.value.trim() : '';
    listEl.innerHTML = '<div class="muted" style="text-align:center;padding:12px 0">Lade Ordner…</div>';
    try {
      const params = new URLSearchParams({ path: dirPath || '', sort: fsSort });
      if (q) params.set('q', q);
      const res = await api('/api/fs/list?' + params.toString());
      fsCurrentPath = res.path || dirPath || '';
      fsParentPath = res.parent || res.parentPath || '';
      if (upBtn) upBtn.disabled = !fsParentPath;
      renderFsBreadcrumbs(fsCurrentPath);

      const entries = Array.isArray(res.entries) ? res.entries : (Array.isArray(res.items) ? res.items : []);
      if (countBadge) countBadge.textContent = String(entries.length);
      listEl.innerHTML = '';
      if (!entries.length) {
        listEl.innerHTML = '<div class="muted" style="text-align:center;padding:12px 0">Ordner ist leer.</div>';
        return;
      }

      entries.forEach(entry => {
        const isDir = Boolean(entry.isDir || entry.isDirectory || entry.type === 'dir' || entry.type === 'directory');
        const row = document.createElement('div');
        row.className = 'file-item' + (isDir ? ' fs-row-dir' : '');
        const meta = document.createElement('div');
        meta.className = 'file-meta';
        const nm = document.createElement('div');
        nm.className = 'file-name';
        nm.textContent = (isDir ? '📁 ' : (getFileIcon(entry.name) + ' ')) + (entry.name || '');
        const sub = document.createElement('div');
        sub.className = 'file-sub';
        const mtimeVal = entry.mtimeMs || entry.mtime || entry.modifiedAt;
        const dtStr = mtimeVal ? new Date(mtimeVal).toLocaleDateString('de-DE') : '';
        sub.textContent = isDir ? (dtStr || 'Ordner') : (formatSize(Number(entry.size) || 0) + (dtStr ? (' · ' + dtStr) : ''));
        meta.appendChild(nm);
        meta.appendChild(sub);
        row.appendChild(meta);

        if (isDir) {
          const arrow = document.createElement('span');
          arrow.className = 'muted';
          arrow.textContent = '›';
          arrow.style.fontSize = '18px';
          arrow.style.padding = '0 4px';
          row.appendChild(arrow);
          row.addEventListener('click', () => { vibrate(10); loadFsList(entry.path); });
        } else {
          const acts = document.createElement('div');
          acts.className = 'fs-actions';
          const dlUrl = '/api/fs/download?token=' + encodeURIComponent(TOKEN) + '&path=' + encodeURIComponent(entry.path);
          if (isImageFilename(entry.name)) {
            const viewBtn = document.createElement('button');
            viewBtn.type = 'button';
            viewBtn.className = 'btn-mini';
            viewBtn.textContent = '👁️';
            viewBtn.title = 'Vorschau';
            viewBtn.addEventListener('click', () => {
              vibrate(10);
              openImageLightbox(dlUrl + '&inline=1', dlUrl, entry.name, entry.mimeType || 'image/jpeg');
            });
            acts.appendChild(viewBtn);
          }
          const dlBtn = document.createElement('button');
          dlBtn.type = 'button';
          dlBtn.className = 'btn-mini';
          dlBtn.textContent = '⬇ Laden';
          dlBtn.addEventListener('click', () => {
            vibrate(14);
            triggerFileDownload(dlUrl, entry.name, entry.mimeType || 'application/octet-stream');
          });
          acts.appendChild(dlBtn);

          if (features.remoteControl) {
            const openBtn = document.createElement('button');
            openBtn.type = 'button';
            openBtn.className = 'btn-mini';
            openBtn.textContent = '▶ PC';
            openBtn.addEventListener('click', async () => {
              vibrate(14);
              try {
                await api('/api/fs/open', {
                  method: 'POST',
                  headers: { 'Content-Type': 'application/json' },
                  body: JSON.stringify({ path: entry.path, reveal: false }),
                });
                showToast('Am PC geöffnet: ' + entry.name);
              } catch (e) { showToast(e.message, true); }
            });
            acts.appendChild(openBtn);
          }
          row.appendChild(acts);
        }
        listEl.appendChild(row);
      });
    } catch (e) {
      listEl.innerHTML = '<div class="muted" style="text-align:center;padding:12px 0">Fehler: ' + e.message + '</div>';
    }
  }

  function ensureFsLoaded() {
    if (!fsRootsLoaded) loadFsRoots();
  }
  const btnFsUp = document.getElementById('btnFsUp');
  if (btnFsUp) btnFsUp.addEventListener('click', () => { if (fsParentPath) { vibrate(10); loadFsList(fsParentPath); } });
  const btnFsRefresh = document.getElementById('btnFsRefresh');
  if (btnFsRefresh) btnFsRefresh.addEventListener('click', () => { vibrate(10); loadFsRoots(); if (fsCurrentPath) loadFsList(fsCurrentPath); });
  const fsFilterInput = document.getElementById('fsFilterInput');
  if (fsFilterInput) {
    fsFilterInput.addEventListener('input', () => {
      clearTimeout(fsFilterTimer);
      fsFilterTimer = setTimeout(() => { if (fsCurrentPath) loadFsList(fsCurrentPath); }, 260);
    });
  }
  document.querySelectorAll('[data-fs-sort]').forEach(btn => {
    btn.addEventListener('click', () => {
      vibrate(10);
      fsSort = btn.dataset.fsSort;
      document.querySelectorAll('[data-fs-sort]').forEach(b => b.classList.toggle('active', b === btn));
      if (fsCurrentPath) loadFsList(fsCurrentPath);
    });
  });

  // ---- ANDROID HARDWARE BACK & PRESENTATION SLIDE HOOKS ----
  window.__dpOnAndroidBack = () => {
    if (imgLightbox && imgLightbox.classList.contains('show')) {
      closeImageLightbox();
      return true;
    }
    if (rdOpen) {
      closeRdOverlay();
      return true;
    }
    if (activeTab === 'files' && fsParentPath) {
      loadFsList(fsParentPath);
      return true;
    }
    return false;
  };

  window.__dpOnSlideKey = (dir) => {
    const isNext = (dir === 'next' || dir === 'right' || dir === 'forward' || Number(dir) > 0);
    const key = isNext ? 'right' : 'left';
    vibrate(14);
    api('/api/keyboard', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ key }),
    }).catch(() => {});
    showToast(isNext ? '▶ Nächste Folie' : '◀ Vorherige Folie');
    return true;
  };

  // ---- CLIPBOARD & FILES ----
  function renderPcClipboard(text, updatedAt) {
    currentPcClipboard = text || '';
    const box = document.getElementById('pcClipBox');
    box.textContent = currentPcClipboard || 'PC-Zwischenablage ist leer.';
    box.classList.toggle('empty', !currentPcClipboard);
    if (updatedAt) document.getElementById('clipUpdated').textContent = new Date(updatedAt).toLocaleTimeString('de-DE', { hour:'2-digit', minute:'2-digit' });
  }
  async function refreshClipboard() {
    if (!features.clipboardSync) return;
    try { const d = await api('/api/clipboard'); renderPcClipboard(d.text, d.updatedAt); } catch {}
  }
  async function copyTextFallback(text) {
    if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.copyClipboard === 'function') {
      try { if (window.DeskPulseAndroid.copyClipboard(text) !== false) return true; } catch {}
    }
    if (navigator.clipboard && navigator.clipboard.writeText) {
      try { await navigator.clipboard.writeText(text); return true; } catch {}
    }
    const ta = document.createElement('textarea');
    ta.value = text; ta.style.position = 'fixed'; ta.style.opacity = '0';
    document.body.appendChild(ta); ta.select();
    let ok = false; try { ok = document.execCommand('copy'); } catch {}
    document.body.removeChild(ta);
    return ok;
  }
  document.getElementById('btnCopyPcClip').addEventListener('click', async () => {
    if (!currentPcClipboard) return showToast('Zwischenablage ist leer', true);
    const ok = await copyTextFallback(currentPcClipboard);
    vibrate(18);
    showToast(ok ? 'Kopiert!' : 'Kopieren fehlgeschlagen', !ok);
  });
  document.getElementById('btnRefreshClip').addEventListener('click', refreshClipboard);
  document.getElementById('btnPastePhone').addEventListener('click', async () => {
    try {
      if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.readClipboard === 'function') {
        document.getElementById('phoneClipInput').value = window.DeskPulseAndroid.readClipboard() || '';
        return showToast('Eingefügt');
      }
      if (navigator.clipboard && navigator.clipboard.readText) {
        document.getElementById('phoneClipInput').value = await navigator.clipboard.readText();
        return showToast('Eingefügt');
      }
    } catch {}
    showToast('Bitte im Feld lange tippen → Einfügen', true);
  });
  document.getElementById('btnSendClip').addEventListener('click', async () => {
    const text = document.getElementById('phoneClipInput').value;
    if (!text) return showToast('Bitte Text eingeben', true);
    try {
      await api('/api/clipboard', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ text, deviceId, deviceName: deviceNameInput.value.trim() }) });
      vibrate(20);
      showToast('An PC gesendet');
    } catch (e) { showToast(e.message, true); }
  });

  function formatSize(bytes) {
    if (bytes < 1024) return bytes + ' B';
    if (bytes < 1048576) return (bytes / 1024).toFixed(1) + ' KB';
    if (bytes < 1073741824) return (bytes / 1048576).toFixed(2) + ' MB';
    return (bytes / 1073741824).toFixed(2) + ' GB';
  }
  function renderPcFiles(files) {
    const list = document.getElementById('pcFilesList');
    if (!files || !files.length) {
      list.innerHTML = '<div class="muted" style="text-align:center;padding:10px 0">Keine Dateien vom PC freigegeben.</div>';
      return;
    }
    list.innerHTML = '';
    files.forEach(f => {
      const row = document.createElement('div'); row.className = 'file-item';
      row.innerHTML = '<div class="file-meta"><div class="file-name"></div><div class="file-sub"></div></div>';
      row.querySelector('.file-name').textContent = f.name;
      row.querySelector('.file-sub').textContent = formatSize(f.size);
      const dlUrl = '/api/download/' + encodeURIComponent(f.id) + '?token=' + encodeURIComponent(TOKEN);
      const dl = document.createElement('a');
      dl.className = 'btn-mini'; dl.textContent = '⬇ Laden';
      dl.href = dlUrl;
      dl.setAttribute('download', f.name);
      dl.addEventListener('click', (ev) => {
        if (isNativeAndroidApp && window.DeskPulseAndroid && typeof window.DeskPulseAndroid.downloadFile === 'function') {
          ev.preventDefault();
          vibrate(14);
          triggerFileDownload(dlUrl, f.name, 'application/octet-stream');
        }
      });
      row.appendChild(dl);
      list.appendChild(row);
    });
  }
  async function refreshPcFiles() {
    if (!features.fileDrop) return;
    try { const d = await api('/api/pc-files'); renderPcFiles(d.files || []); } catch {}
  }
  function uploadSingleFile(file) {
    return new Promise((resolve, reject) => {
      if (file.size > 50 * 1024 * 1024) return reject(new Error(file.name + ' > 50 MB'));
      const wrap = document.getElementById('uploadProgressWrap');
      wrap.classList.add('show');
      document.getElementById('uploadProgressLabel').textContent = 'Sende: ' + file.name;
      const xhr = new XMLHttpRequest();
      xhr.open('POST', '/api/upload', true);
      xhr.setRequestHeader('X-DP-Token', TOKEN);
      xhr.setRequestHeader('X-File-Name', encodeURIComponent(file.name || ('foto_' + Date.now() + '.jpg')));
      xhr.setRequestHeader('X-Device-Name', encodeURIComponent(deviceNameInput.value.trim() || defaultDeviceName()));
      xhr.setRequestHeader('Content-Type', file.type || 'application/octet-stream');
      xhr.upload.onprogress = (ev) => {
        if (ev.lengthComputable) {
          const p = Math.round((ev.loaded / ev.total) * 100);
          document.getElementById('uploadProgressPct').textContent = p + '%';
          document.getElementById('uploadProgressFill').style.width = p + '%';
        }
      };
      xhr.onload = () => {
        try {
          const res = JSON.parse(xhr.responseText || '{}');
          if (xhr.status >= 200 && xhr.status < 300 && res.ok) resolve(res.file);
          else reject(new Error(res.error || ('Fehler ' + xhr.status)));
        } catch { reject(new Error('Ungültige Antwort')); }
      };
      xhr.onerror = () => reject(new Error('Netzwerkfehler'));
      xhr.send(file);
    });
  }
  async function handleFiles(fileList) {
    const files = Array.from(fileList || []);
    if (!files.length) return;
    const ul = document.getElementById('uploadedList');
    let okCount = 0;
    for (const file of files) {
      try {
        const saved = await uploadSingleFile(file);
        okCount++;
        const item = document.createElement('div');
        item.className = 'file-item';
        item.innerHTML = '<div class="file-meta"><div class="file-name"></div><div class="file-sub"></div></div><span class="badge ok">Gesendet</span>';
        item.querySelector('.file-name').textContent = saved.name;
        item.querySelector('.file-sub').textContent = formatSize(saved.size) + ' • auf PC gespeichert';
        ul.prepend(item);
      } catch (e) { showToast(e.message, true); }
    }
    setTimeout(() => document.getElementById('uploadProgressWrap').classList.remove('show'), 800);
    if (okCount > 0) { vibrate([20, 40, 20]); showToast(okCount + ' Datei(en) gesendet!'); }
  }
  const inputFiles = document.getElementById('inputFiles');
  const inputCamera = document.getElementById('inputCamera');
  document.getElementById('btnPickFiles').addEventListener('click', () => inputFiles.click());
  document.getElementById('btnTakePhoto').addEventListener('click', () => inputCamera.click());
  inputFiles.addEventListener('change', () => { handleFiles(inputFiles.files); inputFiles.value = ''; });
  inputCamera.addEventListener('change', () => { handleFiles(inputCamera.files); inputCamera.value = ''; });
  document.getElementById('btnRefreshFiles').addEventListener('click', refreshPcFiles);

  // ---- MOBILE AI (APRIL BRAIN 2.0) & NOTIFY & STATUS ----
  const aiLog = document.getElementById('aiLog');
  const aiPromptInput = document.getElementById('aiPromptInput');
  const btnAiScreenVision = document.getElementById('btnAiScreenVision');
  const btnAiVoice = document.getElementById('btnAiVoice');
  const aprilMemDrawer = document.getElementById('aprilMemDrawer');
  const aprilMemList = document.getElementById('aprilMemList');
  const aprilMemInput = document.getElementById('aprilMemInput');
  const btnAprilMemToggle = document.getElementById('btnAprilMemToggle');
  const aprilMemCountBadge = document.getElementById('aprilMemCountBadge');
  let aiIncludeScreen = true;
  let aprilRecognition = null;
  let aprilHistoryLoaded = false;

  if (btnAiScreenVision) {
    btnAiScreenVision.addEventListener('click', () => {
      aiIncludeScreen = !aiIncludeScreen;
      btnAiScreenVision.classList.toggle('active', aiIncludeScreen);
      btnAiScreenVision.textContent = aiIncludeScreen ? '👁️ PC-Screen' : '👁️ Aus';
      showToast(aiIncludeScreen ? 'KI sieht deinen PC-Bildschirm' : 'Bildschirm-Vision pausiert');
    });
  }

  function isSpokenHangup(text) {
    const t = String(text || '').toLowerCase().replace(/[.!?,;:]+/g, ' ').replace(/\s+/g, ' ').trim();
    if (!t) return false;
    if (/\b(?:auflegen|call\s+beenden|anruf\s+beenden|gespr(?:ä|ae)ch\s+beenden|hang\s*up|tsch(?:ü|ue)ss\s+april)\b/.test(t)) {
      return true;
    }
    if (/\bleg\s+(?:(?:bitte|mal|schnell|jetzt|sofort|einfach)\s+)*(?:(?:den\s+anruf|das\s+telefon)\s+)?auf\b/.test(t)) {
      return true;
    }
    if (/^(?:(?:hey|ok|okay|hi)\s+)?(?:april\s+)?mach\s+(?:(?:bitte|mal|einfach|jetzt|sofort|dich)\s+)*aus$/.test(t)) {
      return true;
    }
    return false;
  }

  function stopMobileAprilSpeech(showHangupToast) {
    if (aprilRecognition) {
      const rec = aprilRecognition;
      aprilRecognition = null;
      try { rec.abort(); } catch { try { rec.stop(); } catch {} }
    }
    if (btnAiVoice) btnAiVoice.classList.remove('listening');
    try {
      if (window.speechSynthesis && typeof window.speechSynthesis.cancel === 'function') {
        window.speechSynthesis.cancel();
      }
    } catch {}
    if (showHangupToast) {
      vibrate(18);
      showToast('📵 Aufgelegt');
    }
  }

  function formatAprilActionPill(item) {
    if (!item) return null;
    if (typeof item === 'string') {
      const label = item.trim();
      if (!label) return null;
      const isEnd = /end_call|aufgelegt|auflegen/i.test(label);
      return { label, endCall: isEnd, isErr: false };
    }
    if (typeof item !== 'object') return null;
    const rawLabel = (item.label || item.text || item.title || '').toString().trim();
    const t = String(item.type || item.action || item.name || '').trim().toLowerCase();
    const val = item.value !== undefined && item.value !== null ? String(item.value).trim() : '';
    const isErr = item.ok === false;
    if (t === 'end_call') {
      return { label: rawLabel || '📵 Aufgelegt', endCall: true, isErr };
    }
    if (rawLabel) {
      return { label: rawLabel, endCall: /end_call|aufgelegt/i.test(t), isErr };
    }
    if (!t) return null;
    const map = {
      set_timer: '⏱️ Timer' + (val ? ' ' + val : ''),
      timer: '⏱️ Timer' + (val ? ' ' + val : ''),
      cancel_timer: '⏱️ Timer aus',
      set_volume: '🔊 Lautstärke' + (val ? ' ' + val + '%' : ''),
      volume: '🔊 Lautstärke' + (val ? ' ' + val + '%' : ''),
      mute: '🔇 Stumm',
      unmute: '🔊 Ton an',
      media_play_pause: '⏯️ Medien',
      media_next: '⏭️ Nächster Titel',
      media_prev: '⏮️ Vorheriger Titel',
      media: '🎵 Medien' + (val ? ': ' + val : ''),
      screenshot: '📸 Screenshot',
      clip: '🎬 Clip erstellt',
      create_clip: '🎬 Clip erstellt',
      save_clip: '🎬 Clip gespeichert',
      clean_desktop: '🧹 Desktop Clean',
      sort_desktop: '🧹 Desktop sortiert',
      desktop_clean: '🧹 Desktop Clean',
      gaming_mode: '🎮 Gaming-Modus',
      set_theme: '🎨 Theme' + (val ? ': ' + val : ''),
      theme: '🎨 Theme' + (val ? ': ' + val : ''),
      launch_app: '🚀 App' + (val ? ': ' + val : ''),
      open_app: '🚀 App' + (val ? ': ' + val : ''),
      open_url: '🌐 Link geöffnet',
      pc_status: '📊 PC-Status',
      status: '📊 PC-Status',
      lock: '🔒 PC gesperrt',
      sleep: '💤 Energiesparmodus',
      shutdown: '⏻ Herunterfahren',
      remember: '🧠 Gemerkt',
      save_memory: '🧠 Gemerkt',
      set_brightness: '☀️ Helligkeit' + (val ? ' ' + val + '%' : ''),
    };
    const label = map[t] || ('⚡ ' + t.replace(/_/g, ' ') + (val ? ': ' + val : ''));
    return { label, endCall: false, isErr };
  }

  function extractAprilPills(res) {
    if (!res || typeof res !== 'object') return [];
    let raw = [];
    if (Array.isArray(res.executedPills) && res.executedPills.length > 0) {
      raw = res.executedPills;
    } else if (Array.isArray(res.actions) && res.actions.length > 0) {
      raw = res.actions;
    } else if (res.action) {
      raw = [res.action];
    }
    return raw.map(formatAprilActionPill).filter(Boolean);
  }

  function responseHasEndCall(res) {
    if (!res || typeof res !== 'object') return false;
    if (res.endCall === true) return true;
    if (res.action && String(res.action.type || res.action.action || '').toLowerCase() === 'end_call') return true;
    if (Array.isArray(res.actions) && res.actions.some(a => a && String(a.type || a.action || '').toLowerCase() === 'end_call')) return true;
    if (Array.isArray(res.executedPills) && res.executedPills.some(p => {
      if (typeof p === 'string') return /\bend_call\b/i.test(p);
      return p && String(p.type || p.action || '').toLowerCase() === 'end_call';
    })) return true;
    return false;
  }

  function createAprilBotBubble(answerText, pills) {
    const div = document.createElement('div');
    div.className = 'ai-msg bot';
    const meta = document.createElement('div');
    meta.className = 'ai-msg-meta';
    meta.textContent = '✨ April';
    div.appendChild(meta);
    const body = document.createElement('div');
    body.textContent = answerText || 'Fertig.';
    div.appendChild(body);
    if (Array.isArray(pills) && pills.length > 0) {
      const wrap = document.createElement('div');
      wrap.className = 'april-action-pills';
      pills.forEach(p => {
        const pill = document.createElement('span');
        pill.className = 'april-action-pill' + (p.endCall ? ' end-call' : '') + (p.isErr ? ' err' : '');
        pill.textContent = p.label;
        wrap.appendChild(pill);
      });
      div.appendChild(wrap);
    }
    return div;
  }

  function createAprilUserBubble(text) {
    const div = document.createElement('div');
    div.className = 'ai-msg user';
    const meta = document.createElement('div');
    meta.className = 'ai-msg-meta';
    meta.textContent = 'Du';
    div.appendChild(meta);
    const body = document.createElement('div');
    body.textContent = text;
    div.appendChild(body);
    return div;
  }

  function renderAprilMemories(list) {
    const items = Array.isArray(list) ? list : [];
    const n = items.length;
    if (btnAprilMemToggle) btnAprilMemToggle.textContent = '🧠 ' + n + (n === 1 ? ' Erinnerung' : ' Erinnerungen');
    if (aprilMemCountBadge) aprilMemCountBadge.textContent = String(n);
    if (!aprilMemList) return;
    aprilMemList.innerHTML = '';
    if (!n) {
      aprilMemList.innerHTML = '<div class="muted" style="text-align:center;padding:8px 0">Noch keine Erinnerungen gespeichert.</div>';
      return;
    }
    items.forEach(m => {
      const txt = typeof m === 'string' ? m : (m && (m.fact || m.text || m.memory) || '');
      if (!txt) return;
      const row = document.createElement('div');
      row.className = 'april-mem-item';
      row.textContent = '• ' + txt;
      aprilMemList.appendChild(row);
    });
  }

  async function loadAprilMemories() {
    try {
      const res = await api('/api/ai/memories');
      const items = Array.isArray(res) ? res : (res && Array.isArray(res.memories) ? res.memories : []);
      renderAprilMemories(items);
    } catch {}
  }

  async function loadAprilHistory() {
    if (!aiLog) return;
    try {
      const res = await api('/api/ai/history');
      const items = Array.isArray(res) ? res : (res && Array.isArray(res.history) ? res.history : []);
      aiLog.innerHTML = '';
      if (!items.length) {
        aiLog.appendChild(createAprilBotBubble('Hey! Ich bin April v3.5. Tippe auf einen Schnell-Chip oder sprich einfach mit mir.', []));
      } else {
        items.slice(-40).forEach(msg => {
          if (!msg) return;
          const role = String(msg.role || '').toLowerCase();
          const txt = String(msg.text || msg.content || msg.answer || '');
          if (role === 'user') {
            if (txt) aiLog.appendChild(createAprilUserBubble(txt));
          } else {
            const pills = extractAprilPills({
              executedPills: msg.executedPills,
              actions: msg.actions,
              action: msg.action,
            });
            aiLog.appendChild(createAprilBotBubble(txt || 'Ausgeführt.', pills));
          }
        });
      }
      aiLog.scrollTop = aiLog.scrollHeight;
      aprilHistoryLoaded = true;
    } catch {
      if (!aprilHistoryLoaded) {
        aiLog.innerHTML = '';
        aiLog.appendChild(createAprilBotBubble('Hey! Ich bin April v3.5. Wie kann ich dir auf dem PC helfen?', []));
      }
    }
  }

  if (btnAprilMemToggle && aprilMemDrawer) {
    btnAprilMemToggle.addEventListener('click', () => {
      aprilMemDrawer.classList.toggle('open');
      if (aprilMemDrawer.classList.contains('open')) loadAprilMemories();
    });
  }
  const btnAprilRefresh = document.getElementById('btnAprilRefresh');
  if (btnAprilRefresh) {
    btnAprilRefresh.addEventListener('click', () => {
      loadAprilHistory();
      loadAprilMemories();
      showToast('April synchronisiert');
    });
  }
  const btnAprilMemAdd = document.getElementById('btnAprilMemAdd');
  async function addAprilMemoryFromInput() {
    if (!aprilMemInput) return;
    const fact = aprilMemInput.value.trim();
    if (!fact) return;
    aprilMemInput.value = '';
    try {
      const res = await api('/api/ai/memory', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ fact }),
      });
      if (res && Array.isArray(res.memories)) renderAprilMemories(res.memories);
      else loadAprilMemories();
      showToast('🧠 Erinnerung gespeichert');
    } catch (e) { showToast(e.message, true); }
  }
  if (btnAprilMemAdd) btnAprilMemAdd.addEventListener('click', addAprilMemoryFromInput);
  if (aprilMemInput) aprilMemInput.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); addAprilMemoryFromInput(); } });

  async function sendAiPrompt(overridePrompt, overrideScreen) {
    const prompt = (typeof overridePrompt === 'string' ? overridePrompt : aiPromptInput.value).trim();
    if (!prompt) return;
    if (typeof overridePrompt !== 'string') aiPromptInput.value = '';
    const useScreen = typeof overrideScreen === 'boolean' ? overrideScreen : aiIncludeScreen;

    if (isSpokenHangup(prompt)) {
      stopMobileAprilSpeech(true);
      aiLog.appendChild(createAprilUserBubble(prompt));
      aiLog.appendChild(createAprilBotBubble('Alles klar, bis später!', [{ label: '📵 Aufgelegt', endCall: true, isErr: false }]));
      aiLog.scrollTop = aiLog.scrollHeight;
      return;
    }

    aiLog.appendChild(createAprilUserBubble(prompt));
    aiLog.scrollTop = aiLog.scrollHeight;
    const waitDiv = document.createElement('div');
    waitDiv.className = 'ai-msg bot';
    waitDiv.textContent = useScreen ? '👁️ Analysiere PC-Bildschirm & denke nach…' : '✨ Denke nach…';
    aiLog.appendChild(waitDiv);
    aiLog.scrollTop = aiLog.scrollHeight;
    try {
      const res = await api('/api/ai', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ prompt, includeScreen: useScreen }),
      });
      const pills = extractAprilPills(res);
      const isEndCall = responseHasEndCall(res);
      if (isEndCall) {
        stopMobileAprilSpeech(true);
        if (!pills.some(p => p.endCall)) pills.push({ label: '📵 Aufgelegt', endCall: true, isErr: false });
      }
      const botBubble = createAprilBotBubble((res && res.answer) || 'Fertig.', pills);
      waitDiv.replaceWith(botBubble);
      if (res && Array.isArray(res.memoriesSaved) && res.memoriesSaved.length > 0) {
        loadAprilMemories();
      }
      aiLog.scrollTop = aiLog.scrollHeight;
    } catch (e) { waitDiv.remove(); showToast(e.message, true); }
  }

  document.getElementById('btnAiSend').addEventListener('click', () => sendAiPrompt());
  aiPromptInput.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); sendAiPrompt(); } });

  const aprilSmartChips = document.getElementById('aprilSmartChips');
  if (aprilSmartChips) {
    aprilSmartChips.addEventListener('click', (e) => {
      const chip = e.target.closest('[data-april-chip]');
      if (!chip) return;
      vibrate(10);
      const prompt = chip.getAttribute('data-april-chip') || '';
      const forceScreen = chip.getAttribute('data-april-screen') === '1';
      sendAiPrompt(prompt, forceScreen ? true : aiIncludeScreen);
    });
  }

  if (btnAiVoice) {
    btnAiVoice.addEventListener('click', () => {
      const SR = window.SpeechRecognition || window.webkitSpeechRecognition;
      if (!SR) {
        showToast('Spracheingabe wird hier nicht unterstützt', true);
        return;
      }
      if (aprilRecognition) {
        stopMobileAprilSpeech(false);
        return;
      }
      try {
        const rec = new SR();
        rec.lang = 'de-DE';
        rec.interimResults = false;
        rec.maxAlternatives = 1;
        aprilRecognition = rec;
        btnAiVoice.classList.add('listening');
        vibrate(12);
        rec.onresult = (ev) => {
          const transcript = (ev.results && ev.results[0] && ev.results[0][0] && ev.results[0][0].transcript || '').trim();
          aprilRecognition = null;
          btnAiVoice.classList.remove('listening');
          if (!transcript) return;
          if (isSpokenHangup(transcript)) {
            stopMobileAprilSpeech(true);
            aiLog.appendChild(createAprilUserBubble(transcript));
            aiLog.appendChild(createAprilBotBubble('Alles klar, bis später!', [{ label: '📵 Aufgelegt', endCall: true, isErr: false }]));
            aiLog.scrollTop = aiLog.scrollHeight;
            return;
          }
          sendAiPrompt(transcript);
        };
        rec.onerror = () => {
          aprilRecognition = null;
          btnAiVoice.classList.remove('listening');
        };
        rec.onend = () => {
          if (aprilRecognition === rec) aprilRecognition = null;
          btnAiVoice.classList.remove('listening');
        };
        rec.start();
      } catch {
        aprilRecognition = null;
        btnAiVoice.classList.remove('listening');
        showToast('Mikrofon konnte nicht gestartet werden', true);
      }
    });
  }

  function getBatterySnapshot() {
    if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.getBatteryInfo === 'function') {
      try {
        const info = JSON.parse(window.DeskPulseAndroid.getBatteryInfo());
        if (info && typeof info.level === 'number' && info.level >= 0) return { level: Math.round(info.level), charging: !!info.charging };
      } catch {}
    }
    if (!batteryObj) return null;
    return { level: Math.round(batteryObj.level * 100), charging: !!batteryObj.charging };
  }
  function renderBatteryUi() {
    const snap = getBatterySnapshot();
    document.getElementById('batteryValue').textContent = snap ? (snap.level + '%') : 'N/V';
    document.getElementById('chargingValue').textContent = snap ? (snap.charging ? 'Lädt ⚡' : 'Akku') : 'N/V';
  }
  async function sendDeviceStatus(silent) {
    const name = deviceNameInput.value.trim() || defaultDeviceName();
    localStorage.setItem('dp_sync_device_name', name);
    try {
      await api('/api/status', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ deviceId, deviceName: name, battery: getBatterySnapshot() }) });
      if (!silent) showToast('Status gespeichert');
    } catch (e) { if (!silent) showToast(e.message, true); }
  }
  if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.getBatteryInfo === 'function') {
    renderBatteryUi(); sendDeviceStatus(true);
  } else if (navigator.getBattery) {
    navigator.getBattery().then(b => { batteryObj = b; renderBatteryUi(); sendDeviceStatus(true); }).catch(() => renderBatteryUi());
  } else { renderBatteryUi(); }
  document.getElementById('btnSaveStatus').addEventListener('click', () => sendDeviceStatus(false));

  document.getElementById('btnSendNotify').addEventListener('click', async () => {
    const title = document.getElementById('notifyTitle').value.trim();
    const message = document.getElementById('notifyMessage').value.trim();
    if (!message) return showToast('Bitte Nachricht eingeben', true);
    try {
      await api('/api/notify', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ title, message, deviceId, deviceName: deviceNameInput.value.trim() || defaultDeviceName() }) });
      document.getElementById('notifyMessage').value = '';
      vibrate(20); showToast('Nachricht auf PC angezeigt');
    } catch (e) { showToast(e.message, true); }
  });

  // ---- RING / PING ----
  function playRingBurst() {
    const ctx = ensureAudio(); if (!ctx) return;
    const now = ctx.currentTime;
    [880, 1174.66, 1318.51, 1760].forEach((freq, idx) => {
      const osc = ctx.createOscillator(), gain = ctx.createGain();
      osc.type = 'triangle'; osc.frequency.setValueAtTime(freq, now + idx * 0.14);
      gain.gain.setValueAtTime(0.001, now + idx * 0.14);
      gain.gain.exponentialRampToValueAtTime(0.35, now + idx * 0.14 + 0.02);
      gain.gain.exponentialRampToValueAtTime(0.001, now + idx * 0.14 + 0.24);
      osc.connect(gain); gain.connect(ctx.destination);
      osc.start(now + idx * 0.14); osc.stop(now + idx * 0.14 + 0.26);
    });
  }
  function stopRing() {
    clearInterval(ringInterval); clearTimeout(ringTimeout);
    ringInterval = null; ringTimeout = null; vibrate(0);
    document.getElementById('ringOverlay').classList.remove('show');
  }
  function triggerRing(message, durationMs) {
    stopRing();
    document.getElementById('ringMessage').textContent = message || 'DeskPulse Studio klingelt dein Gerät an!';
    document.getElementById('ringOverlay').classList.add('show');
    const pulse = () => { playRingBurst(); vibrate([350, 120, 350, 120, 500]); };
    pulse();
    ringInterval = setInterval(pulse, 1200);
    ringTimeout = setTimeout(stopRing, Math.min(Math.max(durationMs || 10000, 3000), 30000));
  }
  document.getElementById('btnStopRing').addEventListener('click', stopRing);
  document.getElementById('btnTestRing').addEventListener('click', () => { ensureAudio(); triggerRing('Test-Klingelton von DeskPulse', 4000); });

  // ---- SSE LIVE STREAM (Silent Auto-Reconnect Loop, Zero Logout) ----
  const connPill = document.getElementById('connPill');
  const connText = document.getElementById('connText');
  let es = null;
  let sseRetryTimer = null;
  let sseRetryDelay = 1500;
  function scheduleSseReconnect(customDelay) {
    if (sseRetryTimer) return;
    const wait = typeof customDelay === 'number' ? customDelay : sseRetryDelay;
    sseRetryDelay = Math.min(5000, Math.round(sseRetryDelay * 1.5));
    sseRetryTimer = setTimeout(async () => {
      sseRetryTimer = null;
      await tryLanAutoPair();
      connectSse();
    }, wait);
  }
  function connectSse() {
    if (sseRetryTimer) { clearTimeout(sseRetryTimer); sseRetryTimer = null; }
    if (es) { try { es.close(); } catch {} es = null; }
    const q = new URLSearchParams({ token: TOKEN, deviceId, deviceName: deviceNameInput.value.trim() || defaultDeviceName() });
    es = new EventSource('/api/events?' + q.toString());
    es.onopen = () => {
      sseRetryDelay = 1500;
      connPill.className = 'conn-pill ok';
      connText.textContent = 'Verbunden';
      sendDeviceStatus(true);
      syncDesignTokens();
      pollTelemetry();
      pollStreamPulse();
      if (features.remoteControl) { loadAudioMixer(); loadThemesAndWallpapers(); }
    };
    es.onerror = () => {
      connPill.className = 'conn-pill err';
      connText.textContent = 'Verbindet…';
      if (es) { try { es.close(); } catch {} es = null; }
      scheduleSseReconnect();
    };
    es.addEventListener('init', (ev) => {
      try {
        const d = JSON.parse(ev.data);
        if (d.features) { features = Object.assign({}, features, d.features); applyFeatureFlags(); }
        if (d.pcName) document.getElementById('pcNameLabel').textContent = d.pcName;
        if (typeof d.volume === 'number') { volSlider.value = d.volume; volValue.textContent = d.volume + '%'; }
        if (d.clipboard !== undefined) renderPcClipboard(d.clipboard, d.clipboardUpdatedAt);
        if (Array.isArray(d.pcFiles)) renderPcFiles(d.pcFiles);
      } catch {}
    });
    es.addEventListener('clipboard', (ev) => { try { const d = JSON.parse(ev.data); renderPcClipboard(d.text, d.updatedAt); } catch {} });
    es.addEventListener('pc-files', (ev) => { try { const d = JSON.parse(ev.data); renderPcFiles(d.files || []); } catch {} });
    es.addEventListener('config', (ev) => { try { const d = JSON.parse(ev.data); if (d.features) { features = Object.assign({}, features, d.features); applyFeatureFlags(); } syncDesignTokens(); } catch {} });
    es.addEventListener('ring', (ev) => { try { const d = JSON.parse(ev.data); triggerRing(d.message, d.durationMs); } catch { triggerRing('DeskPulse Studio klingelt!', 10000); } });
    es.addEventListener('pulse_suite_event', (ev) => {
      try {
        const d = JSON.parse(ev.data || '{}');
        try {
          if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.vibrate === 'function') {
            window.DeskPulseAndroid.vibrate(60);
          } else if (navigator.vibrate) {
            navigator.vibrate([45, 40, 60]);
          }
        } catch {}
        showPulseLiveToast(d.title || 'Pulse Suite', d.message || '');
      } catch {}
    });
    es.addEventListener('shutdown', () => {
      connPill.className = 'conn-pill err';
      connText.textContent = 'Warte auf PC…';
      if (es) { try { es.close(); } catch {} es = null; }
      scheduleSseReconnect(2500);
    });
  }
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) {
      stopInlineScreenStream(true);
      if (rdOpen && rdImg) rdImg.src = BLANK_IMG;
      return;
    }
    if (rdOpen) startRdStream();
    if (!es || es.readyState !== EventSource.OPEN) {
      sseRetryDelay = 1500;
      scheduleSseReconnect(250);
    }
  });
  window.addEventListener('online', () => {
    if (!es || es.readyState !== EventSource.OPEN) {
      sseRetryDelay = 1500;
      scheduleSseReconnect(250);
    }
  });
  window.addEventListener('pagehide', () => {
    stopInlineScreenStream(true);
    if (rdImg) rdImg.src = BLANK_IMG;
  });

  function initCollapsibleCards() {
    const FOLD_STORE_KEY = 'dp_fold_cards_v1';
    let savedCollapsed = {};
    try {
      const raw = localStorage.getItem(FOLD_STORE_KEY);
      if (raw) savedCollapsed = JSON.parse(raw) || {};
    } catch { savedCollapsed = {}; }
    const persist = () => {
      try { localStorage.setItem(FOLD_STORE_KEY, JSON.stringify(savedCollapsed)); } catch {}
    };
    const tapHaptic = () => {
      try {
        if (window.DeskPulseAndroid && typeof window.DeskPulseAndroid.haptic === 'function') {
          window.DeskPulseAndroid.haptic(8);
        }
      } catch {}
    };

    const cards = Array.from(document.querySelectorAll('.tab-panel .card'));
    cards.forEach((card, idx) => {
      if (card.classList.contains('no-fold') || card.classList.contains('dp-collapsible')) return;
      if (card.closest('#tab-april') || card.id === 'aiMobileCard') return;
      const head = card.querySelector(':scope > .card-head');
      if (!head) return;

      const titleEl = head.querySelector('.card-title, h2, h3');
      const rawKey = (card.dataset.foldId || card.id || (titleEl ? titleEl.textContent : '') || ('card-' + idx))
        .toString()
        .toLowerCase()
        .replace(/[^a-z0-9äöüß]+/g, '-')
        .replace(/^-+|-+$/g, '')
        .slice(0, 48);
      const panelId = (card.closest('.tab-panel') && card.closest('.tab-panel').id) || 'tab';
      const foldKey = panelId + ':' + (rawKey || ('idx-' + idx));
      card.dataset.foldKey = foldKey;

      const body = document.createElement('div');
      body.className = 'dp-fold-body';
      let sibling = head.nextSibling;
      while (sibling) {
        const next = sibling.nextSibling;
        body.appendChild(sibling);
        sibling = next;
      }
      card.appendChild(body);

      const chev = document.createElement('span');
      chev.className = 'dp-fold-chev';
      chev.setAttribute('aria-hidden', 'true');
      chev.textContent = '▾';
      head.appendChild(chev);

      head.classList.add('dp-fold-head');
      card.classList.add('dp-collapsible');
      if (savedCollapsed[foldKey]) card.classList.add('is-collapsed');

      head.addEventListener('click', (e) => {
        if (e.target && e.target.closest('button, a, input, select, textarea, label, .chip, .btn')) return;
        const willCollapse = !card.classList.contains('is-collapsed');
        card.classList.toggle('is-collapsed', willCollapse);
        if (willCollapse) savedCollapsed[foldKey] = true;
        else delete savedCollapsed[foldKey];
        persist();
        tapHaptic();
      });
    });

    const btnAllFold = document.getElementById('btnToggleAllFold');
    if (btnAllFold) {
      btnAllFold.addEventListener('click', () => {
        const activePanel = document.querySelector('.tab-panel.active');
        if (!activePanel) return;
        const panelCards = Array.from(activePanel.querySelectorAll('.card.dp-collapsible'));
        if (!panelCards.length) return showToast('Keine klappbaren Bereiche auf diesem Tab');
        const anyCollapsed = panelCards.some(c => c.classList.contains('is-collapsed'));
        panelCards.forEach(c => {
          const k = c.dataset.foldKey;
          if (anyCollapsed) {
            c.classList.remove('is-collapsed');
            if (k) delete savedCollapsed[k];
          } else {
            c.classList.add('is-collapsed');
            if (k) savedCollapsed[k] = true;
          }
        });
        persist();
        tapHaptic();
        showToast(anyCollapsed ? 'Alle Bereiche geöffnet' : 'Alle Bereiche zugeklappt');
      });
    }
  }

  // ===== StreamPulse Studio Conditional Controls (v3.5.0) =====
  const spCard = document.getElementById('mobileStreamPulseCard');
  const pulsePromoCard = document.getElementById('pulsePromoCard');
  const spBadge = document.getElementById('spStatusBadge');
  const spBtnLaunch = document.getElementById('spBtnLaunch');
  const spHypeVal = document.getElementById('spHypeVal');
  const spHypeFill = document.getElementById('spHypeFill');
  const spBtnChatPromo = document.getElementById('spBtnChatPromo');
  const spAutoObsGaming = document.getElementById('spAutoObsGaming');
  const spAutoHypeAlerts = document.getElementById('spAutoHypeAlerts');
  const spObsSection = document.getElementById('spObsSection');
  const spBtnObsStream = document.getElementById('spBtnObsStream');
  const spBtnObsRecord = document.getElementById('spBtnObsRecord');
  const spObsSceneChips = document.getElementById('spObsSceneChips');
  const spSoundsSection = document.getElementById('spSoundsSection');
  const spSoundPads = document.getElementById('spSoundPads');
  let spPollBusy = false;
  let spAutoState = { obsAutoGaming: false, hypeAlerts: false };
  let spAutoToggleTs = 0;

  function renderStreamPulseAutomations(data) {
    if (!data || typeof data !== 'object') return;
    const src = (data.automations && typeof data.automations === 'object') ? data.automations : data;
    const obsVal = src.obsAutoGaming ?? src.obs_auto_gaming ?? src.obsGamingMode ?? src.obsAuto;
    const hypeVal = src.hypeAlerts ?? src.hype_alerts ?? src.hypeAlert;
    if (typeof obsVal === 'boolean') spAutoState.obsAutoGaming = obsVal;
    if (typeof hypeVal === 'boolean') spAutoState.hypeAlerts = hypeVal;
    if (spAutoObsGaming) spAutoObsGaming.classList.toggle('active', Boolean(spAutoState.obsAutoGaming));
    if (spAutoHypeAlerts) spAutoHypeAlerts.classList.toggle('active', Boolean(spAutoState.hypeAlerts));
  }

  async function pollStreamPulseAutomations() {
    if (Date.now() - spAutoToggleTs < 1500) return;
    try {
      const data = await api('/api/streampulse/automations');
      if (data && data.ok !== false) renderStreamPulseAutomations(data);
    } catch {}
  }

  async function toggleStreamPulseAutomation(key) {
    const nextVal = !Boolean(spAutoState[key]);
    spAutoState[key] = nextVal;
    spAutoToggleTs = Date.now();
    renderStreamPulseAutomations(spAutoState);
    vibrate(14);
    try {
      const payload = {};
      payload[key] = nextVal;
      const res = await api('/api/streampulse/automations', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
      if (res && res.ok !== false) {
        renderStreamPulseAutomations(res);
        showToast((key === 'obsAutoGaming' ? 'OBS Auto-Gaming: ' : 'Hype-Alerts: ') + (nextVal ? 'An' : 'Aus'));
      } else {
        spAutoState[key] = !nextVal;
        renderStreamPulseAutomations(spAutoState);
        showToast((res && res.error) || 'Automation konnte nicht gespeichert werden', true);
      }
    } catch (e) {
      spAutoState[key] = !nextVal;
      renderStreamPulseAutomations(spAutoState);
      showToast((e && e.message) || 'StreamPulse nicht erreichbar', true);
    }
  }

  async function runStreamPulseAction(action, payload) {
    try {
      const body = Object.assign({ action }, payload && typeof payload === 'object' ? { payload } : {});
      const res = await api('/api/streampulse/action', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(body),
      });
      if (res && res.ok) {
        showToast(res.pill || 'StreamPulse Aktion ausgeführt');
        setTimeout(pollStreamPulse, 350);
      } else {
        showToast((res && (res.error || res.pill)) || 'StreamPulse Fehler', true);
      }
    } catch (e) {
      showToast((e && e.message) || 'StreamPulse nicht erreichbar', true);
    }
  }

  function renderStreamPulseStatus(st) {
    if (pulsePromoCard) {
      pulsePromoCard.style.display = (st && st.installed === false) ? '' : 'none';
    }
    if (!spCard) return;
    if (!st || !st.installed) {
      spCard.style.display = 'none';
      return;
    }
    spCard.style.display = '';

    const rawHype = Number(st.hypeScore);
    const hypePct = Number.isFinite(rawHype) ? Math.max(0, Math.min(100, Math.round(rawHype))) : 0;
    if (spHypeVal) spHypeVal.textContent = hypePct + '%';
    if (spHypeFill) {
      spHypeFill.style.width = hypePct + '%';
      spHypeFill.classList.toggle('hot', hypePct >= 70);
    }

    if (spBadge) {
      if (st.running && st.twitchConnected) {
        const ch = String(st.channel || '').trim();
        spBadge.className = 'badge ok';
        spBadge.textContent = ch ? ('🟢 Live · #' + ch) : '🟢 Live';
      } else if (st.running) {
        spBadge.className = 'badge purple';
        spBadge.textContent = '🟣 Aktiv · Bereit';
      } else {
        spBadge.className = 'badge';
        spBadge.textContent = 'Installiert · Geschlossen';
      }
    }

    if (spObsSection) {
      if (st.obsConnected === true) {
        spObsSection.style.display = '';
        if (spBtnObsStream) {
          const live = Boolean(st.obsStreaming);
          spBtnObsStream.textContent = live ? '🔴 Stream Stopp' : '🎬 Stream';
          spBtnObsStream.classList.toggle('sp-btn-live', live);
        }
        if (spBtnObsRecord) {
          const rec = Boolean(st.obsRecording);
          spBtnObsRecord.textContent = rec ? '⏹️ Rec Stopp' : '⏺️ Rec';
          spBtnObsRecord.classList.toggle('sp-btn-live', rec);
        }
        if (spObsSceneChips) {
          const scenes = Array.isArray(st.obsScenes) ? st.obsScenes.slice(0, 6) : [];
          spObsSceneChips.innerHTML = '';
          const curScene = String(st.obsScene || '').trim();
          scenes.forEach((sceneName) => {
            const label = String(sceneName || '').trim();
            if (!label) return;
            const chip = document.createElement('button');
            chip.type = 'button';
            chip.className = 'chip' + (curScene && curScene === label ? ' active' : '');
            chip.textContent = label;
            chip.addEventListener('click', () => runStreamPulseAction('obs_scene', { sceneName: label }));
            spObsSceneChips.appendChild(chip);
          });
        }
      } else {
        spObsSection.style.display = 'none';
      }
    }

    if (spSoundsSection && spSoundPads) {
      const sounds = st.running && Array.isArray(st.topSounds) ? st.topSounds.slice(0, 6) : [];
      if (sounds.length > 0) {
        spSoundsSection.style.display = '';
        spSoundPads.innerHTML = '';
        sounds.forEach((snd) => {
          if (!snd || !snd.id) return;
          const btn = document.createElement('button');
          btn.type = 'button';
          btn.className = 'sp-pad-btn';
          const ico = String(snd.icon || '🔊').trim() || '🔊';
          const name = String(snd.name || snd.id).trim();
          const span = document.createElement('span');
          span.className = 'sp-pad-label';
          span.textContent = ico + ' ' + name;
          btn.appendChild(span);
          btn.addEventListener('click', () => runStreamPulseAction('sound_play', { id: String(snd.id) }));
          spSoundPads.appendChild(btn);
        });
      } else {
        spSoundsSection.style.display = 'none';
      }
    }
  }

  async function pollStreamPulse() {
    if (spPollBusy || !spCard) return;
    spPollBusy = true;
    try {
      const st = await api('/api/streampulse/status');
      renderStreamPulseStatus(st);
      if (st && st.running) pollStreamPulseAutomations();
    } catch {
      // silent on error
    } finally {
      spPollBusy = false;
    }
  }

  if (spBtnLaunch) {
    spBtnLaunch.addEventListener('click', async () => {
      try {
        const res = await api('/api/streampulse/launch', { method: 'POST' });
        if (res && res.ok) {
          showToast(res.pill || res.message || 'StreamPulse gestartet');
          setTimeout(pollStreamPulse, 900);
        } else {
          showToast((res && (res.error || res.pill)) || 'Start fehlgeschlagen', true);
        }
      } catch (e) {
        showToast((e && e.message) || 'StreamPulse nicht erreichbar', true);
      }
    });
  }
  document.querySelectorAll('[data-sp-action]').forEach((btn) => {
    btn.addEventListener('click', () => {
      const act = btn.dataset.spAction;
      if (act) runStreamPulseAction(act);
    });
  });
  if (spBtnObsStream) spBtnObsStream.addEventListener('click', () => runStreamPulseAction('obs_stream'));
  if (spBtnObsRecord) spBtnObsRecord.addEventListener('click', () => runStreamPulseAction('obs_record'));
  if (spBtnChatPromo) {
    spBtnChatPromo.addEventListener('click', async () => {
      vibrate(16);
      try {
        const res = await api('/api/streampulse/chat-promo', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({}),
        });
        if (res && res.ok !== false) {
          showToast(res.pill || '📣 !pulsesuite Chat-Promo gesendet');
        } else {
          showToast((res && (res.error || res.pill)) || 'Chat-Promo fehlgeschlagen', true);
        }
      } catch (e) {
        showToast((e && e.message) || 'StreamPulse nicht erreichbar', true);
      }
    });
  }
  if (spAutoObsGaming) spAutoObsGaming.addEventListener('click', () => toggleStreamPulseAutomation('obsAutoGaming'));
  if (spAutoHypeAlerts) spAutoHypeAlerts.addEventListener('click', () => toggleStreamPulseAutomation('hypeAlerts'));

  initCollapsibleCards();
  connectSse();
  syncDesignTokens();
  pollTelemetry();
  pollStreamPulse();
  if (features.remoteControl) { loadAudioMixer(); loadThemesAndWallpapers(); }
  setInterval(() => { if (activeTab === 'deck') pollTelemetry(); }, 3000);
  setInterval(() => { pollStreamPulse(); }, 8000);
  setInterval(updateSleepBadge, 1000);
  setInterval(() => { renderBatteryUi(); sendDeviceStatus(true); }, 60000);
})();
</script>
</body>
</html>"###;

