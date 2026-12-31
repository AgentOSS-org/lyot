//! A bounded inventory of source paths. Collapse ordinary array indexes into
//! one wildcard. Keep indexes above a specific rows selection distinguishable.
use super::{
    Profile, Records,
    document::{Fields, Node},
    escape_controls,
    select::{Selection, split},
};
use std::collections::BTreeSet;

pub(super) struct Schema {
    pub fields: BTreeSet<String>,
    pub omitted: BTreeSet<String>,
    pub limited: bool,
    /// The first few fields left out that may matter, such as a cursor.
    pub hidden: BTreeSet<String>,
    bytes: usize,
    work: usize,
}

/// Enough to name in one message.
const SIGNALS: usize = 5;

#[derive(Clone, Copy)]
enum Scope<'a> {
    Whole,
    Hidden,
    /// Inside a record that a condition rejected. Holds the length of the
    /// record's path and the fields it was rejected on.
    Filtered(usize, &'a [&'a str]),
    Chat,
    Descend(&'a str),
    Record,
    /// Only these paths, relative to here, are kept.
    Nested(&'a [&'a str]),
}

impl Schema {
    pub fn inspect(
        doc: &Node<'_>,
        p: &Profile,
        chat: bool,
        xml: bool,
        projected: Option<&Records<'_>>,
    ) -> Self {
        let mut summary = Self {
            fields: BTreeSet::new(),
            omitted: BTreeSet::new(),
            limited: false,
            hidden: BTreeSet::new(),
            bytes: 0,
            work: 0,
        };
        let scope = if chat {
            Scope::Chat
        } else if p.projected() {
            Scope::Descend(&p.rows)
        } else {
            Scope::Whole
        };
        let records = match doc.at(&p.rows) {
            Some(Node::Array(items)) => items.as_slice(),
            Some(node) => std::slice::from_ref(node),
            None => &[],
        };
        let rules = Rules {
            p,
            selection: Selection::new(p, records, xml),
            projected,
            xml,
        };
        summary.visit(doc, &rules, scope, &mut String::new());
        summary
    }

    fn visit(&mut self, node: &Node<'_>, rules: &Rules<'_>, scope: Scope<'_>, path: &mut String) {
        self.work += path.len();
        if self.work > 8 * 1024 * 1024
            || path.len() > 4096
            || self.fields.len() >= 2048
            || self.bytes >= 128 * 1024
        {
            self.limited = true;
            return;
        }
        let scope = match scope {
            Scope::Descend("")
                if !matches!(node, Node::Array(_)) && (rules.p.count || rules.p.keys) =>
            {
                Scope::Hidden
            }
            Scope::Descend("") => Scope::Record,
            s => s,
        };
        let parent_len = path.len();
        match node {
            Node::Array(items) if !items.is_empty() => {
                for (i, item) in items.iter().enumerate() {
                    path.push('/');
                    let next = if let Scope::Descend(remainder) = scope {
                        let key = i.to_string();
                        path.push_str(&key);
                        descend(remainder, &key)
                    } else {
                        path.push('*');
                        match rules.projected {
                            Some(r)
                                if matches!(scope, Scope::Record)
                                    && r.shown.get(i) == Some(&false) =>
                            {
                                match r.rejected.get(i) {
                                    Some(tested) if !tested.is_empty() => {
                                        Scope::Filtered(path.len(), tested)
                                    }
                                    _ => Scope::Hidden,
                                }
                            }
                            _ => scope,
                        }
                    };
                    self.visit(item, rules, next, path);
                    path.truncate(parent_len);
                    if self.limited {
                        break;
                    }
                }
            }
            Node::Object(map) if !map.is_empty() => {
                let p = rules.p;
                let kept = rules.kept(map, scope);
                for (name, value) in map {
                    if name.len() > 4096 {
                        self.limited = true;
                        break;
                    }
                    let escaped = name.replace('~', "~0").replace('/', "~1");
                    let mut rest = Vec::new();
                    let next = match scope {
                        _ if path.is_empty()
                            && rules.projected.is_some_and(|r| r.retains(name)) =>
                        {
                            Scope::Whole
                        }
                        Scope::Nested(_) | Scope::Record if kept.is_some() => {
                            let mut whole = false;
                            for (_, inner) in kept.iter().flatten().filter(|(k, _)| k == name) {
                                match inner {
                                    Some(path) => rest.push(*path),
                                    None => whole = true,
                                }
                            }
                            match rest.as_slice() {
                                _ if whole
                                    || rules.xml
                                        && rest.contains(&"#text")
                                        && matches!(value, Node::Text(_)) =>
                                {
                                    Scope::Whole
                                }
                                [] => Scope::Hidden,
                                paths => Scope::Nested(paths),
                            }
                        }
                        Scope::Record if rules.selection.drops(name) => Scope::Hidden,
                        Scope::Record
                            if p.transform.get(name).is_some_and(|op| op == "length")
                                && matches!(value, Node::Array(_) | Node::Object(_)) =>
                        {
                            Scope::Hidden
                        }
                        Scope::Record => Scope::Whole,
                        Scope::Descend(rest) => descend(rest, &escaped),
                        Scope::Chat
                            if path == "/conversations/*/messages/*"
                                && matches!(name.as_str(), "tokens" | "age_s" | "id")
                                && !p.keep.contains(name) =>
                        {
                            Scope::Hidden
                        }
                        Scope::Chat if path == "/left" && name == "tokens" => Scope::Hidden,
                        other => other,
                    };
                    path.push('/');
                    path.push_str(&escaped.replace('*', "~2"));
                    let unseen = match next {
                        Scope::Hidden => true,
                        Scope::Filtered(row, tested) => !judged(&path[row..], tested),
                        Scope::Nested(paths) => !covered(value, paths),
                        _ => false,
                    };
                    if unseen && live_signal(name, value) && self.hidden.len() < SIGNALS {
                        self.hidden.insert(path.clone());
                    }
                    self.visit(value, rules, next, path);
                    path.truncate(parent_len);
                    if self.limited {
                        break;
                    }
                }
            }
            _ if !path.is_empty() => {
                let display = escape_controls(&path.replace('\\', "\\\\"));
                if self.fields.insert(display.clone()) {
                    self.bytes += display.len();
                }
                // A path that cannot enter a plain value shows null instead of it.
                let unread = matches!(scope, Scope::Nested(_))
                    && !node.is_null()
                    && matches!(node, Node::Text(_) | Node::Literal(_));
                if unread || matches!(scope, Scope::Hidden | Scope::Filtered(..)) {
                    self.omitted.insert(display);
                }
            }
            _ => (),
        }
    }
}

struct Rules<'a> {
    p: &'a Profile,
    selection: Selection<'a>,
    projected: Option<&'a Records<'a>>,
    xml: bool,
}

/// A field that is kept, and which part of it if not all.
type Kept<'a> = (&'a str, Option<&'a str>);

impl<'a> Rules<'a> {
    /// Nothing means that this object has no list of kept fields.
    fn kept(&self, map: &Fields<'_>, scope: Scope<'a>) -> Option<Vec<Kept<'a>>> {
        match scope {
            Scope::Nested(paths) => Some(paths.iter().filter_map(|p| split(map, p)).collect()),
            Scope::Record if !self.p.keep.is_empty() => {
                // A length says nothing about what it counted.
                let counted = |key: &str, name: &str| {
                    Profile::rule(&self.p.transform, key).is_some_and(|op| op == "length")
                        && matches!(map.get(name), Some(Node::Array(_) | Node::Object(_)))
                };
                let columns = self.selection.columns.iter();
                Some(
                    columns
                        .filter_map(|c| c.enter(map).filter(|(name, _)| !counted(c.key, name)))
                        .collect(),
                )
            }
            _ => None,
        }
    }
}

fn descend<'a>(remaining: &'a str, key: &str) -> Scope<'a> {
    let Some(body) = remaining.strip_prefix('/') else {
        return Scope::Hidden;
    };
    let end = body.find('/').unwrap_or(body.len());
    if &body[..end] == key {
        Scope::Descend(&body[end..])
    } else {
        Scope::Hidden
    }
}

// Inspect each occurrence, including different values at the same wildcard
// path. An absent cursor or false continuation flag does not indicate a page.
fn live_signal(name: &str, value: &Node<'_>) -> bool {
    if matches!(value,Node::Literal(v) if v.get()=="null") {
        return false;
    }
    match name.to_ascii_lowercase().as_str() {
        "warning" | "warnings" | "error" | "errors" => {
            !matches!(value,Node::Array(items) if items.is_empty())
        }
        "has_more" | "hasmore" | "has_next_page" | "hasnextpage" => {
            !matches!(value,Node::Literal(v) if v.get()=="false")
        }
        "next_cursor" | "nextcursor" | "next_page" | "nextpage" | "nextpagetoken"
        | "next_page_token" => true,
        _ => false,
    }
}

/// Whether a condition rejected a record on this very field. The caller then
/// chose to leave it out. A signal lost to any other condition stays hidden.
fn judged(path: &str, tested: &[&str]) -> bool {
    let name = path
        .trim_start_matches('/')
        .replace("/*", "")
        .replace('/', ".");
    tested.iter().any(|field| {
        field
            .strip_prefix(&name)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    })
}

/// A nested selector only covers a signal when it actually reaches a
/// non-null value in each active occurrence, including every list entry.
fn covered(value: &Node<'_>, paths: &[&str]) -> bool {
    match value {
        Node::Array(items) => items
            .iter()
            .all(|item| item.is_null() || covered(item, paths)),
        Node::Object(fields) => paths.iter().any(|path| {
            let Some((field, rest)) = split(fields, path) else {
                return false;
            };
            fields
                .get(field)
                .is_some_and(|child| !child.is_null() && rest.is_none_or(|r| covered(child, &[r])))
        }),
        _ => false,
    }
}
