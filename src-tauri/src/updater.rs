use crate::state::{DesktopUpdateState, ToastKind, UpdateStatus};
use crate::{SharedCore, UpdateMenuItem};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::UpdaterExt;

const INITIAL_CHECK_DELAY: Duration = Duration::from_secs(15);
const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);

static CHECK_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct InFlightGuard;

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        CHECK_IN_FLIGHT.store(false, Ordering::Release);
    }
}

/// Holds a verified downloaded update on Windows until the user clicks
/// "Restart Now", avoiding an unexpected mid-game NSIS installer relaunch.
#[derive(Default)]
pub struct PendingUpdateStore {
    #[cfg(target_os = "windows")]
    staged: std::sync::Mutex<Option<(tauri_plugin_updater::Update, Vec<u8>)>>,
}

pub fn updater_enabled() -> bool {
    option_env!("RUSTWATCH_UPDATER_ENABLED").is_some()
}

pub fn sync_tray_update_item(app: &AppHandle, state: &DesktopUpdateState) {
    let Some(item) = app.try_state::<UpdateMenuItem>() else {
        return;
    };
    let (label, enabled) = match state.status {
        UpdateStatus::Checking => ("Checking for Updates...".to_string(), false),
        UpdateStatus::Downloading => match (&state.version, state.percent) {
            (Some(v), Some(p)) => (format!("Downloading v{v} ({p}%)"), false),
            (Some(v), None) => (format!("Downloading v{v}..."), false),
            _ => ("Downloading Update...".to_string(), false),
        },
        UpdateStatus::Installing => ("Installing Update...".to_string(), false),
        UpdateStatus::ReadyToRestart => match &state.version {
            Some(v) => (format!("Restart to Update (v{v})"), true),
            None => ("Restart to Update".to_string(), true),
        },
        UpdateStatus::Unavailable => ("Check for Updates".to_string(), false),
        UpdateStatus::Idle | UpdateStatus::UpToDate | UpdateStatus::Error => {
            ("Check for Updates".to_string(), state.enabled)
        }
    };
    let _ = item.0.set_text(label);
    let _ = item.0.set_enabled(enabled);
}

fn set_update_state(app: &AppHandle, core: &SharedCore, next: DesktopUpdateState) {
    {
        let mut inner = core.lock_inner();
        inner.update = next.clone();
    }
    sync_tray_update_item(app, &next);
    core.emit_state(app);
}

/// Periodically checks GitHub Releases (`latest.json`) for signed updates,
/// streams download progress into app state, stages the new build, and alerts
/// the user when a restart is required.
pub fn spawn_auto_updater(app: AppHandle, core: Arc<SharedCore>) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(INITIAL_CHECK_DELAY).await;
        loop {
            run_update_check(&app, &core, false).await;
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
    });
}

pub async fn check_for_updates_manual(app: AppHandle, core: Arc<SharedCore>) {
    run_update_check(&app, &core, true).await;
}

pub fn dismiss_update_error(app: &AppHandle, core: &SharedCore) {
    let should_reset = core.lock_inner().update.status == UpdateStatus::Error;
    if should_reset {
        set_update_state(app, core, DesktopUpdateState::initial(updater_enabled()));
    }
}

pub fn restart_to_update(app: &AppHandle, core: &Arc<SharedCore>) -> Result<(), String> {
    let version = {
        let inner = core.lock_inner();
        if inner.update.status != UpdateStatus::ReadyToRestart {
            return Err("No downloaded update is ready to apply.".to_string());
        }
        inner.update.version.clone()
    };

    core.save_config_sync();
    core.stop_stream();
    core.siren.silence();

    #[cfg(target_os = "windows")]
    {
        let store = app.state::<PendingUpdateStore>();
        let staged = store
            .staged
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some((update, bytes)) = staged {
            set_update_state(
                app,
                core,
                DesktopUpdateState {
                    enabled: true,
                    status: UpdateStatus::Installing,
                    version: version.clone(),
                    downloaded_bytes: bytes.len() as u64,
                    total_bytes: Some(bytes.len() as u64),
                    percent: Some(100),
                    message: None,
                },
            );
            if let Err(err) = update.install(&bytes) {
                let msg = format!("Failed to apply update: {err}");
                set_update_state(
                    app,
                    core,
                    DesktopUpdateState {
                        enabled: true,
                        status: UpdateStatus::Error,
                        version,
                        downloaded_bytes: 0,
                        total_bytes: None,
                        percent: None,
                        message: Some(msg.clone()),
                    },
                );
                return Err(msg);
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    let _ = version;

    app.restart();
}

async fn run_update_check(app: &AppHandle, core: &Arc<SharedCore>, manual: bool) {
    if !updater_enabled() {
        if manual {
            set_update_state(
                app,
                core,
                DesktopUpdateState {
                    enabled: false,
                    status: UpdateStatus::Unavailable,
                    version: None,
                    downloaded_bytes: 0,
                    total_bytes: None,
                    percent: None,
                    message: Some(
                        "Auto-updates are only enabled in official GitHub Release builds."
                            .to_string(),
                    ),
                },
            );
        }
        return;
    }

    if core.lock_inner().update.status == UpdateStatus::ReadyToRestart {
        return;
    }

    if CHECK_IN_FLIGHT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let _guard = InFlightGuard;

    if manual {
        set_update_state(
            app,
            core,
            DesktopUpdateState {
                enabled: true,
                status: UpdateStatus::Checking,
                version: None,
                downloaded_bytes: 0,
                total_bytes: None,
                percent: None,
                message: None,
            },
        );
    }

    let updater = match app.updater() {
        Ok(u) => u,
        Err(err) => {
            if manual {
                set_update_state(
                    app,
                    core,
                    DesktopUpdateState {
                        enabled: true,
                        status: UpdateStatus::Error,
                        version: None,
                        downloaded_bytes: 0,
                        total_bytes: None,
                        percent: None,
                        message: Some(format!("Updater unavailable: {err}")),
                    },
                );
            }
            return;
        }
    };

    let update = match updater.check().await {
        Ok(Some(update)) => update,
        Ok(None) => {
            set_update_state(
                app,
                core,
                DesktopUpdateState {
                    enabled: true,
                    status: if manual {
                        UpdateStatus::UpToDate
                    } else {
                        UpdateStatus::Idle
                    },
                    version: None,
                    downloaded_bytes: 0,
                    total_bytes: None,
                    percent: None,
                    message: None,
                },
            );
            return;
        }
        Err(err) => {
            if manual {
                set_update_state(
                    app,
                    core,
                    DesktopUpdateState {
                        enabled: true,
                        status: UpdateStatus::Error,
                        version: None,
                        downloaded_bytes: 0,
                        total_bytes: None,
                        percent: None,
                        message: Some(format!("Could not check for updates: {err}")),
                    },
                );
            }
            return;
        }
    };

    let target_version = update.version.clone();
    set_update_state(
        app,
        core,
        DesktopUpdateState {
            enabled: true,
            status: UpdateStatus::Downloading,
            version: Some(target_version.clone()),
            downloaded_bytes: 0,
            total_bytes: None,
            percent: Some(0),
            message: None,
        },
    );

    let mut downloaded: u64 = 0;
    let mut last_total: Option<u64> = None;
    let mut last_percent: Option<u8> = Some(0);
    let mut last_emit = Instant::now();

    let app_for_chunk = app.clone();
    let core_for_chunk = Arc::clone(core);
    let version_for_chunk = target_version.clone();
    let on_chunk = move |chunk_len: usize, content_len: Option<u64>| {
        downloaded = downloaded.saturating_add(chunk_len as u64);
        if content_len.is_some() {
            last_total = content_len;
        }
        let percent = last_total
            .filter(|&total| total > 0)
            .map(|total| ((downloaded.saturating_mul(100)) / total).min(100) as u8);

        let percent_changed = percent != last_percent;
        if percent_changed || last_emit.elapsed() >= Duration::from_millis(150) {
            last_percent = percent;
            last_emit = Instant::now();
            set_update_state(
                &app_for_chunk,
                &core_for_chunk,
                DesktopUpdateState {
                    enabled: true,
                    status: UpdateStatus::Downloading,
                    version: Some(version_for_chunk.clone()),
                    downloaded_bytes: downloaded,
                    total_bytes: last_total,
                    percent,
                    message: None,
                },
            );
        }
    };

    #[cfg(not(target_os = "windows"))]
    let stage_result: Result<(), String> = {
        let app_for_finish = app.clone();
        let core_for_finish = Arc::clone(core);
        let version_for_finish = target_version.clone();
        update
            .download_and_install(on_chunk, move || {
                set_update_state(
                    &app_for_finish,
                    &core_for_finish,
                    DesktopUpdateState {
                        enabled: true,
                        status: UpdateStatus::Installing,
                        version: Some(version_for_finish.clone()),
                        downloaded_bytes: 0,
                        total_bytes: None,
                        percent: Some(100),
                        message: None,
                    },
                );
            })
            .await
            .map_err(|e| e.to_string())
    };

    #[cfg(target_os = "windows")]
    let stage_result: Result<(), String> = {
        match update.download(on_chunk, || {}).await {
            Ok(bytes) => {
                let store = app.state::<PendingUpdateStore>();
                let mut guard = store
                    .staged
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                *guard = Some((update, bytes));
                Ok(())
            }
            Err(err) => Err(err.to_string()),
        }
    };

    if let Err(err) = stage_result {
        if manual {
            set_update_state(
                app,
                core,
                DesktopUpdateState {
                    enabled: true,
                    status: UpdateStatus::Error,
                    version: Some(target_version),
                    downloaded_bytes: 0,
                    total_bytes: None,
                    percent: None,
                    message: Some(format!("Update download failed: {err}")),
                },
            );
        } else {
            // Read-only system package (.deb/.rpm) or transient network drop on background check.
            set_update_state(app, core, DesktopUpdateState::initial(true));
        }
        return;
    }

    set_update_state(
        app,
        core,
        DesktopUpdateState {
            enabled: true,
            status: UpdateStatus::ReadyToRestart,
            version: Some(target_version.clone()),
            downloaded_bytes: 0,
            total_bytes: None,
            percent: Some(100),
            message: None,
        },
    );

    core.notify(
        app,
        ToastKind::Update,
        &format!("RustWatch v{target_version} Ready"),
        "Restart RustWatch Desktop to apply the new version.",
        None,
        false,
    );
}
