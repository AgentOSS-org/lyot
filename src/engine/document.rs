//! Preserve numeric lexemes, including IDs larger than u64. Parse keys before
//! comparing them so escape variants cannot hide duplicates.
use jiter::{Jiter, Peek};
use serde::Serialize;
use serde_json::value::RawValue;
use std::collections::BTreeMap;

/// Bounds memory, since one byte of input can become a value.
const VALUES: usize = 2_000_000;

/// The fields of one object, in order of name.
///
/// Most objects in JSON are small. A `BTreeMap` gives each of them a node
/// with room for eleven fields, which made a parsed document several times
/// the size of its text. This holds exactly the fields there are, and reads
/// like the map that it replaces.
#[derive(Debug)]
pub(super) struct Fields<'a>(Vec<(String, Node<'a>)>);

impl<'a> Fields<'a> {
    pub(super) fn get(&self, key: &str) -> Option<&Node<'a>> {
        let at = self.0.binary_search_by(|(name, _)| name.as_str().cmp(key));
        at.ok()
            .and_then(|at| self.0.get(at))
            .map(|(_, value)| value)
    }

    pub(super) fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn iter(&self) -> <&Self as IntoIterator>::IntoIter {
        self.into_iter()
    }

    pub(super) fn keys(&self) -> impl ExactSizeIterator<Item = &String> + Clone {
        self.0.iter().map(|(name, _)| name)
    }

    pub(super) fn values(&self) -> impl ExactSizeIterator<Item = &Node<'a>> + Clone {
        self.0.iter().map(|(_, value)| value)
    }
}

type Pair<'f, 'a> = (&'f String, &'f Node<'a>);

impl<'f, 'a> IntoIterator for &'f Fields<'a> {
    type Item = Pair<'f, 'a>;
    type IntoIter = std::iter::Map<
        std::slice::Iter<'f, (String, Node<'a>)>,
        fn(&'f (String, Node<'a>)) -> Pair<'f, 'a>,
    >;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter().map(|(name, value)| (name, value))
    }
}

impl Serialize for Fields<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.iter())
    }
}

/// The fields of an object while it is read. A few stay in order in a list,
/// where a new one moves the later ones along. That would take too long for
/// an object with many thousands, so a large one is gathered in a map first.
enum Growing<'a> {
    Few(Vec<(String, Node<'a>)>),
    Many(BTreeMap<String, Node<'a>>),
}

/// The most fields that are kept in order by moving them.
const FEW: usize = 32;

impl<'a> Growing<'a> {
    /// Where a new name belongs, or nothing if the object has it already.
    fn place(&self, key: &str) -> Option<usize> {
        match self {
            Self::Few(list) => list
                .binary_search_by(|(name, _)| name.as_str().cmp(key))
                .err(),
            Self::Many(map) => (!map.contains_key(key)).then_some(0),
        }
    }

    /// Add a field at the place that `place` gave for its name.
    fn put(&mut self, place: usize, key: String, value: Node<'a>) {
        match self {
            Self::Few(list) if list.len() < FEW => list.insert(place.min(list.len()), (key, value)),
            Self::Few(list) => {
                let mut map: BTreeMap<_, _> = std::mem::take(list).into_iter().collect();
                map.insert(key, value);
                *self = Self::Many(map);
            }
            Self::Many(map) => {
                map.insert(key, value);
            }
        }
    }

    fn done(self) -> Fields<'a> {
        match self {
            Self::Few(mut list) => {
                list.shrink_to_fit();
                Fields(list)
            }
            Self::Many(map) => Fields(map.into_iter().collect()),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(super) enum Node<'a> {
    Object(Fields<'a>),
    Array(Vec<Self>),
    Text(String),
    Literal(&'a RawValue),
}

impl<'a> Node<'a> {
    pub(super) fn parse(input: &'a str) -> Result<Self, String> {
        let mut parser = Jiter::new(input.as_bytes());
        let node = Self::read(&mut parser, 0, &mut { VALUES })?;
        parser.finish().map_err(|_| syntax(&parser))?;
        Ok(node)
    }

    fn read(p: &mut Jiter<'a>, depth: usize, remaining: &mut usize) -> Result<Self, String> {
        let kind = p.peek().map_err(|_| syntax(p))?;
        if (depth >= 64 && matches!(kind, Peek::Array | Peek::Object)) || *remaining == 0 {
            return Err(problem(
                "Document is too complex",
                "Limit input to 64 levels and 2,000,000 values.",
            ));
        }
        *remaining -= 1;
        match kind {
            Peek::Object => {
                let mut fields = Growing::Few(Vec::new());
                let mut next = p
                    .known_object()
                    .map(|key| key.map(str::to_owned))
                    .map_err(|_| syntax(p))?;
                while let Some(key) = next {
                    let Some(place) = fields.place(&key) else {
                        return Err(problem(
                            format!("Duplicate key at {}", p.current_position()),
                            "Use unique keys in each object.",
                        ));
                    };
                    let value = Self::read(p, depth + 1, remaining)?;
                    fields.put(place, key, value);
                    next = p
                        .next_key()
                        .map(|key| key.map(str::to_owned))
                        .map_err(|_| syntax(p))?;
                }
                Ok(Self::Object(fields.done()))
            }
            Peek::Array => {
                let mut values = Vec::new();
                let mut next = p.known_array().map_err(|_| syntax(p))?;
                while next.is_some() {
                    values.push(Self::read(p, depth + 1, remaining)?);
                    next = p.array_step().map_err(|_| syntax(p))?;
                }
                values.shrink_to_fit();
                Ok(Self::Array(values))
            }
            Peek::String => p
                .known_str()
                .map(|s| Self::Text(s.to_owned()))
                .map_err(|_| syntax(p)),
            _ => {
                let start = p.current_index();
                p.next_skip().map_err(|e| match e.error_type {
                    jiter::JiterErrorType::JsonError(jiter::JsonErrorType::NumberOutOfRange) => {
                        problem(
                            format!(
                                "Number exceeds the parser limit at {}",
                                p.current_position()
                            ),
                            "Send very large numeric identifiers as strings.",
                        )
                    }
                    _ => syntax(p),
                })?;
                // Revalidate primitive spelling without converting through f64.
                serde_json::from_slice(p.slice_to_current(start))
                    .map(Self::Literal)
                    .map_err(|_| syntax(p))
            }
        }
    }

    pub(super) fn at(&self, pointer: &str) -> Option<&Self> {
        if pointer.is_empty() {
            return Some(self);
        }
        let mut cursor = self;
        for part in pointer.strip_prefix('/')?.split('/') {
            let key = part.replace("~1", "/").replace("~0", "~");
            cursor = match cursor {
                Self::Object(fields) => fields.get(&key)?,
                Self::Array(values)
                    if key == "0"
                        || (!key.starts_with('0') && key.bytes().all(|b| b.is_ascii_digit())) =>
                {
                    values.get(key.parse::<usize>().ok()?)?
                }
                _ => return None,
            };
        }
        Some(cursor)
    }

    pub(super) fn is_null(&self) -> bool {
        matches!(self, Self::Literal(v) if v.get() == "null")
    }

    pub(super) fn field(&self, key: &str) -> Option<&Self> {
        if let Self::Object(fields) = self {
            fields.get(key)
        } else {
            None
        }
    }
}

fn syntax(p: &Jiter<'_>) -> String {
    problem(
        format!("Invalid JSON at {}", p.current_position()),
        "Check the saved input for one complete UTF-8 JSON value.",
    )
}

fn problem(message: impl std::fmt::Display, hint: &str) -> String {
    format!("{message}. {hint}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An object with this many fields, which arrive out of order, and the
    /// same fields in the map that used to hold them.
    fn scrambled(count: usize) -> (String, BTreeMap<String, usize>) {
        let arriving: Vec<_> = (0..count)
            .map(|i| (format!("k{:04}", (i * 37) % 1009), i))
            .collect();
        let fields: Vec<_> = arriving
            .iter()
            .map(|(name, value)| format!("\"{name}\":{value}"))
            .collect();
        (
            format!("{{{}}}", fields.join(",")),
            arriving.into_iter().collect(),
        )
    }

    #[test]
    fn fields_come_out_by_name_however_many_arrive() {
        for count in [0, 1, 2, 3, 31, 32, 33, 34, 65, 500, 1000] {
            let (text, wanted) = scrambled(count);
            let node = Node::parse(&text).unwrap();
            let Node::Object(fields) = &node else {
                panic!("{count} fields did not make an object");
            };
            assert_eq!((fields.len(), fields.is_empty()), (count, count == 0));
            assert!(fields.keys().eq(wanted.keys()), "names of {count}");
            let number = |value: &Node<'_>| match value {
                Node::Literal(raw) => raw.get().parse::<usize>().ok(),
                _ => None,
            };
            let pairs = fields.iter().map(|(name, value)| (name, number(value)));
            assert!(pairs.eq(wanted.iter().map(|(name, value)| (name, Some(*value)))));
            assert!(
                fields
                    .values()
                    .map(number)
                    .eq(wanted.values().map(|v| Some(*v)))
            );
            assert!(fields.into_iter().map(|(name, _)| name).eq(wanted.keys()));
            for (name, value) in &wanted {
                assert_eq!(fields.get(name).and_then(number), Some(*value));
                assert!(fields.contains_key(name));
                assert_eq!(node.field(name).and_then(number), Some(*value));
            }
            for absent in ["", "k", "k0000x", "k9999", "j", "l"] {
                assert!(fields.get(absent).is_none() && !fields.contains_key(absent));
            }
            assert_eq!(
                serde_json::to_string(&node).unwrap(),
                serde_json::to_string(&wanted).unwrap()
            );
        }
    }

    #[test]
    fn a_name_given_twice_is_refused_where_it_stands() {
        let refused = |text: &str| Node::parse(text).unwrap_err();
        let at = |column: usize| {
            format!("Duplicate key at line 1 column {column}. Use unique keys in each object.")
        };
        assert_eq!(refused(r#"{"a":1,"b":2,"a":3}"#), at(18));
        // The name is read before it is compared, and the value after it is not read.
        assert_eq!(refused(r#"{"a":1,"\u0061":2}"#), at(17));
        assert_eq!(refused(r#"{"b":{"x":1,"x":[}}"#), at(17));
        for count in [1, 5, 31, 32, 33, 34, 40, 200] {
            let (text, wanted) = scrambled(count);
            for name in [
                wanted.keys().next(),
                wanted.keys().last(),
                wanted.keys().nth(count / 2),
            ] {
                let name = name.unwrap();
                let start = format!("{},\"{name}\":", text.trim_end_matches('}'));
                assert_eq!(
                    refused(&format!("{start}[")),
                    at(start.len() + 1),
                    "{count}"
                );
            }
        }
    }
}
