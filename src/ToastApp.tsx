import { useEffect, useState, type CSSProperties } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { DesktopToast, ToastKind } from './types';

const KIND_LABELS: Record<ToastKind, string> = {
    online: 'ONLINE',
    offline: 'OFFLINE',
    rename: 'RENAMED',
    raid_alarm: 'RAID ALARM',
    update: 'UPDATE READY',
    info: 'NOTICE',
};

export function ToastApp() {
    const [toasts, setToasts] = useState<DesktopToast[]>([]);

    useEffect(() => {
        void invoke<DesktopToast[]>('get_toasts').then(setToasts);
        const unlisten = listen<DesktopToast[]>('toasts_updated', (event) => {
            setToasts(event.payload);
        });
        return () => {
            void unlisten.then((fn) => fn());
        };
    }, []);

    if (toasts.length === 0) {
        return null;
    }

    return (
        <div className="rw-toast-stack" role="region" aria-label="RustWatch notifications">
            {toasts.map((toast) => {
                const timerStyle =
                    toast.durationMs > 0
                        ? ({ '--toast-duration': `${toast.durationMs}ms` } as CSSProperties)
                        : undefined;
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
                                <button
                                    type="button"
                                    className="rw-toast-close"
                                    aria-label="Dismiss notification"
                                    onClick={() => void invoke('dismiss_toast', { toastId: toast.id })}
                                >
                                    ×
                                </button>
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
