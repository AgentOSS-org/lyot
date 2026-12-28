//! The kinds of character that the rules for cutting text tell apart.
use super::ranges::RANGES;

/// Not a letter, mark, number or white space.
pub(super) const OTHER: u8 = 0;
/// \p{Lu}
pub(super) const UPPER: u8 = 1;
/// \p{Ll}
pub(super) const LOWER: u8 = 2;
/// \p{Lt}
pub(super) const TITLE: u8 = 3;
/// \p{Lm}
pub(super) const MODIFIER: u8 = 4;
/// \p{Lo}
pub(super) const LETTER: u8 = 5;
/// \p{M}
pub(super) const MARK: u8 = 6;
/// \p{N}
pub(super) const NUMBER: u8 = 7;
/// \s
pub(super) const SPACE: u8 = 8;

pub(super) const ASCII: [u8; 128] = {
    let mut kinds = [OTHER; 128];
    let mut code = 0u8;
    while code < 128 {
        kinds[code as usize] = match code {
            b'A'..=b'Z' => UPPER,
            b'a'..=b'z' => LOWER,
            b'0'..=b'9' => NUMBER,
            9..=13 | b' ' => SPACE,
            _ => OTHER,
        };
        code += 1;
    }
    kinds
};

/// Each range holds where it starts and, in its last four bits, its kind. It
/// ends where the next one starts.
pub(super) fn of(code: u32) -> u8 {
    let after = RANGES.partition_point(|range| range >> 4 <= code);
    let range = RANGES.get(after.wrapping_sub(1)).copied().unwrap_or(0);
    u8::try_from(range & 15).unwrap_or(OTHER)
}
