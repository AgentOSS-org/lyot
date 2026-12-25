//! Count tokens as OpenAI's o200k_base and cl100k_base encodings do, with
//! nothing to build when the program starts. Each vocabulary is a ready-made
//! hash table in the program file, and the rules that cut text into pieces are
//! written out by hand. The tests compare both with the reference
//! implementation, tiktoken-rs, and rebuild the tables from it.
mod classes;
mod ranges;
#[cfg(test)]
mod tests;

use classes::{LETTER, LOWER, MARK, MODIFIER, NUMBER, OTHER, SPACE, TITLE, UPPER};
use std::collections::BinaryHeap;

/// Which vocabulary and which rules for cutting text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tokenizer {
    O200k,
    Cl100k,
}

static O200K: Table = Table::new(include_bytes!("tokens/o200k_base.table"));
static CL100K: Table = Table::new(include_bytes!("tokens/cl100k_base.table"));

impl Tokenizer {
    /// The profile names one of two. Its checks refuse any other name.
    pub(super) fn named(name: &str) -> Self {
        if name == "cl100k_base" {
            Self::Cl100k
        } else {
            Self::O200k
        }
    }

    /// How many tokens this text is. Markers such as <|endoftext|> count as
    /// ordinary text, because nothing here is sent to a model as a control.
    pub(super) fn count(self, text: &str) -> Result<usize, String> {
        let total = match self {
            Self::O200k => count(text.as_bytes(), &O200K, o200k),
            Self::Cl100k => count(text.as_bytes(), &CL100K, cl100k),
        };
        total.map_err(|TooLong| LIMIT.into())
    }

    /// Refuse what `count` refuses, without counting. Only a very long run of
    /// white space is ever refused, so most text needs no more than a look.
    pub(super) fn check(self, text: &str) -> Result<(), String> {
        if long_blank(text.as_bytes()) {
            self.count(text).map(drop)
        } else {
            Ok(())
        }
    }

    /// Where each token starts in the text, in bytes.
    pub(super) fn starts(self, text: &str) -> Result<Vec<usize>, String> {
        let mut starts = Vec::new();
        self.each(text, |piece, tokens| {
            starts.extend(tokens.iter().map(|inside| piece + inside));
        })?;
        Ok(starts)
    }

    /// Hand every piece to `found`: where it starts, and where each of its
    /// tokens starts inside it.
    fn each(self, text: &str, found: impl FnMut(usize, &[usize])) -> Result<(), String> {
        let done = match self {
            Self::O200k => pieces(text.as_bytes(), &O200K, o200k, found),
            Self::Cl100k => pieces(text.as_bytes(), &CL100K, cl100k, found),
        };
        done.map_err(|TooLong| LIMIT.into())
    }
}

const LIMIT: &str = "Tokenizer limit reached. Shorten long runs of whitespace or text.";

/// The reference cannot cut this text, so there is no count to agree with.
struct TooLong;

/// A piece that was joined before, and how many tokens it became. Documents
/// repeat their pieces: the names of fields, and words after a quotation mark.
#[derive(Clone, Copy, Default)]
struct Known {
    start: u32,
    length: u32,
    tokens: u32,
}

/// How many pieces to remember, as a power of two, and the least text that
/// is worth the table.
const KNOWN_BITS: u32 = 12;
const KNOWN_FROM: usize = 4096;

fn count(
    text: &[u8],
    table: &Table,
    cut: impl Fn(&[u8], usize) -> Result<Option<usize>, TooLong>,
) -> Result<usize, TooLong> {
    let mut merge = Merge::default();
    let room = if text.len() < KNOWN_FROM {
        0
    } else {
        1 << KNOWN_BITS
    };
    let mut known = vec![Known::default(); room];
    let (mut at, mut total) = (0, 0);
    while let Some(first) = read(text, at) {
        let end = cut(text, at)?.filter(|end| *end > at);
        if let Some(piece) = end.and_then(|end| text.get(at..end)) {
            let hash = hash(piece);
            if table.find(hash, piece) != NONE {
                total += 1;
            } else {
                let slot = known.get_mut(index(hash >> (64 - KNOWN_BITS)));
                let seen = slot.as_ref().is_some_and(|known| {
                    let (start, length) = (known.start as usize, known.length as usize);
                    length == piece.len() && text.get(start..start + length) == Some(piece)
                });
                match slot {
                    Some(known) if seen => total += known.tokens as usize,
                    slot => {
                        let tokens = merge.tokens(table, piece)?.len();
                        total += tokens;
                        if let (Some(slot), Ok(start), Ok(length), Ok(tokens)) = (
                            slot,
                            u32::try_from(at),
                            u32::try_from(piece.len()),
                            u32::try_from(tokens),
                        ) {
                            *slot = Known {
                                start,
                                length,
                                tokens,
                            };
                        }
                    }
                }
            }
        }
        at = end.unwrap_or(first.end);
    }
    Ok(total)
}

fn pieces(
    text: &[u8],
    table: &Table,
    cut: impl Fn(&[u8], usize) -> Result<Option<usize>, TooLong>,
    mut found: impl FnMut(usize, &[usize]),
) -> Result<(), TooLong> {
    let mut merge = Merge::default();
    let mut at = 0;
    while let Some(first) = read(text, at) {
        // Every character starts some piece. If one ever did not, the
        // reference would step over it without counting, and so does this.
        let end = cut(text, at)?.filter(|end| *end > at);
        if let Some(piece) = end.and_then(|end| text.get(at..end)) {
            if table.rank(piece) == NONE {
                found(at, merge.tokens(table, piece)?);
            } else {
                found(at, &[0]);
            }
        }
        at = end.unwrap_or(first.end);
    }
    Ok(())
}

/// Stands for "these bytes are not a token". No vocabulary is this large.
const NONE: u32 = u32::MAX;
const MAGIC: &[u8; 8] = b"LYOTTOK1";
/// A slot holds a rank, where the token's bytes start, how many there are and
/// sixteen bits of their hash. An empty slot is zero.
const RANK_BITS: u32 = 18;
const START_BITS: u32 = 22;
const LENGTH_BITS: u32 = 8;

/// A vocabulary: every token's bytes, and a table to find them by content.
struct Table {
    slots: &'static [u8],
    bytes: &'static [u8],
    shift: u32,
}

impl Table {
    /// A table that does not fit its own header stops the build.
    const fn new(file: &'static [u8]) -> Self {
        let (head, rest) = file.split_at(12);
        let mut i = 0;
        while i < MAGIC.len() {
            assert!(head[i] == MAGIC[i], "not a token table");
            i += 1;
        }
        let bits = u32::from_le_bytes([head[8], head[9], head[10], head[11]]);
        assert!(bits >= 1 && bits <= 24, "token table has an odd size");
        let (slots, bytes) = rest.split_at(8 << bits);
        Self {
            slots,
            bytes,
            shift: 64 - bits,
        }
    }

    /// The rank of these bytes if they are one token. A lower rank merges first.
    fn rank(&self, bytes: &[u8]) -> u32 {
        self.find(hash(bytes), bytes)
    }

    fn find(&self, hash: u64, bytes: &[u8]) -> u32 {
        let mask = (self.slots.len() >> 3).wrapping_sub(1);
        let mut at = index(hash >> self.shift);
        loop {
            let slot = self
                .slots
                .get(at << 3..)
                .and_then(|rest| rest.first_chunk());
            let slot = slot.map_or(0, |slot| u64::from_le_bytes(*slot));
            let length = index(slot >> (RANK_BITS + START_BITS) & ((1 << LENGTH_BITS) - 1));
            if length == 0 {
                return NONE;
            }
            if slot >> 48 == hash & 0xffff && length == bytes.len() {
                let start = index(slot >> RANK_BITS & ((1 << START_BITS) - 1));
                if self.bytes.get(start..start + length) == Some(bytes) {
                    return u32::try_from(slot & ((1 << RANK_BITS) - 1)).unwrap_or(NONE);
                }
            }
            at = (at + 1) & mask;
        }
    }
}

/// Every value here was cut to fewer bits than a pointer has.
fn index(value: u64) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// The table is built with this, so changing it means rebuilding the tables.
fn hash(bytes: &[u8]) -> u64 {
    const MIX: u64 = 0x9e37_79b9_7f4a_7c15;
    let (words, rest) = bytes.as_chunks::<8>();
    let mut hash = (bytes.len() as u64).wrapping_mul(MIX);
    for word in words {
        hash = (hash.rotate_left(29) ^ u64::from_le_bytes(*word)).wrapping_mul(MIX);
    }
    let last = rest
        .iter()
        .rev()
        .fold(0, |last, byte| last << 8 | u64::from(*byte));
    hash = (hash.rotate_left(29) ^ last).wrapping_mul(MIX);
    hash ^= hash >> 32;
    hash = hash.wrapping_mul(MIX);
    hash ^ hash >> 29
}

/// Join the bytes of one piece into tokens: again and again, the two
/// neighbours that form the token of lowest rank become one. This follows the
/// reference step by step, with its two methods for short and long pieces, so
/// that ties end the same way.
#[derive(Default)]
struct Merge {
    /// Where each part starts, and the rank of joining it with the next one.
    parts: Vec<(usize, u32)>,
    starts: Vec<usize>,
    state: Vec<State>,
    heap: BinaryHeap<Candidate>,
}

/// The reference changes method at this length.
const LONG: usize = 100;

impl Merge {
    /// Where the tokens of this piece start.
    fn tokens(&mut self, table: &Table, piece: &[u8]) -> Result<&[usize], TooLong> {
        self.starts.clear();
        if piece.len() < LONG {
            self.short(table, piece);
            let whole = self.parts.len().saturating_sub(1);
            self.starts
                .extend(self.parts.iter().take(whole).map(|part| part.0));
        } else {
            // The input limit keeps every piece far below this.
            let length = u32::try_from(piece.len()).map_err(|_| TooLong)?;
            self.long(table, piece, length);
        }
        Ok(&self.starts)
    }

    fn short(&mut self, table: &Table, piece: &[u8]) {
        let parts = &mut self.parts;
        parts.clear();
        let mut least = (NONE, usize::MAX);
        for (i, pair) in piece.windows(2).enumerate() {
            let rank = table.rank(pair);
            if rank < least.0 {
                least = (rank, i);
            }
            parts.push((i, rank));
        }
        parts.push((piece.len().saturating_sub(1), NONE));
        parts.push((piece.len(), NONE));
        // The rank of joining part i with the next one, once the part between
        // them and that next one is gone. It still sits at i + 1 here.
        let joined = |parts: &[(usize, u32)], i: usize| match (parts.get(i), parts.get(i + 3)) {
            (Some(from), Some(to)) => piece.get(from.0..to.0).map_or(NONE, |b| table.rank(b)),
            _ => NONE,
        };
        while least.0 != NONE {
            let i = least.1;
            if i > 0 {
                let rank = joined(parts, i - 1);
                if let Some(before) = parts.get_mut(i - 1) {
                    before.1 = rank;
                }
            }
            let rank = joined(parts, i);
            if let Some(part) = parts.get_mut(i) {
                part.1 = rank;
            }
            parts.remove(i + 1);
            least = (NONE, usize::MAX);
            let last = parts.len().saturating_sub(1);
            for (i, part) in parts.iter().take(last).enumerate() {
                if part.1 < least.0 {
                    least = (part.1, i);
                }
            }
        }
    }

    fn long(&mut self, table: &Table, piece: &[u8], length: u32) {
        let (state, heap) = (&mut self.state, &mut self.heap);
        state.clear();
        heap.clear();
        let rank = |from: u32, to: u32| {
            let bytes = piece.get(from as usize..to as usize);
            bytes.map_or(NONE, |bytes| table.rank(bytes))
        };
        for start in 0..length {
            let next = if start + 2 <= length {
                rank(start, start + 2)
            } else {
                NONE
            };
            if next != NONE {
                heap.push(Candidate { rank: next, start });
            }
            state.push(State {
                before: start.wrapping_sub(1),
                end: start + 1,
                next_end: start + 2,
                next,
            });
        }
        // Take the join of lowest rank that is still true. It joins the token
        // at `start` with the one after it. That changes what the token
        // before it and the new token can join with next.
        while let Some(Candidate { rank: taken, start }) = heap.pop() {
            let Some(&left) = state.get(start as usize) else {
                break;
            };
            if taken != left.next {
                continue;
            }
            let Some(&right) = state.get(left.end as usize) else {
                break;
            };
            let mut propose = |state: &mut Vec<State>, start: u32, next_end: u32| {
                let next = if next_end <= length {
                    rank(start, next_end)
                } else {
                    NONE
                };
                if let Some(token) = state.get_mut(start as usize) {
                    token.next_end = next_end;
                    token.next = next;
                }
                if next != NONE {
                    heap.push(Candidate { rank: next, start });
                }
            };
            if let Some(token) = state.get_mut(start as usize) {
                token.end = left.next_end;
            }
            propose(state, start, right.next_end);
            if let Some(after) = state.get_mut(left.next_end as usize) {
                after.before = start;
            }
            if start > 0 {
                propose(state, left.before, left.next_end);
            }
            if let Some(gone) = state.get_mut(left.end as usize) {
                gone.next = NONE;
            }
        }
        let mut at = 0;
        while let Some(token) = state.get(at) {
            self.starts.push(at);
            at = token.end as usize;
        }
    }
}

/// One token while a long piece is joined: the one before it, where it ends,
/// where the one after it ends, and the rank of joining those two.
#[derive(Clone, Copy)]
struct State {
    before: u32,
    end: u32,
    next_end: u32,
    next: u32,
}

/// A join that was possible when it was noted. The heap gives the lowest rank
/// first and, among equals, the one that starts first.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Candidate {
    rank: u32,
    start: u32,
}

impl Ord for Candidate {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (other.rank, other.start).cmp(&(self.rank, self.start))
    }
}

impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// One character: what kind it is, its number, and where the next one starts.
#[derive(Clone, Copy)]
struct Char {
    class: u8,
    code: u32,
    end: usize,
}

/// The text is valid UTF-8, since it arrived as a `str`.
fn read(text: &[u8], at: usize) -> Option<Char> {
    let first = *text.get(at)?;
    if first < 0x80 {
        let class = classes::ASCII.get(usize::from(first)).copied();
        return Some(Char {
            class: class.unwrap_or(OTHER),
            code: first.into(),
            end: at + 1,
        });
    }
    let six = |i: usize| text.get(at + i).map_or(0, |byte| u32::from(byte & 0x3f));
    let first = u32::from(first);
    let (code, length) = if first < 0xe0 {
        ((first & 0x1f) << 6 | six(1), 2)
    } else if first < 0xf0 {
        ((first & 0x0f) << 12 | six(1) << 6 | six(2), 3)
    } else {
        (
            (first & 0x07) << 18 | six(1) << 12 | six(2) << 6 | six(3),
            4,
        )
    };
    Some(Char {
        class: classes::of(code),
        code,
        end: at + length,
    })
}

/// \p{Lu}, \p{Lt}, \p{Lm}, \p{Lo} or \p{M}.
fn upper(class: u8) -> bool {
    matches!(class, UPPER | TITLE | MODIFIER | LETTER | MARK)
}

/// \p{Ll}, \p{Lm}, \p{Lo} or \p{M}.
fn lower(class: u8) -> bool {
    matches!(class, LOWER | MODIFIER | LETTER | MARK)
}

fn letter(class: u8) -> bool {
    matches!(class, UPPER | LOWER | TITLE | MODIFIER | LETTER)
}

/// [^\s\p{L}\p{N}]
fn symbol(class: u8) -> bool {
    matches!(class, OTHER | MARK)
}

fn line_break(code: u32) -> bool {
    code == 10 || code == 13
}

/// [^\r\n\p{L}\p{N}], which may come before a word.
fn before_word(c: Char) -> bool {
    matches!(c.class, OTHER | MARK | SPACE) && !line_break(c.code)
}

/// Where a run of characters of one kind ends.
fn run(text: &[u8], mut at: usize, kind: impl Fn(u8) -> bool) -> usize {
    while let Some(c) = read(text, at).filter(|c| kind(c.class)) {
        at = c.end;
    }
    at
}

/// The rest of 's, 't, 're, 've, 'm, 'll or 'd in any case, from the letter on.
/// The long s (U+017F) is another way to write s.
fn contraction(text: &[u8], at: usize) -> Option<usize> {
    let small = |c: Char| match c.code {
        0x41..=0x5a => c.code + 32,
        0x17f => 0x73,
        code => code,
    };
    let first = read(text, at)?;
    let second = read(text, first.end);
    let then = |letter: u8| second.filter(|c| small(*c) == u32::from(letter));
    match u8::try_from(small(first)).unwrap_or(0) {
        b's' | b't' | b'm' | b'd' => Some(first.end),
        b'r' | b'v' => then(b'e').map(|c| c.end),
        b'l' => then(b'l').map(|c| c.end),
        _ => None,
    }
}

/// A run of white space, and what the rules ask about it.
struct Blank {
    end: usize,
    /// Just after its last line break.
    line: Option<usize>,
    /// Where its last character starts, if it has more than one.
    last: Option<usize>,
    characters: usize,
}

fn blank(text: &[u8], start: usize) -> Option<Blank> {
    let mut found = Blank {
        end: start,
        line: None,
        last: None,
        characters: 0,
    };
    while let Some(c) = read(text, found.end).filter(|c| c.class == SPACE) {
        if found.end > start {
            found.last = Some(found.end);
        }
        if line_break(c.code) {
            found.line = Some(c.end);
        }
        found.end = c.end;
        found.characters += 1;
    }
    (found.end > start).then_some(found)
}

/// The rule `\s+(?!\S)` takes a run of white space and gives the last
/// character back if text follows. The reference's regex engine keeps a note
/// for each character that it could give back, and fails at a million notes.
/// It has one already when it starts this rule. The count stays the same as
/// the reference's only if this fails where it does.
const NOTES: usize = 999_999;

/// Whether some run of white space is long enough to be refused. A run that
/// holds line breaks may still be fine, which only cutting the text shows.
fn long_blank(text: &[u8]) -> bool {
    let (mut at, mut run) = (0, 0);
    while text.len() >= NOTES
        && let Some(c) = read(text, at)
    {
        run = if c.class == SPACE { run + 1 } else { 0 };
        if run >= NOTES {
            return true;
        }
        at = c.end;
    }
    false
}

impl Blank {
    /// What `\s+(?!\S)` leaves: all of the run at the end of the text, or
    /// all but its last character.
    fn kept(&self, text: &[u8]) -> Result<Option<usize>, TooLong> {
        if self.characters >= NOTES {
            Err(TooLong)
        } else if self.end == text.len() {
            Ok(Some(self.end))
        } else {
            Ok(self.last)
        }
    }
}

/// ` ?[^\s\p{L}\p{N}]+` and then line breaks, with slashes too for o200k.
fn symbols(text: &[u8], at: usize, slash: bool) -> Option<usize> {
    let start = at + usize::from(text.get(at) == Some(&b' '));
    let mut end = run(text, start, symbol);
    if end == start {
        return None;
    }
    while let Some(byte) = text.get(end)
        && (*byte == b'\r' || *byte == b'\n' || slash && *byte == b'/')
    {
        end += 1;
    }
    Some(end)
}

/// `\p{N}{1,3}`
fn number(text: &[u8], at: usize) -> Option<usize> {
    let mut end = at;
    for _ in 0..3 {
        match read(text, end).filter(|c| c.class == NUMBER) {
            Some(c) => end = c.end,
            None => break,
        }
    }
    (end > at).then_some(end)
}

/// `[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]*[\p{Ll}\p{Lm}\p{Lo}\p{M}]+`. The first
/// run takes all it can and then gives back until the second finds a
/// character, so the word ends after the last character that both runs accept.
fn lower_word(text: &[u8], mut at: usize) -> Option<usize> {
    let mut shared = None;
    let mut next = read(text, at);
    while let Some(c) = next.filter(|c| upper(c.class)) {
        if lower(c.class) {
            shared = Some(c.end);
        }
        at = c.end;
        next = read(text, at);
    }
    match next {
        Some(c) if c.class == LOWER => Some(run(text, c.end, lower)),
        _ => shared,
    }
}

/// `[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]+[\p{Ll}\p{Lm}\p{Lo}\p{M}]*`
fn upper_word(text: &[u8], at: usize) -> Option<usize> {
    let end = run(text, at, upper);
    (end > at).then(|| run(text, end, lower))
}

/// Where the piece that starts here ends, by the rules of o200k_base. They are
/// tried in this order and the first that fits wins:
///
/// ```text
/// [^\r\n\p{L}\p{N}]?[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]*[\p{Ll}\p{Lm}\p{Lo}\p{M}]+(?i:'s|'t|'re|'ve|'m|'ll|'d)?
/// [^\r\n\p{L}\p{N}]?[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]+[\p{Ll}\p{Lm}\p{Lo}\p{M}]*(?i:'s|'t|'re|'ve|'m|'ll|'d)?
/// \p{N}{1,3}
///  ?[^\s\p{L}\p{N}]+[\r\n/]*
/// \s*[\r\n]+
/// \s+(?!\S)
/// \s+
/// ```
fn o200k(text: &[u8], at: usize) -> Result<Option<usize>, TooLong> {
    let Some(first) = read(text, at) else {
        return Ok(None);
    };
    // A word starts here, or after this character if it may stand before a
    // word. A mark may do both, so each rule is tried after it and then from
    // it. Any other character before a word needs a word right after it.
    let in_word = |c: Char| upper(c.class) || lower(c.class);
    let after = before_word(first).then_some(first.end);
    let after = after.filter(|next| read(text, *next).is_some_and(in_word));
    let here = in_word(first).then_some(at);
    let word = |rule: fn(&[u8], usize) -> Option<usize>| {
        after
            .and_then(|start| rule(text, start))
            .or_else(|| here.and_then(|start| rule(text, start)))
    };
    if (after.is_some() || here.is_some())
        && let Some(end) = word(lower_word).or_else(|| word(upper_word))
    {
        let ending = (text.get(end) == Some(&b'\'')).then(|| contraction(text, end + 1));
        return Ok(Some(ending.flatten().unwrap_or(end)));
    }
    if let Some(end) = number(text, at).or_else(|| symbols(text, at, true)) {
        return Ok(Some(end));
    }
    let Some(blank) = blank(text, at) else {
        return Ok(None);
    };
    if blank.line.is_some() {
        return Ok(blank.line);
    }
    Ok(Some(blank.kept(text)?.unwrap_or(blank.end)))
}

/// Where the piece that starts here ends, by the rules of cl100k_base, as
/// tiktoken-rs writes them. A doubled + or ?+ never gives back what it took.
///
/// ```text
/// '(?i:[sdmt]|ll|ve|re)
/// [^\r\n\p{L}\p{N}]?+\p{L}++
/// \p{N}{1,3}+
///  ?[^\s\p{L}\p{N}]++[\r\n]*+
/// \s++$
/// \s*[\r\n]
/// \s+(?!\S)
/// \s
/// ```
fn cl100k(text: &[u8], at: usize) -> Result<Option<usize>, TooLong> {
    let Some(first) = read(text, at) else {
        return Ok(None);
    };
    if first.code == 0x27
        && let Some(end) = contraction(text, first.end)
    {
        return Ok(Some(end));
    }
    let start = if before_word(first) { first.end } else { at };
    let end = run(text, start, letter);
    if end > start {
        return Ok(Some(end));
    }
    if let Some(end) = number(text, at).or_else(|| symbols(text, at, false)) {
        return Ok(Some(end));
    }
    let Some(blank) = blank(text, at) else {
        return Ok(None);
    };
    // `\s++$` takes a run that ends the text, whatever its length.
    if blank.end == text.len() {
        return Ok(Some(blank.end));
    }
    if blank.line.is_some() {
        return Ok(blank.line);
    }
    Ok(Some(blank.kept(text)?.unwrap_or(first.end)))
}
