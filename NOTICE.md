# NOTICE

Enzo is an independent fork of [Yaak](https://github.com/mountain-loop/yaak), licensed under the
MIT License (`Copyright (c) 2024 Yaak`). The full original license text and copyright notice are
in [LICENSE](LICENSE).

Enzo is not affiliated with, sponsored by, or endorsed by Yaak. The Enzo name, the bundle
identifiers `app.enzo.desktop` and `app.enzo.proxy`, and the gecko icon are independent branding.
No Yaak trademark, logo, or prebuilt commercial binary is used.

## Third-party code

`vendor/yaak/` contains the Yaak core crates, unmodified: `yaak-common`, `yaak-core`,
`yaak-database`, `yaak-grpc`, `yaak-http`, `yaak-models`, `yaak-templates` and `yaak-tls`. They
carry the same MIT license as the rest of Yaak.

## Upstream services

Enzo builds without the `updater` and `license` features, and the notification and feedback
paths return immediately. No build of Enzo contacts `update.yaak.app`, `license.yaak.app`,
`notify.yaak.app`, or the feedback endpoint under `api.yaak.app`.
