//! Preserve numeric lexemes, including IDs larger than u64. Parse keys before
//! comparing them so escape variants cannot hide duplicates.
use jiter::{Jiter, Peek};
use serde::Serialize;
use serde_json::value::RawValue;
use std::collections::BTreeMap;

/// Bounds memory, since one byte of input can become a value.
const VALUES: usize = 2_000_000;

/// The fields of one object, by name.
pub(super) type Fields<'a> = BTreeMap<String, Node<'a>>;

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
                let mut fields = BTreeMap::new();
                let mut next = p
                    .known_object()
                    .map(|key| key.map(str::to_owned))
                    .map_err(|_| syntax(p))?;
                while let Some(key) = next {
                    if fields.contains_key(&key) {
                        return Err(problem(
                            format!("Duplicate key at {}", p.current_position()),
                            "Use unique keys in each object.",
                        ));
                    }
                    fields.insert(key, Self::read(p, depth + 1, remaining)?);
                    next = p
                        .next_key()
                        .map(|key| key.map(str::to_owned))
                        .map_err(|_| syntax(p))?;
                }
                Ok(Self::Object(fields))
            }
            Peek::Array => {
                let mut values = Vec::new();
                let mut next = p.known_array().map_err(|_| syntax(p))?;
                while next.is_some() {
                    values.push(Self::read(p, depth + 1, remaining)?);
                    next = p.array_step().map_err(|_| syntax(p))?;
                }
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
