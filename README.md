<p align="center">
  <img width="180px" src="crates-tauri/yaak-app-client/icons/icon.png" alt="Enzo">
</p>

<h1 align="center">Enzo</h1>

<p align="center">
  Desktop-Client für REST und gRPC, gebaut mit Tauri, Rust und React.
</p>

Enzo ist ein Fork von [Yaak](https://github.com/mountain-loop/yaak). Der Client spricht HTTP,
GraphQL, Server-Sent Events, WebSockets und gRPC in allen vier Streaming-Modi. Requests laufen
wahlweise auf dem eigenen Rechner oder auf einem Server, der im selben Netzwerk steht wie die
Ziel-APIs.

## Unterschiede zu Yaak

**Server-Ausführung** — `crates-server/enzo-server` nimmt Ausführungsaufträge entgegen und
streamt die Antwort als Ereignisstrom zurück. Ein Schalter im Workspace stellt ein, ob ein
Request lokal oder auf dem Server läuft. Beide Wege benutzen dieselbe Engine (`yaak-http`,
`yaak-grpc`).

**Anmeldung und geteilte Workspaces** — Der Server authentifiziert über OIDC mit Authorization
Code und PKCE, verwaltet Sessions und vergibt Rollen pro Workspace. Der Client öffnet dafür
den Systembrowser.

**Lua-Scripts** — Lua-Skripte pro Workspace, live editierbar. Sie liefern Anmerkungen an
Feldern, etwa Unix-Zeitstempel als lesbares Datum, und eigene Abschnitte unter der Antwort.
Die Engine läuft in einer Sandbox ohne Dateisystem, Prozesse und Netzwerk, mit Limit für
Instruktionen und Speicher.

## Lokal installieren

Enzo wird nicht ausgeliefert, sondern lokal gebaut. Voraussetzungen: Node.js 24 oder neuer,
Rust, Vite+ (`vp`).

```bash
npm install
npm run client:bundle
```

Der erste Lauf kompiliert alles und dauert einige Minuten. Die Installationspakete liegen
unter `target/release/bundle/`: unter macOS `macos/Enzo.app` und `dmg/Enzo_*.dmg`, unter
Windows der NSIS-Installer in `nsis/`, unter Linux `deb/`, `rpm/` oder `appimage/`. Die App
ist unsigniert. Beim ersten Start unter macOS Rechtsklick → Öffnen wählen.

## Entwickeln

```bash
npm install
npm run bootstrap
npm run client:dev
```

`client:dev` kompiliert das Tauri-Backend und öffnet das Fenster gegen den Vite-Server auf
`localhost:1420`. Details zum Setup stehen in `DEVELOPMENT.md`.

| Befehl                                               | Zweck                               |
| ---------------------------------------------------- | ----------------------------------- |
| `cargo test --workspace --features wry`              | Alle Rust-Tests                     |
| `npx tsc --noEmit -p apps/yaak-client/tsconfig.json` | Typecheck des Clients               |
| `npx vp test --run apps/yaak-client`                 | Client-Tests                        |
| `cargo run -p enzo-server`                           | Ausführungsserver auf `:24080`      |
| `cargo run -p enzo-test-oidc`                        | OIDC-Testanbieter auf `:8619`       |
| `npm run icons`                                      | Icon-Assets aus `enzo.svg` erzeugen |

## Aufbau

```
crates/            Kern-Bibliotheken (HTTP, gRPC, Modelle, Templates, TLS, …)
crates-server/     Ausführungsserver, OIDC-Modul, Testanbieter
crates-tauri/      Desktop-Hüllen für Client und Proxy
apps/              Oberflächen für Client und Proxy
packages/          Geteilte Frontend-Pakete
plugins/           Mitgelieferte Plugins (Auth, Import, Template-Funktionen)
```

Interne Crate- und Paketnamen heißen weiterhin `yaak-*`. Das hält Upstream-Merges sauber.
Details stehen in `docs/REBRAND.md`.

## Lizenz

MIT, siehe [LICENSE](LICENSE).
