//! A profile file from disk or from a team server, applied to sample input.
#![no_main]
use libfuzzer_sys::fuzz_target;
use lyot::engine::{self, Profile};
use lyot_fuzz::{presented, render, well_formed};

const SAMPLES: [&str; 4] = [
    include_str!("../../examples/checks.json"),
    include_str!("../../examples/inbox.json"),
    include_str!("../seeds/samples/pods.json"),
    include_str!("../seeds/samples/odd-names.json"),
];

fuzz_target!(|data: &[u8]| {
    let Some(text) = engine::text(data.to_vec()) else {
        return;
    };
    let Ok(profile) = serde_json::from_str::<Profile>(&text) else {
        return;
    };
    // A profile is saved, exported and sent to a team server as JSON.
    let Ok(saved) = serde_json::to_string(&profile) else {
        panic!("a profile that was read cannot be saved");
    };
    let Ok(back) = serde_json::from_str::<Profile>(&saved) else {
        panic!("a saved profile cannot be read");
    };
    assert_eq!(back, profile, "saving changed the profile");
    let valid = engine::validate(&profile).is_ok();
    for sample in SAMPLES {
        match render(sample, &profile) {
            Ok(view) => {
                assert!(valid, "an invalid profile gave a view");
                well_formed(&view);
                if let Some(limit) = profile.max_tokens {
                    assert!(view.output_tokens <= limit, "the token budget was ignored");
                }
            }
            Err(e) => assert!(!e.is_empty()),
        }
        let _ = engine::guide(sample, &profile);
        if let Ok(views) = engine::benchmark(sample, &profile) {
            views.iter().for_each(well_formed);
        }
        if let Ok(shape) = engine::learn_shape(sample, &profile) {
            // A document never drifts from the shape learned from it.
            if let Err(e) = engine::guarded(sample, &profile, Some(&shape)) {
                assert!(!e.starts_with("Schema drift"), "{e}");
            }
        }
        for introduce in [false, true] {
            presented(sample, &profile, introduce);
        }
    }
});
