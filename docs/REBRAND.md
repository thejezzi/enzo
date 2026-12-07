# Rebranding-Grenze für Enzo

Enzo ist ein Fork von [yaak](https://github.com/mountain-loop/yaak). Alle Änderungen an Namen,
Identität und Icons bleiben auf eine klar begrenzte Menge an Dateien beschränkt. So lassen sich
neue Upstream-Releases weiterhin per `git merge upstream/main` übernehmen, ohne dauerhafte
Konflikte zu erzeugen.

## Client (`crates-tauri/yaak-app-client`)

- `tauri.conf.json`: `productName` Enzo, `identifier` `app.enzo.desktop`, Deep-Link-Schema
  `enzo://`
- `tauri.development.conf.json`: `productName` Enzo Dev, `identifier` `app.enzo.desktop.dev`
- `tauri.linux.conf.json`: Binary-Name `enzo`
- `tauri.release.conf.json`: nur das Feature `wry`. Entfernt sind `updater`, `license`, der
  Minisign-Schlüssel, der Update-Endpoint, der Azure-Signing-Befehl und die
  Yaak-AppStream-Metadaten. `createUpdaterArtifacts` ist `false`
- `src/lib.rs`: Standard-Projektverzeichnis `EnzoProjects`, `cmd_check_for_updates` gibt ohne
  das Feature `updater` sofort `false` zurück
- `src/notifications.rs`: `maybe_check` beendet sich sofort (kein `notify.yaak.app`)
- `src/feedback.rs`: `send_feedback` beendet sich sofort (kein `api.yaak.app`)
- `src/window_menu.rs`: menüpunkt „Give Feedback" im macOS-Hilfemenü entfernt

## Proxy (`crates-tauri/yaak-app-proxy`, `crates-proxy/yaak-proxy-lib`, `apps/yaak-proxy`)

- `tauri.conf.json`: `productName` Enzo Proxy, `identifier` `app.enzo.proxy`
- `tauri.development.conf.json`: `productName` Enzo Proxy Dev, `identifier` `app.enzo.proxy.dev`
- `tauri.release.conf.json`: keine Features, kein Updater, kein Minisign-Schlüssel
- `tauri.bundle.conf.json` und `macos/app.enzo.proxy.helper.plist`: LaunchDaemon-Plist auf
  `app.enzo.proxy.helper` umbenannt, Log-Pfad `/Library/Logs/app.enzo.proxy.helper.log`
- `yaak-proxy-lib/src/ca.rs`: Zertifikatsname im Schlüsselbund `Enzo Proxy CA`
- `yaak-proxy-lib/src/har.rs`: HAR-Export nennt als Ersteller `Enzo Proxy` (Golden-Fixture
  mitgezogen)
- `apps/yaak-proxy`: sichtbare Texte auf Enzo umgestellt („Save to Enzo", „Enzo Request ID",
  „Enzo Required", …)

## Icons

`crates-tauri/yaak-app-client/icons/enzo.svg` und `enzo-dev.svg` sind die Vektorquellen für
`icon.png` und `icon-dev.png`. Alle Plattform-Assets unter `release/` und `dev/` werden daraus
mit `npm run icons` erzeugt. Das Motiv ist ein grinsender Gecko in weißer Silhouette auf einem
Verlaufs-Tile, das die Yaak-Geometrie übernimmt (Rundung 186, Inset 97 auf 1024, Emblemkreis
r=320, Ringstärke 44).

## Sichtbare App-Texte

`apps/yaak-client/index.html`, `commands/openSettings.tsx`, `hooks/useSettingsView.ts`,
`hooks/useSyncWorkspaceRequestTitle.ts`, `components/SettingsDropdown.tsx`,
`lib/initGlobalListeners.tsx`, `components/Onboarding.tsx`,
`components/Settings/SettingsAgents.tsx`, `components/Settings/SettingsPlugins.tsx`,
`components/Settings/SettingsProxy.tsx`, `components/git/GitDropdown.tsx`,
`components/CloneGitRepositoryDialog.tsx`, `lib/confirmWebProxy.tsx`, `vite.config.ts`,
`web/og.html`, `packages/ui/.../settings/SettingsGeneral.tsx`,
`packages/ui/.../viewers/WebPageViewer.tsx`.

Im Hauptmenü sind „Create Run Button", „Purchase License", „Feedback" und „Changelog"
ausgeblendet, weil sie Yaak-Dienste öffnen würden.

`crates/yaak-api/src/lib.rs`: User-Agent `Enzo` beziehungsweise `EnzoCli`.

## Bewusst unverändert, damit Upstream-Merges sauber bleiben

- Interne Crate-Namen (`yaak-*`), npm-Pakete (`@yaakapp-internal/*`) und Verzeichnispfade
  (`crates/yaak-http`, `apps/yaak-client`, `crates-tauri/yaak-app-client`). Sie sind für
  Endanwender nicht sichtbar, ein Umbenennen beträfe über 1.300 Stellen.
- Die Pakete `crates-tauri/yaak-license` und `crates-tauri/yaak-updater` bleiben im Baum, werden
  aber nicht gelinkt.
- Texte zum kommerziellen Yaak-Lizenzmodell (`CommercialUseBanner`, `LicenseSettings`) stehen
  hinter `appInfo.featureLicense`, das in Enzo-Builds immer `false` ist. Sie können nicht
  erscheinen.
- `ImportSourceList` nennt weiterhin „Yaak exports", weil damit der Import von Dateien aus der
  echten Yaak-App gemeint ist.

## Konflikt-Hotspots bei künftigen Upstream-Merges

Diese Dateien ändert Upstream häufig und wir ändern je nur wenige Zeilen. Bei einem Konflikt in
diesen Dateien immer unsere Zeilen behalten und die umgebenden Upstream-Änderungen übernehmen:

| Datei                                        | Upstream-Änderungen (letzte 300 Commits) | Unsere Zeilen                                                                               |
| -------------------------------------------- | ---------------------------------------- | ------------------------------------------------------------------------------------------- |
| `crates-tauri/yaak-app-client/src/lib.rs`    | 37                                       | `EnzoProjects`, Frühabbruch in `cmd_check_for_updates`                                      |
| `crates-proxy/yaak-proxy-lib/src/lib.rs`     | 31                                       | drei sichtbare Fehlertexte (`ANOTHER_APP_OWNS`, `STOPPED_MID_STREAM`, `STOPPED_MID_TUNNEL`) |
| `apps/yaak-proxy/components/FlowList.tsx`    | 22                                       | „Saved to Enzo"                                                                             |
| `apps/yaak-proxy/components/ProxyLayout.tsx` | 20                                       | Kommentar                                                                                   |
| `apps/yaak-client/vite.config.ts`            | 11                                       | Fenstertitel                                                                                |

Alle übrigen Änderungen liegen in Dateien, die Upstream selten oder nie anfasst
(`tauri*.conf.json`, `index.html`, `NOTICE.md`), oder in Dateien, die ohnehin nur uns gehören.

## Icons neu erzeugen

```bash
cd crates-tauri/yaak-app-client/icons
rsvg-convert -w 1024 -h 1024 enzo.svg -o icon.png
rsvg-convert -w 1024 -h 1024 enzo-dev.svg -o icon-dev.png
cd ../../..
npm run icons
```

## Datenverzeichnis nach der neuen Bundle-ID

Die neue Bundle-ID `app.enzo.desktop.dev` legt ein eigenes Datenverzeichnis an
(`~/Library/Application Support/app.enzo.desktop.dev`). Bestehende Workspaces unter
`~/Library/Application Support/app.yaak.desktop.dev` bleiben unberührt und lassen sich durch
Kopieren von `db.sqlite` und `blobs.sqlite` übernehmen.
