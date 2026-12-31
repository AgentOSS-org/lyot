//! Where a person keeps their agents. Every variable is read once, so a test can hand in its own.
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    path::{Path, PathBuf},
};

const VARIABLES: [&str; 11] = [
    "APPDATA",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "COPILOT_HOME",
    "GEMINI_CLI_HOME",
    "GROK_HOME",
    "OPENCODE_CONFIG",
    "OPENCODE_CONFIG_CONTENT",
    "OPENCODE_CONFIG_DIR",
    "PATH",
    "XDG_CONFIG_HOME",
];

#[derive(Clone, Debug)]
pub struct Env {
    pub home: PathBuf,
    /// The folder that `--project` means.
    pub cwd: PathBuf,
    variables: BTreeMap<&'static str, OsString>,
}

/// The home folder, which has to be there.
pub fn home() -> Result<PathBuf, String> {
    let names: &[&str] = if cfg!(windows) {
        &["USERPROFILE", "HOME"]
    } else {
        &["HOME"]
    };
    names
        .iter()
        .find_map(|n| env::var_os(n).filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
        .ok_or_else(|| {
            format!(
                "Set {} to the full path of your home folder.",
                names.join(" or ")
            )
        })
}

impl Env {
    pub fn real() -> Result<Self, String> {
        let cwd = env::current_dir().map_err(|_| "Unable to read the current folder.")?;
        Ok(Self::with(home()?, cwd, |name| env::var_os(name)))
    }

    pub fn with(home: PathBuf, cwd: PathBuf, get: impl Fn(&str) -> Option<OsString>) -> Self {
        let found = VARIABLES
            .into_iter()
            .filter_map(|name| Some((name, get(name).filter(|v| !v.is_empty())?)));
        Self {
            home,
            cwd,
            variables: found.collect(),
        }
    }

    pub fn var(&self, name: &str) -> Option<&OsString> {
        self.variables.get(name)
    }

    /// The folder in a variable, made absolute.
    pub fn folder(&self, name: &str) -> Option<PathBuf> {
        self.var(name).map(|dir| self.cwd.join(dir))
    }

    /// The folder in a variable, or this one below the home folder.
    pub fn folder_or(&self, name: &str, usual: &str) -> PathBuf {
        self.folder(name).unwrap_or_else(|| self.home.join(usual))
    }

    pub fn config(&self) -> PathBuf {
        self.folder_or("XDG_CONFIG_HOME", ".config")
    }

    pub fn has_program(&self, name: &str) -> bool {
        let Some(path) = self.var("PATH") else {
            return false;
        };
        let endings: &[&str] = if cfg!(windows) {
            &[".exe", ".cmd", ".bat"]
        } else {
            &[""]
        };
        env::split_paths(path)
            .filter(|dir| dir.is_absolute())
            .any(|dir| {
                endings
                    .iter()
                    .any(|end| dir.join(format!("{name}{end}")).is_file())
            })
    }

    /// A path as people write it, with `~` for the home folder.
    pub fn short(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(rest) if !rest.as_os_str().is_empty() => {
                format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display())
            }
            _ => path.display().to_string(),
        }
    }
}
