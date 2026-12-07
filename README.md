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

## Was dieser Fork ändert

Gegenüber Yaak kommen vier Bausteine dazu:

**Server-Ausführung** — `crates-server/pharago-server` nimmt Ausführungsaufträge entgegen und
liefert Antworten als Ereignisstrom zurück. Im Client schaltet ein Schalter pro Workspace
zwischen lokaler und entfernter Ausführung um; eine Timeline zeigt Status, Header, Nachrichten
und Trailer in der Reihenfolge ihres Eintreffens. Ausgeführt wird über dieselbe Engine wie lokal
(`yaak-http`, `yaak-grpc`), damit sich beide Wege gleich verhalten.

**Benutzer und geteilte Workspaces** — Der Server authentifiziert über OIDC mit Authorization
Code und PKCE, führt Sessions und kennt Rollen für Workspaces. Der Client meldet sich über den
Systembrowser an; das Session-Token ersetzt das manuelle Eintragen eines Tokens.

**Scripts** — Lua-Skripte im Client, pro Workspace gespeichert und live editierbar. Sie liefern
Daten, die der Host in die bestehende Oberfläche rendert: Anmerkungen an Feldern (etwa
Unix-Zeitstempel als lesbares Datum) und eigene Abschnitte unter der Antwort. Die Engine läuft
in einer Sandbox ohne Dateisystem, Prozesse oder Netzwerk, mit Limit für Instruktionen und
Speicher.

**Eigene Identität** — Der Fork heißt Enzo, hat eigene Bundle-IDs, ein eigenes Icon und spricht
keine Yaak-Server an. Details in `docs/REBRAND.md`.

## Entwickeln

Voraussetzungen: Node.js 24 oder neuer, Rust, Vite+ (`vp`).

```bash
npm install
npm run bootstrap
npm run client:dev
```

`client:dev` kompiliert das Tauri-Backend und öffnet das Fenster gegen den Vite-Server auf
`localhost:1420`. Der erste Lauf dauert einige Minuten.

| Befehl                                               | Zweck                                                  |
| ---------------------------------------------------- | ------------------------------------------------------ |
| `cargo test --workspace --features wry`              | Alle Rust-Tests                                        |
| `npx tsc --noEmit -p apps/yaak-client/tsconfig.json` | Typecheck des Clients                                  |
| `npx vp test --run apps/yaak-client`                 | Client-Tests                                           |
| `cargo run -p pharago-server`                        | Ausführungsserver auf `:24080`                         |
| `cargo run -p pharago-test-oidc`                     | Lokaler OIDC-Testanbieter auf `:8619`                  |
| `npm run icons`                                      | Icon-Assets aus `enzo.svg` und `enzo-dev.svg` erzeugen |

## Aufbau

```
crates/            Kern-Bibliotheken (HTTP, gRPC, Modelle, Templates, TLS, …)
crates-server/     Ausführungsserver, OIDC-Modul, Testanbieter
crates-tauri/      Desktop-Hüllen für Client und Proxy
apps/              Oberflächen für Client und Proxy
packages/          Geteilte Frontend-Pakete
vendor/            Yaak-Kern-Crates, unverändert, damit der Baum für sich baut
```

## Upstream

Der Fork folgt Yaak. Neue Versionen kommen per `git merge upstream/main`. Was dabei bewusst
unverändert bleibt, damit Merges sauber bleiben, steht in `docs/REBRAND.md` — dort sind auch die
Dateien genannt, die beim Auflösen von Konflikten unsere Zeilen behalten müssen.

## Lizenz

MIT. Der ursprüngliche Copyright-Hinweis von Yaak bleibt in `LICENSE` erhalten. Herkunft,
Nicht-Verbindung zu Yaak und die abgeschalteten Yaak-Dienste stehen in `NOTICE.md`.
