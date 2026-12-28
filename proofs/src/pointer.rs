//! `descend` in src/engine/schema.rs: one step along the rows pointer while
//! listing which fields a view leaves out. It cuts the pointer at a slash.
source!("descend");

/// The cuts never fall outside the text or inside a character. The walk goes
/// on only when the key is exactly the next part of the pointer, and then
/// with exactly the rest of it. Anything else is hidden.
fn check(remaining: &str, key: &str) {
    let next = descend(remaining, key);
    let rest = remaining
        .strip_prefix('/')
        .and_then(|body| body.strip_prefix(key))
        .filter(|rest| rest.is_empty() || rest.starts_with('/'));
    match (next, rest) {
        (Scope::Descend(found), Some(rest)) if !key.contains('/') => assert_eq!(found, rest),
        (Scope::Hidden, None) => (),
        // A key with a slash in it is escaped before it gets here.
        (Scope::Hidden, Some(_)) => assert!(key.contains('/')),
        _ => panic!("descend disagrees with the pointer"),
    }
}

#[cfg(test)]
#[test]
fn descend_on_every_short_pointer() {
    let mut keys = Vec::new();
    crate::every_text("/~a0é", 3, |t| keys.push(t.to_owned()));
    crate::every_text("/~a0é", 6, |pointer| {
        for key in &keys {
            check(pointer, key);
        }
    });
    assert!(matches!(descend("/a/0", "a"), Scope::Descend("/0")));
    assert!(matches!(descend("/a", "a"), Scope::Descend("")));
    assert!(matches!(descend("/ab", "a"), Scope::Hidden));
}
