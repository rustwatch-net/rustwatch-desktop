use crate::SharedCore;
use std::sync::Arc;
use std::time::Duration;
use tauri::AppHandle;
use tauri_plugin_updater::UpdaterExt;

const INITIAL_CHECK_DELAY: Duration = Duration::from_secs(15);
const CHECK_INTERVAL: Duration = Duration::from_secs(4 * 60 * 60);

/// Periodically checks GitHub Releases (`latest.json`) for signed updates,
/// downloads them silently in the background, and performs a brief tray-hidden
/// relaunch once no raid siren is active.
pub fn spawn_auto_updater(app: AppHandle, core: Arc<SharedCore>) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(INITIAL_CHECK_DELAY).await;
        loop {
            if let Err(_err) = check_and_apply_update(&app, &core).await {
                // Network offline, unsigned local build, or read-only system package (.deb/.rpm):
                // stay quiet and retry on the next scheduled tick.
            }
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
    });
}

async fn check_and_apply_update(app: &AppHandle, core: &SharedCore) -> Result<(), String> {
    let updater = app.updater().map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(|e| e.to_string())? else {
        return Ok(());
    };

    update
        .download_and_install(|_chunk, _total| {}, || {})
        .await
        .map_err(|e| e.to_string())?;

    // Never cut off an active raid alarm siren; wait up to 30s for it to finish.
    for _ in 0..60 {
        if !core.siren.is_playing() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    // Keep the settings window hidden on the relaunch so the update does not steal game focus.
    {
        let mut inner = core.lock_inner();
        inner.config.start_hidden_once = true;
    }
    core.save_config_sync();
    core.stop_stream();
    app.restart();
}
