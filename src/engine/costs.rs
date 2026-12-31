//! Show what each field of an unfamiliar document costs, then measure one
//! filter to start from. Only key names leave this module, never values.
use super::{
    Profile, Request, bare, check_size,
    document::{Fields, Node},
    format::{self, Detected, InputFormat},
    guide::{pointer, printable, record_lists, shell},
    private::{holds_secret, looks_secret},
    tokens::Tokenizer,
    unsafe_char, validate,
};
use jiter::{Jiter, JiterError, Peek};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Too little to be worth a filter.
const SMALL: usize = 50;
const LISTED: usize = 200;
/// Nested fields listed for one large field, and for one that holds most of
/// the input.
const INSIDE: usize = 30;
const DEEP: usize = 60;
/// Nested fields listed for all of the smaller fields together. One of them
/// is often what a reader wants, such as customer.name beside a large log.
const BESIDE: usize = 60;
/// Names that usually say what a record is or how it went, most useful first.
const COMMON: [&str; 26] = [
    "id",
    "number",
    "name",
    "names",
    "repotags",
    "title",
    "key",
    "job",
    "error",
    "status",
    "state",
    "conclusion",
    "result",
    "severity",
    "level",
    "message",
    "reason",
    "version",
    "kind",
    "type",
    "tag",
    "image",
    "event",
    "created_at",
    "createdat",
    "created",
];

/// Tokens that start inside this field of any record, with its name.
#[derive(Debug, Clone, Serialize)]
pub struct Field {
    pub name: String,
    /// The name is longer than a filter accepts, so this is only its start.
    #[serde(skip_serializing_if = "is_false")]
    pub shortened: bool,
    pub tokens: usize,
    /// How many records have it. If some lack it, --keep needs a ? after it.
    pub records: usize,
    /// The largest fields inside this one, already part of its tokens. Each
    /// name is a path that --keep accepts.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inside: Vec<Self>,
    /// How many more there are.
    #[serde(skip_serializing_if = "is_zero")]
    pub inside_unlisted: usize,
    /// The names inside are data, such as versions.
    #[serde(skip)]
    pub keyed: bool,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // Serde passes a reference.
fn is_zero(n: &usize) -> bool {
    *n == 0
}
#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_false(flag: &bool) -> bool {
    !flag
}

/// Up to this many bytes, --keep takes a name.
const LONGEST: usize = 256;

/// The start of a long name, and a mark that there is more. It fits the column
/// of names on a screen.
pub fn shorten(name: &str) -> String {
    const SHOWN: usize = 37;
    let mut start: String = name.chars().take(SHOWN).collect();
    if start.len() < name.len() {
        start.push('…');
    }
    start
}

/// A command and the size of exactly what it prints.
#[derive(Debug, Serialize)]
pub struct Suggestion {
    pub argv: Vec<String>,
    /// The same command, quoted for a POSIX shell.
    pub command: String,
    pub keep: Vec<String>,
    pub output_tokens: usize,
}

/// `fields`, `unlisted_tokens` and `outside_tokens` add up to `input_tokens`.
#[derive(Debug, Serialize)]
pub struct Costs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_format: Option<&'static str>,
    pub input_tokens: usize,
    pub rows: String,
    pub records: usize,
    /// More lists of records in the same document, nearest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub other_lists: Vec<List>,
    /// Top-level names beside the records, which --retain can keep.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub outside_keys: Vec<String>,
    pub field_count: usize,
    pub fields: Vec<Field>,
    pub unlisted_tokens: usize,
    pub outside_tokens: usize,
    pub suggestion: Option<Suggestion>,
    /// Turns entries keyed by name into a list. Those are records, and a
    /// filter that kept some of them would hide the others.
    pub reshape: Option<String>,
    /// Why there is no filter to suggest, or what to do instead.
    pub note: Option<String>,
}

/// Where a list is, for --rows, and how many entries it has.
#[derive(Debug, Serialize)]
pub struct List {
    pub rows: String,
    pub records: usize,
}

struct Seen<'a> {
    field: Field,
    value: &'a str,
    constant: bool,
}

/// Lyot picks the records.
pub fn costs(input: &str) -> Result<Costs, String> {
    costs_as(input, None, InputFormat::Auto)
}

/// Lyot picks the records, unless `rows` points at them.
pub fn costs_at(input: &str, rows: Option<&str>) -> Result<Costs, String> {
    costs_as(input, rows, InputFormat::Auto)
}

/// Lyot picks the records using an explicit or auto-detected input format.
pub fn costs_as(raw_input: &str, rows: Option<&str>, hint: InputFormat) -> Result<Costs, String> {
    check_size(raw_input)?;
    let norm = format::normalize(raw_input, hint)?;
    let input = norm.json.as_ref();
    let doc = Node::parse(input)?;
    let tokenizer = Tokenizer::O200k;
    let starts = tokenizer.starts(input)?;
    let json_tokens = starts.len();
    let raw_tokens = if norm.format == Detected::Json {
        json_tokens
    } else {
        tokenizer.count(raw_input)?
    };
    let input_format = (norm.format != Detected::Json).then_some(norm.format.label());
    let mut out = Costs {
        input_format,
        input_tokens: raw_tokens,
        rows: String::new(),
        records: 0,
        other_lists: Vec::new(),
        outside_keys: Vec::new(),
        field_count: 0,
        fields: Vec::new(),
        unlisted_tokens: 0,
        outside_tokens: raw_tokens,
        suggestion: None,
        reshape: None,
        note: None,
    };
    let found = match rows {
        Some(rows) => chosen(&doc, rows)?,
        None => subject(&doc),
    };
    let Subject {
        path,
        records,
        keyed,
    } = match found {
        Ok(found) => found,
        Err(note) => {
            out.note = Some(note);
            return Ok(out);
        }
    };
    let lost = "Unable to measure the fields of this input.";
    let spans = spans(input, &path, keyed.is_some()).map_err(|_| lost)?;
    let mut seen = measure(input, &spans, &starts, &data(&doc, &path)).ok_or(lost)?;
    if raw_tokens != json_tokens {
        scale_tokens(&mut seen, raw_tokens, json_tokens);
    }
    out.rows = pointer(&path);
    out.records = records;
    (out.other_lists, out.outside_keys) = beside(&doc, &path);
    out.field_count = seen.len();
    let field_total: usize = seen.iter().map(|s| s.field.tokens).sum();
    out.outside_tokens = raw_tokens.saturating_sub(field_total);

    let request = Request {
        input: raw_input,
        input_format: norm.format.label(),
        doc,
        tokenizer,
        input_tokens: Some(raw_tokens),
    };
    if let Some(name) = keyed {
        let mut cmd = reshape(&path, &name)?;
        if !norm.format.is_json_family() {
            let input_flag = if hint != InputFormat::Auto {
                format!("--input {} ", hint.cli_name())
            } else {
                String::new()
            };
            cmd = format!("lyot {input_flag}--format json | {cmd}");
        }
        out.reshape = Some(cmd);
        out.note = Some(format!(
            "Each entry is a record, not a field. Keeping a few would hide the rest, so turn them into a list first. This needs jq and saves each entry's name as \"{name}\":"
        ));
    } else if out.input_tokens < SMALL {
        out.note = Some(match empty_list(&request.doc) {
            Some(path) => format!("The list at {path} is empty. Try again when it has records."),
            None => "This is already short, so a filter would save very little.".into(),
        });
    } else {
        (out.suggestion, out.note) = suggest(&request, &out.rows, records, &seen, hint)?;
    }

    let mut fields: Vec<_> = seen.into_iter().map(|s| s.field).collect();
    fields.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.name.cmp(&b.name)));
    let total: usize = fields.iter().map(|f| f.tokens).sum();
    // A long name can hold most of the input, so it is listed all the same.
    fields.retain(|f| !f.name.is_empty() && !f.name.chars().any(unsafe_char));
    for field in fields.iter_mut().filter(|f| !printable(&f.name)) {
        field.inside_unlisted += field.inside.len();
        field.inside.clear();
        if field.name.len() > LONGEST {
            field.name = shorten(&field.name);
            field.shortened = true;
        }
    }
    fields.truncate(LISTED);
    out.unlisted_tokens = total - fields.iter().map(|f| f.tokens).sum::<usize>();
    out.fields = fields;
    Ok(out)
}

/// Proportionally map field token shares from canonical JSON back onto the raw
/// original format's exact token count while preserving `sum(fields) <= raw_tokens`.
fn scale_tokens(seen: &mut [Seen<'_>], raw_tokens: usize, json_tokens: usize) {
    if raw_tokens == json_tokens || json_tokens == 0 {
        return;
    }
    let scale = |n: usize| -> usize {
        if n == 0 || raw_tokens == 0 {
            return 0;
        }
        let scaled = (u128::from(n as u64) * u128::from(raw_tokens as u64)
            + u128::from(json_tokens as u64) / 2)
            / u128::from(json_tokens as u64);
        usize::try_from(scaled).unwrap_or(raw_tokens).max(1)
    };
    for s in seen.iter_mut() {
        s.field.tokens = scale(s.field.tokens);
        for inner in &mut s.field.inside {
            inner.tokens = scale(inner.tokens).min(s.field.tokens);
        }
    }
    let sum: usize = seen.iter().map(|s| s.field.tokens).sum();
    if sum > raw_tokens {
        let mut excess = sum - raw_tokens;
        let mut order: Vec<usize> = (0..seen.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(seen[i].field.tokens));
        while excess > 0 {
            let mut changed = false;
            for &i in &order {
                if excess == 0 {
                    break;
                }
                if seen[i].field.tokens > 0 {
                    seen[i].field.tokens -= 1;
                    excess -= 1;
                    changed = true;
                    for inner in &mut seen[i].field.inside {
                        inner.tokens = inner.tokens.min(seen[i].field.tokens);
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }
}

/// What else is there, so that nobody takes the chosen records for all of it.
fn beside(doc: &Node<'_>, path: &[String]) -> (Vec<List>, Vec<String>) {
    let lists = record_lists(doc).into_iter().filter(|(p, _)| p != path);
    let lists = lists.take(LISTED).map(|(path, items)| List {
        rows: pointer(&path),
        records: items.len(),
    });
    let keys = match (doc, path.first()) {
        (Node::Object(fields), Some(first)) => {
            // --retain splits on commas.
            let named = |k: &&String| *k != first && printable(k) && !k.contains(',');
            fields.keys().filter(named).take(LISTED).cloned().collect()
        }
        _ => Vec::new(),
    };
    (lists.collect(), keys)
}

/// The records at this pointer. The outer error is a pointer to nothing.
fn chosen(doc: &Node<'_>, rows: &str) -> Result<Result<Subject, String>, String> {
    let Some(node) = doc.at(rows) else {
        let said = "The rows pointer does not resolve. Check its keys and array indexes.";
        return Err(format!("{said}\n{}", super::guide::rows(doc, rows)));
    };
    let steps = rows.split('/').skip(1);
    let path: Vec<_> = steps
        .map(|s| s.replace("~1", "/").replace("~0", "~"))
        .collect();
    // jq needs another path through a list, so entries there stay one record.
    let through = |n: usize| matches!(doc.at(&pointer(&path[..n])), Some(Node::Array(_)));
    Ok(match node {
        Node::Object(entries) if alike(entries) && !(0..path.len()).any(through) => Ok(Subject {
            path,
            records: entries.len(),
            keyed: Some(spare_name(entries)),
        }),
        Node::Object(entries) if !entries.is_empty() => Ok(Subject {
            path,
            records: 1,
            keyed: None,
        }),
        _ => subject(node).map(|found| Subject { path, ..found }),
    })
}

struct Subject {
    path: Vec<String>,
    records: usize,
    /// Set when records are the values of an object. Holds a field name that
    /// can take their keys without replacing anything.
    keyed: Option<String>,
}

/// Find what repeats. Prefer the list that holds most of the document, then
/// entries keyed by name, then the document itself as a single record.
fn subject(doc: &Node<'_>) -> Result<Subject, String> {
    let list = |path, records| Subject {
        path,
        records,
        keyed: None,
    };
    let objects = |items: &[Node<'_>]| {
        items
            .iter()
            .filter(|n| matches!(n, Node::Object(f) if !f.is_empty()))
            .count()
    };
    match doc {
        Node::Text(_) | Node::Literal(_) => {
            Err("This is a single value. It has no fields to filter.".into())
        }
        Node::Array(items) if items.is_empty() => {
            Err("This list is empty. Try again when it has records.".into())
        }
        Node::Array(items) => match objects(items) {
            n if n == items.len() => Ok(list(Vec::new(), n)),
            0 => Err("This list has no records with named fields, so there is nothing to filter by name.".into()),
            n => Err(format!(
                "Only {n} of {} entries in this list have named fields. One filter needs every entry to be a record.",
                items.len()
            )),
        },
        Node::Object(fields) if fields.is_empty() => Err("This object is empty.".into()),
        Node::Object(_) => {
            let whole = size(doc)?;
            let mut lists = Vec::new();
            for (path, items) in record_lists(doc) {
                let bytes = size(items)?;
                // Checking a path is slow, so check only lists that can win.
                if bytes * 2 >= whole
                    && objects(items) == items.len()
                    && !one_of_many(doc, &path)
                {
                    lists.push((bytes, path, items.len()));
                }
            }
            let largest = lists
                .into_iter()
                .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
            if let Some((_, path, records)) = largest {
                return Ok(list(path, records));
            }
            if let Some((path, entries)) = keyed(doc, whole)? {
                return Ok(Subject {
                    path,
                    records: entries.len(),
                    keyed: Some(spare_name(entries)),
                });
            }
            // Step through wrappers such as {"data": {...}}, also if they carry
            // a little more, such as {"status": 1, "product": {...}}.
            let (mut path, mut node) = (Vec::new(), doc);
            while let Node::Object(fields) = node {
                let mut next = None;
                // Measure this object once, not again for each of its fields.
                let mut whole = None;
                for (key, inner) in fields {
                    if let Node::Object(names) = inner
                        && !names.is_empty()
                        && printable(key)
                        && (fields.len() == 1
                            || !by_name(names) && size(inner)? * 10 >= once(&mut whole, node)? * 9)
                    {
                        next = Some((key, inner));
                    }
                }
                let Some((key, inner)) = next else { break };
                path.push(key.clone());
                node = inner;
            }
            Ok(list(path, 1))
        }
    }
}

/// Follow the largest value down to entries that share most of their fields.
fn keyed<'a>(
    doc: &'a Node<'a>,
    whole: usize,
) -> Result<Option<(Vec<String>, &'a Fields<'a>)>, String> {
    let (mut path, mut node) = (Vec::new(), doc);
    while let Node::Object(fields) = node {
        if alike(fields) {
            return Ok(Some((path, fields)));
        }
        let mut next = None;
        for (key, value) in fields {
            if matches!(value, Node::Object(_)) && printable(key) && size(value)? * 2 >= whole {
                next = Some((key, value));
            }
        }
        let Some((key, value)) = next else { break };
        path.push(key.clone());
        node = value;
    }
    Ok(None)
}

/// Whether the names inside look like data, such as versions or languages.
pub(super) fn by_name(entries: &Fields<'_>) -> bool {
    let lists = |n: &Node<'_>| matches!(n, Node::Array(_));
    alike(entries) || entries.len() >= 5 && entries.values().all(lists)
}

/// Fields of the records whose own names are data, so listing them says little.
fn data<'a>(doc: &'a Node<'a>, path: &[String]) -> HashSet<&'a str> {
    let records: Vec<_> = match doc.at(&pointer(path)) {
        Some(Node::Array(items)) => items.iter().collect(),
        // Entries keyed by name are records too, with the same fields.
        Some(node @ Node::Object(fields)) => std::iter::once(node).chain(fields.values()).collect(),
        _ => Vec::new(),
    };
    let mut out = HashSet::new();
    for record in records {
        let Node::Object(fields) = record else {
            continue;
        };
        for (name, value) in fields {
            if matches!(value, Node::Object(inner) if by_name(inner)) {
                out.insert(name.as_str());
            }
        }
    }
    out
}

/// Tell a map of records from an object with a few sections of its own.
pub(super) fn alike(entries: &Fields<'_>) -> bool {
    let mut uses: HashMap<&str, usize> = HashMap::new();
    let mut total = 0;
    for entry in entries.values() {
        let Node::Object(fields) = entry else {
            return false;
        };
        total += fields.len();
        for key in fields.keys() {
            *uses.entry(key).or_default() += 1;
        }
    }
    let count = entries.len();
    // A list, because the table stays as large as every name there is, and
    // reading it again for each entry took the square of the input.
    let shared = uses.into_iter().filter(|(_, n)| *n * 2 > count);
    let shared: Vec<&str> = shared.map(|(name, _)| name).collect();
    let common = shared.len();
    // One shared field could be chance, unless many entries have it.
    let enough = if count >= 5 { 1 } else { 2 };
    let fits = entries
        .values()
        .filter(|e| shared.iter().filter(|k| e.field(k).is_some()).count() * 2 >= common)
        .count();
    count >= 2 && common >= enough && common * count * 2 >= total && fits * 10 >= count * 9
}

/// "name" reads best. Avoid it where entries already use it for something else.
fn spare_name(entries: &Fields<'_>) -> String {
    let same = |key: &String, entry: &Node<'_>| match entry.field("name") {
        None => true,
        Some(Node::Text(name)) => name == key,
        Some(_) => false,
    };
    if entries.iter().all(|(key, entry)| same(key, entry)) {
        return "name".into();
    }
    let mut name = "key".to_owned();
    while entries.values().any(|e| e.field(&name).is_some()) {
        name = format!("entry_{name}");
    }
    name
}

/// The end of a pipeline: `your-command | ...`.
fn reshape(path: &[String], name: &str) -> Result<String, String> {
    let mut filter = String::from("[");
    for key in path {
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if key.chars().all(plain)
            && !key.starts_with(|c: char| c.is_ascii_digit())
            && !JQ.contains(&key.as_str())
        {
            filter.push('.');
            filter.push_str(key);
        } else {
            let text = serde_json::to_string(key).map_err(|_| "Unable to name this path.")?;
            // jq needs a leading dot before the first bracket only.
            if !filter.contains('.') {
                filter.push('.');
            }
            filter.push('[');
            filter.push_str(&text);
            filter.push(']');
        }
    }
    if !path.is_empty() {
        filter.push_str(" | ");
    }
    filter.push_str("to_entries[] | {");
    filter.push_str(name);
    filter.push_str(": .key} + .value]");
    Ok(format!("jq {} | lyot try", shell(&filter)))
}

/// Older jq versions cannot use these after a dot.
const JQ: [&str; 19] = [
    "and", "as", "catch", "def", "elif", "else", "end", "foreach", "if", "import", "include",
    "label", "module", "not", "or", "reduce", "then", "try", "__loc__",
];

/// Whether this path enters one entry of an object keyed by name, such as one
/// package in an audit. Filtering that entry would hide all the others.
fn one_of_many(doc: &Node<'_>, path: &[String]) -> bool {
    let mut node = doc;
    for key in path {
        let (Node::Object(fields), Some(inner)) = (node, node.field(key)) else {
            return false;
        };
        if alike(fields) {
            return true;
        }
        if let Node::Object(entry) = inner {
            let alike = |other: &Node<'_>| {
                let Node::Object(other) = other else {
                    return false;
                };
                let shared = entry.keys().filter(|k| other.contains_key(k)).count();
                shared >= 2 && shared * 2 >= entry.len().min(other.len())
            };
            if fields.iter().any(|(k, v)| k != key && alike(v)) {
                return true;
            }
        }
        node = inner;
    }
    false
}

fn size<T: Serialize + ?Sized>(value: &T) -> Result<usize, String> {
    serde_json::to_vec(value)
        .map(|v| v.len())
        .map_err(|_| "Unable to measure this input.".into())
}

fn once(known: &mut Option<usize>, node: &Node<'_>) -> Result<usize, String> {
    match *known {
        Some(bytes) => Ok(bytes),
        None => Ok(*known.insert(size(node)?)),
    }
}

fn empty_list(doc: &Node<'_>) -> Option<String> {
    let Node::Object(fields) = doc else {
        return None;
    };
    fields
        .iter()
        .find(|(k, v)| printable(k) && matches!(v, Node::Array(items) if items.is_empty()))
        .map(|(k, _)| pointer(std::slice::from_ref(k)))
}

/// One field of one record, and the same for any objects directly inside it.
struct Span {
    name: String,
    start: usize,
    end: usize,
    inside: Vec<Self>,
    /// Objects directly in this value, whose fields are inside.
    objects: usize,
    /// It also holds something that has no fields, other than null.
    plain: bool,
}

/// Byte ranges in the original text, for each record. Each starts where the
/// previous value ended, so a field also pays for its own name, comma and
/// indentation.
fn spans(input: &str, path: &[String], keyed: bool) -> Result<Vec<Vec<Span>>, JiterError> {
    let mut parser = Jiter::new(input.as_bytes());
    for step in path {
        if parser.peek()? == Peek::Array {
            let mut left = step.parse().unwrap_or(0_usize);
            let mut next = parser.known_array()?;
            while let Some(kind) = next.filter(|_| left > 0) {
                parser.known_skip(kind)?;
                next = parser.array_step()?;
                left -= 1;
            }
            continue;
        }
        let mut found = parser.next_object()?.map(str::to_owned);
        while found.as_ref().is_some_and(|key| key != step) {
            parser.next_skip()?;
            found = parser.next_key()?.map(str::to_owned);
        }
    }
    let mut out = Vec::new();
    let p = &mut parser;
    let mut record = |p: &mut Jiter<'_>| -> Result<(), JiterError> {
        let mut fields = Vec::new();
        p.peek()?;
        entries(p, 1, &mut fields)?;
        out.push(fields);
        Ok(())
    };
    if p.peek()? == Peek::Array {
        let mut next = p.known_array()?;
        while next.is_some() {
            record(p)?;
            next = p.array_step()?;
        }
    } else if keyed {
        let mut next = p.known_object()?.is_some();
        while next {
            record(p)?;
            next = p.next_key()?.is_some();
        }
    } else {
        record(p)?;
    }
    Ok(out)
}

/// The fields of the object that starts here, with this many levels inside.
fn entries(p: &mut Jiter<'_>, levels: usize, out: &mut Vec<Span>) -> Result<(), JiterError> {
    let mut start = p.current_index() + 1;
    let mut key = p.known_object()?.map(str::to_owned);
    while let Some(name) = key {
        let mut span = Span {
            name,
            start,
            end: 0,
            inside: Vec::new(),
            objects: 0,
            plain: false,
        };
        let kind = p.peek()?;
        if kind == Peek::Array && levels > 0 {
            let mut next = p.known_array()?;
            while let Some(kind) = next {
                value(p, kind, levels, &mut span)?;
                next = p.array_step()?;
            }
        } else {
            value(p, kind, levels, &mut span)?;
        }
        span.end = p.current_index();
        start = span.end;
        out.push(span);
        key = p.next_key()?.map(str::to_owned);
    }
    Ok(())
}

fn value(p: &mut Jiter<'_>, kind: Peek, levels: usize, span: &mut Span) -> Result<(), JiterError> {
    if kind == Peek::Object && levels > 0 {
        span.objects += 1;
        return entries(p, levels - 1, &mut span.inside);
    }
    span.plain |= kind != Peek::Null;
    p.known_skip(kind)
}

/// Give each token of the original text to the field where it starts. Fields
/// come back in the order they first appear.
fn measure<'a>(
    input: &'a str,
    records: &[Vec<Span>],
    starts: &[usize],
    data: &HashSet<&str>,
) -> Option<Vec<Seen<'a>>> {
    let before = |at: usize| starts.partition_point(|s| *s < at);
    let cost = |span: &Span| before(span.end) - before(span.start);
    let mut seen: Vec<Seen<'a>> = Vec::new();
    let mut index: HashMap<&str, usize> = HashMap::new();
    // Fields that hold an object, with every value of theirs.
    let mut holders: HashMap<&str, Vec<&Span>> = HashMap::new();
    for span in records.iter().flatten() {
        if span.objects > 0 && !holders.contains_key(span.name.as_str()) {
            holders.insert(&span.name, Vec::new());
        }
        let value = input
            .get(span.start..span.end)?
            .trim_start_matches(|c: char| c == ',' || c.is_ascii_whitespace());
        let slot = *index.entry(&span.name).or_insert_with(|| {
            seen.push(Seen {
                field: Field::new(&span.name),
                value,
                constant: true,
            });
            seen.len() - 1
        });
        let entry = &mut seen[slot];
        entry.field.tokens += cost(span);
        entry.field.records += 1;
        entry.constant &= entry.value == value;
    }
    // Sort the values once. Looking through all of them for each field took
    // the square of the input.
    for span in records.iter().flatten() {
        if let Some(values) = holders.get_mut(span.name.as_str()) {
            values.push(span);
        }
    }
    let total = starts.len();
    let mut largest: Vec<_> = holders.into_iter().map(|(n, v)| (index[n], v)).collect();
    largest.sort_unstable_by_key(|(slot, _)| (std::cmp::Reverse(seen[*slot].field.tokens), *slot));
    let mut beside = BESIDE;
    for (slot, values) in largest {
        let field = &mut seen[slot].field;
        let small = field.tokens * 10 < total;
        if small && beside == 0 {
            break;
        }
        let (mut found, count) = inside(&values, &field.name, &cost);
        let most = if data.contains(field.name.as_str()) {
            field.keyed = true;
            found.retain(|f| f.tokens * 20 >= total);
            3
        } else if field.tokens * 2 >= total {
            DEEP
        } else if small {
            INSIDE.min(beside)
        } else {
            INSIDE
        };
        found.truncate(most);
        if small {
            // Each one looked at costs something, also if no name is usable.
            beside -= found.len().max(1);
        }
        field.inside_unlisted = count - found.len();
        field.inside = found;
    }
    Some(seen)
}

/// The largest fields inside one field with these values, and how many names it has. Leave out
/// those that very few records share, because they are more like data.
fn inside(values: &[&Span], parent: &str, cost: &impl Fn(&Span) -> usize) -> (Vec<Field>, usize) {
    #[derive(Default)]
    struct Uses {
        tokens: usize,
        some: usize,
        all: usize,
    }
    // Null and empty lists have nothing inside, but a path still reads them.
    let (mut empty, mut full) = (0, 0);
    let mut names: BTreeMap<&str, Uses> = BTreeMap::new();
    for span in values {
        if span.objects == 0 {
            empty += usize::from(!span.plain);
            continue;
        }
        full += 1;
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for child in &span.inside {
            names.entry(&child.name).or_default().tokens += cost(child);
            *counts.entry(&child.name).or_default() += 1;
        }
        for (name, count) in counts {
            let uses = names.entry(name).or_default();
            uses.some += 1;
            uses.all += usize::from(count == span.objects && !span.plain);
        }
    }
    let count = names.len();
    let mut out: Vec<_> = names
        .into_iter()
        .filter(|(name, u)| u.some * 20 > full && printable(name))
        .map(|(name, u)| Field {
            tokens: u.tokens,
            records: u.all + empty,
            ..Field::new(&format!("{parent}.{name}"))
        })
        .collect();
    out.sort_by_key(|f| std::cmp::Reverse(f.tokens));
    (out, count)
}

impl Field {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            shortened: false,
            tokens: 0,
            records: 0,
            inside: Vec::new(),
            inside_unlisted: 0,
            keyed: false,
        }
    }
}

/// Pick by size and common names. This cannot know which fields matter, so
/// callers must say that the choice belongs to the reader.
fn pick(
    seen: &[Seen<'_>],
    records: usize,
    input_tokens: usize,
    withheld: &HashSet<&str>,
) -> Vec<String> {
    let rank = |s: &Seen<'_>| {
        let name = s
            .field
            .name
            .strip_prefix('@')
            .unwrap_or(&s.field.name)
            .to_lowercase();
        COMMON.iter().position(|c| *c == name)
    };
    // A field that some records lack is written with a mark, as in note?.
    let written = |s: &Seen<'_>| match &s.field {
        f if f.records == records => f.name.clone(),
        f => format!("{}?", f.name),
    };
    let names: HashSet<_> = seen.iter().map(|s| s.field.name.as_str()).collect();
    let mut usable: Vec<_> = seen
        .iter()
        .enumerate()
        // --keep splits on commas. An unusual field that some records lack
        // says little about the others.
        .filter(|(_, s)| {
            (s.field.records == records || rank(s).is_some())
                && printable(&s.field.name)
                && !s.field.name.contains(',')
                && !withheld.contains(s.field.name.as_str())
                // With the mark it would name another field, and that one wins.
                && (s.field.records == records || !names.contains(written(s).as_str()))
        })
        .collect();
    usable.sort_by_key(|(i, s)| {
        let common = rank(s);
        (
            common.is_none(),
            // What differs tells records apart, so it goes first.
            records > 1 && s.constant,
            common,
            // One record has no rows to tell apart, and its smallest fields
            // are often a count or an empty list.
            if records > 1 {
                s.field.tokens
            } else {
                usize::MAX - s.field.tokens
            },
            *i,
        )
    });
    let most = if records > 1 { usize::MAX } else { 5000 };
    let mut room = (input_tokens / 4).clamp(SMALL, most);
    let mut chosen = Vec::new();
    let mut taken = HashSet::new();
    for (i, s) in &usable {
        // A value every record repeats, under an unusual name, says little.
        let dull = records > 1 && s.constant && !chosen.is_empty();
        let wanted = match rank(s) {
            Some(_) => 5,
            None if dull => 0,
            None => 3,
        };
        // One list cannot hold both id and id?: they are one name to --keep.
        if chosen.len() < wanted
            && s.field.tokens <= room
            && taken.insert(bare(&written(s)).to_owned())
        {
            room -= s.field.tokens;
            chosen.push(*i);
        }
    }
    if chosen.is_empty() {
        chosen.extend(
            usable
                .iter()
                .min_by_key(|(_, s)| s.field.tokens)
                .map(|u| u.0),
        );
    }
    chosen.sort_unstable();
    chosen.into_iter().map(|i| written(&seen[i])).collect()
}

const WITHHELD: &str = "Lyot will not pick a field whose name, or a name inside it, looks secret. No other choice saves enough here, so there is no filter to suggest. This checks names only. It cannot tell what a value holds.";

fn suggest(
    request: &Request<'_>,
    rows: &str,
    records: usize,
    seen: &[Seen<'_>],
    hint: InputFormat,
) -> Result<(Option<Suggestion>, Option<String>), String> {
    let target = match request.doc.at(rows) {
        Some(Node::Array(items)) => items.as_slice(),
        Some(node) => std::slice::from_ref(node),
        None => &[],
    };
    let mut withheld = HashSet::new();
    for record in target {
        let Node::Object(fields) = record else {
            continue;
        };
        for (name, value) in fields {
            if !withheld.contains(name.as_str()) && (looks_secret(name) || holds_secret(value)) {
                withheld.insert(name.as_str());
            }
        }
    }
    let input_tokens = request.input_tokens.unwrap_or(0);
    let keep = pick(seen, records, input_tokens, &withheld);
    // A tenth is the least worth changing a command for.
    let worthwhile = |n: usize| n * 10 <= input_tokens * 9;
    if !keep.is_empty() && keep.len() < seen.len() {
        let profile = Profile {
            rows: rows.into(),
            keep: keep.clone(),
            ..Profile::default()
        };
        validate(&profile)?;
        // A view that is too large to print is not worth suggesting.
        if let Ok(view) = request.render_for(&profile, false)
            && worthwhile(view.output_tokens)
        {
            let output_tokens = view.output_tokens;
            let mut argv = vec!["lyot".to_owned(), "--stats".into()];
            if hint != InputFormat::Auto {
                argv.extend(["--input".into(), hint.cli_name().into()]);
            }
            if !rows.is_empty() {
                argv.extend(["--rows".into(), rows.into()]);
            }
            let names = keep.join(",");
            if names.starts_with('-') {
                argv.push(format!("--keep={names}"));
            } else {
                argv.extend(["--keep".into(), names]);
            }
            return Ok((Some(Suggestion::new(argv, keep, output_tokens)), None));
        }
    }
    if !withheld.is_empty() {
        return Ok((None, Some(WITHHELD.into())));
    }
    let reason = if keep.is_empty() {
        "No field is in every record, so one list of fields cannot cover them."
    } else if seen.len() == 1 {
        "There is only one field, so there is nothing to leave out."
    } else {
        "Choosing fields would save very little here."
    };
    // Layout alone can still help, and it drops nothing.
    let compact = Profile {
        format: "compact".into(),
        ..Profile::default()
    };
    let view = request.render_for(&compact, false).ok();
    let mut argv = vec!["lyot".to_owned(), "--stats".into()];
    if hint != InputFormat::Auto {
        argv.extend(["--input".into(), hint.cli_name().into()]);
    }
    argv.extend(["--format".into(), "compact".into()]);
    Ok((
        view.filter(|v| worthwhile(v.output_tokens))
            .map(|v| Suggestion::new(argv, Vec::new(), v.output_tokens)),
        Some(reason.into()),
    ))
}

impl Suggestion {
    /// Run it without saved data, which would change what it prints or stop it.
    pub fn without_state(&mut self) {
        self.argv.insert(1, "--stateless".into());
        let argv = std::mem::take(&mut self.argv);
        *self = Self::new(argv, std::mem::take(&mut self.keep), self.output_tokens);
    }

    fn new(argv: Vec<String>, keep: Vec<String>, output_tokens: usize) -> Self {
        let command = argv.iter().map(|a| shell(a)).collect::<Vec<_>>().join(" ");
        Self {
            argv,
            command,
            keep,
            output_tokens,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = include_str!("../../examples/build-report.json");

    fn total(c: &Costs) -> usize {
        c.fields.iter().map(|f| f.tokens).sum::<usize>() + c.unlisted_tokens + c.outside_tokens
    }

    #[test]
    fn costs_add_up_and_the_promise_is_measured() {
        let c = costs(REPORT).unwrap();
        assert_eq!((c.input_tokens, c.records), (8826, 3));
        assert_eq!((total(&c), c.rows.as_str()), (8826, "/failures"));
        assert_eq!(c.fields[0].name, "steps");
        assert!(c.fields.is_sorted_by(|a, b| a.tokens >= b.tokens));
        let s = c.suggestion.unwrap();
        let profile = Profile {
            rows: c.rows,
            keep: s.keep,
            ..Profile::default()
        };
        let view = crate::engine::render(REPORT, &profile).unwrap();
        assert_eq!(view.output_tokens, s.output_tokens);
    }

    #[test]
    fn a_large_object_shows_the_names_inside_it() {
        let names = |n: usize| {
            let field = |i| format!(r#""f{i}":"some words {i}""#);
            (0..n).map(field).collect::<Vec<_>>().join(",")
        };
        // GeoJSON keeps what matters one level down.
        let row = |i| {
            format!(
                r#"{{"id":{i},"properties":{{{},"tsunami":{i}}}}}"#,
                names(9)
            )
        };
        let c = costs(&format!("[{},{}]", row(1), row(2))).unwrap();
        let inside = &c.fields[0].inside;
        assert_eq!((inside.len(), c.fields[0].inside_unlisted), (10, 0));
        assert!(inside.iter().any(|f| f.name == "properties.tsunami"));
        // One record in a wrapper that also carries a status.
        let c = costs(&format!(r#"{{"status":1,"product":{{{}}}}}"#, names(80))).unwrap();
        assert_eq!((c.rows.as_str(), c.field_count), ("/product", 80));
        assert_eq!(total(&c), c.input_tokens);
        // Versions and languages are data, not field names.
        let list = |i| format!(r#""1.{i}":[{{"file":"some words {i}"}}]"#);
        let lists: Vec<_> = (0..90).map(list).collect();
        let c = costs(&format!(
            r#"{{"info":1,"releases":{{{}}}}}"#,
            lists.join(",")
        ))
        .unwrap();
        assert_eq!((c.rows.as_str(), c.field_count), ("", 2));
        assert_eq!(
            (c.fields[0].inside.len(), c.fields[0].inside_unlisted),
            (0, 90)
        );
    }

    #[test]
    fn a_large_log_does_not_hide_the_names_in_a_small_object() {
        let words = "some words here ".repeat(90);
        let row = |i| {
            format!(
                r#"{{"id":{i},"log":"{words}","customer":{{"name":"n{i}","tier":"gold"}},"at":{{"x":{i}}}}}"#
            )
        };
        let c = costs(&format!("[{},{},{}]", row(1), row(2), row(3))).unwrap();
        assert!(c.fields[1].tokens * 10 < c.input_tokens);
        let inside = |name: &str| {
            let field = c.fields.iter().find(|f| f.name == name).unwrap();
            let names = field.inside.iter().map(|f| f.name.as_str());
            names.collect::<Vec<_>>()
        };
        assert_eq!(inside("customer"), ["customer.name", "customer.tier"]);
        assert_eq!(inside("at"), ["at.x"]);
        assert!(inside("log").is_empty());

        // Many small objects list a bounded number of names between them.
        let object = |i| {
            let names = (0..40).map(|j| format!(r#""n{j}":{i}"#));
            format!(r#""o{i}":[{{{}}}]"#, names.collect::<Vec<_>>().join(","))
        };
        let objects = (0..50).map(object).collect::<Vec<_>>().join(",");
        let c = costs(&format!(r#"[{{{objects}}},{{{objects}}}]"#)).unwrap();
        assert!(c.fields.iter().all(|f| f.tokens * 10 < c.input_tokens));
        let listed: Vec<_> = c.fields.iter().map(|f| f.inside.len()).collect();
        assert_eq!(listed.iter().sum::<usize>(), BESIDE);
        assert_eq!((listed[0], c.fields[0].inside_unlisted), (INSIDE, 10));
    }

    #[test]
    fn whitespace_unicode_and_escapes_still_add_up() {
        let text = "\n [ { \"id\" : 1 , \"\\u00e9té\" : \"😀 \\\"x\\\" ,}\" }\t,{\"id\":2,\"\\u00e9té\":[1,{\"id\":[]}]} ]\n\n";
        let c = costs(text).unwrap();
        assert_eq!(total(&c), c.input_tokens);
        assert_eq!((c.records, c.field_count), (2, 2));
    }

    #[test]
    fn one_named_entry_never_stands_in_for_the_others() {
        let entry = |n: &str, words: usize| {
            let title = "long words ".repeat(words);
            format!(
                r#""{n}":{{"name":"{n}","severity":"high","via":[{{"title":"{title}","id":1}}]}}"#
            )
        };
        let audit = format!(
            r#"{{"vulnerabilities":{{{},{}}},"metadata":{{"high":2}}}}"#,
            entry("a", 90),
            entry("b", 2)
        );
        let c = costs(&audit).unwrap();
        assert_eq!((c.rows.as_str(), c.records), ("/vulnerabilities", 2));
        assert!(c.suggestion.is_none());
        // A GraphQL wrapper has one way in.
        let row = r#"{"number":1,"title":"some words here","body":"many more words than that"}"#;
        let graph = format!(r#"{{"data":{{"repo":{{"issues":{{"nodes":[{row},{row}]}}}}}}}}"#);
        assert_eq!(costs(&graph).unwrap().rows, "/data/repo/issues/nodes");
    }

    #[test]
    fn unusable_names_are_never_suggested() {
        let row = |id: u8, extra: &str| {
            let words = "word ".repeat(60);
            format!(
                r#"{{"-x":{id},"a,b":{id},"\u001b[31m":{id},"$(id) 'q'":{id}{extra},"text":"{words}"}}"#
            )
        };
        let c = costs(&format!("[{},{}]", row(1, r#","id":5"#), row(2, ""))).unwrap();
        assert!(c.fields.iter().all(|f| f.name != "\u{1b}[31m"));
        assert!(c.unlisted_tokens > 0);
        let s = c.suggestion.unwrap();
        assert_eq!(s.keep, ["-x", "$(id) 'q'", "id?"]);
        assert!(
            s.command.ends_with(r"'--keep=-x,$(id) '\''q'\'',id?'"),
            "{}",
            s.command
        );
    }

    #[test]
    fn secret_names_are_priced_but_never_picked() {
        let rows = |fields: &str| {
            let row = |i| format!(r#"{{"id":{i},{fields}}}"#);
            costs(&format!("[{},{},{}]", row(1), row(2), row(3))).unwrap()
        };
        let note = format!(r#""note":"{}""#, "plain words ".repeat(20));
        let c = rows(&format!(r#""password":"x",{note}"#));
        assert_eq!(c.suggestion.unwrap().keep, ["id"]);
        assert!(c.fields.iter().any(|f| f.name == "password"));
        // With room for one, take the name that tells the records apart.
        let row = |i| {
            format!(
                r#"{{"name":"{}","key":"{}{i}"}}"#,
                "same ".repeat(9),
                "some ".repeat(9)
            )
        };
        let c = costs(&format!("[{},{},{}]", row(1), row(2), row(3))).unwrap();
        assert_eq!(c.suggestion.unwrap().keep, ["key"]);
        // Keeping a parent would keep the secret inside it.
        let c = rows(&format!(r#""name":"n","login":[{{"apiKey":"x"}}],{note}"#));
        assert_eq!(c.suggestion.unwrap().keep, ["id", "name"]);
        let c = costs(&format!(
            r#"[{{"token":"x",{note}}},{{"token":"y",{note}}}]"#
        ))
        .unwrap();
        assert!(c.suggestion.is_none(), "{:?}", c.suggestion);
        assert!(c.note.unwrap().contains("looks secret"));
        let c = costs(&format!(r#"[{{"secret":"{}"}}]"#, "x ".repeat(90))).unwrap();
        assert!(c.suggestion.is_none() && c.note.unwrap().contains("looks secret"));
    }

    #[test]
    fn entries_keyed_by_name_become_a_list_first() {
        let map = |n: usize, extra: &str| {
            let entry = |i| format!(r#""pkg-{i}":{{"a":{i},"b":"text {i}"{extra}}}"#);
            format!("{{{}}}", (0..n).map(entry).collect::<Vec<_>>().join(","))
        };
        for n in [2, 300] {
            let c = costs(&map(n, "")).unwrap();
            assert!(c.suggestion.is_none());
            assert_eq!(
                (c.records, c.field_count, total(&c)),
                (n, 2, c.input_tokens)
            );
            assert_eq!(
                c.reshape.unwrap(),
                "jq '[to_entries[] | {name: .key} + .value]' | lyot try"
            );
        }
        let nested = |key: &str, extra: &str| {
            let text = format!(r#"{{"ok":true,"{key}":{}}}"#, map(9, extra));
            costs(&text).unwrap().reshape.unwrap()
        };
        assert!(nested("deps", "").contains("'[.deps | to_entries[]"));
        assert!(nested("my deps", "").contains(r#"'[.["my deps"] | to_entries[]"#));
        assert!(nested("end", "").contains(r#"[.["end"] | "#));
        assert!(nested("it's", "").contains(r#".["it'\''s"]"#));
        // Never replace a name or key that the entries already have.
        assert!(nested("deps", r#","name":"x""#).contains("{key: .key}"));
        assert!(nested("deps", r#","name":"x","key":1"#).contains("{entry_key: .key}"));
        // A few sections of one record are still fields.
        let c = costs(&format!(
            r#"{{"meta":{{"id":1,"name":"x"}},"spec":{{"size":2,"text":"{}"}},"status":{{"id":3,"phase":"up","ready":true}}}}"#,
            "long words ".repeat(20)
        ))
        .unwrap();
        assert!(c.reshape.is_none() && c.suggestion.is_some());
    }

    #[test]
    fn no_saving_means_no_filter() {
        for (input, note) in [
            ("[]", "empty"),
            ("{}", "empty"),
            ("7", "single value"),
            ("[1,2]", "no records"),
            (r#"[{"a":1},2]"#, "Only 1 of 2"),
            (r#"{"total":0,"items":[]}"#, "/items is empty"),
            (r#"[{"id":1}]"#, "already short"),
        ] {
            let c = costs(input).unwrap();
            assert!(c.suggestion.is_none(), "{input}");
            assert!(c.note.unwrap().contains(note), "{input}");
        }
        let rows = |f: &dyn Fn(usize) -> String| {
            format!("[{}]", (0..40).map(f).collect::<Vec<_>>().join(","))
        };
        let c = costs(&rows(&|i| format!(r#"{{"name":"v{i}"}}"#))).unwrap();
        assert!(c.suggestion.is_none() && c.note.unwrap().contains("only one field"));
        let c = costs(&rows(&|i| format!(r#"{{"{}":"v{i}"}}"#, ["a", "b"][i % 2]))).unwrap();
        assert!(c.suggestion.is_none() && c.note.unwrap().contains("every record"));
        let lines = costs("{\"a\":1}\n{\"a\":2}\n").unwrap();
        assert_eq!(lines.records, 2);
        assert!(costs("{\"a\":").unwrap_err().starts_with("Invalid JSON"));
    }
}
