//! The data directory on Linux and macOS.

use super::{BAD_HOME, NO_ACCESS, Result, accounts, pause};
use rustix::{
    fd::OwnedFd,
    fs::{self, Access, AtFlags, FileType, Mode, OFlags},
    io::Errno,
    process::geteuid,
};
use std::{
    env,
    ffi::OsStr,
    io,
    path::{Component, Path, PathBuf},
};

const HIDDEN: &str = "Lyot can't confirm who owns the path to its saved data, which is common inside a sandbox. Add --stateless to filter without saved data.";
const LINKED: &str = "The path to the Lyot data directory includes a symlink or a file. Set LYOT_HOME to a real directory path, such as \"$(realpath ~)/.local/share/lyot\".";
const NOT_PRIVATE: &str = "Other accounts can open the Lyot data directory. Run chmod 700 ~/.local/share/lyot, or chmod 700 \"$LYOT_HOME\" if you set it. Or add --stateless to run without saving.";
const READ_ONLY: &str = "The Lyot data directory is on a read-only file system. Set LYOT_HOME to a directory you can write to, or add --stateless to filter without saved data.";
const BAD_FILE: &str =
    "Use a private, owner-only workspace database (0600) and regular, unlinked SQLite sidecars.";
const DIRECTORY: OFlags = OFlags::DIRECTORY
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::RDONLY);

/// The place for saved data when nothing else is set.
pub(super) fn base() -> Result<PathBuf> {
    Ok(
        match env::var_os("XDG_DATA_HOME").filter(|p| !p.is_empty()) {
            Some(path) => path.into(),
            None => PathBuf::from(
                env::var_os("HOME")
                    .filter(|p| !p.is_empty())
                    .ok_or(BAD_HOME)?,
            )
            .join(".local/share"),
        },
    )
}

/// An open private directory. Its path cannot lead anywhere else.
pub(super) struct Folder(OwnedFd);

impl Folder {
    pub(super) fn open(path: &Path) -> Result<Self> {
        private_dir(path, true).map(Self)
    }

    /// Fails if the data could not be saved here, and changes nothing.
    pub(super) fn probe(path: &Path) -> Result<()> {
        let dir = private_dir(path, false)?;
        let write = Access::WRITE_OK | Access::EXEC_OK;
        fs::accessat(&dir, ".", write, AtFlags::empty()).map_err(|_| NO_ACCESS.into())
    }

    /// Dropping the folder releases the lock.
    pub(super) fn try_lock(&self) -> io::Result<bool> {
        match fs::flock(&self.0, fs::FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(true),
            Err(Errno::WOULDBLOCK) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    // Opening and closing an existing DB outside SQLite can accidentally
    // release another connection's POSIX locks. Only precreate with O_EXCL.
    pub(super) fn create(&self, name: &str) -> Result<()> {
        match fs::openat(
            &self.0,
            name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::RUSR | Mode::WUSR,
        ) {
            Ok(f) => {
                // A umask can take the owner's bits away. This file is new
                // and ours, so give it the mode every later check expects.
                fs::fchmod(&f, Mode::RUSR | Mode::WUSR).map_err(|_| BAD_FILE)?;
                drop(f);
                fs::fsync(&self.0).map_err(|_| BAD_FILE.into())
            }
            Err(Errno::EXIST) => Ok(()),
            Err(_) => Err(BAD_FILE.into()),
        }
    }

    pub(super) fn check(&self, name: &str, sidecar: bool) -> Result<()> {
        check_file(sidecar, || {
            fs::statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW)
        })
    }
}

// Linux reports owners that a user namespace does not map as 65534.
fn foreign(owner: u32) -> &'static str {
    if owner == 65534 { HIDDEN } else { NO_ACCESS }
}

// The owner's own bits keep this directory shut. Other accounts have nothing
// to do with it, so say which mode it has and which one it needs.
fn closed(mode: fs::RawMode) -> String {
    format!(
        "Your own account cannot use the Lyot data directory, because its mode is {:03o}. Run chmod 700 ~/.local/share/lyot, or chmod 700 \"$LYOT_HOME\" if you set it. Or add --stateless to run without saving.",
        mode & 0o777
    )
}

// A directory above the data only has to let this account pass. Some
// computers keep /home closed to listing, for example with mode 711.
#[cfg(target_os = "linux")]
fn pass(dir: &OwnedFd, name: &OsStr) -> rustix::io::Result<OwnedFd> {
    fs::openat(dir, name, DIRECTORY | OFlags::PATH, Mode::empty())
}
#[cfg(not(target_os = "linux"))]
fn pass(_: &OwnedFd, _: &OsStr) -> rustix::io::Result<OwnedFd> {
    Err(Errno::ACCESS)
}

// Open the next directory of the path without following a link. The handle
// of a directory that may only be passed cannot read its access list, and
// `accounts::shared` then counts it as shared whenever its mode allows that.
fn enter(dir: &OwnedFd, name: &OsStr, last: bool) -> rustix::io::Result<OwnedFd> {
    match fs::openat(dir, name, DIRECTORY, Mode::empty()) {
        Err(Errno::ACCESS) if !last => pass(dir, name),
        other => other,
    }
}

// Why a directory of the path did not open. This only picks the message.
fn refused(error: Errno, dir: &OwnedFd, name: &OsStr, last: bool, uid: u32) -> String {
    match error {
        Errno::LOOP | Errno::NOTDIR => LINKED.into(),
        Errno::ACCESS if last => match fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(meta)
                if meta.st_uid == uid
                    && FileType::from_raw_mode(meta.st_mode) == FileType::Directory =>
            {
                closed(meta.st_mode)
            }
            _ => NO_ACCESS.into(),
        },
        _ => NO_ACCESS.into(),
    }
}

// Pin each ancestor while walking. Refuse ancestors other accounts can write.
// The sticky exception permits a private child of /tmp but never /tmp as the
// home. The home itself needs mode 0700 even when its group is private.
// Without `make`, return the last directory that exists.
fn private_dir(path: &Path, make: bool) -> Result<OwnedFd> {
    if !path.is_absolute()
        || path.file_name().is_none()
        || path.components().any(|c| matches!(c, Component::ParentDir))
    {
        return Err(BAD_HOME.into());
    }
    let uid = geteuid().as_raw();
    let mut dir = fs::open("/", DIRECTORY, Mode::empty()).map_err(|_| NO_ACCESS)?;
    let mut walked = PathBuf::from("/");
    for item in path.components().skip(1) {
        let Component::Normal(name) = item else {
            return Err(BAD_HOME.into());
        };
        walked.push(name);
        let last = walked == path;
        let mut made = false;
        let next = match enter(&dir, name, last) {
            Ok(child) => child,
            Err(Errno::NOENT) if !make => return Ok(dir),
            Err(Errno::NOENT) => {
                match fs::mkdirat(&dir, name, Mode::RWXU) {
                    Ok(()) => made = true,
                    Err(Errno::EXIST) => (),
                    Err(Errno::ROFS) => return Err(READ_ONLY.into()),
                    Err(_) => return Err(NO_ACCESS.into()),
                }
                enter(&dir, name, last).map_err(|e| refused(e, &dir, name, last, uid))?
            }
            Err(e) => return Err(refused(e, &dir, name, last, uid)),
        };
        let mut meta = fs::fstat(&next).map_err(|_| NO_ACCESS)?;
        // A umask can take the owner's bits away. A directory made here gets
        // them back, or the next run could not use what this one left behind.
        if made && meta.st_uid == uid && meta.st_mode & 0o777 != 0o700 {
            let _ = fs::fchmod(&next, Mode::RWXU);
            meta = fs::fstat(&next).map_err(|_| NO_ACCESS)?;
        }
        if meta.st_uid != uid && meta.st_uid != 0 {
            return Err(foreign(meta.st_uid).into());
        }
        if accounts::shared(&next, &meta) {
            return Err(if last {
                NOT_PRIVATE.into()
            } else {
                shared_parents(path, &walked)
            });
        }
        dir = next;
    }
    let meta = fs::fstat(&dir).map_err(|_| NO_ACCESS)?;
    if meta.st_uid != uid {
        return Err(NO_ACCESS.into());
    }
    if meta.st_mode & 0o077 != 0 {
        return Err(NOT_PRIVATE.into());
    }
    if meta.st_mode & 0o777 != 0o700 {
        return Err(closed(meta.st_mode));
    }
    Ok(dir)
}

// List every shared parent at once, so one command fixes them all. Name them
// relative to ~ only. Other paths stay out of the message.
fn shared_parents(path: &Path, first: &Path) -> String {
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let home = crate::os::real(&home);
    let shared = |dir: &&Path| {
        fs::open(*dir, DIRECTORY, Mode::empty())
            .and_then(|dir| Ok(accounts::shared(&dir, &fs::fstat(&dir)?)))
            .unwrap_or(false)
    };
    let mut dirs: Vec<_> = path
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(first))
        .filter(shared)
        .map(
            |dir| match dir.strip_prefix(&home).ok().and_then(Path::to_str) {
                Some("") => Some("~".to_owned()),
                Some(rest)
                    if rest
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b)) =>
                {
                    Some(format!("~/{rest}"))
                }
                _ => None,
            },
        )
        .collect::<Option<_>>()
        .unwrap_or_default();
    dirs.reverse();
    let target = if dirs.is_empty() {
        "each shared parent of LYOT_HOME".into()
    } else {
        dirs.join(" ")
    };
    format!(
        "Other accounts can write to a parent of the Lyot data directory. Run chmod go-w {target} and try again. Or add --stateless to run without saving."
    )
}

fn check_file(
    sidecar: bool,
    mut lookup: impl FnMut() -> rustix::io::Result<fs::Stat>,
) -> Result<()> {
    let mut tries = 0;
    loop {
        let meta = match lookup() {
            Ok(meta) => meta,
            Err(Errno::NOENT) if sidecar => return Ok(()),
            _ => return Err(BAD_FILE.into()),
        };
        if FileType::from_raw_mode(meta.st_mode) != FileType::RegularFile
            || meta.st_uid != geteuid().as_raw()
            || meta.st_mode & 0o7777 != 0o600
        {
            return Err(BAD_FILE.into());
        }
        match meta.st_nlink {
            1 => return Ok(()),
            // The last SQLite connection may unlink a sidecar during statat.
            // Consecutive lookups can see the same unlinked inode until the
            // directory update finishes. Always validate the fresh lookup.
            0 if sidecar => {
                if !pause(&mut tries) {
                    return Err(BAD_FILE.into());
                }
            }
            _ => return Err(BAD_FILE.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::Permissions, os::unix::fs::PermissionsExt};

    /// A private directory to work in, at its real path.
    fn scratch() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::Builder::new()
            .prefix("lyot-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let path = crate::os::real(&dir.path().canonicalize().unwrap()).into_owned();
        (dir, path)
    }

    fn set_mode(path: &Path, mode: u32) {
        std::fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn the_message_names_who_is_locked_out() {
        let (_dir, parent) = scratch();
        let home = parent.join("state");
        std::fs::create_dir(&home).unwrap();
        // The owner's own bits are missing. No other account can get in.
        for mode in [0o500, 0o600, 0o400, 0o300, 0o000] {
            set_mode(&home, mode);
            let error = private_dir(&home, true).err().unwrap();
            assert!(error.contains(&format!("mode is {mode:03o}")), "{error}");
            assert!(error.contains("chmod 700"), "{error}");
            assert!(!error.contains("Other accounts"), "{mode:o}: {error}");
        }
        // Here another account can get in, whatever the owner may do.
        for mode in [0o750, 0o705, 0o701, 0o570, 0o755, 0o777] {
            set_mode(&home, mode);
            let error = private_dir(&home, true).err().unwrap();
            assert_eq!(error, NOT_PRIVATE, "{mode:o}");
        }
        set_mode(&home, 0o700);
        assert!(private_dir(&home, true).is_ok());
    }

    // A directory that may be passed but not listed, as /home is on computers
    // that keep the list of accounts to themselves.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_parent_that_cannot_be_listed_still_leads_to_the_data() {
        let (_dir, parent) = scratch();
        let closed = parent.join("closed");
        let home = closed.join("deeper").join("state");
        std::fs::create_dir(&closed).unwrap();
        set_mode(&closed, 0o311);
        let opened = super::super::open(&home, "demo", super::super::Caller::Command);
        let again = super::super::open(&home, "demo", super::super::Caller::Command);
        // The data directory itself must still be one that can be listed.
        let unreadable = opened.is_ok().then(|| {
            set_mode(&home, 0o300);
            let error = private_dir(&home, true).err().unwrap_or_default();
            set_mode(&home, 0o700);
            error
        });
        // Open it again before any check can fail, so the test can clean up.
        set_mode(&closed, 0o700);
        assert!(opened.is_ok() && again.is_ok(), "{:?}", opened.err());
        let unreadable = unreadable.unwrap();
        assert!(unreadable.contains("mode is 300"), "{unreadable}");
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&home), 0o700);
        assert_eq!(mode(&home.join("demo.sqlite3")), 0o600);
    }

    #[test]
    fn hidden_owner_suggests_stateless() {
        assert!(foreign(65534).contains("--stateless"));
        assert_ne!(foreign(1001), foreign(65534));
    }

    #[test]
    fn disappearing_sidecar_requires_a_fresh_safe_lookup() {
        // An open, unlinked file has the exact metadata observed when statat
        // races the last SQLite handle removing its WAL or shared memory.
        let gone = tempfile::tempfile().unwrap();
        gone.set_permissions(Permissions::from_mode(0o600)).unwrap();
        let stale = || fs::fstat(&gone);
        assert_eq!(stale().unwrap().st_nlink, 0);
        let check = |sidecar, next| {
            let mut results = [stale(), stale(), next].into_iter();
            check_file(sidecar, || results.next().expect("unexpected extra lookup"))
        };
        let safe = tempfile::NamedTempFile::new().unwrap();
        safe.as_file()
            .set_permissions(Permissions::from_mode(0o600))
            .unwrap();
        let live = || fs::fstat(safe.as_file());
        assert!(check(true, Err(Errno::NOENT)).is_ok());
        assert!(check(true, live()).is_ok());
        assert!(check(false, live()).is_err());
        let mut probes = 0;
        assert!(
            check_file(true, || {
                probes += 1;
                assert!(probes <= 7);
                stale()
            })
            .is_err()
        );
        assert_eq!(probes, 7);
        assert!(check(true, Err(Errno::ACCESS)).is_err());
        let mut wrong_owner = live().unwrap();
        wrong_owner.st_uid ^= 1;
        assert!(check(true, Ok(wrong_owner)).is_err());
        let mut public = live().unwrap();
        public.st_mode |= 0o044;
        assert!(check(true, Ok(public)).is_err());
        let mut linked = live().unwrap();
        linked.st_nlink = 2;
        assert!(check(true, Ok(linked)).is_err());
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("sidecar");
        std::os::unix::fs::symlink(safe.path(), &link).unwrap();
        assert!(check(true, fs::lstat(link)).is_err());
    }
}
