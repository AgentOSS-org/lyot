//! The counter must agree with tiktoken-rs on every text, token by token.
//! The tables in the program are rebuilt here from tiktoken-rs and from the
//! character data of the regex library that it uses, and compared.
//!
//! To write the tables again after either crate changes:
//!
//! ```sh
//! LYOT_WRITE_TABLES=1 cargo test --release --lib engine::tokens::tests::tables
//! ```
use super::classes::{self, ASCII};
use super::ranges::RANGES;
use super::*;
use regex_syntax::hir::{Class, HirKind};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::OnceLock;
use tiktoken_rs::{CoreBPE, Rank};

const BOTH: [Tokenizer; 2] = [Tokenizer::O200k, Tokenizer::Cl100k];

/// As tiktoken-rs 0.12.1 writes it inside `cl100k_base()`.
const CL100K_PATTERN: &str = "'(?i:[sdmt]|ll|ve|re)|[^\\r\\n\\p{L}\\p{N}]?+\\p{L}++|\\p{N}{1,3}+| ?[^\\s\\p{L}\\p{N}]++[\\r\\n]*+|\\s++$|\\s*[\\r\\n]|\\s+(?!\\S)|\\s";

fn reference(tokenizer: Tokenizer) -> &'static CoreBPE {
    match tokenizer {
        Tokenizer::O200k => tiktoken_rs::o200k_base_singleton(),
        Tokenizer::Cl100k => tiktoken_rs::cl100k_base_singleton(),
    }
}

/// Where the reference starts each token, or nothing if it gives up.
fn expected(tokenizer: Tokenizer, text: &str) -> Option<Vec<usize>> {
    let bpe = reference(tokenizer);
    let (ids, _) = bpe.encode(text, &HashSet::new()).ok()?;
    let mut at = 0;
    let starts = ids.iter().map(|id| {
        let start = at;
        at += bpe.decode_bytes(&[*id]).unwrap().len();
        start
    });
    let starts = starts.collect();
    assert_eq!(at, text.len(), "the reference lost part of {text:?}");
    Some(starts)
}

/// The reference gives up at this many white space characters in a row. Its
/// regex engine keeps a note for each character that the rule `\s+(?!\S)`
/// could give back, on a stack with room for a million notes. It has one
/// already when it starts that rule. The room is fixed in the library.
const NOTES: usize = 999_999;

/// The same tokens as the reference, which must have an answer.
#[track_caller]
fn same(tokenizer: Tokenizer, text: &str) {
    let Some(wanted) = expected(tokenizer, text) else {
        let shown: String = text.chars().take(200).collect();
        panic!("the reference refuses {shown:?}");
    };
    alike(tokenizer, text, &wanted);
}

/// The tokens start at these places, and the count is their number.
#[track_caller]
fn alike(tokenizer: Tokenizer, text: &str, wanted: &[usize]) {
    let found = tokenizer.starts(text).unwrap();
    if found != wanted {
        let shown: String = text.chars().take(200).collect();
        let first = found.iter().zip(wanted).position(|(a, b)| a != b);
        let first = first.unwrap_or(found.len().min(wanted.len()));
        let part = |starts: &[usize]| {
            let from = first.saturating_sub(3);
            starts[from..starts.len().min(first + 5)].to_vec()
        };
        panic!(
            "{tokenizer:?} cuts {shown:?} into {} tokens and the reference into {}. Around token {first}: {:?} and {:?}",
            found.len(),
            wanted.len(),
            part(&found),
            part(wanted)
        );
    }
    assert_eq!(tokenizer.count(text), Ok(wanted.len()));
}

/// Every ordinary token of the reference with its rank.
fn vocabulary(bpe: &CoreBPE) -> Vec<(Rank, Vec<u8>)> {
    let special: HashSet<&str> = bpe.special_tokens();
    let ordinary = |rank| {
        let bytes = bpe.decode_bytes(&[rank]).ok()?;
        let marker = std::str::from_utf8(&bytes).is_ok_and(|s| special.contains(s));
        (!marker).then_some((rank, bytes))
    };
    (0..400_000).filter_map(ordinary).collect()
}

/// The table file for one vocabulary.
fn table(vocabulary: &[(Rank, Vec<u8>)]) -> Vec<u8> {
    let bits = (vocabulary.len() + vocabulary.len() / 4)
        .next_power_of_two()
        .trailing_zeros();
    let mut slots = vec![0u64; 1 << bits];
    let mut bytes = Vec::new();
    for (rank, token) in vocabulary {
        assert!(!token.is_empty() && token.len() < 1 << LENGTH_BITS);
        assert!(*rank < 1 << RANK_BITS && bytes.len() < 1 << START_BITS);
        let hash = hash(token);
        let mut at = index(hash >> (64 - bits));
        while slots[at] != 0 {
            at = (at + 1) & (slots.len() - 1);
        }
        slots[at] = (hash & 0xffff) << 48
            | (token.len() as u64) << (RANK_BITS + START_BITS)
            | (bytes.len() as u64) << RANK_BITS
            | u64::from(*rank);
        bytes.extend_from_slice(token);
    }
    let mut file = MAGIC.to_vec();
    file.extend_from_slice(&bits.to_le_bytes());
    file.extend(slots.iter().flat_map(|slot| slot.to_le_bytes()));
    file.extend_from_slice(&bytes);
    file
}

fn class(pattern: &str) -> Vec<(u32, u32)> {
    let hir = regex_syntax::Parser::new().parse(pattern).unwrap();
    let HirKind::Class(Class::Unicode(class)) = hir.kind() else {
        panic!("{pattern} is not a class of characters");
    };
    let range = |r: &regex_syntax::hir::ClassUnicodeRange| (r.start().into(), r.end().into());
    class.ranges().iter().map(range).collect()
}

/// The kind of every code point, as the regex library sees it.
fn kinds() -> Vec<u8> {
    let named = [
        (r"\p{Lu}", classes::UPPER),
        (r"\p{Ll}", classes::LOWER),
        (r"\p{Lt}", classes::TITLE),
        (r"\p{Lm}", classes::MODIFIER),
        (r"\p{Lo}", classes::LETTER),
        (r"\p{M}", classes::MARK),
        (r"\p{N}", classes::NUMBER),
        (r"\s", classes::SPACE),
    ];
    let mut kinds = vec![classes::OTHER; 0x11_0000];
    for (pattern, kind) in named {
        for (start, end) in class(pattern) {
            for code in start..=end {
                let slot = &mut kinds[code as usize];
                assert_eq!(*slot, classes::OTHER, "U+{code:04X} has two kinds");
                *slot = kind;
            }
        }
    }
    // The rules also say \p{L}, which must be those five kinds and no more.
    let mut letters = vec![false; kinds.len()];
    for (start, end) in class(r"\p{L}") {
        (start..=end).for_each(|code| letters[code as usize] = true);
    }
    for (code, kind) in kinds.iter().enumerate() {
        assert_eq!(letters[code], letter(*kind), "U+{code:04X}");
    }
    kinds
}

fn ranges(kinds: &[u8]) -> String {
    let mut starts = Vec::new();
    for (code, kind) in kinds.iter().enumerate() {
        if code == 0 || kinds[code - 1] != *kind {
            starts.push(u32::try_from(code).unwrap() << 4 | u32::from(*kind));
        }
    }
    let mut text = "// Written by the test `tables_are_current`. Do not edit.\n".to_owned();
    text += &format!(
        "#[rustfmt::skip]\npub(super) const RANGES: [u32; {}] = [\n",
        starts.len()
    );
    for line in starts.chunks(10) {
        let line: Vec<_> = line.iter().map(|start| format!("{start:#x},")).collect();
        text += &format!("    {}\n", line.join(" "));
    }
    text + "];\n"
}

#[test]
fn tables_are_current() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/engine/tokens");
    let write = std::env::var_os("LYOT_WRITE_TABLES").is_some();
    let mut stale = Vec::new();
    let mut check = |name: &str, wanted: Vec<u8>| {
        let path = folder.join(name);
        let mut found = std::fs::read(&path).unwrap_or_default();
        if name.ends_with(".rs") {
            // Git may check source out with other line endings on Windows.
            found.retain(|byte| *byte != b'\r');
        }
        if found == wanted {
            return;
        }
        if write {
            std::fs::write(&path, wanted).unwrap();
        } else {
            stale.push(name.to_owned());
        }
    };
    for tokenizer in BOTH {
        let name = match tokenizer {
            Tokenizer::O200k => "o200k_base.table",
            Tokenizer::Cl100k => "cl100k_base.table",
        };
        check(name, table(&vocabulary(reference(tokenizer))));
    }
    check("ranges.rs", ranges(&kinds()).into_bytes());
    assert!(
        stale.is_empty(),
        "{stale:?} differ from the reference. See the top of this file."
    );
}

#[test]
fn tables_hold_every_token_and_nothing_else() {
    for (tokenizer, table) in [(Tokenizer::O200k, &O200K), (Tokenizer::Cl100k, &CL100K)] {
        let vocabulary = vocabulary(reference(tokenizer));
        assert!(vocabulary.len() > 100_000);
        for (rank, token) in &vocabulary {
            assert_eq!(table.rank(token), *rank, "{token:?}");
        }
        let used = table.slots.chunks(8).filter(|slot| slot != &[0; 8]).count();
        assert_eq!(used, vocabulary.len());
        for absent in [&b""[..], b"\xff\xff", b"not one token at all", &[b'a'; 300]] {
            assert_eq!(table.rank(absent), NONE);
        }
    }
}

#[test]
fn kinds_agree_with_the_regex_library() {
    let kinds = kinds();
    for (code, kind) in kinds.iter().enumerate() {
        assert_eq!(
            classes::of(u32::try_from(code).unwrap()),
            *kind,
            "U+{code:04X}"
        );
    }
    assert_eq!(ASCII[..], kinds[..128]);
    assert!(RANGES.is_sorted());
}

/// A small generator with a fixed start, so a failure can be repeated.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % limit
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }

    fn text(&mut self, from: &[&str], most: usize) -> String {
        let length = self.below(most + 1);
        (0..length).map(|_| self.pick(from)).collect()
    }
}

/// Characters and words that the rules treat differently: every kind of
/// letter, marks, numbers of several sorts, each white space, the endings
/// that stay with a word, and markers that mean something to a model.
const ODD: &[&str] = &[
    "a",
    "b",
    "s",
    "t",
    "l",
    "e",
    "r",
    "v",
    "m",
    "d",
    "A",
    "S",
    "T",
    "L",
    "E",
    "Z",
    "0",
    "7",
    "9",
    " ",
    " ",
    " ",
    "\n",
    "\r",
    "\t",
    "\u{b}",
    "\u{c}",
    "\u{85}",
    "\u{a0}",
    "\u{2028}",
    "\u{3000}",
    "'",
    "'",
    "\u{2019}",
    "\"",
    ".",
    ",",
    "/",
    "\\",
    "-",
    "_",
    ":",
    "{",
    "}",
    "[",
    "]",
    "<",
    "|",
    ">",
    "=",
    "\u{17f}",
    "\u{212a}",
    "\u{130}",
    "\u{131}",
    "é",
    "É",
    "ß",
    "ǅ",
    "ʰ",
    "ª",
    "日",
    "本",
    "한",
    "я",
    "Я",
    "ω",
    "Ω",
    "\u{301}",
    "\u{20dd}",
    "\u{93e}",
    "²",
    "½",
    "Ⅷ",
    "٣",
    "𝟘",
    "𝐀",
    "𝐚",
    "😀",
    "\u{200d}",
    "\u{fe0f}",
    "\u{feff}",
    "\u{0}",
    "\u{7f}",
    "\u{10ffff}",
    "\u{e000}",
    "<|endoftext|>",
    "<|endofprompt|>",
    "<|fim_prefix|>",
    "the",
    "The",
    "THE",
    " the",
    "ing",
    "'s",
    "'S",
    "'ll",
    "'LL",
    "'re",
    "'Ve",
    "'t",
    "'m",
    "'D",
    "://",
    "\r\n",
    "\n\n",
    "  ",
    "    ",
];

#[test]
fn every_short_text_of_a_few_characters_is_cut_alike() {
    let few = [
        "a", "B", "1", " ", "\n", "\r", "'", "s", "l", ".", "/", "\u{301}", "ǅ", "ʰ", "日",
    ];
    let longest = if cfg!(debug_assertions) { 3 } else { 4 };
    let mut text = String::new();
    for length in 0..=longest {
        for mut n in 0..few.len().pow(length) {
            text.clear();
            for _ in 0..length {
                text += few[n % few.len()];
                n /= few.len();
            }
            for tokenizer in BOTH {
                same(tokenizer, &text);
            }
        }
    }
}

#[test]
fn random_text_of_odd_characters_is_cut_alike() {
    let runs = if cfg!(debug_assertions) {
        20_000
    } else {
        300_000
    };
    let mut random = Random(0x1234_5678_9abc_def1);
    for _ in 0..runs {
        let text = random.text(ODD, 24);
        for tokenizer in BOTH {
            same(tokenizer, &text);
        }
    }
}

/// Long enough that pieces repeat and the counter remembers them, with many
/// more pieces than it has room to remember.
#[test]
fn long_random_text_is_counted_alike() {
    let mut random = Random(0xc0ffee);
    let few = &ODD[..40];
    for run in 0..if cfg!(debug_assertions) { 8 } else { 150 } {
        let from = if run % 3 == 0 { few } else { ODD };
        let mut text = random.text(from, 2000);
        text += &text.clone();
        text += &random.text(from, 4000);
        for tokenizer in BOTH {
            same(tokenizer, &text);
        }
    }
}

/// Every character there is, in several places: first, last, doubled, after
/// a space, inside words, after a number and around the endings of words.
fn every_character(part: u32) {
    let step = if cfg!(debug_assertions) { 23 } else { 1 };
    let codes = (part * 0x4_4000..(part + 1) * 0x4_4000).step_by(step);
    for c in codes.filter_map(char::from_u32) {
        let text = format!(
            "{c}\n{c}{c} {c}a{c}b{c}B {c}\nA{c}a 1{c}2 '{c} x'{c}e y'l{c} z'r{c}\n.{c}/ {c}  {c}"
        );
        for tokenizer in BOTH {
            same(tokenizer, &text);
        }
    }
}

#[test]
fn every_character_is_cut_alike_part_1() {
    every_character(0);
}

#[test]
fn every_character_is_cut_alike_part_2() {
    every_character(1);
}

#[test]
fn every_character_is_cut_alike_part_3() {
    every_character(2);
}

#[test]
fn every_character_is_cut_alike_part_4() {
    every_character(3);
}

#[test]
fn long_pieces_are_joined_alike() {
    let runs = if cfg!(debug_assertions) { 60 } else { 1500 };
    let letters = ["a", "b", "c", "e", "t", "h", "A", "é", "日", "я", "\u{301}"];
    let mut random = Random(0xfeed_beef_cafe_f00d);
    for run in 0..runs {
        // From just under the length where the reference changes its method.
        let most = [99, 100, 101, 130, 400, 3000][run % 6];
        let from = &letters[..2 + random.below(letters.len() - 1)];
        let mut text = random.text(from, most);
        text += &random.pick(from).repeat(random.below(most));
        for tokenizer in BOTH {
            same(tokenizer, &text);
        }
    }
    for tokenizer in BOTH {
        for text in ["y", "ab", "日本語", " ", "\n", "x\u{301}", "="] {
            for count in [50, 99, 100, 101, 5000] {
                same(tokenizer, &text.repeat(count));
            }
        }
    }
}

#[test]
fn documents_are_counted_alike() {
    let words = [
        "build",
        "passed",
        "naïve",
        "Zürich",
        "東京",
        "данные",
        "😀",
        "tab\\there",
        "1e-7",
        "null",
        "https://example.test/a/b?c=1&d=2",
        "9007199254740993",
        "0.125",
        "\\u00e9",
        "\\\"",
        "\\n",
    ];
    let mut random = Random(0x0dd_ba11);
    for _ in 0..if cfg!(debug_assertions) { 20 } else { 400 } {
        let mut text = String::from("[");
        for record in 0..1 + random.below(30) {
            text += &format!(
                "{}{{\"id\":{record},\"title\":\"",
                if record > 0 { "," } else { "" }
            );
            text += &(0..random.below(40))
                .map(|_| random.pick(&words))
                .collect::<Vec<_>>()
                .join(" ");
            text += &format!(
                "\",\"state\":\"open\",\"score\":{}.5,\"user\":null}}",
                random.below(999)
            );
            if random.below(3) == 0 {
                text += "\n  ";
            }
        }
        text += "]";
        for tokenizer in BOTH {
            same(tokenizer, &text);
        }
    }
    for tokenizer in BOTH {
        same(tokenizer, include_str!("../../../examples/inbox.json"));
        same(tokenizer, include_str!("../../../skills/lyot/SKILL.md"));
        same(tokenizer, include_str!("tests.rs"));
    }
}

fn pattern(tokenizer: Tokenizer) -> &'static str {
    match tokenizer {
        Tokenizer::O200k => tiktoken_rs::O200K_BASE_PAT_STR,
        Tokenizer::Cl100k => CL100K_PATTERN,
    }
}

/// The reference's way of joining bytes, with all of the text as one piece.
fn joined(tokenizer: Tokenizer, piece: &str) -> Vec<usize> {
    static WHOLE: [OnceLock<CoreBPE>; 2] = [OnceLock::new(), OnceLock::new()];
    let whole = WHOLE[tokenizer as usize].get_or_init(|| {
        let tokens = vocabulary(reference(tokenizer));
        CoreBPE::new(
            tokens
                .into_iter()
                .map(|(rank, token)| (token, rank))
                .collect(),
            // A marker that no text here holds. With none at all, the search
            // for markers would stop at every byte.
            [("<|never|>".to_owned(), 399_999)].into_iter().collect(),
            "(?s).+",
        )
        .unwrap()
    });
    let mut at = 0;
    let ids = whole.encode(piece, &HashSet::new()).unwrap().0;
    let starts = ids.iter().map(|id| {
        let start = at;
        at += whole.decode_bytes(&[*id]).unwrap().len();
        start
    });
    starts.collect()
}

#[test]
fn the_rules_copied_here_are_the_reference() {
    let mut random = Random(0x5eed);
    for _ in 0..2000 {
        let text = random.text(ODD, 40);
        for tokenizer in BOTH {
            let mut starts = Vec::new();
            for (start, end) in cuts(tokenizer, &text) {
                let inside = joined(tokenizer, &text[start..end]);
                starts.extend(inside.iter().map(|at| start + at));
            }
            assert_eq!(Some(starts), expected(tokenizer, &text), "{text:?}");
        }
    }
}

/// Where the reference's rules cut a text into pieces. Its regex library runs
/// them, so this fails where the reference does.
fn cuts(tokenizer: Tokenizer, text: &str) -> Vec<(usize, usize)> {
    static RULES: [OnceLock<fancy_regex::Regex>; 2] = [OnceLock::new(), OnceLock::new()];
    let rules = RULES[tokenizer as usize]
        .get_or_init(|| fancy_regex::Regex::new(pattern(tokenizer)).unwrap());
    let pieces = rules.find_iter(text).map(Result::unwrap);
    pieces.map(|piece| (piece.start(), piece.end())).collect()
}

/// What the reference would answer for a run that is too long for its regex
/// engine. The rules never ask how long a run is, so they cut around a long
/// run where they cut around a shorter one, and the reference can say where
/// that is. Each piece is then joined by the reference's method, which has no
/// limit. `the_rules_copied_here_are_the_reference` shows that pieces joined
/// like this are the reference's answer wherever it gives one.
fn stretched(
    tokenizer: Tokenizer,
    [before, unit, after]: [&str; 3],
    short: usize,
    long: usize,
) -> Vec<usize> {
    let text = |characters: usize| format!("{before}{}{after}", unit.repeat(characters));
    let (shorter, longer) = (text(short), text(long));
    let middle = before.len() + short * unit.len() / 2;
    let moved = |at: usize| {
        // Every cut is beside an end of the run, never in the middle of it.
        assert!(at.abs_diff(middle) > short * unit.len() / 2 - 8, "{at}");
        if at < middle {
            at
        } else {
            at + (long - short) * unit.len()
        }
    };
    let mut starts = Vec::new();
    for (start, end) in cuts(tokenizer, &shorter) {
        let (start, end) = (moved(start), moved(end));
        let inside = joined(tokenizer, &longer[start..end]);
        starts.extend(inside.iter().map(|at| start + at));
    }
    starts
}

/// The reference refuses a run of a million white space characters, which
/// can be valid JSON. This counter refuses nothing. It must agree with the
/// reference up to that line, and beyond it with what the reference's rules
/// say about a run of any length. This looks at both sides of the line in
/// every place where a run can stand, and holds on to which texts the
/// reference refuses.
fn cut_alike_around_the_limit(cases: &[(&str, &str, &str, bool)]) {
    for (before, unit, after, refused) in cases.iter().copied() {
        let text = |characters: usize| format!("{before}{}{after}", unit.repeat(characters));
        for tokenizer in BOTH {
            same(tokenizer, &text(NOTES - 1));
            let refused =
                refused || (unit == " " && after.is_empty() && tokenizer == Tokenizer::O200k);
            let parts = [before, unit, after];
            if refused {
                // A shorter run stretched is what the reference says of a
                // longer one, where it can still say it.
                let wanted = stretched(tokenizer, parts, 2000, 7000);
                assert_eq!(Some(wanted), expected(tokenizer, &text(7000)));
            }
            for long in [NOTES, NOTES + 70_000] {
                let text = text(long);
                let answer = expected(tokenizer, &text);
                assert_eq!(answer.is_none(), refused, "{before:?} {unit:?} {after:?}");
                let wanted = answer.unwrap_or_else(|| stretched(tokenizer, parts, NOTES - 1, long));
                alike(tokenizer, &text, &wanted);
            }
        }
    }
}

#[test]
fn long_white_space_is_cut_alike_before_text() {
    let cases = [
        ("[", " ", "1]", true),
        ("{\"a\":\"", "\u{3000}", "x\"}", true),
    ];
    cut_alike_around_the_limit(&cases[..if cfg!(debug_assertions) { 1 } else { 2 }]);
}

#[test]
fn long_white_space_is_cut_alike_after_a_line_break() {
    if !cfg!(debug_assertions) {
        cut_alike_around_the_limit(&[("a\n", "\t", "b", true), ("a \r", "\u{a0}", ".", true)]);
    }
}

/// Only o200k_base refuses a run that ends the text.
#[test]
fn long_white_space_is_cut_alike_at_the_end() {
    if !cfg!(debug_assertions) {
        cut_alike_around_the_limit(&[("x", " ", "", false), ("", "\u{2028}", "\n", false)]);
    }
}

#[test]
fn long_runs_of_other_kinds_are_cut_alike() {
    if !cfg!(debug_assertions) {
        cut_alike_around_the_limit(&[("a", "\n", "b", false), ("", "y", "", false)]);
        cut_alike_around_the_limit(&[("a ", "\r\n", " y", false), ("", "1", "", false)]);
    }
}

#[test]
fn a_run_that_the_reference_refuses_is_counted() {
    let text = format!("[{}1]", " ".repeat(NOTES));
    for tokenizer in BOTH {
        assert!(expected(tokenizer, &text).is_none());
        let starts = tokenizer.starts(&text).unwrap();
        assert_eq!(tokenizer.count(&text), Ok(starts.len()));
        // The bracket, the run without its last space, that space, 1 and
        // the other bracket.
        assert_eq!(starts[..2], [0, 1]);
        assert_eq!(starts[starts.len() - 3..], [NOTES, NOTES + 1, NOTES + 2]);
        assert!(starts.len() > 1000 && starts.len() < NOTES / 20);
    }
}

#[test]
fn nothing_is_no_tokens() {
    for tokenizer in BOTH {
        assert_eq!(tokenizer.count(""), Ok(0));
        assert_eq!(tokenizer.starts(""), Ok(Vec::new()));
    }
    assert_eq!(Tokenizer::named("cl100k_base"), Tokenizer::Cl100k);
    assert_eq!(Tokenizer::named("o200k_base"), Tokenizer::O200k);
}
