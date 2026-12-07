# Contributing

## Upstream sync

Enzo is a fork of [Yaak](https://github.com/mountain-loop/yaak). New upstream releases arrive by
merging, not by rebasing:

```bash
git fetch upstream
git switch main
git merge upstream/main
```

Keep the diff against upstream small. Rebranding is deliberately limited to identity, icons and
a handful of visible strings; everything else stays as upstream so merges stay quiet.

**Never rename** these, or every future merge collides:

- crate names `yaak-*` and the `vendor/yaak/` tree
- npm package names `@yaakapp-internal/*`
- directory paths such as `crates/yaak-http`, `apps/yaak-client`, `crates-tauri/yaak-app-client`

**Files that conflict occasionally.** Upstream touches these often and we change a few lines in
each; on a conflict keep our lines and take the surrounding upstream changes:

| File                                         | Our lines                                               |
| -------------------------------------------- | ------------------------------------------------------- |
| `crates-tauri/yaak-app-client/src/lib.rs`    | `EnzoProjects`, early return in `cmd_check_for_updates` |
| `crates-proxy/yaak-proxy-lib/src/lib.rs`     | three user-facing error strings                         |
| `apps/yaak-proxy/components/FlowList.tsx`    | "Saved to Enzo"                                         |
| `apps/yaak-proxy/components/ProxyLayout.tsx` | one comment                                             |
| `apps/yaak-client/vite.config.ts`            | window title                                            |

## Build and test

```bash
npm install
npm run bootstrap
```

```bash
cargo test --workspace --features wry
npx tsc --noEmit -p apps/yaak-client/tsconfig.json
npx vp test --run apps/yaak-client
npx tsc --noEmit -p apps/yaak-proxy/tsconfig.json
npx vp test --run apps/yaak-proxy packages/ui
```

The `wry` feature is required for the client crate: it selects the Tauri runtime, and without it
the crate fails to compile with an explicit message.

## Icons

Vector sources are `crates-tauri/yaak-app-client/icons/enzo.svg` (release) and `enzo-dev.svg`
(development, transparent background). After editing either one:

```bash
cd crates-tauri/yaak-app-client/icons
rsvg-convert -w 1024 -h 1024 enzo.svg -o icon.png
rsvg-convert -w 1024 -h 1024 enzo-dev.svg -o icon-dev.png
cd ../../..
npm run icons
```

## Network calls

Enzo must not contact Yaak's services. Update checks, license validation, notification fetches
and feedback submission are compiled out (no `updater` or `license` feature) or return
immediately. Adding a network call to a Yaak host is a bug.

## Commits

Conventional Commits, one logical change per commit, English.
