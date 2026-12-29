//! Read a password on the service host. It never comes from the arguments,
//! where other programs and the shell history could see it.
use lyot::{os, store::password};
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(clap::Args)]
pub(super) struct Source {
    /// Read the password from standard input.
    #[arg(long, conflicts_with = "password_file")]
    password_stdin: bool,
    /// Read the password from a file that only you can open (mode 0600).
    #[arg(long, value_name = "PATH")]
    password_file: Option<PathBuf>,
}

impl Source {
    pub fn read(&self) -> Result<String, String> {
        let text = if let Some(path) = &self.password_file {
            file(path)?
        } else if self.password_stdin {
            line(io::stdin().lock())?
        } else {
            return prompt();
        };
        password::check(&text)?;
        Ok(text)
    }
}

/// The whole input is the password, apart from one line end after it.
fn line(input: impl Read) -> Result<String, String> {
    let mut text = String::new();
    let most = u64::try_from(password::LONGEST + 3).unwrap_or(u64::MAX);
    input
        .take(most)
        .read_to_string(&mut text)
        .map_err(|_| "Cannot read the password as UTF-8 text.")?;
    if text.ends_with('\n') {
        text.pop();
        if text.ends_with('\r') {
            text.pop();
        }
    }
    Ok(text)
}

fn file(path: &Path) -> Result<String, String> {
    let file = os::open_plain(path)
        .map_err(|_| "Cannot open the password file. Use a regular file without links.")?;
    if !os::owner_only(&file) {
        return Err("Only you may have access to the password file. Set its mode to 0600.".into());
    }
    line(file)
}

#[cfg(unix)]
fn prompt() -> Result<String, String> {
    use std::io::IsTerminal;
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Err("Pass --password-stdin or --password-file PATH. There is no terminal to ask for the password.".into());
    }
    let keys = tty::Hidden::open().map_err(|_| "Cannot hide the password on this terminal.")?;
    let first = keys.ask("New password: ")?;
    password::check(&first)?;
    if keys.ask("Repeat the password: ")? != first {
        return Err("The passwords differ. Nothing changed.".into());
    }
    Ok(first)
}
// why: hiding typed text on Windows needs unsafe calls, which this program forbids
#[cfg(not(unix))]
fn prompt() -> Result<String, String> {
    Err("Pass --password-stdin or --password-file PATH.".into())
}

#[cfg(unix)]
mod tty {
    use rustix::termios::{
        LocalModes, OptionalActions, SpecialCodeIndex, Termios, tcgetattr, tcsetattr,
    };
    use std::io::{self, Write};

    /// A terminal that shows nothing of what is typed, until this is dropped.
    /// Ctrl+C arrives as a character, so the terminal is always put back.
    pub(super) struct Hidden(Termios);
    impl Hidden {
        pub fn open() -> io::Result<Self> {
            let before = tcgetattr(io::stdin())?;
            let mut now = before.clone();
            now.local_modes.remove(
                LocalModes::ECHO | LocalModes::ICANON | LocalModes::ISIG | LocalModes::IEXTEN,
            );
            now.special_codes[SpecialCodeIndex::VMIN] = 1;
            now.special_codes[SpecialCodeIndex::VTIME] = 0;
            tcsetattr(io::stdin(), OptionalActions::Flush, &now)?;
            Ok(Self(before))
        }
        pub fn ask(&self, question: &str) -> Result<String, String> {
            let mut screen = io::stderr();
            let _ = write!(screen, "{question}").and_then(|()| screen.flush());
            let mut typed = Vec::new();
            let done = loop {
                let mut byte = [0];
                match rustix::io::read(io::stdin(), &mut byte) {
                    Ok(1) => {}
                    Err(rustix::io::Errno::INTR) => continue,
                    _ => break false,
                }
                match byte[0] {
                    b'\r' | b'\n' => break true,
                    // Ctrl+C and Ctrl+D
                    3 | 4 => break false,
                    // Ctrl+U
                    21 => typed.clear(),
                    8 | 127 => {
                        // The last character can be several bytes long.
                        while typed.pop().is_some_and(|b: u8| b & 0xc0 == 0x80) {}
                    }
                    b if typed.len() <= super::password::LONGEST => typed.push(b),
                    _ => {}
                }
            };
            let _ = writeln!(screen);
            if !done {
                return Err("Cancelled. Nothing changed.".into());
            }
            String::from_utf8(typed).map_err(|_| "Type the password as UTF-8 text.".into())
        }
    }
    impl Drop for Hidden {
        fn drop(&mut self) {
            let _ = tcsetattr(io::stdin(), OptionalActions::Flush, &self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_end_is_not_part_of_the_password() {
        for (input, text) in [
            ("correct horse", "correct horse"),
            ("correct horse\n", "correct horse"),
            ("correct horse\r\n", "correct horse"),
            (" spaces stay \n", " spaces stay "),
            ("two\n\n", "two\n"),
        ] {
            assert_eq!(line(input.as_bytes()).unwrap(), text);
        }
        assert!(line(&b"\xff\xfe"[..]).is_err());
        // Longer input stays longer than the limit, so it is refused and not cut.
        let long = "a".repeat(password::LONGEST * 2);
        assert!(password::check(&line(long.as_bytes()).unwrap()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_password_file_must_be_private() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("password");
        fs::write(&path, "correct horse\n").unwrap();
        fs::set_permissions(&path, PermissionsExt::from_mode(0o640)).unwrap();
        assert!(file(&path).unwrap_err().contains("0600"));
        fs::set_permissions(&path, PermissionsExt::from_mode(0o600)).unwrap();
        assert_eq!(file(&path).unwrap(), "correct horse");
        let link = path.with_file_name("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(file(&link).is_err());
    }
}
