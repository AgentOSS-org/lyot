//! Learned shapes: two documents to compare, a repair to try, and a stored
//! shape that may not be one Lyot wrote. Sections are split by a line of
//! three dashes: options (rows, from, to), first document, second document,
//! stored shape.
#![no_main]
use libfuzzer_sys::fuzz_target;
use lyot::engine::{self, Profile, contract::Shape};
use lyot_fuzz::{unrelated, well_formed};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let mut parts = text.splitn(4, "\n---\n");
    let mut next = || parts.next().unwrap_or_default();
    let (options, first, second, stored) = (next(), next(), next(), next());
    let mut options = options.split('\n');
    let mut option = || options.next().unwrap_or_default().to_owned();
    let (rows, from, to) = (option(), option(), option());
    let compact = Profile {
        format: "compact".into(),
        ..Profile::default()
    };
    let keeping = Profile {
        rows,
        keep: vec![from.clone()],
        ..compact.clone()
    };
    let before = Shape::inspect(first);
    let after = Shape::inspect(second);
    if let Ok(shape) = &before {
        let Ok(canonical) = shape.canonical() else {
            panic!("an accepted shape has no canonical form");
        };
        let again = Shape::inspect(first).and_then(|s| s.fingerprint());
        assert_eq!(shape.fingerprint(), again, "one document, two fingerprints");
        // Storage keeps the canonical text and reads it back.
        let Ok(read) = serde_json::from_str::<Shape>(&canonical) else {
            panic!("a canonical shape cannot be read back");
        };
        assert_eq!(read.canonical().as_deref(), Ok(canonical.as_str()));
        assert_eq!(shape.diff(shape).count, 0, "a shape drifts from itself");
        assert_eq!(shape.diff(&read).count + read.diff(shape).count, 0);
        match engine::guarded(first, &compact, Some(shape)) {
            Ok(view) => well_formed(&view),
            Err(e) => assert!(unrelated(&e), "a document fails its own shape: {e}"),
        }
        let _ = engine::learn_shape(first, &keeping);
    }
    if let (Ok(old), Ok(new)) = (&before, &after) {
        let drift = old.diff(new);
        assert!(drift.changes.len() <= 24 && drift.changes.len() <= drift.count);
        assert_eq!(drift.truncated, drift.changes.len() < drift.count);
        assert!(serde_json::to_string(&drift).is_ok());
        match engine::guarded(second, &compact, Some(old)) {
            Ok(view) => {
                assert_eq!(drift.count, 0, "a changed shape still gave a view");
                well_formed(&view);
            }
            Err(e) if drift.count != 0 => {
                assert!(e.starts_with("Schema drift detected") || unrelated(&e), "{e}");
            }
            Err(e) => assert!(unrelated(&e), "no drift, yet refused: {e}"),
        }
        if let Ok((repaired, fixed)) = old.rename(new, &keeping, &from, &to) {
            // A repair must leave nothing else different, and still be valid.
            assert_eq!(repaired.diff(new).count, 0, "a repair left drift behind");
            assert!(engine::validate(&fixed).is_ok());
            assert!(repaired.canonical().is_ok());
        }
    }
    // A shape from storage or a team server may not be one Lyot wrote.
    if let Ok(shape) = serde_json::from_str::<Shape>(stored) {
        let _ = shape.canonical();
        let _ = shape.fingerprint();
        assert_eq!(shape.diff(&shape).count, 0);
        if let Ok(new) = &after {
            let drift = shape.diff(new);
            assert!(serde_json::to_string(&drift).is_ok());
            let _ = new.diff(&shape).count;
            let _ = shape.rename(new, &keeping, &from, &to);
            let _ = engine::guarded(second, &keeping, Some(&shape));
        }
    }
});
