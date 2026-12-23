//! Execute one requested argv, with a hard limit on captured output.
//! The browser has no path to this module.
use crate::engine::INPUT_LIMIT;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    process::{Pid, Signal, kill_process_group},
};
use std::{
    ffi::OsString,
    io::{self, Read},
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Only include known command words. A free-form argument might be private.
#[derive(Debug)]
pub struct Match {
    pub key: String,
    pub kind: &'static str,
}
impl Match {
    pub fn explicit(key: &str) -> Self {
        Self {
            key: key.into(),
            kind: "explicit",
        }
    }
    pub fn stdin() -> Self {
        Self {
            key: "stdin".into(),
            kind: "unnamed-stdin",
        }
    }
    pub fn ambiguous(&self) -> bool {
        !matches!(self.kind, "explicit" | "operation")
    }
}
pub fn source(args: &[OsString]) -> Match {
    let mut words = args.iter().map(|s| s.to_str().unwrap_or_default());
    let program = Path::new(words.next().unwrap_or_default())
        .file_name()
        .and_then(|p| p.to_str())
        .unwrap_or("");
    let a = words.next().unwrap_or_default();
    let b = words.next().unwrap_or_default();
    let key = match (program, a, b) {
        (
            "gh",
            "pr" | "issue" | "run" | "repo" | "release" | "workflow",
            "list" | "view" | "checks" | "status" | "search",
        ) => format!("gh.{a}.{b}"),
        ("gh", "api", _) => {
            return Match {
                key: "gh.api".into(),
                kind: "generic-api",
            };
        }
        ("onewire", "peek" | "pull" | "history" | "list", _) => format!("onewire.{a}"),
        ("docker" | "podman", "ps" | "images" | "inspect" | "stats", _) => format!("{program}.{a}"),
        ("kubectl", "get", "pods" | "deployments" | "services" | "nodes" | "events" | "jobs") => {
            format!("kubectl.get.{b}")
        }
        (
            "aws",
            "s3" | "s3api" | "ec2" | "lambda" | "ecs",
            "list-buckets" | "describe-instances" | "list-functions" | "list-clusters",
        ) => format!("aws.{a}.{b}"),
        ("npm" | "cargo", "audit" | "metadata" | "list" | "ls" | "view", _) => {
            format!("{program}.{a}")
        }
        _ => {
            return Match {
                key: if crate::valid_name(program) {
                    program.to_owned()
                } else {
                    "command".into()
                },
                kind: "executable",
            };
        }
    };
    // These flags can return a different structure for the same operation.
    // Never turn a template, query or arbitrary path into a persistent key.
    let custom = args.iter().skip(1).filter_map(|v| v.to_str()).any(|v| {
        let flag = v.split('=').next().unwrap_or("");
        matches!(
            flag,
            "--jq"
                | "--template"
                | "--query"
                | "--output"
                | "--format"
                | "--slurp"
                | "--paginate"
                | "--watch"
                | "--stream"
                | "--raw"
                | "--jsonpath"
        ) || (program == "gh" && (flag.starts_with("-q") || flag.starts_with("-t")))
            || (program == "kubectl" && flag.starts_with("-o") && v != "-o=json")
    });
    Match {
        key,
        kind: if custom {
            "output-variant"
        } else {
            "operation"
        },
    }
}

pub fn capture(args: &[OsString], seconds: u64) -> Result<String, String> {
    let Some((cmd, argv)) = args.split_first() else {
        return Err("Supply a command after --.".into());
    };
    if !(1..=3600).contains(&seconds) {
        return Err("Timeout must be 1 to 3600 seconds.".into());
    }
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGHUP,
    ] {
        signal_hook::flag::register(signal, Arc::clone(&stop))
            .map_err(|_| "Could not register cancellation handlers.")?;
    }
    let start = Instant::now();
    let mut child = Command::new(cmd)
        .args(argv)
        .env_remove("LYOT_TEAM_TOKEN")
        .env_remove("LYOT_TEAM_TOKEN_FILE")
        .env_remove("FIELDKEEP_TEAM_TOKEN")
        .env_remove("FIELDKEEP_TEAM_TOKEN_FILE")
        .process_group(0)
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Command could not start. Check PATH and executable permissions.")?;
    let mut reaped = false;
    let result = (|| -> Result<String, String> {
        let mut pipe = child.stdout.take().ok_or("Could not capture stdout.")?;
        let mut data = Vec::new();
        let mut buf = [0_u8; 16384];
        let mut eof = false;
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err("Command interrupted. Check upstream state before retrying.".into());
            }
            if start.elapsed() >= Duration::from_secs(seconds) {
                return Err("Command timed out. Verify upstream state before retrying.".into());
            }
            if eof {
                if let Some(status) = child
                    .try_wait()
                    .map_err(|_| "Could not check command status.")?
                {
                    reaped = true;
                    if !status.success() {
                        return Err(format!(
                            "Command failed ({status}). Discarded output. Check the producer separately."
                        ));
                    }
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            let mut fds = [PollFd::new(&pipe, PollFlags::IN)];
            match poll(
                &mut fds,
                Some(&Timespec {
                    tv_sec: 0,
                    tv_nsec: 50_000_000,
                }),
            ) {
                Ok(0) | Err(rustix::io::Errno::INTR) => continue,
                Err(_) => return Err("Cannot monitor command output.".into()),
                Ok(_) => (),
            }
            match pipe.read(&mut buf) {
                Ok(0) => eof = true,
                Ok(n) if data.len() + n <= INPUT_LIMIT => data.extend_from_slice(&buf[..n]),
                Ok(_) => {
                    return Err(
                        "Command exceeded 64 MiB. Check upstream state and ask for fewer records."
                            .into(),
                    );
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err("Could not read command output.".into()),
            }
        }
        String::from_utf8(data).map_err(|_| "Command returned invalid UTF-8.".into())
    })();
    if !reaped {
        let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn infer_safely() {
        for (cmd, expected) in [
            ("/opt/bin/gh pr list -R private", "gh.pr.list"),
            ("gh api /secret", "gh.api"),
            ("onewire pull --json", "onewire.pull"),
            ("curl https://private", "curl"),
            ("mytool unsafe_arg", "mytool"),
        ] {
            assert_eq!(
                source(
                    &cmd.split_whitespace()
                        .map(OsString::from)
                        .collect::<Vec<_>>()
                )
                .key,
                expected
            );
        }
    }
}
