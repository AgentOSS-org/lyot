//! The shared dashboard uses bearer credentials. Its request
//! handlers never receive a local workspace, command or history identifier.
use crate::store::Store;
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode as Status},
    response::{IntoResponse, Response},
};
use serde_json::json;
use std::{io::Write, sync::Arc, time::Duration};
struct Team {
    project: String,
    project_id: String,
    host: String,
    slots: Arc<tokio::sync::Semaphore>,
}
pub(super) fn serve(project: &str, port: u16) -> Result<(), String> {
    // Each request opens its own connection. Without this one, the last of them
    // to close would write back and delete the log after every request.
    let open = Store::team(project)?;
    let project_id = open.project_id()?;
    if crate::server::team_asset("index.html").is_none()
        || crate::server::team_asset("app.js").is_none()
    {
        return Err("Team console assets missing. Rebuild the executable.".into());
    }
    let served = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|_| "Cannot start runtime.")?
        .block_on(async {
            let socket = tokio::net::TcpListener::bind(("127.0.0.1", port))
                .await
                .map_err(|e| format!("Cannot listen on the selected team port: {e}."))?;
            let host = socket
                .local_addr()
                .map_err(|_| "Cannot read team port.")?
                .to_string();
            let shutdown = lyot::os::shutdown().map_err(|_| "Cannot handle shutdown.")?;
            println!("http://{host}/");
            std::io::stdout()
                .flush()
                .map_err(|_| "Cannot print team address.")?;
            let app = Router::new().fallback(route).with_state(Arc::new(Team {
                project: project.to_owned(),
                project_id,
                host,
                slots: Arc::new(tokio::sync::Semaphore::new(4)),
            }));
            crate::server::guard::serve(socket, app, shutdown)
                .await
                .map_err(|_| "Cannot serve team API.".to_owned())
        });
    drop(open);
    served
}
fn fail(status: Status, error: &str) -> Response {
    let mut response = (status, Json(json!({"error":error}))).into_response();
    if status == Status::TOO_MANY_REQUESTS {
        response
            .headers_mut()
            .insert("retry-after", HeaderValue::from_static("1"));
    }
    response
}
async fn route(State(team): State<Arc<Team>>, req: Request) -> Response {
    let mut r = handle(team, req).await;
    for (key, v) in [
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-resource-policy", "same-origin"),
        ("cross-origin-opener-policy", "same-origin"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'",
        ),
    ] {
        r.headers_mut().insert(key, HeaderValue::from_static(v));
    }
    r
}
async fn handle(team: Arc<Team>, req: Request) -> Response {
    let h = req.headers();
    // These fields must each have a single unambiguous value. Optional fields
    // are checked with contains_key so duplicates cannot look like an omission.
    let header = |k: &str| {
        let mut values = h.get_all(k).iter();
        match (values.next(), values.next()) {
            (Some(v), None) => v.to_str().unwrap_or_default(),
            _ => "",
        }
    };
    if header("host") != team.host
        || h.contains_key("origin") && header("origin") != format!("http://{}", team.host)
    {
        return fail(Status::FORBIDDEN, "Use the team console origin.");
    }
    let path = req.uri().path();
    if req.uri().query().is_some() {
        return fail(Status::BAD_REQUEST, "Query parameters are unsupported.");
    }
    let get = req.method() == Method::GET;
    let Some(route) = path.strip_prefix("/api/") else {
        if !get && req.method() != Method::HEAD {
            return fail(Status::METHOD_NOT_ALLOWED, "Use GET.");
        }
        if path == "/healthz" {
            return Json(json!({"status":"ok","service":"lyot-team"})).into_response();
        }
        let file = if path == "/" {
            "index.html"
        } else {
            path.trim_start_matches('/')
        };
        if let Some((mime, data)) = crate::server::team_asset(file) {
            return ([("Content-Type", mime)], Body::from(data)).into_response();
        }
        return fail(Status::NOT_FOUND, "Page not found.");
    };
    if get && route == "identity" {
        return Json(json!({"project":team.project,"project_id":team.project_id})).into_response();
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
        return fail(Status::FORBIDDEN, "Team project identity mismatch.");
    }
    let expected_user = paired("x-lyot-user", "x-fieldkeep-user").map(str::to_owned);
    if !matches!(
        route,
        "state"
            | "published"
            | "review"
            | "rollback"
            | "propose"
            | "fetch"
            | "catalog"
            | "usage"
            | "trend"
            | "report"
    ) {
        return fail(Status::NOT_FOUND, "Unknown operation.");
    }
    let read = matches!(route, "state" | "published");
    if (read && !get) || (!read && req.method() != Method::POST) {
        return fail(Status::METHOD_NOT_ALLOWED, "Invalid method.");
    }
    if !read && header("content-type").split(';').next() != Some("application/json") {
        return fail(Status::UNSUPPORTED_MEDIA_TYPE, "Use application/json.");
    }
    let Some(token) = header("authorization")
        .strip_prefix("Bearer ")
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    else {
        return fail(Status::UNAUTHORIZED, "Invalid team token.");
    };
    if paired("x-lyot-project", "x-fieldkeep-project").is_some_and(|name| name != team.project) {
        return fail(Status::FORBIDDEN, "Check LYOT_PROJECT.");
    }
    let token = token.to_string();
    let route = route.to_string();
    // Read the request before taking a slot. The token is not checked yet, so
    // a stranger who sends no body must not hold one.
    let Ok(Ok(bytes)) =
        tokio::time::timeout(Duration::from_secs(4), to_bytes(req.into_body(), 16384)).await
    else {
        return fail(Status::PAYLOAD_TOO_LARGE, "Request too large or slow.");
    };
    // Requests wait their turn, first come first served, so a burst of
    // clients is answered in order and not refused.
    let Ok(Ok(slot)) = tokio::time::timeout(
        Duration::from_secs(4),
        Arc::clone(&team.slots).acquire_owned(),
    )
    .await
    else {
        return fail(Status::TOO_MANY_REQUESTS, "Service busy.");
    };
    match tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let db = Store::team(&team.project)?;
        if db.project_id()? != team.project_id {
            return Err("Team database changed. Restart the service.".into());
        }
        db.team_request(
            &team.project,
            &token,
            expected_user.as_deref(),
            &route,
            &bytes,
        )
    })
    .await
    {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => fail(
            match e.as_str() {
                "Invalid team token." => Status::UNAUTHORIZED,
                "Permission denied." | "Separate reviewer required." => Status::FORBIDDEN,
                // Like an exhausted worker pool, a temporary database lock is
                // retryable on the next watch interval.
                _ if e.starts_with("Storage is busy.")
                    || e.starts_with("Storage setup is busy.") =>
                {
                    Status::TOO_MANY_REQUESTS
                }
                "Proposal not found." => Status::NOT_FOUND,
                _ if e.contains("conflict") => Status::CONFLICT,
                _ => Status::BAD_REQUEST,
            },
            &e,
        ),
        Err(_) => fail(Status::INTERNAL_SERVER_ERROR, "Could not finish request."),
    }
}
