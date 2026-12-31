//! Change one entry of somebody's settings and leave every other byte alone.
//!
//! Parsing a file and printing it again would sort its keys, change its indentation and drop its
//! comments. This finds where a value begins and ends, and cuts or inserts text there.
use serde_json::Value;

const DEEPEST: usize = 100;

/// A value and where it is in the text.
#[derive(Debug)]
pub struct Node {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

#[derive(Debug)]
pub enum Kind {
    Object(Vec<Member>),
    Array(Vec<Node>),
    Text(String),
    Other(Value),
}

#[derive(Debug)]
pub struct Member {
    pub key: String,
    /// Where the key begins, quote included.
    pub start: usize,
    pub value: Node,
}

impl Node {
    /// The last member of that name, which is the one that every parser takes.
    pub fn get(&self, key: &str) -> Option<&Self> {
        match &self.kind {
            Kind::Object(all) => all.iter().rev().find(|m| m.key == key).map(|m| &m.value),
            _ => None,
        }
    }

    pub fn at(&self, path: &[&str]) -> Option<&Self> {
        path.iter().try_fold(self, |node, key| node.get(key))
    }

    pub fn members(&self) -> &[Member] {
        match &self.kind {
            Kind::Object(all) => all,
            _ => &[],
        }
    }

    pub fn items(&self) -> &[Self] {
        match &self.kind {
            Kind::Array(all) => all,
            _ => &[],
        }
    }

    pub fn text(&self) -> Option<&str> {
        match &self.kind {
            Kind::Text(text) => Some(text),
            _ => None,
        }
    }

    pub const fn is_object(&self) -> bool {
        matches!(self.kind, Kind::Object(_))
    }

    pub const fn is_array(&self) -> bool {
        matches!(self.kind, Kind::Array(_))
    }

    /// The same without the places, to compare two versions of a file.
    pub fn plain(&self) -> Value {
        match &self.kind {
            Kind::Object(all) => all
                .iter()
                .map(|m| (m.key.clone(), m.value.plain()))
                .collect(),
            Kind::Array(all) => all.iter().map(Self::plain).collect(),
            Kind::Text(text) => Value::from(text.as_str()),
            Kind::Other(value) => value.clone(),
        }
    }

    /// Where each part begins and ends, whether this is a list or an object.
    fn parts(&self) -> Vec<(usize, usize)> {
        match &self.kind {
            Kind::Object(all) => all.iter().map(|m| (m.start, m.value.end)).collect(),
            Kind::Array(all) => all.iter().map(|n| (n.start, n.end)).collect(),
            _ => Vec::new(),
        }
    }
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

/// Read JSON with comments and trailing commas, as editors allow in settings. An error is the byte
/// where the text stops making sense.
pub fn parse(text: &str) -> Result<Node, usize> {
    let mut reader = Reader {
        text,
        at: if text.starts_with('\u{feff}') { 3 } else { 0 },
    };
    reader.space()?;
    let root = reader.value(0)?;
    reader.space()?;
    if reader.at == text.len() {
        Ok(root)
    } else {
        Err(reader.at)
    }
}

/// The line and the column of a byte, both from 1.
pub fn place(text: &str, at: usize) -> (usize, usize) {
    let before = text.get(..at).unwrap_or(text);
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .map_or(1, |l| l.chars().count() + 1);
    (line, column)
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn space(&mut self) -> Result<(), usize> {
        loop {
            let rest = &self.text[self.at..];
            if rest.starts_with([' ', '\t', '\r', '\n']) {
                self.at += 1;
            } else if rest.starts_with("//") {
                self.at += rest.find('\n').unwrap_or(rest.len());
            } else if rest.starts_with("/*") {
                self.at += rest.find("*/").ok_or(self.at)? + 2;
            } else {
                return Ok(());
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Node, usize> {
        let start = self.at;
        if depth > DEEPEST {
            return Err(start);
        }
        let kind = match self.peek().ok_or(start)? {
            b'{' => {
                let mut all: Vec<Member> = Vec::new();
                self.list(b'}', |r| {
                    let start = r.at;
                    let key = r.string()?;
                    r.space()?;
                    if r.peek() != Some(b':') {
                        return Err(r.at);
                    }
                    r.at += 1;
                    r.space()?;
                    let value = r.value(depth + 1)?;
                    all.push(Member { key, start, value });
                    Ok(())
                })?;
                Kind::Object(all)
            }
            b'[' => {
                let mut all = Vec::new();
                self.list(b']', |r| {
                    all.push(r.value(depth + 1)?);
                    Ok(())
                })?;
                Kind::Array(all)
            }
            b'"' => Kind::Text(self.string()?),
            _ => {
                let rest = &self.text[start..];
                let end = rest
                    .find(|c: char| c.is_whitespace() || ",]}/".contains(c))
                    .unwrap_or(rest.len());
                let value = serde_json::from_str(&rest[..end]).map_err(|_| start)?;
                self.at += end;
                Kind::Other(value)
            }
        };
        Ok(Node {
            start,
            end: self.at,
            kind,
        })
    }

    fn list(
        &mut self,
        close: u8,
        mut item: impl FnMut(&mut Self) -> Result<(), usize>,
    ) -> Result<(), usize> {
        self.at += 1;
        loop {
            self.space()?;
            if self.peek() == Some(close) {
                self.at += 1;
                return Ok(());
            }
            item(self)?;
            self.space()?;
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(c) if c == close => (),
                _ => return Err(self.at),
            }
        }
    }

    fn string(&mut self) -> Result<String, usize> {
        let start = self.at;
        if self.peek() != Some(b'"') {
            return Err(start);
        }
        let bytes = self.text.as_bytes();
        let mut end = start + 1;
        loop {
            match bytes.get(end).ok_or(start)? {
                b'\\' => end += 2,
                b'"' => break,
                _ => end += 1,
            }
        }
        self.at = end + 1;
        let raw = self.text.get(start..self.at).ok_or(start)?;
        serde_json::from_str(raw).map_err(|_| start)
    }
}

/// A value to insert, with its keys in the order that a person would write them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Json {
    Text(String),
    Number(u64),
    List(Vec<Json>),
    Object(Vec<(&'static str, Json)>),
}

impl Json {
    pub fn text(value: impl Into<String>) -> Self {
        Self::Text(value.into())
    }

    fn write(&self, out: &mut String, style: &Style, indent: &str) {
        let parts: Vec<(Option<&str>, &Self)> = match self {
            Self::Text(text) => return out.push_str(&Value::from(text.as_str()).to_string()),
            Self::Number(n) => return out.push_str(&n.to_string()),
            Self::List(all) => all.iter().map(|v| (None, v)).collect(),
            Self::Object(all) => all.iter().map(|(k, v)| (Some(*k), v)).collect(),
        };
        let (open, close) = if matches!(self, Self::List(_)) {
            ('[', ']')
        } else {
            ('{', '}')
        };
        out.push(open);
        let deeper = format!("{indent}{}", style.unit);
        for (n, (key, value)) in parts.iter().enumerate() {
            if n > 0 {
                out.push(',');
            }
            if style.lines {
                out.push_str(style.end);
                out.push_str(&deeper);
            } else if n > 0 {
                out.push_str(style.gap);
            }
            if let Some(key) = key {
                out.push_str(&Value::from(*key).to_string());
                out.push(':');
                out.push_str(if style.lines { " " } else { style.gap });
            }
            value.write(out, style, &deeper);
        }
        if style.lines && !parts.is_empty() {
            out.push_str(style.end);
            out.push_str(indent);
        }
        out.push(close);
    }
}

/// How the text around an insertion looks.
struct Style {
    lines: bool,
    end: &'static str,
    unit: String,
    /// What follows a comma or a colon on a single line.
    gap: &'static str,
}

impl Style {
    fn of(text: &str, lines: bool) -> Self {
        // The first indented line is one step in.
        let unit = text
            .lines()
            .map(|line| &line[..line.len() - line.trim_start_matches([' ', '\t']).len()])
            .find(|space| !space.is_empty())
            .filter(|space| space.len() <= 8)
            .unwrap_or("  ");
        Self {
            lines,
            end: if text.contains("\r\n") { "\r\n" } else { "\n" },
            unit: unit.to_owned(),
            gap: if text.contains("\": ") || text.contains("\", ") {
                " "
            } else {
                ""
            },
        }
    }
}

/// The space that begins the line on which this byte is.
fn indent(text: &str, at: usize) -> &str {
    let line = text[..at].rfind('\n').map_or(0, |n| n + 1);
    let rest = &text[line..];
    &rest[..rest.len() - rest.trim_start_matches([' ', '\t']).len()]
}

fn cut(text: &str, from: usize, to: usize, with: &str) -> String {
    format!("{}{with}{}", &text[..from], &text[to..])
}

/// Put a value at the end of a list, or of an object if it has a key.
pub fn append(text: &str, inside: &Node, key: Option<&str>, value: &Json) -> String {
    let parts = inside.parts();
    let own = &text[inside.start..inside.end];
    let lines = if parts.is_empty() {
        // Only a file that is one line on purpose stays one line.
        text.trim().contains('\n') || text.trim().len() == own.len()
    } else {
        own.contains('\n')
    };
    let style = Style::of(text, lines);
    let base = indent(text, inside.start);
    let step = match parts.last() {
        Some((start, _)) if lines && text[..*start].ends_with(indent(text, *start)) => {
            indent(text, *start).to_owned()
        }
        _ => format!("{base}{}", style.unit),
    };
    let mut item = String::new();
    if let Some(key) = key {
        item.push_str(&Value::from(key).to_string());
        item.push(':');
        item.push_str(if lines { " " } else { style.gap });
    }
    value.write(&mut item, &style, if lines { &step } else { "" });

    let Some((_, last)) = parts.last().copied() else {
        let (open, close) = (inside.start + 1, inside.end - 1);
        if !lines {
            return cut(text, open, close, &item);
        }
        // Keep a comment that somebody left in an empty list.
        let kept = text[open..close].trim_end();
        let end = style.end;
        return cut(
            text,
            open,
            close,
            &format!("{kept}{end}{step}{item}{end}{base}"),
        );
    };
    // A note behind the last item stays on its line, and so does a comma that is already there.
    let after = &text[last..inside.end - 1];
    let (noted, comma) = note(after);
    let space = if lines {
        format!("{}{step}", style.end)
    } else {
        style.gap.to_owned()
    };
    // Where the last item had a comma, the new last item gets one.
    let (first, end) = if comma { ("", ",") } else { (",", "") };
    let noted_text = &after[..noted];
    cut(
        text,
        last,
        last + noted,
        &format!("{first}{noted_text}{space}{item}{end}"),
    )
}

/// How much of the text behind an item belongs to its line, and whether a comma is in there.
fn note(after: &str) -> (usize, bool) {
    let (mut at, mut end, mut comma) = (0, 0, false);
    while let Some(c) = after[at..].chars().next() {
        match (c, comment(&after[at..])) {
            (_, Some(length)) => {
                at += length;
                end = at;
            }
            (',', _) => {
                at += 1;
                end = at;
                comma = true;
            }
            (' ' | '\t', _) => at += 1,
            // A comma can come on a later line. Then the item goes behind that.
            _ => {
                let rest = without_comments(&after[at..]);
                let Some(later) = rest.find(',').filter(|_| !comma) else {
                    break;
                };
                at += later;
            }
        }
    }
    (end, comma)
}

/// How long the comment is that begins here.
fn comment(text: &str) -> Option<usize> {
    if text.starts_with("//") {
        Some(text.find(['\r', '\n']).unwrap_or(text.len()))
    } else if text.starts_with("/*") {
        Some(text.find("*/").map_or(text.len(), |n| n + 2))
    } else {
        None
    }
}

/// The same length of text, with blanks where the comments were.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let length = comment(rest);
        match length {
            Some(length) => out.push_str(&" ".repeat(length)),
            None => out.push(c),
        }
        rest = &rest[length.unwrap_or(c.len_utf8())..];
    }
    out
}

/// The text between two items without its comma.
fn joined(gap: &str) -> String {
    match without_comments(gap).find(',') {
        Some(at) => format!("{}{}", &gap[..at], &gap[at + 1..]),
        None => gap.to_owned(),
    }
}

/// Put another value in place of this one.
pub fn replace(text: &str, node: &Node, value: &Json) -> String {
    let lines = text[node.start..node.end].contains('\n');
    let style = Style::of(text, lines);
    let mut item = String::new();
    value.write(&mut item, &style, indent(text, node.start));
    cut(text, node.start, node.end, &item)
}

/// Take one part out of a list or an object. Comments around it stay.
pub fn remove(text: &str, inside: &Node, index: usize) -> String {
    let parts = inside.parts();
    let Some(&(start, end)) = parts.get(index) else {
        return text.to_owned();
    };
    if let Some(&(next, _)) = parts.get(index + 1) {
        return cut(text, start, next, joined(&text[end..next]).trim_start());
    }
    let (open, close) = (inside.start + 1, inside.end - 1);
    let tail = &text[end..close];
    if index > 0 {
        let before = parts[index - 1].1;
        let gap = &text[before..start];
        // If this item has a comma behind it, the one before it keeps its own, at its place.
        let rest = joined(tail);
        let kept = if rest == tail {
            joined(gap)
        } else {
            gap.to_owned()
        };
        return cut(text, before, close, &format!("{}{rest}", kept.trim_end()));
    }
    let (before, after) = (&text[open..start], joined(tail));
    if before.trim().is_empty() && after.trim().is_empty() {
        return cut(text, open, close, "");
    }
    let before = if after
        .trim_start_matches([' ', '\t'])
        .starts_with(['\r', '\n'])
    {
        before.trim_end()
    } else {
        before
    };
    cut(text, open, close, &format!("{before}{after}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn list(text: &str) -> Node {
        parse(text).unwrap()
    }

    fn item() -> Json {
        Json::Object(vec![
            ("n", Json::Number(9)),
            ("l", Json::List(vec![Json::text("x\"y")])),
        ])
    }

    #[test]
    fn reads_what_editors_accept_and_places_what_they_do_not() {
        let text =
            "\u{feff}// top\n{\"a\": [1, -2.5e3, true, null,], /* b */ \"b\\n\": \"\\u00e9\",}\n";
        assert_eq!(
            list(text).plain(),
            json!({"a": [1, -2500.0, true, null], "b\n": "é"})
        );
        for wrong in [
            "",
            "{",
            "{\"a\" 1}",
            "[1 2]",
            "{a:1}",
            "[1]]",
            "\"open",
            "/* open",
            "[tru]",
            "{\"a\":\"\\",
            "[,]",
        ] {
            assert!(parse(wrong).is_err(), "{wrong}");
        }
        assert!(parse(&"[".repeat(5000)).is_err());
        let text = "{\n  \"é\": oops\n}";
        assert_eq!(place(text, parse(text).unwrap_err()), (2, 8));
    }

    #[test]
    fn the_last_of_two_equal_keys_counts() {
        assert_eq!(
            list(r#"{"a":1,"a":{"b":"c"}}"#)
                .at(&["a", "b"])
                .unwrap()
                .text(),
            Some("c")
        );
    }

    /// Whatever the file looks like, an item that comes and goes again leaves the same bytes.
    #[test]
    fn append_then_remove_changes_nothing() {
        for text in [
            "[]",
            "[1]",
            "[1,2]",
            "[ 1, 2 ]",
            "[\n  1,\n  2\n]\n",
            "[\n\t1\n]",
            "[\r\n    1\r\n]\r\n",
            "[\n  1 // one\n]",
            "[\n  1, // one\n  2 /* two */\n  // end\n]",
            "[\n  1 /* a\n b */\n]",
            "\u{feff}[ [1],\n  [2] ]",
        ] {
            let root = list(text);
            let count = root.items().len();
            let more = append(text, &root, None, &item());
            let grown = list(&more);
            assert_eq!(grown.items().len(), count + 1, "{more}");
            assert_eq!(
                grown.items()[count].plain(),
                json!({"n": 9, "l": ["x\"y"]}),
                "{more}"
            );
            assert_eq!(remove(&more, &grown, count), text, "{more}");
        }
    }

    #[test]
    fn a_trailing_comma_or_a_late_one_stays_valid() {
        for text in [
            "[\n  1,\n]",
            "[1,]",
            "[\n  1\n  , // late\n]",
            "[1 /*,*/ ]",
            "[ // empty\n]",
        ] {
            let root = list(text);
            let count = root.items().len();
            let more = append(text, &root, None, &item());
            assert_eq!(list(&more).items().len(), count + 1, "{more}");
            for index in 0..=count {
                let less = remove(&more, &list(&more), index);
                assert_eq!(list(&less).items().len(), count, "{less}");
            }
        }
    }

    #[test]
    fn removing_keeps_the_neighbours_and_their_comments() {
        let text = "{\n  // first\n  \"a\": 1, // about a\n  // about b\n  \"b\": 2, // more b\n  \"c\": 3\n}";
        for (index, left) in [
            json!({"b": 2, "c": 3}),
            json!({"a": 1, "c": 3}),
            json!({"a": 1, "b": 2}),
        ]
        .into_iter()
        .enumerate()
        {
            let less = remove(text, &list(text), index);
            assert_eq!(list(&less).plain(), left, "{less}");
            for note in ["// first", "// about a", "// about b", "// more b"] {
                assert!(less.contains(note), "{less}");
            }
        }
    }

    #[test]
    fn new_text_looks_like_the_text_around_it() {
        let text = "{\n\t\"a\": {\n\t\t\"b\": 1\n\t}\n}\n";
        let more = append(text, &list(text), Some("k"), &item());
        assert_eq!(
            more,
            "{\n\t\"a\": {\n\t\t\"b\": 1\n\t},\n\t\"k\": {\n\t\t\"n\": 9,\n\t\t\"l\": [\n\t\t\t\"x\\\"y\"\n\t\t]\n\t}\n}\n"
        );
        let text = r#"{"a":1}"#;
        assert_eq!(
            append(text, &list(text), Some("k"), &item()),
            r#"{"a":1,"k":{"n":9,"l":["x\"y"]}}"#
        );
        let text = "{\r\n  \"a\": 1\r\n}";
        let more = append(text, &list(text), Some("k"), &item());
        assert!(!more.replace("\r\n", "").contains('\n'), "{more:?}");
    }

    #[test]
    fn replace_touches_one_value() {
        let text = "{ \"a\" : \"old\" , \"b\": 2 } // end";
        let root = list(text);
        let new = replace(text, root.get("a").unwrap(), &Json::text("n\\ew"));
        assert_eq!(new, "{ \"a\" : \"n\\\\ew\" , \"b\": 2 } // end");
    }
}
