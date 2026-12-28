//! Windows and macOS platform implementations (standard Tauri windowing).

use super::{active_monitor_bounds, position_toast_window_standard, PlatformCaps};
use crate::state::{MonitorInfo, ToastCorner};
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;

pub fn init_process_env() {}

pub fn init_floating_windows(
    _app: &AppHandle,
    _preferred_monitor_id: Option<&str>,
) -> PlatformCaps {
    PlatformCaps::default()
}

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
    corner: ToastCorner,
) {
    position_toast_window_standard(app, preferred_monitor_id, logical_w, logical_h, corner);
}

pub fn set_toast_click_through(app: &AppHandle, _caps: PlatformCaps, click_through: bool) {
    let Some(toast_win) = app.get_webview_window("toasts") else {
        return;
    };
    let _ = toast_win.set_ignore_cursor_events(click_through);
    let win_clone = toast_win.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        if win_clone.is_visible().unwrap_or(false) {
            let _ = win_clone.set_ignore_cursor_events(click_through);
        }
    });
}

pub fn open_external_url(app: &AppHandle, url: &str) -> Result<(), String> {
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| format!("Could not open browser: {e}"))
}

pub fn current_persistent_exec_path() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let p = std::fs::canonicalize(&exe).unwrap_or(exe);
    p.to_str().map(|s| s.to_string())
}

pub fn wait_for_pid_exit(_pid: u32) {
    std::thread::sleep(Duration::from_millis(750));
}

pub fn spawn_replacement_instance(exec_path: &str, current_pid: u32) -> Result<(), String> {
    use std::process::{Command, Stdio};
    Command::new(exec_path)
        .arg(format!("--wait-pid={current_pid}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not launch opened build: {e}"))
}

#[cfg(target_os = "windows")]
const WIN_RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
#[cfg(target_os = "windows")]
const WIN_RUN_VALUE: &str = "RustWatch Desktop";

#[cfg(target_os = "windows")]
pub fn is_autostart_enabled() -> bool {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(key) = hkcu.open_subkey(WIN_RUN_KEY) else {
        return false;
    };
    key.get_value::<String, _>(WIN_RUN_VALUE)
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu
        .create_subkey(WIN_RUN_KEY)
        .map_err(|e| format!("Could not open Windows startup registry key: {e}"))?;
    if !enabled {
        let _ = key.delete_value(WIN_RUN_VALUE);
        return Ok(());
    }
    let exe = std::env::current_exe()
        .map_err(|e| format!("Could not resolve executable path: {e}"))?;
    let exe_str = exe
        .to_str()
        .ok_or_else(|| "Executable path contains invalid UTF-8".to_string())?;
    let cmd = format!("\"{exe_str}\" --autostart");
    key.set_value(WIN_RUN_VALUE, &cmd)
        .map_err(|e| format!("Could not save Windows startup entry: {e}"))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn macos_plist_path() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|h| {
        h.join("Library")
            .join("LaunchAgents")
            .join("net.rustwatch.desktop.plist")
    })
}

#[cfg(target_os = "macos")]
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(target_os = "macos")]
pub fn is_autostart_enabled() -> bool {
    macos_plist_path().map(|p| p.is_file()).unwrap_or(false)
}

#[cfg(target_os = "macos")]
pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    let path = macos_plist_path()
        .ok_or_else(|| "Could not locate macOS LaunchAgents directory".to_string())?;
    if !enabled {
        if path.exists() {
            std::fs::remove_file(&path)
                .map_err(|e| format!("Could not remove LaunchAgent plist: {e}"))?;
        }
        return Ok(());
    }
    let exe = std::env::current_exe()
        .map_err(|e| format!("Could not resolve executable path: {e}"))?;
    let exe_str = exe
        .to_str()
        .ok_or_else(|| "Executable path contains invalid UTF-8".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create LaunchAgents directory: {e}"))?;
    }
    let escaped_exe = xml_escape(exe_str);
    let plist = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
           <key>Label</key>\n\
           <string>net.rustwatch.desktop</string>\n\
           <key>ProgramArguments</key>\n\
           <array>\n\
             <string>{escaped_exe}</string>\n\
             <string>--autostart</string>\n\
           </array>\n\
           <key>RunAtLoad</key>\n\
           <true/>\n\
         </dict>\n\
         </plist>\n"
    );
    std::fs::write(&path, plist)
        .map_err(|e| format!("Could not write LaunchAgent plist: {e}"))?;
    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn is_autostart_enabled() -> bool {
    false
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn set_autostart_enabled(_enabled: bool) -> Result<(), String> {
    Err("Autostart is not supported on this platform".to_string())
}
