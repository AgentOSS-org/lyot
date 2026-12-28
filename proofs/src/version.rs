//! `rank` in src/update.rs: which release is newer. `lyot update` replaces the
//! program only when the newest release ranks above this one.
source!("rank");

/// What a version is, written without the standard parser: three runs of
/// digits with dots between them, then perhaps a hyphen and anything. A run
/// may start with a plus sign, as the standard parser allows. Gives the three
/// runs without their signs, and whether there is no hyphen.
fn parts(version: &str) -> Option<([&str; 3], bool)> {
    let end = version.find('-').unwrap_or(version.len());
    let mut runs = [""; 3];
    let (mut at, mut start) = (0, 0);
    for (i, byte) in version.bytes().enumerate().take(end) {
        match byte {
            b'.' if i > start && at < 2 => {
                runs[at] = &version[start..i];
                (at, start) = (at + 1, i + 1);
            }
            b'+' if i == start
                && version
                    .as_bytes()
                    .get(i + 1)
                    .is_some_and(u8::is_ascii_digit) =>
            {
                start += 1;
            }
            b'0'..=b'9' => (),
            _ => return None,
        }
    }
    runs[2] = &version[start..end];
    (at == 2 && end > start).then_some((runs, end == version.len()))
}

/// Nothing else is read as a version, a text with a hyphen is a trial, and a
/// release ranks above its own trial versions.
fn check(version: &str) -> Option<([u64; 3], [&str; 3])> {
    let rank = rank(version);
    let Some((runs, stable)) = parts(version) else {
        assert!(rank.is_none());
        return None;
    };
    // Too many digits for 64 bits is the only other reason to refuse.
    let (numbers, release) = rank.or_else(|| {
        assert!(runs.iter().any(|run| run.len() > 19));
        None
    })?;
    assert_eq!(release, stable);
    assert!((numbers, false) < (numbers, true));
    Some((numbers, runs))
}

/// Numbers compare as numbers, place by place, for any three of them, and a
/// trial comes just before its release.
#[cfg(kani)]
#[kani::proof]
fn releases_compare_by_number() {
    let (a, b): ([u64; 3], [u64; 3]) = (kani::any(), kani::any());
    let (stable_a, stable_b): (bool, bool) = (kani::any(), kani::any());
    let newer = (a, stable_a) < (b, stable_b);
    let by_place = a[0] < b[0]
        || a[0] == b[0]
            && (a[1] < b[1]
                || a[1] == b[1] && (a[2] < b[2] || a[2] == b[2] && !stable_a && stable_b));
    assert_eq!(newer, by_place);
}

#[cfg(test)]
#[test]
fn rank_on_every_short_text() {
    crate::every_text("0129.-+x", 7, |version| {
        // The numbers are the digits, read as decimals.
        if let Some((numbers, runs)) = check(version) {
            for (number, run) in numbers.iter().zip(runs) {
                assert_eq!(Ok(*number), run.parse(), "{version}");
            }
        }
    });
    for (older, newer) in [
        ("0.1.9", "0.1.10"),
        ("0.9.0", "0.10.0"),
        ("9.0.0", "10.0.0"),
        ("1.2.3-rc.1", "1.2.3"),
        ("1.2.2", "1.2.3-rc.1"),
        ("18446744073709551614.0.0", "18446744073709551615.0.0"),
    ] {
        assert!(check(older).is_some() && check(newer).is_some());
        assert!(rank(older) < rank(newer), "{older} {newer}");
    }
    assert!(check("18446744073709551616.0.0").is_none());
}
