//! A place for a result when Lyot cannot use its own. The sandbox of Codex, for one, lets a command
//! write to the folder for temporary files and nowhere else.
use std::path::PathBuf;

/// Keep this text in a file that only this person can read, or do nothing.
#[cfg(unix)]
pub fn keep(text: &str) -> Option<PathBuf> {
    keep_in(&std::env::temp_dir(), text)
}

/// Without modes nobody could tell whether others can read it.
#[cfg(not(unix))]
pub fn keep(_: &str) -> Option<PathBuf> {
    None
}

#[cfg(unix)]
fn keep_in(temporary: &std::path::Path, text: &str) -> Option<PathBuf> {
    use std::{
        fs::{self, DirBuilder, OpenOptions},
        io::Write,
        os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    };
    let me = rustix::process::getuid().as_raw();
    let folder = temporary.join(format!("lyot-{me}"));
    if !folder.is_absolute() {
        return None;
    }
    // It can be there already, from the last time or from somebody who wants to read along.
    let _ = DirBuilder::new().mode(0o700).create(&folder);
    let found = fs::symlink_metadata(&folder).ok()?;
    if !found.is_dir() || found.uid() != me || found.mode() & 0o077 != 0 {
        return None;
    }
    sweep(&folder);
    let path = folder.join(format!("{}.txt", crate::store::run_id().ok()?));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .ok()?;
    if file.write_all(text.as_bytes()).is_err() {
        let _ = fs::remove_file(&path);
        return None;
    }
    Some(path)
}

/// Remove what is older than an hour, as long as Lyot keeps a result anywhere else.
#[cfg(unix)]
fn sweep(folder: &std::path::Path) {
    const HOUR: std::time::Duration = std::time::Duration::from_secs(3600);
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > HOUR));
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use std::{
        fs::{self, Permissions},
        os::unix::fs::{PermissionsExt, symlink},
        time::{Duration, SystemTime},
    };

    fn mode(path: &std::path::Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn nobody_else_can_read_it_and_it_does_not_stay() {
        let dir = tempfile::tempdir().unwrap();
        let first = keep_in(dir.path(), "one").unwrap();
        assert_eq!(fs::read_to_string(&first).unwrap(), "one");
        assert_eq!(mode(&first), 0o600);
        assert_eq!(mode(first.parent().unwrap()), 0o700);
        let second = keep_in(dir.path(), "two").unwrap();
        assert_ne!(first, second);
        assert!(first.exists());
        let old = SystemTime::now() - Duration::from_secs(3700);
        fs::File::options()
            .write(true)
            .open(&first)
            .unwrap()
            .set_modified(old)
            .unwrap();
        keep_in(dir.path(), "three").unwrap();
        assert!(!first.exists());
        assert!(second.exists());
    }

    #[test]
    fn a_folder_that_somebody_else_prepared_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let folder = keep_in(dir.path(), "x").unwrap();
        let folder = folder.parent().unwrap();
        fs::set_permissions(folder, Permissions::from_mode(0o755)).unwrap();
        assert_eq!(keep_in(dir.path(), "x"), None);
        fs::remove_dir_all(folder).unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        fs::set_permissions(elsewhere.path(), Permissions::from_mode(0o700)).unwrap();
        symlink(elsewhere.path(), folder).unwrap();
        assert_eq!(keep_in(dir.path(), "x"), None);
        assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);
        fs::remove_file(folder).unwrap();
        fs::write(folder, "").unwrap();
        assert_eq!(keep_in(dir.path(), "x"), None);
        assert_eq!(keep_in(std::path::Path::new("relative"), "x"), None);
        assert_eq!(keep_in(&dir.path().join("no/such"), "x"), None);
    }
}
