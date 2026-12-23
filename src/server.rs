//! Optional foreground loopback server. No generic command execution route.
use crate::store::Store;
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode as Status, header},
    response::{IntoResponse, Redirect, Response},
};
use rand::{RngCore, rngs::OsRng};
use serde_json::json;
use std::{
    io::{self, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

include!(concat!(env!("OUT_DIR"), "/assets.rs"));
pub fn ready() -> bool {
    team_asset("index.html").is_some()
}
mod interest;
struct Session {
    mailbox: interest::Mailbox,
    workspace: String,
    host: String,
    origin: String,
    website: bool,
    key: String,
    cookie: String,
    claimed: AtomicBool,
    start: Instant,
    slots: Arc<tokio::sync::Semaphore>,
}
fn random() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
pub fn serve(workspace: &str, port: u16, website: bool) -> Result<(), String> {
    if !website {
        if !ready() {
            return Err(
                "Console assets missing. Rebuild the server from a complete checkout.".into(),
            );
        }
        Store::open(workspace)?;
    } else if site("index.html").is_none() {
        return Err("Build the local site before starting its preview.".into());
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|_| "Could not start local server.")?;
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .map_err(|_| "Cannot listen. Try --port 0 for an available port.")?;
        let addr = listener
            .local_addr()
            .map_err(|_| "Cannot read local address.")?;
        let origin = format!("http://{addr}");
        let key = random();
        let url = if website {
            format!("{origin}/")
        } else {
            format!("{origin}/#key={key}")
        };
        let state = Arc::new(Session {
            mailbox: interest::Mailbox::default(),
            workspace: workspace.into(),
            host: addr.to_string(),
            origin,
            website,
            key,
            cookie: format!("lyot_{}={}", addr.port(), random()),
            claimed: AtomicBool::new(false),
            start: Instant::now(),
            slots: Arc::new(tokio::sync::Semaphore::new(4)),
        });
        let app = Router::new().fallback(route).with_state(state);
        println!("{url}");
        io::stdout()
            .flush()
            .map_err(|_| "Could not print the local link.")?;
        eprintln!(
            "{}",
            if website {
                "Local preview only. Stop with Ctrl+C."
            } else {
                "Open the full private link, including #key=…, in your browser within 5 minutes. Stop with Ctrl+C."
            }
        );
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .map_err(|_| "Cannot monitor shutdown.")?;
        let shutdown = async move {
            tokio::select! {_ = term.recv()=>{},_ = tokio::signal::ctrl_c()=>{}}
        };
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown)
            .await
            .map_err(|_| "Could not listen on loopback.".to_owned())
    })
}
fn rejected(status: Status, message: &str) -> Response {
    let code = match status {
        Status::UNAUTHORIZED | Status::FORBIDDEN => "E_AUTH",
        Status::CONFLICT => "E_CONFLICT",
        Status::NOT_FOUND => "E_ABSENT",
        Status::TOO_MANY_REQUESTS => "E_BUSY",
        _ => "E_INVALID",
    };
    (
        status,
        Json(json!({"error":{"code":code,"message":message,"hint":""}})),
    )
        .into_response()
}
fn matches(value: &str, expected: &str) -> bool {
    bool::from(value.as_bytes().ct_eq(expected.as_bytes()))
}
fn header_value<'a>(h: &'a HeaderMap, k: &str) -> &'a str {
    h.get(k).and_then(|v| v.to_str().ok()).unwrap_or_default()
}
async fn route(State(s): State<Arc<Session>>, req: Request) -> Response {
    let mut response = handle(&s, req).await;
    response
        .headers_mut()
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    for (key, v) in [
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'; object-src 'none'",
        ),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        (
            "referrer-policy",
            if s.website {
                "strict-origin-when-cross-origin"
            } else {
                "no-referrer"
            },
        ),
        (
            "permissions-policy",
            "camera=(), microphone=(), geolocation=(), usb=()",
        ),
        ("cross-origin-resource-policy", "same-origin"),
        ("cross-origin-opener-policy", "same-origin"),
    ] {
        response
            .headers_mut()
            .insert(key, HeaderValue::from_static(v));
    }
    response
}
async fn handle(s: &Session, req: Request) -> Response {
    let h = req.headers();
    let path = req.uri().path();
    let host = header_value(h, "host");
    if host != s.host {
        // Only canonicalize navigation to this listener. API requests always
        // require the exact numeric host and origin, even on loopback.
        if req.method() == Method::GET
            && req.uri().query().is_none()
            && (path == "/" || (s.website && matches!(path, "/docs" | "/privacy" | "/security")))
            && host.strip_prefix("localhost:") == s.host.strip_prefix("127.0.0.1:")
        {
            return Redirect::temporary(&format!("{}{path}", s.origin)).into_response();
        }
        return rejected(Status::FORBIDDEN, "Use the local address printed by Lyot.");
    }
    if !s.website && path == "/api/identity" && req.method() == Method::GET {
        return Json(json!({"local":true})).into_response();
    }
    if s.website && path.starts_with("/api/interest") {
        return interest::handle(s, req).await;
    }
    if !s.website
        && let Some(action) = path.strip_prefix("/api/")
    {
        if req.method() != Method::POST
            || header_value(h, "origin") != s.origin
            || header_value(h, "x-lyot") != "1"
            || header_value(h, "content-type").split(';').next() != Some("application/json")
        {
            return rejected(
                Status::FORBIDDEN,
                "Only same-origin dashboard requests are accepted.",
            );
        }
        // URL fragments stay in the browser. Fetching the page, including
        // link previews and prefetches, never redeems the startup credential.
        if action == "session" {
            let key = header_value(h, "x-lyot-key");
            if !matches(key, &s.key)
                || s.start.elapsed() > Duration::from_secs(300)
                || s.claimed.swap(true, Ordering::AcqRel)
            {
                return rejected(
                    Status::UNAUTHORIZED,
                    "Private link expired or already used.",
                );
            }
            let Ok(cookie) = HeaderValue::from_str(&format!(
                "{}; HttpOnly; Path=/api; SameSite=Strict; Max-Age=3600",
                s.cookie
            )) else {
                return rejected(Status::INTERNAL_SERVER_ERROR, "Session setup failed.");
            };
            let mut response = Status::NO_CONTENT.into_response();
            response.headers_mut().insert(header::SET_COOKIE, cookie);
            return response;
        }
        if !s.claimed.load(Ordering::Acquire)
            || s.start.elapsed() > Duration::from_secs(3600)
            || !header_value(h, "cookie")
                .split(';')
                .any(|v| matches(v.trim(), &s.cookie))
        {
            return rejected(
                Status::UNAUTHORIZED,
                "Session expired. Restart lyot-server ui.",
            );
        }
        let Ok(slot) = Arc::clone(&s.slots).try_acquire_owned() else {
            return rejected(
                Status::TOO_MANY_REQUESTS,
                "Local worker limit reached. Try again.",
            );
        };
        let trend = action == "trend";
        if action != "usage" && !trend {
            return rejected(
                Status::NOT_FOUND,
                "Use the CLI to inspect or edit a local workspace.",
            );
        }
        let ws = s.workspace.clone();
        let Ok(Ok(body)) =
            tokio::time::timeout(Duration::from_secs(8), to_bytes(req.into_body(), 16384)).await
        else {
            return rejected(Status::PAYLOAD_TOO_LARGE, "Request too large or slow.");
        };
        return match tokio::task::spawn_blocking(move || {
            let _slot = slot;
            let store = Store::open(&ws)?;
            if trend {
                store.trend(&body)
            } else {
                store.usage(&ws, &body)
            }
        })
        .await
        {
            Ok(Ok(value)) => Json(value).into_response(),
            Ok(Err(e)) => {
                let status = if e.contains("conflict") || e.contains("busy") {
                    Status::CONFLICT
                } else {
                    Status::BAD_REQUEST
                };
                rejected(status, &e)
            }
            Err(_) => rejected(
                Status::INTERNAL_SERVER_ERROR,
                "Local worker failed. Check saved state before retrying.",
            ),
        };
    }
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return rejected(Status::METHOD_NOT_ALLOWED, "Unsupported request.");
    }
    if path == "/healthz" {
        return Json(json!({"status":"ok"})).into_response();
    }
    let file = if path == "/" {
        "index.html"
    } else {
        path.trim_start_matches('/')
    };
    let found = if s.website {
        let slug = file.trim_end_matches('/');
        site(file).or_else(|| {
            if slug.is_empty()
                || !slug
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
            {
                return None;
            }
            site(&format!("{slug}.html"))
        })
    } else {
        team_asset(file)
    };
    let (status, asset) = if found.is_some() {
        (Status::OK, found)
    } else if s.website {
        (Status::NOT_FOUND, site("404.html"))
    } else {
        (Status::NOT_FOUND, None)
    };
    if let Some((mime, bytes)) = asset {
        let mut response = Response::new(if req.method() == Method::HEAD {
            Body::empty()
        } else {
            Body::from(bytes)
        });
        *response.status_mut() = status;
        if s.website && file.starts_with("assets/") {
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            );
            response
                .headers_mut()
                .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
            if req.method() == Method::GET
                && bytes.len() >= 1024
                && !file.ends_with("woff2")
                && header_value(h, "accept-encoding")
                    .split(',')
                    .any(|v| v.trim() == "gzip")
            {
                let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                if gz.write_all(bytes).is_ok()
                    && let Ok(data) = gz.finish()
                {
                    *response.body_mut() = Body::from(data);
                    response
                        .headers_mut()
                        .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
                }
            }
        }
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
        response
    } else {
        rejected(Status::NOT_FOUND, "Local page not found.")
    }
}
