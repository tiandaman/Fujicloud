//! A second copy of the library on another drive (a USB disk, or a OneDrive
//! folder that uploads it). Only new and changed files are copied, each one
//! checked against the original, and nothing is ever deleted from the
//! backup: if a photo disappears from the Shield, the backup still has it.

use std::fs;
use std::path::{Path, PathBuf};

use crate::{Error, Kind, ingest, scan};

/// One file to bring up to date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub src: PathBuf,
    pub dest: PathBuf,
    pub size: u64,
}

/// What a backup pass did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    pub copied: usize,
    pub bytes: u64,
    /// Files that couldn't be copied, with the reason.
    pub failed: Vec<(PathBuf, String)>,
}

/// A file at the top of a backup folder saying what it is, so a library
/// scan that comes across it (a backup kept inside the library) leaves it
/// out instead of showing every photo twice.
pub const MARKER: &str = ".fujicloud-backup";

/// Marks `dest` as a backup folder (see [`MARKER`]).
pub fn mark(dest: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dest)?;
    let marker = dest.join(MARKER);
    if !marker.exists() {
        fs::write(
            marker,
            "Fujicloud backup: copies of the library's photos. Fujicloud never shows this folder as part of a library.\n",
        )?;
    }
    Ok(())
}

/// The folder inside the backup that mirrors `source`: its name, or for a
/// share's root (`\\SHIELD\Samsung_T7`) the whole path made into a name.
pub fn folder_for(source: &Path) -> String {
    match source.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => source
            .to_string_lossy()
            .chars()
            .map(|c| {
                if matches!(c, '\\' | '/' | ':') {
                    '_'
                } else {
                    c
                }
            })
            .collect::<String>()
            .trim_matches('_')
            .to_owned(),
    }
}

fn wanted(path: &Path) -> bool {
    Kind::from_path(path).is_some()
        || path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("xmp"))
}

fn modified(md: &fs::Metadata) -> Option<std::time::SystemTime> {
    md.modified().ok()
}

/// Files under `source` that are missing from, or newer than, their copy
/// under `dest`. Photos and their sidecars; hidden folders are skipped.
pub fn plan(source: &Path, dest: &Path) -> std::io::Result<Vec<Job>> {
    let mut jobs = Vec::new();
    let mut dirs = vec![PathBuf::new()];
    while let Some(rel) = dirs.pop() {
        for entry in fs::read_dir(source.join(&rel))? {
            let entry = entry?;
            let name = entry.file_name();
            let rel = rel.join(&name);
            let kind = entry.file_type()?;
            if kind.is_dir() {
                // Never a backup into itself.
                if !scan::skip_dir(&name.to_string_lossy())
                    && !source.join(&rel).join(MARKER).exists()
                {
                    dirs.push(rel);
                }
                continue;
            }
            if !kind.is_file() || !wanted(&rel) {
                continue;
            }
            let md = entry.metadata()?;
            let target = dest.join(&rel);
            let current = match fs::metadata(&target) {
                Ok(have) => {
                    have.len() == md.len()
                        && match (modified(&have), modified(&md)) {
                            (Some(have), Some(src)) => have >= src,
                            _ => true,
                        }
                }
                Err(_) => false,
            };
            if !current {
                jobs.push(Job {
                    src: source.join(&rel),
                    dest: target,
                    size: md.len(),
                });
            }
        }
    }
    jobs.sort_by(|a, b| a.src.cmp(&b.src));
    Ok(jobs)
}

/// Copies every job, checking each copy. `progress` gets (done, total).
/// `keep_going` is asked between files so a pass can be stopped.
pub fn run(jobs: &[Job], progress: &dyn Fn(usize, usize), keep_going: &dyn Fn() -> bool) -> Report {
    let mut report = Report::default();
    for (i, job) in jobs.iter().enumerate() {
        if !keep_going() {
            break;
        }
        match crate::guard(|| ingest::copy_verified(&job.src, &job.dest)) {
            Ok(()) => {
                report.copied += 1;
                report.bytes += job.size;
            }
            // Deleted or moved since the pass began: nothing to back up.
            Err(Error::Io(e)) if !job.src.exists() => {
                log::info!(
                    "backup: {} went before it was copied ({e})",
                    job.src.display()
                );
            }
            Err(e) => report.failed.push((job.src.clone(), e.to_string())),
        }
        progress(i + 1, jobs.len());
    }
    report
}

/// Which of a photo's two copies is the damaged one.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Library,
    Backup,
    /// Both look plausible: only looking at them can tell.
    #[default]
    Unknown,
}

/// Works out which of two differing copies is damaged. A failing drive or
/// a copy cut short leaves stretches of nothing (all zeros, or all ones)
/// where the picture was; failing that, a copy that no longer opens as a
/// picture is the bad one.
pub fn judge(src: &Path, dest: &Path) -> Side {
    use std::io::Read;
    const BLOCK: usize = 4096;
    let blank = |b: &[u8]| b.iter().all(|&x| x == 0) || b.iter().all(|&x| x == 0xFF);
    let (mut src_blank, mut dest_blank) = (0usize, 0usize);
    if let (Ok(mut a), Ok(mut b)) = (fs::File::open(src), fs::File::open(dest)) {
        let (mut x, mut y) = (vec![0; BLOCK], vec![0; BLOCK]);
        loop {
            let fill = |f: &mut fs::File, buf: &mut [u8]| {
                let mut n = 0;
                while n < buf.len() {
                    match f.read(&mut buf[n..]) {
                        Ok(0) | Err(_) => break,
                        Ok(k) => n += k,
                    }
                }
                n
            };
            let (n, m) = (fill(&mut a, &mut x), fill(&mut b, &mut y));
            let n = n.min(m);
            if n == 0 {
                break;
            }
            if x[..n] != y[..n] {
                src_blank += blank(&x[..n]) as usize;
                dest_blank += blank(&y[..n]) as usize;
            }
        }
    }
    match (src_blank > 0, dest_blank > 0) {
        (true, false) => return Side::Library,
        (false, true) => return Side::Backup,
        _ => {}
    }
    let Some(kind) = Kind::from_path(src).filter(|k| *k != Kind::Video) else {
        return Side::Unknown;
    };
    match (
        crate::decode::image(src, kind).is_ok(),
        crate::decode::image(dest, kind).is_ok(),
    ) {
        (true, false) => Side::Backup,
        (false, true) => Side::Library,
        _ => Side::Unknown,
    }
}

/// What checking the backup against the library found.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Check {
    /// Photos read in both places and found the same.
    pub same: usize,
    /// Photos whose two copies differ though their sizes match: one of
    /// them is damaged (a failing drive, a copy cut short).
    pub different: Vec<PathBuf>,
    /// For each of `different`, which copy looks like the damaged one.
    pub damaged: Vec<Side>,
    /// Photos that couldn't be read, in the library or in the backup.
    pub unreadable: Vec<(PathBuf, String)>,
    /// Photos not in the backup yet, or changed since (the next backup
    /// copies them).
    pub waiting: usize,
    /// Backup copies found damaged and copied again from the library (the
    /// damaged one kept beside it as `<name>.damaged`).
    pub repaired: Vec<PathBuf>,
}

/// Replaces a damaged backup copy with a fresh one from the library,
/// keeping the damaged file beside it in case it's wanted.
pub fn repair(job: &Job) -> Result<(), Error> {
    let mut kept = job.dest.clone().into_os_string();
    kept.push(".damaged");
    fs::rename(&job.dest, &kept)?;
    ingest::copy_verified(&job.src, &job.dest)
}

/// The photos under `source` (not sidecars, which change all the time), in
/// a fixed order, with where each one's copy is under `dest`.
pub fn photos(source: &Path, dest: &Path) -> Vec<Job> {
    let mut jobs: Vec<Job> = scan::walk(source)
        .into_iter()
        .filter_map(|f| {
            let rel = f.path.strip_prefix(source).ok()?.to_path_buf();
            Some(Job {
                dest: dest.join(rel),
                src: f.path,
                size: f.size,
            })
        })
        .collect();
    jobs.sort_by(|a, b| a.src.cmp(&b.src));
    jobs
}

/// Reads both copies of each photo in full and compares them, adding to
/// `check`. `progress` gets how many are done; `keep_going` is asked
/// between photos. Returns how many of `jobs` were got through.
pub fn verify(
    jobs: &[Job],
    check: &mut Check,
    progress: &dyn Fn(usize),
    keep_going: &dyn Fn() -> bool,
) -> usize {
    for (i, job) in jobs.iter().enumerate() {
        if !keep_going() {
            return i;
        }
        match fs::metadata(&job.dest) {
            Ok(md) if md.len() == job.size => {
                match (ingest::checksum(&job.src), ingest::checksum(&job.dest)) {
                    (Ok(a), Ok(b)) if a == b => check.same += 1,
                    (Ok(_), Ok(_)) => match judge(&job.src, &job.dest) {
                        // The library's is the good one: copy it again.
                        Side::Backup if repair(job).is_ok() => check.repaired.push(job.src.clone()),
                        side => {
                            check.damaged.push(side);
                            check.different.push(job.src.clone());
                        }
                    },
                    (Err(e), _) => check.unreadable.push((job.src.clone(), e.to_string())),
                    (_, Err(e)) => check.unreadable.push((job.dest.clone(), e.to_string())),
                }
            }
            _ => check.waiting += 1,
        }
        progress(i + 1);
    }
    jobs.len()
}

/// Brings `dest/<folder_for(source)>` up to date with `source`.
pub fn mirror(
    source: &Path,
    dest: &Path,
    progress: &dyn Fn(usize, usize),
    keep_going: &dyn Fn() -> bool,
) -> Result<Report, Error> {
    let target = dest.join(folder_for(source));
    let jobs = plan(source, &target)?;
    Ok(run(&jobs, progress, keep_going))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn copies_new_and_changed_photos_and_never_deletes() {
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path().join("Photos");
        let drive = dir.path().join("Backup");
        write(&lib.join("2026/2026-10-21/DSCF0001.JPG"), b"jpeg");
        write(&lib.join("2026/2026-10-21/DSCF0001.RAF"), b"raw!");
        write(&lib.join("2026/2026-10-21/DSCF0001.xmp"), b"<x/>");
        write(&lib.join("2026/2026-10-21/notes.txt"), b"not a photo");
        write(&lib.join(".fujicloud-trash/DSCF0000.JPG"), b"deleted");
        let none = |_: usize, _: usize| {};
        let go = || true;

        let first = mirror(&lib, &drive, &none, &go).unwrap();
        assert_eq!((first.copied, first.bytes), (3, 12));
        let day = drive.join("Photos/2026/2026-10-21");
        assert_eq!(fs::read(day.join("DSCF0001.RAF")).unwrap(), b"raw!");
        assert!(!day.join("notes.txt").exists());
        assert!(!drive.join("Photos/.fujicloud-trash").exists());

        // Nothing changed: nothing to do.
        assert_eq!(mirror(&lib, &drive, &none, &go).unwrap().copied, 0);

        // A rating changed the sidecar; a photo was deleted from the library.
        write(
            &lib.join("2026/2026-10-21/DSCF0001.xmp"),
            b"<x rating='5'/>",
        );
        fs::remove_file(lib.join("2026/2026-10-21/DSCF0001.RAF")).unwrap();
        let again = mirror(&lib, &drive, &none, &go).unwrap();
        assert_eq!(again.copied, 1);
        assert_eq!(
            fs::read(day.join("DSCF0001.xmp")).unwrap(),
            b"<x rating='5'/>"
        );
        assert!(day.join("DSCF0001.RAF").exists(), "the backup keeps it");
    }

    #[test]
    fn a_pass_can_be_stopped_between_files() {
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path().join("Photos");
        for i in 0..5 {
            write(&lib.join(format!("IMG_000{i}.HEIC")), b"heic");
        }
        let jobs = plan(&lib, &dir.path().join("Backup/Photos")).unwrap();
        let done = std::cell::Cell::new(0);
        let report = run(&jobs, &|n, _| done.set(n), &|| done.get() < 2);
        assert_eq!(report.copied, 2);
    }

    #[test]
    fn share_roots_get_a_readable_folder_name() {
        assert_eq!(folder_for(Path::new("/mnt/shield/Photos")), "Photos");
        assert_eq!(folder_for(Path::new("/")), "");
        #[cfg(windows)]
        assert_eq!(
            folder_for(Path::new(r"\\SHIELD\Samsung_T7")),
            "SHIELD_Samsung_T7"
        );
    }

    /// Checking reads both copies: a copy that changed without its size
    /// changing (a failing drive) is found; one not backed up yet isn't an
    /// error.
    #[test]
    fn checking_finds_a_damaged_copy() {
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path().join("Photos");
        let drive = dir.path().join("Backup");
        for n in 1..=4 {
            write(
                &lib.join(format!("2026/DSCF000{n}.JPG")),
                format!("photo {n}").as_bytes(),
            );
        }
        write(&lib.join("2026/DSCF0001.xmp"), b"<x/>");
        mirror(&lib, &drive, &|_, _| {}, &|| true).unwrap();
        let copy = drive.join("Photos");
        // One copy rots, one is lost, one photo is new since.
        fs::write(copy.join("2026/DSCF0002.JPG"), b"photo X").unwrap();
        fs::remove_file(copy.join("2026/DSCF0003.JPG")).unwrap();
        write(&lib.join("2026/DSCF0005.JPG"), b"photo 5");

        let jobs = photos(&lib, &copy);
        assert_eq!(jobs.len(), 5, "sidecars aren't checked");
        let mut check = Check::default();
        assert_eq!(verify(&jobs, &mut check, &|_| {}, &|| true), 5);
        assert_eq!((check.same, check.waiting), (2, 2));
        assert_eq!(check.different, vec![lib.join("2026/DSCF0002.JPG")]);
        assert_eq!(check.damaged, vec![Side::Unknown], "both look plausible");
        assert!(check.unreadable.is_empty());

        // A stretch of a copy gone blank says which one is damaged.
        let good: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8 + 1).collect();
        let mut bad = good.clone();
        bad[8192..12288].fill(0);
        let (a, b) = (dir.path().join("a.RAF"), dir.path().join("b.RAF"));
        fs::write(&a, &good).unwrap();
        fs::write(&b, &bad).unwrap();
        assert_eq!(judge(&a, &b), Side::Backup);
        assert_eq!(judge(&b, &a), Side::Library);
        // A picture that no longer opens is the bad one.
        let picture = dir.path().join("p.png");
        let mut png = Vec::new();
        {
            let mut e = png::Encoder::new(&mut png, 8, 8);
            e.set_color(png::ColorType::Rgb);
            e.write_header()
                .unwrap()
                .write_image_data(&[90; 8 * 8 * 3])
                .unwrap();
        }
        fs::write(&picture, &png).unwrap();
        let broken = dir.path().join("q.png");
        let mut cut = png.clone();
        cut[20..40].fill(7);
        fs::write(&broken, &cut).unwrap();
        assert_eq!(judge(&picture, &broken), Side::Backup);
        assert_eq!(judge(&broken, &picture), Side::Library);
        // Stopped part-way, it says how far it got.
        let n = std::cell::Cell::new(0);
        let got = verify(&jobs, &mut Check::default(), &|d| n.set(d), &|| n.get() < 2);
        assert_eq!(got, 2);
    }

    /// A backup copy the drive has damaged (a stretch gone to zeros) is
    /// found by the check and copied again from the library; the damaged
    /// file is kept beside it. One where the library's copy is the damaged
    /// one is never touched: that's for a person to look at.
    #[test]
    fn a_damaged_backup_copy_is_put_right() {
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path().join("Photos");
        let drive = dir.path().join("Backup");
        let good: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8 + 1).collect();
        write(&lib.join("2026/DSCF0001.RAF"), &good);
        write(&lib.join("2026/DSCF0002.RAF"), &good);
        mirror(&lib, &drive, &|_, _| {}, &|| true).unwrap();
        let copy = drive.join("Photos/2026");
        let mut rotten = good.clone();
        rotten[8192..12288].fill(0);
        fs::write(copy.join("DSCF0001.RAF"), &rotten).unwrap();
        // The other one: the library's copy rots instead.
        fs::write(lib.join("2026/DSCF0002.RAF"), &rotten).unwrap();

        let mut check = Check::default();
        verify(
            &photos(&lib, &drive.join("Photos")),
            &mut check,
            &|_| {},
            &|| true,
        );
        assert_eq!(check.repaired, vec![lib.join("2026/DSCF0001.RAF")]);
        assert_eq!(fs::read(copy.join("DSCF0001.RAF")).unwrap(), good);
        assert_eq!(fs::read(copy.join("DSCF0001.RAF.damaged")).unwrap(), rotten);
        assert_eq!(check.different, vec![lib.join("2026/DSCF0002.RAF")]);
        assert_eq!(check.damaged, vec![Side::Library]);
        assert_eq!(
            fs::read(copy.join("DSCF0002.RAF")).unwrap(),
            good,
            "the good backup copy is left alone"
        );
        // Checked again: all the same now, bar the one for a person.
        let mut again = Check::default();
        verify(
            &photos(&lib, &drive.join("Photos")),
            &mut again,
            &|_| {},
            &|| true,
        );
        assert_eq!(
            (again.same, again.repaired.len(), again.different.len()),
            (1, 0, 1)
        );
    }

    /// A backup kept inside the library folder (a mistake that's easy to
    /// make) is never shown as more photos, nor backed up into itself.
    #[test]
    fn a_backup_inside_the_library_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path().join("Photos");
        write(&lib.join("2026/DSCF0001.JPG"), b"jpeg");
        let inside = lib.join("Fujicloud Backup");
        mark(&inside).unwrap();
        write(&inside.join("Photos/2026/DSCF0001.JPG"), b"jpeg");
        let names: Vec<_> = scan::walk(&lib).into_iter().map(|f| f.path).collect();
        assert_eq!(names, vec![lib.join("2026/DSCF0001.JPG")]);
        let jobs = plan(&lib, &dir.path().join("Elsewhere")).unwrap();
        assert_eq!(jobs.len(), 1, "{jobs:?}");
    }

    /// Everyday changes reach the backup: a rating saved in a sidecar (same
    /// size, newer), a photo moved to another folder (copied there; the old
    /// copy stays, as a backup never deletes), a new photo.
    #[test]
    fn everyday_changes_reach_the_backup() {
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path().join("Photos");
        let drive = dir.path().join("Backup");
        write(&lib.join("2026/a/DSCF0001.JPG"), b"jpeg");
        write(&lib.join("2026/a/DSCF0001.xmp"), b"<x rating='1'/>");
        mirror(&lib, &drive, &|_, _| {}, &|| true).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        write(&lib.join("2026/a/DSCF0001.xmp"), b"<x rating='5'/>");
        fs::create_dir_all(lib.join("2026/b")).unwrap();
        fs::rename(
            lib.join("2026/a/DSCF0001.JPG"),
            lib.join("2026/b/DSCF0001.JPG"),
        )
        .unwrap();
        write(&lib.join("2026/b/DSCF0002.JPG"), b"new!");
        let report = mirror(&lib, &drive, &|_, _| {}, &|| true).unwrap();
        assert_eq!(report.copied, 3, "{report:?}");
        let copy = drive.join("Photos/2026");
        assert_eq!(
            fs::read(copy.join("a/DSCF0001.xmp")).unwrap(),
            b"<x rating='5'/>"
        );
        assert!(copy.join("b/DSCF0001.JPG").is_file());
        assert!(
            copy.join("a/DSCF0001.JPG").is_file(),
            "never deleted from the backup"
        );
        assert_eq!(
            mirror(&lib, &drive, &|_, _| {}, &|| true).unwrap().copied,
            0
        );
    }
}
