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
/// How often one that's offline is looked at for coming back: it should
/// show as back within moments of Explorer opening it.
const OFFLINE_EVERY: Duration = Duration::from_secs(5);
/// An unreachable SMB share can take half a minute to fail; we don't wait
/// that long. A drive waking from sleep can take ten seconds to answer,
/// though, and that isn't offline.
const PATIENCE: Duration = Duration::from_secs(12);

/// Set to have the sources looked at right away.
static LOOK_NOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Looks at every source again now, rather than at the next round: the
/// window came back into use, or "Check again" was asked for.
pub fn look_now() {
    LOOK_NOW.store(true, std::sync::atomic::Ordering::Relaxed);
}

#[derive(Default)]
pub struct Reach {
    /// Offline sources: id and folder.
    offline: RwLock<Vec<(i64, PathBuf)>>,
    /// When each offline source was last seen answering, for the log.
    lost_at: parking_lot::Mutex<std::collections::HashMap<i64, std::time::Instant>>,
    /// When a slow answer was last written to the log, per source.
    slow_logged: parking_lot::Mutex<std::collections::HashMap<i64, std::time::Instant>>,
    /// Checks in a row each source didn't answer.
    misses: parking_lot::Mutex<std::collections::HashMap<i64, u32>>,
}

/// Checks in a row a source must miss before it's taken for offline: a
/// busy drive (a big delete or copy under way) can miss one.
const MISSES: u32 = 2;

/// An answer slower than this is worth a line in the log: the Shield
/// waking its drive, a weak Wi-Fi link, a share Windows had to look up.
const SLOW: Duration = Duration::from_millis(2000);

/// How long ago, in words, for the log: "40 s", "12 min", "3.5 h".
pub fn span(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s < 90.0 {
        format!("{s:.1} s")
    } else if s < 5400.0 {
        format!("{:.0} min", s / 60.0)
    } else {
        format!("{:.1} h", s / 3600.0)
    }
}

/// Bytes over time, for the log: "38.2 MB/s".
pub fn rate(bytes: u64, took: Duration) -> String {
    let secs = took.as_secs_f64().max(0.001);
    format!("{:.1} MB/s", bytes as f64 / 1_048_576.0 / secs)
}

impl Reach {
    /// How long a source has been out of reach, if it is.
    pub fn offline_for(&self, source_id: i64) -> Option<Duration> {
        self.lost_at.lock().get(&source_id).map(|t| t.elapsed())
    }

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

    /// Counts one check of a source: whether it now counts as reachable
    /// (a single miss from one that was answering is let pass).
    fn answered(&self, id: i64, ok: bool) -> bool {
        let mut misses = self.misses.lock();
        if ok {
            misses.remove(&id);
            return true;
        }
        let n = misses.entry(id).or_default();
        *n += 1;
        *n < MISSES && !self.is_offline(id)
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
        // DRIVE_REMOTE: a drive letter mapped to a share.
        kind == 4
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// True if `dir` answers within [`PATIENCE`].
pub fn reachable(dir: &Path) -> bool {
    probe(dir).0
}

/// Whether `dir` answers within [`PATIENCE`], how long it took, and if not,
/// why: what Windows said, or that it didn't answer at all.
pub fn probe(dir: &Path) -> (bool, Duration, Option<String>) {
    let first = probe_once(dir);
    if first.0 || first.1 >= PATIENCE {
        return first;
    }
    // Refused straight away: a share Windows hasn't reconnected yet often
    // says "network path not found" once, then answers. Ask once more.
    std::thread::sleep(Duration::from_millis(750));
    let second = probe_once(dir);
    if second.0 { second } else { first }
}

fn probe_once(dir: &Path) -> (bool, Duration, Option<String>) {
    let (tx, rx) = mpsc::channel();
    let dir = dir.to_path_buf();
    let start = std::time::Instant::now();
    // A hung check is left to finish on its own.
    let spawned = std::thread::Builder::new()
        .name("fuji-reach-probe".into())
        .spawn(move || {
            let answer = match std::fs::metadata(&dir) {
                Ok(md) if md.is_dir() => Ok(()),
                Ok(_) => Err("it isn't a folder".to_owned()),
                // The top of a share (\\SHIELD\Photos) can refuse being
                // looked at itself while listing it works, as Explorer does.
                Err(e) => match std::fs::read_dir(&dir) {
                    Ok(_) => Ok(()),
                    Err(_) => Err(e.to_string()),
                },
            };
            let _ = tx.send(answer);
        });
    if spawned.is_err() {
        return (
            false,
            start.elapsed(),
            Some("couldn't start the check".into()),
        );
    }
    match rx.recv_timeout(PATIENCE) {
        Ok(Ok(())) => (true, start.elapsed(), None),
        Ok(Err(why)) => (false, start.elapsed(), Some(why)),
        Err(_) => (
            false,
            start.elapsed(),
            Some(format!("no answer in {} s", PATIENCE.as_secs())),
        ),
    }
}

/// Checks one source now, telling the window if it went off- or online.
/// Returns whether it can be reached.
pub fn check(app: &AppHandle, state: &AppState, id: i64, root: &Path) -> bool {
    let (answered, took, why) = probe(root);
    let reach = &state.reach;
    let ok = reach.answered(id, answered);
    if !answered && ok {
        log::info!(
            "network: {} didn't answer once ({}); checking again before calling it unreachable",
            root.display(),
            why.as_deref().unwrap_or("no reason given")
        );
    }
    if reach.set(id, root, ok) {
        if ok {
            let away = reach.lost_at.lock().remove(&id);
            log::info!(
                "network: {} is back{} (answered in {} ms)",
                root.display(),
                away.map(|t| format!(" after {}", span(t.elapsed())))
                    .unwrap_or_default(),
                took.as_millis()
            );
        } else {
            reach.lost_at.lock().insert(id, std::time::Instant::now());
            log::warn!(
                "network: {} can't be reached: {}. Photos browse from the cache; changes wait.",
                root.display(),
                why.as_deref().unwrap_or("no reason given")
            );
        }
        let _ = app.emit("sources-changed", ());
    } else if ok && took > SLOW {
        let mut logged = reach.slow_logged.lock();
        let due = logged
            .get(&id)
            .is_none_or(|t| t.elapsed() > Duration::from_secs(300));
        if due {
            logged.insert(id, std::time::Instant::now());
            log::warn!(
                "network: {} is slow to answer ({} ms): the drive waking, a weak link, or the name being looked up",
                root.display(),
                took.as_millis()
            );
        }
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
            let mut last = std::time::Instant::now();
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let asked = LOOK_NOW.swap(false, std::sync::atomic::Ordering::Relaxed);
                let any_offline = !state.reach.offline.read().is_empty();
                let due =
                    last.elapsed() >= EVERY || (any_offline && last.elapsed() >= OFFLINE_EVERY);
                if !asked && !due {
                    continue;
                }
                if last.elapsed() >= EVERY {
                    rounds += 1;
                }
                last = std::time::Instant::now();
                let sources = state.lib.sources().unwrap_or_default();
                let ids: Vec<i64> = sources.iter().map(|s| s.id).collect();
                state.reach.forget_removed(&ids);
                let mut back = false;
                for source in &sources {
                    let was_offline = state.reach.is_offline(source.id);
                    let ok = check(&app, &state, source.id, Path::new(&source.path));
                    back |= was_offline && ok;
                }
                // Photos waiting to be copied to the library go as soon as
                // it answers, not at their next try minutes from now.
                if let Some((_, library)) = crate::sync::waiting_for()
                    && reachable(Path::new(&library))
                {
                    crate::sync::retry_now();
                }
                if back {
                    crate::backup::soon();
                    crate::network::soon();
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

    /// One missed check from a busy drive doesn't take it offline; two in
    /// a row do, and once offline, the next miss keeps it so.
    #[test]
    fn one_missed_check_is_let_pass() {
        let reach = Reach::default();
        assert!(reach.answered(1, false));
        assert!(reach.answered(1, true));
        assert!(reach.answered(1, false));
        assert!(!reach.answered(1, false));
        reach.set(1, Path::new("/shield"), false);
        assert!(!reach.answered(1, false));
        assert!(reach.answered(1, true));
    }

    #[test]
    fn times_and_speeds_read_well_in_the_log() {
        assert_eq!(span(Duration::from_millis(4200)), "4.2 s");
        assert_eq!(span(Duration::from_secs(12 * 60)), "12 min");
        assert_eq!(span(Duration::from_secs(3 * 3600 + 1800)), "3.5 h");
        assert_eq!(rate(80 << 20, Duration::from_secs(2)), "40.0 MB/s");
        let (ok, _, why) = probe(Path::new("/no-such-share/Photos"));
        assert!(!ok && why.is_some());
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
