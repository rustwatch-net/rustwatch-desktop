# RustWatch Desktop

Open-source, cross-platform desktop companion for [RustWatch](https://rustwatch.net) (Windows, macOS, and Linux X11/Wayland).

## Download
Download the latest prebuilt installer from [**GitHub Releases**](https://github.com/rustwatch-net/rustwatch-desktop/releases/latest):

- **Windows:** `.msi` or `-setup.exe`
- **macOS (Apple Silicon & Intel):** universal `.dmg`
- **Linux:** `.AppImage`, `.deb`, or `.rpm`

> **First-run OS warnings (unsigned builds):** Early releases are not yet notarized with Apple or Authenticode-signed for Windows. On Windows SmartScreen, click **More info → Run anyway**. On macOS, if Gatekeeper reports the app is damaged or from an unidentified developer, drag it to `/Applications` and run `xattr -cr "/Applications/RustWatch Desktop.app"`.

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

1. Generate a Minisign keypair once on your machine (back up the private key and password safely):
   ```bash
   npx tauri signer generate -w ~/.tauri/rustwatch-desktop.key
   ```
2. Add these repository secrets in GitHub:
   - `TAURI_SIGNING_PRIVATE_KEY`: full contents of `~/.tauri/rustwatch-desktop.key`
   - `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`: password you chose (if any)
   - `TAURI_SIGNING_PUBLIC_KEY`: full contents of `~/.tauri/rustwatch-desktop.key.pub`

## Releasing
1. Bump the version consistently in `package.json`, `src-tauri/tauri.conf.json`, and `src-tauri/Cargo.toml` (and merge to `main`).
2. Tag `main` with `vX.Y.Z` (e.g., `git tag v0.1.0 && git push origin v0.1.0`).
3. GitHub Actions validates the version match, builds all platforms, and creates a Draft Release with `latest.json`. Inspect the assets and publish the release.

## Mirror & Bug Reports
This GitHub repository is a read-only mirror of `main` used for public source inspection and prebuilt releases. Bug reports and feedback are welcome in [GitHub Issues](https://github.com/rustwatch-net/rustwatch-desktop/issues); pull requests are not accepted on this mirror.

## Code Signing
See [CODE_SIGNING_POLICY.md](./CODE_SIGNING_POLICY.md). Free code signing provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/) (pending enrollment for official Windows release builds).

## License
Copyright (c) 2026 RustWatch. Licensed under the [GNU Affero General Public License v3.0 (AGPL-3.0-only)](./LICENSE).
