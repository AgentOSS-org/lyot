//! Passwords for the team console. Only an Argon2id hash is ever stored.
//! Every function here is slow on purpose. Call them outside a transaction.
use super::Result;
use argon2::{Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version};
use rand::{RngCore, rngs::OsRng};
use std::sync::LazyLock;

pub const SHORTEST: usize = 10;
/// In bytes. It bounds the work that one request can ask for.
pub const LONGEST: usize = 1024;

/// A hash in PHC form. Only this module makes one, so no plain text can be stored.
#[derive(Clone)]
pub struct Hashed(String);
impl std::fmt::Debug for Hashed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hashed(..)")
    }
}
impl Hashed {
    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

/// 19 MiB, two passes and one lane, the minimum that OWASP recommends.
fn hasher() -> Result<Argon2<'static>> {
    let cost =
        Params::new(19 * 1024, 2, 1, None).map_err(|_| "Cannot prepare password hashing.")?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, cost))
}

fn digest(text: &str) -> Result<Hashed> {
    let mut salt = [0u8; 16];
    OsRng
        .try_fill_bytes(&mut salt)
        .map_err(|_| "Cannot generate a salt.")?;
    let hash = hasher()?
        .hash_password_with_salt(text.as_bytes(), &salt)
        .map_err(|_| "Cannot hash the password.")?;
    Ok(Hashed(hash.to_string()))
}

/// Refuse a password that is too short, too long or cannot be typed again.
pub fn check(text: &str) -> Result<()> {
    if text.chars().count() < SHORTEST {
        return Err(format!("Use a password of at least {SHORTEST} characters."));
    }
    if text.len() > LONGEST {
        return Err(format!("Use a password of at most {LONGEST} bytes."));
    }
    if text.chars().any(char::is_control) {
        return Err("Use a password without line breaks or control characters.".into());
    }
    Ok(())
}

pub fn hash(text: &str) -> Result<Hashed> {
    check(text)?;
    digest(text)
}

/// Nobody has this password. Checking against it takes as long as checking a real one.
static NOBODY: LazyLock<Result<Hashed>> = LazyLock::new(|| digest("nobody"));

/// Make the stand-in hash before the first sign-in, which would otherwise be slower.
pub fn prepare() -> Result<()> {
    NOBODY.as_ref().map(|_| ()).map_err(Clone::clone)
}

/// Do the same work whether or not there is a hash, so that the time taken
/// does not say which handles exist.
pub(super) fn verify(text: &str, stored: Option<&str>) -> Result<bool> {
    let nobody = NOBODY.as_ref().map_err(Clone::clone)?;
    let known = PasswordHash::new(stored.unwrap_or_else(|| nobody.as_str()))
        .map_err(|_| "Invalid stored password. Set it again on the server host.")?;
    let same = hasher()?.verify_password(text.as_bytes(), &known).is_ok();
    Ok(same && stored.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_is_argon2id_salted_and_verifies_only_its_password() {
        let first = hash("correct horse").unwrap();
        let second = hash("correct horse").unwrap();
        assert!(
            first
                .as_str()
                .starts_with("$argon2id$v=19$m=19456,t=2,p=1$")
        );
        assert_ne!(first.as_str(), second.as_str());
        assert!(verify("correct horse", Some(first.as_str())).unwrap());
        assert!(!verify("correct horsf", Some(first.as_str())).unwrap());
        assert!(!format!("{first:?}").contains("argon2"));
    }

    #[test]
    fn hashes_from_v0_1_7_still_verify() {
        // Real Argon2id PHC hash produced by Lyot 0.1.7 (argon2 0.5.3) for "correct horse".
        const V017_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$dfWWh5v6donsyEzgj6n6+g$uCtlo7xiQdgeUDbAsLuDYL9RjavRo/JN2LWXoUI/hRM";
        assert!(verify("correct horse", Some(V017_HASH)).unwrap());
        assert!(!verify("wrong password", Some(V017_HASH)).unwrap());
    }

    #[test]
    fn a_missing_hash_does_the_same_work_and_never_matches() {
        prepare().unwrap();
        let known = hash("correct horse").unwrap();
        // Even the password of the stand-in opens nothing.
        assert!(!verify("nobody", None).unwrap());
        let time = |stored: Option<&str>| {
            (0..5)
                .map(|_| {
                    let start = std::time::Instant::now();
                    assert!(!verify("wrong password", stored).unwrap());
                    start.elapsed()
                })
                .min()
                .unwrap()
        };
        let (missing, wrong) = (time(None), time(Some(known.as_str())));
        assert!(
            missing * 3 > wrong && wrong * 3 > missing,
            "{missing:?} {wrong:?}"
        );
    }

    #[test]
    fn the_policy_counts_characters_and_bounds_bytes() {
        for text in [
            "",
            "short",
            "123456789",
            "line\nbreak here",
            "nul\0inside it",
        ] {
            assert!(hash(text).is_err(), "{text:?}");
        }
        assert!(check("ääääääääää").is_ok());
        assert!(check("äääää").is_err());
        assert!(check(&"a".repeat(LONGEST)).is_ok());
        assert!(check(&"a".repeat(LONGEST + 1)).is_err());
    }
}
