//! Explain a selection that does not match its input, so the next attempt can.
//! Only key names from that input appear here, never values.
use super::{
    Profile,
    costs::alike,
    document::Node,
    profile::unsafe_char,
    select::{Column, Condition, Selection, bare, split},
};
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
    let absent = |key: &&String| bare(key) == key.as_str() && doc.field(key).is_none();
    if let Some(key) = p.retain.iter().find(absent) {
        return Some(unknown(key, &doc, "retain"));
    }
    let records = match target {
        Node::Array(items) => items.as_slice(),
        Node::Object(_) => std::slice::from_ref(target),
        _ => return None,
    };
    let selection = Selection::new(p, records);
    let conditions = Condition::all(p, records);
    let gone = |c: &&Column<'_>| c.optional && !c.seen(records);
    let tested = conditions.iter().map(|c| &c.column);
    let every = selection.columns.iter().all(|c| gone(&c));
    let kept = selection.columns.first().filter(|_| every);
    if let Some(record) = records.first()
        && let Some(column) = tested.clone().find(gone).or(kept)
    {
        return Some(first(&doc, p, unknown(column.path, record, "keep")));
    }
    for column in tested.chain(&selection.columns) {
        let has = |r: &&Node<'_>| column.get(r).is_some();
        if let Some(record) = records.iter().find(|r| !has(r)) {
            let found = records.iter().filter(has).count();
            let mark = format!("{}?", column.path);
            let fix = format!("Use {} to show null where it is missing.", quote(&mark));
            return Some(match found {
                0 => first(&doc, p, unknown(column.path, record, "keep")),
                _ => partial(column.path, found, records.len(), &fix),
            });
        }
    }
    let rules = p.rename.keys().chain(p.transform.keys());
    let rules = rules
        .filter(|_| p.keep.is_empty())
        .map(|k| (k.as_str(), false));
    let removed = selection.removed.iter().map(|c| (c.path, true));
    let removed = removed.filter(|(k, _)| !p.remove.iter().any(|r| r != k && bare(r) == *k));
    for (key, exclude) in removed.chain(rules) {
        let has = |r: &&Node<'_>| r.field(key).is_some();
        if let Some(record) = records.iter().find(|r| !has(r)) {
            let found = records.iter().filter(has).count();
            let fix = match exclude {
                true => format!("Use {} to allow that.", quote(&format!("{key}?"))),
                false => "Every record needs it.".into(),
            };
            return Some(match found {
                0 => first(&doc, p, unknown(key, record, "exclude")),
                _ => partial(key, found, records.len(), &fix),
            });
        }
    }
    None
}

/// Name optional fields that nothing in this input has. A typo looks the same.
pub(super) fn unseen(doc: &Node<'_>, p: &Profile) -> Vec<String> {
    let mut out = Vec::new();
    let mut note = |place: &str, key: &str, like: &Node<'_>| {
        let mut text = format!("No {place} has {}, so it shows null.", quote(key));
        text.push_str(&did_you_mean(&similar(key, like)));
        out.push(text);
    };
    for key in p.retain.iter().filter(|k| bare(k) != k.as_str()) {
        if doc.field(key).is_none() && doc.field(bare(key)).is_none() {
            note("top-level field", bare(key), doc);
        }
    }
    let records = match doc.at(&p.rows) {
        Some(Node::Array(items)) => items.as_slice(),
        Some(node) => std::slice::from_ref(node),
        None => &[],
    };
    let Some(record) = records.first() else {
        return out;
    };
    for column in Selection::new(p, records).columns {
        if column.optional && !column.seen(records) {
            note("record here", column.path, record);
        }
    }
    out
}

fn partial(key: &str, found: usize, total: usize, fix: &str) -> String {
    format!("{} is in {found} of {total} records. {fix}", quote(key))
}

/// Point at record lists too when the whole document was taken as one record.
fn first(doc: &Node<'_>, p: &Profile, mut text: String) -> String {
    if p.rows.is_empty() && !matches!(doc, Node::Array(_)) {
        lists(doc, &mut text);
    }
    text
}

/// Say what is missing, where the path stopped and which names are there.
fn unknown(key: &str, record: &Node<'_>, option: &str) -> String {
    let (parent, step, node) = deepest(record, key);
    if option != "keep" && !parent.is_empty() {
        return format!(
            "--{option} takes whole fields, such as {}. Use --keep to pick nested ones.",
            quote(key.split('.').next().unwrap_or(key))
        );
    }
    let Node::Object(fields) = node else {
        return format!(
            "{} holds a single value, so there is no {} inside it.",
            quote(&parent),
            quote(step)
        );
    };
    let mut out = if parent.is_empty() {
        format!("No field is called {}.", quote(key))
    } else {
        format!("{} has no field called {}.", quote(&parent), quote(step))
    };
    if alike(fields) {
        // Names of entries would only mislead.
    } else if option == "keep" {
        out.push_str(&did_you_mean(&similar(key, record)));
    } else if let Some(name) = nearest(key, fields.keys()) {
        out.push_str(&did_you_mean(&[name.to_owned()]));
    }
    let place = if parent.is_empty() {
        String::new()
    } else {
        format!(" in {}", quote(&parent))
    };
    // Entries keyed by name are data more than fields, and there can be many.
    let _ = if alike(fields) {
        write!(
            out,
            "\nThere are {} entries keyed by name{place}. lyot try shows how to list them.",
            fields.len()
        )
    } else {
        write!(out, "\nFields{place}: {}", names(fields.keys()))
    };
    out
}

/// Follow a dotted path as far as it goes, using the first entry of any list.
fn deepest<'n, 'k>(record: &'n Node<'n>, path: &'k str) -> (String, &'k str, &'n Node<'n>) {
    let (mut node, mut rest, mut parent) = (record, path, String::new());
    while let Node::Object(fields) = node
        && let Some((name, Some(next))) = split(fields, rest)
        && let Some(mut inner) = fields.get(name)
    {
        while let Node::Array(items) = inner
            && let Some(item) = items.first()
        {
            inner = item;
        }
        if !parent.is_empty() {
            parent.push('.');
        }
        parent.push_str(name);
        (node, rest) = (inner, next);
    }
    (parent, rest, node)
}

/// Names this path may have meant: another separator, a slip, or a name that
/// exists further inside.
fn similar(path: &str, record: &Node<'_>) -> Vec<String> {
    let found = |path: &str| {
        let (_, rest, node) = deepest(record, path);
        node.field(rest).is_some()
    };
    let dotted = path.trim_start_matches('/').replace('/', ".");
    if dotted != path && found(&dotted) {
        return vec![dotted];
    }
    let (parent, step, node) = deepest(record, path);
    let Node::Object(fields) = node else {
        return Vec::new();
    };
    if let Some(name) = nearest(step, fields.keys()) {
        return vec![join(&parent, name)];
    }
    // Breadth first, so the closest match comes first.
    let mut level = vec![(parent, node)];
    for _ in 0..DEPTH {
        let mut next = Vec::new();
        let mut names = Vec::new();
        for (parent, node) in level {
            let Node::Object(fields) = node else { continue };
            for (name, mut inner) in fields.iter().filter(|(k, _)| printable(k)) {
                while let Node::Array(items) = inner
                    && let Some(item) = items.first()
                {
                    inner = item;
                }
                let path = join(&parent, name);
                if inner.field(step).is_some() {
                    names.push(join(&path, step));
                }
                next.push((path, inner));
            }
        }
        if !names.is_empty() {
            names.truncate(3);
            return names;
        }
        level = next;
    }
    Vec::new()
}

fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.into()
    } else {
        format!("{parent}.{name}")
    }
}

fn did_you_mean(names: &[String]) -> String {
    if names.is_empty() {
        return String::new();
    }
    let names: Vec<_> = names.iter().map(|n| quote(n)).collect();
    format!(" Did you mean {}?", names.join(" or "))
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
pub fn shell(path: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"/_.,-~".contains(&b);
    if !path.is_empty() && !path.starts_with('~') && path.bytes().all(plain) {
        path.into()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// The closest name, if it is close enough to be a slip.
pub fn nearest<'a>(wanted: &str, keys: impl Iterator<Item = &'a String>) -> Option<&'a str> {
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
        assert_eq!(
            text,
            r#""note" is in 1 of 2 records. Use "note?" to show null where it is missing."#
        );
    }

    #[test]
    fn nested_names_are_found_and_corrected() {
        let input = r#"[{"id":1,"meta":{"name":"private","tags":[{"key":"private"}]}}]"#;
        for (wanted, answer) in [
            ("/meta/name", r#"Did you mean "meta.name"?"#),
            ("name", r#"Did you mean "meta.name"?"#),
            ("key", r#"Did you mean "meta.tags.key"?"#),
            (
                "meta.nmae",
                r#""meta" has no field called "nmae". Did you mean "meta.name"?"#,
            ),
            ("meta.x", "Fields in \"meta\": name, tags"),
            (
                "id.x",
                r#""id" holds a single value, so there is no "x" inside it."#,
            ),
        ] {
            let text = check(input, "", &[wanted]);
            assert!(text.contains(answer), "{wanted}: {text}");
            assert!(!text.contains("private"), "{text}");
        }
        let p = Profile {
            remove: vec!["meta.name".into()],
            ..Profile::default()
        };
        assert!(guide(input, &p).unwrap().contains("Use --keep to pick"));
    }

    #[test]
    fn entries_keyed_by_name_are_counted_not_listed() {
        let entry = |i| format!(r#""private-{i}":{{"plan":{i},"seats":1}}"#);
        let text = (0..6).map(entry).collect::<Vec<_>>().join(",");
        let text = check(&format!("{{{text}}}"), "", &["plan?x"]);
        assert!(
            text.contains("There are 6 entries keyed by name."),
            "{text}"
        );
        assert!(!text.contains("private"), "{text}");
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
