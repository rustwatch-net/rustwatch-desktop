import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { DesktopAppState, TrackerAlertPrefs } from './types';

const DEFAULT_PREFS: TrackerAlertPrefs = {
    notifyOnline: true,
    notifyOffline: true,
    notifyNameChange: true,
    showInOverlay: true,
};

const RAID_ALARM_SOUNDS: ReadonlyArray<{ id: string; label: string }> = [
    { id: 'tactical_beep', label: 'Tactical Triple Beep' },
    { id: 'klaxon', label: 'Bunker Klaxon' },
    { id: 'heavy_horn', label: 'Air Raid Horn' },
    { id: 'siren_sweep', label: 'Red Alert Siren' },
    { id: 'radar_ping', label: 'Sonar Ping' },
    { id: 'security_pulse', label: 'Security Pulse' },
];

export function SettingsApp() {
    const [state, setState] = useState<DesktopAppState | null>(null);
    const [busy, setBusy] = useState(false);
    const [error, setError] = useState<string | null>(null);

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

    return (
        <div className="app-shell">
            <div className="header-row">
                <h1 className="title">RustWatch Desktop</h1>
                <span className="pill-status">
                    <span className={`dot dot-${state.connectionStatus}`} />
                    {state.connectionStatus}
                </span>
            </div>

            {error && <div className="card card-danger">{error}</div>}
            {state.statusMessage && <div className="card muted">{state.statusMessage}</div>}

            {state.activeRaidBanner && (
                <div className="card card-danger">
                    <div className="row">
                        <strong>{`RAID ALARM: ${state.activeRaidBanner.alarmName}`}</strong>
                        <button
                            type="button"
                            className="btn btn-danger"
                            onClick={() => void runAction(() => invoke('silence_raid_alarm'))}
                        >
                            Silence on this device
                        </button>
                    </div>
                    <span className="muted">
                        {`Triggered ${state.activeRaidBanner.triggerCount}x · Silencing stops audio on this computer only.`}
                    </span>
                </div>
            )}

            {!state.signedIn ? (
                <div className="card">
                    <strong>Sign in to get started</strong>
                    <span className="muted">
                        Opens RustWatch in your browser to approve a read-only desktop session.
                        Credentials stay in your OS keychain.
                    </span>
                    <button
                        type="button"
                        className="btn btn-primary"
                        disabled={busy}
                        onClick={() => void runAction(() => invoke('sign_in'))}
                    >
                        {busy ? 'Waiting for browser approval...' : 'Sign in with RustWatch'}
                    </button>
                </div>
            ) : (
                <>
                    <div className="card">
                        <div className="row">
                            <strong>Active Wipe</strong>
                            <button
                                type="button"
                                className="btn"
                                disabled={busy}
                                onClick={() => void runAction(() => invoke('refresh_wipes'))}
                            >
                                Refresh
                            </button>
                        </div>
                        <select
                            className="select"
                            value={state.selectedWipeId ?? ''}
                            onChange={(e) => {
                                const wipeId = e.target.value || null;
                                void runAction(() => invoke('select_wipe', { wipeId }));
                            }}
                        >
                            <option value="">Select an active wipe...</option>
                            {state.wipes.map((w) => (
                                <option key={w.id} value={w.id}>
                                    {`${w.guildName ? `${w.guildName} - ` : ''}${w.name ?? `Wipe #${w.id}`}`}
                                </option>
                            ))}
                        </select>
                        {state.selectedWipeId && (
                            <div className="row muted">
                                <span className="tabular">
                                    {state.presenceKnown && state.uniqueOnlineCount !== null
                                        ? `${state.uniqueOnlineCount} tracked online`
                                        : 'Presence currently unavailable'}
                                    {state.serverPlayers !== null && state.serverMaxPlayers !== null
                                        ? ` · ${state.serverPlayers}/${state.serverMaxPlayers}`
                                        : ''}
                                    {state.serverHiddenPlayers !== null
                                        ? ` · ${state.serverHiddenPlayers} BM Premium`
                                        : ''}
                                </span>
                                <span>
                                    {state.alarmsAvailable ? 'Raid alarms live' : 'Raid alarms degraded'}
                                </span>
                            </div>
                        )}
                    </div>

                    {state.selectedWipeId && (
                        <div className="card">
                            <div className="row">
                                <strong>Trackers</strong>
                                <button
                                    type="button"
                                    className={state.notificationsPaused ? 'btn btn-danger' : 'btn'}
                                    onClick={() =>
                                        void invoke('set_notifications_paused', {
                                            paused: !state.notificationsPaused,
                                        })
                                    }
                                >
                                    {state.notificationsPaused ? 'Paused - Resume Alerts' : 'Pause Alerts'}
                                </button>
                            </div>
                            <span className="muted">
                                {state.notificationsPaused
                                    ? 'Tracker notifications are paused on this device (overlay still updates live).'
                                    : 'Default: Online, Offline & Renames ON'}
                            </span>
                            {activeTrackers.length === 0 ? (
                                <span className="muted">No active trackers on this wipe.</span>
                            ) : (
                                <div className="tracker-list">
                                    {activeTrackers.map((tracker) => {
                                        const prefs = state.trackerPrefs[tracker.id] ?? DEFAULT_PREFS;
                                        return (
                                            <div key={tracker.id} className="tracker-row">
                                                <div>
                                                    <strong>{tracker.name}</strong>
                                                    <div className="muted tabular">
                                                        {tracker.onlineCount === null
                                                            ? `-- / ${tracker.totalCount}`
                                                            : `${tracker.onlineCount} / ${tracker.totalCount} online`}
                                                    </div>
                                                </div>
                                                <div className="tracker-toggles">
                                                    <label>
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
                                                        Online
                                                    </label>
                                                    <label>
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
                                                        Offline
                                                    </label>
                                                    <label>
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
                                                        Renames
                                                    </label>
                                                    <label>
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
                                                        Overlay
                                                    </label>
                                                </div>
                                            </div>
                                        );
                                    })}
                                </div>
                            )}
                        </div>
                    )}

                    <div className="card">
                        <strong>Raid Alarms (This Device)</strong>
                        <label className="row">
                            <span>Sound raid siren even when Rust is closed</span>
                            <input
                                type="checkbox"
                                checked={state.raidAlarmEnabled}
                                onChange={(e) =>
                                    void invoke('set_raid_alarm_config', {
                                        enabled: e.target.checked,
                                        volume: state.raidSirenVolume,
                                        sound: state.raidAlarmSound ?? 'tactical_beep',
                                    })
                                }
                            />
                        </label>
                        <div className="row">
                            <select
                                className="select"
                                aria-label="Raid alarm sound"
                                value={state.raidAlarmSound ?? 'tactical_beep'}
                                onChange={(e) =>
                                    void invoke('set_raid_alarm_config', {
                                        enabled: state.raidAlarmEnabled,
                                        volume: state.raidSirenVolume,
                                        sound: e.target.value,
                                    })
                                }
                            >
                                {RAID_ALARM_SOUNDS.map((opt) => (
                                    <option key={opt.id} value={opt.id}>
                                        {opt.label}
                                    </option>
                                ))}
                            </select>
                            <button
                                type="button"
                                className="btn"
                                onClick={() => void invoke('preview_raid_sound')}
                            >
                                Preview
                            </button>
                        </div>
                        <label className="row">
                            <span className="muted">{`Siren volume (${Math.round(state.raidSirenVolume * 100)}%)`}</span>
                            <input
                                type="range"
                                min={0.1}
                                max={1}
                                step={0.05}
                                value={state.raidSirenVolume}
                                onChange={(e) =>
                                    void invoke('set_raid_alarm_config', {
                                        enabled: state.raidAlarmEnabled,
                                        volume: Number(e.target.value),
                                        sound: state.raidAlarmSound ?? 'tactical_beep',
                                    })
                                }
                            />
                        </label>
                        <div className="row">
                            <button
                                type="button"
                                className="btn"
                                onClick={() => void invoke('test_raid_alarm')}
                            >
                                Test Raid Alarm
                            </button>
                            {state.sirenPlaying && (
                                <button
                                    type="button"
                                    className="btn btn-danger"
                                    onClick={() => void invoke('silence_raid_alarm')}
                                >
                                    Silence on this device
                                </button>
                            )}
                        </div>
                    </div>

                    <div className="card">
                        <div className="row">
                            <strong>Overlay</strong>
                            <button
                                type="button"
                                className="btn"
                                onClick={() => void invoke('refresh_monitors')}
                            >
                                Refresh Monitors
                            </button>
                        </div>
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
                        <div className="row row-wrap">
                            <button
                                type="button"
                                className="btn"
                                onClick={() => void invoke('set_overlay_visible', { visible: !state.overlayVisible })}
                            >
                                {state.overlayVisible ? 'Hide Overlay' : 'Show Overlay'}
                            </button>
                            <button
                                type="button"
                                className="btn"
                                disabled={!state.overlayVisible}
                                onClick={() => void invoke('set_overlay_locked', { locked: !state.overlayLocked })}
                            >
                                {state.overlayLocked ? 'Unlock (Move / Resize)' : 'Lock Click-Through'}
                            </button>
                        </div>
                        <label className="row">
                            <span className="muted tabular">{`Scale (${(state.overlayScale ?? 1).toFixed(2)}x)`}</span>
                            <div className="slider-group">
                                <input
                                    type="range"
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
                                {Math.abs((state.overlayScale ?? 1) - 1) > 0.001 && (
                                    <button
                                        type="button"
                                        className="btn btn-compact"
                                        onClick={() => void invoke('set_overlay_scale', { scale: 1 })}
                                    >
                                        1x
                                    </button>
                                )}
                            </div>
                        </label>
                        <label className="row">
                            <span className="muted tabular">{`Background opacity (${Math.round((state.overlayOpacity ?? 0.88) * 100)}%)`}</span>
                            <input
                                type="range"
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
                        </label>
                        <label className="row">
                            <span className="muted tabular">{`Text opacity (${Math.round((state.overlayTextOpacity ?? 1) * 100)}%)`}</span>
                            <input
                                type="range"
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
                        </label>
                        <div className="overlay-data-section">
                            <span className="muted">Overlay data</span>
                            <div className="overlay-data-grid">
                                <label className="check-item">
                                    <input
                                        type="checkbox"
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
                                    <span>Tracked online</span>
                                </label>
                                <label className="check-item">
                                    <input
                                        type="checkbox"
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
                                    <span>Server population</span>
                                </label>
                                <label className="check-item">
                                    <input
                                        type="checkbox"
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
                                    <span>Live player feed</span>
                                </label>
                            </div>
                        </div>
                        {state.overlayFeedEnabled && (
                            <label className="row">
                                <span className="muted tabular">{`Feed slots (${state.overlayFeedSlots})`}</span>
                                <input
                                    type="range"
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
                            </label>
                        )}
                        <span className="muted">
                            Unlock to drag or resize edges, then lock to restore click-through.
                        </span>
                    </div>

                    <div className="row">
                        <button
                            type="button"
                            className="btn"
                            onClick={() => void invoke('open_rustwatch_web')}
                        >
                            Open RustWatch
                        </button>
                        <button
                            type="button"
                            className="btn"
                            disabled={busy}
                            onClick={() => void runAction(() => invoke('sign_out'))}
                        >
                            Sign Out
                        </button>
                    </div>
                </>
            )}
        </div>
    );
}
