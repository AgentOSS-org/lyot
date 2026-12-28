//! What differs between operating systems outside the saved data.

use std::{
    borrow::Cow,
    fs::File,
    io,
    path::{Path, PathBuf},
};

/// macOS keeps these three folders behind links of its own. Name their real
/// place, so that every other link can still be refused.
pub fn real(path: &Path) -> Cow<'_, Path> {
    if cfg!(target_os = "macos")
        && ["/tmp", "/var", "/etc"].iter().any(|p| path.starts_with(p))
        && let Ok(rest) = path.strip_prefix("/")
    {
        return Cow::Owned(PathBuf::from("/private").join(rest));
    }
    Cow::Borrowed(path)
}

/// Open a regular file for reading. Refuse a link anywhere in the path.
pub fn open_plain(path: &Path) -> io::Result<File> {
    regular(platform::open_plain(&real(path))?)
}

fn regular(file: File) -> io::Result<File> {
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(io::ErrorKind::InvalidInput.into())
    }
}

/// Whether the file has one name and no other account can open it.
pub fn owner_only(file: &File) -> bool {
    platform::owner_only(file).unwrap_or(false)
}

pub use platform::shutdown;

#[cfg(unix)]
mod platform {
    use rustix::fs::{CWD, Mode, OFlags};
    use std::{fs::File, io, os::unix::fs::MetadataExt, path::Path};
    use tokio::signal::unix::{SignalKind, signal};

    const READ: OFlags = OFlags::RDONLY
        .union(OFlags::CLOEXEC)
        .union(OFlags::NOCTTY)
        .union(OFlags::NONBLOCK);

    // A folder on the way only has to be passed, not listed.
    #[cfg(target_os = "linux")]
    const FOLDER: OFlags = OFlags::PATH.union(OFlags::DIRECTORY).union(OFlags::CLOEXEC);
    #[cfg(not(target_os = "linux"))]
    const FOLDER: OFlags = READ.union(OFlags::DIRECTORY);

    // A kernel older than 5.6 has no openat2, and a sandbox may refuse a call
    // it does not know. Both still open files the slower way.
    #[cfg(target_os = "linux")]
    pub(super) fn open_plain(path: &Path) -> io::Result<File> {
        use rustix::{
            fs::{ResolveFlags, openat2},
            io::Errno,
        };
        match openat2(CWD, path, READ, Mode::empty(), ResolveFlags::NO_SYMLINKS) {
            Err(Errno::NOSYS | Errno::PERM) => walk(path),
            done => Ok(done?.into()),
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn open_plain(path: &Path) -> io::Result<File> {
        walk(path)
    }

    /// Open each folder in turn and refuse to follow links.
    pub(super) fn walk(path: &Path) -> io::Result<File> {
        use rustix::fs::openat;
        let mut parts = path.components().peekable();
        let mut dir = None;
        while let Some(part) = parts.next() {
            let last = parts.peek().is_none();
            let flags = if last { READ } else { FOLDER };
            let at = dir.as_ref().map_or(CWD, rustix::fd::AsFd::as_fd);
            let next = openat(
                at,
                part.as_os_str(),
                flags | OFlags::NOFOLLOW,
                Mode::empty(),
            )?;
            if last {
                return Ok(next.into());
            }
            dir = Some(next);
        }
        Err(io::ErrorKind::NotFound.into())
    }

    pub(super) fn owner_only(file: &File) -> io::Result<bool> {
        let m = file.metadata()?;
        Ok(m.uid() == rustix::process::geteuid().as_raw()
            && m.mode() & 0o077 == 0
            && m.nlink() == 1)
    }

    /// Wait for a request to stop this server.
    pub fn shutdown() -> io::Result<impl Future<Output = ()>> {
        let mut stop = signal(SignalKind::terminate())?;
        let mut key = signal(SignalKind::interrupt())?;
        Ok(async move {
            tokio::select! { _ = stop.recv() => {}, _ = key.recv() => {} }
        })
    }
}

#[cfg(windows)]
mod platform {
    use std::{
        fs::{File, OpenOptions, symlink_metadata},
        io,
        os::windows::fs::OpenOptionsExt,
        path::Path,
    };
    use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close, ctrl_shutdown};

    // Open a link itself instead of the file it names.
    const NO_LINKS: u32 = 0x0020_0000;

    pub(super) fn open_plain(path: &Path) -> io::Result<File> {
        // While the file is open, Windows refuses to move the folders above it.
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(NO_LINKS)
            .open(path)?;
        for part in path.ancestors().filter(|p| p.file_name().is_some()) {
            if symlink_metadata(part)?.is_symlink() {
                return Err(io::ErrorKind::InvalidInput.into());
            }
        }
        Ok(file)
    }

    pub(super) fn owner_only(file: &File) -> io::Result<bool> {
        Ok(lyot_windows::links(file)? == 1 && lyot_windows::private(file)?)
    }

    /// Wait for a request to stop this server.
    pub fn shutdown() -> io::Result<impl Future<Output = ()>> {
        let (mut key, mut stop) = (ctrl_c()?, ctrl_break()?);
        let (mut close, mut off) = (ctrl_close()?, ctrl_shutdown()?);
        Ok(async move {
            tokio::select! {
                _ = key.recv() => {}, _ = stop.recv() => {},
                _ = close.recv() => {}, _ = off.recv() => {},
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Open = fn(&Path) -> io::Result<File>;

    /// Every way of opening that this system has.
    fn ways() -> Vec<Open> {
        vec![
            open_plain,
            #[cfg(unix)]
            |path| regular(platform::walk(&real(path))?),
        ]
    }

    #[test]
    fn opens_files_but_no_links_or_folders() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        let file = folder.join("data.json");
        std::fs::write(&file, "{}").unwrap();
        #[cfg(unix)]
        {
            let link = folder.join("link");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            let around = folder.join("around");
            std::os::unix::fs::symlink(&folder, &around).unwrap();
        }
        for open_plain in ways() {
            assert!(open_plain(&file).is_ok());
            assert!(open_plain(&folder.join("none")).is_err());
            assert!(open_plain(&folder).is_err());
            #[cfg(unix)]
            {
                assert!(open_plain(&folder.join("link")).is_err());
                assert!(open_plain(&folder.join("around").join("data.json")).is_err());
                // Going up and down again follows no link.
                let up = folder.join("around").join("..").join("data.json");
                assert!(open_plain(&up).is_err());
                assert!(open_plain(&folder.join(".").join("data.json")).is_ok());
            }
        }
    }

    // A named pipe with no writer must not hold the program up, and a device
    // must not be read.
    #[cfg(unix)]
    #[test]
    fn refuses_what_is_not_a_file_without_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        let pipe = folder.join("pipe");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &pipe,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
            0,
        )
        .unwrap();
        for open_plain in ways() {
            let start = std::time::Instant::now();
            assert!(open_plain(&pipe).is_err());
            assert!(open_plain(Path::new("/dev/null")).is_err());
            assert!(start.elapsed() < std::time::Duration::from_secs(5));
        }
    }

    // The file is found below folders that may be passed but not listed.
    #[cfg(target_os = "linux")]
    #[test]
    fn opens_a_file_below_a_folder_that_cannot_be_listed() {
        use std::{fs::Permissions, os::unix::fs::PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let closed = dir.path().canonicalize().unwrap().join("closed");
        std::fs::create_dir(&closed).unwrap();
        std::fs::write(closed.join("data.json"), "{}").unwrap();
        std::fs::set_permissions(&closed, Permissions::from_mode(0o311)).unwrap();
        let opened: Vec<_> = ways()
            .iter()
            .map(|open| open(&closed.join("data.json")).is_ok())
            .collect();
        std::fs::set_permissions(&closed, Permissions::from_mode(0o700)).unwrap();
        assert_eq!(opened, [true, true]);
    }
}
