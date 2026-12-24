//! Input that no honest command prints, and requests that no careful person
//! types. Every test here failed once, or guards a limit that hostile input
//! leans on. The general rules are in tests/properties.rs.
use lyot::engine::{self, Profile};

fn filter(input: &str, keep: &[&str], wheres: &[&str]) -> Result<String, String> {
    let profile = Profile {
        format: "compact".into(),
        keep: keep.iter().map(ToString::to_string).collect(),
        wheres: wheres.iter().map(ToString::to_string).collect(),
        ..Profile::default()
    };
    engine::render(input, &profile).map(|view| view.text)
}

#[test]
fn an_empty_where_value_is_empty_text_and_never_zero() {
    let input =
        r#"[{"id":1,"n":0},{"id":2,"n":""},{"id":3,"n":0.0},{"id":4,"n":-0e7},{"id":5,"n":"-"}]"#;
    let ids = |condition: &str| filter(input, &["id"], &[condition]).unwrap();
    assert_eq!(ids("n="), r#"[{"id":2}]"#);
    assert_eq!(ids("n=-"), r#"[{"id":5}]"#);
    assert_eq!(ids("n!="), r#"[{"id":1},{"id":3},{"id":4},{"id":5}]"#);
    // A power of ten with no digits before it is a word, not a number.
    assert_eq!(ids("n=e5"), "[]");
    assert_eq!(ids("n=-E9"), "[]");
    // Zero still matches however it is written.
    for zero in ["0", "-0", "0.0", ".0", "0e9"] {
        assert_eq!(ids(&format!("n={zero}")), r#"[{"id":1},{"id":3},{"id":4}]"#);
    }
}
