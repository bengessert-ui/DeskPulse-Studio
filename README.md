<div align="center">

# ⚡ DeskPulse Studio v2.1

**Die moderne All-in-One Desktop-Customization-Suite für Windows 11**  
*Desktop-Kacheln (Fences & Live-Ordner-Portals) · Glas-Taskleiste · Multi-Monitor Live-Wallpaper & WASAPI Audio-Visualizer · Smartphone-Sync + Android-APK · KI-Widgets mit Sprachsteuerung · Per-App-Audiomixer · Multi-Monitor Snap-Zonen · Dynamic Shelf*

[![Release](https://img.shields.io/github/v/release/bengessert-ui/DeskPulse-Studio?style=for-the-badge&color=38bdf8&label=Download)](https://github.com/bengessert-ui/DeskPulse-Studio/releases/latest)
[![Platform](https://img.shields.io/badge/Platform-Windows%2011%20(x64)-0078D6?style=for-the-badge&logo=windows11&logoColor=white)](https://github.com/bengessert-ui/DeskPulse-Studio/releases/latest)
[![Electron](https://img.shields.io/badge/Built%20with-Electron%20%2B%20Win32-6366f1?style=for-the-badge&logo=electron&logoColor=white)](#architektur--tech-stack)
[![Zero Cloud](https://img.shields.io/badge/Privacy-100%25%20Lokal-10b981?style=for-the-badge)](#datenschutz--sicherheit)

</div>

---

## ✨ Live-Vorschau & Animationen

DeskPulse Studio verwandelt deinen Windows-11-Desktop in eine flüssige, hochgradig anpassbare Glas-Oberfläche — mit **100 % einzeln ein- und ausschaltbaren Modulen** und **0 % Hintergrund-Overhead**, wenn ein Modul deaktiviert ist.

| 🎬 Studio Feature-Tour (Alle Module im Überblick) | 🌌 Live-Wallpaper & Echtzeit-WASAPI-Audio-Visualizer |
| :---: | :---: |
| ![DeskPulse Studio Feature-Tour](docs/screenshots/demo-studio-tour.gif) | ![Live-Wallpaper & Echtzeit-Audio-Visualizer](docs/screenshots/demo-live-wallpaper.gif) |

### 🎛️ DeskPulse Studio Dashboard
![DeskPulse Studio Dashboard](docs/screenshots/studio-dashboard.png)

<details open>
<summary><b>📸 Weitere Screenshots aus DeskPulse Studio v2.1 ansehen</b></summary>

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
- **⚙️ Automatische Kachel-Regeln:** Sortiert neu abgelegte Desktop-Dateien automatisch nach Dateiendung, Stichwort oder Spiel-Verknüpfung in deine Kacheln.

### 🖥️ Moderne Glas-Taskleiste, Startmenü & Kontrollfeld
- **Vollständiger Windows-11-Ersatz:** Synchronisiert automatisch deine angehefteten Win32- & Store-Apps, zeigt alle offenen Programme mit **Live-Fenstervorschau beim Hovern**, eigenem **System-Tray-Überlauf (`^`)**, **Win+X Power-Menü** und reserviert per echtem Win32-AppBar sauber den Arbeitsbereich.
- **Vollbild- & Gaming-Schutz:** Blendet die Taskleiste bei Spielen, YouTube/Twitch-Vollbild und exklusiven Vollbild-Apps flackerfrei aus — und holt sie per `Windows`-Taste sofort wieder hervor.
- **🎚️ Per-App-Lautstärkemixer & 1-Klick-Audio-Wechsel:** Steuere Discord, Spotify, Browser und Spiele getrennt direkt im **Kontrollfeld (`Alt+C`)** und wechsle mit einem Klick zwischen Headset, FxSound, Voicemeeter oder Lautsprechern.

### 🌌 Animierte Multi-Monitor Live-Wallpaper & Echtzeit-Audio-Visualizer
- **Gezielte Monitorauswahl:** Wähle jeden angeschlossenen Monitor einzeln per Schalter an oder aus und weise jedem Monitor auf Wunsch ein eigenes Live-Wallpaper zu.
- **Große Online-Live-Wallpaper-Bibliothek & Suche:** Durchsuche **MotionBGs** (tausende animierte 1080p/4K-Videos für Anime, Cyberpunk, Gaming, Autos, Space, Natur, Lo-Fi mit Live-Hover-Vorschau), **Wallhaven** (1 Mio.+ 4K-Wallpaper), kuratierte HD-Loops sowie 10 integrierte **60fps-Shader**.
- **⬆️ Eigener Upload:** Lade eigene `.mp4`, `.webm`, `.gif`, `.jpg`, `.png` oder `.webp` Dateien direkt ins Studio hoch.
- **🎵 Echter WASAPI Echtzeit-Audio-Visualizer:** Liest das echte Windows-System-Audio (Spotify, Opera GX, YouTube, Discord, Games, FxSound, Voicemeeter) mit 30fps live aus — 4 Stile (*Frequenz-Balken, Neon-Welle, Puls-Ring, Spiegel-Spektrum*) ohne Mikrofon-Zwang.
- **Win11 24H2/25H2/26H2 Raised-Desktop-kompatibel:** Pinnt sich pixelgenau hinter `SHELLDLL_DefView` (Desktop-Icons bleiben immer klickbar!) und pausiert bei Vollbild/Spielen automatisch auf **0 % GPU/CPU**.

### 🎨 Dynamische Auto-Themes & 8 Kuratierte Designs
- **8 Premium-Themes:** *Frosted Glass, Midnight Neon, Minimal Clean, Nordic Light, Studio Amber, Cyberpunk Neon, Emerald Carbon, Obsidian OLED* + 10 wählbare Animations-Stile.
- **Wallpaper-Farb-Sync:** Extrahiert automatisch die dominante Akzentfarbe deines Windows- oder Live-Wallpapers.
- **🌗 Tag-/Nacht-Automatik:** Wechselt nach deinen Wunsch-Uhrzeiten automatisch zwischen hellem Tag-Theme und dunklem OLED-Nacht-Theme.

### 📱 Smartphone-Sync im lokalen WLAN + Native Android-App (.apk)
- **Sofort per QR-Code & 1-Klick-APK-Download:** Scanne den QR-Code im Studio oder Widget mit deiner Handy-Kamera — öffnet sofort die Sync-Web-App mit direktem **📲 DeskPulse-Mobile.apk Download-Button** und **⚡ In App öffnen** Auto-Pairing!
- **Funktionen:** Bidirektionale Zwischenablage (Echtzeit-SSE + native Android-Clipboard-Bridge), kabelloser Datei- & Foto-Drop bis 50 MB, PC-Dateien ans Handy senden, Medien-/Lautstärke-Fernbedienung, nativer Akku-Sync & **🔔 Handy anklingeln**!

### 🤖 Smarte KI-Widgets mit Sprachsteuerung & Desktop-Sortier-Assistent
- **🎙️ Deutsche Sprachsteuerung & Vorlesen:** Sprich direkt im KI-Widget per Offline-Windows-Spracherkennung (`de-DE`) mit dem Assistenten (Fragen, Rechnungen, *„Desktop sortieren“*, *„Clean Desktop“*) und lass dir Antworten auf Wunsch vorlesen.
- **100 % Offline-fähig + optionale API:** Funktioniert ohne API-Key komplett lokal und lässt sich optional mit deinem eigenen **Gemini-** oder **OpenAI-API-Key** verbinden.
- **✨ 1-Klick Desktop-Sortierer:** Analysiert unsortierte Desktop-Icons und sortiert sie nach Bestätigung passend in deine Kacheln.
- **Spotlight-Integration (`Alt+Space`):** Tippe `? <Frage>` oder `ai <Frage>` für sofortige Antworten direkt in Spotlight.

### 🪟 Multi-Monitor Snap-Zonen, Dynamic Shelf & Screenshot-Hub
- **🪟 Fenster-Snap-Zonen (`Alt+Z`):** 6 Layout-Presets (*50/50, 3 Spalten, Fokus+Seitenleiste, Gaming & Chat, 4er-Raster, Oben/Unten*), DWM-Rahmen-Kompensation, AppBar-sicher & per `1`–`9` blitzschnell steuerbar.
- **📥 Dynamic Shelf (`Alt+S`):** Schwebende Quick-Drop-Ablage am oberen Bildschirmrand zum kurzen Parken & Herausziehen von Dateien, Bildern und Text-Snippets in jede App.
- **📸 Screenshot- & NVIDIA-Clip-Hub:** Überwacht automatisch Windows-Screenshots und NVIDIA-ShadowPlay-Ordner mit cached Thumbnails, **1-Klick-Bild-Kopie** und direktem Drag-Out in Discord/Browser.

### 🧩 14 Premium Desktop-Widgets
`Uhr & Datum` · `System-Monitor Pro (CPU/GPU/VRAM/Watt/RAM/Net)` · `Medien-Player` · `Notizen & To-Do` · `Wetter` · `Monatskalender (KW)` · `Fokus-Timer & Stoppuhr` · `Laufwerke & Speicher` · `Schnell-Aktionen` · `Zwischenablage-Verlauf` · `Gaming-Ping & Netzwerk` · `KI-Assistent & Sortierer` · `Smartphone-Sync & QR` · `Screenshot- & Clip-Hub`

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

*(Alle Shortcuts sind im Tab **System & Shortcuts** frei anpassbar.)*

---

## 📥 Download & Installation (Immer neueste Version)

> **⬇️ [Direkt zur neuesten Release-Version auf GitHub (`releases/latest`)](https://github.com/bengessert-ui/DeskPulse-Studio/releases/latest)**  
> *(Alle vorherigen Versionen wie `v2.0.0`, `v2.1.0` usw. bleiben dauerhaft unter [**Alle Releases & Tags**](https://github.com/bengessert-ui/DeskPulse-Studio/releases) archiviert.)*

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

**Tech-Stack:** Electron 45 · Node.js (Zero Runtime Dependencies!) · Native Win32/DWM/CoreAudio PowerShell/C# Helpers · HTML5 Canvas / WebGL Shader Engine

```bash
# Repository klonen
git clone https://github.com/bengessert-ui/DeskPulse-Studio.git
cd DeskPulse-Studio

# Abhängigkeiten installieren
npm install

# Im Entwicklungsmodus starten
npm start

# Windows Setup- & Portable-Installer bauen (Ausgabe in dist/)
npm run build:all
```

---

<div align="center">
  <sub>Entwickelt für einen aufgeräumten, schnellen & modernen Windows-11-Desktop · <b>DeskPulse Studio v2.0</b></sub>
</div>
