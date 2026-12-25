//! Cut the items under proof out of Lyot's source. A proof then checks the
//! code as it is today and never a copy that has gone stale. If an item moves
//! or changes its first line, the build stops and names it.
use std::{env, fs, path::Path};

/// The file, the start of the item's first line, and the piece it goes into.
const ITEMS: &[(&str, &str, &str)] = &[
    ("src/update.rs", "fn rank(", "rank"),
    ("src/usage.rs", "pub fn share(", "percent"),
    ("src/usage.rs", "pub fn reduction(", "percent"),
    ("src/terminal.rs", "const BAR:", "bar"),
    ("src/terminal.rs", "fn bar(", "bar"),
    ("src/terminal.rs", "pub fn commas(", "commas"),
    ("src/engine/guide.rs", "fn distance(", "distance"),
    ("src/main.rs", "fn valid_name(", "names"),
    ("src/store.rs", "fn label(", "names"),
    ("src/engine/select.rs", "struct Number(", "number"),
    ("src/engine/select.rs", "impl Number {", "number"),
    ("src/engine/schema.rs", "enum Scope<", "descend"),
    ("src/engine/schema.rs", "fn descend<", "descend"),
];

/// The item that starts on the line beginning with `start`, with the
/// attributes above it: up to its closing brace, or its semicolon if it has
/// no body.
fn item(source: &str, start: &str) -> Option<String> {
    let lines: Vec<&str> = source.lines().collect();
    let first = lines
        .iter()
        .position(|l| l.trim_start().starts_with(start))?;
    let mut top = first;
    while top > 0 && lines[top - 1].trim_start().starts_with("#[") {
        top -= 1;
    }
    let mut out = lines[top..first].join("\n");
    // Braces count towards the end of the item. Round and square brackets
    // only keep a semicolon inside them from ending it, as in [u64; 3].
    let (mut braces, mut brackets) = (0usize, 0usize);
    for line in &lines[first..] {
        out.push('\n');
        out.push_str(line);
        let chars: Vec<char> = line.chars().collect();
        let (mut i, mut text) = (0, false);
        while i < chars.len() {
            let next = chars.get(i + 1).copied();
            match chars[i] {
                '\\' if text => i += 1,
                '"' => text = !text,
                _ if text => (),
                '/' if next == Some('/') => break,
                // A character such as '{' or '\'', but not a lifetime.
                '\'' if next == Some('\\') => i += 3,
                '\'' if chars.get(i + 2) == Some(&'\'') => i += 2,
                '(' | '[' => brackets += 1,
                ')' | ']' => brackets = brackets.checked_sub(1)?,
                '{' => braces += 1,
                '}' => {
                    braces = braces.checked_sub(1)?;
                    if braces == 0 {
                        return Some(out);
                    }
                }
                ';' if braces == 0 && brackets == 0 => return Some(out),
                _ => (),
            }
            i += 1;
        }
        // A text that runs over a line is more than this reader understands.
        if text {
            return None;
        }
    }
    None
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let out = env::var("OUT_DIR").expect("Cargo sets OUT_DIR");
    let mut pieces = std::collections::BTreeMap::<&str, String>::new();
    for (file, start, piece) in ITEMS {
        println!("cargo:rerun-if-changed=../{file}");
        let source = fs::read_to_string(root.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        let found = item(&source, start).unwrap_or_else(|| {
            panic!("{file} has no item starting with `{start}`. Update proofs/build.rs.")
        });
        let text = pieces.entry(piece).or_default();
        text.push_str(&found);
        text.push('\n');
    }
    for (piece, text) in pieces {
        fs::write(Path::new(&out).join(format!("{piece}.rs")), text).expect("write the piece");
    }
}
