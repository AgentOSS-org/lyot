//! Views over checked data. Cells borrow values, so choosing a different output
//! representation never changes the source used for replay and comparison.
use super::{
    Profile,
    document::Node,
    encode,
    select::{Column, Condition, Selection, SortKey, Value, bare, sort_spec},
};
use serde::{Serialize, Serializer, ser::SerializeMap};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize)]
#[serde(untagged)]
enum Cell<'a> {
    Value(Value<'a>),
    String(String),
    Length(usize),
}

fn transform<'a>(
    value: Value<'a>,
    op: Option<&String>,
    element: bool,
    index: usize,
) -> Result<Cell<'a>, String> {
    let Some(op) = op else {
        return Ok(Cell::Value(value));
    };
    match (op.as_str(), value) {
        // An optional field that this record lacks stays null.
        (_, Value::Null) => Ok(Cell::Value(Value::Null)),
        ("upper", Value::Node(Node::Text(s))) => Ok(Cell::String(s.to_uppercase())),
        ("lower", Value::Node(Node::Text(s))) => Ok(Cell::String(s.to_lowercase())),
        // XML folds a lone child into its value. Count it as one element,
        // as two or more are counted.
        ("length", Value::Node(Node::Text(_) | Node::Object(_))) if element => Ok(Cell::Length(1)),
        ("length", Value::Node(Node::Text(s))) => Ok(Cell::Length(s.chars().count())),
        ("length", Value::Node(Node::Object(fields))) => Ok(Cell::Length(fields.len())),
        ("length", Value::Node(Node::Array(items))) => Ok(Cell::Length(items.len())),
        ("length", Value::List(items)) => Ok(Cell::Length(items.len())),
        _ => Err(format!(
            "Wrong field type in row {index}. Use upper or lower on strings and length on strings, objects or arrays."
        )),
    }
}

/// Whether an XML path names elements, and not an attribute or text.
fn element(path: &str) -> bool {
    path.split('.')
        .all(|step| !step.starts_with('@') && step != "#text")
}

struct Row<'a> {
    names: Vec<&'a str>,
    values: Vec<Cell<'a>>,
}

impl Serialize for Row<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.names.len()))?;
        for (name, value) in self.names.iter().zip(&self.values) {
            map.serialize_entry(name, value)?;
        }
        map.end()
    }
}

impl<'a> Row<'a> {
    fn project(
        node: &'a Node<'a>,
        p: &'a Profile,
        selection: &Selection<'a>,
        index: usize,
        xml: bool,
    ) -> Result<Self, String> {
        let Node::Object(fields) = node else {
            return Err(format!(
                "Expected a JSON object at row {index}. Check the rows pointer."
            ));
        };
        let removed = selection.removed.iter().map(|c| (c.path, c.optional));
        // With a list of kept fields, every rule names one of them.
        let rules = p.rename.keys().chain(p.transform.keys());
        let rules = rules.filter(|_| p.keep.is_empty());
        for (i, (key, optional)) in removed
            .chain(rules.map(|k| (k.as_str(), false)))
            .enumerate()
        {
            if !optional && !fields.contains_key(key) {
                return Err(format!(
                    "Missing field at row {index}, rule {}. Check remove, rename and transform against the saved input.",
                    i + 1
                ));
            }
        }
        let mut row = Self {
            names: Vec::with_capacity(p.keep.len()),
            values: Vec::with_capacity(p.keep.len()),
        };
        for (i, column) in selection.columns.iter().enumerate() {
            let value = column.get(node).ok_or_else(|| {
                format!(
                    "Missing field at row {index}, column {} of the kept fields.",
                    i + 1
                )
            })?;
            let op = Profile::rule(&p.transform, column.key);
            row.names.push(p.renamed(column.key, column.path));
            let one = xml && element(column.path);
            row.values.push(transform(value, op, one, index)?);
        }
        if p.keep.is_empty() {
            for (key, value) in fields.iter().filter(|(k, _)| !selection.drops(k)) {
                let op = p.transform.get(key);
                row.names.push(p.rename.get(key).unwrap_or(key));
                let one = xml && element(key);
                row.values
                    .push(transform(Value::Node(value), op, one, index)?);
            }
        }
        if row.names.is_empty() && !fields.is_empty() {
            return Err(format!(
                "The selection removes every field at row {index}. Keep at least one."
            ));
        }
        if !p.rename.is_empty()
            && row.names.iter().collect::<BTreeSet<_>>().len() != row.names.len()
        {
            return Err(format!(
                "Name collision at row {index}. Check rename against existing fields."
            ));
        }
        Ok(row)
    }
}

type Retained<'a> = BTreeMap<&'a str, Value<'a>>;

pub(super) struct Records<'a> {
    rows: Vec<Row<'a>>,
    list: Option<&'a str>,
    array: bool,
    retained: Retained<'a>,
    empty_columns: Vec<&'a str>,
    /// How many of all records passed every condition, if there were any.
    pub(super) matched: Option<(usize, usize)>,
    /// Nothing passed, and one condition reads like several.
    pub(super) joined: bool,
    pub(super) shown: Vec<bool>,
    /// For each record that a condition rejected, the fields it was rejected on.
    pub(super) rejected: Vec<Vec<&'a str>>,
    pub(super) total: usize,
}

/// A condition without a ? needs its field, or a renamed one would look like a question
/// that nothing answers.
/// Returns the fields of the conditions that this record fails.
fn fails<'a>(
    node: &Node<'_>,
    conditions: &[Condition<'a>],
    index: usize,
    format: &str,
) -> Result<Vec<&'a str>, String> {
    let mut failed = Vec::new();
    for (i, condition) in conditions.iter().enumerate() {
        let value = condition
            .column
            .get(node)
            .ok_or_else(|| format!("Missing field at row {index}, condition {}.", i + 1))?;
        let accepted = condition.accepts(&value, format).ok_or_else(|| {
            format!(
                "Condition {} meets an object at row {index}. Compare a field inside it, as in user.login=ana.",
                i + 1
            )
        })?;
        if !accepted {
            failed.push(condition.column.path);
        }
    }
    Ok(failed)
}

impl<'a> Records<'a> {
    pub(super) fn collect(doc: &'a Node<'a>, p: &'a Profile, format: &str) -> Result<Self, String> {
        let target = doc.at(&p.rows).ok_or(
            "The rows pointer does not resolve. Check keys and array indexes against the saved response.",
        )?;
        let mut retained = BTreeMap::new();
        for (i, key) in p.retain.iter().enumerate() {
            let (name, value) = match (doc.field(key), bare(key)) {
                (Some(v), _) => (key.as_str(), Value::Node(v)),
                (None, name) if name != key => {
                    (name, doc.field(name).map_or(Value::Null, Value::Node))
                }
                _ => {
                    return Err(format!(
                        "Missing top-level key at retain position {}. Check the saved response.",
                        i + 1
                    ));
                }
            };
            retained.insert(name, value);
        }
        let (items, array) = match target {
            Node::Array(items) => (items.as_slice(), true),
            Node::Object(_) => (std::slice::from_ref(target), false),
            _ => return Err("Select an object or array of objects with the rows pointer.".into()),
        };
        if !array && !p.wheres.is_empty() {
            return Err("Use --where on a list of records. Choose one with --rows.".into());
        }
        let xml = format == "XML";
        let selection = Selection::new(p, items, xml);
        let conditions = Condition::all(p, items, xml);
        // In a selection, optional means that some records may lack it, not all
        // of them. A condition marked with a ? may ask for what is not there,
        // such as a reason to wait when nothing waits. That leaves a note.
        let gone = |c: &Column<'_>| !items.is_empty() && c.optional && !c.seen(items);
        if let Some(i) = conditions.iter().position(|c| !c.marked && gone(&c.column)) {
            return Err(format!("Missing field at row 1, condition {}.", i + 1));
        }
        if !selection.columns.is_empty() && selection.columns.iter().all(gone) {
            return Err("Missing field at row 1, column 1 of the kept fields.".into());
        }
        // Exclusions operate on whole fields only. A trailing question
        // mark must never turn a nested exclusion into a successful no-op.
        for removed in &selection.removed {
            if removed.path.match_indices('.').any(|(i, _)| {
                items
                    .iter()
                    .any(|item| item.field(&removed.path[..i]).is_some())
            }) {
                return Err("--exclude takes whole fields. Exclude the parent or use --keep to select nested fields.".into());
            }
        }
        let sort = p
            .sort
            .as_deref()
            .map(sort_spec)
            .transpose()?
            .map(|(name, desc)| (Column::new(name, items, xml), desc));
        let mut matches = Vec::new();
        let mut rejected = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let failed = fails(item, &conditions, i + 1, format)?;
            if failed.is_empty() {
                matches.push(i);
            }
            if !conditions.is_empty() {
                rejected.push(failed);
            }
        }
        // Records that do not match cannot show that a kept field is gone.
        if matches.is_empty()
            && let Some(i) = selection
                .columns
                .iter()
                .position(|c| !c.optional && !c.seen(items))
            && !items.is_empty()
        {
            return Err(format!(
                "Missing field at row 1, column {} of the kept fields.",
                i + 1
            ));
        }
        let total = matches.len();
        let matched = (!conditions.is_empty()).then_some((total, items.len()));
        let joined = total == 0 && conditions.iter().any(|c| c.joined(items));
        if let Some((column, descending)) = sort {
            // Do not allocate sort keys on the normal unsorted path.
            let mut ordered = Vec::with_capacity(total);
            for &i in &matches {
                let value = column
                    .get(&items[i])
                    .ok_or_else(|| format!("Missing --sort field at row {}.", i + 1))?;
                ordered.push((i, SortKey::read(&value, format)?));
            }
            ordered.sort_by(|(_, a), (_, b)| if descending { b.cmp(a) } else { a.cmp(b) });
            matches.clear();
            matches.extend(ordered.into_iter().map(|(i, _)| i));
        }
        let limit = p.limit.unwrap_or(total);
        let mut shown = vec![false; items.len()];
        let mut rows = Vec::with_capacity(if p.count { 0 } else { total.min(limit) });
        let count_only = p.count
            && p.keep.is_empty()
            && p.remove.is_empty()
            && p.rename.is_empty()
            && p.transform.is_empty();
        for (rank, i) in matches.into_iter().enumerate() {
            if count_only {
                break;
            }
            // Validate all matches even when the caller requests only the first N.
            let row = Row::project(&items[i], p, &selection, i + 1, xml)?;
            if rank < limit && !p.count {
                shown[i] = !p.keys;
                rows.push(row);
            }
        }
        Ok(Self {
            rows,
            list: None,
            array,
            joined,
            total,
            shown,
            rejected,
            retained,
            matched,
            empty_columns: selection
                .columns
                .iter()
                .map(|c| p.renamed(c.key, c.path))
                .collect(),
        })
    }

    /// One common API shape has a repeated array alongside paging, totals
    /// or warnings. Preserve *every* sibling and the name of the source list.
    pub(super) fn envelope(doc: &'a Node<'a>, p: &'a Profile) -> Option<String> {
        let Node::Object(fields) = doc else {
            return None;
        };
        let mut candidates = fields
            .iter()
            .filter(|(_, v)| matches!(v,Node::Array(items) if items.len()>=2));
        let (key, records) = candidates.next()?;
        if candidates.next().is_some() {
            return None;
        }
        let mut table = Self::collect(records, p, "").ok()?;
        table.list = Some(key);
        table.retained = fields
            .iter()
            .filter(|(k, _)| *k != key)
            .map(|(k, v)| (k.as_str(), Value::Node(v)))
            .collect();
        table.table().ok()
    }

    pub(super) fn retains(&self, name: &str) -> bool {
        self.retained.contains_key(name)
    }

    pub(super) fn keys(&self) -> Result<String, String> {
        fn visit(keys: &mut BTreeSet<String>, path: &str, value: &Node<'_>) -> Result<(), String> {
            if path.len() > 4096 || keys.len() > 2048 {
                return Err(
                    "Too many field paths for --keys. Select a smaller list with --rows.".into(),
                );
            }
            match value {
                Node::Object(fields) if !fields.is_empty() => {
                    for (name, child) in fields {
                        visit(keys, &format!("{path}.{name}"), child)?;
                    }
                }
                Node::Array(items) if !items.is_empty() => {
                    for child in items {
                        visit(keys, path, child)?;
                    }
                }
                _ => {
                    keys.insert(path.to_owned());
                }
            }
            Ok(())
        }
        let mut keys = BTreeSet::new();
        for row in &self.rows {
            for (name, cell) in row.names.iter().zip(&row.values) {
                match cell {
                    Cell::Value(Value::Node(node)) => visit(&mut keys, name, node)?,
                    _ => {
                        keys.insert((*name).to_owned());
                    }
                }
            }
        }
        encode(&keys)
    }

    pub(super) fn compact(&self) -> Result<String, String> {
        #[derive(Serialize)]
        struct Envelope<'a, T> {
            records: T,
            retained: &'a Retained<'a>,
        }
        match (self.array, self.retained.is_empty()) {
            (true, true) => encode(&self.rows),
            (true, false) => encode(&Envelope {
                records: &self.rows,
                retained: &self.retained,
            }),
            (false, true) => encode(&self.rows[0]),
            (false, false) => encode(&Envelope {
                records: &self.rows[0],
                retained: &self.retained,
            }),
        }
    }

    pub(super) fn table(&self) -> Result<String, String> {
        #[derive(Serialize)]
        struct Table<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            list: Option<&'a str>,
            #[serde(skip_serializing_if = "BTreeMap::is_empty")]
            retained: &'a Retained<'a>,
            columns: &'a [&'a str],
            rows: Vec<&'a [Cell<'a>]>,
        }
        let columns = self.rows.first().map_or(&self.empty_columns, |r| &r.names);
        if self.rows.iter().any(|r| r.names != *columns) {
            return Err("Table rows have different fields. Select fields using keep, with ? after any that some records lack, or choose compact.".into());
        }
        encode(&Table {
            list: self.list,
            retained: &self.retained,
            columns,
            rows: self.rows.iter().map(|r| r.values.as_slice()).collect(),
        })
    }

    pub(super) fn lines(&self) -> Result<String, String> {
        #[derive(Serialize)]
        struct Line<'a> {
            record: &'a Row<'a>,
        }
        #[derive(Serialize)]
        struct Footer<'a> {
            retained: &'a Retained<'a>,
        }
        let mut out = String::new();
        for row in &self.rows {
            if !out.is_empty() {
                out.push('\n');
            }
            let text = if self.retained.is_empty() {
                encode(row)?
            } else {
                encode(&Line { record: row })?
            };
            out.push_str(&text);
            super::bound(&out)?;
        }
        if !self.retained.is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&encode(&Footer {
                retained: &self.retained,
            })?);
        }
        if out.is_empty() {
            return Err("No records to render as lines. Use compact for empty arrays.".into());
        }
        Ok(out)
    }
}
