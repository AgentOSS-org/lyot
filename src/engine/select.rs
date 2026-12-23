//! What each selected name means for the records at hand. An exact field name
//! always wins, so odd names keep working. Otherwise a trailing ? allows
//! records without the field, and dots reach into objects and lists.
use super::{Profile, document::Node};
use serde::Serialize;
use std::collections::BTreeMap;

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

    /// Where this column starts in one record, and the rest of its path.
    pub fn enter(&self, fields: &BTreeMap<String, Node<'_>>) -> Option<(&'a str, Option<&'a str>)> {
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
pub(super) fn split<'p>(
    fields: &BTreeMap<String, Node<'_>>,
    path: &'p str,
) -> Option<(&'p str, Option<&'p str>)> {
    if fields.contains_key(path) {
        return Some((path, None));
    }
    path.match_indices('.')
        .map(|(i, _)| (&path[..i], Some(&path[i + 1..])))
        .find(|(head, _)| fields.contains_key(*head))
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
