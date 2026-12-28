//! `bar` and `commas` in src/terminal.rs: the bars and the numbers in the
//! tables that Lyot prints.
source!("bar");
source!("commas");

/// A bar for a value up to the largest is at most BAR cells wide, and any
/// amount above zero shows at least a sliver. Only the last cell is partial.
fn check_bar(value: i64, largest: i64) {
    let text = bar(value, largest);
    let cells = text.chars().count();
    if value <= 0 || largest <= 0 {
        assert_eq!(cells, 0);
        return;
    }
    assert!(cells >= 1);
    assert!(cells <= usize::try_from(BAR).unwrap_or_default());
    let full = text.chars().filter(|c| *c == '█').count();
    assert!(full >= cells - 1);
    if value == largest {
        assert_eq!(full, usize::try_from(BAR).unwrap_or_default());
    }
}

/// The digits are unchanged, and a comma stands before each group of three.
fn check_commas(n: i64) {
    let text = commas(n);
    let digits = text.strip_prefix('-').unwrap_or(&text);
    assert_eq!(text.starts_with('-'), n < 0);
    let mut value = 0u64;
    for (i, byte) in digits.bytes().enumerate() {
        let from_end = digits.len() - i;
        if from_end.is_multiple_of(4) {
            assert_eq!(byte, b',');
        } else {
            assert!(byte.is_ascii_digit());
            value = value * 10 + u64::from(byte - b'0');
        }
    }
    assert_eq!(value, n.unsigned_abs());
    assert!(!digits.starts_with(',') && !digits.is_empty());
}

#[cfg(test)]
#[test]
fn bars_and_commas_on_small_and_extreme_numbers() {
    let extremes = [i64::MAX - 1, i64::MAX];
    for largest in (-1..=700).chain(extremes) {
        for value in (-1..=largest.min(700)).chain(extremes.into_iter().filter(|v| *v <= largest)) {
            check_bar(value, largest);
        }
    }
    for n in (-20_000..=20_000).chain([i64::MIN, i64::MIN + 1, i64::MAX, 999_999, 1_000_000]) {
        check_commas(n);
    }
    assert_eq!(commas(i64::MIN), "-9,223,372,036,854,775,808");
}
