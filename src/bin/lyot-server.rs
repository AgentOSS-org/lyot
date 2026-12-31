//! Compatibility binary kept in release archives so `lyot update` from 0.1.4-0.1.7 succeeds.
//!
//! Installers from 0.2.0 onward skip this stub on 0.2.0+ (and still install the real server on
//! `--version 0.1.7`). Anyone updating directly from 0.1.x gets this clear removal notice.
use std::process::ExitCode;

fn main() -> ExitCode {
    eprintln!(
        "lyot-server {} was removed in Lyot 0.2.0 (Lyot is now a single local CLI).",
        env!("CARGO_PKG_VERSION")
    );
    #[cfg(windows)]
    eprintln!(
        "To keep using the team server on 0.1.7, run:\n  & ([scriptblock]::Create((irm https://get.lyot.dev/install.ps1))) -Version 0.1.7"
    );
    #[cfg(not(windows))]
    eprintln!(
        "To keep using the team server on 0.1.7, run:\n  curl -fsSL https://get.lyot.dev/install.sh | sh -s -- --version 0.1.7"
    );
    ExitCode::FAILURE
}
