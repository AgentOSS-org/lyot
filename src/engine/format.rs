//! Multi-format structured input parsers (JSON, JSONL, XML, YAML, TOML, CSV, TSV).
//! Every format normalizes cleanly into canonical JSON within Lyot's strict depth (64),
//! value-count (2,000,000), and byte-size (64 MiB) bounds so the downstream engine
//! (token breakdown, projection, `--where`, schema drift, replay, hooks) is 100% uniform.
use super::{INPUT_LIMIT, TOO_LARGE, document};
use quick_xml::{
    Reader as XmlReader, XmlVersion, escape::unescape as xml_unescape, events::Event as XmlEvent,
};
use serde_json::{Map, Number, Value};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::Path,
};
use yaml_rust2::{
    Event as YamlEvent,
    parser::{Parser as YamlParser, Tag},
    scanner::TScalarStyle,
};

const MAX_DEPTH: usize = 64;
const MAX_VALUES: usize = 2_000_000;
const MAX_ANCHORS: usize = 4096;
const TOO_COMPLEX: &str = "Document is too complex. Limit input to 64 levels and 2,000,000 values.";

/// Explicit or automatic input format selection (`--input`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InputFormat {
    #[default]
    Auto,
    Json,
    Jsonl,
    Yaml,
    #[serde(rename = "yaml-stream")]
    YamlStream,
    Xml,
    Toml,
    Csv,
    Tsv,
}

impl InputFormat {
    pub(super) fn is_auto(&self) -> bool {
        *self == Self::Auto
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::parse_name(&label.to_ascii_lowercase())
    }

    pub fn parse_name(name: &str) -> Option<Self> {
        match name {
            "auto" => Some(Self::Auto),
            "json" => Some(Self::Json),
            "jsonl" | "ndjson" => Some(Self::Jsonl),
            "yaml" | "yml" => Some(Self::Yaml),
            "yaml-stream" => Some(Self::YamlStream),
            "xml" => Some(Self::Xml),
            "toml" => Some(Self::Toml),
            "csv" => Some(Self::Csv),
            "tsv" => Some(Self::Tsv),
            _ => None,
        }
    }

    pub fn from_extension(path: &Path) -> Option<Self> {
        let name = path.file_name().and_then(|n| n.to_str())?;
        if matches!(name, "Cargo.lock" | "uv.lock" | "poetry.lock") {
            return Some(Self::Toml);
        }
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "json" => Some(Self::Auto),
            "jsonl" | "ndjson" => Some(Self::Jsonl),
            "yaml" | "yml" => Some(Self::Yaml),
            "xml" | "svg" | "csproj" | "vbproj" | "fsproj" | "plist" | "rss" | "atom" | "pom"
            | "xhtml" | "xsd" | "wsdl" => Some(Self::Xml),
            "toml" => Some(Self::Toml),
            "csv" => Some(Self::Csv),
            "tsv" => Some(Self::Tsv),
            _ => None,
        }
    }

    pub const fn cli_name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Json => "json",
            Self::Jsonl => "jsonl",
            Self::Yaml => "yaml",
            Self::YamlStream => "yaml-stream",
            Self::Xml => "xml",
            Self::Toml => "toml",
            Self::Csv => "csv",
            Self::Tsv => "tsv",
        }
    }
}

/// Concrete detected structured format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detected {
    Json,
    Jsonl,
    Yaml,
    Xml,
    Toml,
    Csv,
    Tsv,
}

impl Detected {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Json => "JSON",
            Self::Jsonl => "JSONL",
            Self::Yaml => "YAML",
            Self::Xml => "XML",
            Self::Toml => "TOML",
            Self::Csv => "CSV",
            Self::Tsv => "TSV",
        }
    }

    pub const fn is_json_family(self) -> bool {
        matches!(self, Self::Json | Self::Jsonl)
    }
}

/// Canonical JSON representation ready for `document::Node::parse`, plus what format was read.
pub struct Normalized<'a> {
    pub json: Cow<'a, str>,
    pub format: Detected,
}

/// Remove recognized, unindented status lines at the edges only.
/// Never search through data for a parseable fragment or skip interior lines.
pub fn mixed_document(input: &str) -> Result<std::ops::Range<usize>, String> {
    let status = |line: &str, before: bool| {
        if line.trim().is_empty() {
            return true;
        }
        // npm prints a script banner before the output, and its own notices
        // around it.
        if before && line.starts_with("> ")
            || ["npm notice", "npm warn", "npm WARN"]
                .iter()
                .any(|prefix| line.starts_with(prefix))
        {
            return !line.contains('\t');
        }
        let word = line.split([' ', ':', '.', '\t']).next().unwrap_or_default();
        // Lower-case YAML keys and assignments are data, even if they
        // happen to be named "status" or "error".
        if word.len() > 24
            || line[word.len()..].trim_start().starts_with('=')
            || line[word.len()..].starts_with(':') && word.bytes().all(|c| c.is_ascii_lowercase())
        {
            return false;
        }
        matches!(
            word.trim_matches(['[', ']']).to_ascii_lowercase().as_str(),
            "warning"
                | "warn"
                | "error"
                | "notice"
                | "info"
                | "debug"
                | "status"
                | "fetching"
                | "loading"
                | "connecting"
                | "done"
                | "finished"
                | "completed"
                | "success"
                | "ok"
        ) && !line.contains('\t')
            && (!line.contains(',') || line[word.len()..].starts_with([' ', ':']))
    };
    let mut range = 0..input.len();
    let mut stripped = 0;
    for before in [true, false] {
        while !range.is_empty() {
            let doc = &input[range.clone()];
            let line = if before {
                doc.split_inclusive('\n').next()
            } else {
                doc.split_inclusive('\n').next_back()
            }
            .unwrap_or_default();
            let text = line.trim_end_matches(['\n', '\r']);
            if !status(text, before) {
                break;
            }
            if stripped >= 8 || input.len() - doc.len() + line.len() > 4096 || line.len() > 512 {
                return Err(
                    "Too much surrounding text for --mixed. Use up to 8 short status lines.".into(),
                );
            }
            stripped += 1;
            if before {
                range.start += line.len();
            } else {
                range.end -= line.len();
            }
        }
    }
    if range.is_empty() {
        return Err("Expected a complete structured document with --mixed.".into());
    }
    let doc = &input[range.clone()];
    if stripped > 0
        && doc.trim_start().starts_with(['{', '['])
        && document::jsonl_array(doc, false)?.is_some()
    {
        return Err("Multiple JSON records in --mixed input. Supply one complete document.".into());
    }
    Ok(range)
}

/// Convert `input` into canonical JSON according to `hint` (or safe auto-detection).
pub fn normalize(input: &str, hint: InputFormat) -> Result<Normalized<'_>, String> {
    if input.len() > INPUT_LIMIT {
        return Err(TOO_LARGE.into());
    }
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    match hint {
        InputFormat::Json => Ok(Normalized {
            json: Cow::Borrowed(input),
            format: Detected::Json,
        }),
        InputFormat::Jsonl => Ok(Normalized {
            json: Cow::Owned(document::jsonl_array(input, true)?.ok_or("Invalid JSONL.")?),
            format: Detected::Jsonl,
        }),
        InputFormat::Xml => encode_value(&parse_xml(input)?, Detected::Xml),
        InputFormat::Yaml => encode_value(&parse_yaml(input)?, Detected::Yaml),
        InputFormat::YamlStream => {
            encode_value(&Value::Array(yaml_documents(input)?), Detected::Yaml)
        }
        InputFormat::Toml => encode_value(&parse_toml(input)?, Detected::Toml),
        InputFormat::Csv => encode_value(&parse_delimited(input, b',')?, Detected::Csv),
        InputFormat::Tsv => encode_value(&parse_delimited(input, b'\t')?, Detected::Tsv),
        InputFormat::Auto => normalize_auto(input),
    }
}

fn encode_value(val: &Value, format: Detected) -> Result<Normalized<'static>, String> {
    let json = serde_json::to_string(val).map_err(|_| "Unable to encode structured input.")?;
    if json.len() > INPUT_LIMIT {
        return Err(TOO_LARGE.into());
    }
    Ok(Normalized {
        json: Cow::Owned(json),
        format,
    })
}

fn normalize_auto(input: &str) -> Result<Normalized<'_>, String> {
    let trimmed = input.trim_start();
    if trimmed.is_empty() {
        return Ok(Normalized {
            json: Cow::Borrowed(input),
            format: Detected::Json,
        });
    }

    // A valid JSON document always wins over the overlapping YAML syntax.
    // Only consider flow YAML if the first key is plainly not JSON.
    if trimmed.starts_with('[')
        && looks_like_toml(input)
        && let Ok(parsed) = parse_toml(input)
    {
        return encode_value(&parsed, Detected::Toml);
    }
    if trimmed.starts_with(['{', '[']) {
        if let Some(joined) = document::jsonl_array(input, false)? {
            return Ok(Normalized {
                json: Cow::Owned(joined),
                format: Detected::Jsonl,
            });
        }
        let key = trimmed.trim_start_matches(['[', '{', ' ', '\n', '\r', '\t']);
        if !key.starts_with('"')
            && key.split_once(':').is_some_and(|(k, v)| {
                !k.is_empty()
                    && k.chars().all(|c| c.is_alphanumeric() || "_-' ".contains(c))
                    && v.starts_with(char::is_whitespace)
            })
        {
            return normalize(input, InputFormat::Yaml);
        }
        return normalize(input, InputFormat::Json);
    }

    if trimmed.starts_with('<')
        && !looks_like_html_page(trimmed)
        && (trimmed.contains("</") || trimmed.contains("/>"))
    {
        return normalize(input, InputFormat::Xml);
    }
    if looks_like_toml(input)
        && let Ok(parsed) = parse_toml(input)
    {
        return encode_value(&parsed, Detected::Toml);
    }
    if looks_like_yaml(input) {
        let val = parse_yaml(input)?;
        if val.is_object() || val.is_array() {
            return encode_value(&val, Detected::Yaml);
        }
    }
    for (delimiter, hint) in [(b'\t', InputFormat::Tsv), (b',', InputFormat::Csv)] {
        if looks_like_delimited(input, delimiter, 2) {
            return normalize(input, hint);
        }
    }

    // Fall back to JSON parser so invalid/unknown inputs report the standard diagnostic.
    Ok(Normalized {
        json: Cow::Borrowed(input),
        format: Detected::Json,
    })
}

/// Fast conservative pre-check for `lyot hook claude` so random shell prose, `git diff`,
/// build logs, and HTML snippets are skipped in microseconds.
pub fn looks_structured_for_hook(input: &str) -> bool {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let trimmed = input.trim_start();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return true;
    }
    if trimmed.starts_with('<')
        && !looks_like_html_page(trimmed)
        && (trimmed.contains("</") || trimmed.contains("/>"))
    {
        return true;
    }
    if looks_like_toml(input) {
        return true;
    }
    if looks_like_yaml(input) {
        return true;
    }
    looks_like_delimited(input, b'\t', 3) || looks_like_delimited(input, b',', 3)
}

fn looks_like_html_page(trimmed: &str) -> bool {
    let head: String = trimmed.chars().take(32).collect();
    let lower = head.to_ascii_lowercase();
    lower.starts_with("<!doctype html") || lower.starts_with("<html")
}

fn looks_like_toml(input: &str) -> bool {
    // Only inspect the first significant line. Let the parser decide
    // whether dotted/quoted keys, trailing comments and multiline text fit.
    let mut lines = input
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'));
    let Some(first) = lines.next() else {
        return false;
    };
    if first.starts_with('[') {
        return !first.starts_with("[{")
            && first.contains(']')
            && lines.any(|line| line.contains('='));
    }
    first.split_once('=').is_some_and(|(k, v)| {
        let k = k.trim();
        !k.is_empty()
            && !v.trim().is_empty()
            && (k.starts_with(['"', '\''])
                || k.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                || k.contains(".\"")
                || k.contains(".'"))
            && (first.contains(" =") || lines.any(|l| l.contains('=')))
    })
}

fn looks_like_yaml(input: &str) -> bool {
    let mut keys = 0;
    let mut structured = false;
    for raw in input.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if keys == 0 && (line == "---" || line.starts_with("--- ") || line.starts_with("%YAML ")) {
            return true;
        }
        if raw.starts_with("diff --git ") || raw.starts_with("@@ ") {
            return false;
        }
        if line.starts_with("- ") {
            return true;
        }
        if matches!(line, "..." | "---") && keys > 0 {
            return true;
        }
        if !raw.starts_with(char::is_whitespace) || keys == 0 {
            let Some((key, rest)) = line.split_once(':') else {
                return false;
            };
            let quoted = key.starts_with(['"', '\'']);
            if key.is_empty()
                || key.len() > 256
                || !quoted && key.contains(' ')
                || !(rest.is_empty() || rest.starts_with(' '))
            {
                return false;
            }
            // These lines are also valid mappings. Without a document
            // marker their common use as logs/headers makes them unsafe.
            if matches!(
                key.to_ascii_lowercase().as_str(),
                "info"
                    | "debug"
                    | "warn"
                    | "warning"
                    | "error"
                    | "trace"
                    | "fatal"
                    | "note"
                    | "help"
                    | "failed"
                    | "passed"
                    | "skipped"
                    | "content-type"
                    | "content-length"
                    | "server"
                    | "date"
                    | "cache-control"
                    | "authorization"
                    | "connection"
                    | "host"
                    | "user-agent"
                    | "accept"
                    | "feat"
                    | "fix"
                    | "chore"
                    | "docs"
                    | "refactor"
            ) || key.starts_with("X-")
                || key.starts_with("x-")
                || key.contains('-') && key.starts_with(char::is_uppercase)
                || key.starts_with("error[")
            {
                return false;
            }
            keys += 1;
            let value = rest.trim_start();
            structured |= quoted
                || value.starts_with(['[', '{', '|', '>', '&', '!', '"', '\''])
                || value.parse::<f64>().is_ok()
                || matches!(value, "null" | "false" | "true" | "~");
        } else {
            structured = true;
        }
        if structured && keys >= 32 {
            break;
        }
    }
    structured
}

fn looks_like_delimited(input: &str, delim: u8, min_lines: usize) -> bool {
    let sep = char::from(delim);
    let mut lines = input.lines().filter(|l| !l.trim().is_empty());
    let Some(header) = lines.next() else {
        return false;
    };
    if header.starts_with("diff --git ")
        || header.starts_with("<?xml")
        || header.starts_with('<')
        || !header.contains(sep)
    {
        return false;
    }
    // Quick header sanity: every header cell must look like a column name, not prose.
    let mut probe = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(false)
        .quoting(delim != b'\t')
        .delimiter(delim)
        .from_reader(input.as_bytes());
    let mut recs = probe.records();
    let Some(Ok(hdr)) = recs.next() else {
        return false;
    };
    if hdr.len() < 2 || hdr.len() > 256 {
        return false;
    }
    if delim == b'\t'
        && hdr.get(0).is_some_and(|col| {
            matches!(col, "M" | "A" | "D" | "U" | "T" | "X" | "B")
                || col.starts_with(['R', 'C']) && col[1..].bytes().all(|b| b.is_ascii_digit())
        })
    {
        return false;
    }
    if hdr.iter().filter(|name| !name.trim().is_empty()).count() < 2 {
        return false;
    }
    for col in &hdr {
        if col.trim().is_empty() {
            continue;
        }
        // A two-column "Last, First" line is especially easy to mistake for a header.
        let col = if hdr.len() > 2 { col.trim() } else { col };
        if col.len() > 64
            || !col.starts_with(|c: char| c == '_' || c.is_alphabetic())
            || !col
                .chars()
                .all(|c| c.is_alphanumeric() || "_.-".contains(c))
            || col.ends_with('.')
        {
            return false;
        }
    }
    let need_rows = min_lines.saturating_sub(1).max(1);
    let mut seen_rows = 0usize;
    for rec in recs.take(need_rows) {
        let Ok(row) = rec else {
            return false;
        };
        if row.len() != hdr.len() {
            return false;
        }
        seen_rows += 1;
    }
    seen_rows >= need_rows
}

// ---------------------------------------------------------------------------
// XML parser (quick-xml, @attr convention, zero XXE / entity-expansion bombs)
// ---------------------------------------------------------------------------

struct XmlFrame {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<(String, Value)>,
    text: String,
}

impl XmlFrame {
    fn into_value(self) -> Result<Value, String> {
        let has_children = !self.children.is_empty();
        if self.attrs.is_empty() && !has_children {
            return Ok(Value::String(self.text));
        }
        if has_children && !self.text.trim().is_empty() {
            return Err("Mixed XML text and child elements cannot be represented in order. Use an XML-aware reader.".into());
        }
        let mut map = Map::new();
        // Grouping interleaved siblings (for example, plist keys and
        // values) loses their association. Preserve the original sequence.
        if self.children.windows(2).any(|pair| pair[0].0 != pair[1].0) {
            let mut seen = HashSet::new();
            if self
                .children
                .chunk_by(|a, b| a.0 == b.0)
                .any(|group| !seen.insert(&group[0].0))
            {
                map.insert(
                    "#order".into(),
                    Value::Array(
                        self.children
                            .iter()
                            .map(|(name, _)| Value::String(name.clone()))
                            .collect(),
                    ),
                );
            }
        }
        for (k, v) in self.attrs {
            map.insert(format!("@{k}"), Value::String(v));
        }
        for (k, v) in self.children {
            match map.get_mut(&k) {
                None => {
                    map.insert(k, v);
                }
                Some(Value::Array(arr)) => {
                    arr.push(v);
                }
                Some(existing) => {
                    let prev = std::mem::replace(existing, Value::Null);
                    *existing = Value::Array(vec![prev, v]);
                }
            }
        }
        if !self.text.is_empty() && !has_children {
            map.insert("#text".into(), Value::String(self.text));
        }
        Ok(Value::Object(map))
    }
}

fn parse_xml(input: &str) -> Result<Value, String> {
    let mut reader = XmlReader::from_str(input);
    reader.config_mut().trim_text(false);
    reader.config_mut().check_end_names = true;

    let mut stack: Vec<XmlFrame> = Vec::new();
    let mut root: Option<(String, Value)> = None;
    let mut remaining = MAX_VALUES;

    let mut bump = |n: usize| -> Result<(), String> {
        if remaining < n {
            return Err(TOO_COMPLEX.into());
        }
        remaining -= n;
        Ok(())
    };

    loop {
        match reader.read_event() {
            Ok(XmlEvent::Start(e)) => {
                if stack.len() >= MAX_DEPTH {
                    return Err(TOO_COMPLEX.into());
                }
                let name = e.name().as_ref().to_owned();
                let mut attrs = Vec::new();
                for attr in e.attributes() {
                    let attr = attr.map_err(|err| format!("Invalid XML attribute: {err}."))?;
                    let key = attr.key.as_ref().to_owned();
                    let val = attr
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map_err(|err| format!("Invalid XML attribute value: {err}."))?
                        .into_owned();
                    bump(1)?;
                    attrs.push((key, val));
                }
                bump(1)?;
                stack.push(XmlFrame {
                    name,
                    attrs,
                    children: Vec::new(),
                    text: String::new(),
                });
            }
            Ok(XmlEvent::Empty(e)) => {
                if stack.len() >= MAX_DEPTH {
                    return Err(TOO_COMPLEX.into());
                }
                let name = e.name().as_ref().to_owned();
                let mut attrs = Vec::new();
                for attr in e.attributes() {
                    let attr = attr.map_err(|err| format!("Invalid XML attribute: {err}."))?;
                    let key = attr.key.as_ref().to_owned();
                    let val = attr
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map_err(|err| format!("Invalid XML attribute value: {err}."))?
                        .into_owned();
                    bump(1)?;
                    attrs.push((key, val));
                }
                bump(1)?;
                let frame = XmlFrame {
                    name: name.clone(),
                    attrs,
                    children: Vec::new(),
                    text: String::new(),
                };
                let val = frame.into_value()?;
                if let Some(parent) = stack.last_mut() {
                    parent.children.push((name, val));
                } else {
                    if root.is_some() {
                        return Err("Invalid XML: multiple root elements.".into());
                    }
                    root = Some((name, val));
                }
            }
            Ok(XmlEvent::End(_)) => {
                let Some(frame) = stack.pop() else {
                    return Err("Invalid XML: unexpected closing tag.".into());
                };
                let name = frame.name.clone();
                let val = frame.into_value()?;
                if let Some(parent) = stack.last_mut() {
                    parent.children.push((name, val));
                } else {
                    if root.is_some() {
                        return Err("Invalid XML: multiple root elements.".into());
                    }
                    root = Some((name, val));
                }
            }
            Ok(XmlEvent::Text(e)) => {
                let raw: &str = e.as_ref();
                if let Some(frame) = stack.last_mut() {
                    frame.text.push_str(raw);
                } else if !raw.trim_matches([' ', '\r', '\n', '\t']).is_empty() {
                    return Err("Invalid XML: text outside the root element.".into());
                }
            }
            Ok(XmlEvent::GeneralRef(e)) => {
                let frame = stack
                    .last_mut()
                    .ok_or("Invalid XML: entity outside the root element.")?;
                let raw: &str = e.as_ref();
                let entity = format!("&{raw};");
                let resolved = xml_unescape(&entity).unwrap_or(Cow::Borrowed(&entity));
                frame.text.push_str(&resolved);
            }
            Ok(XmlEvent::CData(e)) => {
                let frame = stack
                    .last_mut()
                    .ok_or("Invalid XML: CDATA outside the root element.")?;
                frame.text.push_str(e.as_ref());
            }
            Ok(XmlEvent::Eof) => break,
            Ok(
                XmlEvent::Comment(_) | XmlEvent::Decl(_) | XmlEvent::PI(_) | XmlEvent::DocType(_),
            ) => {}
            Err(err) => return Err(format!("Invalid XML: {err}.")),
        }
    }

    if !stack.is_empty() {
        return Err("Invalid XML: unclosed element.".into());
    }
    let Some((name, val)) = root else {
        return Err("Invalid XML: no root element found.".into());
    };
    // Unwrap a single root object so `--rows /testcase` works directly instead of `/testsuite/testcase`.
    Ok(match val {
        Value::Object(_) => val,
        other => {
            let mut m = Map::new();
            m.insert(name, other);
            Value::Object(m)
        }
    })
}

// ---------------------------------------------------------------------------
// YAML parser (streaming yaml-rust2 Parser, immune to alias/anchor bombs)
// ---------------------------------------------------------------------------

enum YamlFrame {
    Seq {
        anchor: usize,
        items: Vec<Value>,
    },
    Map {
        anchor: usize,
        entries: Map<String, Value>,
        pending_key: Option<(String, bool)>,
        explicit: HashSet<String>,
    },
}

const YAML_TAG: &str = "Unsupported YAML tag. Resolve custom tags before filtering.";
const YAML_LIMIT: &str =
    "YAML expansion is too complex. Limit input to 64 MiB, 64 levels and 2,000,000 values.";

fn yaml_tag(tag: Option<&Tag>) -> Result<Option<&str>, String> {
    match tag {
        None => Ok(None),
        Some(t) if t.handle == "tag:yaml.org,2002:" => Ok(Some(t.suffix.as_str())),
        _ => Err(YAML_TAG.into()),
    }
}

fn yaml_scalar(raw: String, style: TScalarStyle, tag: Option<&Tag>) -> Result<Value, String> {
    let tag = yaml_tag(tag)?;
    if tag == Some("str") || tag.is_none() && style != TScalarStyle::Plain {
        return Ok(Value::String(raw));
    }
    let value = match raw.as_str() {
        "" | "~" | "null" | "Null" | "NULL" => Value::Null,
        "true" | "True" | "TRUE" => Value::Bool(true),
        "false" | "False" | "FALSE" => Value::Bool(false),
        _ => {
            let digits = raw.strip_prefix(['+', '-']).unwrap_or(&raw);
            let integer = !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit());
            if let Some(oct) = raw.strip_prefix("0o") {
                u64::from_str_radix(oct, 8)
                    .map(Value::from)
                    .unwrap_or(Value::String(raw))
            } else if let Some(hex) = raw.strip_prefix("0x") {
                u64::from_str_radix(hex, 16)
                    .map(Value::from)
                    .unwrap_or(Value::String(raw))
            } else if integer {
                // Preserve IDs beyond serde_json's integer range verbatim.
                raw.parse::<i64>()
                    .map(Value::from)
                    .or_else(|_| raw.parse::<u64>().map(Value::from))
                    .unwrap_or(Value::String(raw))
            } else if let Some(num) = raw.parse::<f64>().ok().and_then(Number::from_f64) {
                Value::Number(num)
            } else {
                Value::String(raw)
            }
        }
    };
    match tag {
        None => Ok(value),
        Some("null") if value.is_null() => Ok(value),
        Some("bool") if value.is_boolean() => Ok(value),
        Some("int") if value.is_i64() || value.is_u64() => Ok(value),
        Some("float") if value.is_number() => Ok(value),
        Some("null" | "bool" | "int" | "float") => {
            Err("Invalid or out-of-range explicitly tagged YAML value.".into())
        }
        _ => Err(YAML_TAG.into()),
    }
}

fn value_key(v: Value) -> String {
    match v {
        Value::String(s) => s,
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => serde_json::to_string(&other).unwrap_or_default(),
    }
}

#[derive(Default, Clone, Copy)]
struct Expansion {
    nodes: usize,
    bytes: usize,
    depth: usize,
}

impl Expansion {
    // Compute once per anchor, including all subtrees reached via aliases.
    fn measure(&mut self, value: &Value, level: usize) {
        self.nodes += 1;
        match value {
            Value::String(s) => self.bytes += s.len(),
            Value::Object(map) => {
                self.depth = self.depth.max(level + 1);
                for (key, child) in map {
                    self.bytes += key.len();
                    self.nodes += 1;
                    self.measure(child, level + 1);
                }
            }
            Value::Array(items) => {
                self.depth = self.depth.max(level + 1);
                for item in items {
                    self.measure(item, level + 1);
                }
            }
            _ => {}
        }
    }

    fn charge(&mut self, nodes: usize, bytes: usize) -> Result<(), String> {
        self.nodes = self.nodes.checked_sub(nodes).ok_or(YAML_LIMIT)?;
        self.bytes = self.bytes.checked_sub(bytes).ok_or(YAML_LIMIT)?;
        Ok(())
    }
}

#[derive(Default)]
struct YamlDocument {
    stack: Vec<YamlFrame>,
    anchors: HashMap<usize, (Value, Expansion)>,
    root: Option<Value>,
}

impl YamlDocument {
    fn push(
        &mut self,
        val: Value,
        anchor: usize,
        merge: bool,
        budget: &mut Expansion,
        line: usize,
    ) -> Result<(), String> {
        if anchor != 0 {
            if self.anchors.len() >= MAX_ANCHORS {
                return Err(YAML_LIMIT.into());
            }
            let mut cost = Expansion::default();
            cost.measure(&val, 0);
            // The anchor table itself owns an additional copy.
            budget.charge(cost.nodes, cost.bytes)?;
            self.anchors.insert(anchor, (val.clone(), cost));
        }
        match self.stack.last_mut() {
            Some(YamlFrame::Seq { items, .. }) => items.push(val),
            Some(YamlFrame::Map {
                entries,
                pending_key,
                explicit,
                ..
            }) => {
                if let Some((key, expand)) = pending_key.take() {
                    if expand {
                        let mut apply = |item| {
                            let Value::Object(src) = item else {
                                return Err(
                                    "Invalid YAML merge. Expected a mapping or list of mappings.",
                                );
                            };
                            for (k, v) in src {
                                entries.entry(k).or_insert(v);
                            }
                            Ok(())
                        };
                        match val {
                            Value::Array(list) => list.into_iter().try_for_each(apply)?,
                            other => apply(other)?,
                        }
                    } else {
                        entries.insert(key, val);
                    }
                } else {
                    let key = value_key(val);
                    if !explicit.insert(key.clone()) {
                        return Err(format!(
                            "Duplicate key in YAML at line {line}. Use unique mapping keys."
                        ));
                    }
                    *pending_key = Some((key, merge));
                }
            }
            None => self.root = Some(val),
        }
        Ok(())
    }
}

fn yaml_documents(input: &str) -> Result<Vec<Value>, String> {
    let mut parser = YamlParser::new_from_str(input);
    let mut docs: Vec<Value> = Vec::new();
    let mut doc = YamlDocument::default();
    let mut budget = Expansion {
        nodes: MAX_VALUES,
        bytes: INPUT_LIMIT,
        depth: 0,
    };

    loop {
        let (ev, mark) = parser.next_token().map_err(|e| {
            format!(
                "Invalid YAML at line {} column {}: {}.",
                e.marker().line(),
                e.marker().col() + 1,
                e.info()
            )
        })?;
        match ev {
            YamlEvent::StreamStart | YamlEvent::Nothing => {}
            YamlEvent::StreamEnd => break,
            YamlEvent::DocumentStart => {
                doc.anchors.clear();
            }
            YamlEvent::DocumentEnd => {
                if let Some(value) = doc.root.take() {
                    docs.push(value);
                }
            }
            YamlEvent::Scalar(text, style, anchor, tag) => {
                budget.charge(1, text.len())?;
                if doc.stack.is_empty()
                    && text.is_empty()
                    && style == TScalarStyle::Plain
                    && tag.is_none()
                {
                    continue;
                }
                let merge = text == "<<" && style == TScalarStyle::Plain && tag.is_none();
                let val = yaml_scalar(text, style, tag.as_ref())?;
                doc.push(val, anchor, merge, &mut budget, mark.line())?;
            }
            YamlEvent::Alias(id) => {
                let (target, cost) = doc.anchors.get(&id).ok_or_else(|| {
                    format!(
                        "Invalid YAML at line {} column {}: unknown alias.",
                        mark.line(),
                        mark.col() + 1
                    )
                })?;
                if doc.stack.len() + cost.depth > MAX_DEPTH {
                    return Err(YAML_LIMIT.into());
                }
                budget.charge(cost.nodes, cost.bytes)?;
                doc.push(target.clone(), 0, false, &mut budget, mark.line())?;
            }
            YamlEvent::SequenceStart(anchor, tag) => {
                if yaml_tag(tag.as_ref())?.is_some_and(|t| t != "seq") {
                    return Err(YAML_TAG.into());
                }
                if doc.stack.len() >= MAX_DEPTH {
                    return Err(YAML_LIMIT.into());
                }
                budget.charge(1, 0)?;
                doc.stack.push(YamlFrame::Seq {
                    anchor,
                    items: Vec::new(),
                });
            }
            YamlEvent::SequenceEnd => {
                let Some(YamlFrame::Seq { anchor, items }) = doc.stack.pop() else {
                    return Err("Invalid YAML: mismatched sequence end.".into());
                };
                doc.push(Value::Array(items), anchor, false, &mut budget, mark.line())?;
            }
            YamlEvent::MappingStart(anchor, tag) => {
                if yaml_tag(tag.as_ref())?.is_some_and(|t| t != "map") {
                    return Err(YAML_TAG.into());
                }
                if doc.stack.len() >= MAX_DEPTH {
                    return Err(YAML_LIMIT.into());
                }
                budget.charge(1, 0)?;
                doc.stack.push(YamlFrame::Map {
                    anchor,
                    entries: Map::new(),
                    pending_key: None,
                    explicit: HashSet::new(),
                });
            }
            YamlEvent::MappingEnd => {
                let Some(YamlFrame::Map {
                    anchor, entries, ..
                }) = doc.stack.pop()
                else {
                    return Err("Invalid YAML: mismatched mapping end.".into());
                };
                doc.push(
                    Value::Object(entries),
                    anchor,
                    false,
                    &mut budget,
                    mark.line(),
                )?;
            }
        }
    }

    if docs.is_empty() {
        return Err("Invalid YAML: empty document.".into());
    }
    Ok(docs)
}

fn parse_yaml(input: &str) -> Result<Value, String> {
    let mut docs = yaml_documents(input)?;
    Ok(if docs.len() == 1 {
        docs.remove(0)
    } else {
        Value::Array(docs)
    })
}

// ---------------------------------------------------------------------------
// TOML parser
// ---------------------------------------------------------------------------

pub(super) const TOML_FLOAT: &str = "$toml.float";

fn toml_to_json(val: toml::Value, depth: usize, remaining: &mut usize) -> Result<Value, String> {
    if depth >= MAX_DEPTH || *remaining == 0 {
        return Err(TOO_COMPLEX.into());
    }
    *remaining -= 1;
    Ok(match val {
        toml::Value::String(s) => Value::String(s),
        toml::Value::Integer(n) => Value::Number(n.into()),
        toml::Value::Float(f) => Number::from_f64(f).map(Value::Number).unwrap_or_else(|| {
            let sign = if f.is_sign_negative() { "-" } else { "" };
            let kind = if f.is_nan() { "nan" } else { "inf" };
            serde_json::json!({(TOML_FLOAT):format!("{sign}{kind}")})
        }),
        toml::Value::Boolean(b) => Value::Bool(b),
        toml::Value::Datetime(dt) => Value::String(dt.to_string()),
        toml::Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(toml_to_json(item, depth + 1, remaining)?);
            }
            Value::Array(out)
        }
        toml::Value::Table(tbl) => {
            let mut map = Map::with_capacity(tbl.len());
            for (k, v) in tbl {
                if k == TOML_FLOAT {
                    return Err(
                        "Reserved TOML key $toml.float identifies non-finite floats.".into(),
                    );
                }
                map.insert(k, toml_to_json(v, depth + 1, remaining)?);
            }
            Value::Object(map)
        }
    })
}

fn parse_toml(input: &str) -> Result<Value, String> {
    let parsed: toml::Value =
        toml::from_str(input).map_err(|e| format!("Invalid TOML: {}.", e.message()))?;
    let mut remaining = MAX_VALUES;
    let val = toml_to_json(parsed, 0, &mut remaining)?;
    match &val {
        Value::Object(m) if m.is_empty() => Err("Invalid TOML: empty document.".into()),
        _ => Ok(val),
    }
}

// ---------------------------------------------------------------------------
// CSV / TSV parser
// ---------------------------------------------------------------------------

fn parse_delimited(input: &str, delim: u8) -> Result<Value, String> {
    let kind = if delim == b'\t' { "TSV" } else { "CSV" };
    if delim == b',' {
        // csv accepts EOF in a quoted cell. Check physical framing first,
        // including escaped quotes and line breaks inside quoted cells.
        let mut quoted = false;
        let mut start = true;
        let mut bytes = input.bytes().peekable();
        while let Some(byte) = bytes.next() {
            if quoted {
                if byte == b'"' && bytes.next_if_eq(&b'"').is_none() {
                    quoted = false;
                }
            } else {
                quoted = start && byte == b'"';
                start = matches!(byte, b',' | b'\r' | b'\n');
            }
        }
        if quoted {
            return Err("Invalid CSV: unterminated quoted field.".into());
        }
    }
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(false)
        .quoting(delim != b'\t')
        .delimiter(delim)
        .from_reader(input.as_bytes());

    let raw_headers = reader
        .headers()
        .map_err(|e| format!("Invalid {kind}: {e}."))?;
    if raw_headers.is_empty() {
        return Err(format!("Invalid {kind}: missing header row."));
    }

    // Reserve every literal name before synthesizing any missing/duplicate one.
    let mut used: HashSet<_> = raw_headers.iter().map(|h| h.trim().to_owned()).collect();
    let mut counts = HashMap::new();
    let mut literals = HashSet::new();
    let mut headers = Vec::with_capacity(raw_headers.len());
    for (i, name) in raw_headers.iter().map(str::trim).enumerate() {
        let base = if name.is_empty() {
            format!("col_{}", i + 1)
        } else {
            name.to_owned()
        };
        let n = counts.entry(base.clone()).or_insert(2);
        if !name.is_empty() && literals.insert(name) || name.is_empty() && used.insert(base.clone())
        {
            headers.push(base);
        } else {
            loop {
                let candidate = format!("{base}_{n}");
                *n += 1;
                if used.insert(candidate.clone()) {
                    headers.push(candidate);
                    break;
                }
            }
        }
    }

    let mut rows = Vec::new();
    let mut remaining = MAX_VALUES;
    let key_bytes: usize = headers.iter().map(String::len).sum();
    let mut remaining_bytes = INPUT_LIMIT;
    for rec in reader.records() {
        let rec = rec.map_err(|e| format!("Invalid {kind}: {e}."))?;
        if remaining < headers.len() + 1 {
            return Err(TOO_COMPLEX.into());
        }
        remaining -= headers.len() + 1;
        remaining_bytes = remaining_bytes
            .checked_sub(key_bytes + rec.as_slice().len())
            .ok_or(TOO_LARGE)?;
        let mut obj = Map::with_capacity(headers.len());
        for (key, cell) in headers.iter().zip(rec.iter()) {
            obj.insert(key.clone(), Value::String(cell.to_owned()));
        }
        rows.push(Value::Object(obj));
    }
    Ok(Value::Array(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_uses_at_attributes_and_unwraps_root_object() {
        let xml = r#"<?xml version="1.0"?>
<testsuite name="unit" tests="2" failures="1">
  <testcase name="login" classname="auth" time="0.1"/>
  <testcase name="pay" classname="bill" time="0.4">
    <failure message="timeout">stack trace here</failure>
  </testcase>
</testsuite>"#;
        let norm = normalize(xml, InputFormat::Auto).unwrap();
        assert_eq!(norm.format, Detected::Xml);
        let val: Value = serde_json::from_str(&norm.json).unwrap();
        assert_eq!(val["@name"], "unit");
        assert_eq!(val["@failures"], "1");
        assert_eq!(val["testcase"][0]["@name"], "login");
        assert_eq!(val["testcase"][1]["failure"]["@message"], "timeout");
        assert_eq!(val["testcase"][1]["failure"]["#text"], "stack trace here");
    }

    #[test]
    fn yaml_handles_multi_doc_and_blocks_alias_bombs() {
        let multi = "---\nkind: Pod\nname: web\n---\nkind: Service\nname: api\n";
        let norm = normalize(multi, InputFormat::Auto).unwrap();
        assert_eq!(norm.format, Detected::Yaml);
        let val: Value = serde_json::from_str(&norm.json).unwrap();
        assert_eq!(val.as_array().unwrap().len(), 2);
        assert_eq!(val[1]["name"], "api");

        // Classic billion-laughs YAML alias bomb must stop cleanly instead of OOMing.
        let bomb = "a: &a [1,1,1,1,1,1,1,1,1,1]\nb: &b [*a,*a,*a,*a,*a,*a,*a,*a,*a,*a]\nc: &c [*b,*b,*b,*b,*b,*b,*b,*b,*b,*b]\nd: &d [*c,*c,*c,*c,*c,*c,*c,*c,*c,*c]\ne: &e [*d,*d,*d,*d,*d,*d,*d,*d,*d,*d]\nf: &f [*e,*e,*e,*e,*e,*e,*e,*e,*e,*e]\ng: &g [*f,*f,*f,*f,*f,*f,*f,*f,*f,*f]\n";
        let err = parse_yaml(bomb).unwrap_err();
        assert!(err.contains("too complex"), "{err}");
    }

    #[test]
    fn toml_and_csv_and_tsv_parse_cleanly() {
        let toml_text = "version = 4\n\n[[package]]\nname = \"lyot\"\nversion = \"0.2.0\"\n";
        let norm = normalize(toml_text, InputFormat::Auto).unwrap();
        assert_eq!(norm.format, Detected::Toml);
        let val: Value = serde_json::from_str(&norm.json).unwrap();
        assert_eq!(val["package"][0]["name"], "lyot");

        let csv_text = "id,name,status\n1,web,ok\n2,api,failed\n";
        let norm = normalize(csv_text, InputFormat::Auto).unwrap();
        assert_eq!(norm.format, Detected::Csv);
        let val: Value = serde_json::from_str(&norm.json).unwrap();
        assert_eq!(val[1]["status"], "failed");

        let tsv_text = "id\tname\tstatus\n1\tweb\tok\n2\tapi\tfailed\n";
        let norm = normalize(tsv_text, InputFormat::Auto).unwrap();
        assert_eq!(norm.format, Detected::Tsv);
        let val: Value = serde_json::from_str(&norm.json).unwrap();
        assert_eq!(val[1]["name"], "api");
    }

    #[test]
    fn prose_git_diff_and_unclosed_html_never_false_positive() {
        assert_eq!(
            normalize("<html>", InputFormat::Auto).unwrap().format,
            Detected::Json
        );
        assert!(!looks_structured_for_hook("<html>"));
        assert!(!looks_structured_for_hook(
            "diff --git a/foo.rs b/foo.rs\n@@ -1,2 +1,2 @@\n-old\n+new\n"
        ));
        assert!(!looks_structured_for_hook("Error: something failed\n"));
        assert!(!looks_structured_for_hook(
            "running 10 tests\ntest a ... ok\ntest b ... ok\n"
        ));
    }
}
