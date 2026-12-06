//! Uploads this computer's photos to its folder on the network drive
//! (`\\NAS\Photos\<computer>`): soon after new photos arrive or marks
//! change, every hour, and when asked. A photo deleted here goes into the
//! trash there too; deletions made while the drive is away wait for it.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use fuji_core::{backup, discard, network};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::AppState;

/// A pass runs at least this often while the app is open.
const EVERY: Duration = Duration::from_secs(3600);
/// Imports and ratings arrive in bursts; wait for the burst to end.
const SETTLE: Duration = Duration::from_secs(30);
/// The first pass after the app starts, once the scan has had a go.
const FIRST: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Status {
    /// This computer's folder on the network drive, or None when off.
    pub target: Option<String>,
    /// The name of this computer's folder there.
    pub name: String,
    /// Unix seconds when the last complete pass finished.
    pub last_uploaded: Option<i64>,
    pub running: bool,
    pub done: usize,
    pub total: usize,
    /// Why the last pass didn't finish cleanly.
    pub error: Option<String>,
    /// Library folders that are on the network drive already, so aren't
    /// uploaded (set up as earlier versions did).
    pub on_the_drive: Vec<String>,
    /// Copies on the network drive still to be put in its trash (deleted
    /// here while it was away).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub to_delete: Vec<PathBuf>,
}

pub struct Network {
    status: Mutex<Status>,
    file: PathBuf,
}

impl Network {
    pub fn new(file: PathBuf) -> Self {
        let saved: Status = std::fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Network {
            status: Mutex::new(Status {
                last_uploaded: saved.last_uploaded,
                error: saved.error,
                to_delete: saved.to_delete,
                ..Status::default()
            }),
            file,
        }
    }

    pub fn status(&self, state: &AppState) -> Status {
        let mut status = self.status.lock().clone();
        let (target, name) = target(state);
        status.target = target.map(|t| t.to_string_lossy().into_owned());
        status.name = name;
        status.on_the_drive = state
            .settings
            .read()
            .network
            .as_deref()
            .map(|net| {
                state
                    .lib
                    .sources()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|s| overlaps(Path::new(&s.path), net))
                    .map(|s| s.path)
                    .collect()
            })
            .unwrap_or_default();
        status
    }

    fn update(&self, app: &AppHandle, state: &AppState, change: impl FnOnce(&mut Status)) {
        change(&mut self.status.lock());
        let _ = app.emit("network", self.status(state));
    }

    fn save(&self) {
        let status = self.status.lock().clone();
        if let Ok(json) = serde_json::to_vec(&status) {
            let _ = std::fs::write(&self.file, json);
        }
    }

    /// Photos deleted here (their files, under the library folder `root`):
    /// their copies on the network drive go into its trash too.
    pub fn deleted(&self, state: &AppState, root: &Path, files: &[PathBuf]) {
        let (Some(mine), _) = target(state) else {
            return;
        };
        if overlaps(root, mine.parent().unwrap_or(&mine)) {
            return; // the library folder is on the drive: nothing uploaded
        }
        let copies = files
            .iter()
            .filter_map(|f| network::copy_of(&mine, root, f));
        self.status.lock().to_delete.extend(copies);
        self.save();
        soon();
    }
}

/// One folder inside the other (or the same).
fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// This computer's folder on the network drive (None when off), and its name.
pub fn target(state: &AppState) -> (Option<PathBuf>, String) {
    let settings = state.settings.read();
    let name = settings
        .network_name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(fuji_core::device_name);
    let target = settings
        .network
        .as_deref()
        .map(|net| network::computer_folder(net, &name));
    (target, name)
}

static QUEUE: OnceLock<mpsc::Sender<bool>> = OnceLock::new();

/// Asks for a pass once things settle (after an import, or new marks).
pub fn soon() {
    if let Some(tx) = QUEUE.get() {
        let _ = tx.send(false);
    }
}

/// Asks for a pass right away ("Upload now", or a new folder).
pub fn now() {
    if let Some(tx) = QUEUE.get() {
        let _ = tx.send(true);
    }
}

pub fn start(app: AppHandle, state: Arc<AppState>) {
    let (tx, rx) = mpsc::channel::<bool>();
    if QUEUE.set(tx).is_err() {
        return;
    }
    std::thread::Builder::new()
        .name("fuji-network".into())
        .spawn(move || {
            let mut due = Instant::now() + FIRST;
            loop {
                let wait = due.saturating_duration_since(Instant::now());
                match rx.recv_timeout(wait) {
                    Ok(true) => due = Instant::now(),
                    Ok(false) => due = due.min(Instant::now() + SETTLE),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
                if Instant::now() < due {
                    continue;
                }
                pass(&app, &state);
                due = Instant::now() + EVERY;
            }
        })
        .expect("spawn network thread");
}

fn pass(app: &AppHandle, state: &AppState) {
    let (Some(mine), name) = target(state) else {
        return;
    };
    let net = mine.parent().unwrap_or(&mine).to_path_buf();
    let up = &state.network;
    if !crate::reach::reachable(&net) {
        up.update(app, state, |s| {
            s.error = Some(format!(
                "The network drive {} can't be reached. Is it switched on, and this computer on the same network?",
                net.display()
            ));
        });
        up.save();
        return;
    }
    up.update(app, state, |s| {
        (s.running, s.done, s.total, s.error) = (true, 0, 0, None);
    });
    let mut problems = Vec::new();
    if let Err(e) = network::mark(&mine, &name) {
        log::warn!("network: couldn't set up {}: {e}", mine.display());
        problems.push(format!("{} couldn't be set up: {e}", mine.display()));
    }

    // Deleted here first, so nothing deleted is uploaded again meanwhile.
    let doomed = std::mem::take(&mut up.status.lock().to_delete);
    if !doomed.is_empty() {
        let trash = discard::TrashFolder::new(&mine);
        let mut kept = Vec::new();
        for copy in doomed {
            match trash.take(&copy) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    log::warn!("network: couldn't delete {}: {e}", copy.display());
                    kept.push(copy);
                }
            }
        }
        if !kept.is_empty() {
            problems.push(format!(
                "{} deleted here couldn't be deleted on the network drive yet",
                plural(kept.len(), "file")
            ));
        }
        up.status.lock().to_delete.splice(0..0, kept);
        up.save();
    }

    let mut jobs = Vec::new();
    for source in state.lib.sources().unwrap_or_default() {
        let root = Path::new(&source.path);
        // Already on the drive (a library set up as earlier versions did).
        if overlaps(root, &net) {
            continue;
        }
        if state.reach.is_offline(source.id) {
            problems.push(format!(
                "{} can't be reached, so it wasn't uploaded",
                source.label
            ));
            continue;
        }
        match network::plan(root, &mine) {
            Ok(found) => jobs.extend(found),
            Err(e) => problems.push(format!("{}: {e}", source.label)),
        }
    }
    if !jobs.is_empty() {
        log::info!(
            "network: uploading {} files ({} MB) to {}",
            jobs.len(),
            jobs.iter().map(|j| j.size).sum::<u64>() >> 20,
            mine.display()
        );
    }
    let started = Instant::now();
    let still_wanted = || {
        // Photos being copied in go first: both at once share the network.
        while crate::sync::importing() && target(state).0.as_deref() == Some(mine.as_path()) {
            std::thread::sleep(Duration::from_secs(2));
        }
        target(state).0.as_deref() == Some(mine.as_path())
    };
    let last_emit = Mutex::new(Instant::now());
    let report = backup::run(
        &jobs,
        &|done, total| {
            let mut last = last_emit.lock();
            if done == total || last.elapsed() > Duration::from_millis(500) {
                *last = Instant::now();
                up.update(app, state, |s| (s.done, s.total) = (done, total));
            }
        },
        &still_wanted,
    );
    for (file, why) in &report.failed {
        log::warn!("network: upload of {}: {why}", file.display());
    }
    if !report.failed.is_empty() {
        problems.push(format!(
            "{} couldn't be uploaded (see the log)",
            plural(report.failed.len(), "file")
        ));
    }
    if report.copied > 0 || !problems.is_empty() {
        log::info!(
            "network: {} files ({} MB) uploaded to {} in {} ({}), {} problems",
            report.copied,
            report.bytes >> 20,
            mine.display(),
            crate::reach::span(started.elapsed()),
            crate::reach::rate(report.bytes, started.elapsed()),
            problems.len()
        );
    }
    for problem in &problems {
        log::warn!("network: {problem}");
    }
    let finished = still_wanted();
    up.update(app, state, |s| {
        s.running = false;
        if finished {
            s.last_uploaded = Some(chrono::Utc::now().timestamp());
        }
        s.error = (!problems.is_empty()).then(|| problems.join(". "));
    });
    up.save();
}

fn plural(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}
