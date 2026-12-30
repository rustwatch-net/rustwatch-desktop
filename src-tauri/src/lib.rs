mod alerts;
mod auth;
mod platform;
mod state;
mod stream;
mod updater;

use alerts::{send_native_notification, validate_audio_file, SirenController};
use auth::{
    base_url, clear_saved_credential_async, load_saved_credential, refresh_access_token,
    run_pkce_sign_in, save_credential_async, sign_out_remote, AccessToken, RefreshError,
};
use platform::{active_monitor_bounds, PlatformCaps};
use reqwest::Client;
use serde::Deserialize;
use state::{
    compute_unique_online_count, ActiveAlarmBanner, ConnectionStatus, DesktopAppState,
    DesktopFeedEvent, DesktopToast, DesktopToastSnapshot, DesktopTracker, DesktopUpdateState,
    DesktopWipe, MonitorInfo, PendingInstanceSwitch, PersistedConfig, ToastCorner, ToastKind,
    TrackerAlertPrefs, UpdateStatus,
};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use stream::spawn_wipe_stream;
use tauri::menu::{CheckMenuItem, CheckMenuItemBuilder, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_clipboard_manager::ClipboardExt;

pub struct UpdateMenuItem(pub MenuItem<tauri::Wry>);

pub struct TrayMenuHandles {
    pub copy_connect: MenuItem<tauri::Wry>,
    pub silence_alarm: MenuItem<tauri::Wry>,
    pub pause_notifications: CheckMenuItem<tauri::Wry>,
    pub streamer_mode: CheckMenuItem<tauri::Wry>,
    pub lock_overlay: MenuItem<tauri::Wry>,
}

/// Process-wide OS environment setup invoked from `main.rs` before GTK/WebKit starts.
pub fn init_process_env() {
    platform::init_process_env();
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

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
    pub pending_instance_switch: Option<PendingInstanceSwitch>,
    pub update: DesktopUpdateState,
    pub caps: PlatformCaps,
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
    snooze_gen: AtomicU64,
    next_toast_id: AtomicU64,
}

impl SharedCore {
    fn new() -> Self {
        let mut config = PersistedConfig::load();
        if let Some(until) = config.notifications_snooze_until_ms {
            if until <= now_epoch_ms() {
                config.notifications_snooze_until_ms = None;
                config.notifications_paused = false;
            }
        }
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
            snooze_gen: AtomicU64::new(0),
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
                pending_instance_switch: None,
                update: DesktopUpdateState::initial(updater::updater_enabled()),
                caps: PlatformCaps::default(),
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

    pub fn save_config_sync(&self) {
        let _io_guard = self
            .save_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let snapshot = self.lock_inner().config.clone();
        snapshot.save();
    }

    pub fn persist_config(self: &Arc<Self>) {
        let core = Arc::clone(self);
        tauri::async_runtime::spawn_blocking(move || core.save_config_sync());
    }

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

    /// Checks whether notifications are currently paused/snoozed, automatically
    /// clearing an expired snooze window.
    pub fn is_notifications_paused_now(self: &Arc<Self>, app: &AppHandle) -> bool {
        let (paused, expired) = {
            let mut inner = self.lock_inner();
            if let Some(until) = inner.config.notifications_snooze_until_ms {
                if until <= now_epoch_ms() {
                    inner.config.notifications_snooze_until_ms = None;
                    inner.config.notifications_paused = false;
                    (false, true)
                } else {
                    (true, false)
                }
            } else {
                (inner.config.notifications_paused, false)
            }
        };
        if expired {
            self.persist_config();
            self.emit_state(app);
        }
        paused
    }

    pub fn start_snooze(self: &Arc<Self>, app: &AppHandle, minutes: u32) {
        let clamped_mins = minutes.clamp(5, 480) as u64;
        let until_ms = now_epoch_ms().saturating_add(clamped_mins * 60_000);
        {
            let mut inner = self.lock_inner();
            inner.config.notifications_paused = true;
            inner.config.notifications_snooze_until_ms = Some(until_ms);
        }
        self.persist_config();
        self.emit_state(app);
        self.schedule_snooze_resume(app, until_ms);
    }

    fn schedule_snooze_resume(self: &Arc<Self>, app: &AppHandle, until_ms: u64) {
        let my_gen = self.snooze_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let core = Arc::clone(self);
        let app_clone = app.clone();
        tauri::async_runtime::spawn(async move {
            let wait_ms = until_ms.saturating_sub(now_epoch_ms());
            if wait_ms > 0 {
                tokio::time::sleep(Duration::from_millis(wait_ms)).await;
            }
            if core.snooze_gen.load(Ordering::Acquire) != my_gen {
                return;
            }
            let cleared = {
                let mut inner = core.lock_inner();
                if inner.config.notifications_snooze_until_ms == Some(until_ms) {
                    inner.config.notifications_snooze_until_ms = None;
                    inner.config.notifications_paused = false;
                    true
                } else {
                    false
                }
            };
            if cleared {
                core.persist_config();
                core.emit_state(&app_clone);
            }
        });
    }

    pub fn active_server_connect(&self) -> Option<String> {
        let inner = self.lock_inner();
        let selected = inner.config.selected_wipe_id.as_deref()?;
        let wipe = inner.wipes.iter().find(|w| w.id == selected)?;
        let ip = wipe.server_ip.as_deref()?.trim();
        if ip.is_empty() {
            return None;
        }
        match wipe.server_port {
            Some(port) => Some(format!("client.connect {ip}:{port}")),
            None => Some(format!("client.connect {ip}")),
        }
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
        let raid_alarm_custom_missing = inner
            .config
            .raid_alarm_custom_path
            .as_deref()
            .map(|p| !Path::new(p).is_file())
            .unwrap_or(false);
        let tracker_sound_custom_missing = inner
            .config
            .tracker_sound_custom_path
            .as_deref()
            .map(|p| !Path::new(p).is_file())
            .unwrap_or(false);
        let (pos_x_pct, pos_y_pct) = compute_overlay_pos_pct(
            &inner.config,
            &inner.monitors,
            inner.caps.overlay_layer_shell,
        );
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
            raid_alarm_repeat: inner.config.raid_alarm_repeat,
            raid_alarm_custom_path: inner.config.raid_alarm_custom_path.clone(),
            raid_alarm_custom_missing,
            tracker_sound_enabled: inner.config.tracker_sound_enabled,
            tracker_sound_volume: inner.config.tracker_sound_volume,
            tracker_sound_custom_path: inner.config.tracker_sound_custom_path.clone(),
            tracker_sound_custom_missing,
            overlay_visible: inner.config.overlay_visible,
            overlay_locked: inner.config.overlay_locked,
            overlay_layer_shell: inner.caps.overlay_layer_shell,
            overlay_pos_x_pct: pos_x_pct,
            overlay_pos_y_pct: pos_y_pct,
            overlay_width_px: inner.config.overlay_width.unwrap_or_else(|| {
                compute_default_overlay_logical_size(&inner.config)
                    .0
                    .round() as u32
            }),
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
            notifications_snooze_until_ms: inner.config.notifications_snooze_until_ms,
            ban_alerts_enabled: inner.config.ban_alerts_enabled,
            streamer_mode: inner.config.streamer_mode,
            streamer_hide_overlay: inner.config.streamer_hide_overlay,
            streamer_hide_toasts: inner.config.streamer_hide_toasts,
            streamer_mask_names: inner.config.streamer_mask_names,
            streamer_mask_wipe: inner.config.streamer_mask_wipe,
            use_custom_toasts: inner.config.use_custom_toasts,
            toast_duration_secs: inner.config.toast_duration_secs,
            toast_condensed: inner.config.toast_condensed,
            toast_scale: inner.config.toast_scale,
            toast_corner: inner.config.toast_corner,
            toast_opacity: inner.config.toast_opacity,
            toast_text_opacity: inner.config.toast_text_opacity,
            toast_click_through: inner.config.toast_click_through,
            unique_online_count,
            server_players: inner.server_players,
            server_max_players: inner.server_max_players,
            server_hidden_players: inner.server_hidden_players,
            recent_feed: inner.recent_feed.clone(),
            active_raid_banner: inner.active_raid_banner.clone(),
            siren_playing: self.siren.is_playing(),
            autostart_enabled: platform::is_autostart_enabled(),
            pending_instance_switch: inner.pending_instance_switch.clone(),
            update: inner.update.clone(),
        }
    }

    pub fn toast_snapshot(&self) -> DesktopToastSnapshot {
        let inner = self.lock_inner();
        DesktopToastSnapshot {
            toasts: inner.toasts.clone(),
            condensed: inner.config.toast_condensed,
            scale: inner.config.toast_scale.clamp(0.7, 1.5),
            corner: inner.config.toast_corner,
            opacity: inner.config.toast_opacity.clamp(0.0, 1.0),
            text_opacity: inner.config.toast_text_opacity.clamp(0.2, 1.0),
            click_through: inner.config.toast_click_through,
        }
    }

    pub fn emit_state(&self, app: &AppHandle) {
        let snap = self.snapshot();
        sync_tray_menu(app, &snap, self.active_server_connect().is_some());
        let _ = app.emit("state_updated", snap);
    }

    fn effective_overlay_visible(&self) -> (bool, bool, PlatformCaps) {
        let inner = self.lock_inner();
        let hidden_by_streamer = inner.config.streamer_mode && inner.config.streamer_hide_overlay;
        let show = inner.credential.is_some()
            && inner.config.selected_wipe_id.is_some()
            && inner.config.overlay_visible
            && !hidden_by_streamer;
        (show, inner.config.overlay_locked, inner.caps)
    }

    fn sync_toast_window(&self, app: &AppHandle) {
        let (snap, preferred_monitor_id, caps) = {
            let inner = self.lock_inner();
            (
                DesktopToastSnapshot {
                    toasts: inner.toasts.clone(),
                    condensed: inner.config.toast_condensed,
                    scale: inner.config.toast_scale.clamp(0.7, 1.5),
                    corner: inner.config.toast_corner,
                    opacity: inner.config.toast_opacity.clamp(0.0, 1.0),
                    text_opacity: inner.config.toast_text_opacity.clamp(0.2, 1.0),
                    click_through: inner.config.toast_click_through,
                },
                inner.config.overlay_monitor_id.clone(),
                inner.caps,
            )
        };
        let _ = app.emit("toasts_updated", &snap);
        if snap.toasts.is_empty() {
            platform::set_toast_click_through(app, caps, false);
            if let Some(win) = app.get_webview_window("toasts") {
                let _ = win.hide();
            }
            return;
        }
        let (logical_w, logical_h) =
            compute_toast_window_size(&snap.toasts, snap.condensed, snap.scale);
        platform::position_toast_window(
            app,
            caps,
            preferred_monitor_id.as_deref(),
            logical_w,
            logical_h,
            snap.corner,
        );
        if let Some(win) = app.get_webview_window("toasts") {
            let _ = win.set_always_on_top(true);
            let _ = win.set_visible_on_all_workspaces(true);
            let _ = win.show();
        }
        // Keep interactive toasts (raid alarm Silence / update Restart Now) clickable
        // even when click-through notifications are enabled.
        let has_interactive = snap
            .toasts
            .iter()
            .any(|t| t.critical || t.kind == ToastKind::Update);
        platform::set_toast_click_through(app, caps, snap.click_through && !has_interactive);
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
        let (use_custom, toast_duration_secs, streamer_mode, hide_toasts, mask_names) = {
            let inner = self.lock_inner();
            (
                inner.config.use_custom_toasts,
                inner.config.toast_duration_secs,
                inner.config.streamer_mode,
                inner.config.streamer_hide_toasts,
                inner.config.streamer_mask_names,
            )
        };

        if streamer_mode && hide_toasts && !critical && kind != ToastKind::Update {
            return;
        }

        // Mask sensitive player, clan, tracker, and alarm names when configured in Streamer Mode.
        let (safe_title, safe_body, safe_tracker) = if streamer_mode && mask_names {
            match kind {
                ToastKind::Online => (
                    "Tracked Player Came Online".to_string(),
                    "Streamer Mode active".to_string(),
                    None,
                ),
                ToastKind::Offline => (
                    "Tracked Player Went Offline".to_string(),
                    "Streamer Mode active".to_string(),
                    None,
                ),
                ToastKind::Rename => (
                    "Tracked Player Renamed".to_string(),
                    "Streamer Mode active".to_string(),
                    None,
                ),
                ToastKind::Ban => (
                    "Wipe Player Banned".to_string(),
                    "Streamer Mode active".to_string(),
                    None,
                ),
                ToastKind::RaidAlarm => (
                    "Raid Alarm Triggered".to_string(),
                    "Streamer Mode active · Silence to stop audio on this device.".to_string(),
                    None,
                ),
                ToastKind::Update | ToastKind::Info => {
                    (title.to_string(), body.to_string(), tracker_name)
                }
            }
        } else {
            (title.to_string(), body.to_string(), tracker_name)
        };

        if !use_custom {
            send_native_notification(app, &safe_title, &safe_body, critical);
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
            title: safe_title,
            body: safe_body,
            tracker_name: safe_tracker,
            critical,
            duration_ms,
        };

        {
            let mut inner = self.lock_inner();
            inner.toasts.push(toast);
            while inner.toasts.len() > 4 {
                if let Some(pos) = inner.toasts.iter().position(|t| !t.critical) {
                    inner.toasts.remove(pos);
                } else {
                    inner.toasts.remove(0);
                }
            }
        }
        self.sync_toast_window(app);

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
        let changed = {
            let mut inner = self.lock_inner();
            let before = inner.toasts.len();
            inner.toasts.retain(|t| t.id != toast_id);
            inner.toasts.len() != before
        };
        if changed {
            self.sync_toast_window(app);
        }
    }

    pub fn clear_critical_toasts(&self, app: &AppHandle) {
        let changed = {
            let mut inner = self.lock_inner();
            let before = inner.toasts.len();
            inner.toasts.retain(|t| !t.critical);
            inner.toasts.len() != before
        };
        if changed {
            self.sync_toast_window(app);
        }
    }

    pub fn clear_all_toasts(&self, app: &AppHandle) {
        {
            let mut inner = self.lock_inner();
            inner.toasts.clear();
        }
        self.sync_toast_window(app);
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

fn sync_tray_menu(app: &AppHandle, snap: &DesktopAppState, has_connect: bool) {
    let Some(handles) = app.try_state::<TrayMenuHandles>() else {
        return;
    };
    let _ = handles.copy_connect.set_enabled(has_connect);
    let alarm_active = snap.siren_playing || snap.active_raid_banner.is_some();
    let _ = handles.silence_alarm.set_enabled(alarm_active);
    let _ = handles.pause_notifications.set_checked(snap.notifications_paused);
    let _ = handles.streamer_mode.set_checked(snap.streamer_mode);
    let overlay_can_lock = snap.signed_in
        && snap.selected_wipe_id.is_some()
        && snap.overlay_visible
        && !(snap.streamer_mode && snap.streamer_hide_overlay);
    let _ = handles.lock_overlay.set_enabled(overlay_can_lock);
    let _ = handles.lock_overlay.set_text(if snap.overlay_locked {
        "Unlock Overlay"
    } else {
        "Lock Overlay"
    });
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

fn compute_toast_window_size(toasts: &[DesktopToast], condensed: bool, scale: f32) -> (f64, f64) {
    let s = scale.clamp(0.7, 1.5) as f64;
    let count = toasts.len().clamp(1, 4) as f64;
    let action_rows = toasts
        .iter()
        .filter(|t| t.critical || t.kind == ToastKind::Update)
        .count() as f64;
    if condensed {
        let w = (360.0 * s).round();
        let h = ((count * 46.0 + action_rows * 30.0 + 16.0) * s).round();
        (w, h)
    } else {
        let w = (360.0 * s).round();
        let h = ((count * 98.0 + action_rows * 34.0 + 16.0) * s).round();
        (w, h)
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

fn compute_overlay_pos_pct(
    config: &PersistedConfig,
    monitors: &[MonitorInfo],
    layer_shell: bool,
) -> (f32, f32) {
    let (mx, my, mw, mh) = active_monitor_bounds(monitors, config.overlay_monitor_id.as_deref());
    let (def_w, def_h) = compute_default_overlay_logical_size(config);
    let ow = config
        .overlay_width
        .map(|w| w as i32)
        .unwrap_or(def_w.round() as i32);
    let oh = config
        .overlay_height
        .map(|h| h as i32)
        .unwrap_or(def_h.round() as i32);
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

fn apply_overlay_size_from_config(app: &AppHandle, config: &PersistedConfig, caps: PlatformCaps) {
    let (def_w, def_h) = compute_default_overlay_logical_size(config);
    let extra_h = overlay_unlock_strip_height(config);
    let (w, h, use_physical) = match (config.overlay_width, config.overlay_height) {
        (Some(w), Some(h)) => (w.max(100) as f64, h.max(38) as f64 + extra_h, true),
        (Some(w), None) => (w.max(100) as f64, def_h + extra_h, false),
        _ => (def_w, def_h + extra_h, false),
    };
    platform::set_overlay_size(app, caps, w, h, config.overlay_locked, use_physical);
}

// ── Tauri Commands ─────────────────────────────────────────────────────────

#[tauri::command]
fn get_state(core: State<'_, Arc<SharedCore>>) -> DesktopAppState {
    core.snapshot()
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
        let _ = platform::open_external_url(&app_for_open, url);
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
    let (cred, caps) = {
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
        (inner.credential.take(), inner.caps)
    };
    clear_saved_credential_async().await;
    if let Some(c) = cred {
        sign_out_remote(&core.http, &c).await;
    }
    core.clear_all_toasts(&app);
    platform::sync_overlay_window(&app, caps, false, true);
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
    let (show, locked, caps) = shared.effective_overlay_visible();
    platform::sync_overlay_window(&app, caps, show, locked);
    shared.emit_state(&app);
}

#[tauri::command]
fn copy_server_connect(app: AppHandle, core: State<'_, Arc<SharedCore>>) -> Result<String, String> {
    let cmd = core
        .active_server_connect()
        .ok_or_else(|| "No server IP available for the selected wipe.".to_string())?;
    app.clipboard()
        .write_text(cmd.clone())
        .map_err(|e| format!("Could not copy to clipboard: {e}"))?;
    Ok(cmd)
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
    repeat: bool,
) {
    {
        let mut inner = core.lock_inner();
        inner.config.raid_alarm_enabled = enabled;
        inner.config.raid_siren_volume = volume.clamp(0.05, 1.0);
        inner.config.raid_alarm_repeat = repeat;
    }
    core.inner().persist_config();
    core.emit_state(&app);
}

#[tauri::command]
async fn pick_raid_alarm_sound(
    app: AppHandle,
    core: State<'_, Arc<SharedCore>>,
) -> Result<Option<String>, String> {
    let Some(path) = platform::pick_audio_file().await else {
        return Ok(None);
    };
    validate_audio_file(&path)?;
    {
        let mut inner = core.lock_inner();
        inner.config.raid_alarm_custom_path = Some(path.clone());
    }
    core.inner().persist_config();
    core.emit_state(&app);
    Ok(Some(path))
}

#[tauri::command]
fn clear_raid_alarm_custom_sound(app: AppHandle, core: State<'_, Arc<SharedCore>>) {
    {
        let mut inner = core.lock_inner();
        inner.config.raid_alarm_custom_path = None;
    }
    core.inner().persist_config();
    core.emit_state(&app);
}

#[tauri::command]
fn preview_raid_sound(app: AppHandle, core: State<'_, Arc<SharedCore>>) {
    let (custom_path, volume) = {
        let inner = core.lock_inner();
        (
            inner.config.raid_alarm_custom_path.clone(),
            inner.config.raid_siren_volume,
        )
    };
    core.siren.play_raid_siren(custom_path, volume, false);
    core.emit_state(&app);
}

#[tauri::command]
fn test_raid_alarm(app: AppHandle, core: State<'_, Arc<SharedCore>>) {
    let (custom_path, volume, repeat) = {
        let inner = core.lock_inner();
        (
            inner.config.raid_alarm_custom_path.clone(),
            inner.config.raid_siren_volume,
            inner.config.raid_alarm_repeat,
        )
    };
    core.inner().notify(
        &app,
        ToastKind::RaidAlarm,
        "Test Raid Alarm",
        "Testing RustWatch Desktop raid alarm siren and critical alert.",
        None,
        true,
    );
    core.siren.play_raid_siren(custom_path, volume, repeat);
    core.emit_state(&app);
}

#[tauri::command]
fn set_tracker_sound_config(
    app: AppHandle,
    core: State<'_, Arc<SharedCore>>,
    enabled: bool,
    volume: f32,
) {
    {
        let mut inner = core.lock_inner();
        inner.config.tracker_sound_enabled = enabled;
        inner.config.tracker_sound_volume = volume.clamp(0.05, 1.0);
    }
    core.inner().persist_config();
    core.emit_state(&app);
}

#[tauri::command]
async fn pick_tracker_sound(
    app: AppHandle,
    core: State<'_, Arc<SharedCore>>,
) -> Result<Option<String>, String> {
    let Some(path) = platform::pick_audio_file().await else {
        return Ok(None);
    };
    validate_audio_file(&path)?;
    {
        let mut inner = core.lock_inner();
        inner.config.tracker_sound_custom_path = Some(path.clone());
    }
    core.inner().persist_config();
    core.emit_state(&app);
    Ok(Some(path))
}

#[tauri::command]
fn clear_tracker_sound_custom(app: AppHandle, core: State<'_, Arc<SharedCore>>) {
    {
        let mut inner = core.lock_inner();
        inner.config.tracker_sound_custom_path = None;
    }
    core.inner().persist_config();
    core.emit_state(&app);
}

#[tauri::command]
fn preview_tracker_sound(core: State<'_, Arc<SharedCore>>) {
    let (custom_path, volume) = {
        let inner = core.lock_inner();
        (
            inner.config.tracker_sound_custom_path.clone(),
            inner.config.tracker_sound_volume,
        )
    };
    core.siren.play_tracker_ping(custom_path, volume);
}

#[tauri::command]
fn test_notification(app: AppHandle, core: State<'_, Arc<SharedCore>>) {
    let (play_chime, chime_path, chime_vol) = {
        let inner = core.lock_inner();
        (
            inner.config.tracker_sound_enabled,
            inner.config.tracker_sound_custom_path.clone(),
            inner.config.tracker_sound_volume,
        )
    };
    core.inner().notify(
        &app,
        ToastKind::Online,
        "Player Came Online",
        "3/6 online",
        Some("Sample Tracker".to_string()),
        false,
    );
    if play_chime {
        core.siren.play_tracker_ping(chime_path, chime_vol);
    }
}

#[tauri::command]
fn set_ban_alerts_enabled(app: AppHandle, core: State<'_, Arc<SharedCore>>, enabled: bool) {
    {
        let mut inner = core.lock_inner();
        inner.config.ban_alerts_enabled = enabled;
    }
    core.inner().persist_config();
    core.emit_state(&app);
}

#[tauri::command]
fn test_ban_notification(app: AppHandle, core: State<'_, Arc<SharedCore>>) {
    let (play_chime, chime_path, chime_vol) = {
        let inner = core.lock_inner();
        (
            inner.config.tracker_sound_enabled,
            inner.config.tracker_sound_custom_path.clone(),
            inner.config.tracker_sound_volume,
        )
    };
    core.inner().notify(
        &app,
        ToastKind::Ban,
        "SamplePlayer Was Banned",
        "Game Ban · Played in your wipe",
        Some("Sample Tracker".to_string()),
        false,
    );
    if play_chime {
        core.siren.play_tracker_ping(chime_path, chime_vol);
    }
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
fn set_toast_appearance(
    app: AppHandle,
    core: State<'_, Arc<SharedCore>>,
    condensed: bool,
    scale: f32,
    corner: ToastCorner,
    opacity: f32,
    text_opacity: f32,
    click_through: bool,
) {
    let has_active_toasts = {
        let mut inner = core.lock_inner();
        inner.config.toast_condensed = condensed;
        inner.config.toast_scale = scale.clamp(0.7, 1.5);
        inner.config.toast_corner = corner;
        inner.config.toast_opacity = opacity.clamp(0.0, 1.0);
        inner.config.toast_text_opacity = text_opacity.clamp(0.2, 1.0);
        inner.config.toast_click_through = click_through;
        !inner.toasts.is_empty()
    };
    core.inner().persist_config();
    if has_active_toasts {
        core.sync_toast_window(&app);
    }
    core.emit_state(&app);
}

#[tauri::command]
fn get_toasts(core: State<'_, Arc<SharedCore>>) -> DesktopToastSnapshot {
    core.toast_snapshot()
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
    core.snooze_gen.fetch_add(1, Ordering::AcqRel);
    {
        let mut inner = core.lock_inner();
        inner.config.notifications_paused = paused;
        inner.config.notifications_snooze_until_ms = None;
    }
    core.inner().persist_config();
    core.emit_state(&app);
}

#[tauri::command]
fn snooze_notifications(app: AppHandle, core: State<'_, Arc<SharedCore>>, minutes: u32) {
    core.inner().start_snooze(&app, minutes);
}

#[tauri::command]
fn set_streamer_mode(app: AppHandle, core: State<'_, Arc<SharedCore>>, enabled: bool) {
    {
        let mut inner = core.lock_inner();
        inner.config.streamer_mode = enabled;
    }
    core.inner().persist_config();
    let (show, locked, caps) = core.effective_overlay_visible();
    platform::sync_overlay_window(&app, caps, show, locked);
    core.emit_state(&app);
}

#[tauri::command]
fn set_streamer_mode_options(
    app: AppHandle,
    core: State<'_, Arc<SharedCore>>,
    hide_overlay: bool,
    hide_toasts: bool,
    mask_names: bool,
    mask_wipe: bool,
) {
    {
        let mut inner = core.lock_inner();
        inner.config.streamer_hide_overlay = hide_overlay;
        inner.config.streamer_hide_toasts = hide_toasts;
        inner.config.streamer_mask_names = mask_names;
        inner.config.streamer_mask_wipe = mask_wipe;
    }
    core.inner().persist_config();
    let (show, locked, caps) = core.effective_overlay_visible();
    platform::sync_overlay_window(&app, caps, show, locked);
    core.emit_state(&app);
}

#[tauri::command]
fn set_overlay_visible(app: AppHandle, core: State<'_, Arc<SharedCore>>, visible: bool) {
    {
        let mut inner = core.lock_inner();
        inner.config.overlay_visible = visible;
    }
    core.inner().persist_config();
    let (show, locked, caps) = core.effective_overlay_visible();
    platform::sync_overlay_window(&app, caps, show, locked);
    core.emit_state(&app);
}

#[tauri::command]
fn set_overlay_locked(app: AppHandle, core: State<'_, Arc<SharedCore>>, locked: bool) {
    let config_snapshot = {
        let mut inner = core.lock_inner();
        inner.config.overlay_locked = locked;
        inner.config.clone()
    };
    core.inner().persist_config();
    core.emit_state(&app);
    let (show, _, caps) = core.effective_overlay_visible();
    platform::sync_overlay_window(&app, caps, show, locked);
    if show {
        apply_overlay_size_from_config(&app, &config_snapshot, caps);
    }
}

#[tauri::command]
fn set_overlay_opacity(
    app: AppHandle,
    core: State<'_, Arc<SharedCore>>,
    opacity: f32,
    text_opacity: f32,
) {
    {
        let mut inner = core.lock_inner();
        inner.config.overlay_opacity = opacity.clamp(0.0, 1.0);
        inner.config.overlay_text_opacity = text_opacity.clamp(0.2, 1.0);
    }
    core.inner().persist_config();
    core.emit_state(&app);
}

#[tauri::command]
fn set_overlay_scale(app: AppHandle, core: State<'_, Arc<SharedCore>>, scale: f32) {
    let (config_snapshot, caps) = {
        let mut inner = core.lock_inner();
        inner.config.overlay_scale = scale.clamp(0.5, 2.0);
        inner.config.overlay_width = None;
        inner.config.overlay_height = None;
        (inner.config.clone(), inner.caps)
    };
    apply_overlay_size_from_config(&app, &config_snapshot, caps);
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
    let (config_snapshot, caps) = {
        let mut inner = core.lock_inner();
        inner.config.overlay_show_tracked = show_tracked;
        inner.config.overlay_show_server_pop = show_server_pop;
        inner.config.overlay_show_bm_premium = show_bm_premium;
        inner.config.overlay_feed_enabled = feed_enabled;
        inner.config.overlay_feed_slots = feed_slots.clamp(1, 10);
        inner.config.overlay_width = None;
        inner.config.overlay_height = None;
        (inner.config.clone(), inner.caps)
    };
    apply_overlay_size_from_config(&app, &config_snapshot, caps);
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
    let (caps, next_pos) = {
        let mut inner = core.lock_inner();
        inner.monitors = monitors;
        let caps = inner.caps;
        let pos = if let Some(m) = &target {
            inner.config.overlay_monitor_id = Some(m.id.clone());
            if caps.overlay_layer_shell {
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
        (caps, pos)
    };
    if let (Some(m), Some((x, y))) = (target, next_pos) {
        core.inner().persist_config();
        platform::set_overlay_monitor(&app, caps, &m.id, x, y);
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
    let (caps, preferred_monitor_id, cur_x, cur_y, win_w, win_h) = {
        let inner = core.lock_inner();
        if !inner.caps.overlay_layer_shell || inner.config.overlay_locked {
            return Ok(());
        }
        let (def_w, def_h) = compute_default_overlay_logical_size(&inner.config);
        (
            inner.caps,
            inner.config.overlay_monitor_id.clone(),
            inner.config.overlay_x.unwrap_or(24),
            inner.config.overlay_y.unwrap_or(24),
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
        )
    };

    if let Some((next_x, next_y)) = platform::move_overlay_by(
        &app,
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
    {
        {
            let mut inner = core.lock_inner();
            inner.config.overlay_x = Some(next_x);
            inner.config.overlay_y = Some(next_y);
        }
        core.inner().schedule_geometry_save();
        core.emit_state(&app);
    }
    Ok(())
}

#[tauri::command]
fn resize_overlay_by(app: AppHandle, core: State<'_, Arc<SharedCore>>, dw: i32, dh: i32) {
    let (caps, base_w, base_h, extra_h) = {
        let inner = core.lock_inner();
        if !inner.caps.overlay_layer_shell || inner.config.overlay_locked {
            return;
        }
        let (def_w, def_h) = compute_default_overlay_logical_size(&inner.config);
        (
            inner.caps,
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

    let next_w = (base_w + dw).clamp(200, 720) as u32;
    let next_h = (base_h + dh).clamp(38, 900) as u32;
    let live_h = (next_h as i32 + extra_h) as f64;
    platform::set_overlay_size(&app, caps, next_w as f64, live_h, false, false);
    {
        let mut inner = core.lock_inner();
        inner.config.overlay_width = Some(next_w);
        inner.config.overlay_height = Some(next_h);
    }
    core.inner().schedule_geometry_save();
    core.emit_state(&app);
}

#[tauri::command]
async fn set_overlay_position_pct(
    app: AppHandle,
    core: State<'_, Arc<SharedCore>>,
    x_pct: f32,
    y_pct: f32,
) -> Result<(), String> {
    let x_pct = x_pct.clamp(0.0, 1.0);
    let y_pct = y_pct.clamp(0.0, 1.0);
    let (caps, preferred_monitor_id, monitors, ow, oh) = {
        let inner = core.lock_inner();
        let (def_w, def_h) = compute_default_overlay_logical_size(&inner.config);
        (
            inner.caps,
            inner.config.overlay_monitor_id.clone(),
            inner.monitors.clone(),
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
        )
    };

    let (next_x, next_y) = platform::set_overlay_position_pct(
        &app,
        caps,
        preferred_monitor_id,
        monitors,
        ow,
        oh,
        x_pct,
        y_pct,
    )
    .await;

    {
        let mut inner = core.lock_inner();
        inner.config.overlay_x = Some(next_x);
        inner.config.overlay_y = Some(next_y);
    }
    core.inner().schedule_geometry_save();
    core.emit_state(&app);
    Ok(())
}

#[tauri::command]
fn set_overlay_width(app: AppHandle, core: State<'_, Arc<SharedCore>>, width: u32) {
    let clamped = width.clamp(200, 640);
    let (config_snapshot, caps) = {
        let mut inner = core.lock_inner();
        let (_, def_h) = compute_default_overlay_logical_size(&inner.config);
        inner.config.overlay_width = Some(clamped);
        if inner.config.overlay_height.is_none() {
            inner.config.overlay_height = Some(def_h.round() as u32);
        }
        (inner.config.clone(), inner.caps)
    };
    apply_overlay_size_from_config(&app, &config_snapshot, caps);
    core.inner().persist_config();
    core.emit_state(&app);
}

#[tauri::command]
fn open_rustwatch_web(app: AppHandle) -> Result<(), String> {
    platform::open_external_url(&app, base_url())
}

#[tauri::command]
fn set_autostart_enabled(
    app: AppHandle,
    core: State<'_, Arc<SharedCore>>,
    enabled: bool,
) -> Result<(), String> {
    platform::set_autostart_enabled(enabled)?;
    core.emit_state(&app);
    Ok(())
}

#[tauri::command]
fn reset_settings_to_defaults(app: AppHandle, core: State<'_, Arc<SharedCore>>) {
    core.snooze_gen.fetch_add(1, Ordering::AcqRel);
    let (config_snapshot, caps) = {
        let mut inner = core.lock_inner();
        let kept_wipe = inner.config.selected_wipe_id.clone();
        let kept_incidents = inner.config.seen_incidents.clone();
        let kept_bans = inner.config.seen_ban_events.clone();
        let mut next = PersistedConfig::default();
        next.selected_wipe_id = kept_wipe;
        next.seen_incidents = kept_incidents;
        next.seen_ban_events = kept_bans;
        inner.config = next;
        (inner.config.clone(), inner.caps)
    };
    core.inner().persist_config();
    let (show, locked, _) = core.effective_overlay_visible();
    platform::sync_overlay_window(&app, caps, show, locked);
    apply_overlay_size_from_config(&app, &config_snapshot, caps);
    if caps.overlay_layer_shell {
        platform::set_overlay_position(&app, caps, 24, 24);
    } else {
        let (mx, my, _, _) = active_monitor_bounds(&core.lock_inner().monitors, None);
        platform::set_overlay_position(&app, caps, mx + 24, my + 24);
    }
    if !core.lock_inner().toasts.is_empty() {
        core.sync_toast_window(&app);
    }
    core.emit_state(&app);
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

#[tauri::command]
fn dismiss_instance_switch(app: AppHandle, core: State<'_, Arc<SharedCore>>) {
    {
        let mut inner = core.lock_inner();
        inner.pending_instance_switch = None;
    }
    core.emit_state(&app);
}

#[tauri::command]
fn switch_to_launched_instance(
    app: AppHandle,
    core: State<'_, Arc<SharedCore>>,
) -> Result<(), String> {
    let exec_path = {
        let mut inner = core.lock_inner();
        inner
            .pending_instance_switch
            .take()
            .map(|p| p.exec_path)
            .ok_or_else(|| "No pending opened build to switch to.".to_string())?
    };
    core.save_config_sync();
    core.stop_stream();
    core.siren.silence();
    platform::spawn_replacement_instance(&exec_path, std::process::id())?;
    app.exit(0);
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let core = Arc::new(SharedCore::new());
    let startup_core = Arc::clone(&core);

    tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            // Ignore duplicate login/autostart invocations quietly.
            if args.iter().any(|a| a == "--autostart") {
                return;
            }
            if let Some(core) = app.try_state::<Arc<SharedCore>>() {
                if let Some(exec_path) = platform::detect_different_launched_executable(&args, &cwd) {
                    let file_name = Path::new(&exec_path)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&exec_path)
                        .to_string();
                    {
                        let mut inner = core.lock_inner();
                        inner.pending_instance_switch = Some(PendingInstanceSwitch {
                            exec_path,
                            file_name,
                        });
                    }
                    core.emit_state(app);
                }
            }
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                let _ = win.unminimize();
                let _ = win.set_focus();
                let _ = win.request_user_attention(Some(tauri::UserAttentionType::Informational));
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
            copy_server_connect,
            set_tracker_prefs,
            set_raid_alarm_config,
            pick_raid_alarm_sound,
            clear_raid_alarm_custom_sound,
            preview_raid_sound,
            test_raid_alarm,
            set_tracker_sound_config,
            pick_tracker_sound,
            clear_tracker_sound_custom,
            preview_tracker_sound,
            test_notification,
            set_ban_alerts_enabled,
            test_ban_notification,
            set_notification_style,
            set_toast_duration,
            set_toast_appearance,
            get_toasts,
            dismiss_toast,
            silence_raid_alarm,
            set_notifications_paused,
            snooze_notifications,
            set_streamer_mode,
            set_streamer_mode_options,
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
            set_autostart_enabled,
            reset_settings_to_defaults,
            check_for_updates,
            restart_to_update,
            dismiss_update_error,
            switch_to_launched_instance,
            dismiss_instance_switch,
        ])
        .on_window_event(|window, event| {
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
                            if inner.caps.overlay_layer_shell {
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
                            if !inner.config.overlay_locked && !inner.caps.overlay_layer_shell {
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
            let launched_at_startup = std::env::args().any(|a| a == "--autostart");
            let (hide_main_once, pending_snooze_until) = {
                let mut inner = startup_core.lock_inner();
                let hide = if inner.config.start_hidden_once {
                    inner.config.start_hidden_once = false;
                    true
                } else {
                    false
                };
                (hide, inner.config.notifications_snooze_until_ms)
            };
            if hide_main_once {
                startup_core.persist_config();
            }
            if hide_main_once || launched_at_startup {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.hide();
                }
            }
            if let Some(until_ms) = pending_snooze_until {
                startup_core.schedule_snooze_resume(app.handle(), until_ms);
            }

            if option_env!("RUSTWATCH_UPDATER_ENABLED").is_some() {
                app.handle()
                    .plugin(tauri_plugin_updater::Builder::new().build())?;
                updater::spawn_auto_updater(app.handle().clone(), Arc::clone(&startup_core));
            }

            let (initial_paused, initial_streamer, initial_locked) = {
                let inner = startup_core.lock_inner();
                (
                    inner.config.notifications_paused,
                    inner.config.streamer_mode,
                    inner.config.overlay_locked,
                )
            };
            let show_item = MenuItem::with_id(app, "show", "Open Settings", true, None::<&str>)?;
            let copy_connect_item = MenuItem::with_id(
                app,
                "copy_connect",
                "Copy Server Connect",
                false,
                None::<&str>,
            )?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let silence_item = MenuItem::with_id(
                app,
                "silence_alarm",
                "Silence Raid Alarm",
                false,
                None::<&str>,
            )?;
            let pause_item =
                CheckMenuItemBuilder::with_id("pause_notifications", "Pause Notifications")
                    .checked(initial_paused)
                    .build(app)?;
            let snooze_30_item = MenuItem::with_id(
                app,
                "snooze_30",
                "Snooze Alerts (30m)",
                true,
                None::<&str>,
            )?;
            let snooze_60_item = MenuItem::with_id(
                app,
                "snooze_60",
                "Snooze Alerts (1h)",
                true,
                None::<&str>,
            )?;
            let streamer_item = CheckMenuItemBuilder::with_id("streamer_mode", "Streamer Mode")
                .checked(initial_streamer)
                .build(app)?;
            let sep2 = PredefinedMenuItem::separator(app)?;
            let overlay_item =
                MenuItem::with_id(app, "toggle_overlay", "Toggle Overlay", true, None::<&str>)?;
            let lock_overlay_item = MenuItem::with_id(
                app,
                "toggle_overlay_lock",
                if initial_locked {
                    "Unlock Overlay"
                } else {
                    "Lock Overlay"
                },
                false,
                None::<&str>,
            )?;
            let sep3 = PredefinedMenuItem::separator(app)?;
            let web_item =
                MenuItem::with_id(app, "open_web", "Open RustWatch", true, None::<&str>)?;
            let update_item = MenuItem::with_id(
                app,
                "update_action",
                "Check for Updates",
                updater::updater_enabled(),
                None::<&str>,
            )?;
            app.manage(UpdateMenuItem(update_item.clone()));
            app.manage(TrayMenuHandles {
                copy_connect: copy_connect_item.clone(),
                silence_alarm: silence_item.clone(),
                pause_notifications: pause_item.clone(),
                streamer_mode: streamer_item.clone(),
                lock_overlay: lock_overlay_item.clone(),
            });
            let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(
                app,
                &[
                    &show_item,
                    &copy_connect_item,
                    &sep1,
                    &silence_item,
                    &pause_item,
                    &snooze_30_item,
                    &snooze_60_item,
                    &streamer_item,
                    &sep2,
                    &overlay_item,
                    &lock_overlay_item,
                    &sep3,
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
                    "copy_connect" => {
                        let core = app.state::<Arc<SharedCore>>();
                        if let Some(cmd) = core.active_server_connect() {
                            let _ = app.clipboard().write_text(cmd);
                        }
                    }
                    "silence_alarm" => {
                        let core = app.state::<Arc<SharedCore>>();
                        core.siren.silence();
                        {
                            let mut inner = core.lock_inner();
                            inner.active_raid_banner = None;
                        }
                        core.clear_critical_toasts(app);
                        core.emit_state(app);
                    }
                    "pause_notifications" => {
                        let core = app.state::<Arc<SharedCore>>();
                        core.snooze_gen.fetch_add(1, Ordering::AcqRel);
                        {
                            let mut inner = core.lock_inner();
                            inner.config.notifications_paused = !inner.config.notifications_paused;
                            inner.config.notifications_snooze_until_ms = None;
                        }
                        core.inner().persist_config();
                        core.emit_state(app);
                    }
                    "snooze_30" => {
                        let core = app.state::<Arc<SharedCore>>();
                        core.inner().start_snooze(app, 30);
                    }
                    "snooze_60" => {
                        let core = app.state::<Arc<SharedCore>>();
                        core.inner().start_snooze(app, 60);
                    }
                    "streamer_mode" => {
                        let core = app.state::<Arc<SharedCore>>();
                        {
                            let mut inner = core.lock_inner();
                            inner.config.streamer_mode = !inner.config.streamer_mode;
                        }
                        core.inner().persist_config();
                        let (show, locked, caps) = core.effective_overlay_visible();
                        platform::sync_overlay_window(app, caps, show, locked);
                        core.emit_state(app);
                    }
                    "toggle_overlay" => {
                        let core = app.state::<Arc<SharedCore>>();
                        {
                            let mut inner = core.lock_inner();
                            inner.config.overlay_visible = !inner.config.overlay_visible;
                        }
                        core.inner().persist_config();
                        let (show, locked, caps) = core.effective_overlay_visible();
                        platform::sync_overlay_window(app, caps, show, locked);
                        core.emit_state(app);
                    }
                    "toggle_overlay_lock" => {
                        let core = app.state::<Arc<SharedCore>>();
                        let (locked, config_snapshot) = {
                            let mut inner = core.lock_inner();
                            inner.config.overlay_locked = !inner.config.overlay_locked;
                            (inner.config.overlay_locked, inner.config.clone())
                        };
                        core.inner().persist_config();
                        core.emit_state(app);
                        let (show, _, caps) = core.effective_overlay_visible();
                        platform::sync_overlay_window(app, caps, show, locked);
                        if show {
                            apply_overlay_size_from_config(app, &config_snapshot, caps);
                        }
                    }
                    "open_web" => {
                        let _ = platform::open_external_url(app, base_url());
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
            if let Ok(icon) =
                tauri::image::Image::from_bytes(include_bytes!("../icons/tray-icon.png"))
            {
                tray_builder = tray_builder.icon(icon);
            } else if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            let tray = tray_builder.build(app)?;
            app.manage(tray);

            let preferred_monitor_id = startup_core.lock_inner().config.overlay_monitor_id.clone();
            let caps =
                platform::init_floating_windows(app.handle(), preferred_monitor_id.as_deref());

            let monitors = discover_monitors(app.handle());
            let (saved_pos, config_snapshot) = {
                let mut inner = startup_core.lock_inner();
                inner.caps = caps;
                inner.monitors = monitors.clone();
                let pos = if caps.overlay_layer_shell {
                    Some((
                        inner.config.overlay_x.unwrap_or(24).max(0),
                        inner.config.overlay_y.unwrap_or(24).max(0),
                    ))
                } else if let (Some(x), Some(y)) = (inner.config.overlay_x, inner.config.overlay_y) {
                    Some((x, y))
                } else if let Some(ref mid) = inner.config.overlay_monitor_id {
                    monitors
                        .iter()
                        .find(|m| &m.id == mid)
                        .map(|m| (m.x + 24, m.y + 24))
                } else {
                    None
                };
                (pos, inner.config.clone())
            };

            apply_overlay_size_from_config(app.handle(), &config_snapshot, caps);
            if let Some((x, y)) = saved_pos {
                platform::set_overlay_position(app.handle(), caps, x, y);
            }

            let handle = app.handle().clone();
            let boot_core = Arc::clone(&startup_core);
            tauri::async_runtime::spawn(async move {
                if boot_core.snapshot().signed_in {
                    let _ = fetch_wipes_internal(&handle, &boot_core).await;
                    boot_core.restart_stream(&handle);
                    let (show, locked, caps) = boot_core.effective_overlay_visible();
                    platform::sync_overlay_window(&handle, caps, show, locked);
                }
            });

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running RustWatch Desktop");
}
