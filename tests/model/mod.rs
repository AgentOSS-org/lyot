//! A second, deliberately plain reading of JSON and of the selection rules in
//! docs/commands.md. The property tests and the fuzz targets compare Lyot with
//! it. It shares no code with the engine and prefers being obviously right to
//! being fast. Each user takes the parts it needs.
#![allow(dead_code)]

/// A JSON value that remembers how it was written.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Json {
    Null,
    Bool(bool),
    /// The number as written, so 1 and 1.0 differ and a long id keeps every digit.
    Number(String),
    Text(String),
    List(Vec<Json>),
    /// In input order, with any repeated name still there.
    Object(Vec<(String, Json)>),
}

/// Why this reader gives no value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flaw {
    /// Not one complete JSON value, by RFC 8259.
    Syntax,
    /// Nested further than this reader follows. It says nothing about validity.
    Deep,
}

/// This reader stops here. Lyot stops at 64, so the difference never matters.
const DEEPEST: usize = 256;

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

pub fn parse(text: &str) -> Result<Json, Flaw> {
    let mut reader = Reader { text, at: 0 };
    reader.space();
    let value = reader.value(0)?;
    reader.space();
    if reader.at == text.len() {
        Ok(value)
    } else {
        Err(Flaw::Syntax)
    }
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn word(&mut self, word: &str, value: Json) -> Result<Json, Flaw> {
        if self.text[self.at..].starts_with(word) {
            self.at += word.len();
            Ok(value)
        } else {
            Err(Flaw::Syntax)
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, Flaw> {
        match self.peek().ok_or(Flaw::Syntax)? {
            b'n' => self.word("null", Json::Null),
            b't' => self.word("true", Json::Bool(true)),
            b'f' => self.word("false", Json::Bool(false)),
            b'"' => self.string().map(Json::Text),
            b'-' | b'0'..=b'9' => self.number().map(Json::Number),
            b'[' | b'{' if depth >= DEEPEST => Err(Flaw::Deep),
            b'[' => self.list(depth),
            b'{' => self.object(depth),
            _ => Err(Flaw::Syntax),
        }
    }

    fn list(&mut self, depth: usize) -> Result<Json, Flaw> {
        self.at += 1;
        let mut items = Vec::new();
        self.space();
        if self.peek() == Some(b']') {
            self.at += 1;
            return Ok(Json::List(items));
        }
        loop {
            self.space();
            items.push(self.value(depth + 1)?);
            self.space();
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b']') => {
                    self.at += 1;
                    return Ok(Json::List(items));
                }
                _ => return Err(Flaw::Syntax),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, Flaw> {
        self.at += 1;
        let mut fields = Vec::new();
        self.space();
        if self.peek() == Some(b'}') {
            self.at += 1;
            return Ok(Json::Object(fields));
        }
        loop {
            self.space();
            if self.peek() != Some(b'"') {
                return Err(Flaw::Syntax);
            }
            let name = self.string()?;
            self.space();
            if self.peek() != Some(b':') {
                return Err(Flaw::Syntax);
            }
            self.at += 1;
            self.space();
            fields.push((name, self.value(depth + 1)?));
            self.space();
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b'}') => {
                    self.at += 1;
                    return Ok(Json::Object(fields));
                }
                _ => return Err(Flaw::Syntax),
            }
        }
    }

    fn digits(&mut self) -> Result<(), Flaw> {
        let start = self.at;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.at += 1;
        }
        if self.at == start {
            Err(Flaw::Syntax)
        } else {
            Ok(())
        }
    }

    fn number(&mut self) -> Result<String, Flaw> {
        let start = self.at;
        if self.peek() == Some(b'-') {
            self.at += 1;
        }
        // A leading zero stands alone.
        if self.peek() == Some(b'0') {
            self.at += 1;
        } else {
            self.digits()?;
        }
        if self.peek() == Some(b'.') {
            self.at += 1;
            self.digits()?;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            self.digits()?;
        }
        Ok(self.text[start..self.at].to_owned())
    }

    fn hex4(&mut self) -> Result<u32, Flaw> {
        let digits = self.text.get(self.at..self.at + 4).ok_or(Flaw::Syntax)?;
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Flaw::Syntax);
        }
        self.at += 4;
        u32::from_str_radix(digits, 16).map_err(|_| Flaw::Syntax)
    }

    fn string(&mut self) -> Result<String, Flaw> {
        self.at += 1;
        let mut out = String::new();
        loop {
            let c = self.text[self.at..].chars().next().ok_or(Flaw::Syntax)?;
            self.at += c.len_utf8();
            match c {
                '"' => return Ok(out),
                '\\' => {
                    let escape = self.peek().ok_or(Flaw::Syntax)?;
                    self.at += 1;
                    out.push(match escape {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => self.escaped()?,
                        _ => return Err(Flaw::Syntax),
                    });
                }
                c if u32::from(c) < 0x20 => return Err(Flaw::Syntax),
                c => out.push(c),
            }
        }
    }

    /// One character from \uXXXX, or from the pair that spells one above U+FFFF.
    /// Half a pair is not text, so it is refused.
    fn escaped(&mut self) -> Result<char, Flaw> {
        let first = self.hex4()?;
        let code = if (0xD800..0xDC00).contains(&first) {
            if !self.text[self.at..].starts_with("\\u") {
                return Err(Flaw::Syntax);
            }
            self.at += 2;
            let second = self.hex4()?;
            if !(0xDC00..0xE000).contains(&second) {
                return Err(Flaw::Syntax);
            }
            0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)
        } else {
            first
        };
        char::from_u32(code).ok_or(Flaw::Syntax)
    }
}

impl Json {
    /// Compact text. Names keep their order.
    pub fn write(&self) -> String {
        let mut out = String::new();
        self.write_to(&mut out);
        out
    }

    fn write_to(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(true) => out.push_str("true"),
            Self::Bool(false) => out.push_str("false"),
            Self::Number(written) => out.push_str(written),
            Self::Text(text) => quote(text, out),
            Self::List(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write_to(out);
                }
                out.push(']');
            }
            Self::Object(fields) => {
                out.push('{');
                for (i, (name, value)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    quote(name, out);
                    out.push(':');
                    value.write_to(out);
                }
                out.push('}');
            }
        }
    }

    /// The same data with every object's names in one fixed order, so two
    /// values can be compared whatever order their names came in.
    pub fn sorted(&self) -> Self {
        match self {
            Self::List(items) => Self::List(items.iter().map(Self::sorted).collect()),
            Self::Object(fields) => {
                let mut fields: Vec<_> = fields
                    .iter()
                    .map(|(name, value)| (name.clone(), value.sorted()))
                    .collect();
                fields.sort();
                Self::Object(fields)
            }
            other => other.clone(),
        }
    }

    /// Lists and objects inside each other, counting this one.
    pub fn levels(&self) -> usize {
        match self {
            Self::List(items) => 1 + items.iter().map(Self::levels).max().unwrap_or(0),
            Self::Object(fields) => 1 + fields.iter().map(|f| f.1.levels()).max().unwrap_or(0),
            _ => 0,
        }
    }

    /// Whether any object repeats a name.
    pub fn repeats(&self) -> bool {
        match self {
            Self::List(items) => items.iter().any(Self::repeats),
            Self::Object(fields) => {
                let mut names: Vec<_> = fields.iter().map(|f| &f.0).collect();
                names.sort();
                names.windows(2).any(|pair| pair[0] == pair[1])
                    || fields.iter().any(|f| f.1.repeats())
            }
            _ => false,
        }
    }

    /// Every name of every object, however deep.
    pub fn names(&self) -> Vec<&str> {
        let mut out = Vec::new();
        self.names_to(&mut out);
        out
    }

    fn names_to<'a>(&'a self, out: &mut Vec<&'a str>) {
        match self {
            Self::List(items) => items.iter().for_each(|item| item.names_to(out)),
            Self::Object(fields) => {
                for (name, value) in fields {
                    out.push(name);
                    value.names_to(out);
                }
            }
            _ => (),
        }
    }

    /// Every text value, however deep. Names are not values.
    pub fn texts(&self) -> Vec<&str> {
        let mut out = Vec::new();
        self.texts_to(&mut out);
        out
    }

    fn texts_to<'a>(&'a self, out: &mut Vec<&'a str>) {
        match self {
            Self::Text(text) => out.push(text),
            Self::List(items) => items.iter().for_each(|item| item.texts_to(out)),
            Self::Object(fields) => fields.iter().for_each(|f| f.1.texts_to(out)),
            _ => (),
        }
    }

    fn field(&self, name: &str) -> Option<&Self> {
        match self {
            Self::Object(fields) => fields.iter().find(|f| f.0 == name).map(|f| &f.1),
            _ => None,
        }
    }
}

fn quote(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// RFC 6901. An index is digits with no leading zero.
pub fn pointer<'a>(doc: &'a Json, pointer: &str) -> Option<&'a Json> {
    if pointer.is_empty() {
        return Some(doc);
    }
    let mut here = doc;
    for step in pointer.strip_prefix('/')?.split('/') {
        let name = step.replace("~1", "/").replace("~0", "~");
        here = match here {
            Json::Object(_) => here.field(&name)?,
            Json::List(items) => {
                let digits = !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit());
                if !digits || (name.len() > 1 && name.starts_with('0')) {
                    return None;
                }
                items.get(name.parse::<usize>().ok()?)?
            }
            _ => return None,
        };
    }
    Some(here)
}

/// What a path finds in one record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// The field itself, whatever it holds.
    Value(Json),
    /// One per entry of a list that the path went through.
    Each(Vec<Found>),
    /// A parent is null, or an optional field is not there.
    Nothing,
}

impl Found {
    /// What `--keep` shows for it.
    pub fn shown(&self) -> Json {
        match self {
            Self::Value(value) => value.clone(),
            Self::Each(items) => Json::List(items.iter().map(Self::shown).collect()),
            Self::Nothing => Json::Null,
        }
    }

    /// Whether there is a value. An empty list of its own counts as one.
    fn present(&self) -> bool {
        match self {
            Self::Value(value) => *value != Json::Null,
            Self::Each(items) => items.iter().any(Self::present),
            Self::Nothing => false,
        }
    }
}

/// Follow a dotted path from a record, taking every dot as a step. Nothing at
/// all means that the record lacks a field it needs.
fn reach(record: &Json, path: &str, optional: bool) -> Option<Found> {
    let lacking = optional.then_some(Found::Nothing);
    let (name, rest) = match path.split_once('.') {
        Some((name, rest)) => (name, Some(rest)),
        None => (path, None),
    };
    let Json::Object(_) = record else {
        return lacking;
    };
    let Some(inner) = record.field(name) else {
        return lacking;
    };
    match rest {
        None => Some(Found::Value(inner.clone())),
        Some(rest) => below(inner, rest, optional),
    }
}

fn below(value: &Json, rest: &str, optional: bool) -> Option<Found> {
    match value {
        Json::List(items) => items
            .iter()
            .map(|item| below(item, rest, optional))
            .collect::<Option<Vec<_>>>()
            .map(Found::Each),
        Json::Null => Some(Found::Nothing),
        other => reach(other, rest, optional),
    }
}

/// Whether the field is really there, in any entry of a list on the way.
fn exists(value: &Json, path: &str) -> bool {
    match value {
        Json::List(items) => items.iter().any(|item| exists(item, path)),
        Json::Object(_) => match path.split_once('.') {
            Some((name, rest)) => value.field(name).is_some_and(|inner| exists(inner, rest)),
            None => value.field(path).is_some(),
        },
        _ => false,
    }
}

/// The name without the mark for a field that some records lack.
pub fn unmarked(name: &str) -> (&str, bool) {
    match name.strip_suffix('?') {
        Some(bare) if !bare.is_empty() => (bare, true),
        _ => (name, false),
    }
}

/// A name as typed, read for one list of records. An exact field name always
/// wins over a path or a mark, and one record that has it decides for all.
struct Named {
    path: String,
    optional: bool,
    exact: bool,
}

impl Named {
    fn read(typed: &str, records: &[Json]) -> Self {
        let known = |name: &str| records.iter().any(|r| r.field(name).is_some());
        if known(typed) {
            return Self {
                path: typed.to_owned(),
                optional: false,
                exact: true,
            };
        }
        let (path, optional) = unmarked(typed);
        Self {
            path: path.to_owned(),
            optional,
            exact: optional && known(path),
        }
    }

    /// The value in one record. Nothing at all means that the record lacks a
    /// field it needs.
    fn reach(&self, record: &Json, optional: bool) -> Option<Found> {
        if !self.exact {
            return reach(record, &self.path, optional);
        }
        match record.field(&self.path) {
            Some(value) => Some(Found::Value(value.clone())),
            None => optional.then_some(Found::Nothing),
        }
    }

    /// Whether no record has the field while some record plainly lacks it.
    fn unseen(&self, records: &[Json]) -> bool {
        !self.exact && nobody_has(records, &self.path)
    }
}

/// The value of a number as plain decimal digits: its sign, the digits before
/// the point and those after it, with no zeros on the outside.
fn decimal(written: &str) -> Option<(bool, String, String)> {
    Reader::whole_number(written)?;
    let (negative, rest) = match written.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, written),
    };
    let (mantissa, power) = match rest.split_once(['e', 'E']) {
        Some((mantissa, power)) => (mantissa, power.parse::<i64>().ok()?),
        None => (rest, 0),
    };
    // Writing the digits out is only sensible for a small power of ten.
    if power.abs() > 5000 {
        return None;
    }
    let (before, after) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let mut digits = format!("{before}{after}");
    let mut point = i64::try_from(before.len()).ok()? + power;
    // Zeros in front when the point moves left past the first digit.
    while point < 0 {
        digits.insert(0, '0');
        point += 1;
    }
    let point = usize::try_from(point).ok()?;
    // Zeros behind when it moves right past the last.
    while digits.len() < point {
        digits.push('0');
    }
    let (before, after) = digits.split_at(point);
    let before = before.trim_start_matches('0');
    let after = after.trim_end_matches('0');
    let zero = before.is_empty() && after.is_empty();
    Some((negative && !zero, before.to_owned(), after.to_owned()))
}

impl Reader<'_> {
    /// The text if all of it is one JSON number.
    fn whole_number(text: &str) -> Option<&str> {
        let mut reader = Reader { text, at: 0 };
        let done = reader.number().is_ok() && reader.at == text.len();
        (done && !text.is_empty()).then_some(text)
    }
}

/// Whether this reader can weigh the number. It writes the digits out, so it
/// leaves a huge power of ten alone.
pub fn weighable(written: &str) -> bool {
    decimal(written).is_some()
}

/// Whether two numbers have the same value, as in 23, 23.0 and 2.3e1. Nothing
/// is ever rounded.
pub fn same_number(a: &str, b: &str) -> bool {
    match (decimal(a), decimal(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// Whether this reader can say what a bare `--where` value means. The
/// documentation covers JSON numbers, which compare by value, and text. Lyot
/// also reads `.5` as a number, so that spelling is left to the engine.
pub fn plain_value(value: &str) -> bool {
    if Reader::whole_number(value).is_some() {
        return weighable(value);
    }
    let unsigned = value.strip_prefix('-').unwrap_or(value);
    !(unsigned.starts_with('.') && Reader::whole_number(&format!("0{unsigned}")).is_some())
}

enum Wanted {
    /// The bare word null: is there a value at all?
    Null,
    /// In double quotes, so text only.
    Quoted(String),
    /// Text with exactly this content, a number of this value, or true or false.
    Bare(String),
}

struct Condition {
    field: Named,
    equal: bool,
    wanted: Wanted,
}

impl Condition {
    fn read(text: &str, records: &[Json]) -> Option<Self> {
        let (field, value) = text.split_once('=')?;
        // Lyot also takes == for =, a habit from other tools.
        let value = value.strip_prefix('=').unwrap_or(value);
        let (field, equal) = match field.strip_suffix('!') {
            Some(field) => (field, false),
            None => (field, true),
        };
        if field.is_empty() {
            return None;
        }
        let wanted = if value.starts_with('"') {
            match parse(value) {
                Ok(Json::Text(text)) => Wanted::Quoted(text),
                _ => return None,
            }
        } else if value == "null" {
            Wanted::Null
        } else {
            Wanted::Bare(value.to_owned())
        };
        Some(Self {
            field: Named::read(field, records),
            equal,
            wanted,
        })
    }

    /// A question about null asks which records have the field, so it allows
    /// records without it.
    fn lenient(&self) -> bool {
        self.field.optional || matches!(self.wanted, Wanted::Null)
    }

    /// Whether the record passes. Nothing means that Lyot must stop.
    fn passes(&self, record: &Json) -> Option<bool> {
        let found = self.field.reach(record, self.lenient())?;
        if matches!(self.wanted, Wanted::Null) {
            return Some(found.present() != self.equal);
        }
        self.matches(&found).map(|hit| hit == self.equal)
    }

    /// A list matches if any of its entries does. An object cannot be compared.
    fn matches(&self, found: &Found) -> Option<bool> {
        match found {
            Found::Nothing => Some(false),
            Found::Each(items) => {
                let hits: Option<Vec<bool>> = items.iter().map(|item| self.matches(item)).collect();
                hits.map(|hits| hits.contains(&true))
            }
            Found::Value(value) => self.value_matches(value),
        }
    }

    fn value_matches(&self, value: &Json) -> Option<bool> {
        Some(match (value, &self.wanted) {
            (Json::Object(_), _) => return None,
            (Json::List(items), _) => {
                let hits: Option<Vec<bool>> =
                    items.iter().map(|item| self.value_matches(item)).collect();
                hits?.contains(&true)
            }
            (Json::Text(text), Wanted::Quoted(wanted) | Wanted::Bare(wanted)) => text == wanted,
            (Json::Number(written), Wanted::Bare(wanted)) => same_number(written, wanted),
            (Json::Bool(flag), Wanted::Bare(wanted)) => {
                wanted == if *flag { "true" } else { "false" }
            }
            _ => false,
        })
    }
}

/// What the documentation promises for a selection: each record that passes
/// every condition, in order, with the kept fields under the names as written.
/// A list of records gives a list, and one object gives one row. Nothing means
/// that Lyot must stop and print no result.
///
/// The rules are those of docs/commands.md. Give it conditions whose bare
/// values pass `plain_value`.
pub fn select(doc: &Json, rows: &str, keep: &[String], wheres: &[String]) -> Option<Json> {
    let target = pointer(doc, rows)?;
    let (records, list) = match target {
        Json::List(items) => (items.as_slice(), true),
        Json::Object(_) => (std::slice::from_ref(target), false),
        _ => return None,
    };
    if !list && !wheres.is_empty() {
        return None;
    }
    let conditions: Vec<Condition> = wheres
        .iter()
        .map(|text| Condition::read(text, records))
        .collect::<Option<_>>()?;
    // A field that no record has stops, so a renamed field never looks like
    // zero matches. With a ? it reads as null.
    let gone = |c: &Condition| c.lenient() && !c.field.optional && c.field.unseen(records);
    if conditions.iter().any(gone) {
        return None;
    }
    let kept: Vec<Named> = keep.iter().map(|k| Named::read(k, records)).collect();
    // The documentation says that an optional field nobody has gets a note.
    // When that is every kept field there is nothing to show, and Lyot stops.
    if !kept.is_empty() && kept.iter().all(|k| k.optional && k.unseen(records)) {
        return None;
    }
    let mut out = Vec::new();
    for record in records {
        let mut pass = true;
        for condition in &conditions {
            pass &= condition.passes(record)?;
        }
        if !pass {
            continue;
        }
        let Json::Object(_) = record else {
            return None;
        };
        let mut row = Vec::new();
        for field in &kept {
            let found = field.reach(record, field.optional)?;
            row.push((field.path.clone(), found.shown()));
        }
        out.push(if kept.is_empty() {
            record.clone()
        } else {
            Json::Object(row)
        });
    }
    // Records that do not match cannot show that a kept field is gone, so
    // with no match at all the whole list has to.
    if out.is_empty() && kept.iter().any(|k| !k.optional && k.unseen(records)) {
        return None;
    }
    if list {
        Some(Json::List(out))
    } else {
        out.into_iter().next()
    }
}

/// Whether no record has the field while some record plainly lacks it.
fn nobody_has(records: &[Json], path: &str) -> bool {
    !records.is_empty()
        && !records.iter().any(|r| exists(r, path))
        && records.iter().any(|r| reach(r, path, false).is_none())
}

/// Bytes as Lyot should read them: UTF-8 with any number of marks at the
/// start, or UTF-16 after the little-endian mark that Windows PowerShell writes.
pub fn decode(data: &[u8]) -> Option<String> {
    if let Some(wide) = data.strip_prefix(&[0xff, 0xfe]) {
        if wide.len() % 2 != 0 {
            return None;
        }
        let units: Vec<u16> = wide
            .chunks(2)
            .map(|pair| u16::from(pair[0]) | (u16::from(pair[1]) << 8))
            .collect();
        return String::from_utf16(&units).ok();
    }
    let mut rest = data;
    while let Some(after) = rest.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        rest = after;
    }
    std::str::from_utf8(rest).ok().map(str::to_owned)
}
