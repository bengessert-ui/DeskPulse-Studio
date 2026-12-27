use futures_util::StreamExt;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

pub const GITHUB_OWNER: &str = "bengessert-ui";
pub const GITHUB_REPO: &str = "DeskPulse-Studio";
pub const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/bengessert-ui/DeskPulse-Studio/releases/latest";

const MIN_INSTALLER_BYTES: u64 = 2 * 1024 * 1024;

static HTTP_CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .use_rustls_tls()
        .redirect(reqwest::redirect::Policy::limited(8))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
});

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseAssetInfo {
    pub name: String,
    pub size: u64,
    pub download_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub ok: bool,
    pub current_version: String,
    pub latest_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag_name: Option<String>,
    pub update_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub setup_asset: Option<ReleaseAssetInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apk_asset: Option<ReleaseAssetInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInstallResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installer_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    #[serde(default)]
    name: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    browser_download_url: String,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

pub fn parse_semver(raw: &str) -> (u64, u64, u64) {
    let cleaned = raw
        .trim()
        .trim_start_matches(['v', 'V'])
        .split('-')
        .next()
        .unwrap_or("");
    let mut parts = cleaned.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

pub fn compare_semver(a: &str, b: &str) -> Ordering {
    parse_semver(a).cmp(&parse_semver(b))
}

pub async fn check_for_updates(current_version: &str) -> UpdateCheckResult {
    let cur = if current_version.trim().is_empty() {
        "3.0.0".to_string()
    } else {
        current_version.trim().to_string()
    };

    let ua = format!("DeskPulse-Studio/{}", cur);
    let resp = HTTP_CLIENT
        .get(LATEST_RELEASE_API)
        .timeout(Duration::from_secs(12))
        .header("User-Agent", ua)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await;

    let resp = match resp {
        Ok(r) => r,
        Err(err) => {
            return UpdateCheckResult {
                ok: false,
                current_version: cur.clone(),
                latest_version: cur,
                tag_name: None,
                update_available: false,
                release_name: None,
                release_notes: None,
                release_url: None,
                published_at: None,
                setup_asset: None,
                apk_asset: None,
                error: Some(format!("Update-Prüfung fehlgeschlagen: {}", err)),
            };
        }
    };

    if !resp.status().is_success() {
        return UpdateCheckResult {
            ok: false,
            current_version: cur.clone(),
            latest_version: cur,
            tag_name: None,
            update_available: false,
            release_name: None,
            release_notes: None,
            release_url: None,
            published_at: None,
            setup_asset: None,
            apk_asset: None,
            error: Some(format!("GitHub HTTP {}", resp.status().as_u16())),
        };
    }

    let rel = match resp.json::<GithubRelease>().await {
        Ok(r) => r,
        Err(err) => {
            return UpdateCheckResult {
                ok: false,
                current_version: cur.clone(),
                latest_version: cur,
                tag_name: None,
                update_available: false,
                release_name: None,
                release_notes: None,
                release_url: None,
                published_at: None,
                setup_asset: None,
                apk_asset: None,
                error: Some(format!("Ungültige GitHub-Antwort: {}", err)),
            };
        }
    };

    let latest_tag = rel.tag_name.trim().to_string();
    let latest_version = latest_tag.trim_start_matches(['v', 'V']).to_string();

    let setup_asset = rel
        .assets
        .iter()
        .find(|a| {
            let low = a.name.to_lowercase();
            low.contains("setup") && low.ends_with(".exe")
        })
        .or_else(|| {
            rel.assets.iter().find(|a| {
                let low = a.name.to_lowercase();
                low.ends_with(".exe") && !low.contains("portable")
            })
        })
        .map(|a| ReleaseAssetInfo {
            name: a.name.clone(),
            size: a.size,
            download_url: a.browser_download_url.clone(),
        });

    let apk_asset = rel
        .assets
        .iter()
        .find(|a| a.name.to_lowercase().ends_with(".apk"))
        .map(|a| ReleaseAssetInfo {
            name: a.name.clone(),
            size: a.size,
            download_url: a.browser_download_url.clone(),
        });

    let update_available = if latest_version.is_empty() {
        false
    } else {
        compare_semver(&latest_version, &cur) == Ordering::Greater
    };

    let release_notes: String = rel
        .body
        .unwrap_or_default()
        .chars()
        .take(1200)
        .collect();

    UpdateCheckResult {
        ok: true,
        current_version: cur.clone(),
        latest_version: if latest_version.is_empty() {
            cur.clone()
        } else {
            latest_version
        },
        tag_name: Some(if latest_tag.is_empty() {
            format!("v{}", cur)
        } else {
            latest_tag.clone()
        }),
        update_available,
        release_name: Some(
            rel.name
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    if latest_tag.is_empty() {
                        format!("v{}", cur)
                    } else {
                        latest_tag
                    }
                }),
        ),
        release_notes: Some(release_notes),
        release_url: Some(rel.html_url.unwrap_or_else(|| {
            format!(
                "https://github.com/{}/{}/releases/latest",
                GITHUB_OWNER, GITHUB_REPO
            )
        })),
        published_at: Some(rel.published_at.unwrap_or_default()),
        setup_asset,
        apk_asset,
        error: None,
    }
}

fn sanitize_filename(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "DeskPulse-Studio-Update.exe".to_string()
    } else {
        trimmed.to_string()
    }
}

pub async fn download_and_launch_installer<F>(
    download_url: &str,
    file_name: Option<&str>,
    current_version: Option<&str>,
    on_progress: F,
) -> UpdateInstallResult
where
    F: Fn(UpdateDownloadProgress),
{
    let url = download_url.trim();
    if url.is_empty() {
        return UpdateInstallResult {
            ok: false,
            installer_path: None,
            size_bytes: None,
            error: Some("Keine Setup-Download-URL gefunden.".into()),
        };
    }

    let derived_name = file_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| url.rsplit('/').next().filter(|s| s.to_lowercase().ends_with(".exe")))
        .unwrap_or("DeskPulse-Studio-Update.exe");
    let safe_name = sanitize_filename(derived_name);

    let update_dir = std::env::temp_dir().join("DeskPulse-Update");
    if let Err(e) = fs::create_dir_all(&update_dir) {
        return UpdateInstallResult {
            ok: false,
            installer_path: None,
            size_bytes: None,
            error: Some(format!("Update-Ordner konnte nicht erstellt werden: {}", e)),
        };
    }

    let dest_exe = update_dir.join(&safe_name);
    let part_path = update_dir.join(format!("{}.part", safe_name));

    let ua = format!("DeskPulse-Studio/{}", current_version.unwrap_or("3.0.0"));
    let resp = match HTTP_CLIENT
        .get(url)
        .timeout(Duration::from_secs(120))
        .header("User-Agent", ua)
        .header("Accept", "application/octet-stream,*/*")
        .send()
        .await
    {
        Ok(r) => r,
        Err(err) => {
            return UpdateInstallResult {
                ok: false,
                installer_path: None,
                size_bytes: None,
                error: Some(format!("Download fehlgeschlagen: {}", err)),
            };
        }
    };

    if !resp.status().is_success() {
        return UpdateInstallResult {
            ok: false,
            installer_path: None,
            size_bytes: None,
            error: Some(format!("Download HTTP {}", resp.status().as_u16())),
        };
    }

    let total_bytes = resp.content_length().unwrap_or(0);
    let mut file = match File::create(&part_path) {
        Ok(f) => f,
        Err(e) => {
            return UpdateInstallResult {
                ok: false,
                installer_path: None,
                size_bytes: None,
                error: Some(format!("Datei konnte nicht angelegt werden: {}", e)),
            };
        }
    };

    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now() - Duration::from_millis(200);
    let mut stream = resp.bytes_stream();

    while let Some(chunk_res) = stream.next().await {
        match chunk_res {
            Ok(chunk) => {
                if let Err(e) = file.write_all(&chunk) {
                    let _ = fs::remove_file(&part_path);
                    return UpdateInstallResult {
                        ok: false,
                        installer_path: None,
                        size_bytes: None,
                        error: Some(format!("Schreibfehler: {}", e)),
                    };
                }
                downloaded += chunk.len() as u64;
                if last_emit.elapsed() >= Duration::from_millis(120)
                    || (total_bytes > 0 && downloaded >= total_bytes)
                {
                    last_emit = Instant::now();
                    let percent = if total_bytes > 0 {
                        ((downloaded as f64 / total_bytes as f64) * 100.0)
                            .round()
                            .min(100.0) as u8
                    } else {
                        0
                    };
                    on_progress(UpdateDownloadProgress {
                        downloaded_bytes: downloaded,
                        total_bytes,
                        percent,
                    });
                }
            }
            Err(e) => {
                let _ = fs::remove_file(&part_path);
                return UpdateInstallResult {
                    ok: false,
                    installer_path: None,
                    size_bytes: None,
                    error: Some(format!("Download-Abbruch: {}", e)),
                };
            }
        }
    }

    let _ = file.flush();
    drop(file);

    if downloaded < MIN_INSTALLER_BYTES {
        let _ = fs::remove_file(&part_path);
        return UpdateInstallResult {
            ok: false,
            installer_path: None,
            size_bytes: None,
            error: Some("Heruntergeladener Installer ist unvollständig.".into()),
        };
    }

    let _ = fs::remove_file(&dest_exe);
    if let Err(e) = fs::rename(&part_path, &dest_exe) {
        if let Err(ce) = fs::copy(&part_path, &dest_exe) {
            let _ = fs::remove_file(&part_path);
            return UpdateInstallResult {
                ok: false,
                installer_path: None,
                size_bytes: None,
                error: Some(format!("Installer konnte nicht gespeichert werden: {} / {}", e, ce)),
            };
        }
        let _ = fs::remove_file(&part_path);
    }

    on_progress(UpdateDownloadProgress {
        downloaded_bytes: downloaded,
        total_bytes: if total_bytes > 0 { total_bytes } else { downloaded },
        percent: 100,
    });

    // Build detached updater helper script so installer runs cleanly after exit & relaunches app
    let local_app_data = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let installed_exe = PathBuf::from(&local_app_data)
        .join("Programs")
        .join("DeskPulse Studio")
        .join("DeskPulse Studio.exe");
    let current_exe = std::env::current_exe().unwrap_or(installed_exe);

    let bat_path = update_dir.join("apply-update.cmd");
    let dest_str = dest_exe.to_string_lossy().to_string();
    let relaunch_str = current_exe.to_string_lossy().to_string();
    let bat_content = format!(
        "@echo off\r\ntimeout /t 2 /nobreak >nul\r\nstart /wait \"\" \"{}\" /S\r\ntimeout /t 2 /nobreak >nul\r\nif exist \"{}\" start \"\" \"{}\"\r\nexit\r\n",
        dest_str, relaunch_str, relaunch_str
    );

    if let Err(e) = fs::write(&bat_path, bat_content) {
        return UpdateInstallResult {
            ok: false,
            installer_path: Some(dest_str),
            size_bytes: Some(downloaded),
            error: Some(format!("Update-Skript konnte nicht geschrieben werden: {}", e)),
        };
    }

    let mut cmd = Command::new("cmd.exe");
    cmd.arg("/c")
        .arg(&bat_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    }

    match cmd.spawn() {
        Ok(_) => UpdateInstallResult {
            ok: true,
            installer_path: Some(dest_str),
            size_bytes: Some(downloaded),
            error: None,
        },
        Err(e) => UpdateInstallResult {
            ok: false,
            installer_path: Some(dest_str),
            size_bytes: Some(downloaded),
            error: Some(format!("Installer konnte nicht gestartet werden: {}", e)),
        },
    }
}
