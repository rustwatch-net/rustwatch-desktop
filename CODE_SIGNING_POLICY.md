# Code Signing Policy

Free code signing provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

## Team Roles

All team members holding commit, review, or signing approval roles enforce multi-factor authentication (2FA) on both GitHub and SignPath.

- **Authors & Maintainers:** [rustwatch-net](https://github.com/rustwatch-net) organization maintainers (`support@rustwatch.net`)
- **Committers & Reviewers:** [rustwatch-net](https://github.com/rustwatch-net) organization maintainers
- **Signing Approvers:** [rustwatch-net](https://github.com/rustwatch-net) organization owners

## Signing Scope

- Only release binaries built automatically from tagged commits on `main` in the public [`rustwatch-net/rustwatch-desktop`](https://github.com/rustwatch-net/rustwatch-desktop) repository via GitHub-hosted GitHub Actions runners are submitted for signing.
- Locally built developer binaries are never submitted or signed.
- **Signed artifacts:** Official RustWatch Desktop Windows application executables and NSIS/MSI installers (`rustwatch-desktop.exe`, `RustWatch Desktop_*_x64-setup.exe`, `RustWatch Desktop_*_x64_en-US.msi`).
- **Third-party components:** Unmodified system/runtime components (such as Microsoft WebView2 Runtime) retain their original upstream signatures and are not re-signed with the project certificate.

## Privacy Policy & Network Activity

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it.

- **RustWatch API (`https://rustwatch.net`):** Only contacted after the user explicitly signs in via browser PKCE authorization, using a scoped, revocable read-only desktop credential stored in the OS keychain (`keyring`).
- **Update checks (`https://github.com/rustwatch-net/rustwatch-desktop/releases`):** Official release builds check `latest.json` on GitHub Releases for signed app updates (verifying Tauri Minisign signatures before installing).
- **No telemetry or tracking:** RustWatch Desktop collects no usage analytics, crash telemetry, or advertising identifiers.
- **Privacy Policy:** https://rustwatch.net/privacy.html
