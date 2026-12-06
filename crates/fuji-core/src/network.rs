//! Sharing photos through a network drive. Each computer keeps its photos
//! on its own disk and uploads them into a folder of its own on the drive
//! (`\\NAS\Photos\<computer>`), keeping the library's folders under it, so
//! other computers can pick folders from there to bring down.

use std::path::{Path, PathBuf};

use crate::backup;

/// The folder on the network drive `network` that `name` (a computer)
/// uploads into. Characters a folder name can't have are left out.
pub fn computer_folder(network: &Path, name: &str) -> PathBuf {
    let name: String = name
        .chars()
        .filter(|c| {
            !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') && !c.is_control()
        })
        .collect();
    let name = name.trim().trim_end_matches('.').trim();
    network.join(if name.is_empty() {
        "This computer"
    } else {
        name
    })
}

/// Where the copy of `source`'s whole folder goes under `mine` (this
/// computer's folder on the network drive).
pub fn folder_of(mine: &Path, source: &Path) -> PathBuf {
    mine.join(backup::folder_for(source))
}

/// Where `file` (somewhere under the library folder `source`) is copied to
/// under `mine`.
pub fn copy_of(mine: &Path, source: &Path, file: &Path) -> Option<PathBuf> {
    Some(folder_of(mine, source).join(file.strip_prefix(source).ok()?))
}

/// Marks `mine` as uploaded photos, so a computer whose library is the
/// whole network drive (as earlier versions set it up) doesn't show them
/// a second time.
pub fn mark(mine: &Path, name: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(mine)?;
    let marker = mine.join(backup::MARKER);
    if !marker.exists() {
        std::fs::write(
            marker,
            format!(
                "Fujicloud: photos uploaded from {name}. Fujicloud doesn't show this folder as part of a library.\n"
            ),
        )?;
    }
    Ok(())
}

/// New and changed photos and sidecars under `source` that aren't on the
/// network drive yet.
pub fn plan(source: &Path, mine: &Path) -> std::io::Result<Vec<backup::Job>> {
    backup::plan(source, &folder_of(mine, source))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn each_computer_has_a_folder_of_its_own() {
        let nas = Path::new("/nas/Photos");
        assert_eq!(computer_folder(nas, "MSI"), nas.join("MSI"));
        assert_eq!(computer_folder(nas, "Shared PC"), nas.join("Shared PC"));
        assert_eq!(computer_folder(nas, " a/b:c. "), nas.join("abc"));
        assert_eq!(computer_folder(nas, "::"), nas.join("This computer"));
    }

    /// The library's folders are kept under the computer's folder; ratings
    /// travel in the sidecars; a deleted photo's copy is found to delete.
    #[test]
    fn uploads_keep_the_library_folders() {
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path().join("Wedding");
        let mine = computer_folder(&dir.path().join("NAS"), "Shared PC");
        write(&lib.join("Ceremony/DSCF0001.JPG"), b"jpeg");
        write(&lib.join("Ceremony/DSCF0001.xmp"), b"<x/>");
        mark(&mine, "Shared PC").unwrap();
        let jobs = plan(&lib, &mine).unwrap();
        assert_eq!(jobs.len(), 2);
        backup::run(&jobs, &|_, _| {}, &|| true);
        let copy = dir
            .path()
            .join("NAS/Shared PC/Wedding/Ceremony/DSCF0001.JPG");
        assert_eq!(std::fs::read(&copy).unwrap(), b"jpeg");
        assert_eq!(
            copy_of(&mine, &lib, &lib.join("Ceremony/DSCF0001.JPG")),
            Some(copy)
        );
        assert_eq!(copy_of(&mine, &lib, Path::new("/elsewhere/x.jpg")), None);
        assert!(plan(&lib, &mine).unwrap().is_empty());
        // A computer whose library is the whole drive leaves the uploads out.
        assert!(mine.join(backup::MARKER).exists());
    }
}
