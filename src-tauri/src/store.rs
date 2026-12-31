use chrono::Local;
use parking_lot::{Mutex, RwLock};
use rand::Rng;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_ORIGINAL_BACKUP_ID: &str = "bk-original-default";
const MAX_AI_HISTORY_MESSAGES: usize = 500;

/// Returns `%APPDATA%\DeskPulse Studio`, matching Electron's `app.getPath('userData')`
/// so all existing v2.5 user configs, fences, dock pins, widgets, API keys, and backups
/// are preserved seamlessly.
pub fn user_data_dir() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let p = PathBuf::from(appdata);
        if !p.as_os_str().is_empty() {
            return p.join("DeskPulse Studio");
        }
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let p = PathBuf::from(profile);
        if !p.as_os_str().is_empty() {
            return p.join("AppData").join("Roaming").join("DeskPulse Studio");
        }
    }
    PathBuf::from("DeskPulse Studio")
}

pub fn config_path() -> PathBuf {
    user_data_dir().join("deskpulse-config.json")
}

pub fn backups_dir_for(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(user_data_dir)
        .join("backups")
}

pub fn backups_dir() -> PathBuf {
    user_data_dir().join("backups")
}

pub fn april_history_path_for(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(user_data_dir)
        .join("april-history.json")
}

pub fn april_history_path() -> PathBuf {
    user_data_dir().join("april-history.json")
}

pub fn april_memory_path_for(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(user_data_dir)
        .join("april-memory.json")
}

pub fn april_memory_path() -> PathBuf {
    user_data_dir().join("april-memory.json")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn format_de_timestamp() -> String {
    Local::now().format("%d.%m.%Y, %H:%M:%S").to_string()
}

fn format_de_time_hm() -> String {
    Local::now().format("%H:%M").to_string()
}

fn strip_bom(raw: &str) -> &str {
    raw.strip_prefix('\u{FEFF}').unwrap_or(raw)
}

fn read_json_file(path: &Path) -> Option<Value> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str::<Value>(strip_bom(&raw)).ok()
}

fn normalize_path_key(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    resolved.to_string_lossy().to_lowercase()
}

/// Atomically writes JSON to `target` via a sibling `.tmp-{pid}` file and rename/replace.
/// Optionally keeps a `.bak` copy of the previous file when `keep_bak` is true.
fn atomic_write_json(target: &Path, value: &Value, keep_bak: bool) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create directory {}: {}", parent.display(), e))?;
    }

    let payload = serde_json::to_string_pretty(value)
        .map_err(|e| format!("Failed to serialize JSON: {}", e))?;

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("data.json");
    let pid = std::process::id();
    let tmp_path = target.with_file_name(format!("{file_name}.tmp-{pid}"));
    let bak_path = target.with_file_name(format!("{file_name}.bak"));

    {
        use std::io::Write;
        let mut f = fs::File::create(&tmp_path)
            .map_err(|e| format!("Failed to create temp file {}: {}", tmp_path.display(), e))?;
        f.write_all(payload.as_bytes())
            .map_err(|e| format!("Failed to write temp file {}: {}", tmp_path.display(), e))?;
        let _ = f.sync_all();
    }

    if keep_bak && target.exists() {
        let _ = fs::copy(target, &bak_path);
    }

    if let Err(_rename_err) = atomic_replace_file(&tmp_path, target) {
        // Fallback: direct overwrite with flush, then clean up temp file
        {
            use std::io::Write;
            let mut f = fs::File::create(target)
                .map_err(|e| format!("Failed to write target file {}: {}", target.display(), e))?;
            f.write_all(payload.as_bytes())
                .map_err(|e| format!("Failed to write target file {}: {}", target.display(), e))?;
            let _ = f.sync_all();
        }
        let _ = fs::remove_file(&tmp_path);
    }

    Ok(())
}

#[cfg(windows)]
fn atomic_replace_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let src_wide: Vec<u16> = src
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_wide: Vec<u16> = dst
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        MoveFileExW(
            PCWSTR(src_wide.as_ptr()),
            PCWSTR(dst_wide.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))
    }
}

#[cfg(not(windows))]
fn atomic_replace_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::rename(src, dst)
}

/// All 18 built-in DeskPulse Studio curated designer themes (8 classic + 10 v3.2 themes).
pub fn themes_json() -> Value {
    json!({
        "glass-dark": {
            "id": "glass-dark",
            "name": "Frosted Glass",
            "category": "glass",
            "description": "Modernes dunkles Milchglas mit klarem Cyan-Akzent",
            "mode": "dark",
            "accentColor": "#38bdf8",
            "surfaceBg": "15, 23, 42",
            "headerBg": "30, 41, 59",
            "textColor": "#f8fafc",
            "mutedText": "#94a3b8",
            "borderColor": "rgba(255, 255, 255, 0.14)",
            "opacity": 0.72,
            "borderRadius": 16,
            "blurIntensity": 18,
            "glow": "0 8px 32px rgba(0, 0, 0, 0.45)"
        },
        "midnight-neon": {
            "id": "midnight-neon",
            "name": "Midnight Neon",
            "category": "neon",
            "description": "Tiefes Obsidian mit violettem Studio-Glow",
            "mode": "dark",
            "accentColor": "#a855f7",
            "surfaceBg": "10, 10, 20",
            "headerBg": "24, 16, 46",
            "textColor": "#f5f3ff",
            "mutedText": "#a78bfa",
            "borderColor": "rgba(168, 85, 247, 0.42)",
            "opacity": 0.82,
            "borderRadius": 18,
            "blurIntensity": 20,
            "glow": "0 0 24px rgba(168, 85, 247, 0.25), 0 12px 32px rgba(0, 0, 0, 0.6)"
        },
        "minimal-clean": {
            "id": "minimal-clean",
            "name": "Minimal Clean",
            "category": "glass",
            "description": "Schlichtes dunkles Matt-Design mit feinen Linien",
            "mode": "dark",
            "accentColor": "#10b981",
            "surfaceBg": "20, 22, 26",
            "headerBg": "28, 31, 36",
            "textColor": "#f1f5f9",
            "mutedText": "#9ca3af",
            "borderColor": "rgba(255, 255, 255, 0.08)",
            "opacity": 0.88,
            "borderRadius": 10,
            "blurIntensity": 8,
            "glow": "0 6px 20px rgba(0, 0, 0, 0.35)"
        },
        "nordic-light": {
            "id": "nordic-light",
            "name": "Nordic Light",
            "category": "light",
            "description": "Helles skandinavisches Glas-Design für helle Wallpaper",
            "mode": "light",
            "accentColor": "#2563eb",
            "surfaceBg": "244, 247, 252",
            "headerBg": "255, 255, 255",
            "textColor": "#0f172a",
            "mutedText": "#475569",
            "borderColor": "rgba(15, 23, 42, 0.12)",
            "opacity": 0.78,
            "borderRadius": 16,
            "blurIntensity": 20,
            "glow": "0 8px 28px rgba(15, 23, 42, 0.14)"
        },
        "studio-warm": {
            "id": "studio-warm",
            "name": "Studio Amber",
            "category": "cozy",
            "description": "Warmes dunkles Graphit mit modernem Bernstein-Akzent",
            "mode": "dark",
            "accentColor": "#f97316",
            "surfaceBg": "24, 20, 18",
            "headerBg": "38, 30, 26",
            "textColor": "#fff7ed",
            "mutedText": "#d6b8a2",
            "borderColor": "rgba(249, 115, 22, 0.28)",
            "opacity": 0.80,
            "borderRadius": 14,
            "blurIntensity": 14,
            "glow": "0 8px 30px rgba(0, 0, 0, 0.5)"
        },
        "cyberpunk-neon": {
            "id": "cyberpunk-neon",
            "name": "Cyberpunk Neon",
            "category": "neon",
            "description": "Tiefes Mitternachts-Violett mit elektrischem Neon-Pink & Cyber-Glow",
            "mode": "dark",
            "accentColor": "#f43f5e",
            "surfaceBg": "12, 10, 28",
            "headerBg": "26, 14, 46",
            "textColor": "#fdf2f8",
            "mutedText": "#f9a8d4",
            "borderColor": "rgba(244, 63, 94, 0.42)",
            "opacity": 0.80,
            "borderRadius": 16,
            "blurIntensity": 20,
            "glow": "0 0 26px rgba(244, 63, 94, 0.30), 0 0 12px rgba(139, 92, 246, 0.22), 0 12px 32px rgba(0, 0, 0, 0.65)"
        },
        "emerald-carbon": {
            "id": "emerald-carbon",
            "name": "Emerald Carbon",
            "category": "neon",
            "description": "Stealth-Mattschwarz mit präzisem Smaragdgrün-Akzent im Gaming-Look",
            "mode": "dark",
            "accentColor": "#22c55e",
            "surfaceBg": "11, 14, 13",
            "headerBg": "18, 24, 21",
            "textColor": "#f0fdf4",
            "mutedText": "#86efac",
            "borderColor": "rgba(34, 197, 94, 0.32)",
            "opacity": 0.86,
            "borderRadius": 12,
            "blurIntensity": 12,
            "glow": "0 0 22px rgba(34, 197, 94, 0.22), 0 10px 28px rgba(0, 0, 0, 0.6)"
        },
        "obsidian-oled": {
            "id": "obsidian-oled",
            "name": "Obsidian OLED",
            "category": "glass",
            "description": "Ultra-minimales tiefes OLED-Schwarz mit klarem Eisweiß-Akzent",
            "mode": "dark",
            "accentColor": "#e2e8f0",
            "surfaceBg": "4, 6, 10",
            "headerBg": "10, 13, 18",
            "textColor": "#f8fafc",
            "mutedText": "#94a3b8",
            "borderColor": "rgba(226, 232, 240, 0.16)",
            "opacity": 0.92,
            "borderRadius": 12,
            "blurIntensity": 10,
            "glow": "0 8px 28px rgba(0, 0, 0, 0.78)"
        },
        "aurora-borealis": {
            "id": "aurora-borealis",
            "name": "Aurora Borealis",
            "category": "glass",
            "description": "Tiefes Polarnacht-Schieferblau mit leuchtendem Polarlicht-Türkis",
            "mode": "dark",
            "accentColor": "#2dd4bf",
            "surfaceBg": "7, 19, 30",
            "headerBg": "13, 30, 46",
            "textColor": "#f0fdfa",
            "mutedText": "#7dd3c8",
            "borderColor": "rgba(45, 212, 191, 0.28)",
            "opacity": 0.76,
            "borderRadius": 18,
            "blurIntensity": 22,
            "glow": "0 0 26px rgba(45, 212, 191, 0.22), 0 10px 30px rgba(0, 0, 0, 0.58)"
        },
        "tokyo-sakura": {
            "id": "tokyo-sakura",
            "name": "Tokyo Sakura",
            "category": "cozy",
            "description": "Sanftes Nacht-Pflaume mit warmem Kirschblüten-Rosa",
            "mode": "dark",
            "accentColor": "#f472b6",
            "surfaceBg": "25, 16, 28",
            "headerBg": "38, 24, 42",
            "textColor": "#fdf2f8",
            "mutedText": "#d8a4c4",
            "borderColor": "rgba(244, 114, 182, 0.28)",
            "opacity": 0.80,
            "borderRadius": 18,
            "blurIntensity": 18,
            "glow": "0 0 22px rgba(244, 114, 182, 0.20), 0 10px 30px rgba(0, 0, 0, 0.54)"
        },
        "crimson-rog": {
            "id": "crimson-rog",
            "name": "Crimson ROG",
            "category": "neon",
            "description": "Mattschwarzes Gaming-Obsidian mit scharfem Crimson-Rot-Akzent",
            "mode": "dark",
            "accentColor": "#ef4444",
            "surfaceBg": "15, 10, 12",
            "headerBg": "26, 16, 20",
            "textColor": "#fef2f2",
            "mutedText": "#d4a0a5",
            "borderColor": "rgba(239, 68, 68, 0.36)",
            "opacity": 0.86,
            "borderRadius": 12,
            "blurIntensity": 14,
            "glow": "0 0 24px rgba(239, 68, 68, 0.24), 0 10px 30px rgba(0, 0, 0, 0.68)"
        },
        "gold-obsidian": {
            "id": "gold-obsidian",
            "name": "Gold Obsidian",
            "category": "cozy",
            "description": "Edles tiefes Schwarz mit feinem Champagner-Gold-Finish",
            "mode": "dark",
            "accentColor": "#eab308",
            "surfaceBg": "13, 12, 10",
            "headerBg": "24, 21, 16",
            "textColor": "#fefce8",
            "mutedText": "#cfc397",
            "borderColor": "rgba(234, 179, 8, 0.28)",
            "opacity": 0.85,
            "borderRadius": 14,
            "blurIntensity": 16,
            "glow": "0 0 20px rgba(234, 179, 8, 0.16), 0 10px 30px rgba(0, 0, 0, 0.64)"
        },
        "catppuccin-mocha": {
            "id": "catppuccin-mocha",
            "name": "Catppuccin Mocha",
            "category": "cozy",
            "description": "Beliebtes warmes Pastel-Nacht-Design mit sanftem Mauve-Akzent",
            "mode": "dark",
            "accentColor": "#cba6f7",
            "surfaceBg": "30, 30, 46",
            "headerBg": "49, 50, 68",
            "textColor": "#cdd6f4",
            "mutedText": "#a6adc8",
            "borderColor": "rgba(203, 166, 247, 0.24)",
            "opacity": 0.84,
            "borderRadius": 16,
            "blurIntensity": 16,
            "glow": "0 8px 28px rgba(17, 17, 27, 0.55)"
        },
        "ocean-abyss": {
            "id": "ocean-abyss",
            "name": "Ocean Abyss",
            "category": "glass",
            "description": "Tiefsee-Mitternachtsblau mit klarem Himmelblau-Glas-Glanz",
            "mode": "dark",
            "accentColor": "#0ea5e9",
            "surfaceBg": "6, 21, 38",
            "headerBg": "12, 34, 58",
            "textColor": "#f0f9ff",
            "mutedText": "#7dd3fc",
            "borderColor": "rgba(14, 165, 233, 0.30)",
            "opacity": 0.78,
            "borderRadius": 16,
            "blurIntensity": 20,
            "glow": "0 0 24px rgba(14, 165, 233, 0.22), 0 10px 32px rgba(2, 6, 23, 0.62)"
        },
        "forest-moss": {
            "id": "forest-moss",
            "name": "Forest Moss",
            "category": "cozy",
            "description": "Ruhiges Wald-Dunkelgrün mit natürlichem Moosgrün-Akzent",
            "mode": "dark",
            "accentColor": "#4ade80",
            "surfaceBg": "15, 23, 18",
            "headerBg": "23, 36, 28",
            "textColor": "#f0fdf4",
            "mutedText": "#9cc7ab",
            "borderColor": "rgba(74, 222, 128, 0.24)",
            "opacity": 0.82,
            "borderRadius": 14,
            "blurIntensity": 14,
            "glow": "0 8px 28px rgba(0, 0, 0, 0.52)"
        },
        "sunset-vapor": {
            "id": "sunset-vapor",
            "name": "Sunset Vapor",
            "category": "neon",
            "description": "Atmosphärisches Vaporwave-Violett mit leuchtendem Korall-Akzent",
            "mode": "dark",
            "accentColor": "#fb7185",
            "surfaceBg": "26, 13, 36",
            "headerBg": "42, 20, 56",
            "textColor": "#fff1f2",
            "mutedText": "#f2a7be",
            "borderColor": "rgba(251, 113, 133, 0.38)",
            "opacity": 0.80,
            "borderRadius": 18,
            "blurIntensity": 20,
            "glow": "0 0 26px rgba(251, 113, 133, 0.26), 0 12px 32px rgba(10, 4, 18, 0.6)"
        },
        "frost-pearl": {
            "id": "frost-pearl",
            "name": "Frost Pearl",
            "category": "light",
            "description": "Klares Perlweiß-Glas mit edlem Violett-Akzent",
            "mode": "light",
            "accentColor": "#7c3aed",
            "surfaceBg": "238, 242, 247",
            "headerBg": "255, 255, 255",
            "textColor": "#1e1b4b",
            "mutedText": "#475569",
            "borderColor": "rgba(124, 58, 237, 0.16)",
            "opacity": 0.80,
            "borderRadius": 16,
            "blurIntensity": 22,
            "glow": "0 8px 28px rgba(30, 27, 75, 0.14)"
        },
        "latte-cream": {
            "id": "latte-cream",
            "name": "Latte Cream",
            "category": "light",
            "description": "Warmes Creme-Papier mit kräftigem Espresso-Terrakotta-Akzent",
            "mode": "light",
            "accentColor": "#c2410c",
            "surfaceBg": "246, 241, 235",
            "headerBg": "255, 252, 247",
            "textColor": "#29201a",
            "mutedText": "#6b5a4e",
            "borderColor": "rgba(120, 80, 50, 0.16)",
            "opacity": 0.84,
            "borderRadius": 14,
            "blurIntensity": 16,
            "glow": "0 8px 26px rgba(60, 40, 20, 0.12)"
        }
    })
}

/// All 6 built-in DeskPulse Studio Quick Setups.
pub fn quick_setups_json() -> Value {
    json!([
        {
            "id": "creator-pro",
            "name": "Creator & Gaming Studio",
            "badge": "Beliebt",
            "description": "Midnight-Neon-Look mit 3 Kacheln für Games, Streaming & Projekte + schwebendem Dock.",
            "themeId": "midnight-neon",
            "dockPosition": "bottom",
            "dockSize": "normal",
            "fences": [
                { "title": "Programme & Games", "x": 36, "y": 40, "width": 320, "height": 280 },
                { "title": "Streaming & Tools", "x": 36, "y": 344, "width": 320, "height": 260 },
                { "title": "Ordner & Projekte", "x": 380, "y": 40, "width": 320, "height": 280 }
            ]
        },
        {
            "id": "glass-workspace",
            "name": "Modern Glass Workspace",
            "badge": "Windows 11",
            "description": "Elegantes Frosted-Glass-Design mit 3 aufgeräumten Kacheln und Glas-Dock.",
            "themeId": "glass-dark",
            "dockPosition": "bottom",
            "dockSize": "normal",
            "fences": [
                { "title": "Schnellzugriff", "x": 40, "y": 44, "width": 310, "height": 250 },
                { "title": "Apps", "x": 40, "y": 318, "width": 310, "height": 270 },
                { "title": "Dateien & Medien", "x": 374, "y": 44, "width": 310, "height": 250 }
            ]
        },
        {
            "id": "clean-minimal",
            "name": "Ultra Clean Minimal",
            "badge": "Fokus",
            "description": "Schlichte dunkle Kacheln mit kompaktem Dock – maximal viel freier Desktop.",
            "themeId": "minimal-clean",
            "dockPosition": "bottom",
            "dockSize": "compact",
            "fences": [
                { "title": "Wichtigstes", "x": 40, "y": 44, "width": 290, "height": 240 },
                { "title": "Ablage", "x": 40, "y": 308, "width": 290, "height": 240 }
            ]
        },
        {
            "id": "nordic-bright",
            "name": "Nordic Light",
            "badge": "Hell",
            "description": "Luftiges helles Milchglas mit 2 offenen Kategorien und sauberem Dock.",
            "themeId": "nordic-light",
            "dockPosition": "bottom",
            "dockSize": "normal",
            "fences": [
                { "title": "Arbeitsbereich", "x": 44, "y": 44, "width": 320, "height": 260 },
                { "title": "Favoriten", "x": 388, "y": 44, "width": 320, "height": 260 }
            ]
        },
        {
            "id": "aurora-workspace",
            "name": "Aurora Glass Workspace",
            "badge": "Neu",
            "description": "Polarlicht-Türkis auf tiefem Nachtglas mit 3 ruhigen Bereichen für Fokus & Arbeit.",
            "themeId": "aurora-borealis",
            "dockPosition": "bottom",
            "dockSize": "normal",
            "fences": [
                { "title": "Täglich", "x": 40, "y": 44, "width": 320, "height": 260 },
                { "title": "Projekte", "x": 384, "y": 44, "width": 320, "height": 260 },
                { "title": "Tools", "x": 40, "y": 328, "width": 320, "height": 240 }
            ]
        },
        {
            "id": "sakura-cozy",
            "name": "Tokyo Sakura Cozy",
            "badge": "Cozy",
            "description": "Warmes Kirschblüten-Design mit abgerundeten Kacheln und entspanntem Dock.",
            "themeId": "tokyo-sakura",
            "dockPosition": "bottom",
            "dockSize": "normal",
            "fences": [
                { "title": "Favoriten", "x": 44, "y": 44, "width": 310, "height": 260 },
                { "title": "Medien & Musik", "x": 378, "y": 44, "width": 310, "height": 260 }
            ]
        }
    ])
}

/// All 14 built-in widgets matching `WIDGET_CATALOG` in `src/store.js`.
pub fn widget_catalog_json() -> Value {
    json!([
        {
            "id": "clock",
            "type": "clock",
            "title": "Uhr & Datum",
            "description": "Digital-, Analog-Glas- oder Minimal-Uhr mit Datum, Kalenderwoche (KW) & Begrüßung.",
            "minWidth": 220,
            "minHeight": 130,
            "defaultBounds": { "x": 1520, "y": 40, "width": 320, "height": 176 }
        },
        {
            "id": "sysmon",
            "type": "sysmon",
            "title": "System-Monitor Pro",
            "description": "Live CPU, GPU (Temp/VRAM/Watt), RAM, Netzwerk-Speed, Speicher & Prozesse mit SVG-Graphen.",
            "minWidth": 280,
            "minHeight": 300,
            "defaultBounds": { "x": 1500, "y": 232, "width": 356, "height": 372 }
        },
        {
            "id": "media",
            "type": "media",
            "title": "Medien-Player",
            "description": "Live Now-Playing (Spotify, Browser & Player), Equalizer, Steuerung & Lautstärke.",
            "minWidth": 260,
            "minHeight": 156,
            "defaultBounds": { "x": 1520, "y": 620, "width": 336, "height": 192 }
        },
        {
            "id": "notes",
            "type": "notes",
            "title": "Notizen & To-Do",
            "description": "Farbcodierte Desktop-Notizen & Checkliste mit Fortschrittsbalken und Auto-Save.",
            "minWidth": 260,
            "minHeight": 210,
            "defaultBounds": { "x": 1520, "y": 828, "width": 336, "height": 288 }
        },
        {
            "id": "weather",
            "type": "weather",
            "title": "Wetter",
            "description": "Dynamischer Wetter-Look mit Gefühlter Temperatur, 3-Tage-Vorschau & Stadt-Wechsel.",
            "minWidth": 260,
            "minHeight": 224,
            "defaultBounds": { "x": 1168, "y": 40, "width": 336, "height": 244 }
        },
        {
            "id": "calendar",
            "type": "calendar",
            "title": "Monatskalender",
            "description": "Interaktiver deutscher Monatskalender mit Kalenderwochen (KW) & Heute-Button.",
            "minWidth": 260,
            "minHeight": 248,
            "defaultBounds": { "x": 1168, "y": 300, "width": 336, "height": 296 }
        },
        {
            "id": "pomodoro",
            "type": "pomodoro",
            "title": "Fokus-Timer & Stoppuhr",
            "description": "Pomodoro-Timer (25/5/15m + Custom) mit SVG-Fortschrittsring, Signalton & Stoppuhr.",
            "minWidth": 256,
            "minHeight": 250,
            "defaultBounds": { "x": 1168, "y": 612, "width": 336, "height": 286 }
        },
        {
            "id": "storage",
            "type": "storage",
            "title": "Laufwerke & Speicher",
            "description": "Live-Übersicht aller lokalen Laufwerke (C:, D:, ...) mit Warn-Anzeige & 1-Klick-Explorer.",
            "minWidth": 250,
            "minHeight": 150,
            "defaultBounds": { "x": 816, "y": 40, "width": 336, "height": 216 }
        },
        {
            "id": "quickactions",
            "type": "quickactions",
            "title": "Schnell-Aktionen",
            "description": "Kompaktes Kommandodeck für Screenshot, Task-Manager, Clean Desktop, Rechner & Sperren.",
            "minWidth": 260,
            "minHeight": 180,
            "defaultBounds": { "x": 816, "y": 272, "width": 336, "height": 224 }
        },
        {
            "id": "clipboard",
            "type": "clipboard",
            "title": "Zwischenablage-Verlauf",
            "description": "Speichert die letzten 15 kopierten Texte mit 1-Klick-Kopie, Anpinnen & schnellem Leeren.",
            "minWidth": 260,
            "minHeight": 210,
            "defaultBounds": { "x": 816, "y": 512, "width": 336, "height": 296 }
        },
        {
            "id": "netping",
            "type": "netping",
            "title": "Gaming-Ping & Netzwerk",
            "description": "Live Download/Upload-Sparkline, Gaming-Ping (1.1.1.1 & 8.8.8.8), Jitter & Paketverlust.",
            "minWidth": 270,
            "minHeight": 250,
            "defaultBounds": { "x": 464, "y": 40, "width": 336, "height": 276 }
        },
        {
            "id": "ai-assistant",
            "type": "ai-assistant",
            "title": "KI-Assistent & Sortierer",
            "description": "Schnellfragen, Zwischenablage-Analyse, Kontext-Shortcuts & 1-Klick-Desktop-Sortier-Assistent.",
            "minWidth": 280,
            "minHeight": 250,
            "defaultBounds": { "x": 464, "y": 332, "width": 344, "height": 310 }
        },
        {
            "id": "phone-sync",
            "type": "phone-sync",
            "title": "Smartphone-Sync & QR",
            "description": "Lokaler WLAN-Sync per QR-Code inkl. Android-APK Download, Zwischenablage, Datei-Drop & Handy anklingeln.",
            "minWidth": 280,
            "minHeight": 310,
            "defaultBounds": { "x": 464, "y": 658, "width": 348, "height": 390 }
        },
        {
            "id": "screenshot-hub",
            "type": "screenshot-hub",
            "title": "Screenshot- & Clip-Hub",
            "description": "Große HD-Vorschau für Windows-Screenshots & NVIDIA-Clips mit 1-Klick-Kopie, Lightbox & Drag-Out.",
            "minWidth": 300,
            "minHeight": 280,
            "defaultBounds": { "x": 816, "y": 824, "width": 390, "height": 360 }
        }
    ])
}

pub fn default_widgets_json() -> Value {
    let catalog = widget_catalog_json();
    let arr = catalog.as_array().cloned().unwrap_or_default();
    let widgets: Vec<Value> = arr
        .into_iter()
        .map(|meta| {
            let id = meta["id"].as_str().unwrap_or("");
            let wtype = meta["type"].as_str().unwrap_or(id);
            let title = meta["title"].as_str().unwrap_or(id);
            let bounds = &meta["defaultBounds"];
            let config = match wtype {
                "clock" => json!({
                    "style": "modern-digital",
                    "showSeconds": true,
                    "use24h": true,
                    "showGreeting": true,
                    "showWeek": true
                }),
                "sysmon" => json!({ "viewMode": "sparkline" }),
                "notes" => json!({ "text": "", "todos": [], "noteAccent": "cyan" }),
                "weather" => json!({ "city": "Berlin", "unit": "C" }),
                "calendar" => json!({ "showWeekNumbers": true }),
                "pomodoro" => json!({
                    "focusMin": 25,
                    "shortBreakMin": 5,
                    "longBreakMin": 15,
                    "soundEnabled": true
                }),
                "storage" => json!({ "warnThreshold": 85 }),
                _ => json!({}),
            };
            json!({
                "id": format!("widget-{id}"),
                "type": wtype,
                "title": title,
                "enabled": false,
                "x": bounds["x"],
                "y": bounds["y"],
                "width": bounds["width"],
                "height": bounds["height"],
                "locked": false,
                "opacityOverride": Value::Null,
                "accentOverride": Value::Null,
                "config": config
            })
        })
        .collect();
    Value::Array(widgets)
}

pub fn default_pinned_apps_json() -> Value {
    // First attempt to scan real Windows Taskbar pins (.lnk files)
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let pin_dir = PathBuf::from(appdata)
            .join("Microsoft")
            .join("Internet Explorer")
            .join("Quick Launch")
            .join("User Pinned")
            .join("TaskBar");
        if let Ok(entries) = fs::read_dir(&pin_dir) {
            let mut pins = Vec::new();
            for entry in entries.flatten() {
                let p = entry.path();
                let is_lnk = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("lnk"))
                    .unwrap_or(false);
                if !is_lnk {
                    continue;
                }
                let name = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("App")
                    .to_string();
                let full_str = p.to_string_lossy().to_string();
                pins.push(json!({
                    "id": format!("pin-tb-{}", pins.len()),
                    "name": name,
                    "path": full_str
                }));
            }
            if !pins.is_empty() {
                return Value::Array(pins);
            }
        }
    }

    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
    let win_path = PathBuf::from(&windir);
    let sys32 = win_path.join("System32");
    json!([
        {
            "id": "pin-explorer",
            "name": "Explorer",
            "path": win_path.join("explorer.exe").to_string_lossy().to_string()
        },
        {
            "id": "pin-notepad",
            "name": "Editor",
            "path": sys32.join("notepad.exe").to_string_lossy().to_string()
        },
        {
            "id": "pin-calc",
            "name": "Rechner",
            "path": sys32.join("calc.exe").to_string_lossy().to_string()
        },
        {
            "id": "pin-cmd",
            "name": "Terminal",
            "path": sys32.join("cmd.exe").to_string_lossy().to_string()
        }
    ])
}

fn insert_json_object(target: &mut Map<String, Value>, source: Value) {
    if let Value::Object(map) = source {
        for (k, v) in map {
            target.insert(k, v);
        }
    }
}

/// Creates the complete default DeskPulse Studio v2.5.0 / v3.0 config schema.
pub fn default_config_json() -> Value {
    let mut settings = Map::new();

    // Appearance & Animations
    insert_json_object(
        &mut settings,
        json!({
            "themeId": "glass-dark",
            "accentColor": "#38bdf8",
            "opacity": 0.72,
            "borderRadius": 16,
            "blurIntensity": 18,
            "animationStyle": "fluid",
            "animationSpeed": 1,
            "animWindowOpen": true,
            "animHoverEffects": true,
            "animStagger": true,
            "iconSize": 40,
            "fontScale": 1.0,
            "surfaceStyle": "glass",
            "accentBorderStrength": 35,
            "borderWidth": 1,
            "glowIntensity": 50,
            "fontFamily": "system",
            "winStyleEnabled": false,
            "winStyleCaptionMode": "theme",
            "winStyleCaptionColor": "#1e293b",
            "winStyleBorderMode": "accent",
            "winStyleBorderColor": "#38bdf8",
            "winStyleCorners": "round",
            "winStyleBackdrop": "default"
        }),
    );

    // Fences, Backups & Master Mode
    insert_json_object(
        &mut settings,
        json!({
            "fencesVisible": true,
            "fencesLocked": false,
            "snapToGrid": true,
            "snapToFences": true,
            "gridSize": 16,
            "deskPulseActive": true,
            "lastDesktopBackup": Value::Null,
            "originalWindowsBackupId": Value::Null,
            "defaultBackupId": Value::Null
        }),
    );

    // Dock & System Shell
    insert_json_object(
        &mut settings,
        json!({
            "dockEnabled": true,
            "replaceWindowsTaskbar": true,
            "reserveTaskbarSpace": true,
            "hideDockInFullscreen": true,
            "gamingMode": false,
            "dockStyle": "full",
            "dockAlign": "center",
            "startMenuAlign": "left",
            "dockPosition": "bottom",
            "dockSize": "large",
            "desktopContextMenu": true,
            "directContextMenu": false,
            "showSystemStats": true,
            "launchAtStartup": false,
            "startInTray": true,
            "lastRestoredBackupId": ""
        }),
    );

    // Hotkeys & Updates
    insert_json_object(
        &mut settings,
        json!({
            "hotkeyToggleFences": "Alt+D",
            "hotkeyDrawFence": "Alt+N",
            "hotkeyControlCenter": "Alt+C",
            "hotkeySpotlight": "Alt+Space",
            "hotkeyShelf": "Alt+S",
            "hotkeySnap": "Alt+Z",
            "hotkeyAiAssist": "Alt+A",
            "dockShowAiAssist": true,
            "autoCheckUpdates": true
        }),
    );

    // 1. Smartphone-Sync (Local LAN) & 2. Smarte KI-Widgets
    insert_json_object(
        &mut settings,
        json!({
            "phoneSyncEnabled": false,
            "phoneSyncPort": 47821,
            "phoneSyncToken": "",
            "phoneSyncClipboard": true,
            "phoneSyncFileDrop": true,
            "phoneSyncRemoteControl": true,
            "phoneSyncNotifications": true,
            "phoneSyncDropTarget": "desktop",

            "aiEnabled": true,
            "aiProvider": "local",
            "aiApiKey": "",
            "aiEndpoint": "",
            "aiModel": "gemini-flash-latest",
            "aiContextSuggestions": true,
            "aiScreenVisionDefault": true,
            "aiTtsVoice": "auto",
            "aiTtsRate": 1.04,
            "aiPersonality": "freundlich",
            "aiWebSearchEnabled": true,
            "aiVoiceHangupEnabled": true
        }),
    );

    // 3. Animierte Live-Wallpaper & Audio-Visualizer
    insert_json_object(
        &mut settings,
        json!({
            "liveWallpaperEnabled": false,
            "liveWallpaperId": "online-cyberpunk-tokyo-rain",
            "liveWallpaperMonitor": "primary",
            "liveWallpaperSelectedMonitors": "",
            "liveWallpaperPerMonitorMap": "",
            "liveWallpaperPerIndexMap": "",
            "liveWallpaperPauseFullscreen": true,
            "liveWallpaperSlideshowMin": 0,
            "liveWallpaperDim": 0.08,
            "audioVisualizerEnabled": false,
            "audioVisualizerStyle": "bars",
            "audioVisualizerPosition": "bottom",
            "audioVisualizerHeight": 220,
            "audioVisualizerOpacity": 0.9,
            "audioVisualizerSensitivity": 1.35,
            "audioVisualizerColorMode": "accent",
            "audioVisualizerCustomColor": "#38bdf8",
            "audioVisualizerSmoothing": 0.55,
            "audioVisualizerBarCount": 64,
            "audioVisualizerGlow": 16,
            "audioVisualizerMirror": false
        }),
    );

    // 4-9. Auto-Themes, Portals, Audio Mixer, Shelf, Snap Zones, Screenshot Hub
    insert_json_object(
        &mut settings,
        json!({
            "autoThemeWallpaperSync": false,
            "autoThemeScheduleEnabled": false,
            "autoThemeDayHour": 7,
            "autoThemeNightHour": 19,
            "autoThemeDayThemeId": "nordic-light",
            "autoThemeNightThemeId": "obsidian-oled",

            "folderPortalsEnabled": true,
            "fenceRulesEnabled": false,

            "perAppMixerEnabled": true,
            "audioDeviceSwitcherEnabled": true,
            "audioControlMode": "auto",
            "audioVoicemeeterBus": 0,
            "audioMasterDeviceId": "",

            "dynamicShelfEnabled": false,
            "dynamicShelfPinned": false,

            "snapZonesEnabled": true,
            "snapZonesLayoutId": "halves",
            "snapZonesGap": 8,

            "screenshotHubEnabled": true,
            "screenshotCustomDirs": ""
        }),
    );

    json!({
        "version": 1,
        "settings": Value::Object(settings),
        "fences": [],
        "fenceRules": [],
        "shelfItems": [],
        "wallpaperHistory": [],
        "widgets": default_widgets_json(),
        "dockItems": default_pinned_apps_json()
    })
}

/// Deep-merges a parsed config JSON with default values, preserving ALL unknown/future keys
/// at the top level, in `settings`, in `widgets`, and in `widgets[].config`.
fn merge_with_defaults(parsed: Value) -> Value {
    let defaults = default_config_json();
    let parsed_obj = match parsed {
        Value::Object(map) => map,
        _ => return defaults,
    };

    let mut out = defaults.as_object().cloned().unwrap_or_default();

    // Preserve ALL top-level keys from parsed (including unknown/future keys)
    for (k, v) in &parsed_obj {
        out.insert(k.clone(), v.clone());
    }

    // Deep-merge settings: defaults underneath, parsed settings on top (preserving unknown keys)
    let mut merged_settings = defaults["settings"].as_object().cloned().unwrap_or_default();
    if let Some(saved_settings) = parsed_obj.get("settings").and_then(Value::as_object) {
        for (k, v) in saved_settings {
            merged_settings.insert(k.clone(), v.clone());
        }
    }
    // Keep `defaultBackupId` and `originalWindowsBackupId` synchronized if only one is populated
    let orig_id = merged_settings
        .get("originalWindowsBackupId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let def_id = merged_settings
        .get("defaultBackupId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if orig_id.is_some() && def_id.is_none() {
        merged_settings.insert("defaultBackupId".to_string(), Value::String(orig_id.unwrap()));
    } else if def_id.is_some() && orig_id.is_none() {
        merged_settings.insert(
            "originalWindowsBackupId".to_string(),
            Value::String(def_id.unwrap()),
        );
    }
    out.insert("settings".to_string(), Value::Object(merged_settings));

    // Merge widgets by `id`, deep-merging `config` and preserving extra widgets & fields
    let saved_widgets = parsed_obj
        .get("widgets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut saved_map: HashMap<String, Value> = HashMap::new();
    for w in &saved_widgets {
        if let Some(id) = w.get("id").and_then(Value::as_str) {
            saved_map.insert(id.to_string(), w.clone());
        }
    }

    let mut merged_widgets: Vec<Value> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    if let Some(def_widgets) = defaults["widgets"].as_array() {
        for def_w in def_widgets {
            let id = def_w.get("id").and_then(Value::as_str).unwrap_or("");
            if !id.is_empty() {
                seen_ids.insert(id.to_string());
            }
            if let Some(existing) = saved_map.get(id) {
                let mut merged = def_w.as_object().cloned().unwrap_or_default();
                if let Some(ex_obj) = existing.as_object() {
                    for (k, v) in ex_obj {
                        merged.insert(k.clone(), v.clone());
                    }
                }
                let mut merged_cfg = def_w
                    .get("config")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                if let Some(ex_cfg) = existing.get("config").and_then(Value::as_object) {
                    for (k, v) in ex_cfg {
                        merged_cfg.insert(k.clone(), v.clone());
                    }
                }
                merged.insert("config".to_string(), Value::Object(merged_cfg));
                merged_widgets.push(Value::Object(merged));
            } else {
                merged_widgets.push(def_w.clone());
            }
        }
    }
    for extra in saved_widgets {
        let id = extra.get("id").and_then(Value::as_str).unwrap_or("");
        if id.is_empty() || !seen_ids.contains(id) {
            if !id.is_empty() {
                seen_ids.insert(id.to_string());
            }
            merged_widgets.push(extra);
        }
    }
    out.insert("widgets".to_string(), Value::Array(merged_widgets));

    // Ensure array collections stay valid arrays if missing or corrupt
    for key in ["fences", "fenceRules", "shelfItems", "wallpaperHistory", "dockItems"] {
        let valid = parsed_obj.get(key).map(Value::is_array).unwrap_or(false);
        if valid {
            if let Some(arr) = parsed_obj.get(key) {
                out.insert(key.to_string(), arr.clone());
            }
        } else {
            out.insert(key.to_string(), defaults[key].clone());
        }
    }

    Value::Object(out)
}

fn load_config_from_disk(path: &Path) -> Value {
    let bak_path = path.with_file_name(format!(
        "{}.bak",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("deskpulse-config.json")
    ));

    if path.exists() {
        if let Some(parsed) = read_json_file(path) {
            if parsed.is_object() {
                return merge_with_defaults(parsed);
            }
        }
        // Preserve corrupt file for user recovery
        let corrupt_path = path.with_file_name(format!(
            "{}.corrupt-{}.json",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("deskpulse-config.json"),
            now_ms()
        ));
        let _ = fs::copy(path, &corrupt_path);

        if bak_path.exists() {
            if let Some(bak_parsed) = read_json_file(&bak_path) {
                if bak_parsed.is_object() {
                    let recovered = merge_with_defaults(bak_parsed);
                    let _ = atomic_write_json(path, &recovered, false);
                    return recovered;
                }
            }
        }
    } else if bak_path.exists() {
        if let Some(bak_parsed) = read_json_file(&bak_path) {
            if bak_parsed.is_object() {
                let recovered = merge_with_defaults(bak_parsed);
                let _ = atomic_write_json(path, &recovered, false);
                return recovered;
            }
        }
    }

    let fresh = default_config_json();
    let _ = atomic_write_json(path, &fresh, false);
    fresh
}

fn load_json_array_from_disk(path: &Path) -> Vec<Value> {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("data.json");
    let bak_path = path.with_file_name(format!("{file_name}.bak"));

    if path.exists() {
        if let Some(Value::Array(arr)) = read_json_file(path) {
            return arr;
        }
        // Preserve corrupt file for user recovery
        let corrupt_path = path.with_file_name(format!("{file_name}.corrupt-{}.json", now_ms()));
        let _ = fs::copy(path, &corrupt_path);

        if bak_path.exists() {
            if let Some(Value::Array(arr)) = read_json_file(&bak_path) {
                let _ = atomic_write_json(path, &Value::Array(arr.clone()), false);
                return arr;
            }
        }
    } else if bak_path.exists() {
        if let Some(Value::Array(arr)) = read_json_file(&bak_path) {
            let _ = atomic_write_json(path, &Value::Array(arr.clone()), false);
            return arr;
        }
    }

    Vec::new()
}

fn normalize_memory_exact_key(fact: &str) -> String {
    let mut out = String::with_capacity(fact.len());
    let mut last_space = true;
    for ch in fact.to_lowercase().chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    let trimmed = out.trim();
    for article in ["der ", "die ", "das "] {
        if let Some(rest) = trimmed.strip_prefix(article) {
            if !rest.is_empty() {
                return rest.to_string();
            }
        }
    }
    trimmed.to_string()
}

fn normalize_memory_token_key(fact: &str) -> String {
    const FILLERS: &[&str] = &[
        "der", "die", "das", "ein", "eine", "einen", "einem", "einer", "ist", "sind", "the", "a",
        "an", "is", "are",
    ];
    let mut tokens: Vec<String> = fact
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty() && !FILLERS.contains(t))
        .map(String::from)
        .collect();
    if tokens.is_empty() {
        return normalize_memory_exact_key(fact);
    }
    tokens.sort();
    tokens.dedup();
    tokens.join(" ")
}

fn sanitize_memory_fact(raw: &str) -> String {
    let cleaned = raw
        .trim()
        .trim_start_matches(['-', '*', '•', '▪', '◦', ' '])
        .trim();
    let collapsed: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(600).collect::<String>().trim().to_string()
}

/// Thread-safe persistent configuration & backup store for DeskPulse Studio v3.0.
#[derive(Clone)]
pub struct AppStore {
    pub config_path: PathBuf,
    state: Arc<RwLock<Value>>,
    ai_history: Arc<RwLock<Vec<Value>>>,
    ai_memories: Arc<RwLock<Vec<Value>>>,
    save_lock: Arc<Mutex<()>>,
}

impl Default for AppStore {
    fn default() -> Self {
        Self::new()
    }
}

impl AppStore {
    pub fn new() -> Self {
        Self::with_path(config_path())
    }

    pub fn with_path(path: PathBuf) -> Self {
        let initial = load_config_from_disk(&path);
        let initial_history = load_json_array_from_disk(&april_history_path_for(&path));
        let initial_memories = load_json_array_from_disk(&april_memory_path_for(&path));
        Self {
            config_path: path,
            state: Arc::new(RwLock::new(initial)),
            ai_history: Arc::new(RwLock::new(initial_history)),
            ai_memories: Arc::new(RwLock::new(initial_memories)),
            save_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn backups_dir(&self) -> PathBuf {
        backups_dir_for(&self.config_path)
    }

    pub fn ai_history_path(&self) -> PathBuf {
        april_history_path_for(&self.config_path)
    }

    pub fn ai_memory_path(&self) -> PathBuf {
        april_memory_path_for(&self.config_path)
    }

    pub fn backups_index_path(&self) -> PathBuf {
        self.backups_dir().join("index.json")
    }

    pub fn desktop_backup_path(&self) -> PathBuf {
        self.backups_dir().join("desktop-layout-backup.json")
    }

    /// Reloads configuration from disk, deep-merging any missing default settings.
    pub fn load(&self) -> Value {
        let loaded = load_config_from_disk(&self.config_path);
        let mut guard = self.state.write();
        *guard = loaded.clone();
        loaded
    }

    /// Atomically persists the current state to `deskpulse-config.json` via `.tmp` + rename.
    /// Serialized by `save_lock` so concurrent mutations can never race or overwrite newer state.
    pub fn save(&self) -> Result<(), String> {
        let _guard = self.save_lock.lock();
        let snapshot = self.state.read().clone();
        atomic_write_json(&self.config_path, &snapshot, true)
    }

    /// Returns a clone of the raw persisted state JSON.
    pub fn get_state(&self) -> Value {
        self.state.read().clone()
    }

    /// Returns the enriched state consumed by the UI (`themes`, `quickSetups`, `widgetCatalog`,
    /// `settings`, `fences`, `widgets`, `dockItems`, `wallpaperHistory`, `fenceRules`, `shelfItems`,
    /// `backups`, plus all unknown/future keys).
    pub fn get_enriched_state(&self) -> Value {
        let mut st = self.state.read().clone();
        let backups = Value::Array(self.list_backups());
        if let Some(obj) = st.as_object_mut() {
            obj.insert("themes".to_string(), themes_json());
            obj.insert("quickSetups".to_string(), quick_setups_json());
            obj.insert("widgetCatalog".to_string(), widget_catalog_json());
            obj.insert("backups".to_string(), backups);
        }
        st
    }

    /// Merges a partial settings object into `state.settings`, saves atomically, and returns enriched state.
    pub fn update_settings(&self, patch: Value) -> Value {
        if let Some(patch_obj) = patch.as_object() {
            let mut guard = self.state.write();
            if !guard["settings"].is_object() {
                guard["settings"] = Value::Object(Map::new());
            }
            if let Some(settings) = guard["settings"].as_object_mut() {
                for (k, v) in patch_obj {
                    settings.insert(k.clone(), v.clone());
                }
                // Keep backup ID aliases synchronized
                if let Some(v) = patch_obj.get("defaultBackupId") {
                    if !patch_obj.contains_key("originalWindowsBackupId") {
                        settings.insert("originalWindowsBackupId".to_string(), v.clone());
                    }
                } else if let Some(v) = patch_obj.get("originalWindowsBackupId") {
                    if !patch_obj.contains_key("defaultBackupId") {
                        settings.insert("defaultBackupId".to_string(), v.clone());
                    }
                }
            }
        }
        let _ = self.save();
        self.get_enriched_state()
    }

    /// Applies one of the 18 built-in themes by `theme_id`, saves, and returns enriched state.
    pub fn apply_theme(&self, theme_id: &str) -> Value {
        let themes = themes_json();
        let Some(theme) = themes.get(theme_id) else {
            return self.get_enriched_state();
        };

        {
            let mut guard = self.state.write();
            if let Some(settings) = guard["settings"].as_object_mut() {
                settings.insert("themeId".to_string(), theme["id"].clone());
                settings.insert("accentColor".to_string(), theme["accentColor"].clone());
                settings.insert("opacity".to_string(), theme["opacity"].clone());
                settings.insert("borderRadius".to_string(), theme["borderRadius"].clone());
                settings.insert("blurIntensity".to_string(), theme["blurIntensity"].clone());
            }
        }
        let _ = self.save();
        self.get_enriched_state()
    }

    /// Applies one of the built-in Quick Setups, preserving existing fenced items by default.
    pub fn apply_quick_setup(&self, setup_id: &str) -> Value {
        self.apply_quick_setup_with_options(setup_id, true)
    }

    pub fn apply_quick_setup_with_options(&self, setup_id: &str, keep_existing_items: bool) -> Value {
        let setups = quick_setups_json();
        let Some(setup) = setups
            .as_array()
            .and_then(|arr| arr.iter().find(|s| s["id"].as_str() == Some(setup_id)))
        else {
            return self.get_enriched_state();
        };

        let themes = themes_json();
        let theme_id = setup["themeId"].as_str().unwrap_or("glass-dark");
        let theme = themes
            .get(theme_id)
            .or_else(|| themes.get("glass-dark"))
            .cloned()
            .unwrap_or(Value::Null);

        {
            let mut guard = self.state.write();
            let existing_items: Vec<Value> = if keep_existing_items {
                guard["fences"]
                    .as_array()
                    .map(|fences| {
                        fences
                            .iter()
                            .filter_map(|f| f["items"].as_array())
                            .flatten()
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };

            if let Some(settings) = guard["settings"].as_object_mut() {
                settings.insert("themeId".to_string(), theme["id"].clone());
                settings.insert("accentColor".to_string(), theme["accentColor"].clone());
                settings.insert("opacity".to_string(), theme["opacity"].clone());
                settings.insert("borderRadius".to_string(), theme["borderRadius"].clone());
                settings.insert("blurIntensity".to_string(), theme["blurIntensity"].clone());
                settings.insert("dockEnabled".to_string(), Value::Bool(true));
                settings.insert(
                    "dockPosition".to_string(),
                    Value::String(
                        setup["dockPosition"]
                            .as_str()
                            .unwrap_or("bottom")
                            .to_string(),
                    ),
                );
                settings.insert(
                    "dockSize".to_string(),
                    Value::String(setup["dockSize"].as_str().unwrap_or("normal").to_string()),
                );
                settings.insert("fencesVisible".to_string(), Value::Bool(true));
            }

            let ts = now_ms();
            let new_fences: Vec<Value> = setup["fences"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .enumerate()
                .map(|(idx, f)| {
                    json!({
                        "id": format!("fence-{ts}-{idx}"),
                        "title": f["title"].as_str().unwrap_or("Kachel"),
                        "x": f["x"],
                        "y": f["y"],
                        "width": f["width"],
                        "height": f["height"],
                        "collapsed": false,
                        "locked": false,
                        "dockGroupId": Value::Null,
                        "accentOverride": Value::Null,
                        "opacityOverride": Value::Null,
                        "items": if idx == 0 { Value::Array(existing_items.clone()) } else { Value::Array(Vec::new()) }
                    })
                })
                .collect();

            guard["fences"] = Value::Array(new_fences);
        }

        let _ = self.save();
        self.get_enriched_state()
    }

    // -------------------------------------------------------------------------
    // Fence CRUD
    // -------------------------------------------------------------------------

    pub fn create_fence(&self, spec: Value) -> Value {
        let mut rng = rand::thread_rng();
        let rand_suffix: u16 = rng.gen_range(0..1000);
        let id = spec
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("fence-{}-{rand_suffix}", now_ms()));

        let title = spec
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Neue Kachel")
            .to_string();

        let x = spec
            .get("x")
            .and_then(Value::as_f64)
            .map(|n| n.round() as i64)
            .unwrap_or(120);
        let y = spec
            .get("y")
            .and_then(Value::as_f64)
            .map(|n| n.round() as i64)
            .unwrap_or(120);
        let width = spec
            .get("width")
            .and_then(Value::as_f64)
            .map(|n| (n.round() as i64).max(220))
            .unwrap_or(320);
        let height = spec
            .get("height")
            .and_then(Value::as_f64)
            .map(|n| (n.round() as i64).max(160))
            .unwrap_or(260);
        let items = spec
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let portal_path = spec
            .get("portalPath")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| Value::String(s.to_string()))
            .unwrap_or(Value::Null);

        let mut fence_obj = json!({
            "id": id,
            "title": title,
            "x": x,
            "y": y,
            "width": width,
            "height": height,
            "collapsed": false,
            "locked": false,
            "dockGroupId": Value::Null,
            "accentOverride": Value::Null,
            "opacityOverride": Value::Null,
            "portalPath": portal_path,
            "items": items
        });

        // Preserve any additional custom fields supplied in `spec`
        if let (Some(dst), Some(src)) = (fence_obj.as_object_mut(), spec.as_object()) {
            for (k, v) in src {
                if !dst.contains_key(k) {
                    dst.insert(k.clone(), v.clone());
                }
            }
        }

        {
            let mut guard = self.state.write();
            if !guard["fences"].is_array() {
                guard["fences"] = Value::Array(Vec::new());
            }
            if let Some(fences) = guard["fences"].as_array_mut() {
                fences.push(fence_obj.clone());
            }
            if let Some(settings) = guard["settings"].as_object_mut() {
                settings.insert("fencesVisible".to_string(), Value::Bool(true));
            }
        }

        let _ = self.save();
        fence_obj
    }

    pub fn update_fence(&self, fence_id: &str, patch: Value) -> Option<Value> {
        let updated = {
            let mut guard = self.state.write();
            let fences = guard["fences"].as_array_mut()?;
            let fence = fences
                .iter_mut()
                .find(|f| f.get("id").and_then(Value::as_str) == Some(fence_id))?;
            if let (Some(dst), Some(src)) = (fence.as_object_mut(), patch.as_object()) {
                for (k, v) in src {
                    dst.insert(k.clone(), v.clone());
                }
            }
            fence.clone()
        };
        let _ = self.save();
        Some(updated)
    }

    pub fn delete_fence(&self, fence_id: &str) -> Value {
        {
            let mut guard = self.state.write();
            if let Some(fences) = guard["fences"].as_array_mut() {
                fences.retain(|f| f.get("id").and_then(Value::as_str) != Some(fence_id));
            }
        }
        let _ = self.save();
        self.get_enriched_state()
    }

    pub fn clear_fences(&self) -> Value {
        {
            let mut guard = self.state.write();
            guard["fences"] = Value::Array(Vec::new());
        }
        let _ = self.save();
        self.get_enriched_state()
    }

    /// Adds either a single item object or an array of item objects to a fence,
    /// deduplicating by lowercase `path`.
    pub fn add_item_to_fence(&self, fence_id: &str, item_or_items: Value) -> Option<Value> {
        let incoming: Vec<Value> = match item_or_items {
            Value::Array(arr) => arr,
            Value::Object(_) => vec![item_or_items],
            _ => return None,
        };

        let updated = {
            let mut guard = self.state.write();
            let fences = guard["fences"].as_array_mut()?;
            let fence = fences
                .iter_mut()
                .find(|f| f.get("id").and_then(Value::as_str) == Some(fence_id))?;

            if !fence["items"].is_array() {
                fence["items"] = Value::Array(Vec::new());
            }
            let items = fence["items"].as_array_mut()?;

            let mut existing_paths: HashSet<String> = items
                .iter()
                .filter_map(|i| i.get("path").and_then(Value::as_str))
                .map(|s| s.to_lowercase())
                .collect();

            let mut rng = rand::thread_rng();
            let ts = now_ms();

            for item in incoming {
                let Some(path_str) = item.get("path").and_then(Value::as_str) else {
                    continue;
                };
                if path_str.is_empty() {
                    continue;
                }
                let lower = path_str.to_lowercase();
                if existing_paths.contains(&lower) {
                    continue;
                }

                let item_id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("item-{ts}-{}", rng.gen_range(0..10000)));
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(path_str)
                    .to_string();
                let original_path = item
                    .get("originalPath")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(path_str)
                    .to_string();
                let moved_from_desktop = item
                    .get("movedFromDesktop")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let is_directory = item
                    .get("isDirectory")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);

                let mut normalized = json!({
                    "id": item_id,
                    "name": name,
                    "path": path_str,
                    "originalPath": original_path,
                    "movedFromDesktop": moved_from_desktop,
                    "isDirectory": is_directory
                });

                // Preserve any extra fields on the item
                if let (Some(dst), Some(src)) = (normalized.as_object_mut(), item.as_object()) {
                    for (k, v) in src {
                        if !dst.contains_key(k) {
                            dst.insert(k.clone(), v.clone());
                        }
                    }
                }

                items.push(normalized);
                existing_paths.insert(lower);
            }

            fence.clone()
        };

        let _ = self.save();
        Some(updated)
    }

    pub fn remove_item_from_fence(&self, fence_id: &str, item_id: &str) -> Option<Value> {
        let updated = {
            let mut guard = self.state.write();
            let fences = guard["fences"].as_array_mut()?;
            let fence = fences
                .iter_mut()
                .find(|f| f.get("id").and_then(Value::as_str) == Some(fence_id))?;
            if let Some(items) = fence["items"].as_array_mut() {
                items.retain(|i| i.get("id").and_then(Value::as_str) != Some(item_id));
            }
            fence.clone()
        };
        let _ = self.save();
        Some(updated)
    }

    pub fn move_item_between_fences(
        &self,
        from_fence_id: &str,
        to_fence_id: &str,
        item_id: &str,
    ) -> Option<Value> {
        if from_fence_id == to_fence_id {
            return Some(self.get_enriched_state());
        }

        let moved = {
            let mut guard = self.state.write();
            let fences = guard["fences"].as_array_mut()?;

            let from_idx = fences
                .iter()
                .position(|f| f.get("id").and_then(Value::as_str) == Some(from_fence_id))?;
            let to_idx = fences
                .iter()
                .position(|f| f.get("id").and_then(Value::as_str) == Some(to_fence_id))?;

            let extracted = {
                let from_items = fences[from_idx]["items"].as_array_mut()?;
                let pos = from_items
                    .iter()
                    .position(|i| i.get("id").and_then(Value::as_str) == Some(item_id))?;
                from_items.remove(pos)
            };

            if !fences[to_idx]["items"].is_array() {
                fences[to_idx]["items"] = Value::Array(Vec::new());
            }
            let to_items = fences[to_idx]["items"].as_array_mut()?;
            let lower_path = extracted
                .get("path")
                .and_then(Value::as_str)
                .map(|s| s.to_lowercase());
            let already_exists = lower_path
                .as_ref()
                .map(|lp| {
                    to_items.iter().any(|i| {
                        i.get("path")
                            .and_then(Value::as_str)
                            .map(|p| p.to_lowercase() == *lp)
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false);

            if !already_exists {
                to_items.push(extracted);
            }
            true
        };

        if moved {
            let _ = self.save();
            Some(self.get_enriched_state())
        } else {
            None
        }
    }

    /// Automatically prunes items whose files/shortcuts were deleted or uninstalled from disk.
    /// Skips Live Folder Portals (which mirror their directory directly).
    /// Returns the number of removed ghost items.
    pub fn prune_missing_fence_items(&self) -> usize {
        let removed_count = {
            let mut guard = self.state.write();
            let Some(fences) = guard["fences"].as_array_mut() else {
                return 0;
            };
            let mut removed = 0usize;
            for fence in fences.iter_mut() {
                let is_portal = fence
                    .get("portalPath")
                    .and_then(Value::as_str)
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false);
                if is_portal {
                    continue;
                }
                if let Some(items) = fence["items"].as_array_mut() {
                    let before = items.len();
                    items.retain(|item| {
                        let Some(path_str) = item.get("path").and_then(Value::as_str) else {
                            return false;
                        };
                        if path_str.trim().is_empty() {
                            return false;
                        }
                        // Only prune when the actual file/shortcut on disk was deleted or uninstalled.
                        // Never prune existing shortcuts by guessing internal .lnk binary targets
                        // (which breaks on non-ASCII names like `tiptoi® Manager.lnk` or MSI/UWP shortcuts).
                        Path::new(path_str).exists()
                    });
                    removed += before.saturating_sub(items.len());
                }
            }
            removed
        };

        if removed_count > 0 {
            let _ = self.save();
        }
        removed_count
    }

    /// Finds the item's path inside a fence before removing it, so the caller can unhide it on Desktop.
    pub fn get_fence_item_path(&self, fence_id: &str, item_id: &str) -> Option<String> {
        let guard = self.state.read();
        let fences = guard["fences"].as_array()?;
        let fence = fences
            .iter()
            .find(|f| f.get("id").and_then(Value::as_str) == Some(fence_id))?;
        let items = fence["items"].as_array()?;
        let item = items
            .iter()
            .find(|i| i.get("id").and_then(Value::as_str) == Some(item_id))?;
        item.get("path")
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// Finds which non-portal fence (if any) contains screen coordinates `(x, y)` excluding `exclude_fence_id`.
    pub fn find_fence_at_point(&self, x: i64, y: i64, exclude_fence_id: &str) -> Option<String> {
        let guard = self.state.read();
        let fences = guard["fences"].as_array()?;
        for fence in fences {
            let id = fence.get("id").and_then(Value::as_str).unwrap_or("");
            if id.is_empty() || id == exclude_fence_id {
                continue;
            }
            let is_portal = fence
                .get("portalPath")
                .and_then(Value::as_str)
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
            if is_portal {
                continue;
            }
            let fx = fence.get("x").and_then(Value::as_i64).unwrap_or(0);
            let fy = fence.get("y").and_then(Value::as_i64).unwrap_or(0);
            let fw = fence.get("width").and_then(Value::as_i64).unwrap_or(320);
            let collapsed = fence.get("collapsed").and_then(Value::as_bool).unwrap_or(false);
            let fh = if collapsed {
                44
            } else {
                fence.get("height").and_then(Value::as_i64).unwrap_or(260)
            };
            if x >= fx && x <= fx + fw && y >= fy && y <= fy + fh {
                return Some(id.to_string());
            }
        }
        None
    }

    // -------------------------------------------------------------------------
    // Widget CRUD
    // -------------------------------------------------------------------------

    pub fn update_widget(&self, widget_id: &str, patch: Value) -> Option<Value> {
        let updated = {
            let mut guard = self.state.write();
            let widgets = guard["widgets"].as_array_mut()?;
            let widget = widgets
                .iter_mut()
                .find(|w| w.get("id").and_then(Value::as_str) == Some(widget_id))?;

            if let (Some(dst), Some(src)) = (widget.as_object_mut(), patch.as_object()) {
                for (k, v) in src {
                    if k == "config" {
                        if let Some(patch_cfg) = v.as_object() {
                            let mut merged_cfg = dst
                                .get("config")
                                .and_then(Value::as_object)
                                .cloned()
                                .unwrap_or_default();
                            for (ck, cv) in patch_cfg {
                                merged_cfg.insert(ck.clone(), cv.clone());
                            }
                            dst.insert("config".to_string(), Value::Object(merged_cfg));
                        }
                    } else {
                        dst.insert(k.clone(), v.clone());
                    }
                }
            }
            widget.clone()
        };
        let _ = self.save();
        Some(updated)
    }

    pub fn toggle_widget(&self, widget_id: &str, enabled: Option<bool>) -> Option<Value> {
        let updated = {
            let mut guard = self.state.write();
            let widgets = guard["widgets"].as_array_mut()?;
            let widget = widgets
                .iter_mut()
                .find(|w| w.get("id").and_then(Value::as_str) == Some(widget_id))?;
            let current = widget
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let next = enabled.unwrap_or(!current);
            if let Some(obj) = widget.as_object_mut() {
                obj.insert("enabled".to_string(), Value::Bool(next));
            }
            widget.clone()
        };
        let _ = self.save();
        Some(updated)
    }

    pub fn reset_widgets(&self) -> Value {
        let defaults = default_widgets_json();
        {
            let mut guard = self.state.write();
            guard["widgets"] = defaults.clone();
        }
        let _ = self.save();
        defaults
    }

    /// Appends a line to the `"notes"` widget's text field and saves atomically.
    pub fn append_notes_widget_text(&self, line: &str) -> bool {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return false;
        }
        let updated = {
            let mut guard = self.state.write();
            let Some(widgets) = guard["widgets"].as_array_mut() else {
                return false;
            };
            let Some(widget) = widgets.iter_mut().find(|w| {
                w.get("type").and_then(Value::as_str) == Some("notes")
                    || w.get("id").and_then(Value::as_str) == Some("widget-notes")
            }) else {
                return false;
            };
            if !widget.get("config").map(Value::is_object).unwrap_or(false) {
                widget["config"] = json!({});
            }
            let existing = widget["config"]
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim_end()
                .to_string();
            let next = if existing.is_empty() {
                trimmed.to_string()
            } else {
                format!("{existing}\n{trimmed}")
            };
            if let Some(cfg) = widget["config"].as_object_mut() {
                cfg.insert("text".to_string(), Value::String(next));
            }
            true
        };
        if updated {
            let _ = self.save();
        }
        updated
    }

    // -------------------------------------------------------------------------
    // Dock CRUD
    // -------------------------------------------------------------------------

    pub fn set_dock_items(&self, items: Value) -> Value {
        let arr = if items.is_array() {
            items
        } else {
            Value::Array(Vec::new())
        };
        {
            let mut guard = self.state.write();
            guard["dockItems"] = arr.clone();
        }
        let _ = self.save();
        arr
    }

    pub fn add_dock_item(&self, item: Value) -> Value {
        let Some(path_str) = item.get("path").and_then(Value::as_str) else {
            return self.state.read()["dockItems"].clone();
        };
        if path_str.is_empty() {
            return self.state.read()["dockItems"].clone();
        }

        let mut added = false;
        let result = {
            let mut guard = self.state.write();
            if !guard["dockItems"].is_array() {
                guard["dockItems"] = Value::Array(Vec::new());
            }
            let dock_items = guard["dockItems"].as_array_mut().unwrap();
            let lower = path_str.to_lowercase();
            let exists = dock_items.iter().any(|i| {
                i.get("path")
                    .and_then(Value::as_str)
                    .map(|p| p.to_lowercase() == lower)
                    .unwrap_or(false)
            });

            if !exists {
                let mut rng = rand::thread_rng();
                let id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("pin-{}-{}", now_ms(), rng.gen_range(0..1000)));
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(path_str)
                    .to_string();

                let mut entry = json!({
                    "id": id,
                    "name": name,
                    "path": path_str
                });
                if let (Some(dst), Some(src)) = (entry.as_object_mut(), item.as_object()) {
                    for (k, v) in src {
                        if !dst.contains_key(k) {
                            dst.insert(k.clone(), v.clone());
                        }
                    }
                }
                dock_items.push(entry);
                added = true;
            }
            Value::Array(dock_items.clone())
        };

        if added {
            let _ = self.save();
        }
        result
    }

    pub fn remove_dock_item(&self, item_id: &str) -> Value {
        let result = {
            let mut guard = self.state.write();
            if let Some(dock_items) = guard["dockItems"].as_array_mut() {
                dock_items.retain(|i| i.get("id").and_then(Value::as_str) != Some(item_id));
            }
            guard["dockItems"].clone()
        };
        let _ = self.save();
        result
    }

    pub fn reorder_dock_items(&self, from_id: &str, to_id: &str) -> Value {
        if from_id.is_empty() || to_id.is_empty() || from_id == to_id {
            return self.state.read()["dockItems"].clone();
        }

        let mut changed = false;
        let result = {
            let mut guard = self.state.write();
            if let Some(dock_items) = guard["dockItems"].as_array_mut() {
                let from_idx = dock_items
                    .iter()
                    .position(|i| i.get("id").and_then(Value::as_str) == Some(from_id));
                let to_idx = dock_items
                    .iter()
                    .position(|i| i.get("id").and_then(Value::as_str) == Some(to_id));
                if let (Some(f), Some(t)) = (from_idx, to_idx) {
                    let moved = dock_items.remove(f);
                    let insert_idx = t.min(dock_items.len());
                    dock_items.insert(insert_idx, moved);
                    changed = true;
                }
            }
            guard["dockItems"].clone()
        };

        if changed {
            let _ = self.save();
        }
        result
    }

    // -------------------------------------------------------------------------
    // Wallpaper History
    // -------------------------------------------------------------------------

    pub fn record_wallpaper_history(&self, item: Value, monitor_label: &str) -> Value {
        let Some(id) = item.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return self.state.read()["wallpaperHistory"].clone();
        };

        let cached = item
            .get("cached")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || item
                .get("filePath")
                .and_then(Value::as_str)
                .map(|s| !s.is_empty())
                .unwrap_or(false);

        let category = item.get("category").and_then(Value::as_str).unwrap_or("Live");
        let source = item.get("source").and_then(Value::as_str).unwrap_or(category);

        let entry = json!({
            "id": id,
            "name": item.get("name").and_then(Value::as_str).unwrap_or(id),
            "type": item.get("type").and_then(Value::as_str).unwrap_or("online-video"),
            "shaderId": item.get("shaderId").and_then(Value::as_str).unwrap_or(""),
            "fallbackShaderId": item.get("fallbackShaderId").and_then(Value::as_str).unwrap_or("aurora-borealis"),
            "source": source,
            "category": category,
            "resolution": item.get("resolution").and_then(Value::as_str).unwrap_or("HD"),
            "accentHint": item.get("accentHint").and_then(Value::as_str).unwrap_or("#38bdf8"),
            "previewGradient": item.get("previewGradient").and_then(Value::as_str).unwrap_or(""),
            "thumbnailUrl": item.get("thumbnailUrl").and_then(Value::as_str).unwrap_or(""),
            "previewVideoUrl": item.get("previewVideoUrl").and_then(Value::as_str).unwrap_or(""),
            "videoUrl": item.get("videoUrl").and_then(Value::as_str).unwrap_or(""),
            "imageUrl": item.get("imageUrl").and_then(Value::as_str).unwrap_or(""),
            "filePath": item.get("filePath").and_then(Value::as_str).unwrap_or(""),
            "cached": cached,
            "monitorLabel": monitor_label,
            "usedAt": now_ms()
        });

        let result = {
            let mut guard = self.state.write();
            let mut next = vec![entry];
            if let Some(existing) = guard["wallpaperHistory"].as_array() {
                for h in existing {
                    if h.get("id").and_then(Value::as_str) != Some(id) && next.len() < 48 {
                        next.push(h.clone());
                    }
                }
            }
            guard["wallpaperHistory"] = Value::Array(next.clone());
            Value::Array(next)
        };

        let _ = self.save();
        result
    }

    pub fn clear_wallpaper_history(&self) -> Value {
        {
            let mut guard = self.state.write();
            guard["wallpaperHistory"] = Value::Array(Vec::new());
        }
        let _ = self.save();
        Value::Array(Vec::new())
    }

    // -------------------------------------------------------------------------
    // Named Backups (backups/index.json + backups/*.json — NEVER auto-delete!)
    // -------------------------------------------------------------------------

    fn read_backups_index_raw(&self) -> Vec<Value> {
        let idx_path = self.backups_index_path();
        if let Some(Value::Array(arr)) = read_json_file(&idx_path) {
            return arr;
        }
        Vec::new()
    }

    fn write_backups_index_raw(&self, list: &[Value]) -> Result<(), String> {
        atomic_write_json(&self.backups_index_path(), &Value::Array(list.to_vec()), false)
    }

    pub fn list_backups(&self) -> Vec<Value> {
        let mut list = self.read_backups_index_raw();
        let mut known_ids: HashSet<String> = list
            .iter()
            .filter_map(|b| b.get("id").and_then(Value::as_str))
            .map(str::to_string)
            .collect();

        // Also discover any standalone backup *.json files not yet in index.json (read-only)
        let dir = self.backups_dir();
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let lower = fname.to_lowercase();
                if !lower.ends_with(".json")
                    || lower == "index.json"
                    || lower == "desktop-layout-backup.json"
                    || lower.ends_with(".icons.json")
                    || lower.contains(".tmp")
                {
                    continue;
                }
                let stem = fname.trim_end_matches(".json");
                if known_ids.contains(stem) {
                    continue;
                }
                if let Some(parsed) = read_json_file(&p) {
                    if parsed.is_object() {
                        let id = parsed
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or(stem)
                            .to_string();
                        if known_ids.contains(&id) {
                            continue;
                        }
                        let icons_candidate = dir.join(format!("{id}.icons.json"));
                        let icons_val = if icons_candidate.exists() {
                            Value::String(icons_candidate.to_string_lossy().to_string())
                        } else {
                            Value::Null
                        };
                        let name = parsed
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or(&id)
                            .to_string();
                        let created_at = parsed
                            .get("createdAt")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let fence_count = parsed
                            .get("fences")
                            .and_then(Value::as_array)
                            .map(|a| a.len())
                            .unwrap_or(0);
                        let dock_count = parsed
                            .get("dockItems")
                            .and_then(Value::as_array)
                            .map(|a| a.len())
                            .unwrap_or(0);
                        let theme_id = parsed["settings"]["themeId"]
                            .as_str()
                            .unwrap_or("glass-dark")
                            .to_string();
                        list.push(json!({
                            "id": id,
                            "name": name,
                            "createdAt": created_at,
                            "fenceCount": fence_count,
                            "dockCount": dock_count,
                            "themeId": theme_id,
                            "iconsFile": icons_val,
                            "cfgFile": p.to_string_lossy().to_string()
                        }));
                        known_ids.insert(id);
                        known_ids.insert(stem.to_string());
                    }
                }
            }
        }

        list
    }

    pub fn create_backup(&self, name: &str, icon_positions: Value) -> Result<Value, String> {
        let dir = self.backups_dir();
        fs::create_dir_all(&dir)
            .map_err(|e| format!("Failed to create backups directory: {}", e))?;

        let id = format!("bk-{}", now_ms());
        let label = {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                format!("Desktop-Backup {}", format_de_time_hm())
            } else {
                trimmed.to_string()
            }
        };

        let icons_file = dir.join(format!("{id}.icons.json"));
        let cfg_file = dir.join(format!("{id}.json"));
        let created_at = format_de_timestamp();

        let state_snap = self.state.read().clone();
        let fence_count = state_snap["fences"]
            .as_array()
            .map(|a| a.len())
            .unwrap_or(0);
        let dock_count = state_snap["dockItems"]
            .as_array()
            .map(|a| a.len())
            .unwrap_or(0);
        let theme_id = state_snap["settings"]["themeId"]
            .as_str()
            .unwrap_or("glass-dark")
            .to_string();

        let icons_file_val = if !icon_positions.is_null() {
            atomic_write_json(&icons_file, &icon_positions, false)?;
            Value::String(icons_file.to_string_lossy().to_string())
        } else {
            Value::Null
        };

        let snapshot = json!({
            "id": id,
            "name": label,
            "createdAt": created_at,
            "settings": state_snap["settings"],
            "fences": state_snap["fences"],
            "dockItems": state_snap["dockItems"],
            "widgets": state_snap["widgets"],
            "fenceRules": state_snap["fenceRules"],
            "shelfItems": state_snap["shelfItems"],
            "iconPositions": icon_positions
        });
        atomic_write_json(&cfg_file, &snapshot, false)?;

        let entry = json!({
            "id": id,
            "name": label,
            "createdAt": created_at,
            "fenceCount": fence_count,
            "dockCount": dock_count,
            "themeId": theme_id,
            "iconsFile": icons_file_val,
            "cfgFile": cfg_file.to_string_lossy().to_string()
        });

        let mut list = self.read_backups_index_raw();
        list.insert(0, entry.clone());
        self.write_backups_index_raw(&list)?;

        self.update_settings(json!({ "lastDesktopBackup": created_at }));
        Ok(entry)
    }

    /// Loads a named backup's metadata, config snapshot, and saved desktop icon positions.
    pub fn load_backup(&self, id: &str) -> Result<Value, String> {
        if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
            return Err("Invalid backup ID".to_string());
        }

        let list = self.list_backups();
        let entry = list
            .into_iter()
            .find(|b| b.get("id").and_then(Value::as_str) == Some(id))
            .ok_or_else(|| format!("Backup '{id}' not found"))?;

        let cfg_path = entry
            .get("cfgFile")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or_else(|| self.backups_dir().join(format!("{id}.json")));

        let config = if cfg_path.exists() {
            read_json_file(&cfg_path).unwrap_or(Value::Null)
        } else {
            Value::Null
        };

        let icons_path_opt = entry
            .get("iconsFile")
            .or_else(|| entry.get("regFile"))
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .filter(|p| p.exists());

        let icon_positions = if let Some(ref ip) = icons_path_opt {
            read_json_file(ip).unwrap_or_else(|| config.get("iconPositions").cloned().unwrap_or(Value::Null))
        } else {
            config.get("iconPositions").cloned().unwrap_or(Value::Null)
        };

        Ok(json!({
            "ok": true,
            "entry": entry,
            "config": config,
            "iconPositions": icon_positions,
            "iconsFile": icons_path_opt.map(|p| p.to_string_lossy().to_string())
        }))
    }

    /// Restores a named backup's config snapshot into `AppStore` safely (preserving host-specific
    /// startup/context-menu/default-backup settings) and returns the loaded backup bundle.
    pub fn restore_backup(&self, id: &str) -> Result<Value, String> {
        let loaded = self.load_backup(id)?;
        let entry = &loaded["entry"];
        let snap = &loaded["config"];

        // Detect Original Windows Desktop Backup (pure pre-DeskPulse state: 0 fences AND 0 enabled widgets!)
        let id_lower = id.to_lowercase();
        let snap_has_enabled_widgets = snap
            .get("widgets")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .any(|w| w.get("enabled").and_then(Value::as_bool).unwrap_or(false))
            })
            .unwrap_or(false);
        let snap_fences_empty = snap
            .get("fences")
            .and_then(Value::as_array)
            .map(|a| a.is_empty())
            .unwrap_or(true);
        let entry_fence_count_zero = entry.get("fenceCount").and_then(Value::as_u64) == Some(0);
        let is_original_backup = id_lower.contains("original")
            || id_lower.starts_with("bk-orig-")
            || entry
                .get("isOriginal")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            || entry
                .get("protected")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            || snap
                .get("isOriginal")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            || snap
                .get("protected")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            || ((entry_fence_count_zero || snap_fences_empty) && !snap_has_enabled_widgets);

        if snap.is_object() || is_original_backup {
            {
                let mut guard = self.state.write();
                if snap.is_object() {
                    let prev_backup_stamp = guard["settings"]["lastDesktopBackup"].clone();
                    let prev_orig_id = guard["settings"]["originalWindowsBackupId"].clone();
                    let prev_def_id = guard["settings"]["defaultBackupId"].clone();
                    let prev_launch = guard["settings"]["launchAtStartup"].clone();
                    let prev_tray = guard["settings"]["startInTray"].clone();
                    let prev_ctx = guard["settings"]["desktopContextMenu"].clone();
                    let prev_direct = guard["settings"]["directContextMenu"].clone();

                    if let (Some(dst), Some(src)) = (
                        guard["settings"].as_object_mut(),
                        snap.get("settings").and_then(Value::as_object),
                    ) {
                        for (k, v) in src {
                            dst.insert(k.clone(), v.clone());
                        }
                        if !prev_backup_stamp.is_null() {
                            dst.insert("lastDesktopBackup".to_string(), prev_backup_stamp);
                        }
                        if !prev_orig_id.is_null() {
                            dst.insert("originalWindowsBackupId".to_string(), prev_orig_id);
                        }
                        if !prev_def_id.is_null() {
                            dst.insert("defaultBackupId".to_string(), prev_def_id);
                        }
                        dst.insert("launchAtStartup".to_string(), prev_launch);
                        dst.insert("startInTray".to_string(), prev_tray);
                        dst.insert("desktopContextMenu".to_string(), prev_ctx);
                        dst.insert("directContextMenu".to_string(), prev_direct);
                        dst.insert("lastRestoredBackupId".to_string(), json!(id));
                        dst.insert("fencesVisible".to_string(), Value::Bool(true));
                        dst.insert("deskPulseActive".to_string(), Value::Bool(true));
                    }
                }

                // Original Windows Backup: always clear fences to [] AND disable all widgets.
                // Normal profile backup: restore saved fences, widgets, dockItems, rules & shelf.
                if is_original_backup {
                    guard["fences"] = Value::Array(Vec::new());
                    if let Some(arr) = guard["widgets"].as_array_mut() {
                        for w in arr.iter_mut() {
                            if let Some(obj) = w.as_object_mut() {
                                obj.insert("enabled".to_string(), Value::Bool(false));
                            }
                        }
                    }
                } else {
                    if let Some(fences) = snap.get("fences").and_then(Value::as_array) {
                        guard["fences"] = Value::Array(fences.clone());
                    }
                    if let Some(widgets) = snap.get("widgets").and_then(Value::as_array) {
                        if !widgets.is_empty() {
                            guard["widgets"] = Value::Array(widgets.clone());
                        }
                    }
                }

                if let Some(dock) = snap.get("dockItems").and_then(Value::as_array) {
                    if !dock.is_empty() {
                        guard["dockItems"] = Value::Array(dock.clone());
                    }
                }
                if let Some(rules) = snap.get("fenceRules").and_then(Value::as_array) {
                    guard["fenceRules"] = Value::Array(rules.clone());
                }
                if let Some(shelf) = snap.get("shelfItems").and_then(Value::as_array) {
                    guard["shelfItems"] = Value::Array(shelf.clone());
                }
            }
            self.save()?;
        }
        Ok(loaded)
    }

    /// Deletes a named backup. Protects the sole remaining default/original backup from deletion.
    pub fn delete_backup(&self, id: &str) -> Result<Vec<Value>, String> {
        let list = self.read_backups_index_raw();
        let current_default = self.get_default_backup_id();

        if current_default.as_deref() == Some(id) && list.len() <= 1 {
            return Ok(list);
        }

        let target = list
            .iter()
            .find(|b| b.get("id").and_then(Value::as_str) == Some(id))
            .cloned();
        let next: Vec<Value> = list
            .into_iter()
            .filter(|b| b.get("id").and_then(Value::as_str) != Some(id))
            .collect();

        let default_backup_key = normalize_path_key(&self.desktop_backup_path());
        let mut still_used: HashSet<String> = HashSet::new();
        for b in &next {
            for field in ["iconsFile", "regFile", "cfgFile"] {
                if let Some(p) = b.get(field).and_then(Value::as_str) {
                    if !p.is_empty() {
                        still_used.insert(normalize_path_key(Path::new(p)));
                    }
                }
            }
        }

        let safe_unlink = |file_opt: Option<&str>| {
            let Some(f) = file_opt else { return };
            if f.is_empty() {
                return;
            }
            let p = Path::new(f);
            let key = normalize_path_key(p);
            if key == default_backup_key || still_used.contains(&key) {
                return;
            }
            if p.exists() {
                let _ = fs::remove_file(p);
            }
        };

        if let Some(ref t) = target {
            safe_unlink(t.get("iconsFile").and_then(Value::as_str));
            safe_unlink(t.get("regFile").and_then(Value::as_str));
            safe_unlink(t.get("cfgFile").and_then(Value::as_str));
        }

        self.write_backups_index_raw(&next)?;

        if current_default.as_deref() == Some(id) {
            let replacement = resolve_fallback_default_backup(&next);
            let val = replacement
                .map(Value::String)
                .unwrap_or(Value::Null);
            self.update_settings(json!({
                "originalWindowsBackupId": val,
                "defaultBackupId": val
            }));
        }

        Ok(next)
    }

    pub fn set_default_backup(&self, id: &str) -> Result<Value, String> {
        let list = self.list_backups();
        let target = list
            .into_iter()
            .find(|b| b.get("id").and_then(Value::as_str) == Some(id))
            .ok_or_else(|| format!("Backup '{id}' not found"))?;

        let name = target
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_string();

        self.update_settings(json!({
            "originalWindowsBackupId": id,
            "defaultBackupId": id
        }));

        Ok(json!({
            "ok": true,
            "id": id,
            "name": name
        }))
    }

    pub fn get_default_backup_id(&self) -> Option<String> {
        let guard = self.state.read();
        guard["settings"]
            .get("defaultBackupId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                guard["settings"]
                    .get("originalWindowsBackupId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            })
            .map(str::to_string)
    }

    // -------------------------------------------------------------------------
    // Shelf & Auto-Sort Rules
    // -------------------------------------------------------------------------

    pub fn set_shelf_items(&self, items: Value) -> Value {
        let arr = if items.is_array() {
            items
        } else {
            Value::Array(Vec::new())
        };
        {
            let mut guard = self.state.write();
            guard["shelfItems"] = arr.clone();
        }
        let _ = self.save();
        arr
    }

    pub fn set_fence_rules(&self, rules: Value) -> Value {
        let arr = if rules.is_array() {
            rules
        } else {
            Value::Array(Vec::new())
        };
        {
            let mut guard = self.state.write();
            guard["fenceRules"] = arr.clone();
        }
        let _ = self.save();
        arr
    }

    // -------------------------------------------------------------------------
    // April Permanent Chat History (`april-history.json`) & Long-Term Memory (`april-memory.json`)
    // -------------------------------------------------------------------------

    fn save_ai_history(&self) -> Result<(), String> {
        let _guard = self.save_lock.lock();
        let snapshot = self.ai_history.read().clone();
        atomic_write_json(&self.ai_history_path(), &Value::Array(snapshot), true)
    }

    fn save_ai_memories(&self) -> Result<(), String> {
        let _guard = self.save_lock.lock();
        let snapshot = self.ai_memories.read().clone();
        atomic_write_json(&self.ai_memory_path(), &Value::Array(snapshot), true)
    }

    /// Returns April's full persistent chat history (up to 500 messages).
    pub fn get_ai_history(&self) -> Vec<Value> {
        self.ai_history.read().clone()
    }

    /// Returns the last `limit` chat turns formatted as `ChatTurn` for LLM context.
    pub fn get_ai_chat_turns(&self, limit: usize) -> Vec<crate::ai_tts::ChatTurn> {
        if limit == 0 {
            return Vec::new();
        }
        let guard = self.ai_history.read();
        let mut turns: Vec<crate::ai_tts::ChatTurn> = guard
            .iter()
            .filter_map(|entry| {
                let text = entry
                    .get("text")
                    .and_then(Value::as_str)
                    .or_else(|| entry.get("content").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())?;
                let raw_role = entry
                    .get("role")
                    .and_then(Value::as_str)
                    .unwrap_or("user")
                    .trim()
                    .to_lowercase();
                let role = match raw_role.as_str() {
                    "assistant" | "model" | "bot" => "assistant".to_string(),
                    _ => "user".to_string(),
                };
                Some(crate::ai_tts::ChatTurn {
                    role,
                    text: Some(text.to_string()),
                    content: None,
                })
            })
            .collect();
        if turns.len() > limit {
            turns.split_off(turns.len() - limit)
        } else {
            turns
        }
    }

    /// Appends a message to April's permanent history (retaining up to 500 messages)
    /// and atomically persists `april-history.json`.
    pub fn append_ai_history(
        &self,
        role: &str,
        text: &str,
        actions: Vec<Value>,
        memories: Vec<String>,
        source: &str,
    ) -> Value {
        let norm_role = match role.trim().to_lowercase().as_str() {
            "assistant" | "model" | "bot" => "assistant",
            _ => "user",
        };
        let clean_text = text.trim().to_string();
        let norm_source = {
            let s = source.trim();
            if s.is_empty() {
                "assist"
            } else {
                s
            }
        };
        let clean_memories: Vec<Value> = memories
            .into_iter()
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
            .map(Value::String)
            .collect();

        let ts = now_ms();
        let mut rng = rand::thread_rng();
        let id = format!("msg-{ts}-{}", rng.gen_range(0..10000));

        let entry = json!({
            "id": id,
            "role": norm_role,
            "text": clean_text,
            "actions": Value::Array(actions),
            "memories": Value::Array(clean_memories),
            "source": norm_source,
            "ts": ts
        });

        if clean_text.is_empty()
            && entry["actions"].as_array().map(|a| a.is_empty()).unwrap_or(true)
            && entry["memories"].as_array().map(|m| m.is_empty()).unwrap_or(true)
        {
            return entry;
        }

        {
            let mut guard = self.ai_history.write();
            guard.push(entry.clone());
            if guard.len() > MAX_AI_HISTORY_MESSAGES {
                let excess = guard.len() - MAX_AI_HISTORY_MESSAGES;
                guard.drain(0..excess);
            }
        }
        let _ = self.save_ai_history();
        entry
    }

    /// Clears April's chat history and atomically persists the empty array.
    pub fn clear_ai_history(&self) {
        {
            let mut guard = self.ai_history.write();
            guard.clear();
        }
        let _ = self.save_ai_history();
    }

    /// Returns all permanent long-term memory entries (`{ id, fact, category, ts }`).
    pub fn get_ai_memories(&self) -> Vec<Value> {
        self.ai_memories.read().clone()
    }

    /// Returns all permanent long-term memory fact strings in chronological order.
    pub fn get_ai_memory_facts(&self) -> Vec<String> {
        self.ai_memories
            .read()
            .iter()
            .filter_map(|entry| {
                entry
                    .get("fact")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .collect()
    }

    /// Adds a permanent fact to April's long-term memory (never auto-pruned),
    /// deduplicating near-identical facts case-insensitively. Returns `None` if empty or duplicate.
    pub fn add_ai_memory(&self, fact: &str, category: &str) -> Option<Value> {
        let clean_fact = sanitize_memory_fact(fact);
        if clean_fact.chars().count() < 2 {
            return None;
        }

        let new_exact = normalize_memory_exact_key(&clean_fact);
        let new_tokens = normalize_memory_token_key(&clean_fact);
        if new_exact.is_empty() {
            return None;
        }

        let cat = {
            let c = category.trim();
            if c.is_empty() {
                "general"
            } else {
                c
            }
        };

        let created = {
            let mut guard = self.ai_memories.write();
            let duplicate = guard.iter().any(|existing| {
                let Some(ex_fact) = existing.get("fact").and_then(Value::as_str) else {
                    return false;
                };
                let ex_exact = normalize_memory_exact_key(ex_fact);
                if ex_exact == new_exact {
                    return true;
                }
                let ex_tokens = normalize_memory_token_key(ex_fact);
                !new_tokens.is_empty() && ex_tokens == new_tokens
            });
            if duplicate {
                return None;
            }

            let ts = now_ms();
            let mut rng = rand::thread_rng();
            let id = format!("mem-{ts}-{}", rng.gen_range(0..10000));
            let entry = json!({
                "id": id,
                "fact": clean_fact,
                "category": cat,
                "ts": ts
            });
            guard.push(entry.clone());
            entry
        };

        let _ = self.save_ai_memories();
        Some(created)
    }

    /// Explicitly deletes a single long-term memory by `id` and returns the remaining memories.
    pub fn delete_ai_memory(&self, id: &str) -> Vec<Value> {
        let remaining = {
            let mut guard = self.ai_memories.write();
            guard.retain(|entry| entry.get("id").and_then(Value::as_str) != Some(id));
            guard.clone()
        };
        let _ = self.save_ai_memories();
        remaining
    }

    /// Removes all long-term memories matching `keyword` (case-insensitive substring) and returns count removed.
    pub fn delete_ai_memory_matching(&self, keyword: &str) -> usize {
        let needle = keyword.trim().to_lowercase();
        if needle.is_empty() {
            return 0;
        }
        let removed = {
            let mut guard = self.ai_memories.write();
            let before = guard.len();
            guard.retain(|entry| {
                let fact = entry
                    .get("fact")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_lowercase();
                !fact.contains(&needle)
            });
            before - guard.len()
        };
        if removed > 0 {
            let _ = self.save_ai_memories();
        }
        removed
    }

    /// Explicitly clears all long-term memories and persists the empty array.
    pub fn clear_ai_memories(&self) {
        {
            let mut guard = self.ai_memories.write();
            guard.clear();
        }
        let _ = self.save_ai_memories();
    }
}

fn has_valid_layout_file(entry: &Value) -> bool {
    for key in ["iconsFile", "regFile"] {
        if let Some(p) = entry.get(key).and_then(Value::as_str) {
            if !p.is_empty() && Path::new(p).exists() {
                return true;
            }
        }
    }
    false
}

fn resolve_fallback_default_backup(list: &[Value]) -> Option<String> {
    if let Some(found) = list.iter().find(|b| {
        b.get("id")
            .and_then(Value::as_str)
            .map(|id| id.starts_with("bk-orig-"))
            .unwrap_or(false)
            && has_valid_layout_file(b)
    }) {
        return found.get("id").and_then(Value::as_str).map(str::to_string);
    }
    if let Some(found) = list.iter().find(|b| {
        b.get("id").and_then(Value::as_str) == Some(DEFAULT_ORIGINAL_BACKUP_ID)
            && has_valid_layout_file(b)
    }) {
        return found.get("id").and_then(Value::as_str).map(str::to_string);
    }
    // Fall back to oldest valid backup
    list.iter()
        .rev()
        .find(|b| has_valid_layout_file(b))
        .or_else(|| list.last())
        .and_then(|b| b.get("id").and_then(Value::as_str))
        .map(str::to_string)
}

/// Pure-Rust MS-SHLLINK (.lnk) local target path parser (zero COM, zero PowerShell, < 0.02 ms).
/// Returns `Some("C:\\...")` only when the shortcut explicitly encodes a local filesystem base path
/// (VolumeIDAndLocalBasePath). Returns `None` for UWP/MSI/virtual shortcuts so they are never falsely pruned.
#[allow(dead_code)]
fn resolve_lnk_local_target(path: &Path) -> Option<String> {
    let data = fs::read(path).ok()?;
    if data.len() < 76 {
        return None;
    }
    // HeaderSize must be 0x4C (76)
    let header_size = u32::from_le_bytes(data[0..4].try_into().ok()?);
    if header_size != 0x4C {
        return None;
    }
    let link_flags = u32::from_le_bytes(data[20..24].try_into().ok()?);
    let has_id_list = (link_flags & 0x01) != 0;
    let has_link_info = (link_flags & 0x02) != 0;
    if !has_link_info {
        return None;
    }

    let mut pos: usize = 76;
    if has_id_list {
        if pos + 2 > data.len() {
            return None;
        }
        let id_list_size = u16::from_le_bytes(data[pos..pos + 2].try_into().ok()?) as usize;
        pos = pos.checked_add(2)?.checked_add(id_list_size)?;
    }
    if pos + 28 > data.len() {
        return None;
    }
    let link_info_size = u32::from_le_bytes(data[pos..pos + 4].try_into().ok()?) as usize;
    let link_info_header_size = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().ok()?) as usize;
    let link_info_flags = u32::from_le_bytes(data[pos + 8..pos + 12].try_into().ok()?);
    let local_base_offset = u32::from_le_bytes(data[pos + 16..pos + 20].try_into().ok()?) as usize;
    let common_suffix_offset = u32::from_le_bytes(data[pos + 24..pos + 28].try_into().ok()?) as usize;

    // Bit 0 = VolumeIDAndLocalBasePath
    if (link_info_flags & 0x01) == 0 || link_info_size < 28 || pos + link_info_size > data.len() {
        return None;
    }

    // Prefer Unicode offsets if LinkInfoHeaderSize >= 0x24 (36)
    if link_info_header_size >= 0x24 && pos + 36 <= data.len() {
        let local_uni_off = u32::from_le_bytes(data[pos + 28..pos + 32].try_into().ok()?) as usize;
        let suffix_uni_off = u32::from_le_bytes(data[pos + 32..pos + 36].try_into().ok()?) as usize;
        if local_uni_off > 0 && local_uni_off < link_info_size {
            if let Some(base) = read_utf16le_z(&data[pos + local_uni_off..pos + link_info_size]) {
                let suffix = if suffix_uni_off > 0 && suffix_uni_off < link_info_size {
                    read_utf16le_z(&data[pos + suffix_uni_off..pos + link_info_size]).unwrap_or_default()
                } else {
                    String::new()
                };
                let full = format!("{base}{suffix}");
                if !full.is_empty() {
                    return Some(full);
                }
            }
        }
    }

    if local_base_offset > 0 && local_base_offset < link_info_size {
        let slice = &data[pos + local_base_offset..pos + link_info_size];
        let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
        let base = String::from_utf8_lossy(&slice[..end]).into_owned();
        let suffix = if common_suffix_offset > 0 && common_suffix_offset < link_info_size {
            let s = &data[pos + common_suffix_offset..pos + link_info_size];
            let send = s.iter().position(|&b| b == 0).unwrap_or(s.len());
            String::from_utf8_lossy(&s[..send]).into_owned()
        } else {
            String::new()
        };
        let full = format!("{base}{suffix}");
        if !full.is_empty() {
            return Some(full);
        }
    }
    None
}

#[allow(dead_code)]
fn read_utf16le_z(slice: &[u8]) -> Option<String> {
    let mut units = Vec::new();
    let mut i = 0;
    while i + 1 < slice.len() {
        let u = u16::from_le_bytes([slice[i], slice[i + 1]]);
        if u == 0 {
            break;
        }
        units.push(u);
        i += 2;
    }
    if units.is_empty() {
        None
    } else {
        String::from_utf16(&units).ok()
    }
}

#[cfg(test)]
mod april_memory_tests {
    use super::*;

    fn temp_store(tag: &str) -> (PathBuf, AppStore) {
        let dir = std::env::temp_dir().join(format!(
            "deskpulse-store-test-{tag}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::create_dir_all(&dir);
        let cfg = dir.join("deskpulse-config.json");
        let store = AppStore::with_path(cfg);
        (dir, store)
    }

    #[test]
    fn persists_history_across_restarts_and_caps_at_500() {
        let (dir, store) = temp_store("history");
        for i in 0..512 {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            store.append_ai_history(role, &format!("Nachricht #{i}"), vec![], vec![], "assist");
        }
        let hist = store.get_ai_history();
        assert_eq!(hist.len(), 500);
        assert_eq!(hist.first().unwrap()["text"], "Nachricht #12");
        assert_eq!(hist.last().unwrap()["text"], "Nachricht #511");

        let turns = store.get_ai_chat_turns(40);
        assert_eq!(turns.len(), 40);
        assert_eq!(turns.last().unwrap().text.as_deref(), Some("Nachricht #511"));

        // Reload from disk to verify persistence across restarts
        let reloaded = AppStore::with_path(dir.join("deskpulse-config.json"));
        assert_eq!(reloaded.get_ai_history().len(), 500);
        assert_eq!(reloaded.get_ai_history().last().unwrap()["text"], "Nachricht #511");

        reloaded.clear_ai_history();
        assert!(reloaded.get_ai_history().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persists_and_deduplicates_memories_without_pruning() {
        let (dir, store) = temp_store("memory");
        let m1 = store.add_ai_memory("Der Nutzer heißt Ben.", "profile");
        assert!(m1.is_some());
        // Case-insensitive & near-identical duplicates should be rejected
        assert!(store.add_ai_memory("der nutzer heißt ben!", "profile").is_none());
        assert!(store.add_ai_memory("Nutzer heißt Ben", "profile").is_none());
        // Distinct fact with different name MUST be preserved
        let m2 = store.add_ai_memory("Nutzer spielt gerne Valorant", "gaming");
        assert!(m2.is_some());

        let reloaded = AppStore::with_path(dir.join("deskpulse-config.json"));
        let facts = reloaded.get_ai_memory_facts();
        assert_eq!(facts.len(), 2);
        assert_eq!(facts[0], "Der Nutzer heißt Ben.");
        assert_eq!(facts[1], "Nutzer spielt gerne Valorant");

        let id1 = m1.unwrap()["id"].as_str().unwrap().to_string();
        let remaining = reloaded.delete_ai_memory(&id1);
        assert_eq!(remaining.len(), 1);
        assert_eq!(reloaded.get_ai_memory_facts(), vec!["Nutzer spielt gerne Valorant"]);

        reloaded.clear_ai_memories();
        assert!(reloaded.get_ai_memories().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
