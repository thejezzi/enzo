<p align="center">
  <img width="180px" src="crates-tauri/yaak-app-client/icons/icon.png" alt="Enzo">
</p>

<h1 align="center">Enzo</h1>

<p align="center">
  A desktop API client for REST and gRPC, built with Tauri, Rust and React.
</p>

Enzo sends HTTP, GraphQL, Server-Sent Events, WebSocket and gRPC requests, including all four
gRPC streaming modes. Requests run either on your machine or on a server in the same network as
the APIs you talk to.

## Features

**REST and gRPC** — Every HTTP method and body type, with redirects, proxies, custom CAs and
client certificates. For gRPC: `.proto` files or descriptor sets, server reflection, metadata,
deadlines, TLS and mutual TLS, unary and all three streaming modes with a live message timeline.

**Run requests on a server** — A workspace can target a runner instead of your machine, which is
how you reach internal APIs without a VPN client on every laptop. The runner executes through the
same HTTP and gRPC engines the desktop app uses, so both paths behave the same. Responses stream
back as ordered events: headers, messages, trailers, status.

**Lua scripts** — Per-workspace Lua scripts, written in an editor inside the app. They return
data that the host renders into the normal response view: annotations on individual fields (a
Unix timestamp shown as a date) and extra sections under the response. Scripts run sandboxed,
without file system, process or network access, and with limits on instructions and memory.

**Users and shared workspaces** — The server authenticates over OIDC using Authorization Code
with PKCE, keeps sessions, and assigns roles per workspace. The client signs in through your
system browser.

**Local-first by default** — Workspaces, requests and history live in a local SQLite database.
Directory sync and Git work as usual if you want to share collections through a repository.

## Install

Prebuilt binaries are not published yet. Build from source:

```bash
git clone <this repository> enzo
cd enzo
npm install
make build      # release bundle at target/release/bundle/macos/Enzo.app
make install    # copy it to /Applications
```

`make install INSTALL_DIR=~/Applications` puts it elsewhere. The bundle is ad-hoc signed, so
macOS asks for confirmation the first time it opens.

Requirements: Node.js 24 or newer, Rust, and Vite+ (`vp`).

## Development

```bash
make dev
```

Compiles the Tauri backend and opens the app against the Vite server on `localhost:1420`. The
first run takes several minutes.

| Command                                              | Purpose                                                   |
| ---------------------------------------------------- | --------------------------------------------------------- |
| `make test`                                          | Rust tests, client type check and client tests            |
| `cargo test --workspace --features wry`              | All Rust tests                                            |
| `npx tsc --noEmit -p apps/yaak-client/tsconfig.json` | Client type check                                         |
| `npx vp test --run apps/yaak-client`                 | Client tests                                              |
| `cargo run -p enzo-server`                           | Execution server on `:24080`                              |
| `cargo run -p enzo-test-oidc`                        | Local OIDC provider on `:8619`                            |
| `npm run icons`                                      | Regenerate icon assets from `enzo.svg` and `enzo-dev.svg` |

The server reads its configuration from the environment:

| Variable                                  | Meaning                                         |
| ----------------------------------------- | ----------------------------------------------- |
| `ENZO_AUTH`                               | `0` disables auth entirely; every route is open |
| `ENZO_AUTH_DB`                            | Path to the auth database                       |
| `ENZO_OIDC_ISSUER`, `ENZO_OIDC_CLIENT_ID` | OIDC provider                                   |
| `ENZO_ADMIN_SUB`, `ENZO_ADMIN_EMAIL`      | System administrators                           |

## Layout

```
crates/            Core libraries: HTTP, gRPC, models, templates, TLS, and the Lua engine
crates-server/     Execution server, OIDC module, local test provider
crates-tauri/      Desktop shells for the client and the proxy
apps/              Desktop and proxy front ends
packages/          Shared frontend packages
vendor/            Upstream Yaak core crates, unmodified, so the tree builds on its own
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for the upstream sync workflow.

## License

MIT. See [LICENSE](LICENSE) and [NOTICE.md](NOTICE.md).
