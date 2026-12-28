# RustWatch Desktop

Open-source, cross-platform desktop companion for [RustWatch](https://rustwatch.net) (Windows, macOS, and Linux X11/Wayland).

## Download

Download the latest prebuilt installer from [**GitHub Releases**](https://github.com/rustwatch-net/rustwatch-desktop/releases/latest):

- **Windows:** `-setup.exe` (NSIS installer) or `.msi`
- **macOS (Apple Silicon & Intel):** universal `.dmg`
- **Linux:** `.AppImage`, `.deb`, or `.rpm` *(requires a modern distribution with WebKitGTK 2.52+, such as Ubuntu 24.04+, Pop!_OS 24.04+, Debian 13+, Fedora 40+, or Arch)*

> **First-run OS warnings (unsigned builds):** Releases are currently unsigned for Windows SmartScreen and macOS Gatekeeper. On Windows, click **More info → Run anyway**. On macOS, if Gatekeeper reports the app is from an unidentified developer or damaged, drag it to `/Applications` and run `xattr -cr "/Applications/RustWatch Desktop.app"`.

Official GitHub Release builds include **signed automatic updates** out of the box (no setup required) — the app checks for new releases automatically and prompts you to restart when an update is ready.

## Features

- **Zero-config PKCE sign-in:** Opens `rustwatch.net` in your browser to approve a scoped, revocable read-only desktop credential stored in your OS keychain (`keyring`). No credentials ever enter WebView JavaScript.
- **Per-tracker floating HUD notifications:** Pick your active wipe and toggle Online, Offline, and Rename alerts per tracker without changing shared guild settings. Choose screen corner, Standard or Condensed layout, scale, independent Background & Text opacity, display duration, click-through mode, optional subtle alert chime, and quick Snooze / Pause controls.
- **Raid alarm siren (even when Rust is closed):** Plays an Air Raid Horn (or your own custom `.wav`, `.mp3`, `.ogg`, or `.flac` file, with optional repeat-until-silenced) directly through your audio device independently of Do Not Disturb, with a local **Silence on This Device** button.
- **Optional click-through HUD overlay:** Frameless, transparent, always-on-top external HUD (Wayland `wlr-layer-shell` on Linux, native click-through on Windows/macOS) showing tracked players online, server population, BM+ count, and an optional live join/leave feed with independent Background & Text opacity.
- **Streamer Mode & conveniences:** Granular privacy toggles (hide overlay, suppress popups, mask player/tracker/alarm names, mask wipe/server info), one-click `Copy Connect`, opt-in Launch at System Startup, and full system tray controls.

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

## Bug Reports & Feedback

Bug reports and feature requests are welcome in [GitHub Issues](https://github.com/rustwatch-net/rustwatch-desktop/issues).

## License

Copyright (c) 2026 RustWatch. Licensed under the [GNU Affero General Public License v3.0 (AGPL-3.0-only)](./LICENSE).
