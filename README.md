# RustWatch Desktop

Source-available, cross-platform desktop companion for [RustWatch](https://rustwatch.net) (Windows, macOS, and Linux X11/Wayland).

## Features
- **Zero-config PKCE sign-in:** Opens `rustwatch.net` in your browser, approves a scoped read-only desktop credential (`rwd_`), and stores it in your OS keychain (`keyring`). No secrets are bundled in this repository and no credentials ever enter WebView JavaScript.
- **Individual per-tracker notifications:** Pick your active wipe and toggle Online, Offline, Rename alerts, and overlay visibility per tracker without altering shared guild settings. Defaults to Online, Offline, and Renames ON.
- **Raid alarms even when Rust is closed:** Plays a dedicated siren directly through your OS audio device (independently of desktop Do Not Disturb), sends `Urgency::Critical` D-Bus notifications on Linux (X11 & Wayland across KDE, GNOME, and COSMIC), and provides a local **Silence on this device** button.
- **External click-through overlay:** Frameless, transparent, resizable, always-on-top external HUD showing watched players online, server population, and an optional live player join/leave feed with configurable slots and opacity (no game injection or hooks; targets borderless-windowed mode).

## Building from Source
Requires Node.js 20+, Rust (stable), and the [Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your OS.

```bash
npm install
npm run tauri build
```

For development against a local RustWatch stack:
```bash
RUSTWATCH_BASE_URL=http://localhost:5173 npm run tauri dev
```

## Signed Auto-Updater (GitHub Releases)
Release builds automatically enable silent background updates (checks `latest.json` on startup and every 4 hours, downloads signed updates, and performs a focus-free tray relaunch once idle) when these GitHub Actions secrets are set:

1. Generate a Minisign keypair once on your machine:
   ```bash
   npx tauri signer generate -w ~/.tauri/rustwatch-desktop.key
   ```
2. Add these repository secrets in GitHub:
   - `TAURI_SIGNING_PRIVATE_KEY`: full contents of `~/.tauri/rustwatch-desktop.key`
   - `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`: password you chose (if any)
   - `TAURI_SIGNING_PUBLIC_KEY`: full contents of `~/.tauri/rustwatch-desktop.key.pub`

## License
Copyright (c) 2026 RustWatch. Licensed under the [PolyForm Strict License 1.0.0](./LICENSE) (source-available, noncommercial, no changes or redistribution). This source code is published so users can inspect it and build unmodified copies for personal use with RustWatch.
