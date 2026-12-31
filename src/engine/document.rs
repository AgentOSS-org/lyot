//! Preserve numeric lexemes, including IDs larger than u64. Parse keys before
//! comparing them so escape variants cannot hide duplicates.
use jiter::{Jiter, Peek};
use serde::Serialize;
use serde_json::value::RawValue;
use std::{
    borrow::{Borrow, Cow},
    collections::BTreeMap,
    rc::Rc,
};

/// Bounds memory, since one byte of input can become a value.
const VALUES: usize = 2_000_000;

/// The fields of one object, in order of name.
///
/// Most objects in JSON are small. A `BTreeMap` gives each of them a node
/// with room for eleven fields, which made a parsed document several times
/// the size of its text. This holds exactly the fields there are, and reads
/// like the map that it replaces.
#[derive(Debug)]
pub(super) struct Fields<'a>(Vec<(Name, Node<'a>)>);

/// The name of a field. Records repeat their names, so the objects that were
/// read with one name share a single copy of it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Name(Rc<String>);

impl Borrow<str> for Name {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl<'a> Fields<'a> {
    pub(super) fn get(&self, key: &str) -> Option<&Node<'a>> {
        let at = self
            .0
            .binary_search_by(|(name, _)| name.0.as_str().cmp(key));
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
        self.0.iter().map(|(name, _)| &*name.0)
    }

    pub(super) fn values(&self) -> impl ExactSizeIterator<Item = &Node<'a>> + Clone {
        self.0.iter().map(|(_, value)| value)
    }
}

type Pair<'f, 'a> = (&'f String, &'f Node<'a>);

impl<'f, 'a> IntoIterator for &'f Fields<'a> {
    type Item = Pair<'f, 'a>;
    type IntoIter = std::iter::Map<
        std::slice::Iter<'f, (Name, Node<'a>)>,
        fn(&'f (Name, Node<'a>)) -> Pair<'f, 'a>,
    >;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter().map(|(name, value)| (&*name.0, value))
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
    Few(Vec<(Name, Node<'a>)>),
    Many(BTreeMap<Name, Node<'a>>),
}

/// The most fields that are kept in order by moving them.
const FEW: usize = 32;

impl<'a> Growing<'a> {
    /// Where a new name belongs, or nothing if the object has it already.
    fn place(&self, key: &str) -> Option<usize> {
        match self {
            Self::Few(list) => list
                .binary_search_by(|(name, _)| name.0.as_str().cmp(key))
                .err(),
            Self::Many(map) => (!map.contains_key(key)).then_some(0),
        }
    }

    /// Add a field at the place that `place` gave for its name.
    fn put(&mut self, place: usize, key: Name, value: Node<'a>) {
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

/// Names that were read lately, each at a place that its bytes choose. A
/// name that comes again is found there and shared. One that lands on a
/// place in use takes it over, so this stays small whatever the input holds.
struct Names(Vec<Option<Name>>);

impl Names {
    /// Room in proportion to the input, since a short one has few names.
    fn new(input: &str) -> Self {
        let room = (input.len() / 64).next_power_of_two().clamp(16, 1024);
        Self(vec![None; room])
    }

    fn share(&mut self, key: &str) -> Name {
        let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
        // The top bits of this product depend on every bit of the hash.
        let spread = hash.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32;
        let place = usize::try_from(spread).unwrap_or(0) & (self.0.len() - 1);
        let slot = self.0.get_mut(place);
        if let Some(Some(known)) = &slot
            && known.0.as_str() == key
        {
            return known.clone();
        }
        let name = Name(Rc::new(key.to_owned()));
        if let Some(slot) = slot {
            *slot = Some(name.clone());
        }
        name
    }
}

/// This text as a part of the input, if that is where the reader found it:
/// it reads a string without escapes in place. One with escapes it writes
/// out elsewhere, and that has to be copied.
fn lent<'a>(input: &'a str, text: &str) -> Option<&'a str> {
    let start = text.as_ptr().addr().checked_sub(input.as_ptr().addr())?;
    input.get(start..start.checked_add(text.len())?)
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(super) enum Node<'a> {
    Object(Fields<'a>),
    Array(Vec<Self>),
    Text(Cow<'a, str>),
    Literal(&'a RawValue),
}

/// What reading one document keeps at hand.
struct Reading<'a> {
    input: &'a str,
    /// How many more values may be read.
    remaining: usize,
    names: Names,
}

impl<'a> Node<'a> {
    pub(super) fn parse(input: &'a str) -> Result<Self, String> {
        let mut parser = Jiter::new(input.as_bytes());
        let mut reading = Reading {
            input,
            remaining: VALUES,
            names: Names::new(input),
        };
        let node = Self::read(&mut parser, 0, &mut reading)?;
        parser.finish().map_err(|_| syntax(&parser))?;
        Ok(node)
    }

    /// XML folds one child into an object. YAML also unwraps a
    /// one-document stream. Normalize the selected record set before
    /// schema inspection as well as rendering, leaving exact lookups intact.
    pub(super) fn parse_rows(
        input: &'a str,
        format: &str,
        p: &super::Profile,
    ) -> Result<Self, String> {
        let mut doc = Self::parse(input)?;
        let stream = format == "YAML"
            && p.rows.is_empty()
            && (!p.wheres.is_empty() || p.sort.is_some() || p.limit.is_some() || p.count);
        if stream || format == "XML" && !p.rows.is_empty() {
            let mut node = &mut doc;
            for part in p.rows.split('/').skip(1) {
                let key = part.replace("~1", "/").replace("~0", "~");
                let next = match node {
                    Self::Object(fields) => fields
                        .0
                        .iter_mut()
                        .find(|(n, _)| *n.0 == key)
                        .map(|(_, v)| v),
                    Self::Array(items) => key
                        .parse::<usize>()
                        .ok()
                        .and_then(|index| items.get_mut(index)),
                    _ => None,
                };
                let Some(next) = next else { return Ok(doc) };
                node = next;
            }
            if matches!(node, Self::Object(_)) {
                let single = std::mem::replace(node, Self::Array(Vec::new()));
                *node = Self::Array(vec![single]);
            }
        }
        Ok(doc)
    }

    fn read(p: &mut Jiter<'a>, depth: usize, reading: &mut Reading<'a>) -> Result<Self, String> {
        let kind = p.peek().map_err(|_| syntax(p))?;
        if (depth >= 64 && matches!(kind, Peek::Array | Peek::Object)) || reading.remaining == 0 {
            return Err(problem(
                "Document is too complex",
                "Limit input to 64 levels and 2,000,000 values.",
            ));
        }
        reading.remaining -= 1;
        match kind {
            Peek::Object => {
                let mut fields = Growing::Few(Vec::new());
                let mut next = p
                    .known_object()
                    .map(|key| key.map(|key| reading.names.share(key)))
                    .map_err(|_| syntax(p))?;
                while let Some(key) = next {
                    let Some(place) = fields.place(&key.0) else {
                        return Err(problem(
                            format!("Duplicate key at {}", p.current_position()),
                            "Use unique keys in each object.",
                        ));
                    };
                    let value = Self::read(p, depth + 1, reading)?;
                    fields.put(place, key, value);
                    next = p
                        .next_key()
                        .map(|key| key.map(|key| reading.names.share(key)))
                        .map_err(|_| syntax(p))?;
                }
                Ok(Self::Object(fields.done()))
            }
            Peek::Array => {
                let mut values = Vec::new();
                let mut next = p.known_array().map_err(|_| syntax(p))?;
                while next.is_some() {
                    values.push(Self::read(p, depth + 1, reading)?);
                    next = p.array_step().map_err(|_| syntax(p))?;
                }
                values.shrink_to_fit();
                Ok(Self::Array(values))
            }
            Peek::String => p
                .known_str()
                .map(|text| match lent(reading.input, text) {
                    Some(part) => Self::Text(Cow::Borrowed(part)),
                    None => Self::Text(Cow::Owned(text.to_owned())),
                })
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

/// Auto detection needs at least two complete object or array records.
/// A forced stream accepts even one, using the same physical-line framing.
pub(super) fn jsonl_array(input: &str, forced: bool) -> Result<Option<String>, String> {
    let mut lines = input
        .lines()
        .enumerate()
        .filter_map(|(i, line)| {
            let line = line.trim();
            (!line.is_empty()).then_some((i + 1, line))
        })
        .peekable();
    let mut out = String::new();
    while let Some((index, line)) = lines.next() {
        if !forced && out.is_empty() && lines.peek().is_none() {
            return Ok(None);
        }
        let mut parser = Jiter::new(line.as_bytes());
        if !line.starts_with(['{', '[']) || parser.next_skip().is_err() || parser.finish().is_err()
        {
            return if forced {
                Err(format!(
                    "Invalid JSONL at line {index}. Expected one complete JSON object or array per line."
                ))
            } else {
                Ok(None)
            };
        }
        out.push_str(if out.is_empty() { "[" } else { ",\n" });
        if out.len() + line.len() + 1 > super::INPUT_LIMIT {
            return Err(super::TOO_LARGE.into());
        }
        out.push_str(line);
    }
    if out.is_empty() {
        return if forced {
            Err("Invalid JSONL. Input is empty.".into())
        } else {
            Ok(None)
        };
    }
    out.push(']');
    Ok(Some(out))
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

    /// Every piece of text in a document, in the order of reading, and
    /// whether it is a part of the input.
    fn texts<'n>(node: &'n Node<'_>, out: &mut Vec<(&'n str, bool)>) {
        match node {
            Node::Object(fields) => fields.values().for_each(|value| texts(value, out)),
            Node::Array(values) => values.iter().for_each(|value| texts(value, out)),
            Node::Text(text) => out.push((text, matches!(text, Cow::Borrowed(_)))),
            Node::Literal(_) => {}
        }
    }

    #[test]
    fn text_without_escapes_is_a_part_of_the_input() {
        let input = r#"["plain","","naïve 東京 😀","tab\there","\u00e9","a\"b","\\","end"]"#;
        let node = Node::parse(input).unwrap();
        let mut found = Vec::new();
        texts(&node, &mut found);
        let wanted = [
            ("plain", true),
            ("", true),
            ("naïve 東京 😀", true),
            ("tab\there", false),
            ("é", false),
            ("a\"b", false),
            ("\\", false),
            ("end", true),
        ];
        let range = input.as_bytes().as_ptr_range();
        for (text, part) in &found {
            if *part && !text.is_empty() {
                assert!(range.contains(&text.as_ptr()), "{text} is not in the input");
            }
        }
        // Nothing has to be copied to hold no text at all.
        let found: Vec<_> = found
            .into_iter()
            .map(|(text, part)| (text, part || text.is_empty()))
            .collect();
        assert_eq!(found, wanted);
        // The copy of one text never passes for a part of another input.
        assert_eq!(lent(input, &String::from("plain")), None);
        assert_eq!(lent(input, input.get(2..7).unwrap()), Some("plain"));
    }

    #[test]
    fn text_reads_the_same_lent_or_copied() {
        let words = [
            "a",
            "é",
            "\\n",
            "\\\"",
            "\\u00e9",
            "\\ud83d\\ude00",
            " ",
            "東",
        ];
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut input = String::from("[");
        for item in 0..400 {
            input += if item == 0 { "\"" } else { ",\"" };
            for _ in 0..seed % 7 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                input += words[(seed >> 20) as usize % words.len()];
            }
            seed = seed.rotate_left(9) ^ item;
            input += "\"";
        }
        input += "]";
        let node = Node::parse(&input).unwrap();
        let mut found = Vec::new();
        texts(&node, &mut found);
        let wanted: Vec<String> = serde_json::from_str(&input).unwrap();
        assert_eq!(found.len(), 400);
        assert!(found.iter().map(|(text, _)| *text).eq(wanted.iter()));
        assert!(found.iter().any(|(_, lent)| *lent) && found.iter().any(|(_, lent)| !*lent));
        // What is written again is what a full copy would write.
        assert_eq!(
            serde_json::to_string(&node).unwrap(),
            serde_json::to_string(&wanted).unwrap()
        );
    }

    #[test]
    fn records_share_the_names_of_their_fields() {
        let input = r#"[{"id":1,"na\u006de":"a"},{"name":"b","id":2},{"id":3,"other":{"id":4}}]"#;
        let node = Node::parse(input).unwrap();
        let Node::Array(records) = &node else {
            panic!("not a list");
        };
        let names = |node: &Node<'_>| match node {
            Node::Object(fields) => fields.0.iter().map(|(name, _)| name.clone()).collect(),
            _ => Vec::new(),
        };
        let all: Vec<Vec<Name>> = records.iter().map(names).collect();
        let first = &all[0];
        assert_eq!(first[0].0.as_str(), "id");
        assert_eq!(first[1].0.as_str(), "name");
        for record in &all[1..] {
            assert!(Rc::ptr_eq(&record[0].0, &first[0].0), "id is held twice");
        }
        // A name that was written with an escape is the same name.
        assert!(Rc::ptr_eq(&all[1][1].0, &first[1].0), "name is held twice");
        let inner = names(records[2].field("other").unwrap());
        assert!(Rc::ptr_eq(&inner[0].0, &first[0].0));
    }

    /// More names than there is room to remember, each used by two records,
    /// with other names in between that take their places.
    #[test]
    fn a_name_that_lost_its_place_is_still_the_right_name() {
        for count in [1, 15, 16, 17, 300, 5000] {
            let record = |from: usize| {
                let fields: Vec<_> = (0..3)
                    .map(|place| format!("\"n{}p{place}\":{from}", (from + place) % count))
                    .collect();
                format!("{{{}}}", fields.join(","))
            };
            let records: Vec<_> = (0..count * 2).map(|i| record(i * 7)).collect();
            let input = format!("[{}]", records.join(","));
            let node = Node::parse(&input).unwrap();
            let wanted: serde_json::Value = serde_json::from_str(&input).unwrap();
            assert_eq!(
                serde_json::to_string(&node).unwrap(),
                serde_json::to_string(&wanted).unwrap(),
                "{count}"
            );
        }
    }
}
