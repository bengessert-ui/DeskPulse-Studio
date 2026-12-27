# DeskPulse Studio – Aktueller Stand & Nächste Schritte

*Stand: 20.12.2026*

## Aktuell fertig & live gebaut (v1.0.0)
- **Projektordner:** `C:\Users\benge\.gemini\antigravity\scratch\deskpulse-studio`
- **Gebaute Installer:**
  - `dist/DeskPulse Studio Setup 1.0.0.exe`
  - `dist/DeskPulse-Studio-Portable.exe`
- **Umgesetzte Features:**
  - 10 Desktop-Kacheln (Fences) im 16-px-Raster, magnetisches Andocken & 🔗-Lösen, individuelles Schloss (🔒/🔓), Ecken-/Kanten-Skalierung, echte Ordner-, Steam-`.url`- & `.exe`-Icons mit Disk-Cache.
  - Dynamisches `+H/+S`-Ausblenden nur für bereits einsortierte Desktop-Icons (nicht einsortierte Icons bleiben auf dem Desktop sichtbar) + absturzsicherer Watchdog (`taskbar-watchdog.ps1`), der Taskleiste und Icons beim Beenden/Absturz wiederherstellt.
  - Moderne Taskleiste mit allen 11 angehefteten Windows-11-Apps (6 `.lnk` + 5 Store/UWP aus `Taskband`), Live-offenen Fenstern, Hover-Mehrfachfenster-Auswahl, Drag-&-Drop-Sortierung, getrennter Ausrichtung für Taskleiste & Startmenü.
  - Flackerfreies Windows-11-Startmenü (Suche über Apps + 34 Windows-Settings, Win+X-Tools, Power-Menü) & Kontrollfeld (Lautstärke, Helligkeit, Medien, Telemetrie, Quick-Actions, Themes, 4 Animations-Stile).
  - Sichere Desktop-Backup-Verwaltung (atomares `index.json`, 2-Klick-Löschschutz, kein Überschreiben alter Backups).

---

## Offener Punkt (direkt als Nächstes umsetzen)
1. **Festes „Original-Windows-Backup“ beim Ausschalten des DeskPulse-Modus:**
   - Im Tab *Desktop-Backups* (und/oder *System*) ein bestimmtes Backup als **„Original-Windows-Zielbackup“** festlegen können (Standard: **`Desktop-Backup 16:09`** / `bk-1797779381423.icons.json`, das alle 105 Icons exakt auf ihre ursprüngliche Vorher-Position zurückschiebt).
   - Beim Klick auf **„Alles ausschalten (Original Windows)“** werden zuerst alle einsortierten Icons sichtbar gemacht (`-H -S`) und dann automatisch exakt die Positionen aus diesem festgelegten Original-Backup wiederhergestellt.
   - Beim Wiedereinschalten des **DeskPulse-Modus** bleibt das aktive Kachel-Layout bzw. die eigene Backup-Wahl des Nutzers unangetastet.

---

## Neue Idee für später (v1.1 / v2.0)
2. **Desktop-Widgets (im einheitlichen DeskPulse-Glas-Design):**
   - Frei platzierbare, sperrbare und im Raster/magnetisch andockbare Widgets direkt auf der Desktop-Ebene – passend zum aktiven DeskPulse-Theme & Animations-Stil.
   - Mögliche Widget-Typen (später gemeinsam festlegen):
     - Uhrzeit / Datum / Weltuhr
     - Wetter
     - Live System-Monitor (CPU, RAM, GPU, Netzwerk, Speicher)
     - Medien-/Spotify-Player
     - Schnelle Notizen / To-Do-Liste
     - Kalender / Countdown
   - Im Studio verwaltbar (Widgets hinzufügen, an/aus, Größe, Design) und beim Master-Schalter / Clean-Desktop sauber mit ein-/ausblendbar.
