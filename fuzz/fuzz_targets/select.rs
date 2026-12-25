//! A whole request: any --rows, --keep, --where and the other view options,
//! over any document. Nothing may panic, the same request gives the same
//! answer, and where the documented rules decide the answer it must match the
//! plain reference reader.
#![no_main]
use libfuzzer_sys::fuzz_target;
use lyot::engine::{self, Profile};
use lyot_fuzz::{model, model::Json, presented, refused, render, request, unrelated, well_formed};

fn numbers_weighable(doc: &Json) -> bool {
    match doc {
        Json::Number(written) => model::weighable(written),
        Json::List(items) => items.iter().all(numbers_weighable),
        Json::Object(fields) => fields.iter().all(|f| numbers_weighable(&f.1)),
        _ => true,
    }
}

/// Whether the documentation alone says what this request must give.
fn decided(p: &Profile, doc: &Json) -> bool {
    let bare_value = |w: &String| {
        let value = w.split_once('=').map_or("", |pair| pair.1);
        let value = value.strip_prefix('=').unwrap_or(value);
        value.starts_with('"') || model::plain_value(value)
    };
    p.format == "compact"
        && p.max_tokens.is_none()
        && p.remove.is_empty()
        && p.retain.is_empty()
        && p.rename.is_empty()
        && p.transform.is_empty()
        && !(p.rows.is_empty() && p.keep.is_empty() && p.wheres.is_empty())
        && p.wheres.iter().all(bare_value)
        && numbers_weighable(doc)
}

fuzz_target!(|data: &[u8]| {
    let Some((profile, text)) = request(data) else {
        return;
    };
    let valid = engine::validate(&profile).is_ok();
    let result = render(&text, &profile);
    match &result {
        Ok(view) => {
            assert!(valid, "an invalid request gave a view");
            assert!(!refused(&text), "a view of input that the rules refuse");
            well_formed(view);
            if let Some(limit) = profile.max_tokens {
                assert!(view.output_tokens <= limit, "the token budget was ignored");
            }
        }
        Err(e) => assert!(!e.is_empty()),
    }
    // The hint after a failure reads the same input again.
    let _ = engine::guide(&text, &profile);
    if let Ok(view) = engine::preview_guarded(&text, &profile) {
        well_formed(&view);
    }
    if let Ok(views) = engine::benchmark(&text, &profile) {
        assert!(result.is_ok(), "benchmark answered a request that render refuses");
        views.iter().for_each(well_formed);
    }
    for introduce in [false, true] {
        presented(&text, &profile, introduce);
    }
    let Ok(doc) = model::parse(&text) else {
        return;
    };
    if !valid || refused(&text) || !decided(&profile, &doc) {
        return;
    }
    let expected = model::select(&doc, &profile.rows, &profile.keep, &profile.wheres);
    match (expected, &result) {
        (Some(rows), Ok(view)) => {
            let Ok(shown) = model::parse(&view.text) else {
                panic!("compact output is not JSON");
            };
            assert_eq!(shown.sorted(), rows.sorted(), "wrong records or values");
        }
        (None, Err(_)) => (),
        (Some(_), Err(e)) if unrelated(e) => (),
        (Some(_), Err(e)) => panic!("refused a selection that the rules allow: {e}"),
        (None, Ok(view)) => panic!("answered a selection that must stop: {}", view.text),
    }
});
