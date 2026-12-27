'use strict';

const fs = require('fs');
const os = require('os');
const path = require('path');
const http = require('http');
const https = require('https');
const { spawn } = require('child_process');

const GITHUB_OWNER = 'bengessert-ui';
const GITHUB_REPO = 'DeskPulse-Studio';
const LATEST_RELEASE_API = `https://api.github.com/repos/${GITHUB_OWNER}/${GITHUB_REPO}/releases/latest`;

function parseSemver(raw) {
  const cleaned = String(raw || '').trim().replace(/^v/i, '').split('-')[0];
  const parts = cleaned.split('.').map((n) => parseInt(n, 10) || 0);
  return [parts[0] || 0, parts[1] || 0, parts[2] || 0];
}

function compareSemver(a, b) {
  const va = parseSemver(a);
  const vb = parseSemver(b);
  for (let i = 0; i < 3; i++) {
    if (va[i] > vb[i]) return 1;
    if (va[i] < vb[i]) return -1;
  }
  return 0;
}

function fetchJsonFollow(targetUrl, currentVersion = '2.2.0', maxRedirects = 4) {
  return new Promise((resolve, reject) => {
    const go = (url, hops) => {
      if (hops > maxRedirects) return reject(new Error('Zu viele Weiterleitungen'));
      let parsed;
      try { parsed = new URL(url); } catch (e) { return reject(e); }
      const client = parsed.protocol === 'http:' ? http : https;
      const req = client.get(parsed, {
        headers: {
          'User-Agent': `DeskPulse-Studio/${currentVersion}`,
          Accept: 'application/vnd.github+json'
        },
        timeout: 12000
      }, (res) => {
        if (res.statusCode >= 300 && res.statusCode < 400 && res.headers.location) {
          res.resume();
          return go(new URL(res.headers.location, parsed).href, hops + 1);
        }
        let body = '';
        res.setEncoding('utf8');
        res.on('data', (c) => { body += c; });
        res.on('end', () => {
          if (res.statusCode < 200 || res.statusCode >= 300) {
            return reject(new Error(`GitHub HTTP ${res.statusCode}`));
          }
          try {
            resolve(JSON.parse(body));
          } catch {
            reject(new Error('Ungültige GitHub-Antwort'));
          }
        });
      });
      req.on('timeout', () => req.destroy(new Error('Zeitüberschreitung bei Update-Prüfung')));
      req.on('error', reject);
    };
    go(targetUrl, 0);
  });
}

async function checkForUpdates(currentVersion) {
  const cur = String(currentVersion || '2.2.0').trim();
  try {
    const rel = await fetchJsonFollow(LATEST_RELEASE_API, cur);
    const latestTag = String(rel.tag_name || '').trim();
    const latestVersion = latestTag.replace(/^v/i, '');
    const assets = Array.isArray(rel.assets) ? rel.assets : [];
    const setupAsset = assets.find((a) => /setup.*\.exe$/i.test(a.name || ''))
      || assets.find((a) => /\.exe$/i.test(a.name || '') && !/portable/i.test(a.name || ''));
    const apkAsset = assets.find((a) => /\.apk$/i.test(a.name || ''));

    const updateAvailable = latestVersion ? compareSemver(latestVersion, cur) > 0 : false;
    return {
      ok: true,
      currentVersion: cur,
      latestVersion: latestVersion || cur,
      tagName: latestTag || `v${cur}`,
      updateAvailable,
      releaseName: rel.name || latestTag || `v${cur}`,
      releaseNotes: String(rel.body || '').slice(0, 1200),
      releaseUrl: rel.html_url || `https://github.com/${GITHUB_OWNER}/${GITHUB_REPO}/releases/latest`,
      publishedAt: rel.published_at || '',
      setupAsset: setupAsset ? {
        name: setupAsset.name,
        size: setupAsset.size || 0,
        downloadUrl: setupAsset.browser_download_url
      } : null,
      apkAsset: apkAsset ? {
        name: apkAsset.name,
        size: apkAsset.size || 0,
        downloadUrl: apkAsset.browser_download_url
      } : null
    };
  } catch (err) {
    return {
      ok: false,
      currentVersion: cur,
      latestVersion: cur,
      updateAvailable: false,
      error: err && err.message ? err.message : 'Update-Prüfung fehlgeschlagen'
    };
  }
}

function downloadFileWithProgress(targetUrl, destPath, onProgress, currentVersion = '2.2.0') {
  return new Promise((resolve, reject) => {
    const go = (url, hops) => {
      if (hops > 8) return reject(new Error('Zu viele Weiterleitungen'));
      let parsed;
      try { parsed = new URL(url); } catch (e) { return reject(e); }
      const client = parsed.protocol === 'http:' ? http : https;
      const req = client.get(parsed, {
        headers: {
          'User-Agent': `DeskPulse-Studio/${currentVersion}`,
          Accept: 'application/octet-stream,*/*'
        },
        timeout: 60000
      }, (res) => {
        if (res.statusCode >= 300 && res.statusCode < 400 && res.headers.location) {
          res.resume();
          return go(new URL(res.headers.location, parsed).href, hops + 1);
        }
        if (res.statusCode < 200 || res.statusCode >= 300) {
          res.resume();
          return reject(new Error(`Download HTTP ${res.statusCode}`));
        }
        const totalBytes = parseInt(res.headers['content-length'] || '0', 10) || 0;
        fs.mkdirSync(path.dirname(destPath), { recursive: true });
        const partPath = `${destPath}.part`;
        const ws = fs.createWriteStream(partPath);
        let downloaded = 0;
        let lastEmit = 0;

        res.on('data', (chunk) => {
          downloaded += chunk.length;
          if (typeof onProgress === 'function') {
            const now = Date.now();
            if (now - lastEmit >= 120 || (totalBytes > 0 && downloaded >= totalBytes)) {
              lastEmit = now;
              onProgress({
                downloadedBytes: downloaded,
                totalBytes,
                percent: totalBytes > 0 ? Math.min(100, Math.round((downloaded / totalBytes) * 100)) : 0
              });
            }
          }
        });
        res.on('error', (err) => { try { ws.destroy(); fs.unlinkSync(partPath); } catch {} reject(err); });
        ws.on('error', (err) => { try { res.destroy(); fs.unlinkSync(partPath); } catch {} reject(err); });
        ws.on('finish', () => {
          ws.close(() => {
            if (downloaded < 2 * 1024 * 1024) {
              try { fs.unlinkSync(partPath); } catch {}
              return reject(new Error('Heruntergeladener Installer ist unvollständig.'));
            }
            try { if (fs.existsSync(destPath)) fs.unlinkSync(destPath); } catch {}
            fs.renameSync(partPath, destPath);
            if (typeof onProgress === 'function') {
              onProgress({ downloadedBytes: downloaded, totalBytes: totalBytes || downloaded, percent: 100 });
            }
            resolve({ filePath: destPath, sizeBytes: downloaded });
          });
        });
        res.pipe(ws);
      });
      req.on('timeout', () => req.destroy(new Error('Download-Zeitüberschreitung')));
      req.on('error', reject);
    };
    go(targetUrl, 0);
  });
}

async function downloadAndLaunchInstaller({ downloadUrl, fileName, currentVersion, onProgress, onBeforeExit }) {
  if (!downloadUrl) return { ok: false, error: 'Keine Setup-Download-URL gefunden.' };
  const safeName = String(fileName || 'DeskPulse-Studio-Update.exe').replace(/[<>:"/\\|?*]/g, '_');
  const updateDir = path.join(os.tmpdir(), 'DeskPulse-Update');
  const destExe = path.join(updateDir, safeName);

  await downloadFileWithProgress(downloadUrl, destExe, onProgress, currentVersion);

  // Detached updater script: wait for current DeskPulse to quit cleanly, run silent installer, then relaunch DeskPulse!
  const installedExe = path.join(process.env.LOCALAPPDATA || '', 'Programs', 'DeskPulse Studio', 'DeskPulse Studio.exe');
  const batPath = path.join(updateDir, 'apply-update.cmd');
  const batContent = [
    '@echo off',
    'timeout /t 2 /nobreak >nul',
    `start /wait "" "${destExe}" /S`,
    'timeout /t 2 /nobreak >nul',
    `if exist "${installedExe}" start "" "${installedExe}"`,
    'exit'
  ].join('\r\n');
  fs.writeFileSync(batPath, batContent, 'utf8');

  const child = spawn('cmd.exe', ['/c', batPath], {
    detached: true,
    stdio: 'ignore',
    windowsHide: true
  });
  child.unref();

  if (typeof onBeforeExit === 'function') {
    setTimeout(() => onBeforeExit(), 450);
  }
  return { ok: true, installerPath: destExe };
}

module.exports = {
  checkForUpdates,
  downloadAndLaunchInstaller,
  compareSemver
};
