//! Proofs for small pure functions of Lyot. Each module names the function it
//! proves and takes its text straight from Lyot's source (see build.rs).
//!
//! `cargo test` tries each property on every input in a small range.
//! `cargo kani` proves the arithmetic ones for every input within the stated
//! bound: `share` and `reduction` (percent), the order of versions (version)
//! and the two name rules (names). Kani has to model the standard library's
//! text handling step by step, so the functions that parse or build text
//! (`rank`, `Number::read`, `distance`, `descend`, `bar`, `commas`) took it
//! minutes at even 5 bytes. Those are covered by `cargo test` alone.
// A piece comes whole from Lyot, with parts that no proof here uses. Without
// Kani or a test run, nothing is used at all.
#![allow(dead_code)]

/// The text of one piece that build.rs cut out of Lyot's source.
macro_rules! source {
    ($piece:literal) => {
        include!(concat!(env!("OUT_DIR"), "/", $piece, ".rs"));
    };
}

/// Every text of up to `longest` characters from `alphabet`.
#[cfg(test)]
fn every_text(alphabet: &str, longest: usize, mut check: impl FnMut(&str)) {
    let letters: Vec<char> = alphabet.chars().collect();
    let mut indexes = Vec::new();
    loop {
        let text: String = indexes.iter().map(|i| letters[*i]).collect();
        check(&text);
        // Count up, with the last place turning fastest.
        let mut place = indexes.len();
        loop {
            if place == 0 {
                indexes.insert(0, 0);
                indexes.iter_mut().for_each(|i| *i = 0);
                break;
            }
            place -= 1;
            if indexes[place] + 1 < letters.len() {
                indexes[place] += 1;
                break;
            }
            indexes[place] = 0;
        }
        if indexes.len() > longest {
            return;
        }
    }
}

mod bars;
mod names;
mod number;
mod percent;
mod pointer;
mod typo;
mod version;
