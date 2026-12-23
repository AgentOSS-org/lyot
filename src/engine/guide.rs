//! Explain a selection that a person just typed. Only key names from their own
//! input appear here, never values. Saved rules keep the shorter engine errors.
use super::{Profile, document::Node, profile::unsafe_char};
use std::fmt::Write;

const NAMES: usize = 40;
const ROWS: usize = 5;
/// Enough for a GraphQL response, such as /data/repository/issues/nodes.
const DEPTH: usize = 5;

/// Return nothing when every row and field in the selection resolves.
pub fn guide(input: &str, p: &Profile) -> Option<String> {
    let doc = Node::parse(input).ok()?;
    let Some(target) = doc.at(&p.rows) else {
        return Some(rows(&doc, &p.rows));
    };
    let records = match target {
        Node::Array(items) => items.as_slice(),
        Node::Object(_) => std::slice::from_ref(target),
        _ => return None,
    };
    let (key, record) = records.iter().find_map(|record| {
        let missing = |key: &&String| record.field(key).is_none();
        let key = p.keep.iter().chain(&p.remove).find(missing)?;
        Some((key, record))
    })?;
    let Node::Object(fields) = record else {
        return None;
    };
    let mut out = String::new();
    let found = records.iter().filter(|r| r.field(key).is_some()).count();
    if found > 0 {
        let _ = writeln!(
            out,
            "{} is in {found} of {} records. Every record needs each selected field.",
            quote(key),
            records.len()
        );
    } else {
        let _ = write!(out, "No field is called {}.", quote(key));
        let parent = key.trim_start_matches('/').split(['.', '/']).next();
        if let Some(parent) = parent.filter(|s| *s != key && fields.contains_key(*s)) {
            let _ = write!(
                out,
                " Nested paths do not work here. Keep {} for the whole value.",
                quote(parent)
            );
        } else if let Some(name) = nearest(key, fields.keys()) {
            let _ = write!(out, " Did you mean {}?", quote(name));
        }
        out.push('\n');
    }
    let _ = write!(out, "Fields: {}", names(fields.keys()));
    if p.rows.is_empty() && !matches!(doc, Node::Array(_)) {
        lists(&doc, &mut out);
    }
    Some(out)
}

fn rows(doc: &Node<'_>, pointer: &str) -> String {
    let mut out = format!("Nothing is at {}.", quote(pointer));
    // Name the step that failed, using the deepest part that does resolve.
    let mut parent = pointer;
    while let Some((head, _)) = parent.rsplit_once('/') {
        parent = head;
        if doc.at(parent).is_some() {
            break;
        }
    }
    match doc.at(parent) {
        Some(Node::Object(fields)) => {
            let step = pointer[parent.len()..].trim_start_matches('/');
            let step = step.split('/').next().unwrap_or_default();
            if let Some(name) = nearest(step, fields.keys()) {
                let path = format!("{parent}/{}", escape(name));
                let _ = write!(out, " Did you mean {}?", quote(&path));
            }
            let _ = write!(out, "\nFields there: {}", names(fields.keys()));
        }
        Some(Node::Array(_)) if parent.is_empty() => {
            out.push_str(" The input is already a list. Leave out --rows.");
        }
        Some(Node::Array(items)) => {
            let _ = write!(
                out,
                " {} is a list of {}. Select it, or add an index such as /0.",
                quote(parent),
                items.len()
            );
        }
        _ => (),
    }
    lists(doc, &mut out);
    out
}

/// Arrays of objects reachable through object keys alone, nearest first. An
/// array can still hold other values after its first object.
pub(super) fn record_lists<'a>(doc: &'a Node<'a>) -> Vec<(Vec<String>, &'a [Node<'a>])> {
    let mut found = Vec::new();
    let mut level = vec![(Vec::new(), doc)];
    for _ in 0..DEPTH {
        let mut next = Vec::new();
        for (path, node) in level {
            let Node::Object(fields) = node else { continue };
            for (key, value) in fields {
                if !printable(key) {
                    continue;
                }
                let mut path: Vec<String> = path.clone();
                path.push(key.clone());
                match value {
                    Node::Array(items) if matches!(items.first(), Some(Node::Object(_))) => {
                        found.push((path, items.as_slice()));
                    }
                    Node::Object(_) => next.push((path, value)),
                    _ => (),
                }
            }
        }
        level = next;
    }
    found
}

pub(super) fn pointer(path: &[String]) -> String {
    path.iter().map(|key| format!("/{}", escape(key))).collect()
}

fn lists(doc: &Node<'_>, out: &mut String) {
    let found: Vec<_> = record_lists(doc)
        .iter()
        .take(ROWS)
        .map(|(path, items)| format!("--rows {} ({})", shell(&pointer(path)), items.len()))
        .collect();
    if !found.is_empty() {
        let _ = write!(out, "\nLists of records: {}", found.join(", "));
    }
}

fn names<'a>(keys: impl ExactSizeIterator<Item = &'a String>) -> String {
    let total = keys.len();
    let shown: Vec<_> = keys
        .filter(|k| printable(k))
        .take(NAMES)
        .map(String::as_str)
        .collect();
    let rest = total - shown.len();
    match (shown.is_empty(), rest) {
        (true, 0) => "none".into(),
        (true, _) => format!("{rest} with long or unusual names"),
        (false, 0) => shown.join(", "),
        (false, _) => format!("{} and {rest} more", shown.join(", ")),
    }
}

pub(super) fn printable(key: &str) -> bool {
    !key.is_empty() && key.len() <= 64 && !key.chars().any(unsafe_char)
}

fn quote(text: &str) -> String {
    let short: String = text.chars().take(80).collect();
    format!("\"{}\"", super::escape_controls(&short))
}

pub(super) fn escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// Quote one argument for a POSIX shell. A leading ~ would name a home.
pub(super) fn shell(path: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"/_.,-~".contains(&b);
    if !path.is_empty() && !path.starts_with('~') && path.bytes().all(plain) {
        path.into()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

fn nearest<'a>(wanted: &str, keys: impl Iterator<Item = &'a String>) -> Option<&'a str> {
    let wanted = wanted.to_lowercase();
    // Short names need a closer match, or everything looks like a typo.
    let limit = match wanted.chars().count() {
        0..=2 => 0,
        3..=5 => 1,
        _ => 2,
    };
    keys.filter(|k| printable(k))
        .map(|k| (distance(&wanted, &k.to_lowercase()), k.as_str()))
        .filter(|(d, _)| *d <= limit)
        .min()
        .map(|(_, k)| k)
}

/// Edit distance where swapping two neighbours counts as one slip.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<_>, Vec<_>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 2 || a.len() > 64 {
        return usize::MAX;
    }
    let mut grid = vec![vec![0; b.len() + 1]; a.len() + 1];
    for i in 0..=a.len() {
        for j in 0..=b.len() {
            grid[i][j] = if i == 0 || j == 0 {
                i + j
            } else {
                let swap = usize::from(a[i - 1] != b[j - 1]);
                let mut best = (grid[i - 1][j - 1] + swap)
                    .min(grid[i - 1][j] + 1)
                    .min(grid[i][j - 1] + 1);
                if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                    best = best.min(grid[i - 2][j - 2] + 1);
                }
                best
            };
        }
    }
    grid[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(input: &str, rows: &str, keep: &[&str]) -> String {
        let p = Profile {
            rows: rows.into(),
            keep: keep.iter().map(ToString::to_string).collect(),
            ..Profile::default()
        };
        assert!(crate::engine::render(input, &p).is_err());
        guide(input, &p).expect("guidance")
    }

    const RUNS: &str = r#"{"total":2,"runs":[{"name":"private-1","sha":"x"},{"name":"private-2","sha":"y","note":"z"}]}"#;

    #[test]
    fn wrong_fields_name_the_choices_without_values() {
        let text = check(RUNS, "/runs", &["nmae"]);
        assert!(
            text.contains(r#"called "nmae". Did you mean "name"?"#),
            "{text}"
        );
        assert!(text.ends_with("Fields: name, sha"), "{text}");
        assert!(!text.contains("private"));
        let text = check(RUNS, "", &["name"]);
        assert!(text.contains("Fields: runs, total\nLists of records: --rows /runs (2)"));
        let text = check(RUNS, "/runs", &["note"]);
        assert!(
            text.starts_with(r#""note" is in 1 of 2 records."#),
            "{text}"
        );
        for nested in ["meta.name", "/meta/name"] {
            let text = check(r#"[{"meta":{"name":"x"}}]"#, "", &[nested]);
            assert!(
                text.contains(r#"Keep "meta" for the whole value."#),
                "{text}"
            );
        }
    }

    #[test]
    fn wrong_rows_point_to_the_nearest_list() {
        let text = check(RUNS, "/run", &["name"]);
        assert!(text.contains(r#"Did you mean "/runs"?"#), "{text}");
        assert!(check("[{\"a\":1}]", "/", &["a"]).contains("Leave out --rows"));
        assert!(check(RUNS, "/runs/9", &["name"]).contains(r#""/runs" is a list of 2"#));
        let odd = check(r#"{"a b/c":[{"x":1}]}"#, "/q", &["x"]);
        assert!(odd.contains("--rows '/a b~1c' (1)"), "{odd}");
    }

    #[test]
    fn output_is_bounded_and_printable() {
        let mut keys: Vec<_> = (0..500).map(|i| format!("\"k{i:03}\":0")).collect();
        keys.push(r#""\u001b[31m":0"#.into());
        let text = check(&format!("{{{}}}", keys.join(",")), "", &["zzzzzzzz"]);
        assert!(text.ends_with("and 461 more"), "{text}");
        assert!(text.len() < 400 && !text.contains('\u{1b}'));
        let p = Profile::default();
        assert!(guide(RUNS, &p).is_none() && guide("{bad", &p).is_none());
    }
}
