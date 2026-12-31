//! Validate saved profiles even when no input is available for a preview.
use super::{
    InputFormat,
    select::{bare, readable, sort_spec},
};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{Error, MapAccess, Visitor},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

/// Rules applied to every invocation of one source. The empty pointer selects
/// the root. All selectors refer to original names, before renaming. A trailing
/// ? in keep, remove or retain allows input without that field. Dots in keep
/// reach nested values. Older clients read both literally, so they stop with a
/// missing field instead of printing something else. They refuse a profile that
/// has conditions, so those only appear in the JSON when there are any.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Profile {
    pub format: String,
    pub rows: String,
    pub keep: Vec<String>,
    pub remove: Vec<String>,
    pub retain: Vec<String>,
    pub rename: BTreeMap<String, String>,
    pub transform: BTreeMap<String, String>,
    pub tokenizer: String,
    pub max_tokens: Option<usize>,
    /// Conditions that a record must meet, combined with AND.
    #[serde(rename = "where", skip_serializing_if = "Vec::is_empty")]
    pub wheres: Vec<String>,
    #[serde(skip_serializing_if = "InputFormat::is_auto")]
    pub input_format: InputFormat,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub count: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keys: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub mixed: bool,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            format: "auto".to_owned(),
            tokenizer: "o200k_base".to_owned(),
            keep: Vec::new(),
            remove: Vec::new(),
            retain: Vec::new(),
            rename: BTreeMap::new(),
            transform: BTreeMap::new(),
            rows: String::new(),
            max_tokens: None,
            wheres: Vec::new(),
            input_format: InputFormat::Auto,
            sort: None,
            limit: None,
            count: false,
            keys: false,
            mixed: false,
        }
    }
}

// Derived structs also accept positional sequences, and ordinary maps silently
// replace duplicate rules. Insist on named fields and unambiguous assignments.
struct Rules(BTreeMap<String, String>);
impl<'de> Deserialize<'de> for Rules {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Pairs;
        impl<'de> Visitor<'de> for Pairs {
            type Value = Rules;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("unique field rules")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut rules = BTreeMap::new();
                while let Some((name, operation)) = map.next_entry()? {
                    if rules.insert(name, operation).is_some() {
                        return Err(M::Error::custom("duplicate field rule"));
                    }
                }
                Ok(Rules(rules))
            }
        }
        de.deserialize_map(Pairs)
    }
}

impl<'de> Deserialize<'de> for Profile {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Fields;
        impl<'de> Visitor<'de> for Fields {
            type Value = Profile;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a profile object")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut seen = BTreeSet::new();
                let mut p = Profile::default();
                while let Some(key) = map.next_key::<String>()? {
                    if seen.contains(&key) {
                        return Err(M::Error::custom("duplicate profile field"));
                    }
                    match key.as_str() {
                        "format" => p.format = map.next_value()?,
                        "rows" => p.rows = map.next_value()?,
                        "keep" => p.keep = map.next_value()?,
                        "remove" => p.remove = map.next_value()?,
                        "retain" => p.retain = map.next_value()?,
                        "rename" => p.rename = map.next_value::<Rules>()?.0,
                        "transform" => p.transform = map.next_value::<Rules>()?.0,
                        "tokenizer" => p.tokenizer = map.next_value()?,
                        "max_tokens" => p.max_tokens = map.next_value()?,
                        "where" => p.wheres = map.next_value()?,
                        "input_format" => p.input_format = map.next_value()?,
                        "limit" => p.limit = map.next_value()?,
                        "sort" => p.sort = map.next_value()?,
                        "count" => p.count = map.next_value()?,
                        "keys" => p.keys = map.next_value()?,
                        "mixed" => p.mixed = map.next_value()?,
                        _ => return Err(M::Error::custom("unknown profile field")),
                    }
                    seen.insert(key);
                }
                Ok(p)
            }
        }
        de.deserialize_map(Fields)
    }
}

impl Profile {
    pub(super) fn projected(&self) -> bool {
        !self.rows.is_empty()
            || !self.keep.is_empty()
            || !self.remove.is_empty()
            || !self.retain.is_empty()
            || !self.rename.is_empty()
            || !self.transform.is_empty()
            || !self.wheres.is_empty()
            || self.limit.is_some()
            || self.sort.is_some()
            || self.count
            || self.keys
    }

    fn selected(&self, key: &str) -> bool {
        (self.keep.is_empty() || has(&self.keep, key)) && !has(&self.remove, key)
    }

    /// The rule for one selected name, however either side marks it.
    pub(super) fn rule<'a>(rules: &'a BTreeMap<String, String>, key: &str) -> Option<&'a String> {
        rules.get(key).or_else(|| {
            let same = |(k, _): &(&String, _)| bare(k) == bare(key);
            rules.iter().find(same).map(|(_, v)| v)
        })
    }

    pub(super) fn renamed<'a>(&'a self, key: &str, name: &'a str) -> &'a str {
        Self::rule(&self.rename, key).map_or(name, String::as_str)
    }
}

fn has(keys: &[String], key: &str) -> bool {
    keys.iter().any(|item| bare(item) == bare(key))
}

pub fn unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
}

/// Verify the profile independent of the input. Row shape and field existence
/// checks happen at render time, including on every row of a replay.
pub fn validate(p: &Profile) -> Result<(), String> {
    if !matches!(
        p.format.as_str(),
        "auto" | "compact" | "chat" | "table" | "lines"
    ) {
        return Err("Choose auto, compact, table, lines or chat.".into());
    }
    if !matches!(p.tokenizer.as_str(), "o200k_base" | "cl100k_base") {
        return Err("Choose o200k_base or cl100k_base.".into());
    }
    if p.max_tokens == Some(0) {
        return Err("Set a positive token budget or clear the limit.".into());
    }
    check_pointer(&p.rows)?;
    if p.count && p.keys {
        return Err("Choose either --count or --keys.".into());
    }
    if (p.keys || p.count) && !p.retain.is_empty() {
        return Err("Cannot include retained values in --count or --keys.".into());
    }
    if p.limit == Some(0) {
        return Err("Supply a positive integer (1 or greater) for --limit.".into());
    }
    if let Some(sort) = &p.sort {
        sort_spec(sort)?;
    }
    if p.wheres.iter().any(|w| super::select::compound(w)) {
        return Err("OR in --where is unsupported. Repeat --where for AND or quote literal text as a JSON string.".into());
    }
    if p.wheres.len() > 16
        || p.wheres
            .iter()
            .any(|w| w.len() > 1024 || w.chars().any(unsafe_char) || !readable(w))
    {
        return Err(NO_CONDITION.into());
    }
    for keys in [&p.keep, &p.remove, &p.retain] {
        let distinct: BTreeSet<_> = keys.iter().map(|k| bare(k)).collect();
        if keys.len() > 128 || distinct.len() != keys.len() {
            return Err("Choose up to 128 distinct keys per field list.".into());
        }
    }
    if p.rename.len() > 128
        || p.transform.len() > 128
        || p.keep
            .iter()
            .chain(&p.remove)
            .chain(&p.retain)
            .chain(p.rename.keys())
            .chain(p.rename.values())
            .chain(p.transform.keys())
            .any(|s| s.is_empty() || s.len() > 256 || s.chars().any(unsafe_char))
    {
        return Err("Use up to 128 rules with nonempty field names up to 256 bytes and no control characters.".into());
    }
    if p.keep.iter().any(|k| has(&p.remove, k)) {
        return Err("A field cannot be both kept and removed.".into());
    }
    // Keeping a parent object would re-introduce every removed descendant.
    if let Some(parent) = p
        .rows
        .strip_prefix('/')
        .and_then(|path| path.split('/').next())
    {
        let key = parent.replace("~1", "/").replace("~0", "~");
        if has(&p.retain, &key) {
            return Err("Retain only siblings of the selected rows. Retaining a parent would also restore hidden fields.".into());
        }
    } else if p.retain.iter().any(|key| {
        has(&p.remove, key)
            || Profile::rule(&p.rename, key).is_some()
            || Profile::rule(&p.transform, key).is_some()
    }) {
        return Err("An edited or removed root field cannot also be retained unchanged.".into());
    }
    if p.rename
        .keys()
        .chain(p.transform.keys())
        .any(|k| !p.selected(k))
    {
        return Err(
            "Rename and transform only selected fields, using their original names.".into(),
        );
    }
    if p.rename.values().collect::<BTreeSet<_>>().len() != p.rename.len()
        || p.keep
            .iter()
            .map(|k| p.renamed(k, bare(k)))
            .collect::<BTreeSet<_>>()
            .len()
            != p.keep.len()
    {
        return Err("Two selected fields have the same output name. Choose distinct names.".into());
    }
    if p.transform
        .values()
        .any(|op| !matches!(op.as_str(), "upper" | "lower" | "length"))
    {
        return Err("Choose upper, lower or length as the transformation.".into());
    }
    if p.format == "chat"
        && (p.sort.is_some()
            || p.limit.is_some()
            || p.count
            || p.keys
            || !p.rows.is_empty()
            || !p.wheres.is_empty()
            || !p.remove.is_empty()
            || !p.retain.is_empty()
            || !p.rename.is_empty()
            || !p.transform.is_empty()
            || (!p.keep.is_empty()
                && (["from", "body"]
                    .iter()
                    .any(|key| !p.keep.iter().any(|s| s == key))
                    || p.keep.iter().any(|k| {
                        !matches!(k.as_str(), "from" | "body" | "id" | "tokens" | "age_s")
                    }))))
    {
        return Err("Format \"chat\" is for conversation payloads. Leave keep empty or keep from and body, plus optional id, age_s or tokens. Use another format for other rules.".into());
    }
    Ok(())
}

pub const NO_CONDITION: &str = "Write --where as FIELD=VALUE or FIELD!=VALUE, FIELD~TEXT or a numeric comparison (>, >=, <, <=). Use up to 16 conditions.";
pub const NO_SLASH: &str =
    "Start the JSON Pointer with a slash, like /checks. Leave it empty for the whole document.";

pub(super) fn check_pointer(pointer: &str) -> Result<(), String> {
    if !pointer.is_empty() && !pointer.starts_with('/') {
        return Err(NO_SLASH.into());
    }
    if pointer.len() > 2048
        || pointer.chars().any(unsafe_char)
        || pointer
            .split('~')
            .skip(1)
            .any(|part| !part.starts_with(['0', '1']))
    {
        return Err("Use a JSON Pointer of up to 2048 bytes. Use / for a separator, ~0 for ~ and ~1 for /. Leave the pointer empty for the root.".into());
    }
    Ok(())
}
