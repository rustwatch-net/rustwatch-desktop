import { useEffect, useState, type CSSProperties } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import type { DesktopAppState } from './types';

function formatFeedTime(iso: string, nowMs: number): string {
    const ms = Date.parse(iso);
    if (!Number.isFinite(ms)) return '';
    const diffSec = Math.max(0, Math.floor((nowMs - ms) / 1000));
    if (diffSec < 60) return 'now';
    const mins = Math.floor(diffSec / 60);
    if (mins < 60) return `${mins}m`;
    const hours = Math.floor(mins / 60);
    return `${hours}h`;
}

export function OverlayApp() {
    const [state, setState] = useState<DesktopAppState | null>(null);
    const [nowMs, setNowMs] = useState(() => Date.now());

    useEffect(() => {
        void invoke<DesktopAppState>('get_state').then(setState);
        const unlisten = listen<DesktopAppState>('state_updated', (event) => {
            setState(event.payload);
        });
        const tick = window.setInterval(() => setNowMs(Date.now()), 30_000);
        return () => {
            window.clearInterval(tick);
            void unlisten.then((fn) => fn());
        };
    }, []);

    if (!state || !state.signedIn || !state.selectedWipeId) {
        return null;
    }

    const alarm = state.activeRaidBanner;
    const showTracked = state.overlayShowTracked ?? true;
    const showServerPop = state.overlayShowServerPop ?? true;
    const showBmPremium = state.overlayShowBmPremium ?? true;
    const showFeed = state.overlayFeedEnabled ?? true;
    const scale = Math.max(0.5, Math.min(2.0, state.overlayScale ?? 1));

    const trackedText = alarm
        ? `RAID: ${alarm.alarmName}`
        : state.connectionStatus === 'reconnecting'
            ? 'Reconnecting...'
            : state.presenceKnown && state.uniqueOnlineCount !== null
                ? `${state.uniqueOnlineCount} Tracked Online`
                : 'Presence N/A';
    const headerLabel = !alarm && state.notificationsPaused ? `${trackedText} (Paused)` : trackedText;

    const capacityText = state.serverPlayers !== null && state.serverMaxPlayers !== null
        ? `${state.serverPlayers}/${state.serverMaxPlayers}`
        : state.serverPlayers !== null
            ? `${state.serverPlayers}`
            : showServerPop && !showTracked
                ? '--'
                : null;
    const bmHiddenText = state.serverHiddenPlayers !== null
        ? `BM+ ${state.serverHiddenPlayers}`
        : showBmPremium && !showTracked && !showServerPop
            ? 'BM+ --'
            : null;

    const showHeader = Boolean(alarm) || showTracked || showServerPop || showBmPremium;
    const showAny = showHeader || showFeed;

    const feedRows = showFeed
        ? state.recentFeed.slice(0, Math.max(1, Math.min(10, state.overlayFeedSlots)))
        : [];

    const className = [
        'overlay-hud',
        alarm ? 'overlay-alarm' : '',
        !state.overlayLocked ? 'overlay-unlocked' : '',
    ].filter(Boolean).join(' ');

    const hudStyle = {
        '--overlay-alpha': String(Math.max(0, Math.min(1, state.overlayOpacity ?? 0.88))),
        '--overlay-text-alpha': String(Math.max(0.2, Math.min(1, state.overlayTextOpacity ?? 1))),
        '--overlay-scale': String(scale),
    } as CSSProperties;

    return (
        <div
            className={className}
            style={hudStyle}
            onMouseDown={(e) => {
                // Only initiate move drag when unlocked and clicking inside the body (not OS resize edges).
                if (!state.overlayLocked) {
                    const edge = 8;
                    const nearEdge =
                        e.clientX < edge
                        || e.clientY < edge
                        || e.clientX > window.innerWidth - edge
                        || e.clientY > window.innerHeight - edge;
                    if (!nearEdge) {
                        void getCurrentWindow().startDragging();
                    }
                }
            }}
        >
            {!showAny && (
                <div className="overlay-header">
                    <span className="overlay-header-left">
                        <span className={`dot dot-${state.connectionStatus}`} />
                        <span className="overlay-empty-label">No Overlay Data Selected</span>
                    </span>
                </div>
            )}
            {showHeader && (
                <div className="overlay-header">
                    <span className="overlay-header-left">
                        <span className={alarm ? 'dot dot-danger-pulse' : `dot dot-${state.connectionStatus}`} />
                        {(alarm || showTracked) ? (
                            <span className="tabular">{headerLabel}</span>
                        ) : state.connectionStatus === 'reconnecting' ? (
                            <span className="tabular">Reconnecting...</span>
                        ) : null}
                    </span>
                    {((showServerPop && capacityText) || (showBmPremium && bmHiddenText)) && (
                        <span className="overlay-header-right">
                            {showServerPop && capacityText && (
                                <span className="overlay-capacity tabular" title="Server population / capacity">
                                    {capacityText}
                                </span>
                            )}
                            {showBmPremium && bmHiddenText && (
                                <span className="overlay-bm-pill tabular" title="BattleMetrics Premium / hidden players online">
                                    {bmHiddenText}
                                </span>
                            )}
                        </span>
                    )}
                </div>
            )}
            {showFeed && (
                <div className={showHeader ? 'overlay-feed' : 'overlay-feed overlay-feed-no-header'}>
                    {feedRows.length === 0 ? (
                        <div className="overlay-feed-empty">Waiting for server activity...</div>
                    ) : (
                        feedRows.map((ev) => {
                            const isJoin = ev.eventType === 'join';
                            const isTracked = ev.trackerNames.length > 0;
                            const isBmPremium = ev.bmHidden || ev.bmPremium;
                            return (
                                <div key={ev.id} className="overlay-feed-row">
                                    <span className="overlay-feed-left">
                                        <span className={isJoin ? 'feed-badge-join' : 'feed-badge-leave'}>
                                            {isJoin ? '+' : '-'}
                                        </span>
                                        <span className={isTracked ? 'overlay-feed-name overlay-feed-tracked' : 'overlay-feed-name'}>
                                            {ev.playerName}
                                        </span>
                                        {showBmPremium && isBmPremium && (
                                            <span className="overlay-feed-bm" title="BattleMetrics Premium">
                                                BM+
                                            </span>
                                        )}
                                        {isTracked && (
                                            <span className="overlay-feed-tag">{ev.trackerNames[0]}</span>
                                        )}
                                    </span>
                                    <span className="overlay-feed-time tabular">
                                        {formatFeedTime(ev.createdAt, nowMs)}
                                    </span>
                                </div>
                            );
                        })
                    )}
                </div>
            )}
            {!state.overlayLocked && (
                <div
                    className="overlay-resize-grip"
                    title="Drag to resize"
                    onMouseDown={(e) => {
                        e.stopPropagation();
                        void getCurrentWindow().startResizeDragging('SouthEast');
                    }}
                />
            )}
        </div>
    );
}
