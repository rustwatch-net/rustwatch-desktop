//! Windows and macOS platform implementations (standard Tauri windowing).

use super::{active_monitor_bounds, position_toast_window_standard, PlatformCaps};
use crate::state::MonitorInfo;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;

pub fn init_process_env() {}

pub fn init_floating_windows(
    _app: &AppHandle,
    _initial_overlay_opacity: f32,
    _preferred_monitor_id: Option<&str>,
) -> PlatformCaps {
    PlatformCaps::default()
}

pub fn set_overlay_opacity(_app: &AppHandle, _caps: PlatformCaps, _opacity: f32) {}

pub fn set_overlay_position(app: &AppHandle, _caps: PlatformCaps, x: i32, y: i32) {
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(x, y)));
    }
}

pub fn set_overlay_size(
    app: &AppHandle,
    _caps: PlatformCaps,
    width: f64,
    height: f64,
    locked: bool,
    use_physical_non_layer: bool,
) {
    let Some(overlay) = app.get_webview_window("overlay") else {
        return;
    };
    if locked {
        let _ = overlay.set_resizable(true);
    }
    let w = width.max(100.0);
    let h = height.max(24.0);
    if use_physical_non_layer {
        let _ = overlay.set_size(tauri::Size::Physical(tauri::PhysicalSize::new(
            w.round() as u32,
            h.round() as u32,
        )));
    } else {
        let _ = overlay.set_size(tauri::Size::Logical(tauri::LogicalSize::new(w, h)));
    }
    if locked {
        let _ = overlay.set_resizable(false);
    }
}

pub fn sync_overlay_window(app: &AppHandle, _caps: PlatformCaps, visible: bool, locked: bool) {
    let Some(overlay) = app.get_webview_window("overlay") else {
        return;
    };
    let _ = overlay.set_resizable(!locked);
    if visible {
        let _ = overlay.set_always_on_top(true);
        let _ = overlay.set_visible_on_all_workspaces(true);
        let _ = overlay.show();
        let overlay_clone = overlay.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            if overlay_clone.is_visible().unwrap_or(false) {
                let _ = overlay_clone.set_always_on_top(true);
                let _ = overlay_clone.set_visible_on_all_workspaces(true);
                let _ = overlay_clone.set_ignore_cursor_events(locked);
            }
        });
    } else {
        let _ = overlay.set_ignore_cursor_events(false);
        let _ = overlay.hide();
    }
}

pub fn set_overlay_monitor(
    app: &AppHandle,
    caps: PlatformCaps,
    _monitor_id: &str,
    x: i32,
    y: i32,
) {
    set_overlay_position(app, caps, x, y);
}

pub async fn move_overlay_by(
    _app: &AppHandle,
    _caps: PlatformCaps,
    _preferred_monitor_id: Option<String>,
    _cur_x: i32,
    _cur_y: i32,
    _win_w: i32,
    _win_h: i32,
    _dx: i32,
    _dy: i32,
) -> Option<(i32, i32)> {
    None
}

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
    let (mx, my, mw, mh) = active_monitor_bounds(&monitors, preferred_monitor_id.as_deref());
    let next_x = mx + 12 + (((mw - ow - 24).max(0) as f32) * x_pct).round() as i32;
    let next_y = my + 12 + (((mh - oh - 24).max(0) as f32) * y_pct).round() as i32;
    set_overlay_position(app, caps, next_x, next_y);
    (next_x, next_y)
}

pub fn position_toast_window(
    app: &AppHandle,
    _caps: PlatformCaps,
    preferred_monitor_id: Option<&str>,
    logical_w: f64,
    logical_h: f64,
) {
    position_toast_window_standard(app, preferred_monitor_id, logical_w, logical_h);
}

pub fn open_external_url(app: &AppHandle, url: &str) -> Result<(), String> {
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| format!("Could not open browser: {e}"))
}
