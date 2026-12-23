//! Local site demonstration only. No real address, network delivery or persistent list.
use super::{Session, header_value, matches, random};
use axum::{
    body::to_bytes,
    extract::Request,
    http::{Method, StatusCode},
    response::{Html, IntoResponse, Response},
};
use serde::Deserialize;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
#[derive(Default)]
pub(super) struct Mailbox(Mutex<Demo>);
#[derive(Default)]
struct Demo {
    requests: Vec<Instant>,
    ticket: Option<(String, Instant, bool)>,
}
impl Demo {
    fn prune(&mut self, now: Instant) {
        self.requests
            .retain(|i| now.duration_since(*i) < Duration::from_secs(60));
        if self
            .ticket
            .as_ref()
            .is_some_and(|(_, start, _)| now.duration_since(*start) >= Duration::from_secs(600))
        {
            self.ticket = None;
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Notice {
    email: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    token: String,
}
fn page(code: StatusCode, title: &str, detail: &str) -> Response {
    let html = format!(
        include_str!("../../site/interest.template"),
        title = title,
        detail = detail
    );
    (code, Html(html)).into_response()
}
fn action(token: &str, route: &str, label: &str) -> String {
    format!(
        r#"<form method="post" action="/api/interest/{route}"><input type="hidden" name="token" value="{token}"><button type="submit">{label}</button></form>"#
    )
}
pub(super) async fn handle(s: &Session, req: Request) -> Response {
    let headers = req.headers();
    if req.method() != Method::POST
        || header_value(headers, "origin") != s.origin
        || header_value(headers, "content-type").split(';').next()
            != Some("application/x-www-form-urlencoded")
    {
        return page(
            StatusCode::FORBIDDEN,
            "Open the form on this site",
            "Use the local preview.",
        );
    }
    let endpoint = req.uri().path().to_owned();
    let Ok(Ok(data)) =
        tokio::time::timeout(Duration::from_secs(3), to_bytes(req.into_body(), 512)).await
    else {
        return page(
            StatusCode::BAD_REQUEST,
            "Form unavailable",
            "Check your input.",
        );
    };
    let Ok(mut demo) = s.mailbox.0.lock() else {
        return page(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mailbox unavailable",
            "Restart the demo.",
        );
    };
    let now = Instant::now();
    demo.prune(now);
    if demo.requests.len() >= 12 {
        return page(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many requests",
            "Try again in one minute.",
        );
    }
    demo.requests.push(now);
    if endpoint == "/api/interest" {
        if !serde_urlencoded::from_bytes::<Notice>(&data)
            .is_ok_and(|form| form.email == "demo@example.test")
        {
            return page(
                StatusCode::BAD_REQUEST,
                "Use the sample address",
                "Only demo@example.test works in this local preview.",
            );
        }
        let (token, _, _) = demo.ticket.get_or_insert_with(|| (random(), now, false));
        return page(
            StatusCode::OK,
            "Confirm the test request",
            &action(token, "confirm", "Confirm one Lyot notice"),
        );
    }
    if let Ok(form) = serde_urlencoded::from_bytes::<Ticket>(&data)
        && let Some((token, _, confirmed)) = &mut demo.ticket
        && matches(&form.token, token)
    {
        if endpoint == "/api/interest/confirm" {
            *confirmed = true;
            return page(
                StatusCode::OK,
                "Test request confirmed",
                &action(token, "withdraw", "Withdraw the test request"),
            );
        }
        if endpoint == "/api/interest/withdraw" && *confirmed {
            demo.ticket = None;
            return page(
                StatusCode::OK,
                "Test request withdrawn",
                "The local entry was deleted.",
            );
        }
    }
    page(
        StatusCode::BAD_REQUEST,
        "Invalid or expired link",
        "Start again from the home page.",
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_mail_expires() {
        let now = Instant::now();
        let mut demo = Demo {
            ticket: Some(("demo".into(), now, true)),
            requests: vec![now],
        };
        demo.prune(now + Duration::from_secs(600));
        assert!(demo.ticket.is_none() && demo.requests.is_empty());
    }
}
