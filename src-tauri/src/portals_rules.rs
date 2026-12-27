use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

// ============================================================================
// Constants
// ============================================================================

pub const DEFAULT_PORTAL_MAX_ITEMS: usize = 80;
pub const DEFAULT_SCAN_LIMIT: usize = 24;

const THUMB_CACHE_MAX: usize = 40;
const THUMB_WIDTH: u32 = 420;
const THUMB_JPEG_QUALITY: u8 = 88;
const MAX_VIDEO_SUBDIRS: usize = 60;
const MAX_CUSTOM_SUBDIRS: usize = 40;
const MAX_PROBE_ENTRIES: usize = 120;

const IGNORED_EXACT_NAMES: &[&str] = &[
    "desktop.ini",
    "thumbs.db",
    ".ds_store",
    "iconcache.db",
    "ntuser.dat",
];

const IGNORED_TEMP_EXTENSIONS: &[&str] = &[
    ".tmp",
    ".temp",
    ".crdownload",
    ".part",
    ".partial",
    ".download",
    ".opdownload",
    ".filepart",
    ".!ut",
    ".!qb",
];

const IMAGE_EXTENSIONS: &[&str] = &[".png", ".jpg", ".jpeg", ".webp"];
const VIDEO_EXTENSIONS: &[&str] = &[".mp4", ".mkv", ".webm"];

const GAME_URL_PROTOCOLS: &[&str] = &[
    "steam://",
    "com.epicgames.launcher://",
    "uplay://",
    "ubisoft://",
    "upc://",
    "origin://",
    "origin2://",
    "ea://",
    "eadm://",
    "battlenet://",
    "blizzard://",
    "goggalaxy://",
    "riotclient://",
    "xbox://",
    "ms-xbl-",
    "rockstar://",
    "playnite://",
    "itch://",
    "minecraft://",
    "roblox-player://",
];

const GAME_PATH_MARKERS: &[&str] = &[
    "\\steam\\",
    "\\steamapps\\",
    "\\epic games\\",
    "\\ubisoft\\",
    "\\ubisoft game launcher\\",
    "\\ea games\\",
    "\\origin games\\",
    "\\riot games\\",
    "\\battle.net\\",
    "\\blizzard\\",
    "\\gog galaxy\\",
    "\\gog games\\",
    "\\xboxgames\\",
    "\\rockstar games\\",
    "\\playnite\\",
    "\\minecraft\\",
    "steam.exe",
    "epicgameslauncher.exe",
    "upc.exe",
    "eadesktop.exe",
    "riotclientservices.exe",
    "battle.net.exe",
    "galaxyclient.exe",
];

const GAME_ARG_MARKERS: &[&str] = &[
    "-applaunch",
    "rungameid",
    "com.epicgames.launcher",
    "--launch-product",
    "uplay://",
    "steam://",
];

const GAME_LAUNCHER_NAME_KEYWORDS: &[&str] = &[
    "steam",
    "epic games",
    "ubisoft connect",
    "uplay",
    "battle.net",
    "riot client",
    "ea app",
    "gog galaxy",
    "playnite",
    "minecraft",
    "roblox",
    "valorant",
    "league of legends",
    "fortnite",
    "counter-strike",
    "cyberpunk 2077",
    "elden ring",
    "grand theft auto",
    "call of duty",
];

// ============================================================================
// Common Helpers
// ============================================================================

fn user_home_dir() -> PathBuf {
    if let Ok(p) = std::env::var("USERPROFILE") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    if let Ok(p) = std::env::var("HOME") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    PathBuf::from(".")
}

fn expand_env_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            if let Some(end_rel) = chars[i + 1..].iter().position(|&c| c == '%') {
                let end = i + 1 + end_rel;
                let key: String = chars[i + 1..end].iter().collect();
                if !key.is_empty() {
                    if let Ok(val) = std::env::var(&key) {
                        out.push_str(&val);
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn normalize_path_key(p: &str) -> String {
    let trimmed = p.trim().trim_end_matches(['\\', '/']);
    trimmed.replace('/', "\\").to_lowercase()
}

fn fnv1a_hex12(input: &str) -> String {
    let mut h1: u64 = 0xcbf29ce484222325;
    for b in input.as_bytes() {
        h1 ^= *b as u64;
        h1 = h1.wrapping_mul(0x100000001b3);
    }
    format!("{:012x}", h1 & 0x0000_ffff_ffff_ffff)
}

fn fnv1a_hex14(input: &str) -> String {
    let mut h1: u64 = 0xcbf29ce484222325;
    for b in input.as_bytes() {
        h1 ^= *b as u64;
        h1 = h1.wrapping_mul(0x100000001b3);
    }
    format!("{:014x}", h1 & 0x00ff_ffff_ffff_ffff)
}

fn mtime_ms(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|st| st.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn path_ext_lower(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", e.to_lowercase()))
        .unwrap_or_default()
}

// ============================================================================
// 1. Live Folder Portals
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortalPreset {
    pub id: String,
    pub name: String,
    pub path: String,
    pub exists: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortalItem {
    pub id: String,
    pub name: String,
    pub path: String,
    pub is_directory: bool,
    pub is_portal_item: bool,
    pub mtime_ms: u64,
}

pub fn get_portal_presets() -> Vec<PortalPreset> {
    let home = user_home_dir();
    let pictures = home.join("Pictures");
    let candidates = [
        ("downloads", "Downloads", home.join("Downloads")),
        ("screenshots", "Screenshots", pictures.join("Screenshots")),
        ("documents", "Dokumente", home.join("Documents")),
        ("pictures", "Bilder", pictures),
        ("videos", "Videos", home.join("Videos")),
        ("desktop", "Desktop", home.join("Desktop")),
    ];

    candidates
        .into_iter()
        .map(|(id, name, path_buf)| PortalPreset {
            id: id.into(),
            name: name.into(),
            exists: path_buf.is_dir(),
            path: path_buf.to_string_lossy().to_string(),
        })
        .collect()
}

pub fn resolve_portal_path(raw_path: &str) -> Option<PathBuf> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let home = user_home_dir();
    let lower = trimmed.to_lowercase();
    match lower.as_str() {
        "downloads" => return Some(home.join("Downloads")),
        "documents" | "dokumente" => return Some(home.join("Documents")),
        "pictures" | "bilder" => return Some(home.join("Pictures")),
        "screenshots" => return Some(home.join("Pictures").join("Screenshots")),
        "videos" => return Some(home.join("Videos")),
        "desktop" => return Some(home.join("Desktop")),
        _ => {}
    }

    let expanded = expand_env_vars(trimmed);
    if expanded == "~" {
        return Some(home);
    }
    if let Some(rest) = expanded.strip_prefix("~/").or_else(|| expanded.strip_prefix("~\\")) {
        return Some(home.join(rest));
    }
    Some(PathBuf::from(expanded))
}

pub fn is_ignored_file_name(file_name: &str) -> bool {
    let base = Path::new(file_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .trim();
    if base.is_empty() {
        return true;
    }
    let lower = base.to_lowercase();
    if IGNORED_EXACT_NAMES.contains(&lower.as_str()) {
        return true;
    }
    if lower.starts_with('.') || lower.starts_with("~$") {
        return true;
    }
    let ext = path_ext_lower(Path::new(&lower));
    if IGNORED_TEMP_EXTENSIONS.contains(&ext.as_str()) {
        return true;
    }
    if lower.ends_with(".crdownload") || lower.contains(".tmp-") || lower.contains(".tmp_") {
        return true;
    }
    false
}

fn format_portal_item_name(file_name: &str, is_directory: bool) -> String {
    if !is_directory {
        let lower = file_name.to_lowercase();
        for ext in [".lnk", ".exe", ".url"] {
            if lower.ends_with(ext) && file_name.len() > ext.len() {
                return file_name[..file_name.len() - ext.len()].to_string();
            }
        }
    }
    file_name.to_string()
}

pub fn scan_portal_items(folder_path: &str, max_items: Option<usize>) -> Vec<PortalItem> {
    let Some(resolved) = resolve_portal_path(folder_path) else {
        return Vec::new();
    };
    if !resolved.is_dir() {
        return Vec::new();
    }
    let limit = max_items
        .filter(|&n| n > 0)
        .unwrap_or(DEFAULT_PORTAL_MAX_ITEMS);

    let Ok(rd) = fs::read_dir(&resolved) else {
        return Vec::new();
    };

    let mut items = Vec::new();
    for entry in rd.flatten() {
        let entry_name = entry.file_name().to_string_lossy().to_string();
        if is_ignored_file_name(&entry_name) {
            continue;
        }
        let full_path = entry.path();
        let meta = fs::metadata(&full_path).or_else(|_| fs::symlink_metadata(&full_path));
        let Ok(stat) = meta else {
            continue;
        };
        let is_dir = stat.is_dir();
        let fp_str = full_path.to_string_lossy().to_string();
        items.push(PortalItem {
            id: format!("portal-{}", fnv1a_hex12(&normalize_path_key(&fp_str))),
            name: format_portal_item_name(&entry_name, is_dir),
            path: fp_str,
            is_directory: is_dir,
            is_portal_item: true,
            mtime_ms: mtime_ms(&stat),
        });
    }

    items.sort_by(|a, b| {
        b.is_directory
            .cmp(&a.is_directory)
            .then_with(|| b.mtime_ms.cmp(&a.mtime_ms))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    items.truncate(limit);
    items
}

// ============================================================================
// 2. Auto-Sort Fence Rules Engine
// ============================================================================

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FenceRule {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub match_type: String,
    pub pattern: String,
    #[serde(default)]
    pub target_fence_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_fence_title: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleItemInput {
    pub path: String,
    #[serde(default)]
    pub original_path: Option<String>,
    #[serde(default)]
    pub is_directory: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleFence {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub items: Vec<RuleItemInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleMatch {
    pub file_path: String,
    pub rule: FenceRule,
    pub target_fence_id: String,
}

pub fn get_rule_presets() -> Vec<FenceRule> {
    vec![
        FenceRule {
            id: "preset-images".into(),
            name: "Screenshots & Bilder".into(),
            enabled: true,
            match_type: "ext".into(),
            pattern: ".png,.jpg,.jpeg,.webp,.gif,.bmp,.svg,.heic,.avif,.tiff,.ico".into(),
            target_fence_id: String::new(),
            suggested_fence_title: Some("Bilder".into()),
        },
        FenceRule {
            id: "preset-installers".into(),
            name: "Installer & Setup".into(),
            enabled: true,
            match_type: "keyword".into(),
            pattern: "setup,installer,install,.msi,.msix,.appx".into(),
            target_fence_id: String::new(),
            suggested_fence_title: Some("Programme".into()),
        },
        FenceRule {
            id: "preset-documents".into(),
            name: "Dokumente & PDFs".into(),
            enabled: true,
            match_type: "ext".into(),
            pattern: ".pdf,.doc,.docx,.xls,.xlsx,.ppt,.pptx,.txt,.md,.rtf,.odt,.ods,.csv,.epub".into(),
            target_fence_id: String::new(),
            suggested_fence_title: Some("Dokumente".into()),
        },
        FenceRule {
            id: "preset-games".into(),
            name: "Spiele-Verknüpfungen".into(),
            enabled: true,
            match_type: "type".into(),
            pattern: "game".into(),
            target_fence_id: String::new(),
            suggested_fence_title: Some("Spiele".into()),
        },
    ]
}

pub fn create_rules_from_presets(fences: &[RuleFence]) -> Vec<FenceRule> {
    let mut by_title: HashMap<String, String> = HashMap::new();
    for f in fences {
        let key = f.title.trim().to_lowercase();
        if !key.is_empty() && !f.id.is_empty() {
            by_title.insert(key, f.id.clone());
        }
    }
    get_rule_presets()
        .into_iter()
        .map(|mut r| {
            if let Some(title) = &r.suggested_fence_title {
                if let Some(fid) = by_title.get(&title.to_lowercase()) {
                    r.target_fence_id = fid.clone();
                }
            }
            r
        })
        .collect()
}

fn read_small_text_preview(path: &Path, max_bytes: usize) -> String {
    let Ok(mut f) = File::open(path) else {
        return String::new();
    };
    let mut buf = vec![0u8; max_bytes];
    let n = f.read(&mut buf).unwrap_or(0);
    if n == 0 {
        return String::new();
    }
    let slice = &buf[..n];
    if slice.len() >= 2 && ((slice[0] == 0xff && slice[1] == 0xfe) || slice[1] == 0x00) {
        let u16s: Vec<u16> = slice
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(slice).into_owned()
    }
}

fn read_lnk_printable_text(path: &Path, max_bytes: usize) -> String {
    let Ok(mut f) = File::open(path) else {
        return String::new();
    };
    let mut buf = vec![0u8; max_bytes];
    let n = f.read(&mut buf).unwrap_or(0);
    if n == 0 {
        return String::new();
    }
    let slice = &buf[..n];
    let latin: String = slice.iter().map(|&b| b as char).collect();
    let u16s: Vec<u16> = slice
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let utf16 = String::from_utf16_lossy(&u16s).replace('\0', "");
    format!("{}\n{}", latin, utf16)
}

fn contains_game_protocol(text: &str) -> bool {
    let lower = text.to_lowercase();
    GAME_URL_PROTOCOLS.iter().any(|p| lower.contains(p))
}

fn contains_game_path_marker(text: &str) -> bool {
    let lower = text.to_lowercase().replace('/', "\\");
    GAME_PATH_MARKERS.iter().any(|m| lower.contains(m))
}

fn contains_game_arg_marker(text: &str) -> bool {
    let lower = text.to_lowercase();
    GAME_ARG_MARKERS.iter().any(|m| lower.contains(m))
}

pub fn is_game_shortcut(
    file_path: &Path,
    lower_base_name: &str,
    ext: &str,
    is_directory: bool,
) -> bool {
    if is_directory {
        return false;
    }
    if ext == ".url" {
        let content = read_small_text_preview(file_path, 8192);
        if contains_game_protocol(&content) || contains_game_path_marker(&content) {
            return true;
        }
    }
    if ext == ".lnk" {
        let raw = read_lnk_printable_text(file_path, 16384);
        if contains_game_path_marker(&raw)
            || contains_game_arg_marker(&raw)
            || contains_game_protocol(&raw)
        {
            return true;
        }
    }
    if matches!(ext, ".lnk" | ".url" | ".exe") {
        if contains_game_path_marker(&file_path.to_string_lossy()) {
            return true;
        }
        let stem = lower_base_name.strip_suffix(ext).unwrap_or(lower_base_name);
        if GAME_LAUNCHER_NAME_KEYWORDS.iter().any(|k| stem.contains(k)) {
            return true;
        }
    }
    false
}

fn parse_pattern_tokens(pattern: &str, split_spaces: bool) -> Vec<String> {
    if split_spaces {
        pattern
            .split(|c: char| matches!(c, ',' | ';' | '|') || c.is_whitespace())
            .map(|t| t.trim().to_lowercase())
            .filter(|t| !t.is_empty())
            .collect()
    } else {
        pattern
            .split([',', ';', '|'])
            .map(|t| t.trim().to_lowercase())
            .filter(|t| !t.is_empty())
            .collect()
    }
}

pub fn match_item_to_rule(
    file_path: &Path,
    rules: &[FenceRule],
    is_directory_hint: Option<bool>,
) -> Option<FenceRule> {
    if rules.is_empty() {
        return None;
    }
    let base_name = file_path.file_name()?.to_str()?;
    if is_ignored_file_name(base_name) {
        return None;
    }

    let lower_name = base_name.to_lowercase();
    let ext = path_ext_lower(file_path);
    let is_dir = is_directory_hint.unwrap_or_else(|| file_path.is_dir());
    let mut cached_game: Option<bool> = None;

    for rule in rules {
        if !rule.enabled {
            continue;
        }
        let match_type = rule.match_type.trim().to_lowercase();
        if match_type.is_empty() || rule.pattern.trim().is_empty() {
            continue;
        }

        if match_type == "ext" {
            if is_dir || ext.is_empty() {
                continue;
            }
            let matched = parse_pattern_tokens(&rule.pattern, true).into_iter().any(|t| {
                let norm = if t.starts_with('.') { t } else { format!(".{}", t) };
                norm == ext
            });
            if matched {
                return Some(rule.clone());
            }
        } else if match_type == "keyword" {
            for kw in parse_pattern_tokens(&rule.pattern, false) {
                if kw.starts_with('.') {
                    if !is_dir && ext == kw {
                        return Some(rule.clone());
                    }
                } else if lower_name.contains(&kw) {
                    return Some(rule.clone());
                }
            }
        } else if match_type == "type" {
            for t in parse_pattern_tokens(&rule.pattern, true) {
                match t.as_str() {
                    "folder" | "directory" | "dir" | "ordner" => {
                        if is_dir {
                            return Some(rule.clone());
                        }
                    }
                    "file" | "datei" => {
                        if !is_dir {
                            return Some(rule.clone());
                        }
                    }
                    "shortcut" | "link" | "verknüpfung" => {
                        if !is_dir && (ext == ".lnk" || ext == ".url") {
                            return Some(rule.clone());
                        }
                    }
                    "game" | "spiel" | "spiele" => {
                        let is_game = *cached_game.get_or_insert_with(|| {
                            is_game_shortcut(file_path, &lower_name, &ext, is_dir)
                        });
                        if is_game {
                            return Some(rule.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    None
}

pub fn evaluate_fence_rules(
    items: &[RuleItemInput],
    rules: &[FenceRule],
    fences: &[RuleFence],
) -> Vec<RuleMatch> {
    evaluate_fence_rules_with_options(items, rules, fences, true, false)
}

pub fn evaluate_fence_rules_with_options(
    items: &[RuleItemInput],
    rules: &[FenceRule],
    fences: &[RuleFence],
    skip_existing: bool,
    require_valid_target_fence: bool,
) -> Vec<RuleMatch> {
    if items.is_empty() || rules.is_empty() {
        return Vec::new();
    }

    let mut existing_paths: HashSet<String> = HashSet::new();
    if skip_existing {
        for f in fences {
            for it in &f.items {
                if !it.path.is_empty() {
                    existing_paths.insert(normalize_path_key(&it.path));
                }
                if let Some(op) = &it.original_path {
                    if !op.is_empty() {
                        existing_paths.insert(normalize_path_key(op));
                    }
                }
            }
        }
    }

    let valid_fence_ids: HashSet<&str> = fences
        .iter()
        .filter(|f| !f.id.is_empty())
        .map(|f| f.id.as_str())
        .collect();

    let effective_rules: Vec<FenceRule> = if require_valid_target_fence {
        rules
            .iter()
            .filter(|r| {
                r.enabled
                    && !r.target_fence_id.is_empty()
                    && valid_fence_ids.contains(r.target_fence_id.as_str())
            })
            .cloned()
            .collect()
    } else {
        rules.to_vec()
    };

    if effective_rules.is_empty() {
        return Vec::new();
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut matches = Vec::new();

    for entry in items {
        if entry.path.trim().is_empty() {
            continue;
        }
        let norm = normalize_path_key(&entry.path);
        if norm.is_empty() || !seen.insert(norm.clone()) {
            continue;
        }
        if skip_existing && existing_paths.contains(&norm) {
            continue;
        }

        let p = Path::new(&entry.path);
        if let Some(rule) = match_item_to_rule(p, &effective_rules, entry.is_directory) {
            let target_fence_id = rule.target_fence_id.clone();
            matches.push(RuleMatch {
                file_path: entry.path.clone(),
                rule,
                target_fence_id,
            });
        }
    }

    matches
}

// ============================================================================
// 3. Multi-Monitor Window Snap Zones (6 Presets + Exact Pixel Rects)
// ============================================================================

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapZoneNorm {
    pub id: &'static str,
    pub label: &'static str,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapLayoutPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub zones: &'static [SnapZoneNorm],
}

pub const SNAP_LAYOUTS: &[SnapLayoutPreset] = &[
    SnapLayoutPreset {
        id: "halves",
        name: "50 / 50 Split",
        description: "2 gleich große Spalten nebeneinander",
        zones: &[
            SnapZoneNorm { id: "left", label: "Links", x: 0.0, y: 0.0, w: 0.5, h: 1.0 },
            SnapZoneNorm { id: "right", label: "Rechts", x: 0.5, y: 0.0, w: 0.5, h: 1.0 },
        ],
    },
    SnapLayoutPreset {
        id: "thirds",
        name: "3 Spalten (Ultrawide)",
        description: "3 gleich große Spalten für breite Monitore",
        zones: &[
            SnapZoneNorm { id: "left", label: "Links", x: 0.0, y: 0.0, w: 1.0 / 3.0, h: 1.0 },
            SnapZoneNorm { id: "center", label: "Mitte", x: 1.0 / 3.0, y: 0.0, w: 1.0 / 3.0, h: 1.0 },
            SnapZoneNorm { id: "right", label: "Rechts", x: 2.0 / 3.0, y: 0.0, w: 1.0 / 3.0, h: 1.0 },
        ],
    },
    SnapLayoutPreset {
        id: "focus-side",
        name: "Fokus + Seitenleiste",
        description: "65 % Hauptbereich links, 35 % Seitenleiste rechts",
        zones: &[
            SnapZoneNorm { id: "main", label: "Fokus (65 %)", x: 0.0, y: 0.0, w: 0.65, h: 1.0 },
            SnapZoneNorm { id: "sidebar", label: "Seitenleiste (35 %)", x: 0.65, y: 0.0, w: 0.35, h: 1.0 },
        ],
    },
    SnapLayoutPreset {
        id: "gaming-chat",
        name: "Gaming & Chat (3 Zonen)",
        description: "60 % Hauptfenster links, 40 % rechts geteilt in Oben & Unten",
        zones: &[
            SnapZoneNorm { id: "main", label: "Hauptfenster", x: 0.0, y: 0.0, w: 0.6, h: 1.0 },
            SnapZoneNorm { id: "right-top", label: "Rechts Oben", x: 0.6, y: 0.0, w: 0.4, h: 0.5 },
            SnapZoneNorm { id: "right-bottom", label: "Rechts Unten", x: 0.6, y: 0.5, w: 0.4, h: 0.5 },
        ],
    },
    SnapLayoutPreset {
        id: "quad",
        name: "4er-Raster (2×2)",
        description: "4 gleich große Quadranten",
        zones: &[
            SnapZoneNorm { id: "top-left", label: "Oben Links", x: 0.0, y: 0.0, w: 0.5, h: 0.5 },
            SnapZoneNorm { id: "top-right", label: "Oben Rechts", x: 0.5, y: 0.0, w: 0.5, h: 0.5 },
            SnapZoneNorm { id: "bottom-left", label: "Unten Links", x: 0.0, y: 0.5, w: 0.5, h: 0.5 },
            SnapZoneNorm { id: "bottom-right", label: "Unten Rechts", x: 0.5, y: 0.5, w: 0.5, h: 0.5 },
        ],
    },
    SnapLayoutPreset {
        id: "top-bottom",
        name: "Oben / Unten (50/50)",
        description: "2 gleich große horizontale Hälften",
        zones: &[
            SnapZoneNorm { id: "top", label: "Oben", x: 0.0, y: 0.0, w: 1.0, h: 0.5 },
            SnapZoneNorm { id: "bottom", label: "Unten", x: 0.0, y: 0.5, w: 1.0, h: 0.5 },
        ],
    },
];

pub fn get_snap_layouts_map() -> BTreeMap<&'static str, SnapLayoutPreset> {
    let mut map = BTreeMap::new();
    for &preset in SNAP_LAYOUTS {
        map.insert(preset.id, preset);
    }
    map
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkArea {
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZoneNormRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputedZoneRect {
    pub id: String,
    pub index: usize,
    pub label: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub norm: ZoneNormRect,
}

fn resolve_snap_layout(layout_id: &str) -> &'static SnapLayoutPreset {
    let normalized = match layout_id.trim() {
        "focus" => "focus-side",
        "priority-grid" => "gaming-chat",
        other => other,
    };
    SNAP_LAYOUTS
        .iter()
        .find(|p| p.id == normalized)
        .unwrap_or(&SNAP_LAYOUTS[0])
}

pub fn compute_zone_rects(
    work_area: WorkArea,
    layout_id: &str,
    gap: i32,
) -> Vec<ComputedZoneRect> {
    if work_area.width <= 0 || work_area.height <= 0 {
        return Vec::new();
    }

    let wx = work_area.x;
    let wy = work_area.y;
    let ww = work_area.width.max(1);
    let wh = work_area.height.max(1);

    let max_safe_gap = (ww.min(wh) / 8).max(0);
    let g = gap.clamp(0, max_safe_gap);
    let half_floor = g / 2;
    let half_ceil = (g + 1) / 2;
    let half_exact = g as f64 / 2.0;
    let eps = 1e-6;

    let map_start = |origin: i32, span: i32, n: f64| -> i32 {
        if n <= eps {
            origin + g
        } else {
            let split = origin + (half_exact + n * ((span - g) as f64)).round() as i32;
            split + half_floor
        }
    };

    let map_end = |origin: i32, span: i32, n: f64| -> i32 {
        if n >= 1.0 - eps {
            origin + span - g
        } else {
            let split = origin + (half_exact + n * ((span - g) as f64)).round() as i32;
            split - half_ceil
        }
    };

    let preset = resolve_snap_layout(layout_id);
    preset
        .zones
        .iter()
        .enumerate()
        .map(|(idx, zone)| {
            let nx = zone.x.clamp(0.0, 1.0);
            let ny = zone.y.clamp(0.0, 1.0);
            let nw = zone.w.clamp(0.0, 1.0);
            let nh = zone.h.clamp(0.0, 1.0);
            let nx2 = (nx + nw).clamp(0.0, 1.0);
            let ny2 = (ny + nh).clamp(0.0, 1.0);

            let left = map_start(wx, ww, nx).clamp(wx, wx + ww - 1);
            let top = map_start(wy, wh, ny).clamp(wy, wy + wh - 1);
            let right = map_end(wx, ww, nx2).clamp(left + 1, wx + ww);
            let bottom = map_end(wy, wh, ny2).clamp(top + 1, wy + wh);

            ComputedZoneRect {
                id: zone.id.to_string(),
                index: idx + 1,
                label: zone.label.to_string(),
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
                norm: ZoneNormRect {
                    x: nx,
                    y: ny,
                    w: nw,
                    h: nh,
                },
            }
        })
        .collect()
}

// ============================================================================
// 4. Screenshot & NVIDIA ShadowPlay Clip Hub
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaCaptureItem {
    pub id: String,
    pub name: String,
    pub path: String,
    pub kind: String,
    pub ext: String,
    pub size_mb: f64,
    pub mtime_ms: u64,
    pub folder_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumb: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaCaptureScanResult {
    pub items: Vec<MediaCaptureItem>,
    pub folders: Vec<String>,
    pub scanned_at: u64,
}

static THUMB_LRU_CACHE: Lazy<Mutex<VecDeque<(String, String)>>> =
    Lazy::new(|| Mutex::new(VecDeque::with_capacity(THUMB_CACHE_MAX)));

pub fn clear_thumbnail_cache() {
    THUMB_LRU_CACHE.lock().clear();
}

fn is_media_ext(ext: &str) -> bool {
    IMAGE_EXTENSIONS.contains(&ext) || VIDEO_EXTENSIONS.contains(&ext)
}

fn has_media_files(dir: &Path) -> bool {
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };
    for entry in rd.flatten().take(MAX_PROBE_ENTRIES) {
        if entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            let ext = path_ext_lower(&entry.path());
            if is_media_ext(&ext) {
                return true;
            }
        }
    }
    false
}

fn collect_media_subdirs(parent: &Path, max_subdirs: usize, out: &mut Vec<PathBuf>) {
    if !parent.is_dir() {
        return;
    }
    let Ok(rd) = fs::read_dir(parent) else {
        return;
    };
    let mut checked = 0usize;
    for entry in rd.flatten() {
        if checked >= max_subdirs {
            break;
        }
        if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.starts_with('$') {
            continue;
        }
        checked += 1;
        let sub = entry.path();
        if has_media_files(&sub) {
            out.push(sub);
        }
    }
}

fn get_onedrive_roots() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    for var in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Ok(v) = std::env::var(var) {
            if !v.trim().is_empty() {
                candidates.push(PathBuf::from(v));
            }
        }
    }
    candidates.push(user_home_dir().join("OneDrive"));

    let mut seen = HashSet::new();
    let mut roots = Vec::new();
    for dir in candidates {
        if !dir.is_dir() {
            continue;
        }
        let key = normalize_path_key(&dir.to_string_lossy());
        if seen.insert(key) {
            roots.push(dir);
        }
    }
    roots
}

pub fn discover_capture_folders(custom_dirs: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut folders = Vec::new();

    let mut add_dir = |p: PathBuf| {
        if !p.is_dir() {
            return;
        }
        let s = p.to_string_lossy().to_string();
        let key = normalize_path_key(&s);
        if seen.insert(key) {
            folders.push(s);
        }
    };

    let home = user_home_dir();
    let pictures = home.join("Pictures");
    let videos = home.join("Videos");

    // 1. Standard Windows Screenshots
    add_dir(pictures.join("Screenshots"));
    add_dir(home.join("Bilder").join("Bildschirmfotos"));

    // 2. OneDrive screenshot folders (DE & EN)
    for od in get_onedrive_roots() {
        add_dir(od.join("Bilder").join("Bildschirmfotos"));
        add_dir(od.join("Pictures").join("Screenshots"));
    }

    // 3. Xbox Game Bar (Videos\Captures) & NVIDIA ShadowPlay game subfolders
    add_dir(videos.join("Captures"));
    let mut video_subs = Vec::new();
    collect_media_subdirs(&videos, MAX_VIDEO_SUBDIRS, &mut video_subs);
    for sub in video_subs {
        add_dir(sub);
    }

    // 4. User-configured custom directories (+ 1-level-deep media subfolders)
    for raw in custom_dirs {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let p = PathBuf::from(trimmed);
        if !p.is_dir() {
            continue;
        }
        add_dir(p.clone());
        let mut custom_subs = Vec::new();
        collect_media_subdirs(&p, MAX_CUSTOM_SUBDIRS, &mut custom_subs);
        for sub in custom_subs {
            add_dir(sub);
        }
    }

    folders
}

fn generate_thumbnail_data_url(file_path: &Path, mtime: u64) -> String {
    let cache_key = format!("{}:{}", normalize_path_key(&file_path.to_string_lossy()), mtime);
    {
        let mut cache = THUMB_LRU_CACHE.lock();
        if let Some(pos) = cache.iter().position(|(k, _)| k == &cache_key) {
            if let Some((k, v)) = cache.remove(pos) {
                cache.push_back((k, v.clone()));
                return v;
            }
        }
    }

    let Ok(img) = image::open(file_path) else {
        return String::new();
    };
    let resized = if img.width() > THUMB_WIDTH {
        img.resize(THUMB_WIDTH, u32::MAX, FilterType::Triangle)
    } else {
        img
    };

    let rgb = resized.to_rgb8();
    let mut jpeg_buf: Vec<u8> = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_buf, THUMB_JPEG_QUALITY);
    if encoder
        .encode(&rgb, rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)
        .is_err()
        || jpeg_buf.is_empty()
    {
        return String::new();
    }

    let data_url = format!("data:image/jpeg;base64,{}", B64.encode(&jpeg_buf));

    {
        let mut cache = THUMB_LRU_CACHE.lock();
        if cache.len() >= THUMB_CACHE_MAX {
            cache.pop_front();
        }
        cache.push_back((cache_key, data_url.clone()));
    }

    data_url
}

pub fn scan_media_captures(custom_dirs: &[String], limit: Option<usize>) -> MediaCaptureScanResult {
    let max_items = limit.unwrap_or(DEFAULT_SCAN_LIMIT).clamp(1, 200);
    let folders = discover_capture_folders(custom_dirs);
    let mut seen_files: HashSet<String> = HashSet::new();

    struct Candidate {
        full_path: PathBuf,
        name: String,
        ext: String,
        is_image: bool,
        size: u64,
        mtime: u64,
        folder_name: String,
    }

    let mut candidates: Vec<Candidate> = Vec::new();

    for folder in &folders {
        let folder_path = Path::new(folder);
        let folder_name = folder_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let Ok(rd) = fs::read_dir(folder_path) else {
            continue;
        };

        for entry in rd.flatten() {
            if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let full_path = entry.path();
            let ext = path_ext_lower(&full_path);
            if !is_media_ext(&ext) {
                continue;
            }
            let key = normalize_path_key(&full_path.to_string_lossy());
            if !seen_files.insert(key) {
                continue;
            }
            let Ok(meta) = fs::metadata(&full_path) else {
                continue;
            };
            if !meta.is_file() || meta.len() == 0 {
                continue;
            }

            candidates.push(Candidate {
                full_path,
                name: entry.file_name().to_string_lossy().to_string(),
                is_image: IMAGE_EXTENSIONS.contains(&ext.as_str()),
                ext,
                size: meta.len(),
                mtime: mtime_ms(&meta),
                folder_name: folder_name.clone(),
            });
        }
    }

    candidates.sort_by(|a, b| b.mtime.cmp(&a.mtime));
    candidates.truncate(max_items);

    let items: Vec<MediaCaptureItem> = candidates
        .into_iter()
        .map(|c| {
            let fp_str = c.full_path.to_string_lossy().to_string();
            let id = fnv1a_hex14(&format!("{}:{}", normalize_path_key(&fp_str), c.mtime));
            let size_mb = ((c.size as f64 / (1024.0 * 1024.0)) * 100.0).round() / 100.0;
            let thumb = if c.is_image {
                Some(generate_thumbnail_data_url(&c.full_path, c.mtime))
            } else {
                None
            };
            MediaCaptureItem {
                id,
                name: c.name,
                path: fp_str,
                kind: if c.is_image { "image" } else { "video" }.into(),
                ext: c.ext.trim_start_matches('.').to_string(),
                size_mb,
                mtime_ms: c.mtime,
                folder_name: c.folder_name,
                thumb,
            }
        })
        .collect();

    let scanned_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    MediaCaptureScanResult {
        items,
        folders,
        scanned_at,
    }
}

pub fn copy_image_to_clipboard(file_path: &str) -> Result<(), String> {
    let trimmed = file_path.trim();
    if trimmed.is_empty() {
        return Err("Invalid file path".into());
    }
    let p = Path::new(trimmed);
    if !p.is_file() {
        return Err("File not found".into());
    }
    let img = image::open(p).map_err(|e| format!("Unable to decode image: {}", e))?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut clipboard = arboard::Clipboard::new()
        .map_err(|e| format!("Clipboard unavailable: {}", e))?;
    clipboard
        .set_image(arboard::ImageData {
            width: w as usize,
            height: h as usize,
            bytes: Cow::Owned(rgba.into_raw()),
        })
        .map_err(|e| format!("Clipboard write failed: {}", e))
}
