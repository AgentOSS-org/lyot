//! A bounded inventory of source paths. Collapse ordinary array indexes into
//! one wildcard. Keep indexes above a specific rows selection distinguishable.
use super::{Profile, document::Node, escape_controls};
use std::collections::BTreeSet;

pub(super) struct Schema {
    pub fields: BTreeSet<String>,
    pub omitted: BTreeSet<String>,
    pub limited: bool,
    pub hidden_signal: bool,
    bytes: usize,
    work: usize,
}

#[derive(Clone, Copy)]
enum Scope<'a> {
    Whole,
    Hidden,
    Chat,
    Descend(&'a str),
    Record,
}

impl Schema {
    pub fn inspect(doc: &Node<'_>, p: &Profile, chat: bool) -> Self {
        let mut summary = Self {
            fields: BTreeSet::new(),
            omitted: BTreeSet::new(),
            limited: false,
            hidden_signal: false,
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
        summary.visit(doc, p, scope, &mut String::new());
        summary
    }

    fn visit(&mut self, node: &Node<'_>, p: &Profile, scope: Scope<'_>, path: &mut String) {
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
                        scope
                    };
                    self.visit(item, p, next, path);
                    path.truncate(parent_len);
                    if self.limited {
                        break;
                    }
                }
            }
            Node::Object(map) if !map.is_empty() => {
                for (name, value) in map {
                    if name.len() > 4096 {
                        self.limited = true;
                        break;
                    }
                    let escaped = name.replace('~', "~0").replace('/', "~1");
                    let next = match scope {
                        _ if path.is_empty() && p.retain.contains(name) => Scope::Whole,
                        Scope::Record if !p.selected(name) => Scope::Hidden,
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
                    if matches!(next, Scope::Hidden) && live_signal(name, value) {
                        self.hidden_signal = true;
                    }
                    path.push('/');
                    path.push_str(&escaped.replace('*', "~2"));
                    self.visit(value, p, next, path);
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
                if matches!(scope, Scope::Hidden) {
                    self.omitted.insert(display);
                }
            }
            _ => (),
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
