//! `lyot try` on any document: what it counts must add up, and the filter it
//! suggests must work and cost exactly what it says.
#![no_main]
use libfuzzer_sys::fuzz_target;
use lyot::engine::{self, Profile};
use lyot_fuzz::{model, refused, unrelated};

fuzz_target!(|data: &[u8]| {
    let Some(text) = engine::text(data.to_vec()) else {
        return;
    };
    let costs = match engine::costs(&text) {
        Ok(costs) => costs,
        Err(e) => {
            // Valid input always gets its costs.
            assert!(refused(&text) || unrelated(&e), "no costs: {e}");
            return;
        }
    };
    assert!(!refused(&text), "costs of input that the rules refuse");
    let listed: usize = costs.fields.iter().map(|f| f.tokens).sum();
    assert_eq!(
        listed + costs.unlisted_tokens + costs.outside_tokens,
        costs.input_tokens,
        "the parts do not add up to the whole"
    );
    assert!(costs.fields.len() <= costs.field_count.min(200));
    assert!(costs.fields.is_sorted_by(|a, b| a.tokens >= b.tokens));
    for field in &costs.fields {
        assert!(field.records >= 1 && field.records <= costs.records);
        assert!(!field.name.chars().any(engine::unsafe_char));
        let inside: usize = field.inside.iter().map(|f| f.tokens).sum();
        assert!(inside <= field.tokens, "a field costs less than its parts");
        for inner in &field.inside {
            assert!(inner.name.starts_with(&format!("{}.", field.name)));
            assert!(inner.records <= costs.records);
        }
    }
    assert!(serde_json::to_string(&costs).is_ok());
    let Ok(doc) = model::parse(&text) else {
        panic!("costs of text that is not JSON");
    };
    assert!(model::pointer(&doc, &costs.rows).is_some(), "rows lead nowhere");
    if costs.records == 0 {
        assert!(costs.note.is_some() && costs.suggestion.is_none());
    }
    let Some(suggested) = &costs.suggestion else {
        return;
    };
    assert_eq!(suggested.argv.first().map(String::as_str), Some("lyot"));
    let profile = if suggested.keep.is_empty() {
        Profile {
            format: "compact".into(),
            ..Profile::default()
        }
    } else {
        Profile {
            rows: costs.rows.clone(),
            keep: suggested.keep.clone(),
            ..Profile::default()
        }
    };
    let view = match engine::render(&text, &profile) {
        Ok(view) => view,
        Err(e) => panic!("the suggested filter fails: {e}"),
    };
    assert_eq!(view.output_tokens, suggested.output_tokens, "the saving is not as measured");
    assert!(view.output_tokens * 10 <= costs.input_tokens * 9);
});
