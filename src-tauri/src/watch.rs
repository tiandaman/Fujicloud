//! Photos arriving in the library, seen as they arrive.
//!
//! Another PC copies new shots onto the Shield; this PC's window should show
//! them within seconds, not at its next look. Windows tells a program about
//! changes in a folder on a network share as it does for a local one, so
//! each library folder is watched: when photo files appear or change, and
//! have stopped changing for a few seconds, the library is looked over
//! quietly and what's new comes in (the window is told, with how many).
//!
//! Sidecar changes aren't acted on here: this PC writes those itself all the
//! time. Other PCs' stars and albums come in with the regular look (see
//! `reach`). A watch on a share that drops out is set up again when it's back.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use fuji_core::Kind;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::Mutex;
use tauri::AppHandle;

use crate::AppState;

/// How long photos must stop arriving before they're taken in: a card's
/// worth copied over the network comes in one go, not file by file.
const SETTLE: Duration = Duration::from_secs(4);
/// How often watches are set up again for folders added or come back.
const RECHECK: Duration = Duration::from_secs(30);

/// A photo file worth looking at: not a sidecar, a half-copied file or
/// anything in the trash or another hidden folder.
fn arriving(path: &Path, root: &Path) -> bool {
    if Kind::from_path(path).is_none() {
        return false;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if name.ends_with(".fujicloud-part") || name.starts_with('.') {
        return false;
    }
    path.strip_prefix(root).is_ok_and(|rel| {
        rel.parent().is_none_or(|dirs| {
            dirs.components()
                .all(|c| !fuji_core::scan::skip_dir(&c.as_os_str().to_string_lossy()))
        })
    })
}

/// Something noticed a photo gone from its folder: look the library over.
static LOOK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Asks for a quiet look over the library soon (a few seconds, so many
/// asks at once make one look).
pub fn look_soon() {
    LOOK.store(true, Ordering::Relaxed);
}

pub fn spawn(app: AppHandle, state: Arc<AppState>) {
    std::thread::Builder::new()
        .name("fuji-watch".into())
        .spawn(move || run(app, state))
        .expect("spawn library watcher");
}

fn run(app: AppHandle, state: Arc<AppState>) {
    // Source id → (folder, its watch).
    let mut watches: HashMap<i64, (PathBuf, RecommendedWatcher)> = HashMap::new();
    let last_change: Arc<Mutex<Option<Instant>>> = Arc::default();
    let mut last_recheck = Instant::now() - RECHECK;
    loop {
        std::thread::sleep(Duration::from_millis(500));

        if last_recheck.elapsed() >= RECHECK {
            last_recheck = Instant::now();
            let sources = state.lib.sources().unwrap_or_default();
            // Gone from the library, or offline (the watch died with the share).
            watches.retain(|id, (root, _)| {
                sources
                    .iter()
                    .any(|s| s.id == *id && Path::new(&s.path) == root)
                    && !state.reach.is_offline(*id)
            });
            for source in &sources {
                if watches.contains_key(&source.id) || state.reach.is_offline(source.id) {
                    continue;
                }
                let root = PathBuf::from(&source.path);
                let seen = last_change.clone();
                let watched = root.clone();
                let made =
                    notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                        let Ok(event) = event else { return };
                        if !matches!(
                            event.kind,
                            EventKind::Create(_)
                                | EventKind::Modify(_)
                                | EventKind::Remove(_)
                                | EventKind::Any
                        ) {
                            return;
                        }
                        if event.paths.iter().any(|p| arriving(p, &watched)) {
                            *seen.lock() = Some(Instant::now());
                        }
                    })
                    .and_then(|mut w| w.watch(&root, RecursiveMode::Recursive).map(|()| w));
                match made {
                    Ok(w) => {
                        log::info!(
                            "network: watching {} for photos as they arrive",
                            root.display()
                        );
                        watches.insert(source.id, (root, w));
                    }
                    Err(e) => log::warn!(
                        "network: can't watch {} as photos arrive ({e}); it's looked over every 5 minutes instead",
                        root.display()
                    ),
                }
            }
        }

        if LOOK.swap(false, Ordering::Relaxed) {
            last_change.lock().get_or_insert_with(Instant::now);
        }
        let due = last_change.lock().is_some_and(|t| t.elapsed() >= SETTLE);
        // A look already under way: wait for it, and look again after.
        if due && !state.scanning.load(Ordering::Acquire) {
            *last_change.lock() = None;
            crate::spawn_quiet_scan(app.clone(), state.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_photos_in_the_library_count() {
        let root = Path::new("/lib");
        assert!(arriving(
            Path::new("/lib/2026/2026-12-05/DSCF0001.RAF"),
            root
        ));
        assert!(arriving(Path::new("/lib/IMG_0002.HEIC"), root));
        assert!(!arriving(Path::new("/lib/2026/DSCF0001.xmp"), root));
        assert!(!arriving(
            Path::new("/lib/2026/DSCF0001.RAF.fujicloud-part"),
            root
        ));
        assert!(!arriving(
            Path::new("/lib/.fujicloud-trash/2026/DSCF0001.RAF"),
            root
        ));
        assert!(!arriving(Path::new("/elsewhere/DSCF0001.RAF"), root));
    }
}
