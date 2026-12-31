<div align="center">

# ⚡ DeskPulse Studio v3.0 (Native Rust Edition)

**Die ultraleichte All-in-One Desktop-Customization-Suite für Windows 11 & Android — jetzt 100 % nativer Rust + Tauri v2 Kern**  
*0-mm Randlose Multi-Monitor Live-Wallpaper & 16 Shader · Nativer Rust WASAPI Loopback 32-Band FFT Visualizer (12 Stile & 7 Farb-Modi) · Smarte Kacheln mit Auto-Prune & Drag-Out · Zero-Logout Android-App v3.0 & Instant-WLAN-Login · ChatGPT-Style KI-Assistent (Gemini Audio-STT, Neural-Stimme & Hintergrund-Call) · Sub-Millisekunden Telemetrie ohne PowerShell*

[![Release](https://img.shields.io/github/v/release/bengessert-ui/DeskPulse-Studio?style=for-the-badge&color=38bdf8&label=Download)](https://github.com/bengessert-ui/DeskPulse-Studio/releases/latest)
[![Platform](https://img.shields.io/badge/Platform-Windows%2011%20(x64)-0078D6?style=for-the-badge&logo=windows11&logoColor=white)](https://github.com/bengessert-ui/DeskPulse-Studio/releases/latest)
[![Rust](https://img.shields.io/badge/Core-Native%20Rust%20%2B%20Tauri%20v2-f97316?style=for-the-badge&logo=rust&logoColor=white)](#architektur--selbst-bauen)
[![Zero Cloud](https://img.shields.io/badge/Privacy-100%25%20Lokal-10b981?style=for-the-badge)](#datenschutz--sicherheit)

</div>

---

## 🖥️ So sieht dein Desktop mit DeskPulse Studio aus

DeskPulse Studio verwandelt deinen Windows-11-Desktop in eine flüssige, hochgradig anpassbare Glas-Oberfläche — mit **100 % einzeln ein- und ausschaltbaren Modulen** und **0 % Hintergrund-Overhead**, wenn ein Modul deaktiviert ist.

### 🎬 Animierte Desktop-Vorschauen (GIFs)

| 🧹 Kacheln & Widgets ↔ 100 % Clean Desktop (`Alt+D`) | 🌈 Echtzeit Audio-Visualizer & Live-Theme-Wechsel |
| :---: | :---: |
| ![Clean Desktop Toggle GIF](docs/screenshots/demo-desktop-clean-toggle.gif) | ![Live Visualizer & Theme Switch GIF](docs/screenshots/demo-desktop-visualizer-themes.gif) |

| ✨ „Hey April“ Sprachaktivierung & eigenes Tray-Popup (`^`) |
| :---: |
| ![Hey April & DeskPulse Tray Popup GIF](docs/screenshots/demo-desktop-april-tray.gif) |

### 🖼️ Desktop-Beispiele (Themes, Kacheln, Widgets & Popups)

| 🎮 Gaming & Creator Desktop (Obsidian OLED + Visualizer) | ❄️ Nordic Light (Helle Glas-Kacheln, Live-Portal & Widgets) |
| :---: | :---: |
| ![Gaming OLED Desktop](docs/screenshots/desktop-gaming-oled.png) | ![Nordic Light Desktop](docs/screenshots/desktop-minimal-nordic.png) |

| 🔼 Startmenü, Kontrollfeld & eigenes Tray-Popup (`^`) | ✨ „Hey April“ KI, Snap-Zonen & Dynamic Shelf |
| :---: | :---: |
| ![Startmenü, Kontrollfeld & DeskPulse Tray](docs/screenshots/desktop-popups-tray.png) | ![April KI, Snap-Zonen & Dynamic Shelf](docs/screenshots/desktop-april-ai-snap.png) |

---

## ✨ Studio-Vorschau & Live-Benchmark

| 🎬 Studio Feature-Tour (Alle Module im Überblick) | 🌌 Live-Wallpaper Shader-Loop |
| :---: | :---: |
| ![DeskPulse Studio Feature-Tour](docs/screenshots/demo-studio-tour.gif) | ![Live-Wallpaper & Echtzeit-Audio-Visualizer](docs/screenshots/demo-live-wallpaper.gif) |

### 🦀 Live-Benchmark: Electron v2.5 vs. Native Rust v3.0

| Metrik (Live gemessen bei 10 Kacheln + Taskleiste + 3 Live-Wallpapern) | Electron v2.5.0 | Rust + Tauri v2 (**v3.0.0**) | Verbesserung |
| :--- | :---: | :---: | :---: |
| **App-Kern Prozesse** | 33 Electron-Prozesse | **1 Rust-Kern** (+ System-WebView2) | **Kein eigenes Chromium mehr** |
| **App-Kern RAM (Private / Working Set)** | ~2.071 MB / 3.972 MB | **30,2 MB / 80,0 MB** | **-98 % Kern-RAM** |
| **Gesamt-Working-Set (inkl. aller Fenster)** | 3.972,2 MB | **2.519,8 MB** | **-1.452 MB (-37 %)** |
| **Windows Setup-Installer** | 116,6 MB | **4,33 MB** | **-96,3 % (27× kleiner!)** |
| **Portable `.exe`** | ~117 MB | **13,26 MB** | **-88,7 %** |
| **Telemetrie & Audio-Steuerung** | PowerShell-Helfer | **Native Rust (`sysinfo` / COM / WASAPI)** | **< 1 ms · 0 PowerShell** |

### 🎛️ DeskPulse Studio Dashboard
![DeskPulse Studio Dashboard](docs/screenshots/studio-dashboard.png)

<details open>
<summary><b>📸 Weitere Screenshots aus DeskPulse Studio v2.5 ansehen</b></summary>

| Multi-Monitor Live-Wallpaper & MotionBGs Online-Bibliothek | Multi-Monitor Snap-Zonen & Ordner-Portals |
| :---: | :---: |
| ![Live-Wallpaper Studio](docs/screenshots/live-wallpaper.png) | ![Snap & Shelf Studio](docs/screenshots/snap-shelf.png) |

| Lokaler Smartphone-Sync (+ Android-APK) & KI-Assistent | 14 Premium Desktop-Widgets |
| :---: | :---: |
| ![Smartphone-Sync & KI](docs/screenshots/smart-sync.png) | ![Desktop Widgets](docs/screenshots/widgets-overview.png) |

</details>

---

## 🚀 Alle Features im Überblick

### 🗂️ Desktop-Kacheln (Fences 5-Style), Live-Ordner-Portals & Auto-Sort
- **Echte Desktop-Verankerung:** Kacheln bleiben dauerhaft hinter normalen Anwendungsfenstern, überleben `Win+D` und lassen sich magnetisch aneinander andocken (`16 px` Raster), sperren (`🔒`), einrollen oder farblich individuell anpassen.
- **Dynamisches Desktop-Ausblenden:** Einsortierte Icons bleiben sicher an ihrem Originalort und werden bei aktiven Kacheln sauber ausgeblendet — schaltest du DeskPulse oder Clean Desktop um, ist sofort alles wieder da.
- **📂 Live-Ordner-Portals:** Spiegelt echte Windows-Ordner wie **Downloads**, **Screenshots**, **Dokumente** oder eigene Verzeichnisse in Echtzeit (`fs.watch`) als Kachel direkt auf dem Desktop.
- **⚙️ Automatische Kachel-Regeln & 1-Klick-Rückgängig (`↩️ Undo`):** Sortiert neu abgelegte Desktop-Dateien automatisch nach Dateiendung, Stichwort oder Spiel-Verknüpfung in deine Kacheln — und jede KI- oder Regel-Sortierung lässt sich sofort mit einem Klick vollständig rückgängig machen!

### 🖥️ Moderne Glas-Taskleiste, Startmenü, Kontrollfeld & ✨ KI Computer-Assist
- **Vollständiger Windows-11-Ersatz:** Synchronisiert automatisch deine angehefteten Win32- & Store-Apps, zeigt alle offenen Programme mit **Live-Fenstervorschau beim Hovern**, eigenem **System-Tray-Überlauf (`^`)**, **Win+X Power-Menü** und reserviert per echtem Win32-AppBar sauber den Arbeitsbereich.
- **✨ Taskleisten KI Computer-Assist (`Alt+A`) mit Gemini Audio-Spracherkennung, Chat-Memory, Neural-Stimme & Hintergrund-Call:** Gemini hört deine echte Stimme direkt per Mikrofon + automatischer Spracherkennung (VAD — keine kaputte Windows-Diktierfunktion mehr!), merkt sich den Gesprächsverlauf, antwortet mit **Gemini HD** oder kostenlosen **Edge Neural-Stimmen** und hält deinen **Live-Call wie bei ChatGPT auch nach dem Schließen des Fensters aktiv**, bis du selbst auflegst!
- **Vollbild- & Gaming-Schutz:** Blendet die Taskleiste bei Spielen, YouTube/Twitch-Vollbild und exklusiven Vollbild-Apps flackerfrei aus — und holt sie per `Windows`-Taste sofort wieder hervor.
- **🎚️ Per-App-Lautstärkemixer & 1-Klick-Audio-Wechsel:** Steuere Discord, Spotify, Browser und Spiele getrennt direkt im **Kontrollfeld (`Alt+C`)** und wechsle mit einem Klick zwischen Headset, FxSound, Voicemeeter oder Lautsprechern.

### 🌌 Animierte Multi-Monitor Live-Wallpaper & Multi-Device Audio-Visualizer
- **Persistente Monitorauswahl, sichtbare Verlaufsleiste („🕒 Zuletzt genutzt“) & Auto-Diashow:** Alle pro Monitor gesetzten Live-Wallpaper bleiben über Neustarts hinweg dauerhaft gespeichert. Direkt oben im Wallpaper-Bereich zeigt eine visuelle **Verlaufsleiste mit Vorschaubildern, Monitor-Tags & 1-Klick-Anwenden** alle zuletzt genutzten Hintergründe — plus aufgeräumte Unter-Tabs für Bibliothek, Audio-Visualizer & Engine.
- **Riesige Online-Live-Wallpaper-Bibliothek mit Endlos-Pagination:** Durchsuche **MotionBGs** (16 Kategorien inkl. *🔥 Beliebt, Cyberpunk, Anime, Gaming, Autos, Weltraum, Natur, Lo-Fi, Sci-Fi, Fantasy, Abstract, Dark/OLED, Neon, Städte, Minimal, Retro* + **„➕ Mehr laden“** für hunderte/tausende animierte Videos!), **Wallhaven** (1 Mio.+ 4K-Wallpaper), kuratierte HD-Loops sowie **16 integrierte 60fps-Shader** (inkl. *Synthwave Outrun Highway, Fireflies Forest, Spiral Galaxy Vortex, Neon Hexgrid, Hyper Audio Tunnel, Sakura Breeze*).
- **⬆️ Eigener Upload:** Lade eigene `.mp4`, `.webm`, `.gif`, `.jpg`, `.png` oder `.webp` Dateien direkt ins Studio hoch.
- **🎵 WASAPI Loopback 32-Band Echtzeit-FFT Audio-Visualizer (12 Stile & 7 Farb-Modi):** Echte 1024-Sample Radix-2 FFT direkt über WASAPI Loopback mit adaptivem Auto-Gain, automatischem Geräte-Wechsel (YouTube, Opera GX, Chrome, Spotify, Discord, Games, FxSound, Voicemeeter, Headset) & Absturz-Watchdog — inklusive **12 0-Lag Visualizer-Stilen**, **7 Farb-Modi**, Position, Höhe, Empfindlichkeit, Glättung, Balken-Anzahl, Glow & Spiegel-Modus!
- **Win11 24H2/25H2/26H2 Randlos & 0-Lag auf 3+ Monitoren:** Exakte native Win32-Monitor-Ausrichtung (kein originales Windows-Wallpaper an den Seiten!), reparierte **16 Live-Shader**, optimierte 0-Lag-Rendering-Engine ohne `shadowBlur`-Bremse & automatisches GPU-Pausieren im Vollbild.

### 🎨 Dynamische Auto-Themes, 8 Designs & 16 Animations-Stile
- **8 Premium-Themes & 16 Animations-Stile:** *Frosted Glass, Midnight Neon, Minimal Clean, Nordic Light, Studio Amber, Cyberpunk Neon, Emerald Carbon, Obsidian OLED* + **16 anpassbare Animations-Stile** (*Fluid, Spring Glide, Elastic Bounce, Liquid Morph, Glass Bloom, Gravity Drop, 3D Perspective Flip, Vortex Scale, Silk Reveal, Hologram Glitch, Aurora Shimmer, Zoom-Pop, Slide Glide, Cyber Pulse, Minimal, Aus*) + gestaffelte Element-Animationen (*Stagger*) & Hover-Physik.
- **Wallpaper-Farb-Sync:** Extrahiert automatisch die dominante Akzentfarbe deines Windows- oder Live-Wallpapers.
- **🌗 Tag-/Nacht-Automatik:** Wechselt nach deinen Wunsch-Uhrzeiten automatisch zwischen hellem Tag-Theme und dunklem OLED-Nacht-Theme.

### 📱 Android PC Command Deck (`DeskPulse-Mobile.apk` v2.4) — Monect & AnyDesk Level
- **WLAN Auto-Erkennung & 1-Klick-Firewall:** Die Android-App erkennt DeskPulse-PCs im WLAN automatisch per UDP-Scan (`Port 47822`), merkt sich verbundene PCs als 1-Tap-Karten und koppelt sich per 6-stelligem Code oder QR-Code (inkl. `🛡️ Firewall freigeben` direkt im Studio).
- **🖥️ Multi-Monitor Live-Remote-Desktop (AnyDesk-Style):** Flüssiger Live-MJPEG-Stream mit **Monitor-Wechsler**, echtem **Querformat-Vollbild**, **Pinch-to-Zoom & Pan**, Tippen = Linksklick, Doppeltippen = Doppelklick, Lange drücken = Rechtsklick, 1-Finger-Drag, 2-Finger-Scroll und schwebender Schnell-Tastatur!
- **🎮 Monect-Style Makro-Remote:** 5 umschaltbare Remote-Layouts direkt im Handy (*🎬 Medien/YouTube*, *📊 Präsentation mit Timer & Lautstärketasten*, *🌐 Browser + URL-Opener*, *🔢 Numpad & Pfeile*, *🖥️ Virtuelle Desktops & Fenster-Snap*).
- **📁 Remote PC Datei-Explorer:** Durchsuche Laufwerke (`C:`, `D:`), Desktop, Downloads, Dokumente, Bilder & Videos direkt vom Handy, lade jede Datei per 1-Tap aufs Smartphone oder öffne sie direkt am PC!
- **⚙️ Remote PC Task-Manager:** Live-Prozessliste mit CPU- & RAM-Anzeige, Suchfilter, Fenster-Fokus und 2-Tap-Beenden für eingefrorene Programme.
- **Plus:** Live PC-Telemetrie, Per-App-Audiomixer & Ausgabegeräte-Wechsler, Stream-Deck, Theme- & Live-Wallpaper-Wechsler, Bidirektionale Zwischenablage, Share-Sheet-Drop, Mobiler KI-Assistent mit 👁️ PC-Screen-Vision & **In-App APK Auto-Updater**!

### 🔄 Nahtloser In-App Auto-Updater (Desktop & Android)
- **Desktop-App:** Prüft automatisch GitHub-Releases und installiert neue Versionen per **1-Klick direkt in DeskPulse Studio** (mit Live-Fortschrittsbalken, automatischem Neustart & vollständigem Erhalt aller Kacheln, Pins und Backups — ohne Browser-Download).
- **Android-App:** Command-Deck-UI aktualisiert sich automatisch live vom PC — und native APK-Updates lassen sich direkt per 1-Tap in der Android-App herunterladen & installieren!

### 🤖 Smarte KI-Widgets mit Neural-Stimme, 📞 Live-Call, 👁️ Bildschirm-Vision & Sortier-Undo
- **🎙️ Studio-klare Neural-Stimme (KEINE Roboterstimme!):** Wähle im Studio oder direkt im KI-Assistenten zwischen **Gemini HD-Stimmen** (*Aoede, Zephyr, Puck, Kore, Fenrir, Charon*) und kostenlosen **Edge Neural-Stimmen** (*Seraphina, Florian, Katja, Conrad, Amala, Killian*) inklusive Sprechtempo & Live-Stimmtest.
- **📞 Freihändiger Live-Call-Modus & 👁️ Bildschirm-Erkennung:** Sprich im **Live-Call-Modus** wie in einem Telefonat mit der KI (`Alt+A`), lass sie deinen Bildschirm live erkennen und PC-Aktionen direkt ausführen.
- **100 % Offline + Gemini/OpenAI/OpenRouter mit Live-Key-Tester:** Funktioniert ohne Key komplett lokal — wählst du **Google Gemini API**, **OpenAI** oder **OpenRouter**, findest du direkt darunter den 1-Klick-Link zur API-Key-Seite sowie den **„✓ Key testen“**-Button für sofortige Verbindungsprüfung.
- **✨ 1-Klick Desktop-Sortierer mit `↩️ Rückgängig`:** Analysiert unsortierte Desktop-Icons, sortiert sie passend in Kacheln und lässt sich jederzeit per 1-Klick komplett rückgängig machen.
- **Spotlight-Integration (`Alt+Space`):** Tippe `? <Frage>` oder `ai <Frage>` für sofortige Antworten direkt in Spotlight.

### 🪟 Multi-Monitor Snap-Zonen, Dynamic Shelf & Screenshot-Hub
- **🪟 Fenster-Snap-Zonen (`Alt+Z`):** 6 Layout-Presets (*50/50, 3 Spalten, Fokus+Seitenleiste, Gaming & Chat, 4er-Raster, Oben/Unten*), DWM-Rahmen-Kompensation, AppBar-sicher & per `1`–`9` blitzschnell steuerbar.
- **📥 Dynamic Shelf (`Alt+S`):** Schwebende Quick-Drop-Ablage am oberen Bildschirmrand zum kurzen Parken & Herausziehen von Dateien, Bildern und Text-Snippets in jede App.
- **📸 Screenshot- & NVIDIA-Clip-Hub:** Überwacht automatisch Windows-Screenshots und NVIDIA-ShadowPlay-Ordner mit cached Thumbnails, **1-Klick-Bild-Kopie** und direktem Drag-Out in Discord/Browser.

### 🧩 14 Premium Desktop-Widgets
`Uhr & Datum` · `System-Monitor Pro (CPU/GPU/VRAM/Watt/RAM/Net)` · `Medien-Player` · `Notizen & To-Do` · `Wetter` · `Monatskalender (KW)` · `Fokus-Timer & Stoppuhr` · `Laufwerke & Speicher` · `Schnell-Aktionen` · `Zwischenablage-Verlauf` · `Gaming-Ping & Netzwerk` · `KI-Assistent & Sortierer` · `Smartphone-Sync & QR` · `Screenshot- & Clip-Hub`

---

## ⚡ Pulse Suite — StreamPulse Studio Integration

DeskPulse Studio v3.5 verbindet sich **automatisch & bedingt** mit [**StreamPulse Studio**](https://github.com/bengessert-ui/streampulse-studio), sobald es installiert ist oder lokal läuft — **0 Overhead**, wenn du StreamPulse Studio nicht nutzt!

### 📊 Ecosystem Feature Matrix

| Funktion | DeskPulse Studio allein | StreamPulse Studio allein | ⚡ Pulse Suite Kombo (beide) |
| :--- | :---: | :---: | :---: |
| **Windows-11 Glas-Desktop, Fences, Live-Wallpaper & WASAPI Visualizer** | ✅ | — | ✅ |
| **Twitch-Chat, Alerts, Soundboard, OBS-Steuerung & Overlay** | — | ✅ | ✅ |
| **🎙️ StreamPulse Live-Deck Desktop-Widget** | Cross-Promo Card | — | ✅ Live-Hype, Twitch/OBS-Status, Top-4 Soundboard, TTS-Stopp & Overlay |
| **🤖 April KI (Desktop & Voice)** | PC-Steuerung, Apps, Timer & Suche | — | ✅ Kennt Twitch/OBS/Hype/Sounds & steuert StreamPulse per Sprache |
| **🔄 Live-Automationen & Event-Bridge** | — | — | ✅ Echtzeit-Events (`pulse-suite:event`) & floating Banner-Toasts (ohne Call-Unterbrechung) |
| **📣 1-Klick Chat-Promo** | — | — | ✅ Postet DeskPulse-Promo direkt über StreamPulse in deinen Twitch-Chat |
| **📱 Android Handy-App (`DeskPulse-Mobile.apk`)** | PC-Remote, Audio-Mixer & Telemetrie | — | ✅ Zusätzlich Soundboard, OBS-Szenen, TTS-Stopp & Overlay vom Sofa |

- **🤖 April KI (Sprach- & Chat-Steuerung):** Sobald StreamPulse aktiv ist, kennt April den Live-Status (Twitch-Kanal, OBS-Szene, Stream/REC-Zustand, Overlay, Hype-Score, Health-Score `5/6`, Top-Sounds) und steuert per natürlicher Sprache u. a. `streampulse_launch` / `streampulse_focus`, `streampulse_say`, `streampulse_tts_stop`, `streampulse_sound`, `streampulse_sound_stop`, `streampulse_obs_scene`, `streampulse_obs_stream`, `streampulse_obs_record`, `streampulse_obs_vcam`, `streampulse_chat_send`, `streampulse_chat_summarize`, `streampulse_overlay_toggle`, `streampulse_vcam_start` / `streampulse_vcam_stop` und `streampulse_popup_test`.
- **🎙️ Natives StreamPulse Live-Deck Widget:** Neues Desktop-Widget (`type: "streampulse"`) mit automatischer 5-Sekunden-Aktualisierung, Twitch-Live-Pill (`#channel`), Hype-Fortschrittsbalken, 1-Klick **Öffnen**, **🔇 TTS Stopp**, **🖥️ Overlay** und den Top-4 Soundboard-Pads — im gestoppten Zustand als **1-Klick-Starter**, ohne Installation als dezente **Pulse-Suite-Karte**.
- **⚡ Echtzeit Event-Receiver (`on_pulse_suite_event`):** Eingehende StreamPulse-Events werden als Tauri-Event `"pulse-suite:event"` an das Studio weitergereicht und zeigen — nur außerhalb aktiver Sprach-Anrufe — einen nicht-invasiven floating Banner-Toast im April-Pill-Stil (ohne TTS-Unterbrechung).
- **🖥️ Taskleiste, Kontrollfeld & Studio:** Live-Status-Kachel, Schnellzugriff auf StreamPulse Studio, OBS- & Soundboard-Steuerung sowie 1-Klick-Start/Fokus — nahtlos integriert in das gewohnte Glas-Design.
- **🔌 Bidirektionale lokale Bridges (100 % lokal auf `127.0.0.1`):**
  - DeskPulse → StreamPulse: `/api/pulse-suite/*` (Ports `3333`–`3336`, inkl. `focus`, `say`, `overlay-toggle`, `chat-promo`, OBS, Soundboard, Chat & Virtual-Cam)
  - Automationen: `GET` / `POST` `/api/deskpulse/automations` (über Bridge `streamPulseGetAutomations()`, `streamPulseSetAutomations(cfg)` & `streamPulseChatPromo(text)`)
  - StreamPulse → DeskPulse: `/api/deskpulse/*` (über den lokalen DeskPulse-Server für Themes, Audio, Aktionen, Events & Studio-Synchronisation)

---

## ⌨️ Standard-Tastenkürzel

| Shortcut | Funktion |
| :--- | :--- |
| `Alt + N` | Neue Desktop-Kachel an der Mausposition erstellen |
| `Alt + D` | **Clean Desktop** (alle Kacheln, Widgets & Icons sofort aus-/einblenden) |
| `Alt + C` | **Kontrollfeld** öffnen (Medien, Audio-Geräte, Per-App-Mixer, Telemetrie, Power) |
| `Alt + Space` | **Spotlight-Schnellsuche** (Apps, Windows-Tools, Rechner, `?` KI-Fragen) |
| `Alt + Z` | **Multi-Monitor Snap-Zonen** für das aktive Fenster öffnen |
| `Alt + S` | **Dynamic Shelf** (Quick-Drop-Ablage) öffnen |
| `Alt + A` | **✨ KI Computer-Assistent** direkt an der Taskleiste öffnen |

*(Alle Shortcuts sind im Tab **System & Shortcuts** frei anpassbar.)*

---

## 📥 Download & Installation (Immer neueste Version)

> **⬇️ [Direkt zur neuesten Release-Version auf GitHub (`releases/latest`)](https://github.com/bengessert-ui/DeskPulse-Studio/releases/latest)**  
> *(Alle vorherigen Versionen wie `v2.0.0`, `v2.1.0`, `v2.2.0`, `v2.3.0`, `v2.4.0`, `v2.5.0` bleiben dauerhaft unter [**Alle Releases & Tags**](https://github.com/bengessert-ui/DeskPulse-Studio/releases) archiviert.)*

- **Empfohlen (Windows Setup-Installer):** [**Neuestes Setup herunterladen**](https://github.com/bengessert-ui/DeskPulse-Studio/releases/latest) — installiert DeskPulse Studio mit Startmenü- & Desktop-Verknüpfung (kein Admin-Zwang).
- **Portable Version (ohne Installation):** [**`DeskPulse-Studio-Portable.exe` (Direkt-Download)**](https://github.com/bengessert-ui/DeskPulse-Studio/releases/latest/download/DeskPulse-Studio-Portable.exe)
- **Android Companion App (Smartphone-Sync):** [**`DeskPulse-Mobile.apk` (Direkt-Download)**](https://github.com/bengessert-ui/DeskPulse-Studio/releases/latest/download/DeskPulse-Mobile.apk) — auch direkt per QR-Code lokal im WLAN herunterladbar!

---

## 🛡️ Datenschutz & Sicherheit

- **Original-Windows-Schalter & Backups:** Speichert beim Erststart automatisch ein komplettes Abbild deiner Desktop-Icon-Positionen (`SysListView32`). Mit einem Klick im Studio wechselst du jederzeit verlustfrei zwischen DeskPulse und Original-Windows.
- **Taskleisten-Watchdog:** Ein unabhängiger Hintergrund-Watchdog stellt sicher, dass deine originale Windows-Taskleiste beim Beenden (`Kill`-Button) oder unerwarteten Absturz sofort wiederhergestellt wird.
- **100 % Lokal:** Keine Telemetrie, kein Account-Zwang, Smartphone-Sync läuft ausschließlich in deinem lokalen WLAN mit 6-stelligem Kopplungscode.

---

## 🛠️ Architektur & Selbst bauen

**Tech-Stack:** Native Rust 2021 · Tauri v2 (WebView2) · `windows 0.58` (Win32 / DWM / CoreAudio / WASAPI / GDI) · `rustfft` 32-Band Echtzeit-FFT · `axum 0.8` LAN Remote-Server · `sysinfo` Sub-ms Telemetrie · Android Companion APK v3.0

```bash
# Repository klonen
git clone https://github.com/bengessert-ui/DeskPulse-Studio.git
cd DeskPulse-Studio

# Abhängigkeiten installieren (Rust + Node.js vorausgesetzt)
npm install

# Im Entwicklungsmodus starten (Tauri v2 + Rust)
npm start

# Windows Setup-Installer & Release-Binary bauen
npm run build
```

---

<div align="center">
  <sub>Entwickelt für einen aufgeräumten, blitzschnellen & modernen Windows-11-Desktop · <b>DeskPulse Studio v3.0 (Rust)</b></sub>
</div>
