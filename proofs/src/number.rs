//! `Number::read` in src/engine/select.rs: the exact decimal behind
//! `--where n=7`. Two numbers match when their signs, digits and powers of
//! ten are equal, so each value must have exactly one such form.
source!("number");

/// The value as a fraction of whole numbers, for texts short enough to fit:
/// sign, digits, and the power of ten.
fn value(text: &str) -> Option<(bool, u64, i64)> {
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (mantissa, power) = match text.find(['e', 'E']) {
        Some(at) => (&text[..at], text[at + 1..].parse::<i64>().ok()?),
        None => (text, 0),
    };
    let (whole, part) = match mantissa.find('.') {
        Some(at) => (&mantissa[..at], &mantissa[at + 1..]),
        None => (mantissa, "0"),
    };
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || !digits(part) || part.is_empty() {
        return None;
    }
    // .5 is a number. A text without any digit is not, and neither is 007.
    if whole.len() > 1 && whole.starts_with('0') || mantissa.is_empty() {
        return None;
    }
    let mut all = 0u64;
    for byte in whole.bytes().chain(part.bytes()) {
        all = all.checked_mul(10)?.checked_add(u64::from(byte - b'0'))?;
    }
    let mut power = power.checked_sub(i64::try_from(part.len()).ok()?)?;
    if all == 0 {
        return Some((false, 0, 0));
    }
    while all.is_multiple_of(10) {
        all /= 10;
        power = power.checked_add(1)?;
    }
    Some((negative, all, power))
}

/// The form is the only one for its value: no zeros at either end of the
/// digits, and one zero without a sign. It agrees with plain arithmetic.
fn check(text: &str) {
    let Some(Number(negative, digits, power)) = Number::read(text) else {
        assert_eq!(value(text), None);
        return;
    };
    assert!(digits.bytes().all(|b| b.is_ascii_digit()));
    assert!(!digits.starts_with('0') && !digits.ends_with('0'));
    if digits.is_empty() {
        assert!(!negative && power == 0);
    }
    let digits = if digits.is_empty() {
        Some(0)
    } else {
        digits.parse::<u64>().ok()
    };
    assert_eq!(digits.map(|d| (negative, d, power)), value(text));
}

#[cfg(test)]
#[test]
fn each_value_has_one_form_on_every_short_text() {
    let mut forms = std::collections::HashMap::new();
    crate::every_text("0159.-+eE", 6, |text| {
        check(text);
        // Equal values have equal forms, and different values different ones.
        if let (Some(n), Some(v)) = (Number::read(text), value(text)) {
            let form = (n.0, n.1.clone(), n.2);
            assert_eq!(
                forms.entry(v).or_insert_with(|| form.clone()),
                &form,
                "{text}"
            );
        }
    });
    assert!(forms.len() > 1000);
    assert!(Number::read("1e9223372036854775807") == Number::read("10e9223372036854775806"));
    assert!(Number::read("1.0e-9223372036854775808").is_none());
}
