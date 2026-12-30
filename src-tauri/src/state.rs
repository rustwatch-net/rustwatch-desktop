use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum MemberStatus {
    Online,
    OnOtherServer,
    Offline,
    Private,
    Unknown,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionStatus {
    SignedOut,
    Connecting,
    Connected,
    Reconnecting,
    Degraded,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FeedEventType {
    Join,
    Leave,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToastKind {
    Online,
    Offline,
    Rename,
    Ban,
    RaidAlarm,
    Update,
    Info,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    Downloading,
    Installing,
    ReadyToRestart,
    UpToDate,
    Unavailable,
    Error,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DesktopUpdateState {
    pub enabled: bool,
    pub status: UpdateStatus,
    pub version: Option<String>,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<u8>,
    pub message: Option<String>,
}

impl DesktopUpdateState {
    pub fn initial(enabled: bool) -> Self {
        Self {
            enabled,
            status: if enabled {
                UpdateStatus::Idle
            } else {
                UpdateStatus::Unavailable
            },
            version: None,
            downloaded_bytes: 0,
            total_bytes: None,
            percent: None,
            message: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingInstanceSwitch {
    pub exec_path: String,
    pub file_name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopToast {
    pub id: u64,
    pub kind: ToastKind,
    pub title: String,
    pub body: String,
    pub tracker_name: Option<String>,
    pub critical: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ToastCorner {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopToastSnapshot {
    pub toasts: Vec<DesktopToast>,
    pub condensed: bool,
    pub scale: f32,
    pub corner: ToastCorner,
    pub opacity: f32,
    pub text_opacity: f32,
    pub click_through: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopWipe {
    pub id: String,
    pub name: Option<String>,
    pub guild_id: String,
    pub guild_name: Option<String>,
    pub server_ip: Option<String>,
    pub server_port: Option<u16>,
    pub activated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackerMember {
    pub id: String,
    pub name: String,
    pub status: MemberStatus,
    pub status_since: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopTracker {
    pub id: String,
    pub name: String,
    pub clan_tag: Option<String>,
    pub group_id: Option<String>,
    pub is_active: bool,
    pub online_count: Option<u32>,
    pub total_count: u32,
    pub members: Vec<TrackerMember>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackerAlertPrefs {
    pub notify_online: bool,
    pub notify_offline: bool,
    #[serde(default = "default_true")]
    pub notify_name_change: bool,
    pub show_in_overlay: bool,
}

impl Default for TrackerAlertPrefs {
    fn default() -> Self {
        // Default: Online, Offline, Renames, and Overlay all ON.
        Self {
            notify_online: true,
            notify_offline: true,
            notify_name_change: true,
            show_in_overlay: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RaidAlarmPayload {
    pub incident_id: String,
    pub alarm_id: String,
    pub alarm_name: String,
    pub started_at: String,
    pub last_triggered_at: String,
    pub trigger_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveAlarmBanner {
    pub incident_id: String,
    pub alarm_id: String,
    pub alarm_name: String,
    pub last_triggered_at: String,
    pub trigger_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopServerPop {
    pub players: Option<u32>,
    pub max_players: Option<u32>,
    #[serde(default)]
    pub hidden_players: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopFeedEvent {
    pub id: String,
    pub event_type: FeedEventType,
    pub player_name: String,
    pub created_at: String,
    pub tracker_names: Vec<String>,
    #[serde(default)]
    pub bm_hidden: bool,
    #[serde(default)]
    pub bm_premium: bool,
}

fn default_feed_slots() -> u8 {
    5
}

fn default_overlay_opacity() -> f32 {
    0.88
}

fn default_overlay_text_opacity() -> f32 {
    1.0
}

fn default_overlay_scale() -> f32 {
    1.0
}

fn default_toast_duration_secs() -> u8 {
    3
}

fn default_toast_scale() -> f32 {
    1.0
}

fn default_toast_opacity() -> f32 {
    0.95
}

fn default_toast_text_opacity() -> f32 {
    1.0
}

fn default_tracker_sound_volume() -> f32 {
    0.45
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    pub id: String,
    pub label: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub is_primary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedConfig {
    pub selected_wipe_id: Option<String>,
    /// Keyed by `wipeId -> trackerId -> TrackerAlertPrefs`.
    pub tracker_prefs_by_wipe: HashMap<String, HashMap<String, TrackerAlertPrefs>>,
    /// Local raid alarm settings (never synced across devices).
    pub raid_alarm_enabled: bool,
    pub raid_siren_volume: f32,
    #[serde(default)]
    pub raid_alarm_repeat: bool,
    #[serde(default)]
    pub raid_alarm_custom_path: Option<String>,
    /// Optional subtle audio ping for tracker online/offline/rename alerts.
    #[serde(default)]
    pub tracker_sound_enabled: bool,
    #[serde(default = "default_tracker_sound_volume")]
    pub tracker_sound_volume: f32,
    #[serde(default)]
    pub tracker_sound_custom_path: Option<String>,
    #[serde(default)]
    pub overlay_visible: bool,
    pub overlay_locked: bool,
    #[serde(default = "default_overlay_opacity")]
    pub overlay_opacity: f32,
    #[serde(default = "default_overlay_text_opacity")]
    pub overlay_text_opacity: f32,
    #[serde(default = "default_overlay_scale")]
    pub overlay_scale: f32,
    #[serde(default = "default_true")]
    pub overlay_show_tracked: bool,
    #[serde(default = "default_true")]
    pub overlay_show_server_pop: bool,
    #[serde(default = "default_true")]
    pub overlay_show_bm_premium: bool,
    #[serde(default = "default_true")]
    pub overlay_feed_enabled: bool,
    #[serde(default = "default_feed_slots")]
    pub overlay_feed_slots: u8,
    #[serde(default)]
    pub overlay_monitor_id: Option<String>,
    #[serde(default)]
    pub overlay_x: Option<i32>,
    #[serde(default)]
    pub overlay_y: Option<i32>,
    #[serde(default)]
    pub overlay_width: Option<u32>,
    #[serde(default)]
    pub overlay_height: Option<u32>,
    /// Bounded local incident dedup ledger: `"<wipeId>:<incidentId>" -> maxSeenTriggerCount`.
    pub seen_incidents: HashMap<String, u32>,
    /// Bounded local dedup ledger of recently notified Steam ban `event_id`s.
    #[serde(default)]
    pub seen_ban_events: Vec<String>,
    /// Notify when a tracked or attested player from the active wipe receives a new Steam ban.
    #[serde(default = "default_true")]
    pub ban_alerts_enabled: bool,
    /// Quickly mute tracker online/offline/rename notifications on this device.
    #[serde(default)]
    pub notifications_paused: bool,
    /// Optional epoch timestamp (ms) until which notifications are snoozed.
    #[serde(default)]
    pub notifications_snooze_until_ms: Option<u64>,
    /// Privacy mode: applies user-selected Streamer Mode protections.
    #[serde(default)]
    pub streamer_mode: bool,
    #[serde(default = "default_true")]
    pub streamer_hide_overlay: bool,
    #[serde(default)]
    pub streamer_hide_toasts: bool,
    #[serde(default = "default_true")]
    pub streamer_mask_names: bool,
    #[serde(default = "default_true")]
    pub streamer_mask_wipe: bool,
    /// Use RustWatch-themed floating HUD toast popups instead of native OS notifications.
    #[serde(default = "default_true")]
    pub use_custom_toasts: bool,
    /// How long non-critical floating HUD toasts remain visible (seconds, 3..=30).
    #[serde(default = "default_toast_duration_secs")]
    pub toast_duration_secs: u8,
    /// Compact single-line HUD toast layout to use less screen space.
    #[serde(default)]
    pub toast_condensed: bool,
    /// Scale multiplier for floating HUD notifications (0.7..=1.5).
    #[serde(default = "default_toast_scale")]
    pub toast_scale: f32,
    /// Screen corner anchor for floating HUD notifications.
    #[serde(default)]
    pub toast_corner: ToastCorner,
    /// Background opacity for floating HUD notifications (0.0..=1.0).
    #[serde(default = "default_toast_opacity")]
    pub toast_opacity: f32,
    /// Text opacity for floating HUD notifications (0.2..=1.0).
    #[serde(default = "default_toast_text_opacity")]
    pub toast_text_opacity: f32,
    /// Pass mouse clicks through non-critical HUD notifications to the game below.
    #[serde(default = "default_true")]
    pub toast_click_through: bool,
    /// Set right before a silent auto-update relaunch so the settings window stays hidden.
    #[serde(default)]
    pub start_hidden_once: bool,
}

impl Default for PersistedConfig {
    fn default() -> Self {
        Self {
            selected_wipe_id: None,
            tracker_prefs_by_wipe: HashMap::new(),
            raid_alarm_enabled: true,
            raid_siren_volume: 0.8,
            raid_alarm_repeat: false,
            raid_alarm_custom_path: None,
            tracker_sound_enabled: false,
            tracker_sound_volume: default_tracker_sound_volume(),
            tracker_sound_custom_path: None,
            overlay_visible: false,
            overlay_locked: true,
            overlay_opacity: 0.88,
            overlay_text_opacity: 1.0,
            overlay_scale: 1.0,
            overlay_show_tracked: true,
            overlay_show_server_pop: true,
            overlay_show_bm_premium: true,
            overlay_feed_enabled: true,
            overlay_feed_slots: 5,
            overlay_monitor_id: None,
            overlay_x: None,
            overlay_y: None,
            overlay_width: None,
            overlay_height: None,
            seen_incidents: HashMap::new(),
            seen_ban_events: Vec::new(),
            ban_alerts_enabled: true,
            notifications_paused: false,
            notifications_snooze_until_ms: None,
            streamer_mode: false,
            streamer_hide_overlay: true,
            streamer_hide_toasts: false,
            streamer_mask_names: true,
            streamer_mask_wipe: true,
            use_custom_toasts: true,
            toast_duration_secs: default_toast_duration_secs(),
            toast_condensed: false,
            toast_scale: default_toast_scale(),
            toast_corner: ToastCorner::default(),
            toast_opacity: default_toast_opacity(),
            toast_text_opacity: default_toast_text_opacity(),
            toast_click_through: true,
            start_hidden_once: false,
        }
    }
}

impl PersistedConfig {
    fn config_path() -> Option<PathBuf> {
        dirs::config_dir().map(|dir| dir.join("rustwatch-desktop").join("config.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = Self::config_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let Ok(json) = serde_json::to_string_pretty(self) else {
            return;
        };
        let tmp_path = path.with_extension("json.tmp");
        if fs::write(&tmp_path, &json).is_ok() {
            if fs::rename(&tmp_path, &path).is_err() {
                // Fallback for platforms where renaming over an existing file fails.
                let _ = fs::write(&path, &json);
                let _ = fs::remove_file(&tmp_path);
            }
        } else {
            let _ = fs::write(&path, &json);
        }
    }

    /// Returns `true` when `trigger_count` advances past the previously seen count.
    /// Caller is responsible for persisting the config outside the mutex lock.
    pub fn record_incident(&mut self, wipe_id: &str, incident_id: &str, trigger_count: u32) -> bool {
        let key = format!("{wipe_id}:{incident_id}");
        let prev = self.seen_incidents.get(&key).copied().unwrap_or(0);
        if trigger_count <= prev {
            return false;
        }
        if self.seen_incidents.len() >= 200 {
            let prefix = format!("{wipe_id}:");
            self.seen_incidents.retain(|k, _| k.starts_with(&prefix));
            if self.seen_incidents.len() >= 200 {
                if let Some(evict_key) = self.seen_incidents.keys().find(|k| *k != &key).cloned() {
                    self.seen_incidents.remove(&evict_key);
                }
            }
        }
        self.seen_incidents.insert(key, trigger_count);
        true
    }

    /// Returns `true` the first time `event_id` is seen, keeping a bounded FIFO ledger.
    pub fn record_ban_event(&mut self, event_id: &str) -> bool {
        if self.seen_ban_events.iter().any(|id| id == event_id) {
            return false;
        }
        if self.seen_ban_events.len() >= 200 {
            let overflow = self.seen_ban_events.len() - 199;
            self.seen_ban_events.drain(0..overflow);
        }
        self.seen_ban_events.push(event_id.to_string());
        true
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopAppState {
    pub signed_in: bool,
    pub pending_auth_url: Option<String>,
    pub connection_status: ConnectionStatus,
    pub status_message: Option<String>,
    pub wipes: Vec<DesktopWipe>,
    pub selected_wipe_id: Option<String>,
    pub presence_known: bool,
    pub trackers_available: bool,
    pub alarms_available: bool,
    pub trackers: Vec<DesktopTracker>,
    pub tracker_prefs: HashMap<String, TrackerAlertPrefs>,
    pub raid_alarm_enabled: bool,
    pub raid_siren_volume: f32,
    pub raid_alarm_repeat: bool,
    pub raid_alarm_custom_path: Option<String>,
    pub raid_alarm_custom_missing: bool,
    pub tracker_sound_enabled: bool,
    pub tracker_sound_volume: f32,
    pub tracker_sound_custom_path: Option<String>,
    pub tracker_sound_custom_missing: bool,
    #[serde(default)]
    pub overlay_visible: bool,
    pub overlay_locked: bool,
    pub overlay_layer_shell: bool,
    pub overlay_pos_x_pct: f32,
    pub overlay_pos_y_pct: f32,
    pub overlay_width_px: u32,
    pub overlay_opacity: f32,
    pub overlay_text_opacity: f32,
    pub overlay_scale: f32,
    pub overlay_show_tracked: bool,
    pub overlay_show_server_pop: bool,
    pub overlay_show_bm_premium: bool,
    pub overlay_feed_enabled: bool,
    pub overlay_feed_slots: u8,
    pub overlay_monitor_id: Option<String>,
    pub monitors: Vec<MonitorInfo>,
    pub notifications_paused: bool,
    pub notifications_snooze_until_ms: Option<u64>,
    pub ban_alerts_enabled: bool,
    pub streamer_mode: bool,
    pub streamer_hide_overlay: bool,
    pub streamer_hide_toasts: bool,
    pub streamer_mask_names: bool,
    pub streamer_mask_wipe: bool,
    pub use_custom_toasts: bool,
    pub toast_duration_secs: u8,
    pub toast_condensed: bool,
    pub toast_scale: f32,
    pub toast_corner: ToastCorner,
    pub toast_opacity: f32,
    pub toast_text_opacity: f32,
    pub toast_click_through: bool,
    pub unique_online_count: Option<usize>,
    pub server_players: Option<u32>,
    pub server_max_players: Option<u32>,
    pub server_hidden_players: Option<u32>,
    pub recent_feed: Vec<DesktopFeedEvent>,
    pub active_raid_banner: Option<ActiveAlarmBanner>,
    pub siren_playing: bool,
    pub autostart_enabled: bool,
    pub pending_instance_switch: Option<PendingInstanceSwitch>,
    pub update: DesktopUpdateState,
}

/// Deduplicated unique online count across active, overlay-visible trackers.
pub fn compute_unique_online_count(
    presence_known: bool,
    trackers: &[DesktopTracker],
    prefs: &HashMap<String, TrackerAlertPrefs>,
) -> Option<usize> {
    if !presence_known {
        return None;
    }
    let mut online_ids: HashSet<&str> = HashSet::new();
    for tracker in trackers {
        if !tracker.is_active {
            continue;
        }
        let show = prefs
            .get(&tracker.id)
            .map(|p| p.show_in_overlay)
            .unwrap_or(true);
        if !show {
            continue;
        }
        for member in &tracker.members {
            if member.status == MemberStatus::Online {
                online_ids.insert(member.id.as_str());
            }
        }
    }
    Some(online_ids.len())
}
