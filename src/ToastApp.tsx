import { useEffect, useState, type CSSProperties } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { DesktopToast, DesktopToastSnapshot, ToastCorner, ToastKind } from './types';

const KIND_LABELS: Record<ToastKind, string> = {
    online: 'ONLINE',
    offline: 'OFFLINE',
    rename: 'RENAMED',
    ban: 'BANNED',
    raid_alarm: 'RAID ALARM',
    update: 'UPDATE READY',
    info: 'NOTICE',
};

const EMPTY_SNAPSHOT: DesktopToastSnapshot = {
    toasts: [],
    condensed: false,
    scale: 1,
    corner: 'bottom_right',
    opacity: 0.95,
    textOpacity: 1,
    clickThrough: true,
};

function normalizeSnapshot(raw: DesktopToastSnapshot | DesktopToast[] | null): DesktopToastSnapshot {
    if (!raw) return EMPTY_SNAPSHOT;
    if (Array.isArray(raw)) {
        return {
            toasts: raw,
            condensed: false,
            scale: 1,
            corner: 'bottom_right',
            opacity: 0.95,
            textOpacity: 1,
            clickThrough: true,
        };
    }
    const corner: ToastCorner =
        raw.corner === 'top_left' ||
        raw.corner === 'top_right' ||
        raw.corner === 'bottom_left' ||
        raw.corner === 'bottom_right'
            ? raw.corner
            : 'bottom_right';
    return {
        toasts: raw.toasts ?? [],
        condensed: Boolean(raw.condensed),
        scale: Math.max(0.7, Math.min(1.5, raw.scale ?? 1)),
        corner,
        opacity: Math.max(0, Math.min(1, raw.opacity ?? 0.95)),
        textOpacity: Math.max(0.2, Math.min(1, raw.textOpacity ?? 1)),
        clickThrough: Boolean(raw.clickThrough),
    };
}

export function ToastApp() {
    const [snapshot, setSnapshot] = useState<DesktopToastSnapshot>(EMPTY_SNAPSHOT);

    useEffect(() => {
        void invoke<DesktopToastSnapshot>('get_toasts').then((res) =>
            setSnapshot(normalizeSnapshot(res)),
        );
        const unlisten = listen<DesktopToastSnapshot>('toasts_updated', (event) => {
            setSnapshot(normalizeSnapshot(event.payload));
        });
        return () => {
            void unlisten.then((fn) => fn());
        };
    }, []);

    if (snapshot.toasts.length === 0) {
        return null;
    }

    const isTop = snapshot.corner === 'top_left' || snapshot.corner === 'top_right';
    const stackClass = [
        'rw-toast-stack',
        snapshot.condensed ? 'rw-toast-stack-condensed' : '',
        isTop ? 'rw-toast-stack-top' : '',
    ]
        .filter(Boolean)
        .join(' ');

    const stackStyle = {
        '--toast-scale': String(snapshot.scale),
        '--toast-bg-alpha': String(snapshot.opacity),
        '--toast-text-alpha': String(snapshot.textOpacity),
    } as CSSProperties;

    const stackHasInteractive = snapshot.toasts.some(
        (t) => t.critical || t.kind === 'update',
    );
    const hideClose = snapshot.clickThrough && !stackHasInteractive;

    return (
        <div className={stackClass} style={stackStyle} role="region" aria-label="RustWatch notifications">
            {snapshot.toasts.map((toast) => {
                const timerStyle =
                    toast.durationMs > 0
                        ? ({ '--toast-duration': `${toast.durationMs}ms` } as CSSProperties)
                        : undefined;

                if (snapshot.condensed) {
                    return (
                        <div
                            key={toast.id}
                            className={`rw-toast rw-toast-condensed rw-toast-${toast.kind}${
                                toast.critical ? ' rw-toast-critical' : ''
                            }`}
                            style={timerStyle}
                            role={toast.critical ? 'alert' : 'status'}
                        >
                            <div className="rw-toast-condensed-row">
                                <span className={`rw-toast-dot rw-toast-dot-${toast.kind}`} />
                                <span className="rw-toast-condensed-text" title={`${toast.title} — ${toast.body}`}>
                                    <span className="rw-toast-condensed-title">{toast.title}</span>
                                    {toast.body && (
                                        <span className="rw-toast-condensed-body tabular">
                                            {` · ${toast.body}`}
                                        </span>
                                    )}
                                </span>
                                {toast.trackerName && (
                                    <span className="rw-toast-tracker" title={toast.trackerName}>
                                        {toast.trackerName}
                                    </span>
                                )}
                                {!hideClose && (
                                    <button
                                        type="button"
                                        className="rw-toast-close"
                                        aria-label="Dismiss notification"
                                        onClick={() => void invoke('dismiss_toast', { toastId: toast.id })}
                                    >
                                        ×
                                    </button>
                                )}
                            </div>
                            {toast.critical && (
                                <div className="rw-toast-actions rw-toast-actions-condensed">
                                    <button
                                        type="button"
                                        className="btn btn-danger btn-compact"
                                        onClick={() => void invoke('silence_raid_alarm')}
                                    >
                                        Silence
                                    </button>
                                </div>
                            )}
                            {toast.kind === 'update' && (
                                <div className="rw-toast-actions rw-toast-actions-condensed">
                                    <button
                                        type="button"
                                        className="btn btn-primary btn-compact"
                                        onClick={() => void invoke('restart_to_update')}
                                    >
                                        Restart Now
                                    </button>
                                </div>
                            )}
                            {toast.durationMs > 0 && <div className="rw-toast-progress" />}
                        </div>
                    );
                }

                return (
                    <div
                        key={toast.id}
                        className={`rw-toast rw-toast-${toast.kind}${toast.critical ? ' rw-toast-critical' : ''}`}
                        style={timerStyle}
                        role={toast.critical ? 'alert' : 'status'}
                    >
                        <div className="rw-toast-head">
                            <span className="rw-toast-meta">
                                <span className={`rw-toast-dot rw-toast-dot-${toast.kind}`} />
                                <span className={`rw-toast-kind rw-toast-kind-${toast.kind}`}>
                                    {KIND_LABELS[toast.kind]}
                                </span>
                                {toast.trackerName && (
                                    <span className="rw-toast-tracker" title={toast.trackerName}>
                                        {toast.trackerName}
                                    </span>
                                )}
                            </span>
                            <span className="rw-toast-right">
                                <span className="rw-toast-brand">RustWatch</span>
                                {!hideClose && (
                                    <button
                                        type="button"
                                        className="rw-toast-close"
                                        aria-label="Dismiss notification"
                                        onClick={() => void invoke('dismiss_toast', { toastId: toast.id })}
                                    >
                                        ×
                                    </button>
                                )}
                            </span>
                        </div>
                        <div className="rw-toast-title" title={toast.title}>
                            {toast.title}
                        </div>
                        <div className="rw-toast-body tabular">{toast.body}</div>
                        {toast.critical && (
                            <div className="rw-toast-actions">
                                <button
                                    type="button"
                                    className="btn btn-danger btn-compact"
                                    onClick={() => void invoke('silence_raid_alarm')}
                                >
                                    Silence on This Device
                                </button>
                            </div>
                        )}
                        {toast.kind === 'update' && (
                            <div className="rw-toast-actions">
                                <button
                                    type="button"
                                    className="btn btn-primary btn-compact"
                                    onClick={() => void invoke('restart_to_update')}
                                >
                                    Restart Now
                                </button>
                            </div>
                        )}
                        {toast.durationMs > 0 && <div className="rw-toast-progress" />}
                    </div>
                );
            })}
        </div>
    );
}
