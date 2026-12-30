//! The shared dashboard accepts a session cookie from the console or a bearer
//! token from the CLI. Its request handlers never receive a local workspace,
//! command or history identifier.
use crate::{
    auth::{self, Limiter},
    daemon::Claim,
    server::guard::Peer,
    store::{self, Caller, Change, Credential, Opened, Store, Target, password},
};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode as Status},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    io::Write,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};
/// One address of this service, as browsers name it.
struct Site {
    host: String,
    origin: String,
    secure: bool,
}
struct Team {
    project: String,
    project_id: String,
    sites: Vec<Site>,
    cookie: String,
    slots: Arc<tokio::sync::Semaphore>,
    /// Each password check takes 19 MiB and one processor for a while.
    hashers: Arc<tokio::sync::Semaphore>,
    limiter: Limiter,
    /// The random name of a service in the background.
    instance: Option<String>,
}
/// With a claim it serves in the background, and `team stop` can end it.
///
/// The address only says where connections may come from. Whatever it is, browsers have to use
/// the loopback address of this port or the public one, so a container needs its port published
/// under the same number.
pub(super) fn serve(
    project: &str,
    address: SocketAddr,
    public: Option<&str>,
    claim: Option<Claim>,
) -> Result<(), String> {
    let public = public.map(auth::public_host).transpose()?;
    // Each request opens its own connection. Without this one, the last of them
    // to close would write back and delete the log after every request.
    let open = Store::team(project)?;
    let project_id = open.project_id()?;
    if crate::server::team_asset("index.html").is_none()
        || crate::server::team_asset("app.js").is_none()
    {
        return Err("Team console assets missing. Rebuild the executable.".into());
    }
    password::prepare()?;
    let served = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|_| "Cannot start runtime.")?
        .block_on(async {
            let socket = tokio::net::TcpListener::bind(address)
                .await
                .map_err(|e| format!("Cannot listen on the selected team port: {e}."))?;
            let port = socket
                .local_addr()
                .map_err(|_| "Cannot read team port.")?
                .port();
            let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
            let shutdown = lyot::os::shutdown().map_err(|_| "Cannot handle shutdown.")?;
            let asked = claim.as_ref().map(Claim::asked);
            let shutdown = async move {
                match asked {
                    Some(asked) => tokio::select! { () = shutdown => {}, () = asked => {} },
                    None => shutdown.await,
                }
            };
            if let Some(claim) = &claim {
                claim.ready(addr.port(), &project_id, public.as_deref())?;
            } else {
                println!("http://{addr}/");
                std::io::stdout()
                    .flush()
                    .map_err(|_| "Cannot print team address.")?;
            }
            let mut sites = vec![Site {
                host: addr.to_string(),
                origin: format!("http://{addr}"),
                secure: false,
            }];
            sites.extend(public.map(|host| Site {
                origin: format!("https://{host}"),
                host,
                secure: true,
            }));
            let app = Router::new().fallback(route).with_state(Arc::new(Team {
                project: project.to_owned(),
                project_id,
                sites,
                cookie: format!("lyot_team_{}", addr.port()),
                slots: Arc::new(tokio::sync::Semaphore::new(4)),
                hashers: Arc::new(tokio::sync::Semaphore::new(2)),
                limiter: Limiter::default(),
                instance: claim.as_ref().map(|claim| claim.instance.clone()),
            }));
            crate::server::guard::serve(socket, app, shutdown)
                .await
                .map_err(|_| "Cannot serve team API.".to_owned())
        });
    drop(open);
    // Only now may another service or a copy of the files take over.
    drop(claim);
    served
}

/// A request that was not carried out, and when to try again.
struct Refusal {
    status: Status,
    error: String,
    after: Option<u64>,
}
fn fail(status: Status, error: &str) -> Refusal {
    Refusal {
        status,
        error: error.to_owned(),
        after: (status == Status::TOO_MANY_REQUESTS).then_some(1),
    }
}
impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let mut response = (self.status, Json(json!({"error":self.error}))).into_response();
        if let Some(seconds) = self.after {
            response
                .headers_mut()
                .insert("retry-after", HeaderValue::from(seconds));
        }
        response
    }
}
fn throttled(seconds: u64) -> Refusal {
    let unit = if seconds == 1 { "second" } else { "seconds" };
    Refusal {
        status: Status::TOO_MANY_REQUESTS,
        error: format!("Too many sign-in attempts. Try again in {seconds} {unit}."),
        after: Some(seconds),
    }
}
/// What the store said, as a status.
fn refused(error: &str) -> Refusal {
    let status = match error {
        store::BAD_TOKEN | store::SIGNED_OUT => Status::UNAUTHORIZED,
        store::DENIED | store::WRONG_PASSWORD | "Separate reviewer required." => Status::FORBIDDEN,
        // Like an exhausted worker pool, a temporary database lock is
        // retryable on the next watch interval.
        _ if error.starts_with("Storage is busy.")
            || error.starts_with("Storage setup is busy.") =>
        {
            Status::TOO_MANY_REQUESTS
        }
        store::NO_MEMBER | "Proposal not found." => Status::NOT_FOUND,
        store::LAST_ADMIN | store::REVOKED | store::EXISTS => Status::CONFLICT,
        _ if error.contains("conflict") => Status::CONFLICT,
        _ => Status::BAD_REQUEST,
    };
    fail(status, error)
}

async fn route(State(team): State<Arc<Team>>, req: Request) -> Response {
    let site = team
        .sites
        .iter()
        .find(|site| site.host == single(req.headers(), "host"));
    let secure = site.is_some_and(|site| site.secure);
    let origin = site.map(|site| site.origin.clone());
    let mut r = handle(&team, origin.as_deref(), secure, req)
        .await
        .unwrap_or_else(IntoResponse::into_response);
    for (key, v) in [
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "no-referrer"),
        (
            "permissions-policy",
            "camera=(), microphone=(), geolocation=(), usb=()",
        ),
        ("cross-origin-resource-policy", "same-origin"),
        ("cross-origin-opener-policy", "same-origin"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'",
        ),
    ] {
        r.headers_mut().insert(key, HeaderValue::from_static(v));
    }
    if secure {
        r.headers_mut().insert(
            "strict-transport-security",
            HeaderValue::from_static("max-age=31536000"),
        );
    }
    r
}
/// These fields must each have a single unambiguous value. Optional fields
/// are checked with contains_key so duplicates cannot look like an omission.
fn single<'a>(h: &'a HeaderMap, k: &str) -> &'a str {
    let mut values = h.get_all(k).iter();
    match (values.next(), values.next()) {
        (Some(v), None) => v.to_str().unwrap_or_default(),
        _ => "",
    }
}
/// Run storage work on a thread of its own, in turn. Checking a password has a
/// smaller limit than other work, so that sign-ins cannot starve the API.
async fn work<T: Send + 'static>(
    team: &Arc<Team>,
    hashing: bool,
    f: impl FnOnce(&Store, &Team) -> Result<T, String> + Send + 'static,
) -> Result<T, Refusal> {
    let (seats, patience) = if hashing {
        (&team.hashers, 3)
    } else {
        (&team.slots, 4)
    };
    // Requests wait their turn, first come first served, so a burst of
    // clients is answered in order and not refused.
    let Ok(Ok(seat)) = tokio::time::timeout(
        Duration::from_secs(patience),
        Arc::clone(seats).acquire_owned(),
    )
    .await
    else {
        return Err(if hashing {
            Refusal {
                status: Status::SERVICE_UNAVAILABLE,
                error: "Sign-in is busy. Try again in a moment.".into(),
                after: Some(2),
            }
        } else {
            fail(Status::TOO_MANY_REQUESTS, "Service busy.")
        });
    };
    let team = Arc::clone(team);
    tokio::task::spawn_blocking(move || {
        // The thread keeps its seat even when the client has gone.
        let _seat = seat;
        let db = Store::team(&team.project)?;
        if db.project_id()? != team.project_id {
            return Err("Team database changed. Restart the service.".into());
        }
        f(&db, &team)
    })
    .await
    .map_err(|_| fail(Status::INTERNAL_SERVER_ERROR, "Could not finish request."))?
    .map_err(|e| refused(&e))
}
fn with_cookie(mut response: Response, cookie: &str) -> Response {
    if let Ok(value) = HeaderValue::from_str(cookie) {
        response.headers_mut().insert("set-cookie", value);
    }
    response
}
fn signed_in(team: &Team, opened: &Opened, secure: bool) -> Response {
    let body = json!({"user":opened.who.user,"role":opened.who.role,
        "project":team.project,"project_id":team.project_id});
    with_cookie(
        Json(body).into_response(),
        &auth::cookie(&team.cookie, &opened.secret, store::SESSION_SECONDS, secure),
    )
}

async fn sign_in(
    team: &Arc<Team>,
    peer: IpAddr,
    secure: bool,
    bytes: &[u8],
) -> Result<Response, Refusal> {
    const WRONG: &str = "Invalid handle or password.";
    let form: auth::SignIn = auth::parse(bytes).map_err(|e| fail(Status::BAD_REQUEST, &e))?;
    let now = Instant::now();
    let (attempt, opened) = match form {
        auth::SignIn {
            handle: None,
            password: None,
            token: Some(token),
        } => {
            let attempt = team.limiter.begin(None, peer, now).map_err(throttled)?;
            let opened = if auth::hex(&token) {
                work(team, false, move |db, _| db.exchange(&token)).await
            } else {
                Err(fail(Status::UNAUTHORIZED, store::BAD_TOKEN))
            };
            (attempt, opened)
        }
        auth::SignIn {
            handle: Some(handle),
            password: Some(text),
            token: None,
        } => {
            let attempt = team
                .limiter
                .begin(Some(&handle), peer, now)
                .map_err(throttled)?;
            let opened = if text.len() > password::LONGEST {
                Err(fail(Status::UNAUTHORIZED, WRONG))
            } else {
                work(team, true, move |db, _| db.sign_in(&handle, &text))
                    .await
                    .and_then(|found| found.ok_or_else(|| fail(Status::UNAUTHORIZED, WRONG)))
            };
            (attempt, opened)
        }
        _ => {
            return Err(fail(
                Status::BAD_REQUEST,
                "Send a handle and a password, or a token.",
            ));
        }
    };
    match &opened {
        Ok(_) => team.limiter.succeed(&attempt),
        Err(e) if e.status != Status::UNAUTHORIZED => team.limiter.forget(&attempt),
        Err(_) => {}
    }
    Ok(signed_in(team, &opened?, secure))
}
async fn change_password(
    team: &Arc<Team>,
    peer: IpAddr,
    secure: bool,
    caller: Caller,
    bytes: &[u8],
) -> Result<Response, Refusal> {
    let form: auth::NewPassword = auth::parse(bytes).map_err(|e| fail(Status::BAD_REQUEST, &e))?;
    let (who, caller) = work(team, false, move |db, _| Ok((db.whoami(&caller)?, caller))).await?;
    // Whoever finds an open browser must not guess the password there either.
    let attempt = team
        .limiter
        .begin(Some(&who.user), peer, Instant::now())
        .map_err(throttled)?;
    let changed = work(team, true, move |db, _| {
        db.change_password(&caller, &form.current_password, &form.new_password)
    })
    .await;
    match &changed {
        Ok(_) => team.limiter.succeed(&attempt),
        Err(e) if e.error != store::WRONG_PASSWORD => team.limiter.forget(&attempt),
        Err(_) => {}
    }
    Ok(match changed? {
        Some(opened) => signed_in(team, &opened, secure),
        None => Json(
            json!({"user":who.user,"role":who.role,"project":team.project,
            "project_id":team.project_id}),
        )
        .into_response(),
    })
}
async fn change_member(
    team: &Arc<Team>,
    caller: Caller,
    handle: String,
    target: Target,
    text: Option<String>,
    mut change: Change,
) -> Result<Response, Refusal> {
    let changed = work(team, text.is_some(), move |db, _| {
        if let Some(text) = text {
            // Only an administrator may ask for this slow work.
            db.check_administrator(&caller)?;
            change.password = Some(password::hash(&text)?);
        }
        db.change_member(Some(&caller), &handle, target, &change)
    })
    .await?;
    let mut body = json!({"ok":true,"member":changed.member});
    if let Some(token) = changed.token {
        body["token"] = json!(token);
    }
    Ok(Json(body).into_response())
}

async fn handle(
    team: &Arc<Team>,
    origin: Option<&str>,
    secure: bool,
    req: Request,
) -> Result<Response, Refusal> {
    let h = req.headers();
    let header = |k: &str| single(h, k);
    let Some(origin) = origin.filter(|site| !h.contains_key("origin") || header("origin") == *site)
    else {
        return Err(fail(Status::FORBIDDEN, "Use the team console origin."));
    };
    let path = req.uri().path();
    if req.uri().query().is_some() {
        return Err(fail(
            Status::BAD_REQUEST,
            "Query parameters are unsupported.",
        ));
    }
    let get = req.method() == Method::GET;
    let Some(route) = path.strip_prefix("/api/") else {
        if !get && req.method() != Method::HEAD {
            return Err(fail(Status::METHOD_NOT_ALLOWED, "Use GET."));
        }
        if path == "/healthz" {
            let mut body = json!({"status":"ok","service":"lyot-team"});
            if let Some(name) = &team.instance {
                body["instance"] = json!(name);
            }
            return Ok(Json(body).into_response());
        }
        let file = if path == "/" {
            "index.html"
        } else {
            path.trim_start_matches('/')
        };
        if let Some((mime, data)) = crate::server::team_asset(file) {
            return Ok(([("Content-Type", mime)], Body::from(data)).into_response());
        }
        return Err(fail(Status::NOT_FOUND, "Page not found."));
    };
    let session = auth::session(header("cookie"), &team.cookie).map(str::to_owned);
    if get && route == "identity" {
        // Whether a cookie came along, not whether it is still valid. The
        // console asks auth/me only then.
        return Ok(
            Json(json!({"project":team.project,"project_id":team.project_id,
            "session":session.is_some()}))
            .into_response(),
        );
    }
    // During a rolling upgrade a caller can send either generation of
    // identity headers or matching pairs. Reject duplicates or disagreement.
    let paired = |current: &str, previous: &str| {
        let a = h.contains_key(current).then(|| header(current));
        let b = h.contains_key(previous).then(|| header(previous));
        if a.is_some() && b.is_some() && a != b {
            Some("")
        } else {
            a.or(b)
        }
    };
    if paired("x-lyot-project-id", "x-fieldkeep-project-id").is_some_and(|id| id != team.project_id)
    {
        return Err(fail(Status::FORBIDDEN, "Team project identity mismatch."));
    }
    let expected = paired("x-lyot-user", "x-fieldkeep-user").map(str::to_owned);
    let member = route.strip_prefix("team/members/").map(str::to_owned);
    let route = if member.is_some() {
        "team/member"
    } else {
        route
    };
    let methods: &[Method] = match route {
        "state" | "published" | "auth/me" => &[Method::GET],
        "review" | "rollback" | "propose" | "fetch" | "catalog" | "usage" | "trend" | "report"
        | "auth/login" | "auth/logout" | "auth/password" => &[Method::POST],
        "team/members" => &[Method::GET, Method::POST],
        "team/member" if member.is_some() => &[Method::PATCH, Method::DELETE],
        _ => return Err(fail(Status::NOT_FOUND, "Unknown operation.")),
    };
    let method = req.method().clone();
    if !methods.contains(&method) {
        return Err(fail(Status::METHOD_NOT_ALLOWED, "Invalid method."));
    }
    if matches!(method, Method::POST | Method::PATCH)
        && header("content-type").split(';').next() != Some("application/json")
    {
        return Err(fail(
            Status::UNSUPPORTED_MEDIA_TYPE,
            "Use application/json.",
        ));
    }
    // A browser adds the cookie to requests from other pages on this computer
    // too. It names the page only in Origin, so a change needs that field.
    let same_origin = !header("origin").is_empty() && header("origin") == origin;
    let entry = matches!(route, "auth/login" | "auth/logout");
    if entry && !same_origin {
        return Err(fail(Status::FORBIDDEN, "Use the team console origin."));
    }
    let credential = if entry {
        None
    } else if h.contains_key("authorization") {
        let token = header("authorization")
            .strip_prefix("Bearer ")
            .filter(|s| auth::hex(s))
            .ok_or_else(|| fail(Status::UNAUTHORIZED, store::BAD_TOKEN))?;
        Some(Credential::Token(token.to_owned()))
    } else if let Some(session) = session.clone() {
        if !get && !same_origin {
            return Err(fail(Status::FORBIDDEN, "Use the team console origin."));
        }
        Some(Credential::Session(session))
    } else {
        return Err(fail(Status::UNAUTHORIZED, store::BAD_TOKEN));
    };
    if paired("x-lyot-project", "x-fieldkeep-project").is_some_and(|name| name != team.project) {
        return Err(fail(Status::FORBIDDEN, "Check LYOT_PROJECT."));
    }
    let peer = req
        .extensions()
        .get::<ConnectInfo<Peer>>()
        .map_or(Ipv4Addr::LOCALHOST.into(), |info| info.0.0.ip());
    let route = route.to_owned();
    // Read the request before taking a slot. The token is not checked yet, so
    // a stranger who sends no body must not hold one.
    let Ok(Ok(bytes)) =
        tokio::time::timeout(Duration::from_secs(4), to_bytes(req.into_body(), 16384)).await
    else {
        return Err(fail(
            Status::PAYLOAD_TOO_LARGE,
            "Request too large or slow.",
        ));
    };
    let expired = auth::cookie(&team.cookie, "", 0, secure);
    let Some(credential) = credential else {
        if route == "auth/login" {
            return sign_in(team, peer, secure, &bytes).await;
        }
        if let Some(session) = session {
            work(team, false, move |db, _| db.sign_out(&session)).await?;
        }
        return Ok(with_cookie(
            Json(json!({"ok":true})).into_response(),
            &expired,
        ));
    };
    let caller = Caller {
        credential,
        expected,
    };
    let invalid = |e: String| fail(Status::BAD_REQUEST, &e);
    match (route.as_str(), member) {
        ("auth/me", _) => {
            let kind = match caller.credential {
                Credential::Session(_) => "session",
                Credential::Token(_) => "token",
            };
            let found = work(team, false, move |db, _| db.whoami(&caller)).await;
            match found {
                Ok(who) => Ok(Json(json!({"user":who.user,"role":who.role,"auth":kind,
                    "project":team.project,"project_id":team.project_id}))
                .into_response()),
                // Forget a session that has ended, so that the browser stops sending it.
                Err(e) if kind == "session" && e.status == Status::UNAUTHORIZED => {
                    Ok(with_cookie(e.into_response(), &expired))
                }
                Err(e) => Err(e),
            }
        }
        ("auth/password", _) => change_password(team, peer, secure, caller, &bytes).await,
        ("team/members", _) if get => {
            let body: Value = work(team, false, move |db, team| {
                db.roster(&team.project, &caller)
            })
            .await?;
            Ok(Json(body).into_response())
        }
        ("team/members", _) => {
            let form: auth::Add = auth::parse(&bytes).map_err(invalid)?;
            let change = Change {
                role: Some(form.role),
                issue_token: form.issue_token,
                ..Change::default()
            };
            change_member(
                team,
                caller,
                form.handle,
                Target::Any,
                form.password,
                change,
            )
            .await
        }
        ("team/member", Some(handle)) => {
            let (text, change) = if method == Method::DELETE {
                let change = Change {
                    revoked: Some(true),
                    ..Change::default()
                };
                (None, change)
            } else {
                let form: auth::Edit = auth::parse(&bytes).map_err(invalid)?;
                if form.role.is_none()
                    && form.password.is_none()
                    && form.revoked.is_none()
                    && !form.rotate_token
                {
                    return Err(fail(Status::BAD_REQUEST, "Name at least one change."));
                }
                let change = Change {
                    role: form.role,
                    password: None,
                    issue_token: form.rotate_token,
                    revoked: form.revoked,
                };
                (form.password, change)
            };
            change_member(team, caller, handle, Target::Existing, text, change).await
        }
        _ => {
            let body = work(team, false, move |db, team| {
                db.team_request(&team.project, &caller, &route, &bytes)
            })
            .await?;
            Ok(Json(body).into_response())
        }
    }
}
