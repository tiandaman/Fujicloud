//! Running by the clock: as little as possible, and a word when something
//! needs a person.
//!
//! With the window closed the app keeps importing, syncing, backing up and
//! analysing, so it keeps going, but lightly:
//! - the window is closed for real, not hidden, so its web view (the biggest
//!   user of memory) goes; it's made again when the icon is clicked;
//! - Windows is told the app is background work, which lowers its processor,
//!   disk and memory priority so it never slows what you're doing;
//! - the analysis models are let go from memory once nothing has needed
//!   them for a few minutes.
//!
//! Meanwhile it watches for problems worth interrupting you for, and shows a
//! Windows notification for each, once (again only if it comes back):
//! the library folder out of reach for a while with photos waiting to go
//! into it, photos damaged in the library, and the backup not having run
//! for days.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tauri::{AppHandle, Manager};

use crate::AppState;

static HIDDEN: AtomicBool = AtomicBool::new(false);

/// The window is closed and the app is running by the clock.
pub fn hidden() -> bool {
    HIDDEN.load(Ordering::Relaxed)
}

/// The window has closed with the app carrying on by the clock.
pub fn to_tray() {
    if !HIDDEN.swap(true, Ordering::Relaxed) {
        background(true);
        log::info!("running by the clock: window closed, working at low priority");
    }
}

/// Opens the window again (making it anew if it was closed).
pub fn from_tray(app: &AppHandle) {
    if HIDDEN.swap(false, Ordering::Relaxed) {
        background(false);
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        return;
    }
    let Some(config) = app.config().app.windows.first().cloned() else {
        return;
    };
    match tauri::WebviewWindowBuilder::from_config(app, &config).and_then(|b| b.build()) {
        Ok(window) => {
            #[cfg(windows)]
            {
                let _ = window_vibrancy::apply_mica(&window, Some(true));
            }
            let _ = window.set_focus();
        }
        Err(e) => log::warn!("couldn't open the window again: {e}"),
    }
}

/// Tells Windows the app is (or no longer is) background work: lower
/// processor, disk and memory priority, so it never slows anything else.
fn background(on: bool) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentProcess, PROCESS_MODE_BACKGROUND_BEGIN, PROCESS_MODE_BACKGROUND_END,
            SetPriorityClass,
        };
        let mode = if on {
            PROCESS_MODE_BACKGROUND_BEGIN
        } else {
            PROCESS_MODE_BACKGROUND_END
        };
        // SAFETY: the pseudo-handle of this process, always valid.
        unsafe {
            SetPriorityClass(GetCurrentProcess(), mode);
        }
    }
    #[cfg(not(windows))]
    let _ = on;
}

/// How long models stay in memory, unused, while running by the clock.
const IDLE: Duration = Duration::from_secs(180);
/// How long the library folder may be out of reach, with photos waiting,
/// before it's worth a notification.
const AWAY: Duration = Duration::from_secs(15 * 60);
/// How old the last backup may be before a failing one is worth one.
const STALE_BACKUP: i64 = 3 * 86_400;
/// The same problem isn't notified again sooner than this.
const AGAIN: Duration = Duration::from_secs(12 * 3600);

pub fn spawn(app: AppHandle, state: Arc<AppState>) {
    std::thread::Builder::new()
        .name("fuji-quiet".into())
        .spawn(move || {
            let mut idle_since: Option<Instant> = None;
            let told: Mutex<HashMap<String, Instant>> = Mutex::default();
            loop {
                std::thread::sleep(Duration::from_secs(30));
                if !hidden() {
                    idle_since = None;
                    told.lock().retain(|key, _| current(&state).iter().any(|a| &a.key == key));
                    continue;
                }
                // Models out of memory once nothing has needed them a while.
                let busy = state.scanning.load(Ordering::Acquire) || crate::sync::importing();
                match (busy, idle_since) {
                    (true, _) => idle_since = None,
                    (false, None) => idle_since = Some(Instant::now()),
                    (false, Some(t)) if t.elapsed() >= IDLE => {
                        let freed = [
                            state.smart.unload(),
                            state.faces.unload_idle(),
                            state.pets.unload(),
                            state.texts.unload(),
                        ];
                        if freed.contains(&true) {
                            log::info!("running by the clock: analysis models let go from memory until needed");
                        }
                        idle_since = Some(Instant::now());
                    }
                    _ => {}
                }
                // Problems worth a notification.
                let alerts = current(&state);
                let mut told = told.lock();
                told.retain(|key, _| alerts.iter().any(|a| &a.key == key));
                for alert in alerts {
                    if told.get(&alert.key).is_some_and(|t| t.elapsed() < AGAIN) {
                        continue;
                    }
                    told.insert(alert.key.clone(), Instant::now());
                    log::warn!("told the user: {}: {}", alert.title, alert.body);
                    notify(&app, &alert.title, &alert.body);
                }
                update_tray(&app, told.len());
            }
        })
        .expect("spawn background watcher");
}

struct Alert {
    key: String,
    title: String,
    body: String,
}

/// The problems a person should hear about now.
fn current(state: &AppState) -> Vec<Alert> {
    let mut out = Vec::new();
    // The library folder gone for a while, with photos waiting for it.
    let waiting = crate::sync::waiting_for();
    for source in state.lib.sources().unwrap_or_default() {
        if let Some(away) = state.reach.offline_for(source.id)
            && away >= AWAY
            && waiting
                .as_ref()
                .is_some_and(|(n, lib)| *n > 0 && Path::new(lib).starts_with(&source.path))
        {
            out.push(Alert {
                key: format!("away:{}", source.id),
                title: format!("{} can't be reached", source.label),
                body: format!(
                    "For {}. {} wait on this PC to be copied into it. Is the drive, or the device it's on, switched on and on the network?",
                    crate::reach::span(away),
                    waiting.as_ref().map_or(String::new(), |(n, _)| format!("{n} new photo{}", if *n == 1 { "" } else { "s" }))
                ),
            });
        }
    }
    let backup = state.backup.status(state);
    // Photos found damaged in the library (the backup's copies are good).
    let bad_here = backup
        .damaged_side
        .iter()
        .filter(|s| **s == fuji_core::backup::Side::Library)
        .count();
    if bad_here > 0 {
        out.push(Alert {
            key: "damaged-library".into(),
            title: format!(
                "{bad_here} photo{} damaged in the library",
                if bad_here == 1 { " is" } else { "s are" }
            ),
            body: "The backup check found them; the backup's copies are good. The drive may be failing: open Fujicloud, Library health, to see which.".into(),
        });
    }
    // A backup that keeps failing.
    if let (Some(error), Some(_)) = (&backup.error, &backup.target) {
        let last = backup.last_backed_up.unwrap_or(0);
        if chrono::Utc::now().timestamp() - last > STALE_BACKUP {
            out.push(Alert {
                key: "backup".into(),
                title: if last == 0 {
                    "The library has never been backed up".into()
                } else {
                    format!(
                        "No backup for {} days",
                        (chrono::Utc::now().timestamp() - last) / 86_400
                    )
                },
                body: error.clone(),
            });
        }
    }
    out
}

fn notify(app: &AppHandle, title: &str, body: &str) {
    use tauri_plugin_notification::NotificationExt;
    if let Err(e) = app
        .notification()
        .builder()
        .title(title)
        .body(format!(
            "{body}\nOpen Fujicloud from its icon by the clock."
        ))
        .show()
    {
        log::warn!("couldn't show a notification: {e}");
    }
}

/// The icon's tooltip says when something needs a look.
fn update_tray(app: &AppHandle, problems: usize) {
    if let Some(tray) = app.tray_by_id("main") {
        let tip = match problems {
            0 => "Fujicloud".to_owned(),
            1 => "Fujicloud · 1 problem: open to see it".to_owned(),
            n => format!("Fujicloud · {n} problems: open to see them"),
        };
        let _ = tray.set_tooltip(Some(tip));
    }
}
