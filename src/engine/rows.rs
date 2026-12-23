//! Views over checked data. Cells borrow values, so choosing a different output
//! representation never changes the source used for replay and comparison.
use super::{Profile, document::Node, encode};
use serde::{Serialize, Serializer, ser::SerializeMap};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize)]
#[serde(untagged)]
enum Cell<'a> {
    Borrowed(&'a Node<'a>),
    String(String),
    Length(usize),
}

fn transform<'a>(
    value: &'a Node<'a>,
    op: Option<&String>,
    index: usize,
) -> Result<Cell<'a>, String> {
    match (op.map(String::as_str), value) {
        (None, v) => Ok(Cell::Borrowed(v)),
        (Some("upper"), Node::Text(s)) => Ok(Cell::String(s.to_uppercase())),
        (Some("lower"), Node::Text(s)) => Ok(Cell::String(s.to_lowercase())),
        (Some("length"), Node::Text(s)) => Ok(Cell::Length(s.chars().count())),
        (Some("length"), Node::Object(fields)) => Ok(Cell::Length(fields.len())),
        (Some("length"), Node::Array(items)) => Ok(Cell::Length(items.len())),
        _ => Err(format!(
            "Wrong field type in row {index}. Use upper or lower on strings and length on strings, objects or arrays."
        )),
    }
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
    fn project(node: &'a Node<'a>, p: &'a Profile, index: usize) -> Result<Self, String> {
        let Node::Object(fields) = node else {
            return Err(format!(
                "Expected a JSON object at row {index}. Check the rows pointer."
            ));
        };
        for (i, key) in p
            .remove
            .iter()
            .chain(p.rename.keys())
            .chain(p.transform.keys())
            .enumerate()
        {
            if !fields.contains_key(key) {
                return Err(format!(
                    "Missing field at row {index}, rule {}. Check remove, rename and transform against the saved input.",
                    i + 1
                ));
            }
        }
        let keys: Vec<_> = if p.keep.is_empty() {
            fields.keys().filter(|k| p.selected(k)).collect()
        } else {
            p.keep.iter().collect()
        };
        if keys.is_empty() && !fields.is_empty() {
            return Err(format!(
                "The selection removes every field at row {index}. Keep at least one."
            ));
        }
        let mut names = Vec::with_capacity(keys.len());
        let mut values = Vec::with_capacity(keys.len());
        let mut seen = BTreeSet::new();
        for (i, key) in keys.into_iter().enumerate() {
            let value = fields.get(key).ok_or_else(|| {
                format!(
                    "Missing field at row {index}, column {}. Compare keep with the saved source.",
                    i + 1
                )
            })?;
            let name = p.renamed(key);
            if !p.rename.is_empty() && !seen.insert(name) {
                return Err(format!(
                    "Name collision at row {index}. Check rename against existing fields."
                ));
            }
            names.push(name);
            values.push(transform(value, p.transform.get(key), index)?);
        }
        Ok(Self { names, values })
    }
}

type Retained<'a> = BTreeMap<&'a str, &'a Node<'a>>;

pub(super) struct Records<'a> {
    rows: Vec<Row<'a>>,
    list: Option<&'a str>,
    array: bool,
    retained: Retained<'a>,
    empty_columns: Vec<&'a str>,
}

impl<'a> Records<'a> {
    pub(super) fn collect(doc: &'a Node<'a>, p: &'a Profile) -> Result<Self, String> {
        let target = doc.at(&p.rows).ok_or(
            "The rows pointer does not resolve. Check keys and array indexes against the saved response.",
        )?;
        let mut retained = BTreeMap::new();
        for (i, key) in p.retain.iter().enumerate() {
            let v = doc.field(key).ok_or_else(|| {
                format!(
                    "Missing top-level key at retain position {}. Check the saved response.",
                    i + 1
                )
            })?;
            retained.insert(key.as_str(), v);
        }
        let (items, array) = match target {
            Node::Array(items) => (items.as_slice(), true),
            Node::Object(_) => (std::slice::from_ref(target), false),
            _ => return Err("Select an object or array of objects with the rows pointer.".into()),
        };
        let rows = items
            .iter()
            .enumerate()
            .map(|(i, item)| Row::project(item, p, i + 1))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            rows,
            list: None,
            array,
            retained,
            empty_columns: p.keep.iter().map(|k| p.renamed(k)).collect(),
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
        let mut table = Self::collect(records, p).ok()?;
        table.list = Some(key);
        table.retained = fields
            .iter()
            .filter(|(k, _)| *k != key)
            .map(|(k, v)| (k.as_str(), v))
            .collect();
        table.table().ok()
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
            return Err("Table rows have different fields. Select shared fields using keep or choose compact.".into());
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
