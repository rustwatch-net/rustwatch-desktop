declare global {
    const __APP_VERSION__: string;
    const __BUILD_DATE__: string;
}

export type MemberStatus = 'online' | 'on-other-server' | 'offline' | 'private' | 'unknown';

export interface DesktopWipe {
    id: string;
    name: string | null;
    guildId: string;
    guildName: string | null;
    serverIp: string | null;
    serverPort: number | null;
    activatedAt: string | null;
}

export interface TrackerMember {
    id: string;
    name: string;
    status: MemberStatus;
    statusSince: string | null;
}

export interface DesktopTracker {
    id: string;
    name: string;
    clanTag: string | null;
    groupId: string | null;
    isActive: boolean;
    onlineCount: number | null;
    totalCount: number;
    members: TrackerMember[];
}

export interface TrackerAlertPrefs {
    notifyOnline: boolean;
    notifyOffline: boolean;
    notifyNameChange: boolean;
    showInOverlay: boolean;
}

export interface ActiveAlarmBanner {
    incidentId: string;
    alarmId: string;
    alarmName: string;
    lastTriggeredAt: string;
    triggerCount: number;
}

export interface MonitorInfo {
    id: string;
    label: string;
    x: number;
    y: number;
    width: number;
    height: number;
    isPrimary: boolean;
}

export interface DesktopFeedEvent {
    id: string;
    eventType: 'join' | 'leave';
    playerName: string;
    createdAt: string;
    trackerNames: string[];
    bmHidden: boolean;
    bmPremium: boolean;
}

export type ToastKind = 'online' | 'offline' | 'rename' | 'ban' | 'raid_alarm' | 'update' | 'info';

export type ToastCorner = 'top_left' | 'top_right' | 'bottom_left' | 'bottom_right';

export type UpdateStatus =
    | 'idle'
    | 'checking'
    | 'downloading'
    | 'installing'
    | 'ready_to_restart'
    | 'up_to_date'
    | 'unavailable'
    | 'error';

export interface DesktopUpdateState {
    enabled: boolean;
    status: UpdateStatus;
    version: string | null;
    downloadedBytes: number;
    totalBytes: number | null;
    percent: number | null;
    message: string | null;
}

export interface PendingInstanceSwitch {
    execPath: string;
    fileName: string;
}

export interface DesktopToast {
    id: number;
    kind: ToastKind;
    title: string;
    body: string;
    trackerName: string | null;
    critical: boolean;
    durationMs: number;
}

export interface DesktopToastSnapshot {
    toasts: DesktopToast[];
    condensed: boolean;
    scale: number;
    corner: ToastCorner;
    opacity: number;
    textOpacity: number;
    clickThrough: boolean;
}

export interface DesktopAppState {
    signedIn: boolean;
    pendingAuthUrl: string | null;
    connectionStatus: 'signed_out' | 'connecting' | 'connected' | 'reconnecting' | 'degraded';
    statusMessage: string | null;
    wipes: DesktopWipe[];
    selectedWipeId: string | null;
    presenceKnown: boolean;
    trackersAvailable: boolean;
    alarmsAvailable: boolean;
    trackers: DesktopTracker[];
    trackerPrefs: Record<string, TrackerAlertPrefs>;
    raidAlarmEnabled: boolean;
    raidSirenVolume: number;
    raidAlarmRepeat: boolean;
    raidAlarmCustomPath: string | null;
    raidAlarmCustomMissing: boolean;
    trackerSoundEnabled: boolean;
    trackerSoundVolume: number;
    trackerSoundCustomPath: string | null;
    trackerSoundCustomMissing: boolean;
    overlayVisible: boolean;
    overlayLocked: boolean;
    overlayLayerShell: boolean;
    overlayPosXPct: number;
    overlayPosYPct: number;
    overlayWidthPx: number;
    overlayOpacity: number;
    overlayTextOpacity: number;
    overlayScale: number;
    overlayShowTracked: boolean;
    overlayShowServerPop: boolean;
    overlayShowBmPremium: boolean;
    overlayFeedEnabled: boolean;
    overlayFeedSlots: number;
    overlayMonitorId: string | null;
    monitors: MonitorInfo[];
    notificationsPaused: boolean;
    notificationsSnoozeUntilMs: number | null;
    banAlertsEnabled: boolean;
    streamerMode: boolean;
    streamerHideOverlay: boolean;
    streamerHideToasts: boolean;
    streamerMaskNames: boolean;
    streamerMaskWipe: boolean;
    useCustomToasts: boolean;
    toastDurationSecs: number;
    toastCondensed: boolean;
    toastScale: number;
    toastCorner: ToastCorner;
    toastOpacity: number;
    toastTextOpacity: number;
    toastClickThrough: boolean;
    uniqueOnlineCount: number | null;
    serverPlayers: number | null;
    serverMaxPlayers: number | null;
    serverHiddenPlayers: number | null;
    recentFeed: DesktopFeedEvent[];
    activeRaidBanner: ActiveAlarmBanner | null;
    sirenPlaying: boolean;
    autostartEnabled: boolean;
    pendingInstanceSwitch: PendingInstanceSwitch | null;
    update: DesktopUpdateState;
}
