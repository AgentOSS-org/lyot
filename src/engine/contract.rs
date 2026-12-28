//! A closed, local, observed input shape. Array entries share an item path.
//! Requiredness is relative to the parent object, never to the entire document.
use super::{
    Profile, check_size,
    document::Node,
    guide::{printable, quote},
    unsafe_char,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const LIMIT: &str = "Schema exceeds inspection limits. Use a smaller, representative input. No partial schema was accepted.";
const MAX_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Array,
    Object,
    String,
    Number,
    Integer,
    Boolean,
    Null,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    types: BTreeSet<Kind>,
    required: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Shape(BTreeMap<String, Field>);

#[derive(Default)]
struct Seen {
    types: BTreeSet<Kind>,
    total: usize,
    objects: usize,
}

#[derive(Default)]
struct Survey {
    paths: BTreeMap<String, Seen>,
    work: usize,
    bytes: usize,
}

fn escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1").replace('*', "~2")
}

impl Survey {
    fn visit(&mut self, node: &Node<'_>, path: &mut String) -> Result<(), String> {
        self.work += path.len();
        if self.work > 8 * 1024 * 1024 || path.len() > 4096 {
            return Err(LIMIT.into());
        }
        let item = self.paths.entry(path.clone()).or_default();
        if item.total == 0 {
            self.bytes += path.len();
            if self.bytes > MAX_BYTES {
                return Err(LIMIT.into());
            }
        }
        item.total += 1;
        let kind = match node {
            Node::Text(_) => Kind::String,
            Node::Array(_) => Kind::Array,
            Node::Object(_) => {
                item.objects += 1;
                Kind::Object
            }
            Node::Literal(raw) => match raw.get() {
                "null" => Kind::Null,
                "true" | "false" => Kind::Boolean,
                s if s.contains(['.', 'e', 'E']) => Kind::Number,
                _ => Kind::Integer,
            },
        };
        item.types.insert(kind);
        if self.paths.len() > 2048 {
            return Err(LIMIT.into());
        }
        let start = path.len();
        match node {
            Node::Array(items) => {
                path.push_str("/*");
                for x in items {
                    self.visit(x, path)?;
                }
                path.truncate(start);
            }
            Node::Object(fields) => {
                for (key, x) in fields {
                    if key.len() > 4096 || key.chars().any(unsafe_char) {
                        return Err(
                            "Unsupported field name in schema. Avoid controls and oversized keys."
                                .into(),
                        );
                    }
                    path.push('/');
                    path.push_str(&escape(key));
                    self.visit(x, path)?;
                    path.truncate(start);
                }
            }
            _ => (),
        }
        Ok(())
    }
}

#[derive(Serialize)]
pub struct Change<'a> {
    pub path: &'a str,
    pub kind: &'static str,
    pub before: Option<&'a Field>,
    pub after: Option<&'a Field>,
}

#[derive(Debug, Serialize)]
pub struct Drift<'a> {
    pub count: usize,
    pub changes: Vec<Change<'a>>,
    pub truncated: bool,
}

impl Drift<'_> {
    /// A few names from the accepted schema that no longer fit. New fields are
    /// only counted, because nobody has reviewed those names yet.
    pub(super) fn names(&self) -> String {
        const SHOWN: usize = 5;
        let mut parts = Vec::new();
        let mut shown = 0;
        for (kind, text) in [
            ("missing", "missing"),
            ("missing_in_some", "missing in some records"),
            ("type", "different type"),
        ] {
            let found = self.changes.iter().filter(|c| c.kind == kind);
            let names: Vec<_> = found
                .filter_map(|c| dotted(c.path))
                .take(SHOWN - shown)
                .collect();
            shown += names.len();
            if !names.is_empty() {
                parts.push(format!("{text} {}", names.join(", ")));
            }
        }
        let added = self.changes.iter().filter(|c| c.kind == "added").count();
        let added = if self.truncated { 0 } else { added };
        if added > 0 {
            parts.push(format!("{added} new"));
        }
        match self.count - shown - added {
            0 => (),
            rest => parts.push(format!("{rest} more")),
        }
        format!(": {}", parts.join("; "))
    }
}

/// What follows this field in a condition on it, such as !=ok or ?=null.
fn tested<'a>(condition: &'a str, field: &str) -> Option<&'a str> {
    let rest = condition.strip_prefix(field)?;
    let sign = rest.strip_prefix('?').unwrap_or(rest);
    let sign = sign.strip_prefix('!').unwrap_or(sign);
    sign.starts_with('=').then_some(rest)
}

/// A schema path the way --keep writes it, if it is short and printable.
fn dotted(path: &str) -> Option<String> {
    let steps = path.split('/').skip(1).filter(|step| *step != "*");
    let steps: Vec<_> = steps
        .map(|step| {
            step.replace("~2", "*")
                .replace("~1", "/")
                .replace("~0", "~")
        })
        .collect();
    if steps.is_empty() {
        return Some("the whole input".into());
    }
    let name = steps.join(".");
    printable(&name).then(|| quote(&name))
}

impl Shape {
    pub fn inspect(input: &str) -> Result<Self, String> {
        check_size(input)?;
        Self::of(&Node::parse(input)?)
    }

    pub(super) fn of(doc: &Node<'_>) -> Result<Self, String> {
        let mut s = Survey::default();
        s.visit(doc, &mut String::new())?;
        let fields = s
            .paths
            .iter()
            .map(|(path, item)| {
                let required = match path.rsplit_once('/') {
                    None => true,
                    Some((_, "*")) => false, // A list may be empty on a later call.
                    Some((parent, _)) => {
                        s.paths.get(parent).is_some_and(|p| p.objects == item.total)
                    }
                };
                (
                    path.clone(),
                    Field {
                        types: item.types.clone(),
                        required,
                    },
                )
            })
            .collect();
        let shape = Self(fields);
        shape.canonical()?;
        Ok(shape)
    }

    pub fn canonical(&self) -> Result<String, String> {
        let text = serde_json::to_string(self).map_err(|_| "Cannot encode schema.")?;
        if text.len() > MAX_BYTES || !self.0.contains_key("") || self.0.len() > 2048 {
            return Err(LIMIT.into());
        }
        Ok(text)
    }

    pub fn fingerprint(&self) -> Result<String, String> {
        Ok(format!(
            "{:x}",
            Sha256::digest(self.canonical()?.as_bytes())
        ))
    }

    pub fn diff<'a>(&'a self, actual: &'a Self) -> Drift<'a> {
        let mut result = Drift {
            count: 0,
            changes: vec![],
            truncated: false,
        };
        let mut path_bytes = 0;
        let mut add = |change: Change<'a>| {
            result.count += 1;
            path_bytes += change.path.len();
            if result.changes.len() < 24 && path_bytes <= 4096 {
                result.changes.push(change);
            } else {
                result.truncated = true;
            }
        };
        for (path, before) in &self.0 {
            let after = actual.0.get(path);
            let kind = match after {
                Some(field) if !field.types.is_subset(&before.types) => "type",
                Some(field) if before.required && !field.required => "missing_in_some",
                None if before.required
                    && path.rsplit_once('/').is_some_and(|(p, _)| {
                        actual
                            .0
                            .get(p)
                            .is_some_and(|v| v.types.contains(&Kind::Object))
                    }) =>
                {
                    "missing"
                }
                _ => continue,
            };
            add(Change {
                path,
                kind,
                before: Some(before),
                after,
            });
        }
        for (path, after) in &actual.0 {
            if !self.0.contains_key(path) {
                add(Change {
                    path,
                    kind: "added",
                    before: None,
                    after: Some(after),
                });
            }
        }
        result
    }

    // Only consider a single, whole-column rename at an unambiguous object
    // path. Keep all previous optional fields and allowed types intact.
    pub fn rename(
        &self,
        actual: &Shape,
        p: &Profile,
        from: &str,
        to: &str,
    ) -> Result<(Self, Profile), String> {
        let reject = "Unsafe repair. Require one missing selected scalar and one new field of the same type in every row. Inspect schema diff and the saved profile.";
        if !matches!(p.format.as_str(), "table" | "compact" | "lines") {
            return Err(
                "Repair needs a fixed format. Set one with --format table, compact or lines."
                    .into(),
            );
        }
        if p.keep.is_empty()
            || !p.keep.iter().any(|f| f == from)
            || p.keep.iter().any(|f| f == to)
            || p.remove.iter().any(|f| f == to)
            || p.rename.contains_key(to)
            || p.transform.contains_key(to)
            || to.is_empty()
            || to.len() > 256
            || from.len() > 256
            || to.chars().any(unsafe_char)
        {
            return Err(reject.into());
        }
        let mut parent = String::new();
        // An array index would conflate a single row's subtree with every
        // sibling at its wildcard path, so only descend through objects.
        for raw in p.rows.split('/').skip(1) {
            if !self.only(&parent, Kind::Object) {
                return Err(reject.into());
            }
            parent.push('/');
            parent.push_str(&raw.replace('*', "~2"));
        }
        if self.only(&parent, Kind::Array) {
            parent.push_str("/*");
        }
        if !self.only(&parent, Kind::Object) {
            return Err(reject.into());
        }
        let old = format!("{parent}/{}", escape(from));
        let new = format!("{parent}/{}", escape(to));
        let prev = self.0.get(&old).ok_or(reject)?;
        let next = actual.0.get(&new).ok_or(reject)?;
        if !prev.required
            || !next.required
            || prev.types.len() != 1
            || prev.types != next.types
            || prev
                .types
                .iter()
                .any(|k| matches!(k, Kind::Object | Kind::Array | Kind::Null))
            || self.0.contains_key(&new)
            || actual.0.contains_key(&old)
        {
            return Err(reject.into());
        }
        let mut expected = self.clone();
        expected.0.remove(&old);
        expected.0.insert(new, prev.clone());
        if expected.diff(actual).count != 0 {
            return Err(reject.into());
        }
        let mut fixed = p.clone();
        for k in &mut fixed.keep {
            if k == from {
                *k = to.to_owned();
            }
        }
        let alias = fixed.rename.remove(from).unwrap_or_else(|| from.to_owned());
        if alias != to {
            fixed.rename.insert(to.to_owned(), alias);
        }
        if let Some(op) = fixed.transform.remove(from) {
            fixed.transform.insert(to.to_owned(), op);
        }
        for condition in &mut fixed.wheres {
            if let Some(rest) = tested(condition, from) {
                // These would change how the condition reads.
                if to.contains('=') || to.ends_with(['!', '?']) {
                    return Err(reject.into());
                }
                *condition = format!("{to}{rest}");
            }
        }
        super::validate(&fixed)?;
        Ok((expected, fixed))
    }

    fn only(&self, path: &str, kind: Kind) -> bool {
        self.0
            .get(path)
            .is_some_and(|v| v.types.len() == 1 && v.types.contains(&kind))
    }
}

impl std::fmt::Debug for Shape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shape")
            .field("paths", &self.0.len())
            .finish()
    }
}

impl std::fmt::Debug for Change<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Change")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}
