use crate::auth::{base_url, clear_saved_credential_async, refresh_access_token, RefreshError};
use crate::state::{
    ActiveAlarmBanner, ConnectionStatus, DesktopFeedEvent, DesktopServerPop, DesktopTracker,
    MemberStatus, RaidAlarmPayload, ToastKind, TrackerAlertPrefs,
};
use crate::SharedCore;
use futures_util::StreamExt;
use rand::Rng;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

const MAX_SSE_BUFFER_BYTES: usize = 2 * 1024 * 1024;

/// How long a stream must hold before a drop counts as a fresh one. The server
/// answers 200 and then closes while an upstream is down, so a 200 alone must
/// not reset the backoff.
const STABLE_STREAM: Duration = Duration::from_secs(60);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotEvent {
    presence_known: bool,
    trackers_available: bool,
    alarms_available: bool,
    #[serde(default)]
    server_pop: Option<DesktopServerPop>,
    trackers: Vec<DesktopTracker>,
    active_incidents: Vec<RaidAlarmPayload>,
    #[serde(default)]
    recent_feed: Vec<DesktopFeedEvent>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerPopEvent {
    players: Option<u32>,
    max_players: Option<u32>,
    #[serde(default)]
    hidden_players: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FeedEventEnvelope {
    event: DesktopFeedEvent,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrackerUpsertEvent {
    tracker: DesktopTracker,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrackerRemoveEvent {
    tracker_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RaidAlarmEvent {
    alarm: RaidAlarmPayload,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BanEventEnvelope {
    ban: DesktopBanPayload,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DesktopBanPayload {
    event_id: String,
    player_name: String,
    #[serde(default)]
    tracker_names: Vec<String>,
    #[serde(default)]
    ban_types: Vec<String>,
    #[serde(default)]
    num_game_bans: u32,
    #[serde(default)]
    num_vac_bans: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceStatusEvent {
    trackers_available: bool,
    alarms_available: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccessRevokedEvent {
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    wipe_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TokenRevokedEvent {
    #[serde(default)]
    reason: Option<String>,
}

pub fn spawn_wipe_stream(
    app: AppHandle,
    core: Arc<SharedCore>,
    wipe_id: String,
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
) {
    tauri::async_runtime::spawn(async move {
        let mut backoff_secs = 1u64;
        let mut baseline_loaded = false;
        loop {
            if *cancel_rx.borrow() {
                return;
            }
            let access_token = match ensure_fresh_token(&app, &core).await {
                Ok(t) => t,
                Err(RefreshError::Revoked) => {
                    handle_revoked(&app, &core, "Session revoked. Sign in again.").await;
                    return;
                }
                Err(RefreshError::Transient(msg)) => {
                    core.set_status(&app, ConnectionStatus::Reconnecting, Some(msg));
                    if sleep_with_cancel(&mut cancel_rx, jittered(backoff_secs)).await {
                        return;
                    }
                    backoff_secs = (backoff_secs * 2).min(30);
                    continue;
                }
            };

            core.set_status(&app, ConnectionStatus::Connecting, None);
            let url = format!("{}/api/desktop/v1/wipes/{wipe_id}/stream", base_url());
            let req = core
                .http
                .get(&url)
                .bearer_auth(&access_token)
                .header("Accept", "text/event-stream");

            let resp = tokio::select! {
                _ = cancel_rx.changed() => return,
                r = req.send() => r,
            };

            match resp {
                Ok(response) if response.status().is_success() => {
                    let connected_at = Instant::now();
                    core.set_status(&app, ConnectionStatus::Connected, None);
                    let mut stream = response.bytes_stream();
                    let mut buf: Vec<u8> = Vec::new();
                    let mut current_event: Option<String> = None;
                    let mut current_data = String::new();

                    'read_stream: loop {
                        let next_chunk = tokio::select! {
                            _ = cancel_rx.changed() => return,
                            chunk = tokio::time::timeout(Duration::from_secs(70), stream.next()) => chunk,
                        };
                        match next_chunk {
                            Ok(Some(Ok(bytes))) => {
                                if buf.len().saturating_add(bytes.len()) > MAX_SSE_BUFFER_BYTES {
                                    break;
                                }
                                buf.extend_from_slice(&bytes);
                                while let Some(idx) = buf.iter().position(|&b| b == b'\n') {
                                    let line_bytes: Vec<u8> = buf.drain(..=idx).collect();
                                    let trimmed = line_bytes
                                        .strip_suffix(b"\n")
                                        .unwrap_or(&line_bytes);
                                    let trimmed = trimmed.strip_suffix(b"\r").unwrap_or(trimmed);
                                    let line = String::from_utf8_lossy(trimmed);
                                    if line.is_empty() {
                                        if let Some(ev) = current_event.take() {
                                            let data = std::mem::take(&mut current_data);
                                            if handle_sse_event(
                                                &app,
                                                &core,
                                                &wipe_id,
                                                &ev,
                                                &data,
                                                &mut baseline_loaded,
                                            )
                                            .await
                                            {
                                                return;
                                            }
                                        }
                                    } else if line.starts_with(':') {
                                        // Heartbeat comment.
                                    } else if let Some(ev) = line.strip_prefix("event:") {
                                        current_event = Some(ev.trim().to_string());
                                    } else if let Some(d) = line.strip_prefix("data:") {
                                        if current_data.len().saturating_add(d.len()) > MAX_SSE_BUFFER_BYTES {
                                            break 'read_stream;
                                        }
                                        if !current_data.is_empty() {
                                            current_data.push('\n');
                                        }
                                        current_data.push_str(d.trim());
                                    }
                                }
                            }
                            Ok(Some(Err(_))) | Ok(None) | Err(_) => {
                                break;
                            }
                        }
                    }
                    if connected_at.elapsed() >= STABLE_STREAM {
                        backoff_secs = 1;
                    }
                    core.set_status(
                        &app,
                        ConnectionStatus::Reconnecting,
                        Some("Stream interrupted, reconnecting...".into()),
                    );
                }
                Ok(response) if response.status().as_u16() == 401 => {
                    // Force a token refresh on next loop iteration.
                    core.clear_access_token();
                }
                Ok(response) if response.status().as_u16() == 403 || response.status().as_u16() == 404 => {
                    core.set_status(
                        &app,
                        ConnectionStatus::Degraded,
                        Some("Selected wipe is no longer accessible. Pick an active wipe.".into()),
                    );
                    return;
                }
                _ => {
                    core.set_status(
                        &app,
                        ConnectionStatus::Reconnecting,
                        Some("Unable to reach RustWatch; retrying...".into()),
                    );
                }
            }

            if sleep_with_cancel(&mut cancel_rx, jittered(backoff_secs)).await {
                return;
            }
            backoff_secs = (backoff_secs * 2).min(30);
        }
    });
}

/// Returns `true` when the stream hit a terminal event and should stop reconnecting.
async fn handle_sse_event(
    app: &AppHandle,
    core: &Arc<SharedCore>,
    wipe_id: &str,
    event: &str,
    data: &str,
    baseline_loaded: &mut bool,
) -> bool {
    match event {
        "snapshot" => {
            if let Ok(snap) = serde_json::from_str::<SnapshotEvent>(data) {
                // First snapshot for this wipe seeds a silent baseline. Subsequent
                // reconnect snapshots (e.g. after a 10m JWT refresh or transient
                // disconnect) fire any newly triggered or bumped raid incidents.
                let mut missed_alarms: Vec<RaidAlarmPayload> = Vec::new();
                let (raid_enabled, volume, repeat, custom_path, incidents_updated) = {
                    let mut inner = core.lock_inner();
                    inner.presence_known = snap.presence_known;
                    inner.trackers_available = snap.trackers_available;
                    inner.alarms_available = snap.alarms_available;
                    if let Some(pop) = snap.server_pop {
                        inner.server_players = pop.players;
                        inner.server_max_players = pop.max_players;
                        inner.server_hidden_players = pop.hidden_players;
                    }
                    inner.trackers = snap.trackers;
                    inner.recent_feed = snap.recent_feed;
                    let mut incidents_updated = false;
                    for incident in &snap.active_incidents {
                        let is_new = inner.config.record_incident(
                            wipe_id,
                            &incident.incident_id,
                            incident.trigger_count,
                        );
                        if is_new {
                            incidents_updated = true;
                        }
                        if *baseline_loaded && is_new {
                            inner.active_raid_banner = Some(ActiveAlarmBanner {
                                incident_id: incident.incident_id.clone(),
                                alarm_id: incident.alarm_id.clone(),
                                alarm_name: incident.alarm_name.clone(),
                                last_triggered_at: incident.last_triggered_at.clone(),
                                trigger_count: incident.trigger_count,
                            });
                            missed_alarms.push(incident.clone());
                        }
                    }
                    inner.connection_status = if snap.trackers_available && snap.alarms_available {
                        ConnectionStatus::Connected
                    } else {
                        ConnectionStatus::Degraded
                    };
                    (
                        inner.config.raid_alarm_enabled,
                        inner.config.raid_siren_volume,
                        inner.config.raid_alarm_repeat,
                        inner.config.raid_alarm_custom_path.clone(),
                        incidents_updated,
                    )
                };
                if incidents_updated {
                    core.persist_config();
                }
                *baseline_loaded = true;
                core.emit_state(app);
                if raid_enabled {
                    for alarm in &missed_alarms {
                        fire_raid_alarm(app, core, alarm, custom_path.clone(), volume, repeat);
                    }
                }
            }
            false
        }
        "tracker_upsert" => {
            if let Ok(ev) = serde_json::from_str::<TrackerUpsertEvent>(data) {
                let mut notifications: Vec<(ToastKind, String, String, Option<String>)> =
                    Vec::new();
                let paused = core.is_notifications_paused_now(app);
                let (play_chime, chime_path, chime_vol) = {
                    let mut inner = core.lock_inner();
                    let prefs = inner
                        .config
                        .tracker_prefs_by_wipe
                        .get(wipe_id)
                        .and_then(|m| m.get(&ev.tracker.id))
                        .cloned()
                        .unwrap_or_default();

                    let prev_members: HashMap<String, (MemberStatus, String)> = inner
                        .trackers
                        .iter()
                        .find(|t| t.id == ev.tracker.id)
                        .map(|t| {
                            t.members
                                .iter()
                                .map(|m| (m.id.clone(), (m.status, m.name.clone())))
                                .collect()
                        })
                        .unwrap_or_default();

                    if ev.tracker.is_active && !paused {
                        collect_credible_transitions(
                            &ev.tracker,
                            &prev_members,
                            inner.presence_known,
                            &prefs,
                            &mut notifications,
                        );
                    }

                    if let Some(slot) = inner.trackers.iter_mut().find(|t| t.id == ev.tracker.id) {
                        *slot = ev.tracker;
                    } else {
                        inner.trackers.push(ev.tracker);
                    }
                    (
                        inner.config.tracker_sound_enabled,
                        inner.config.tracker_sound_custom_path.clone(),
                        inner.config.tracker_sound_volume,
                    )
                };
                core.emit_state(app);
                let had_notifications = !notifications.is_empty();
                for (kind, title, body, tracker_name) in notifications {
                    core.notify(app, kind, &title, &body, tracker_name, false);
                }
                if had_notifications && play_chime {
                    core.siren.play_tracker_ping(chime_path, chime_vol);
                }
            }
            false
        }
        "tracker_remove" => {
            if let Ok(ev) = serde_json::from_str::<TrackerRemoveEvent>(data) {
                {
                    let mut inner = core.lock_inner();
                    inner.trackers.retain(|t| t.id != ev.tracker_id);
                }
                core.emit_state(app);
            }
            false
        }
        "server_pop" => {
            if let Ok(ev) = serde_json::from_str::<ServerPopEvent>(data) {
                {
                    let mut inner = core.lock_inner();
                    inner.server_players = ev.players;
                    inner.server_max_players = ev.max_players;
                    inner.server_hidden_players = ev.hidden_players;
                }
                core.emit_state(app);
            }
            false
        }
        "feed_event" => {
            if let Ok(ev) = serde_json::from_str::<FeedEventEnvelope>(data) {
                {
                    let mut inner = core.lock_inner();
                    inner.recent_feed.retain(|e| e.id != ev.event.id);
                    inner.recent_feed.insert(0, ev.event);
                    inner.recent_feed.truncate(20);
                }
                core.emit_state(app);
            }
            false
        }
        "raid_alarm" => {
            if let Ok(ev) = serde_json::from_str::<RaidAlarmEvent>(data) {
                let (is_new, should_fire, volume, repeat, custom_path) = {
                    let mut inner = core.lock_inner();
                    let is_new = inner.config.record_incident(
                        wipe_id,
                        &ev.alarm.incident_id,
                        ev.alarm.trigger_count,
                    );
                    if is_new {
                        inner.active_raid_banner = Some(ActiveAlarmBanner {
                            incident_id: ev.alarm.incident_id.clone(),
                            alarm_id: ev.alarm.alarm_id.clone(),
                            alarm_name: ev.alarm.alarm_name.clone(),
                            last_triggered_at: ev.alarm.last_triggered_at.clone(),
                            trigger_count: ev.alarm.trigger_count,
                        });
                    }
                    (
                        is_new,
                        is_new && inner.config.raid_alarm_enabled,
                        inner.config.raid_siren_volume,
                        inner.config.raid_alarm_repeat,
                        inner.config.raid_alarm_custom_path.clone(),
                    )
                };
                if is_new {
                    core.persist_config();
                }
                core.emit_state(app);
                if should_fire {
                    fire_raid_alarm(app, core, &ev.alarm, custom_path, volume, repeat);
                }
            }
            false
        }
        "ban" => {
            if let Ok(ev) = serde_json::from_str::<BanEventEnvelope>(data) {
                let paused = core.is_notifications_paused_now(app);
                let (should_notify, play_chime, chime_path, chime_vol) = {
                    let mut inner = core.lock_inner();
                    let is_new = inner.config.record_ban_event(&ev.ban.event_id);
                    let enabled = inner.config.ban_alerts_enabled;
                    let hide_for_streamer =
                        inner.config.streamer_mode && inner.config.streamer_hide_toasts;
                    (
                        is_new && enabled && !paused,
                        is_new
                            && enabled
                            && !paused
                            && !hide_for_streamer
                            && inner.config.tracker_sound_enabled,
                        inner.config.tracker_sound_custom_path.clone(),
                        inner.config.tracker_sound_volume,
                    )
                };
                core.persist_config();
                if should_notify {
                    let title = format!("{} Was Banned", ev.ban.player_name);
                    let body = format_ban_body(&ev.ban);
                    let tracker = ev.ban.tracker_names.first().cloned();
                    core.notify(app, ToastKind::Ban, &title, &body, tracker, false);
                    if play_chime {
                        core.siren.play_tracker_ping(chime_path, chime_vol);
                    }
                }
            }
            false
        }
        "source_status" => {
            if let Ok(ev) = serde_json::from_str::<SourceStatusEvent>(data) {
                {
                    let mut inner = core.lock_inner();
                    inner.trackers_available = ev.trackers_available;
                    inner.alarms_available = ev.alarms_available;
                    inner.connection_status = if ev.trackers_available && ev.alarms_available {
                        ConnectionStatus::Connected
                    } else {
                        ConnectionStatus::Degraded
                    };
                }
                core.emit_state(app);
            }
            false
        }
        "wipe_ended" => {
            core.set_status(
                app,
                ConnectionStatus::Degraded,
                Some("This wipe has ended. Select a new active wipe.".into()),
            );
            true
        }
        "access_revoked" => {
            let parsed = serde_json::from_str::<AccessRevokedEvent>(data).ok();
            let is_terminal = parsed.as_ref().is_some_and(|ev| {
                ev.reason.as_deref() == Some("forbidden") || ev.wipe_id.is_some()
            });
            if is_terminal {
                core.set_status(
                    app,
                    ConnectionStatus::Degraded,
                    Some("Access to this wipe was revoked.".into()),
                );
                true
            } else {
                core.set_status(
                    app,
                    ConnectionStatus::Reconnecting,
                    Some("Stream temporarily interrupted, reconnecting...".into()),
                );
                false
            }
        }
        "token_revoked" => {
            let reason = serde_json::from_str::<TokenRevokedEvent>(data)
                .ok()
                .and_then(|ev| ev.reason);
            if matches!(reason.as_deref(), Some("expired" | "replaced")) {
                return false;
            }
            handle_revoked(app, core, "This device was revoked. Sign in again.").await;
            true
        }
        _ => false,
    }
}

fn format_ban_body(ban: &DesktopBanPayload) -> String {
    let labels: Vec<&'static str> = ban
        .ban_types
        .iter()
        .filter_map(|t| match t.as_str() {
            "game" => Some("Game Ban"),
            "vac" => Some("VAC Ban"),
            "community" => Some("Community Ban"),
            "trade" => Some("Trade Ban"),
            _ => None,
        })
        .collect();
    let kind_text = if labels.is_empty() {
        "Steam Ban".to_string()
    } else {
        labels.join(" · ")
    };
    let mut extras: Vec<String> = Vec::new();
    if ban.num_game_bans > 1 {
        extras.push(format!("{} game bans", ban.num_game_bans));
    }
    if ban.num_vac_bans > 1 {
        extras.push(format!("{} VAC bans", ban.num_vac_bans));
    }
    if !extras.is_empty() {
        format!("{kind_text} ({})", extras.join(", "))
    } else if ban.tracker_names.is_empty() {
        format!("{kind_text} · Played in your wipe")
    } else {
        kind_text
    }
}

fn fire_raid_alarm(
    app: &AppHandle,
    core: &Arc<SharedCore>,
    alarm: &RaidAlarmPayload,
    custom_path: Option<String>,
    volume: f32,
    repeat: bool,
) {
    core.notify(
        app,
        ToastKind::RaidAlarm,
        &alarm.alarm_name,
        &format!("Smart alarm triggered ({}x).", alarm.trigger_count),
        None,
        true,
    );
    core.siren.play_raid_siren(custom_path, volume, repeat);
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

fn collect_credible_transitions(
    tracker: &DesktopTracker,
    prev: &HashMap<String, (MemberStatus, String)>,
    presence_known: bool,
    prefs: &TrackerAlertPrefs,
    out: &mut Vec<(ToastKind, String, String, Option<String>)>,
) {
    let online_str = tracker
        .online_count
        .map(|c| c.to_string())
        .unwrap_or_else(|| "-".to_string());

    for member in &tracker.members {
        let Some((old_status, old_name)) = prev.get(&member.id) else {
            // Newly added member -> silent baseline.
            continue;
        };
        if prefs.notify_name_change
            && old_name != &member.name
            && old_name != "Unknown player"
            && member.name != "Unknown player"
        {
            out.push((
                ToastKind::Rename,
                format!("{} -> {}", old_name, member.name),
                "Player name changed".to_string(),
                Some(tracker.name.clone()),
            ));
        }
        if !presence_known {
            continue;
        }
        match (old_status, &member.status) {
            (MemberStatus::Offline | MemberStatus::OnOtherServer, MemberStatus::Online)
                if prefs.notify_online =>
            {
                out.push((
                    ToastKind::Online,
                    format!("{} Came Online", member.name),
                    format!("{}/{} online", online_str, tracker.total_count),
                    Some(tracker.name.clone()),
                ));
            }
            (MemberStatus::Online, MemberStatus::Offline | MemberStatus::OnOtherServer)
                if prefs.notify_offline =>
            {
                out.push((
                    ToastKind::Offline,
                    format!("{} Went Offline", member.name),
                    format!("{}/{} online", online_str, tracker.total_count),
                    Some(tracker.name.clone()),
                ));
            }
            _ => {}
        }
    }
}

async fn ensure_fresh_token(app: &AppHandle, core: &SharedCore) -> Result<String, RefreshError> {
    {
        let inner = core.lock_inner();
        if let Some(tok) = &inner.access_token {
            if tok.expires_at > Instant::now() {
                return Ok(tok.token.clone());
            }
        }
    }
    let credential = {
        let inner = core.lock_inner();
        inner.credential.clone()
    }
    .ok_or(RefreshError::Revoked)?;

    let refreshed = refresh_access_token(&core.http, &credential).await?;
    let token = refreshed.token.clone();
    {
        let mut inner = core.lock_inner();
        inner.access_token = Some(refreshed);
    }
    core.emit_state(app);
    Ok(token)
}

async fn handle_revoked(app: &AppHandle, core: &SharedCore, message: &str) {
    clear_saved_credential_async().await;
    {
        let mut inner = core.lock_inner();
        inner.credential = None;
        inner.access_token = None;
        inner.wipes.clear();
        inner.trackers.clear();
        inner.recent_feed.clear();
        inner.server_players = None;
        inner.server_max_players = None;
        inner.server_hidden_players = None;
        inner.connection_status = ConnectionStatus::SignedOut;
        inner.status_message = Some(message.to_string());
    }
    core.emit_state(app);
}

fn jittered(secs: u64) -> Duration {
    let jitter_ms = rand::thread_rng().gen_range(0..750);
    Duration::from_secs(secs) + Duration::from_millis(jitter_ms)
}

async fn sleep_with_cancel(
    cancel_rx: &mut tokio::sync::watch::Receiver<bool>,
    duration: Duration,
) -> bool {
    tokio::select! {
        _ = cancel_rx.changed() => true,
        _ = tokio::time::sleep(duration) => false,
    }
}
