//! Reuse the installer's Windows ACL checks and locked-file swaps. Rust already verified the archive.
use std::{
    env,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(super) fn install(dir: &Path, file: &Path, version: &str, pinned: bool) -> Result<(), String> {
    let script = include_str!("../../install/install.ps1");
    let (functions, _) = script
        .split_once("# BEGIN INSTALLER DOWNLOAD")
        .ok_or("cannot prepare Windows update")?;
    let (_, errors) = script
        .split_once("# END INSTALLER DOWNLOAD")
        .ok_or("cannot prepare Windows errors")?;
    let helper = format!(
        "{functions}
        $work = Split-Path -Parent $env:LYOT_ARCHIVE
        $tag = $env:LYOT_TAG
        $checkVersion = $true
        Update-Lyot $tag $env:LYOT_ARCHIVE
    {errors}"
    );
    let windows =
        env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let run = concat!(
        "[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false; ",
        "& ([scriptblock]::Create($env:LYOT_INSTALLER)) ",
        "-BinDir $env:LYOT_INSTALL_DIR -Version $env:LYOT_REQUEST -NoRunDemo"
    );
    let output = Command::new(windows.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
        .env("LYOT_INSTALLER", helper)
        .env("LYOT_INSTALL_DIR", dir)
        .env("LYOT_ARCHIVE", file)
        .env("LYOT_TAG", format!("v{version}"))
        .env("LYOT_REQUEST", if pinned { version } else { "latest" })
        .env_remove("PSModulePath")
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"])
        .arg(run)
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .output()
        .map_err(|_| "cannot start PowerShell")?;
    if output.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&output.stderr)
        .trim()
        .trim_start_matches("error: ")
        .to_string())
}
