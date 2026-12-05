//! Which sources can be reached right now.
//!
//! The library usually lives on the Shield's SSD, and the Shield sleeps,
//! reboots for updates, or is simply switched off. While a source is offline
//! its photos stay in the library and browse from the thumbnail cache;
//! anything that needs the files themselves waits until it is back, and
//! nothing is ever removed because a share went quiet.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use parking_lot::RwLock;
use tauri::{AppHandle, Emitter};

use crate::AppState;

/// How often sources are checked.
const EVERY: Duration = Duration::from_secs(20);
/// An unreachable SMB share can take half a minute to fail; we don't wait.
const PATIENCE: Duration = Duration::from_secs(6);

#[derive(Default)]
pub struct Reach {
    /// Offline sources: id and folder.
    offline: RwLock<Vec<(i64, PathBuf)>>,
}

impl Reach {
    pub fn is_offline(&self, source_id: i64) -> bool {
        self.offline.read().iter().any(|(id, _)| *id == source_id)
    }

    /// True when `path` lives in a source that is offline.
    pub fn covers(&self, path: &Path) -> bool {
        self.offline
            .read()
            .iter()
            .any(|(_, root)| path.starts_with(root))
    }

    /// Records whether a source answered; true if that changed anything.
    fn set(&self, id: i64, root: &Path, reachable: bool) -> bool {
        let mut offline = self.offline.write();
        let known = offline.iter().position(|(i, _)| *i == id);
        match (known, reachable) {
            (Some(i), true) => {
                offline.remove(i);
                true
            }
            (None, false) => {
                offline.push((id, root.to_path_buf()));
                true
            }
            _ => false,
        }
    }

    fn forget_removed(&self, ids: &[i64]) {
        self.offline.write().retain(|(id, _)| ids.contains(id));
    }
}

/// A folder on another machine: `\\SHIELD\Photos`, or a drive letter
/// mapped to one.
pub fn is_network(path: &Path) -> bool {
    let text = path.to_string_lossy();
    if text.starts_with(r"\\") || text.starts_with("//") {
        return !text.starts_with(r"\\?\") || text.starts_with(r"\\?\UNC\");
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let Some(letter) = text.get(..2).filter(|d| d.ends_with(':')) else {
            return false;
        };
        let root: Vec<u16> = std::ffi::OsStr::new(&format!("{letter}\\"))
            .encode_wide()
            .chain([0])
            .collect();
        // SAFETY: a NUL-terminated wide string that lives through the call.
        let kind = unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) };
        kind == windows_sys::Win32::Storage::FileSystem::DRIVE_REMOTE
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// True if `dir` answers within [`PATIENCE`].
pub fn reachable(dir: &Path) -> bool {
    let (tx, rx) = mpsc::channel();
    let dir = dir.to_path_buf();
    // A hung check is left to finish on its own.
    let spawned = std::thread::Builder::new()
        .name("fuji-reach-probe".into())
        .spawn(move || {
            let _ = tx.send(dir.is_dir());
        });
    spawned.is_ok() && rx.recv_timeout(PATIENCE).unwrap_or(false)
}

/// Checks one source now, telling the window if it went off- or online.
/// Returns whether it can be reached.
pub fn check(app: &AppHandle, state: &AppState, id: i64, root: &Path) -> bool {
    let ok = reachable(root);
    if state.reach.set(id, root, ok) {
        if ok {
            log::info!("{} is back", root.display());
        } else {
            log::warn!("{} can't be reached", root.display());
        }
        let _ = app.emit("sources-changed", ());
    }
    ok
}

/// How often a library on another PC's network (the Shield) is looked over
/// for what the other PCs changed there, while it's reachable. It's also
/// looked over when the app starts, when it comes back, and when the window
/// comes back into use after a while.
const LOOK_EVERY: u32 = 15; // × EVERY: 5 minutes

/// Watches every source; when one comes back, rescans it and saves the
/// sidecars that had to wait. Every few minutes, looks over the network
/// ones for other PCs' changes, so a PC left on (or running by the clock)
/// keeps up with the others.
pub fn spawn(app: AppHandle, state: Arc<AppState>) {
    std::thread::Builder::new()
        .name("fuji-reach".into())
        .spawn(move || {
            let mut rounds = 0u32;
            loop {
                std::thread::sleep(EVERY);
                rounds += 1;
                let sources = state.lib.sources().unwrap_or_default();
                let ids: Vec<i64> = sources.iter().map(|s| s.id).collect();
                state.reach.forget_removed(&ids);
                let mut back = false;
                for source in &sources {
                    let was_offline = state.reach.is_offline(source.id);
                    let ok = check(&app, &state, source.id, Path::new(&source.path));
                    back |= was_offline && ok;
                }
                if back {
                    crate::sidecars::flush(&state);
                    crate::spawn_scan(app.clone(), state.clone());
                    rounds = 0;
                } else if rounds >= LOOK_EVERY {
                    rounds = 0;
                    let shared = sources
                        .iter()
                        .any(|s| is_network(Path::new(&s.path)) && !state.reach.is_offline(s.id));
                    if shared {
                        // Anything this PC couldn't save before goes now too.
                        crate::sidecars::flush(&state);
                        crate::spawn_quiet_scan(app.clone(), state.clone());
                    }
                }
            }
        })
        .expect("spawn reachability monitor");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_sources_cover_their_photos() {
        let reach = Reach::default();
        let root = Path::new("/shield/photos");
        assert!(reach.set(1, root, false));
        assert!(!reach.set(1, root, false), "no change the second time");
        assert!(reach.is_offline(1));
        assert!(reach.covers(Path::new("/shield/photos/2026/DSCF0001.JPG")));
        assert!(!reach.covers(Path::new("/shield/photos-old/DSCF0001.JPG")));
        assert!(reach.set(1, root, true));
        assert!(!reach.is_offline(1));
        assert!(!reach.covers(Path::new("/shield/photos/2026/DSCF0001.JPG")));
    }

    #[test]
    fn shares_are_told_from_local_folders() {
        assert!(is_network(Path::new(r"\\SHIELD\Samsung_T7\Photos")));
        assert!(is_network(Path::new(r"\\?\UNC\SHIELD\Samsung_T7")));
        assert!(!is_network(Path::new(r"\\?\C:\Users\me\Pictures")));
        assert!(!is_network(Path::new("/home/me/Pictures")));
    }

    #[test]
    fn folders_that_exist_are_reachable() {
        let dir = std::env::temp_dir();
        assert!(reachable(&dir));
        assert!(!reachable(&dir.join("fujicloud-no-such-folder-7f3a")));
    }
}
