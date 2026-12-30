//! Sign-in, sessions and membership against the real service over HTTP.
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::hash_map::RandomState,
    hash::{BuildHasher, Hasher},
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    sync::LazyLock,
    time::Duration,
};
use tempfile::TempDir;

const SERVER: &str = env!("CARGO_BIN_EXE_lyot-server");

/// Passwords for this run only. No fixed one is written down here.
fn password() -> &'static str {
    static MADE: LazyLock<String> = LazyLock::new(random);
    &MADE
}
fn other_password() -> &'static str {
    static MADE: LazyLock<String> = LazyLock::new(random);
    &MADE
}
fn wrong_password() -> &'static str {
    static MADE: LazyLock<String> = LazyLock::new(random);
    &MADE
}
fn random() -> String {
    RandomState::new().build_hasher().finish().to_string()
        + &RandomState::new().build_hasher().finish().to_string()
}

struct Reply {
    status: u16,
    head: String,
    body: Value,
}
impl Reply {
    fn field(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }
    /// The cookie pair that a browser would send back.
    fn cookie(&self) -> String {
        let cookie = self.field("set-cookie").expect("a cookie");
        cookie.split(';').next().unwrap().to_owned()
    }
    fn error(&self) -> &str {
        self.body["error"].as_str().unwrap_or_default()
    }
}

struct Team {
    home: TempDir,
    child: Option<Child>,
    host: String,
}
impl Team {
    fn new() -> Self {
        let mut dir = tempfile::Builder::new();
        dir.prefix("lyot-auth-");
        #[cfg(unix)]
        dir.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        Self {
            home: dir.tempdir().unwrap(),
            child: None,
            host: String::new(),
        }
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(SERVER);
        command
            .args(args)
            .env("LYOT_HOME", self.home.path().canonicalize().unwrap())
            .env("LYOT_PROJECT", "builds")
            .env_remove("LYOT_TEAM_PORT")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
    fn run(&self, args: &[&str], input: &str) -> Output {
        let mut child = self.command(args).spawn().unwrap();
        // A command that takes no input may be gone already.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        child.wait_with_output().unwrap()
    }
    fn ok(&self, args: &[&str], input: &str) -> Value {
        let done = self.run(&[&["--json", "team"], args].concat(), input);
        let error = String::from_utf8_lossy(&done.stderr).into_owned();
        assert!(done.status.success(), "{args:?} {error}");
        serde_json::from_slice(&done.stdout).unwrap()
    }
    fn refused(&self, args: &[&str], input: &str) -> String {
        let done = self.run(&[&["team"], args].concat(), input);
        assert!(!done.status.success(), "{args:?}");
        String::from_utf8(done.stderr).unwrap()
    }
    fn user(&self, handle: &str, role: &str) {
        self.ok(
            &["user", "add", handle, "--role", role, "--password-stdin"],
            password(),
        );
    }
    fn token(&self, handle: &str, role: &str) -> String {
        let reply = self.ok(&["grant", handle, role], "");
        reply["token"].as_str().unwrap().to_owned()
    }
    fn serve(&mut self, extra: &[&str]) {
        self.serve_at(&["--port", "0"], extra);
    }
    fn serve_at(&mut self, place: &[&str], extra: &[&str]) {
        let args = [&["team", "serve"], place, extra].concat();
        let mut child = self
            .command(&args)
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        self.child = Some(child);
        let url = line.trim().strip_prefix("http://").expect("an address");
        self.host = url.trim_end_matches('/').to_owned();
    }
    fn started(users: &[(&str, &str)]) -> Self {
        let mut team = Self::new();
        for (handle, role) in users {
            team.user(handle, role);
        }
        team.serve(&[]);
        team
    }
    fn database(&self) -> Connection {
        Connection::open(self.home.path().join("teams/builds.sqlite3")).unwrap()
    }
    fn raw(&self, method: &str, path: &str, fields: &[(&str, &str)], body: &str) -> Reply {
        let mut stream = TcpStream::connect(&self.host).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(60)))
            .unwrap();
        let host = fields.iter().find(|(k, _)| *k == "Host");
        let mut head = format!(
            "{method} /api/{path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n",
            host.map_or(self.host.as_str(), |(_, v)| v),
            body.len()
        );
        if method != "GET" {
            head.push_str("Content-Type: application/json\r\n");
        }
        for (key, value) in fields.iter().filter(|(k, _)| *k != "Host") {
            head.push_str(&format!("{key}: {value}\r\n"));
        }
        stream
            .write_all(format!("{head}\r\n{body}").as_bytes())
            .unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        Reply {
            status: head[9..12].parse().unwrap(),
            head: head.to_owned(),
            body: serde_json::from_str(body).unwrap(),
        }
    }
    /// A request as the console sends it.
    fn page(&self, method: &str, path: &str, cookie: &str, body: &Value) -> Reply {
        let origin = format!("http://{}", self.host);
        let body = if method == "GET" {
            String::new()
        } else {
            body.to_string()
        };
        let mut fields = vec![("Origin", origin.as_str())];
        if !cookie.is_empty() {
            fields.push(("Cookie", cookie));
        }
        self.raw(method, path, &fields, &body)
    }
    fn login(&self, handle: &str, password: &str) -> Reply {
        self.page(
            "POST",
            "auth/login",
            "",
            &json!({"handle":handle,"password":password}),
        )
    }
    fn session(&self, handle: &str) -> String {
        let reply = self.login(handle, password());
        assert_eq!(reply.status, 200, "{}", reply.body);
        reply.cookie()
    }
    fn me(&self, cookie: &str) -> Reply {
        self.page("GET", "auth/me", cookie, &json!({}))
    }
    fn bearer(&self, method: &str, path: &str, token: &str, body: &str) -> Reply {
        let auth = format!("Bearer {token}");
        self.raw(method, path, &[("Authorization", &auth)], body)
    }
}
impl Drop for Team {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[test]
fn a_session_lasts_across_reloads_until_sign_out() {
    let team = Team::started(&[("casey", "admin")]);
    let reply = team.login(" Casey ", password());
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body["user"], "casey");
    assert_eq!(reply.body["role"], "admin");
    assert_eq!(reply.body["project"], "builds");
    let cookie = reply.field("set-cookie").unwrap();
    let port = team.host.rsplit(':').next().unwrap();
    assert!(cookie.starts_with(&format!("lyot_team_{port}=")));
    assert!(cookie.ends_with("; HttpOnly; SameSite=Strict; Path=/; Max-Age=43200"));
    // The secret is in the cookie alone, and only its digest is stored.
    let cookie = reply.cookie();
    let secret = cookie.split_once('=').unwrap().1;
    assert_eq!(secret.len(), 64);
    assert!(!reply.body.to_string().contains(secret));
    let (stored, seconds): (Vec<u8>, i64) = team
        .database()
        .query_row(
            "SELECT token_hash,expires_at-created_at FROM sessions",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((stored.len(), seconds), (32, 43_200));
    assert_ne!(stored, secret.as_bytes());
    for _ in 0..2 {
        let me = team.me(&cookie);
        assert_eq!(me.status, 200);
        assert_eq!(me.body["auth"], "session");
        assert_eq!(me.body["user"], "casey");
    }
    assert_eq!(team.page("POST", "usage", &cookie, &json!({})).status, 200);
    // A session is no bearer token.
    assert_eq!(team.bearer("GET", "auth/me", secret, "").status, 401);
    let out = team.page("POST", "auth/logout", &cookie, &json!({}));
    assert_eq!((out.status, &out.body), (200, &json!({"ok":true})));
    assert!(out.field("set-cookie").unwrap().contains("Max-Age=0"));
    let me = team.me(&cookie);
    assert_eq!(me.status, 401);
    assert!(me.field("set-cookie").unwrap().contains("Max-Age=0"));
    assert_eq!(team.me("").status, 401);
    // Signing out twice is no error.
    assert_eq!(
        team.page("POST", "auth/logout", &cookie, &json!({})).status,
        200
    );
}

#[test]
fn an_expired_session_is_refused_and_removed() {
    let team = Team::started(&[("casey", "admin")]);
    let cookie = team.session("casey");
    let db = team.database();
    db.execute("UPDATE sessions SET expires_at=unixepoch()", [])
        .unwrap();
    assert_eq!(team.me(&cookie).status, 401);
    team.session("casey");
    let count: i64 = db
        .query_row("SELECT count(*) FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn a_change_with_a_cookie_needs_the_console_origin() {
    let team = Team::started(&[("casey", "admin")]);
    let cookie = team.session("casey");
    let login = json!({"handle":"casey","password":password()}).to_string();
    let port: u16 = team.host.rsplit(':').next().unwrap().parse().unwrap();
    let neighbor = format!("http://127.0.0.1:{}", port.wrapping_add(1));
    let secure = format!("https://{}", team.host);
    for origin in [
        None,
        Some("null"),
        Some("https://evil.test"),
        Some(&neighbor),
        Some(&secure),
    ] {
        let mut fields = vec![("Cookie", cookie.as_str())];
        fields.extend(origin.map(|o| ("Origin", o)));
        for (method, path, body) in [
            ("POST", "auth/login", login.as_str()),
            ("POST", "auth/logout", "{}"),
            ("POST", "auth/password", "{}"),
            ("POST", "usage", "{}"),
            ("POST", "propose", "{}"),
            ("POST", "team/members", "{}"),
            ("PATCH", "team/members/casey", r#"{"role":"reader"}"#),
            ("DELETE", "team/members/casey", ""),
        ] {
            let reply = team.raw(method, path, &fields, body);
            assert_eq!(reply.status, 403, "{method} {path} {origin:?}");
            assert_eq!(reply.error(), "Use the team console origin.");
            assert!(reply.field("set-cookie").is_none());
        }
    }
    // The session survived all of that. Reading needs no Origin, as browsers send none.
    assert_eq!(
        team.raw("GET", "auth/me", &[("Cookie", &cookie)], "")
            .status,
        200
    );
    // Two cookies of the same name are not trusted.
    let twice = format!("{cookie}; {cookie}");
    assert_eq!(team.me(&twice).status, 401);
}

#[test]
fn unknown_handles_and_wrong_passwords_get_the_same_answer() {
    let mut team = Team::new();
    team.user("casey", "admin");
    team.user("gone", "reader");
    team.ok(&["revoke", "gone"], "");
    team.token("bot", "writer");
    team.serve(&[]);
    let long = "a".repeat(1025);
    let answers: Vec<_> = [
        ("casey", wrong_password()),
        ("nobody", password()),
        ("bot", password()),
        ("gone", password()),
        ("not a handle!", password()),
        ("", password()),
        ("casey", ""),
        ("casey", &long),
    ]
    .iter()
    .map(|(handle, password)| {
        let reply = team.login(handle, password);
        assert!(reply.field("set-cookie").is_none());
        (reply.status, reply.error().to_owned())
    })
    .collect();
    let expected = (401, "Invalid handle or password.".to_owned());
    assert!(answers.iter().all(|a| *a == expected), "{answers:?}");
    for body in [
        "[]",
        "{}",
        r#"{"handle":"casey"}"#,
        r#"{"handle":"casey","password":"x","extra":1}"#,
    ] {
        let origin = format!("http://{}", team.host);
        let reply = team.raw("POST", "auth/login", &[("Origin", &origin)], body);
        assert_eq!(reply.status, 400, "{body}");
    }
}

#[test]
fn repeated_failures_are_limited_per_handle_and_per_address() {
    let team = Team::started(&[("casey", "admin"), ("riley", "reviewer")]);
    let wait = |reply: &Reply| {
        assert_eq!(reply.status, 429, "{}", reply.body);
        let seconds: u64 = reply.field("retry-after").unwrap().parse().unwrap();
        assert!((1..=60).contains(&seconds));
        let unit = if seconds == 1 { "second" } else { "seconds" };
        let expected = format!("Too many sign-in attempts. Try again in {seconds} {unit}.");
        assert_eq!(reply.error(), expected);
    };
    // Success clears earlier failures of the handle.
    for _ in 0..2 {
        for _ in 0..4 {
            assert_eq!(team.login("riley", wrong_password()).status, 401);
        }
        team.session("riley");
    }
    let cookie = team.session("casey");
    // Sent together, guesses cannot pass the limit either.
    let statuses: Vec<u16> = std::thread::scope(|scope| {
        let all: Vec<_> = (0..10)
            .map(|_| scope.spawn(|| team.login("casey", wrong_password()).status))
            .collect();
        all.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert_eq!(statuses.iter().filter(|s| **s == 401).count(), 5);
    assert_eq!(statuses.iter().filter(|s| **s == 429).count(), 5);
    wait(&team.login("CASEY", password()));
    // The open session goes on, but it cannot be used to guess the password.
    assert_eq!(team.me(&cookie).status, 200);
    let guess = json!({"current_password":wrong_password(),"new_password":other_password()});
    wait(&team.page("POST", "auth/password", &cookie, &guess));
    // Eight and five failures so far. Seven more fill the limit of the address.
    for i in 0..7 {
        assert_eq!(team.login(&format!("user{i}"), password()).status, 401);
    }
    wait(&team.login("riley", password()));
    wait(&team.page("POST", "auth/login", "", &json!({"token":"0".repeat(64)})));
    assert_eq!(team.me(&cookie).status, 200);
}

#[test]
fn only_an_administrator_manages_members() {
    let team = Team::started(&[
        ("alice", "writer"),
        ("bob", "reader"),
        ("casey", "admin"),
        ("riley", "reviewer"),
    ]);
    let add = json!({"handle":"eve","role":"admin","password":password()});
    for user in ["alice", "bob", "riley"] {
        let cookie = team.session(user);
        for (method, path, body) in [
            ("POST", "team/members", &add),
            (
                "PATCH",
                &*format!("team/members/{user}"),
                &json!({"role":"admin"}),
            ),
            (
                "PATCH",
                "team/members/casey",
                &json!({"password":other_password()}),
            ),
            ("DELETE", "team/members/casey", &json!({})),
        ] {
            let reply = team.page(method, path, &cookie, body);
            assert_eq!((reply.status, reply.error()), (403, "Permission denied."));
        }
        // Everyone sees the roster, without anything secret in it.
        let roster = team.page("GET", "team/members", &cookie, &json!({}));
        assert_eq!(roster.status, 200);
        assert_eq!(roster.body["user"], user);
        let text = roster.body.to_string();
        assert!(!text.contains("argon2") && !text.contains("digest"));
        let row = &roster.body["members"][0];
        assert_eq!(row["handle"], "alice");
        assert_eq!(row["role"], "writer");
        assert_eq!(row["status"], "active");
        assert_eq!(
            (&row["has_password"], &row["has_token"]),
            (&json!(true), &json!(false))
        );
    }
    assert_eq!(team.page("GET", "team/members", "", &json!({})).status, 401);
    let cookie = team.session("casey");
    let done = team.page("POST", "team/members", &cookie, &add);
    assert_eq!(done.status, 200, "{}", done.body);
    assert!(done.body["token"].is_null());
    let eve = team.session("eve");
    // A role change applies to an open session at once.
    let path = "team/members/eve";
    let done = team.page("PATCH", path, &cookie, &json!({"role":"reader"}));
    assert_eq!(done.body["member"]["role"], "reader");
    assert_eq!(team.me(&eve).body["role"], "reader");
    assert_eq!(
        team.page("PATCH", path, &eve, &json!({"role":"admin"}))
            .status,
        403
    );
    // A password reset ends it.
    let done = team.page(
        "PATCH",
        path,
        &cookie,
        &json!({"password":other_password()}),
    );
    assert_eq!(done.status, 200);
    assert_eq!(team.me(&eve).status, 401);
    assert_eq!(team.login("eve", password()).status, 401);
    let eve = team.login("eve", other_password()).cookie();
    // The CLI token appears once and works, until it is replaced.
    let issue = json!({"rotate_token":true});
    let first = team.page("PATCH", path, &cookie, &issue).body["token"].clone();
    let first = first.as_str().unwrap();
    assert_eq!(first.len(), 64);
    assert_eq!(team.bearer("GET", "state", first, "").body["user"], "eve");
    let second = team.page("PATCH", path, &cookie, &issue).body["token"].clone();
    assert_eq!(team.bearer("GET", "state", first, "").status, 401);
    let second = second.as_str().unwrap();
    assert_eq!(team.bearer("GET", "state", second, "").status, 200);
    assert_eq!(
        team.me(&eve).status,
        200,
        "a token does not end password sessions"
    );
    // Revoking ends everything. Reactivating brings the password back, not the token.
    let done = team.page("DELETE", path, &cookie, &json!({}));
    assert_eq!(done.body["member"]["status"], "revoked");
    assert_eq!(team.me(&eve).status, 401);
    assert_eq!(team.bearer("GET", "state", second, "").status, 401);
    assert_eq!(team.login("eve", other_password()).status, 401);
    let reply = team.page("PATCH", path, &cookie, &json!({"role":"writer"}));
    assert_eq!(reply.status, 409);
    let done = team.page("PATCH", path, &cookie, &json!({"revoked":false}));
    assert_eq!(done.body["member"]["has_token"], false);
    assert_eq!(team.bearer("GET", "state", second, "").status, 401);
    assert_eq!(team.login("eve", other_password()).status, 200);
    // Adding a revoked member again is a fresh start.
    team.page("PATCH", path, &cookie, &json!({"revoked":true}));
    let again = json!({"handle":"EVE","role":"reader","issue_token":true});
    let done = team.page("POST", "team/members", &cookie, &again);
    assert_eq!(done.body["member"]["handle"], "eve");
    assert_eq!(done.body["member"]["has_password"], false);
    assert_eq!(team.login("eve", other_password()).status, 401);
    for (method, path, body, status) in [
        (
            "PATCH",
            "team/members/nobody",
            json!({"role":"reader"}),
            404,
        ),
        ("PATCH", "team/members/eve", json!({}), 400),
        ("PATCH", "team/members/eve", json!({"role":"owner"}), 400),
        (
            "PATCH",
            "team/members/eve",
            json!({"password":"short"}),
            400,
        ),
        ("PATCH", "team/members/a%2Fb", json!({"role":"reader"}), 400),
        ("GET", "team/members/eve", json!({}), 405),
        (
            "POST",
            "team/members",
            json!({"handle":"new","role":"reader"}),
            400,
        ),
        (
            "POST",
            "team/members",
            json!({"handle":"../x","role":"reader","issue_token":true}),
            400,
        ),
        (
            "POST",
            "team/members",
            json!({"handle":"x\ny","role":"reader","issue_token":true}),
            400,
        ),
    ] {
        let reply = team.page(method, path, &cookie, &body);
        assert_eq!(
            reply.status, status,
            "{method} {path} {body} {}",
            reply.body
        );
    }
}

#[test]
fn the_last_active_administrator_stays() {
    let team = Team::started(&[("casey", "admin"), ("drew", "admin")]);
    let cookie = team.session("casey");
    let demote = json!({"role":"reviewer"});
    let done = team.page("DELETE", "team/members/drew", &cookie, &json!({}));
    assert_eq!(done.status, 200);
    let path = "team/members/casey";
    for (method, body) in [
        ("PATCH", &demote),
        ("PATCH", &json!({"revoked":true})),
        ("DELETE", &json!({})),
    ] {
        let reply = team.page(method, path, &cookie, body);
        assert_eq!(reply.status, 409);
        assert!(reply.error().contains("last active administrator"));
    }
    for args in [
        ["user", "role", "casey", "reader"].as_slice(),
        &["grant", "casey", "reader"],
        &["revoke", "casey"],
    ] {
        assert!(team.refused(args, "").contains("last active administrator"));
    }
    assert_eq!(team.me(&cookie).body["role"], "admin");
    // Two administrators cannot both leave at the same moment.
    let done = team.page(
        "PATCH",
        "team/members/drew",
        &cookie,
        &json!({"revoked":false}),
    );
    assert_eq!(done.status, 200);
    let other = team.session("drew");
    let mut statuses = std::thread::scope(|scope| {
        let first = scope.spawn(|| team.page("PATCH", path, &cookie, &demote).status);
        let second = scope.spawn(|| {
            team.page("PATCH", "team/members/drew", &other, &demote)
                .status
        });
        [first.join().unwrap(), second.join().unwrap()]
    });
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 409]);
}

#[test]
fn members_change_their_own_password() {
    let team = Team::started(&[("casey", "admin"), ("bob", "reader")]);
    let (here, elsewhere) = (team.session("bob"), team.session("bob"));
    let change = |cookie: &str, old: &str, new: &str| {
        let body = json!({"current_password":old,"new_password":new});
        team.page("POST", "auth/password", cookie, &body)
    };
    let wrong = change(&here, wrong_password(), other_password());
    assert_eq!(
        (wrong.status, wrong.error()),
        (403, "The current password is incorrect.")
    );
    assert_eq!(change(&here, password(), "short").status, 400);
    assert_eq!(change(&here, password(), password()).status, 400);
    let done = change(&here, password(), other_password());
    assert_eq!(done.status, 200, "{}", done.body);
    let fresh = done.cookie();
    assert_ne!(fresh, here);
    assert_eq!(team.me(&fresh).body["user"], "bob");
    for old in [&here, &elsewhere] {
        assert_eq!(team.me(old).status, 401);
    }
    assert_eq!(team.login("bob", password()).status, 401);
    assert_eq!(team.login("bob", other_password()).status, 200);
    // The host command ends every session too.
    team.ok(&["user", "password", "bob", "--password-stdin"], password());
    assert_eq!(team.me(&fresh).status, 401);
}

#[test]
fn a_token_opens_a_session_that_ends_with_the_token() {
    let mut team = Team::new();
    let token = team.token("bot", "writer");
    team.serve(&[]);
    let reply = team.page("POST", "auth/login", "", &json!({"token":token}));
    assert_eq!(reply.status, 200);
    assert!(!reply.body.to_string().contains(&token));
    let cookie = reply.cookie();
    assert!(!cookie.contains(&token));
    assert_eq!(team.me(&cookie).body["user"], "bot");
    let me = team.bearer("GET", "auth/me", &token, "");
    assert_eq!(me.body["auth"], "token");
    let bad = team.page("POST", "auth/login", "", &json!({"token":"0".repeat(64)}));
    assert_eq!((bad.status, bad.error()), (401, "Invalid team token."));
    let change = json!({"current_password":"","new_password":other_password()});
    assert_eq!(
        team.page("POST", "auth/password", &cookie, &change).status,
        400
    );
    team.token("bot", "writer");
    assert_eq!(team.me(&cookie).status, 401);
}

#[test]
fn a_public_https_address_gets_secure_cookies() {
    let mut team = Team::new();
    team.user("casey", "admin");
    team.serve(&["--public-url", "https://team.example.test/"]);
    let body = json!({"handle":"casey","password":password()}).to_string();
    let ask = |host: &str, origin: &str| {
        team.raw(
            "POST",
            "auth/login",
            &[("Host", host), ("Origin", origin)],
            &body,
        )
    };
    let reply = ask("team.example.test", "https://team.example.test");
    assert_eq!(reply.status, 200);
    assert!(reply.field("set-cookie").unwrap().ends_with("; Secure"));
    assert!(reply.field("strict-transport-security").is_some());
    let local = format!("http://{}", team.host);
    let reply = ask(&team.host, &local);
    assert_eq!(reply.status, 200);
    assert!(!reply.field("set-cookie").unwrap().contains("Secure"));
    assert!(reply.field("strict-transport-security").is_none());
    for (host, origin) in [
        ("team.example.test", "http://team.example.test"),
        ("team.example.test", &local),
        (&team.host, "https://team.example.test"),
        ("other.test", "https://other.test"),
    ] {
        assert_eq!(ask(host, origin).status, 403, "{host} {origin}");
    }
    assert!(
        team.refused(
            &["serve", "--port", "0", "--public-url", "http://a.test"],
            ""
        )
        .contains("https://HOST")
    );
}

/// In a container the service has to accept connections from outside of it. Which addresses a
/// browser may use stays the same.
#[test]
fn a_wider_listener_still_takes_only_its_own_addresses() {
    let mut team = Team::new();
    team.user("casey", "admin");
    team.serve_at(
        &["--listen", "0.0.0.0:0"],
        &["--public-url", "https://team.example.test"],
    );
    let port = team
        .host
        .strip_prefix("127.0.0.1:")
        .expect("the loopback address");
    assert_ne!(port, "0");
    let body = json!({"handle":"casey","password":password()}).to_string();
    let ask = |host: &str, origin: &str| {
        let fields = [("Host", host), ("Origin", origin)];
        team.raw("POST", "auth/login", &fields, &body).status
    };
    assert_eq!(ask(&team.host, &format!("http://{}", team.host)), 200);
    assert_eq!(ask("team.example.test", "https://team.example.test"), 200);
    for host in [
        format!("0.0.0.0:{port}"),
        format!("192.0.2.1:{port}"),
        "127.0.0.1:1".into(),
    ] {
        assert_eq!(ask(&host, &format!("http://{host}")), 403, "{host}");
    }
    for wrong in [
        &["serve", "--listen", "0.0.0.0:0", "--port", "0"][..],
        &["serve", "--listen", "0.0.0.0"],
        &["start", "--listen", "0.0.0.0:0"],
    ] {
        assert!(team.refused(wrong, "").contains("--listen"), "{wrong:?}");
    }
}

/// The team tables exactly as 0.1.5 made them.
fn older(team: &Team, digest: &[u8]) {
    let teams = team.home.path().join("teams");
    // Lyot makes its private folder itself.
    team.ok(&["user", "list"], "");
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(teams.join(format!("builds.sqlite3{suffix}")));
    }
    let path: PathBuf = teams.join("builds.sqlite3");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(include_str!("../src/store/schema.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE members(name TEXT PRIMARY KEY, role TEXT NOT NULL, digest BLOB UNIQUE NOT NULL) STRICT;
        CREATE TABLE proposals(id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT NOT NULL,status TEXT NOT NULL,reviewer TEXT NOT NULL) STRICT;
        CREATE TABLE published(source TEXT NOT NULL,version INTEGER NOT NULL,body TEXT NOT NULL, PRIMARY KEY(source,version)) STRICT;").unwrap();
    db.execute(
        "INSERT INTO members VALUES('Alice','admin',?1)",
        [digest.to_vec()],
    )
    .unwrap();
    drop(db);
    #[cfg(unix)]
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
}

#[test]
fn a_token_only_database_from_an_older_release_opens_and_keeps_its_tokens() {
    use sha2::{Digest, Sha256};
    let mut team = Team::new();
    let token = "ab".repeat(32);
    older(&team, &Sha256::digest(token.as_bytes()));
    // The first programs to open it can come at the same time.
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                let list = team.ok(&["user", "list"], "");
                assert_eq!(list["members"][0]["handle"], "Alice");
                assert_eq!(list["members"][0]["has_token"], true);
                assert_eq!(list["members"][0]["has_password"], false);
            });
        }
    });
    team.serve(&[]);
    let state = team.bearer("GET", "state", &token, "");
    assert_eq!((state.status, &state.body["user"]), (200, &json!("Alice")));
    assert_eq!(team.login("alice", password()).status, 401);
    // A new handle must differ by more than letter case.
    let args = [
        "user",
        "add",
        "alice",
        "--role",
        "reader",
        "--password-stdin",
    ];
    assert!(team.refused(&args, password()).contains("already a member"));
    team.ok(
        &["user", "password", "alice", "--password-stdin"],
        password(),
    );
    assert_eq!(team.login("alice", password()).body["user"], "Alice");
    assert_eq!(team.bearer("GET", "state", &token, "").status, 200);
    // What an older server reads is still there, and a revoked token stays refused by it.
    let db = team.database();
    let known = |db: &Connection| -> i64 {
        db.query_row(
            "SELECT count(*) FROM members WHERE digest=?1",
            [Sha256::digest(token.as_bytes()).to_vec()],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(known(&db), 1);
    team.user("casey", "admin");
    team.ok(&["revoke", "Alice"], "");
    assert_eq!(known(&db), 0);
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 1);
}

#[test]
fn host_commands_never_take_or_show_a_password() {
    let team = Team::new();
    let plain = "visible-secret-1";
    let refused = team.refused(&["user", "add", "bob", "--role", "reader", plain], "");
    assert!(!refused.contains(plain) && refused.contains("never an argument"));
    // Without a terminal it does not wait for an answer.
    let refused = team.refused(&["user", "add", "bob", "--role", "reader"], "");
    assert!(refused.contains("--password-stdin"), "{refused}");
    let args = ["user", "add", "bob", "--role", "reader", "--password-stdin"];
    assert!(team.refused(&args, "short\n").contains("at least 10"));
    let done = team.run(
        &[&["team"], args.as_slice()].concat(),
        &format!("{plain}\n"),
    );
    let out = String::from_utf8([done.stdout, done.stderr].concat()).unwrap();
    assert_eq!(out, "Added bob · reader · builds\n");
    assert!(team.refused(&args, plain).contains("already a member"));
    team.token("robot", "writer");
    team.ok(&["user", "role", "robot", "reader"], "");
    let listed = team.run(&["team", "user", "list"], "");
    assert_eq!(
        String::from_utf8(listed.stdout).unwrap(),
        "HANDLE  ROLE      STATUS   SIGNS IN WITH\n\
         bob     reader    active   password\n\
         robot   reader    active   CLI token\n"
    );
    // The hash is in the database and the password is not.
    let hash: String = team
        .database()
        .query_row(
            "SELECT password_hash FROM members WHERE name='bob'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(hash.starts_with("$argon2id$"));
    for file in std::fs::read_dir(team.home.path().join("teams")).unwrap() {
        let data = std::fs::read(file.unwrap().path()).unwrap();
        assert!(!data.windows(plain.len()).any(|w| w == plain.as_bytes()));
    }
}

/// The names of the copies that an update made, and of unfinished ones.
fn copies(team: &Team) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(team.home.path().join("teams"))
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.contains('@'))
        .collect();
    names.sort();
    names
}

#[test]
fn an_older_database_is_copied_once_before_the_update() {
    const COPY: &str = "builds@before-passwords.sqlite3";
    let columns = |db: &Connection| -> i64 {
        db.query_row(
            "SELECT count(*) FROM pragma_table_info('members')",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    let team = Team::new();
    older(&team, &[7; 32]);
    let teams = team.home.path().join("teams");
    // A program that was stopped halfway left this.
    std::fs::write(teams.join("builds@before-passwords.partial"), "SQLite").unwrap();
    let told: usize = std::thread::scope(|scope| {
        let all: Vec<_> = (0..6)
            .map(|_| scope.spawn(|| team.run(&["team", "user", "list"], "")))
            .collect();
        all.into_iter()
            .map(|one| {
                let done = one.join().unwrap();
                let error = String::from_utf8(done.stderr).unwrap();
                assert!(done.status.success(), "{error}");
                error.matches(COPY).count()
            })
            .sum()
    });
    assert_eq!((told, copies(&team)), (1, vec![COPY.to_owned()]));
    assert_eq!(columns(&team.database()), 7);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = teams.join(COPY).metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o600);
    }
    let copy = Connection::open(teams.join(COPY)).unwrap();
    assert_eq!(columns(&copy), 3);
    let kept: (String, String, Vec<u8>, i64, String) = copy
        .query_row(
            "SELECT name,role,digest,application_id,integrity_check
             FROM members,pragma_application_id,pragma_integrity_check",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    let digest = vec![7; 32];
    let app = 1_179_332_657;
    assert_eq!(
        kept,
        ("Alice".into(), "admin".into(), digest, app, "ok".into())
    );
    drop(copy);
    // Later changes and starts leave the copy alone.
    let before = std::fs::read(teams.join(COPY)).unwrap();
    team.user("casey", "admin");
    assert_eq!(copies(&team), [COPY]);
    assert_eq!(std::fs::read(teams.join(COPY)).unwrap(), before);
    // Go back to the copy as docs/team.md describes, then update again.
    for suffix in ["", "-wal", "-shm"] {
        let name = format!("builds.sqlite3{suffix}");
        let _ = std::fs::rename(teams.join(&name), teams.join(format!("later-{name}")));
    }
    std::fs::copy(teams.join(COPY), teams.join("builds.sqlite3")).unwrap();
    let list = team.ok(&["user", "list"], "");
    assert_eq!(list["members"].as_array().unwrap().len(), 1);
    assert_eq!(copies(&team), ["builds@before-passwords-2.sqlite3", COPY]);
    assert_eq!(std::fs::read(teams.join(COPY)).unwrap(), before);
}

#[test]
fn without_a_copy_nothing_changes_and_a_new_project_needs_none() {
    let team = Team::new();
    team.user("casey", "admin");
    assert!(copies(&team).is_empty());
    let team = Team::new();
    older(&team, &[7; 32]);
    // Something of the same name is in the way.
    let part = team
        .home
        .path()
        .join("teams/builds@before-passwords.partial");
    std::fs::create_dir(&part).unwrap();
    let error = team.refused(&["user", "list"], "");
    assert!(error.contains("Nothing changed"), "{error}");
    let changed: bool = team
        .database()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('members') WHERE name='password_hash')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!changed);
    std::fs::remove_dir(&part).unwrap();
    team.ok(&["user", "list"], "");
    assert_eq!(copies(&team), ["builds@before-passwords.sqlite3"]);
}
