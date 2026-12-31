//! Read and swap a settings file that belongs to somebody else.
use rand::{RngCore, rngs::OsRng};
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    fs,
    io::{self, Read, Write as _},
    path::{Path, PathBuf},
};

/// Far above any settings file.
const LARGEST: u64 = 16 * 1024 * 1024;

/// A settings file as it was when Lyot read it.
#[derive(Debug)]
pub struct Config {
    /// The path as people know it.
    pub path: PathBuf,
    /// The file itself, behind any links.
    real: PathBuf,
    /// Nothing if the file does not exist.
    pub text: Option<String>,
}

fn link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

fn refused(path: &Path) -> String {
    format!(
        "Refusing to follow symlink at {}. Move it aside first.",
        path.display()
    )
}

impl Config {
    /// At home a linked folder or file is somebody's own choice, as with dotfiles kept in a
    /// repository, so the file behind the link changes and the link stays. A project can come from
    /// somebody else, so there no link below `project` counts.
    pub fn read(path: &Path, project: Option<&Path>) -> Result<Self, String> {
        if let Some(base) = project {
            let mut at = base.to_owned();
            for part in path.strip_prefix(base).unwrap_or(path).components() {
                at.push(part);
                if link(&at) {
                    return Err(refused(&at));
                }
            }
        }
        let unreadable = || format!("Unable to read {}.", path.display());
        let real = match fs::canonicalize(path) {
            Ok(real) => real,
            Err(e) if e.kind() == io::ErrorKind::NotFound && !link(path) => {
                let parent = path.parent().and_then(|dir| fs::canonicalize(dir).ok());
                match (parent, path.file_name()) {
                    (Some(parent), Some(name)) => parent.join(name),
                    _ => path.to_owned(),
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(format!(
                    "{} is a link to a file that does not exist. Nothing changed.",
                    path.display()
                ));
            }
            Err(_) => return Err(unreadable()),
        };
        let text = match fs::metadata(&real) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Ok(meta) if meta.is_file() && meta.len() <= LARGEST => {
                Some(fs::read_to_string(&real).map_err(|_| unreadable())?)
            }
            Ok(_) | Err(_) => return Err(unreadable()),
        };
        Ok(Self {
            path: path.to_owned(),
            real,
            text,
        })
    }

    /// Where the copy goes that Lyot keeps of the file as it was.
    pub fn backup(&self) -> PathBuf {
        let mut name = self.real.file_name().unwrap_or_default().to_owned();
        name.push(".lyot.bak");
        self.real.with_file_name(name)
    }

    /// The copy, if there is one that Lyot can read.
    pub fn original(&self) -> Option<String> {
        let path = self.backup();
        (!link(&path)).then(|| fs::read_to_string(path).ok())?
    }

    /// Refuse if the file is no longer the one that was read, or is one that nobody should write.
    fn check(&self) -> Result<(), String> {
        let path = self.path.display();
        match fs::metadata(&self.real) {
            Ok(meta) if meta.permissions().readonly() => {
                return Err(format!("{path} is read-only. Nothing changed."));
            }
            _ => (),
        }
        let now = match fs::read_to_string(&self.real) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(_) => return Err(format!("Unable to read {path}.")),
        };
        if now == self.text {
            Ok(())
        } else {
            Err(format!(
                "{path} changed while Lyot was reading it. Nothing changed. Try again."
            ))
        }
    }

    /// Keep a copy of the file as it is.
    pub fn keep(&self) -> Result<(), String> {
        let Some(text) = &self.text else {
            return Ok(());
        };
        let to = self.backup();
        if link(&to) {
            return Err(refused(&to));
        }
        swap(&to, text, mode(&self.real))
            .map_err(|_| format!("Unable to write {}. Nothing changed.", to.display()))
    }

    /// The copy says nothing that the file does not say itself.
    pub fn forget(&self) {
        let _ = fs::remove_file(self.backup());
    }

    /// Lyot owns this private file, even if an earlier copy had broader permissions.
    pub fn write_private(&self, text: &str) -> Result<(), String> {
        self.check()?;
        swap(&self.real, text, Some(0o600))
            .map_err(|_| format!("Unable to write {}.", self.path.display()))
    }

    /// Put this text in the file in one step, or remove the file.
    pub fn write(&self, text: Option<&str>) -> Result<(), String> {
        self.check()?;
        let done = match text {
            Some(text) => swap(&self.real, text, mode(&self.real)),
            None => fs::remove_file(&self.real),
        };
        done.map_err(|_| format!("Unable to write {}.", self.path.display()))
    }
}

#[cfg(unix)]
fn mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(fs::metadata(path).ok()?.permissions().mode() & 0o7777)
}

#[cfg(not(unix))]
fn mode(_: &Path) -> Option<u32> {
    None
}

/// Write beside the file, then rename. A reader sees the old text or the new, never half.
fn swap(path: &Path, text: &str, mode: Option<u32>) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let mut random = [0; 8];
    OsRng
        .try_fill_bytes(&mut random)
        .map_err(|_| io::ErrorKind::Other)?;
    let temporary = dir.join(format!(".lyot-{:016x}.tmp", u64::from_ne_bytes(random)));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Settings can hold keys, so a new file is for its owner alone.
        options.mode(0o600);
    }
    let done = options.open(&temporary).and_then(|mut file| {
        file.write_all(text.as_bytes())?;
        #[cfg(unix)]
        if let Some(mode) = mode {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(mode))?;
        }
        #[cfg(not(unix))]
        let _ = mode;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    });
    if done.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    done
}

/// At most this much of a file that a rule or a payload names. Nothing if it is no plain file.
pub fn read_some(path: &Path, most: u64) -> Option<String> {
    let mut text = String::new();
    let file = fs::File::open(path).ok()?;
    file.metadata().ok().filter(fs::Metadata::is_file)?;
    file.take(most + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= most).then_some(text)
}

pub fn digest(text: &str) -> String {
    Sha256::digest(text.replace("\r\n", "\n"))
        .iter()
        .fold(String::new(), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}
