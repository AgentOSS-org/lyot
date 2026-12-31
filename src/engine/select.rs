//! What each selected name means for the records at hand. An exact field name
//! always wins, so odd names keep working. Otherwise a trailing ? allows
//! records without the field, and dots reach into objects and lists.
use super::{
    Profile,
    document::{Fields, Node},
};
use serde::Serialize;
use std::cmp::Ordering;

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
    xml: bool,
}

impl<'a> Column<'a> {
    pub(super) fn new(key: &'a str, records: &[Node<'_>], xml: bool) -> Self {
        let known = |name: &str| records.iter().any(|r| r.field(name).is_some());
        if known(key) {
            return Self {
                key,
                path: key,
                optional: false,
                exact: true,
                xml,
            };
        }
        let path = bare(key);
        Self {
            key,
            path,
            optional: path != key,
            exact: path != key && known(path),
            xml,
        }
    }

    /// Nothing means that the record lacks a required field.
    pub fn get(&self, record: &'a Node<'a>) -> Option<Value<'a>> {
        if self.exact {
            let missing = self.optional.then_some(Value::Null);
            return record.field(self.path).map(Value::Node).or(missing);
        }
        find(record, self.path, self.optional, self.xml)
    }

    /// Whether some record has it. If every parent is null or empty, nothing
    /// shows that it is missing either.
    pub fn seen(&self, records: &'a [Node<'a>]) -> bool {
        let unproven = |r| find(r, self.path, false, self.xml).is_some();
        self.exact
            || records.iter().any(|r| partly(r, self.path, self.xml))
            || records.iter().all(unproven)
    }

    /// Whether this record has it, if only in some entries of a list.
    pub fn reaches(&self, record: &Node<'_>) -> bool {
        partly(record, self.path, self.xml)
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
    pub fn new(p: &'a Profile, records: &[Node<'_>], xml: bool) -> Self {
        let all = |keys: &'a [String]| keys.iter().map(|k| Column::new(k, records, xml)).collect();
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

fn find<'a>(node: &'a Node<'a>, path: &str, optional: bool, xml: bool) -> Option<Value<'a>> {
    // An XML text-only element is a string. The same element with
    // attributes exposes the string under #text.
    if xml && path == "#text" && matches!(node, Node::Text(_)) {
        return Some(Value::Node(node));
    }
    let missing = optional.then_some(Value::Null);
    let Node::Object(fields) = node else {
        return missing;
    };
    match split(fields, path) {
        Some((name, None)) => fields.get(name).map(Value::Node),
        Some((name, Some(rest))) => inside(fields.get(name)?, rest, optional, xml),
        None => missing,
    }
}

fn inside<'a>(node: &'a Node<'a>, path: &str, optional: bool, xml: bool) -> Option<Value<'a>> {
    match node {
        Node::Array(items) => items
            .iter()
            .map(|item| inside(item, path, optional, xml))
            .collect::<Option<_>>()
            .map(Value::List),
        node if node.is_null() => Some(Value::Null),
        node => find(node, path, optional, xml),
    }
}

/// Whether some entries of a crossed list have it, though others do not.
fn partly(node: &Node<'_>, path: &str, xml: bool) -> bool {
    match node {
        Node::Text(_) => xml && path == "#text",
        Node::Array(items) => items.iter().any(|item| partly(item, path, xml)),
        Node::Object(fields) => match split(fields, path) {
            Some((_, None)) => true,
            Some((name, Some(rest))) => fields.get(name).is_some_and(|n| partly(n, rest, xml)),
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
            partly(node, name, false) || fields.values().any(|inner| mentions(inner, name))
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
    op: &'static str,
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

fn parts(text: &str) -> Option<(&str, &'static str, &str)> {
    let index = text.find(['=', '<', '>', '~'])?;
    let index = if text[..index].ends_with('!') && text[index..].starts_with('=') {
        index - 1
    } else {
        index
    };
    let (field, rest) = text.split_at(index);
    let op = ["!=", "==", ">=", "<=", "~=", "=", ">", "<", "~"]
        .into_iter()
        .find(|op| rest.starts_with(op))?;
    let value = &rest[op.len()..];
    let value = if op == "!=" {
        value.strip_prefix('=').unwrap_or(value)
    } else {
        value
    };
    (!field.is_empty()).then_some((field, op, value))
}

pub(super) fn compound(text: &str) -> bool {
    parts(text).is_some_and(|(_, _, value)| {
        !(value.starts_with('"') && serde_json::from_str::<String>(value).is_ok())
            && (value.contains("||")
                || value
                    .split_whitespace()
                    .any(|word| word.eq_ignore_ascii_case("or"))
                    && value.contains(' '))
    })
}

fn condition(text: &str) -> Option<(&str, &'static str, Wanted<'_>)> {
    let (field, op, value) = parts(text)?;
    let wanted = if matches!(op, ">" | ">=" | "<" | "<=") {
        Wanted::Bare(value, Some(Number::read(value)?))
    } else if value.starts_with('"') {
        Wanted::Text(serde_json::from_str(value).ok()?)
    } else if matches!(op, "~" | "~=") {
        if value.is_empty() {
            return None;
        }
        Wanted::Text(value.to_owned())
    } else if value == "null" {
        Wanted::Null
    } else {
        Wanted::Bare(value, Number::read(value))
    };
    Some((field, op, wanted))
}

/// Exact decimal order uses the decimal point position and significant
/// digits. No floating-point rounding, even for 64-bit identifiers.
#[derive(PartialEq, Eq)]
pub(super) struct Number {
    negative: bool,
    digits: String,
    point: i128,
}

impl Number {
    fn read(text: &str) -> Option<Self> {
        let negative = text.starts_with('-');
        let text = text.strip_prefix('-').unwrap_or(text);
        let (mantissa, power) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
        let (whole, part) = mantissa.split_once('.').unwrap_or((mantissa, "0"));
        let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        let exponent = power.strip_prefix(['+', '-']).unwrap_or(power);
        if exponent.is_empty()
            || !digits(exponent)
            || !digits(whole)
            || !digits(part)
            || part.is_empty()
            || whole.len() > 1 && whole.starts_with('0')
            || mantissa.is_empty()
        {
            return None;
        }
        let all = format!("{whole}{part}");
        let significant = all.trim_start_matches('0');
        if significant.is_empty() {
            return Some(Self {
                negative: false,
                digits: String::new(),
                point: 0,
            });
        }
        let offset = i128::try_from(significant.len()).ok()? - i128::try_from(part.len()).ok()?;
        Some(Self {
            negative,
            digits: significant.trim_end_matches('0').into(),
            point: power.parse::<i128>().ok()?.checked_add(offset)?,
        })
    }
}

impl Ord for Number {
    fn cmp(&self, other: &Self) -> Ordering {
        let sign = |n: &Self| {
            if n.digits.is_empty() {
                0
            } else if n.negative {
                -1
            } else {
                1
            }
        };
        let order = sign(self).cmp(&sign(other));
        if !order.is_eq() {
            return order;
        }
        let by_size = self
            .point
            .cmp(&other.point)
            .then_with(|| self.digits.cmp(&other.digits));
        if self.negative {
            by_size.reverse()
        } else {
            by_size
        }
    }
}
impl PartialOrd for Number {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub(super) fn sort_spec(sort: &str) -> Result<(&str, bool), String> {
    let (name, desc) = if let Some(field) = sort.strip_prefix('-') {
        (field, true)
    } else if let Some(field) = sort.strip_suffix(":desc") {
        (field, true)
    } else {
        (sort.strip_suffix(":asc").unwrap_or(sort), false)
    };
    if name.is_empty()
        || name.len() > 256
        || name.chars().any(super::unsafe_char)
        || name.starts_with('-')
    {
        return Err("Use --sort FIELD or --sort FIELD:desc.".into());
    }
    Ok((name, desc))
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum SortKey<'a> {
    Null,
    Bool(bool),
    NegativeInfinity,
    Numeric(Number),
    Infinity,
    Nan,
    Text(&'a str),
}

impl<'a> SortKey<'a> {
    pub fn read(value: &Value<'a>, format: &str) -> Result<Self, String> {
        Ok(match value {
            Value::Null => Self::Null,
            Value::Node(Node::Text(s)) => Number::read(s).map_or(Self::Text(s), Self::Numeric),
            Value::Node(Node::Literal(raw)) => match raw.get() {
                "null" => Self::Null,
                "true" => Self::Bool(true),
                "false" => Self::Bool(false),
                text => Self::Numeric(
                    Number::read(text).ok_or("Number outside the supported --sort range.")?,
                ),
            },
            Value::Node(Node::Object(fields)) if format == "TOML" => {
                match fields.get(super::format::TOML_FLOAT) {
                    Some(Node::Text(s)) if s == "-inf" => Self::NegativeInfinity,
                    Some(Node::Text(s)) if s == "inf" => Self::Infinity,
                    Some(Node::Text(_)) => Self::Nan,
                    _ => return Err("Use --sort on a scalar field in each record.".into()),
                }
            }
            _ => return Err("Use --sort on a scalar field in each record.".into()),
        })
    }
}

/// The field that this condition tests, as it is written.
pub(super) fn tested(text: &str) -> Option<&str> {
    condition(text).map(|(field, _, _)| field)
}

pub(super) fn readable(text: &str) -> bool {
    condition(text).is_some()
}

impl<'a> Condition<'a> {
    pub fn all(p: &'a Profile, records: &[Node<'_>], xml: bool) -> Vec<Self> {
        let parts = p.wheres.iter().filter_map(|text| condition(text));
        parts
            .map(|(field, op, value)| {
                let mut column = Column::new(field, records, xml);
                let marked = column.optional;
                // Asking about null is asking which records have the field.
                column.optional |= matches!(value, Wanted::Null);
                Self {
                    column,
                    marked,
                    op,
                    value,
                }
            })
            .collect()
    }

    /// The same condition for records that may lack the field. Never says what
    /// it compares with.
    pub fn allowing(&self) -> String {
        let sign = if self.op == "==" { "=" } else { self.op };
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
            field.is_some_and(|f| {
                records
                    .iter()
                    .any(|r| partly(r, f, self.column.xml) || partly(r, bare(f), self.column.xml))
            })
        };
        value
            .match_indices(',')
            .any(|(i, _)| known(&value[i + 1..]))
    }

    /// Whether this value passes. Nothing means that it cannot be compared.
    pub fn accepts(&self, value: &Value<'_>, format: &str) -> Option<bool> {
        let negate = self.op == "!=";
        if matches!(self.value, Wanted::Null) {
            return Some(present(value) == negate);
        }
        self.is(value, format).map(|found| found != negate)
    }

    fn is(&self, value: &Value<'_>, format: &str) -> Option<bool> {
        let text = match value {
            Value::Null => return Some(false),
            Value::List(items) => {
                return items
                    .iter()
                    .try_fold(false, |any, item| Some(any | self.is(item, format)?));
            }
            Value::Node(Node::Array(items)) => {
                return items.iter().try_fold(false, |any, item| {
                    Some(any | self.is(&Value::Node(item), format)?)
                });
            }
            Value::Node(Node::Literal(raw)) if raw.get() == "null" => return Some(false),
            Value::Node(Node::Literal(raw)) => raw.get(),
            Value::Node(Node::Text(text)) => text.as_ref(),
            Value::Node(Node::Object(fields)) if format == "TOML" => {
                let Node::Text(s) = fields.get(super::format::TOML_FLOAT)? else {
                    return None;
                };
                // Ordered comparisons have a finite numeric right side.
                // Neither sign of NaN passes an ordered comparison.
                return Some(match self.op {
                    ">" | ">=" => s == "inf",
                    "<" | "<=" => s == "-inf",
                    _ => {
                        matches!(&self.value, Wanted::Bare(v, _) if v.strip_prefix('+').unwrap_or(v) == s)
                    }
                });
            }
            Value::Node(Node::Object(_)) => return None,
        };
        let string = matches!(value, Value::Node(Node::Text(_)));
        let delimited = matches!(format, "CSV" | "TSV");
        match &self.value {
            Wanted::Text(wanted) if matches!(self.op, "~" | "~=") => {
                Some(string && text.contains(wanted))
            }
            Wanted::Text(wanted) => Some(string && text == wanted),
            Wanted::Bare(_, Some(n)) if matches!(self.op, ">" | ">=" | "<" | "<=") => {
                if string && !delimited {
                    return Some(false);
                }
                let Some(actual) = Number::read(text) else {
                    return Some(false);
                };
                Some(match self.op {
                    ">" => actual > *n,
                    ">=" => actual >= *n,
                    "<" => actual < *n,
                    _ => actual <= *n,
                })
            }
            Wanted::Bare(v, number) => {
                if format == "TOML"
                    && matches!(*v, "inf" | "+inf" | "-inf" | "nan" | "+nan" | "-nan")
                {
                    return Some(false);
                }
                Some(
                    *v == text
                        || delimited
                            && matches!(*v, "true" | "false")
                            && v.eq_ignore_ascii_case(text)
                        || (!string || delimited)
                            && number.is_some()
                            && *number == Number::read(text),
                )
            }
            Wanted::Null => Some(false),
        }
    }
}
