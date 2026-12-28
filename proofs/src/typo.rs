//! `distance` in src/engine/guide.rs: how far a mistyped field name is from a
//! real one. It fills a grid and reads cells one and two steps back.
source!("distance");

/// The grid is never read outside its bounds. Equal texts are zero apart and
/// only equal texts are. The order of the two texts does not matter, and the
/// distance is never more than the longer text.
fn check(a: &str, b: &str) {
    let d = distance(a, b);
    let (m, n) = (a.chars().count(), b.chars().count());
    if m.abs_diff(n) > 2 {
        assert_eq!(d, usize::MAX);
        return;
    }
    assert_eq!(d == 0, a == b);
    assert_eq!(d, distance(b, a));
    assert!(d >= m.abs_diff(n) && d <= m.max(n));
}

#[cfg(test)]
#[test]
fn distance_on_every_short_pair() {
    let mut texts = Vec::new();
    crate::every_text("abcé", 4, |t| texts.push(t.to_owned()));
    for a in &texts {
        for b in &texts {
            check(a, b);
        }
    }
    // One slip each: a wrong letter, a missing one, an extra one, a swap.
    for (a, b) in [
        ("name", "nome"),
        ("name", "nme"),
        ("name", "naame"),
        ("name", "nmae"),
    ] {
        assert_eq!(distance(a, b), 1, "{a} {b}");
    }
    assert_eq!(distance(&"a".repeat(65), &"a".repeat(65)), usize::MAX);
}
