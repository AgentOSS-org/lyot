//! Browser sign-in: limits on guessing, the session cookie and the bodies of
//! the account requests. Nothing here logs or echoes a secret.
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr},
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_secs(60);
/// Failures in one window for one handle.
const PER_HANDLE: usize = 5;
/// Failures in one window from one address. Members behind the same tunnel or
/// proxy share an address, so one of them must not lock out the others.
const PER_PEER: usize = 20;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Key {
    Handle(String),
    Peer(IpAddr),
}
/// A sign-in that counts as failed until it is known to be right. Guesses sent
/// at the same time therefore cannot pass the limit together.
#[derive(Debug)]
pub(super) struct Attempt {
    at: Instant,
    handle: Option<Key>,
    peer: Key,
}
#[derive(Default)]
pub(super) struct Limiter(Mutex<HashMap<Key, Vec<Instant>>>);

impl Limiter {
    /// Count an attempt, or say in how many seconds the next one is allowed.
    pub fn begin(&self, handle: Option<&str>, peer: IpAddr, at: Instant) -> Result<Attempt, u64> {
        // This whole range is one computer. A local program can pick any of it.
        let peer = Key::Peer(if peer.is_loopback() {
            Ipv4Addr::LOCALHOST.into()
        } else {
            peer
        });
        // An impossible handle gets the same answer without a key of its own length.
        let handle = handle.map(|h| {
            let h = h.trim();
            Key::Handle(if h.len() > 96 {
                String::new()
            } else {
                h.to_lowercase()
            })
        });
        let mut seen = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        seen.retain(|_, times| {
            times.retain(|t| at.saturating_duration_since(*t) < WINDOW);
            !times.is_empty()
        });
        let keys = [(Some(&peer), PER_PEER), (handle.as_ref(), PER_HANDLE)];
        let wait = keys
            .iter()
            .filter_map(|(key, most)| {
                let times = seen.get((*key)?)?;
                let free = times.len().checked_sub(*most)?;
                let left = WINDOW.saturating_sub(at.saturating_duration_since(times[free]));
                Some(left.as_millis().div_ceil(1000).max(1))
            })
            .max();
        if let Some(seconds) = wait {
            return Err(u64::try_from(seconds).unwrap_or(WINDOW.as_secs()));
        }
        for key in [Some(&peer), handle.as_ref()].into_iter().flatten() {
            seen.entry(key.clone()).or_default().push(at);
        }
        Ok(Attempt { at, handle, peer })
    }
    /// Take back an attempt that was never decided, for example on a busy service.
    pub fn forget(&self, attempt: &Attempt) {
        let mut seen = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for key in [Some(&attempt.peer), attempt.handle.as_ref()]
            .into_iter()
            .flatten()
        {
            if let Some(times) = seen.get_mut(key)
                && let Some(i) = times.iter().position(|t| *t == attempt.at)
            {
                times.remove(i);
            }
        }
    }
    /// The right password clears the handle, but not what else came from the address.
    pub fn succeed(&self, attempt: &Attempt) {
        self.forget(attempt);
        if let Some(handle) = &attempt.handle {
            let mut seen = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            seen.remove(handle);
        }
    }
}

/// The value of the session cookie. Two cookies of that name are no session,
/// because one of them may come from another program on this address.
pub(super) fn session<'a>(cookies: &'a str, name: &str) -> Option<&'a str> {
    let mut found = cookies
        .split(';')
        .filter_map(|c| c.trim().strip_prefix(name)?.strip_prefix('='));
    let value = found.next().filter(|v| hex(v))?;
    found.next().is_none().then_some(value)
}
pub(super) fn hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}
pub(super) fn cookie(name: &str, value: &str, seconds: i64, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{name}={value}; HttpOnly; SameSite=Strict; Path=/; Max-Age={seconds}{secure}")
}

/// Turn the public address of an HTTPS proxy into the host that browsers send.
pub(super) fn public_host(url: &str) -> Result<String, String> {
    let host = url
        .strip_prefix("https://")
        .map(|rest| rest.strip_suffix('/').unwrap_or(rest))
        .map(|rest| rest.strip_suffix(":443").unwrap_or(rest).to_lowercase());
    host.filter(|h| {
        h.starts_with(|c: char| c.is_ascii_alphanumeric())
            && h.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
    })
    .ok_or_else(|| "Use --public-url https://HOST without a path.".into())
}

pub(super) fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err("Expected a JSON object.".into());
    }
    serde_json::from_slice(bytes)
        .map_err(|_| "Invalid request. Check the fields and values.".into())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SignIn {
    pub handle: Option<String>,
    pub password: Option<String>,
    /// Instead of the other two, a CLI token.
    pub token: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NewPassword {
    pub current_password: String,
    pub new_password: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Add {
    pub handle: String,
    pub role: String,
    pub password: Option<String>,
    #[serde(default)]
    pub issue_token: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    pub role: Option<String>,
    pub password: Option<String>,
    #[serde(default)]
    pub rotate_token: bool,
    pub revoked: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    #[test]
    fn five_failures_stop_one_handle_until_the_window_has_passed() {
        let (limiter, start) = (Limiter::default(), Instant::now());
        for i in 0..5 {
            let at = start + Duration::from_secs(i);
            assert!(limiter.begin(Some("Casey"), HOME, at).is_ok());
        }
        let at = start + Duration::from_secs(10);
        // Letter case and spaces make no new handle. Another handle is still free.
        assert_eq!(limiter.begin(Some(" cASEY "), HOME, at).unwrap_err(), 50);
        assert!(limiter.begin(Some("riley"), HOME, at).is_ok());
        // A refused attempt does not extend the wait.
        let at = start + Duration::from_millis(59_500);
        assert_eq!(limiter.begin(Some("casey"), HOME, at).unwrap_err(), 1);
        assert!(limiter.begin(Some("casey"), HOME, start + WINDOW).is_ok());
    }

    #[test]
    fn one_address_is_limited_across_handles_and_all_of_loopback_is_one() {
        let (limiter, at) = (Limiter::default(), Instant::now());
        for i in 0..20 {
            let peer = IpAddr::V4(Ipv4Addr::new(127, 0, 0, i + 1));
            assert!(limiter.begin(Some(&format!("user{i}")), peer, at).is_ok());
        }
        assert_eq!(limiter.begin(Some("fresh"), HOME, at).unwrap_err(), 60);
        assert_eq!(limiter.begin(None, HOME, at).unwrap_err(), 60);
        let other = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
        assert!(limiter.begin(Some("fresh"), other, at).is_ok());
    }

    #[test]
    fn the_right_password_clears_the_handle_and_keeps_the_address_count() {
        let (limiter, at) = (Limiter::default(), Instant::now());
        for _ in 0..4 {
            limiter.begin(Some("casey"), HOME, at).unwrap();
        }
        let right = limiter.begin(Some("casey"), HOME, at).unwrap();
        // While it is being checked, it counts.
        assert!(limiter.begin(Some("casey"), HOME, at).is_err());
        limiter.succeed(&right);
        for i in 0..16 {
            assert!(limiter.begin(Some(&format!("u{i}")), HOME, at).is_ok());
        }
        assert!(limiter.begin(Some("casey"), HOME, at).is_err());
        // An attempt that was never decided leaves nothing behind.
        let limiter = Limiter::default();
        for _ in 0..50 {
            let attempt = limiter.begin(Some("casey"), HOME, at).unwrap();
            limiter.forget(&attempt);
        }
    }

    #[test]
    fn only_one_well_formed_cookie_is_a_session() {
        let key = "a".repeat(64);
        let one = format!("theme=dark; lyot_team_1={key}");
        assert_eq!(session(&one, "lyot_team_1"), Some(key.as_str()));
        assert_eq!(session(&one, "lyot_team_2"), None);
        assert_eq!(session(&format!("lyot_team_12={key}"), "lyot_team_1"), None);
        assert_eq!(session("lyot_team_1=short", "lyot_team_1"), None);
        assert_eq!(session(&format!("{one}; {one}"), "lyot_team_1"), None);
        assert!(cookie("n", "v", 5, true).ends_with("Max-Age=5; Secure"));
        assert!(!cookie("n", "v", 5, false).contains("Secure"));
    }

    #[test]
    fn a_public_address_is_https_and_only_a_host() {
        for (url, host) in [
            ("https://Team.example.com", "team.example.com"),
            ("https://team.example.com:443/", "team.example.com"),
            ("https://team.example.com:8443", "team.example.com:8443"),
        ] {
            assert_eq!(public_host(url).unwrap(), host);
        }
        for url in [
            "http://team.example.com",
            "https://",
            "https://a/b",
            "https://u@a",
            "https://a?b",
            "team",
        ] {
            assert!(public_host(url).is_err(), "{url}");
        }
    }
}
