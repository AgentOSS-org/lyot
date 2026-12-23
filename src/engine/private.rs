//! Names that Lyot will not pick for anyone. This reads names alone, so it
//! can neither find every secret nor prove that a value is one.
use super::document::Node;

const ANYWHERE: [&str; 13] = [
    "password",
    "passwd",
    "passphrase",
    "secret",
    "credential",
    "apikey",
    "privatekey",
    "accesskey",
    "signingkey",
    "cookie",
    "session",
    "authorization",
    "signature",
];
const WORDS: [&str; 4] = ["auth", "jwt", "pass", "pwd"];
/// Words that make a token field a measurement, as in token_count.
const AMOUNTS: [&str; 5] = ["count", "counts", "limit", "total", "usage"];

/// Ignore case, separators and camelCase. When unsure, say yes.
pub(super) fn looks_secret(name: &str) -> bool {
    let mut words = vec![String::new()];
    let mut lower = false;
    for c in name.chars() {
        if !c.is_alphanumeric() || (lower && c.is_uppercase()) {
            words.push(String::new());
        }
        lower = c.is_lowercase();
        if let Some(word) = words.last_mut()
            && c.is_alphanumeric()
        {
            word.extend(c.to_lowercase());
        }
    }
    let joined = words.concat();
    let word = |list: &[&str]| words.iter().any(|w| list.contains(&w.as_str()));
    ANYWHERE.iter().any(|part| joined.contains(part))
        || word(&WORDS)
        || (joined.contains("token") && !joined.contains("tokeniz") && !word(&AMOUNTS))
}

/// Keeping a field keeps everything inside it, so look there as well.
pub(super) fn holds_secret(node: &Node<'_>) -> bool {
    match node {
        Node::Object(fields) => fields
            .iter()
            .any(|(name, value)| looks_secret(name) || holds_secret(value)),
        Node::Array(items) => items.iter().any(holds_secret),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::looks_secret;

    #[test]
    fn spelling_does_not_hide_a_secret_name() {
        for name in [
            "password",
            "DB_PASSWORD",
            "userPasswd",
            "pass-phrase",
            "clientSecret",
            "client_secret",
            "token",
            "accessToken",
            "x-auth-token",
            "refresh_tokens",
            "credentials",
            "apiKey",
            "API_KEY",
            "APIKey",
            "api key",
            "private-key",
            "AccessKeyId",
            "Set-Cookie",
            "sessionId",
            "Authorization",
            "signature",
            "auth",
        ] {
            assert!(looks_secret(name), "{name}");
        }
        for name in [
            "id",
            "name",
            "token_count",
            "tokenCount",
            "total_tokens",
            "token-limit",
            "tokenizer",
            "keyboard",
            "monkey",
            "key",
            "author",
            "authored_at",
            "passed",
            "compass",
            "status",
        ] {
            assert!(!looks_secret(name), "{name}");
        }
    }
}
