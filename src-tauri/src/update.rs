//! Keeping Fujicloud up to date by itself.
//!
//! A few minutes after it starts, and every six hours after, the app asks
//! GitHub for the newest release (a small `latest.json`). A newer version
//! is downloaded quietly, and its signature checked against the key built
//! into the app, so only builds signed by this project's key are installed.
//!
//! When it's ready:
//! - running by the clock with the window closed, it installs and restarts
//!   at once, unless photos are being imported or backed up (then it waits);
//! - with the window open, the window offers "Restart to update", and it's
//!   installed the next time Fujicloud is quit from the icon by the clock.
//!
//! "Install updates automatically" off in Settings: it only looks when
//! asked (Check for updates), and installs only when asked.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::AppState;

const FIRST_LOOK: Duration = Duration::from_secs(3 * 60);
const LOOK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const TICK: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Downloading,
    Ready,
    Installing,
    Error,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub current: String,
    pub phase: Phase,
    /// The newer version found.
    pub version: Option<String>,
    /// What's new in it (the release's notes).
    pub notes: Option<String>,
    pub done: u64,
    pub total: u64,
    pub error: Option<String>,
    /// When it last looked (Unix seconds).
    pub checked_at: Option<i64>,
}

static STATUS: Mutex<Option<Status>> = Mutex::new(None);
/// The downloaded update, waiting to be installed.
static READY: Mutex<Option<(Update, Vec<u8>)>> = Mutex::new(None);
static LOOKING: AtomicBool = AtomicBool::new(false);

pub fn status(app: &AppHandle) -> Status {
    let mut s = STATUS.lock().clone().unwrap_or_default();
    s.current = app.package_info().version.to_string();
    s
}

fn set(app: &AppHandle, f: impl FnOnce(&mut Status)) {
    {
        let mut s = STATUS.lock();
        f(s.get_or_insert_with(Status::default));
    }
    let _ = app.emit("update", status(app));
}

fn automatic(state: &AppState) -> bool {
    state.settings.read().auto_update != Some(false)
}

/// Looks now and then, and installs what it finds when the time is right.
pub fn spawn(app: AppHandle, state: Arc<AppState>) {
    let _ = std::thread::Builder::new()
        .name("fuji-update".into())
        .spawn(move || {
            std::thread::sleep(FIRST_LOOK);
            let mut since = LOOK_EVERY;
            loop {
                if since >= LOOK_EVERY && automatic(&state) {
                    look(&app, &state);
                    since = Duration::ZERO;
                }
                if automatic(&state) && quiet_moment(&state) && READY.lock().is_some() {
                    log::info!("update: installing while nothing needs the app");
                    install(&app);
                }
                std::thread::sleep(TICK);
                since += TICK;
            }
        });
}

/// Looks for a newer version now (Settings' Check for updates), and
/// downloads it if there is one.
pub fn check_now(app: AppHandle, state: Arc<AppState>) {
    let _ = std::thread::Builder::new()
        .name("fuji-update-check".into())
        .spawn(move || look(&app, &state));
}

/// The window is closed, and nothing is being imported or backed up.
fn quiet_moment(state: &AppState) -> bool {
    let backup = state.backup.status(state);
    crate::quiet::hidden() && !crate::sync::importing() && !backup.running
}

fn look(app: &AppHandle, state: &AppState) {
    if READY.lock().is_some() || LOOKING.swap(true, Ordering::AcqRel) {
        return;
    }
    let result = tauri::async_runtime::block_on(find_and_fetch(app));
    LOOKING.store(false, Ordering::Release);
    let now = chrono::Utc::now().timestamp();
    match result {
        Ok(Some(version)) => {
            log::info!("update: {version} downloaded and ready to install");
            set(app, |s| {
                s.phase = Phase::Ready;
                s.checked_at = Some(now);
            });
            if automatic(state) && quiet_moment(state) {
                install(app);
            }
        }
        Ok(None) => set(app, |s| {
            s.phase = Phase::UpToDate;
            s.error = None;
            s.checked_at = Some(now);
        }),
        Err(e) => {
            log::warn!("update: couldn't check for a new version: {e}");
            set(app, |s| {
                s.phase = Phase::Error;
                s.error = Some(e);
                s.checked_at = Some(now);
            });
        }
    }
}

/// The newer version, downloaded, if there is one.
async fn find_and_fetch(app: &AppHandle) -> Result<Option<String>, String> {
    set(app, |s| {
        s.phase = Phase::Checking;
        s.error = None;
    });
    let updater = app.updater().map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(plain)? else {
        return Ok(None);
    };
    let version = update.version.clone();
    log::info!(
        "update: {version} is out (this is {}); downloading",
        update.current_version
    );
    set(app, |s| {
        s.phase = Phase::Downloading;
        s.version = Some(version.clone());
        s.notes = update.body.clone();
        (s.done, s.total) = (0, 0);
    });
    let mut done = 0u64;
    let mut last = std::time::Instant::now();
    let bytes = update
        .download(
            |chunk, total| {
                done += chunk as u64;
                if last.elapsed() > Duration::from_millis(250) {
                    last = std::time::Instant::now();
                    set(app, |s| (s.done, s.total) = (done, total.unwrap_or(0)));
                }
            },
            || {},
        )
        .await
        .map_err(plain)?;
    *READY.lock() = Some((update, bytes));
    Ok(Some(version))
}

fn plain(e: tauri_plugin_updater::Error) -> String {
    let text = e.to_string();
    if text.contains("signature") {
        format!("the download isn't signed by Fujicloud's key, so it wasn't installed ({text})")
    } else if text.to_lowercase().contains("network") || text.contains("dns") {
        format!("couldn't reach GitHub ({text})")
    } else {
        text
    }
}

/// Installs the waiting update and starts the new version. On Windows the
/// installer takes over and this process ends here.
pub fn install(app: &AppHandle) -> bool {
    let Some((update, bytes)) = READY.lock().take() else {
        return false;
    };
    set(app, |s| s.phase = Phase::Installing);
    log::info!("update: installing {}", update.version);
    match update.install(&bytes) {
        Ok(()) => {
            // Windows doesn't get here; elsewhere, start the new version.
            app.restart();
        }
        Err(e) => {
            log::warn!("update: couldn't install {}: {e}", update.version);
            set(app, |s| {
                s.phase = Phase::Error;
                s.error = Some(format!("couldn't install it: {e}"));
            });
            false
        }
    }
}
