use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use once_cell::sync::Lazy;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const WALLPAPER_CATEGORIES: &[&str] = &[
    "Alle",
    "Cyberpunk",
    "Neon",
    "Aurora",
    "Weltraum",
    "Natur",
    "Minimal",
    "Abstract",
    "Lo-Fi",
    "Eigene",
];

pub const SUPPORTED_VIDEO_EXTENSIONS: &[&str] = &[".mp4", ".webm"];
pub const SUPPORTED_IMAGE_EXTENSIONS: &[&str] = &[".gif", ".jpg", ".jpeg", ".png", ".webp"];
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    ".mp4", ".webm", ".gif", ".jpg", ".jpeg", ".png", ".webp",
];

static HTTP_CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .use_rustls_tls()
        .redirect(reqwest::redirect::Policy::limited(6))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/125.0 Safari/537.36")
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
});

// ============================================================================
// Data Structures
// ============================================================================

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperItem {
    pub id: String,
    pub name: String,
    pub category: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shader_id: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub accent_hint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_gradient: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zero_download: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_video_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_urls: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_shader_id: Option<String>,
    #[serde(default)]
    pub cached: bool,
    pub file_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extension: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_at: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowseOnlineOptions {
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub page: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowseOnlineResult {
    pub ok: bool,
    pub source: String,
    pub items: Vec<WallpaperItem>,
    pub page: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_more: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperDownloadProgress {
    pub id: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WallpaperDownloadTarget {
    Id(String),
    Item(Box<WallpaperItem>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadWallpaperResult {
    pub ok: bool,
    pub cached: bool,
    pub file_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    pub fallback_shader_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<WallpaperItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteCustomResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearCacheResult {
    pub ok: bool,
    pub removed_files: usize,
    pub freed_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

// ============================================================================
// Built-In 16 Shaders (60fps Live, Zero Download)
// ============================================================================

pub fn built_in_shaders() -> Vec<WallpaperItem> {
    let defs: &[(&str, &str, &str, &str, &str, &str, &str)] = &[
        (
            "shader-aurora-borealis",
            "Aurora Borealis Flow",
            "Aurora",
            "aurora-borealis",
            "Fliessende arktische Nordlichter in Smaragd, Cyan und Violett ueber einem klaren Sternenhimmel.",
            "#34d399",
            "linear-gradient(135deg, #04121f 0%, #0d4a4e 38%, #34d399 68%, #6366f1 100%)",
        ),
        (
            "shader-cyberpunk-grid",
            "Cyberpunk Neon Grid",
            "Cyberpunk",
            "cyberpunk-grid",
            "Endlose Synthwave-Neon-Perspektive mit gluehender Retro-Sonne, Skyline und elektrischem Magenta-Glow.",
            "#f43f5e",
            "linear-gradient(180deg, #0b061d 0%, #2b0f4c 42%, #f43f5e 66%, #120624 100%)",
        ),
        (
            "shader-deep-space-nebula",
            "Deep Space Nebula",
            "Weltraum",
            "deep-space-nebula",
            "Kosmische Gasnebel in Indigo, Violett und Cyan mit Tiefen-Sternenfeld und Sternschnuppen.",
            "#8b5cf6",
            "radial-gradient(circle at 30% 35%, #a855f7 0%, #312e81 42%, #090d1f 85%, #03050c 100%)",
        ),
        (
            "shader-digital-rain",
            "Digital Rain Matrix",
            "Cyberpunk",
            "digital-rain",
            "Kaskadierender digitaler Code-Regen mit leuchtenden Glyphen, Tiefenstaffelung und sanftem CRT-Schimmer.",
            "#22c55e",
            "linear-gradient(180deg, #020b06 0%, #062915 48%, #16a34a 82%, #4ade80 100%)",
        ),
        (
            "shader-liquid-plasma",
            "Liquid Plasma Waves",
            "Abstract",
            "liquid-plasma",
            "Seidige, fliessende Plasma-Wellen und schillernde Lichtkaustiken in Magenta, Blau und Violett.",
            "#ec4899",
            "linear-gradient(135deg, #1a0933 0%, #7c3aed 35%, #ec4899 70%, #38bdf8 100%)",
        ),
        (
            "shader-starfield-warp",
            "Starfield Warp",
            "Weltraum",
            "starfield-warp",
            "Hyperspace-Flug durch tausende leuchtende Sterne mit dynamischen Lichtspuren und sanfter Kamerabewegung.",
            "#38bdf8",
            "radial-gradient(circle at 50% 50%, #38bdf8 0%, #0c4a6e 26%, #050a18 72%, #02040a 100%)",
        ),
        (
            "shader-midnight-rain",
            "Midnight Raindrops",
            "Natur",
            "midnight-rain",
            "Beruhigender Nachtregen auf Glas vor sanft verschwommenen Neon-Stadtlichtern und Bokeh-Reflexen.",
            "#60a5fa",
            "linear-gradient(160deg, #070d1d 0%, #162447 45%, #1e3a5f 75%, #60a5fa 100%)",
        ),
        (
            "shader-bioluminescent-ocean",
            "Bioluminescent Ocean",
            "Natur",
            "bioluminescent-ocean",
            "Tiefsee-Wellen mit leuchtenden tuerkisen Biolumineszenz-Kaemmen und schwebendem Licht-Plankton.",
            "#06b6d4",
            "linear-gradient(180deg, #020c1b 0%, #042f4b 48%, #0891b2 78%, #22d3ee 100%)",
        ),
        (
            "shader-geometric-prism",
            "Geometric Prism Mesh",
            "Minimal",
            "geometric-prism",
            "Animiertes Low-Poly-Kristallnetz mit dynamischen Lichtreflexionen und dezenten Glas-Kanten.",
            "#a855f7",
            "linear-gradient(135deg, #0b1020 0%, #1f163b 40%, #6d28d9 75%, #c084fc 100%)",
        ),
        (
            "shader-lofi-sunset",
            "Lo-Fi Sunset Horizon",
            "Lo-Fi",
            "lofi-sunset",
            "Warmer Lo-Fi-Sonnenuntergang ueber ruhigem Wasser mit schimmernden Wellen, Wolken und Bergsilhouette.",
            "#f97316",
            "linear-gradient(180deg, #1d1135 0%, #6d2849 38%, #f97316 70%, #fbbf24 100%)",
        ),
        (
            "shader-synthwave-drive",
            "Synthwave Outrun Highway",
            "Cyberpunk",
            "synthwave-drive",
            "Endloser Nacht-Highway mit pulsierenden Neon-Leitlinien, Retro-Bergen und beat-reaktiver Horizont-Sonne.",
            "#e879f9",
            "linear-gradient(180deg, #0b0520 0%, #3b0764 45%, #e879f9 72%, #22d3ee 100%)",
        ),
        (
            "shader-fireflies-forest",
            "Mystic Fireflies Forest",
            "Natur",
            "fireflies-forest",
            "Verzauberter Nachtwald mit sanft schwebenden goldenen Gluehwuermchen und Tiefen-Nebel.",
            "#a3e635",
            "linear-gradient(180deg, #040d0a 0%, #0d2b1d 52%, #3f6212 84%, #bef264 100%)",
        ),
        (
            "shader-galaxy-vortex",
            "Spiral Galaxy Vortex",
            "Weltraum",
            "galaxy-vortex",
            "Rotierende Spiralgalaxie mit tausenden leuchtenden Sternenarmen und pulsierendem Quasar-Kern.",
            "#818cf8",
            "radial-gradient(circle at 50% 50%, #e0e7ff 0%, #6366f1 28%, #1e1b4b 64%, #020617 100%)",
        ),
        (
            "shader-neon-hexgrid",
            "Neon Cyber Hexgrid",
            "Neon",
            "neon-hexgrid",
            "Futuristisches OLED-Wabenraster mit wandernden Energie-Impulsen und Musik-Reaktion.",
            "#06b6d4",
            "linear-gradient(135deg, #020617 0%, #083344 48%, #06b6d4 82%, #38bdf8 100%)",
        ),
        (
            "shader-audio-tunnel",
            "Hyper Audio Tunnel",
            "Abstract",
            "audio-tunnel",
            "Hypnotischer 3D-Lichttunnel aus leuchtenden Ringen, der direkt im Takt deiner Musik pulsiert.",
            "#f43f5e",
            "radial-gradient(circle at 50% 50%, #38bdf8 0%, #8b5cf6 36%, #be123c 70%, #090512 100%)",
        ),
        (
            "shader-sakura-breeze",
            "Sakura Night Breeze",
            "Natur",
            "sakura-breeze",
            "Schwebende Kirschbluetenblaetter vor einer ruhigen japanischen Mondnacht mit warmem Laternen-Schimmer.",
            "#f472b6",
            "linear-gradient(160deg, #0d081d 0%, #3b1345 48%, #be185d 80%, #fbcfe8 100%)",
        ),
    ];

    defs.iter()
        .map(|&(id, name, cat, shader_id, desc, accent, grad)| WallpaperItem {
            id: id.into(),
            name: name.into(),
            category: cat.into(),
            kind: "shader".into(),
            shader_id: Some(shader_id.into()),
            description: desc.into(),
            accent_hint: accent.into(),
            preview_gradient: Some(grad.into()),
            resolution: Some("60fps Live".into()),
            zero_download: Some(true),
            cached: true,
            file_path: None,
            ..Default::default()
        })
        .collect()
}

// ============================================================================
// Curated HD Online Loops (Pexels HD + MotionBGs)
// ============================================================================

pub fn curated_online_wallpapers() -> Vec<WallpaperItem> {
    let mut list = vec![
        WallpaperItem {
            id: "online-cyberpunk-tokyo-rain".into(),
            name: "Neon Tokyo Rain Streets".into(),
            category: "Cyberpunk".into(),
            kind: "online-video".into(),
            description: "Regennasse Cyberpunk-Strassen mit leuchtenden Neon-Schildern und Spiegelungen in HD.".into(),
            accent_hint: "#f43f5e".into(),
            preview_gradient: Some("linear-gradient(135deg, #0b0618 0%, #3b0a3d 48%, #f43f5e 80%, #22d3ee 100%)".into()),
            video_url: Some("https://videos.pexels.com/video-files/3129671/3129671-hd_1920_1080_30fps.mp4".into()),
            fallback_urls: vec!["https://cdn.pixabay.com/video/2020/05/25/40130-424930032_large.mp4".into()],
            fallback_shader_id: Some("cyberpunk-grid".into()),
            resolution: Some("1080p HD".into()),
            license: Some("Pexels / CC0".into()),
            ..Default::default()
        },
        WallpaperItem {
            id: "online-cyberpunk-tunnel".into(),
            name: "Cyber Hyperdrive Tunnel".into(),
            category: "Cyberpunk".into(),
            kind: "online-video".into(),
            description: "Futuristischer Neon-Lichttunnel im nahtlosen Endlos-Loop fuer Gaming- & Creator-Setups.".into(),
            accent_hint: "#d946ef".into(),
            preview_gradient: Some("linear-gradient(135deg, #090414 0%, #4c1d95 45%, #d946ef 78%, #38bdf8 100%)".into()),
            video_url: Some("https://videos.pexels.com/video-files/3129957/3129957-hd_1920_1080_25fps.mp4".into()),
            fallback_urls: vec!["https://cdn.pixabay.com/video/2021/08/04/83866-584742525_large.mp4".into()],
            fallback_shader_id: Some("cyberpunk-grid".into()),
            resolution: Some("1080p HD".into()),
            license: Some("Pexels / CC0".into()),
            ..Default::default()
        },
        WallpaperItem {
            id: "online-neon-rings".into(),
            name: "Neon Pulse Rings".into(),
            category: "Neon".into(),
            kind: "online-video".into(),
            description: "Leuchtende Neon-Lichtringe und geometrische Reflexe in tiefem Obsidian-Schwarz.".into(),
            accent_hint: "#06b6d4".into(),
            preview_gradient: Some("linear-gradient(135deg, #030712 0%, #0e7490 50%, #22d3ee 80%, #a855f7 100%)".into()),
            video_url: Some("https://videos.pexels.com/video-files/3141208/3141208-hd_1920_1080_25fps.mp4".into()),
            fallback_urls: vec!["https://cdn.pixabay.com/video/2022/10/18/135425-761676081_large.mp4".into()],
            fallback_shader_id: Some("liquid-plasma".into()),
            resolution: Some("1080p HD".into()),
            license: Some("Pexels / CC0".into()),
            ..Default::default()
        },
        WallpaperItem {
            id: "online-neon-laser-waves".into(),
            name: "Electric Laser Waves".into(),
            category: "Neon".into(),
            kind: "online-video".into(),
            description: "Dynamische Neon-Laserwellen in Cyan und Violett mit fliessender Tiefenbewegung.".into(),
            accent_hint: "#a855f7".into(),
            preview_gradient: Some("linear-gradient(135deg, #070518 0%, #5b21b6 45%, #a855f7 76%, #38bdf8 100%)".into()),
            video_url: Some("https://videos.pexels.com/video-files/4990231/4990231-hd_1920_1080_30fps.mp4".into()),
            fallback_urls: vec!["https://cdn.pixabay.com/video/2021/04/12/70796-538877060_large.mp4".into()],
            fallback_shader_id: Some("liquid-plasma".into()),
            resolution: Some("1080p HD".into()),
            license: Some("Pexels / CC0".into()),
            ..Default::default()
        },
        WallpaperItem {
            id: "online-aurora-iceland".into(),
            name: "Iceland Northern Lights".into(),
            category: "Aurora".into(),
            kind: "online-video".into(),
            description: "Echte Zeitraffer-Aufnahme gruener und tuerkiser Polarlichter ueber islandischer Nachtlandschaft.".into(),
            accent_hint: "#10b981".into(),
            preview_gradient: Some("linear-gradient(180deg, #020d14 0%, #064e3b 48%, #10b981 78%, #34d399 100%)".into()),
            thumbnail_url: Some("https://images.pexels.com/videos/852435/free-video-852435.jpg?auto=compress&cs=tinysrgb&w=640".into()),
            video_url: Some("https://videos.pexels.com/video-files/852435/852435-hd_1920_1080_30fps.mp4".into()),
            fallback_shader_id: Some("aurora-borealis".into()),
            resolution: Some("1080p HD".into()),
            license: Some("Pexels / CC0".into()),
            ..Default::default()
        },
        WallpaperItem {
            id: "mb-8980".into(),
            name: "Lucy’s Apartment (Cyberpunk)".into(),
            category: "Cyberpunk".into(),
            kind: "online-video".into(),
            source: Some("MotionBGs".into()),
            description: "Animiertes Cyberpunk-Edgerunners-Fenster mit Neon-Skyline und sanftem Lichtspiel.".into(),
            accent_hint: "#f43f5e".into(),
            preview_gradient: Some("linear-gradient(135deg, #0d0521 0%, #701a75 50%, #f43f5e 100%)".into()),
            thumbnail_url: Some("https://motionbgs.com/i/c/546x308/media/8980/lucys-apartment.3840x2160.jpg".into()),
            preview_video_url: Some("https://motionbgs.com/media/8980/lucys-apartment.960x540.mp4".into()),
            video_url: Some("https://motionbgs.com/media/8980/lucys-apartment.1920x1080.mp4".into()),
            fallback_urls: vec![
                "https://motionbgs.com/dl/hd/8980".into(),
                "https://motionbgs.com/media/8980/lucys-apartment.960x540.mp4".into(),
            ],
            fallback_shader_id: Some("cyberpunk-grid".into()),
            resolution: Some("1080p HD".into()),
            license: Some("MotionBGs".into()),
            ..Default::default()
        },
        WallpaperItem {
            id: "mb-10477".into(),
            name: "Ghost of Night City".into(),
            category: "Cyberpunk".into(),
            kind: "online-video".into(),
            source: Some("MotionBGs".into()),
            description: "Atmosphaerische 4K-Cyberpunk-Szene mit Regen, Neon-Spiegelungen und animierter Beleuchtung.".into(),
            accent_hint: "#38bdf8".into(),
            preview_gradient: Some("linear-gradient(135deg, #020617 0%, #1e1b4b 50%, #38bdf8 100%)".into()),
            thumbnail_url: Some("https://motionbgs.com/i/c/546x308/media/10477/talia-yang-ghost-of-night-city.3840x2160.jpg".into()),
            preview_video_url: Some("https://motionbgs.com/media/10477/talia-yang-ghost-of-night-city.960x540.mp4".into()),
            video_url: Some("https://motionbgs.com/media/10477/talia-yang-ghost-of-night-city.1920x1080.mp4".into()),
            fallback_urls: vec![
                "https://motionbgs.com/dl/hd/10477".into(),
                "https://motionbgs.com/media/10477/talia-yang-ghost-of-night-city.960x540.mp4".into(),
            ],
            fallback_shader_id: Some("cyberpunk-grid".into()),
            resolution: Some("1080p HD".into()),
            license: Some("MotionBGs".into()),
            ..Default::default()
        },
        WallpaperItem {
            id: "online-space-earth-orbit".into(),
            name: "Earth From Orbit".into(),
            category: "Weltraum".into(),
            kind: "online-video".into(),
            description: "Majestaetischer Blick aus dem Orbit auf die blaue Atmosphaere und leuchtende Stadtlichter der Erde.".into(),
            accent_hint: "#38bdf8".into(),
            preview_gradient: Some("linear-gradient(150deg, #010409 0%, #0c4a6e 52%, #0284c7 80%, #7dd3fc 100%)".into()),
            thumbnail_url: Some("https://images.pexels.com/videos/854261/free-video-854261.jpg?auto=compress&cs=tinysrgb&w=640".into()),
            video_url: Some("https://videos.pexels.com/video-files/854261/854261-hd_1920_1080_30fps.mp4".into()),
            fallback_shader_id: Some("starfield-warp".into()),
            resolution: Some("1080p HD".into()),
            license: Some("Pexels / CC0".into()),
            ..Default::default()
        },
        WallpaperItem {
            id: "online-nature-ocean-waves".into(),
            name: "Midnight Ocean Swell".into(),
            category: "Natur".into(),
            kind: "online-video".into(),
            description: "Beruhigende dunkle Ozeanwellen in sanfter Zeitlupe fuer entspanntes Arbeiten.".into(),
            accent_hint: "#0ea5e9".into(),
            preview_gradient: Some("linear-gradient(180deg, #031326 0%, #075985 52%, #0ea5e9 84%, #bae6fd 100%)".into()),
            video_url: Some("https://videos.pexels.com/video-files/1093662/1093662-hd_1920_1080_30fps.mp4".into()),
            fallback_urls: vec!["https://cdn.pixabay.com/video/2020/04/18/36463-409986431_large.mp4".into()],
            fallback_shader_id: Some("bioluminescent-ocean".into()),
            resolution: Some("1080p HD".into()),
            license: Some("Pexels / CC0".into()),
            ..Default::default()
        },
        WallpaperItem {
            id: "online-nature-misty-forest".into(),
            name: "Misty Nordic Pines".into(),
            category: "Natur".into(),
            kind: "online-video".into(),
            description: "Sanft ziehender Morgennebel ueber einem tiefgruenen nordischen Kiefernwald.".into(),
            accent_hint: "#22c55e".into(),
            preview_gradient: Some("linear-gradient(180deg, #091512 0%, #14362a 48%, #15803d 82%, #86efac 100%)".into()),
            video_url: Some("https://videos.pexels.com/video-files/3571264/3571264-hd_1920_1080_30fps.mp4".into()),
            fallback_urls: vec!["https://cdn.pixabay.com/video/2020/07/30/45961-447087782_large.mp4".into()],
            fallback_shader_id: Some("midnight-rain".into()),
            resolution: Some("1080p HD".into()),
            license: Some("Pexels / CC0".into()),
            ..Default::default()
        },
        WallpaperItem {
            id: "online-minimal-dark-silk".into(),
            name: "Obsidian Dark Silk".into(),
            category: "Minimal".into(),
            kind: "online-video".into(),
            description: "Ultra-minimale dunkle Seidenwellen fuer maximalen Kontrast unter Kacheln und Widgets.".into(),
            accent_hint: "#94a3b8".into(),
            preview_gradient: Some("linear-gradient(135deg, #05070c 0%, #1e293b 52%, #475569 84%, #cbd5e1 100%)".into()),
            video_url: Some("https://videos.pexels.com/video-files/3129576/3129576-hd_1920_1080_30fps.mp4".into()),
            fallback_urls: vec!["https://cdn.pixabay.com/video/2021/09/11/88207-602915574_large.mp4".into()],
            fallback_shader_id: Some("geometric-prism".into()),
            resolution: Some("1080p HD".into()),
            license: Some("Pexels / CC0".into()),
            ..Default::default()
        },
        WallpaperItem {
            id: "online-minimal-glass-waves".into(),
            name: "Frosted Glass Ripples".into(),
            category: "Minimal".into(),
            kind: "online-video".into(),
            description: "Ruhige, lichtbrechende Glaswellen in modernem Schieferblau und Eisweiss.".into(),
            accent_hint: "#38bdf8".into(),
            preview_gradient: Some("linear-gradient(135deg, #0a1220 0%, #1e3a5f 50%, #38bdf8 86%, #e0f2fe 100%)".into()),
            video_url: Some("https://videos.pexels.com/video-files/3130182/3130182-hd_1920_1080_30fps.mp4".into()),
            fallback_urls: vec!["https://cdn.pixabay.com/video/2022/04/05/112949-696356995_large.mp4".into()],
            fallback_shader_id: Some("geometric-prism".into()),
            resolution: Some("1080p HD".into()),
            license: Some("Pexels / CC0".into()),
            ..Default::default()
        },
        WallpaperItem {
            id: "online-abstract-liquid-ink".into(),
            name: "Fluid Ink Bloom".into(),
            category: "Abstract".into(),
            kind: "online-video".into(),
            description: "Schwerelos fliessende Farbwolken in Indigo, Gold und Magenta in 1080p Zeitlupe.".into(),
            accent_hint: "#ec4899".into(),
            preview_gradient: Some("linear-gradient(135deg, #12061f 0%, #701a75 45%, #ec4899 78%, #fb923c 100%)".into()),
            video_url: Some("https://videos.pexels.com/video-files/2611250/2611250-hd_1920_1080_30fps.mp4".into()),
            fallback_urls: vec!["https://cdn.pixabay.com/video/2020/03/28/34461-402003152_large.mp4".into()],
            fallback_shader_id: Some("liquid-plasma".into()),
            resolution: Some("1080p HD".into()),
            license: Some("Pexels / CC0".into()),
            ..Default::default()
        },
        WallpaperItem {
            id: "online-abstract-gold-particles".into(),
            name: "Golden Dust Bokeh".into(),
            category: "Abstract".into(),
            kind: "online-video".into(),
            description: "Schwebende goldene Lichtpartikel und sanftes Bokeh auf tiefdunklem Studio-Hintergrund.".into(),
            accent_hint: "#f59e0b".into(),
            preview_gradient: Some("linear-gradient(135deg, #0c0905 0%, #451a03 48%, #d97706 80%, #fde68a 100%)".into()),
            video_url: Some("https://videos.pexels.com/video-files/3129977/3129977-hd_1920_1080_30fps.mp4".into()),
            fallback_urls: vec!["https://cdn.pixabay.com/video/2020/06/22/42802-432087091_large.mp4".into()],
            fallback_shader_id: Some("liquid-plasma".into()),
            resolution: Some("1080p HD".into()),
            license: Some("Pexels / CC0".into()),
            ..Default::default()
        },
        WallpaperItem {
            id: "mb-4200".into(),
            name: "Cyberpunk Cityscape Rain".into(),
            category: "Lo-Fi".into(),
            kind: "online-video".into(),
            source: Some("MotionBGs".into()),
            description: "Dunkle futuristische Skyline mit sanftem Regen und leuchtenden Stadtlichtern.".into(),
            accent_hint: "#38bdf8".into(),
            preview_gradient: Some("linear-gradient(160deg, #120d1d 0%, #1e293b 48%, #38bdf8 100%)".into()),
            thumbnail_url: Some("https://motionbgs.com/i/c/546x308/media/4200/cyberpunk-cityscape.jpg".into()),
            preview_video_url: Some("https://motionbgs.com/media/4200/cyberpunk-cityscape.960x540.mp4".into()),
            video_url: Some("https://motionbgs.com/media/4200/cyberpunk-cityscape.1920x1080.mp4".into()),
            fallback_urls: vec![
                "https://motionbgs.com/dl/hd/4200".into(),
                "https://motionbgs.com/media/4200/cyberpunk-cityscape.960x540.mp4".into(),
            ],
            fallback_shader_id: Some("midnight-rain".into()),
            resolution: Some("1080p HD".into()),
            license: Some("MotionBGs".into()),
            ..Default::default()
        },
        WallpaperItem {
            id: "online-lofi-sunset-clouds".into(),
            name: "Lo-Fi Pastel Clouds".into(),
            category: "Lo-Fi".into(),
            kind: "online-video".into(),
            description: "Sanft gleitende Abendwolken in Pastell-Orange, Rosa und Daemmerungs-Violett.".into(),
            accent_hint: "#f97316".into(),
            preview_gradient: Some("linear-gradient(180deg, #1e1338 0%, #7c2d68 44%, #f97316 78%, #fde047 100%)".into()),
            thumbnail_url: Some("https://images.pexels.com/videos/855029/free-video-855029.jpg?auto=compress&cs=tinysrgb&w=640".into()),
            video_url: Some("https://videos.pexels.com/video-files/855029/855029-hd_1920_1080_30fps.mp4".into()),
            fallback_shader_id: Some("lofi-sunset".into()),
            resolution: Some("1080p HD".into()),
            license: Some("Pexels / CC0".into()),
            ..Default::default()
        },
    ];

    for wp in &mut list {
        if wp.thumbnail_url.is_none() {
            if let Some(vurl) = &wp.video_url {
                if let Some(idx) = vurl.find("videos.pexels.com/video-files/") {
                    let after = &vurl[idx + "videos.pexels.com/video-files/".len()..];
                    if let Some(id_str) = after.split('/').next() {
                        if !id_str.is_empty()
                            && id_str.chars().all(|c| c.is_ascii_digit())
                            && id_str != "4990231"
                        {
                            wp.thumbnail_url = Some(format!(
                                "https://images.pexels.com/videos/{}/free-video-{}.jpg?auto=compress&cs=tinysrgb&w=640",
                                id_str, id_str
                            ));
                        }
                    }
                }
            }
        }
        if wp.source.is_none() {
            wp.source = Some("Pexels HD".into());
        }
    }

    list
}

// ============================================================================
// Directory & Manifest Helpers (%APPDATA%\DeskPulse Studio\wallpapers\...)
// ============================================================================

pub fn get_default_user_data_dir() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.trim().is_empty() {
            return PathBuf::from(appdata).join("DeskPulse Studio");
        }
    }
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(home)
        .join("AppData")
        .join("Roaming")
        .join("DeskPulse Studio")
}

fn resolve_user_data_dir(user_data_dir: Option<&Path>) -> PathBuf {
    match user_data_dir {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => get_default_user_data_dir(),
    }
}

pub fn get_wallpapers_dir(user_data_dir: Option<&Path>) -> PathBuf {
    resolve_user_data_dir(user_data_dir).join("wallpapers")
}

pub fn get_custom_wallpapers_dir(user_data_dir: Option<&Path>) -> PathBuf {
    get_wallpapers_dir(user_data_dir).join("custom")
}

pub fn get_cache_wallpapers_dir(user_data_dir: Option<&Path>) -> PathBuf {
    get_wallpapers_dir(user_data_dir).join("cache")
}

fn get_custom_manifest_path(user_data_dir: Option<&Path>) -> PathBuf {
    get_custom_wallpapers_dir(user_data_dir).join("manifest.json")
}

fn get_downloaded_manifest_path(user_data_dir: Option<&Path>) -> PathBuf {
    get_cache_wallpapers_dir(user_data_dir).join("downloaded-manifest.json")
}

fn sanitize_id(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    let truncated: String = trimmed.chars().take(80).collect();
    if truncated.is_empty() {
        "wallpaper".to_string()
    } else {
        truncated
    }
}

fn fnv1a_hex6(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in input.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:06x}", hash & 0x00ff_ffff)
}

fn write_json_atomic<T: Serialize>(path: &Path, data: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let payload = serde_json::to_string_pretty(data).map_err(|e| e.to_string())?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let tmp = path.with_extension(format!("json.tmp-{}-{}", std::process::id(), stamp));
    fs::write(&tmp, &payload).map_err(|e| e.to_string())?;
    if fs::rename(&tmp, path).is_err() {
        fs::write(path, &payload).map_err(|e| e.to_string())?;
        let _ = fs::remove_file(&tmp);
    }
    Ok(())
}

fn classify_extension(ext: &str) -> Option<&'static str> {
    let lower = ext.to_lowercase();
    if SUPPORTED_VIDEO_EXTENSIONS.contains(&lower.as_str()) {
        Some("custom-video")
    } else if SUPPORTED_IMAGE_EXTENSIONS.contains(&lower.as_str()) {
        Some("custom-image")
    } else {
        None
    }
}

fn get_cached_file_path(user_data_dir: &Path, item_id: &str) -> Option<String> {
    let safe_id = sanitize_id(item_id);
    let cache_dir = get_cache_wallpapers_dir(Some(user_data_dir));
    for ext in ["mp4", "webm", "jpg", "jpeg", "png", "webp"] {
        let candidate = cache_dir.join(format!("{}.{}", safe_id, ext));
        if let Ok(meta) = fs::metadata(&candidate) {
            if meta.is_file() && meta.len() > 4096 {
                return Some(candidate.to_string_lossy().to_string());
            }
        }
    }
    let legacy = get_wallpapers_dir(Some(user_data_dir)).join(format!("{}.mp4", safe_id));
    if let Ok(meta) = fs::metadata(&legacy) {
        if meta.is_file() && meta.len() > 8192 {
            return Some(legacy.to_string_lossy().to_string());
        }
    }
    None
}

fn read_custom_manifest(user_data_dir: &Path) -> Vec<WallpaperItem> {
    let manifest_path = get_custom_manifest_path(Some(user_data_dir));
    let Ok(raw) = fs::read_to_string(&manifest_path) else {
        return Vec::new();
    };
    let clean = raw.trim_start_matches('\u{feff}');
    serde_json::from_str::<Vec<WallpaperItem>>(clean).unwrap_or_default()
}

fn read_downloaded_manifest(user_data_dir: &Path) -> Vec<WallpaperItem> {
    let path = get_downloaded_manifest_path(Some(user_data_dir));
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let clean = raw.trim_start_matches('\u{feff}');
    let list: Vec<WallpaperItem> = serde_json::from_str(clean).unwrap_or_default();
    list.into_iter()
        .filter(|x| {
            !x.id.is_empty()
                && x.file_path
                    .as_deref()
                    .map(|p| Path::new(p).exists())
                    .unwrap_or(false)
        })
        .collect()
}

fn save_downloaded_item(user_data_dir: &Path, item: &WallpaperItem, file_path: &str) {
    let mut list: Vec<WallpaperItem> = read_downloaded_manifest(user_data_dir)
        .into_iter()
        .filter(|x| x.id != item.id)
        .collect();
    let mut saved = item.clone();
    saved.cached = true;
    saved.file_path = Some(file_path.to_string());
    saved.saved_at = Some(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
    );
    list.insert(0, saved);
    list.truncate(80);
    let _ = write_json_atomic(&get_downloaded_manifest_path(Some(user_data_dir)), &list);
}

// ============================================================================
// Custom Wallpapers CRUD
// ============================================================================

pub fn list_custom_wallpapers(user_data_dir: Option<&Path>) -> Vec<WallpaperItem> {
    let resolved = resolve_user_data_dir(user_data_dir);
    let custom_dir = get_custom_wallpapers_dir(Some(&resolved));
    if !custom_dir.is_dir() {
        return Vec::new();
    }

    let manifest_entries = read_custom_manifest(&resolved);
    let mut by_file_lower: HashSet<String> = HashSet::new();
    let mut valid_entries: Vec<WallpaperItem> = Vec::new();
    let mut dirty = false;

    for entry in manifest_entries {
        let Some(fp) = entry.file_path.as_deref() else {
            dirty = true;
            continue;
        };
        let target_path = if Path::new(fp).is_absolute() {
            PathBuf::from(fp)
        } else {
            custom_dir.join(fp)
        };
        let Ok(meta) = fs::metadata(&target_path) else {
            dirty = true;
            continue;
        };
        if !meta.is_file() {
            dirty = true;
            continue;
        }
        let ext = target_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{}", e.to_lowercase()))
            .unwrap_or_default();
        let Some(detected_type) = classify_extension(&ext) else {
            dirty = true;
            continue;
        };

        let stem = target_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Wallpaper")
            .to_string();
        let kind = if entry.kind == "custom-video" || entry.kind == "custom-image" {
            entry.kind
        } else {
            detected_type.to_string()
        };
        let default_grad = if detected_type == "custom-video" {
            "linear-gradient(135deg, #0f172a 0%, #1d4ed8 55%, #38bdf8 100%)"
        } else {
            "linear-gradient(135deg, #0f172a 0%, #334155 55%, #94a3b8 100%)"
        };

        let normalized = WallpaperItem {
            id: if entry.id.is_empty() {
                format!("custom-{}", sanitize_id(&stem))
            } else {
                entry.id
            },
            name: if entry.name.is_empty() { stem } else { entry.name },
            kind,
            file_path: Some(target_path.to_string_lossy().to_string()),
            category: "Eigene".into(),
            description: if entry.description.is_empty() {
                if detected_type == "custom-video" {
                    "Eigenes Live-Video-Wallpaper".into()
                } else {
                    "Eigenes Bild-Wallpaper".into()
                }
            } else {
                entry.description
            },
            accent_hint: if entry.accent_hint.is_empty() {
                "#38bdf8".into()
            } else {
                entry.accent_hint
            },
            preview_gradient: Some(entry.preview_gradient.unwrap_or_else(|| default_grad.into())),
            extension: Some(ext),
            size_bytes: Some(entry.size_bytes.unwrap_or(meta.len())),
            added_at: Some(
                entry
                    .added_at
                    .unwrap_or_else(|| Utc::now().to_rfc3339()),
            ),
            cached: true,
            ..Default::default()
        };

        let key = target_path.to_string_lossy().to_lowercase();
        by_file_lower.insert(key);
        valid_entries.push(normalized);
    }

    // Auto-discover any media files dropped directly into wallpapers/custom/
    if let Ok(rd) = fs::read_dir(&custom_dir) {
        for entry in rd.flatten() {
            let file_name = entry.file_name().to_string_lossy().to_string();
            if file_name == "manifest.json"
                || file_name.ends_with(".tmp")
                || file_name.contains(".tmp-")
            {
                continue;
            }
            let full_path = entry.path();
            let Ok(meta) = fs::metadata(&full_path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let ext = full_path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| format!(".{}", e.to_lowercase()))
                .unwrap_or_default();
            let Some(detected_type) = classify_extension(&ext) else {
                continue;
            };
            let key = full_path.to_string_lossy().to_lowercase();
            if by_file_lower.contains(&key) {
                continue;
            }

            let stem = full_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Wallpaper")
                .to_string();
            let mtime_iso = meta
                .modified()
                .ok()
                .map(|st| DateTime::<Utc>::from(st).to_rfc3339())
                .unwrap_or_else(|| Utc::now().to_rfc3339());
            let grad = if detected_type == "custom-video" {
                "linear-gradient(135deg, #0f172a 0%, #1d4ed8 55%, #38bdf8 100%)"
            } else {
                "linear-gradient(135deg, #0f172a 0%, #334155 55%, #94a3b8 100%)"
            };

            let discovered = WallpaperItem {
                id: format!("custom-{}-{}", sanitize_id(&stem), fnv1a_hex6(&key)),
                name: stem,
                kind: detected_type.into(),
                file_path: Some(full_path.to_string_lossy().to_string()),
                category: "Eigene".into(),
                description: if detected_type == "custom-video" {
                    "Eigenes Live-Video-Wallpaper".into()
                } else {
                    "Eigenes Bild-Wallpaper".into()
                },
                accent_hint: "#38bdf8".into(),
                preview_gradient: Some(grad.into()),
                extension: Some(ext),
                size_bytes: Some(meta.len()),
                added_at: Some(mtime_iso),
                cached: true,
                ..Default::default()
            };
            by_file_lower.insert(key);
            valid_entries.push(discovered);
            dirty = true;
        }
    }

    if dirty {
        let _ = write_json_atomic(&get_custom_manifest_path(Some(&resolved)), &valid_entries);
    }

    valid_entries.sort_by(|a, b| b.added_at.cmp(&a.added_at));
    valid_entries
}

pub fn import_custom_wallpaper(
    user_data_dir: Option<&Path>,
    source_path: &Path,
    custom_name: Option<&str>,
) -> Result<WallpaperItem, String> {
    if source_path.as_os_str().is_empty() {
        return Err("Kein gueltiger Quelldateipfad angegeben.".into());
    }
    let meta = fs::metadata(source_path)
        .map_err(|_| format!("Datei nicht gefunden: {}", source_path.display()))?;
    if !meta.is_file() {
        return Err(format!("Der Pfad ist keine Datei: {}", source_path.display()));
    }

    let ext = source_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", e.to_lowercase()))
        .unwrap_or_default();
    let media_type = classify_extension(&ext).ok_or_else(|| {
        format!(
            "Nicht unterstuetztes Dateiformat \"{}\". Erlaubt: {}",
            if ext.is_empty() { "(ohne Endung)" } else { &ext },
            SUPPORTED_EXTENSIONS.join(", ")
        )
    })?;

    let resolved = resolve_user_data_dir(user_data_dir);
    let custom_dir = get_custom_wallpapers_dir(Some(&resolved));
    fs::create_dir_all(&custom_dir).map_err(|e| e.to_string())?;

    let fallback_name = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Wallpaper")
        .to_string();
    let display_name: String = custom_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(80).collect())
        .unwrap_or(fallback_name);

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let rand_hex: u32 = rand::random::<u32>() & 0x00ff_ffff;
    let id = format!("custom-{:x}-{:06x}", now_ms, rand_hex);
    let slug: String = sanitize_id(&display_name).chars().take(36).collect();
    let dest_path = custom_dir.join(format!("{}-{}{}", id, slug, ext));

    let existing = list_custom_wallpapers(Some(&resolved));
    fs::copy(source_path, &dest_path).map_err(|e| format!("Kopierfehler: {}", e))?;

    let grad = if media_type == "custom-video" {
        "linear-gradient(135deg, #0f172a 0%, #1d4ed8 55%, #38bdf8 100%)"
    } else {
        "linear-gradient(135deg, #0f172a 0%, #334155 55%, #94a3b8 100%)"
    };

    let metadata = WallpaperItem {
        id: id.clone(),
        name: display_name,
        kind: media_type.into(),
        file_path: Some(dest_path.to_string_lossy().to_string()),
        category: "Eigene".into(),
        description: if media_type == "custom-video" {
            "Eigenes Live-Video-Wallpaper".into()
        } else {
            "Eigenes Bild-Wallpaper".into()
        },
        accent_hint: "#38bdf8".into(),
        preview_gradient: Some(grad.into()),
        extension: Some(ext),
        size_bytes: Some(meta.len()),
        added_at: Some(Utc::now().to_rfc3339()),
        cached: true,
        ..Default::default()
    };

    let dest_lower = dest_path.to_string_lossy().to_lowercase();
    let mut updated = vec![metadata.clone()];
    for item in existing {
        if item.id != metadata.id
            && item
                .file_path
                .as_deref()
                .map(|p| p.to_lowercase() != dest_lower)
                .unwrap_or(true)
        {
            updated.push(item);
        }
    }
    write_json_atomic(&get_custom_manifest_path(Some(&resolved)), &updated)?;
    Ok(metadata)
}

pub fn delete_custom_wallpaper(user_data_dir: Option<&Path>, id: &str) -> DeleteCustomResult {
    if id.trim().is_empty() {
        return DeleteCustomResult {
            ok: false,
            deleted_id: None,
            remaining_count: None,
            error: Some("Keine Wallpaper-ID angegeben.".into()),
        };
    }

    let resolved = resolve_user_data_dir(user_data_dir);
    let items = list_custom_wallpapers(Some(&resolved));
    let Some(target) = items.iter().find(|i| i.id == id) else {
        return DeleteCustomResult {
            ok: false,
            deleted_id: None,
            remaining_count: None,
            error: Some(format!("Wallpaper nicht gefunden: {}", id)),
        };
    };

    if let Some(fp) = &target.file_path {
        let p = Path::new(fp);
        if p.exists() {
            if let Err(e) = fs::remove_file(p) {
                return DeleteCustomResult {
                    ok: false,
                    deleted_id: None,
                    remaining_count: None,
                    error: Some(format!("Datei konnte nicht geloescht werden: {}", e)),
                };
            }
        }
    }

    let remaining: Vec<WallpaperItem> = items.into_iter().filter(|i| i.id != id).collect();
    let rem_count = remaining.len();
    let _ = write_json_atomic(&get_custom_manifest_path(Some(&resolved)), &remaining);
    DeleteCustomResult {
        ok: true,
        deleted_id: Some(id.to_string()),
        remaining_count: Some(rem_count),
        error: None,
    }
}

pub fn clear_wallpaper_cache(user_data_dir: Option<&Path>) -> ClearCacheResult {
    let cache_dir = get_cache_wallpapers_dir(user_data_dir);
    if !cache_dir.is_dir() {
        return ClearCacheResult {
            ok: true,
            removed_files: 0,
            freed_bytes: 0,
            error: None,
        };
    }
    let mut removed_files = 0usize;
    let mut freed_bytes = 0u64;

    match fs::read_dir(&cache_dir) {
        Ok(rd) => {
            for entry in rd.flatten() {
                let p = entry.path();
                if let Ok(meta) = fs::metadata(&p) {
                    if meta.is_file() {
                        if fs::remove_file(&p).is_ok() {
                            freed_bytes += meta.len();
                            removed_files += 1;
                        }
                    }
                }
            }
            ClearCacheResult {
                ok: true,
                removed_files,
                freed_bytes,
                error: None,
            }
        }
        Err(e) => ClearCacheResult {
            ok: false,
            removed_files,
            freed_bytes,
            error: Some(e.to_string()),
        },
    }
}

// ============================================================================
// Catalog Lookup
// ============================================================================

pub fn get_wallpaper_catalog(user_data_dir: Option<&Path>) -> Vec<WallpaperItem> {
    let resolved = resolve_user_data_dir(user_data_dir);
    let shaders = built_in_shaders();

    let online: Vec<WallpaperItem> = curated_online_wallpapers()
        .into_iter()
        .map(|mut item| {
            let cached_path = get_cached_file_path(&resolved, &item.id);
            item.cached = cached_path.is_some();
            item.file_path = cached_path;
            item
        })
        .collect();

    let online_ids: HashSet<String> = online.iter().map(|o| o.id.clone()).collect();
    let downloaded_extra: Vec<WallpaperItem> = read_downloaded_manifest(&resolved)
        .into_iter()
        .filter(|d| !online_ids.contains(&d.id))
        .collect();

    let custom = list_custom_wallpapers(Some(&resolved));

    let mut all = Vec::with_capacity(
        downloaded_extra.len() + online.len() + shaders.len() + custom.len(),
    );
    all.extend(downloaded_extra);
    all.extend(online);
    all.extend(shaders);
    all.extend(custom);
    all
}

pub fn get_wallpaper_by_id(user_data_dir: Option<&Path>, id: &str) -> Option<WallpaperItem> {
    let raw = id.trim();
    if raw.is_empty() {
        return None;
    }
    let bare = raw.strip_prefix("shader-").unwrap_or(raw);
    let prefixed = format!("shader-{}", bare);
    get_wallpaper_catalog(user_data_dir).into_iter().find(|item| {
        item.id == raw
            || item
                .shader_id
                .as_deref()
                .map(|s| s == raw || s == bare)
                .unwrap_or(false)
            || item.id == prefixed
    })
}

// ============================================================================
// Online Discovery (MotionBGs HTML + Wallhaven 4K API)
// ============================================================================

fn mb_category_accent(cat_lower: &str) -> &'static str {
    match cat_lower {
        "popular" => "#38bdf8",
        "cyberpunk" => "#f43f5e",
        "anime" => "#a855f7",
        "gaming" => "#22c55e",
        "cars" => "#f97316",
        "space" => "#6366f1",
        "nature" => "#10b981",
        "lofi" => "#fb923c",
        "sci-fi" => "#38bdf8",
        "fantasy" => "#c084fc",
        "abstract" => "#ec4899",
        "dark" => "#94a3b8",
        "neon" => "#22d3ee",
        "city" => "#60a5fa",
        "minimal" => "#cbd5e1",
        "retro" => "#e879f9",
        _ => "#38bdf8",
    }
}

fn strip_suffix_ci<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    let sb = s.as_bytes();
    let sufb = suffix.as_bytes();
    if sb.len() >= sufb.len() && sb[sb.len() - sufb.len()..].eq_ignore_ascii_case(sufb) {
        Some(&s[..sb.len() - sufb.len()])
    } else {
        None
    }
}

fn parse_motionbgs_html(html: &str, category_label: &str) -> Vec<WallpaperItem> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    let cat_key = category_label.to_lowercase();
    let mut cursor = 0;

    while let Some(a_rel) = html[cursor..].find("<a") {
        let a_start = cursor + a_rel;
        let Some(tag_end_rel) = html[a_start..].find('>') else {
            break;
        };
        let tag_end = a_start + tag_end_rel;
        let open_tag = &html[a_start..=tag_end];

        let close_start = html[tag_end + 1..]
            .find("</a>")
            .map(|r| tag_end + 1 + r)
            .unwrap_or_else(|| (tag_end + 1400).min(html.len()));
        let mut inner_end = close_start.min((tag_end + 1401).min(html.len()));
        while inner_end > tag_end + 1 && !html.is_char_boundary(inner_end) {
            inner_end -= 1;
        }
        let inner = &html[tag_end + 1..inner_end];
        cursor = tag_end + 1;

        // Extract title="..."
        let Some(title_idx) = open_tag.find("title=\"") else {
            continue;
        };
        let after_title = &open_tag[title_idx + 7..];
        let Some(title_end) = after_title.find('"') else {
            continue;
        };
        let raw_title = after_title[..title_end].trim();
        let clean_title = strip_suffix_ci(raw_title, "live wallpaper")
            .unwrap_or(raw_title)
            .trim();

        // Extract href=/<slug> or href="<slug>"
        let slug = if let Some(href_idx) = open_tag.find("href=") {
            let h = &open_tag[href_idx + 5..];
            let h = h.trim_start_matches(['"', '\'', '/']);
            h.split(['"', '\'', ' ', '>', '?'])
                .next()
                .unwrap_or("")
                .trim_end_matches('/')
        } else {
            ""
        };

        // Locate /media/<id>/<file>.jpg|.jpeg|.png
        let Some(m_idx) = inner.find("/media/") else {
            continue;
        };
        let after_media = &inner[m_idx + 7..];
        let Some(slash_idx) = after_media.find('/') else {
            continue;
        };
        let media_id = &after_media[..slash_idx];
        if media_id.is_empty() || !media_id.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let after_id = &after_media[slash_idx + 1..];
        let raw_file = after_id
            .split(['"', '\'', ' ', '<', '>'])
            .next()
            .unwrap_or("");
        let img_file = strip_suffix_ci(raw_file, ".webp").unwrap_or(raw_file);
        let lower_file = img_file.to_lowercase();
        if !(lower_file.ends_with(".jpg")
            || lower_file.ends_with(".jpeg")
            || lower_file.ends_with(".png"))
        {
            continue;
        }

        let id = format!("mb-{}", media_id);
        if !seen.insert(id.clone()) {
            continue;
        }

        let no_ext = strip_suffix_ci(img_file, ".jpeg")
            .or_else(|| strip_suffix_ci(img_file, ".jpg"))
            .or_else(|| strip_suffix_ci(img_file, ".png"))
            .unwrap_or(img_file);
        let base_slug = strip_suffix_ci(no_ext, ".3840x2160")
            .or_else(|| strip_suffix_ci(no_ext, ".2560x1440"))
            .or_else(|| strip_suffix_ci(no_ext, ".1920x1080"))
            .unwrap_or(no_ext);

        let is_4k = img_file.to_lowercase().contains("3840x2160") || inner.contains("4K");
        let name = if !clean_title.is_empty() {
            clean_title.to_string()
        } else {
            slug.replace('-', " ")
        };

        let fallback_shader = if cat_key == "space" {
            "deep-space-nebula"
        } else if cat_key == "nature" {
            "bioluminescent-ocean"
        } else {
            "cyberpunk-grid"
        };

        items.push(WallpaperItem {
            id,
            name,
            category: category_label.to_string(),
            kind: "online-video".into(),
            source: Some("MotionBGs".into()),
            resolution: Some(if is_4k { "4K / 1080p HD" } else { "1080p HD" }.into()),
            description: "Animiertes Live-Wallpaper (Hover fuer Vorschau, Klick fuer HD-Download)".into(),
            accent_hint: mb_category_accent(&cat_key).into(),
            thumbnail_url: Some(format!(
                "https://motionbgs.com/i/c/546x308/media/{}/{}",
                media_id, img_file
            )),
            preview_video_url: Some(format!(
                "https://motionbgs.com/media/{}/{}.960x540.mp4",
                media_id, base_slug
            )),
            video_url: Some(format!(
                "https://motionbgs.com/media/{}/{}.1920x1080.mp4",
                media_id, base_slug
            )),
            fallback_urls: vec![
                format!("https://motionbgs.com/dl/hd/{}", media_id),
                format!("https://motionbgs.com/media/{}/{}.960x540.mp4", media_id, base_slug),
            ],
            fallback_shader_id: Some(fallback_shader.into()),
            cached: false,
            file_path: None,
            ..Default::default()
        });

        if items.len() >= 24 {
            break;
        }
    }

    items
}

pub async fn browse_online_wallpapers(opts: BrowseOnlineOptions) -> BrowseOnlineResult {
    let source = opts
        .source
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("motionbgs")
        .to_lowercase();
    let safe_query = opts.query.as_deref().unwrap_or("").trim().to_string();
    let safe_cat = opts
        .category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("cyberpunk")
        .to_lowercase();
    let safe_page = opts.page.unwrap_or(1).max(1);

    if source == "wallhaven" {
        let q_raw = if !safe_query.is_empty() {
            safe_query.as_str()
        } else {
            safe_cat.as_str()
        };
        let q = utf8_percent_encode(q_raw, NON_ALPHANUMERIC).to_string();
        let url = format!(
            "https://wallhaven.cc/api/v1/search?q={}&categories=111&purity=100&atleast=1920x1080&sorting=toplist&page={}",
            q, safe_page
        );

        match HTTP_CLIENT
            .get(&url)
            .timeout(Duration::from_secs(9))
            .header("Accept", "application/json,*/*;q=0.8")
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(parsed) = resp.json::<Value>().await {
                    let list = parsed
                        .get("data")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let items: Vec<WallpaperItem> = list
                        .into_iter()
                        .take(24)
                        .map(|d| {
                            let id_raw = d.get("id").and_then(Value::as_str).unwrap_or("0");
                            let res = d.get("resolution").and_then(Value::as_str).unwrap_or("4K UHD");
                            let views = d.get("views").and_then(Value::as_u64).unwrap_or(0);
                            let accent = d
                                .get("colors")
                                .and_then(Value::as_array)
                                .and_then(|c| c.first())
                                .and_then(Value::as_str)
                                .unwrap_or("#38bdf8");
                            let path_url = d
                                .get("path")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            let thumb = d
                                .get("thumbs")
                                .and_then(|t| {
                                    t.get("large")
                                        .or_else(|| t.get("original"))
                                        .or_else(|| t.get("small"))
                                })
                                .and_then(Value::as_str)
                                .map(String::from)
                                .unwrap_or_else(|| path_url.clone());

                            WallpaperItem {
                                id: format!("wh-{}", id_raw),
                                name: format!("Wallhaven {} #{}", res, id_raw),
                                category: if !safe_query.is_empty() {
                                    safe_query.clone()
                                } else {
                                    safe_cat.clone()
                                },
                                kind: "online-image".into(),
                                source: Some("Wallhaven 4K".into()),
                                resolution: Some(res.into()),
                                description: format!(
                                    "Ultra-HD Hintergrund ({}) · {} Aufrufe",
                                    res, views
                                ),
                                accent_hint: accent.into(),
                                thumbnail_url: Some(thumb),
                                image_url: Some(path_url.clone()),
                                video_url: Some(path_url),
                                fallback_shader_id: Some("aurora-borealis".into()),
                                cached: false,
                                file_path: None,
                                ..Default::default()
                            }
                        })
                        .collect();

                    let has_more = items.len() >= 12;
                    return BrowseOnlineResult {
                        ok: true,
                        source: "wallhaven".into(),
                        items,
                        page: safe_page,
                        has_more: Some(has_more),
                        error: None,
                    };
                }
                return BrowseOnlineResult {
                    ok: false,
                    source: "wallhaven".into(),
                    items: Vec::new(),
                    page: safe_page,
                    has_more: Some(false),
                    error: Some("Wallhaven JSON-Antwort ungueltig".into()),
                };
            }
            Ok(resp) => {
                return BrowseOnlineResult {
                    ok: false,
                    source: "wallhaven".into(),
                    items: Vec::new(),
                    page: safe_page,
                    has_more: Some(false),
                    error: Some(format!("Wallhaven HTTP {}", resp.status().as_u16())),
                };
            }
            Err(e) => {
                return BrowseOnlineResult {
                    ok: false,
                    source: "wallhaven".into(),
                    items: Vec::new(),
                    page: safe_page,
                    has_more: Some(false),
                    error: Some(e.to_string()),
                };
            }
        }
    }

    // Default: MotionBGs live animated MP4 catalog
    let page_suffix = if safe_page > 1 {
        format!("{}/", safe_page)
    } else {
        String::new()
    };
    let tag_base = if !safe_query.is_empty() {
        safe_query.to_lowercase()
    } else {
        safe_cat.clone()
    };
    let slug_tag = utf8_percent_encode(
        &tag_base.split_whitespace().collect::<Vec<_>>().join("-"),
        NON_ALPHANUMERIC,
    )
    .to_string();

    let urls_to_try: Vec<String> = if !safe_query.is_empty() {
        let q_enc = utf8_percent_encode(&safe_query, NON_ALPHANUMERIC).to_string();
        vec![
            format!("https://motionbgs.com/tag:{}/{}", slug_tag, page_suffix),
            if safe_page > 1 {
                format!("https://motionbgs.com/search?q={}&page={}", q_enc, safe_page)
            } else {
                format!("https://motionbgs.com/search?q={}", q_enc)
            },
        ]
    } else if safe_cat == "popular" || safe_cat == "trending" {
        vec![
            format!("https://motionbgs.com/popular/{}", page_suffix),
            format!("https://motionbgs.com/{}", page_suffix),
        ]
    } else {
        vec![format!("https://motionbgs.com/tag:{}/{}", slug_tag, page_suffix)]
    };

    let cat_label = if !safe_query.is_empty() {
        safe_query.as_str()
    } else {
        safe_cat.as_str()
    };

    for url in urls_to_try {
        if let Ok(resp) = HTTP_CLIENT
            .get(&url)
            .timeout(Duration::from_secs(9))
            .header("Accept", "text/html,application/xhtml+xml,*/*;q=0.8")
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(html) = resp.text().await {
                    let items = parse_motionbgs_html(&html, cat_label);
                    if !items.is_empty() {
                        let has_more = items.len() >= 12;
                        return BrowseOnlineResult {
                            ok: true,
                            source: "motionbgs".into(),
                            items,
                            page: safe_page,
                            has_more: Some(has_more),
                            error: None,
                        };
                    }
                }
            }
        }
    }

    let fallback_items = if safe_page == 1 {
        curated_online_wallpapers()
            .into_iter()
            .filter(|w| w.thumbnail_url.is_some())
            .collect()
    } else {
        Vec::new()
    };

    BrowseOnlineResult {
        ok: true,
        source: "motionbgs".into(),
        items: fallback_items,
        page: safe_page,
        has_more: Some(false),
        error: None,
    }
}

// ============================================================================
// Streaming Online Wallpaper Download
// ============================================================================

async fn download_single_url<F>(
    target_url: &str,
    dest_path: &Path,
    item_id: &str,
    on_progress: &F,
) -> Result<u64, String>
where
    F: Fn(WallpaperDownloadProgress),
{
    let mut req = HTTP_CLIENT
        .get(target_url)
        .timeout(Duration::from_secs(35))
        .header("Accept", "video/mp4,video/webm,image/*,*/*;q=0.8");
    if target_url.to_lowercase().contains("motionbgs.com") {
        req = req.header("Referer", "https://motionbgs.com/");
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("Netzwerkfehler: {}", e))?;

    if !resp.status().is_success() {
        return Err(format!("HTTP-Fehler {}", resp.status().as_u16()));
    }

    if let Some(ct) = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    {
        let lower_ct = ct.to_lowercase();
        if lower_ct.contains("text/html") || lower_ct.contains("application/json") {
            return Err(format!("Unerwarteter Content-Type: {}", ct));
        }
    }

    let total_bytes = resp.content_length().unwrap_or(0);
    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let part_path = PathBuf::from(format!(
        "{}.part-{}-{}",
        dest_path.to_string_lossy(),
        std::process::id(),
        stamp
    ));

    let mut file = File::create(&part_path).map_err(|e| e.to_string())?;
    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now()
        .checked_sub(Duration::from_millis(200))
        .unwrap_or_else(Instant::now);
    let mut stream = resp.bytes_stream();

    while let Some(chunk_res) = stream.next().await {
        match chunk_res {
            Ok(chunk) => {
                if let Err(e) = file.write_all(&chunk) {
                    let _ = fs::remove_file(&part_path);
                    return Err(format!("Dateischreibfehler: {}", e));
                }
                downloaded += chunk.len() as u64;
                if last_emit.elapsed() >= Duration::from_millis(120)
                    || (total_bytes > 0 && downloaded >= total_bytes)
                {
                    last_emit = Instant::now();
                    let percent = if total_bytes > 0 {
                        Some(((downloaded as f64 / total_bytes as f64) * 100.0).round().min(100.0) as u8)
                    } else {
                        None
                    };
                    on_progress(WallpaperDownloadProgress {
                        id: item_id.to_string(),
                        downloaded_bytes: downloaded,
                        total_bytes,
                        percent,
                    });
                }
            }
            Err(e) => {
                let _ = fs::remove_file(&part_path);
                return Err(format!("Stream-Fehler: {}", e));
            }
        }
    }

    let _ = file.flush();
    drop(file);

    if downloaded < 8192 {
        let _ = fs::remove_file(&part_path);
        return Err("Heruntergeladene Mediendatei ist zu klein oder beschaedigt.".into());
    }

    let _ = fs::remove_file(dest_path);
    if fs::rename(&part_path, dest_path).is_err() {
        if let Err(e) = fs::copy(&part_path, dest_path) {
            let _ = fs::remove_file(&part_path);
            return Err(format!("Speicherfehler: {}", e));
        }
        let _ = fs::remove_file(&part_path);
    }

    on_progress(WallpaperDownloadProgress {
        id: item_id.to_string(),
        downloaded_bytes: downloaded,
        total_bytes: if total_bytes > 0 { total_bytes } else { downloaded },
        percent: Some(100),
    });

    Ok(downloaded)
}

pub async fn download_online_wallpaper<F>(
    user_data_dir: Option<&Path>,
    target: WallpaperDownloadTarget,
    on_progress: F,
) -> DownloadWallpaperResult
where
    F: Fn(WallpaperDownloadProgress),
{
    let resolved = resolve_user_data_dir(user_data_dir);
    let item_opt = match target {
        WallpaperDownloadTarget::Item(it) => Some(*it),
        WallpaperDownloadTarget::Id(id) => curated_online_wallpapers()
            .into_iter()
            .find(|w| w.id == id)
            .or_else(|| read_downloaded_manifest(&resolved).into_iter().find(|w| w.id == id)),
    };

    let Some(mut item) = item_opt else {
        return DownloadWallpaperResult {
            ok: false,
            cached: false,
            file_path: None,
            size_bytes: None,
            fallback_shader_id: "aurora-borealis".into(),
            error: Some("Unbekanntes Online-Wallpaper.".into()),
            item: None,
        };
    };

    let fallback_shader = item
        .fallback_shader_id
        .clone()
        .unwrap_or_else(|| "aurora-borealis".into());
    let is_img = item.kind == "online-image";
    let cache_dir = get_cache_wallpapers_dir(Some(&resolved));
    let _ = fs::create_dir_all(&cache_dir);

    let safe_base = sanitize_id(&item.id);
    let ext = if is_img {
        let src = item
            .image_url
            .as_deref()
            .or(item.video_url.as_deref())
            .unwrap_or("");
        let clean = src.split('?').next().unwrap_or("");
        match clean.rsplit('.').next().map(|s| s.to_lowercase()).as_deref() {
            Some("png") => "png",
            Some("webp") => "webp",
            Some("jpeg") => "jpeg",
            _ => "jpg",
        }
    } else {
        "mp4"
    };
    let dest_path = cache_dir.join(format!("{}.{}", safe_base, ext));

    // Check existing cache
    let existing_cached = if let Ok(meta) = fs::metadata(&dest_path) {
        if meta.is_file() && meta.len() > 4096 {
            Some((dest_path.to_string_lossy().to_string(), meta.len()))
        } else {
            None
        }
    } else {
        get_cached_file_path(&resolved, &item.id).and_then(|p| {
            fs::metadata(&p).ok().map(|m| (p, m.len()))
        })
    };

    if let Some((cached_path, size)) = existing_cached {
        save_downloaded_item(&resolved, &item, &cached_path);
        on_progress(WallpaperDownloadProgress {
            id: item.id.clone(),
            downloaded_bytes: size,
            total_bytes: size,
            percent: Some(100),
        });
        item.cached = true;
        item.file_path = Some(cached_path.clone());
        return DownloadWallpaperResult {
            ok: true,
            cached: true,
            file_path: Some(cached_path),
            size_bytes: Some(size),
            fallback_shader_id: fallback_shader,
            error: None,
            item: Some(item),
        };
    }

    let mut candidate_urls: Vec<String> = Vec::new();
    let mut push_unique = |u: &str| {
        if !u.is_empty() && !candidate_urls.iter().any(|x| x == u) {
            candidate_urls.push(u.to_string());
        }
    };
    if is_img {
        if let Some(u) = item.image_url.as_deref() {
            push_unique(u);
        }
    }
    if let Some(u) = item.video_url.as_deref() {
        push_unique(u);
    }
    for u in &item.fallback_urls {
        push_unique(u);
    }

    if candidate_urls.is_empty() {
        return DownloadWallpaperResult {
            ok: false,
            cached: false,
            file_path: None,
            size_bytes: None,
            fallback_shader_id: fallback_shader,
            error: Some("Keine Medien-URL hinterlegt.".into()),
            item: Some(item),
        };
    }

    let mut last_error = String::from("Download fehlgeschlagen.");
    for candidate_url in candidate_urls {
        match download_single_url(&candidate_url, &dest_path, &item.id, &on_progress).await {
            Ok(size) => {
                let fp = dest_path.to_string_lossy().to_string();
                save_downloaded_item(&resolved, &item, &fp);
                item.cached = true;
                item.file_path = Some(fp.clone());
                return DownloadWallpaperResult {
                    ok: true,
                    cached: false,
                    file_path: Some(fp),
                    size_bytes: Some(size),
                    fallback_shader_id: fallback_shader,
                    error: None,
                    item: Some(item),
                };
            }
            Err(err) => {
                last_error = err;
            }
        }
    }

    DownloadWallpaperResult {
        ok: false,
        cached: false,
        file_path: None,
        size_bytes: None,
        fallback_shader_id: fallback_shader,
        error: Some(last_error),
        item: Some(item),
    }
}
