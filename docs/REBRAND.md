# Rebranding-Grenze für Enzo

Enzo ist ein Fork von [yaak](https://github.com/mountain-loop/yaak). Alle Änderungen an Namen,
Identität und Icons bleiben auf eine kleine, klar begrenzte Menge an Dateien beschränkt. So
lassen sich neue Upstream-Releases weiterhin per `git merge upstream/main` ohne dauerhafte
Konflikte übernehmen.

## Geänderte Dateien

- **App-Identität und Bundle:** `tauri.conf.json`, `tauri.development.conf.json`,
  `tauri.release.conf.json`, `tauri.linux.conf.json`
  - Produktname: `Enzo` (Entwicklung: `Enzo Dev`, Linux-Binary-Name: `enzo`)
  - Bundle-ID: `app.enzo.desktop` (Entwicklung: `app.enzo.desktop.dev`)
  - Deep-Link-Schema: `enzo://`
  - Release-Features: nur `wry` (`updater` und `license` sind entfernt, ebenso Yaak-Endpoints,
    Minisign-Schlüssel, Azure-Signing und Yaak-AppStream-Metadaten)
- **Icons:** `enzo.svg` und `enzo-dev.svg` unter `crates-tauri/yaak-app-client/icons/` als
  Vektorquellen für `icon.png`, `icon-dev.png` und die mit `npm run icons` erzeugten
  Plattform-Assets unter `release/` und `dev/`
- **Kein Kontakt zu Yaak-Servern:**
  - `notifications.rs`: `maybe_check` beendet sich sofort, kein Abruf von `notify.yaak.app`
  - `feedback.rs`: `send_feedback` beendet sich sofort, kein Versand an `api.yaak.app`
  - `lib.rs`: `cmd_check_for_updates` gibt ohne das Feature `updater` direkt `false` zurück und
    das Standard-Projektverzeichnis lautet `EnzoProjects`
  - `window_menu.rs`: Menüpunkt `Give Feedback` im macOS-Hilfe-Menü entfernt
  - `crates/yaak-api/src/lib.rs`: User-Agent auf `Enzo` und `EnzoCli` umgestellt
- **Sichtbare App-Titel:** `index.html`, `openSettings.tsx`, `useSettingsView.ts`,
  `useSyncWorkspaceRequestTitle.ts`, `SettingsDropdown.tsx`, `initGlobalListeners.tsx`
- **Lizenz und Hinweise:** `LICENSE` bleibt unverändert (MIT-Copyright von Yaak bleibt
  erhalten). `NOTICE.md` nennt die Herkunft und grenzt Enzo rechtlich von Yaak ab.

## Bewusst unverändert für einfaches Upstream-Mergen

- Interne Crate-Namen (`yaak-*`), npm-Paketnamen (`@yaakapp-internal/*`) und Verzeichnispfade
  (`crates/yaak-http`, `apps/yaak-client`, `crates-tauri/yaak-app-client`) bleiben unverändert.
  Sie sind für Endanwender nicht sichtbar. Ein Umbenennen würde über 1.300 Stellen betreffen
  und jeden Upstream-Merge blockieren.
- Die Crates `crates-tauri/yaak-license` und `crates-tauri/yaak-updater` bleiben im Repository
  liegen, werden im Release-Build aber nicht aktiviert. `yaak-license` wird ohne das Feature
  `license` nicht gelinkt.

## Icons neu erzeugen

```bash
cd crates-tauri/yaak-app-client/icons
rsvg-convert -w 1024 -h 1024 enzo.svg -o icon.png
rsvg-convert -w 1024 -h 1024 enzo-dev.svg -o icon-dev.png
cd ../../..
npm run icons
```

## Datenverzeichnis nach der neuen Bundle-ID

Durch die neue Bundle-ID `app.enzo.desktop.dev` legt die Entwicklungs-App ein eigenes
Datenverzeichnis an (`~/Library/Application Support/app.enzo.desktop.dev`). Bestehende
Workspaces aus `~/Library/Application Support/app.yaak.desktop.dev` bleiben unangetastet und
lassen sich bei Bedarf durch Kopieren von `db.sqlite` und `blobs.sqlite` übernehmen.
