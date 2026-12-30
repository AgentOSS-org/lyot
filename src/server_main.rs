//! Server-only entry point. No command runner or client credential reader.
#![forbid(unsafe_code)]
use clap::{Parser, Subcommand, error::ErrorKind};
use lyot::store;
use serde_json::json;
use std::{
    env,
    io::{self, Write},
    net::{Ipv4Addr, SocketAddr},
    process::ExitCode,
};
#[path = "team/auth.rs"]
mod auth;
#[path = "team/daemon.rs"]
mod daemon;
#[path = "team/http.rs"]
mod http;
#[path = "team/secret.rs"]
mod secret;
mod server;

#[derive(Parser)]
#[command(
    version,
    name = "lyot-server",
    bin_name = "lyot-server",
    about = "Serve the usage dashboard, shared rules or the product website",
    after_help = "Team server in the background: lyot-server team start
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
    /// Run the team server on this computer and manage its members.
    #[command(after_help = TEAM)]
    Team {
        /// The project to work on. Overrides LYOT_PROJECT (default: default).
        #[arg(long, global = true, value_name = "NAME")]
        project: Option<String>,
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
const TEAM: &str = "Set up a team server, here or on a remote computer:
  lyot-server team user add <handle> --role admin
  lyot-server team start
  # From your laptop: ssh -N -L 17731:127.0.0.1:17731 user@server
  # Then open http://127.0.0.1:17731/ and sign in.

start runs in the background until you stop it or the computer restarts.
Under systemd, Docker or another supervisor, use serve.";
#[derive(Subcommand)]
enum Operator {
    /// Start the team server in the background.
    Start {
        #[command(flatten)]
        listen: Listen,
    },
    /// Show whether the server in the background is running, and where.
    Status,
    /// Show the last lines that the server in the background logged.
    Logs {
        /// How many lines.
        #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u32).range(1..=10_000))]
        lines: u32,
    },
    /// Stop the server in the background after it finishes running requests.
    Stop,
    /// Run the server in this terminal, or under systemd or Docker.
    Serve {
        #[command(flatten)]
        listen: Listen,
        /// Where to accept connections, for a container: 0.0.0.0:17731. Without it, only this
        /// computer can connect. Browsers still have to open http://127.0.0.1:PORT/ or the
        /// address of --public-url. The connection is plain HTTP, so never open the port to a network.
        #[arg(long = "listen", value_name = "ADDRESS:PORT", conflicts_with_all = ["port", "background"])]
        address: Option<SocketAddr>,
        /// Set by team start.
        #[arg(long, hide = true)]
        background: bool,
    },
    /// Manage who signs in to the console with a handle and a password.
    User {
        #[command(subcommand)]
        action: Account,
    },
    /// Issue or replace a member's CLI token. Prints the secret once.
    #[command(after_help = GRANT)]
    Grant {
        user: String,
        #[arg(value_parser=["reader","writer","reviewer","admin"])]
        role: String,
    },
    /// End a member's password, CLI token and sessions at once.
    Revoke { user: String },
}
#[derive(clap::Args)]
struct Listen {
    /// The port on 127.0.0.1. Overrides LYOT_TEAM_PORT (default 17731). 0 picks a free one.
    #[arg(long)]
    port: Option<u16>,
    /// The address of your own HTTPS proxy in front of this service. The proxy
    /// must keep the Host header. Everyone behind it shares one sign-in limit.
    #[arg(long, value_name = "https://HOST")]
    public_url: Option<String>,
}
/// The port of the option, the setting or the default.
fn port(given: Option<u16>) -> Result<u16, String> {
    if let Some(port) = given {
        return Ok(port);
    }
    lyot::compat::local("TEAM_PORT")
        .unwrap_or_else(|| "17731".into())
        .into_string()
        .ok()
        .and_then(|text| text.parse().ok())
        .filter(|port| *port != 0)
        .ok_or_else(|| "Invalid LYOT_TEAM_PORT.".into())
}
const SECRET: &str =
    "Without an option, the password is asked for on the terminal and stays hidden.
Never pass a password as an argument.";
#[derive(Subcommand)]
enum Account {
    /// Add a member who signs in to the console with a password.
    #[command(after_help = SECRET)]
    Add {
        handle: String,
        #[arg(long, value_parser=["reader","writer","reviewer","admin"])]
        role: String,
        #[command(flatten)]
        password: secret::Source,
    },
    /// Set or replace a member's password. Every browser of that member is signed out.
    #[command(after_help = SECRET)]
    Password {
        handle: String,
        #[command(flatten)]
        password: secret::Source,
    },
    /// Change what a member may do. It applies from the next request on.
    Role {
        handle: String,
        #[arg(value_parser=["reader","writer","reviewer","admin"])]
        role: String,
    },
    /// List the members, their roles and how they can sign in.
    List,
}
fn account(project: &str, action: &Account, machine: bool) -> Result<String, String> {
    use store::{Change, Store, Target};
    let mut change = Change::default();
    let (handle, target, done) = match action {
        Account::List => {
            let members = Store::team(project)?.members()?;
            return Ok(if machine {
                json!({"project":project,"members":members}).to_string()
            } else {
                listing(&members)
            });
        }
        Account::Add {
            handle,
            role,
            password,
        } => {
            change.password = Some(store::password::hash(&password.read()?)?);
            change.role = Some(role.clone());
            (handle, Target::New, "Added")
        }
        Account::Password { handle, password } => {
            change.password = Some(store::password::hash(&password.read()?)?);
            (handle, Target::Existing, "Set the password of")
        }
        Account::Role { handle, role } => {
            change.role = Some(role.clone());
            (handle, Target::Existing, "Changed the role of")
        }
    };
    let member = Store::team(project)?
        .change_member(None, handle, target, &change)
        .map_err(|e| {
            let hint = match e.as_str() {
                store::EXISTS => " Use lyot-server team user password or role.",
                store::NO_MEMBER => " See lyot-server team user list.",
                store::REVOKED => " Use lyot-server team user add.",
                _ => "",
            };
            // The console says to reactivate. Here, adding the member again does it.
            let e = e.replace(" Reactivate the member first.", "");
            format!("{e}{hint}")
        })?
        .member;
    if machine {
        return Ok(json!({"ok":true,"project":project,"member":member}).to_string());
    }
    let text = |key: &str| member[key].as_str().unwrap_or_default().to_owned();
    Ok(format!(
        "{done} {} · {} · {project}",
        text("handle"),
        text("role")
    ))
}
fn listing(members: &serde_json::Value) -> String {
    let members = members.as_array().map(Vec::as_slice).unwrap_or_default();
    if members.is_empty() {
        return "No members yet. Add one with lyot-server team user add HANDLE --role admin."
            .into();
    }
    let handle = |m: &serde_json::Value| m["handle"].as_str().unwrap_or_default().to_owned();
    let width = members
        .iter()
        .map(|m| handle(m).len())
        .max()
        .unwrap_or(0)
        .max("HANDLE".len());
    let mut lines = vec![format!(
        "{:width$}  {:8}  {:7}  SIGNS IN WITH",
        "HANDLE", "ROLE", "STATUS"
    )];
    lines.extend(members.iter().map(|m| {
        let ways = match (m["has_password"] == true, m["has_token"] == true) {
            (true, true) => "password, CLI token",
            (true, false) => "password",
            (false, true) => "CLI token",
            (false, false) => "nothing",
        };
        format!(
            "{:width$}  {:8}  {:7}  {ways}",
            handle(m),
            m["role"].as_str().unwrap_or_default(),
            m["status"].as_str().unwrap_or_default()
        )
    }));
    lines.join("\n")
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
        Action::Team { action, project } => {
            let project = match project {
                Some(name) => name,
                None => lyot::compat::local("PROJECT")
                    .unwrap_or_else(|| "default".into())
                    .into_string()
                    .map_err(|_| "Invalid LYOT_PROJECT.")?,
            };
            let answer = |(value, text)| (value, Some(text));
            let (value, text) = match action {
                Operator::Start { listen } => answer(daemon::start(
                    &project,
                    port(listen.port)?,
                    listen.public_url.as_deref(),
                )?),
                Operator::Status => answer(daemon::status(&project, port(None)?)?),
                Operator::Stop => answer(daemon::stop(&project, port(None)?)?),
                Operator::Logs { lines } => answer(daemon::logs(
                    &project,
                    usize::try_from(lines).unwrap_or(usize::MAX),
                )?),
                Operator::Serve {
                    listen,
                    address,
                    background,
                } => {
                    let address = match address {
                        Some(address) => address,
                        None => (Ipv4Addr::LOCALHOST, port(listen.port)?).into(),
                    };
                    let claim = background
                        .then(|| daemon::Claim::take(&project))
                        .transpose()?;
                    return http::serve(&project, address, listen.public_url.as_deref(), claim);
                }
                Operator::Grant { user, role } => {
                    let token = store::Store::team(&project)?.grant(&user, &role)?;
                    if !args.json {
                        return writeln!(io::stdout().lock(), "{token}")
                            .map_err(|_| "Token output failed. Rotate it again.".into());
                    }
                    (
                        json!({"project":project,"user":user,"role":role,"token":token}),
                        None,
                    )
                }
                Operator::User { action } => {
                    let text = account(&project, &action, args.json)?;
                    return writeln!(io::stdout().lock(), "{text}").map_err(|_| {
                        "Output failed. Check lyot-server team user list before retrying.".into()
                    });
                }
                Operator::Revoke { user } => {
                    store::Store::team(&project)?.revoke(&user)?;
                    (json!({"ok":true}), None)
                }
            };
            // Without a text of its own, a result is JSON either way.
            if let Some(text) = text.filter(|_| !args.json) {
                return writeln!(io::stdout().lock(), "{text}")
                    .map_err(|_| "Output failed. Check service state before retrying.".into());
            }
            value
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
        Some("start" | "serve") if team => {
            "Use lyot-server team start or serve [--port N] [--project NAME] [--public-url https://HOST]. In a container, serve takes --listen 0.0.0.0:PORT instead of --port."
        }
        Some("revoke") if team => "Use lyot-server team revoke USER.",
        Some("user") if team => {
            "Use lyot-server team user add HANDLE --role ROLE, password HANDLE, role HANDLE ROLE or list. A password is never an argument. See lyot-server team user --help."
        }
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
