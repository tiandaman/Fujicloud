//! The lines at the top of the menu of the icon by the clock: what importing
//! and the backup are doing, and what Fujicloud is costing the PC right now
//! (processor, memory, and how fast it's reading and writing files, which
//! for a library on a network drive is the network).

use std::sync::Arc;
use std::time::Duration;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tauri::menu::MenuItem;
use tauri::{AppHandle, Manager, Wry};

use crate::AppState;

pub struct Lines {
    pub sync: MenuItem<Wry>,
    pub backup: MenuItem<Wry>,
    pub usage: MenuItem<Wry>,
    pub data: MenuItem<Wry>,
}

/// How often the lines are brought up to date: often enough to watch, far
/// too seldom to cost anything.
const EVERY: Duration = Duration::from_secs(3);

pub fn start(app: AppHandle, lines: Lines) {
    std::thread::Builder::new()
        .name("fuji-tray".into())
        .spawn(move || {
            let me = Pid::from_u32(std::process::id());
            // Without it the menu still says what sync and backup are doing.
            let mut sys = System::new().ok();
            let refresh = ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_disk_usage();
            let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f32;
            loop {
                if let Some(sys) = sys.as_mut() {
                    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[me]), true, refresh);
                }
                if let Some(state) = app.try_state::<Arc<AppState>>() {
                    let _ = lines.sync.set_text(sync_line());
                    let _ = lines.backup.set_text(backup_line(&state));
                }
                if let Some(p) = sys.as_ref().and_then(|s| s.process(me)) {
                    // Per core in sysinfo: as a share of the whole processor.
                    let cpu = p.cpu_usage() / cores;
                    let _ = lines.usage.set_text(format!(
                        "Processor {cpu:.0}%  ·  Memory {}",
                        size(p.memory())
                    ));
                    let disk = p.disk_usage();
                    let secs = EVERY.as_secs_f64();
                    let _ = lines.data.set_text(format!(
                        "Reading {}/s  ·  Writing {}/s",
                        size((disk.read_bytes as f64 / secs) as u64),
                        size((disk.written_bytes as f64 / secs) as u64)
                    ));
                }
                std::thread::sleep(EVERY);
            }
        })
        .expect("spawn tray lines");
}

fn sync_line() -> String {
    match crate::sync::last_status() {
        None => "Sync: off".to_owned(),
        Some(s) if s.copying > 0 && s.total > 0 => {
            format!(
                "Sync: copying {} of {} photos",
                s.done.min(s.total),
                s.total
            )
        }
        Some(s) if s.waiting > 0 => format!(
            "Sync: {} photo{} waiting for the library",
            s.waiting,
            if s.waiting == 1 { "" } else { "s" }
        ),
        Some(_) => "Sync: watching for new photos".to_owned(),
    }
}

fn backup_line(state: &AppState) -> String {
    let b = state.backup.status(state);
    if b.target.is_none() {
        return "Backup: off".to_owned();
    }
    if b.running {
        return if b.total > 0 {
            format!("Backup: {} of {} photos", b.done.min(b.total), b.total)
        } else {
            "Backup: looking for changes".to_owned()
        };
    }
    if b.checking {
        return format!("Backup: checking {} of {}", b.check_done, b.check_total);
    }
    if let Some(error) = &b.error {
        let short: String = error.chars().take(60).collect();
        return format!("Backup: problem: {short}");
    }
    match b.last_backed_up {
        Some(t) => format!(
            "Backup: up to date ({})",
            crate::reach::span(Duration::from_secs(
                (chrono::Utc::now().timestamp() - t).max(0) as u64
            )) + " ago"
        ),
        None => "Backup: not run yet".to_owned(),
    }
}

/// "180 MB", "1.2 GB", "640 KB".
fn size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.0} MB", b / 1e6)
    } else {
        format!("{:.0} KB", b / 1e3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_well() {
        assert_eq!(size(180_000_000), "180 MB");
        assert_eq!(size(1_234_000_000), "1.2 GB");
        assert_eq!(size(640_000), "640 KB");
        assert_eq!(size(0), "0 KB");
    }
}
