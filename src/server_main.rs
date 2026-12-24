//! Server-only entry point. No command runner or client credential reader.
#![forbid(unsafe_code)]
use clap::{Parser, Subcommand, error::ErrorKind};
use lyot::store;
use serde_json::json;
use std::{
    env,
    io::{self, Write},
    process::ExitCode,
};
#[path = "team/http.rs"]
mod http;
mod server;

#[derive(Parser)]
#[command(
    version,
    name = "lyot-server",
    bin_name = "lyot-server",
    about = "Serve the usage dashboard, shared rules or the product website",
    after_help = "Team dashboard: lyot-server team serve
Solo: lyot usage (optional read-only console: lyot-server ui)
Filtering and member commands live in the separate lyot client."
)]
struct Args {
    /// Print machine-readable results. Keep grant output private.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    action: Action,
}
#[derive(Subcommand)]
enum Action {
    /// Open the same dashboard for local counters only. Prints a one-time link.
    Ui {
        #[arg(long)]
        workspace: Option<String>,
        #[arg(long, default_value_t = 0)]
        port: u16,
    },
    /// Preview the product site with a synthetic test mailbox.
    Site {
        #[arg(long, default_value_t = 0)]
        port: u16,
    },
    /// Manage membership and run a team service on this host.
    Team {
        #[command(subcommand)]
        action: Operator,
    },
    /// Check for embedded web assets.
    Doctor,
}
#[cfg(not(windows))]
const GRANT: &str = "Redirect stdout to a new private file on the service host.
  umask 077
  keys=$(mktemp -d)
  lyot-server team grant alice writer > \"$keys/alice\"
A repeat grant rotates the token immediately. Deliver it privately.";
// The profile folder of an account is private to it by default.
#[cfg(windows)]
const GRANT: &str = "In PowerShell, redirect the output to a new file in your profile folder.
  lyot-server team grant alice writer > $HOME\\alice.token
A repeat grant rotates the token immediately. Deliver it privately.";
#[derive(Subcommand)]
enum Operator {
    /// Issue or rotate a member's token on the daemon host. Prints the secret once.
    #[command(after_help = GRANT)]
    Grant {
        user: String,
        #[arg(value_parser=["reader","writer","reviewer","admin"])]
        role: String,
    },
    /// Immediately revoke a member on the daemon host.
    Revoke { user: String },
    /// Serve the team console and API on 127.0.0.1. Port 0 selects a free port.
    Serve {
        /// Override LYOT_TEAM_PORT (default 17731).
        #[arg(long)]
        port: Option<u16>,
    },
}
fn execute(args: Args) -> Result<(), String> {
    let data = match args.action {
        Action::Ui { workspace, port } => {
            let name = lyot::compat::workspace(workspace)?;
            return server::serve(&name, port, false);
        }
        Action::Site { port } => return server::serve("default", port, true),
        Action::Doctor => {
            let dashboard = server::ready();
            let team = server::team_asset("index.html").is_some()
                && server::team_asset("app.js").is_some();
            let site = server::site("index.html").is_some();
            json!({"role":"server","ok":dashboard && team && site,"version":env!("CARGO_PKG_VERSION"),"dashboard":dashboard,"team_console":team,"site":site})
        }
        Action::Team { action } => {
            let project = lyot::compat::local("PROJECT")
                .unwrap_or_else(|| "default".into())
                .into_string()
                .map_err(|_| "Invalid LYOT_PROJECT.")?;
            match action {
                Operator::Serve { port } => {
                    let port = match port {
                        Some(p) => p,
                        None => lyot::compat::local("TEAM_PORT")
                            .unwrap_or_else(|| "17731".into())
                            .into_string()
                            .map_err(|_| "Invalid LYOT_TEAM_PORT.")?
                            .parse::<u16>()
                            .ok()
                            .filter(|p| *p != 0)
                            .ok_or("Invalid LYOT_TEAM_PORT.")?,
                    };
                    return http::serve(&project, port);
                }
                Operator::Grant { user, role } => {
                    let token = store::Store::team(&project)?.grant(&user, &role)?;
                    if !args.json {
                        return writeln!(io::stdout().lock(), "{token}")
                            .map_err(|_| "Token output failed. Rotate it again.".into());
                    }
                    json!({"project":project,"user":user,"role":role,"token":token})
                }
                Operator::Revoke { user } => {
                    store::Store::team(&project)?.revoke(&user)?;
                    json!({"ok":true})
                }
            }
        }
    };
    writeln!(io::stdout().lock(), "{data}")
        .map_err(|_| "Output failed. Check service state before retrying.".into())
}
fn main() -> ExitCode {
    let mut argv = env::args_os().collect::<Vec<_>>();
    let machine = argv.iter().any(|a| a == "--json");
    if argv.len() == 1 || (argv.len() == 2 && argv[1] == "team") {
        argv.push("--help".into());
    }
    let mut words = argv.iter().skip(1).filter(|word| *word != "--json");
    let team = words.next().is_some_and(|word| word == "team");
    let usage = match words.next().and_then(|word| word.to_str()) {
        Some("grant") if team => {
            "Use lyot-server team grant USER ROLE. Choose reader, writer, reviewer or admin. Redirect stdout to a private file."
        }
        Some("revoke") if team => "Use lyot-server team revoke USER.",
        _ if team => "Invalid team command. See lyot-server team --help.",
        _ => "Invalid server command. See lyot-server --help.",
    };
    let (code, message) = match Args::try_parse_from(argv) {
        Ok(args) => match execute(args) {
            Ok(()) => return ExitCode::SUCCESS,
            Err(msg) => (1, msg),
        },
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            let _ = err.print();
            return ExitCode::SUCCESS;
        }
        Err(_) => (2, usage.to_owned()),
    };
    if machine {
        eprintln!(
            "{}",
            json!({"error":{"message":message,"code":if code==2{"E_INVALID"}else{"E_RUNTIME"}}})
        );
    } else {
        eprintln!("{message}");
    }
    ExitCode::from(code)
}
