//! `valid_name` in src/main.rs and `label` in src/store.rs: the same rule for
//! a source, project, member or agent name, written twice. The client uses
//! one and the store the other, so they must never disagree.
type Result<T> = std::result::Result<T, String>;
source!("names");

/// Both accept the same names: 1 to 96 ASCII letters, digits, dots, hyphens
/// or underscores, starting with a letter or digit.
fn check(name: &str) {
    let bytes = name.as_bytes();
    let plain = !bytes.is_empty()
        && bytes.len() <= 96
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    assert_eq!(valid_name(name), plain);
    assert_eq!(label(name).is_ok(), plain);
}

/// Every text of up to 4 bytes, including every character that is not ASCII.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(6)]
fn both_rules_agree_on_every_short_text() {
    let bytes: [u8; 4] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= 4);
    if let Ok(name) = std::str::from_utf8(&bytes[..len]) {
        check(name);
    }
}

#[cfg(test)]
#[test]
fn both_rules_agree_on_short_and_long_names() {
    crate::every_text("aZ9._-/ é\n", 4, check);
    for len in 94..=99 {
        for odd in ["a", ".", "-", "é", " "] {
            let name = "a".repeat(len);
            check(&name);
            check(&format!("{odd}{}", &name[1..]));
            check(&format!("{}{odd}", &name[1..]));
        }
    }
}
