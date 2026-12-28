//! What must hold for every input. Each property compares Lyot with the plain
//! reference reader in tests/model, which shares no code with the engine.
//!
//! Run more cases with PROPTEST_CASES=20000 cargo test --release --test properties.
//! That takes about a quarter of an hour.
//! A failure prints the smallest input that shows it. Keep that input as a
//! test in tests/hostile.rs once it is fixed.
mod model;

use lyot::engine::{self, Profile, contract::Shape};
use model::Json;
use proptest::{
    collection::vec,
    option,
    prelude::*,
    sample::{select, subsequence},
    test_runner::FileFailurePersistence,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

/// Appears in every generated value and in no name, so a leak is easy to see.
const CANARY: &str = "Zq9";
const CANARY_NUMBER: &str = "9182736455";

/// A failing input is kept as a named test, not in a file beside the source.
fn config() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: Some(Box::new(FileFailurePersistence::Off)),
        ..ProptestConfig::default()
    }
}

/// One seed gives one sequence of choices, so a spelling can be replayed.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from((self.0 >> 33) % sides).unwrap_or(0)
    }

    /// A position in something of this length.
    fn pick(&mut self, length: usize) -> usize {
        self.roll(u64::try_from(length).unwrap_or(1).max(1))
    }
}

/// The same data as `doc.write()`, spelled the way an odd but valid producer
/// might: spaces and line breaks between tokens, and characters as escapes.
fn spell(doc: &Json, seed: u64) -> String {
    let mut out = String::new();
    let mut dice = Dice(seed);
    gap(&mut dice, &mut out);
    spell_value(doc, &mut dice, &mut out);
    gap(&mut dice, &mut out);
    out
}

fn gap(dice: &mut Dice, out: &mut String) {
    out.push_str(["", "", "", "", " ", "\n", "\t", "\r\n", "  \n  "][dice.roll(9)]);
}

fn spell_value(doc: &Json, dice: &mut Dice, out: &mut String) {
    match doc {
        Json::List(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                gap(dice, out);
                spell_value(item, dice, out);
            }
            gap(dice, out);
            out.push(']');
        }
        Json::Object(fields) => {
            out.push('{');
            for (i, (name, value)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                gap(dice, out);
                spell_text(name, dice, out);
                gap(dice, out);
                out.push(':');
                gap(dice, out);
                spell_value(value, dice, out);
            }
            gap(dice, out);
            out.push('}');
        }
        Json::Text(text) => spell_text(text, dice, out),
        other => out.push_str(&other.write()),
    }
}

fn spell_text(text: &str, dice: &mut Dice, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        let short = match c {
            '"' => Some("\\\""),
            '\\' => Some("\\\\"),
            '/' => Some("\\/"),
            '\u{8}' => Some("\\b"),
            '\u{c}' => Some("\\f"),
            '\n' => Some("\\n"),
            '\r' => Some("\\r"),
            '\t' => Some("\\t"),
            _ => None,
        };
        let must = c == '"' || c == '\\' || u32::from(c) < 0x20;
        match (dice.roll(if must { 2 } else { 8 }), short) {
            (0, Some(short)) => out.push_str(short),
            (0 | 1, _) => {
                // As \uXXXX, and as a pair of them above U+FFFF.
                let upper = dice.roll(2) == 0;
                for unit in c.encode_utf16(&mut [0; 2]) {
                    out.push_str(&if upper {
                        format!("\\u{unit:04X}")
                    } else {
                        format!("\\u{unit:04x}")
                    });
                }
            }
            _ => out.push(c),
        }
    }
    out.push('"');
}

fn object(fields: Vec<(String, Json)>) -> Json {
    let mut unique: Vec<(String, Json)> = Vec::new();
    for (name, value) in fields {
        if !unique.iter().any(|f| f.0 == name) {
            unique.push((name, value));
        }
    }
    Json::Object(unique)
}

/// Numbers as producers write them: small, longer than any machine integer,
/// with a fraction that is zero, with an exponent, negative zero.
fn number() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => "-?(0|[1-9][0-9]{0,3})",
        2 => "-?(0|[1-9][0-9]{0,40})(\\.[0-9]{1,12})?([eE][+-]?[0-9]{1,3})?",
        2 => select(vec![
            "-0", "0.0", "1.0", "1", "1e0", "1E+2", "100", "9007199254740993",
            "18446744073709551616", "123456789012345678901234567890.0", "1e400", "-1e-400",
            "0.1", "0.10", "5e-1",
        ])
        .prop_map(str::to_owned),
    ]
}

/// Text with what breaks naive handling: escapes, controls, marks that
/// reorder a line, characters outside the basic plane, nothing at all.
fn text() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        4 => "[a-z]{1,6}",
        3 => select(vec![
            "é", "日本語", "😀", "e\u{301}", "\"", "\\", "/", "\n", "\r\n", "\t", "\u{0}",
            "\u{1b}[31m", "\u{7f}", "\u{80}", "\u{9f}", "\u{202e}", "\u{2028}", "\u{feff}",
            " ", "'", "$(id)", "<b>", "\u{ffff}", "\u{10ffff}", "null", "true", "7",
        ])
        .prop_map(str::to_owned),
        1 => any::<char>().prop_map(String::from),
    ];
    vec(piece, 0..4).prop_map(|pieces| pieces.concat())
}

fn scalar() -> impl Strategy<Value = Json> {
    prop_oneof![
        1 => Just(Json::Null),
        1 => any::<bool>().prop_map(Json::Bool),
        3 => number().prop_map(Json::Number),
        3 => text().prop_map(Json::Text),
    ]
}

/// Names that mean something to a selector, or to nobody.
fn odd_name() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => select(vec![
            "", "a.b", "a/b", "~", "*", "?", "!", "note?", "x=y", "~0", "~1", "0", "01", "-1",
            "a.b.c", ".", "..", "a?b", "??", " ", "\"", "\\", "id", "a", "b", "été", "😀",
            "conversations", "errors", "next_cursor",
        ])
        .prop_map(str::to_owned),
        1 => text(),
    ]
}

/// Any document: every kind of value, nested, under names of every kind.
fn document() -> impl Strategy<Value = Json> {
    scalar().prop_recursive(5, 48, 6, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..6).prop_map(Json::List),
            vec((odd_name(), inner), 0..6).prop_map(object),
        ]
    })
}

/// Names without a dot or a mark of their own, so a path means one thing.
const NAMES: [&str; 8] = ["id", "name", "state", "note", "tags", "meta", "été", "n"];
/// Whole names that --keep and --where could also read as a path or a mark.
const ODD: [&str; 6] = ["meta.n", "meta.name", "tags.name", "note?", "id?", "n?"];

/// Values that conditions can ask about. Several spell the same number, some
/// texts look like numbers or words with a meaning, and two ids differ only
/// in their last digit.
fn plain_scalar() -> impl Strategy<Value = Json> {
    let numbers = select(vec![
        "0",
        "-0",
        "0.0",
        "7",
        "7.0",
        "7e0",
        "70e-1",
        "0.7e1",
        "23",
        "2.3e1",
        "23.0",
        "123456789012345678901234567890",
        "123456789012345678901234567891",
        "1e400",
        "10e399",
    ]);
    let texts = select(vec![
        "open", "closed", "", "7", "7.0", "true", "null", "-", "e5", "Running", "日本", "0",
    ]);
    prop_oneof![
        1 => Just(Json::Null),
        1 => any::<bool>().prop_map(Json::Bool),
        3 => numbers.prop_map(|n| Json::Number(n.to_owned())),
        3 => texts.prop_map(|t| Json::Text(t.to_owned())),
    ]
}

fn plain_object(value: impl Strategy<Value = Json>) -> impl Strategy<Value = Json> {
    vec(
        (select(NAMES.to_vec()).prop_map(str::to_owned), value),
        0..5,
    )
    .prop_map(object)
}

fn plain_value() -> impl Strategy<Value = Json> {
    plain_scalar().prop_recursive(3, 16, 4, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..4).prop_map(Json::List),
            plain_object(inner),
        ]
    })
}

/// One record. Most names are there, more often with a plain value than a
/// nested one, so that paths and conditions usually find something.
fn record(full: bool) -> impl Strategy<Value = Json> {
    let field = prop_oneof![7 => plain_scalar(), 3 => plain_value()];
    let maybe = if full {
        field.prop_map(Some).boxed()
    } else {
        option::weighted(0.85, field).boxed()
    };
    // Now and then a field whose whole name reads like a path or a mark. One
    // record that has it decides how every record is read.
    let odd = option::weighted(0.1, (select(ODD.to_vec()), plain_scalar()));
    (vec(maybe, NAMES.len()), odd).prop_map(|(values, odd)| {
        let named = NAMES.iter().zip(values);
        let mut fields: Vec<_> = named
            .filter_map(|(name, value)| Some(((*name).to_owned(), value?)))
            .collect();
        fields.extend(odd.map(|(name, value)| (name.to_owned(), value)));
        Json::Object(fields)
    })
}

/// A list of records. Each has an id of its own, and in half the lists some
/// records lack a field. Now and then an entry is not a record at all.
fn records() -> impl Strategy<Value = Vec<Json>> {
    let list = any::<bool>().prop_flat_map(|full| {
        let entry = prop_oneof![29 => record(full), 1 => plain_scalar()];
        vec(entry, 0..6)
    });
    list.prop_map(|records| {
        let number = |i: usize| Json::Number(format!("{}", i + 1));
        let with_id = |(i, record): (usize, Json)| match record {
            Json::Object(mut fields) => {
                fields.retain(|f| f.0 != "id");
                fields.insert(i % (fields.len() + 1), ("id".to_owned(), number(i)));
                Json::Object(fields)
            }
            other => other,
        };
        records.into_iter().enumerate().map(with_id).collect()
    })
}

/// Where the records sit, as a pointer and the document around them.
fn placed(records: Vec<Json>, place: usize) -> (String, Json) {
    let list = Json::List(records);
    let total = ("total".to_owned(), Json::Number("3".to_owned()));
    match place % 4 {
        0 => (String::new(), list),
        1 => (
            "/items".to_owned(),
            Json::Object(vec![total, ("items".to_owned(), list)]),
        ),
        2 => (
            "/a~1b/~0".to_owned(),
            Json::Object(vec![(
                "a/b".to_owned(),
                Json::Object(vec![("~".to_owned(), list), total]),
            )]),
        ),
        _ => (
            "/1/".to_owned(),
            Json::List(vec![Json::Null, Json::Object(vec![(String::new(), list)])]),
        ),
    }
}

/// A path of one to three plain names, sometimes marked as optional.
fn path() -> impl Strategy<Value = String> {
    let steps = prop_oneof![6 => 1..2usize, 3 => 2..3usize, 1 => 3..4usize];
    let names = steps.prop_flat_map(|n| vec(select(NAMES.to_vec()), n));
    let dotted = names.prop_map(|names| names.join("."));
    let whole = select(ODD.to_vec()).prop_map(str::to_owned);
    (prop_oneof![5 => dotted, 1 => whole], 0..4u8).prop_map(|(path, mark)| {
        if mark == 0 { format!("{path}?") } else { path }
    })
}

/// Kept fields with no name twice.
fn keeps() -> impl Strategy<Value = Vec<String>> {
    vec(path(), 0..4).prop_map(|paths| {
        let mut unique: Vec<String> = Vec::new();
        for path in paths {
            let bare = |p: &String| model::unmarked(p).0.to_owned();
            if !unique.iter().any(|u| bare(u) == bare(&path)) {
                unique.push(path);
            }
        }
        unique
    })
}

/// Values to ask about. Many could be taken for another: a number written
/// three ways, text that reads like a number, and words that are not zero.
fn wanted() -> impl Strategy<Value = &'static str> {
    select(vec![
        "open",
        "closed",
        "",
        "7",
        "7.0",
        "7e0",
        "0.7e1",
        "0",
        "-0",
        "0.0",
        "0e9",
        "23",
        "23.0",
        "2.3e1",
        "123456789012345678901234567890",
        "123456789012345678901234567891",
        "1e400",
        "10e399",
        "true",
        "false",
        "null",
        "-",
        ".",
        "e5",
        "-E9",
        "+0",
        "00",
        "007",
        "Running",
        "日本",
        "\"7\"",
        "\"open\"",
        "\"\"",
        "\"null\"",
        "\"true\"",
        "\"\\u65e5\\u672c\"",
        "\"0\"",
    ])
}

fn condition() -> impl Strategy<Value = String> {
    (path(), select(vec!["=", "!=", "=="]), wanted())
        .prop_map(|(field, operator, value)| format!("{field}{operator}{value}"))
}

/// Another way to write the same number, so equal values meet as different text.
fn respelled(written: &str, dice: &mut Dice) -> String {
    let whole = !written.contains(['.', 'e', 'E']);
    match (dice.roll(5), whole) {
        (0, true) => format!("{written}.0"),
        (1, true) => format!("{written}0e-1"),
        (2, true) => format!("{written}.000e0"),
        (3, _) if !written.contains(['e', 'E']) => format!("{written}e0"),
        _ => written.to_owned(),
    }
}

/// A different number that a rounding comparison would take for the same one.
fn neighbour(written: &str) -> Option<String> {
    let long = written.len() > 16 && written.bytes().all(|b| b.is_ascii_digit());
    let last = if written.ends_with('0') { '1' } else { '0' };
    long.then(|| format!("{}{last}", &written[..written.len() - 1]))
}

/// A condition about a value that the records really have: walk into one
/// record, through objects and lists, and ask about what is there. Some ask
/// in a way that must match and some in a way that only looks like it.
fn asked(records: &[Json], seed: u64) -> Option<String> {
    let mut dice = Dice(seed);
    let mut here = records.get(dice.pick(records.len()))?;
    let mut path = String::new();
    for _ in 0..4 {
        match here {
            Json::Object(fields) if !fields.is_empty() => {
                let (name, value) = &fields[dice.pick(fields.len())];
                if !path.is_empty() {
                    path.push('.');
                }
                path.push_str(name);
                here = value;
            }
            Json::List(items) if !items.is_empty() && !path.is_empty() => {
                here = &items[dice.pick(items.len())];
            }
            _ => break,
        }
    }
    if path.is_empty() {
        return None;
    }
    let value = match here {
        Json::Text(text) => match dice.roll(4) {
            0 | 1 if !text.starts_with('"') && text != "null" => text.clone(),
            // Text that reads like a number, asked for under another spelling.
            2 if model::weighable(text) => respelled(text, &mut dice),
            _ => here.write(),
        },
        Json::Number(written) => match dice.roll(8) {
            0 => String::new(),
            1 => "-".to_owned(),
            2 => neighbour(written).unwrap_or_else(|| written.clone()),
            // In quotes it asks for text, which a number is not.
            3 => format!("\"{written}\""),
            _ => respelled(written, &mut dice),
        },
        Json::Bool(flag) => flag.to_string(),
        _ => "null".to_owned(),
    };
    let operator = ["=", "=", "=", "!=", "!=", "=="][dice.roll(6)];
    let mark = if dice.roll(5) == 0 { "?" } else { "" };
    Some(format!("{path}{mark}{operator}{value}"))
}

/// Conditions for these records: some about their values, some at random.
fn conditions(records: &[Json], asks: &[u64], random: Vec<String>) -> Vec<String> {
    let mut all: Vec<String> = asks
        .iter()
        .filter_map(|seed| asked(records, *seed))
        .collect();
    all.extend(random);
    all
}

fn profile(rows: &str, keep: &[String], wheres: &[String]) -> Profile {
    Profile {
        format: "compact".into(),
        rows: rows.into(),
        keep: keep.to_vec(),
        wheres: wheres.to_vec(),
        ..Profile::default()
    }
}

/// Compare one answer with what the reference reader expects.
fn check(
    expected: Option<&Json>,
    answer: &Result<engine::Output, String>,
) -> Result<(), TestCaseError> {
    match (expected, answer) {
        (Some(rows), Ok(view)) => {
            let shown = model::parse(&view.text);
            prop_assert!(shown.is_ok(), "the view is not JSON: {}", view.text);
            prop_assert_eq!(shown.map(|s| s.sorted()), Ok(rows.sorted()));
        }
        (None, Err(_)) => (),
        (Some(rows), Err(e)) => prop_assert!(false, "refused, wanted {}: {e}", rows.write()),
        (None, Ok(view)) => prop_assert!(false, "must stop, but gave {}", view.text),
    }
    Ok(())
}

/// Run the built program on this input, in a home of its own.
fn run(args: &[&str], input: &[u8]) -> Result<(Option<i32>, String, String), String> {
    let home = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut command = Command::new(env!("CARGO_BIN_EXE_lyot"));
    // Settings of whoever runs the tests must not reach the program.
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy().into_owned();
        if name.starts_with("LYOT_") || name.starts_with("FIELDKEEP_") {
            command.env_remove(name);
        }
    }
    let mut child = command
        .args(args)
        .env("HOME", home.path())
        .env("LYOT_HOME", home.path().join("lyot"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    // The program may stop reading early, and that is not this test's failure.
    let _ = stdin.write_all(input);
    drop(stdin);
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    Ok((out.status.code(), text(&out.stdout), text(&out.stderr)))
}

proptest! {
    #![proptest_config(config())]

    /// The reference reader agrees with itself, or nothing below means much.
    #[test]
    fn the_reference_reads_what_it_writes(doc in document(), seed: u64) {
        prop_assert_eq!(model::parse(&doc.write()), Ok(doc.clone()));
        prop_assert_eq!(model::parse(&spell(&doc, seed)), Ok(doc));
    }

    /// Compact output parses back to the same data: every digit of every
    /// number, every character of every text, and each list in its order.
    #[test]
    fn compact_holds_the_same_data(doc in document(), seed: u64) {
        let input = spell(&doc, seed);
        let compact = profile("", &[], &[]);
        let view = engine::render(&input, &compact);
        prop_assert!(view.is_ok(), "{:?} for {input}", view.err());
        let view = view.unwrap();
        prop_assert_eq!(model::parse(&view.text).map(|d| d.sorted()), Ok(doc.sorted()));
        // The same input gives the same output, however it was spelled.
        let again = engine::render(&input, &compact).unwrap();
        prop_assert_eq!(&again.text, &view.text);
        prop_assert_eq!(again.output_tokens, view.output_tokens);
        let plain = engine::render(&doc.write(), &compact).unwrap();
        prop_assert_eq!(&plain.text, &view.text);
        // Nothing that moves a cursor or reorders a line reaches the output.
        prop_assert!(!view.text.chars().any(engine::unsafe_char));
    }

    /// Lists and objects nest 64 deep and no deeper, whatever is inside.
    #[test]
    fn nesting_stops_at_the_documented_depth(inner in scalar(), levels in 0_usize..70, shape: u64) {
        let mut doc = inner;
        for level in 0..levels {
            doc = if (shape >> (level % 64)) & 1 == 0 {
                Json::List(vec![doc])
            } else {
                Json::Object(vec![("a".to_owned(), doc)])
            };
        }
        let answer = engine::render(&doc.write(), &profile("", &[], &[]));
        prop_assert_eq!(answer.is_ok(), levels <= 64, "{} levels", levels);
        if let Ok(view) = answer {
            prop_assert_eq!(model::parse(&view.text), Ok(doc));
        }
    }

    /// Table and lines carry the same records as compact, in the same order.
    #[test]
    fn every_format_holds_the_same_records(records in records(), seed: u64) {
        let doc = Json::List(records.clone());
        let input = spell(&doc, seed);
        let lines = Profile { format: "lines".into(), ..Profile::default() };
        if let Ok(view) = engine::render(&input, &lines) {
            let shown: Result<Vec<Json>, _> = view.text.split('\n').map(model::parse).collect();
            prop_assert_eq!(shown.map(|s| Json::List(s).sorted()), Ok(doc.sorted()));
        } else {
            let records_only = records.iter().all(|r| matches!(r, Json::Object(_)));
            prop_assert!(records.is_empty() || !records_only, "lines refused plain records");
        }
        for format in ["table", "auto"] {
            let other = Profile { format: format.into(), ..Profile::default() };
            let Ok(view) = engine::render(&input, &other) else { continue };
            let shown = model::parse(&view.text).unwrap();
            if view.format == "compact" {
                prop_assert_eq!(shown.sorted(), doc.sorted());
                continue;
            }
            prop_assert_eq!(view.format.as_str(), "table");
            let (Some(Json::List(names)), Some(Json::List(rows))) =
                (model::pointer(&shown, "/columns"), model::pointer(&shown, "/rows"))
            else {
                return Err(TestCaseError::fail("a table without columns and rows"));
            };
            let rebuilt: Vec<Json> = rows
                .iter()
                .map(|row| {
                    let Json::List(cells) = row else { return Json::Null };
                    let name = |n: &Json| match n {
                        Json::Text(name) => name.clone(),
                        _ => String::new(),
                    };
                    Json::Object(names.iter().map(name).zip(cells.iter().cloned()).collect())
                })
                .collect();
            prop_assert!(rows.iter().all(|r| matches!(r, Json::List(c) if c.len() == names.len())));
            prop_assert_eq!(Json::List(rebuilt).sorted(), doc.sorted());
        }
    }

    /// A kept value equals the original at that path, records keep their
    /// order, and a required field that a record lacks stops everything.
    #[test]
    fn keep_gives_the_values_at_each_path(
        records in records(), place: usize, keep in keeps(), seed: u64,
    ) {
        let (rows, doc) = placed(records, place);
        let input = spell(&doc, seed);
        let selected = model::select(&doc, &rows, &keep, &[]);
        // With nothing selected the whole document comes back.
        let expected = if rows.is_empty() && keep.is_empty() {
            Some(doc)
        } else {
            selected
        };
        let answer = engine::render(&input, &profile(&rows, &keep, &[]));
        check(expected.as_ref(), &answer)?;
        // Asking twice changes nothing, an error included.
        let again = engine::render(&input, &profile(&rows, &keep, &[]));
        prop_assert_eq!(again.map(|v| v.text), answer.map(|v| v.text));
    }

    /// --where keeps the records that docs/commands.md says it keeps.
    #[test]
    fn where_keeps_the_documented_records(
        records in records(), place: usize,
        asks in vec(any::<u64>(), 0..3), random in vec(condition(), 0..2),
        keep in prop_oneof![Just(vec!["id".to_owned()]), Just(Vec::new()), keeps()],
        seed: u64,
    ) {
        let wheres = conditions(&records, &asks, random);
        prop_assume!(!wheres.is_empty());
        let (rows, doc) = placed(records, place);
        let input = spell(&doc, seed);
        let expected = model::select(&doc, &rows, &keep, &wheres);
        let answer = engine::render(&input, &profile(&rows, &keep, &wheres));
        check(expected.as_ref(), &answer)?;
    }

    /// One field that every record has, so nothing stops: a plain value or a
    /// list of them, asked about in every spelling that could pass for another.
    #[test]
    fn where_weighs_every_spelling(
        values in vec(
            prop_oneof![2 => plain_scalar(), 1 => vec(plain_scalar(), 0..4).prop_map(Json::List)],
            1..6,
        ),
        wanted in wanted(),
        operator in select(vec!["=", "!=", "=="]),
        seed: u64,
    ) {
        let record = |(i, value): (usize, Json)| {
            let id = Json::Number((i + 1).to_string());
            Json::Object(vec![("id".to_owned(), id), ("n".to_owned(), value)])
        };
        let doc = Json::List(values.into_iter().enumerate().map(record).collect());
        let keep = vec!["id".to_owned()];
        let wheres = vec![format!("n{operator}{wanted}")];
        let expected = model::select(&doc, "", &keep, &wheres);
        prop_assert!(expected.is_some(), "every record has both fields");
        let answer = engine::render(&spell(&doc, seed), &profile("", &keep, &wheres));
        check(expected.as_ref(), &answer)?;
    }

    /// One record with a field really called `meta.n` decides how every
    /// record is read, with a mark or without, in --keep and in --where.
    #[test]
    fn one_exact_name_decides_for_every_record(
        fields in vec(
            (
                option::weighted(0.8, plain_scalar()),
                option::weighted(0.5, plain_scalar()),
                option::weighted(0.2, plain_scalar()),
            ),
            1..5,
        ),
        kept in select(vec!["meta.n", "meta.n?", "meta.n??"]),
        asks in vec(any::<u64>(), 0..2),
        seed: u64,
    ) {
        let mut records = Vec::new();
        for (inside, exact, marked) in fields {
            let mut fields = vec![("id".to_owned(), Json::Number((records.len() + 1).to_string()))];
            let meta = |n| ("meta".to_owned(), Json::Object(vec![("n".to_owned(), n)]));
            fields.extend(inside.map(meta));
            fields.extend(exact.map(|n| ("meta.n".to_owned(), n)));
            fields.extend(marked.map(|n| ("meta.n?".to_owned(), n)));
            records.push(Json::Object(fields));
        }
        let wheres = conditions(&records, &asks, Vec::new());
        let doc = Json::List(records);
        let keep = vec!["id".to_owned(), kept.to_owned()];
        let expected = model::select(&doc, "", &keep, &wheres);
        let answer = engine::render(&spell(&doc, seed), &profile("", &keep, &wheres));
        check(expected.as_ref(), &answer)?;
    }

    /// A field that is really called `a.b`, `note?`, `~` or `*` is found by
    /// that exact name, and an empty name is refused, not guessed.
    #[test]
    fn an_exact_name_always_wins(
        names in subsequence(
            vec!["a.b", "a", "a/b", "~", "*", "?", "!", "note?", "x=y", "a.b.c", ".", "é.é?", "0", " "],
            1..8,
        ),
        values in vec(vec(scalar(), 14), 1..4),
        seed: u64,
    ) {
        let record = |values: &Vec<Json>| {
            let all = ["a.b", "a", "a/b", "~", "*", "?", "!", "note?", "x=y", "a.b.c", ".", "é.é?", "0", " "];
            Json::Object(all.iter().map(ToString::to_string).zip(values.iter().cloned()).collect())
        };
        let doc = Json::List(values.iter().map(record).collect());
        let keep: Vec<String> = names.iter().map(ToString::to_string).collect();
        let view = engine::render(&spell(&doc, seed), &profile("", &keep, &[]));
        prop_assert!(view.is_ok(), "{:?}", view.err());
        let shown = model::parse(&view.unwrap().text).unwrap();
        for (i, _) in values.iter().enumerate() {
            for name in &keep {
                let step = name.replace('~', "~0").replace('/', "~1");
                let at = format!("/{i}/{step}");
                prop_assert_eq!(model::pointer(&shown, &at), model::pointer(&doc, &at), "{}", at);
            }
        }
        let nameless = engine::render(&doc.write(), &profile("", &[String::new()], &[]));
        prop_assert!(nameless.is_err());
    }

    /// A name that appears twice in one object stops every command, however
    /// the two are spelled. Picking one would be a quiet wrong answer.
    #[test]
    fn a_repeated_name_always_stops(doc in document(), name in odd_name(), seed: u64) {
        let twice = Json::Object(vec![
            (name.clone(), Json::Number("1".into())),
            ("other".to_owned(), doc),
            (name, Json::Number("2".into())),
        ]);
        let input = spell(&Json::List(vec![twice]), seed);
        let refusal = engine::render(&input, &profile("", &[], &[]));
        prop_assert!(matches!(&refusal, Err(e) if e.starts_with("Duplicate key")), "{refusal:?}");
        prop_assert!(engine::costs(&input).is_err());
        prop_assert!(engine::extract(&input, "/0/other").is_err());
        prop_assert!(Shape::inspect(&input).is_err());
    }

    /// One field by JSON Pointer is the value at that pointer, or an error.
    #[test]
    fn a_pointer_reads_the_exact_value(doc in document(), steps in vec(0..6usize, 0..5), seed: u64) {
        // Walk down by position, then spell the way as a pointer.
        let (mut here, mut pointer) = (&doc, String::new());
        for step in steps {
            match here {
                Json::List(items) if !items.is_empty() => {
                    let i = step % items.len();
                    pointer.push_str(&format!("/{i}"));
                    here = &items[i];
                }
                Json::Object(fields) if !fields.is_empty() => {
                    let (name, value) = &fields[step % fields.len()];
                    pointer.push('/');
                    pointer.push_str(&name.replace('~', "~0").replace('/', "~1"));
                    here = value;
                }
                _ => break,
            }
        }
        let input = spell(&doc, seed);
        match engine::extract(&input, &pointer) {
            Ok(found) => prop_assert_eq!(model::parse(&found).map(|f| f.sorted()), Ok(here.sorted())),
            // A pointer may not carry control characters, whatever the name.
            Err(_) => prop_assert!(pointer.chars().any(engine::unsafe_char) || pointer.len() > 2048),
        }
        let beyond = format!("{pointer}/{CANARY}");
        prop_assert!(engine::extract(&input, &beyond).is_err());
    }

    /// Bytes become text the same way for both readers, with any number of
    /// byte order marks, and UTF-16 input gives the same view as UTF-8.
    #[test]
    fn bytes_are_read_as_the_reference_reads_them(
        marks in 0..4usize, wide: bool, tail in vec(any::<u8>(), 0..24), doc in document(),
    ) {
        let mut data = if wide { vec![0xff, 0xfe] } else { b"\xef\xbb\xbf".repeat(marks) };
        data.extend_from_slice(&tail);
        prop_assert_eq!(engine::text(data.clone()), model::decode(&data));
        let text = doc.write();
        let mut utf16 = vec![0xff, 0xfe];
        utf16.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        prop_assert_eq!(engine::text(utf16), Some(text.clone()));
        let mut marked = b"\xef\xbb\xbf".repeat(marks);
        marked.extend_from_slice(text.as_bytes());
        prop_assert_eq!(engine::text(marked), Some(text));
    }

    /// Errors and hints name fields, never values. `lyot try` is the same.
    #[test]
    fn errors_hints_and_costs_never_show_a_value(
        records in records(), place: usize, keep in keeps(),
        asks in vec(any::<u64>(), 0..2), random in vec(condition(), 0..2),
        wrong in select(vec!["", "/nope", "/items/9", "x"]),
        seed: u64,
    ) {
        let wheres = conditions(&records, &asks, random);
        // Mark every text and number, so that any of them stands out.
        fn mark(doc: &Json) -> Json {
            match doc {
                Json::Text(text) => Json::Text(format!("{CANARY}{text}")),
                Json::Number(_) => Json::Number(CANARY_NUMBER.to_owned()),
                Json::List(items) => Json::List(items.iter().map(mark).collect()),
                Json::Object(fields) => {
                    Json::Object(fields.iter().map(|(n, v)| (n.clone(), mark(v))).collect())
                }
                other => other.clone(),
            }
        }
        let (rows, doc) = placed(records, place);
        let input = spell(&mark(&doc), seed);
        for rows in [rows.as_str(), wrong] {
            let p = profile(rows, &keep, &wheres);
            let leaks = |text: &str| text.contains(CANARY) || text.contains(CANARY_NUMBER);
            if let Err(e) = engine::render(&input, &p) {
                prop_assert!(!leaks(&e), "{e}");
            }
            if let Some(hint) = engine::guide(&input, &p) {
                prop_assert!(!leaks(&hint), "{hint}");
                prop_assert!(!hint.chars().any(|c| c != '\n' && engine::unsafe_char(c)));
            }
        }
        if let Ok(costs) = engine::costs(&input) {
            let report = serde_json::to_string(&costs).unwrap();
            prop_assert!(!report.contains(CANARY) && !report.contains(CANARY_NUMBER), "{report}");
        }
    }

    /// What `lyot try` counts adds up to the whole input, and the filter it
    /// suggests works and costs exactly what it says.
    #[test]
    fn try_adds_up_and_its_promise_is_measured(
        doc in prop_oneof![document(), records().prop_map(|r| placed(r, 1).1)], seed: u64,
    ) {
        let input = spell(&doc, seed);
        let costs = engine::costs(&input);
        prop_assert!(costs.is_ok(), "{:?}", costs.err());
        let costs = costs.unwrap();
        let listed: usize = costs.fields.iter().map(|f| f.tokens).sum();
        prop_assert_eq!(listed + costs.unlisted_tokens + costs.outside_tokens, costs.input_tokens);
        prop_assert!(model::pointer(&doc, &costs.rows).is_some());
        if let Some(suggested) = costs.suggestion {
            let p = if suggested.keep.is_empty() {
                profile("", &[], &[])
            } else {
                Profile { format: "auto".into(), ..profile(&costs.rows, &suggested.keep, &[]) }
            };
            let view = engine::render(&input, &p);
            prop_assert!(view.is_ok(), "the suggested filter fails: {:?}", view.err());
            prop_assert_eq!(view.unwrap().output_tokens, suggested.output_tokens);
        }
    }

    /// A document matches the shape learned from it, and a shape survives
    /// being stored and read back.
    #[test]
    fn a_document_matches_its_own_shape(doc in document(), seed: u64) {
        let input = spell(&doc, seed);
        let Ok(shape) = Shape::inspect(&input) else { return Ok(()) };
        prop_assert_eq!(shape.diff(&shape).count, 0);
        let stored: Shape = serde_json::from_str(&shape.canonical().unwrap()).unwrap();
        prop_assert_eq!(stored.fingerprint(), shape.fingerprint());
        let again = Shape::inspect(&doc.write()).unwrap();
        prop_assert_eq!(again.fingerprint(), shape.fingerprint());
        let guarded = engine::guarded(&input, &profile("", &[], &[]), Some(&shape));
        prop_assert!(guarded.is_ok(), "{:?}", guarded.err());
    }
}

proptest! {
    #![proptest_config(config())]

    /// From the command line: a kept field that a record lacks gives exit
    /// code 2 and nothing on stdout. Otherwise the result is the reference's.
    #[test]
    fn the_program_stops_with_2_and_no_result(
        records in records(), place: usize, keep in keeps(),
        asks in vec(any::<u64>(), 0..2), random in vec(condition(), 0..2),
        seed: u64, turn in 0_u8..8,
    ) {
        // Starting the program is slow, so one case in eight does. A smaller
        // count in the settings would not do: PROPTEST_CASES replaces it.
        if turn != 0 {
            return Ok(());
        }
        let wheres = conditions(&records, &asks, random);
        let (rows, doc) = placed(records, place);
        let input = spell(&doc, seed);
        let expected = model::select(&doc, &rows, &keep, &wheres);
        let mut args = vec!["--stateless".to_owned(), "--format=compact".to_owned()];
        if !rows.is_empty() {
            args.push(format!("--rows={rows}"));
        }
        if !keep.is_empty() {
            args.push(format!("--keep={}", keep.join(",")));
        }
        args.extend(wheres.iter().map(|w| format!("--where={w}")));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let (code, stdout, stderr) = run(&args, input.as_bytes()).unwrap();
        // With nothing selected the whole document comes back.
        let whole = rows.is_empty() && keep.is_empty() && wheres.is_empty();
        match expected {
            _ if whole => {
                prop_assert_eq!(code, Some(0), "{}", stderr);
                prop_assert_eq!(model::parse(&stdout).map(|d| d.sorted()), Ok(doc.sorted()));
            }
            Some(rows) => {
                prop_assert_eq!(code, Some(0), "{}", stderr);
                prop_assert_eq!(model::parse(&stdout).map(|d| d.sorted()), Ok(rows.sorted()));
            }
            None => {
                prop_assert_eq!(code, Some(2), "{}", stderr);
                prop_assert_eq!(stdout, "");
                prop_assert!(stderr.starts_with("E_INVALID  "), "{}", stderr);
            }
        }
    }
}
