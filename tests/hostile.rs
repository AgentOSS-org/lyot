//! Input that no honest command prints, and requests that no careful person
//! types. Every test here failed once, or guards a limit that hostile input
//! leans on. The general rules are in tests/properties.rs.
use lyot::engine::{self, Profile};
use std::time::{Duration, Instant};

/// A linear pass takes a third of a second. This leaves room for a very busy
/// machine and is still far less than the quadratic passes took.
const PROMPT: Duration = Duration::from_secs(10);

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

#[test]
fn many_byte_order_marks_are_dropped_in_one_pass() {
    // 0.1.4 moved the whole input once for every mark. These 2.4 MB took 40
    // seconds, and 64 MiB would have taken hours.
    let mut data = b"\xef\xbb\xbf".repeat(800_000);
    data.extend_from_slice(b"[1]");
    let start = Instant::now();
    assert_eq!(engine::text(data).as_deref(), Some("[1]"));
    assert!(start.elapsed() < PROMPT, "{:?}", start.elapsed());
    assert_eq!(engine::text(b"\xef\xbb\xbf".to_vec()).as_deref(), Some(""));
    assert_eq!(engine::text(b"\xef\xbb[1]".to_vec()), None);
    // Only whole marks at the very start go.
    let text = engine::text(b"\xef\xbb\xbf\xef\xbb\xbf\"\xef\xbb\xbf\"".to_vec());
    assert_eq!(text.as_deref(), Some("\"\u{feff}\""));
}

#[test]
fn try_reads_a_wide_object_in_one_pass() {
    // Many fields that each hold a small object of its own. 0.1.4 measured
    // the whole object again for every field. These 700 KB took 110 seconds,
    // and each doubling took almost four times as long.
    let field = |i: usize| format!(r#""k{i}":{{"u{i}":1}}"#);
    let fields: Vec<_> = (0..30_000).map(field).collect();
    let input = format!("{{{}}}", fields.join(","));
    let start = Instant::now();
    let costs = engine::costs(&input).unwrap();
    assert!(start.elapsed() < PROMPT, "{:?}", start.elapsed());
    assert_eq!((costs.records, costs.field_count), (1, 30_000));
}

#[test]
fn try_never_suggests_a_marked_name_that_means_another_field() {
    let body = "lorem ipsum dolor sit amet ".repeat(30);
    let suggested = |record: &dyn Fn(usize) -> String| {
        let records: Vec<_> = (0..20).map(record).collect();
        let costs = engine::costs(&format!("[{}]", records.join(","))).unwrap();
        costs.suggestion.unwrap().keep
    };
    // id and id? are one name to --keep, because the mark is how a field
    // that some records lack is written. 0.1.4 picked both, and then try
    // stopped with "Choose up to 128 distinct keys per field list."
    let both = |i: usize| format!(r#"{{"id":{i},"id?":{i},"body":"{body}"}}"#);
    assert_eq!(suggested(&both), ["id"]);
    // name is missing from every other record, so it is written name?. Here
    // that is the exact name of a much larger field, and an exact name wins.
    // 0.1.4 suggested id,name? and so kept the field it had not picked.
    let other = |i: usize| {
        let name = if i.is_multiple_of(2) {
            String::new()
        } else {
            format!(r#""name":"n{i}","#)
        };
        format!(r#"{{"id":{i},{name}"name?":"{body}","body":"{body}"}}"#)
    };
    assert_eq!(suggested(&other), ["id"]);
}

#[test]
fn entries_with_names_of_their_own_are_weighed_in_one_pass() {
    // Entries that share four field names and each have one of their own. To
    // see whether they are records keyed by name, 0.1.4 walked a table as
    // large as all their names once for every entry. lyot try and the hint
    // after a wrong --keep both ask. How far each walk went changed with
    // every start, so seconds cannot be the bound here. The bound is the
    // time to read the same input and answer about one entry: the hint took
    // ten to twenty-eight times as long, and now takes one to five.
    let field = |i: usize| format!(r#""k{i}":{{"a":1,"b":1,"c":1,"d":1,"u{i}":1}}"#);
    let fields: Vec<_> = (0..250_000).map(field).collect();
    let input = format!("{{{}}}", fields.join(","));
    let ask = |rows: &str, keep: &str| {
        let profile = Profile {
            rows: rows.into(),
            keep: vec![keep.into()],
            ..Profile::default()
        };
        let start = Instant::now();
        (engine::guide(&input, &profile), start.elapsed())
    };
    // Three tries, because another program can be in the way of one.
    let mut seen = Vec::new();
    let prompt = (0..3).any(|_| {
        let (nothing, read) = ask("/k0", "a");
        assert_eq!(nothing, None);
        let (hint, spent) = ask("", "zz");
        let hint = hint.unwrap();
        assert!(hint.contains("250000 entries keyed by name"), "{hint}");
        seen.push((read, spent));
        spent < read * 7
    });
    assert!(prompt, "{seen:?}");
}
