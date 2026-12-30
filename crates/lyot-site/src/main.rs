//! Read-only origin behind the HTTPS tunnel. There are no accounts, form
//! handlers, API routes, database or console assets in this executable.
use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use clap::Parser;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read},
    net::{Ipv4Addr, SocketAddrV4},
    sync::Arc,
};

include!(concat!(env!("OUT_DIR"), "/routes.rs"));

#[derive(Parser, Debug)]
#[command(version, about)]
struct Options {
    /// IPv4 loopback socket for the tunnel.
    #[arg(long, default_value = "127.0.0.1:0")]
    listen: SocketAddrV4,
    /// Accept requests for just this deployment.
    #[arg(long, value_parser = ["https://lyot.dev", "https://staging-web.lyot.dev"])]
    public_url: String,
}

struct Site {
    domain: String,
    local: String,
    health: String,
}

const CSP: &str = "default-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'";
const ROBOTS: &str = "User-agent: *\nAllow: /\nSitemap: https://lyot.dev/sitemap.xml\n";
const PRIVATE: &str = "User-agent: *\nDisallow: /\n";

fn page(path: &str, public: bool) -> Response {
    if path == "/robots.txt" {
        return (if public { ROBOTS } else { PRIVATE }).into_response();
    }
    if let Some((mime, bytes)) = asset(path).filter(|_| path != "/404") {
        let mut response = ([(header::CONTENT_TYPE, mime)], bytes).into_response();
        if path.starts_with("/assets/") {
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            );
        }
        return response;
    }
    match asset("/404") {
        Some((mime, bytes)) => {
            (StatusCode::NOT_FOUND, [(header::CONTENT_TYPE, mime)], bytes).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn serve(State(site): State<Arc<Site>>, request: Request) -> Response {
    let mut hosts = request.headers().get_all(header::HOST).iter();
    let host = hosts
        .next()
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let local = host == site.local;
    let public = host == "lyot.dev" && host == site.domain;
    let www = host == "www.lyot.dev" && site.domain == "lyot.dev";
    let path = request.uri().path();
    let health = path == "/healthz";
    let mut response = if hosts.next().is_some() || !(local || www || host == site.domain) {
        StatusCode::MISDIRECTED_REQUEST.into_response()
    } else if !matches!(*request.method(), Method::GET | Method::HEAD) {
        (
            StatusCode::METHOD_NOT_ALLOWED,
            [(header::ALLOW, "GET, HEAD")],
        )
            .into_response()
    } else if www {
        let target = request.uri().path_and_query().map_or("/", |pq| pq.as_str());
        Redirect::permanent(&format!("https://lyot.dev{target}")).into_response()
    } else if health {
        (
            [(header::CONTENT_TYPE, "application/json")],
            site.health.clone(),
        )
            .into_response()
    } else {
        page(path, public)
    };
    let index = public && !health && response.status().is_success();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(), microphone=(), geolocation=(), usb=()"),
    );
    if !index {
        headers.insert(
            "x-robots-tag",
            HeaderValue::from_static("noindex, nofollow"),
        );
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    } else {
        headers
            .entry(header::CACHE_CONTROL)
            .or_insert(HeaderValue::from_static("no-cache"));
    }
    if request.method() == Method::HEAD {
        *response.body_mut() = Body::empty();
    }
    response
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let args = Options::parse();
    if *args.listen.ip() != Ipv4Addr::LOCALHOST {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Use 127.0.0.1 behind an HTTPS tunnel",
        ));
    }
    let mut hash = Sha256::new();
    // Hash the running executable even if an operator atomically switched releases.
    let mut file = File::open("/proc/self/exe")?;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    let listener = tokio::net::TcpListener::bind(args.listen).await?;
    let site = Site {
        domain: args.public_url.trim_start_matches("https://").to_owned(),
        local: listener.local_addr()?.to_string(),
        health: format!(
            r#"{{"status":"ok","binary_sha256":"{}"}}"#,
            hex(&hash.finalize())
        ),
    };
    println!("Origin http://{} for {}", site.local, args.public_url);
    let app = Router::new().fallback(serve).with_state(Arc::new(site));
    axum::serve(listener, app).await
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}
