//! Copies new shots from an inbox into the library: into the inbox's own
//! folder there, keeping the folders inside it
//! (`<library>/<inbox>/<its folders>/<file>`), or sorted by date
//! (`<library>/<YYYY>/<YYYY-MM-DD>/<file>`).

use std::fs;
use std::path::{Path, PathBuf};

use crate::{Error, Kind, meta};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Not in the library yet; copy it here.
    New(PathBuf),
    /// An identical file (same name and size) is already in the library.
    Exists(PathBuf),
}

/// Decides where `src` belongs in the library (sorted by date) without
/// copying anything.
pub fn target(src: &Path, library: &Path) -> Result<Target, Error> {
    target_avoiding(src, library, None, &|_| false)
}

/// The folder a photo from `inbox` keeps in the library: the inbox's own
/// name, then the folders it's in inside the inbox.
pub fn kept_folder(src: &Path, inbox: &Path) -> Option<PathBuf> {
    let inside = src.parent()?.strip_prefix(inbox).ok()?;
    let name = inbox.file_name().map_or_else(
        || crate::backup::folder_for(inbox).into(),
        |n| n.to_os_string(),
    );
    Some(Path::new(&name).join(inside))
}

/// Like [`target`], into `folder` under the library if given (see
/// [`kept_folder`]) rather than by date, also passing over names `in_use`
/// says another copy under way is about to use, so two copies at once never
/// share one.
pub fn target_avoiding(
    src: &Path,
    library: &Path,
    folder: Option<&Path>,
    in_use: &dyn Fn(&Path) -> bool,
) -> Result<Target, Error> {
    let kind = Kind::from_path(src)
        .ok_or_else(|| Error::Decode(format!("not a photo: {}", src.display())))?;
    let md = fs::metadata(src)?;
    let dir = match folder {
        Some(folder) => library.join(folder),
        None => by_date(src, kind, &md, library),
    };

    let name = src.file_name().expect("imported paths are files");
    let stem = Path::new(name)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    let ext = Path::new(name)
        .extension()
        .unwrap_or_default()
        .to_string_lossy();
    let mut dest = dir.join(name);
    let mut n = 1;
    while in_use(&dest) {
        dest = dir.join(format!("{stem}_{n}.{ext}"));
        n += 1;
    }
    while let Ok(existing) = fs::metadata(&dest) {
        // The same photo only if it's the same bytes: uncompressed RAFs
        // from one camera are all exactly the same size, so a second card
        // whose counter started again would otherwise never be copied.
        if existing.len() == md.len() && same_content(src, &dest)? {
            return Ok(Target::Exists(dest));
        }
        // Same name, different file (the camera's counter wrapped around).
        dest = dir.join(format!("{stem}_{n}.{ext}"));
        n += 1;
        while in_use(&dest) {
            dest = dir.join(format!("{stem}_{n}.{ext}"));
            n += 1;
        }
    }
    Ok(Target::New(dest))
}

/// `<library>/<YYYY>/<YYYY-MM-DD>` for the day `src` was taken.
fn by_date(src: &Path, kind: Kind, md: &fs::Metadata, library: &Path) -> PathBuf {
    let taken = meta::read(src, kind)
        .ok()
        .and_then(|m| m.taken_at)
        .unwrap_or_else(|| {
            md.modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0)
        });

    let date = chrono::DateTime::from_timestamp(taken, 0)
        .unwrap_or_default()
        .naive_utc()
        .date();
    library
        .join(date.format("%Y").to_string())
        .join(date.format("%Y-%m-%d").to_string())
}

/// Copies via a temporary name so the library never sees half a file.
/// On Windows `fs::copy` is `CopyFileExW`, which keeps the modified time and
/// uses large pipelined I/O on SMB shares.
pub fn copy(src: &Path, dest: &Path) -> Result<(), Error> {
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir)?;
    }
    let part = part_path(dest);
    fs::copy(src, &part)?;
    fs::rename(&part, dest)?;
    Ok(())
}

/// Where a copy is written before it's complete. Keeps the whole name, so a
/// RAW and a JPEG of the same shot copied at once don't share one.
fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".fujicloud-part");
    dest.with_file_name(name)
}

/// A checksum of a file's contents (xxh3, read in 1 MB chunks).
pub fn checksum(path: &Path) -> std::io::Result<u128> {
    use std::io::Read;
    let mut file = fs::File::open(path)?;
    let mut hasher = xxhash_rust::xxh3::Xxh3::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hasher.digest128());
        }
        hasher.update(&buf[..n]);
    }
}

/// Whether two files hold exactly the same bytes.
pub fn same_content(a: &Path, b: &Path) -> std::io::Result<bool> {
    if fs::metadata(a)?.len() != fs::metadata(b)?.len() {
        return Ok(false);
    }
    Ok(checksum(a)? == checksum(b)?)
}

/// Whether every copy is read back in full and compared with the original
/// (see [`copy_verified`]). Off, a copy is checked by its size and its first
/// and last stretches, which is all a copy over a network can get wrong in
/// practice (cut short, or not written), at a fraction of the reading: on
/// Wi-Fi, reading every copy back halves how fast photos go. Nothing is
/// deleted on the strength of it: an inbox file is compared byte for byte
/// before it's moved to the Recycle Bin, and the backup is read back in
/// full by its monthly check.
static THOROUGH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_thorough(on: bool) {
    THOROUGH.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// How much of each end of a file the quick check compares.
const ENDS: u64 = 256 << 10;

/// The first and last [`ENDS`] bytes of a file, and its size.
fn ends(path: &Path) -> std::io::Result<(u64, Vec<u8>)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut out = Vec::new();
    (&mut file).take(ENDS.min(len)).read_to_end(&mut out)?;
    if len > ENDS {
        file.seek(SeekFrom::Start(len.saturating_sub(ENDS).max(ENDS)))?;
        file.read_to_end(&mut out)?;
    }
    Ok((len, out))
}

/// Copies like [`copy`], then checks the copy against the original before
/// giving it its real name: in full when thorough checking is on (see
/// [`set_thorough`]), else by size and its two ends. A bad copy (a flaky
/// network write) is thrown away and tried once more.
pub fn copy_verified(src: &Path, dest: &Path) -> Result<(), Error> {
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir)?;
    }
    let part = part_path(dest);
    let thorough = THOROUGH.load(std::sync::atomic::Ordering::Relaxed);
    let want = if thorough {
        (0, Vec::new(), checksum(src)?)
    } else {
        let (len, bytes) = ends(src)?;
        (len, bytes, 0)
    };
    for attempt in 1..=2 {
        fs::copy(src, &part)?;
        let good = if thorough {
            checksum(&part)? == want.2
        } else {
            ends(&part)? == (want.0, want.1.clone())
        };
        if good {
            fs::rename(&part, dest)?;
            return Ok(());
        }
        let _ = fs::remove_file(&part);
        log::warn!("copy of {} didn't match (attempt {attempt})", src.display());
    }
    Err(Error::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!("the copy of {} didn't match the original", src.display()),
    )))
}

pub fn import(src: &Path, library: &Path) -> Result<Target, Error> {
    let target = target(src, library)?;
    if let Target::New(dest) = &target {
        copy_verified(src, dest)?;
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_copies_match_and_differences_are_caught() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.JPG");
        fs::write(&src, b"some photo bytes").unwrap();
        let dest = dir.path().join("lib/2026/a.JPG");
        copy_verified(&src, &dest).unwrap();
        assert!(same_content(&src, &dest).unwrap());
        // A bigger file, both ways of checking.
        let big: Vec<u8> = (0..(ENDS as usize * 3)).map(|i| (i % 253) as u8).collect();
        let src_big = dir.path().join("b.RAF");
        fs::write(&src_big, &big).unwrap();
        for thorough in [false, true] {
            set_thorough(thorough);
            let dest = dir.path().join(format!("lib/{thorough}.RAF"));
            copy_verified(&src_big, &dest).unwrap();
            assert_eq!(fs::read(&dest).unwrap(), big);
        }
        set_thorough(false);
        let (len, bytes) = ends(&src_big).unwrap();
        assert_eq!((len, bytes.len()), (big.len() as u64, 2 * ENDS as usize));
        assert_eq!(&bytes[..ENDS as usize], &big[..ENDS as usize]);
        assert_eq!(&bytes[ENDS as usize..], &big[big.len() - ENDS as usize..]);
        assert!(!part_path(&dest).exists());
        assert_ne!(
            part_path(&dest.with_file_name("DSCF0001.JPG")),
            part_path(&dest.with_file_name("DSCF0001.RAF")),
            "a pair copied at once"
        );

        let other = dir.path().join("b.JPG");
        fs::write(&other, b"some photo bytez").unwrap();
        assert!(
            !same_content(&src, &other).unwrap(),
            "same size, different bytes"
        );
    }

    #[test]
    fn files_by_date_and_dedupes() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = dir.path().join("inbox");
        let lib = dir.path().join("lib");
        fs::create_dir_all(&inbox).unwrap();
        let src = inbox.join("DSCF0042.JPG");
        fs::write(&src, crate::test_jpeg(32, 32, Some("2026:10:21 09:15:00"))).unwrap();

        let dest = lib.join("2026/2026-10-21/DSCF0042.JPG");
        assert_eq!(import(&src, &lib).unwrap(), Target::New(dest.clone()));
        assert!(dest.is_file());
        assert_eq!(import(&src, &lib).unwrap(), Target::Exists(dest));

        fs::write(&src, crate::test_jpeg(48, 32, Some("2026:10:21 09:16:00"))).unwrap();
        let Target::New(dest) = import(&src, &lib).unwrap() else {
            panic!("expected a copy")
        };
        assert_eq!(dest.file_name().unwrap(), "DSCF0042_1.JPG");
        assert!(!part_path(&dest).exists());
    }

    /// Kept in the inbox's own folder, with the folders inside it; a photo
    /// already there isn't copied again.
    #[test]
    fn keeps_the_inbox_folders() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = dir.path().join("photos-1_of_2");
        let lib = dir.path().join("lib");
        let src = inbox.join("Bridal Party/0G2A4830.jpg");
        fs::create_dir_all(src.parent().unwrap()).unwrap();
        fs::write(&src, crate::test_jpeg(32, 32, Some("2024:10:12 15:00:00"))).unwrap();
        let folder = kept_folder(&src, &inbox).unwrap();
        assert_eq!(folder, Path::new("photos-1_of_2/Bridal Party"));
        let dest = lib.join("photos-1_of_2/Bridal Party/0G2A4830.jpg");
        let at = |f| target_avoiding(&src, &lib, Some(f), &|_| false).unwrap();
        assert_eq!(at(&folder), Target::New(dest.clone()));
        copy_verified(&src, &dest).unwrap();
        assert_eq!(at(&folder), Target::Exists(dest));
        let top = inbox.join("0G2A4831.jpg");
        assert_eq!(
            kept_folder(&top, &inbox).unwrap(),
            Path::new("photos-1_of_2")
        );
    }

    /// A second card whose counter started again: the same name and the
    /// same size (uncompressed RAFs all are), different photo. It's copied
    /// alongside, never taken for the one already there.
    #[test]
    fn same_name_and_size_but_another_photo_is_still_copied() {
        let dir = tempfile::tempdir().unwrap();
        let (inbox, lib) = (dir.path().join("inbox"), dir.path().join("lib"));
        fs::create_dir_all(&inbox).unwrap();
        let src = inbox.join("DSCF0001.RAF");
        let first = vec![7u8; 4096];
        fs::write(&src, &first).unwrap();
        let Target::New(a) = import(&src, &lib).unwrap() else {
            panic!("first copy")
        };
        let mut second = first.clone();
        second[100] = 8;
        fs::write(&src, &second).unwrap();
        let Target::New(b) = import(&src, &lib).unwrap() else {
            panic!("the second card's photo was taken for the first")
        };
        assert_ne!(a, b);
        assert_eq!(fs::read(&a).unwrap(), first);
        assert_eq!(fs::read(&b).unwrap(), second);
        // Bringing either in again copies nothing.
        assert_eq!(import(&src, &lib).unwrap(), Target::Exists(b));
        fs::write(&src, &first).unwrap();
        assert_eq!(import(&src, &lib).unwrap(), Target::Exists(a));
    }
}
