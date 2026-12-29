//! `team start`, `status`, `logs` and `stop`: the same service as `team serve`,
//! without a terminal.
//!
//! The service in the background holds a lock for as long as it lives, and
//! writes a record with its process number and a random name. Its health check
//! repeats that name. Only a process that does so is ever asked to stop, so a
//! number that another program has taken over since then is never a target.
use lyot::{
    os,
    store::{self, Store},
};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, ErrorKind, Read, Seek, SeekFrom, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const START: Duration = Duration::from_secs(10);
/// A service that is asked to stop gives running requests five seconds.
const STOP: Duration = Duration::from_secs(8);
/// How long a service that holds the lock may take to answer.
const ANSWER: Duration = Duration::from_secs(3);
const STEP: Duration = Duration::from_millis(40);
/// A log that is larger than this starts anew with the next start.
const LOG: u64 = 1024 * 1024;
const NO_FOLDER: &str = "Cannot use the run folder in the Lyot data directory.";

/// What a command prints: with `--json` and without it.
pub type Answer = (Value, String);

#[derive(Debug, Serialize, Deserialize)]
struct Record {
    pid: u32,
    port: u16,
    project: String,
    project_id: String,
    public_url: Option<String>,
    log_path: String,
    started_at: u64,
    version: String,
    instance: String,
}
impl Record {
    fn local(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }
    fn url(&self) -> String {
        self.public_url.clone().unwrap_or_else(|| self.local())
    }
    /// Whether the service that wrote this record answers on its port.
    fn answers(&self) -> bool {
        ask(self.port, "/healthz").is_some_and(|v| {
            v["status"] == "ok" && v["service"] == "lyot-team" && v["instance"] == *self.instance
        }) && ask(self.port, "/api/identity").is_some_and(|v| v["project_id"] == *self.project_id)
    }
    fn json(&self) -> Value {
        json!({"running":true,"project":self.project,"project_id":self.project_id,"pid":self.pid,
            "port":self.port,"url":self.url(),"local_url":self.local(),"public_url":self.public_url,
            "log_path":self.log_path,"started_at":self.started_at,"version":self.version})
    }
    fn table(&self) -> String {
        let mut text = format!("  Console  {}\n", self.url());
        if self.public_url.is_some() {
            text += &format!("  Here     {}\n", self.local());
        }
        text += &format!(
            "  Project  {}\n  PID      {}\n  Started  {}\n  Log      {}\n",
            self.project,
            self.pid,
            utc(self.started_at),
            self.log_path
        );
        text
    }
}

/// The files of one project in the private run folder.
#[derive(Clone, Debug)]
struct Place {
    folder: PathBuf,
    project: String,
}
impl Place {
    /// None if no service was ever started here. Only `make` creates the folder.
    fn open(project: &str, make: bool) -> Result<Option<Self>, String> {
        Ok(store::run_folder(project, make)?.map(|folder| Self {
            folder,
            project: project.to_owned(),
        }))
    }
    fn file(&self, kind: &str) -> PathBuf {
        self.folder.join(format!("team-{}.{kind}", self.project))
    }
    fn record(&self) -> Option<Record> {
        serde_json::from_slice(&fs::read(self.file("json")).ok()?).ok()
    }
    /// Remove what a service that is gone left behind. The caller holds the lock.
    fn clean(&self) {
        for kind in ["json", "new", "stop"] {
            let _ = fs::remove_file(self.file(kind));
        }
    }
    /// Whether no service holds the lock. Then what the last one left is gone too.
    fn free(&self) -> Result<bool, String> {
        let lock = match File::open(self.file("lock")) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(true),
            other => other.map_err(|_| NO_FOLDER)?,
        };
        // Shared, so that two commands that look at the same time both see it free.
        match lock.try_lock_shared() {
            Ok(()) => {
                self.clean();
                Ok(true)
            }
            Err(TryLockError::WouldBlock) => Ok(false),
            Err(TryLockError::Error(_)) => {
                Err("Use a local data directory supporting file locks.".into())
            }
        }
    }
    fn find(&self) -> Result<Found, String> {
        let start = Instant::now();
        loop {
            if self.free()? {
                return Ok(Found::Nothing);
            }
            let record = self.record();
            match record {
                Some(record) if record.answers() => return Ok(Found::Live(record)),
                _ if start.elapsed() > ANSWER => return Ok(Found::Silent(record)),
                _ => sleep(STEP),
            }
        }
    }
    /// The last lines of the log, from byte `after` on.
    fn log(&self, after: u64, lines: usize) -> io::Result<Vec<String>> {
        let mut file = os::open_plain(&self.file("log"))?;
        let size = file.metadata()?.len();
        file.seek(SeekFrom::Start(after.max(size.saturating_sub(LOG))))?;
        let mut data = Vec::new();
        file.take(LOG).read_to_end(&mut data)?;
        let text = String::from_utf8_lossy(&data);
        let all: Vec<_> = text.lines().collect();
        Ok(all[all.len().saturating_sub(lines)..]
            .iter()
            .map(|line| (*line).to_owned())
            .collect())
    }
}
enum Found {
    Nothing,
    Live(Record),
    /// It holds the lock and does not answer.
    Silent(Option<Record>),
}

/// One small request to this computer. No proxy and no redirect.
fn ask(port: u16, path: &str) -> Option<Value> {
    let limit = Some(Duration::from_secs(1));
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(1)).ok()?;
    stream.set_read_timeout(limit).ok()?;
    stream.set_write_timeout(limit).ok()?;
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let mut reply = Vec::new();
    stream.take(16 * 1024).read_to_end(&mut reply).ok()?;
    let reply = String::from_utf8(reply).ok()?;
    let (head, body) = reply.split_once("\r\n\r\n")?;
    head.starts_with("HTTP/1.1 200 ")
        .then(|| serde_json::from_str(body).ok())?
}
/// A service for this project that somebody runs without `team start`.
fn elsewhere(project: &str, port: u16) -> Option<String> {
    let found = ask(port, "/api/identity")?;
    (found["project"] == project).then(|| {
        format!(
            "A service for {project} that team start did not start answers at http://127.0.0.1:{port}/. Stop it where it was started."
        )
    })
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
/// `2026-12-29 14:31:02 UTC`, counted in eras of 400 years from 1 March 0000.
fn utc(seconds: u64) -> String {
    let (days, rest) = (seconds / 86400 + 719_468, seconds % 86400);
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    format!(
        "{:04}-{month:02}-{date:02} {:02}:{:02}:{:02} UTC",
        era * 400 + year + next,
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// Held by the service in the background until it ends.
pub struct Claim {
    place: Place,
    pub instance: String,
    /// Last, because the files above have to be gone before it is free.
    _lock: File,
}
impl Claim {
    pub fn take(project: &str) -> Result<Self, String> {
        let place = Place::open(project, true)?.ok_or(NO_FOLDER)?;
        let lock = private(OpenOptions::new().read(true).write(true), &place, "lock")?;
        // A command that looks whether it is free holds it for a moment.
        let start = Instant::now();
        while lock.try_lock().is_err() {
            if start.elapsed() > Duration::from_secs(2) {
                return Err("Another team server for this project is already running.".into());
            }
            sleep(STEP);
        }
        place.clean();
        let mut name = [0; 16];
        OsRng
            .try_fill_bytes(&mut name)
            .map_err(|_| "Cannot name this service.")?;
        Ok(Self {
            place,
            instance: name.iter().map(|n| format!("{n:02x}")).collect(),
            _lock: lock,
        })
    }
    /// Say where the service listens. Nobody sees half a record.
    pub fn ready(&self, port: u16, project_id: &str, public: Option<&str>) -> Result<(), String> {
        let record = Record {
            pid: std::process::id(),
            port,
            project: self.place.project.clone(),
            project_id: project_id.to_owned(),
            public_url: public.map(|host| format!("https://{host}/")),
            log_path: self.place.file("log").to_string_lossy().into_owned(),
            started_at: now(),
            version: env!("CARGO_PKG_VERSION").into(),
            instance: self.instance.clone(),
        };
        let text = serde_json::to_vec(&record).map_err(|_| "Cannot write the record.")?;
        private(
            OpenOptions::new().write(true).truncate(true),
            &self.place,
            "new",
        )?
        .write_all(&text)
        .and_then(|()| fs::rename(self.place.file("new"), self.place.file("json")))
        .map_err(|_| "Cannot write the record of this service.")?;
        // A full disk must not end the service.
        let _ = writeln!(
            io::stdout(),
            "{} lyot-server {} started for project {} on {} (PID {})",
            utc(record.started_at),
            record.version,
            record.project,
            record.local(),
            record.pid
        );
        Ok(())
    }
    /// Ends when `team stop` asks in the way of this system. Unix has a signal
    /// for it. A Windows program without a console gets none, so a file asks.
    pub fn asked(&self) -> impl Future<Output = ()> + Send + 'static {
        // Closing the terminal that started it must not end the service.
        #[cfg(unix)]
        let _ = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup());
        let file = self.place.file("stop");
        async move {
            if cfg!(windows) {
                appears(&file).await;
            } else {
                std::future::pending().await
            }
        }
    }
}
impl Drop for Claim {
    fn drop(&mut self) {
        let _ = writeln!(io::stdout(), "{} stopped", utc(now()));
        self.place.clean();
    }
}
async fn appears(file: &Path) {
    while fs::symlink_metadata(file).is_err() {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Open or create a file that only its owner can use.
fn private(options: &mut OpenOptions, place: &Place, kind: &str) -> Result<File, String> {
    options.create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    let path = place.file(kind);
    let file = options.open(&path).map_err(|_| NO_FOLDER)?;
    if file.metadata().is_ok_and(|m| m.is_file()) && os::owner_only(&file) {
        Ok(file)
    } else {
        Err(format!(
            "Other accounts can open {}. Remove it and try again.",
            path.display()
        ))
    }
}

/// How to name this project in a command that somebody copies.
fn flag(project: &str) -> String {
    if project == "default" {
        String::new()
    } else {
        format!(" --project {project}")
    }
}
fn already(record: &Record) -> String {
    format!(
        "The team server for {} is already running at {} (PID {}). To restart it, run lyot-server team stop{} first.",
        record.project,
        record.url(),
        record.pid,
        flag(&record.project)
    )
}
fn silent(project: &str, record: Option<&Record>) -> String {
    let which = record.map_or(String::new(), |r| {
        format!(" (PID {}, port {})", r.pid, r.port)
    });
    format!(
        "The team server for {project}{which} is running but does not answer. Nothing was changed. See lyot-server team logs{}.",
        flag(project)
    )
}

pub fn start(project: &str, port: u16, public: Option<&str>) -> Result<Answer, String> {
    public.map(crate::auth::public_host).transpose()?;
    // Create or update the database here, where somebody reads what it says.
    let db = Store::team(project)?;
    let project_id = db.project_id()?;
    let admin = db.members()?.as_array().is_some_and(|all| {
        all.iter()
            .any(|m| m["role"] == "admin" && m["status"] == "active")
    });
    let place = Place::open(project, true)?.ok_or(NO_FOLDER)?;
    match place.find()? {
        Found::Nothing => {}
        Found::Live(record) => return Err(already(&record)),
        Found::Silent(record) => return Err(silent(project, record.as_ref())),
    }
    if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_err() {
        return Err(elsewhere(project, port).unwrap_or_else(|| {
            format!("Another program uses port {port}. Choose a free one with --port.")
        }));
    }
    if fs::metadata(place.file("log")).is_ok_and(|m| m.len() > LOG) {
        let _ = fs::remove_file(place.file("log"));
    }
    let log = private(OpenOptions::new().append(true), &place, "log")?;
    let before = log.metadata().map_or(0, |m| m.len());
    let mut child = spawn(project, port, public, &place, log)
        .map_err(|e| format!("Cannot start the team server: {e}."))?;
    let begun = Instant::now();
    let record = loop {
        if let Some(record) = place.record().filter(|r| {
            r.pid == child.id() && r.project_id == project_id && r.project == project && r.answers()
        }) {
            break record;
        }
        let gone = child.try_wait().ok().flatten().is_some();
        if !gone && begun.elapsed() < START {
            sleep(STEP);
            continue;
        }
        if !gone {
            // This is the process made above, and nobody has used it yet.
            let _ = child.kill();
            let _ = child.wait();
        }
        // Another start at the same time may have been faster.
        if let Found::Live(record) = place.find()? {
            return Err(already(&record));
        }
        let said = place.log(before, 5).unwrap_or_default().join("\n");
        return Err(if said.is_empty() {
            format!(
                "The team server did not answer within {} seconds and was ended.",
                START.as_secs()
            )
        } else {
            format!("The team server did not start. Its log says:\n{said}")
        });
    };
    let mut value = record.json();
    value["has_admin"] = json!(admin);
    Ok((value, next_steps(&record, admin)))
}
fn spawn(
    project: &str,
    port: u16,
    public: Option<&str>,
    place: &Place,
    log: File,
) -> io::Result<std::process::Child> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(["team", "--project", project, "serve", "--background"])
        .args(["--port", &port.to_string()])
        .args(public.map(|url| ["--public-url", url]).iter().flatten())
        // The folder of the terminal can go away while the service runs.
        .current_dir(&place.folder)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    #[cfg(windows)]
    {
        // CREATE_NEW_PROCESS_GROUP and DETACHED_PROCESS.
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0200 | 0x0008);
        // Otherwise whoever reads the output of this command waits for the service to end.
        lyot_windows::keep_output()?;
    }
    command.spawn()
}
fn next_steps(record: &Record, admin: bool) -> String {
    let (port, flag) = (record.port, flag(&record.project));
    let mut text = format!(
        "The team server runs in the background.\n\n{}\n",
        record.table()
    );
    if !admin {
        text += &format!(
            "Create an admin account:\n  lyot-server team user add <handle> --role admin{flag}\n"
        );
    }
    if record.public_url.is_none() {
        text += &format!(
            "If this is a remote server, connect from your laptop:\n  ssh -N -L {port}:127.0.0.1:{port} <user@server>  # then open {}\n",
            record.local()
        );
    }
    text += "Manage it:\n";
    for (command, what) in [
        ("status", "is it running, and where"),
        ("logs", "its last lines"),
        (
            "stop",
            "end it. It does not start again by itself after a reboot",
        ),
    ] {
        text += &format!(
            "  {:width$}  # {what}\n",
            format!("lyot-server team {command}{flag}"),
            width = 23 + flag.len()
        );
    }
    text.trim_end().to_owned()
}

fn stopped(project: &str, port: u16) -> Answer {
    let mut text = format!("The team server for {project} is not running.");
    let other = elsewhere(project, port);
    if let Some(other) = &other {
        text = other.clone();
    }
    let value = json!({"running":false,"project":project,
        "unmanaged_url":other.map(|_| format!("http://127.0.0.1:{port}/"))});
    (value, text)
}
/// `port` is where a service that was started in another way would be.
pub fn status(project: &str, port: u16) -> Result<Answer, String> {
    let found = match Place::open(project, false)? {
        Some(place) => place.find()?,
        None => Found::Nothing,
    };
    match found {
        Found::Nothing => {
            let (value, mut text) = stopped(project, port);
            if value["unmanaged_url"].is_null() {
                text += &format!(" Start it with lyot-server team start{}.", flag(project));
            }
            Ok((value, text))
        }
        Found::Silent(record) => Err(silent(project, record.as_ref())),
        Found::Live(record) => {
            let mut text = format!("The team server is running.\n\n{}", record.table());
            if record.version != env!("CARGO_PKG_VERSION") {
                text += &format!(
                    "\nIt still runs version {}. To use {}, stop it and start it again.\n",
                    record.version,
                    env!("CARGO_PKG_VERSION")
                );
            }
            Ok((record.json(), text.trim_end().to_owned()))
        }
    }
}
pub fn stop(project: &str, port: u16) -> Result<Answer, String> {
    let nothing = || {
        let (mut value, text) = stopped(project, port);
        value["stopped"] = json!(false);
        Ok((value, text))
    };
    let Some(place) = Place::open(project, false)? else {
        return nothing();
    };
    // Live means that this very process just answered with the name in its record.
    let record = match place.find()? {
        Found::Nothing => return nothing(),
        Found::Silent(record) => return Err(silent(project, record.as_ref())),
        Found::Live(record) => record,
    };
    request(&record, &place)?;
    let begun = Instant::now();
    while !place.free()? {
        if begun.elapsed() > STOP {
            return Err(format!(
                "The team server (PID {}) was asked to stop and has not finished. Look again with lyot-server team status{}.",
                record.pid,
                flag(project)
            ));
        }
        sleep(STEP);
    }
    Ok((
        json!({"running":false,"stopped":true,"project":project,"pid":record.pid}),
        format!(
            "Stopped the team server for {project} (PID {}).",
            record.pid
        ),
    ))
}
#[cfg(unix)]
fn request(record: &Record, _: &Place) -> Result<(), String> {
    use rustix::{
        io::Errno,
        process::{Pid, Signal, kill_process},
    };
    let pid = i32::try_from(record.pid)
        .ok()
        // 1 is the system itself, and `kill` reads 0 as a whole group.
        .filter(|pid| *pid > 1)
        .and_then(Pid::from_raw)
        .ok_or("The record of the team server is damaged. Nothing was stopped.")?;
    match kill_process(pid, Signal::TERM) {
        Ok(()) | Err(Errno::SRCH) => Ok(()),
        Err(_) => Err("This account may not stop the team server.".into()),
    }
}
#[cfg(not(unix))]
fn request(_: &Record, place: &Place) -> Result<(), String> {
    private(OpenOptions::new().write(true), place, "stop").map(|_| ())
}

pub fn logs(project: &str, lines: usize) -> Result<Answer, String> {
    let none = || {
        format!(
            "There is no log for {project} yet. Start the service with lyot-server team start{}.",
            flag(project)
        )
    };
    let place = Place::open(project, false)?.ok_or_else(none)?;
    let found = place.log(0, lines).map_err(|e| match e.kind() {
        ErrorKind::NotFound => none(),
        _ => "Cannot read the log.".into(),
    })?;
    let text = found.join("\n");
    Ok((
        json!({"project":project,"log_path":place.file("log").to_string_lossy(),"lines":found}),
        text,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_right_around_leap_days() {
        for (seconds, text) in [
            (0, "1970-01-01 00:00:00 UTC"),
            (951_782_399, "2000-02-28 23:59:59 UTC"),
            (951_782_400, "2000-02-29 00:00:00 UTC"),
            (1_709_251_199, "2024-02-29 23:59:59 UTC"),
            (1_798_761_599, "2026-12-31 23:59:59 UTC"),
            (4_107_542_400, "2100-03-01 00:00:00 UTC"),
        ] {
            assert_eq!(utc(seconds), text);
        }
    }

    // The way Windows stops the service, checked on every system.
    #[test]
    fn a_file_can_ask_to_stop() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("stop");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let wait = |limit| async move { tokio::time::timeout(limit, appears(&file)).await };
        let (soon, later) = (Duration::from_millis(50), Duration::from_secs(5));
        let made = dir.path().join("stop");
        runtime.block_on(async {
            assert!(wait.clone()(soon).await.is_err());
            fs::write(made, "").unwrap();
            assert!(wait(later).await.is_ok());
        });
    }
}
