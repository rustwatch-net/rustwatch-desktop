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
    /// True on WebKitGTK `< 2.52`, where transparent CSS smears frames and
    /// translucency is delegated to the GTK/Wayland compositor instead.
    pub overlay_opaque_backdrop: bool,
}

/// Process-wide environment setup run before GTK/WebKit initializes.
pub fn init_process_env() {
    imp::init_process_env();
}

/// Initializes floating windows (`overlay` and `toasts`) on the main thread
/// before either is first shown, returning discovered runtime capabilities.
pub fn init_floating_windows(
    app: &AppHandle,
    initial_overlay_opacity: f32,
    preferred_monitor_id: Option<&str>,
) -> PlatformCaps {
    imp::init_floating_windows(app, initial_overlay_opacity, preferred_monitor_id)
}

/// Updates compositor-level overlay window opacity when `overlay_opaque_backdrop` is active.
pub fn set_overlay_opacity(app: &AppHandle, caps: PlatformCaps, opacity: f32) {
    imp::set_overlay_opacity(app, caps, opacity);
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
