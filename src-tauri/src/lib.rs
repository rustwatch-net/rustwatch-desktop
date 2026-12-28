mod alerts;
mod auth;
mod state;
mod stream;
mod updater;
#[cfg(target_os = "linux")]
mod wayland_layer;

use alerts::{send_native_notification, SirenController};
use auth::{
    base_url, clear_saved_credential_async, load_saved_credential, refresh_access_token,
    run_pkce_sign_in, save_credential_async, sign_out_remote, AccessToken, RefreshError,
};
use reqwest::Client;
use serde::Deserialize;
use state::{
    compute_unique_online_count, ActiveAlarmBanner, ConnectionStatus, DesktopAppState,
    DesktopFeedEvent, DesktopToast, DesktopTracker, DesktopUpdateState, DesktopWipe, MonitorInfo,
    PersistedConfig, RaidAlarmSound, ToastKind, TrackerAlertPrefs, UpdateStatus,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use stream::spawn_wipe_stream;
use tauri::menu::{CheckMenuItem, CheckMenuItemBuilder, Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_opener::OpenerExt;

pub struct UpdateMenuItem(pub MenuItem<tauri::Wry>);

pub struct CoreInner {
    pub credential: Option<String>,
    pub access_token: Option<AccessToken>,
    pub connection_status: ConnectionStatus,
    pub status_message: Option<String>,
    pub wipes: Vec<DesktopWipe>,
    pub presence_known: bool,
    pub trackers_available: bool,
    pub alarms_available: bool,
    pub trackers: Vec<DesktopTracker>,
    pub server_players: Option<u32>,
    pub server_max_players: Option<u32>,
    pub server_hidden_players: Option<u32>,
    pub recent_feed: Vec<DesktopFeedEvent>,
    pub active_raid_banner: Option<ActiveAlarmBanner>,
    pub monitors: Vec<MonitorInfo>,
    pub toasts: Vec<DesktopToast>,
    pub pending_auth_url: Option<String>,
    pub update: DesktopUpdateState,
    pub overlay_layer_shell: bool,
    pub toast_layer_shell: bool,
    pub overlay_opaque_backdrop: bool,
    pub config: PersistedConfig,
    stream_cancel: Option<tokio::sync::watch::Sender<bool>>,
    sign_in_cancel: Option<tokio::sync::watch::Sender<bool>>,
}

pub struct SharedCore {
    pub http: Client,
    pub siren: SirenController,
    pub inner: Mutex<CoreInner>,
    save_lock: Mutex<()>,
    geometry_save_gen: AtomicU64,
    next_toast_id: AtomicU64,
}

impl SharedCore {
    fn new() -> Self {
        let config = PersistedConfig::load();
        let saved = load_saved_credential();
        let signed_in = saved.is_some();
        let http = Client::builder()
            .user_agent(concat!("rustwatch-desktop/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(15))
            .build()
            .expect("reqwest client build failed");
        Self {
            http,
            siren: SirenController::default(),
            save_lock: Mutex::new(()),
            geometry_save_gen: AtomicU64::new(0),
            next_toast_id: AtomicU64::new(0),
            inner: Mutex::new(CoreInner {
                credential: saved,
                access_token: None,
                connection_status: if signed_in {
                    ConnectionStatus::Connecting
                } else {
                    ConnectionStatus::SignedOut
                },
                status_message: None,
                wipes: Vec::new(),
                presence_known: false,
                trackers_available: true,
                alarms_available: true,
                trackers: Vec::new(),
                server_players: None,
                server_max_players: None,
                server_hidden_players: None,
                recent_feed: Vec::new(),
                active_raid_banner: None,
                monitors: Vec::new(),
                toasts: Vec::new(),
                pending_auth_url: None,
                update: DesktopUpdateState::initial(updater::updater_enabled()),
                overlay_layer_shell: false,
                toast_layer_shell: false,
                overlay_opaque_backdrop: false,
                config,
                stream_cancel: None,
                sign_in_cancel: None,
            }),
        }
    }

    pub fn lock_inner(&self) -> MutexGuard<'_, CoreInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Synchronously serialize and atomically persist the latest config.
    /// Safe to call right before app exit or restart.
    pub fn save_config_sync(&self) {
        let _io_guard = self
            .save_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let snapshot = self.lock_inner().config.clone();
        snapshot.save();
    }

    /// Persist the latest config on a blocking worker, serialized via `save_lock`
    /// so rapid slider changes never race on the temp file or write stale state.
    pub fn persist_config(self: &Arc<Self>) {
        let core = Arc::clone(self);
        tauri::async_runtime::spawn_blocking(move || core.save_config_sync());
    }

    /// Debounced save for high-frequency window move/resize events.
    pub fn schedule_geometry_save(self: &Arc<Self>) {
        let gen = self.geometry_save_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let core = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            if core.geometry_save_gen.load(Ordering::Acquire) == gen {
                core.persist_config();
            }
        });
    }

    pub fn snapshot(&self) -> DesktopAppState {
        let inner = self.lock_inner();
        let tracker_prefs = inner
            .config
            .selected_wipe_id
            .as_deref()
            .and_then(|w| inner.config.tracker_prefs_by_wipe.get(w))
            .cloned()
            .unwrap_or_default();
        let unique_online_count =
            compute_unique_online_count(inner.presence_known, &inner.trackers, &tracker_prefs);
        DesktopAppState {
            signed_in: inner.credential.is_some(),
            pending_auth_url: inner.pending_auth_url.clone(),
            connection_status: inner.connection_status,
            status_message: inner.status_message.clone(),
            wipes: inner.wipes.clone(),
            selected_wipe_id: inner.config.selected_wipe_id.clone(),
            presence_known: inner.presence_known,
            trackers_available: inner.trackers_available,
            alarms_available: inner.alarms_available,
            trackers: inner.trackers.clone(),
            tracker_prefs,
            raid_alarm_enabled: inner.config.raid_alarm_enabled,
            raid_siren_volume: inner.config.raid_siren_volume,
            raid_alarm_sound: inner.config.raid_alarm_sound,
            overlay_visible: inner.config.overlay_visible,
            overlay_locked: inner.config.overlay_locked,
            overlay_layer_shell: inner.overlay_layer_shell,
            overlay_opaque_backdrop: inner.overlay_opaque_backdrop,
            overlay_pos_x_pct: compute_overlay_pos_pct(&inner.config, &inner.monitors, inner.overlay_layer_shell).0,
            overlay_pos_y_pct: compute_overlay_pos_pct(&inner.config, &inner.monitors, inner.overlay_layer_shell).1,
            overlay_width_px: inner
                .config
                .overlay_width
                .unwrap_or_else(|| compute_default_overlay_logical_size(&inner.config).0.round() as u32),
            overlay_opacity: inner.config.overlay_opacity,
            overlay_text_opacity: inner.config.overlay_text_opacity,
            overlay_scale: inner.config.overlay_scale,
            overlay_show_tracked: inner.config.overlay_show_tracked,
            overlay_show_server_pop: inner.config.overlay_show_server_pop,
            overlay_show_bm_premium: inner.config.overlay_show_bm_premium,
            overlay_feed_enabled: inner.config.overlay_feed_enabled,
            overlay_feed_slots: inner.config.overlay_feed_slots,
            overlay_monitor_id: inner.config.overlay_monitor_id.clone(),
            monitors: inner.monitors.clone(),
            notifications_paused: inner.config.notifications_paused,
            use_custom_toasts: inner.config.use_custom_toasts,
            toast_duration_secs: inner.config.toast_duration_secs,
            unique_online_count,
            server_players: inner.server_players,
            server_max_players: inner.server_max_players,
            server_hidden_players: inner.server_hidden_players,
            recent_feed: inner.recent_feed.clone(),
            active_raid_banner: inner.active_raid_banner.clone(),
            siren_playing: self.siren.is_playing(),
            update: inner.update.clone(),
        }
    }

    pub fn emit_state(&self, app: &AppHandle) {
        let snap = self.snapshot();
        let _ = app.emit("state_updated", snap);
    }

    pub fn notify(
        self: &Arc<Self>,
        app: &AppHandle,
        kind: ToastKind,
        title: &str,
        body: &str,
        tracker_name: Option<String>,
        critical: bool,
    ) {
        let (use_custom, preferred_monitor_id, toast_duration_secs) = {
            let inner = self.lock_inner();
            (
                inner.config.use_custom_toasts,
                inner.config.overlay_monitor_id.clone(),
                inner.config.toast_duration_secs,
            )
        };
        if !use_custom {
            send_native_notification(app, title, body, critical);
            return;
        }

        let id = self.next_toast_id.fetch_add(1, Ordering::AcqRel) + 1;
        let user_ms = (toast_duration_secs.clamp(3, 30) as u64) * 1000;
        let duration_ms: u64 = if critical {
            0
        } else if kind == ToastKind::Update {
            user_ms.max(15_000)
        } else {
            user_ms
        };
        let toast = DesktopToast {
            id,
            kind,
            title: title.to_string(),
            body: body.to_string(),
            tracker_name,
            critical,
            duration_ms,
        };

        let snapshot = {
            let mut inner = self.lock_inner();
            inner.toasts.push(toast);
            while inner.toasts.len() > 4 {
                if let Some(pos) = inner.toasts.iter().position(|t| !t.critical) {
                    inner.toasts.remove(pos);
                } else {
                    inner.toasts.remove(0);
                }
            }
            inner.toasts.clone()
        };

        let action_rows = snapshot
            .iter()
            .filter(|t| t.critical || t.kind == ToastKind::Update)
            .count();
        let toast_layer_shell = self.lock_inner().toast_layer_shell;
        position_toast_window(
            app,
            preferred_monitor_id.as_deref(),
            snapshot.len(),
            action_rows,
            toast_layer_shell,
        );
        if let Some(win) = app.get_webview_window("toasts") {
            let _ = win.set_always_on_top(true);
            let _ = win.set_visible_on_all_workspaces(true);
            let _ = win.show();
        }
        let _ = app.emit("toasts_updated", snapshot);

        if duration_ms > 0 {
            let core = Arc::clone(self);
            let app_clone = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(duration_ms + 600)).await;
                core.dismiss_toast_by_id(&app_clone, id);
            });
        }
    }

    pub fn dismiss_toast_by_id(&self, app: &AppHandle, toast_id: u64) {
        let (changed, snapshot, preferred_monitor_id) = {
            let mut inner = self.lock_inner();
            let before = inner.toasts.len();
            inner.toasts.retain(|t| t.id != toast_id);
            (
                inner.toasts.len() != before,
                inner.toasts.clone(),
                inner.config.overlay_monitor_id.clone(),
            )
        };
        if !changed {
            return;
        }
        let _ = app.emit("toasts_updated", &snapshot);
        if snapshot.is_empty() {
            if let Some(win) = app.get_webview_window("toasts") {
                let _ = win.hide();
            }
        } else {
            let action_rows = snapshot
                .iter()
                .filter(|t| t.critical || t.kind == ToastKind::Update)
                .count();
            let toast_layer_shell = self.lock_inner().toast_layer_shell;
            position_toast_window(
                app,
                preferred_monitor_id.as_deref(),
                snapshot.len(),
                action_rows,
                toast_layer_shell,
            );
        }
    }

    pub fn clear_critical_toasts(&self, app: &AppHandle) {
        let (changed, snapshot, preferred_monitor_id) = {
            let mut inner = self.lock_inner();
            let before = inner.toasts.len();
            inner.toasts.retain(|t| !t.critical);
            (
                inner.toasts.len() != before,
                inner.toasts.clone(),
                inner.config.overlay_monitor_id.clone(),
            )
        };
        if !changed {
            return;
        }
        let _ = app.emit("toasts_updated", &snapshot);
        if snapshot.is_empty() {
            if let Some(win) = app.get_webview_window("toasts") {
                let _ = win.hide();
            }
        } else {
            let action_rows = snapshot
                .iter()
                .filter(|t| t.critical || t.kind == ToastKind::Update)
                .count();
            let toast_layer_shell = self.lock_inner().toast_layer_shell;
            position_toast_window(
                app,
                preferred_monitor_id.as_deref(),
                snapshot.len(),
                action_rows,
                toast_layer_shell,
            );
        }
    }

    pub fn clear_all_toasts(&self, app: &AppHandle) {
        {
            let mut inner = self.lock_inner();
            inner.toasts.clear();
        }
        let empty: Vec<DesktopToast> = Vec::new();
        let _ = app.emit("toasts_updated", empty);
        if let Some(win) = app.get_webview_window("toasts") {
            let _ = win.hide();
        }
    }

    pub fn set_status(&self, app: &AppHandle, status: ConnectionStatus, message: Option<String>) {
        {
            let mut inner = self.lock_inner();
            inner.connection_status = status;
            inner.status_message = message;
        }
        self.emit_state(app);
    }

    pub fn clear_access_token(&self) {
        let mut inner = self.lock_inner();
        inner.access_token = None;
    }

    pub fn stop_stream(&self) {
        let mut inner = self.lock_inner();
        if let Some(tx) = inner.stream_cancel.take() {
            let _ = tx.send(true);
        }
    }

    fn restart_stream(self: &Arc<Self>, app: &AppHandle) {
        self.stop_stream();
        let wipe_id = {
            let inner = self.lock_inner();
            if inner.credential.is_none() {
                return;
            }
            inner.config.selected_wipe_id.clone()
        };
        if let Some(wipe_id) = wipe_id {
            let (tx, rx) = tokio::sync::watch::channel(false);
            {
                let mut inner = self.lock_inner();
                inner.stream_cancel = Some(tx);
                inner.trackers.clear();
                inner.recent_feed.clear();
                inner.server_players = None;
                inner.server_max_players = None;
                inner.server_hidden_players = None;
                inner.presence_known = false;
            }
            spawn_wipe_stream(app.clone(), Arc::clone(self), wipe_id, rx);
        }
    }
}

#[derive(Debug, Deserialize)]
struct WipesResponse {
    wipes: Vec<DesktopWipe>,
}

async fn fetch_wipes_internal(app: &AppHandle, core: &Arc<SharedCore>) -> Result<(), String> {
    let token = {
        let inner = core.lock_inner();
        match &inner.access_token {
            Some(tok) if tok.expires_at > Instant::now() => Some(tok.token.clone()),
            _ => None,
        }
    };
    let access_token = match token {
        Some(t) => t,
        None => {
            let cred = core
                .lock_inner()
                .credential
                .clone()
                .ok_or_else(|| "Not signed in".to_string())?;
            match refresh_access_token(&core.http, &cred).await {
                Ok(refreshed) => {
                    let t = refreshed.token.clone();
                    core.lock_inner().access_token = Some(refreshed);
                    t
                }
                Err(RefreshError::Revoked) => {
                    clear_saved_credential_async().await;
                    {
                        let mut inner = core.lock_inner();
                        inner.credential = None;
                        inner.access_token = None;
                        inner.connection_status = ConnectionStatus::SignedOut;
                    }
                    core.emit_state(app);
                    return Err("Session revoked. Please sign in again.".to_string());
                }
                Err(RefreshError::Transient(msg)) => return Err(msg),
            }
        }
    };

    let res = core
        .http
        .get(format!("{}/api/desktop/v1/wipes", base_url()))
        .bearer_auth(&access_token)
        .send()
        .await
        .map_err(|e| format!("Could not fetch wipes: {e}"))?;
    if !res.status().is_success() {
        return Err(format!("Wipes request failed ({})", res.status()));
    }
    let body: WipesResponse = res
        .json()
        .await
        .map_err(|e| format!("Invalid wipes response: {e}"))?;

    let cleared_selection = {
        let mut inner = core.lock_inner();
        inner.wipes = body.wipes;
        if let Some(selected) = inner.config.selected_wipe_id.clone() {
            if !inner.wipes.iter().any(|w| w.id == selected) {
                inner.config.selected_wipe_id = None;
                true
            } else {
                false
            }
        } else {
            false
        }
    };
    if cleared_selection {
        core.persist_config();
    }
    core.emit_state(app);
    Ok(())
}

fn discover_monitors(app: &AppHandle) -> Vec<MonitorInfo> {
    let primary = app.primary_monitor().ok().flatten();
    let primary_pos = primary.as_ref().map(|m| (m.position().x, m.position().y));
    let Ok(list) = app.available_monitors() else {
        return Vec::new();
    };
    list.into_iter()
        .enumerate()
        .map(|(idx, m)| {
            let pos = m.position();
            let size = m.size();
            let is_primary = primary_pos == Some((pos.x, pos.y));
            let raw_name = m
                .name()
                .cloned()
                .unwrap_or_else(|| format!("Monitor {}", idx + 1));
            let id = format!("{raw_name}:{}:{}", pos.x, pos.y);
            let label = if is_primary {
                format!("{raw_name} ({}x{}, Primary)", size.width, size.height)
            } else {
                format!("{raw_name} ({}x{})", size.width, size.height)
            };
            MonitorInfo {
                id,
                label,
                x: pos.x,
                y: pos.y,
                width: size.width,
                height: size.height,
                is_primary,
            }
        })
        .collect()
}

fn apply_overlay_position(app: &AppHandle, layer_shell: bool, x: i32, y: i32) {
    #[cfg(target_os = "linux")]
    if layer_shell {
        let app_clone = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(overlay) = app_clone.get_webview_window("overlay") {
                wayland_layer::set_overlay_margins(&overlay, x, y);
            }
        });
        return;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = layer_shell;

    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(x, y)));
    }
}

fn position_toast_window(
    app: &AppHandle,
    preferred_monitor_id: Option<&str>,
    toast_count: usize,
    action_rows: usize,
    toast_layer_shell: bool,
) {
    let Some(win) = app.get_webview_window("toasts") else {
        return;
    };
    let count = toast_count.clamp(1, 4) as f64;
    let logical_w = 360.0_f64;
    let logical_h = count * 98.0 + (action_rows as f64) * 34.0 + 16.0;
    let _ = win.set_size(tauri::Size::Logical(tauri::LogicalSize::new(
        logical_w, logical_h,
    )));

    #[cfg(target_os = "linux")]
    if toast_layer_shell {
        let app_clone = app.clone();
        let mon_id = preferred_monitor_id.map(|s| s.to_string());
        let w = logical_w.round() as i32;
        let h = logical_h.round() as i32;
        let _ = app.run_on_main_thread(move || {
            if let Some(toast_win) = app_clone.get_webview_window("toasts") {
                wayland_layer::set_window_monitor(&toast_win, mon_id.as_deref());
                wayland_layer::set_layer_size(&toast_win, w, h);
            }
        });
        return;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = toast_layer_shell;

    // On GTK3/Linux X11 (and some WMs), `set_size` is ignored while `resizable == false`.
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
        let margin_y = (56.0 * scale).round() as i32;
        let pos = m.position();
        let size = m.size();
        let x = pos.x + size.width as i32 - win_w - margin_x;
        let y = pos.y + size.height as i32 - win_h - margin_y;
        let _ = win.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(
            x.max(pos.x),
            y.max(pos.y),
        )));
    }
}

fn compute_default_overlay_logical_size(config: &PersistedConfig) -> (f64, f64) {
    let scale = config.overlay_scale.clamp(0.5, 2.0) as f64;
    let has_header = config.overlay_show_tracked
        || config.overlay_show_server_pop
        || config.overlay_show_bm_premium;
    let has_any = has_header || config.overlay_feed_enabled;

    let base_width: f64 = if config.overlay_feed_enabled {
        320.0
    } else if !has_any {
        210.0
    } else {
        let mut w: f64 = 38.0;
        if config.overlay_show_tracked {
            w += 145.0;
        }
        if config.overlay_show_server_pop {
            w += 72.0;
        }
        if config.overlay_show_bm_premium {
            w += 68.0;
        }
        w.max(120.0)
    };

    let slots = config.overlay_feed_slots.clamp(1, 10) as f64;
    let base_height: f64 = if !has_any {
        38.0
    } else {
        let header_h: f64 = if has_header { 40.0 } else { 0.0 };
        let feed_h: f64 = if config.overlay_feed_enabled {
            (if has_header { 10.0 } else { 12.0 }) + (slots * 25.0)
        } else {
            0.0
        };
        (header_h + feed_h).max(38.0)
    };

    let width = (base_width * scale).round().max(100.0);
    let height = (base_height * scale).round().max(24.0);
    (width, height)
}

fn active_monitor_bounds(monitors: &[MonitorInfo], selected_id: Option<&str>) -> (i32, i32, i32, i32) {
    let chosen = selected_id
        .and_then(|id| monitors.iter().find(|m| m.id == id))
        .or_else(|| monitors.iter().find(|m| m.is_primary))
        .or_else(|| monitors.first());
    match chosen {
        Some(m) => (m.x, m.y, m.width as i32, m.height as i32),
        None => (0, 0, 1920, 1080),
    }
}

fn compute_overlay_pos_pct(
    config: &PersistedConfig,
    monitors: &[MonitorInfo],
    layer_shell: bool,
) -> (f32, f32) {
    let (mx, my, mw, mh) = active_monitor_bounds(monitors, config.overlay_monitor_id.as_deref());
    let (def_w, def_h) = compute_default_overlay_logical_size(config);
    let ow = config.overlay_width.map(|w| w as i32).unwrap_or(def_w.round() as i32);
    let oh = config.overlay_height.map(|h| h as i32).unwrap_or(def_h.round() as i32);
    let span_x = (mw - ow - 24).max(1) as f32;
    let span_y = (mh - oh - 24).max(1) as f32;
    let rel_x = if layer_shell {
        (config.overlay_x.unwrap_or(24) - 12) as f32
    } else {
        (config.overlay_x.unwrap_or(mx + 24) - mx - 12) as f32
    };
    let rel_y = if layer_shell {
        (config.overlay_y.unwrap_or(24) - 12) as f32
    } else {
        (config.overlay_y.unwrap_or(my + 24) - my - 12) as f32
    };
    ((rel_x / span_x).clamp(0.0, 1.0), (rel_y / span_y).clamp(0.0, 1.0))
}

fn overlay_unlock_strip_height(config: &PersistedConfig) -> f64 {
    if config.overlay_locked {
        0.0
    } else {
        (24.0 * config.overlay_scale.clamp(0.5, 2.0) as f64).round()
    }
}

fn apply_overlay_size_from_config(
    app: &AppHandle,
    config: &PersistedConfig,
    layer_shell: bool,
) {
    let Some(overlay) = app.get_webview_window("overlay") else {
        return;
    };
    let (def_w, def_h) = compute_default_overlay_logical_size(config);
    let extra_h = overlay_unlock_strip_height(config);

    #[cfg(target_os = "linux")]
    if layer_shell {
        let w = config
            .overlay_width
            .map(|v| v.max(100) as i32)
            .unwrap_or(def_w.round() as i32);
        let base_h = config
            .overlay_height
            .map(|v| v.max(38) as i32)
            .unwrap_or(def_h.round() as i32);
        let h = base_h + extra_h as i32;
        let app_clone = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(ov) = app_clone.get_webview_window("overlay") {
                wayland_layer::set_layer_size(&ov, w, h);
            }
        });
        return;
    }

    let was_locked = config.overlay_locked;
    if was_locked {
        // GTK3/Linux can ignore programmatic resizes while `resizable == false`.
        let _ = overlay.set_resizable(true);
    }

    if let (Some(w), Some(h)) = (config.overlay_width, config.overlay_height) {
        let target_h = h.max(38) + extra_h as u32;
        if layer_shell {
            let _ = overlay.set_size(tauri::Size::Logical(tauri::LogicalSize::new(
                (w.max(100)) as f64,
                target_h as f64,
            )));
        } else {
            let _ = overlay.set_size(tauri::Size::Physical(tauri::PhysicalSize::new(
                w.max(100),
                target_h,
            )));
        }
    } else {
        let _ = overlay.set_size(tauri::Size::Logical(tauri::LogicalSize::new(
            def_w,
            def_h + extra_h,
        )));
    }

    if was_locked {
        let _ = overlay.set_resizable(false);
    }
}

fn sync_overlay_window(app: &AppHandle, visible: bool, locked: bool, layer_shell: bool) {
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.set_resizable(!locked);
        if visible {
            let _ = overlay.set_always_on_top(true);
            let _ = overlay.set_visible_on_all_workspaces(true);
            let _ = overlay.show();
            #[cfg(target_os = "linux")]
            if layer_shell {
                let app_now = app.clone();
                let _ = app.run_on_main_thread(move || {
                    if let Some(ov) = app_now.get_webview_window("overlay") {
                        wayland_layer::set_click_through(&ov, locked);
                    }
                });
                let app_later = app.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    let app_cb = app_later.clone();
                    let _ = app_later.run_on_main_thread(move || {
                        if let Some(ov) = app_cb.get_webview_window("overlay") {
                            if ov.is_visible().unwrap_or(false) {
                                wayland_layer::set_click_through(&ov, locked);
                            }
                        }
                    });
                });
                return;
            }
            #[cfg(not(target_os = "linux"))]
            let _ = layer_shell;

            // On Linux GTK3/tao, `set_ignore_cursor_events(true)` panics if called
            // before the GdkWindow is realized; defer briefly until after `show()`.
            let overlay_clone = overlay.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(120)).await;
                if overlay_clone.is_visible().unwrap_or(false) {
                    let _ = overlay_clone.set_always_on_top(true);
                    let _ = overlay_clone.set_visible_on_all_workspaces(true);
                    let _ = overlay_clone.set_ignore_cursor_events(locked);
                }
            });
        } else {
            #[cfg(target_os = "linux")]
            if layer_shell {
                let app_now = app.clone();
                let _ = app.run_on_main_thread(move || {
                    if let Some(ov) = app_now.get_webview_window("overlay") {
                        wayland_layer::set_click_through(&ov, false);
                    }
                });
            }
            let _ = overlay.set_ignore_cursor_events(false);
            let _ = overlay.hide();
        }
    }
}

#[tauri::command]
fn get_state(core: State<'_, Arc<SharedCore>>) -> DesktopAppState {
    core.snapshot()
}

fn open_external_url(app: &AppHandle, url: &str) -> Result<(), String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("Refusing to open non-HTTP URL".to_string());
    }

    #[cfg(target_os = "linux")]
    {
        use std::path::Path;
        use std::process::{Command, Stdio};

        let appdir = std::env::var("APPDIR").ok();
        let sanitize_colon_list = |var_name: &str| -> Option<String> {
            let val = std::env::var(var_name).ok()?;
            let cleaned: Vec<&str> = val
                .split(':')
                .filter(|seg| {
                    !seg.is_empty()
                        && !seg.contains("/.mount_")
                        && appdir
                            .as_deref()
                            .map(|dir| !seg.starts_with(dir))
                            .unwrap_or(true)
                })
                .collect();
            if cleaned.is_empty() {
                None
            } else {
                Some(cleaned.join(":"))
            }
        };

        let clean_path = sanitize_colon_list("PATH");
        let clean_xdg_data_dirs = sanitize_colon_list("XDG_DATA_DIRS");

        let try_spawn = |bin: &str, args: &[&str]| -> bool {
            let mut cmd = Command::new(bin);
            cmd.args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());

            // Strip AppImage runtime overrides so host xdg-open/browsers do not
            // load bundled AppImage libraries and crash silently.
            for var in [
                "LD_LIBRARY_PATH",
                "LD_PRELOAD",
                "APPIMAGE",
                "APPDIR",
                "ARGV0",
                "OWD",
                "GIO_MODULE_DIR",
                "GSETTINGS_SCHEMA_DIR",
                "GTK_PATH",
                "GTK_EXE_PREFIX",
                "GTK_DATA_PREFIX",
                "GTK_IM_MODULE_FILE",
                "GDK_PIXBUF_MODULE_FILE",
                "QT_PLUGIN_PATH",
                "QML2_IMPORT_PATH",
                "PYTHONPATH",
                "PYTHONHOME",
            ] {
                cmd.env_remove(var);
            }
            if let Some(ref p) = clean_path {
                cmd.env("PATH", p);
            }
            if let Some(ref dirs) = clean_xdg_data_dirs {
                cmd.env("XDG_DATA_DIRS", dirs);
            } else {
                cmd.env_remove("XDG_DATA_DIRS");
            }
            cmd.spawn().is_ok()
        };

        if Path::new("/usr/bin/xdg-open").exists() && try_spawn("/usr/bin/xdg-open", &[url]) {
            return Ok(());
        }
        if try_spawn("xdg-open", &[url]) {
            return Ok(());
        }
        if Path::new("/usr/bin/gio").exists() && try_spawn("/usr/bin/gio", &["open", url]) {
            return Ok(());
        }
    }

    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| format!("Could not open browser: {e}"))
}

#[tauri::command]
fn cancel_sign_in(app: AppHandle, core: State<'_, Arc<SharedCore>>) {
    {
        let mut inner = core.lock_inner();
        if let Some(tx) = inner.sign_in_cancel.take() {
            let _ = tx.send(true);
        }
        inner.pending_auth_url = None;
    }
    core.emit_state(&app);
}

#[tauri::command]
async fn sign_in(app: AppHandle, core: State<'_, Arc<SharedCore>>) -> Result<(), String> {
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    {
        let mut inner = core.lock_inner();
        if let Some(prev) = inner.sign_in_cancel.replace(cancel_tx) {
            let _ = prev.send(true);
        }
        inner.pending_auth_url = None;
    }

    let app_for_open = app.clone();
    let core_for_open = Arc::clone(core.inner());
    let sign_in_res = run_pkce_sign_in(&core.http, cancel_rx, move |url| {
        {
            let mut inner = core_for_open.lock_inner();
            inner.pending_auth_url = Some(url.to_string());
        }
        core_for_open.emit_state(&app_for_open);
        // Best-effort open; if no browser launcher exists, the Copy Sign-In Link
        // fallback remains available in the UI while the loopback listener waits.
        let _ = open_external_url(&app_for_open, url);
        Ok(())
    })
    .await;

    {
        let mut inner = core.lock_inner();
        inner.pending_auth_url = None;
        inner.sign_in_cancel = None;
    }

    let (credential, access) = match sign_in_res {
        Ok(pair) => pair,
        Err(err) => {
            core.emit_state(&app);
            return Err(err);
        }
    };

    // Persist in OS keychain off the async worker pool with a bounded timeout so a
    // locked/unresponsive Linux secret service falls back to session-only sign-in.
    let keyring_note = match tokio::time::timeout(
        Duration::from_secs(5),
        save_credential_async(credential.clone()),
    )
    .await
    {
        Ok(Ok(())) => None,
        Ok(Err(msg)) => Some(format!("Session-only sign-in ({msg})")),
        Err(_) => Some("Session-only sign-in (OS keyring timed out)".to_string()),
    };

    {
        let mut inner = core.lock_inner();
        inner.credential = Some(credential);
        inner.access_token = Some(access);
        inner.status_message = keyring_note;
    }
    let shared = Arc::clone(core.inner());
    let _ = fetch_wipes_internal(&app, &shared).await;
    shared.restart_stream(&app);
    shared.emit_state(&app);
    Ok(())
}

#[tauri::command]
async fn sign_out(app: AppHandle, core: State<'_, Arc<SharedCore>>) -> Result<(), String> {
    core.stop_stream();
    core.siren.silence();
    let cred = {
        let mut inner = core.lock_inner();
        inner.access_token = None;
        inner.wipes.clear();
        inner.trackers.clear();
        inner.recent_feed.clear();
        inner.server_players = None;
        inner.server_max_players = None;
        inner.server_hidden_players = None;
        inner.active_raid_banner = None;
        inner.connection_status = ConnectionStatus::SignedOut;
        inner.status_message = None;
        inner.credential.take()
    };
    clear_saved_credential_async().await;
    if let Some(c) = cred {
        sign_out_remote(&core.http, &c).await;
    }
    core.clear_all_toasts(&app);
    let layer_shell = core.lock_inner().overlay_layer_shell;
    sync_overlay_window(&app, false, true, layer_shell);
    core.emit_state(&app);
    Ok(())
}

#[tauri::command]
async fn refresh_wipes(app: AppHandle, core: State<'_, Arc<SharedCore>>) -> Result<(), String> {
    let shared = Arc::clone(core.inner());
    fetch_wipes_internal(&app, &shared).await
}

#[tauri::command]
fn select_wipe(app: AppHandle, core: State<'_, Arc<SharedCore>>, wipe_id: Option<String>) {
    {
        let mut inner = core.lock_inner();
        inner.config.selected_wipe_id = wipe_id;
        inner.active_raid_banner = None;
    }
    let shared = Arc::clone(core.inner());
    shared.persist_config();
    shared.restart_stream(&app);
    let snap = shared.snapshot();
    sync_overlay_window(
        &app,
        snap.signed_in && snap.selected_wipe_id.is_some() && snap.overlay_visible,
        snap.overlay_locked,
        snap.overlay_layer_shell,
    );
    shared.emit_state(&app);
}

#[tauri::command]
fn set_tracker_prefs(
    app: AppHandle,
    core: State<'_, Arc<SharedCore>>,
    tracker_id: String,
    prefs: TrackerAlertPrefs,
) {
    let updated = {
        let mut inner = core.lock_inner();
        if let Some(wipe_id) = inner.config.selected_wipe_id.clone() {
            let map: &mut HashMap<String, TrackerAlertPrefs> = inner
                .config
                .tracker_prefs_by_wipe
                .entry(wipe_id)
                .or_default();
            map.insert(tracker_id, prefs);
            true
        } else {
            false
        }
    };
    if updated {
        core.inner().persist_config();
    }
    core.emit_state(&app);
}

#[tauri::command]
fn set_raid_alarm_config(
    app: AppHandle,
    core: State<'_, Arc<SharedCore>>,
    enabled: bool,
    volume: f32,
    sound: RaidAlarmSound,
) {
    {
        let mut inner = core.lock_inner();
        inner.config.raid_alarm_enabled = enabled;
        inner.config.raid_siren_volume = volume.clamp(0.05, 1.0);
        inner.config.raid_alarm_sound = sound;
    }
    core.inner().persist_config();
    core.emit_state(&app);
}

#[tauri::command]
fn preview_raid_sound(app: AppHandle, core: State<'_, Arc<SharedCore>>) {
    let (sound, volume) = {
        let inner = core.lock_inner();
        (inner.config.raid_alarm_sound, inner.config.raid_siren_volume)
    };
    core.siren.play_raid_siren(sound, volume);
    core.emit_state(&app);
}

#[tauri::command]
fn test_raid_alarm(app: AppHandle, core: State<'_, Arc<SharedCore>>) {
    let (sound, volume) = {
        let inner = core.lock_inner();
        (inner.config.raid_alarm_sound, inner.config.raid_siren_volume)
    };
    core.inner().notify(
        &app,
        ToastKind::RaidAlarm,
        "Test Raid Alarm",
        "Testing RustWatch Desktop raid alarm siren and critical alert.",
        None,
        true,
    );
    core.siren.play_raid_siren(sound, volume);
    core.emit_state(&app);
}

#[tauri::command]
fn test_notification(app: AppHandle, core: State<'_, Arc<SharedCore>>) {
    core.inner().notify(
        &app,
        ToastKind::Online,
        "Player Came Online",
        "3/6 online",
        Some("Sample Tracker".to_string()),
        false,
    );
}

#[tauri::command]
fn set_notification_style(
    app: AppHandle,
    core: State<'_, Arc<SharedCore>>,
    use_custom_toasts: bool,
) {
    {
        let mut inner = core.lock_inner();
        inner.config.use_custom_toasts = use_custom_toasts;
    }
    core.inner().persist_config();
    if !use_custom_toasts {
        core.clear_all_toasts(&app);
    }
    core.emit_state(&app);
}

#[tauri::command]
fn set_toast_duration(app: AppHandle, core: State<'_, Arc<SharedCore>>, seconds: u8) {
    {
        let mut inner = core.lock_inner();
        inner.config.toast_duration_secs = seconds.clamp(3, 30);
    }
    core.inner().persist_config();
    core.emit_state(&app);
}

#[tauri::command]
fn get_toasts(core: State<'_, Arc<SharedCore>>) -> Vec<DesktopToast> {
    core.lock_inner().toasts.clone()
}

#[tauri::command]
fn dismiss_toast(app: AppHandle, core: State<'_, Arc<SharedCore>>, toast_id: u64) {
    core.dismiss_toast_by_id(&app, toast_id);
}

#[tauri::command]
fn silence_raid_alarm(app: AppHandle, core: State<'_, Arc<SharedCore>>) {
    core.siren.silence();
    {
        let mut inner = core.lock_inner();
        inner.active_raid_banner = None;
    }
    core.clear_critical_toasts(&app);
    core.emit_state(&app);
}

#[tauri::command]
fn set_notifications_paused(app: AppHandle, core: State<'_, Arc<SharedCore>>, paused: bool) {
    {
        let mut inner = core.lock_inner();
        inner.config.notifications_paused = paused;
    }
    core.inner().persist_config();
    if let Some(item) = app.try_state::<CheckMenuItem<tauri::Wry>>() {
        let _ = item.set_checked(paused);
    }
    core.emit_state(&app);
}

#[tauri::command]
fn set_overlay_visible(app: AppHandle, core: State<'_, Arc<SharedCore>>, visible: bool) {
    let (locked, layer_shell) = {
        let mut inner = core.lock_inner();
        inner.config.overlay_visible = visible;
        (inner.config.overlay_locked, inner.overlay_layer_shell)
    };
    core.inner().persist_config();
    sync_overlay_window(&app, visible, locked, layer_shell);
    core.emit_state(&app);
}

#[tauri::command]
fn set_overlay_locked(app: AppHandle, core: State<'_, Arc<SharedCore>>, locked: bool) {
    let (visible, layer_shell, config_snapshot) = {
        let mut inner = core.lock_inner();
        inner.config.overlay_locked = locked;
        (
            inner.config.overlay_visible,
            inner.overlay_layer_shell,
            inner.config.clone(),
        )
    };
    core.inner().persist_config();
    core.emit_state(&app);
    sync_overlay_window(&app, visible, locked, layer_shell);
    if visible {
        apply_overlay_size_from_config(&app, &config_snapshot, layer_shell);
    }
}

#[tauri::command]
fn set_overlay_opacity(
    app: AppHandle,
    core: State<'_, Arc<SharedCore>>,
    opacity: f32,
    text_opacity: f32,
) {
    let (clamped_opacity, opaque_backdrop) = {
        let mut inner = core.lock_inner();
        inner.config.overlay_opacity = opacity.clamp(0.0, 1.0);
        inner.config.overlay_text_opacity = text_opacity.clamp(0.2, 1.0);
        (inner.config.overlay_opacity, inner.overlay_opaque_backdrop)
    };
    #[cfg(target_os = "linux")]
    if opaque_backdrop {
        let app_clone = app.clone();
        let win_alpha = clamped_opacity.clamp(0.25, 1.0) as f64;
        let _ = app.run_on_main_thread(move || {
            if let Some(ov) = app_clone.get_webview_window("overlay") {
                wayland_layer::set_window_opacity(&ov, win_alpha);
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (clamped_opacity, opaque_backdrop);
    core.inner().persist_config();
    core.emit_state(&app);
}

#[tauri::command]
fn set_overlay_scale(app: AppHandle, core: State<'_, Arc<SharedCore>>, scale: f32) {
    let (config_snapshot, layer_shell) = {
        let mut inner = core.lock_inner();
        inner.config.overlay_scale = scale.clamp(0.5, 2.0);
        inner.config.overlay_width = None;
        inner.config.overlay_height = None;
        (inner.config.clone(), inner.overlay_layer_shell)
    };
    apply_overlay_size_from_config(&app, &config_snapshot, layer_shell);
    core.inner().persist_config();
    core.emit_state(&app);
}

#[tauri::command]
fn set_overlay_content(
    app: AppHandle,
    core: State<'_, Arc<SharedCore>>,
    show_tracked: bool,
    show_server_pop: bool,
    show_bm_premium: bool,
    feed_enabled: bool,
    feed_slots: u8,
) {
    let (config_snapshot, layer_shell) = {
        let mut inner = core.lock_inner();
        inner.config.overlay_show_tracked = show_tracked;
        inner.config.overlay_show_server_pop = show_server_pop;
        inner.config.overlay_show_bm_premium = show_bm_premium;
        inner.config.overlay_feed_enabled = feed_enabled;
        inner.config.overlay_feed_slots = feed_slots.clamp(1, 10);
        // Reset saved manual dimensions so the window fits the newly selected content cleanly.
        inner.config.overlay_width = None;
        inner.config.overlay_height = None;
        (inner.config.clone(), inner.overlay_layer_shell)
    };
    apply_overlay_size_from_config(&app, &config_snapshot, layer_shell);
    core.inner().persist_config();
    core.emit_state(&app);
}

#[tauri::command]
fn refresh_monitors(app: AppHandle, core: State<'_, Arc<SharedCore>>) {
    let monitors = discover_monitors(&app);
    {
        let mut inner = core.lock_inner();
        inner.monitors = monitors;
    }
    core.emit_state(&app);
}

#[tauri::command]
fn set_overlay_monitor(app: AppHandle, core: State<'_, Arc<SharedCore>>, monitor_id: String) {
    let monitors = discover_monitors(&app);
    let target = monitors.iter().find(|m| m.id == monitor_id).cloned();
    let (layer_shell, next_pos) = {
        let mut inner = core.lock_inner();
        inner.monitors = monitors;
        let ls = inner.overlay_layer_shell;
        let pos = if let Some(m) = &target {
            inner.config.overlay_monitor_id = Some(m.id.clone());
            if ls {
                inner.config.overlay_x = Some(24);
                inner.config.overlay_y = Some(24);
                Some((24, 24))
            } else {
                let x = m.x + 24;
                let y = m.y + 24;
                inner.config.overlay_x = Some(x);
                inner.config.overlay_y = Some(y);
                Some((x, y))
            }
        } else {
            None
        };
        (ls, pos)
    };
    if let (Some(m), Some((x, y))) = (target, next_pos) {
        core.inner().persist_config();
        #[cfg(target_os = "linux")]
        if layer_shell {
            let app_clone = app.clone();
            let mon_id = m.id.clone();
            let _ = app.run_on_main_thread(move || {
                if let Some(overlay) = app_clone.get_webview_window("overlay") {
                    wayland_layer::set_window_monitor(&overlay, Some(&mon_id));
                    wayland_layer::set_overlay_margins(&overlay, x, y);
                }
            });
            core.emit_state(&app);
            return;
        }
        apply_overlay_position(&app, layer_shell, x, y);
    }
    core.emit_state(&app);
}

#[tauri::command]
async fn move_overlay_by(
    app: AppHandle,
    core: State<'_, Arc<SharedCore>>,
    dx: i32,
    dy: i32,
) -> Result<(), String> {
    let layer_shell = {
        let inner = core.lock_inner();
        inner.overlay_layer_shell && !inner.config.overlay_locked
    };
    if !layer_shell {
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        let core_clone = Arc::clone(core.inner());
        let app_clone = app.clone();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let _ = app.run_on_main_thread(move || {
            if let Some(overlay) = app_clone.get_webview_window("overlay") {
                let (preferred_monitor_id, cur_x, cur_y, win_w, win_h) = {
                    let inner = core_clone.lock_inner();
                    let (def_w, def_h) = compute_default_overlay_logical_size(&inner.config);
                    let ow = inner
                        .config
                        .overlay_width
                        .map(|w| w as i32)
                        .unwrap_or(def_w.round() as i32);
                    let oh = inner
                        .config
                        .overlay_height
                        .map(|h| h as i32)
                        .unwrap_or(def_h.round() as i32);
                    (
                        inner.config.overlay_monitor_id.clone(),
                        inner.config.overlay_x.unwrap_or(24),
                        inner.config.overlay_y.unwrap_or(24),
                        ow,
                        oh,
                    )
                };
                let (max_x, max_y) =
                    wayland_layer::monitor_logical_size(preferred_monitor_id.as_deref())
                        .map(|(mw, mh)| ((mw - win_w).max(0), (mh - win_h).max(0)))
                        .unwrap_or((3840, 2160));
                let next_x = (cur_x + dx).clamp(0, max_x);
                let next_y = (cur_y + dy).clamp(0, max_y);
                wayland_layer::set_overlay_margins(&overlay, next_x, next_y);
                {
                    let mut inner = core_clone.lock_inner();
                    inner.config.overlay_x = Some(next_x);
                    inner.config.overlay_y = Some(next_y);
                }
                core_clone.schedule_geometry_save();
                core_clone.emit_state(&app_clone);
            }
            let _ = tx.send(());
        });
        let _ = rx.await;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (app, dx, dy);
    Ok(())
}

#[tauri::command]
fn resize_overlay_by(app: AppHandle, core: State<'_, Arc<SharedCore>>, dw: i32, dh: i32) {
    let (layer_shell, base_w, base_h, extra_h) = {
        let inner = core.lock_inner();
        if !inner.overlay_layer_shell || inner.config.overlay_locked {
            return;
        }
        let (def_w, def_h) = compute_default_overlay_logical_size(&inner.config);
        (
            inner.overlay_layer_shell,
            inner
                .config
                .overlay_width
                .map(|w| w as i32)
                .unwrap_or(def_w.round() as i32),
            inner
                .config
                .overlay_height
                .map(|h| h as i32)
                .unwrap_or(def_h.round() as i32),
            overlay_unlock_strip_height(&inner.config) as i32,
        )
    };
    if !layer_shell {
        return;
    }

    let Some(_overlay) = app.get_webview_window("overlay") else {
        return;
    };
    let next_w = (base_w + dw).clamp(200, 720) as u32;
    let next_h = (base_h + dh).clamp(38, 900) as u32;
    let live_h = next_h as i32 + extra_h;
    #[cfg(target_os = "linux")]
    {
        let app_clone = app.clone();
        let w = next_w as i32;
        let _ = app.run_on_main_thread(move || {
            if let Some(ov) = app_clone.get_webview_window("overlay") {
                wayland_layer::set_layer_size(&ov, w, live_h);
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    let _ = _overlay.set_size(tauri::Size::Logical(tauri::LogicalSize::new(
        next_w as f64,
        live_h as f64,
    )));
    {
        let mut inner = core.lock_inner();
        inner.config.overlay_width = Some(next_w);
        inner.config.overlay_height = Some(next_h);
    }
    core.inner().schedule_geometry_save();
    core.emit_state(&app);
}

#[tauri::command]
fn set_overlay_position_pct(
    app: AppHandle,
    core: State<'_, Arc<SharedCore>>,
    x_pct: f32,
    y_pct: f32,
) {
    let x_pct = x_pct.clamp(0.0, 1.0);
    let y_pct = y_pct.clamp(0.0, 1.0);
    let (layer_shell, preferred_monitor_id, monitors, config_snapshot) = {
        let inner = core.lock_inner();
        (
            inner.overlay_layer_shell,
            inner.config.overlay_monitor_id.clone(),
            inner.monitors.clone(),
            inner.config.clone(),
        )
    };
    let (def_w, def_h) = compute_default_overlay_logical_size(&config_snapshot);
    let ow = config_snapshot
        .overlay_width
        .map(|w| w as i32)
        .unwrap_or(def_w.round() as i32);
    let oh = config_snapshot
        .overlay_height
        .map(|h| h as i32)
        .unwrap_or(def_h.round() as i32);

    #[cfg(target_os = "linux")]
    if layer_shell {
        let core_clone = Arc::clone(core.inner());
        let app_clone = app.clone();
        let _ = app.run_on_main_thread(move || {
            let Some(overlay) = app_clone.get_webview_window("overlay") else {
                return;
            };
            let (mw, mh) = wayland_layer::monitor_logical_size(preferred_monitor_id.as_deref())
                .unwrap_or_else(|| {
                    let (_, _, w, h) = active_monitor_bounds(&monitors, preferred_monitor_id.as_deref());
                    (w, h)
                });
            let next_x = 12 + (((mw - ow - 24).max(0) as f32) * x_pct).round() as i32;
            let next_y = 12 + (((mh - oh - 24).max(0) as f32) * y_pct).round() as i32;
            wayland_layer::set_overlay_margins(&overlay, next_x, next_y);
            {
                let mut inner = core_clone.lock_inner();
                inner.config.overlay_x = Some(next_x);
                inner.config.overlay_y = Some(next_y);
            }
            core_clone.schedule_geometry_save();
            core_clone.emit_state(&app_clone);
        });
        return;
    }

    let (mx, my, mw, mh) = active_monitor_bounds(&monitors, preferred_monitor_id.as_deref());
    let next_x = mx + 12 + (((mw - ow - 24).max(0) as f32) * x_pct).round() as i32;
    let next_y = my + 12 + (((mh - oh - 24).max(0) as f32) * y_pct).round() as i32;
    {
        let mut inner = core.lock_inner();
        inner.config.overlay_x = Some(next_x);
        inner.config.overlay_y = Some(next_y);
    }
    apply_overlay_position(&app, layer_shell, next_x, next_y);
    core.inner().schedule_geometry_save();
    core.emit_state(&app);
}

#[tauri::command]
fn set_overlay_width(app: AppHandle, core: State<'_, Arc<SharedCore>>, width: u32) {
    let clamped = width.clamp(200, 640);
    let (config_snapshot, layer_shell) = {
        let mut inner = core.lock_inner();
        let (_, def_h) = compute_default_overlay_logical_size(&inner.config);
        inner.config.overlay_width = Some(clamped);
        if inner.config.overlay_height.is_none() {
            inner.config.overlay_height = Some(def_h.round() as u32);
        }
        (inner.config.clone(), inner.overlay_layer_shell)
    };
    apply_overlay_size_from_config(&app, &config_snapshot, layer_shell);
    core.inner().persist_config();
    core.emit_state(&app);
}

#[tauri::command]
fn open_rustwatch_web(app: AppHandle) -> Result<(), String> {
    open_external_url(&app, base_url())
}

#[tauri::command]
async fn check_for_updates(app: AppHandle, core: State<'_, Arc<SharedCore>>) -> Result<(), String> {
    updater::check_for_updates_manual(app, Arc::clone(core.inner())).await;
    Ok(())
}

#[tauri::command]
fn restart_to_update(app: AppHandle, core: State<'_, Arc<SharedCore>>) -> Result<(), String> {
    updater::restart_to_update(&app, core.inner())
}

#[tauri::command]
fn dismiss_update_error(app: AppHandle, core: State<'_, Arc<SharedCore>>) {
    updater::dismiss_update_error(&app, core.inner());
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let core = Arc::new(SharedCore::new());
    let startup_core = Arc::clone(&core);

    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
        }))
        .manage(core)
        .manage(updater::PendingUpdateStore::default())
        .invoke_handler(tauri::generate_handler![
            get_state,
            sign_in,
            cancel_sign_in,
            sign_out,
            refresh_wipes,
            select_wipe,
            set_tracker_prefs,
            set_raid_alarm_config,
            preview_raid_sound,
            test_raid_alarm,
            test_notification,
            set_notification_style,
            set_toast_duration,
            get_toasts,
            dismiss_toast,
            silence_raid_alarm,
            set_notifications_paused,
            set_overlay_visible,
            set_overlay_locked,
            set_overlay_opacity,
            set_overlay_scale,
            set_overlay_content,
            refresh_monitors,
            set_overlay_monitor,
            move_overlay_by,
            resize_overlay_by,
            set_overlay_position_pct,
            set_overlay_width,
            open_rustwatch_web,
            check_for_updates,
            restart_to_update,
            dismiss_update_error,
        ])
        .on_window_event(|window, event| {
            // Closing the settings window hides to the system tray so raid alarms
            // and login notifications keep running in the background.
            if window.label() == "main" || window.label() == "toasts" {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
            } else if window.label() == "overlay" {
                match event {
                    WindowEvent::Moved(pos) => {
                        let core = window.state::<Arc<SharedCore>>();
                        let updated = {
                            let mut inner = core.lock_inner();
                            if inner.overlay_layer_shell {
                                false
                            } else {
                                inner.config.overlay_x = Some(pos.x);
                                inner.config.overlay_y = Some(pos.y);
                                true
                            }
                        };
                        if updated {
                            core.inner().schedule_geometry_save();
                        }
                    }
                    WindowEvent::Resized(size) if size.width >= 80 && size.height >= 24 => {
                        let core = window.state::<Arc<SharedCore>>();
                        let updated = {
                            let mut inner = core.lock_inner();
                            if !inner.config.overlay_locked && !inner.overlay_layer_shell {
                                inner.config.overlay_width = Some(size.width);
                                inner.config.overlay_height = Some(size.height);
                                true
                            } else {
                                false
                            }
                        };
                        if updated {
                            core.inner().schedule_geometry_save();
                        }
                    }
                    _ => {}
                }
            }
        })
        .setup(move |app| {
            // If we just relaunched after a silent background auto-update, keep the
            // settings window hidden in the tray so we do not steal focus from the game.
            let hide_main_once = {
                let mut inner = startup_core.lock_inner();
                if inner.config.start_hidden_once {
                    inner.config.start_hidden_once = false;
                    true
                } else {
                    false
                }
            };
            if hide_main_once {
                startup_core.persist_config();
            }
            if hide_main_once {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.hide();
                }
            }

            if option_env!("RUSTWATCH_UPDATER_ENABLED").is_some() {
                app.handle()
                    .plugin(tauri_plugin_updater::Builder::new().build())?;
                updater::spawn_auto_updater(app.handle().clone(), Arc::clone(&startup_core));
            }

            let initial_paused = startup_core.lock_inner().config.notifications_paused;
            let show_item = MenuItem::with_id(app, "show", "Open Settings", true, None::<&str>)?;
            let pause_item = CheckMenuItemBuilder::with_id("pause_notifications", "Pause Notifications")
                .checked(initial_paused)
                .build(app)?;
            app.manage(pause_item.clone());
            let overlay_item = MenuItem::with_id(app, "toggle_overlay", "Toggle Overlay", true, None::<&str>)?;
            let web_item = MenuItem::with_id(app, "open_web", "Open RustWatch", true, None::<&str>)?;
            let update_item = MenuItem::with_id(
                app,
                "update_action",
                "Check for Updates",
                updater::updater_enabled(),
                None::<&str>,
            )?;
            app.manage(UpdateMenuItem(update_item.clone()));
            let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(
                app,
                &[
                    &show_item,
                    &pause_item,
                    &overlay_item,
                    &web_item,
                    &update_item,
                    &quit_item,
                ],
            )?;

            let mut tray_builder = TrayIconBuilder::with_id("rustwatch-tray")
                .tooltip("RustWatch Desktop")
                .menu(&menu)
                .show_menu_on_left_click(true)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => {
                        if let Some(win) = app.get_webview_window("main") {
                            let _ = win.show();
                            let _ = win.unminimize();
                            let _ = win.set_focus();
                        }
                    }
                    "pause_notifications" => {
                        let core = app.state::<Arc<SharedCore>>();
                        let paused = {
                            let mut inner = core.lock_inner();
                            inner.config.notifications_paused = !inner.config.notifications_paused;
                            inner.config.notifications_paused
                        };
                        core.inner().persist_config();
                        if let Some(item) = app.try_state::<CheckMenuItem<tauri::Wry>>() {
                            let _ = item.set_checked(paused);
                        }
                        core.emit_state(app);
                    }
                    "toggle_overlay" => {
                        let core = app.state::<Arc<SharedCore>>();
                        let (visible, locked, layer_shell) = {
                            let mut inner = core.lock_inner();
                            inner.config.overlay_visible = !inner.config.overlay_visible;
                            (
                                inner.config.overlay_visible,
                                inner.config.overlay_locked,
                                inner.overlay_layer_shell,
                            )
                        };
                        core.inner().persist_config();
                        sync_overlay_window(app, visible, locked, layer_shell);
                        core.emit_state(app);
                    }
                    "open_web" => {
                        let _ = open_external_url(app, base_url());
                    }
                    "update_action" => {
                        let core = app.state::<Arc<SharedCore>>();
                        if core.lock_inner().update.status == UpdateStatus::ReadyToRestart {
                            let _ = updater::restart_to_update(app, core.inner());
                        } else {
                            if let Some(win) = app.get_webview_window("main") {
                                let _ = win.show();
                                let _ = win.unminimize();
                                let _ = win.set_focus();
                            }
                            let app_clone = app.clone();
                            let core_clone = Arc::clone(core.inner());
                            tauri::async_runtime::spawn(async move {
                                updater::check_for_updates_manual(app_clone, core_clone).await;
                            });
                        }
                    }
                    "quit" => {
                        let core = app.state::<Arc<SharedCore>>();
                        core.save_config_sync();
                        core.stop_stream();
                        core.siren.silence();
                        app.exit(0);
                    }
                    _ => {}
                });
            if let Ok(icon) = tauri::image::Image::from_bytes(include_bytes!("../icons/32x32.png")) {
                tray_builder = tray_builder.icon(icon);
            } else if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            let tray = tray_builder.build(app)?;
            app.manage(tray);

            // Initialize native Wayland layer-shell (`Layer::Overlay`) on compositors
            // that support `zwlr_layer_shell_v1` (e.g. Pop!_OS COSMIC, KDE, Hyprland)
            // before either floating window is first shown.
            #[cfg(target_os = "linux")]
            let (overlay_layer_shell, toast_layer_shell, overlay_opaque_backdrop) = {
                let opaque_backdrop = wayland_layer::needs_window_opacity_workaround();
                let ov = app
                    .get_webview_window("overlay")
                    .map(|w| {
                        wayland_layer::disable_webkit_partial_damage(&w);
                        wayland_layer::attach_transparent_clear(&w);
                        let is_ls = wayland_layer::init_overlay(&w);
                        if opaque_backdrop {
                            let alpha = startup_core
                                .lock_inner()
                                .config
                                .overlay_opacity
                                .clamp(0.25, 1.0) as f64;
                            wayland_layer::set_window_opacity(&w, alpha);
                        }
                        is_ls
                    })
                    .unwrap_or(false);
                let ts = app
                    .get_webview_window("toasts")
                    .map(|w| {
                        wayland_layer::disable_webkit_partial_damage(&w);
                        wayland_layer::attach_transparent_clear(&w);
                        wayland_layer::init_toasts(&w)
                    })
                    .unwrap_or(false);
                (ov, ts, opaque_backdrop)
            };
            #[cfg(not(target_os = "linux"))]
            let (overlay_layer_shell, toast_layer_shell, overlay_opaque_backdrop) =
                (false, false, false);

            let monitors = discover_monitors(app.handle());
            let (saved_pos, config_snapshot) = {
                let mut inner = startup_core.lock_inner();
                inner.overlay_layer_shell = overlay_layer_shell;
                inner.toast_layer_shell = toast_layer_shell;
                inner.overlay_opaque_backdrop = overlay_opaque_backdrop;
                inner.monitors = monitors.clone();
                let pos = if overlay_layer_shell {
                    Some((
                        inner.config.overlay_x.unwrap_or(24).max(0),
                        inner.config.overlay_y.unwrap_or(24).max(0),
                    ))
                } else if let (Some(x), Some(y)) = (inner.config.overlay_x, inner.config.overlay_y) {
                    Some((x, y))
                } else if let Some(ref mid) = inner.config.overlay_monitor_id {
                    monitors.iter().find(|m| &m.id == mid).map(|m| (m.x + 24, m.y + 24))
                } else {
                    None
                };
                (pos, inner.config.clone())
            };
            #[cfg(target_os = "linux")]
            if overlay_layer_shell {
                if let Some(overlay) = app.get_webview_window("overlay") {
                    wayland_layer::set_window_monitor(
                        &overlay,
                        config_snapshot.overlay_monitor_id.as_deref(),
                    );
                }
            }
            #[cfg(target_os = "linux")]
            if toast_layer_shell {
                if let Some(toasts) = app.get_webview_window("toasts") {
                    wayland_layer::set_window_monitor(
                        &toasts,
                        config_snapshot.overlay_monitor_id.as_deref(),
                    );
                }
            }
            apply_overlay_size_from_config(app.handle(), &config_snapshot, overlay_layer_shell);
            if let Some((x, y)) = saved_pos {
                apply_overlay_position(app.handle(), overlay_layer_shell, x, y);
            }

            let handle = app.handle().clone();
            let boot_core = Arc::clone(&startup_core);
            tauri::async_runtime::spawn(async move {
                if boot_core.snapshot().signed_in {
                    let _ = fetch_wipes_internal(&handle, &boot_core).await;
                    boot_core.restart_stream(&handle);
                    let snap = boot_core.snapshot();
                    sync_overlay_window(
                        &handle,
                        snap.selected_wipe_id.is_some() && snap.overlay_visible,
                        snap.overlay_locked,
                        snap.overlay_layer_shell,
                    );
                }
            });

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running RustWatch Desktop");
}
