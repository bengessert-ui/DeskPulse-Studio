let appState = null;

const ACCENT_PRESETS = ['#38bdf8', '#a855f7', '#10b981', '#f97316', '#f43f5e', '#eab308', '#2563eb'];

const toastEl = document.getElementById('toast');
let toastTimer = null;
function showToast(msg) {
  toastEl.textContent = msg;
  toastEl.classList.add('show');
  if (toastTimer) clearTimeout(toastTimer);
  toastTimer = setTimeout(() => toastEl.classList.remove('show'), 2200);
}

// Navigation & Tab Aliases
const TAB_ALIASES = {
  'smart-sync': 'phone-sync',
  ai: 'ai-assist',
  updates: 'info'
};

function switchTab(tabId) {
  const resolved = TAB_ALIASES[tabId] || tabId || 'dashboard';
  document.querySelectorAll('.nav-item').forEach((btn) => {
    btn.classList.toggle('active', btn.dataset.tab === resolved);
  });
  document.querySelectorAll('.tab-panel').forEach((panel) => {
    panel.classList.toggle('active', panel.id === `tab-${resolved}`);
  });
  if (resolved === 'wallpaper') loadWallpaperCatalog();
  if (resolved === 'snap-shelf') loadSnapAndPortalData();
  if (resolved === 'phone-sync') loadPhoneSyncStatus();
  if (resolved === 'ai-assist') {
    loadAiTtsVoices();
    refreshUndoSortButtons();
    loadAiMemoryAndHistory();
  }
  if (resolved === 'info') {
    initUpdaterInfo();
    if (appState) updateInfoPanelStatus(appState);
  }
}

document.querySelectorAll('.nav-item').forEach((btn) => {
  btn.onclick = () => switchTab(btn.dataset.tab);
});

// Sticky Sidebar Live Search
const sidebarFindInput = document.getElementById('sidebarFindInput');
const btnSidebarSearchClear = document.getElementById('btnSidebarSearchClear');
const sidebarEmptyHint = document.getElementById('sidebarEmptyHint');

function filterSidebarNav(rawQuery) {
  const q = String(rawQuery || '').trim().toLowerCase();
  if (btnSidebarSearchClear) {
    btnSidebarSearchClear.style.display = q ? 'flex' : 'none';
  }
  let totalVisible = 0;
  document.querySelectorAll('.sidebar-nav .nav-group').forEach((group) => {
    let groupVisible = 0;
    group.querySelectorAll('.nav-item').forEach((item) => {
      const text = (item.textContent || '').toLowerCase();
      const kw = (item.dataset.keywords || '').toLowerCase();
      const match = !q || text.includes(q) || kw.includes(q);
      item.style.display = match ? 'flex' : 'none';
      if (match) groupVisible += 1;
    });
    group.style.display = groupVisible > 0 ? 'flex' : 'none';
    totalVisible += groupVisible;
  });
  if (sidebarEmptyHint) {
    sidebarEmptyHint.style.display = totalVisible === 0 ? 'block' : 'none';
  }
}

sidebarFindInput?.addEventListener('input', (e) => filterSidebarNav(e.target.value));
sidebarFindInput?.addEventListener('keydown', (e) => {
  if (e.key === 'Escape') {
    sidebarFindInput.value = '';
    filterSidebarNav('');
  } else if (e.key === 'Enter') {
    const firstMatch = document.querySelector('.sidebar-nav .nav-item:not([style*="display: none"])');
    if (firstMatch && firstMatch.dataset.tab) {
      switchTab(firstMatch.dataset.tab);
    }
  }
});
btnSidebarSearchClear?.addEventListener('click', () => {
  if (sidebarFindInput) {
    sidebarFindInput.value = '';
    sidebarFindInput.focus();
  }
  filterSidebarNav('');
});

// Window controls (Close ALWAYS minimizes to System Tray; only explicit Kill button exits app)
document.getElementById('winMin').onclick = () => window.deskpulse.windowControl('minimize');
document.getElementById('winMax').onclick = () => window.deskpulse.windowControl('maximize');
document.getElementById('winClose').onclick = () => window.deskpulse.windowControl('close');

function bindKillButton(btn) {
  if (!btn) return;
  const origText = btn.textContent;
  let armed = false;
  let timer = null;
  btn.onclick = () => {
    if (!armed) {
      armed = true;
      btn.textContent = 'Sicher? Nochmal klicken!';
      timer = setTimeout(() => {
        armed = false;
        btn.textContent = origText;
      }, 3500);
      return;
    }
    clearTimeout(timer);
    btn.disabled = true;
    btn.textContent = 'Beendet...';
    window.deskpulse.killApp();
  };
}
bindKillButton(document.getElementById('btnKillAppDash'));
bindKillButton(document.getElementById('btnKillAppSys'));

// Master Mode Switch & Desktop Backup
const btnToggleMasterMode = document.getElementById('btnToggleMasterMode');
btnToggleMasterMode.onclick = async () => {
  const nextActive = !appState?.settings?.deskPulseActive;
  btnToggleMasterMode.disabled = true;
  try {
    await window.deskpulse.toggleDeskPulseMode(nextActive);
    showToast(nextActive ? 'DeskPulse-Modus aktiviert!' : 'Original Windows-Modus wiederhergestellt');
  } catch {
    showToast('Modus-Wechsel fehlgeschlagen');
  } finally {
    btnToggleMasterMode.disabled = false;
  }
};
const btnBackupNow = document.getElementById('btnBackupNow');
btnBackupNow.onclick = async () => {
  btnBackupNow.disabled = true;
  try {
    const res = await window.deskpulse.backupDesktopNow();
    await renderBackupsList();
    showToast(res && (res.ok || res.id) ? 'Desktop-Abbild gespeichert!' : 'Backup fehlgeschlagen');
  } catch {
    showToast('Backup fehlgeschlagen');
  } finally {
    btnBackupNow.disabled = false;
  }
};
const btnRestoreBackup = document.getElementById('btnRestoreBackup');
btnRestoreBackup.onclick = async () => {
  btnRestoreBackup.disabled = true;
  try {
    const res = await window.deskpulse.restoreDesktopBackup();
    await renderBackupsList();
    showToast(res && res.ok ? 'Original-Desktop-Backup wiederhergestellt!' : (res?.error || 'Kein Original-Backup gefunden'));
  } catch {
    showToast('Kein Original-Backup gefunden');
  } finally {
    btnRestoreBackup.disabled = false;
  }
};

// Named Backups Tab (with seq guard + safe 2-click delete confirmation)
let backupsRenderSeq = 0;
async function renderBackupsList() {
  const listEl = document.getElementById('backupsList');
  if (!listEl) return;
  const seq = ++backupsRenderSeq;
  const backups = await window.deskpulse.listBackups();
  if (seq !== backupsRenderSeq) return;
  listEl.innerHTML = '';

  if (!backups || !backups.length) {
    listEl.innerHTML = `
      <div class="panel-box" style="align-items:center; text-align:center; padding:28px;">
        <strong>Noch keine manuellen Backups vorhanden</strong>
        <span style="color:#94a3b8; font-size:12.5px;">Erstelle oben dein erstes Desktop-Abbild, um jederzeit darauf zurückwechseln zu können.</span>
      </div>
    `;
    return;
  }

  const originalBackupId = appState?.settings?.originalWindowsBackupId || appState?.settings?.defaultBackupId || null;

  for (const bk of backups) {
    const isOriginal = bk.id === originalBackupId;
    const hasIconLayout = Boolean(bk.iconsFile || bk.regFile);

    const row = document.createElement('div');
    row.className = 'dock-pinned-item' + (isOriginal ? ' is-original' : '');

    const info = document.createElement('div');
    info.className = 'dock-pinned-info';
    const titleRow = document.createElement('div');
    titleRow.className = 'backup-title-row';
    const titleEl = document.createElement('strong');
    titleEl.textContent = bk.name;
    titleRow.appendChild(titleEl);
    if (isOriginal) {
      const badge = document.createElement('span');
      badge.className = 'badge badge-original';
      badge.textContent = 'Original-Windows-Backup';
      titleRow.appendChild(badge);
    }
    const metaEl = document.createElement('span');
    metaEl.textContent = `${bk.createdAt} · ${bk.fenceCount} Kacheln · ${bk.dockCount} Taskleisten-Apps`;
    info.append(titleRow, metaEl);

    const btns = document.createElement('div');
    btns.className = 'btn-row';

    if (!isOriginal && hasIconLayout) {
      const origBtn = document.createElement('button');
      origBtn.className = 'btn';
      origBtn.textContent = 'Als Original-Backup';
      origBtn.onclick = async () => {
        origBtn.disabled = true;
        try {
          const res = await window.deskpulse.setOriginalWindowsBackup(bk.id);
          await renderBackupsList();
          showToast(res && res.ok ? `„${bk.name}“ als Original-Windows-Backup festgelegt` : 'Backup enthält keine Icon-Positionen');
        } catch {
          showToast('Festlegen fehlgeschlagen');
        } finally {
          origBtn.disabled = false;
        }
      };
      btns.append(origBtn);
    }

    const loadBtn = document.createElement('button');
    loadBtn.className = 'btn btn-primary';
    loadBtn.textContent = 'Laden';
    loadBtn.onclick = async () => {
      loadBtn.disabled = true;
      loadBtn.textContent = 'Lädt...';
      try {
        const res = await window.deskpulse.restoreNamedBackup(bk.id);
        await renderBackupsList();
        showToast(res && res.ok ? `Backup „${bk.name}“ geladen!` : 'Laden fehlgeschlagen');
      } catch {
        showToast('Laden fehlgeschlagen');
      } finally {
        loadBtn.disabled = false;
        loadBtn.textContent = 'Laden';
      }
    };

    const delBtn = document.createElement('button');
    delBtn.className = 'btn btn-danger';
    delBtn.textContent = 'Löschen';
    if (isOriginal && backups.length <= 1) {
      delBtn.disabled = true;
      delBtn.title = 'Das letzte Original-Windows-Backup ist geschützt';
    }
    let armed = false;
    let armTimer = null;
    delBtn.onclick = async () => {
      if (delBtn.disabled) return;
      if (!armed) {
        armed = true;
        delBtn.textContent = 'Sicher?';
        armTimer = setTimeout(() => { armed = false; delBtn.textContent = 'Löschen'; }, 3000);
        return;
      }
      clearTimeout(armTimer);
      delBtn.disabled = true;
      try {
        const res = await window.deskpulse.deleteNamedBackup(bk.id);
        await renderBackupsList();
        const deletedOk = Array.isArray(res) || Boolean(res && res.ok);
        showToast(deletedOk ? 'Backup gelöscht' : 'Backup ist geschützt');
      } catch {
        showToast('Backup ist geschützt');
      } finally {
        delBtn.disabled = false;
      }
    };

    btns.append(loadBtn, delBtn);
    row.append(info, btns);
    listEl.appendChild(row);
  }
}

const btnCreateNamedBackup = document.getElementById('btnCreateNamedBackup');
btnCreateNamedBackup.onclick = async () => {
  const input = document.getElementById('backupNameInput');
  btnCreateNamedBackup.disabled = true;
  try {
    const created = await window.deskpulse.createNamedBackup(input.value);
    input.value = '';
    await renderBackupsList();
    showToast(`Backup „${created.name}“ erstellt!`);
  } catch {
    showToast('Backup fehlgeschlagen');
  } finally {
    btnCreateNamedBackup.disabled = false;
  }
};
document.getElementById('backupNameInput').addEventListener('keydown', (e) => {
  if (e.key === 'Enter') document.getElementById('btnCreateNamedBackup').click();
});

// Dashboard buttons
document.getElementById('btnDashDraw').onclick = async () => {
  await window.deskpulse.createFenceAtCursor();
  showToast('Neue Kachel auf dem Desktop erstellt');
};
document.getElementById('btnDashClean').onclick = () => window.deskpulse.toggleFencesVisible();
document.getElementById('btnDashGaming').onclick = async () => {
  const next = !appState?.settings?.gamingMode;
  await window.deskpulse.updateSettings({ gamingMode: next });
  showToast(next ? '🎮 Gaming-Modus aktiv – Kacheln & Widgets ausgeblendet' : 'Gaming-Modus beendet');
};
document.getElementById('btnDashCC').onclick = () => window.deskpulse.toggleControlCenter();

// Fence tab buttons
document.getElementById('btnFenceCreate').onclick = async () => {
  const count = (appState?.fences?.length || 0) + 1;
  await window.deskpulse.createFence({
    title: `Kachel ${count}`,
    x: 60 + count * 30,
    y: 60 + count * 24,
    width: 340,
    height: 270
  });
  showToast('Neue Desktop-Kachel erstellt');
};
document.getElementById('btnFenceClearAll').onclick = async () => {
  await window.deskpulse.clearAllFences();
  showToast('Alle Kacheln entfernt');
};
function normalizePickedFolder(picked) {
  if (!picked) return null;
  if (typeof picked === 'string') {
    const clean = picked.trim();
    if (!clean) return null;
    const parts = clean.replace(/[\\/]+$/, '').split(/[\\/]/);
    return { path: clean, name: parts[parts.length - 1] || 'Ordner-Portal' };
  }
  if (typeof picked === 'object') {
    if (picked.ok === false) return null;
    const folderPath = String(picked.path || picked.folderPath || '').trim();
    if (!folderPath) return null;
    const parts = folderPath.replace(/[\\/]+$/, '').split(/[\\/]/);
    return { path: folderPath, name: String(picked.name || parts[parts.length - 1] || 'Ordner-Portal') };
  }
  return null;
}

const btnFenceNewPortal = document.getElementById('btnFenceNewPortal');
if (btnFenceNewPortal) {
  btnFenceNewPortal.onclick = async () => {
    try {
      const picked = normalizePickedFolder(await window.deskpulse.portalPickFolder());
      if (!picked) return;
      const res = await window.deskpulse.portalCreateFence({
        title: picked.name,
        folderPath: picked.path,
        path: picked.path,
        portalPath: picked.path
      });
      showToast(res && (res.ok || res.id) ? `Ordner-Portal „${picked.name}“ erstellt!` : 'Ordner-Portal fehlgeschlagen');
    } catch {
      showToast('Ordner-Portal fehlgeschlagen');
    }
  };
}

// Dock tab buttons
document.getElementById('btnImportWinPins').onclick = async () => {
  const res = await window.deskpulse.importWindowsTaskbarPins();
  const count = res?.added ?? res?.imported ?? 0;
  showToast(`${count} angeheftete Windows-Apps importiert`);
};
document.getElementById('btnWinTaskbar').onclick = () => window.deskpulse.systemAction('taskbar-settings');
document.getElementById('btnDockPickApp').onclick = () => window.deskpulse.pickDockApp();

// Design controls
const accentPicker = document.getElementById('accentPicker');
const slOpacity = document.getElementById('slOpacity');
const valOpacity = document.getElementById('valOpacity');
const slRadius = document.getElementById('slRadius');
const valRadius = document.getElementById('valRadius');
const slBlur = document.getElementById('slBlur');
const valBlur = document.getElementById('valBlur');
const slIconSize = document.getElementById('slIconSize');
const valIconSize = document.getElementById('valIconSize');
const selAnimStyle = document.getElementById('selAnimStyle');
const slAnimSpeed = document.getElementById('slAnimSpeed');
const valAnimSpeed = document.getElementById('valAnimSpeed');

// Debounced settings helper so slider drags stay buttery smooth without disk thrashing
let pendingSettingsPatch = {};
let settingsDebounceTimer = null;
function queueSettingsUpdate(patch) {
  pendingSettingsPatch = { ...pendingSettingsPatch, ...patch };
  if (settingsDebounceTimer) clearTimeout(settingsDebounceTimer);
  settingsDebounceTimer = setTimeout(() => {
    const toSend = pendingSettingsPatch;
    pendingSettingsPatch = {};
    settingsDebounceTimer = null;
    window.deskpulse.updateSettings(toSend);
  }, 60);
}

accentPicker.oninput = () => queueSettingsUpdate({ accentColor: accentPicker.value });
slOpacity.oninput = () => {
  valOpacity.textContent = `${slOpacity.value}%`;
  queueSettingsUpdate({ opacity: Number(slOpacity.value) / 100 });
};
slRadius.oninput = () => {
  valRadius.textContent = `${slRadius.value}px`;
  queueSettingsUpdate({ borderRadius: Number(slRadius.value) });
};
slBlur.oninput = () => {
  valBlur.textContent = `${slBlur.value}px`;
  queueSettingsUpdate({ blurIntensity: Number(slBlur.value) });
};
slIconSize.oninput = () => {
  valIconSize.textContent = `${slIconSize.value}px`;
  queueSettingsUpdate({ iconSize: Number(slIconSize.value) });
};
selAnimStyle.onchange = () => {
  const nextStyle = selAnimStyle.value;
  document.documentElement.setAttribute('data-anim', nextStyle);
  window.deskpulse.updateSettings({ animationStyle: nextStyle });
  const panel = document.getElementById('tab-design');
  if (panel) {
    panel.classList.remove('dp-replay-in');
    void panel.offsetWidth;
    panel.classList.add('dp-replay-in');
    panel.addEventListener('animationend', () => panel.classList.remove('dp-replay-in'), { once: true });
  }
  showToast(`Animations-Stil: ${selAnimStyle.options[selAnimStyle.selectedIndex].text}`);
};
const btnTestAnim = document.getElementById('btnTestAnim');
if (btnTestAnim) {
  btnTestAnim.onclick = () => {
    const panel = document.getElementById('tab-design');
    if (panel) {
      panel.classList.remove('dp-replay-in');
      void panel.offsetWidth;
      panel.classList.add('dp-replay-in');
      panel.addEventListener('animationend', () => panel.classList.remove('dp-replay-in'), { once: true });
    }
    window.deskpulse.toggleControlCenter();
  };
}
slAnimSpeed.oninput = () => {
  const speed = Number(slAnimSpeed.value) / 100;
  valAnimSpeed.textContent = `${speed.toFixed(1)}x`;
  document.documentElement.style.setProperty('--dp-anim-speed', String(speed));
  queueSettingsUpdate({ animationSpeed: speed });
};
document.getElementById('chkAnimOpen').onchange = (e) => {
  window.deskpulse.updateSettings({ animWindowOpen: e.target.checked });
  showToast(e.target.checked ? 'Fenster-Animationen aktiviert' : 'Fenster-Animationen deaktiviert');
};
document.getElementById('chkAnimHover').onchange = (e) => {
  window.deskpulse.updateSettings({ animHoverEffects: e.target.checked });
  showToast(e.target.checked ? 'Hover-Physik aktiviert' : 'Hover-Physik deaktiviert');
};
document.getElementById('chkAnimStagger')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ animStagger: e.target.checked });
  showToast(e.target.checked ? 'Gestaffelte Animationen aktiv' : 'Gestaffelte Animationen aus');
});

// Dock settings
document.getElementById('chkDockEnabled').onchange = (e) =>
  window.deskpulse.updateSettings({ dockEnabled: e.target.checked });
document.getElementById('chkReplaceWinTaskbar').onchange = (e) => {
  window.deskpulse.updateSettings({ replaceWindowsTaskbar: e.target.checked });
  showToast(e.target.checked ? 'Windows-Taskleiste ausgeblendet' : 'Windows-Taskleiste wiederhergestellt');
};
document.getElementById('selDockStyle').onchange = (e) =>
  window.deskpulse.updateSettings({ dockStyle: e.target.value });
document.getElementById('selDockAlign').onchange = (e) =>
  window.deskpulse.updateSettings({ dockAlign: e.target.value });
document.getElementById('selStartAlign').onchange = (e) =>
  window.deskpulse.updateSettings({ startMenuAlign: e.target.value });
document.getElementById('selDockPos').onchange = (e) =>
  window.deskpulse.updateSettings({ dockPosition: e.target.value });
document.getElementById('selDockSize').onchange = (e) =>
  window.deskpulse.updateSettings({ dockSize: e.target.value });
document.getElementById('chkDockStats').onchange = (e) =>
  window.deskpulse.updateSettings({ showSystemStats: e.target.checked });
document.getElementById('chkDockAiAssist')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ dockShowAiAssist: e.target.checked });
  showToast(e.target.checked ? '✨ KI-Assist in Taskleiste aktiviert' : 'KI-Assist aus Taskleiste ausgeblendet');
});
document.getElementById('chkReserveWorkArea').onchange = (e) => {
  window.deskpulse.updateSettings({ reserveTaskbarSpace: e.target.checked });
  showToast(e.target.checked ? 'Arbeitsbereich für Taskleiste reserviert' : 'Voller Bildschirm freigegeben');
};
document.getElementById('chkHideInFullscreen').onchange = (e) => {
  window.deskpulse.updateSettings({ hideDockInFullscreen: e.target.checked });
  showToast(e.target.checked ? 'Vollbild-Auto-Hide aktiviert' : 'Vollbild-Auto-Hide deaktiviert');
};

// System settings
document.getElementById('chkDesktopMenu').onchange = async (e) => {
  await window.deskpulse.updateSettings({ desktopContextMenu: e.target.checked });
  showToast(e.target.checked ? 'Desktop-Rechtsklick-Menü aktiviert' : 'Desktop-Rechtsklick-Menü entfernt');
};
document.getElementById('chkDirectMenu').onchange = async (e) => {
  await window.deskpulse.updateSettings({ directContextMenu: e.target.checked });
  showToast(e.target.checked ? 'Direktes Rechtsklick-Menü aktiv' : 'Standard Windows-11-Menü aktiv');
};
document.getElementById('chkSnapGrid').onchange = (e) =>
  window.deskpulse.updateSettings({ snapToGrid: e.target.checked });
document.getElementById('chkSnapFences').onchange = (e) =>
  window.deskpulse.updateSettings({ snapToFences: e.target.checked });
document.getElementById('chkLocked').onchange = (e) =>
  window.deskpulse.updateSettings({ fencesLocked: e.target.checked });
document.getElementById('chkAutostart').onchange = (e) => {
  window.deskpulse.updateSettings({ launchAtStartup: e.target.checked });
  showToast(e.target.checked ? 'Windows-Autostart aktiviert' : 'Windows-Autostart deaktiviert');
};
document.getElementById('chkStartInTray').onchange = (e) =>
  window.deskpulse.updateSettings({ startInTray: e.target.checked });

document.getElementById('btnSaveHotkeys').onclick = async () => {
  await window.deskpulse.updateSettings({
    hotkeyToggleFences: document.getElementById('hkClean').value.trim() || 'Alt+D',
    hotkeyDrawFence: document.getElementById('hkDraw').value.trim() || 'Alt+N',
    hotkeyControlCenter: document.getElementById('hkCc').value.trim() || 'Alt+C',
    hotkeySpotlight: (document.getElementById('hkSpotlight')?.value || '').trim() || 'Alt+Space',
    hotkeySnap: (document.getElementById('hkSnap')?.value || '').trim() || 'Alt+Z',
    hotkeyShelf: (document.getElementById('hkShelf')?.value || '').trim() || 'Alt+S',
    hotkeyAiAssist: (document.getElementById('hkAiAssist')?.value || '').trim() || 'Alt+A'
  });
  showToast('Shortcuts aktualisiert');
};

function renderQuickSetups(state) {
  const grid = document.getElementById('quickSetupsGrid');
  grid.innerHTML = '';

  for (const setup of state.quickSetups || []) {
    const theme = state.themes[setup.themeId] || Object.values(state.themes)[0];
    const card = document.createElement('div');
    card.className = 'setup-card';
    card.innerHTML = `
      <div class="setup-card-head">
        <h3>${setup.name}</h3>
        <span class="badge">${setup.badge}</span>
      </div>
      <div class="setup-preview" style="background: linear-gradient(135deg, rgba(${theme.surfaceBg}, 0.95), ${theme.accentColor}33);">
        ${setup.fences
          .map(
            () =>
              `<div class="preview-box" style="background: rgba(${theme.headerBg}, ${theme.opacity}); border-color: ${theme.accentColor}66;"></div>`
          )
          .join('')}
      </div>
      <p>${setup.description}</p>
      <div class="btn-row">
        <button class="btn btn-primary" data-apply="${setup.id}">Setup aktivieren</button>
      </div>
    `;
    card.querySelector('[data-apply]').onclick = async () => {
      await window.deskpulse.applyQuickSetup(setup.id, true);
      showToast(`Setup "${setup.name}" aktiviert!`);
    };
    grid.appendChild(card);
  }
}

function renderThemes(state) {
  const grid = document.getElementById('themesGrid');
  grid.innerHTML = '';
  for (const theme of Object.values(state.themes || {})) {
    const btn = document.createElement('button');
    btn.className = 'theme-card' + (state.settings.themeId === theme.id ? ' active' : '');
    btn.innerHTML = `
      <div class="theme-swatch-bar" style="background: rgb(${theme.surfaceBg}); border: 1px solid ${theme.borderColor};">
        <span class="theme-swatch-dot" style="background: ${theme.accentColor}; box-shadow: 0 0 8px ${theme.accentColor};"></span>
        <span style="font-size:11px; color:${theme.textColor}; font-weight:600;">${theme.name}</span>
      </div>
      <strong>${theme.name}</strong>
      <span>${theme.description}</span>
    `;
    btn.onclick = async () => {
      if (settingsDebounceTimer) {
        clearTimeout(settingsDebounceTimer);
        settingsDebounceTimer = null;
        pendingSettingsPatch = {};
      }
      await window.deskpulse.applyTheme(theme.id);
      showToast(`Theme "${theme.name}" aktiv`);
    };
    grid.appendChild(btn);
  }

  // Swatches
  const swatchesWrap = document.getElementById('accentSwatches');
  swatchesWrap.querySelectorAll('.color-swatch').forEach((n) => n.remove());
  for (const hex of ACCENT_PRESETS) {
    const sw = document.createElement('button');
    sw.className = 'color-swatch' + ((state.settings.accentColor || '').toLowerCase() === hex ? ' active' : '');
    sw.style.background = hex;
    sw.title = hex;
    sw.onclick = () => window.deskpulse.updateSettings({ accentColor: hex });
    swatchesWrap.insertBefore(sw, accentPicker);
  }
}

function renderFencesList(state) {
  const list = document.getElementById('fenceList');
  list.innerHTML = '';

  if (!state.fences.length) {
    list.innerHTML = `
      <div class="panel-box" style="align-items:center; text-align:center; padding:32px;">
        <strong>Noch keine Desktop-Kacheln vorhanden</strong>
        <span style="color:#94a3b8; font-size:12.5px;">Klicke oben auf "+ Auf Desktop aufziehen" oder drücke Alt+N.</span>
      </div>
    `;
    return;
  }

  for (const fence of state.fences) {
    const row = document.createElement('div');
    row.className = 'fence-row';

    const top = document.createElement('div');
    top.className = 'fence-row-top';

    const titleWrap = document.createElement('div');
    titleWrap.className = 'fence-row-title';

    const colorInput = document.createElement('input');
    colorInput.type = 'color';
    colorInput.title = 'Eigene Akzentfarbe für diese Kachel';
    colorInput.value = fence.accentOverride || state.settings.accentColor || '#38bdf8';
    colorInput.onchange = () => window.deskpulse.updateFence(fence.id, { accentOverride: colorInput.value });

    const nameInput = document.createElement('input');
    nameInput.className = 'text-input';
    nameInput.value = fence.title;
    nameInput.style.width = '200px';
    nameInput.onchange = () => {
      const val = nameInput.value.trim();
      if (val) window.deskpulse.updateFence(fence.id, { title: val });
    };

    const meta = document.createElement('span');
    meta.className = 'fence-row-meta';
    meta.textContent = fence.portalPath
      ? `📂 Portal (${fence.portalPath}) · ${fence.items.length} Einträge`
      : `${fence.items.length} Einträge · ${fence.width}×${fence.height}px`;

    titleWrap.appendChild(colorInput);
    titleWrap.appendChild(nameInput);
    titleWrap.appendChild(meta);

    const actions = document.createElement('div');
    actions.className = 'btn-row';

    const btnFiles = document.createElement('button');
    btnFiles.className = 'btn';
    btnFiles.textContent = '+ Dateien';
    btnFiles.onclick = () => window.deskpulse.pickFilesForFence(fence.id, false);

    const btnFolders = document.createElement('button');
    btnFolders.className = 'btn';
    btnFolders.textContent = '+ Ordner';
    btnFolders.onclick = () => window.deskpulse.pickFilesForFence(fence.id, true);

    const btnImport = document.createElement('button');
    btnImport.className = 'btn';
    btnImport.textContent = 'Desktop importieren';
    btnImport.onclick = async () => {
      const res = await window.deskpulse.importDesktopToFence(fence.id);
      const count = typeof res?.count === 'number'
        ? res.count
        : (Array.isArray(res?.items) ? res.items.length : 0);
      showToast(`${count} Desktop-Einträge importiert`);
    };

    const btnCollapse = document.createElement('button');
    btnCollapse.className = 'btn';
    btnCollapse.textContent = fence.collapsed ? 'Ausklappen' : 'Einklappen';
    btnCollapse.onclick = () => window.deskpulse.updateFence(fence.id, { collapsed: !fence.collapsed });

    const btnDel = document.createElement('button');
    btnDel.className = 'btn btn-danger';
    btnDel.textContent = 'Löschen';
    btnDel.onclick = () => window.deskpulse.deleteFence(fence.id);

    actions.append(btnFiles, btnFolders, btnImport, btnCollapse, btnDel);
    top.append(titleWrap, actions);
    row.appendChild(top);
    list.appendChild(row);
  }
}

const WIDGET_ICONS = {
  clock: '🕒',
  sysmon: '📈',
  media: '🎵',
  notes: '📝',
  weather: '🌤️',
  calendar: '📅',
  pomodoro: '⏱️',
  storage: '💾',
  quickactions: '⚡',
  clipboard: '📋',
  netping: '📡',
  'ai-assistant': '🤖',
  'phone-sync': '📱',
  'screenshot-hub': '📸'
};

let widgetFilterMode = 'all'; // 'all' | 'active' | 'inactive'

document.querySelectorAll('#widgetFilterBar .wp-cat-pill').forEach((btn) => {
  btn.addEventListener('click', () => {
    widgetFilterMode = btn.dataset.wfilter || 'all';
    document.querySelectorAll('#widgetFilterBar .wp-cat-pill').forEach((b) => {
      b.classList.toggle('active', b.dataset.wfilter === widgetFilterMode);
    });
    if (appState) renderWidgetsList(appState);
  });
});

function renderWidgetsList(state) {
  const list = document.getElementById('widgetsList');
  if (!list) return;
  // Don't destroy active text input focus while editing city
  if (document.activeElement && list.contains(document.activeElement) && document.activeElement.tagName === 'INPUT') {
    return;
  }

  const allWidgets = state.widgets || [];
  const activeCount = allWidgets.filter((w) => w.enabled).length;
  const inactiveCount = allWidgets.length - activeCount;

  const btnAll = document.getElementById('btnWidgetFilterAll');
  const btnAct = document.getElementById('btnWidgetFilterActive');
  const btnInact = document.getElementById('btnWidgetFilterInactive');
  if (btnAll) btnAll.textContent = `Alle (${allWidgets.length})`;
  if (btnAct) btnAct.textContent = `Aktiv (${activeCount})`;
  if (btnInact) btnInact.textContent = `Inaktiv (${inactiveCount})`;

  const filtered = allWidgets.filter((w) => {
    if (widgetFilterMode === 'active') return !!w.enabled;
    if (widgetFilterMode === 'inactive') return !w.enabled;
    return true;
  });

  list.innerHTML = '';

  if (!filtered.length) {
    list.innerHTML = `
      <div class="panel-box" style="grid-column:1/-1; align-items:center; text-align:center; padding:26px;">
        <strong>${widgetFilterMode === 'active' ? 'Aktuell keine Desktop-Widgets aktiv' : 'Alle Desktop-Widgets sind bereits aktiv'}</strong>
        <span style="color:#94a3b8; font-size:12.5px;">Wechsle oben auf „Alle“, um alle 14 Premium-Widgets anzuzeigen und einzuschalten.</span>
      </div>
    `;
    return;
  }

  const catalogMap = new Map((state.widgetCatalog || []).map((c) => [c.type, c]));
  for (const w of filtered) {
    const meta = catalogMap.get(w.type) || {};
    const card = document.createElement('div');
    card.className = 'widget-card' + (w.enabled ? ' active' : '');

    const head = document.createElement('div');
    head.className = 'widget-card-head';

    const titleWrap = document.createElement('div');
    titleWrap.className = 'widget-card-title';
    const icoDiv = document.createElement('div');
    icoDiv.className = 'widget-card-ico';
    icoDiv.textContent = WIDGET_ICONS[w.type] || '✨';
    const textWrap = document.createElement('div');
    const titleRow = document.createElement('div');
    titleRow.className = 'backup-title-row';
    const titleStrong = document.createElement('strong');
    titleStrong.textContent = w.title;
    titleRow.appendChild(titleStrong);
    if (w.enabled) {
      const b = document.createElement('span');
      b.className = 'badge badge-original';
      b.textContent = 'Aktiv';
      titleRow.appendChild(b);
    }
    textWrap.appendChild(titleRow);
    titleWrap.append(icoDiv, textWrap);

    const swLabel = document.createElement('label');
    swLabel.className = 'switch';
    const swInput = document.createElement('input');
    swInput.type = 'checkbox';
    swInput.checked = !!w.enabled;
    swInput.onchange = async () => {
      await window.deskpulse.toggleWidget(w.id, swInput.checked);
      showToast(swInput.checked ? `Widget „${w.title}“ aktiviert` : `Widget „${w.title}“ ausgeblendet`);
    };
    const swSlider = document.createElement('span');
    swSlider.className = 'switch-slider';
    swLabel.append(swInput, swSlider);

    head.append(titleWrap, swLabel);

    const desc = document.createElement('div');
    desc.className = 'widget-card-desc';
    desc.textContent = meta.description || 'Desktop-Widget';

    const footer = document.createElement('div');
    footer.className = 'widget-card-footer';

    const extraBtns = document.createElement('div');
    extraBtns.className = 'btn-row';
    extraBtns.style.gap = '6px';

    if (w.type === 'clock') {
      const styleMap = { 'modern-digital': 'Digital', 'analog-glass': 'Analog', 'minimal-bold': 'Minimal' };
      const curSt = (w.config && w.config.style) || 'modern-digital';
      const btnSt = document.createElement('button');
      btnSt.className = 'btn';
      btnSt.textContent = `Stil: ${styleMap[curSt] || 'Digital'}`;
      btnSt.onclick = () => {
        const order = ['modern-digital', 'analog-glass', 'minimal-bold'];
        const next = order[(order.indexOf(curSt) + 1) % order.length];
        window.deskpulse.updateWidget(w.id, { config: { style: next } });
      };
      const btnSec = document.createElement('button');
      btnSec.className = 'btn';
      btnSec.textContent = (w.config && w.config.showSeconds === false) ? 'Sek: Aus' : 'Sek: An';
      btnSec.onclick = () =>
        window.deskpulse.updateWidget(w.id, { config: { showSeconds: w.config && w.config.showSeconds === false } });
      extraBtns.append(btnSt, btnSec);
    }

    if (w.type === 'weather') {
      const cityInp = document.createElement('input');
      cityInp.className = 'text-input';
      cityInp.style.width = '112px';
      cityInp.placeholder = 'Stadt...';
      cityInp.value = (w.config && w.config.city) || 'Berlin';
      cityInp.onchange = () => {
        const val = cityInp.value.trim() || 'Berlin';
        window.deskpulse.updateWidget(w.id, { config: { city: val } });
        showToast(`Wetter-Stadt: ${val}`);
      };
      const unitBtn = document.createElement('button');
      unitBtn.className = 'btn';
      const curUnit = ((w.config && w.config.unit) || 'C').toUpperCase();
      unitBtn.textContent = `°${curUnit}`;
      unitBtn.onclick = () =>
        window.deskpulse.updateWidget(w.id, { config: { unit: curUnit === 'C' ? 'F' : 'C' } });
      extraBtns.append(cityInp, unitBtn);
    }

    if (w.type === 'calendar') {
      const btnKw = document.createElement('button');
      btnKw.className = 'btn';
      const showKw = !w.config || w.config.showWeekNumbers !== false;
      btnKw.textContent = showKw ? 'KW: An' : 'KW: Aus';
      btnKw.onclick = () =>
        window.deskpulse.updateWidget(w.id, { config: { showWeekNumbers: !showKw } });
      extraBtns.appendChild(btnKw);
    }

    if (w.type === 'pomodoro') {
      const btnSound = document.createElement('button');
      btnSound.className = 'btn';
      const soundOn = !w.config || w.config.soundEnabled !== false;
      btnSound.textContent = soundOn ? '🔔 Ton: An' : '🔕 Ton: Aus';
      btnSound.onclick = () =>
        window.deskpulse.updateWidget(w.id, { config: { soundEnabled: !soundOn } });
      extraBtns.appendChild(btnSound);
    }

    if (w.type === 'storage') {
      const btnWarn = document.createElement('button');
      btnWarn.className = 'btn';
      const curThr = (w.config && w.config.warnThreshold) || 85;
      btnWarn.textContent = `Warnung >${curThr}%`;
      btnWarn.onclick = () => {
        const nextThr = curThr === 85 ? 90 : curThr === 90 ? 75 : 85;
        window.deskpulse.updateWidget(w.id, { config: { warnThreshold: nextThr } });
      };
      extraBtns.appendChild(btnWarn);
    }

    const lockBtn = document.createElement('button');
    lockBtn.className = 'btn';
    lockBtn.textContent = w.locked ? '🔒 Gesperrt' : '🔓 Frei';
    lockBtn.onclick = () => {
      window.deskpulse.updateWidget(w.id, { locked: !w.locked });
      showToast(!w.locked ? `„${w.title}“ gesperrt` : `„${w.title}“ entsperrt`);
    };

    footer.append(extraBtns, lockBtn);
    card.append(head, desc, footer);
    list.appendChild(card);
  }
}

function renderDockList(state) {
  const list = document.getElementById('dockPinnedList');
  list.innerHTML = '';

  for (const item of state.dockItems || []) {
    const row = document.createElement('div');
    row.className = 'dock-pinned-item';
    const info = document.createElement('div');
    info.className = 'dock-pinned-info';
    const nameEl = document.createElement('strong');
    nameEl.textContent = item.name;
    const pathEl = document.createElement('span');
    pathEl.textContent = item.path;
    info.append(nameEl, pathEl);
    const btn = document.createElement('button');
    btn.className = 'btn btn-danger';
    btn.textContent = 'Entfernen';
    btn.onclick = () => window.deskpulse.removeDockItem(item.id);
    row.append(info, btn);
    list.appendChild(row);
  }
}

function renderState(state) {
  appState = state;
  const s = state.settings;
  const theme = state.themes[s.themeId] || Object.values(state.themes)[0];

  // Master Mode banner
  const masterActive = s.deskPulseActive !== false;
  document.getElementById('masterModeTitle').textContent = masterActive
    ? 'DeskPulse-Modus: AKTIV'
    : 'Original Windows-Modus: AKTIV (DeskPulse pausiert)';
  const masterBtn = document.getElementById('btnToggleMasterMode');
  masterBtn.textContent = masterActive
    ? 'Alles ausschalten (Original Windows)'
    : 'DeskPulse wieder einschalten';
  masterBtn.className = masterActive ? 'btn btn-danger' : 'btn btn-primary';

  const backupText = document.getElementById('backupStampText');
  if (backupText) {
    backupText.textContent = s.lastDesktopBackup
      ? `Letztes Desktop-Abbild-Backup: ${s.lastDesktopBackup}`
      : 'Speichert deine Windows-Desktop-Icon-Positionen für den Wechsel zurück in den Original-Modus';
  }

  // Dashboard stats
  document.getElementById('statFenceCount').textContent = state.fences.length;
  document.getElementById('statThemeName').textContent = theme.name;
  document.getElementById('statCleanStatus').textContent = s.gamingMode
    ? '🎮 Gaming-Modus'
    : s.fencesVisible
      ? 'Kacheln sichtbar'
      : 'Clean Desktop';
  const btnGm = document.getElementById('btnDashGaming');
  if (btnGm) btnGm.textContent = s.gamingMode ? '🎮 Gaming: AN' : '🎮 Gaming-Modus';

  // Sidebar hotkeys
  document.getElementById('sideHkDraw').textContent = s.hotkeyDrawFence;
  document.getElementById('sideHkClean').textContent = s.hotkeyToggleFences;
  document.getElementById('sideHkCc').textContent = s.hotkeyControlCenter;
  const sideSp = document.getElementById('sideHkSpotlight');
  if (sideSp) sideSp.textContent = s.hotkeySpotlight || 'Alt+Space';
  const sideSnap = document.getElementById('sideHkSnap');
  if (sideSnap) sideSnap.textContent = s.hotkeySnap || 'Alt+Z';
  const sideShelf = document.getElementById('sideHkShelf');
  if (sideShelf) sideShelf.textContent = s.hotkeyShelf || 'Alt+S';

  // Sliders & pickers (skip overwriting an actively dragged slider)
  const ae = document.activeElement;
  if (ae !== accentPicker) accentPicker.value = s.accentColor || theme.accentColor;
  const opPct = Math.round((s.opacity ?? 0.72) * 100);
  if (ae !== slOpacity) { slOpacity.value = opPct; valOpacity.textContent = `${opPct}%`; }
  if (ae !== slRadius) { slRadius.value = s.borderRadius; valRadius.textContent = `${s.borderRadius}px`; }
  if (ae !== slBlur) { slBlur.value = s.blurIntensity; valBlur.textContent = `${s.blurIntensity}px`; }
  if (ae !== slIconSize) { slIconSize.value = s.iconSize || 40; valIconSize.textContent = `${s.iconSize || 40}px`; }
  if (ae !== selAnimStyle) selAnimStyle.value = s.animationStyle || 'fluid';
  const animSpd = Number(s.animationSpeed || 1);
  if (ae !== slAnimSpeed) { slAnimSpeed.value = Math.round(animSpd * 100); valAnimSpeed.textContent = `${animSpd.toFixed(1)}x`; }
  document.documentElement.setAttribute('data-anim', s.animationStyle || 'fluid');
  document.documentElement.setAttribute('data-anim-open', s.animWindowOpen === false ? 'off' : 'on');
  document.documentElement.setAttribute('data-anim-hover', s.animHoverEffects === false ? 'off' : 'on');
  document.documentElement.setAttribute('data-anim-stagger', s.animStagger === false ? 'off' : 'on');
  document.documentElement.style.setProperty('--dp-anim-speed', String(animSpd));
  const chkAnimOpen = document.getElementById('chkAnimOpen');
  if (chkAnimOpen) chkAnimOpen.checked = s.animWindowOpen !== false;
  const chkAnimHover = document.getElementById('chkAnimHover');
  if (chkAnimHover) chkAnimHover.checked = s.animHoverEffects !== false;
  const chkAnimStagger = document.getElementById('chkAnimStagger');
  if (chkAnimStagger) chkAnimStagger.checked = s.animStagger !== false;

  // Dock controls
  document.getElementById('chkDockEnabled').checked = !!s.dockEnabled;
  document.getElementById('chkReplaceWinTaskbar').checked = !!s.replaceWindowsTaskbar;
  document.getElementById('selDockStyle').value = s.dockStyle || 'full';
  document.getElementById('selDockAlign').value = s.dockAlign || 'center';
  document.getElementById('selStartAlign').value = s.startMenuAlign || 'left';
  document.getElementById('selDockPos').value = s.dockPosition || 'bottom';
  document.getElementById('selDockSize').value = s.dockSize || 'large';
  document.getElementById('chkDockStats').checked = !!s.showSystemStats;
  const chkDockAi = document.getElementById('chkDockAiAssist');
  if (chkDockAi) chkDockAi.checked = s.dockShowAiAssist !== false;
  document.getElementById('chkReserveWorkArea').checked = s.reserveTaskbarSpace !== false;
  document.getElementById('chkHideInFullscreen').checked = s.hideDockInFullscreen !== false;

  // System controls
  document.getElementById('chkDesktopMenu').checked = !!s.desktopContextMenu;
  document.getElementById('chkDirectMenu').checked = !!s.directContextMenu;
  document.getElementById('chkSnapGrid').checked = s.snapToGrid !== false;
  document.getElementById('chkSnapFences').checked = s.snapToFences !== false;
  document.getElementById('chkLocked').checked = !!s.fencesLocked;
  document.getElementById('chkAutostart').checked = !!s.launchAtStartup;
  document.getElementById('chkStartInTray').checked = s.startInTray !== false;
  document.getElementById('hkClean').value = s.hotkeyToggleFences;
  document.getElementById('hkDraw').value = s.hotkeyDrawFence;
  document.getElementById('hkCc').value = s.hotkeyControlCenter;
  const hkSp = document.getElementById('hkSpotlight');
  if (hkSp) hkSp.value = s.hotkeySpotlight || 'Alt+Space';
  const hkSnap = document.getElementById('hkSnap');
  if (hkSnap) hkSnap.value = s.hotkeySnap || 'Alt+Z';
  const hkShelf = document.getElementById('hkShelf');
  if (hkShelf) hkShelf.value = s.hotkeyShelf || 'Alt+S';
  const hkAi = document.getElementById('hkAiAssist');
  if (hkAi) hkAi.value = s.hotkeyAiAssist || 'Alt+A';

  renderQuickSetups(state);
  renderThemes(state);
  renderFencesList(state);
  renderWidgetsList(state);
  renderDockList(state);
  renderBackupsList();
  syncV2ModulesUi(state);
  updateInfoPanelStatus(state);
}

function updateInfoPanelStatus(state) {
  const s = state.settings || {};
  const fences = state.fences || [];
  const widgets = state.widgets || [];
  const activeWidgets = widgets.filter((w) => w.enabled).length;

  const elFences = document.getElementById('infoStatFences');
  const elFencesSub = document.getElementById('infoStatFencesSub');
  if (elFences) elFences.textContent = `${fences.length} Kachel${fences.length === 1 ? '' : 'n'}`;
  if (elFencesSub) elFencesSub.textContent = s.fencesVisible === false ? 'Clean Desktop aktiv' : 'Auf Desktop sichtbar';

  const elWidgets = document.getElementById('infoStatWidgets');
  if (elWidgets) elWidgets.textContent = `${activeWidgets} / ${widgets.length || 14} aktiv`;

  const elWp = document.getElementById('infoStatWallpaper');
  const elWpSub = document.getElementById('infoStatWallpaperSub');
  if (elWp) elWp.textContent = s.liveWallpaperEnabled ? 'Aktiv' : 'Pausiert / Aus';
  if (elWpSub) {
    elWpSub.textContent = s.liveWallpaperEnabled
      ? (s.audioVisualizerEnabled ? 'Engine + Audio-Visualizer an' : 'Multi-Monitor Engine aktiv')
      : 'Im Tab Live-Wallpaper aktivierbar';
  }

  const elSmart = document.getElementById('infoStatSmart');
  const elSmartSub = document.getElementById('infoStatSmartSub');
  if (elSmart) {
    elSmart.textContent = s.phoneSyncEnabled ? 'WLAN-Sync AN' : (s.aiEnabled !== false ? 'KI Bereit' : 'Offline');
  }
  if (elSmartSub) {
    const prov = s.aiProvider || 'local';
    const provLabel = prov === 'local' ? 'KI Lokal' : `KI: ${prov.toUpperCase()}`;
    elSmartSub.textContent = `${s.phoneSyncEnabled ? 'Remote-Deck aktiv' : 'Phone-Sync aus'} · ${provLabel}`;
  }

  // Sync Info shortcut overview badges
  const hkMap = {
    infoHkDraw: s.hotkeyDrawFence || 'Alt+N',
    infoHkClean: s.hotkeyToggleFences || 'Alt+D',
    infoHkCc: s.hotkeyControlCenter || 'Alt+C',
    infoHkSpotlight: s.hotkeySpotlight || 'Alt+Space',
    infoHkSnap: s.hotkeySnap || 'Alt+Z',
    infoHkShelf: s.hotkeyShelf || 'Alt+S',
    infoHkAiAssist: s.hotkeyAiAssist || 'Alt+A'
  };
  for (const [id, val] of Object.entries(hkMap)) {
    const el = document.getElementById(id);
    if (el) el.textContent = val;
  }
}

// =========================================================================
// DESKPULSE 2.0 MODULES STUDIO CONTROLLERS
// =========================================================================
let wpCatalogData = { categories: [], items: [] };
let wpHistoryItems = [];
let wpOnlineItems = [];
let wpOnlinePage = 1;
let wpOnlineHasMore = false;
let wpOnlineLoading = false;
let wpActiveSource = 'motionbgs'; // 'motionbgs' | 'wallhaven' | 'curated' | 'shaders' | 'custom'
let wpActiveCategory = 'popular';
let wpSearchQuery = '';
let wpMonitorsList = [];
let wpTargetMonitorId = 'all'; // 'all' or specific displayId
let snapLayoutsCache = null;
let lastAiSortPlan = null;
let lastPhoneStatus = null;
let latestUpdateInfo = null;

const MOTIONBGS_TAGS = [
  { id: 'popular', label: '🔥 Beliebt' },
  { id: 'cyberpunk', label: 'Cyberpunk' },
  { id: 'anime', label: 'Anime' },
  { id: 'gaming', label: 'Gaming' },
  { id: 'cars', label: 'Autos' },
  { id: 'space', label: 'Weltraum' },
  { id: 'nature', label: 'Natur' },
  { id: 'lofi', label: 'Lo-Fi' },
  { id: 'sci-fi', label: 'Sci-Fi' },
  { id: 'fantasy', label: 'Fantasy' },
  { id: 'abstract', label: 'Abstract' },
  { id: 'dark', label: 'Dark / OLED' },
  { id: 'neon', label: 'Neon' },
  { id: 'city', label: 'Städte' },
  { id: 'minimal', label: 'Minimal' },
  { id: 'retro', label: 'Retro' }
];

function setElChecked(id, val) {
  const el = document.getElementById(id);
  if (el) el.checked = !!val;
}
function setElVal(id, val) {
  const el = document.getElementById(id);
  if (el && document.activeElement !== el) el.value = val;
}

function populateAutoThemeSelects(state) {
  const themes = Object.values(state.themes || {});
  for (const selId of ['selAutoDayTheme', 'selAutoNightTheme']) {
    const sel = document.getElementById(selId);
    if (!sel || sel.options.length === themes.length) continue;
    sel.innerHTML = '';
    for (const t of themes) {
      const opt = document.createElement('option');
      opt.value = t.id;
      opt.textContent = t.name;
      sel.appendChild(opt);
    }
  }
}

function syncV2ModulesUi(state) {
  const s = state.settings || {};
  populateAutoThemeSelects(state);

  // Live Wallpaper & Visualizer & Auto-Theme
  setElChecked('chkWpEnabled', s.liveWallpaperEnabled);
  setElChecked('chkWpPauseFs', s.liveWallpaperPauseFullscreen !== false);
  setElVal('selWpSlideshow', String(s.liveWallpaperSlideshowMin || 0));
  setElChecked('chkVizEnabled', s.audioVisualizerEnabled);
  setElVal('selVizStyle', s.audioVisualizerStyle || 'bars');
  setElVal('selVizPosition', s.audioVisualizerPosition || 'bottom');
  const vizColorMode = s.audioVisualizerColorMode || 'accent';
  setElVal('selVizColorMode', vizColorMode);
  setElVal('inpVizCustomColor', s.audioVisualizerCustomColor || '#38bdf8');
  const vizColorWrap = document.getElementById('vizCustomColorWrap');
  if (vizColorWrap) vizColorWrap.classList.toggle('active', vizColorMode === 'custom');

  const vizPct = Math.round((typeof s.audioVisualizerOpacity === 'number' ? s.audioVisualizerOpacity : 0.9) * 100);
  setElVal('slVizOpacity', vizPct);
  const valVizOp = document.getElementById('valVizOpacity');
  if (valVizOp && document.activeElement !== document.getElementById('slVizOpacity')) valVizOp.textContent = `${vizPct}%`;

  const vizHeight = Number(s.audioVisualizerHeight ?? 220);
  setElVal('slVizHeight', vizHeight);
  const valVizH = document.getElementById('valVizHeight');
  if (valVizH && document.activeElement !== document.getElementById('slVizHeight')) valVizH.textContent = `${vizHeight}px`;

  const vizSens = Number(s.audioVisualizerSensitivity ?? 1.35);
  setElVal('slVizSens', vizSens);
  const valVizS = document.getElementById('valVizSens');
  if (valVizS && document.activeElement !== document.getElementById('slVizSens')) valVizS.textContent = `${vizSens.toFixed(2)}x`;

  const vizSmooth = Number(s.audioVisualizerSmoothing ?? 0.55);
  setElVal('slVizSmooth', vizSmooth);
  const valVizSm = document.getElementById('valVizSmooth');
  if (valVizSm && document.activeElement !== document.getElementById('slVizSmooth')) valVizSm.textContent = `${Math.round(vizSmooth * 100)}%`;

  const vizBars = Number(s.audioVisualizerBarCount ?? 64);
  setElVal('slVizBars', vizBars);
  const valVizB = document.getElementById('valVizBars');
  if (valVizB && document.activeElement !== document.getElementById('slVizBars')) valVizB.textContent = `${vizBars}`;

  const vizGlow = Number(s.audioVisualizerGlow ?? 16);
  setElVal('slVizGlow', vizGlow);
  const valVizG = document.getElementById('valVizGlow');
  if (valVizG && document.activeElement !== document.getElementById('slVizGlow')) valVizG.textContent = `${vizGlow}px`;

  setElChecked('chkVizMirror', !!s.audioVisualizerMirror);

  setElChecked('chkAutoThemeWall', s.autoThemeWallpaperSync);
  setElChecked('chkAutoThemeSched', s.autoThemeScheduleEnabled);
  setElVal('selAutoDayTheme', s.autoThemeDayThemeId || 'nordic-light');
  setElVal('selAutoNightTheme', s.autoThemeNightThemeId || 'obsidian-oled');
  setElVal('inpAutoDayHour', s.autoThemeDayHour ?? 7);
  setElVal('inpAutoNightHour', s.autoThemeNightHour ?? 19);

  // Snap, Shelf, Portals, Rules, Screenshot Hub
  setElChecked('chkSnapEnabled', s.snapZonesEnabled !== false);
  const gapVal = s.snapZonesGap ?? 8;
  setElVal('slSnapGap', gapVal);
  const valGap = document.getElementById('valSnapGap');
  if (valGap) valGap.textContent = `${gapVal}px`;
  setElChecked('chkShelfEnabled', s.dynamicShelfEnabled);
  setElChecked('chkPortalsEnabled', s.folderPortalsEnabled !== false);
  setElChecked('chkRulesEnabled', s.fenceRulesEnabled);
  setElChecked('chkScrEnabled', s.screenshotHubEnabled !== false);

  // Smart & Sync
  setElChecked('chkPhoneSyncEnabled', s.phoneSyncEnabled);
  setElChecked('chkPsClip', s.phoneSyncClipboard !== false);
  setElChecked('chkPsDrop', s.phoneSyncFileDrop !== false);
  setElChecked('chkPsRemote', s.phoneSyncRemoteControl !== false);
  setElVal('selPsDropTarget', s.phoneSyncDropTarget || 'desktop');

  setElChecked('chkAiEnabled', s.aiEnabled !== false);
  setElChecked('chkAiWakeWord', s.aiWakeWordEnabled !== false);
  setElVal('inpAiWakeWord', s.aiWakeWord || 'April');
  setElVal('selAiProvider', s.aiProvider || 'local');
  setElVal('inpAiKey', s.aiApiKey || '');
  renderAiKeyHelp(s.aiProvider || 'local');
  populateAiTtsVoiceSelect(s.aiTtsVoice || 'de-DE-KatjaNeural');
  const ttsRate = Number(s.aiTtsRate || 1.05);
  setElVal('slAiTtsRate', ttsRate);
  const valTtsRate = document.getElementById('valAiTtsRate');
  if (valTtsRate) valTtsRate.textContent = `${ttsRate.toFixed(2)}x`;
  refreshUndoSortButtons();
  setElChecked('chkPerAppMixer', s.perAppMixerEnabled !== false);
  setElChecked('chkAudioDeviceSwitch', s.audioDeviceSwitcherEnabled !== false);

  if (!wpHistoryItems.length && Array.isArray(state.wallpaperHistory) && state.wallpaperHistory.length) {
    wpHistoryItems = state.wallpaperHistory;
  }
  renderWallpaperHistoryStrip();
  renderWallpaperGallery();
  renderSnapLayoutsGrid();
  renderFenceRulesList(state);
}

// --- Live Wallpaper Gallery (Per-Monitor + Online MotionBGs/Wallhaven Browser) ---
async function loadWallpaperMonitors() {
  if (!window.deskpulse.wallpaperGetMonitors) return;
  wpMonitorsList = await window.deskpulse.wallpaperGetMonitors();
  renderWallpaperMonitors();
}

function renderWallpaperMonitors() {
  const grid = document.getElementById('wpMonitorsGrid');
  const btnAll = document.getElementById('btnWpTargetAll');
  if (btnAll) {
    btnAll.className = wpTargetMonitorId === 'all' ? 'btn btn-primary' : 'btn';
  }
  if (!grid) return;
  grid.innerHTML = '';
  for (const mon of wpMonitorsList || []) {
    const isTarget = wpTargetMonitorId === mon.id;
    const card = document.createElement('div');
    card.className = 'wp-mon-card' + (isTarget ? ' targeted' : '');

    const head = document.createElement('div');
    head.className = 'wp-mon-head';
    const title = document.createElement('strong');
    title.style.fontSize = '12.5px';
    title.textContent = mon.label;

    const sw = document.createElement('label');
    sw.className = 'switch';
    sw.onclick = (e) => e.stopPropagation();
    const inp = document.createElement('input');
    inp.type = 'checkbox';
    inp.checked = !!mon.enabled;
    inp.onchange = async () => {
      await window.deskpulse.wallpaperToggleMonitor(mon.id, inp.checked);
      await loadWallpaperMonitors();
      showToast(inp.checked ? `Live-Wallpaper auf ${mon.label} aktiviert` : `Live-Wallpaper auf ${mon.label} aus`);
    };
    const sl = document.createElement('span');
    sl.className = 'switch-slider';
    sw.append(inp, sl);
    head.append(title, sw);

    const sub = document.createElement('div');
    sub.style.fontSize = '11px';
    sub.style.color = '#94a3b8';
    const activeWpLabel = mon.wallpaperName ? `🎬 ${mon.wallpaperName}` : '';
    sub.textContent = `${mon.width}×${mon.height}px · ${activeWpLabel ? activeWpLabel + ' · ' : ''}${isTarget ? '🎯 Ausgewähltes Ziel' : 'Klicken zum Zuweisen'}`;

    card.onclick = () => {
      wpTargetMonitorId = wpTargetMonitorId === mon.id ? 'all' : mon.id;
      renderWallpaperMonitors();
      renderWallpaperHistoryStrip();
      renderWallpaperGallery();
    };
    card.append(head, sub);
    grid.appendChild(card);
  }
}

// Wallpaper Sub-Tabs (Bibliothek & Verlauf | Audio-Visualizer | Engine & Diashow)
document.querySelectorAll('#wpSubTabs .wp-subtab').forEach((btn) => {
  btn.addEventListener('click', () => {
    const target = btn.dataset.wptab || 'library';
    document.querySelectorAll('#wpSubTabs .wp-subtab').forEach((b) => {
      b.classList.toggle('active', b.dataset.wptab === target);
    });
    document.querySelectorAll('#tab-wallpaper .wp-subpanel').forEach((p) => {
      p.classList.toggle('active', p.id === `wpSubPanel-${target}`);
    });
  });
});

function formatRelativeTime(ts) {
  const num = Number(ts);
  if (!num || Number.isNaN(num)) return '';
  const diffMs = Date.now() - num;
  if (diffMs < 60 * 1000) return 'gerade eben';
  const mins = Math.floor(diffMs / 60000);
  if (mins < 60) return `vor ${mins} Min`;
  const hrs = Math.floor(mins / 60);
  const d = new Date(num);
  const hh = String(d.getHours()).padStart(2, '0');
  const mm = String(d.getMinutes()).padStart(2, '0');
  const now = new Date();
  if (d.toDateString() === now.toDateString()) {
    return hrs < 6 ? `vor ${hrs} Std` : `Heute ${hh}:${mm}`;
  }
  const yest = new Date(now);
  yest.setDate(now.getDate() - 1);
  if (d.toDateString() === yest.toDateString()) {
    return `Gestern ${hh}:${mm}`;
  }
  return `${String(d.getDate()).padStart(2, '0')}.${String(d.getMonth() + 1).padStart(2, '0')}. ${hh}:${mm}`;
}

function localFileToMediaUrl(filePath) {
  if (!filePath) return '';
  if (/^(https?:|data:|blob:|asset:)/i.test(filePath)) return filePath;
  let localPath = filePath;
  if (/^file:\/\//i.test(filePath)) {
    try {
      localPath = decodeURIComponent(filePath.replace(/^file:\/\/\/?/i, ''));
    } catch {
      localPath = filePath.replace(/^file:\/\/\/?/i, '');
    }
  }
  if (window.__TAURI__ && window.__TAURI__.core && typeof window.__TAURI__.core.convertFileSrc === 'function') {
    try { return window.__TAURI__.core.convertFileSrc(localPath); } catch {}
  }
  return 'file:///' + encodeURI(localPath.replace(/\\/g, '/'));
}

function getWallpaperThumbSrc(item) {
  if (!item) return '';
  if (item.thumbnailUrl) return item.thumbnailUrl;
  if (item.type === 'custom-image' && item.filePath) {
    return localFileToMediaUrl(item.filePath);
  }
  return '';
}

function getWallpaperHoverVidSrc(item) {
  if (!item) return '';
  if (item.previewVideoUrl) return item.previewVideoUrl;
  if (item.type === 'custom-video' && item.filePath) {
    return localFileToMediaUrl(item.filePath);
  }
  if (item.cached && item.filePath && item.type === 'online-video') {
    return localFileToMediaUrl(item.filePath);
  }
  return '';
}

function attachHoverVideoPreview(cardEl, prevEl, item) {
  const hoverVidSrc = getWallpaperHoverVidSrc(item);
  if (!hoverVidSrc) return;
  let vidEl = null;
  cardEl.addEventListener('mouseenter', () => {
    if (!vidEl) {
      vidEl = document.createElement('video');
      vidEl.className = 'wp-hover-vid';
      vidEl.muted = true;
      vidEl.loop = true;
      vidEl.playsInline = true;
      vidEl.preload = 'none';
      vidEl.src = hoverVidSrc;
      prevEl.appendChild(vidEl);
    }
    vidEl.play().then(() => vidEl && vidEl.classList.add('playing')).catch(() => {});
  });
  cardEl.addEventListener('mouseleave', () => {
    if (vidEl) {
      vidEl.pause();
      vidEl.classList.remove('playing');
    }
  });
}

function getWallpaperShortTypeLabel(item) {
  if (item.type === 'shader') return '⚡ Shader';
  if (item.type === 'online-video') return item.cached ? '🎬 Video ✓' : '🎬 Video';
  if (item.type === 'online-image') return '🖼️ 4K';
  return '📁 Lokal';
}

async function applyWallpaperAndRefresh(item, targetId, btnEl) {
  const targetMon = targetId !== 'all' ? (wpMonitorsList || []).find((m) => m.id === targetId) : null;
  const targetLabel = targetMon ? targetMon.label : 'Alle aktiven Monitore';
  const prevText = btnEl ? btnEl.textContent : '';
  if (btnEl) {
    btnEl.disabled = true;
    btnEl.textContent = (item.type === 'online-video' || item.type === 'online-image') && !item.cached ? 'Lädt HD…' : 'Startet…';
  }
  try {
    const res = await window.deskpulse.wallpaperSelect(item, targetId);
    await loadWallpaperMonitors();
    if (window.deskpulse.wallpaperGetCatalog) {
      wpCatalogData = await window.deskpulse.wallpaperGetCatalog();
    }
    if (window.deskpulse.wallpaperGetHistory) {
      wpHistoryItems = (await window.deskpulse.wallpaperGetHistory()) || [];
    }
    renderWallpaperHistoryStrip();
    renderWallpaperGallery();
    showToast(res && res.fallback ? 'Offline-Fallback: Shader gestartet' : `„${item.name}“ auf ${targetLabel} aktiv!`);
  } finally {
    if (btnEl) {
      btnEl.disabled = false;
      if (btnEl.textContent === 'Lädt HD…' || btnEl.textContent === 'Startet…') {
        btnEl.textContent = prevText;
      }
    }
  }
}

function renderWallpaperHistoryStrip() {
  const strip = document.getElementById('wpHistoryStrip');
  const countBadge = document.getElementById('wpHistoryCount');
  const clearBtn = document.getElementById('btnWpClearHistory');
  const allBtn = document.getElementById('btnWpShowAllHistory');
  if (!strip) return;

  const list = Array.isArray(wpHistoryItems) ? wpHistoryItems : [];
  if (countBadge) countBadge.textContent = String(list.length);
  if (clearBtn) clearBtn.disabled = list.length === 0;
  if (allBtn) allBtn.style.display = list.length > 0 ? 'inline-flex' : 'none';

  strip.innerHTML = '';
  if (!list.length) {
    strip.innerHTML = '<div class="wp-hist-empty">Noch kein Verlauf vorhanden – jedes Live-Wallpaper, das du aktivierst oder hochlädst, erscheint sofort hier als 1-Klick-Vorschau.</div>';
    return;
  }

  const targetMonObj = wpTargetMonitorId !== 'all' ? (wpMonitorsList || []).find((m) => m.id === wpTargetMonitorId) : null;
  const activeId = targetMonObj ? targetMonObj.wallpaperId : (appState?.settings?.liveWallpaperId || '');

  for (const item of list.slice(0, 16)) {
    const isCurrent = item.id === activeId && appState?.settings?.liveWallpaperEnabled;
    const card = document.createElement('div');
    card.className = 'wp-hist-card' + (isCurrent ? ' active' : '');

    const prev = document.createElement('div');
    prev.className = 'wp-hist-preview';
    prev.style.background = item.previewGradient || `linear-gradient(135deg, #0f172a, ${item.accentHint || '#38bdf8'})`;

    const thumbSrc = getWallpaperThumbSrc(item);
    if (thumbSrc) {
      const img = document.createElement('img');
      img.className = 'wp-thumb-img';
      img.src = thumbSrc;
      img.loading = 'lazy';
      img.alt = item.name || '';
      img.onerror = () => img.remove();
      prev.appendChild(img);
    }
    attachHoverVideoPreview(card, prev, item);

    const topRow = document.createElement('div');
    topRow.className = 'wp-hist-badges-top';
    const typePill = document.createElement('span');
    typePill.className = 'wp-pill-badge';
    typePill.textContent = getWallpaperShortTypeLabel(item);
    topRow.appendChild(typePill);
    if (item.monitorLabel) {
      const monPill = document.createElement('span');
      monPill.className = 'wp-mon-pill';
      monPill.title = `Zuletzt genutzt auf: ${item.monitorLabel}`;
      monPill.textContent = `🖥️ ${item.monitorLabel}`;
      topRow.appendChild(monPill);
    }

    const botRow = document.createElement('div');
    botRow.className = 'wp-hist-badges-bot';
    const relTime = formatRelativeTime(item.usedAt);
    if (relTime) {
      const timePill = document.createElement('span');
      timePill.className = 'wp-pill-badge';
      timePill.textContent = `🕒 ${relTime}`;
      botRow.appendChild(timePill);
    }
    if (isCurrent) {
      const actPill = document.createElement('span');
      actPill.className = 'wp-mon-pill';
      actPill.textContent = '✓ Aktiv';
      botRow.appendChild(actPill);
    }

    prev.append(topRow, botRow);

    const meta = document.createElement('div');
    meta.className = 'wp-hist-meta';
    const st = document.createElement('strong');
    st.textContent = item.name || item.id;
    st.title = item.name || item.id;
    const sp = document.createElement('span');
    sp.textContent = `${item.source || item.category || 'Live'}${item.resolution ? ' · ' + item.resolution : ''}`;
    meta.append(st, sp);

    const acts = document.createElement('div');
    acts.className = 'wp-hist-actions';

    const useBtn = document.createElement('button');
    useBtn.className = (isCurrent ? 'btn btn-primary' : 'btn') + ' btn-apply-main';
    useBtn.textContent = isCurrent
      ? '✓ Aktiv'
      : (targetMonObj ? `▶ ${targetMonObj.posLabel || targetMonObj.label}` : '▶ Aktivieren');
    useBtn.onclick = (e) => {
      e.stopPropagation();
      applyWallpaperAndRefresh(item, wpTargetMonitorId, useBtn);
    };
    acts.appendChild(useBtn);

    if (targetMonObj) {
      const allMonBtn = document.createElement('button');
      allMonBtn.className = 'btn';
      allMonBtn.textContent = 'Alle';
      allMonBtn.title = 'Auf alle aktiven Monitore anwenden';
      allMonBtn.onclick = (e) => {
        e.stopPropagation();
        applyWallpaperAndRefresh(item, 'all', allMonBtn);
      };
      acts.appendChild(allMonBtn);
    }

    card.onclick = () => useBtn.click();
    card.append(prev, meta, acts);
    strip.appendChild(card);
  }
}

async function fetchOnlineWallpapers(append = false) {
  if (!window.deskpulse.wallpaperBrowseOnline) return;
  if (!append) {
    wpOnlinePage = 1;
    wpOnlineItems = [];
  } else {
    wpOnlinePage += 1;
  }
  wpOnlineLoading = true;
  renderWallpaperGallery();
  try {
    const res = await window.deskpulse.wallpaperBrowseOnline({
      source: wpActiveSource,
      category: wpActiveCategory,
      query: wpSearchQuery,
      page: wpOnlinePage
    });
    const nextBatch = (res && Array.isArray(res.items)) ? res.items : [];
    if (append) {
      const seen = new Set(wpOnlineItems.map((i) => i.id));
      for (const it of nextBatch) {
        if (!seen.has(it.id)) { wpOnlineItems.push(it); seen.add(it.id); }
      }
    } else {
      wpOnlineItems = nextBatch;
    }
    wpOnlineHasMore = res && typeof res.hasMore === 'boolean' ? res.hasMore : nextBatch.length >= 12;
  } catch {
    if (!append) wpOnlineItems = [];
    wpOnlineHasMore = false;
  } finally {
    wpOnlineLoading = false;
    renderWallpaperGallery();
  }
}

async function loadWallpaperCatalog() {
  await loadWallpaperMonitors();
  if (window.deskpulse.wallpaperGetCatalog) {
    wpCatalogData = await window.deskpulse.wallpaperGetCatalog();
  }
  if (window.deskpulse.wallpaperGetHistory) {
    wpHistoryItems = (await window.deskpulse.wallpaperGetHistory()) || [];
  }
  renderWallpaperHistoryStrip();
  if ((wpActiveSource === 'motionbgs' || wpActiveSource === 'wallhaven') && !wpOnlineItems.length && !wpOnlineLoading) {
    await fetchOnlineWallpapers();
  } else {
    renderWallpaperGallery();
  }
}

function renderWallpaperGallery() {
  const srcBar = document.getElementById('wpSourceBar');
  const searchRow = document.getElementById('wpSearchRow');
  const catBar = document.getElementById('wpCatBar');
  const grid = document.getElementById('wpGalleryGrid');
  const pagRow = document.getElementById('wpPaginationRow');
  const pageInfo = document.getElementById('wpPageInfo');
  if (!catBar || !grid) return;

  if (srcBar) {
    srcBar.querySelectorAll('.wp-cat-pill').forEach((b) => {
      b.classList.toggle('active', b.dataset.source === wpActiveSource);
    });
  }
  if (searchRow) {
    searchRow.style.display = (wpActiveSource === 'motionbgs' || wpActiveSource === 'wallhaven') ? 'flex' : 'none';
  }

  // Category pills per source
  catBar.innerHTML = '';
  if (wpActiveSource === 'motionbgs' || wpActiveSource === 'wallhaven') {
    for (const tag of MOTIONBGS_TAGS) {
      const pill = document.createElement('button');
      pill.className = 'wp-cat-pill' + (wpActiveCategory === tag.id && !wpSearchQuery ? ' active' : '');
      pill.textContent = tag.label;
      pill.onclick = () => {
        wpActiveCategory = tag.id;
        wpSearchQuery = '';
        const inp = document.getElementById('inpWpSearch');
        if (inp) inp.value = '';
        fetchOnlineWallpapers();
      };
      catBar.appendChild(pill);
    }
  } else if (wpActiveSource === 'curated') {
    const cats = ['Alle', 'Cyberpunk', 'Anime', 'Gaming', 'Neon', 'Aurora', 'Weltraum', 'Natur', 'Lo-Fi', 'Abstract'];
    for (const cat of cats) {
      const pill = document.createElement('button');
      pill.className = 'wp-cat-pill' + (wpActiveCategory === cat ? ' active' : '');
      pill.textContent = cat;
      pill.onclick = () => { wpActiveCategory = cat; renderWallpaperGallery(); };
      catBar.appendChild(pill);
    }
  }

  // Determine items to render
  let items = [];
  if (wpActiveSource === 'motionbgs' || wpActiveSource === 'wallhaven') {
    if (wpOnlineLoading && !wpOnlineItems.length) {
      grid.innerHTML = '<div style="grid-column:1/-1; color:#7dd3fc; font-size:13px; padding:20px; text-align:center;">⏳ Lade Live-Wallpaper aus der Online-Bibliothek…</div>';
      if (pagRow) pagRow.style.display = 'none';
      return;
    }
    items = wpOnlineItems;
    if (pagRow) pagRow.style.display = wpOnlineHasMore ? 'flex' : 'none';
    if (pageInfo) pageInfo.textContent = `Seite ${wpOnlinePage} · ${wpOnlineItems.length} Live-Wallpaper geladen`;
  } else if (wpActiveSource === 'history') {
    if (pagRow) pagRow.style.display = 'none';
    items = wpHistoryItems || [];
  } else if (wpActiveSource === 'curated') {
    if (pagRow) pagRow.style.display = 'none';
    const all = (wpCatalogData.items || []).filter((i) => i.type === 'online-video' || i.type === 'online-image');
    items = (wpActiveCategory === 'Alle' || !all.some((i) => i.category === wpActiveCategory))
      ? all
      : all.filter((i) => i.category === wpActiveCategory);
  } else if (wpActiveSource === 'shaders') {
    if (pagRow) pagRow.style.display = 'none';
    items = (wpCatalogData.items || []).filter((i) => i.type === 'shader');
  } else if (wpActiveSource === 'custom') {
    if (pagRow) pagRow.style.display = 'none';
    items = (wpCatalogData.items || []).filter((i) => i.type === 'custom-video' || i.type === 'custom-image');
  }

  const targetMonObj = wpTargetMonitorId !== 'all' ? (wpMonitorsList || []).find((m) => m.id === wpTargetMonitorId) : null;
  const activeId = targetMonObj ? targetMonObj.wallpaperId : (appState?.settings?.liveWallpaperId || '');
  const targetHint = targetMonObj ? targetMonObj.label : 'Alle aktiven Monitore';

  grid.innerHTML = '';
  if (!items.length) {
    grid.innerHTML = wpActiveSource === 'custom'
      ? '<div style="grid-column:1/-1; color:#94a3b8; font-size:12.5px; padding:16px;">Noch keine eigenen Wallpaper hochgeladen – klicke oben auf „⬆️ Eigenes hochladen“ (.mp4, .webm, .gif, .jpg, .png).</div>'
      : wpActiveSource === 'history'
        ? '<div style="grid-column:1/-1; color:#94a3b8; font-size:12.5px; padding:16px;">Noch kein Verlauf vorhanden – jedes Wallpaper, das du aktivierst, wird automatisch hier gespeichert.</div>'
        : '<div style="grid-column:1/-1; color:#94a3b8; font-size:12.5px; padding:16px;">Keine Treffer gefunden – probiere einen anderen Suchbegriff oder wähle eine andere Kategorie.</div>';
    return;
  }

  for (const item of items) {
    const isCurrent = item.id === activeId && appState?.settings?.liveWallpaperEnabled;
    const card = document.createElement('div');
    card.className = 'wp-card' + (isCurrent ? ' active' : '');

    const prev = document.createElement('div');
    prev.className = 'wp-preview';
    prev.style.background = item.previewGradient || `linear-gradient(135deg, #0f172a, ${item.accentHint || '#38bdf8'})`;

    const thumbSrc = getWallpaperThumbSrc(item);
    if (thumbSrc) {
      const img = document.createElement('img');
      img.className = 'wp-thumb-img';
      img.src = thumbSrc;
      img.loading = 'lazy';
      img.alt = item.name || '';
      img.onerror = () => img.remove();
      prev.appendChild(img);
    }
    attachHoverVideoPreview(card, prev, item);

    const topBadges = document.createElement('div');
    topBadges.className = 'wp-hist-badges-top';
    if (item.monitorLabel) {
      const monPill = document.createElement('span');
      monPill.className = 'wp-mon-pill';
      monPill.textContent = `🖥️ ${item.monitorLabel}`;
      topBadges.appendChild(monPill);
    }
    const relTime = wpActiveSource === 'history' ? formatRelativeTime(item.usedAt) : '';
    if (relTime) {
      const tPill = document.createElement('span');
      tPill.className = 'wp-pill-badge';
      tPill.textContent = `🕒 ${relTime}`;
      topBadges.appendChild(tPill);
    }

    const typeLabel = item.type === 'shader'
      ? '⚡ 60fps Shader'
      : item.type === 'online-video'
        ? (item.cached ? '✓ HD Video (Lokal)' : `🎬 ${item.resolution || 'HD Video'}`)
        : item.type === 'online-image'
          ? `🖼️ ${item.resolution || '4K Bild'}`
          : '📁 Eigenes Medium';
    const botBadges = document.createElement('div');
    botBadges.className = 'wp-hist-badges-bot';
    const b1 = document.createElement('span');
    b1.className = 'wp-pill-badge';
    b1.textContent = typeLabel;
    const b2 = document.createElement('span');
    b2.className = 'wp-pill-badge';
    b2.textContent = item.source || item.category || 'Live';
    botBadges.append(b1, b2);
    prev.append(topBadges, botBadges);

    const meta = document.createElement('div');
    meta.className = 'wp-meta';
    const st = document.createElement('strong');
    st.textContent = item.name;
    const sp = document.createElement('span');
    sp.textContent = item.description || `${item.source || 'Online'} · Ziel: ${targetHint}`;
    meta.append(st, sp);

    const acts = document.createElement('div');
    acts.className = 'wp-actions';
    const useBtn = document.createElement('button');
    useBtn.className = isCurrent ? 'btn btn-primary' : 'btn';
    useBtn.textContent = isCurrent ? '✓ Aktiv' : (targetMonObj ? `▶ ${targetMonObj.posLabel || targetMonObj.label}` : '▶ Aktivieren');
    useBtn.onclick = (e) => {
      e.stopPropagation();
      applyWallpaperAndRefresh(item, wpTargetMonitorId, useBtn);
    };
    acts.appendChild(useBtn);

    if (targetMonObj) {
      const allMonBtn = document.createElement('button');
      allMonBtn.className = 'btn';
      allMonBtn.textContent = 'Alle';
      allMonBtn.title = 'Auf alle aktiven Monitore anwenden';
      allMonBtn.onclick = (e) => {
        e.stopPropagation();
        applyWallpaperAndRefresh(item, 'all', allMonBtn);
      };
      acts.appendChild(allMonBtn);
    }

    if (item.type === 'custom-video' || item.type === 'custom-image') {
      const delBtn = document.createElement('button');
      delBtn.className = 'btn btn-danger';
      delBtn.textContent = '×';
      delBtn.title = 'Eigenes Wallpaper löschen';
      delBtn.onclick = async (e) => {
        e.stopPropagation();
        await window.deskpulse.wallpaperDeleteCustom(item.id);
        await loadWallpaperCatalog();
        showToast('Eigenes Wallpaper entfernt');
      };
      acts.appendChild(delBtn);
    }

    card.onclick = () => useBtn.click();
    card.append(prev, meta, acts);
    grid.appendChild(card);
  }
}

document.getElementById('btnWpTargetAll')?.addEventListener('click', () => {
  wpTargetMonitorId = 'all';
  renderWallpaperMonitors();
  renderWallpaperHistoryStrip();
  renderWallpaperGallery();
});

document.getElementById('btnWpShowAllHistory')?.addEventListener('click', () => {
  wpActiveSource = 'history';
  wpSearchQuery = '';
  renderWallpaperGallery();
  document.getElementById('wpGalleryGrid')?.scrollIntoView({ behavior: 'smooth', block: 'start' });
});

document.getElementById('btnWpClearHistory')?.addEventListener('click', async () => {
  if (!window.deskpulse.wallpaperClearHistory) return;
  await window.deskpulse.wallpaperClearHistory();
  wpHistoryItems = [];
  renderWallpaperHistoryStrip();
  renderWallpaperGallery();
  showToast('Wallpaper-Verlauf geleert');
});

document.querySelectorAll('#wpSourceBar .wp-cat-pill').forEach((btn) => {
  btn.onclick = () => {
    wpActiveSource = btn.dataset.source;
    wpSearchQuery = '';
    const inp = document.getElementById('inpWpSearch');
    if (inp) inp.value = '';
    if (wpActiveSource === 'motionbgs' || wpActiveSource === 'wallhaven') {
      if (!MOTIONBGS_TAGS.some((t) => t.id === wpActiveCategory)) wpActiveCategory = 'cyberpunk';
      fetchOnlineWallpapers();
    } else {
      wpActiveCategory = 'Alle';
      renderWallpaperGallery();
    }
  };
});

document.getElementById('btnWpSearch')?.addEventListener('click', () => {
  const inp = document.getElementById('inpWpSearch');
  wpSearchQuery = (inp?.value || '').trim();
  fetchOnlineWallpapers(false);
});
document.getElementById('btnWpLoadMore')?.addEventListener('click', () => {
  if (!wpOnlineLoading) fetchOnlineWallpapers(true);
});
document.getElementById('selWpSlideshow')?.addEventListener('change', (e) => {
  const mins = Number(e.target.value) || 0;
  window.deskpulse.updateSettings({ liveWallpaperSlideshowMin: mins });
  showToast(mins > 0 ? `Live-Wallpaper Diashow: alle ${mins} Min` : 'Diashow deaktiviert');
});
document.getElementById('inpWpSearch')?.addEventListener('keydown', (e) => {
  if (e.key === 'Enter') document.getElementById('btnWpSearch')?.click();
});

// Wallpaper & Auto-Theme Event Bindings
document.getElementById('chkWpEnabled')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ liveWallpaperEnabled: e.target.checked });
  showToast(e.target.checked ? 'Live-Wallpaper aktiviert' : 'Live-Wallpaper deaktiviert');
});
document.getElementById('chkWpPauseFs')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ liveWallpaperPauseFullscreen: e.target.checked });
});
document.getElementById('chkVizEnabled')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ audioVisualizerEnabled: e.target.checked });
  showToast(e.target.checked ? 'Echtzeit-Audio-Visualizer aktiviert' : 'Audio-Visualizer deaktiviert');
});
document.getElementById('selVizStyle')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ audioVisualizerStyle: e.target.value });
  showToast(`Visualizer-Stil: ${e.target.options[e.target.selectedIndex]?.text || e.target.value}`);
});
document.getElementById('selVizPosition')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ audioVisualizerPosition: e.target.value });
  showToast(`Visualizer-Position: ${e.target.options[e.target.selectedIndex]?.text || e.target.value}`);
});
document.getElementById('selVizColorMode')?.addEventListener('change', (e) => {
  const mode = e.target.value;
  document.getElementById('vizCustomColorWrap')?.classList.toggle('active', mode === 'custom');
  window.deskpulse.updateSettings({ audioVisualizerColorMode: mode });
  showToast(`Farb-Modus: ${e.target.options[e.target.selectedIndex]?.text || mode}`);
});
document.getElementById('inpVizCustomColor')?.addEventListener('input', (e) => {
  const selMode = document.getElementById('selVizColorMode');
  if (selMode) selMode.value = 'custom';
  document.getElementById('vizCustomColorWrap')?.classList.add('active');
  queueSettingsUpdate({ audioVisualizerCustomColor: e.target.value, audioVisualizerColorMode: 'custom' });
});
document.getElementById('slVizOpacity')?.addEventListener('input', (e) => {
  const v = Number(e.target.value);
  const lbl = document.getElementById('valVizOpacity');
  if (lbl) lbl.textContent = `${v}%`;
  queueSettingsUpdate({ audioVisualizerOpacity: v / 100 });
});
document.getElementById('slVizHeight')?.addEventListener('input', (e) => {
  const v = Number(e.target.value);
  const lbl = document.getElementById('valVizHeight');
  if (lbl) lbl.textContent = `${v}px`;
  queueSettingsUpdate({ audioVisualizerHeight: v });
});
document.getElementById('slVizSens')?.addEventListener('input', (e) => {
  const v = Number(e.target.value);
  const lbl = document.getElementById('valVizSens');
  if (lbl) lbl.textContent = `${v.toFixed(2)}x`;
  queueSettingsUpdate({ audioVisualizerSensitivity: v });
});
document.getElementById('slVizSmooth')?.addEventListener('input', (e) => {
  const v = Number(e.target.value);
  const lbl = document.getElementById('valVizSmooth');
  if (lbl) lbl.textContent = `${Math.round(v * 100)}%`;
  queueSettingsUpdate({ audioVisualizerSmoothing: v });
});
document.getElementById('slVizBars')?.addEventListener('input', (e) => {
  const v = Number(e.target.value);
  const lbl = document.getElementById('valVizBars');
  if (lbl) lbl.textContent = `${v}`;
  queueSettingsUpdate({ audioVisualizerBarCount: v });
});
document.getElementById('slVizGlow')?.addEventListener('input', (e) => {
  const v = Number(e.target.value);
  const lbl = document.getElementById('valVizGlow');
  if (lbl) lbl.textContent = `${v}px`;
  queueSettingsUpdate({ audioVisualizerGlow: v });
});
document.getElementById('chkVizMirror')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ audioVisualizerMirror: e.target.checked });
  showToast(e.target.checked ? 'Symmetrischer Spiegel-Modus aktiv' : 'Spiegel-Modus deaktiviert');
});
document.getElementById('btnWpUpload')?.addEventListener('click', async () => {
  const res = await window.deskpulse.wallpaperImportCustom(wpTargetMonitorId);
  if (res && res.ok) {
    wpActiveSource = 'custom';
    await loadWallpaperCatalog();
    showToast(`„${res.item.name}“ hochgeladen & aktiviert!`);
  }
});
document.getElementById('btnWpClearCache')?.addEventListener('click', async () => {
  const res = await window.deskpulse.wallpaperClearCache();
  await loadWallpaperCatalog();
  showToast(`Wallpaper-Cache geleert (${res?.removedFiles || 0} Dateien)`);
});
document.getElementById('chkAutoThemeWall')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ autoThemeWallpaperSync: e.target.checked });
  showToast(e.target.checked ? 'Wallpaper-Farb-Sync aktiviert' : 'Wallpaper-Farb-Sync deaktiviert');
});
document.getElementById('btnAutoThemeExtract')?.addEventListener('click', async () => {
  const res = await window.deskpulse.autoThemeExtractNow();
  if (res && res.ok) {
    const detail = res.accentColor
      ? `Akzentfarbe angepasst (${res.accentColor})`
      : (res.themeId ? `Auto-Theme aktualisiert (${res.themeId})` : 'Auto-Theme aktualisiert');
    showToast(detail);
  } else {
    showToast('Keine Wallpaper-Farbe gefunden');
  }
});
document.getElementById('chkAutoThemeSched')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({
    autoThemeScheduleEnabled: e.target.checked,
    autoThemeEnabled: e.target.checked
  });
  showToast(e.target.checked ? 'Tag-/Nacht-Wechsel aktiviert' : 'Tag-/Nacht-Wechsel deaktiviert');
});
document.getElementById('selAutoDayTheme')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({
    autoThemeDayThemeId: e.target.value,
    autoThemeDayId: e.target.value
  });
});
document.getElementById('selAutoNightTheme')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({
    autoThemeNightThemeId: e.target.value,
    autoThemeNightId: e.target.value
  });
});
document.getElementById('inpAutoDayHour')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ autoThemeDayHour: Math.max(0, Math.min(23, Number(e.target.value) || 7)) });
});
document.getElementById('inpAutoNightHour')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ autoThemeNightHour: Math.max(0, Math.min(23, Number(e.target.value) || 19)) });
});
if (window.deskpulse.onWallpaperDownloadProgress) {
  window.deskpulse.onWallpaperDownloadProgress((prog) => {
    const el = document.getElementById('wpDownloadStatus');
    if (!el) return;
    if (prog && prog.percent < 100) {
      el.style.display = 'block';
      el.textContent = `Lade Live-Wallpaper herunter... ${prog.percent}%`;
    } else {
      el.style.display = 'none';
    }
  });
}

// --- Snap Zones, Shelf, Portals & Rules, Screenshot Hub ---
async function loadSnapAndPortalData() {
  if (!snapLayoutsCache && window.deskpulse.snapGetLayouts) {
    snapLayoutsCache = await window.deskpulse.snapGetLayouts();
  }
  renderSnapLayoutsGrid();
  if (window.deskpulse.portalGetPresets) {
    const presets = await window.deskpulse.portalGetPresets();
    const row = document.getElementById('portalPresetsRow');
    if (row) {
      row.innerHTML = '';
      for (const p of presets || []) {
        const b = document.createElement('button');
        b.className = 'btn';
        b.textContent = `📂 + ${p.name}`;
        b.onclick = async () => {
          try {
            const res = await window.deskpulse.portalCreateFence({
              title: p.name,
              folderPath: p.path,
              path: p.path,
              portalPath: p.path
            });
            showToast(res && (res.ok || res.id) ? `Ordner-Portal „${p.name}“ erstellt!` : 'Ordner nicht gefunden');
          } catch {
            showToast('Ordner nicht gefunden');
          }
        };
        row.appendChild(b);
      }
      const customBtn = document.createElement('button');
      customBtn.className = 'btn btn-primary';
      customBtn.textContent = '+ Eigener Ordner...';
      customBtn.onclick = async () => {
        try {
          const picked = normalizePickedFolder(await window.deskpulse.portalPickFolder());
          if (!picked) return;
          const res = await window.deskpulse.portalCreateFence({
            title: picked.name,
            folderPath: picked.path,
            path: picked.path,
            portalPath: picked.path
          });
          showToast(res && (res.ok || res.id) ? `Ordner-Portal „${picked.name}“ erstellt!` : 'Fehler');
        } catch {
          showToast('Fehler beim Erstellen des Ordner-Portals');
        }
      };
      row.appendChild(customBtn);
    }
  }
  if (window.deskpulse.screenshotsGetFolders) {
    const folders = await window.deskpulse.screenshotsGetFolders();
    const info = document.getElementById('scrFoldersInfo');
    if (info) {
      info.textContent = folders && folders.length
        ? `Überwachte Ordner (${folders.length}): ${folders.map((f) => f.label || f.path).join(' · ')}`
        : 'Noch keine Screenshot-Ordner erkannt.';
    }
  }
  if (appState) renderFenceRulesList(appState);
}

function renderSnapLayoutsGrid() {
  const grid = document.getElementById('snapLayoutsGrid');
  if (!grid || !snapLayoutsCache) return;
  const activeId = appState?.settings?.snapLayoutId || appState?.settings?.snapZonesLayoutId || 'halves';
  grid.innerHTML = '';
  for (const layout of Object.values(snapLayoutsCache)) {
    const card = document.createElement('button');
    card.className = 'snap-card' + (layout.id === activeId ? ' active' : '');
    const preview = document.createElement('div');
    preview.className = 'snap-mini-preview';
    for (const z of layout.zones || []) {
      const box = document.createElement('div');
      box.className = 'snap-mini-zone';
      box.style.left = `calc(${z.x * 100}% + 3px)`;
      box.style.top = `calc(${z.y * 100}% + 3px)`;
      box.style.width = `calc(${z.w * 100}% - 6px)`;
      box.style.height = `calc(${z.h * 100}% - 6px)`;
      preview.appendChild(box);
    }
    const title = document.createElement('strong');
    title.style.fontSize = '12.5px';
    title.textContent = layout.name;
    card.append(preview, title);
    card.onclick = () => {
      window.deskpulse.updateSettings({ snapLayoutId: layout.id, snapZonesLayoutId: layout.id });
      if (typeof window.deskpulse.snapSetLayout === 'function') {
        window.deskpulse.snapSetLayout(layout.id).catch(() => {});
      }
      showToast(`Snap-Layout: ${layout.name}`);
    };
    grid.appendChild(card);
  }
}

function renderFenceRulesList(state) {
  const list = document.getElementById('fenceRulesList');
  if (!list) return;
  const rules = state.fenceRules || [];
  const normalFences = (state.fences || []).filter((f) => !f.portalPath);
  list.innerHTML = '';
  if (!rules.length) {
    list.innerHTML = '<div style="font-size:12px; color:#94a3b8; padding:6px 2px;">Keine Auto-Sort-Regeln aktiv. Klicke auf „+ Standard-Regeln“, um sofort loszulegen.</div>';
    return;
  }
  for (let i = 0; i < rules.length; i++) {
    const r = rules[i];
    const row = document.createElement('div');
    row.className = 'rule-row';

    const left = document.createElement('div');
    left.style.display = 'flex';
    left.style.flexDirection = 'column';
    left.style.gap = '2px';
    const t = document.createElement('strong');
    t.style.fontSize = '12.5px';
    t.textContent = r.name;
    const sub = document.createElement('span');
    sub.style.fontSize = '11px';
    sub.style.color = '#94a3b8';
    sub.textContent = `${r.matchType.toUpperCase()}: ${r.pattern}`;
    left.append(t, sub);

    const right = document.createElement('div');
    right.className = 'btn-row';
    right.style.alignItems = 'center';

    const sel = document.createElement('select');
    const emptyOpt = document.createElement('option');
    emptyOpt.value = '';
    emptyOpt.textContent = 'Ziel-Kachel wählen...';
    sel.appendChild(emptyOpt);
    for (const f of normalFences) {
      const opt = document.createElement('option');
      opt.value = f.id;
      opt.textContent = f.title;
      if (f.id === r.targetFenceId) opt.selected = true;
      sel.appendChild(opt);
    }
    sel.onchange = () => {
      const next = rules.map((x, idx) => idx === i ? { ...x, targetFenceId: sel.value } : x);
      window.deskpulse.rulesSave(next);
    };

    const del = document.createElement('button');
    del.className = 'btn btn-danger';
    del.textContent = '×';
    del.onclick = () => {
      const next = rules.filter((_, idx) => idx !== i);
      window.deskpulse.rulesSave(next);
    };
    right.append(sel, del);
    row.append(left, right);
    list.appendChild(row);
  }
}

document.getElementById('chkSnapEnabled')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ snapZonesEnabled: e.target.checked });
});
document.getElementById('slSnapGap')?.addEventListener('input', (e) => {
  const v = Number(e.target.value);
  const lbl = document.getElementById('valSnapGap');
  if (lbl) lbl.textContent = `${v}px`;
  queueSettingsUpdate({ snapZonesGap: v });
});
document.getElementById('btnTestSnap')?.addEventListener('click', () => window.deskpulse.snapOpenOverlay());
document.getElementById('btnTestShelf')?.addEventListener('click', () => window.deskpulse.shelfToggle());
document.getElementById('btnShelfOpenNow')?.addEventListener('click', () => window.deskpulse.shelfToggle());
document.getElementById('btnShelfClearNow')?.addEventListener('click', async () => {
  await window.deskpulse.shelfClear();
  showToast('Dynamic Shelf geleert');
});
document.getElementById('chkShelfEnabled')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ dynamicShelfEnabled: e.target.checked });
});
document.getElementById('chkPortalsEnabled')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ folderPortalsEnabled: e.target.checked });
});
document.getElementById('chkRulesEnabled')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ fenceRulesEnabled: e.target.checked });
});
document.getElementById('btnRulesAddPresets')?.addEventListener('click', async () => {
  const presets = await window.deskpulse.rulesGetPresets();
  const existing = appState?.fenceRules || [];
  const normalFences = (appState?.fences || []).filter((f) => !f.portalPath);
  const merged = [...existing];
  for (const p of presets || []) {
    if (merged.some((r) => r.id === p.id)) continue;
    const matchFence = normalFences.find((f) => (f.title || '').toLowerCase().includes((p.suggestedFenceTitle || '').toLowerCase()));
    merged.push({ ...p, targetFenceId: matchFence ? matchFence.id : (normalFences[0]?.id || '') });
  }
  await window.deskpulse.rulesSave(merged);
  showToast('Standard-Regeln hinzugefügt');
});
document.getElementById('btnRulesRunNow')?.addEventListener('click', async () => {
  const res = await window.deskpulse.rulesRunNow();
  await refreshUndoSortButtons();
  const movedCount = res?.moved ?? res?.matched ?? 0;
  showToast(`${movedCount} Desktop-Dateien nach Regeln sortiert`);
});
async function performUndoAutoSort() {
  if (!window.deskpulse.aiUndoSort) return;
  const res = await window.deskpulse.aiUndoSort();
  await refreshUndoSortButtons();
  if (res && res.ok) {
    showToast(res.undoneLabel ? `↩️ Rückgängig gemacht: ${res.undoneLabel}` : '↩️ Letzte Sortierung rückgängig gemacht!');
  } else {
    showToast(res?.error || 'Nichts zum Rückgängigmachen');
  }
}
async function refreshUndoSortButtons() {
  if (!window.deskpulse.aiCanUndoSort) return;
  const info = await window.deskpulse.aiCanUndoSort();
  for (const id of ['btnAiUndoSort', 'btnRulesUndoSort']) {
    const b = document.getElementById(id);
    if (!b) continue;
    b.style.display = info && info.canUndo ? 'inline-flex' : 'none';
    if (info && info.label) b.title = `Rückgängig: ${info.label}`;
  }
}
document.getElementById('btnRulesUndoSort')?.addEventListener('click', performUndoAutoSort);
document.getElementById('btnAiUndoSort')?.addEventListener('click', performUndoAutoSort);
document.getElementById('chkScrEnabled')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ screenshotHubEnabled: e.target.checked });
});
document.getElementById('btnScrAddDir')?.addEventListener('click', async () => {
  const res = await window.deskpulse.screenshotsPickCustomDir();
  if (res && res.ok) {
    loadSnapAndPortalData();
    showToast('Screenshot-Ordner hinzugefügt');
  }
});
document.getElementById('btnScrOpenWidget')?.addEventListener('click', async () => {
  await window.deskpulse.toggleWidget('widget-screenshot-hub', true);
  showToast('Screenshot- & Clip-Hub Widget aktiviert!');
});

// --- Smart & Sync (Phone Sync, AI, Audio Mixer) ---
async function loadPhoneSyncStatus() {
  if (!window.deskpulse.phoneSyncGetStatus) return;
  const st = await window.deskpulse.phoneSyncGetStatus();
  renderPhoneSyncStatus(st);
}

function renderPhoneSyncStatus(st) {
  lastPhoneStatus = st;
  const box = document.getElementById('phoneSyncLiveBox');
  if (!box) return;
  if (!st || !st.running) {
    box.style.display = 'none';
    return;
  }
  box.style.display = 'flex';
  const qrBox = document.getElementById('phoneQrBox');
  if (qrBox && st.qrSvg) qrBox.innerHTML = st.qrSvg;
  const urlEl = document.getElementById('phoneSyncUrl');
  if (urlEl) urlEl.textContent = st.url || '';
  const onlineCount = (st.connectedDevices || []).filter((d) => d.online).length;
  const devEl = document.getElementById('phoneDevicesLabel');
  if (devEl) devEl.textContent = `${onlineCount} Gerät(e) verbunden · Code: ${st.token}`;
  const batEl = document.getElementById('phoneBatteryLabel');
  if (batEl) {
    batEl.textContent = st.lastPhoneBattery && typeof st.lastPhoneBattery.level === 'number'
      ? `🔋 ${Math.round(st.lastPhoneBattery.level)}%${st.lastPhoneBattery.charging ? ' ⚡' : ''}`
      : '';
  }
  const evEl = document.getElementById('phoneEventsLog');
  if (evEl) {
    const recent = (st.recentEvents || []).slice(0, 3);
    evEl.textContent = recent.length
      ? 'Zuletzt: ' + recent.map((e) => `${e.title}${e.detail ? ' (' + e.detail + ')' : ''}`).join(' · ')
      : 'Scanne den QR-Code mit der Smartphone-Kamera (im selben WLAN).';
  }
}

if (window.deskpulse.onPhoneSyncStatus) {
  window.deskpulse.onPhoneSyncStatus(renderPhoneSyncStatus);
}

document.getElementById('chkPhoneSyncEnabled')?.addEventListener('change', async (e) => {
  if (e.target.checked) {
    const st = await window.deskpulse.phoneSyncStart();
    renderPhoneSyncStatus(st);
    showToast('Smartphone-Sync im WLAN gestartet!');
  } else {
    const st = await window.deskpulse.phoneSyncStop();
    renderPhoneSyncStatus(st);
    showToast('Smartphone-Sync gestoppt');
  }
});
document.getElementById('btnPhoneRing')?.addEventListener('click', async () => {
  const res = await window.deskpulse.phoneSyncRingPhone();
  showToast(res && res.clientsNotified > 0 ? '🔔 Handy wird angeklingelt!' : 'Kein Smartphone verbunden');
});
document.getElementById('btnPhoneShareFile')?.addEventListener('click', async () => {
  const res = await window.deskpulse.phoneSyncPickShareFile();
  if (res && res.status) renderPhoneSyncStatus(res.status);
  if (res && res.ok) {
    const count = Array.isArray(res.shared) ? res.shared.length : (res.file ? 1 : 0);
    showToast(`${count} Datei(en) für Handy freigegeben!`);
  } else if (res && res.error) {
    showToast(`Freigabe fehlgeschlagen: ${res.error}`);
  }
});
document.getElementById('btnPhoneCopyUrl')?.addEventListener('click', () => {
  if (lastPhoneStatus && lastPhoneStatus.url) {
    window.deskpulse.copyToClipboard(lastPhoneStatus.url);
    showToast('Sync-Link kopiert!');
  }
});
document.getElementById('btnPhoneRegenCode')?.addEventListener('click', async () => {
  const st = await window.deskpulse.phoneSyncRegenerateToken();
  renderPhoneSyncStatus(st);
  showToast('Neuer 6-stelliger Kopplungs-Code erstellt!');
});
document.getElementById('btnPhoneFirewall')?.addEventListener('click', async () => {
  if (!window.deskpulse.phoneSyncAllowFirewall) return;
  showToast('Öffne Windows-Firewall-Freigabe…');
  const res = await window.deskpulse.phoneSyncAllowFirewall();
  showToast(res && res.ok ? '🛡️ WLAN-Ports 47821 & 47822 in Firewall freigegeben!' : 'Firewall-Freigabe abgebrochen');
});
document.getElementById('chkPsClip')?.addEventListener('change', (e) => window.deskpulse.updateSettings({ phoneSyncClipboard: e.target.checked }));
document.getElementById('chkPsDrop')?.addEventListener('change', (e) => window.deskpulse.updateSettings({ phoneSyncFileDrop: e.target.checked }));
document.getElementById('chkPsRemote')?.addEventListener('change', (e) => window.deskpulse.updateSettings({ phoneSyncRemoteControl: e.target.checked }));
document.getElementById('selPsDropTarget')?.addEventListener('change', (e) => window.deskpulse.updateSettings({ phoneSyncDropTarget: e.target.value }));

// AI Controls & Dynamic API-Key Links
const AI_KEY_GUIDES = {
  local: {
    text: '✓ Läuft 100 % lokal, kostenlos & offline auf deinem PC – kein API-Key nötig.',
    url: '',
    btnLabel: ''
  },
  gemini: {
    text: 'Google Gemini API (großzügiges Gratis-Kontingent) – Key direkt im Google AI Studio erstellen & kopieren:',
    url: 'https://aistudio.google.com/apikey',
    btnLabel: '🔑 Google AI Studio öffnen ↗'
  },
  openai: {
    text: 'OpenAI API (GPT-4o / GPT-4o-mini) – API-Key direkt in deinem OpenAI-Dashboard erstellen & kopieren:',
    url: 'https://platform.openai.com/api-keys',
    btnLabel: '🔑 OpenAI API-Keys öffnen ↗'
  },
  openrouter: {
    text: 'OpenRouter (Gemini, Claude, GPT & kostenlose Modelle über einen Key) – Key direkt hier erstellen:',
    url: 'https://openrouter.ai/keys',
    btnLabel: '🔑 OpenRouter Keys öffnen ↗'
  }
};

function renderAiKeyHelp(provider) {
  const box = document.getElementById('aiKeyHelpBox');
  if (!box) return;
  const info = AI_KEY_GUIDES[provider] || AI_KEY_GUIDES.local;
  box.innerHTML = '';
  const span = document.createElement('span');
  span.textContent = info.text;
  box.appendChild(span);
  if (info.url) {
    const btn = document.createElement('button');
    btn.className = 'btn btn-primary';
    btn.style.fontSize = '11.5px';
    btn.style.padding = '5px 11px';
    btn.textContent = info.btnLabel;
    btn.onclick = () => window.deskpulse.openExternalUrl(info.url);
    box.appendChild(btn);
  }
}

document.getElementById('chkAiEnabled')?.addEventListener('change', (e) => window.deskpulse.updateSettings({ aiEnabled: e.target.checked }));
document.getElementById('chkAiWakeWord')?.addEventListener('change', (e) => {
  const w = (document.getElementById('inpAiWakeWord')?.value || appState?.settings?.aiWakeWord || 'April').trim() || 'April';
  window.deskpulse.updateSettings({ aiWakeWordEnabled: e.target.checked });
  showToast(e.target.checked ? `Sprach-Aktivierung („Hey ${w}“) aktiviert` : 'Sprach-Aktivierung deaktiviert');
});
function saveAiWakeWord() {
  const inp = document.getElementById('inpAiWakeWord');
  const name = (inp?.value || 'April').trim() || 'April';
  if (inp) inp.value = name;
  window.deskpulse.updateSettings({ aiWakeWord: name });
  showToast(`Wake-Word gespeichert: „Hey ${name}“`);
}
document.getElementById('btnAiSaveWakeWord')?.addEventListener('click', saveAiWakeWord);
document.getElementById('btnAiTestWakePopup')?.addEventListener('click', () => {
  window.deskpulse.showAprilWake?.({
    text: '„Hey April, ich höre zu…“',
    sub: 'Dauerhaft aktiv · Sprich los oder ✕ zum Schließen',
    mode: 'listening',
    autoListen: true,
    persistent: true
  });
  showToast('✨ April-Popup gestartet (bleibt offen bis ✕)');
});
document.getElementById('inpAiWakeWord')?.addEventListener('keydown', (e) => {
  if (e.key === 'Enter') saveAiWakeWord();
});
document.getElementById('selAiProvider')?.addEventListener('change', (e) => {
  renderAiKeyHelp(e.target.value);
  window.deskpulse.updateSettings({ aiProvider: e.target.value });
});
document.getElementById('btnAiSaveKey')?.addEventListener('click', async () => {
  const key = (document.getElementById('inpAiKey')?.value || '').trim();
  const provider = document.getElementById('selAiProvider')?.value || 'local';
  const resolvedProv = key && provider === 'local' ? 'gemini' : provider;
  await window.deskpulse.updateSettings({ aiApiKey: key, aiProvider: resolvedProv });
  renderAiKeyHelp(resolvedProv);
  showToast('KI-Konfiguration gespeichert – teste Verbindung…');
  document.getElementById('btnAiTestKey')?.click();
});
document.getElementById('btnAiTestKey')?.addEventListener('click', async () => {
  if (!window.deskpulse.aiTestConnection) return;
  const stEl = document.getElementById('aiKeyTestStatus');
  const key = (document.getElementById('inpAiKey')?.value || '').trim();
  const provider = document.getElementById('selAiProvider')?.value || 'local';
  if (stEl) {
    stEl.style.display = 'block';
    stEl.style.background = 'rgba(56,189,248,0.12)';
    stEl.style.color = '#7dd3fc';
    stEl.textContent = '⏳ Teste API-Verbindung…';
  }
  const res = await window.deskpulse.aiTestConnection({ aiApiKey: key, aiProvider: key && provider === 'local' ? 'gemini' : provider });
  if (stEl) {
    if (res && res.ok) {
      stEl.style.background = 'rgba(34,197,94,0.16)';
      stEl.style.color = '#86efac';
      stEl.textContent = `✅ ${res.message || 'API-Verbindung erfolgreich!'}`;
    } else {
      stEl.style.background = 'rgba(244,63,94,0.16)';
      stEl.style.color = '#fda4af';
      stEl.textContent = `❌ Fehler: ${res?.error || 'Verbindung fehlgeschlagen'}`;
    }
  }
});
document.getElementById('btnAiOpenAssist')?.addEventListener('click', () => {
  if (window.deskpulse.toggleAiAssist) window.deskpulse.toggleAiAssist();
});
document.getElementById('btnAiScanDesktop')?.addEventListener('click', async () => {
  const plan = await window.deskpulse.aiClassifyDesktop();
  lastAiSortPlan = plan;
  const box = document.getElementById('aiSortPreview');
  const applyBtn = document.getElementById('btnAiApplyPlan');
  if (!box) return;
  box.style.display = 'block';
  if (!plan || !plan.suggestions || !plan.suggestions.length) {
    box.textContent = '✨ Dein Desktop ist bereits komplett aufgeräumt – keine unsortierten Icons gefunden!';
    if (applyBtn) applyBtn.style.display = 'none';
    return;
  }
  const lines = plan.suggestions.slice(0, 12).map((s) => `• ${s.item.name}  →  [${s.targetFenceTitle}] (${s.reason})`);
  if (plan.suggestions.length > 12) lines.push(`... und ${plan.suggestions.length - 12} weitere Einträge`);
  box.textContent = `${plan.suggestions.length} Desktop-Icons können einsortiert werden:\n` + lines.join('\n');
  if (applyBtn) applyBtn.style.display = 'inline-flex';
});
document.getElementById('btnAiApplyPlan')?.addEventListener('click', async () => {
  if (!lastAiSortPlan || !lastAiSortPlan.suggestions?.length) return;
  const res = await window.deskpulse.aiApplySortPlan(lastAiSortPlan.suggestions);
  await refreshUndoSortButtons();
  showToast(`✨ ${res?.moved || 0} Desktop-Icons sortiert! (Rückgängig verfügbar)`);
  const box = document.getElementById('aiSortPreview');
  const applyBtn = document.getElementById('btnAiApplyPlan');
  if (box) box.style.display = 'none';
  if (applyBtn) applyBtn.style.display = 'none';
  lastAiSortPlan = null;
});
document.getElementById('btnAiQuickAsk')?.addEventListener('click', async () => {
  const inp = document.getElementById('inpAiQuickPrompt');
  const out = document.getElementById('aiQuickAnswer');
  if (!inp || !out || !inp.value.trim()) return;
  out.style.display = 'block';
  out.textContent = 'Denkt nach...';
  const res = await window.deskpulse.aiAsk(inp.value.trim());
  out.textContent = `[${res?.mode === 'online' ? res.provider : 'Lokal'}] ${res?.answer || 'Keine Antwort.'}`;
});
document.getElementById('inpAiQuickPrompt')?.addEventListener('keydown', (e) => {
  if (e.key === 'Enter') document.getElementById('btnAiQuickAsk')?.click();
});
document.getElementById('chkPerAppMixer')?.addEventListener('change', (e) => window.deskpulse.updateSettings({ perAppMixerEnabled: e.target.checked }));
document.getElementById('chkAudioDeviceSwitch')?.addEventListener('change', (e) => window.deskpulse.updateSettings({ audioDeviceSwitcherEnabled: e.target.checked }));

// --- Neural-Stimme (Edge Neural TTS) ---
const DEFAULT_TTS_VOICES = [
  { id: 'de-DE-KatjaNeural', label: 'Katja (Neural · Deutsch, Warm & Natürlich)' },
  { id: 'de-DE-ConradNeural', label: 'Conrad (Neural · Deutsch, Klar & Ruhig)' },
  { id: 'de-DE-AmalaNeural', label: 'Amala (Neural · Deutsch, Freundlich)' },
  { id: 'de-DE-KillianNeural', label: 'Killian (Neural · Deutsch, Modern)' },
  { id: 'de-DE-SeraphinaMultilingualNeural', label: 'Seraphina (Multilingual · Premium)' },
  { id: 'de-DE-FlorianMultilingualNeural', label: 'Florian (Multilingual · Premium)' },
  { id: 'de-AT-IngridNeural', label: 'Ingrid (Österreich · Neural)' },
  { id: 'de-CH-LeniNeural', label: 'Leni (Schweiz · Neural)' }
];
let cachedTtsVoices = DEFAULT_TTS_VOICES;
let ttsTestAudioEl = null;

function populateAiTtsVoiceSelect(selectedVoiceId) {
  const sel = document.getElementById('selAiTtsVoice');
  if (!sel) return;
  const list = cachedTtsVoices && cachedTtsVoices.length ? cachedTtsVoices : DEFAULT_TTS_VOICES;
  if (sel.options.length !== list.length) {
    sel.innerHTML = '';
    for (const v of list) {
      const opt = document.createElement('option');
      opt.value = v.id;
      opt.textContent = v.label;
      sel.appendChild(opt);
    }
  }
  const target = selectedVoiceId || appState?.settings?.aiTtsVoice || list[0]?.id || 'de-DE-KatjaNeural';
  if (document.activeElement !== sel) {
    if (!Array.from(sel.options).some((o) => o.value === target) && target) {
      const extra = document.createElement('option');
      extra.value = target;
      extra.textContent = target;
      sel.appendChild(extra);
    }
    sel.value = target;
  }
}

async function loadAiTtsVoices() {
  try {
    if (window.deskpulse.aiTtsVoices) {
      const raw = await window.deskpulse.aiTtsVoices();
      const arr = Array.isArray(raw) ? raw : (Array.isArray(raw?.voices) ? raw.voices : []);
      if (arr.length) {
        cachedTtsVoices = arr.map((v) => (
          typeof v === 'string'
            ? { id: v, label: v }
            : {
                id: v.id || v.shortName || v.ShortName || v.voice || '',
                label: v.label || v.name || v.friendlyName || v.FriendlyName || v.id || ''
              }
        )).filter((v) => v.id);
      }
    }
  } catch {
    cachedTtsVoices = DEFAULT_TTS_VOICES;
  }
  populateAiTtsVoiceSelect(appState?.settings?.aiTtsVoice);
}

document.getElementById('selAiTtsVoice')?.addEventListener('change', (e) => {
  window.deskpulse.updateSettings({ aiTtsVoice: e.target.value });
  showToast(`Neural-Stimme: ${e.target.options[e.target.selectedIndex]?.text || e.target.value}`);
});

document.getElementById('slAiTtsRate')?.addEventListener('input', (e) => {
  const rate = Number(e.target.value) || 1.05;
  const lbl = document.getElementById('valAiTtsRate');
  if (lbl) lbl.textContent = `${rate.toFixed(2)}x`;
  queueSettingsUpdate({ aiTtsRate: rate });
});

document.getElementById('btnAiTestVoice')?.addEventListener('click', async () => {
  const btn = document.getElementById('btnAiTestVoice');
  const voice = document.getElementById('selAiTtsVoice')?.value || appState?.settings?.aiTtsVoice || 'de-DE-KatjaNeural';
  const rate = Number(document.getElementById('slAiTtsRate')?.value || appState?.settings?.aiTtsRate || 1.05);
  const sampleText = 'Hallo! Ich bin dein DeskPulse Assistent mit natürlicher Neural-Stimme.';

  if (ttsTestAudioEl) {
    try { ttsTestAudioEl.pause(); } catch {}
    ttsTestAudioEl = null;
  }
  if (btn) {
    btn.disabled = true;
    btn.textContent = '⏳ Spricht…';
  }
  try {
    let played = false;
    if (window.deskpulse.aiTtsSpeak) {
      const res = await window.deskpulse.aiTtsSpeak(sampleText, { voiceId: voice, voice, rate });
      const audioSrc = res?.audioDataUrl || res?.dataUrl
        || (res?.audioBase64 ? `data:${res.mimeType || 'audio/mpeg'};base64,${res.audioBase64}` : '')
        || (res?.filePath ? localFileToMediaUrl(res.filePath) : '');
      if (audioSrc) {
        ttsTestAudioEl = new Audio(audioSrc);
        await ttsTestAudioEl.play();
        played = true;
      } else if (res && res.ok) {
        played = true;
      }
    }
    if (!played && window.speechSynthesis) {
      window.speechSynthesis.cancel();
      const u = new SpeechSynthesisUtterance(sampleText);
      u.lang = 'de-DE';
      u.rate = rate;
      window.speechSynthesis.speak(u);
      played = true;
    }
    if (played) showToast('🔊 Neural-Stimme wird abgespielt');
  } catch {
    showToast('Stimmtest fehlgeschlagen');
  } finally {
    if (btn) {
      btn.disabled = false;
      btn.textContent = '🔊 Stimme testen';
    }
  }
});

document.getElementById('btnInfoGitHubReleases')?.addEventListener('click', () => {
  window.deskpulse.openExternalUrl('https://github.com/bengessert-ui/DeskPulse-Studio/releases');
});

// --- Aprils Langzeit-Gedächtnis & Permanenter Verlauf ---
let studioAiHistoryCount = 0;
let studioAiMemories = [];

function normalizeStudioAiHistory(payload) {
  const raw = Array.isArray(payload)
    ? payload
    : (payload && Array.isArray(payload.history) ? payload.history
      : (payload && Array.isArray(payload.messages) ? payload.messages
        : (payload && Array.isArray(payload.items) ? payload.items : [])));
  return raw.filter((m) => m && typeof m === 'object' && String(m.text ?? m.content ?? m.message ?? '').trim().length > 0);
}

function normalizeStudioAiMemories(payload) {
  const raw = Array.isArray(payload)
    ? payload
    : (payload && Array.isArray(payload.memories) ? payload.memories
      : (payload && Array.isArray(payload.items) ? payload.items : []));
  return raw
    .map((m, idx) => {
      if (typeof m === 'string') {
        const fact = m.trim();
        return fact ? { id: String(idx), fact } : null;
      }
      if (!m || typeof m !== 'object') return null;
      const fact = String(m.fact ?? m.text ?? m.content ?? m.value ?? '').trim();
      if (!fact) return null;
      return { id: m.id != null ? String(m.id) : String(idx), fact, createdAt: m.createdAt || m.ts || '' };
    })
    .filter(Boolean);
}

function updateAiMemoryStatsPill() {
  const pill = document.getElementById('aiMemoryStatsPill');
  if (!pill) return;
  pill.textContent = `💬 ${studioAiHistoryCount} Nachrichten gespeichert · 🧠 ${studioAiMemories.length} Erinnerungen`;
}

function renderAiMemoriesList() {
  const wrap = document.getElementById('aiMemoriesList');
  if (!wrap) return;
  wrap.innerHTML = '';

  if (!studioAiMemories.length) {
    const empty = document.createElement('div');
    empty.className = 'ai-memory-empty';
    empty.textContent = 'Noch keine dauerhaften Erinnerungen gespeichert — sag April im Chat „Merk dir …“ oder füge unten direkt Fakten hinzu.';
    wrap.appendChild(empty);
    return;
  }

  for (const mem of studioAiMemories) {
    const chip = document.createElement('div');
    chip.className = 'ai-memory-chip';

    const txt = document.createElement('span');
    txt.className = 'ai-memory-chip-text';
    txt.textContent = `🧠 ${mem.fact}`;
    if (mem.createdAt) chip.title = `Gespeichert: ${mem.createdAt}`;

    const delBtn = document.createElement('button');
    delBtn.type = 'button';
    delBtn.className = 'ai-memory-chip-del';
    delBtn.textContent = '×';
    delBtn.title = 'Erinnerung entfernen';
    delBtn.onclick = async () => {
      if (!window.deskpulse.deleteAiMemory) return;
      delBtn.disabled = true;
      try {
        const res = await window.deskpulse.deleteAiMemory(mem.id);
        if (res && (Array.isArray(res) || Array.isArray(res.memories) || Array.isArray(res.items))) {
          studioAiMemories = normalizeStudioAiMemories(res);
          updateAiMemoryStatsPill();
          renderAiMemoriesList();
        } else {
          studioAiMemories = studioAiMemories.filter((x) => x.id !== mem.id);
          updateAiMemoryStatsPill();
          renderAiMemoriesList();
          loadAiMemoryAndHistory();
        }
        showToast('Erinnerung gelöscht');
      } catch {
        delBtn.disabled = false;
        showToast('Löschen fehlgeschlagen');
      }
    };

    chip.append(txt, delBtn);
    wrap.appendChild(chip);
  }
}

async function loadAiMemoryAndHistory() {
  try {
    const [histRes, memRes] = await Promise.all([
      typeof window.deskpulse.getAiHistory === 'function'
        ? window.deskpulse.getAiHistory().catch(() => [])
        : Promise.resolve([]),
      typeof window.deskpulse.getAiMemories === 'function'
        ? window.deskpulse.getAiMemories().catch(() => [])
        : Promise.resolve([])
    ]);
    studioAiHistoryCount = normalizeStudioAiHistory(histRes).length;
    studioAiMemories = normalizeStudioAiMemories(memRes);
    updateAiMemoryStatsPill();
    renderAiMemoriesList();
  } catch {}
}

async function handleAddAiMemory() {
  const inp = document.getElementById('inpNewMemory');
  const btn = document.getElementById('btnAddAiMemory');
  if (!inp || !window.deskpulse.addAiMemory) return;
  const fact = inp.value.trim();
  if (!fact) {
    inp.focus();
    return;
  }
  if (btn) btn.disabled = true;
  try {
    const res = await window.deskpulse.addAiMemory(fact);
    inp.value = '';
    if (res && (Array.isArray(res) || Array.isArray(res.memories) || Array.isArray(res.items))) {
      studioAiMemories = normalizeStudioAiMemories(res);
      updateAiMemoryStatsPill();
      renderAiMemoriesList();
    } else {
      await loadAiMemoryAndHistory();
    }
    showToast('🧠 Erinnerung gespeichert!');
  } catch {
    showToast('Speichern fehlgeschlagen');
  } finally {
    if (btn) btn.disabled = false;
  }
}

document.getElementById('btnAddAiMemory')?.addEventListener('click', handleAddAiMemory);
document.getElementById('inpNewMemory')?.addEventListener('keydown', (e) => {
  if (e.key === 'Enter') {
    e.preventDefault();
    handleAddAiMemory();
  }
});

(() => {
  const btnClear = document.getElementById('btnAiClearHistory');
  if (!btnClear) return;
  const origLabel = btnClear.textContent;
  let armed = false;
  let armTimer = null;
  btnClear.addEventListener('click', async () => {
    if (!window.deskpulse.clearAiHistory) return;
    if (!armed) {
      armed = true;
      btnClear.textContent = 'Sicher? Nochmal klicken!';
      armTimer = setTimeout(() => {
        armed = false;
        btnClear.textContent = origLabel;
      }, 3500);
      return;
    }
    clearTimeout(armTimer);
    armed = false;
    btnClear.disabled = true;
    btnClear.textContent = 'Leert…';
    try {
      await window.deskpulse.clearAiHistory();
      studioAiHistoryCount = 0;
      updateAiMemoryStatsPill();
      showToast('🗑️ Aprils Chat-Verlauf geleert');
    } catch {
      showToast('Leeren fehlgeschlagen');
    } finally {
      btnClear.disabled = false;
      btnClear.textContent = origLabel;
    }
  });
})();

if (typeof window.deskpulse.onAiHistoryUpdated === 'function') {
  window.deskpulse.onAiHistoryUpdated((payload) => {
    studioAiHistoryCount = normalizeStudioAiHistory(payload).length;
    updateAiMemoryStatsPill();
  });
}

if (typeof window.deskpulse.onAiMemoriesUpdated === 'function') {
  window.deskpulse.onAiMemoriesUpdated((payload) => {
    studioAiMemories = normalizeStudioAiMemories(payload);
    updateAiMemoryStatsPill();
    renderAiMemoriesList();
  });
}

// --- Seamless In-App Auto-Updater (Desktop & Android) ---
async function initUpdaterInfo() {
  if (!window.deskpulse.updaterGetVersion) return;
  const v = await window.deskpulse.updaterGetVersion();
  const st = document.getElementById('updaterStatusText');
  const badge = document.getElementById('infoVersionBadge');
  if (badge && v && v.version) {
    badge.textContent = `v${v.version} · Rust`;
  }
  if (st && v) {
    const suffix = v.androidApkVersion
      ? `Android-APK v${v.androidApkVersion} (In-App-Updater aktiv)`
      : `${v.engine || 'In-App-Updater aktiv'}`;
    st.textContent = `Installiert: Desktop v${v.version} · ${suffix}`;
  }
}

async function runUpdateCheck(manual = false) {
  if (!window.deskpulse.updaterCheck) return;
  const st = document.getElementById('updaterStatusText');
  const btnInst = document.getElementById('btnInstallUpdate');
  const btnChk = document.getElementById('btnCheckUpdates');
  if (btnChk) btnChk.disabled = true;
  if (st && manual) st.textContent = 'Prüfe GitHub-Releases auf neue Versionen…';
  try {
    const res = await window.deskpulse.updaterCheck();
    latestUpdateInfo = res;
    if (!res || !res.ok) {
      if (st && manual) st.textContent = `Update-Prüfung fehlgeschlagen: ${res?.error || 'Keine Verbindung'}`;
      return;
    }
    if (res.updateAvailable && res.setupAsset) {
      if (st) st.textContent = `🎉 Neue Version v${res.latestVersion} verfügbar! (Aktuell: v${res.currentVersion}) – 1-Klick-Update ohne Browser`;
      if (btnInst) btnInst.style.display = 'inline-flex';
      showToast(`⬆️ DeskPulse Studio v${res.latestVersion} verfügbar!`);
    } else {
      if (st) st.textContent = `✓ DeskPulse Studio v${res.currentVersion} ist auf dem neuesten Stand (Android-App updatet sich automatisch im WLAN)`;
      if (btnInst) btnInst.style.display = 'none';
      if (manual) showToast(`✓ Bereits aktuell (v${res.currentVersion})`);
    }
  } finally {
    if (btnChk) btnChk.disabled = false;
  }
}

document.getElementById('btnCheckUpdates')?.addEventListener('click', () => runUpdateCheck(true));
document.getElementById('btnInstallUpdate')?.addEventListener('click', async () => {
  if (!latestUpdateInfo || !latestUpdateInfo.setupAsset) return;
  const wrap = document.getElementById('updaterProgressWrap');
  const btnInst = document.getElementById('btnInstallUpdate');
  if (wrap) wrap.style.display = 'block';
  if (btnInst) { btnInst.disabled = true; btnInst.textContent = 'Lädt Update…'; }
  const res = await window.deskpulse.updaterDownloadAndInstall({
    downloadUrl: latestUpdateInfo.setupAsset.downloadUrl,
    fileName: latestUpdateInfo.setupAsset.name
  });
  if (!res || !res.ok) {
    if (btnInst) { btnInst.disabled = false; btnInst.textContent = '⬇️ Jetzt updaten & neu starten'; }
    showToast(res?.error || 'Update fehlgeschlagen');
  } else {
    showToast('Update wird installiert – DeskPulse startet gleich neu!');
  }
});

if (window.deskpulse.onUpdaterProgress) {
  window.deskpulse.onUpdaterProgress((prog) => {
    const wrap = document.getElementById('updaterProgressWrap');
    const pctEl = document.getElementById('updaterProgressPct');
    const fill = document.getElementById('updaterProgressFill');
    if (wrap) wrap.style.display = 'block';
    if (pctEl) pctEl.textContent = `${prog?.percent || 0}%`;
    if (fill) fill.style.width = `${prog?.percent || 0}%`;
  });
}

window.deskpulse.onStateChanged(renderState);
window.deskpulse.onStudioNavigate((tab) => switchTab(tab));
window.deskpulse.onPanelOpen(() => {
  if (document.documentElement.getAttribute('data-anim-open') === 'off' || document.documentElement.getAttribute('data-anim') === 'off') return;
  const appEl = document.querySelector('.studio-app');
  if (!appEl) return;
  appEl.classList.remove('dp-replay-in');
  void appEl.offsetWidth;
  appEl.classList.add('dp-replay-in');
  appEl.addEventListener('animationend', () => appEl.classList.remove('dp-replay-in'), { once: true });
});
window.deskpulse.getState().then((st) => {
  renderState(st);
  initUpdaterInfo();
  loadAiTtsVoices();
  loadAiMemoryAndHistory();
  if (st?.settings?.autoCheckUpdates !== false) {
    setTimeout(() => runUpdateCheck(false), 3500);
  }
});
