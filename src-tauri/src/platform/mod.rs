//! Cross-platform OS windowing, launcher, and dialog abstractions.
//!
//! All Linux-specific GTK3, Wayland `wlr-layer-shell`, WebKitGTK `< 2.52`
//! translucency workarounds, and AppImage environment sanitization live in
//! `platform::linux`; Windows and macOS share `platform::default`.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod default;

#[cfg(target_os = "linux")]
use linux as imp;
#[cfg(not(target_os = "linux"))]
use default as imp;

use crate::state::{MonitorInfo, ToastCorner};
use tauri::AppHandle;

/// Runtime platform capabilities discovered once during app startup.
#[derive(Debug, Clone, Copy, Default)]
pub struct PlatformCaps {
    /// True when the overlay runs as a Wayland `wlr-layer-shell` `Layer::Overlay`.
    pub overlay_layer_shell: bool,
    /// True when floating toasts run as a Wayland `wlr-layer-shell` `Layer::Overlay`.
    pub toast_layer_shell: bool,
}

/// Process-wide environment setup run before GTK/WebKit initializes.
/// Also handles `--wait-pid=<pid>` handoffs and records the persistent
/// executable path for single-instance build-switch detection.
pub fn init_process_env() {
    wait_for_previous_pid_if_requested();
    record_launch_handoff();
    imp::init_process_env();
}

/// Returns the canonical persistent executable path of the current process
/// (resolving `$APPIMAGE` on Linux so AppImages report their on-disk file path).
pub fn current_persistent_exec_path() -> Option<String> {
    imp::current_persistent_exec_path()
}

/// Spawns `exec_path` detached with `--wait-pid=<current_pid>` in a clean
/// environment (stripping AppImage overrides on Linux) so it can replace the
/// currently running instance without racing on the single-instance lock.
pub fn spawn_replacement_instance(exec_path: &str, current_pid: u32) -> Result<(), String> {
    let p = std::path::Path::new(exec_path);
    if !p.is_file() {
        return Err("Opened executable no longer exists on disk.".to_string());
    }
    imp::spawn_replacement_instance(exec_path, current_pid)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct LaunchHandoff {
    exec_path: String,
    #[serde(default)]
    file_len: Option<u64>,
    #[serde(default)]
    mtime_ms: Option<u64>,
    pid: u32,
    ts_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StartupIdentity {
    exec_path: String,
    file_len: Option<u64>,
    mtime_ms: Option<u64>,
}

static STARTUP_IDENTITY: std::sync::OnceLock<Option<StartupIdentity>> = std::sync::OnceLock::new();

fn file_stamp(path: &str) -> (Option<u64>, Option<u64>) {
    let Ok(meta) = std::fs::metadata(path) else {
        return (None, None);
    };
    let len = Some(meta.len());
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64);
    (len, mtime)
}

fn startup_identity() -> Option<&'static StartupIdentity> {
    STARTUP_IDENTITY
        .get_or_init(|| {
            let exec_path = current_persistent_exec_path()?;
            let (file_len, mtime_ms) = file_stamp(&exec_path);
            Some(StartupIdentity {
                exec_path,
                file_len,
                mtime_ms,
            })
        })
        .as_ref()
}

fn handoff_file_path() -> Option<std::path::PathBuf> {
    dirs::cache_dir().map(|d| d.join("rustwatch-desktop").join("last-launch.json"))
}

fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn record_launch_handoff() {
    // Capture this process's own startup file identity even on `--autostart`
    // so later launches of an overwritten AppImage/binary are detected accurately.
    let Some(ident) = startup_identity() else {
        return;
    };
    if std::env::args().any(|a| a == "--autostart") {
        return;
    }
    let Some(path) = handoff_file_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let payload = LaunchHandoff {
        exec_path: ident.exec_path.clone(),
        file_len: ident.file_len,
        mtime_ms: ident.mtime_ms,
        pid: std::process::id(),
        ts_ms: now_epoch_ms(),
    };
    if let Ok(json) = serde_json::to_string(&payload) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, &json).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// Inspects a recent secondary launch (from `last-launch.json` or fallback `args[0]`)
/// and returns `Some(exec_path)` if a *different* executable (or an updated binary
/// overwritten at the same path) was launched.
pub fn detect_different_launched_executable(args: &[String], cwd: &str) -> Option<String> {
    let current = startup_identity()?;
    let my_pid = std::process::id();
    let now = now_epoch_ms();

    let handoff = handoff_file_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|raw| serde_json::from_str::<LaunchHandoff>(&raw).ok())
        .filter(|h| h.pid != my_pid && now.saturating_sub(h.ts_ms) <= 10_000);

    let (candidate_path, cand_len, cand_mtime) = if let Some(h) = handoff {
        (h.exec_path, h.file_len, h.mtime_ms)
    } else {
        let raw = args.first()?.trim();
        if raw.is_empty() || raw.contains("/.mount_") {
            return None;
        }
        let p = std::path::Path::new(raw);
        let joined = if p.is_absolute() {
            p.to_path_buf()
        } else {
            std::path::Path::new(cwd).join(p)
        };
        let canonical = std::fs::canonicalize(&joined).unwrap_or(joined);
        let path_str = canonical.to_str()?.to_string();
        let (len, mtime) = file_stamp(&path_str);
        (path_str, len, mtime)
    };

    if !std::path::Path::new(&candidate_path).is_file() {
        return None;
    }

    let same_path = candidate_path == current.exec_path;
    let same_stamp = cand_len.is_some()
        && cand_mtime.is_some()
        && cand_len == current.file_len
        && cand_mtime == current.mtime_ms;

    if same_path && same_stamp {
        return None;
    }
    Some(candidate_path)
}

fn wait_for_previous_pid_if_requested() {
    let Some(pid) = std::env::args().find_map(|a| {
        a.strip_prefix("--wait-pid=")
            .and_then(|v| v.parse::<u32>().ok())
    }) else {
        return;
    };
    imp::wait_for_pid_exit(pid);
}

/// Initializes floating windows (`overlay` and `toasts`) on the main thread
/// before either is first shown, returning discovered runtime capabilities.
pub fn init_floating_windows(app: &AppHandle, preferred_monitor_id: Option<&str>) -> PlatformCaps {
    imp::init_floating_windows(app, preferred_monitor_id)
}

/// Moves the overlay window to `(x, y)` (layer-shell margins on Wayland,
/// physical coordinates elsewhere).
pub fn set_overlay_position(app: &AppHandle, caps: PlatformCaps, x: i32, y: i32) {
    imp::set_overlay_position(app, caps, x, y);
}

/// Resizes the overlay window to `(width, height)`.
/// When `use_physical_non_layer` is true and not on layer-shell, uses physical pixels
/// (preserving saved user-dragged geometry); otherwise uses logical pixels.
pub fn set_overlay_size(
    app: &AppHandle,
    caps: PlatformCaps,
    width: f64,
    height: f64,
    locked: bool,
    use_physical_non_layer: bool,
) {
    imp::set_overlay_size(app, caps, width, height, locked, use_physical_non_layer);
}

/// Shows or hides the overlay window and enforces click-through lock state.
pub fn sync_overlay_window(app: &AppHandle, caps: PlatformCaps, visible: bool, locked: bool) {
    imp::sync_overlay_window(app, caps, visible, locked);
}

/// Moves the overlay onto `monitor_id` at `(x, y)`.
pub fn set_overlay_monitor(
    app: &AppHandle,
    caps: PlatformCaps,
    monitor_id: &str,
    x: i32,
    y: i32,
) {
    imp::set_overlay_monitor(app, caps, monitor_id, x, y);
}

/// Nudges a layer-shell overlay by `(dx, dy)` logical pixels, clamped to the active monitor.
/// Returns `Some((next_x, next_y))` when moved.
pub async fn move_overlay_by(
    app: &AppHandle,
    caps: PlatformCaps,
    preferred_monitor_id: Option<String>,
    cur_x: i32,
    cur_y: i32,
    win_w: i32,
    win_h: i32,
    dx: i32,
    dy: i32,
) -> Option<(i32, i32)> {
    imp::move_overlay_by(
        app,
        caps,
        preferred_monitor_id,
        cur_x,
        cur_y,
        win_w,
        win_h,
        dx,
        dy,
    )
    .await
}

/// Resolves percentage `(x_pct, y_pct)` into monitor coordinates and positions the overlay.
pub async fn set_overlay_position_pct(
    app: &AppHandle,
    caps: PlatformCaps,
    preferred_monitor_id: Option<String>,
    monitors: Vec<MonitorInfo>,
    ow: i32,
    oh: i32,
    x_pct: f32,
    y_pct: f32,
) -> (i32, i32) {
    imp::set_overlay_position_pct(
        app,
        caps,
        preferred_monitor_id,
        monitors,
        ow,
        oh,
        x_pct,
        y_pct,
    )
    .await
}

/// Sizes and anchors the floating toast notification window to `corner`.
pub fn position_toast_window(
    app: &AppHandle,
    caps: PlatformCaps,
    preferred_monitor_id: Option<&str>,
    logical_w: f64,
    logical_h: f64,
    corner: ToastCorner,
) {
    imp::position_toast_window(app, caps, preferred_monitor_id, logical_w, logical_h, corner);
}

/// Applies or clears pointer click-through on the floating toast notification window.
pub fn set_toast_click_through(app: &AppHandle, caps: PlatformCaps, click_through: bool) {
    imp::set_toast_click_through(app, caps, click_through);
}

/// Opens an `http://` or `https://` URL in the user's default browser.
pub fn open_external_url(app: &AppHandle, url: &str) -> Result<(), String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("Refusing to open non-HTTP URL".to_string());
    }
    imp::open_external_url(app, url)
}

/// Opens a native OS file picker for custom raid alarm audio files.
pub async fn pick_audio_file() -> Option<String> {
    let picked = rfd::AsyncFileDialog::new()
        .set_title("Choose Raid Alarm Audio")
        .add_filter("Audio Files", &["wav", "mp3", "ogg", "flac"])
        .pick_file()
        .await?;
    Some(picked.path().to_string_lossy().into_owned())
}

/// Returns whether RustWatch Desktop is currently registered to launch at OS login.
pub fn is_autostart_enabled() -> bool {
    imp::is_autostart_enabled()
}

/// Enables or disables launching RustWatch Desktop automatically at OS login.
/// Always opt-in; launches minimized to the tray (`--autostart`).
pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    imp::set_autostart_enabled(enabled)
}

/// Returns `(x, y, width, height)` for the selected, primary, or first monitor.
pub fn active_monitor_bounds(
    monitors: &[MonitorInfo],
    selected_id: Option<&str>,
) -> (i32, i32, i32, i32) {
    let chosen = selected_id
        .and_then(|id| monitors.iter().find(|m| m.id == id))
        .or_else(|| monitors.iter().find(|m| m.is_primary))
        .or_else(|| monitors.first());
    match chosen {
        Some(m) => (m.x, m.y, m.width as i32, m.height as i32),
        None => (0, 0, 1920, 1080),
    }
}

/// Shared corner placement fallback for non-layer-shell toast windows
/// (Windows, macOS, Linux X11, GNOME Wayland).
pub(crate) fn position_toast_window_standard(
    app: &AppHandle,
    preferred_monitor_id: Option<&str>,
    logical_w: f64,
    logical_h: f64,
    corner: ToastCorner,
) {
    use tauri::Manager;

    let Some(win) = app.get_webview_window("toasts") else {
        return;
    };
    let _ = win.set_resizable(true);
    let _ = win.set_size(tauri::Size::Logical(tauri::LogicalSize::new(
        logical_w, logical_h,
    )));
    let _ = win.set_resizable(false);

    let monitors = app.available_monitors().unwrap_or_default();
    let preferred_idx = preferred_monitor_id.and_then(|wanted| {
        monitors.iter().enumerate().find_map(|(idx, m)| {
            let raw_name = m
                .name()
                .cloned()
                .unwrap_or_else(|| format!("Monitor {}", idx + 1));
            let pos = m.position();
            if format!("{raw_name}:{}:{}", pos.x, pos.y) == wanted {
                Some(idx)
            } else {
                None
            }
        })
    });
    let chosen = preferred_idx
        .and_then(|idx| monitors.into_iter().nth(idx))
        .or_else(|| app.primary_monitor().ok().flatten())
        .or_else(|| {
            app.available_monitors()
                .ok()
                .and_then(|m| m.into_iter().next())
        });

    if let Some(m) = chosen {
        let scale = m.scale_factor();
        let win_w = (logical_w * scale).round() as i32;
        let win_h = (logical_h * scale).round() as i32;
        let margin_x = (16.0 * scale).round() as i32;
        let margin_top = (24.0 * scale).round() as i32;
        let margin_bottom = (56.0 * scale).round() as i32;
        let pos = m.position();
        let size = m.size();
        let x = match corner {
            ToastCorner::TopLeft | ToastCorner::BottomLeft => pos.x + margin_x,
            ToastCorner::TopRight | ToastCorner::BottomRight => {
                (pos.x + size.width as i32 - win_w - margin_x).max(pos.x)
            }
        };
        let y = match corner {
            ToastCorner::TopLeft | ToastCorner::TopRight => pos.y + margin_top,
            ToastCorner::BottomLeft | ToastCorner::BottomRight => {
                (pos.y + size.height as i32 - win_h - margin_bottom).max(pos.y)
            }
        };
        let _ = win.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(x, y)));
    }
}
