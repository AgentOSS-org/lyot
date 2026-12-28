//! `share` and `reduction` in src/usage.rs: the percentages that Lyot prints
//! about tokens. A printed share is never rounded to nothing or to everything.
source!("percent");

/// 2^53 tokens. `share` multiplies by 1000 in 64 bits, so it has a limit.
/// One input is at most 64 MiB, which is far below this.
const MOST: i64 = 1 << 53;

/// The solver matches a division against its answer for counts up to here in
/// seconds. Beyond it the time grows fast.
#[cfg(kani)]
const SMALL: i64 = 1 << 12;

/// The digits that Lyot prints for this many tenths. Kani puts a fixed text
/// in their place, because printing a number takes the solver minutes.
fn digits(tenths: i128, negative: bool) -> String {
    if cfg!(kani) {
        return "digits".into();
    }
    let sign = if negative { "-" } else { "" };
    format!("{sign}{}.{}%", tenths / 10, tenths % 10)
}

#[cfg(kani)]
fn no_digits(_: std::fmt::Arguments<'_>) -> String {
    "digits".into()
}

/// Which answer is right for `part` thousandths of `whole`, rounded half up.
/// Written with comparisons only, so the solver has no second division to
/// match against the one in Lyot.
fn expected(part: i128, whole: i128, nothing: &str, everything: Option<&str>) -> String {
    let rounded = part * 1000 + whole / 2;
    if rounded < whole && part > 0 {
        nothing.into()
    } else if let Some(everything) = everything
        && (whole * 1000..whole * 1001).contains(&rounded)
    {
        everything.into()
    } else {
        digits(rounded / whole, nothing.starts_with(">-"))
    }
}

/// Some but not all is never printed as nothing or as everything: it gets a
/// text of its own. Everything else is the rounded tenths.
fn check_share(part: i64, whole: i64) {
    let text = share(part, whole);
    if whole == 0 {
        assert_eq!(text, "—");
        return;
    }
    let everything = (part < whole).then_some(">99.9%");
    assert_eq!(
        text,
        expected(part.into(), whole.into(), "<0.1%", everything)
    );
}

/// A real change never prints as no change, and a filter that keeps
/// something never prints as removing everything.
fn check_reduction(input: i64, output: i64) {
    let text = reduction(input, output);
    if input <= 0 {
        // No tokens went in. A negative count never happens and must not panic.
        assert_eq!(text == "—", input == 0);
        return;
    }
    let saved = i128::from(input) - i128::from(output);
    let nothing = if saved < 0 { ">-0.1%" } else { "<0.1%" };
    let everything = (saved > 0 && output > 0).then_some(">99.9%");
    assert_eq!(
        text,
        expected(saved.abs(), input.into(), nothing, everything)
    );
}

/// No overflow for every part of every whole up to 2^53.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(8)]
#[kani::stub(std::fmt::format, no_digits)]
fn share_never_overflows() {
    let (part, whole): (i64, i64) = (kani::any(), kani::any());
    kani::assume(0 <= part && part <= whole && whole <= MOST);
    share(part, whole);
}

/// The right kind of answer for every part of every whole up to SMALL. The
/// digits themselves are tried by `cargo test`.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(8)]
#[kani::stub(std::fmt::format, no_digits)]
fn share_never_rounds_away() {
    let (part, whole): (i64, i64) = (kani::any(), kani::any());
    kani::assume(0 <= part && part <= whole && whole <= SMALL);
    check_share(part, whole);
}

/// `reduction` works in 128 bits, so no pair of 64-bit counts overflows.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(8)]
#[kani::stub(std::fmt::format, no_digits)]
fn reduction_never_overflows() {
    reduction(kani::any(), kani::any());
}

/// The right kind of answer for every input up to SMALL and every output up
/// to twice that.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(8)]
#[kani::stub(std::fmt::format, no_digits)]
fn reduction_never_rounds_away() {
    let (input, output): (i64, i64) = (kani::any(), kani::any());
    kani::assume(0 <= input && input <= SMALL && 0 <= output && output <= 2 * SMALL);
    check_reduction(input, output);
}

#[cfg(test)]
#[test]
fn percentages_on_small_and_extreme_counts() {
    let edges = [MOST - 2, MOST - 1, MOST];
    for whole in (0..=2100).chain(edges) {
        for part in (0..=whole.min(2100)).chain(edges.into_iter().filter(|p| *p <= whole)) {
            check_share(part, whole);
        }
    }
    let extremes = [i64::MIN, i64::MIN + 1, -1, i64::MAX - 1, i64::MAX];
    for input in (0..=1100).chain(extremes) {
        for output in (0..=2200).chain(extremes) {
            check_reduction(input, output);
        }
    }
    // Every tenth from 0.0% to 100.0% prints as itself.
    for t in 0..=1000 {
        assert_eq!(share(t, 1000), format!("{}.{}%", t / 10, t % 10));
    }
    assert_eq!(share(1, 2001), "<0.1%");
    assert_eq!(share(1999, 2000), ">99.9%");
    assert_eq!(share(MOST, MOST), "100.0%");
    assert_eq!(reduction(8826, 30), "99.7%");
    assert_eq!(reduction(3, 5), "-66.7%");
    assert_eq!(reduction(1, 0), "100.0%");
}
