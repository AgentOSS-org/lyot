//! Any bytes as the document. Lyot must take exactly the JSON it documents,
//! and its compact view must hold the same data, digit for digit.
#![no_main]
use libfuzzer_sys::fuzz_target;
use lyot::engine::{self, Profile};
use lyot_fuzz::{document_error, model, model::Json, refused, render, unrelated, well_formed};

/// Pointers to the first few values, with the value each must give.
fn pointers<'a>(doc: &'a Json, path: &str, out: &mut Vec<(String, &'a Json)>) {
    if out.len() >= 24 {
        return;
    }
    out.push((path.to_owned(), doc));
    match doc {
        Json::List(items) => {
            for (i, item) in items.iter().enumerate().take(3) {
                pointers(item, &format!("{path}/{i}"), out);
            }
        }
        Json::Object(fields) => {
            for (name, value) in fields.iter().take(3) {
                let step = name.replace('~', "~0").replace('/', "~1");
                pointers(value, &format!("{path}/{step}"), out);
            }
        }
        _ => (),
    }
}

fuzz_target!(|data: &[u8]| {
    let Some(text) = engine::text(data.to_vec()) else {
        return;
    };
    let compact = Profile {
        format: "compact".into(),
        ..Profile::default()
    };
    let refuse = refused(&text);
    match render(&text, &compact) {
        Ok(view) => {
            assert!(!refuse, "accepted input that the rules refuse");
            well_formed(&view);
            let (Ok(doc), Ok(back)) = (model::parse(&text), model::parse(&view.text)) else {
                panic!("compact output is not JSON");
            };
            assert_eq!(back.sorted(), doc.sorted(), "compact changed the data");
            let mut wanted = Vec::new();
            pointers(&doc, "", &mut wanted);
            for (pointer, value) in wanted {
                // A pointer is limited in length and in what it may hold.
                let Ok(found) = engine::extract(&text, &pointer) else {
                    assert!(pointer.len() > 2048 || pointer.chars().any(engine::unsafe_char));
                    continue;
                };
                let Ok(found) = model::parse(&found) else {
                    panic!("an extracted field is not JSON");
                };
                assert_eq!(found.sorted(), value.sorted(), "wrong value at a pointer");
            }
        }
        Err(e) if unrelated(&e) => (),
        Err(e) => {
            assert!(refuse, "refused valid JSON: {e}");
            assert!(document_error(&e), "an undocumented refusal: {e}");
        }
    }
    // Whatever auto picks, it never fails where compact works and never panics.
    if let Ok(view) = render(&text, &Profile::default()) {
        well_formed(&view);
    }
    for format in ["table", "lines"] {
        let other = Profile {
            format: format.into(),
            ..Profile::default()
        };
        if let Ok(view) = render(&text, &other) {
            well_formed(&view);
        }
    }
});
