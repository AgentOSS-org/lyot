//! What each selected name means for the records at hand. An exact field name
//! always wins, so odd names keep working. Otherwise a trailing ? allows
//! records without the field, and dots reach into objects and lists.
use super::{
    Profile,
    document::{Fields, Node},
};
use serde::Serialize;

/// The name without the mark that lets some records lack it.
pub fn bare(name: &str) -> &str {
    name.strip_suffix('?')
        .filter(|s| !s.is_empty())
        .unwrap_or(name)
}

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Value<'a> {
    Node(&'a Node<'a>),
    /// One value per entry, from a path that crosses a list.
    List(Vec<Self>),
    Null,
}

pub(super) struct Column<'a> {
    /// As the profile spells it.
    pub key: &'a str,
    /// What to look for. Also the output name, unless a rename replaces it.
    pub path: &'a str,
    pub optional: bool,
    exact: bool,
}

impl<'a> Column<'a> {
    fn new(key: &'a str, records: &[Node<'_>]) -> Self {
        let known = |name: &str| records.iter().any(|r| r.field(name).is_some());
        if known(key) {
            return Self {
                key,
                path: key,
                optional: false,
                exact: true,
            };
        }
        let path = bare(key);
        Self {
            key,
            path,
            optional: path != key,
            exact: path != key && known(path),
        }
    }

    /// Nothing means that the record lacks a required field.
    pub fn get(&self, record: &'a Node<'a>) -> Option<Value<'a>> {
        if self.exact {
            let missing = self.optional.then_some(Value::Null);
            return record.field(self.path).map(Value::Node).or(missing);
        }
        find(record, self.path, self.optional)
    }

    /// Whether some record has it. If every parent is null or empty, nothing
    /// shows that it is missing either.
    pub fn seen(&self, records: &'a [Node<'a>]) -> bool {
        let unproven = |r| find(r, self.path, false).is_some();
        self.exact || records.iter().any(|r| partly(r, self.path)) || records.iter().all(unproven)
    }

    /// Whether this record has it, if only in some entries of a list.
    pub fn reaches(&self, record: &Node<'_>) -> bool {
        partly(record, self.path)
    }

    /// Where this column starts in one record, and the rest of its path.
    pub fn enter(&self, fields: &Fields<'_>) -> Option<(&'a str, Option<&'a str>)> {
        if self.exact {
            return fields.contains_key(self.path).then_some((self.path, None));
        }
        split(fields, self.path)
    }
}

/// Every selected column, and the names to leave out if there is no selection.
pub(super) struct Selection<'a> {
    pub columns: Vec<Column<'a>>,
    pub removed: Vec<Column<'a>>,
}

impl<'a> Selection<'a> {
    pub fn new(p: &'a Profile, records: &[Node<'_>]) -> Self {
        let all = |keys: &'a [String]| keys.iter().map(|k| Column::new(k, records)).collect();
        Self {
            columns: all(&p.keep),
            removed: all(&p.remove),
        }
    }

    pub fn drops(&self, name: &str) -> bool {
        self.removed.iter().any(|c| c.path == name)
    }
}

/// Split a path at the first field that exists. A name may itself have dots,
/// as in metadata.labels.app.kubernetes.io/name.
pub(super) fn split<'p>(fields: &Fields<'_>, path: &'p str) -> Option<(&'p str, Option<&'p str>)> {
    if fields.contains_key(path) {
        return Some((path, None));
    }
    path.match_indices('.')
        .map(|(i, _)| (&path[..i], Some(&path[i + 1..])))
        .find(|(head, _)| fields.contains_key(head))
}

fn find<'a>(node: &'a Node<'a>, path: &str, optional: bool) -> Option<Value<'a>> {
    let missing = optional.then_some(Value::Null);
    let Node::Object(fields) = node else {
        return missing;
    };
    match split(fields, path) {
        Some((name, None)) => fields.get(name).map(Value::Node),
        Some((name, Some(rest))) => inside(fields.get(name)?, rest, optional),
        None => missing,
    }
}

fn inside<'a>(node: &'a Node<'a>, path: &str, optional: bool) -> Option<Value<'a>> {
    match node {
        Node::Array(items) => items
            .iter()
            .map(|item| inside(item, path, optional))
            .collect::<Option<_>>()
            .map(Value::List),
        node if node.is_null() => Some(Value::Null),
        node => find(node, path, optional),
    }
}

/// Whether some entries of a crossed list have it, though others do not.
fn partly(node: &Node<'_>, path: &str) -> bool {
    match node {
        Node::Array(items) => items.iter().any(|item| partly(item, path)),
        Node::Object(fields) => match split(fields, path) {
            Some((_, None)) => true,
            Some((name, Some(rest))) => fields.get(name).is_some_and(|n| partly(n, rest)),
            None => false,
        },
        _ => false,
    }
}

/// Whether any object in this input has a field that this name could mean.
pub(super) fn mentions(node: &Node<'_>, name: &str) -> bool {
    match node {
        Node::Array(items) => items.iter().any(|item| mentions(item, name)),
        Node::Object(fields) => {
            partly(node, name) || fields.values().any(|inner| mentions(inner, name))
        }
        _ => false,
    }
}

/// Whether there is a value. For a path that crosses a list, one entry with a
/// value is enough.
fn present(value: &Value<'_>) -> bool {
    match value {
        Value::Null => false,
        Value::List(items) => items.iter().any(present),
        Value::Node(node) => !node.is_null(),
    }
}

/// One test that a record must pass, such as conclusion!=success.
pub(super) struct Condition<'a> {
    pub column: Column<'a>,
    /// Written with a ?, so it may be missing from every record.
    pub marked: bool,
    equal: bool,
    value: Wanted<'a>,
}

enum Wanted<'a> {
    /// The unquoted word null, which asks whether there is a value at all.
    Null,
    /// Text with this content, an equal number, or true or false.
    Bare(&'a str, Option<Number>),
    /// Quoted, so only text matches.
    Text(String),
}

/// Split FIELD=VALUE or FIELD!=VALUE. A doubled = is a habit from elsewhere.
fn condition(text: &str) -> Option<(&str, bool, Wanted<'_>)> {
    let (field, value) = text.split_once('=')?;
    let value = value.strip_prefix('=').unwrap_or(value);
    let (field, equal) = match field.strip_suffix('!') {
        Some(field) => (field, false),
        None => (field, true),
    };
    let wanted = if value.starts_with('"') {
        Wanted::Text(serde_json::from_str(value).ok()?)
    } else if value == "null" {
        Wanted::Null
    } else {
        Wanted::Bare(value, Number::read(value))
    };
    (!field.is_empty()).then_some((field, equal, wanted))
}

/// An exact decimal: its sign, its digits without outer zeros, and a power of
/// ten. 23, 23.0 and 2.3e1 are equal, and long ids are never rounded.
#[derive(PartialEq, Eq)]
struct Number(bool, String, i64);

impl Number {
    fn read(text: &str) -> Option<Self> {
        let (negative, text) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let (mantissa, power) = match text.split_once(['e', 'E']) {
            Some((m, power)) => (m, power.parse::<i64>().ok()?),
            None => (text, 0),
        };
        let (whole, part) = mantissa.split_once('.').unwrap_or((mantissa, "0"));
        let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        // People write .5, but 007 is a code and not the number 7.
        if !digits(whole) || !digits(part) || part.is_empty() {
            return None;
        }
        // No digits at all is empty text or a word, as in e5, and never zero.
        if whole.len() > 1 && whole.starts_with('0') || mantissa.is_empty() {
            return None;
        }
        let all = format!("{whole}{part}");
        let kept = all.trim_end_matches('0');
        let zeros = i64::try_from(all.len() - kept.len()).ok()?;
        let kept = kept.trim_start_matches('0');
        if kept.is_empty() {
            return Some(Self(false, String::new(), 0));
        }
        let power = power.checked_sub(i64::try_from(part.len()).ok()?)?;
        Some(Self(negative, kept.into(), power.checked_add(zeros)?))
    }
}

/// The field that this condition tests, as it is written.
pub(super) fn tested(text: &str) -> Option<&str> {
    condition(text).map(|(field, _, _)| field)
}

pub(super) fn readable(text: &str) -> bool {
    condition(text).is_some()
}

/// Whether this compares by size or by pattern, as in age>=5. Lyot would read
/// age> as the name of the field.
pub fn compares(text: &str) -> bool {
    text.split_once('=')
        .is_some_and(|(field, _)| field.ends_with(['>', '<', '~']))
}

impl<'a> Condition<'a> {
    pub fn all(p: &'a Profile, records: &[Node<'_>]) -> Vec<Self> {
        let parts = p.wheres.iter().filter_map(|text| condition(text));
        parts
            .map(|(field, equal, value)| {
                let mut column = Column::new(field, records);
                let marked = column.optional;
                // Asking about null is asking which records have the field.
                column.optional |= matches!(value, Wanted::Null);
                Self {
                    column,
                    marked,
                    equal,
                    value,
                }
            })
            .collect()
    }

    /// The same condition for records that may lack the field. Never says what
    /// it compares with.
    pub fn allowing(&self) -> String {
        let sign = if self.equal { "=" } else { "!=" };
        format!("{}?{sign}...", self.column.path)
    }

    /// Whether the value holds what looks like one more condition, as in
    /// a=1,b=2. Quotes around it say that it is text.
    pub fn joined(&self, records: &[Node<'_>]) -> bool {
        let Wanted::Bare(value, _) = self.value else {
            return false;
        };
        let known = |text: &str| {
            let field = text.split_once('=').map(|(field, _)| field.trim());
            let field = field.map(|f| f.strip_suffix('!').unwrap_or(f));
            field.is_some_and(|f| records.iter().any(|r| partly(r, f) || partly(r, bare(f))))
        };
        value
            .match_indices(',')
            .any(|(i, _)| known(&value[i + 1..]))
    }

    /// Whether this value passes. Nothing means that it cannot be compared.
    pub fn accepts(&self, value: &Value<'_>) -> Option<bool> {
        if matches!(self.value, Wanted::Null) {
            return Some(present(value) != self.equal);
        }
        self.is(value).map(|found| found == self.equal)
    }

    /// A list passes if any of its entries does.
    fn is(&self, value: &Value<'_>) -> Option<bool> {
        let bare = |text: &str| match &self.value {
            Wanted::Bare(v, number) => {
                *v == text || number.is_some() && *number == Number::read(text)
            }
            Wanted::Text(_) | Wanted::Null => false,
        };
        let any = |found: Option<Vec<bool>>| found.map(|f| f.contains(&true));
        match value {
            Value::Null => Some(false),
            Value::List(items) => any(items.iter().map(|v| self.is(v)).collect()),
            Value::Node(Node::Array(items)) => {
                any(items.iter().map(|n| self.is(&Value::Node(n))).collect())
            }
            Value::Node(Node::Literal(raw)) => Some(bare(raw.get())),
            Value::Node(Node::Text(text)) => Some(match &self.value {
                Wanted::Bare(v, _) => v == text,
                Wanted::Text(v) => v == text,
                Wanted::Null => false,
            }),
            Value::Node(Node::Object(_)) => None,
        }
    }
}
