//! Shared by the fuzz targets: the plain reference reader that the property
//! tests use too, and the checks that every target repeats.
#[path = "../../tests/model/mod.rs"]
pub mod model;

use lyot::engine::{self, Output, Profile};
use model::{Flaw, Json};

/// Refusals that say nothing about the selection. Fuzz inputs are far too
/// small for the size limits, so only the tokenizer's own limit is left.
pub fn unrelated(error: &str) -> bool {
    error.starts_with("Tokenizer limit reached")
}

/// The longest number as written. The reader stops at very long integers.
fn longest_number(doc: &Json) -> usize {
    match doc {
        Json::Number(written) => written.len(),
        Json::List(items) => items.iter().map(longest_number).max().unwrap_or(0),
        Json::Object(fields) => fields.iter().map(|f| longest_number(&f.1)).max().unwrap_or(0),
        _ => 0,
    }
}

/// Whether Lyot must refuse this text, going by what it documents: one
/// complete JSON value, unique names, 64 levels, and long integers as text.
pub fn refused(text: &str) -> bool {
    match model::parse(text) {
        Err(Flaw::Syntax | Flaw::Deep) => true,
        Ok(doc) => doc.levels() > 64 || doc.repeats() || longest_number(&doc) > 4300,
    }
}

/// Whether this is one of the documented reasons to refuse a document. Lyot
/// reads front to back and names the first problem it meets.
pub fn document_error(error: &str) -> bool {
    [
        "Invalid JSON at ",
        "Duplicate key at ",
        "Document is too complex.",
        "Number exceeds the parser limit at ",
    ]
    .iter()
    .any(|start| error.starts_with(start))
}

/// Render twice and insist on the same answer, then return it.
pub fn render(text: &str, profile: &Profile) -> Result<Output, String> {
    let first = engine::render(text, profile);
    let second = engine::render(text, profile);
    match (&first, &second) {
        (Ok(a), Ok(b)) => {
            assert_eq!(a.text, b.text, "the same input gave two outputs");
            assert_eq!(
                (a.input_tokens, a.output_tokens, &a.format, &a.notes),
                (b.input_tokens, b.output_tokens, &b.format, &b.notes)
            );
            assert_eq!((&a.fields, &a.omitted), (&b.fields, &b.omitted));
        }
        (Err(a), Err(b)) => assert_eq!(a, b, "the same input gave two errors"),
        _ => panic!("the same input both passed and failed"),
    }
    first
}

/// Every view must be text that a reader of that format can take apart again.
pub fn well_formed(view: &Output) {
    match view.format.as_str() {
        "compact" | "table" => {
            assert!(model::parse(&view.text).is_ok(), "{} is not JSON", view.format);
        }
        "lines" => {
            for line in view.text.split('\n') {
                assert!(model::parse(line).is_ok(), "a line is not JSON");
            }
        }
        "chat" | "original" => (),
        other => panic!("unknown format {other}"),
    }
    // Nothing that can move the cursor or reorder text reaches a terminal.
    let stray = |c: char| c != '\n' && engine::unsafe_char(c);
    assert!(view.format == "original" || !view.text.chars().any(stray));
}

/// The view a host shows. It may end with one line that says fields are hidden.
pub fn presented(text: &str, profile: &Profile, introduce: bool) {
    const NOTICE: &str = "\n[Lyot may hide fields. Use `lyot more` to inspect or tune.]";
    let Ok((mut view, hinted)) = engine::present(text, profile, None, introduce) else {
        return;
    };
    assert!(introduce || !hinted, "a hint nobody asked for");
    if hinted {
        let Some(body) = view.text.strip_suffix(NOTICE) else {
            panic!("the hint is not where a host expects it");
        };
        view.text = body.to_owned();
    }
    if view.format == "original" {
        assert_eq!(view.text, text, "the original was changed");
    }
    well_formed(&view);
}

/// A request in the readable form that the seeds use: one option per line,
/// then a line of three dashes, then the JSON.
///
/// ```text
/// rows=/items
/// keep=id,note?
/// where=state=open
/// ---
/// {"items":[{"id":1,"state":"open"}]}
/// ```
pub fn request(data: &[u8]) -> Option<(Profile, String)> {
    let text = std::str::from_utf8(data).ok()?;
    let (head, body) = text.split_once("\n---\n")?;
    let mut p = Profile {
        format: "compact".into(),
        ..Profile::default()
    };
    let list = |value: &str| -> Vec<String> {
        if value.is_empty() {
            Vec::new()
        } else {
            value.split(',').map(str::to_owned).collect()
        }
    };
    for line in head.split('\n') {
        let Some((option, value)) = line.split_once('=') else {
            continue;
        };
        match option {
            "rows" => p.rows = value.into(),
            "keep" => p.keep = list(value),
            "remove" => p.remove = list(value),
            "retain" => p.retain = list(value),
            "where" => p.wheres.push(value.into()),
            "format" => p.format = value.into(),
            "tokenizer" => p.tokenizer = value.into(),
            "max_tokens" => p.max_tokens = value.parse().ok(),
            "rename" | "transform" => {
                let Some((from, to)) = value.split_once(':') else {
                    continue;
                };
                let rules = if option == "rename" {
                    &mut p.rename
                } else {
                    &mut p.transform
                };
                rules.insert(from.into(), to.into());
            }
            _ => (),
        }
    }
    Some((p, body.to_owned()))
}
