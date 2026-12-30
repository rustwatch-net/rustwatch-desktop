import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { DesktopAppState, DesktopUpdateState, ToastCorner, TrackerAlertPrefs } from './types';

type SettingsTab = 'wipe' | 'alerts' | 'overlay' | 'general';

function formatMegabytes(bytes: number): string {
    return (bytes / (1024 * 1024)).toFixed(1);
}

function audioFileLabel(path: string | null, fallback: string): string {
    if (!path) return fallback;
    const parts = path.split(/[/\\]/);
    return parts[parts.length - 1] || path;
}

function formatSnoozeRemaining(untilMs: number | null): string | null {
    if (!untilMs) return null;
    const remMs = untilMs - Date.now();
    if (remMs <= 0) return null;
    const mins = Math.max(1, Math.ceil(remMs / 60_000));
    if (mins >= 60) {
        const hrs = Math.floor(mins / 60);
        const remMins = mins % 60;
        return remMins > 0 ? `${hrs}h ${remMins}m` : `${hrs}h`;
    }
    return `${mins}m`;
}

const DEFAULT_UPDATE_STATE: DesktopUpdateState = {
    enabled: true,
    status: 'idle',
    version: null,
    downloadedBytes: 0,
    totalBytes: null,
    percent: null,
    message: null,
};

const DEFAULT_PREFS: TrackerAlertPrefs = {
    notifyOnline: true,
    notifyOffline: true,
    notifyNameChange: true,
    showInOverlay: true,
};

const TOAST_CORNERS: ReadonlyArray<{ id: ToastCorner; label: string }> = [
    { id: 'top_left', label: 'Top Left' },
    { id: 'top_right', label: 'Top Right' },
    { id: 'bottom_left', label: 'Bottom Left' },
    { id: 'bottom_right', label: 'Bottom Right' },
];

const STATUS_LABELS: Record<DesktopAppState['connectionStatus'], string> = {
    signed_out: 'Signed Out',
    connecting: 'Connecting',
    connected: 'Live',
    reconnecting: 'Reconnecting',
    degraded: 'Degraded',
};

function ToggleSwitch({
    checked,
    onChange,
    label,
    hint,
    disabled,
    title,
}: {
    checked: boolean;
    onChange: (next: boolean) => void;
    label: string;
    hint?: string;
    disabled?: boolean;
    title?: string;
}) {
    return (
        <label className={disabled ? 'rw-toggle-row rw-toggle-disabled' : 'rw-toggle-row'} title={title}>
            <span className="rw-toggle-copy">
                <span className="rw-toggle-label">{label}</span>
                {hint && <span className="muted">{hint}</span>}
            </span>
            <span className="rw-switch">
                <input
                    type="checkbox"
                    checked={checked}
                    disabled={disabled}
                    onChange={(e) => onChange(e.target.checked)}
                />
                <span className="rw-switch-track" aria-hidden="true">
                    <span className="rw-switch-thumb" />
                </span>
            </span>
        </label>
    );
}

export function SettingsApp() {
    const [state, setState] = useState<DesktopAppState | null>(null);
    const [activeTab, setActiveTab] = useState<SettingsTab>('wipe');
    const [busy, setBusy] = useState(false);
    const [copiedLink, setCopiedLink] = useState(false);
    const [copiedConnect, setCopiedConnect] = useState(false);
    const [confirmReset, setConfirmReset] = useState(false);
    const [canScrollDown, setCanScrollDown] = useState(false);
    const [error, setError] = useState<string | null>(null);
    const panelRef = useRef<HTMLElement | null>(null);

    const updateScrollCue = () => {
        const el = panelRef.current;
        if (!el) {
            setCanScrollDown(false);
            return;
        }
        setCanScrollDown(el.scrollHeight - el.clientHeight - el.scrollTop > 8);
    };

    useEffect(() => {
        if (panelRef.current) {
            panelRef.current.scrollTop = 0;
        }
        const raf = window.requestAnimationFrame(updateScrollCue);
        return () => window.cancelAnimationFrame(raf);
    }, [activeTab]);

    useEffect(() => {
        const raf = window.requestAnimationFrame(updateScrollCue);
        window.addEventListener('resize', updateScrollCue);
        const el = panelRef.current;
        const observer =
            el && typeof ResizeObserver !== 'undefined'
                ? new ResizeObserver(updateScrollCue)
                : null;
        if (el && observer) {
            observer.observe(el);
        }
        return () => {
            window.cancelAnimationFrame(raf);
            window.removeEventListener('resize', updateScrollCue);
            observer?.disconnect();
        };
    }, [activeTab, state]);

    useEffect(() => {
        void invoke<DesktopAppState>('get_state').then(setState);
        const unlisten = listen<DesktopAppState>('state_updated', (event) => {
            setState(event.payload);
        });
        return () => {
            void unlisten.then((fn) => fn());
        };
    }, []);

    async function runAction(action: () => Promise<void>) {
        setError(null);
        setBusy(true);
        try {
            await action();
        } catch (err) {
            setError(err instanceof Error ? err.message : String(err));
        } finally {
            setBusy(false);
        }
    }

    if (!state) {
        return <div className="app-shell muted">Loading RustWatch Desktop...</div>;
    }

    const activeTrackers = state.trackers.filter((t) => t.isActive);
    const selectedWipe = state.wipes.find((w) => w.id === state.selectedWipeId) ?? null;
    const hasServerConnect = Boolean(selectedWipe?.serverIp?.trim());
    const serverConnectCmd = hasServerConnect
        ? selectedWipe?.serverPort
            ? `client.connect ${selectedWipe.serverIp}:${selectedWipe.serverPort}`
            : `client.connect ${selectedWipe?.serverIp}`
        : null;

    const useCustomToasts = state.useCustomToasts ?? true;
    const toastCondensed = state.toastCondensed ?? false;
    const toastScale = state.toastScale ?? 1;
    const toastCorner: ToastCorner = state.toastCorner ?? 'bottom_right';
    const toastOpacity = state.toastOpacity ?? 0.95;
    const toastTextOpacity = state.toastTextOpacity ?? 1;
    const toastClickThrough = state.toastClickThrough ?? true;
    const updateToastAppearance = (patch: {
        condensed?: boolean;
        scale?: number;
        corner?: ToastCorner;
        opacity?: number;
        textOpacity?: number;
        clickThrough?: boolean;
    }) =>
        void invoke('set_toast_appearance', {
            condensed: patch.condensed ?? toastCondensed,
            scale: patch.scale ?? toastScale,
            corner: patch.corner ?? toastCorner,
            opacity: patch.opacity ?? toastOpacity,
            textOpacity: patch.textOpacity ?? toastTextOpacity,
            clickThrough: patch.clickThrough ?? toastClickThrough,
        });
    const snoozeLeft = formatSnoozeRemaining(state.notificationsSnoozeUntilMs ?? null);
    const update = state.update ?? DEFAULT_UPDATE_STATE;
    const updateBusy =
        update.status === 'checking' ||
        update.status === 'downloading' ||
        update.status === 'installing';

    return (
        <div className="app-shell">
            <header className="rw-masthead">
                <div className="rw-brand">
                    <span className="rw-brand-bar" aria-hidden="true" />
                    <div className="rw-brand-stack">
                        <div className="rw-brand-row">
                            <h1 className="rw-wordmark">RustWatch</h1>
                            <span className="rw-badge">Desktop</span>
                            {state.streamerMode && (
                                <span
                                    className="rw-badge rw-badge-warn"
                                    title="Streamer Mode is active — overlay hidden and alert names masked"
                                >
                                    Privacy
                                </span>
                            )}
                        </div>
                        <span className="rw-build-meta" title={`Version ${__APP_VERSION__}, built ${__BUILD_DATE__}`}>
                            {`v${__APP_VERSION__} · ${__BUILD_DATE__}`}
                        </span>
                    </div>
                </div>
                <div className="rw-masthead-right">
                    <span className={`rw-status-pill rw-status-${state.connectionStatus}`}>
                        <span className={`dot dot-${state.connectionStatus}`} />
                        {STATUS_LABELS[state.connectionStatus]}
                    </span>
                    {update.status !== 'downloading' &&
                        update.status !== 'installing' &&
                        update.status !== 'ready_to_restart' && (
                            <button
                                type="button"
                                className={
                                    update.status === 'up_to_date'
                                        ? 'rw-update-trigger rw-update-trigger-ok'
                                        : 'rw-update-trigger'
                                }
                                disabled={!update.enabled || updateBusy}
                                title={
                                    !update.enabled
                                        ? 'Auto-updates are only enabled in official GitHub Release builds'
                                        : update.status === 'up_to_date'
                                          ? 'You are on the latest release (click to check again)'
                                          : 'Check GitHub Releases for a newer version'
                                }
                                onClick={() => void invoke('check_for_updates')}
                            >
                                {update.status === 'checking'
                                    ? 'Checking...'
                                    : update.status === 'up_to_date'
                                      ? 'Up to Date'
                                      : 'Check for Updates'}
                            </button>
                        )}
                </div>
            </header>

            {update.status === 'downloading' && (
                <div className="rw-callout rw-callout-info rw-update-banner" role="status">
                    <div className="row">
                        <div className="rw-update-title">
                            <span className="dot dot-info-pulse" />
                            <strong>Downloading Update</strong>
                            {update.version && (
                                <span className="rw-update-version">{`v${update.version}`}</span>
                            )}
                        </div>
                        <span className="rw-update-pct tabular">
                            {update.percent !== null ? `${update.percent}%` : '—'}
                        </span>
                    </div>
                    <div
                        className="rw-progress-track"
                        role="progressbar"
                        aria-valuemin={0}
                        aria-valuemax={100}
                        aria-valuenow={update.percent ?? undefined}
                    >
                        <div
                            className={
                                update.percent !== null
                                    ? 'rw-progress-fill'
                                    : 'rw-progress-fill rw-progress-indeterminate'
                            }
                            style={update.percent !== null ? { width: `${update.percent}%` } : undefined}
                        />
                    </div>
                    <span className="muted">
                        {update.totalBytes ? (
                            <>
                                <span className="rw-update-bytes tabular">
                                    {`${formatMegabytes(update.downloadedBytes)} / ${formatMegabytes(update.totalBytes)} MB`}
                                </span>
                                {' · RustWatch stays live while downloading.'}
                            </>
                        ) : (
                            'Downloading signed release package...'
                        )}
                    </span>
                </div>
            )}

            {update.status === 'installing' && (
                <div className="rw-callout rw-callout-info rw-update-banner" role="status">
                    <div className="row">
                        <div className="rw-update-title">
                            <span className="dot dot-info-pulse" />
                            <strong>Installing Update</strong>
                            {update.version && (
                                <span className="rw-update-version">{`v${update.version}`}</span>
                            )}
                        </div>
                        <span className="rw-update-pct tabular">100%</span>
                    </div>
                    <div className="rw-progress-track" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={100}>
                        <div className="rw-progress-fill rw-progress-indeterminate" />
                    </div>
                    <span className="muted">Verifying signature and staging the new build...</span>
                </div>
            )}

            {update.status === 'ready_to_restart' && (
                <div className="rw-callout rw-callout-success rw-update-banner" role="status">
                    <div className="row">
                        <div className="rw-update-title">
                            <span className="dot dot-connected" />
                            <strong>Update Ready</strong>
                            {update.version && (
                                <span className="rw-update-version">{`v${update.version}`}</span>
                            )}
                        </div>
                        <button
                            type="button"
                            className="btn btn-primary btn-compact"
                            disabled={busy}
                            onClick={() => void runAction(() => invoke('restart_to_update'))}
                        >
                            Restart Now
                        </button>
                    </div>
                    <span className="muted">
                        Restart RustWatch Desktop to apply the new version.
                    </span>
                </div>
            )}

            {update.status === 'error' && update.message && (
                <div className="rw-callout rw-callout-danger rw-update-banner" role="alert">
                    <div className="row">
                        <div className="rw-update-title">
                            <span className="dot dot-danger" />
                            <strong>Update Failed</strong>
                        </div>
                        <div className="rw-update-actions">
                            <button
                                type="button"
                                className="btn btn-compact"
                                onClick={() => void invoke('check_for_updates')}
                            >
                                Retry
                            </button>
                            <button
                                type="button"
                                className="rw-toast-close"
                                aria-label="Dismiss update error"
                                onClick={() => void invoke('dismiss_update_error')}
                            >
                                ×
                            </button>
                        </div>
                    </div>
                    <span className="muted">{update.message}</span>
                </div>
            )}

            {state.pendingInstanceSwitch && (
                <div className="rw-callout rw-callout-info rw-update-banner" role="alert">
                    <div className="row">
                        <div className="rw-update-title">
                            <span className="dot dot-info-pulse" />
                            <strong>Another Build Opened</strong>
                        </div>
                        <button
                            type="button"
                            className="rw-toast-close"
                            aria-label="Keep current build"
                            onClick={() => void invoke('dismiss_instance_switch')}
                        >
                            ×
                        </button>
                    </div>
                    <span className="muted" title={state.pendingInstanceSwitch.execPath}>
                        {`${state.pendingInstanceSwitch.fileName} was launched while this instance (v${__APP_VERSION__}) is running.`}
                    </span>
                    <div className="row row-wrap">
                        <button
                            type="button"
                            className="btn btn-primary btn-compact"
                            disabled={busy}
                            onClick={() =>
                                void runAction(() => invoke('switch_to_launched_instance'))
                            }
                        >
                            Restart with Opened Build
                        </button>
                        <button
                            type="button"
                            className="btn btn-ghost btn-compact"
                            onClick={() => void invoke('dismiss_instance_switch')}
                        >
                            Keep Current
                        </button>
                    </div>
                </div>
            )}

            {error && (
                <div className="rw-callout rw-callout-danger" role="alert">
                    {error}
                </div>
            )}
            {state.statusMessage && (
                <div className="rw-callout">{state.statusMessage}</div>
            )}

            {state.activeRaidBanner && (
                <div className="rw-callout rw-callout-danger rw-raid-banner" role="alert">
                    <div className="row">
                        <div className="rw-raid-title">
                            <span className="dot dot-danger-pulse" />
                            <strong>
                                {state.streamerMode && state.streamerMaskNames
                                    ? 'RAID ALARM TRIGGERED'
                                    : `RAID ALARM: ${state.activeRaidBanner.alarmName}`}
                            </strong>
                        </div>
                        <button
                            type="button"
                            className="btn btn-danger btn-compact"
                            onClick={() => void runAction(() => invoke('silence_raid_alarm'))}
                        >
                            Silence
                        </button>
                    </div>
                    <span className="muted tabular">
                        {`Triggered ${state.activeRaidBanner.triggerCount}x · Silencing stops audio on this computer only.`}
                    </span>
                </div>
            )}

            {!state.signedIn ? (
                <section className="rw-section">
                    <div className="rw-section-header">
                        <h2 className="rw-section-title">Session</h2>
                    </div>
                    <div className="card">
                        <div className="rw-signin-copy">
                            <strong>Sign In with RustWatch</strong>
                            <span className="muted">
                                Opens rustwatch.net in your browser to approve a scoped read-only
                                desktop session. Credentials stay in your OS keychain.
                            </span>
                        </div>
                        <button
                            type="button"
                            className="btn btn-primary"
                            disabled={busy}
                            onClick={() => {
                                setCopiedLink(false);
                                void runAction(() => invoke('sign_in'));
                            }}
                        >
                            {busy ? 'Waiting for Browser Approval...' : 'Sign In with RustWatch'}
                        </button>
                        {state.pendingAuthUrl && (
                            <div className="row row-wrap">
                                <button
                                    type="button"
                                    className="btn btn-compact"
                                    onClick={() => {
                                        if (state.pendingAuthUrl) {
                                            void navigator.clipboard.writeText(state.pendingAuthUrl).then(() => {
                                                setCopiedLink(true);
                                                window.setTimeout(() => setCopiedLink(false), 2500);
                                            });
                                        }
                                    }}
                                >
                                    {copiedLink ? 'Sign-In Link Copied' : 'Copy Sign-In Link'}
                                </button>
                                <button
                                    type="button"
                                    className="btn btn-ghost btn-compact"
                                    onClick={() => void invoke('cancel_sign_in')}
                                >
                                    Cancel
                                </button>
                            </div>
                        )}
                    </div>
                </section>
            ) : (
                <>
                    <nav className="rw-tabs" role="tablist" aria-label="Settings sections">
                        <button
                            type="button"
                            role="tab"
                            aria-selected={activeTab === 'wipe'}
                            className={activeTab === 'wipe' ? 'rw-tab rw-tab-active' : 'rw-tab'}
                            onClick={() => setActiveTab('wipe')}
                        >
                            <span>Wipe</span>
                            {state.notificationsPaused && (
                                <span
                                    className="rw-tab-dot rw-tab-dot-warn"
                                    title="Tracker notifications are paused"
                                />
                            )}
                        </button>
                        <button
                            type="button"
                            role="tab"
                            aria-selected={activeTab === 'alerts'}
                            className={activeTab === 'alerts' ? 'rw-tab rw-tab-active' : 'rw-tab'}
                            onClick={() => setActiveTab('alerts')}
                        >
                            <span>Alerts</span>
                            {(state.raidAlarmCustomMissing ||
                                (state.trackerSoundEnabled && state.trackerSoundCustomMissing)) && (
                                <span
                                    className="rw-tab-dot rw-tab-dot-warn"
                                    title="Custom audio file missing — using default"
                                />
                            )}
                        </button>
                        <button
                            type="button"
                            role="tab"
                            aria-selected={activeTab === 'overlay'}
                            className={activeTab === 'overlay' ? 'rw-tab rw-tab-active' : 'rw-tab'}
                            onClick={() => setActiveTab('overlay')}
                        >
                            <span>Overlay</span>
                            {state.overlayVisible &&
                                !state.overlayLocked &&
                                !(state.streamerMode && state.streamerHideOverlay) && (
                                <span
                                    className="rw-tab-dot rw-tab-dot-warn"
                                    title="Overlay is unlocked for dragging"
                                />
                            )}
                        </button>
                        <button
                            type="button"
                            role="tab"
                            aria-selected={activeTab === 'general'}
                            className={activeTab === 'general' ? 'rw-tab rw-tab-active' : 'rw-tab'}
                            onClick={() => setActiveTab('general')}
                        >
                            <span>General</span>
                            {state.streamerMode && (
                                <span
                                    className="rw-tab-dot rw-tab-dot-warn"
                                    title="Streamer Mode is active"
                                />
                            )}
                        </button>
                    </nav>

                    <div className={canScrollDown ? 'rw-tab-panel-wrap rw-can-scroll-down' : 'rw-tab-panel-wrap'}>
                    <main
                        ref={panelRef}
                        className="rw-tab-panel"
                        role="tabpanel"
                        onScroll={updateScrollCue}
                    >
                        {activeTab === 'wipe' && (
                            <>
                                <section className="rw-section">
                                    <div className="rw-section-header">
                                        <h2 className="rw-section-title">Active Wipe</h2>
                                        <div className="rw-header-actions">
                                            {hasServerConnect && (
                                                <button
                                                    type="button"
                                                    className="btn btn-compact"
                                                    title={
                                                        state.streamerMode && state.streamerMaskWipe
                                                            ? 'Copy Rust client.connect command'
                                                            : `Copy ${serverConnectCmd}`
                                                    }
                                                    onClick={() => {
                                                        void runAction(async () => {
                                                            await invoke('copy_server_connect');
                                                            setCopiedConnect(true);
                                                            window.setTimeout(() => setCopiedConnect(false), 2000);
                                                        });
                                                    }}
                                                >
                                                    {copiedConnect ? 'Copied' : 'Copy Connect'}
                                                </button>
                                            )}
                                            <button
                                                type="button"
                                                className="btn btn-compact"
                                                disabled={busy}
                                                onClick={() => void runAction(() => invoke('refresh_wipes'))}
                                            >
                                                Refresh
                                            </button>
                                        </div>
                                    </div>
                                    <div className="card">
                                        <select
                                            className="select"
                                            value={state.selectedWipeId ?? ''}
                                            onChange={(e) => {
                                                const wipeId = e.target.value || null;
                                                void runAction(() => invoke('select_wipe', { wipeId }));
                                            }}
                                        >
                                            <option value="">Select an active wipe...</option>
                                            {state.wipes.map((w, idx) => (
                                                <option key={w.id} value={w.id}>
                                                    {state.streamerMode && state.streamerMaskWipe
                                                        ? `Active Wipe #${idx + 1} (Hidden)`
                                                        : `${w.guildName ? `${w.guildName} — ` : ''}${w.name ?? `Wipe #${w.id}`}`}
                                                </option>
                                            ))}
                                        </select>
                                        {state.selectedWipeId && (
                                            <div className="rw-wipe-metrics">
                                                <span className="rw-metric-group tabular">
                                                    {state.presenceKnown && state.uniqueOnlineCount !== null
                                                        ? `${state.uniqueOnlineCount} tracked online`
                                                        : 'Presence unavailable'}
                                                    {state.serverPlayers !== null && state.serverMaxPlayers !== null
                                                        ? ` · ${state.serverPlayers}/${state.serverMaxPlayers}`
                                                        : ''}
                                                    {state.serverHiddenPlayers !== null
                                                        ? ` · BM+ ${state.serverHiddenPlayers}`
                                                        : ''}
                                                </span>
                                                <span className={state.alarmsAvailable ? 'rw-tag-live' : 'rw-tag-warn'}>
                                                    {state.alarmsAvailable ? 'Alarms live' : 'Alarms degraded'}
                                                </span>
                                            </div>
                                        )}
                                    </div>
                                </section>

                                {state.selectedWipeId && (
                                    <section className="rw-section">
                                        <div className="rw-section-header">
                                            <h2 className="rw-section-title">Trackers</h2>
                                            <div className="rw-header-actions">
                                                {!state.notificationsPaused && (
                                                    <button
                                                        type="button"
                                                        className="btn btn-compact"
                                                        title="Temporarily silence tracker alerts for 30 minutes"
                                                        onClick={() =>
                                                            void invoke('snooze_notifications', { minutes: 30 })
                                                        }
                                                    >
                                                        Snooze 30m
                                                    </button>
                                                )}
                                                <button
                                                    type="button"
                                                    className={
                                                        state.notificationsPaused
                                                            ? 'btn btn-danger btn-compact'
                                                            : 'btn btn-compact'
                                                    }
                                                    onClick={() =>
                                                        void invoke('set_notifications_paused', {
                                                            paused: !state.notificationsPaused,
                                                        })
                                                    }
                                                >
                                                    {state.notificationsPaused
                                                        ? snoozeLeft
                                                            ? `Snoozed (${snoozeLeft}) · Resume`
                                                            : 'Paused · Resume'
                                                        : 'Pause Alerts'}
                                                </button>
                                            </div>
                                        </div>
                                        <div className="card card-flush">
                                            {state.notificationsPaused && (
                                                <div className="rw-card-note rw-card-note-warn">
                                                    {snoozeLeft
                                                        ? `Tracker alerts snoozed (${snoozeLeft} remaining). Raid alarms remain active.`
                                                        : 'Tracker notifications are paused on this device (overlay still updates live).'}
                                                </div>
                                            )}
                                            {activeTrackers.length === 0 ? (
                                                <div className="rw-empty">No active trackers on this wipe.</div>
                                            ) : (
                                                <div className="tracker-list">
                                                    {activeTrackers.map((tracker, idx) => {
                                                        const prefs = state.trackerPrefs[tracker.id] ?? DEFAULT_PREFS;
                                                        const hasOnline = (tracker.onlineCount ?? 0) > 0;
                                                        const displayName =
                                                            state.streamerMode && state.streamerMaskNames
                                                                ? `Tracker #${idx + 1}`
                                                                : tracker.name;
                                                        return (
                                                            <div key={tracker.id} className="tracker-row">
                                                                <div className="tracker-ident">
                                                                    <span className="tracker-name" title={displayName}>
                                                                        {displayName}
                                                                    </span>
                                                                    <span
                                                                        className={
                                                                            hasOnline
                                                                                ? 'rw-count-badge rw-count-online tabular'
                                                                                : 'rw-count-badge tabular'
                                                                        }
                                                                    >
                                                                        {tracker.onlineCount === null
                                                                            ? `--/${tracker.totalCount}`
                                                                            : `${tracker.onlineCount}/${tracker.totalCount}`}
                                                                    </span>
                                                                </div>
                                                                <div className="tracker-toggles">
                                                                    <label className="rw-chip-check">
                                                                        <input
                                                                            type="checkbox"
                                                                            checked={prefs.notifyOnline}
                                                                            onChange={(e) =>
                                                                                void invoke('set_tracker_prefs', {
                                                                                    trackerId: tracker.id,
                                                                                    prefs: { ...prefs, notifyOnline: e.target.checked },
                                                                                })
                                                                            }
                                                                        />
                                                                        <span>Online</span>
                                                                    </label>
                                                                    <label className="rw-chip-check">
                                                                        <input
                                                                            type="checkbox"
                                                                            checked={prefs.notifyOffline}
                                                                            onChange={(e) =>
                                                                                void invoke('set_tracker_prefs', {
                                                                                    trackerId: tracker.id,
                                                                                    prefs: { ...prefs, notifyOffline: e.target.checked },
                                                                                })
                                                                            }
                                                                        />
                                                                        <span>Offline</span>
                                                                    </label>
                                                                    <label className="rw-chip-check">
                                                                        <input
                                                                            type="checkbox"
                                                                            checked={prefs.notifyNameChange}
                                                                            onChange={(e) =>
                                                                                void invoke('set_tracker_prefs', {
                                                                                    trackerId: tracker.id,
                                                                                    prefs: { ...prefs, notifyNameChange: e.target.checked },
                                                                                })
                                                                            }
                                                                        />
                                                                        <span>Renames</span>
                                                                    </label>
                                                                    <label className="rw-chip-check">
                                                                        <input
                                                                            type="checkbox"
                                                                            checked={prefs.showInOverlay}
                                                                            onChange={(e) =>
                                                                                void invoke('set_tracker_prefs', {
                                                                                    trackerId: tracker.id,
                                                                                    prefs: { ...prefs, showInOverlay: e.target.checked },
                                                                                })
                                                                            }
                                                                        />
                                                                        <span>Overlay</span>
                                                                    </label>
                                                                </div>
                                                            </div>
                                                        );
                                                    })}
                                                </div>
                                            )}
                                        </div>
                                    </section>
                                )}
                            </>
                        )}

                        {activeTab === 'alerts' && (
                            <>
                                <section className="rw-section">
                                    <div className="rw-section-header">
                                        <h2 className="rw-section-title">Notifications</h2>
                                        <div className="rw-header-actions">
                                            <button
                                                type="button"
                                                className="btn btn-compact"
                                                onClick={() => void invoke('test_ban_notification')}
                                            >
                                                Test Ban
                                            </button>
                                            <button
                                                type="button"
                                                className="btn btn-compact"
                                                onClick={() => void invoke('test_notification')}
                                            >
                                                Test Alert
                                            </button>
                                        </div>
                                    </div>
                                    <div className="card">
                                        <ToggleSwitch
                                            checked={useCustomToasts}
                                            label="RustWatch HUD Notifications"
                                            hint="Themed floating popups (turn off to use native OS notifications)."
                                            onChange={(checked) =>
                                                void invoke('set_notification_style', {
                                                    useCustomToasts: checked,
                                                })
                                            }
                                        />
                                        {useCustomToasts && (
                                            <>
                                                <ToggleSwitch
                                                    checked={toastClickThrough}
                                                    label="Click-Through Notifications"
                                                    hint="Mouse clicks pass through regular popups to your game (raid alarms stay clickable)."
                                                    onChange={(checked) =>
                                                        updateToastAppearance({ clickThrough: checked })
                                                    }
                                                />
                                                <div className="rw-divider" />
                                                <div className="rw-position-section">
                                                    <span className="rw-sublabel">Screen Corner</span>
                                                    <div className="rw-corner-grid">
                                                        {TOAST_CORNERS.map((opt) => (
                                                            <button
                                                                key={opt.id}
                                                                type="button"
                                                                className={
                                                                    toastCorner === opt.id
                                                                        ? 'btn btn-compact rw-corner-active'
                                                                        : 'btn btn-compact'
                                                                }
                                                                onClick={() =>
                                                                    updateToastAppearance({ corner: opt.id })
                                                                }
                                                            >
                                                                {opt.label}
                                                            </button>
                                                        ))}
                                                    </div>
                                                </div>
                                                <div className="rw-control-row">
                                                    <span className="rw-slider-label">Notification Style</span>
                                                    <div className="rw-segmented" role="group" aria-label="Notification style">
                                                        <button
                                                            type="button"
                                                            className={!toastCondensed ? 'rw-seg-btn rw-seg-btn-active' : 'rw-seg-btn'}
                                                            onClick={() =>
                                                                updateToastAppearance({ condensed: false })
                                                            }
                                                        >
                                                            Standard
                                                        </button>
                                                        <button
                                                            type="button"
                                                            className={toastCondensed ? 'rw-seg-btn rw-seg-btn-active' : 'rw-seg-btn'}
                                                            onClick={() =>
                                                                updateToastAppearance({ condensed: true })
                                                            }
                                                        >
                                                            Condensed
                                                        </button>
                                                    </div>
                                                </div>
                                                <label className="rw-slider-row">
                                                    <span className="rw-slider-label">Notification Scale</span>
                                                    <input
                                                        type="range"
                                                        className="rw-range"
                                                        min={0.7}
                                                        max={1.5}
                                                        step={0.05}
                                                        value={toastScale}
                                                        onChange={(e) =>
                                                            updateToastAppearance({
                                                                scale: Number(e.target.value),
                                                            })
                                                        }
                                                    />
                                                    <span className="rw-slider-val tabular">
                                                        {`${toastScale.toFixed(2)}x`}
                                                        {Math.abs(toastScale - 1) > 0.001 && (
                                                            <button
                                                                type="button"
                                                                className="rw-inline-reset"
                                                                title="Reset notification scale to 1x"
                                                                onClick={(e) => {
                                                                    e.preventDefault();
                                                                    updateToastAppearance({ scale: 1 });
                                                                }}
                                                            >
                                                                1x
                                                            </button>
                                                        )}
                                                    </span>
                                                </label>
                                                <label className="rw-slider-row">
                                                    <span className="rw-slider-label">Background Opacity</span>
                                                    <input
                                                        type="range"
                                                        className="rw-range"
                                                        min={0}
                                                        max={1}
                                                        step={0.05}
                                                        value={toastOpacity}
                                                        onChange={(e) =>
                                                            updateToastAppearance({
                                                                opacity: Number(e.target.value),
                                                            })
                                                        }
                                                    />
                                                    <span className="rw-slider-val tabular">
                                                        {`${Math.round(toastOpacity * 100)}%`}
                                                    </span>
                                                </label>
                                                <label className="rw-slider-row">
                                                    <span className="rw-slider-label">Text Opacity</span>
                                                    <input
                                                        type="range"
                                                        className="rw-range"
                                                        min={0.2}
                                                        max={1}
                                                        step={0.05}
                                                        value={toastTextOpacity}
                                                        onChange={(e) =>
                                                            updateToastAppearance({
                                                                textOpacity: Number(e.target.value),
                                                            })
                                                        }
                                                    />
                                                    <span className="rw-slider-val tabular">
                                                        {`${Math.round(toastTextOpacity * 100)}%`}
                                                    </span>
                                                </label>
                                                <label
                                                    className="rw-slider-row"
                                                    title="How long tracker popups stay on screen (raid alarms stay until silenced)"
                                                >
                                                    <span className="rw-slider-label">Display Time</span>
                                                    <input
                                                        type="range"
                                                        className="rw-range"
                                                        min={3}
                                                        max={30}
                                                        step={1}
                                                        value={state.toastDurationSecs ?? 3}
                                                        onChange={(e) =>
                                                            void invoke('set_toast_duration', {
                                                                seconds: Number(e.target.value),
                                                            })
                                                        }
                                                    />
                                                    <span className="rw-slider-val tabular">
                                                        {`${state.toastDurationSecs ?? 3}s`}
                                                    </span>
                                                </label>
                                            </>
                                        )}
                                        <div className="rw-divider" />
                                        <ToggleSwitch
                                            checked={state.banAlertsEnabled ?? true}
                                            label="Wipe Ban Alerts"
                                            hint="Notify when a tracked or attested player from your wipe receives a new Steam ban."
                                            onChange={(checked) =>
                                                void invoke('set_ban_alerts_enabled', {
                                                    enabled: checked,
                                                })
                                            }
                                        />
                                        <ToggleSwitch
                                            checked={state.trackerSoundEnabled ?? false}
                                            label="Play Sound on Tracker Alerts"
                                            hint="Play a subtle chime when a tracked player comes online, leaves, renames, or is banned."
                                            onChange={(checked) =>
                                                void invoke('set_tracker_sound_config', {
                                                    enabled: checked,
                                                    volume: state.trackerSoundVolume ?? 0.45,
                                                })
                                            }
                                        />
                                        {state.trackerSoundEnabled && (
                                            <>
                                                <div className="rw-sound-picker">
                                                    <div className="rw-sound-row">
                                                        <span className="rw-slider-label">Alert Chime</span>
                                                        <span
                                                            className={
                                                                state.trackerSoundCustomMissing
                                                                    ? 'rw-sound-file rw-sound-file-warn'
                                                                    : 'rw-sound-file'
                                                            }
                                                            title={state.trackerSoundCustomPath ?? 'Built-in Soft Chime'}
                                                        >
                                                            {audioFileLabel(
                                                                state.trackerSoundCustomPath,
                                                                'Soft Chime (Default)',
                                                            )}
                                                        </span>
                                                    </div>
                                                    {state.trackerSoundCustomMissing && (
                                                        <span className="rw-sound-missing">
                                                            Custom chime not found — falling back to Soft Chime.
                                                        </span>
                                                    )}
                                                    <div className="rw-sound-actions">
                                                        <button
                                                            type="button"
                                                            className="btn btn-compact"
                                                            disabled={busy}
                                                            onClick={() =>
                                                                void runAction(async () => {
                                                                    await invoke('pick_tracker_sound');
                                                                })
                                                            }
                                                        >
                                                            Choose Audio...
                                                        </button>
                                                        {state.trackerSoundCustomPath && (
                                                            <button
                                                                type="button"
                                                                className="btn btn-ghost btn-compact"
                                                                onClick={() =>
                                                                    void invoke('clear_tracker_sound_custom')
                                                                }
                                                            >
                                                                Use Default
                                                            </button>
                                                        )}
                                                        <span className="rw-sound-actions-right">
                                                            <button
                                                                type="button"
                                                                className="btn btn-compact"
                                                                onClick={() => void invoke('preview_tracker_sound')}
                                                            >
                                                                Preview
                                                            </button>
                                                        </span>
                                                    </div>
                                                </div>
                                                <label className="rw-slider-row">
                                                    <span className="rw-slider-label">Chime Volume</span>
                                                    <input
                                                        type="range"
                                                        className="rw-range"
                                                        min={0.1}
                                                        max={1}
                                                        step={0.05}
                                                        value={state.trackerSoundVolume ?? 0.45}
                                                        onChange={(e) =>
                                                            void invoke('set_tracker_sound_config', {
                                                                enabled: state.trackerSoundEnabled,
                                                                volume: Number(e.target.value),
                                                            })
                                                        }
                                                    />
                                                    <span className="rw-slider-val tabular">
                                                        {`${Math.round((state.trackerSoundVolume ?? 0.45) * 100)}%`}
                                                    </span>
                                                </label>
                                            </>
                                        )}
                                    </div>
                                </section>

                                <section className="rw-section">
                                    <div className="rw-section-header">
                                        <h2 className="rw-section-title">Raid Siren</h2>
                                        <button
                                            type="button"
                                            className="btn btn-compact"
                                            onClick={() => void invoke('test_raid_alarm')}
                                        >
                                            Test Raid Alarm
                                        </button>
                                    </div>
                                    <div className="card">
                                        <ToggleSwitch
                                            checked={state.raidAlarmEnabled}
                                            label="Sound Raid Siren When Rust Is Closed"
                                            hint="Plays directly through your audio device independently of Do Not Disturb."
                                            onChange={(checked) =>
                                                void invoke('set_raid_alarm_config', {
                                                    enabled: checked,
                                                    volume: state.raidSirenVolume,
                                                    repeat: state.raidAlarmRepeat ?? false,
                                                })
                                            }
                                        />
                                        <ToggleSwitch
                                            checked={state.raidAlarmRepeat ?? false}
                                            disabled={!state.raidAlarmEnabled}
                                            title={
                                                state.raidAlarmEnabled
                                                    ? undefined
                                                    : 'Enable the raid siren first to repeat until silenced'
                                            }
                                            label="Repeat Siren Until Silenced"
                                            hint="Loops alarm audio until silenced (auto-stops after 2 minutes)."
                                            onChange={(checked) =>
                                                void invoke('set_raid_alarm_config', {
                                                    enabled: state.raidAlarmEnabled,
                                                    volume: state.raidSirenVolume,
                                                    repeat: checked,
                                                })
                                            }
                                        />
                                        <div className="rw-divider" />
                                        <div className="rw-sound-picker">
                                            <div className="rw-sound-row">
                                                <span className="rw-slider-label">Alert Sound</span>
                                                <span
                                                    className={
                                                        state.raidAlarmCustomMissing
                                                            ? 'rw-sound-file rw-sound-file-warn'
                                                            : 'rw-sound-file'
                                                    }
                                                    title={state.raidAlarmCustomPath ?? 'Built-in Air Raid Horn'}
                                                >
                                                    {audioFileLabel(
                                                        state.raidAlarmCustomPath,
                                                        'Air Raid Horn (Default)',
                                                    )}
                                                </span>
                                            </div>
                                            {state.raidAlarmCustomMissing && (
                                                <span className="rw-sound-missing">
                                                    Custom audio file not found — automatically falling back to Air Raid Horn.
                                                </span>
                                            )}
                                            <div className="rw-sound-actions">
                                                <button
                                                    type="button"
                                                    className="btn btn-compact"
                                                    disabled={busy}
                                                    onClick={() =>
                                                        void runAction(async () => {
                                                            await invoke('pick_raid_alarm_sound');
                                                        })
                                                    }
                                                >
                                                    Choose Audio...
                                                </button>
                                                {state.raidAlarmCustomPath && (
                                                    <button
                                                        type="button"
                                                        className="btn btn-ghost btn-compact"
                                                        onClick={() =>
                                                            void invoke('clear_raid_alarm_custom_sound')
                                                        }
                                                    >
                                                        Use Default
                                                    </button>
                                                )}
                                                <span className="rw-sound-actions-right">
                                                    <button
                                                        type="button"
                                                        className="btn btn-compact"
                                                        onClick={() => void invoke('preview_raid_sound')}
                                                    >
                                                        Preview
                                                    </button>
                                                    {state.sirenPlaying && (
                                                        <button
                                                            type="button"
                                                            className="btn btn-danger btn-compact"
                                                            onClick={() => void invoke('silence_raid_alarm')}
                                                        >
                                                            Silence
                                                        </button>
                                                    )}
                                                </span>
                                            </div>
                                        </div>
                                        <label className="rw-slider-row">
                                            <span className="rw-slider-label">Siren Volume</span>
                                            <input
                                                type="range"
                                                className="rw-range"
                                                min={0.1}
                                                max={1}
                                                step={0.05}
                                                value={state.raidSirenVolume}
                                                onChange={(e) =>
                                                    void invoke('set_raid_alarm_config', {
                                                        enabled: state.raidAlarmEnabled,
                                                        volume: Number(e.target.value),
                                                        repeat: state.raidAlarmRepeat ?? false,
                                                    })
                                                }
                                            />
                                            <span className="rw-slider-val tabular">
                                                {`${Math.round(state.raidSirenVolume * 100)}%`}
                                            </span>
                                        </label>
                                    </div>
                                </section>
                            </>
                        )}

                        {activeTab === 'overlay' && (
                            <section className="rw-section">
                                <div className="rw-section-header">
                                    <div className="rw-section-title-group">
                                        <h2 className="rw-section-title">Overlay HUD</h2>
                                        {state.overlayVisible &&
                                            !state.overlayLocked &&
                                            !(state.streamerMode && state.streamerHideOverlay) && (
                                            <span className="rw-badge rw-badge-warn">Unlocked</span>
                                        )}
                                    </div>
                                    <button
                                        type="button"
                                        className="btn btn-compact"
                                        onClick={() => void invoke('refresh_monitors')}
                                    >
                                        Refresh Monitors
                                    </button>
                                </div>
                                <div className="card">
                                    {state.streamerMode && state.streamerHideOverlay && (
                                        <div className="rw-inline-notice">
                                            <span>Overlay is hidden while Streamer Mode is active.</span>
                                            <button
                                                type="button"
                                                className="btn btn-compact"
                                                onClick={() =>
                                                    void invoke('set_streamer_mode', { enabled: false })
                                                }
                                            >
                                                Turn Off
                                            </button>
                                        </div>
                                    )}
                                    <ToggleSwitch
                                        checked={state.overlayVisible}
                                        label="Show Overlay"
                                        hint="Floating HUD pinned above borderless and Wayland games."
                                        onChange={(checked) =>
                                            void invoke('set_overlay_visible', { visible: checked })
                                        }
                                    />
                                    <ToggleSwitch
                                        checked={state.overlayLocked}
                                        disabled={!state.overlayVisible}
                                        title={
                                            state.overlayVisible
                                                ? undefined
                                                : 'Show the overlay first to lock or unlock it'
                                        }
                                        label="Click-Through Lock"
                                        hint={
                                            state.overlayLocked
                                                ? 'Locked — mouse clicks pass through to your game.'
                                                : 'Unlocked — drag the overlay or use the position controls below.'
                                        }
                                        onChange={(checked) =>
                                            void invoke('set_overlay_locked', { locked: checked })
                                        }
                                    />
                                    {state.overlayVisible && !state.overlayLocked && (
                                        <>
                                            <div className="rw-divider" />
                                            <div className="rw-position-section">
                                                <span className="rw-sublabel">Position & Width</span>
                                                <div className="rw-corner-grid">
                                                    <button
                                                        type="button"
                                                        className="btn btn-compact"
                                                        onClick={() =>
                                                            void invoke('set_overlay_position_pct', { xPct: 0, yPct: 0 })
                                                        }
                                                    >
                                                        Top Left
                                                    </button>
                                                    <button
                                                        type="button"
                                                        className="btn btn-compact"
                                                        onClick={() =>
                                                            void invoke('set_overlay_position_pct', { xPct: 1, yPct: 0 })
                                                        }
                                                    >
                                                        Top Right
                                                    </button>
                                                    <button
                                                        type="button"
                                                        className="btn btn-compact"
                                                        onClick={() =>
                                                            void invoke('set_overlay_position_pct', { xPct: 0, yPct: 1 })
                                                        }
                                                    >
                                                        Bottom Left
                                                    </button>
                                                    <button
                                                        type="button"
                                                        className="btn btn-compact"
                                                        onClick={() =>
                                                            void invoke('set_overlay_position_pct', { xPct: 1, yPct: 1 })
                                                        }
                                                    >
                                                        Bottom Right
                                                    </button>
                                                </div>
                                                <label className="rw-slider-row">
                                                    <span className="rw-slider-label">Horizontal</span>
                                                    <input
                                                        type="range"
                                                        className="rw-range"
                                                        min={0}
                                                        max={1}
                                                        step={0.01}
                                                        value={state.overlayPosXPct ?? 0}
                                                        onChange={(e) =>
                                                            void invoke('set_overlay_position_pct', {
                                                                xPct: Number(e.target.value),
                                                                yPct: state.overlayPosYPct ?? 0,
                                                            })
                                                        }
                                                    />
                                                    <span className="rw-slider-val tabular">
                                                        {`${Math.round((state.overlayPosXPct ?? 0) * 100)}%`}
                                                    </span>
                                                </label>
                                                <label className="rw-slider-row">
                                                    <span className="rw-slider-label">Vertical</span>
                                                    <input
                                                        type="range"
                                                        className="rw-range"
                                                        min={0}
                                                        max={1}
                                                        step={0.01}
                                                        value={state.overlayPosYPct ?? 0}
                                                        onChange={(e) =>
                                                            void invoke('set_overlay_position_pct', {
                                                                xPct: state.overlayPosXPct ?? 0,
                                                                yPct: Number(e.target.value),
                                                            })
                                                        }
                                                    />
                                                    <span className="rw-slider-val tabular">
                                                        {`${Math.round((state.overlayPosYPct ?? 0) * 100)}%`}
                                                    </span>
                                                </label>
                                                <label className="rw-slider-row">
                                                    <span className="rw-slider-label">Width</span>
                                                    <input
                                                        type="range"
                                                        className="rw-range"
                                                        min={200}
                                                        max={640}
                                                        step={10}
                                                        value={state.overlayWidthPx ?? 320}
                                                        onChange={(e) =>
                                                            void invoke('set_overlay_width', {
                                                                width: Number(e.target.value),
                                                            })
                                                        }
                                                    />
                                                    <span className="rw-slider-val tabular">
                                                        {`${state.overlayWidthPx ?? 320}px`}
                                                    </span>
                                                </label>
                                            </div>
                                        </>
                                    )}
                                    <div className="rw-divider" />
                                    {state.monitors.length > 0 && (
                                        <select
                                            className="select"
                                            value={state.overlayMonitorId ?? ''}
                                            onChange={(e) => {
                                                if (e.target.value) {
                                                    void invoke('set_overlay_monitor', { monitorId: e.target.value });
                                                }
                                            }}
                                        >
                                            <option value="">Select overlay monitor...</option>
                                            {state.monitors.map((m) => (
                                                <option key={m.id} value={m.id}>
                                                    {m.label}
                                                </option>
                                            ))}
                                        </select>
                                    )}
                                    <label className="rw-slider-row">
                                        <span className="rw-slider-label">Overlay Scale</span>
                                        <input
                                            type="range"
                                            className="rw-range"
                                            min={0.5}
                                            max={2}
                                            step={0.05}
                                            value={state.overlayScale ?? 1}
                                            onChange={(e) =>
                                                void invoke('set_overlay_scale', {
                                                    scale: Number(e.target.value),
                                                })
                                            }
                                        />
                                        <span className="rw-slider-val tabular">
                                            {`${(state.overlayScale ?? 1).toFixed(2)}x`}
                                            {Math.abs((state.overlayScale ?? 1) - 1) > 0.001 && (
                                                <button
                                                    type="button"
                                                    className="rw-inline-reset"
                                                    title="Reset scale to 1x"
                                                    onClick={(e) => {
                                                        e.preventDefault();
                                                        void invoke('set_overlay_scale', { scale: 1 });
                                                    }}
                                                >
                                                    1x
                                                </button>
                                            )}
                                        </span>
                                    </label>
                                    <label className="rw-slider-row">
                                        <span className="rw-slider-label">Background Opacity</span>
                                        <input
                                            type="range"
                                            className="rw-range"
                                            min={0}
                                            max={1}
                                            step={0.05}
                                            value={state.overlayOpacity ?? 0.88}
                                            onChange={(e) =>
                                                void invoke('set_overlay_opacity', {
                                                    opacity: Number(e.target.value),
                                                    textOpacity: state.overlayTextOpacity ?? 1,
                                                })
                                            }
                                        />
                                        <span className="rw-slider-val tabular">
                                            {`${Math.round((state.overlayOpacity ?? 0.88) * 100)}%`}
                                        </span>
                                    </label>
                                    <label className="rw-slider-row">
                                        <span className="rw-slider-label">Text Opacity</span>
                                        <input
                                            type="range"
                                            className="rw-range"
                                            min={0.2}
                                            max={1}
                                            step={0.05}
                                            value={state.overlayTextOpacity ?? 1}
                                            onChange={(e) =>
                                                void invoke('set_overlay_opacity', {
                                                    opacity: state.overlayOpacity ?? 0.88,
                                                    textOpacity: Number(e.target.value),
                                                })
                                            }
                                        />
                                        <span className="rw-slider-val tabular">
                                            {`${Math.round((state.overlayTextOpacity ?? 1) * 100)}%`}
                                        </span>
                                    </label>
                                    <div className="rw-divider" />
                                    <div className="overlay-data-section">
                                        <span className="rw-sublabel">Overlay Data</span>
                                        <div className="overlay-data-grid">
                                            <label className="check-item">
                                                <input
                                                    type="checkbox"
                                                    className="rw-checkbox"
                                                    checked={state.overlayShowTracked ?? true}
                                                    onChange={(e) =>
                                                        void invoke('set_overlay_content', {
                                                            showTracked: e.target.checked,
                                                            showServerPop: state.overlayShowServerPop ?? true,
                                                            showBmPremium: state.overlayShowBmPremium ?? true,
                                                            feedEnabled: state.overlayFeedEnabled,
                                                            feedSlots: state.overlayFeedSlots,
                                                        })
                                                    }
                                                />
                                                <span>Tracked Online</span>
                                            </label>
                                            <label className="check-item">
                                                <input
                                                    type="checkbox"
                                                    className="rw-checkbox"
                                                    checked={state.overlayShowServerPop ?? true}
                                                    onChange={(e) =>
                                                        void invoke('set_overlay_content', {
                                                            showTracked: state.overlayShowTracked ?? true,
                                                            showServerPop: e.target.checked,
                                                            showBmPremium: state.overlayShowBmPremium ?? true,
                                                            feedEnabled: state.overlayFeedEnabled,
                                                            feedSlots: state.overlayFeedSlots,
                                                        })
                                                    }
                                                />
                                                <span>Server Population</span>
                                            </label>
                                            <label className="check-item">
                                                <input
                                                    type="checkbox"
                                                    className="rw-checkbox"
                                                    checked={state.overlayShowBmPremium ?? true}
                                                    onChange={(e) =>
                                                        void invoke('set_overlay_content', {
                                                            showTracked: state.overlayShowTracked ?? true,
                                                            showServerPop: state.overlayShowServerPop ?? true,
                                                            showBmPremium: e.target.checked,
                                                            feedEnabled: state.overlayFeedEnabled,
                                                            feedSlots: state.overlayFeedSlots,
                                                        })
                                                    }
                                                />
                                                <span>BM Premium (BM+)</span>
                                            </label>
                                            <label className="check-item">
                                                <input
                                                    type="checkbox"
                                                    className="rw-checkbox"
                                                    checked={state.overlayFeedEnabled}
                                                    onChange={(e) =>
                                                        void invoke('set_overlay_content', {
                                                            showTracked: state.overlayShowTracked ?? true,
                                                            showServerPop: state.overlayShowServerPop ?? true,
                                                            showBmPremium: state.overlayShowBmPremium ?? true,
                                                            feedEnabled: e.target.checked,
                                                            feedSlots: state.overlayFeedSlots,
                                                        })
                                                    }
                                                />
                                                <span>Live Player Feed</span>
                                            </label>
                                        </div>
                                    </div>
                                    {state.overlayFeedEnabled && (
                                        <label className="rw-slider-row">
                                            <span className="rw-slider-label">Feed Slots</span>
                                            <input
                                                type="range"
                                                className="rw-range"
                                                min={1}
                                                max={10}
                                                step={1}
                                                value={state.overlayFeedSlots}
                                                onChange={(e) =>
                                                    void invoke('set_overlay_content', {
                                                        showTracked: state.overlayShowTracked ?? true,
                                                        showServerPop: state.overlayShowServerPop ?? true,
                                                        showBmPremium: state.overlayShowBmPremium ?? true,
                                                        feedEnabled: state.overlayFeedEnabled,
                                                        feedSlots: Number(e.target.value),
                                                    })
                                                }
                                            />
                                            <span className="rw-slider-val tabular">{state.overlayFeedSlots}</span>
                                        </label>
                                    )}
                                </div>
                            </section>
                        )}

                        {activeTab === 'general' && (
                            <>
                                <section className="rw-section">
                                    <div className="rw-section-header">
                                        <h2 className="rw-section-title">Privacy</h2>
                                    </div>
                                    <div className="card">
                                        <ToggleSwitch
                                            checked={state.streamerMode ?? false}
                                            label="Streamer Mode"
                                            hint="Applies the privacy protections selected below (also toggleable from the system tray)."
                                            onChange={(checked) =>
                                                void invoke('set_streamer_mode', { enabled: checked })
                                            }
                                        />
                                        <div className="rw-divider" />
                                        <div className="overlay-data-section">
                                            <span className="rw-sublabel">When Streamer Mode Is Active</span>
                                            <div className="rw-privacy-list">
                                                <label className="check-item">
                                                    <input
                                                        type="checkbox"
                                                        className="rw-checkbox"
                                                        checked={state.streamerHideOverlay ?? true}
                                                        onChange={(e) =>
                                                            void invoke('set_streamer_mode_options', {
                                                                hideOverlay: e.target.checked,
                                                                hideToasts: state.streamerHideToasts ?? false,
                                                                maskNames: state.streamerMaskNames ?? true,
                                                                maskWipe: state.streamerMaskWipe ?? true,
                                                            })
                                                        }
                                                    />
                                                    <span>Hide Overlay HUD</span>
                                                </label>
                                                <label className="check-item">
                                                    <input
                                                        type="checkbox"
                                                        className="rw-checkbox"
                                                        checked={state.streamerHideToasts ?? false}
                                                        onChange={(e) =>
                                                            void invoke('set_streamer_mode_options', {
                                                                hideOverlay: state.streamerHideOverlay ?? true,
                                                                hideToasts: e.target.checked,
                                                                maskNames: state.streamerMaskNames ?? true,
                                                                maskWipe: state.streamerMaskWipe ?? true,
                                                            })
                                                        }
                                                    />
                                                    <span>Suppress Tracker Notifications</span>
                                                </label>
                                                <label className="check-item">
                                                    <input
                                                        type="checkbox"
                                                        className="rw-checkbox"
                                                        checked={state.streamerMaskNames ?? true}
                                                        onChange={(e) =>
                                                            void invoke('set_streamer_mode_options', {
                                                                hideOverlay: state.streamerHideOverlay ?? true,
                                                                hideToasts: state.streamerHideToasts ?? false,
                                                                maskNames: e.target.checked,
                                                                maskWipe: state.streamerMaskWipe ?? true,
                                                            })
                                                        }
                                                    />
                                                    <span>Mask Player, Tracker & Alarm Names</span>
                                                </label>
                                                <label className="check-item">
                                                    <input
                                                        type="checkbox"
                                                        className="rw-checkbox"
                                                        checked={state.streamerMaskWipe ?? true}
                                                        onChange={(e) =>
                                                            void invoke('set_streamer_mode_options', {
                                                                hideOverlay: state.streamerHideOverlay ?? true,
                                                                hideToasts: state.streamerHideToasts ?? false,
                                                                maskNames: state.streamerMaskNames ?? true,
                                                                maskWipe: e.target.checked,
                                                            })
                                                        }
                                                    />
                                                    <span>Mask Wipe Name & Server IP</span>
                                                </label>
                                            </div>
                                        </div>
                                    </div>
                                </section>

                                <section className="rw-section">
                                    <div className="rw-section-header">
                                        <h2 className="rw-section-title">Startup</h2>
                                    </div>
                                    <div className="card">
                                        <ToggleSwitch
                                            checked={state.autostartEnabled ?? false}
                                            label="Launch at System Startup"
                                            hint="Start RustWatch Desktop minimized to the tray when you sign in to your computer."
                                            onChange={(checked) =>
                                                void runAction(() =>
                                                    invoke('set_autostart_enabled', { enabled: checked }),
                                                )
                                            }
                                        />
                                    </div>
                                </section>

                                <section className="rw-section">
                                    <div className="rw-section-header">
                                        <h2 className="rw-section-title">Defaults</h2>
                                    </div>
                                    <div className="card">
                                        <div className="rw-reset-row">
                                            <span className="rw-toggle-copy">
                                                <span className="rw-toggle-label">Reset Settings to Defaults</span>
                                                <span className="muted">
                                                    Restores overlay, notification, siren, tracker, and privacy preferences. Keeps your sign-in session and active wipe.
                                                </span>
                                            </span>
                                            {!confirmReset ? (
                                                <button
                                                    type="button"
                                                    className="btn btn-compact"
                                                    onClick={() => setConfirmReset(true)}
                                                >
                                                    Reset Defaults
                                                </button>
                                            ) : (
                                                <div className="rw-header-actions">
                                                    <button
                                                        type="button"
                                                        className="btn btn-danger btn-compact"
                                                        onClick={() => {
                                                            setConfirmReset(false);
                                                            void invoke('reset_settings_to_defaults');
                                                        }}
                                                    >
                                                        Confirm Reset
                                                    </button>
                                                    <button
                                                        type="button"
                                                        className="btn btn-ghost btn-compact"
                                                        onClick={() => setConfirmReset(false)}
                                                    >
                                                        Cancel
                                                    </button>
                                                </div>
                                            )}
                                        </div>
                                    </div>
                                </section>
                            </>
                        )}
                    </main>
                    {canScrollDown && (
                        <button
                            type="button"
                            className="rw-scroll-cue"
                            onClick={() => {
                                panelRef.current?.scrollBy({
                                    top: 260,
                                    behavior: 'smooth',
                                });
                            }}
                        >
                            <span>Scroll for More</span>
                            <svg
                                width="11"
                                height="11"
                                viewBox="0 0 12 12"
                                fill="none"
                                aria-hidden="true"
                            >
                                <path
                                    d="M2.5 4.25L6 7.75L9.5 4.25"
                                    stroke="currentColor"
                                    strokeWidth="1.6"
                                    strokeLinecap="round"
                                    strokeLinejoin="round"
                                />
                            </svg>
                        </button>
                    )}
                    </div>

                    <footer className="rw-footer">
                        <button
                            type="button"
                            className="btn"
                            onClick={() => void invoke('open_rustwatch_web')}
                        >
                            Open RustWatch
                        </button>
                        <button
                            type="button"
                            className="btn btn-ghost"
                            disabled={busy}
                            onClick={() => void runAction(() => invoke('sign_out'))}
                        >
                            Sign Out
                        </button>
                    </footer>
                </>
            )}
        </div>
    );
}
