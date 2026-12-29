//! The data directory on Windows. Access lists replace permission bits.

use super::{BAD_HOME, NO_ACCESS, Result, pause};
use lyot_windows::{create_private_dir, links, private};
use std::{
    env,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, ErrorKind},
    os::windows::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
};

const LINKED: &str = "The path to the Lyot data folder includes a link or a file. Set LYOT_HOME to the real path of a folder.";
const NOT_PRIVATE: &str = "Other accounts can open the Lyot data folder. Set LYOT_HOME to a folder that does not exist yet, and Lyot creates a private one. Or add --stateless to run without saving.";
const BAD_FILE: &str = "Other accounts can open a file in the Lyot data folder, or a file there is a link. Set LYOT_HOME to a folder that does not exist yet, and Lyot creates a private one.";
const LOCK: &str = "setup.lock";

const READ_PERMISSIONS: u32 = 0x0002_0000 | 0x80;
const SHARE_READ: u32 = 1;
const SHARE_WRITE: u32 = 2;
const SHARE_DELETE: u32 = 4;
// Open a folder, and open a link itself instead of the file it names.
const FOLDER: u32 = 0x0200_0000;
const NO_LINKS: u32 = 0x0020_0000;

/// The place for saved data when nothing else is set. The installer keeps the
/// programs in a folder next to it.
pub(super) fn base() -> Result<PathBuf> {
    Ok(env::var_os("LOCALAPPDATA")
        .filter(|p| !p.is_empty())
        .ok_or(BAD_HOME)?
        .into())
}

/// An open private folder. While it is open, Windows refuses to move it or any
/// folder above it, so its path cannot lead anywhere else.
pub(super) struct Folder {
    path: PathBuf,
    lock: File,
    _open: File,
}

impl Folder {
    pub(super) fn open(path: &Path) -> Result<Self> {
        if !path.is_absolute()
            || path.file_name().is_none()
            || path.components().any(|c| matches!(c, Component::ParentDir))
        {
            return Err(BAD_HOME.into());
        }
        plain(path, true)?;
        let folder = OpenOptions::new()
            .read(true)
            .share_mode(SHARE_READ | SHARE_WRITE)
            .custom_flags(FOLDER | NO_LINKS)
            .open(path)
            .map_err(|_| NO_ACCESS)?;
        // Look again now that nothing above the open folder can move.
        plain(path, false)?;
        if !folder.metadata().is_ok_and(|m| m.is_dir()) {
            return Err(LINKED.into());
        }
        if !private(&folder).map_err(|_| NO_ACCESS)? {
            return Err(NOT_PRIVATE.into());
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .custom_flags(NO_LINKS)
            .open(path.join(LOCK))
            .map_err(|_| BAD_FILE)?;
        Ok(Self {
            path: path.to_owned(),
            lock,
            _open: folder,
        })
    }

    /// Fails if an existing folder cannot be used. A missing one stays missing.
    pub(super) fn probe(path: &Path) -> Result<()> {
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == ErrorKind::NotFound && path.is_absolute() => Ok(()),
            _ => Self::open(path).map(drop),
        }
    }

    /// Dropping the folder releases the lock.
    pub(super) fn try_lock(&self) -> io::Result<bool> {
        match self.lock.try_lock() {
            Ok(()) => Ok(true),
            Err(TryLockError::WouldBlock) => Ok(false),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    /// A new file inherits the access list of the folder.
    pub(super) fn create(&self, name: &str) -> Result<()> {
        match File::create_new(self.path.join(name)) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(_) => Err(BAD_FILE.into()),
        }
    }

    pub(super) fn check(&self, name: &str, sidecar: bool) -> Result<()> {
        let path = self.path.join(name);
        let mut tries = 0;
        loop {
            // This asks for no right to the contents, so it cannot get in the
            // way of a process that uses the file.
            let file = OpenOptions::new()
                .access_mode(READ_PERMISSIONS)
                .share_mode(SHARE_READ | SHARE_WRITE | SHARE_DELETE)
                .custom_flags(FOLDER | NO_LINKS)
                .open(&path);
            match file {
                Err(e) if e.kind() == ErrorKind::NotFound && sidecar => return Ok(()),
                // Windows denies access to a file that is being removed, or
                // reports that it has no name left.
                Err(e) if e.kind() == ErrorKind::PermissionDenied && sidecar => (),
                Err(_) => return Err(BAD_FILE.into()),
                Ok(file) => {
                    let names = links(&file).map_err(|_| BAD_FILE)?;
                    if names != 0 || !sidecar {
                        let good = names == 1
                            && file.metadata().is_ok_and(|m| m.is_file())
                            && private(&file).unwrap_or(false);
                        return if good { Ok(()) } else { Err(BAD_FILE.into()) };
                    }
                }
            }
            if !pause(&mut tries) {
                return Err(BAD_FILE.into());
            }
        }
    }
}

// Refuse links and files anywhere in the path, and create what is missing.
fn plain(path: &Path, create: bool) -> Result<()> {
    let mut parts: Vec<_> = path
        .ancestors()
        .filter(|p| p.file_name().is_some())
        .collect();
    parts.reverse();
    for part in parts {
        let found = match fs::symlink_metadata(part) {
            Err(e) if e.kind() == ErrorKind::NotFound && create => match create_private_dir(part) {
                Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(NO_ACCESS.into()),
                _ => fs::symlink_metadata(part),
            },
            found => found,
        }
        .map_err(|_| NO_ACCESS)?;
        // This also covers junctions. A folder kept in the cloud is neither.
        if found.is_symlink() || !found.is_dir() {
            return Err(LINKED.into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::store::Store;
    use std::{fs, path::Path, process::Command};

    fn run(program: &str, args: &[&str]) {
        let done = Command::new(program).args(args).output().unwrap();
        assert!(done.status.success(), "{done:?}");
    }
    fn share(path: &Path) {
        // Everyone, by identifier, so the test works in every language.
        run(
            "icacls",
            &[path.to_str().unwrap(), "/grant", "*S-1-1-0:(R)"],
        );
    }
    fn refused(home: &Path) -> String {
        Store::open_at(home, "demo").err().unwrap()
    }

    #[test]
    fn a_new_folder_is_private_even_inside_a_shared_one() {
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("shared");
        fs::create_dir(&shared).unwrap();
        run(
            "icacls",
            &[shared.to_str().unwrap(), "/grant", "*S-1-1-0:(OI)(CI)(M)"],
        );
        let home = shared.join("new").join("state");
        drop(Store::open_at(&home, "demo").unwrap());
        assert!(Store::open_at(&home, "demo").is_ok());
        // The same folder made in the usual way is shared, so it is refused.
        let usual = shared.join("usual");
        fs::create_dir(&usual).unwrap();
        assert!(refused(&usual).contains("Other accounts"));
        assert_eq!(fs::read_dir(&usual).unwrap().count(), 0);
    }

    #[test]
    fn shared_files_and_links_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("state");
        drop(Store::open_at(&home, "demo").unwrap());
        let link = dir.path().join("link");
        run(
            "cmd",
            &[
                "/c",
                "mklink",
                "/J",
                link.to_str().unwrap(),
                home.to_str().unwrap(),
            ],
        );
        assert!(refused(&link).contains("a link"));
        assert!(refused(&link.join("inside")).contains("a link"));
        assert!(!home.join("inside").exists());

        let db = home.join("demo.sqlite3");
        let twin = dir.path().join("twin");
        fs::hard_link(&db, &twin).unwrap();
        assert!(refused(&home).contains("a file in the Lyot data folder"));
        fs::remove_file(&twin).unwrap();
        assert!(Store::open_at(&home, "demo").is_ok());
        let sidecar = home.join("demo.sqlite3-journal");
        fs::write(&sidecar, "").unwrap();
        share(&sidecar);
        assert!(refused(&home).contains("a file in the Lyot data folder"));
        fs::remove_file(&sidecar).unwrap();
        share(&db);
        assert!(refused(&home).contains("a file in the Lyot data folder"));
    }
}
