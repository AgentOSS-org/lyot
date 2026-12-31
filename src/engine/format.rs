//! Multi-format structured input parsers (JSON, JSONL, XML, YAML, TOML, CSV, TSV).
//! Every format normalizes cleanly into canonical JSON within Lyot's strict depth (64),
//! value-count (2,000,000), and byte-size (64 MiB) bounds so the downstream engine
//! (token breakdown, projection, `--where`, schema drift, replay, hooks) is 100% uniform.
use super::{INPUT_LIMIT, TOO_LARGE, document};
use quick_xml::{
    Reader as XmlReader, XmlVersion, escape::unescape as xml_unescape, events::Event as XmlEvent,
};
use serde_json::{Map, Number, Value};
use std::{borrow::Cow, collections::HashMap, path::Path};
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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InputFormat {
    #[default]
    Auto,
    Json,
    Jsonl,
    Yaml,
    Xml,
    Toml,
    Csv,
    Tsv,
}

impl InputFormat {
    pub fn parse_name(name: &str) -> Option<Self> {
        match name {
            "auto" => Some(Self::Auto),
            "json" => Some(Self::Json),
            "jsonl" | "ndjson" => Some(Self::Jsonl),
            "yaml" | "yml" => Some(Self::Yaml),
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
        InputFormat::Jsonl => {
            if let Some(joined) = document::jsonl_array(input) {
                Ok(Normalized {
                    json: Cow::Owned(joined),
                    format: Detected::Jsonl,
                })
            } else {
                // A single-line JSONL file is just one JSON value; wrap as array if object, or pass through.
                let trimmed = input.trim();
                if trimmed.is_empty() {
                    return Err("Invalid JSONL. Input is empty.".into());
                }
                if trimmed.starts_with('{') && document::Node::parse(trimmed).is_ok() {
                    return Ok(Normalized {
                        json: Cow::Owned(format!("[{trimmed}]")),
                        format: Detected::Jsonl,
                    });
                }
                Err("Invalid JSONL. Expected one complete JSON object or array per line.".into())
            }
        }
        InputFormat::Xml => encode_value(&parse_xml(input)?, Detected::Xml),
        InputFormat::Yaml => encode_value(&parse_yaml(input)?, Detected::Yaml),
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

    // 1. JSON / JSONL fast-path: zero overhead on normal JSON.
    //    Check TOML sections first when starting with `[` (e.g. `[package]` / `[[package]]` on stdin).
    if trimmed.starts_with('[')
        && looks_like_toml(input)
        && let Ok(val) = parse_toml(input)
    {
        return encode_value(&val, Detected::Toml);
    }
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Some(joined) = document::jsonl_array(input) {
            return Ok(Normalized {
                json: Cow::Owned(joined),
                format: Detected::Jsonl,
            });
        }
        return Ok(Normalized {
            json: Cow::Borrowed(input),
            format: Detected::Json,
        });
    }

    // 2. XML: must begin with `<`, contain a closing tag or self-closing tag, and parse cleanly.
    if trimmed.starts_with('<')
        && !looks_like_html_page(trimmed)
        && (trimmed.contains("</") || trimmed.contains("/>"))
        && let Ok(val) = parse_xml(input)
    {
        return encode_value(&val, Detected::Xml);
    }

    // 3. TOML: must have explicit `[section]` or `key = value` structure and parse cleanly.
    if looks_like_toml(input)
        && let Ok(val) = parse_toml(input)
    {
        return encode_value(&val, Detected::Toml);
    }

    // 4. YAML: must have clear multi-line structural YAML markers (never bare prose or diffs).
    if looks_like_yaml(input)
        && let Ok(val) = parse_yaml(input)
        && is_structured_yaml(&val)
    {
        return encode_value(&val, Detected::Yaml);
    }

    // 5. TSV / CSV: strict rectangular table with plausible headers and >= 1 data row.
    if looks_like_delimited(input, b'\t', 2)
        && let Ok(val) = parse_delimited(input, b'\t')
    {
        return encode_value(&val, Detected::Tsv);
    }
    if looks_like_delimited(input, b',', 2)
        && let Ok(val) = parse_delimited(input, b',')
    {
        return encode_value(&val, Detected::Csv);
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
    let mut sections = 0usize;
    let mut assigns = 0usize;
    let mut checked = 0usize;
    for raw in input.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        checked += 1;
        if checked > 40 {
            break;
        }
        if (line.starts_with('[') && line.ends_with(']'))
            && !line.starts_with("[{")
            && !line.contains(',')
        {
            sections += 1;
        } else if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if !key.is_empty()
                && !val.is_empty()
                && !key.contains(' ')
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'"'))
            {
                assigns += 1;
            }
        }
    }
    (sections >= 1 && assigns >= 1) || assigns >= 2
}

fn looks_like_yaml(input: &str) -> bool {
    let mut has_doc_marker = false;
    let mut structured_lines = 0usize;
    let mut checked = 0usize;
    for raw in input.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with("diff --git ") || line.starts_with("@@ ") {
            return false;
        }
        checked += 1;
        if checked == 1 && line == "---" {
            has_doc_marker = true;
            continue;
        }
        if checked > 40 {
            break;
        }
        if line.starts_with("- ") {
            structured_lines += 1;
            continue;
        }
        if let Some((key, rest)) = line.split_once(':') {
            let key = key.trim();
            if !key.is_empty()
                && key.len() <= 80
                && !key.contains(' ')
                && !key.starts_with("http")
                && (rest.is_empty() || rest.starts_with(' '))
            {
                structured_lines += 1;
            }
        }
    }
    has_doc_marker || structured_lines >= 2
}

fn is_structured_yaml(val: &Value) -> bool {
    match val {
        Value::Object(map) => {
            map.len() >= 2
                || map
                    .values()
                    .any(|v| matches!(v, Value::Object(_) | Value::Array(_)))
        }
        Value::Array(items) => {
            !items.is_empty()
                && items
                    .iter()
                    .all(|v| matches!(v, Value::Object(m) if !m.is_empty()))
                && (items.len() >= 2
                    || items
                        .iter()
                        .any(|v| matches!(v, Value::Object(m) if m.len() >= 2)))
        }
        _ => false,
    }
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
        .delimiter(delim)
        .from_reader(input.as_bytes());
    let mut recs = probe.records();
    let Some(Ok(hdr)) = recs.next() else {
        return false;
    };
    if hdr.len() < 2 || hdr.len() > 256 {
        return false;
    }
    for col in &hdr {
        let c = col.trim();
        if c.is_empty()
            || c.len() > 64
            || c.contains('\n')
            || c.split_whitespace().count() > 4
            || c.ends_with(['.', '!', '?', ';'])
            || c.starts_with("http://")
            || c.starts_with("https://")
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
    fn into_value(self) -> Value {
        let has_attrs = !self.attrs.is_empty();
        let has_children = !self.children.is_empty();
        let text = self.text.trim();

        if !has_attrs && !has_children {
            return if text.is_empty() {
                Value::Null
            } else {
                Value::String(text.to_owned())
            };
        }

        let mut map = Map::new();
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
        if !text.is_empty() {
            map.insert("#text".into(), Value::String(text.to_owned()));
        }
        Value::Object(map)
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
                let val = frame.into_value();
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
                let val = frame.into_value();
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
                if let Some(frame) = stack.last_mut() {
                    let raw: &str = e.as_ref();
                    if !raw.trim().is_empty()
                        || (!frame.text.is_empty() && !raw.contains('\n') && !raw.contains('\r'))
                    {
                        let unescaped = xml_unescape(raw)
                            .map_err(|err| format!("Invalid XML escape sequence: {err}."))?;
                        frame.text.push_str(&unescaped);
                    }
                }
            }
            Ok(XmlEvent::GeneralRef(e)) => {
                if let Some(frame) = stack.last_mut() {
                    let raw: &str = e.as_ref();
                    let entity = format!("&{raw};");
                    let resolved = xml_unescape(&entity).unwrap_or(Cow::Borrowed(&entity));
                    frame.text.push_str(&resolved);
                }
            }
            Ok(XmlEvent::CData(e)) => {
                if let Some(frame) = stack.last_mut() {
                    let raw: &str = e.as_ref();
                    frame.text.push_str(raw);
                }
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
        pending_key: Option<String>,
    },
}

fn yaml_scalar(raw: String, style: TScalarStyle, tag: Option<&Tag>) -> Value {
    if style != TScalarStyle::Plain {
        return Value::String(raw);
    }
    if let Some(t) = tag
        && t.handle == "tag:yaml.org,2002:"
        && t.suffix == "str"
    {
        return Value::String(raw);
    }
    match raw.as_str() {
        "" | "~" | "null" | "Null" | "NULL" => Value::Null,
        "true" | "True" | "TRUE" => Value::Bool(true),
        "false" | "False" | "FALSE" => Value::Bool(false),
        _ => {
            if let Ok(n) = raw.parse::<i64>() {
                return Value::Number(n.into());
            }
            if let Ok(n) = raw.parse::<u64>() {
                return Value::Number(n.into());
            }
            if let Ok(f) = raw.parse::<f64>()
                && f.is_finite()
                && let Some(num) = Number::from_f64(f)
            {
                return Value::Number(num);
            }
            Value::String(raw)
        }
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

fn count_nodes(v: &Value, cap: usize) -> Result<usize, String> {
    let mut stack = vec![v];
    let mut count = 0usize;
    while let Some(cur) = stack.pop() {
        count += 1;
        if count > cap {
            return Err(TOO_COMPLEX.into());
        }
        match cur {
            Value::Array(items) => stack.extend(items.iter()),
            Value::Object(map) => stack.extend(map.values()),
            _ => {}
        }
    }
    Ok(count)
}

fn parse_yaml(input: &str) -> Result<Value, String> {
    let mut parser = YamlParser::new_from_str(input);
    let mut docs: Vec<Value> = Vec::new();
    let mut stack: Vec<YamlFrame> = Vec::new();
    let mut anchors: HashMap<usize, Value> = HashMap::new();
    let mut current_doc: Option<Value> = None;
    let mut remaining = MAX_VALUES;

    let push_value = |val: Value,
                      anchor: usize,
                      stack: &mut Vec<YamlFrame>,
                      anchors: &mut HashMap<usize, Value>,
                      current_doc: &mut Option<Value>|
     -> Result<(), String> {
        if anchor != 0 {
            if anchors.len() >= MAX_ANCHORS && !anchors.contains_key(&anchor) {
                return Err(TOO_COMPLEX.into());
            }
            anchors.insert(anchor, val.clone());
        }
        match stack.last_mut() {
            Some(YamlFrame::Seq { items, .. }) => items.push(val),
            Some(YamlFrame::Map {
                entries,
                pending_key,
                ..
            }) => {
                if let Some(key) = pending_key.take() {
                    // YAML merge key `<<`: merge mapping or list of mappings into current object.
                    if key == "<<" {
                        match val {
                            Value::Object(src) => {
                                for (k, v) in src {
                                    entries.entry(k).or_insert(v);
                                }
                            }
                            Value::Array(list) => {
                                for item in list {
                                    if let Value::Object(src) = item {
                                        for (k, v) in src {
                                            entries.entry(k).or_insert(v);
                                        }
                                    }
                                }
                            }
                            other => {
                                entries.insert(key, other);
                            }
                        }
                    } else {
                        entries.insert(key, val);
                    }
                } else {
                    *pending_key = Some(value_key(val));
                }
            }
            None => *current_doc = Some(val),
        }
        Ok(())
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
                anchors.clear();
                current_doc = None;
            }
            YamlEvent::DocumentEnd => {
                if let Some(doc) = current_doc.take()
                    && !doc.is_null()
                {
                    docs.push(doc);
                }
            }
            YamlEvent::Scalar(text, style, anchor, tag) => {
                if remaining == 0 {
                    return Err(TOO_COMPLEX.into());
                }
                remaining -= 1;
                let val = yaml_scalar(text, style, tag.as_ref());
                push_value(val, anchor, &mut stack, &mut anchors, &mut current_doc)?;
            }
            YamlEvent::Alias(id) => {
                let target = anchors.get(&id).ok_or_else(|| {
                    format!(
                        "Invalid YAML at line {} column {}: unknown alias.",
                        mark.line(),
                        mark.col() + 1
                    )
                })?;
                let cost = count_nodes(target, remaining)?;
                remaining -= cost;
                let cloned = target.clone();
                push_value(cloned, 0, &mut stack, &mut anchors, &mut current_doc)?;
            }
            YamlEvent::SequenceStart(anchor, _) => {
                if stack.len() >= MAX_DEPTH || remaining == 0 {
                    return Err(TOO_COMPLEX.into());
                }
                remaining -= 1;
                stack.push(YamlFrame::Seq {
                    anchor,
                    items: Vec::new(),
                });
            }
            YamlEvent::SequenceEnd => {
                let Some(YamlFrame::Seq { anchor, items }) = stack.pop() else {
                    return Err("Invalid YAML: mismatched sequence end.".into());
                };
                push_value(
                    Value::Array(items),
                    anchor,
                    &mut stack,
                    &mut anchors,
                    &mut current_doc,
                )?;
            }
            YamlEvent::MappingStart(anchor, _) => {
                if stack.len() >= MAX_DEPTH || remaining == 0 {
                    return Err(TOO_COMPLEX.into());
                }
                remaining -= 1;
                stack.push(YamlFrame::Map {
                    anchor,
                    entries: Map::new(),
                    pending_key: None,
                });
            }
            YamlEvent::MappingEnd => {
                let Some(YamlFrame::Map {
                    anchor, entries, ..
                }) = stack.pop()
                else {
                    return Err("Invalid YAML: mismatched mapping end.".into());
                };
                push_value(
                    Value::Object(entries),
                    anchor,
                    &mut stack,
                    &mut anchors,
                    &mut current_doc,
                )?;
            }
        }
    }

    match docs.len() {
        0 => Err("Invalid YAML: empty document.".into()),
        1 => Ok(docs.into_iter().next().unwrap_or(Value::Null)),
        _ => Ok(Value::Array(docs)),
    }
}

// ---------------------------------------------------------------------------
// TOML parser
// ---------------------------------------------------------------------------

fn toml_to_json(val: toml::Value, depth: usize, remaining: &mut usize) -> Result<Value, String> {
    if depth >= MAX_DEPTH || *remaining == 0 {
        return Err(TOO_COMPLEX.into());
    }
    *remaining -= 1;
    Ok(match val {
        toml::Value::String(s) => Value::String(s),
        toml::Value::Integer(n) => Value::Number(n.into()),
        toml::Value::Float(f) => Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(f.to_string())),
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
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(false)
        .delimiter(delim)
        .from_reader(input.as_bytes());

    let raw_headers = reader
        .headers()
        .map_err(|e| format!("Invalid {kind}: {e}."))?;
    if raw_headers.is_empty() {
        return Err(format!("Invalid {kind}: missing header row."));
    }

    let mut headers: Vec<String> = Vec::with_capacity(raw_headers.len());
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (idx, h) in raw_headers.iter().enumerate() {
        let base = h.trim();
        let base = if base.is_empty() {
            format!("col_{}", idx + 1)
        } else {
            base.to_owned()
        };
        let n = counts.entry(base.clone()).or_insert(0);
        *n += 1;
        let name = if *n == 1 { base } else { format!("{base}_{n}") };
        headers.push(name);
    }

    let mut rows = Vec::new();
    let mut remaining = MAX_VALUES;
    for rec in reader.records() {
        let rec = rec.map_err(|e| format!("Invalid {kind}: {e}."))?;
        if remaining < headers.len() + 1 {
            return Err(TOO_COMPLEX.into());
        }
        remaining -= headers.len() + 1;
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
