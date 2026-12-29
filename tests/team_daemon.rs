//! `team start`, `status`, `logs` and `stop` with a real service in the background.
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};
use tempfile::TempDir;

const SERVER: &str = env!("CARGO_BIN_EXE_lyot-server");

/// A data folder of its own. Nothing that a test starts outlives it.
struct Host(TempDir);
impl Host {
    fn new() -> Self {
        let mut dir = tempfile::Builder::new();
        dir.prefix("lyot-daemon-");
        #[cfg(unix)]
        dir.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        Self(dir.tempdir().unwrap())
    }
    fn home(&self) -> PathBuf {
        // Windows adds a prefix to this path that Lyot does not need.
        let path = self.0.path().canonicalize().unwrap();
        let text = path.to_str().unwrap();
        text.strip_prefix(r"\\?\").unwrap_or(text).into()
    }
    fn file(&self, kind: &str) -> PathBuf {
        self.home().join("run").join(format!("team-builds.{kind}"))
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(SERVER);
        command
            .args(args)
            .env("LYOT_HOME", self.home())
            .env("LYOT_PROJECT", "builds")
            // Nothing listens there, so no other service is found by accident.
            .env("LYOT_TEAM_PORT", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }
    fn text(&self, args: &[&str]) -> String {
        let done = self.run(&[&["team"], args].concat());
        let error = String::from_utf8_lossy(&done.stderr).into_owned();
        assert!(done.status.success(), "{args:?}: {error}");
        String::from_utf8(done.stdout).unwrap()
    }
    fn ok(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.text(&[args, &["--json"]].concat())).unwrap()
    }
    fn refused(&self, args: &[&str]) -> String {
        let done = self.run(&[&["team"], args].concat());
        assert_eq!(done.status.code(), Some(1), "{args:?}");
        String::from_utf8(done.stderr).unwrap()
    }
    fn record(&self) -> Value {
        serde_json::from_slice(&fs::read(self.file("json")).unwrap()).unwrap()
    }
    /// A service that ended without a chance to clean up.
    fn crash(&self) {
        let pid = self.record()["pid"].to_string();
        let done = if cfg!(windows) {
            Command::new("taskkill").args(["/F", "/PID", &pid]).output()
        } else {
            Command::new("kill").args(["-KILL", &pid]).output()
        };
        assert!(done.unwrap().status.success());
        self.until_free();
    }
    fn is_free(&self) -> bool {
        File::open(self.file("lock")).map_or(true, |lock| lock.try_lock_shared().is_ok())
    }
    fn until_free(&self) {
        let start = Instant::now();
        while !self.is_free() {
            assert!(start.elapsed() < Duration::from_secs(10), "still running");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.run(&["team", "stop"]);
        if !self.is_free() && self.file("json").exists() {
            self.crash();
        }
        if !std::thread::panicking() {
            assert!(self.is_free(), "a service is still running");
        }
    }
}
fn get(port: &Value, path: &str) -> Option<Value> {
    let port = u16::try_from(port.as_u64().unwrap()).unwrap();
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let mut text = String::new();
    stream.read_to_string(&mut text).ok()?;
    assert!(text.starts_with("HTTP/1.1 200 "), "{text}");
    serde_json::from_str(text.split_once("\r\n\r\n")?.1).ok()
}

#[test]
fn a_service_starts_in_the_background_and_stops_cleanly() {
    let host = Host::new();
    // Looking makes nothing.
    assert_eq!(host.ok(&["status"])["running"], false);
    assert_eq!(host.ok(&["stop"])["stopped"], false);
    assert!(host.refused(&["logs"]).contains("no log for builds yet"));
    assert!(!host.home().join("run").exists());

    // Reading all the output returns, so the service holds none of it.
    let said = host.text(&["start", "--port", "0"]);
    let record = host.record();
    let (port, pid) = (&record["port"], &record["pid"]);
    let url = format!("http://127.0.0.1:{port}/");
    for part in [
        url.as_str(),
        &format!("PID      {pid}\n"),
        "Project  builds\n",
        "team user add <handle> --role admin --project builds\n",
        &format!("ssh -N -L {port}:127.0.0.1:{port} <user@server>  # then open {url}\n"),
        "lyot-server team status --project builds ",
        "lyot-server team logs --project builds ",
        "lyot-server team stop --project builds ",
        host.file("log").to_str().unwrap(),
    ] {
        assert!(said.contains(part), "{part}\n{said}");
    }
    let health = get(port, "/healthz").unwrap();
    assert_eq!(health["instance"], record["instance"]);
    let identity = get(port, "/api/identity").unwrap();
    assert_eq!(identity["project_id"], record["project_id"]);
    let status = host.ok(&["status"]);
    assert_eq!(status["running"], true);
    assert_eq!((&status["pid"], &status["url"]), (pid, &json!(url)));
    assert!(
        host.text(&["status"])
            .contains("The team server is running.")
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: PathBuf| path.metadata().unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode(host.home().join("run")), 0o700);
        for kind in ["json", "log", "lock"] {
            assert_eq!(mode(host.file(kind)), 0o600, "{kind}");
        }
    }

    // A second start changes nothing, on whatever port.
    for port in ["0", "1"] {
        let error = host.refused(&["start", "--port", port]);
        assert!(
            error.contains("already running") && error.contains(&url),
            "{error}"
        );
    }
    assert_eq!(host.record(), record);

    // What it stores is all in one file after it stops.
    let token = host.ok(&["grant", "casey", "admin"])["token"].clone();
    assert_eq!(token.as_str().unwrap().len(), 64);
    let stopped = host.ok(&["stop"]);
    assert_eq!((&stopped["stopped"], &stopped["pid"]), (&json!(true), pid));
    assert!(host.is_free() && !host.file("json").exists());
    assert!(get(port, "/healthz").is_none());
    let database = host.home().join("teams/builds.sqlite3");
    assert!(database.exists() && !database.with_extension("sqlite3-wal").exists());
    assert_eq!(host.ok(&["stop"])["stopped"], false);
    assert_eq!(host.ok(&["status"])["running"], false);

    let log = host.ok(&["logs"])["lines"].clone();
    assert_eq!(log.as_array().unwrap().len(), 2, "{log}");
    assert!(
        log[0]
            .as_str()
            .unwrap()
            .contains("started for project builds")
    );
    assert!(log[1].as_str().unwrap().ends_with("UTC stopped"));

    // The members are still there, so the next start asks for no administrator.
    let again = host.text(&["start", "--port", "0"]);
    assert!(!again.contains("Create an admin"), "{again}");
    assert_eq!(host.record()["project_id"], record["project_id"]);
    assert_ne!(host.record()["instance"], record["instance"]);
    assert_eq!(host.ok(&["user", "list"])["members"][0]["handle"], "casey");
    assert_eq!(host.text(&["logs", "--lines", "1"]).lines().count(), 1);
    assert_eq!(host.text(&["logs"]).lines().count(), 3);
}

#[test]
fn a_record_that_is_out_of_date_never_ends_another_program() {
    let host = Host::new();
    host.ok(&["start", "--port", "0"]);
    let old = host.record();
    host.crash();
    assert!(host.file("json").exists());
    assert_eq!(host.ok(&["status"])["running"], false);
    assert!(!host.file("json").exists());

    // The number now belongs to another program.
    let mut other = Command::new(SERVER)
        .args(["site", "--port", "0"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut forged = old.clone();
    forged["pid"] = json!(other.id());
    fs::write(host.file("json"), forged.to_string()).unwrap();
    assert_eq!(host.ok(&["stop"])["stopped"], false);
    assert!(!host.file("json").exists());
    assert!(other.try_wait().unwrap().is_none());
    // Even if a service is there, its own answer has to match the record.
    let id = other.id();
    std::thread::scope(|scope| {
        for (field, value) in [
            ("instance", old["instance"].clone()),
            ("project_id", json!("0".repeat(32))),
            ("port", json!(1)),
        ] {
            scope.spawn(move || {
                let host = Host::new();
                host.ok(&["start", "--port", "0"]);
                let live = host.record();
                let mut forged = live.clone();
                forged["pid"] = json!(id);
                forged[field] = value;
                fs::write(host.file("json"), forged.to_string()).unwrap();
                let error = host.refused(&["stop"]);
                assert!(
                    error.contains("does not answer. Nothing was changed"),
                    "{field}: {error}"
                );
                assert!(host.refused(&["start"]).contains("does not answer"));
                assert!(get(&live["port"], "/healthz").is_some());
                fs::write(host.file("json"), live.to_string()).unwrap();
                assert_eq!(host.ok(&["stop"])["pid"], live["pid"]);
            });
        }
    });
    assert!(other.try_wait().unwrap().is_none());
    other.kill().unwrap();
    other.wait().unwrap();
}

#[test]
fn only_one_of_many_starts_wins() {
    let host = Host::new();
    let all: Vec<Output> = std::thread::scope(|scope| {
        let all: Vec<_> = (0..5)
            .map(|_| scope.spawn(|| host.run(&["team", "start", "--port", "0", "--json"])))
            .collect();
        all.into_iter().map(|one| one.join().unwrap()).collect()
    });
    let (won, lost): (Vec<_>, Vec<_>) = all.iter().partition(|done| done.status.success());
    let errors: Vec<_> = lost
        .iter()
        .map(|done| String::from_utf8_lossy(&done.stderr))
        .collect();
    assert_eq!(won.len(), 1, "{errors:?}");
    assert!(
        errors.iter().all(|e| e.contains("already running")),
        "{errors:?}"
    );
    let told: Value = serde_json::from_slice(&won[0].stdout).unwrap();
    assert_eq!(told["pid"], host.record()["pid"]);
    assert_eq!(told["has_admin"], false);
}

#[test]
fn a_start_that_fails_says_why_and_leaves_nothing_running() {
    let host = Host::new();
    let taken = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    let error = host.refused(&["start", "--port", &port]);
    assert!(error.contains("Another program uses port"), "{error}");
    let error = host.refused(&["start", "--port", "0", "--public-url", "http://plain"]);
    assert!(error.contains("--public-url https://HOST"), "{error}");
    let error = host.refused(&["status", "--project", "../up"]);
    assert!(error.contains("ASCII letters"), "{error}");
    assert!(!host.file("json").exists());

    // The service itself refuses this name, so the reason comes from its log.
    fs::create_dir_all(host.file("new")).unwrap();
    let error = host.refused(&["start", "--port", "0"]);
    assert!(error.contains("did not start. Its log says"), "{error}");
    fs::remove_dir(host.file("new")).unwrap();
    assert!(host.is_free());

    // A service in the foreground is named and left alone.
    let mut front = host
        .command(&["team", "serve", "--port", "0"])
        .spawn()
        .unwrap();
    let mut line = [0; 64];
    let read = front.stdout.as_mut().unwrap().read(&mut line).unwrap();
    let url = std::str::from_utf8(&line[..read]).unwrap().trim();
    let port = url.trim_end_matches('/').rsplit(':').next().unwrap();
    let health = get(&json!(port.parse::<u16>().unwrap()), "/healthz").unwrap();
    assert_eq!(health, json!({"status":"ok","service":"lyot-team"}));
    let error = host.refused(&["start", "--port", port]);
    assert!(
        error.contains("team start did not start") && error.contains(url),
        "{error}"
    );
    let mut stop = host.command(&["team", "stop", "--json"]);
    let done = stop.env("LYOT_TEAM_PORT", port).output().unwrap();
    let said: Value = serde_json::from_slice(&done.stdout).unwrap();
    assert_eq!(
        (&said["stopped"], &said["unmanaged_url"]),
        (&json!(false), &json!(url))
    );
    assert!(front.try_wait().unwrap().is_none());
    front.kill().unwrap();
    front.wait().unwrap();
}

#[test]
fn a_public_address_and_other_projects() {
    let host = Host::new();
    let said = host.text(&[
        "start",
        "--port",
        "0",
        "--public-url",
        "https://Team.example",
    ]);
    let port = host.record()["port"].clone();
    assert!(said.contains("Console  https://team.example/\n"), "{said}");
    assert!(
        said.contains(&format!("Here     http://127.0.0.1:{port}/\n")),
        "{said}"
    );
    assert!(!said.contains("ssh"), "{said}");
    // Each project has a service of its own.
    let other = host.ok(&["start", "--port", "0", "--project", "docs"]);
    assert_ne!(other["pid"], host.record()["pid"]);
    assert_eq!(host.ok(&["status"])["url"], "https://team.example/");
    assert_eq!(host.ok(&["stop", "--project", "docs"])["pid"], other["pid"]);
    assert_eq!(host.ok(&["status", "--project", "docs"])["running"], false);
    assert_eq!(host.ok(&["status"])["running"], true);
}
