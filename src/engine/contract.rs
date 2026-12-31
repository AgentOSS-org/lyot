//! A closed, local, observed input shape. Array entries share an item path.
//! Requiredness is relative to the parent object, never to the entire document.
use super::{
    Profile, bare, check_size,
    costs::by_name,
    document::{Fields, Node},
    guide::{nearest, printable, quote},
    private::looks_secret,
    select::tested as tested_field,
    unsafe_char,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const LIMIT: &str = "Schema exceeds inspection limits. Use a smaller, representative input. No partial schema was accepted.";

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}
const MAX_BYTES: usize = 128 * 1024;
/// Why a repair stops when the saved format may change with the data.
pub const UNFIXED: &str = "Repair needs a fixed format.";
/// Why a repair of a nested field stops. The caller adds what to do instead.
pub const NESTED: &str =
    "Repair cannot rename a nested field yet, only one directly in each record. Nothing changed.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Array,
    Object,
    String,
    Number,
    Integer,
    Infinity,
    NegativeInfinity,
    Nan,
    NegativeNan,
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
    toml: bool,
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
        if self.toml
            && let Some(Node::Text(s)) = node.field(super::format::TOML_FLOAT)
        {
            let kind = match s.as_ref() {
                "inf" => Kind::Infinity,
                "-inf" => Kind::NegativeInfinity,
                "nan" => Kind::Nan,
                "-nan" => Kind::NegativeNan,
                _ => return Err("Invalid tagged TOML float.".into()),
            };
            item.types.insert(kind);
            return Ok(());
        }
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

/// The most names of one kind in an error.
const SHOWN: usize = 5;

/// Fields that the accepted schema does not have. Nobody has reviewed their
/// names, so only a short, printable one that is neither like a secret nor an
/// entry keyed by data, such as a user, is ever shown.
struct Added<'a> {
    known: &'a Shape,
    doc: &'a Node<'a>,
    paths: Vec<&'a str>,
    /// Whether names in the object at this path are field names.
    open: BTreeMap<&'a str, bool>,
}

impl<'a> Added<'a> {
    fn new(known: &'a Shape, actual: &'a Shape, doc: &'a Node<'a>) -> Self {
        let paths = actual.0.keys().filter(|p| !known.0.contains_key(*p));
        Self {
            known,
            doc,
            paths: paths.map(String::as_str).collect(),
            open: BTreeMap::new(),
        }
    }

    /// Each look walks the records again, so there are only a few.
    fn open(&mut self, path: &'a str) -> bool {
        const LOOKS: usize = 16;
        if let Some(open) = self.open.get(path) {
            return *open;
        }
        if self.open.len() >= LOOKS {
            return false;
        }
        let mut found = Vec::new();
        objects_at(self.doc, path, &mut found);
        let open = !found.into_iter().any(by_name);
        self.open.insert(path, open);
        open
    }

    /// The name of this new field, unless a new part of it must not be shown.
    fn name(&mut self, path: &'a str) -> Option<String> {
        let mut rest = path;
        while !self.known.0.contains_key(rest) {
            let (parent, step) = rest.rsplit_once('/')?;
            if step != "*" && (looks_secret(&plain(step)) || !self.open(parent)) {
                return None;
            }
            rest = parent;
        }
        dotted(path)
    }

    /// The first few that sit directly in an accepted object, and how many
    /// fields that leaves out. Whatever is inside a named one goes with it.
    fn names(&mut self) -> (Vec<String>, usize) {
        let mut names = Vec::new();
        let mut rest = self.paths.len();
        for path in self.paths.clone() {
            let top = path
                .rsplit_once('/')
                .is_some_and(|(parent, step)| step != "*" && self.known.0.contains_key(parent));
            if names.len() == SHOWN {
                break;
            }
            if let Some(name) = top.then(|| self.name(path)).flatten() {
                names.push(name);
                let inside = |p: &&&str| p.strip_prefix(path).is_some_and(|p| p.starts_with('/'));
                rest -= 1 + self.paths.iter().filter(inside).count();
            }
        }
        (names, rest)
    }

    /// What a missing field may be called now: a close name beside it, or the
    /// same name further inside.
    fn instead_of(&mut self, missing: &str) -> Option<String> {
        let (parent, step) = missing.rsplit_once('/')?;
        let near = |path: &&&str| {
            path.strip_prefix(parent)
                .is_some_and(|p| p.starts_with('/'))
        };
        let near: Vec<_> = self.paths.iter().filter(near).copied().collect();
        let beside: BTreeMap<String, &str> = near
            .iter()
            .filter(|path| !path[parent.len() + 1..].contains('/'))
            .map(|path| (plain(&path[parent.len() + 1..]), *path))
            .collect();
        if let Some(path) = nearest(&plain(step), beside.keys()).and_then(|name| beside.get(name)) {
            return self.name(path);
        }
        let same = near
            .into_iter()
            .filter(|p| p.ends_with(&missing[parent.len()..]));
        let path = same.min_by_key(|path| path.split('/').count())?;
        self.name(path)
    }
}

/// The objects at a schema path, where * stands for every item of a list.
fn objects_at<'n>(node: &'n Node<'n>, path: &str, out: &mut Vec<&'n Fields<'n>>) {
    let Some(path) = path.strip_prefix('/') else {
        if let Node::Object(fields) = node {
            out.push(fields);
        }
        return;
    };
    let (step, _) = path.split_once('/').unwrap_or((path, ""));
    let rest = &path[step.len()..];
    match node {
        Node::Array(items) if step == "*" => {
            items.iter().for_each(|item| objects_at(item, rest, out));
        }
        Node::Object(fields) => {
            if let Some(inner) = fields.get(&plain(step)) {
                objects_at(inner, rest, out);
            }
        }
        _ => (),
    }
}

impl Drift<'_> {
    /// A few names that no longer fit, the new ones, and which of those may
    /// be a rename. Never a value.
    pub(super) fn names(&self, known: &Shape, actual: &Shape, doc: &Node<'_>) -> String {
        let mut new = Added::new(known, actual, doc);
        let mut lost = Vec::new();
        let mut parts = Vec::new();
        let mut shown = 0;
        for (kind, text) in [
            ("missing", "missing"),
            ("missing_in_some", "missing in some records"),
            ("type", "different type"),
        ] {
            let found = self.changes.iter().filter(|c| c.kind == kind);
            let names: Vec<_> = found
                .filter_map(|c| Some((c.path, dotted(c.path)?)))
                .take(SHOWN - shown)
                .collect();
            shown += names.len();
            if kind != "type" {
                lost.extend_from_slice(&names);
            }
            let names: Vec<_> = names.into_iter().map(|(_, name)| name).collect();
            if !names.is_empty() {
                parts.push(format!("{text} {}", names.join(", ")));
            }
        }
        match self.count - shown - new.paths.len() {
            0 => (),
            rest => parts.push(format!("{rest} more")),
        }
        match new.names() {
            (names, 0) if names.is_empty() => (),
            (names, rest) if names.is_empty() => parts.push(format!("{rest} new")),
            (names, 0) => parts.push(format!("new {}", names.join(", "))),
            (names, rest) => parts.push(format!("new {} and {rest} more", names.join(", "))),
        }
        let alone = lost.len() == 1;
        let renamed: Vec<_> = lost
            .into_iter()
            .filter_map(|(path, old)| {
                let name = new.instead_of(path)?;
                Some(if alone {
                    name
                } else {
                    format!("{name} for {old}")
                })
            })
            .collect();
        let mut text = format!(": {}.", parts.join("; "));
        if !renamed.is_empty() {
            text.push_str(&format!(" Did you mean {}?", renamed.join(", ")));
        }
        text
    }
}

/// What follows this field in a condition on it, such as !=ok or ?=null.
fn tested<'a>(condition: &'a str, field: &str) -> Option<&'a str> {
    let rest = condition.strip_prefix(field)?;
    let sign = rest.strip_prefix('?').unwrap_or(rest);
    (sign.starts_with(['=', '<', '>', '~']) || sign.starts_with("!=")).then_some(rest)
}

/// One step of a schema path as the key it stands for.
fn plain(step: &str) -> String {
    step.replace("~2", "*")
        .replace("~1", "/")
        .replace("~0", "~")
}

/// A schema path the way --keep writes it, if it is short and printable.
pub(super) fn dotted(path: &str) -> Option<String> {
    let steps = path.split('/').skip(1).filter(|step| *step != "*");
    let steps: Vec<_> = steps.map(plain).collect();
    if steps.is_empty() {
        return Some("the whole input".into());
    }
    let name = steps.join(".");
    printable(&name).then(|| quote(&name))
}

impl Shape {
    pub fn inspect(input: &str) -> Result<Self, String> {
        Self::inspect_as(input, super::format::InputFormat::Auto)
    }

    pub fn inspect_as(input: &str, hint: super::format::InputFormat) -> Result<Self, String> {
        check_size(input)?;
        let norm = super::format::normalize(input, hint)?;
        Self::of(&Node::parse(&norm.json)?, norm.format.label())
    }

    pub fn inspect_rows(
        input: &str,
        hint: super::InputFormat,
        p: &Profile,
    ) -> Result<Self, String> {
        let norm = super::format::normalize(input, hint)?;
        Self::of(
            &Node::parse_rows(&norm.json, norm.format.label(), p)?,
            norm.format.label(),
        )
    }

    pub(super) fn of(doc: &Node<'_>, format: &str) -> Result<Self, String> {
        let mut s = Survey {
            toml: format == "TOML",
            ..Survey::default()
        };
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
        let digest = Sha256::digest(self.canonical()?.as_bytes());
        Ok(hex(&digest))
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
            return Err(UNFIXED.into());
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
        // A dot can also be part of a field's own name.
        let nested = |shape: &Self, key: &str| {
            let has = |key: &str| shape.0.contains_key(&format!("{parent}/{}", escape(key)));
            !has(key) && key.match_indices('.').any(|(at, _)| has(&key[..at]))
        };
        let inner = |key: &String| {
            let above = bare(key).strip_suffix(from);
            above.is_some_and(|above| above.ends_with('.')) && !p.keep.iter().any(|k| k == from)
        };
        if !from.is_empty() && p.keep.iter().any(inner) || nested(self, from) || nested(actual, to)
        {
            return Err(NESTED.into());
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
        if let Some(sort) = &mut fixed.sort {
            let (field, desc) = super::select::sort_spec(sort)?;
            if bare(field) == from {
                *sort = format!(
                    "{to}{}{}",
                    &field[from.len()..],
                    if desc { ":desc" } else { "" }
                );
            }
        }
        for condition in &mut fixed.wheres {
            if let Some(rest) = tested(condition, from) {
                // These would change how the condition reads.
                if to.contains(['=', '>', '<', '~']) || to.ends_with(['!', '?']) {
                    return Err(reject.into());
                }
                *condition = format!("{to}{rest}");
            }
        }
        super::validate(&fixed)?;
        Ok((expected, fixed))
    }

    /// Whether every field that this view needs is in the shape. If not, no
    /// input can pass both the guard and the view.
    pub fn serves(&self, p: &Profile) -> bool {
        if p.format == "chat" {
            return true;
        }
        let mut at = String::new();
        for raw in p.rows.split('/').skip(1) {
            let index = raw.bytes().all(|b| b.is_ascii_digit()) && !raw.is_empty();
            if index && self.0.contains_key(&format!("{at}/*")) {
                at.push_str("/*");
            } else {
                at.push('/');
                at.push_str(&raw.replace('*', "~2"));
            }
        }
        let rules = p.rename.keys().chain(p.transform.keys());
        let rules = rules.filter(|_| p.keep.is_empty()).map(String::as_str);
        let kept = p.keep.iter().chain(&p.remove).map(String::as_str);
        let tested = p.wheres.iter().filter_map(|text| tested_field(text));
        let sort = p
            .sort
            .as_ref()
            .and_then(|s| super::select::sort_spec(s).ok())
            .map(|(field, _)| field);
        let mut needed = kept.chain(tested).chain(rules).chain(sort);
        self.0.contains_key(&at) && needed.all(|key| bare(key) != key || self.resolves(&at, key))
    }

    /// Follow a dotted name from here, through lists.
    fn resolves(&self, at: &str, key: &str) -> bool {
        let has = |name: &str| self.0.contains_key(&format!("{at}/{}", escape(name)));
        let items = format!("{at}/*");
        has(key)
            || key.match_indices('.').any(|(i, _)| {
                let next = format!("{at}/{}", escape(&key[..i]));
                has(&key[..i]) && self.resolves(&next, &key[i + 1..])
            })
            || self.0.contains_key(&items) && self.resolves(&items, key)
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
