//! Stateless transforms shared by the command wrapper, replay and local UI.
//! Parse and check the entire request before returning any part of the view.
mod chat;
pub mod contract;
mod costs;
mod document;
mod format;
mod guide;
mod private;
mod profile;
mod rows;
mod schema;
mod select;
mod tokens;

pub use costs::{Costs, Field, costs, costs_as, costs_at, shorten};
use document::Node;
pub use format::{Detected, InputFormat, looks_structured_for_hook, mixed_document};
pub use guide::{absent, absent_as, guide, guide_as, nearest, shell};
pub use profile::{NO_CONDITION, NO_SLASH, Profile, unsafe_char, validate};
use rows::Records;
use schema::Schema;
pub use select::bare;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fmt::Write, io};
use tokens::Tokenizer;

/// The caller should enforce this limit before buffering a stream.
pub const INPUT_LIMIT: usize = 64 * 1024 * 1024;

/// Text from a file or another program. Windows tools can mark the start of
/// UTF-8, and Windows PowerShell writes files as UTF-16 with a mark.
pub fn text(mut data: Vec<u8>) -> Option<String> {
    if let Some(wide) = data.strip_prefix(b"\xff\xfe") {
        let (units, rest) = wide.as_chunks::<2>();
        let units = units.iter().map(|u| u16::from_le_bytes(*u));
        return rest
            .is_empty()
            .then(|| char::decode_utf16(units).collect::<Result<_, _>>().ok())?;
    }
    // Windows PowerShell can add the mark more than once. Drop them together,
    // because each removal moves everything after it.
    let marks = data.as_chunks::<3>().0.iter();
    let marks = marks.take_while(|c| *c == b"\xef\xbb\xbf").count();
    data.drain(..marks * 3);
    String::from_utf8(data).ok()
}
pub const TOO_LARGE: &str = "Input exceeds 64 MiB. Ask for fewer records.";
const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;
const OVERSIZE: &str =
    "Rendered view exceeds 4 MiB. Choose fewer fields with --keep, or a smaller input page.";

type FormatLabel = &'static str;

fn default_input_format() -> &'static str {
    "AUTO" // v0.2 payloads predate parser persistence.
}

fn read_input_format<'de, D: serde::Deserializer<'de>>(de: D) -> Result<&'static str, D::Error> {
    let label = String::deserialize(de)?;
    ["JSON", "JSONL", "YAML", "XML", "TOML", "CSV", "TSV", "AUTO"]
        .into_iter()
        .find(|candidate| *candidate == label)
        .ok_or_else(|| serde::de::Error::custom("unknown cached input format"))
}

/// Exact token counts refer to input and text as UTF-8, with no tool envelope.
#[derive(Clone, Serialize, Deserialize)]
pub struct Output {
    pub text: String,
    pub format: String,
    /// Detected or explicit source data format (JSON, JSONL, YAML, XML, TOML, CSV, TSV).
    #[serde(
        deserialize_with = "read_input_format",
        default = "default_input_format"
    )]
    pub input_format: FormatLabel,
    pub input_tokens: usize,
    pub output_tokens: usize,
    pub fields: Vec<String>,
    pub omitted: Vec<String>,
    pub notes: Vec<String>,
    /// Notes that change how to read this one view, so callers must show them.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

fn check_size(input: &str) -> Result<(), String> {
    if input.len() > INPUT_LIMIT {
        return Err(TOO_LARGE.into());
    }
    Ok(())
}

// Cached views may contain the original payload and field names. Keep them
// out of diagnostics even if a caller logs an entire result by mistake.
impl std::fmt::Debug for Output {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Output")
            .field("input_tokens", &self.input_tokens)
            .field("output_tokens", &self.output_tokens)
            .field("field_count", &self.fields.len())
            .field("omitted_count", &self.omitted.len())
            .finish_non_exhaustive()
    }
}

/// How many tokens a text is for one of the two tokenizers that a profile can
/// name. Any other name counts as o200k_base, as it does in a profile.
pub fn tokens(text: &str, tokenizer: &str) -> Result<usize, String> {
    Tokenizer::named(tokenizer).count(text)
}

/// Retrieve one exact JSON Pointer from a validated response. A missing
/// field is distinct from a field whose value is JSON null.
pub fn extract(input: &str, pointer: &str) -> Result<String, String> {
    extract_as(input, pointer, InputFormat::Auto)
}

pub fn extract_as(input: &str, pointer: &str, hint: InputFormat) -> Result<String, String> {
    check_size(input)?;
    profile::check_pointer(pointer)?;
    let norm = format::normalize(input, hint)?;
    let doc = Node::parse(&norm.json)?;
    let item = doc.at(pointer).ok_or(
        "Field not found. Check the JSON Pointer and use numeric indexes instead of wildcards.",
    )?;
    encode(item)
}

/// Whether a field anywhere in this input has this name, with or without a
/// trailing ?. Input that Lyot refuses has none.
pub fn mentions(input: &str, name: &str) -> bool {
    mentions_as(input, name, InputFormat::Auto)
}

pub fn mentions_as(input: &str, name: &str, hint: InputFormat) -> bool {
    check_size(input).is_ok()
        && format::normalize(input, hint)
            .ok()
            .and_then(|norm| {
                Node::parse(&norm.json).ok().map(|doc| {
                    select::mentions(&doc, name) || select::mentions(&doc, select::bare(name))
                })
            })
            .unwrap_or(false)
}

/// Render the configured view, returning no text if it cannot fit the budget.
pub fn render(input: &str, profile: &Profile) -> Result<Output, String> {
    guarded(input, profile, None)
}

pub fn guarded(
    input: &str,
    profile: &Profile,
    baseline: Option<&contract::Shape>,
) -> Result<Output, String> {
    guarded_as(input, profile, baseline, profile.input_format)
}

pub fn guarded_as(
    input: &str,
    profile: &Profile,
    baseline: Option<&contract::Shape>,
    hint: InputFormat,
) -> Result<Output, String> {
    let norm = format::normalize(input, hint)?;
    let request = Request::parse_parts(input, &norm.json, norm.format.label(), profile)?;
    verify_shape(&request, baseline, true)?;
    request.render_for(profile, baseline.is_some())
}

/// The same view for a caller that never shows how large the input was. The
/// input is not counted and `input_tokens` is 0. Counting it takes longer
/// than everything else together. Every check and refusal stays, since the
/// counter refuses no text of a size that the input may have.
pub fn guarded_unmeasured(
    input: &str,
    profile: &Profile,
    baseline: Option<&contract::Shape>,
) -> Result<Output, String> {
    guarded_unmeasured_as(input, profile, baseline, profile.input_format)
}

pub fn guarded_unmeasured_as(
    input: &str,
    profile: &Profile,
    baseline: Option<&contract::Shape>,
    hint: InputFormat,
) -> Result<Output, String> {
    let norm = format::normalize(input, hint)?;
    let request = Request::new(input, &norm.json, norm.format.label(), profile, false)?;
    verify_shape(&request, baseline, true)?;
    request.render_for(profile, baseline.is_some())
}

pub const HIDES: &str = "Guarded view could hide warnings, errors or pagination";
const REVIEW: &str = ". Review --retain and the selection.";

/// Name the fields that a guarded view may not leave out, and the options that
/// keep them.
fn hides(paths: &BTreeSet<String>, p: &Profile) -> String {
    let (mut names, mut top, mut inside) = (Vec::new(), Vec::new(), false);
    for path in paths {
        let steps: Vec<_> = path.split('/').skip(1).collect();
        names.push(match steps.as_slice() {
            [key] => format!("top-level \"{key}\""),
            // Only its own name is known to be safe to print.
            _ => contract::dotted(path).unwrap_or_else(|| {
                format!("a nested \"{}\"", steps.last().copied().unwrap_or_default())
            }),
        });
        let here = path
            .strip_prefix(&p.rows)
            .is_some_and(|r| r.starts_with('/'));
        if steps.len() > 1 && here {
            inside = true;
        } else if let Some(key) = steps.first() {
            let key = key.replace("~2", "*").replace("~1", "/").replace("~0", "~");
            if guide::printable(&key) && !key.contains(',') && !top.contains(&key) {
                top.push(key);
            }
        }
    }
    let mut fixes = Vec::new();
    if !top.is_empty() {
        // The option replaces a saved list, so repeat what is on it.
        let mut keys: Vec<_> = p
            .retain
            .iter()
            .filter(|k| !top.iter().any(|name| bare(k) == name))
            .cloned()
            .collect();
        keys.extend(top);
        let keys = guide::shell(&keys.join(","));
        fixes.push(format!(
            "Add --retain {keys} to the filter: lyot profile update NAME --retain {keys}"
        ));
    }
    if inside {
        fixes.push("Select what is inside a record with --keep.".into());
    }
    if fixes.is_empty() {
        fixes.push("Review --retain and the selection.".into());
    }
    format!("{HIDES}: {}.\n{}", names.join(", "), fixes.join("\n"))
}

const DRIFT: &str = "Schema drift detected";

/// The caller knows the source, so it adds the command that shows the rest.
fn verify_shape(
    request: &Request<'_>,
    baseline: Option<&contract::Shape>,
    named: bool,
) -> Result<(), String> {
    if let Some(known) = baseline {
        let shape = contract::Shape::of(&request.doc, request.input_format)?;
        let drift = known.diff(&shape);
        if drift.count != 0 {
            let names = if named {
                drift.names(known, &shape, &request.doc)
            } else {
                ".".into()
            };
            let changes = if drift.count == 1 {
                "change"
            } else {
                "changes"
            };
            return Err(format!(
                "{DRIFT} ({} {changes}){names} Output withheld.",
                drift.count
            ));
        }
    }
    Ok(())
}

/// Finish a drift error with the source it came from. Leaves others alone.
pub fn drifted(error: String, source: &str) -> String {
    if !error.starts_with(DRIFT) {
        return error;
    }
    format!("{error} Use lyot schema diff {source} with an independently saved input.")
}

/// Host display only. The host must already permit the entire original.
/// Errors (including a budget, shape or signal check) never fall back to raw.
pub fn present(
    input: &str,
    profile: &Profile,
    baseline: Option<&contract::Shape>,
    introduce: bool,
) -> Result<(Output, bool), String> {
    present_as(input, profile, baseline, introduce, profile.input_format)
}

pub fn present_as(
    input: &str,
    profile: &Profile,
    baseline: Option<&contract::Shape>,
    introduce: bool,
    hint: InputFormat,
) -> Result<(Output, bool), String> {
    const NOTICE: &str = "\n[Lyot may hide fields. Use `lyot more` to inspect or tune.]";
    let hint = if hint == InputFormat::Auto {
        profile.input_format
    } else {
        hint
    };
    let norm = format::normalize(input, hint)?;
    let request = Request::parse_parts(input, &norm.json, norm.format.label(), profile)?;
    verify_shape(&request, baseline, false)?;
    // The host shows errors to people who may not see the names of fields.
    let mut view = request.render_for(profile, true).map_err(|e| {
        if e.starts_with(HIDES) {
            format!("{HIDES}{REVIEW}")
        } else {
            e
        }
    })?;
    let needs_hint = introduce
        && (!view.omitted.is_empty()
            || !profile.transform.is_empty()
            || !profile.rename.is_empty()
            || !profile.wheres.is_empty()
            || view.format == "chat");
    if needs_hint && view.output_tokens < view.input_tokens {
        let candidate = format!("{}{NOTICE}", view.text);
        let cost = request.measure(&candidate)?;
        if cost < view.input_tokens && profile.max_tokens.is_none_or(|limit| cost <= limit) {
            view.text = candidate;
            view.output_tokens = cost;
            return Ok((view, true));
        }
    }
    // Prefer a complete first result if we cannot explain the omission yet.
    // A configured budget can still require the shorter, unannotated view.
    if (needs_hint || view.output_tokens >= view.input_tokens)
        && profile
            .max_tokens
            .is_none_or(|limit| view.input_tokens <= limit)
    {
        view.text = input.into();
        view.format = "original".into();
        view.output_tokens = view.input_tokens;
        view.notes.clear();
        view.omitted.clear();
    }
    Ok((view, false))
}

/// Refuse to infer a row contract from an empty result set.
pub fn learn_shape(input: &str, p: &Profile) -> Result<contract::Shape, String> {
    learn_shape_as(input, p, p.input_format)
}

pub fn learn_shape_as(
    input: &str,
    p: &Profile,
    hint: InputFormat,
) -> Result<contract::Shape, String> {
    check_size(input)?;
    let norm = format::normalize(input, hint)?;
    let doc = Node::parse_rows(&norm.json, norm.format.label(), p)?;
    if matches!(doc.at(&p.rows),Some(Node::Array(rows)) if rows.is_empty()) {
        return Err("Cannot learn from empty rows. Use a trusted sample with records.".into());
    }
    contract::Shape::of(&doc, norm.format.label())
}

/// Preview the same omission checks without requiring the proposed shape
/// to match the currently pinned baseline.
pub fn preview_guarded(input: &str, p: &Profile) -> Result<Output, String> {
    preview_guarded_as(input, p, p.input_format)
}

pub fn preview_guarded_as(input: &str, p: &Profile, hint: InputFormat) -> Result<Output, String> {
    let norm = format::normalize(input, hint)?;
    Request::parse_parts(input, &norm.json, norm.format.label(), p)?.render_for(p, true)
}

/// Measure valid representations of the same selection. Strict field rules and
/// token limits stay in effect. Never retry a failed projection with broader rules.
pub fn benchmark(input: &str, profile: &Profile) -> Result<Vec<Output>, String> {
    benchmark_as(input, profile, profile.input_format)
}

pub fn benchmark_as(
    input: &str,
    profile: &Profile,
    hint: InputFormat,
) -> Result<Vec<Output>, String> {
    let norm = format::normalize(input, hint)?;
    let request = Request::parse_parts(input, &norm.json, norm.format.label(), profile)?;
    let mut views = vec![request.render_for(profile, false)?];
    if profile.format == "chat" && !profile.keep.is_empty() {
        return Ok(views);
    }
    for name in ["compact", "table", "lines", "chat"] {
        if profile.keys
            || profile.count
            || views.iter().any(|item| item.format == name)
            || (name == "chat" && profile.projected())
        {
            continue;
        }
        let candidate = Profile {
            format: name.into(),
            ..profile.clone()
        };
        if let Ok(result) = request.render_for(&candidate, false) {
            views.push(result);
        }
    }
    Ok(views)
}

struct Request<'a> {
    input: &'a str,
    input_format: &'static str,
    doc: Node<'a>,
    tokenizer: Tokenizer,
    /// Nothing if no caller will read it.
    input_tokens: Option<usize>,
}

impl<'a> Request<'a> {
    fn parse_parts(
        raw: &'a str,
        json: &'a str,
        input_format: &'static str,
        p: &Profile,
    ) -> Result<Self, String> {
        Self::new(raw, json, input_format, p, true)
    }

    fn new(
        raw: &'a str,
        json: &'a str,
        input_format: &'static str,
        p: &Profile,
        measured: bool,
    ) -> Result<Self, String> {
        validate(p)?;
        check_size(raw)?;
        check_size(json)?;
        let doc = Node::parse_rows(json, input_format, p)?;
        let tokenizer = Tokenizer::named(&p.tokenizer);
        let input_tokens = if measured {
            Some(tokenizer.count(raw)?)
        } else {
            None
        };
        Ok(Self {
            doc,
            tokenizer,
            input: raw,
            input_format,
            input_tokens,
        })
    }

    fn measure(&self, text: &str) -> Result<usize, String> {
        bound(text)?;
        match self.input_tokens {
            Some(tokens) if text == self.input => Ok(tokens),
            _ => self.tokenizer.count(text),
        }
    }

    fn render_for(&self, p: &Profile, guarded: bool) -> Result<Output, String> {
        let mut notes = Vec::new();
        let mut format = p.format.as_str();
        let mut chat = None;
        if format == "auto" && !p.projected() && self.doc.field("conversations").is_some() {
            match chat::render(&self.doc, p) {
                Ok(view) => {
                    format = "chat";
                    chat = Some(view);
                }
                Err(_) => {
                    notes.push("Inbox shape changed or is unfamiliar. Kept all fields.".into())
                }
            }
        }
        let projected = if format != "chat" && p.projected() {
            Some(Records::collect(&self.doc, p, self.input_format)?)
        } else {
            None
        };
        let mut text = match format {
            _ if p.count || p.keys => {
                format = "compact";
                let records = projected.as_ref().ok_or("Select rows with --rows.")?;
                if p.count {
                    records.total.to_string()
                } else {
                    records.keys()?
                }
            }
            "chat" => match chat {
                Some(view) => view,
                None => chat::render(&self.doc, p)?,
            },
            "lines" => match &projected {
                Some(r) => r.lines()?,
                None => Records::collect(&self.doc, p, self.input_format)?.lines()?,
            },
            "table" => match &projected {
                Some(r) => r.table()?,
                None => match Records::envelope(&self.doc, p) {
                    Some(view) => view,
                    None => Records::collect(&self.doc, p, self.input_format)?.table()?,
                },
            },
            _ => match &projected {
                Some(r) => r.compact()?,
                None => encode(&self.doc)?,
            },
        };
        let mut output_tokens = self.measure(&text)?;
        if format == "auto" {
            format = "compact";
            let table = match &projected {
                Some(rows) => rows.table().ok(),
                None if matches!(&self.doc,Node::Array(list) if list.len()>=2) => {
                    Records::collect(&self.doc, p, self.input_format)
                        .and_then(|r| r.table())
                        .ok()
                }
                None => Records::envelope(&self.doc, p),
            };
            if let Some(candidate) = table
                && let Ok(table_tokens) = self.measure(&candidate)
            {
                notes.push(format!(
                    "Compact used {output_tokens} tokens and table used {table_tokens}."
                ));
                if table_tokens < output_tokens {
                    text = candidate;
                    output_tokens = table_tokens;
                    format = "table";
                }
            }
        }
        if let Some(limit) = p.max_tokens
            && output_tokens > limit
        {
            return Err(format!(
                "Token budget exceeded. The view needs {output_tokens} tokens and the limit is {limit}. Raise the limit or select fewer fields."
            ));
        }
        let schema = Schema::inspect(
            &self.doc,
            p,
            format == "chat",
            self.input_format == "XML",
            projected.as_ref(),
        );
        if guarded && !schema.hidden.is_empty() {
            return Err(hides(&schema.hidden, p));
        }
        if guarded && schema.limited {
            return Err(format!("{HIDES}{REVIEW}"));
        }
        if format == "chat" {
            notes.push("Chat keeps thread boundaries, senders, bodies and the remaining count. Unselected message metadata is hidden.".into());
        }
        if !p.transform.is_empty() {
            notes.push(
                "The view includes transformed values. Use the original input for exact values."
                    .into(),
            );
        }
        if !schema.omitted.is_empty() && format != "chat" {
            notes.push("The selection omits source fields. Check pagination and warnings before using this view.".into());
        }
        let mut warnings = Vec::new();
        if let Some(records) = &projected {
            if let Some((some, all)) = records.matched {
                warnings.push(format!("{some} of {all} records match."));
            }
            if let Some(limit) = p.limit
                && !p.count
            {
                warnings.push(format!(
                    "Showing {} of {} matched records.",
                    limit.min(records.total),
                    records.total
                ));
            }
            if records.joined {
                warnings.push("Hint: repeat --where for multiple conditions.".into());
            }
            warnings.extend(guide::unseen(&self.doc, p, self.input_format == "XML"));
        }
        notes.extend_from_slice(&warnings);
        if schema.limited {
            notes.push("Field inventory reached its safety limit and is incomplete. The view itself was not truncated.".into());
        }
        Ok(Output {
            text,
            format: format.into(),
            input_format: self.input_format,
            input_tokens: self.input_tokens.unwrap_or(0),
            output_tokens,
            fields: schema.fields.into_iter().collect(),
            omitted: schema.omitted.into_iter().collect(),
            notes,
            warnings,
        })
    }
}

fn bound(text: &str) -> Result<(), String> {
    if text.len() > OUTPUT_LIMIT {
        Err(OVERSIZE.into())
    } else {
        Ok(())
    }
}

// A repeated rename can expand a small document by orders of magnitude.
// Refuse excess before allocating space for the entire expansion.
#[derive(Default)]
struct Buffer(Vec<u8>);
impl io::Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.len() + bytes.len() > OUTPUT_LIMIT {
            return Err(io::Error::other(OVERSIZE));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode<T: Serialize>(value: &T) -> Result<String, String> {
    let mut buf = Buffer::default();
    serde_json::to_writer(&mut buf, value).map_err(|_| OVERSIZE)?;
    let encoded = String::from_utf8(buf.0).map_err(|_| "Unable to encode the view as UTF-8.")?;
    let text = if encoded.chars().any(profile::unsafe_char) {
        escape_controls(&encoded)
    } else {
        encoded
    };
    bound(&text)?;
    Ok(text)
}

fn escape_controls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ if profile::unsafe_char(c) => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod unmeasured {
    use super::*;

    const INBOX: &str = include_str!("../examples/inbox.json");
    const CHECKS: &str = include_str!("../examples/checks.json");

    fn profile(json: &str) -> Profile {
        serde_json::from_str(json).unwrap()
    }

    /// Everything but the size of the input, as JSON, or the refusal.
    fn both(input: &str, p: &Profile) -> [Result<String, String>; 2] {
        [guarded, guarded_unmeasured].map(|render| {
            render(input, p, None).map(|mut view| {
                view.input_tokens = 0;
                serde_json::to_string(&(&view, &view.warnings)).unwrap()
            })
        })
    }

    #[test]
    fn the_view_is_the_same_without_the_input_count() {
        let profiles = [
            "{}",
            r#"{"format":"compact"}"#,
            r#"{"format":"table","rows":"/checks","keep":["name","result"]}"#,
            r#"{"format":"lines","rows":"/checks","keep":["name"],"tokenizer":"cl100k_base"}"#,
            r#"{"rows":"/checks","keep":["name","nothing"]}"#,
            r#"{"rows":"/checks","keep":["name"],"max_tokens":3}"#,
            r#"{"format":"chat"}"#,
            r#"{"max_tokens":1}"#,
        ];
        let mut refused = 0;
        for input in [
            INBOX,
            CHECKS,
            "[1,2]",
            "{\"a\":[{\"b\":1},{\"b\":2}]}",
            "nope",
            "\"x\"",
        ] {
            for p in profiles {
                let [measured, unmeasured] = both(input, &profile(p));
                refused += usize::from(measured.is_err());
                assert_eq!(measured, unmeasured, "{p} on {input}");
            }
        }
        assert!(refused > 5 && refused < 40);
        assert_eq!(render(CHECKS, &profile("{}")).unwrap().input_tokens, 53);
        let unmeasured = guarded_unmeasured(CHECKS, &profile("{}"), None).unwrap();
        assert_eq!(unmeasured.input_tokens, 0);
    }

    /// Input that is already compact is its own view, and the view is counted.
    #[test]
    fn compact_input_is_still_counted_as_output() {
        let input = r#"[{"a":1},{"a":2},{"b":"three four five"}]"#;
        let p = profile(r#"{"format":"compact"}"#);
        let measured = render(input, &p).unwrap();
        let unmeasured = guarded_unmeasured(input, &p, None).unwrap();
        assert_eq!(measured.text, input);
        assert_eq!(measured.input_tokens, measured.output_tokens);
        assert_eq!(unmeasured.output_tokens, measured.output_tokens);
    }

    /// Valid JSON may hold any amount of white space. Lyot 0.1.4 refused a
    /// run of 999,999 with "Tokenizer limit reached", between values and
    /// inside text.
    #[test]
    fn long_white_space_is_accepted_and_counted() {
        let p = profile(r#"{"format":"compact","keep":["a"]}"#);
        for spaces in [999_998, 999_999, 1_000_000, 1_500_000] {
            let blank = " ".repeat(spaces);
            for input in [
                format!("[{{\"a\":1}},{blank}{{\"a\":2}}]"),
                format!("[{{\"a\":1,\"b\":\"{blank}x\"}},{{\"a\":2}}]"),
                format!("[{{\"a\":1}},{{\"a\":2}}]{blank}"),
            ] {
                let [measured, unmeasured] = both(&input, &p);
                assert_eq!(measured, unmeasured);
                assert!(measured.is_ok(), "{measured:?}");
                let view = render(&input, &p).unwrap();
                assert_eq!(view.text, r#"[{"a":1},{"a":2}]"#);
                let counted = view.input_tokens;
                // A token holds at most a few hundred spaces.
                assert!(
                    counted > spaces / 1000 && counted < spaces / 20,
                    "{counted}"
                );
            }
        }
        // All of the text is kept, so the view is counted too.
        let text = format!("\"{}x\"", "\u{3000}".repeat(1_000_000));
        let view = render(&text, &profile("{}")).unwrap();
        assert_eq!(view.text, text);
        assert_eq!(view.input_tokens, view.output_tokens);
    }
}
