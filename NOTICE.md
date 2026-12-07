# NOTICE

Enzo is an independent fork of [Yaak](https://github.com/mountain-loop/yaak), originally
licensed under the MIT License (`Copyright (c) 2024 Yaak`). See `LICENSE` for the full
original copyright notice and license terms.

## Attribution and Non-Affiliation

- Upstream repository: https://github.com/mountain-loop/yaak
- Last synced upstream commit: `1e8ecfd1a2f85e1c8a08bf8271bc5633498b50ef`
- Enzo is not affiliated with, sponsored by, or endorsed by Yaak or Mountain Loop.
- The Enzo name, the bundle identifiers (`app.enzo.desktop`, `app.enzo.proxy`), and the gecko
  icon are independent fork branding. No Yaak trademark, logo, or prebuilt commercial binary
  is used.

## Disabled Upstream Services

Enzo builds without the `updater` and `license` features. These code paths are never reached:

- `update.yaak.app`: update checks and update artifacts
- `license.yaak.app` and `api.yaak.app`: commercial license validation
- `notify.yaak.app`: launch and version telemetry (`notifications::maybe_check` returns early)
- `api.yaak.app/api/v1/app-feedback`: feedback submission (`feedback::send_feedback` returns early)

The crates `crates-tauri/yaak-updater` and `crates-tauri/yaak-license` remain in the tree for a
clean upstream diff but are not linked into Enzo builds.

## Remaining Upstream References

Internal crate names (`yaak-*`), npm package names (`@yaakapp-internal/*`), directory paths, and
documentation links still point at upstream. They are not user-facing product branding. Text
about Yaak's paid commercial license remains inside code gated behind the `license` feature,
which Enzo never enables.
